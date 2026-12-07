use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::anyhow;
use mandrake_common::FourCC;
use mandrake_common::game_options::{CARRY_VETERANS, COOPERATIVE, VETERANS};
use mandrake_m3_sim::net_game::NetGame;
use mandrake_m3_sim::{M3GameOutcomeKind, M3Sim};
use mandrake_net::endpoint::{Endpoint, Event, HostEvent};
use mandrake_net::game_description::GameDescription;
use mandrake_net::game_kind::GameKind;
use mandrake_net::ours::Ours;
use mandrake_net::player_data::until_nul;
use mandrake_rec::m3::{M3Recording, M3RecordingHeader};
use mandrake_rec::{CommandPacket, TickCommands};
use mandrake_session::net_game::{NetLoop, NetNews, NetSim, PollClock, log_host_event};
use mandrake_tag::TagArchive;
use tracing::{info, warn};

use crate::game::{FRAME, GameResult, Next, Postgame, Server, alone, log_event, run_postgame};
use crate::owner::Owner;

pub(crate) fn check_description_with_name(
    game_dir: &Path,
    foundation_checksum: u32,
    d: &GameDescription,
) -> Result<Vec<u8>, String> {
    mandrake_net::lobby::check_as(GameKind::Myth3, d).map_err(|e| format!("{e:?}"))?;
    mandrake_net::m3::check_data(d, foundation_checksum).map_err(|m| {
        String::from_utf8_lossy(&mandrake_session::net::m3_data_text(m).0).into_owned()
    })?;
    if !(0..mandrake_session::m3::M3_GAME_TYPE_COUNT as i16).contains(&d.parameters.game_type) {
        return Err(format!(
            "invalid Myth III game type {}",
            d.parameters.game_type
        ));
    }
    let mut plugins = d.plugins.clone();
    plugins.remove_gameplay_versions();
    let names: Vec<String> = plugins
        .0
        .iter()
        .map(|p| String::from_utf8_lossy(until_nul(&p.name)).into_owned())
        .collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let files = mandrake_tag::m3::m3_tag_files_with_plugins(game_dir, &refs);
    if !files.missing_plugins.is_empty() {
        return Err(format!(
            "the plugins {:?} aren't on the server",
            files.missing_plugins
        ));
    }
    if !plugins.0.is_empty() {
        let installed = mandrake_tag::m3::m3_installed_plugins(game_dir);
        let mismatched: Vec<String> = plugins
            .0
            .iter()
            .zip(&names)
            .filter_map(|(req, name)| {
                let found = installed.iter().find(|p| p.matches_name(name))?;
                let actual = u32::from_be_bytes(found.header.checksum);
                (req.checksum != 0 && actual != req.checksum)
                    .then(|| format!("{name} ({:#010x})", req.checksum))
            })
            .collect();
        if !mismatched.is_empty() {
            return Err(format!(
                "the server's plugins {mismatched:?} have other checksums"
            ));
        }
    }
    let archive = mandrake_tag::m3::open_m3_tag_files(game_dir, &files, false)
        .map_err(|e| format!("cannot open Myth III tags: {e}"))?;
    let mesh = FourCC::new(d.parameters.mesh);
    let header = mandrake_session::m3::level_header(&archive, mesh)
        .ok_or_else(|| format!("the map {mesh} isn't on the server"))?;
    Ok(mandrake_session::m3::level_name(&archive, mesh, &header))
}

pub fn check_description(
    game_dir: &Path,
    foundation_checksum: u32,
    d: &GameDescription,
) -> Result<(), String> {
    check_description_with_name(game_dir, foundation_checksum, d).map(|_| ())
}

pub fn mesh_name(game_dir: &Path, mesh: FourCC) -> Option<Vec<u8>> {
    let archive = mandrake_tag::m3::open_m3_tags(game_dir).ok()?;
    let header = mandrake_session::m3::level_header(&archive, mesh)?;
    Some(mandrake_session::m3::level_name(&archive, mesh, &header))
}

fn next_level_with_name(archive: &TagArchive, mesh: FourCC) -> Option<(FourCC, Vec<u8>)> {
    let header = mandrake_session::m3::level_header(archive, mesh)?;
    let next = header.next_mesh.filter(|&n| n != mesh)?;
    let next_header = mandrake_session::m3::level_header(archive, next)?;
    Some((
        next,
        mandrake_session::m3::level_name(archive, next, &next_header),
    ))
}

