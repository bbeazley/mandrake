use crate::args::Args;
use crate::clock::Instant;
use crate::game_speed::{GameSpeed, NetGate};
use mandrake_net::endpoint::{Endpoint, Event};
use mandrake_net::lobby::BarrierKind;
use mandrake_rec::CommandPacket;
use mandrake_rec::writer::NewGameData;
use mandrake_session::net_game::{FrameStep, NetFrame, NetLoop, NetNews};
use mandrake_sim::Simulation;
use mandrake_sim::net_game::NetRole;
use std::net::SocketAddr;
use std::time::Duration;
use tracing::{info, warn};

use super::{CATCH_UP_TICKS, Pace, SimNet, download, orders, save};

const LOBBY_LOG: Duration = Duration::from_secs(1);

#[derive(Default)]
struct MapStats {
    cost_frames: u32,
    cost_sum: Duration,
    cost_max: Duration,
    frame_cost: Duration,
    in_flight: std::collections::VecDeque<Instant>,
    stamped_own: std::collections::VecDeque<(u32, Instant, Instant)>,
    rtt_count: u32,
    rtt_back_sum: u128,
    rtt_back_max: u128,
    rtt_ran_sum: u128,
    rtt_ran_max: u128,
    last_frame: Option<Instant>,
    frame_count: u32,
    frame_sum: Duration,
    frame_max: Duration,
}

impl MapStats {
    fn record_frame(&mut self, end: Instant) {
        if let Some(last) = self.last_frame {
            let d = end - last;
            self.frame_count += 1;
            self.frame_sum += d;
            self.frame_max = self.frame_max.max(d);
        }
        self.last_frame = Some(end);
    }

    fn take_frames(&mut self) -> (u32, Duration, Duration) {
        let out = (self.frame_count, self.frame_sum, self.frame_max);
        self.frame_count = 0;
        self.frame_sum = Duration::ZERO;
        self.frame_max = Duration::ZERO;
        out
    }

    fn take_cost(&mut self) -> (u128, u128) {
        let frames = std::mem::take(&mut self.cost_frames);
        let sum = std::mem::take(&mut self.cost_sum);
        let most = std::mem::take(&mut self.cost_max);
        (
            sum.as_micros() / u128::from(frames.max(1)),
            most.as_micros(),
        )
    }

    fn take_rtt(&mut self) -> (u32, u128, u128, u128, u128) {
        (
            std::mem::take(&mut self.rtt_count),
            std::mem::take(&mut self.rtt_back_sum),
            std::mem::take(&mut self.rtt_back_max),
            std::mem::take(&mut self.rtt_ran_sum),
            std::mem::take(&mut self.rtt_ran_max),
        )
    }
}

pub(super) fn game_save_info(game: Option<&NewGameData>) -> (bool, [u8; 4]) {
    let coop = game.is_some_and(|g| g.0.get(7).is_some_and(|o| o & 0x80 != 0));
    let mesh = game
        .and_then(|g| g.0.get(0x0c..0x10)?.try_into().ok())
        .unwrap_or_default();
    (coop, mesh)
}

fn find_local_player(w: &mandrake_sim::engine_rng::EngineWorld, local_id: u8) -> Option<usize> {
    let id = i32::from(local_id);
    w.players
        .players
        .iter()
        .rposition(|p| p.id == id && p.flags & 1 != 0 && p.field_09 == 0)
}

pub(super) fn hosts_loss_in_barrier(
    mut events: Vec<mandrake_session::net::NetEvent>,
) -> Vec<mandrake_session::net::NetEvent> {
    use mandrake_session::net::NetEvent;
    let synced = events.iter().position(|e| *e == NetEvent::AllSynced);
    let lost = events.iter().rposition(|e| *e == NetEvent::HostLost);
    if let (Some(synced), Some(lost)) = (synced, lost)
        && lost > synced
    {
        let loss = events.remove(lost);
        events.insert(synced, loss);
    }
    events
}

