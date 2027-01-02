use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Instant;

use mandrake_common::game_options::{CARRY_VETERANS, VETERANS};
use mandrake_host::HostBotDriver;
use mandrake_net::endpoint::{Endpoint, Event, HostEvent};
use mandrake_net::game_kind::GameKind;
use mandrake_net::ours::Ours;
use mandrake_net::spectator::{SpectatorCommand, SpectatorPluginRef};
use mandrake_rec::writer::NewGameData;
use mandrake_session::net_game::{FrameStep, NetLoop, PollClock, log_host_event};
use mandrake_sim::Simulation;
use mandrake_sim::game_speed::{GameMode, GameSpeed, NORMAL_INDEX, NetGate};
use tracing::{info, warn};

use crate::control::{self, Command};
use crate::metaserver_host::DedicatedMetaserver;
use crate::owner::Owner;
use crate::server::{
    FORCED_RESTART, FRAME, GameResult, Next, PlayPhase, Postgame, RoomSignal, STOP_END_WAIT,
    STOP_FORCED_END_KIND, STOP_FORCED_END_WAIT, Server, alone, boot, human_player_count, log_event,
    postgame_with_controller, run_postgame, should_skip_postgame_for_close, start_sim_with_m3,
};
use crate::spectator::SpectatorFeed;