pub fn film(
    header: &M3RecordingHeader,
    name: &str,
    end_tick: u32,
    commands: &[CommandPacket],
) -> anyhow::Result<Vec<u8>> {
    let mut out_header = header.clone();
    out_header.name = name.to_owned();
    out_header.version = 3;
    out_header.mode = 1;
    out_header.end_tick = end_tick;
    let rec = M3Recording {
        header: out_header,
        tick_commands: TickCommands::group(commands),
    };
    rec.to_bytes()
        .map_err(|e| anyhow!("encode Myth III film: {e}"))
}

struct Incoming<'a> {
    net: &'a mut NetGame,
    tick: u32,
}

impl NetSim for Incoming<'_> {
    fn current_tick(&self) -> u32 {
        self.tick
    }
    fn net_horizon(&self) -> Option<u32> {
        Some(self.net.horizon)
    }
    fn queue_incoming_command(&mut self, packet: CommandPacket) {
        self.net.queue_incoming_command(packet);
    }
    fn take_outgoing_commands(&mut self) -> Vec<CommandPacket> {
        self.net.take_outgoing_commands()
    }
    fn update_head(&mut self, _filling: bool) {}
    fn net_game_speed(&self) -> Option<i16> {
        None
    }
    fn ticks_stopped(&self) -> bool {
        false
    }
    fn net_body_may_run(&mut self) -> bool {
        true
    }
}

fn poll_into(
    core: &mut NetLoop,
    net: &mut NetGame,
    tick: u32,
    host_events: &mut Vec<HostEvent>,
) -> (NetNews, Vec<Event>) {
    let mut sim = Incoming { net, tick };
    let (news, events) = core.poll_events(Some(&mut sim), |_| {});
    if let Some(host) = core.endpoint.as_host_mut() {
        host_events.extend(host.take_events());
    }
    core.end_poll(Some(&mut sim));
    core.send_outgoing(&mut sim, Vec::new(), |_| {});
    (news, events)
}

struct M3Net {
    core: NetLoop,
    net: NetGame,
    host_events: Vec<HostEvent>,
}

impl M3Net {
    fn host(&mut self) -> &mut mandrake_net::endpoint::Host {
        self.core.endpoint.as_host_mut().expect("a host")
    }

    fn poll(&mut self, tick: u32) -> NetNews {
        let (news, events) = poll_into(&mut self.core, &mut self.net, tick, &mut self.host_events);
        log_events(&events);
        news
    }
}

struct M3Postgame<'a> {
    play: &'a mut M3Net,
    tick: u32,
}

impl Postgame for M3Postgame<'_> {
    fn poll(&mut self) -> Vec<HostEvent> {
        self.play.poll(self.tick);
        std::mem::take(&mut self.play.host_events)
    }

    fn endpoint(&self) -> &Endpoint {
        &self.play.core.endpoint
    }

    fn endpoint_mut(&mut self) -> &mut Endpoint {
        &mut self.play.core.endpoint
    }
}