pub(crate) struct NetPlay {
    core: NetLoop,
    pub(crate) gate: NetGate,
    pub(crate) game: Option<NewGameData>,
    pub(crate) local_id: u8,
    pub(crate) role: NetRole,
    forward: bool,
    session_events: Vec<mandrake_session::net::NetEvent>,
    stats: MapStats,
    orders: Option<orders::Orders>,
    forced_end_told: bool,
    game_over_told: bool,
    pub(crate) trading: (bool, bool),
    lobby_logged: Option<Instant>,
    pub(crate) window_occluded: Option<bool>,
    pub(crate) joined_host: String,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) peer_addr: Option<SocketAddr>,
    pub(crate) download: Option<download::Download>,
    waker_set: bool,
    barrier_waiting: Option<i32>,
    pub(crate) postgame: Option<Box<Simulation>>,
    pub(crate) joining: bool,
    asked_at: u32,
    oos_reported: usize,
    pub(crate) restore: Option<save::Restore>,
    pub(crate) host_save: Option<save::HostRestore>,
    save_told: (Option<bool>, Option<u32>),
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) host_runtime: Option<super::host_runtime::ClientHostRuntime>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) bot_driver: Option<mandrake_host::HostBotDriver>,
    #[cfg(not(target_arch = "wasm32"))]
    bot_sent_in_batch: bool,
}

impl std::ops::Deref for NetPlay {
    type Target = NetLoop;
    fn deref(&self) -> &NetLoop {
        &self.core
    }
}

impl NetPlay {
    pub(crate) fn new(endpoint: Endpoint, clock: Instant, forward: bool) -> Self {
        let local_id = endpoint.joiner().local_id().unwrap_or(0);
        let peer_addr = endpoint.peer_addr();
        let role = if endpoint.as_host().is_some() {
            NetRole::Host
        } else {
            NetRole::Joiner
        };
        Self {
            core: NetLoop::new(endpoint, Box::new(move || clock.elapsed()), "net"),
            gate: NetGate::new_map(),
            game: None,
            local_id,
            role,
            forward,
            session_events: Vec::new(),
            stats: MapStats::default(),
            orders: None,
            forced_end_told: false,
            game_over_told: false,
            trading: (false, false),
            lobby_logged: None,
            window_occluded: None,
            joined_host: String::new(),
            peer_addr,
            download: None,
            waker_set: false,
            barrier_waiting: None,
            postgame: None,
            joining: false,
            asked_at: 0,
            oos_reported: 0,
            restore: None,
            host_save: None,
            save_told: (None, None),
            #[cfg(not(target_arch = "wasm32"))]
            host_runtime: None,
            #[cfg(not(target_arch = "wasm32"))]
            bot_driver: None,
            #[cfg(not(target_arch = "wasm32"))]
            bot_sent_in_batch: false,
        }
    }