impl Server {
    pub(crate) fn play(
        &mut self,
        endpoint: Endpoint,
        clock: Instant,
        game: NewGameData,
        preloaded: Option<Box<Simulation>>,
        owner: &mut Owner,
    ) -> anyhow::Result<(GameResult, Next)> {
        self.record_last_players(&endpoint);
        let options = endpoint
            .as_host()
            .map_or(0, |h| h.lobby().description().parameters.options);
        let carry_vets = (options & CARRY_VETERANS) != 0 && (options & VETERANS) != 0;
        if !carry_vets {
            self.table.clear();
        }
        let mut sim = match preloaded {
            Some(sim) => *sim,
            None => {
                let header = mandrake_net::client::film(game.clone(), &[], 0, b"Network Game");
                let loading = Instant::now();
                match start_sim_with_m3(
                    &header,
                    &self.game_dir,
                    &self.table,
                    self.m3_in_m2_catalog.as_deref(),
                ) {
                    Ok(sim) => {
                        info!(
                            "game: the map is loaded in {} ms",
                            loading.elapsed().as_millis()
                        );
                        sim
                    }
                    Err(e) => {
                        let why = format!("{e:#}");
                        warn!("game: the start is refused, every player is dropped: {why}");
                        self.trades.asked.clear();
                        endpoint.leave();
                        return Ok((GameResult::refused(why), Next::Leave));
                    }
                }
            }
        };
        sim.recorded_commands = Some(Vec::new());
        if let Some(meta) = &mut self.metaserver {
            meta.on_sim_loaded(&sim, &game, &self.table);
        }
        if let Some(hub) = &self.spectator {
            let vets = mandrake_rec::writer::initializer_block(&self.table);
            let plugins = endpoint
                .as_host()
                .map(|h| {
                    h.lobby()
                        .description()
                        .plugins
                        .0
                        .iter()
                        .map(|p| SpectatorPluginRef {
                            checksum: p.checksum,
                            name: crate::stats::decode_myth2_text(&p.name),
                            url: crate::stats::decode_myth2_text(&p.url),
                        })
                        .collect()
                })
                .unwrap_or_default();
            hub.begin_match(GameKind::Myth2, game.0.clone(), vets, plugins);
        }
        let mut spectator_ended = false;
        let mut net = Net::new(endpoint, clock, self.spectator.as_ref().map(|h| h.feed()));
        net.core.map_loaded();
        let bot_ids = net.endpoint().bot_ids();
        let mut bot_driver = HostBotDriver::from_myth2(
            &sim,
            &game,
            &self.game_dir,
            &bot_ids,
            self.bot_difficulty,
            self.config.bot_params.as_deref(),
            self.config.bot_policy.as_deref(),
        );
        let mut speed = GameSpeed::new(GameMode::Network, false, NORMAL_INDEX);
        let mut polls_clock = PollClock::new(net.core.elapsed());
        let mut film: Option<PathBuf> = None;
        let mut phase = PlayPhase::Active;
        let mut stop = Stop::default();
        let mut owner_notified = false;
        let mut close = false;
        let password = !self.config.game.password.is_empty();
        let make_result = |sim: &Simulation,
                           film: Option<PathBuf>,
                           owner_left: bool,
                           stopped: Option<String>| GameResult {
            film,
            end_tick: sim.current_tick,
            out_of_sync: sim.out_of_sync.len(),
            owner_left,
            stopped,
        };
        // The trades captains asked for, and the controller's, are made on the first tick.
        let mut trades_due = true;
        loop {
            let begun = Instant::now();
            if net.poll(&mut sim, owner) {
                info!("game: begins");
                polls_clock = PollClock::new(net.core.elapsed());
                if net.step_bots_for_tick(
                    &mut bot_driver,
                    &sim,
                    phase,
                    self.stop_at_tick,
                    self.room_should_stop(),
                ) {
                    let _ = net.poll(&mut sim, owner);
                }
            }
            if trades_due && net.core.started && sim.current_tick > 0 {
                trades_due = false;
                if sim.trading_time() {
                    net.start_trades(&sim, &self.trades);
                }
                self.trades.asked.clear();
            }
            for player in std::mem::take(&mut net.autotrades) {
                net.autotrade(&sim, player);
            }
            if let Some(kind) = net.force_end.take() {
                net.owner_force_end(&mut sim, owner, kind, stop.why.is_some());
            }
            if let Some(control) = &mut self.control {
                for (player, text) in net.said.drain(..) {
                    control.chat(player, &text);
                }
                while let Some(request) = control.next_request() {
                    let result = match &request.command {
                        Command::State => {
                            control.resend();
                            Ok(serde_json::Value::Null)
                        }
                        Command::Say {
                            text, player: None, ..
                        } => net.say(text),
                        Command::Boot { player } => net.boot(*player),
                        Command::Trades { auto } => {
                            self.trades.auto = *auto;
                            Ok(serde_json::Value::Null)
                        }
                        Command::End => net
                            .controller_end(&mut sim)
                            .then_some(serde_json::Value::Null)
                            .ok_or_else(|| "the game can't be ended now".to_owned()),
                        Command::Close => {
                            close = true;
                            control.closed = true;
                            Ok(serde_json::Value::Null)
                        }
                        _ => Err("not in a game".to_owned()),
                    };
                    control.reply(&request, result);
                }
                control.update(false, || {
                    control::state(net.host(), "game", self.games, password)
                });
            }
            let polls = if net.core.started {
                polls_clock.polls(net.core.elapsed())
            } else {
                0
            };
            let mut frame = net.core.frame(
                &mut SimNet(&mut sim),
                &mut Pace {
                    speed: &mut speed,
                    gate: &mut net.gate,
                },
                polls,
            );
            let mut bot_sent = false;
            while frame.next_body(&mut SimNet(&mut sim)) {
                if net.step_bots_for_tick(
                    &mut bot_driver,
                    &sim,
                    phase,
                    self.stop_at_tick,
                    self.room_should_stop(),
                ) {
                    bot_sent = true;
                }
                log_tick_commands(&sim);
                sim.step();
                if net.step_bots_for_tick(
                    &mut bot_driver,
                    &sim,
                    phase,
                    self.stop_at_tick,
                    self.room_should_stop(),
                ) {
                    bot_sent = true;
                }
            }
            let step = frame.step;
            net.after_batch(&mut sim, step);
            if bot_sent {
                let _ = net.poll(&mut sim, owner);
            }
            self.update_room_players(&net.core.endpoint);
            if let Some(meta) = &mut self.metaserver {
                if let Some(cmds) = sim.recorded_commands.as_deref() {
                    meta.on_sim_commands(cmds);
                }
                meta.poll(None, false);
            }
            if close || self.room_should_stop() {
                if stop.why.is_none() {
                    stop.why = Some("room stopped".to_owned());
                }
                if film.is_none() {
                    let end = sim.current_tick;
                    film = self.write_film(&game, &mut sim, end);
                    if let Some(meta) = &mut self.metaserver {
                        meta.on_game_end(&sim, &game, end);
                    }
                    if !spectator_ended && let Some(hub) = &self.spectator {
                        hub.end_match(end);
                    }
                }
                log_out_of_sync(&sim);
                net.core.endpoint.leave();
                return Ok((
                    make_result(&sim, film, net.owner_left, stop.why),
                    Next::Leave,
                ));
            }
            if self.stop_at_tick.is_some_and(|t| sim.current_tick >= t) && sim.engine_stop.is_none()
            {
                sim.engine_stop = Some(mandrake_sim::engine_rng::Unmodelled::new(
                    0,
                    "a stop given by the test (stop_at_tick)",
                ));
            }
            let game_over = sim.engine.game.game_over;
            let in_barrier = matches!(phase, PlayPhase::Barrier { .. });
            if let (Some(why), None, false) = (&sim.engine_stop, &stop.why, game_over || in_barrier)
            {
                let why = why.to_string();
                warn!(
                    "game: the sim stopped at {why}, tick {}: the game ends for everyone",
                    sim.current_tick
                );
                let sent = phase == PlayPhase::ForcedEnding
                    || (net.core.started && stop.send_forced_end(&mut net));
                stop.why = Some(why);
                if sent {
                    phase = PlayPhase::ForcedEnding;
                } else {
                    warn!("game: no forced end can be sent: every player is dropped");
                    let end = sim.current_tick;
                    film = self.write_film(&game, &mut sim, end);
                    if let Some(meta) = &mut self.metaserver {
                        meta.on_game_end(&sim, &game, end);
                    }
                    if !spectator_ended && let Some(hub) = &self.spectator {
                        hub.end_match(end);
                    }
                    log_out_of_sync(&sim);
                    net.core.endpoint.leave();
                    return Ok((make_result(&sim, film, false, stop.why), Next::Leave));
                }
            }
            if phase == PlayPhase::ForcedEnding
                && stop.due(net.forced_end_stamped)
                && !net.core.is_over()
            {
                let end = net
                    .forced_end_tick
                    .map_or(sim.current_tick, |t| t.max(sim.current_tick));
                film = self.write_film(&game, &mut sim, end);
                if let Some(meta) = &mut self.metaserver {
                    meta.on_game_end(&sim, &game, end);
                }
                if !spectator_ended && let Some(hub) = &self.spectator {
                    hub.end_match(end);
                    spectator_ended = true;
                }
                net.core.map_over();
                phase = PlayPhase::Barrier { deserted: false };
            }
            if net.owner_left && !owner_notified {
                owner_notified = true;
                info!(
                    "game: the owner left at tick {}: the game ends for everyone",
                    sim.current_tick
                );
                if !game_over
                    && phase == PlayPhase::Active
                    && net.core.started
                    && stop.send_forced_end(&mut net)
                {
                    info!("game: the forced end goes out for the owner's leaving");
                    phase = PlayPhase::ForcedEnding;
                }
            }
            if owner_notified && !game_over && phase == PlayPhase::Active {
                let end = sim.current_tick;
                film = self.write_film(&game, &mut sim, end);
                if let Some(meta) = &mut self.metaserver {
                    meta.on_game_end(&sim, &game, end);
                }
                if !spectator_ended && let Some(hub) = &self.spectator {
                    hub.end_match(end);
                }
                log_out_of_sync(&sim);
                net.core.endpoint.leave();
                return Ok((make_result(&sim, film, true, stop.why), Next::Leave));
            }
            if !matches!(phase, PlayPhase::Barrier { .. }) {
                let deserted =
                    phase == PlayPhase::Active && net.core.started && alone(&net.core.endpoint);
                if game_over || deserted {
                    if deserted {
                        info!(
                            "game: every player has left at tick {}: the game ends",
                            sim.current_tick
                        );
                    }
                    let end = sim.current_tick;
                    film = self.write_film(&game, &mut sim, end);
                    if let Some(meta) = &mut self.metaserver {
                        meta.on_game_end(&sim, &game, end);
                    }
                    if !spectator_ended && let Some(hub) = &self.spectator {
                        hub.end_match(end);
                        spectator_ended = true;
                    }
                    net.core.map_over();
                    phase = PlayPhase::Barrier { deserted };
                }
            }
            let done = net.core.ended
                || matches!(
                    phase,
                    PlayPhase::Barrier { deserted }
                        if net.core.end_given_up()
                            || deserted
                            || (stop.sent.is_some() && alone(&net.core.endpoint))
                );
            if done {
                let oos = sim.out_of_sync.len();
                info!(
                    "game: done at tick {}: {} commands received, {} sent, {} out of sync",
                    sim.current_tick, net.core.received, net.core.sent, oos
                );
                log_out_of_sync(&sim);
                let owner_left = net.owner_left;
                let result = make_result(&sim, film, owner_left, stop.why);
                let forced = sim.net.as_ref().map_or(0, |n| n.forced_end);
                let more = self.max_games.is_none_or(|n| self.games < n);
                let close_requested = should_skip_postgame_for_close(
                    close,
                    self.control.as_ref().is_some_and(|c| c.closed),
                    self.room_should_stop(),
                );
                let (restart, start_now) = if close_requested {
                    (false, false)
                } else if !owner_left
                    && !alone(&net.core.endpoint)
                    && more
                    && forced == FORCED_RESTART
                {
                    info!("game: Restart: no endi, the next game starts at once");
                    (true, true)
                } else {
                    let mut post = Myth2Postgame {
                        net: &mut net,
                        metaserver: self.metaserver.as_mut(),
                        room_signal: self.room_signal.as_deref(),
                    };
                    if let Some(control) = &mut self.control {
                        control.event(serde_json::json!({
                            "event": "game_end",
                            "film": result.film,
                            "ticks": result.end_tick,
                            "out_of_sync": result.out_of_sync,
                            "stopped": result.stopped,
                        }));
                    }
                    let restart = match &mut self.control {
                        Some(control) if more && !alone(post.endpoint()) => {
                            postgame_with_controller(
                                &mut post, control, owner, self.games, password,
                            )
                        }
                        _ => run_postgame(
                            &mut post,
                            owner,
                            owner_left,
                            more,
                            self.games,
                            self.autohost_restart,
                        ),
                    };
                    (restart, false)
                };
                self.table = sim.monster_initializers();
                if restart {
                    let vets = mandrake_rec::writer::initializer_block(&self.table);
                    return Ok((
                        result,
                        Next::Lobby {
                            endpoint: net.core.endpoint,
                            vets,
                            start_now,
                        },
                    ));
                }
                net.core.endpoint.leave();
                return Ok((result, Next::Leave));
            }
            if let Some(rest) = FRAME.checked_sub(begun.elapsed()) {
                net.core.endpoint.wait(rest);
            }
        }
    }

