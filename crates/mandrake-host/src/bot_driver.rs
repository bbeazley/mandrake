use std::path::{Path, PathBuf};

use mandrake_bot::{
    BotDifficulty, BotMatchRoster, BotOverrides, M3WorldView, Myth2WorldView, TflWorldView,
    resolve_bot_overrides,
};
use mandrake_common::FourCC;
use mandrake_m3_sim::M3Sim;
use mandrake_net::endpoint::{Endpoint, Host};
use mandrake_net::game_kind::GameKind;
use mandrake_rec::Recording;
use mandrake_rec::m3::M3RecordingHeader;
use mandrake_rec::tfl::TflNewGame;
use mandrake_rec::writer::NewGameData;
use mandrake_sim::Simulation;
use mandrake_tag::engine_tag_files;
use mandrake_tfl_sim::TflSim;

pub struct HostBotDriver {
    roster: BotMatchRoster,
    next_bot_tick: u32,
}

impl HostBotDriver {
    pub fn from_myth2(
        sim: &Simulation,
        game: &NewGameData,
        game_dir: &Path,
        bot_ids: &[u8],
        difficulty: BotDifficulty,
        explicit_params: Option<&Path>,
        explicit_policy: Option<&Path>,
    ) -> Self {
        let overrides = if bot_ids.is_empty() {
            BotOverrides::default()
        } else {
            let header = mandrake_net::client::film(game.clone(), &[], 0, b"Network Game");
            let (mesh_id, plugin_paths) = match Recording::from_bytes(&header) {
                Ok(rec) => {
                    let plugins: Vec<&str> = rec
                        .header
                        .active_plugins
                        .iter()
                        .filter(|p| !mandrake_m3_in_m2::is_m3_virtual_url(&p.url))
                        .map(|p| p.name.as_str())
                        .collect();
                    let paths = if plugins.is_empty() {
                        Vec::new()
                    } else {
                        let base_len = engine_tag_files(game_dir, &[]).paths.len();
                        engine_tag_files(game_dir, &plugins)
                            .paths
                            .into_iter()
                            .skip(base_len)
                            .collect()
                    };
                    (rec.header.mesh_tag_id, paths)
                }
                Err(_) => (FourCC::new([0; 4]), Vec::new()),
            };
            resolve_bot_overrides(
                game_dir,
                mesh_id,
                &plugin_paths,
                explicit_params,
                explicit_policy,
            )
        };
        let roster = BotMatchRoster::from_world_view_with_overrides(
            &Myth2WorldView::new(sim),
            game.seed(),
            bot_ids,
            GameKind::Myth2,
            difficulty,
            &overrides,
        );
        Self {
            roster,
            next_bot_tick: 0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_myth2_with_paths(
        sim: &Simulation,
        seed: u32,
        mesh_id: FourCC,
        game_dir: &Path,
        plugin_paths: &[PathBuf],
        bot_ids: &[u8],
        difficulty: BotDifficulty,
        explicit_params: Option<&Path>,
        explicit_policy: Option<&Path>,
    ) -> Self {
        let overrides = if bot_ids.is_empty() {
            BotOverrides::default()
        } else {
            resolve_bot_overrides(
                game_dir,
                mesh_id,
                plugin_paths,
                explicit_params,
                explicit_policy,
            )
        };
        let roster = BotMatchRoster::from_world_view_with_overrides(
            &Myth2WorldView::new(sim),
            seed,
            bot_ids,
            GameKind::Myth2,
            difficulty,
            &overrides,
        );
        Self {
            roster,
            next_bot_tick: 0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_tfl(
        sim: &TflSim,
        game: &TflNewGame,
        game_dir: &Path,
        plugin_path: Option<&Path>,
        bot_ids: &[u8],
        difficulty: BotDifficulty,
        explicit_params: Option<&Path>,
        explicit_policy: Option<&Path>,
    ) -> Self {
        let overrides = if bot_ids.is_empty() {
            BotOverrides::default()
        } else {
            let plugin_paths: Vec<PathBuf> =
                plugin_path.map(Path::to_path_buf).into_iter().collect();
            resolve_bot_overrides(
                game_dir,
                game.parameters.mesh,
                &plugin_paths,
                explicit_params,
                explicit_policy,
            )
        };
        let roster = BotMatchRoster::from_world_view_with_overrides(
            &TflWorldView::new(sim),
            game.parameters.seed,
            bot_ids,
            GameKind::Tfl,
            difficulty,
            &overrides,
        );
        Self {
            roster,
            next_bot_tick: 0,
        }
    }

    pub fn from_m3(
        sim: &M3Sim,
        header: &M3RecordingHeader,
        game_dir: &Path,
        bot_ids: &[u8],
        difficulty: BotDifficulty,
        explicit_params: Option<&Path>,
        explicit_policy: Option<&Path>,
    ) -> Self {
        let overrides = if bot_ids.is_empty() {
            BotOverrides::default()
        } else {
            let plugin_names: Vec<&str> = header
                .active_plugins
                .iter()
                .map(|p| p.name.as_str())
                .collect();
            let plugin_paths: Vec<PathBuf> = if plugin_names.is_empty() {
                Vec::new()
            } else {
                let base_len = mandrake_tag::m3::m3_tag_files(game_dir).len();
                mandrake_tag::m3::m3_tag_files_with_plugins(game_dir, &plugin_names)
                    .paths
                    .into_iter()
                    .skip(base_len)
                    .collect()
            };
            resolve_bot_overrides(
                game_dir,
                header.mesh_tag_id,
                &plugin_paths,
                explicit_params,
                explicit_policy,
            )
        };
        let roster = BotMatchRoster::from_world_view_with_overrides(
            &M3WorldView::new(sim),
            header.initial_seed,
            bot_ids,
            GameKind::Myth3,
            difficulty,
            &overrides,
        );
        Self {
            roster,
            next_bot_tick: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.roster.is_empty()
    }

    pub fn len(&self) -> usize {
        self.roster.len()
    }

    pub fn next_bot_tick(&self) -> u32 {
        self.next_bot_tick
    }

    pub fn roster(&self) -> &BotMatchRoster {
        &self.roster
    }

    pub fn roster_mut(&mut self) -> &mut BotMatchRoster {
        &mut self.roster
    }

    pub fn step_myth2_on_host(&mut self, sim: &Simulation, host: &mut Host) -> bool {
        if self.roster.is_empty()
            || sim.ticks_stopped()
            || sim.engine.game.game_over
            || sim.engine_stop.is_some()
            || sim.current_tick < self.next_bot_tick
        {
            return false;
        }
        self.next_bot_tick = sim.current_tick + 1;
        let mut sent = false;
        for (bot_net_id, kind, payload) in self.roster.tick_wire(sim) {
            sent |= host.send_bot_command(bot_net_id, kind, payload);
        }
        sent
    }

    pub fn step_myth2(&mut self, sim: &Simulation, endpoint: &mut Endpoint) -> bool {
        let Some(host) = endpoint.as_host_mut() else {
            return false;
        };
        let sent = self.step_myth2_on_host(sim, host);
        if sent {
            endpoint.flush();
        }
        sent
    }

    pub fn step_tfl_on_host(&mut self, sim: &TflSim, host: &mut Host) -> bool {
        if self.roster.is_empty() || sim.game_over() || sim.tick < self.next_bot_tick {
            return false;
        }
        self.next_bot_tick = sim.tick + 1;
        let view = TflWorldView::new(sim);
        let mut sent = false;
        for (bot_net_id, kind, payload) in self.roster.tick_view_wire(&view, &view) {
            sent |= host.send_bot_command(bot_net_id, kind, payload);
        }
        sent
    }

    pub fn step_tfl(&mut self, sim: &TflSim, endpoint: &mut Endpoint) -> bool {
        let Some(host) = endpoint.as_host_mut() else {
            return false;
        };
        let sent = self.step_tfl_on_host(sim, host);
        if sent {
            endpoint.flush();
        }
        sent
    }

    pub fn step_m3_on_host(&mut self, sim: &M3Sim, host: &mut Host) -> bool {
        if self.roster.is_empty() || sim.game_over() || sim.tick < self.next_bot_tick {
            return false;
        }
        self.next_bot_tick = sim.tick + 1;
        let view = M3WorldView::new(sim);
        let mut sent = false;
        for (bot_net_id, kind, payload) in self.roster.tick_view_wire(&view, &view) {
            sent |= host.send_bot_command(bot_net_id, kind, payload);
        }
        sent
    }

    pub fn step_m3(&mut self, sim: &M3Sim, endpoint: &mut Endpoint) -> bool {
        let Some(host) = endpoint.as_host_mut() else {
            return false;
        };
        let sent = self.step_m3_on_host(sim, host);
        if sent {
            endpoint.flush();
        }
        sent
    }
}