    pub(crate) fn is_host(&self) -> bool {
        self.role == NetRole::Host
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn is_host_accepting(&self) -> bool {
        self.core
            .endpoint
            .as_host()
            .is_some_and(|h| h.topology().accepting())
    }

    pub(crate) fn ensure_waker(&mut self, waker: &mandrake_net::transport::Waker) {
        if !self.waker_set {
            self.core.endpoint.set_waker(Some(waker.clone()));
            self.waker_set = true;
        }
    }

    pub(crate) fn host_mut(&mut self) -> Option<&mut mandrake_net::endpoint::Host> {
        self.core.endpoint.as_host_mut()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn accept_outbound_stream(&mut self, stream: std::net::TcpStream) -> bool {
        self.core.endpoint.accept_outbound_stream(stream)
    }

    pub(crate) fn as_owner(
        &mut self,
        send: impl FnOnce(&mut mandrake_net::endpoint::Joiner) -> bool,
    ) -> bool {
        if self.is_host() || !self.core.endpoint.joiner().is_owner() {
            return false;
        }
        let sent = send(self.core.endpoint.joiner_mut());
        self.core.endpoint.flush();
        sent
    }

    pub(crate) fn set_internal_messages(&mut self, lines: Vec<Vec<u8>>) {
        self.core.endpoint.set_internal_messages(lines);
    }

    pub(crate) fn chat(&mut self, to: mandrake_net::lobby::ChatTo, text: &[u8]) -> bool {
        let sent = self.core.endpoint.joiner_mut().chat(to, text);
        self.core.endpoint.flush();
        sent
    }

    fn host_events(&mut self, tick: Option<u32>) {
        #[cfg(not(target_arch = "wasm32"))]
        if tick.is_none()
            && let Some(rt) = self.host_runtime.as_mut()
        {
            let extra = rt.poll_menu(&mut self.core, "net: host: ");
            if self.forward {
                self.session_events.extend(extra);
            }
            self.tell_barrier_waiting();
            return;
        }
        let Some(host) = self.core.endpoint.as_host_mut() else {
            return;
        };
        for e in host.take_events() {
            mandrake_session::net_game::log_host_event("net: host: ", &e, tick);
        }
        self.tell_barrier_waiting();
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn set_host_allow_peer_uploads(&mut self, allow: bool) -> bool {
        let Some(rt) = self.host_runtime.as_mut() else {
            return false;
        };
        rt.set_allow_peer_uploads(allow);
        rt.sync_peer_plugins(&self.core.endpoint, None);
        true
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn dispatch_host_request(
        &mut self,
        request: &mandrake_session::net::NetRequest,
        send_vets: bool,
        log_prefix: &str,
    ) -> Option<Vec<mandrake_session::net::NetEvent>> {
        let rt = self.host_runtime.as_mut()?;
        rt.handle_host_request(&mut self.core, request, send_vets, log_prefix)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn step_bots(&mut self, sim: &Simulation) -> bool {
        if !self.is_host()
            || !self.core.started
            || self.restore.is_some()
            || sim.ticks_stopped()
            || sim.engine.game.game_over
            || sim.engine_stop.is_some()
        {
            return false;
        }
        if self.bot_driver.is_none() {
            let bot_ids = self.core.endpoint.bot_ids();
            if bot_ids.is_empty() {
                return false;
            }
            let Some(rt) = self.host_runtime.as_ref() else {
                return false;
            };
            let Some(game) = self.game.as_ref() else {
                return false;
            };
            let cfg = rt.match_bot_config();
            self.bot_driver = Some(mandrake_host::HostBotDriver::from_myth2(
                sim,
                game,
                &cfg.game_dir,
                &bot_ids,
                cfg.difficulty,
                cfg.bot_params.as_deref(),
                cfg.bot_policy.as_deref(),
            ));
        }
        self.bot_driver
            .as_mut()
            .is_some_and(|driver| driver.step_myth2(sim, &mut self.core.endpoint))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn poll_stamped_into_sim(&mut self, sim: &mut Simulation) {
        let (_, events) = self.core.poll_events(Some(&mut SimNet(sim)), |_| {});
        for event in &events {
            self.note(event);
        }
        self.host_events(Some(sim.current_tick));
        self.core.end_poll(Some(&mut SimNet(sim)));
    }

    fn tell_barrier_waiting(&mut self) {
        let Some(host) = self.core.endpoint.as_host() else {
            return;
        };
        let lobby = host.lobby();
        let waiting = (lobby.barrier() == Some(BarrierKind::End))
            .then(|| {
                host.topology()
                    .joined_ids()
                    .into_iter()
                    .find(|id| !lobby.arrived().contains(id))
            })
            .flatten()
            .map(i32::from);
        if waiting != self.barrier_waiting {
            self.barrier_waiting = waiting;
            if self.forward {
                self.session_events
                    .push(mandrake_session::net::NetEvent::BarrierWaiting(waiting));
            }
        }
    }

    pub(crate) fn begin_map(&mut self, game: Option<NewGameData>) {
        self.game = game.or_else(|| {
            self.core
                .endpoint
                .joiner()
                .new_game_data()
                .and_then(Result::ok)
        });
        self.local_id = self.core.endpoint.joiner().local_id().unwrap_or(0);
        self.core.begin_map();
        self.gate = NetGate::new_map();
        self.stats = MapStats::default();
        self.barrier_waiting = None;
        self.asked_at = 0;
        self.forced_end_told = false;
        self.game_over_told = false;
        self.trading = (false, false);
        self.postgame = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.bot_driver = None;
            self.bot_sent_in_batch = false;
        }
        self.joining = self.core.endpoint.joiner().joining_mid_game();
        if self.joining {
            info!("net: joining the game in progress: the history first, muted");
        }
        self.restore = None;
        self.save_told.0 = None;
        let joiner = self.core.endpoint.joiner();
        if joiner.plays_network_save()
            && let Some(saved) = joiner.saved_game()
        {
            let end = saved.ticks;
            self.restore = if self.is_host() {
                self.host_save.clone().map(save::Restore::Host)
            } else {
                Some(save::Restore::Peer { end, told: 0 })
            };
            info!(
                "net: a network save restores to tick {end} ({}), muted",
                if self.is_host() {
                    "we replay it"
                } else {
                    "the host replays it"
                }
            );
        }
    }

    fn tell_save_state(&mut self, sim: &Simulation) {
        use mandrake_session::net::NetEvent;
        let (coop, mesh) = game_save_info(self.game.as_ref());
        let allowed = self.restore.is_none() && save::may_save(sim, self.is_host() && coop, mesh);
        if self.save_told.0 != Some(allowed) {
            self.save_told.0 = Some(allowed);
            self.session_events.push(NetEvent::SaveAllowed(allowed));
        }
        let tick = sim.current_tick;
        match &self.restore {
            Some(restore) if self.save_told.1 != Some(tick) => {
                self.save_told.1 = Some(tick);
                self.session_events.push(NetEvent::SaveRestoring {
                    ticks: tick,
                    end: restore.end(),
                });
            }
            None if self.save_told.1.is_some() => {
                self.save_told.1 = None;
                self.session_events.push(NetEvent::SaveRestored);
            }
            _ => {}
        }
    }

    pub(crate) fn restoring(&self) -> bool {
        self.restore.is_some()
    }

    fn restore_step(&mut self, sim: &Simulation) {
        let tick = sim.current_tick;
        let now = self.core.elapsed().as_millis() as u64;
        let started = self.core.started;
        let entries = match &self.restore {
            Some(save::Restore::Host(_)) => self
                .core
                .endpoint
                .joiner()
                .lobby_new_game_data()
                .and_then(Result::ok)
                .map(|g| save::entries(&g))
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        match &mut self.restore {
            Some(save::Restore::Peer { told, .. }) => {
                if tick > *told
                    && self
                        .core
                        .endpoint
                        .joiner_mut()
                        .send_saved_game_progress(tick)
                {
                    *told = tick;
                }
            }
            Some(save::Restore::Host(h)) if started => {
                let Some(host) = self.core.endpoint.as_host_mut() else {
                    return;
                };
                match h.step(sim, host, &entries, now) {
                    save::HostStep::Sent { batch, last } => tracing::debug!(
                        "net: restore: {batch} of the save's commands sent, to tick {last}"
                    ),
                    save::HostStep::ToEnd => info!(
                        "net: restore: the save's {} commands sent in {} batches; to the end, tick {}",
                        h.sent.0, h.sent.1, h.end
                    ),
                    save::HostStep::Queued { commands } => info!(
                        "net: restore: at tick {tick}, {commands} restore commands and SAVE_LOADED sent for {} players",
                        entries.len()
                    ),
                    save::HostStep::Waiting => {}
                }
            }
            _ => {}
        }
        self.core.endpoint.flush();
    }

    pub(crate) fn catch_up_polls(&self, sim: &Simulation) -> Option<u32> {
        if self.restore.is_some() {
            return Some(
                sim.net_horizon()
                    .unwrap_or(0)
                    .saturating_sub(sim.current_tick)
                    .min(save::RESTORE_TICKS),
            );
        }
        self.joining.then(|| {
            sim.net_horizon()
                .unwrap_or(0)
                .saturating_sub(sim.current_tick)
                .min(CATCH_UP_TICKS)
        })
    }

    pub(crate) fn after_body(&mut self, sim: &mut Simulation) -> bool {
        if self.restore.is_some() {
            return self.after_restore_body(sim);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.step_bots(sim) {
            self.bot_sent_in_batch = true;
        }
        if !self.joining {
            return false;
        }
        let w = &mut sim.engine;
        let Some(index) = find_local_player(w, self.local_id) else {
            return false;
        };
        w.local_player = index as i16;
        self.joining = false;
        info!(
            "net: joined the game in progress at tick {}: game player {index}, team {}",
            sim.current_tick,
            w.local_team()
        );
        true
    }

    fn after_restore_body(&mut self, sim: &mut Simulation) -> bool {
        if !sim.save_loaded() {
            return false;
        }
        let Some(restore) = self.restore.take() else {
            return false;
        };
        let tick = sim.current_tick;
        {
            let w = &mut sim.engine;
            if let Some(index) = find_local_player(w, self.local_id) {
                w.local_player = index as i16;
            }
            info!(
                "net: the network save is restored at tick {tick} (its end {}): game player {}, \
                 team {}",
                restore.end(),
                w.local_player,
                w.local_team()
            );
        }
        true
    }

    fn ask_for_more(&mut self, sim: &Simulation) {
        if !self.joining || !self.core.is_loaded() {
            return;
        }
        let (tick, horizon) = (sim.current_tick, sim.net_horizon().unwrap_or(0));
        let due = (horizon <= tick + 1 && tick != self.asked_at) || sim.ticks_stopped();
        if due && self.core.endpoint.joiner_mut().request_more_commands() {
            info!("net: more of the history asked for at tick {tick} (horizon {horizon})");
            self.asked_at = tick;
        }
    }

    pub(crate) fn endpoint_game(&self) -> Option<NewGameData> {
        self.core
            .endpoint
            .joiner()
            .new_game_data()
            .and_then(Result::ok)
    }

    pub(crate) fn is_loaded(&self) -> bool {
        self.core.is_loaded()
    }

    pub(crate) fn set_ready(&mut self, ready: bool) {
        self.core.endpoint.joiner_mut().set_ready(ready);
        self.core.endpoint.flush();
    }

    pub(crate) fn team(&mut self, request: &mandrake_session::net::NetRequest) -> bool {
        use mandrake_session::net::NetRequest;
        let joiner = self.core.endpoint.joiner_mut();
        let sent = match *request {
            NetRequest::TeamButton(chosen) => joiner.team_button(chosen),
            NetRequest::TeamKick(id) => joiner.team_kick(id),
            NetRequest::TeamLock => joiner.team_lock(),
            _ => false,
        };
        self.core.endpoint.flush();
        sent
    }

    pub(crate) fn take_session_events(&mut self) -> Vec<mandrake_session::net::NetEvent> {
        let events = std::mem::take(&mut self.session_events);
        if self.core.ended {
            hosts_loss_in_barrier(events)
        } else {
            events
        }
    }

    pub(crate) fn poll_lobby(&mut self) {
        if self.postgame.is_some() {
            self.poll_postgame();
            return;
        }
        let (_, events) = self.core.poll_events(None, |_| {});
        for event in &events {
            self.note(event);
            if let Event::Commands { commands, .. } = event {
                warn!("net: {} stamped commands with no map", commands.len());
            }
        }
        self.host_events(None);
        self.core.end_poll(None);
        self.log_lobby_polls();
    }

    fn poll_postgame(&mut self) {
        let Some(mut sim) = self.postgame.take() else {
            return;
        };
        let (_, events) = self.core.poll_events(Some(&mut SimNet(&mut sim)), |_| {});
        for event in &events {
            self.note(event);
        }
        self.host_events(None);
        self.core.heartbeat(&mut SimNet(&mut sim));
        let kind = sim.net_postgame_system_commands();
        self.core
            .send_outgoing(&mut SimNet(&mut sim), Vec::new(), |c| {
                info!("net: sent {} in the postgame", c.command_type.name())
            });
        if kind != 0 && !self.forced_end_told {
            self.forced_end_told = true;
            info!("net: the forced end, kind {kind}, came in the postgame");
            if self.forward {
                self.session_events
                    .push(mandrake_session::net::NetEvent::ForcedEnd(kind));
            }
        }
        self.postgame = Some(sim);
        self.core.answer_barriers();
        self.log_lobby_polls();
    }

    pub(crate) fn force_postgame_end(&mut self, kind: i16) -> bool {
        let Some(sim) = self.postgame.as_mut() else {
            return false;
        };
        let queued = sim.force_network_endgame(kind);
        info!("net: the epilogue's forced end, kind {kind} (queued: {queued})");
        true
    }

    pub(crate) fn forwards(&self) -> bool {
        self.forward
    }

    fn log_lobby_polls(&mut self) {
        let end = Instant::now();
        self.stats.record_frame(end);
        if self.lobby_logged.is_some_and(|at| end - at < LOBBY_LOG) {
            return;
        }
        let first = self.lobby_logged.is_none();
        self.lobby_logged = Some(end);
        if first {
            return;
        }
        let (n, sum, most) = self.stats.take_frames();
        let occluded = match self.window_occluded {
            Some(true) => "yes",
            Some(false) => "no",
            None => "no window",
        };
        let pings = match self.core.endpoint.as_host_mut() {
            Some(host) => format!(
                "round trips (player, last, most, shown; ms) {:?}",
                host.take_round_trips()
            ),
            None => {
                let times = self.core.endpoint.take_pong_times();
                format!(
                    "pings answered by the socket in {:?} us, seen by this loop after {:?} us",
                    times.answered_us, times.seen_us
                )
            }
        };
        info!(
            "net: lobby: window hidden: {occluded}; polls {n}, {} us apart, at most {} us; \
             {pings}; latencies {:?}",
            sum.as_micros() / u128::from(n.max(1)),
            most.as_micros(),
            self.core.endpoint.joiner().latencies()
        );
    }

    fn note(&mut self, event: &Event) {
        match event {
            Event::BeginSync { barrier } => info!("net: barrier {barrier} begins"),
            Event::AllSynced { .. } | Event::HostLost => {}
            Event::PlayerLeft { id } => info!("net: player {id} left"),
            Event::Chat { from, chat } => info!(
                "net: chat from {from}: {}",
                String::from_utf8_lossy(&chat.text)
            ),
            Event::Ignored(_)
            | Event::Malformed(_)
            | Event::Undecoded(_)
            | Event::StreamError(_) => {
                warn!("net: {event:?}")
            }
            Event::Commands { .. } => {}
            other => tracing::debug!("net: {other:?}"),
        }
        if self.forward
            && let Some(e) = mandrake_session::net::NetEvent::from_endpoint(event)
        {
            self.session_events.push(e);
        }
    }

    pub(crate) fn film_header(&self) -> Vec<u8> {
        self.game
            .clone()
            .map(|g| mandrake_net::client::film(g, &[], 0, b"Network Game"))
            .unwrap_or_default()
    }

    pub(crate) fn map_loaded(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(rt) = self.host_runtime.as_mut() {
            rt.on_map_loaded();
        }
        self.core.map_loaded();
    }

    pub(crate) fn map_over(&mut self) {
        self.postgame = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.bot_driver = None;
            self.bot_sent_in_batch = false;
        }
        self.core.map_over();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(rt) = self.host_runtime.as_mut() {
            rt.on_map_over(&self.core);
        }
    }

    pub(crate) fn end_given_up(&self) -> bool {
        self.core.end_given_up()
    }

    pub(crate) fn poll(&mut self, sim: &mut Simulation) -> NetNews {
        let begun = Instant::now();
        let (local_id, in_flight, stamped_own) = (
            self.local_id,
            &mut self.stats.in_flight,
            &mut self.stats.stamped_own,
        );
        let (news, events) = self.core.poll_events(Some(&mut SimNet(sim)), |c| {
            if c.player == local_id
                && c.kind != mandrake_net::client::COMMAND_NULL
                && let Some(sent) = in_flight.pop_front()
            {
                stamped_own.push_back((c.tick.max(0) as u32, sent, Instant::now()));
            }
        });
        for event in &events {
            self.note(event);
        }
        self.host_events(Some(sim.current_tick));
        self.core.end_poll(Some(&mut SimNet(sim)));
        #[cfg(not(target_arch = "wasm32"))]
        if self.step_bots(sim) {
            self.poll_stamped_into_sim(sim);
        }
        sim.set_loaded_from_network_save(self.restore.is_some());
        self.stats.frame_cost += begun.elapsed();
        news
    }

    pub(crate) fn frame(
        &mut self,
        sim: &mut Simulation,
        speed: &mut GameSpeed,
        polls: u32,
    ) -> NetFrame {
        self.core.frame(
            &mut SimNet(sim),
            &mut Pace {
                speed,
                gate: &mut self.gate,
            },
            polls,
        )
    }

    pub(crate) fn after_batch(&mut self, sim: &mut Simulation, step: FrameStep) -> bool {
        let begun = Instant::now();
        sim.net_end_of_batch(step.requested);
        if sim.out_of_sync.len() > self.oos_reported {
            self.oos_reported = sim.out_of_sync.len();
            crate::crash_report::record_sim_stop(
                "out_of_sync",
                &format!(
                    "Myth II network game out of sync at tick {} ({} mismatch(es))",
                    sim.current_tick, self.oos_reported
                ),
                None,
            );
        }
        let forced = sim.net.as_ref().map_or(0, |n| n.forced_end);
        if forced != 0 && !self.forced_end_told {
            self.forced_end_told = true;
            info!(
                "net: the forced end, kind {forced}, ran at tick {}",
                sim.current_tick
            );
            if self.forward {
                self.session_events
                    .push(mandrake_session::net::NetEvent::ForcedEnd(forced));
            }
        }
        let over = sim.engine.game.flags & mandrake_sim::game_state::FLAG_GAME_OVER != 0;
        if over && !self.game_over_told {
            self.game_over_told = true;
            if self.forward {
                self.session_events
                    .push(mandrake_session::net::NetEvent::GameOver);
            }
        }
        if self.forward {
            self.tell_save_state(sim);
        }
        let tick = sim.current_tick;
        if self.restore.is_some() {
            self.restore_step(sim);
        } else if self.joining {
            self.ask_for_more(sim);
            self.core.endpoint.flush();
        } else {
            let mut orders = Vec::new();
            if let Some(o) = self.orders.as_mut() {
                for (kind, payload) in o.due(sim, self.local_id) {
                    orders.push(CommandPacket::parse(0, 0xff, kind, &payload));
                }
            }
            let in_flight = &mut self.stats.in_flight;
            self.core.send_outgoing(&mut SimNet(sim), orders, |c| {
                in_flight.push_back(Instant::now());
                info!("net: sent {} at tick {tick}", c.command_type.name());
            });
            #[cfg(not(target_arch = "wasm32"))]
            {
                if self.step_bots(sim) {
                    self.bot_sent_in_batch = true;
                }
                if std::mem::take(&mut self.bot_sent_in_batch) {
                    self.poll_stamped_into_sim(sim);
                }
            }
        }
        let frame = std::mem::take(&mut self.stats.frame_cost) + begun.elapsed();
        self.stats.cost_frames += 1;
        self.stats.cost_sum += frame;
        self.stats.cost_max = self.stats.cost_max.max(frame);
        let end = Instant::now();
        while let Some(&(at, sent, back)) = self.stats.stamped_own.front() {
            if at >= tick {
                break;
            }
            self.stats.stamped_own.pop_front();
            let (b, r) = ((back - sent).as_millis(), (end - sent).as_millis());
            self.stats.rtt_count += 1;
            self.stats.rtt_back_sum += b;
            self.stats.rtt_back_max = self.stats.rtt_back_max.max(b);
            self.stats.rtt_ran_sum += r;
            self.stats.rtt_ran_max = self.stats.rtt_ran_max.max(r);
        }
        self.stats.record_frame(end);
        if self.core.lead_log_due(tick) {
            let (mean, most) = self.stats.take_cost();
            let (n, bs, bm, rs, rm) = self.stats.take_rtt();
            let n1 = u128::from(n.max(1));
            let (fc, fs, fm) = self.stats.take_frames();
            info!(
                "net: LEAD tick {tick} horizon {} fill {} lead {} starvations {}; the polls: \
                 {mean} us a frame, at most {most} us; frames {fc}, {} us apart, at most {} us; \
                 own commands {n}: back in {} ms (at most {bm}), ran in {} ms (at most {rm})",
                sim.net_horizon().unwrap_or(0),
                u8::from(self.gate.fill),
                self.gate.lead,
                self.gate.starvations(),
                fs.as_micros() / u128::from(fc.max(1)),
                fm.as_micros(),
                bs / n1,
                rs / n1,
            );
            return true;
        }
        false
    }

    pub(crate) fn load_orders(&mut self, args: &Args) -> anyhow::Result<()> {
        if let Some(film) = &args.net_orders {
            self.orders = Some(orders::Orders::load(
                film,
                args.net_orders_host.as_deref(),
                self.is_host(),
            )?);
        }
        Ok(())
    }

    pub(crate) fn log_orders(&self) {
        if let Some(o) = &self.orders {
            info!(
                "net-orders: {} of ours sent, {} of the other side's written, all out: {}",
                o.ours,
                o.host,
                o.done()
            );
        }
    }

    pub(crate) fn leave(self) {
        self.core.endpoint.leave();
    }
}