    fn write_film(
        &self,
        game: &NewGameData,
        sim: &mut Simulation,
        end_tick: u32,
    ) -> Option<PathBuf> {
        let commands = sim.recorded_commands.clone().unwrap_or_default();
        let mut recorder = mandrake_rec::writer::Recorder::new(game.clone(), &self.table);
        for c in &commands {
            recorder.record_packet(c);
        }
        let data = recorder.finish(end_tick);
        let name = self.film_name();
        let file = mandrake_rec::writer::film_file(
            name.as_bytes(),
            mandrake_rec::writer::subgroup_for_name(name.as_bytes(), &[]),
            &data,
        );
        let path = self.save_film("m2rec", &file, end_tick, commands.len())?;
        let ended_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let film_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let map_name = crate::stats::decode_myth2_text(&self.description.map_name);
        let summary = crate::stats::build_match_summary(
            sim,
            Some(game),
            crate::stats::MatchSummaryMeta {
                film: film_name,
                ended_unix,
                game_name: &self.config.name,
                map_tag: None,
                map_name: (!map_name.is_empty()).then_some(map_name.as_str()),
                bot_difficulty: Some(self.bot_difficulty.as_str()),
            },
        );
        if let Err(e) = crate::stats::write_match_summary(&path, &summary) {
            warn!(
                "game: could not write match stats sidecar for {}: {e}",
                path.display()
            );
        }
        Some(path)
    }
}

