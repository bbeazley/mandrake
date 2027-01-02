use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Context;
use mandrake_common::FourCC;
use mandrake_common::game_options::{CARRY_VETERANS, VETERANS};
use mandrake_host::HostBotDriver;
use mandrake_net::endpoint::{Endpoint, Event};
use mandrake_net::game_kind::GameKind;
use mandrake_net::player_data::PlayerData;
use mandrake_net::spectator::SpectatorPluginRef;
use mandrake_net::tfl::DataChecksums;
use mandrake_rec::CommandPacket;
use mandrake_rec::tfl::TflNewGame;
use mandrake_session::net_game::NetNews;
use mandrake_tag::TagArchive;
use mandrake_tfl_sim::TflSim;
use mandrake_tfl_sim::net_game::NetGame;
use tracing::{info, warn};

pub use mandrake_host::capacity::tfl_map_army_slots as map_army_slots;
pub use mandrake_session::lobby_validation::{
    check_tfl_description as check_description,
    check_tfl_description_with_name as check_description_with_name,
    resolve_tfl_plugin_for_checksum as resolve_plugin_for_checksum,
};
pub use mandrake_session::tfl::film;

use crate::match_loop::{
    DedicatedGameDriver, MatchNet, NetQueue, RestartState, SyncSummary, run_match_loop,
};
use crate::owner::Owner;
use crate::server::{GameResult, Next, Server, alone};

fn load_level(tags: &TagArchive, mesh: FourCC) -> Option<mandrake_session::tfl::TflLevelHeader> {
    let e = tags.find_tag_by_id(FourCC::new(*b"mesh"), mesh)?;
    let data = tags.get_tag_data(e).ok()?;
    mandrake_session::tfl::TflLevelHeader::from_mesh(&data)
}

pub fn mesh_name(game_dir: &Path, mesh: FourCC) -> Option<Vec<u8>> {
    mesh_name_with_plugin(game_dir, None, mesh)
}

pub fn mesh_name_with_plugin(
    game_dir: &Path,
    plugin_path: Option<&Path>,
    mesh: FourCC,
) -> Option<Vec<u8>> {
    let tags = mandrake_tag::tag_files::open_tfl_tags_with_plugin(game_dir, plugin_path).ok()?;
    let header = load_level(&tags, mesh)?;
    Some(mandrake_session::tfl::level_name(&tags, mesh, &header))
}

pub fn next_level(game_dir: &Path, mesh: FourCC, end_code: i16) -> Option<FourCC> {
    let tags = mandrake_tag::tag_files::open_tfl_tags(game_dir).ok()?;
    let header = load_level(&tags, mesh)?;
    match end_code {
        1 => header.next,
        2 => header.alternative,
        _ => None,
    }
    .filter(|&n| n != mesh)
}

fn next_level_with_name_with_plugin(
    game_dir: &Path,
    plugin_path: Option<&Path>,
    mesh: FourCC,
    end_code: i16,
) -> Option<(FourCC, Option<Vec<u8>>)> {
    let tags = mandrake_tag::tag_files::open_tfl_tags_with_plugin(game_dir, plugin_path).ok()?;
    let header = load_level(&tags, mesh)?;
    let next = match end_code {
        1 => header.next,
        2 => header.alternative,
        _ => None,
    }
    .filter(|&n| n != mesh)?;
    let name = load_level(&tags, next).map(|h| mandrake_session::tfl::level_name(&tags, next, &h));
    Some((next, name))
}

impl NetQueue for NetGame {
    fn horizon(&self) -> u32 {
        self.horizon
    }

    fn queue_incoming_command(&mut self, packet: CommandPacket) {
        NetGame::queue_incoming_command(self, packet);
    }

    fn take_outgoing_commands(&mut self) -> Vec<CommandPacket> {
        NetGame::take_outgoing_commands(self)
    }
}

struct TflDriver {
    sim: TflSim,
    net: NetGame,
    game: TflNewGame,
    lobby_players: Vec<PlayerData>,
    words: DataChecksums,
    names: Vec<String>,
    veterans: Vec<u8>,
    plugin_path: Option<PathBuf>,
    next_mesh: Option<(FourCC, Option<Vec<u8>>)>,
    dropped: Vec<usize>,
    bot_driver: HostBotDriver,
}