impl Server {
    pub(crate) fn play_m3(
        &mut self,
        endpoint: Endpoint,
        clock: Instant,
        mut game: M3RecordingHeader,
        owner: &mut Owner,
    ) -> anyhow::Result<(GameResult, Next)> {
        let mut play = M3Net {
            core: NetLoop::new(endpoint, Box::new(move || clock.elapsed()), "game"),
            net: NetGame::new(0, self.m3_sync_counter),
            host_events: Vec::new(),
        };
        play.core.begin_map();
        let names: Vec<String> = game.players.iter().map(|p| p.name.clone()).collect();
        info!(
            "game: Myth III, map {}, seed {:#x}, players {names:?}",
            game.mesh_tag_id, game.initial_seed
        );
        let carry_vets = (game.game_options_flags & CARRY_VETERANS) != 0
            && (game.game_options_flags & VETERANS) != 0;
        if carry_vets {
            game.monster_initializers = self.m3_veterans.clone();
        } else {
            game.monster_initializers.clear();
        }
        let plugin_names: Vec<&str> = game
            .active_plugins
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        let loading = Instant::now();
        let archive =
            match mandrake_tag::m3::open_m3_tags_with_plugins(&self.game_dir, &plugin_names, false)
            {
                Ok(a) => a,
                Err(e) => {
                    let why = format!("cannot open Myth III tags: {e}");
                    warn!("game: the start is refused, every player is dropped: {why}");
                    play.core.endpoint.leave();
                    return Ok((GameResult::refused(why), Next::Leave));
                }
            };
        let mut sim = match M3Sim::new_network(&archive, game.clone()) {
            Ok(sim) => sim,
            Err(stop) => {
                let why = format!("the Myth III map doesn't load: {stop}");
                warn!("game: the start is refused, every player is dropped: {why}");
                play.core.endpoint.leave();
                return Ok((GameResult::refused(why), Next::Leave));
            }
        };
        info!(
            "game: the map is loaded in {} ms ({} veterans carried)",
            loading.elapsed().as_millis(),
            game.monster_initializers.len()
        );
        let mut next_mesh: Option<(FourCC, Vec<u8>)> = None;
        play.core.map_loaded();
        let mut polls_clock = PollClock::new(play.core.elapsed());
        let mut film_path: Option<PathBuf> = None;
        let mut written = false;
        let mut stopped: Option<String> = None;
        let mut owner_left = false;
        loop {
            let begun = Instant::now();
            let polls = if play.core.started && !written && stopped.is_none() {
                polls_clock.polls(play.core.elapsed())
            } else {
                0
            };
            let tick = sim.tick;
            let mut seen = None;
            let step = if polls > 0 {
                let (core, events) = (&mut play.core, &mut play.host_events);
                play.net
                    .frame(&mut sim, polls.min(i16::MAX as u32) as i16, false, |n| {
                        seen = Some(poll_into(core, n, tick, events));
                    })
            } else {
                Ok(None)
            };
            if let Err(stop) = step {
                warn!(
                    "game: the Myth III sim stopped at tick {}: {stop}",
                    sim.tick
                );
                stopped = Some(stop.to_string());
            }
            if self.stop_at_tick.is_some_and(|t| sim.tick >= t) && stopped.is_none() {
                stopped = Some(format!("stopped at tick {}", sim.tick));
            }
            let news = match seen {
                Some((news, events)) => {
                    log_events(&events);
                    news
                }
                None => play.poll(tick),
            };
            if news.started {
                info!("game: begins");
                polls_clock = PollClock::new(play.core.elapsed());
            }
            for e in std::mem::take(&mut play.host_events) {
                match e {
                    HostEvent::PlayerLeft { id, .. } => {
                        let was_owner = owner.left(id);
                        log_host_event("", &e, Some(sim.tick));
                        if was_owner {
                            owner_left = true;
                        }
                    }
                    HostEvent::Ours {
                        from,
                        ours: Ours::ForceEnd { kind },
                    } => {
                        warn!("game: player {from}'s forced end, kind {kind}: Myth III has none");
                        play.host().chat_as_to(
                            crate::owner::SERVER_NAME,
                            mandrake_net::lobby::ChatTo::Player(u16::from(from)),
                            b"A Myth III game has no Rehost or Restart.",
                        );
                    }
                    other => log_host_event("", &other, Some(sim.tick)),
                }
            }
            if sim.tick != tick {
                for drop in sim.take_drop_events() {
                    info!(
                        "game: tick {}: DROP_PLAYER {} ({})",
                        drop.tick,
                        drop.player,
                        names
                            .get(usize::from(drop.player))
                            .map_or("", String::as_str)
                    );
                }
                for chat in play.net.take_chats() {
                    info!("game: tick {}: chat from player {}", chat.tick, chat.player);
                }
                let _ = play.net.take_sketches();
                let _ = sim.take_alliance_events();
                let _ = sim.take_owner_changes();
            }
            let abandon = (stopped.is_some() || owner_left) && !sim.game_over();
            let deserted = play.core.started && !written && alone(&play.core.endpoint);
            if (sim.game_over() || abandon || deserted) && !written {
                written = true;
                if deserted {
                    info!(
                        "game: every player has left at tick {}: the game ends",
                        sim.tick
                    );
                }
                if sim.game_over() {
                    let cooperative = (game.game_options_flags & COOPERATIVE) != 0;
                    if cooperative {
                        let victory = sim
                            .map_actions
                            .game_outcome
                            .is_some_and(|o| o.kind == M3GameOutcomeKind::Victory);
                        self.m3_veterans = sim.map_end_veterans(victory);
                        if victory {
                            next_mesh = next_level_with_name(&archive, game.mesh_tag_id);
                        }
                    } else {
                        self.m3_veterans = sim.build_veterans();
                    }
                    info!("game: {} veterans kept", self.m3_veterans.len());
                } else {
                    self.m3_veterans.clear();
                }
                film_path = self.write_m3_film(&game, &play.net.recorded, sim.tick);
                play.core.map_over();
            }
            let result = |play: &M3Net, sim: &M3Sim, film: &Option<PathBuf>| GameResult {
                film: film.clone(),
                end_tick: sim.tick,
                out_of_sync: play.net.out_of_sync.len(),
                owner_left,
                stopped: stopped.clone(),
            };
            if abandon || (written && alone(&play.core.endpoint) && !play.core.ended) {
                if owner_left {
                    info!(
                        "game: the owner left at tick {}: the server leaves and the game ends for everyone",
                        sim.tick
                    );
                } else if stopped.is_some() {
                    warn!("game: the server leaves: the game ends for everyone");
                }
                self.log_m3_done(&play, &sim);
                let r = result(&play, &sim, &film_path);
                self.m3_sync_counter = play.net.sync_counter();
                play.core.endpoint.leave();
                return Ok((r, Next::Leave));
            }
            if play.core.ended || (written && play.core.end_given_up()) {
                self.log_m3_done(&play, &sim);
                let r = result(&play, &sim, &film_path);
                self.m3_sync_counter = play.net.sync_counter();
                let more = self.max_games.is_none_or(|n| self.games < n);
                let restart = run_postgame(
                    &mut M3Postgame {
                        play: &mut play,
                        tick: sim.tick,
                    },
                    owner,
                    owner_left,
                    more,
                    self.games,
                    self.autohost_restart,
                );
                if restart {
                    if let Some((mesh, name)) = next_mesh {
                        let host = play.host();
                        let mut d = host.lobby().description().clone();
                        d.parameters.mesh = mesh.0;
                        d.map_name = name;
                        info!("game: the next level is {mesh}");
                        host.set_description(d);
                    }
                    let table: Vec<mandrake_rec::header::MonsterInitializer> =
                        self.m3_veterans.iter().cloned().map(Into::into).collect();
                    let vets = mandrake_rec::writer::initializer_block(&table);
                    return Ok((
                        r,
                        Next::Lobby {
                            endpoint: play.core.endpoint,
                            vets,
                            start_now: false,
                        },
                    ));
                }
                play.core.endpoint.leave();
                return Ok((r, Next::Leave));
            }
            if let Some(rest) = FRAME.checked_sub(begun.elapsed()) {
                play.core.endpoint.wait(rest);
            }
        }
    }