#[derive(Default)]
struct Stop {
    why: Option<String>,
    sent: Option<Instant>,
}

impl Stop {
    fn send_forced_end(&mut self, net: &mut Net) -> bool {
        let [hi, lo] = STOP_FORCED_END_KIND.to_be_bytes();
        let sent = net
            .core
            .endpoint
            .joiner_mut()
            .send_command(mandrake_sim::net_game::FORCED_ENDGAME, vec![hi, lo, 0, 0]);
        if sent {
            self.sent = Some(Instant::now());
            net.core.endpoint.flush();
        }
        sent
    }

    fn due(&self, stamped: Option<Instant>) -> bool {
        match (self.sent, stamped) {
            (Some(_), Some(at)) => at.elapsed() >= STOP_END_WAIT,
            (Some(sent), None) => sent.elapsed() >= STOP_FORCED_END_WAIT,
            (None, _) => false,
        }
    }
}

mandrake_session::net_sim_adapters!(pub, Simulation, GameSpeed, NetGate);

struct Net {
    core: NetLoop,
    gate: NetGate,
    owner_left: bool,
    forced_end_stamped: Option<Instant>,
    forced_end_tick: Option<u32>,
    force_end: Option<i16>,
    said: Vec<(u8, Vec<u8>)>,
    /// Players who asked for an automatic trade, in any chat, whispers included.
    autotrades: Vec<u8>,
    /// Teams for which an automatic trade command has already been sent during planning time.
    autotraded_teams: std::collections::BTreeSet<i16>,
    spectator: Option<SpectatorFeed>,
}