impl DedicatedGameDriver for TflDriver {
    fn game_label(&self) -> &'static str {
        "TFL"
    }

    fn tick(&self) -> u32 {
        self.sim.tick
    }

    fn game_over(&self) -> bool {
        self.sim.game_over()
    }

    fn step_frame(
        &mut self,
        net: &mut MatchNet,
        polls: i16,
    ) -> Result<Option<(NetNews, Vec<Event>)>, String> {
        let tick = self.sim.tick;
        let mut seen = None;
        self.net
            .frame(&mut self.sim, polls, false, |q| {
                seen = Some(net.poll_queue(q, tick));
            })
            .map_err(|stop| stop.to_string())?;
        Ok(seen)
    }

    fn poll(&mut self, net: &mut MatchNet) -> NetNews {
        net.poll_and_log(&mut self.net, self.sim.tick)
    }

    fn on_tick_advanced(&mut self) {
        for p in self.sim.dropped_players() {
            if !self.dropped.contains(&p) {
                self.dropped.push(p);
                info!(
                    "game: tick {}: DROP_PLAYER {p} ({})",
                    self.sim.tick,
                    self.names.get(p).map_or("", String::as_str)
                );
            }
        }
        for chat in self.net.take_chats() {
            info!(
                "game: tick {}: chat from player {}",
                self.sim.tick, chat.player
            );
        }
    }

    fn step_bots(
        &mut self,
        net: &mut MatchNet,
        stop_at_tick: Option<u32>,
        room_stopped: bool,
    ) -> bool {
        if self.bot_driver.is_empty()
            || !net.core.started
            || room_stopped
            || alone(&net.core.endpoint)
            || stop_at_tick.is_some_and(|t| self.sim.tick >= t)
        {
            return false;
        }
        self.bot_driver.step_tfl(&self.sim, &mut net.core.endpoint)
    }

    fn on_match_end(&mut self, server: &mut Server, game_over: bool) -> Option<PathBuf> {
        let carry_vets = (self.game.parameters.options & CARRY_VETERANS) != 0
            && (self.game.parameters.options & VETERANS) != 0;
        if game_over && carry_vets {
            server.tfl_survivors = match self.sim.map_end_initializers() {
                Ok(v) => v,
                Err(stop) => {
                    warn!("game: the survivors weren't kept: {stop}");
                    Vec::new()
                }
            };
            info!("game: {} survivors kept", server.tfl_survivors.len());
            let mesh = self.game.parameters.mesh;
            self.next_mesh = next_level_with_name_with_plugin(
                &server.game_dir,
                self.plugin_path.as_deref(),
                mesh,
                self.sim.map_actions.game.end_reason,
            );
        } else {
            server.tfl_survivors.clear();
        }
        let film = server.write_tfl_film(
            &self.game,
            self.words,
            &self.veterans,
            &self.net.recorded,
            self.sim.tick,
        );
        if let Some(meta) = &mut server.metaserver {
            meta.on_tfl_game_end(&self.sim, &self.game, &self.lobby_players, &self.dropped);
        }
        film
    }

    fn sync_summary(&self) -> SyncSummary {
        SyncSummary {
            syncs_checked: self.net.syncs_checked,
            out_of_sync: self
                .net
                .out_of_sync
                .iter()
                .map(|o| (o.tick, o.line_text()))
                .collect(),
        }
    }

    fn save_sync_counter(&self, server: &mut Server) {
        server.tfl_sync_counter = self.net.sync_counter();
    }

    fn prepare_restart(&mut self, _server: &Server) -> RestartState {
        RestartState {
            next_mesh: self.next_mesh.take(),
            vets: Vec::new(),
        }
    }
}

impl Server {
    pub(crate) fn play_tfl(
        &mut self,
        endpoint: Endpoint,
        clock: Instant,
        game: TflNewGame,
        lobby_players: Vec<PlayerData>,
        owner: &mut Owner,
    ) -> anyhow::Result<(GameResult, Next)> {
        let description = endpoint
            .joiner()
            .description()
            .cloned()
            .context("no game description at the start")?;
        let words = mandrake_net::tfl::film_checksums(&description);
        let mut net = MatchNet::new_with_spectator(
            endpoint,
            clock,
            self.spectator.as_ref().map(|h| h.feed()),
        );
        net.core.begin_map();
        let names: Vec<String> = game.players.iter().map(|p| p.name.clone()).collect();
        info!(
            "game: TFL, map {}, seed {:#x}, the players {names:?} (the server in none)",
            game.parameters.mesh, game.parameters.seed
        );
        let carry_vets = (game.parameters.options & CARRY_VETERANS) != 0
            && (game.parameters.options & VETERANS) != 0;
        if !carry_vets {
            self.tfl_survivors.clear();
        }
        let carried = if carry_vets {
            mandrake_tfl_sim::statistics::encode_monster_initializers(&self.tfl_survivors)
        } else {
            Vec::new()
        };
        self.record_last_players(&net.core.endpoint);
        let plugin_path = match resolve_plugin_for_checksum(
            &self.game_dir,
            self.config.tfl_data_words[1],
            description.field_230,
        ) {
            Ok(path) => path,
            Err(why) => {
                warn!("game: the start is refused, every player is dropped: {why}");
                net.core.endpoint.leave();
                return Ok((GameResult::refused(why), Next::Leave));
            }
        };
        let loading = Instant::now();
        let set_up = TflSim::network_game_with_plugin(
            &self.game_dir,
            plugin_path.as_deref(),
            &film(&game, words, b"", 0, &carried, &[]),
        );
        let sim = match set_up {
            Ok(sim) => sim,
            Err(stop) => {
                let why = format!("the TFL map doesn't load: {stop}");
                warn!("game: the start is refused, every player is dropped: {why}");
                net.core.endpoint.leave();
                return Ok((GameResult::refused(why), Next::Leave));
            }
        };
        info!(
            "game: the map is loaded in {} ms",
            loading.elapsed().as_millis()
        );
        // The film's block carries the previous game's survivors before map setup flags any as taken.
        let veterans = carried;
        let taken = sim.monster_initializers().iter().filter(|v| v.used).count();
        info!(
            "game: {} veterans carried, {taken} taken",
            sim.monster_initializers().len()
        );
        if let Some(meta) = &mut self.metaserver {
            meta.on_tfl_sim_loaded(&sim, &game, &lobby_players);
        }
        if let Some(hub) = &self.spectator {
            let new_game_data = film(&game, words, b"", 0, &veterans, &[]);
            let plugins = plugin_path
                .as_deref()
                .map(|p| {
                    vec![SpectatorPluginRef {
                        checksum: description.field_230,
                        name: p
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                        url: String::new(),
                    }]
                })
                .unwrap_or_default();
            hub.begin_match(GameKind::Tfl, new_game_data, veterans.clone(), plugins);
        }
        let bot_ids = net.host().bot_ids();
        let bot_driver = HostBotDriver::from_tfl(
            &sim,
            &game,
            &self.game_dir,
            plugin_path.as_deref(),
            &bot_ids,
            self.bot_difficulty,
            self.config.bot_params.as_deref(),
            self.config.bot_policy.as_deref(),
        );
        let driver = TflDriver {
            sim,
            net: NetGame::new(0, self.tfl_sync_counter),
            game,
            lobby_players,
            words,
            names,
            veterans,
            plugin_path,
            next_mesh: None,
            dropped: Vec::new(),
            bot_driver,
        };
        run_match_loop(self, net, driver, owner)
    }