    fn log_m3_done(&self, play: &M3Net, sim: &M3Sim) {
        info!(
            "game: done at tick {}: {} commands received, {} sent, {} SYNCs checked, {} out of sync",
            sim.tick,
            play.core.received,
            play.core.sent,
            play.net.syncs_checked,
            play.net.out_of_sync.len()
        );
        for o in &play.net.out_of_sync {
            warn!("game: OUT OF SYNC at tick {}: {}", o.tick, o.line_text());
        }
    }

    fn write_m3_film(
        &self,
        header: &M3RecordingHeader,
        recorded: &[CommandPacket],
        end_tick: u32,
    ) -> Option<PathBuf> {
        let ran: Vec<CommandPacket> = recorded
            .iter()
            .filter(|c| c.tick < end_tick)
            .cloned()
            .collect();
        let name = format!("Server Game {}", self.games);
        match film(header, &name, end_tick, &ran) {
            Ok(data) => self.save_film("m3rec", &data, end_tick, ran.len()),
            Err(e) => {
                warn!("game: could not encode Myth III film: {e}");
                None
            }
        }
    }
}

fn log_events(events: &[Event]) {
    for e in events {
        if !matches!(e, Event::Commands { .. } | Event::AllSynced { .. }) {
            log_event(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandrake_net::game_description::PluginList;
    use mandrake_net::m3::M3_HOST_OBSERVER;
    use mandrake_net::player_data::PlayerData;

    #[test]
    fn film_of_no_commands_round_trips_as_v3_recording() {
        let mut d = mandrake_session::net::m3_host_description(
            &mandrake_session::Text(b"M3".to_vec()),
            &mandrake_session::Text::default(),
            0x1234_5678,
            None,
            PluginList::default(),
        );
        d.parameters.options |= M3_HOST_OBSERVER;
        let mut server = PlayerData::new(b"Server", b"Server", [0; 8]);
        server.net_id = 0;
        let mut a = PlayerData::new(b"alpha", b"A", [0; 8]);
        a.net_id = 1;
        let mut b = PlayerData::new(b"beta", b"B", [0; 8]);
        b.net_id = 2;
        let header = mandrake_net::m3::new_game(&d, &[server, a, b], 0).unwrap();
        let bytes = film(&header, "Server Game 1", 300, &[]).unwrap();
        let parsed = M3Recording::from_bytes(&bytes).unwrap();
        assert_eq!(parsed.header.version, 3);
        assert_eq!(parsed.header.mode, 1);
        assert_eq!(parsed.header.end_tick, 300);
        assert_eq!(parsed.header.mesh_tag_id, FourCC(*b"20ca"));
        assert_eq!(parsed.header.players.len(), 3);
        let obs = parsed
            .header
            .players
            .iter()
            .find(|p| p.net_id == 0)
            .unwrap();
        assert!(obs.is_observer());
    }
}