impl Net {
    fn new(endpoint: Endpoint, clock: Instant, spectator: Option<SpectatorFeed>) -> Net {
        Net {
            core: NetLoop::new(endpoint, Box::new(move || clock.elapsed()), "game"),
            gate: NetGate::new_map(),
            owner_left: false,
            forced_end_stamped: None,
            forced_end_tick: None,
            force_end: None,
            said: Vec::new(),
            autotrades: Vec::new(),
            autotraded_teams: std::collections::BTreeSet::new(),
            spectator,
        }
    }

    /// Says a line to everyone in the running game, as its host's own player does.
    fn say(&mut self, text: &str) -> Result<serde_json::Value, String> {
        let mut payload = 0u16.to_be_bytes().to_vec();
        payload.extend(control::chat_text(text));
        payload.push(0);
        let sent = self.core.started
            && self
                .core
                .endpoint
                .joiner_mut()
                .send_command(mandrake_rec::CommandType::Chat.to_u8(), payload);
        sent.then_some(serde_json::Value::Null)
            .ok_or_else(|| "the game isn't running".to_owned())
    }

    /// Whispers a line to a single player via host chat, keeping public in-game chat clean.
    fn whisper(&mut self, player: u8, text: &str) {
        let encoded = control::chat_text(text);
        self.host().chat_as_to(
            crate::owner::SERVER_NAME,
            mandrake_net::lobby::ChatTo::Player(u16::from(player)),
            &encoded,
        );
    }

    /// Makes the trades due as planning begins: for captains who asked in the lobby, and with `auto`
    /// for every team a person captains. Only that it happened is said, not what was traded.
    fn start_trades(&mut self, sim: &Simulation, trades: &crate::trades::Trades) {
        let host = self.host();
        let is_bot = |id: u8| {
            host.is_bot(id)
                || host
                    .topology()
                    .player(id)
                    .is_some_and(|p| mandrake_net::ours::is_any_bot_record(&p.data))
        };
        let due = trades.due(sim, is_bot);
        let mut made = 0;
        for player in due {
            match crate::trades::autotrade_once(sim, player, &mut self.autotraded_teams) {
                Ok((team, counts)) => {
                    info!("game: automatic trade for team {team}, captain {player}: {counts:?}");
                    let now_ms = self.core.now_ms();
                    self.host().send_as(
                        player,
                        mandrake_rec::CommandType::UnitAdjustment.to_u8(),
                        crate::trades::unit_adjustment_payload(&counts),
                        now_ms,
                    );
                    made += 1;
                }
                Err(why) => info!("game: no automatic trade for captain {player}: {why}"),
            }
        }
        if made > 0 {
            let _ = self.say(if made == 1 {
                "Automatic trade made for a team."
            } else {
                "Automatic trades made."
            });
        }
    }

    /// Makes a team's trade when its captain asks, sent as the captain.
    fn autotrade(&mut self, sim: &Simulation, player: u8) {
        match crate::trades::autotrade_once(sim, player, &mut self.autotraded_teams) {
            Ok((team, counts)) => {
                info!(
                    "game: player {player} asked for an automatic trade for team {team}: {counts:?}"
                );
                let now_ms = self.core.now_ms();
                self.host().send_as(
                    player,
                    mandrake_rec::CommandType::UnitAdjustment.to_u8(),
                    crate::trades::unit_adjustment_payload(&counts),
                    now_ms,
                );
                let _ = self.say("Automatic trade made for a team.");
            }
            Err(why) => {
                info!("game: player {player}'s automatic trade: {why}");
                self.whisper(player, &why);
            }
        }
    }