    fn write_tfl_film(
        &self,
        game: &TflNewGame,
        words: DataChecksums,
        veterans: &[u8],
        recorded: &[CommandPacket],
        end_tick: u32,
    ) -> Option<PathBuf> {
        let ran: Vec<CommandPacket> = recorded
            .iter()
            .filter(|c| c.tick < end_tick)
            .cloned()
            .collect();
        let name = self.film_name();
        let data = film(game, words, name.as_bytes(), end_tick, veterans, &ran);
        self.save_film("tflrec", &data, end_tick, ran.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_film_of_no_commands_reads_back_with_its_players_and_words() {
        let d = mandrake_session::net::tfl_host_description(
            &mandrake_session::Text(b"TFL".to_vec()),
            &mandrake_session::Text::default(),
            crate::config::DEFAULT_TFL_DATA_WORDS,
        );
        let mut a = mandrake_net::player_data::PlayerData::new(b"alpha", b"A", [0; 8]);
        a.net_id = 1;
        let mut b = mandrake_net::player_data::PlayerData::new(b"beta", b"B", [0; 8]);
        b.net_id = 2;
        let game = mandrake_net::tfl::new_game(&d, &[a, b], 0).unwrap();
        let words = mandrake_net::tfl::film_checksums(&d);
        let bytes = film(&game, words, b"Server Game 1", 300, &[], &[]);
        let rec = mandrake_rec::tfl::TflRecording::from_bytes(&bytes).unwrap();
        assert_eq!(rec.header.new_game(), game);
        assert_eq!(rec.header.checksums, words);
    }

    #[test]
    fn play_tfl_without_carry_veterans_clears_stale_survivors() {
        use crate::config::Config;
        use mandrake_net::endpoint::HostMode;
        use std::net::{Ipv4Addr, SocketAddr};

        let cfg = Config::parse(
            "game = \"tfl\"\ndata_dir = \"/tmp/nonexistent-tfl\"\n",
            Path::new("/"),
        )
        .unwrap();
        let mut server = Server::new_with_prepared_dir_for_test(cfg);
        server
            .tfl_survivors
            .push(mandrake_tfl_sim::MonsterInitializer {
                used: false,
                player: 0,
                unit: FourCC::new(*b"warr"),
                mons: FourCC::new(*b"warr"),
                experience: 7,
                field_11: 0,
                permutation: 3,
                field_13: 0,
                name: b"Vet".to_vec(),
            });
        let mut ep = Endpoint::host_at_with_mode(
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            server.options(),
            HostMode::tfl(server.config.tfl_wire),
            0,
        )
        .unwrap();
        let _ = ep.poll(0);
        let mut a = mandrake_net::player_data::PlayerData::new(b"alpha", b"A", [0; 8]);
        a.net_id = 1;
        let mut d = server.description.clone();
        d.parameters.options &= !(VETERANS | CARRY_VETERANS);
        let game = mandrake_net::tfl::new_game(&d, &[a], 0).unwrap();
        let mut owner = Owner::default();
        let (_res, next) = server
            .play_tfl(ep, Instant::now(), game, Vec::new(), &mut owner)
            .unwrap();
        assert!(matches!(next, Next::Leave));
        assert!(
            server.tfl_survivors.is_empty(),
            "starting a TFL match without CARRY_VETERANS must clear stale survivors"
        );
    }
}