    fn boot(&mut self, id: u8) -> Result<serde_json::Value, String> {
        boot(self.host(), id)
    }

    fn controller_end(&mut self, sim: &mut Simulation) -> bool {
        let queued =
            self.core.started && !sim.engine.game.game_over && sim.force_network_endgame(2);
        info!(
            "game: the controller's forced end at tick {} (queued: {queued})",
            sim.current_tick
        );
        queued
    }

    fn host_events(&mut self, owner: &mut Owner, tick: Option<u32>) {
        for e in self.host().take_events() {
            match e {
                HostEvent::PlayerLeft { id, .. } => {
                    if owner.left(id) {
                        self.owner_left = true;
                    }
                }
                HostEvent::Ours {
                    from,
                    ours: Ours::ForceEnd { kind },
                } if tick.is_some() => {
                    if owner.is(from) && matches!(kind, 2 | 3) {
                        info!("game: the owner's forced end, kind {kind}, at tick {tick:?}");
                        self.force_end = Some(kind);
                    } else {
                        warn!("game: player {from}'s forced end, kind {kind}, ignored");
                    }
                    continue;
                }
                _ => {}
            }
            log_host_event("", &e, tick);
        }
    }

    fn owner_force_end(&mut self, sim: &mut Simulation, owner: &Owner, kind: i16, stopped: bool) {
        let over = sim.engine.game.game_over;
        let queued = self.core.started && !over && !stopped && sim.force_network_endgame(kind);
        info!(
            "game: the owner's forced end, kind {kind}, at tick {} (queued: {queued})",
            sim.current_tick
        );
        if !queued && let Some(id) = owner.id() {
            let line: &[u8] = if kind == 2 {
                b"Cannot rehost at this time."
            } else {
                b"Cannot restart at this time."
            };
            self.host().chat_as_to(
                crate::owner::SERVER_NAME,
                mandrake_net::lobby::ChatTo::Player(u16::from(id)),
                line,
            );
        }
    }

    fn host(&mut self) -> &mut mandrake_net::endpoint::Host {
        self.core.endpoint.as_host_mut().expect("a host")
    }

    fn poll(&mut self, sim: &mut Simulation, owner: &mut Owner) -> bool {
        let (forced_stamped, forced_tick) =
            (&mut self.forced_end_stamped, &mut self.forced_end_tick);
        let said = &mut self.said;
        let autotrades = &mut self.autotrades;
        let spectator = self.spectator.as_ref();
        let (news, events) = self.core.poll_events(Some(&mut SimNet(sim)), |c| {
            if let Some(feed) = spectator {
                let cmd_tick = c.tick.max(0) as u32;
                if c.kind != 0 {
                    feed.push_command(SpectatorCommand {
                        kind: c.kind,
                        player: c.player,
                        tick: cmd_tick,
                        payload: c.payload.clone(),
                    });
                } else {
                    feed.advance_tick(cmd_tick);
                }
            }
            if c.kind == mandrake_rec::CommandType::Chat.to_u8()
                && c.player != 0
                && let [_, _, text @ ..] = c.payload.as_slice()
                && crate::trades::asks_autotrade(text)
            {
                autotrades.push(c.player);
            }
            if c.kind == mandrake_rec::CommandType::Chat.to_u8()
                && c.player != 0
                && let [0, 0, text @ ..] = c.payload.as_slice()
            {
                said.push((c.player, text.to_vec()));
            }
            if c.kind == mandrake_sim::net_game::FORCED_ENDGAME {
                info!(
                    "game: forced end from player {} stamped tick {}",
                    c.player, c.tick
                );
                forced_stamped.get_or_insert_with(Instant::now);
                forced_tick.get_or_insert(c.tick.max(0) as u32);
            }
        });
        for event in &events {
            if !matches!(event, Event::Commands { .. } | Event::AllSynced { .. }) {
                log_event(event);
            }
        }
        self.host_events(owner, Some(sim.current_tick));
        self.core.end_poll(Some(&mut SimNet(sim)));
        if let Some(feed) = self.spectator.as_ref() {
            let horizon = sim
                .net_horizon()
                .unwrap_or(sim.current_tick)
                .max(sim.current_tick);
            if horizon > 0 {
                feed.advance_tick(horizon);
            }
        }
        news.started
    }

    fn after_batch(&mut self, sim: &mut Simulation, step: FrameStep) {
        sim.net_end_of_batch(step.requested);
        let tick = sim.current_tick;
        self.core.send_outgoing(&mut SimNet(sim), Vec::new(), |c| {
            tracing::debug!("game: sent {} at tick {tick}", c.command_type.name())
        });
        if self.core.lead_log_due(tick) {
            info!(
                "game: tick {tick} horizon {} lead {} fill {} starvations {}",
                sim.net_horizon().unwrap_or(0),
                self.gate.lead,
                u8::from(self.gate.fill),
                self.gate.starvations()
            );
        }
    }

    fn step_bots_for_tick(
        &mut self,
        bot_driver: &mut HostBotDriver,
        sim: &Simulation,
        phase: PlayPhase,
        stop_at_tick: Option<u32>,
        room_stopped: bool,
    ) -> bool {
        if bot_driver.is_empty()
            || !self.core.started
            || phase != PlayPhase::Active
            || self.owner_left
            || room_stopped
            || alone(self.endpoint())
            || stop_at_tick.is_some_and(|t| sim.current_tick >= t)
        {
            return false;
        }
        bot_driver.step_myth2(sim, self.endpoint_mut())
    }
}

impl Postgame for Net {
    fn poll(&mut self) -> Vec<HostEvent> {
        let (_, events) = self.core.poll_events(None, |_| {});
        for event in &events {
            log_event(event);
        }
        let host_events = self.host().take_events();
        self.core.end_poll(None);
        host_events
    }

    fn endpoint(&self) -> &Endpoint {
        &self.core.endpoint
    }

    fn endpoint_mut(&mut self) -> &mut Endpoint {
        &mut self.core.endpoint
    }
}

struct Myth2Postgame<'a> {
    net: &'a mut Net,
    metaserver: Option<&'a mut DedicatedMetaserver>,
    room_signal: Option<&'a RoomSignal>,
}

impl Postgame for Myth2Postgame<'_> {
    fn poll(&mut self) -> Vec<HostEvent> {
        let events = <Net as Postgame>::poll(self.net);
        if let Some(signal) = self.room_signal {
            signal
                .active_players
                .store(human_player_count(self.endpoint()), Ordering::Release);
        }
        if let Some(meta) = self.metaserver.as_deref_mut() {
            meta.poll(None, false);
        }
        events
    }

    fn should_stop(&self) -> bool {
        self.room_signal
            .is_some_and(|signal| signal.stop.load(Ordering::Acquire))
    }

    fn endpoint(&self) -> &Endpoint {
        self.net.endpoint()
    }

    fn endpoint_mut(&mut self) -> &mut Endpoint {
        self.net.endpoint_mut()
    }
}

fn log_out_of_sync(sim: &Simulation) {
    for o in &sim.out_of_sync {
        warn!(
            "game: OUT OF SYNC at tick {} ({}:{}, seed {:#x})",
            o.tick, o.file, o.line, o.seed
        );
    }
}

fn log_tick_commands(sim: &Simulation) {
    let tick = sim.current_tick;
    for c in sim.commands_by_tick.get(&tick).into_iter().flatten() {
        match c.command_type {
            mandrake_rec::CommandType::DropPlayer => {
                info!("game: tick {tick}: DROP_PLAYER {}", c.player_index)
            }
            mandrake_rec::CommandType::Chat => info!(
                "game: tick {tick}: chat from player {}",
                c.player_index as i8
            ),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddr};
    use std::time::Duration;

    use mandrake_net::endpoint::{HostMode, HostOptions};
    use mandrake_net::player_data::{JoinRequest, PlayerData};
    use mandrake_sim::players::{Player, Team};

    fn join_request(name: &[u8]) -> JoinRequest {
        JoinRequest {
            name: name.to_vec(),
            password: Vec::new(),
            player: PlayerData::new(name, b"Team", [0; 8]),
        }
    }

    fn drain_chats(ep: &mut Endpoint, now_ms: u64) -> Vec<String> {
        ep.poll(now_ms)
            .into_iter()
            .filter_map(|ev| match ev {
                Event::Chat { chat, .. } => Some(
                    String::from_utf8_lossy(mandrake_net::player_data::until_nul(&chat.text))
                        .into_owned(),
                ),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn autotrade_errors_whisper_only_to_requester_and_dedupe_in_flight_team() {
        let clock = Instant::now();
        let description = mandrake_session::net::host_description(
            &mandrake_session::Text(b"Test".to_vec()),
            &mandrake_session::Text::default(),
            0,
        );
        let options = HostOptions {
            password: Vec::new(),
            player: join_request(b"Server"),
            description,
        };
        let host_ep = Endpoint::host_at_with_mode(
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            options,
            HostMode::LAN,
            0,
        )
        .unwrap();
        let addr = host_ep.listen_addr().unwrap();
        let mut net = Net::new(host_ep, clock, None);
        let mut alice = Endpoint::join(addr, join_request(b"Alice"), 0).unwrap();
        let mut carol = Endpoint::join(addr, join_request(b"Carol"), 0).unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        while net.host().topology().joined().count() < 3 {
            assert!(Instant::now() < deadline, "timed out waiting for joiners");
            let now = clock.elapsed().as_millis() as u64;
            let _ = net.core.endpoint.poll(now);
            let _ = alice.poll(now);
            let _ = carol.poll(now);
            net.core.endpoint.flush();
            alice.flush();
            carol.flush();
            std::thread::sleep(Duration::from_millis(2));
        }

        let player_id = |host: &mandrake_net::endpoint::Host, name: &[u8]| -> u8 {
            host.topology()
                .joined()
                .find(|p| mandrake_net::player_data::until_nul(&p.data.appearance.name) == name)
                .unwrap()
                .id as u8
        };
        let alice_id = player_id(net.host(), b"Alice");
        let carol_id = player_id(net.host(), b"Carol");

        // Drain any join-time traffic before testing autotrade whispers.
        let now = clock.elapsed().as_millis() as u64;
        let _ = drain_chats(&mut alice, now);
        let _ = drain_chats(&mut carol, now);

        net.core.started = true;
        let mut sim = Simulation::new(0);
        sim.engine.game.state = 0;
        let make_player = |id, team| Player {
            flags: 0,
            field_09: 0,
            team,
            field_0b: team,
            id,
        };
        sim.engine.players.players = vec![
            make_player(i32::from(alice_id), 0),
            make_player(i32::from(carol_id), 0),
        ];
        sim.engine.players.teams = vec![Team {
            flags: 0,
            players: 2,
            player: 0,
        }];

        // Non-captain Carol asks for /autotrade: only Carol receives the whispered error.
        net.autotrade(&sim, carol_id);
        let mut alice_chats = Vec::new();
        let mut carol_chats = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(2);
        while carol_chats.is_empty() {
            assert!(Instant::now() < deadline, "Carol did not receive whisper");
            let now = clock.elapsed().as_millis() as u64;
            let _ = net.core.endpoint.poll(now);
            net.core.endpoint.flush();
            alice_chats.extend(drain_chats(&mut alice, now));
            carol_chats.extend(drain_chats(&mut carol, now));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(carol_chats, vec!["Only the team's captain can trade."]);
        assert!(
            alice_chats.is_empty(),
            "other players must not see Carol's autotrade error: {alice_chats:?}"
        );

        // Team 0 already has an in-flight autotrade: captain Alice gets whispered error, no duplicate trade.
        net.autotraded_teams.insert(0);
        carol_chats.clear();
        net.autotrade(&sim, alice_id);
        let deadline = Instant::now() + Duration::from_secs(2);
        while alice_chats.is_empty() {
            assert!(Instant::now() < deadline, "Alice did not receive whisper");
            let now = clock.elapsed().as_millis() as u64;
            let _ = net.core.endpoint.poll(now);
            net.core.endpoint.flush();
            alice_chats.extend(drain_chats(&mut alice, now));
            carol_chats.extend(drain_chats(&mut carol, now));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(alice_chats, vec!["Your team has traded already."]);
        assert!(
            carol_chats.is_empty(),
            "other players must not see Alice's duplicate autotrade error: {carol_chats:?}"
        );

        alice.leave();
        carol.leave();
        net.core.endpoint.leave();
    }
}
