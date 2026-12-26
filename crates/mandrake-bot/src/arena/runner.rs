use std::collections::BTreeMap;
use std::path::Path;

use anyhow::anyhow;
use mandrake_common::FourCC;
use mandrake_m3_sim::M3Sim;
use mandrake_m3_sim::net_game::NetGame as M3NetGame;
use mandrake_m3_sim::statistics::M3_MAX_STAT_TEAMS;
use mandrake_net::game_kind::GameKind;
use mandrake_net::m3::M3_HOST_OBSERVER;
use mandrake_net::ours::BOT_MARK;
use mandrake_net::player_data::{
    M3_BUILD_NUMBER, M3_PLAYER_VERSION, PlayerData, TFL_BUILD_NUMBER, TFL_PLAYER_VERSION,
};
use mandrake_rec::writer::Recorder;
use mandrake_rec::{CommandPacket, WORLD_UNITS_PER_CELL};
use mandrake_sim::Simulation;
use mandrake_sim::engine_move::distance2d;
use mandrake_tfl_sim::TflSim;
use mandrake_tfl_sim::net_game::NetGame as TflNetGame;

use super::env::{ArenaBackend, ArenaEnvironment, M3ArenaEnv, Myth2ArenaEnv, TflArenaEnv};
use super::{ARENA_BOT_COLORS, ARENA_BOT_NAMES};
use crate::BotMatchRoster;
use crate::m3::M3WorldView;
use crate::micro::flight_tracking_key;
use crate::params::BotParams;
use crate::policy::TacticalPolicyNet;
use crate::roles::{
    is_explosive_projectile, is_high_damage_linear_projectile, is_projectile_extinguished_by_media,
};
use crate::terrain::{is_point_wet_for_explosives, sample_ground_z};
use crate::tfl::TflWorldView;
use crate::world::{BotWorldView, ProjectileFlightView};

#[derive(Debug, Clone)]
pub struct ArenaMatchSpec {
    pub map: FourCC,
    pub game_type: i16,
    pub seed: u32,
    pub max_ticks: u32,
    pub sides: Vec<BotParams>,
    pub record_film: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SideTelemetry {
    pub net_id: u8,
    pub player_index: i16,
    pub sim_team: i16,
    pub commands_sent: u32,
    pub enemy_damage_dealt: i32,
    pub own_friendly_fire_damage: i32,
    pub kills: i32,
    pub remaining_vitality: i32,
    pub flag_score: i32,
    pub media_sensitive_throws: u32,
    pub wet_dud_throws: u32,
    pub incoming_projectile_threats: u32,
    pub dodged_projectiles: u32,
}

#[derive(Debug, Clone)]
pub struct ArenaMatchOutcome {
    pub map: FourCC,
    pub game_type: i16,
    pub seed: u32,
    pub end_tick: u32,
    pub game_over: bool,
    pub winner_side: Option<usize>,
    pub out_of_sync: usize,
    pub stopped: Option<String>,
    pub sides: Vec<SideTelemetry>,
    pub film_bytes: Option<Vec<u8>>,
}

struct ActiveMediaThrow {
    side: usize,
    last_pos: (i32, i32),
    last_z: i32,
    touched_wet: bool,
}

struct ThreatenedUnitState {
    monster_idx: usize,
    start_pos: (i32, i32),
    prev_tick_hp: i32,
}

struct ActiveProjectileThreat {
    defender_side: usize,
    last_pos: (i32, i32),
    threat_radius: i32,
    units: Vec<ThreatenedUnitState>,
}

pub fn run_bot_match(game_dir: &Path, spec: &ArenaMatchSpec) -> anyhow::Result<ArenaMatchOutcome> {
    let env = ArenaEnvironment::load(game_dir, None, &[spec.map])?;
    run_bot_match_with_env(&env, spec)
}

pub fn run_bot_match_with_env(
    env: &ArenaEnvironment,
    spec: &ArenaMatchSpec,
) -> anyhow::Result<ArenaMatchOutcome> {
    run_bot_match_with_policies(env, spec, None)
}

pub fn run_bot_match_with_policies(
    env: &ArenaEnvironment,
    spec: &ArenaMatchSpec,
    side_policies: Option<&[TacticalPolicyNet]>,
) -> anyhow::Result<ArenaMatchOutcome> {
    match &env.backend {
        ArenaBackend::Myth2(m2) => run_myth2_bot_match(m2, spec, side_policies),
        ArenaBackend::Tfl(tfl) => run_tfl_bot_match(&env.game_dir, tfl, spec, side_policies),
        ArenaBackend::Myth3(m3) => run_m3_bot_match(m3, spec, side_policies),
    }
}

fn run_myth2_bot_match(
    env: &Myth2ArenaEnv,
    spec: &ArenaMatchSpec,
    side_policies: Option<&[TacticalPolicyNet]>,
) -> anyhow::Result<ArenaMatchOutcome> {
    let (game_data, _film_hdr, mut sim) = env.build_match_sim(spec)?;
    if spec.record_film {
        sim.recorded_commands = Some(Vec::new());
    }

    let bot_configs: Vec<(u8, BotParams, TacticalPolicyNet)> = spec
        .sides
        .iter()
        .enumerate()
        .map(|(idx, &params)| {
            let pol = side_policies
                .and_then(|p| p.get(idx).copied())
                .unwrap_or(TacticalPolicyNet::default_for(GameKind::Myth2));
            ((idx + 1) as u8, params, pol)
        })
        .collect();
    let mut roster =
        BotMatchRoster::from_sim_with_bot_policies(&sim, game_data.seed(), &bot_configs);

    let mut side_info: Vec<SideTelemetry> = roster
        .bots()
        .iter()
        .map(|bot| {
            let ident = bot
                .resolve_identity(&sim)
                .expect("arena bot net_id present in sim players");
            SideTelemetry {
                net_id: ident.net_id,
                player_index: ident.player_index,
                sim_team: ident.team,
                ..SideTelemetry::default()
            }
        })
        .collect();

    let mut active_media_throws: BTreeMap<i32, ActiveMediaThrow> = BTreeMap::new();
    let mut active_threats: BTreeMap<i32, ActiveProjectileThreat> = BTreeMap::new();

    let hard_tick_cap = spec.max_ticks.saturating_add(360);
    while !sim.engine.game.game_over
        && sim.engine_stop.is_none()
        && sim.current_tick < hard_tick_cap
    {
        let tick = sim.current_tick;
        for (bot_net_id, kind, payload) in roster.tick_wire(&sim) {
            if let Some(st) = side_info.iter_mut().find(|s| s.net_id == bot_net_id) {
                st.commands_sent += 1;
            }
            sim.queue_incoming_command(CommandPacket::parse(tick + 1, bot_net_id, kind, &payload));
        }
        sim.queue_incoming_command(CommandPacket::parse(tick + 1, 0, 0, &[]));

        observe_flights_before_step(
            &sim,
            &mut side_info,
            &mut active_media_throws,
            &mut active_threats,
        );

        sim.net_head(false);
        sim.step();
        sim.net_end_of_batch(1);
        for mut out_pkt in sim.take_outgoing_commands() {
            out_pkt.tick = sim.current_tick + 1;
            out_pkt.player_index = 0;
            sim.queue_incoming_command(out_pkt);
        }

        resolve_finished_flights_after_step(
            &sim,
            &mut side_info,
            &mut active_media_throws,
            &mut active_threats,
        );
    }

    populate_final_statistics(&sim, &mut side_info);
    let winner_side = determine_winner_side(&sim, spec.game_type, &side_info);

    let film_bytes = if spec.record_film {
        let commands = sim.recorded_commands.clone().unwrap_or_default();
        let mut recorder = Recorder::new(game_data, &[]);
        for pkt in &commands {
            recorder.record_packet(pkt);
        }
        let body = recorder.finish(sim.current_tick);
        let name = b"Bot Arena Match";
        Some(mandrake_rec::writer::film_file(
            name,
            mandrake_rec::writer::subgroup_for_name(name, &[]),
            &body,
        ))
    } else {
        None
    };

    Ok(ArenaMatchOutcome {
        map: spec.map,
        game_type: spec.game_type,
        seed: spec.seed,
        end_tick: sim.current_tick,
        game_over: sim.engine.game.game_over,
        winner_side,
        out_of_sync: sim.out_of_sync.len(),
        stopped: sim.engine_stop.as_ref().map(ToString::to_string),
        sides: side_info,
        film_bytes,
    })
}

fn run_tfl_bot_match(
    game_dir: &Path,
    env: &TflArenaEnv,
    spec: &ArenaMatchSpec,
    side_policies: Option<&[TacticalPolicyNet]>,
) -> anyhow::Result<ArenaMatchOutcome> {
    let pre = env
        .maps
        .get(&spec.map)
        .ok_or_else(|| anyhow!("TFL map {} was not preloaded", spec.map))?;
    anyhow::ensure!(
        spec.sides.len() >= 2 && spec.sides.len() <= ARENA_BOT_NAMES.len(),
        "arena match requires 2..=4 bot sides, got {}",
        spec.sides.len()
    );

    let mut desc = mandrake_session::net::tfl_host_description(
        &mandrake_session::Text(b"Bot Arena".to_vec()),
        &mandrake_session::Text::default(),
        env.data_words,
    );
    desc.parameters.mesh = pre.mesh_id.0;
    desc.parameters.game_type = spec.game_type;
    desc.parameters.time_limit = spec.max_ticks.clamp(120, 108_000) as i32;
    desc.parameters.max_players = 16;
    desc.parameters.options |= mandrake_common::game_options::HOST_OBSERVER;
    desc.parameters.planning_time = 0;
    desc.map_name = pre.map_name.clone();

    let mut players = Vec::with_capacity(spec.sides.len());
    for idx in 0..spec.sides.len() {
        let mut pl = PlayerData::new(
            ARENA_BOT_NAMES[idx],
            ARENA_BOT_NAMES[idx],
            ARENA_BOT_COLORS[idx],
        );
        pl.net_id = (idx + 1) as i32;
        pl.field_22 = BOT_MARK;
        pl.version = TFL_PLAYER_VERSION;
        pl.build = TFL_BUILD_NUMBER;
        players.push(pl);
    }

    let mut game = mandrake_net::tfl::new_game(&desc, &players, 0)
        .map_err(|e| anyhow!("building TFL new game on {}: {e:?}", spec.map))?;
    game.parameters.seed = spec.seed;
    let init_film = mandrake_session::tfl::film(&game, env.data_words, b"", 0, &[], &[]);
    let mut sim =
        TflSim::network_game_with_plugin(game_dir, env.plugin_path.as_deref(), &init_film)
            .map_err(|e| anyhow!("starting TFL sim on {}: {e}", spec.map))?;

    let bot_configs: Vec<(u8, BotParams, TacticalPolicyNet)> = spec
        .sides
        .iter()
        .enumerate()
        .map(|(idx, &params)| {
            let pol = side_policies
                .and_then(|p| p.get(idx).copied())
                .unwrap_or(TacticalPolicyNet::default_for(GameKind::Tfl));
            ((idx + 1) as u8, params, pol)
        })
        .collect();
    let init_view = TflWorldView::new(&sim);
    let mut roster = BotMatchRoster::from_world_view_with_bot_policies(
        &init_view,
        game.parameters.seed,
        &bot_configs,
    );

    let mut side_info: Vec<SideTelemetry> = roster
        .bots()
        .iter()
        .map(|bot| {
            let ident = bot
                .resolve_identity_view(&init_view)
                .expect("arena bot net_id present in TFL sim players");
            SideTelemetry {
                net_id: ident.net_id,
                player_index: ident.player_index,
                sim_team: ident.team,
                ..SideTelemetry::default()
            }
        })
        .collect();

    let mut net = TflNetGame::new(0, 0);
    let mut active_media_throws: BTreeMap<i32, ActiveMediaThrow> = BTreeMap::new();
    let mut active_threats: BTreeMap<i32, ActiveProjectileThreat> = BTreeMap::new();
    let mut stopped: Option<String> = None;

    let hard_tick_cap = spec.max_ticks.saturating_add(360);
    while !sim.game_over() && stopped.is_none() && sim.tick < hard_tick_cap {
        let tick = sim.tick;
        {
            let view = TflWorldView::new(&sim);
            for (bot_net_id, kind, payload) in roster.tick_view_wire(&view, &view) {
                if let Some(st) = side_info.iter_mut().find(|s| s.net_id == bot_net_id) {
                    st.commands_sent += 1;
                    net.queue_incoming_command(CommandPacket::parse(
                        tick + 1,
                        st.player_index as u8,
                        kind,
                        &payload,
                    ));
                }
            }
            observe_flights_before_step_view(
                &view,
                &mut side_info,
                &mut active_media_throws,
                &mut active_threats,
            );
        }
        net.queue_incoming_command(CommandPacket::parse(tick + 1, 0, 0, &[]));

        if let Err(stop) = net.body(&mut sim) {
            stopped = Some(stop.to_string());
            break;
        }

        let view_after = TflWorldView::new(&sim);
        resolve_finished_flights_after_step_view(
            &view_after,
            &mut side_info,
            &mut active_media_throws,
            &mut active_threats,
        );
    }

    populate_final_statistics_tfl(&sim, &mut side_info);
    let held_flag_team = TflWorldView::new(&sim)
        .objective_flag(0)
        .map(|f| f.holder_team);
    let winner_side = determine_winner_side_common(
        sim.game_over(),
        (sim.winning_team >= 0).then_some(sim.winning_team),
        held_flag_team,
        spec.game_type,
        &side_info,
    );

    let film_bytes = if spec.record_film {
        let ran: Vec<CommandPacket> = net
            .recorded
            .iter()
            .filter(|c| c.tick < sim.tick)
            .cloned()
            .collect();
        Some(mandrake_session::tfl::film(
            &game,
            env.data_words,
            b"Bot Arena Match",
            sim.tick,
            &[],
            &ran,
        ))
    } else {
        None
    };

    Ok(ArenaMatchOutcome {
        map: spec.map,
        game_type: spec.game_type,
        seed: spec.seed,
        end_tick: sim.tick,
        game_over: sim.game_over(),
        winner_side,
        out_of_sync: net.out_of_sync.len(),
        stopped,
        sides: side_info,
        film_bytes,
    })
}

fn run_m3_bot_match(
    env: &M3ArenaEnv,
    spec: &ArenaMatchSpec,
    side_policies: Option<&[TacticalPolicyNet]>,
) -> anyhow::Result<ArenaMatchOutcome> {
    let pre = env
        .maps
        .get(&spec.map)
        .ok_or_else(|| anyhow!("Myth III map {} was not preloaded", spec.map))?;
    anyhow::ensure!(
        spec.sides.len() >= 2 && spec.sides.len() <= ARENA_BOT_NAMES.len(),
        "arena match requires 2..=4 bot sides, got {}",
        spec.sides.len()
    );

    let mut desc = mandrake_session::net::m3_host_description(
        &mandrake_session::Text(b"Bot Arena".to_vec()),
        &mandrake_session::Text::default(),
        env.foundation_checksum,
        Some((pre.mesh_id, &pre.map_name)),
        env.plugins.clone(),
    );
    desc.parameters.game_type = spec.game_type;
    desc.parameters.time_limit = spec.max_ticks.clamp(120, 108_000) as i32;
    desc.parameters.max_players = 16;
    desc.parameters.options |= M3_HOST_OBSERVER;
    desc.parameters.planning_time = 0;

    let mut players = Vec::with_capacity(spec.sides.len() + 1);
    let mut server_player = PlayerData::new(b"Bot Arena", b"Bot Arena", [0; 8]);
    server_player.net_id = 0;
    server_player.field_22 = mandrake_net::ours::SERVER_MARK;
    players.push(server_player);
    for idx in 0..spec.sides.len() {
        let mut pl = PlayerData::new(
            ARENA_BOT_NAMES[idx],
            ARENA_BOT_NAMES[idx],
            ARENA_BOT_COLORS[idx],
        );
        pl.net_id = (idx + 1) as i32;
        pl.field_22 = BOT_MARK;
        pl.version = M3_PLAYER_VERSION;
        pl.build = M3_BUILD_NUMBER;
        players.push(pl);
    }

    let mut header = mandrake_net::m3::new_game(&desc, &players, 0)
        .map_err(|e| anyhow!("building Myth III new game on {}: {e:?}", spec.map))?;
    header.initial_seed = spec.seed;
    let mut sim = M3Sim::new_network(&env.archive, header.clone())
        .map_err(|e| anyhow!("starting Myth III sim on {}: {e}", spec.map))?;

    let bot_configs: Vec<(u8, BotParams, TacticalPolicyNet)> = spec
        .sides
        .iter()
        .enumerate()
        .map(|(idx, &params)| {
            let pol = side_policies
                .and_then(|p| p.get(idx).copied())
                .unwrap_or(TacticalPolicyNet::default_for(GameKind::Myth3));
            ((idx + 1) as u8, params, pol)
        })
        .collect();
    let init_view = M3WorldView::new(&sim);
    let mut roster = BotMatchRoster::from_world_view_with_bot_policies(
        &init_view,
        header.initial_seed,
        &bot_configs,
    );

    let mut side_info: Vec<SideTelemetry> = roster
        .bots()
        .iter()
        .map(|bot| {
            let ident = bot
                .resolve_identity_view(&init_view)
                .expect("arena bot net_id present in Myth III sim players");
            SideTelemetry {
                net_id: ident.net_id,
                player_index: ident.player_index,
                sim_team: ident.team,
                ..SideTelemetry::default()
            }
        })
        .collect();

    let mut net = M3NetGame::new(0, 0);
    let mut active_media_throws: BTreeMap<i32, ActiveMediaThrow> = BTreeMap::new();
    let mut active_threats: BTreeMap<i32, ActiveProjectileThreat> = BTreeMap::new();
    let mut stopped: Option<String> = None;

    let hard_tick_cap = spec.max_ticks.saturating_add(360);
    while !sim.game_over() && stopped.is_none() && sim.tick < hard_tick_cap {
        let tick = sim.tick;
        {
            let view = M3WorldView::new(&sim);
            for (bot_net_id, kind, payload) in roster.tick_view_wire(&view, &view) {
                if let Some(st) = side_info.iter_mut().find(|s| s.net_id == bot_net_id) {
                    st.commands_sent += 1;
                    net.queue_incoming_command(CommandPacket::parse(
                        tick + 1,
                        st.player_index as u8,
                        kind,
                        &payload,
                    ));
                }
            }
            observe_flights_before_step_view(
                &view,
                &mut side_info,
                &mut active_media_throws,
                &mut active_threats,
            );
        }
        net.queue_incoming_command(CommandPacket::parse(tick + 1, 0, 0, &[]));

        if let Err(stop) = net.body(&mut sim) {
            stopped = Some(stop.to_string());
            break;
        }

        let view_after = M3WorldView::new(&sim);
        resolve_finished_flights_after_step_view(
            &view_after,
            &mut side_info,
            &mut active_media_throws,
            &mut active_threats,
        );
    }

    populate_final_statistics_m3(&sim, &mut side_info);
    let held_flag_team = M3WorldView::new(&sim)
        .objective_flag(0)
        .map(|f| f.holder_team);
    let winner_side = determine_winner_side_common(
        sim.game_over(),
        sim.mp_state.winning_team,
        held_flag_team,
        spec.game_type,
        &side_info,
    );

    let film_bytes = if spec.record_film {
        let ran: Vec<CommandPacket> = net
            .recorded
            .iter()
            .filter(|c| c.tick < sim.tick)
            .cloned()
            .collect();
        mandrake_session::m3::film(&header, "Bot Arena Match", sim.tick, &ran).ok()
    } else {
        None
    };

    Ok(ArenaMatchOutcome {
        map: spec.map,
        game_type: spec.game_type,
        seed: spec.seed,
        end_tick: sim.tick,
        game_over: sim.game_over(),
        winner_side,
        out_of_sync: net.out_of_sync.len(),
        stopped,
        sides: side_info,
        film_bytes,
    })
}

fn observe_flights_before_step(
    sim: &Simulation,
    sides: &mut [SideTelemetry],
    active_media: &mut BTreeMap<i32, ActiveMediaThrow>,
    active_threats: &mut BTreeMap<i32, ActiveProjectileThreat>,
) {
    let world = &sim.engine;
    for threat in active_threats.values_mut() {
        for u in &mut threat.units {
            if let Some(m) = world.monsters.get(u.monster_idx) {
                u.prev_tick_hp = m.object.vitality.max(0);
            }
        }
    }

    for (slot, proj) in sim
        .combat
        .flight
        .flights
        .iter()
        .chain(world.projectile_records.iter())
        .enumerate()
    {
        let key = flight_tracking_key(proj.as_ref(), slot);
        let pos = (proj.object.x, proj.object.y);
        let z = proj.object.z;
        let wet_now = proj.object.shape_flags & 0x40 != 0;

        if let Some(mt) = active_media.get_mut(&key) {
            mt.last_pos = pos;
            mt.last_z = z;
            mt.touched_wet |= wet_now;
        } else if proj.owner_monster >= 0
            && let Some(owner_m) = world.monsters.get(proj.owner_monster as usize)
            && let Some(side_idx) = sides.iter().position(|s| s.sim_team == owner_m.team)
            && is_explosive_projectile(&world.catalog, proj.definition).is_some()
            && is_projectile_extinguished_by_media(&world.catalog, proj.definition)
        {
            sides[side_idx].media_sensitive_throws += 1;
            active_media.insert(
                key,
                ActiveMediaThrow {
                    side: side_idx,
                    last_pos: pos,
                    last_z: z,
                    touched_wet: wet_now,
                },
            );
        }

        if let Some(th) = active_threats.get_mut(&key) {
            th.last_pos = pos;
            continue;
        }

        if proj.object.vx == 0 && proj.object.vy == 0 {
            continue;
        }
        let blast = if let Some(b) = is_explosive_projectile(&world.catalog, proj.definition) {
            b.max(2 * WORLD_UNITS_PER_CELL)
        } else if is_high_damage_linear_projectile(&world.catalog, proj.definition) {
            WORLD_UNITS_PER_CELL + 256
        } else {
            continue;
        };

        let attacker_team = if proj.owner_monster >= 0 {
            world
                .monsters
                .get(proj.owner_monster as usize)
                .map_or(-1, |m| m.team)
        } else {
            -1
        };
        let gravity = world
            .catalog
            .flights
            .get(&proj.definition)
            .map_or(-2, |fd| i32::from(fd.physics.gravity));
        let aimed = estimate_ballistic_landing(world, proj.as_ref(), gravity);

        for (def_side, def_info) in sides.iter_mut().enumerate() {
            if def_info.sim_team == attacker_team || def_info.sim_team < 0 {
                continue;
            }
            let mut threatened_units = Vec::new();
            for (m_idx, m) in world.monsters.iter().enumerate() {
                if m.identifier == 0
                    || m.team != def_info.sim_team
                    || matches!(m.mode, 13 | 14)
                    || m.object.vitality <= 0
                {
                    continue;
                }
                if distance2d(m.position.0 - aimed.0, m.position.1 - aimed.1) <= blast {
                    threatened_units.push(ThreatenedUnitState {
                        monster_idx: m_idx,
                        start_pos: m.position,
                        prev_tick_hp: m.object.vitality.max(0),
                    });
                }
            }
            if !threatened_units.is_empty() {
                def_info.incoming_projectile_threats += 1;
                active_threats.insert(
                    key,
                    ActiveProjectileThreat {
                        defender_side: def_side,
                        last_pos: pos,
                        threat_radius: blast,
                        units: threatened_units,
                    },
                );
                break;
            }
        }
    }
}

fn resolve_finished_flights_after_step(
    sim: &Simulation,
    sides: &mut [SideTelemetry],
    active_media: &mut BTreeMap<i32, ActiveMediaThrow>,
    active_threats: &mut BTreeMap<i32, ActiveProjectileThreat>,
) {
    let world = &sim.engine;
    let mut still_alive = std::collections::BTreeSet::new();
    for (slot, proj) in sim
        .combat
        .flight
        .flights
        .iter()
        .chain(world.projectile_records.iter())
        .enumerate()
    {
        still_alive.insert(flight_tracking_key(proj.as_ref(), slot));
    }

    let finished_media: Vec<i32> = active_media
        .keys()
        .copied()
        .filter(|k| !still_alive.contains(k))
        .collect();
    for key in finished_media {
        if let Some(mt) = active_media.remove(&key) {
            let landed_in_media = is_point_wet_for_explosives(world, mt.last_pos)
                && mt.last_z <= sample_ground_z(world, mt.last_pos) + 128;
            if mt.touched_wet || landed_in_media {
                sides[mt.side].wet_dud_throws += 1;
            }
        }
    }

    let finished_threats: Vec<i32> = active_threats
        .keys()
        .copied()
        .filter(|k| !still_alive.contains(k))
        .collect();
    for key in finished_threats {
        let Some(th) = active_threats.remove(&key) else {
            continue;
        };
        let clear_dist = (th.threat_radius * 3) / 4;
        let mut any_displaced = false;
        let mut all_unscathed = true;
        for u in &th.units {
            let Some(m) = world.monsters.get(u.monster_idx) else {
                all_unscathed = false;
                break;
            };
            let hp_now = if matches!(m.mode, 13 | 14) {
                0
            } else {
                m.object.vitality.max(0)
            };
            if u.prev_tick_hp - hp_now >= 64 || hp_now <= 0 {
                all_unscathed = false;
                break;
            }
            let moved = distance2d(m.position.0 - u.start_pos.0, m.position.1 - u.start_pos.1);
            let from_impact =
                distance2d(m.position.0 - th.last_pos.0, m.position.1 - th.last_pos.1);
            if moved >= 256 && from_impact >= clear_dist {
                any_displaced = true;
            }
        }
        if all_unscathed && any_displaced {
            sides[th.defender_side].dodged_projectiles += 1;
        }
    }
}

fn estimate_ballistic_landing(
    world: &mandrake_sim::engine_rng::EngineWorld,
    proj: &mandrake_sim::projectiles::FlightProjectile,
    gravity: i32,
) -> (i32, i32) {
    let mut x = proj.object.x;
    let mut y = proj.object.y;
    let mut z = proj.object.z;
    let vx = i32::from(proj.object.vx);
    let vy = i32::from(proj.object.vy);
    let mut vz = i32::from(proj.object.vz);
    let g = if gravity == 0 { -2 } else { gravity };
    for _ in 0..60 {
        x = x.saturating_add(vx);
        y = y.saturating_add(vy);
        vz = vz.saturating_add(g);
        z = z.saturating_add(vz);
        if z <= sample_ground_z(world, (x, y)) {
            break;
        }
    }
    (x, y)
}

fn observe_flights_before_step_view<W: BotWorldView + ?Sized>(
    world: &W,
    sides: &mut [SideTelemetry],
    active_media: &mut BTreeMap<i32, ActiveMediaThrow>,
    active_threats: &mut BTreeMap<i32, ActiveProjectileThreat>,
) {
    for threat in active_threats.values_mut() {
        for u in &mut threat.units {
            if let Some(unit) = world.unit(u.monster_idx) {
                u.prev_tick_hp = unit.health.max(0);
            }
        }
    }

    for idx in 0..world.flight_count() {
        let Some(flight) = world.flight(idx) else {
            continue;
        };
        let key = flight.tracking_key;
        let pos = flight.position;
        let z = flight.z;
        let wet_now =
            world.is_point_wet_for_explosives(pos) && z <= world.sample_ground_z(pos) + 128;

        if let Some(mt) = active_media.get_mut(&key) {
            mt.last_pos = pos;
            mt.last_z = z;
            mt.touched_wet |= wet_now;
        } else if let Some(owner_team) = flight.owner_team
            && let Some(side_idx) = sides.iter().position(|s| s.sim_team == owner_team)
            && flight.explosive_blast_radius.is_some()
            && flight.media_extinguished
        {
            sides[side_idx].media_sensitive_throws += 1;
            active_media.insert(
                key,
                ActiveMediaThrow {
                    side: side_idx,
                    last_pos: pos,
                    last_z: z,
                    touched_wet: wet_now,
                },
            );
        }

        if let Some(th) = active_threats.get_mut(&key) {
            th.last_pos = pos;
            continue;
        }

        if flight.velocity.0 == 0 && flight.velocity.1 == 0 {
            continue;
        }
        let blast = if let Some(b) = flight.explosive_blast_radius {
            b.max(2 * WORLD_UNITS_PER_CELL)
        } else if flight.is_high_damage_linear {
            WORLD_UNITS_PER_CELL + 256
        } else {
            continue;
        };

        let attacker_team = flight.owner_team.unwrap_or(-1);
        let aimed = estimate_ballistic_landing_view(world, &flight);

        for (def_side, def_info) in sides.iter_mut().enumerate() {
            if def_info.sim_team == attacker_team || def_info.sim_team < 0 {
                continue;
            }
            let mut threatened_units = Vec::new();
            for m_idx in 0..world.unit_count() {
                let Some(u) = world.unit(m_idx) else {
                    continue;
                };
                if !u.alive || u.team != def_info.sim_team || u.health <= 0 {
                    continue;
                }
                if distance2d(u.position.0 - aimed.0, u.position.1 - aimed.1) <= blast {
                    threatened_units.push(ThreatenedUnitState {
                        monster_idx: m_idx,
                        start_pos: u.position,
                        prev_tick_hp: u.health.max(0),
                    });
                }
            }
            if !threatened_units.is_empty() {
                def_info.incoming_projectile_threats += 1;
                active_threats.insert(
                    key,
                    ActiveProjectileThreat {
                        defender_side: def_side,
                        last_pos: pos,
                        threat_radius: blast,
                        units: threatened_units,
                    },
                );
                break;
            }
        }
    }
}

fn resolve_finished_flights_after_step_view<W: BotWorldView + ?Sized>(
    world: &W,
    sides: &mut [SideTelemetry],
    active_media: &mut BTreeMap<i32, ActiveMediaThrow>,
    active_threats: &mut BTreeMap<i32, ActiveProjectileThreat>,
) {
    let mut still_alive = std::collections::BTreeSet::new();
    for idx in 0..world.flight_count() {
        if let Some(flight) = world.flight(idx) {
            still_alive.insert(flight.tracking_key);
        }
    }

    let finished_media: Vec<i32> = active_media
        .keys()
        .copied()
        .filter(|k| !still_alive.contains(k))
        .collect();
    for key in finished_media {
        if let Some(mt) = active_media.remove(&key) {
            let landed_in_media = world.is_point_wet_for_explosives(mt.last_pos)
                && mt.last_z <= world.sample_ground_z(mt.last_pos) + 128;
            if mt.touched_wet || landed_in_media {
                sides[mt.side].wet_dud_throws += 1;
            }
        }
    }

    let finished_threats: Vec<i32> = active_threats
        .keys()
        .copied()
        .filter(|k| !still_alive.contains(k))
        .collect();
    for key in finished_threats {
        let Some(th) = active_threats.remove(&key) else {
            continue;
        };
        let clear_dist = (th.threat_radius * 3) / 4;
        let mut any_displaced = false;
        let mut all_unscathed = true;
        for u in &th.units {
            let Some(unit) = world.unit(u.monster_idx) else {
                all_unscathed = false;
                break;
            };
            let hp_now = if unit.alive { unit.health.max(0) } else { 0 };
            if u.prev_tick_hp - hp_now >= 64 || hp_now <= 0 {
                all_unscathed = false;
                break;
            }
            let moved = distance2d(
                unit.position.0 - u.start_pos.0,
                unit.position.1 - u.start_pos.1,
            );
            let from_impact = distance2d(
                unit.position.0 - th.last_pos.0,
                unit.position.1 - th.last_pos.1,
            );
            if moved >= 256 && from_impact >= clear_dist {
                any_displaced = true;
            }
        }
        if all_unscathed && any_displaced {
            sides[th.defender_side].dodged_projectiles += 1;
        }
    }
}

fn estimate_ballistic_landing_view<W: BotWorldView + ?Sized>(
    world: &W,
    flight: &ProjectileFlightView,
) -> (i32, i32) {
    let mut x = flight.position.0;
    let mut y = flight.position.1;
    let mut z = flight.z;
    let vx = flight.velocity.0;
    let vy = flight.velocity.1;
    let mut vz = flight.velocity.2;
    let g = if flight.gravity == 0 {
        -2
    } else {
        flight.gravity
    };
    for _ in 0..60 {
        x = x.saturating_add(vx);
        y = y.saturating_add(vy);
        vz = vz.saturating_add(g);
        z = z.saturating_add(vz);
        if z <= world.sample_ground_z((x, y)) {
            break;
        }
    }
    (x, y)
}

fn populate_final_statistics_tfl(sim: &TflSim, sides: &mut [SideTelemetry]) {
    let player_teams: Vec<(i16, i16)> =
        sides.iter().map(|s| (s.player_index, s.sim_team)).collect();
    let view = TflWorldView::new(sim);
    for st in sides.iter_mut() {
        let mut dmg = 0i32;
        let mut kills = 0i32;
        let mut ff = 0i32;
        if let Ok(p_idx) = usize::try_from(st.player_index)
            && let Some(row) = sim.statistics.totals.rows.get(p_idx)
        {
            for vic_p in 0..16usize {
                let d = row[vic_p];
                let k = row[16 + vic_p];
                let same_team = vic_p == p_idx
                    || player_teams
                        .iter()
                        .any(|&(pi, tm)| pi == vic_p as i16 && tm == st.sim_team);
                if same_team {
                    ff = ff.saturating_add(d);
                } else {
                    dmg = dmg.saturating_add(d);
                    kills = kills.saturating_add(k);
                }
            }
        }
        if let Some(tr) = sim.statistics.teams.iter().find(|r| r.team == st.sim_team) {
            dmg = dmg.max(tr.damage);
            kills = kills.max(tr.kills);
        }
        st.enemy_damage_dealt = dmg;
        st.kills = kills;
        st.own_friendly_fire_damage = ff;
        if let Ok(t_idx) = usize::try_from(st.sim_team)
            && let Some(td) = sim.statistics.team_data.get(t_idx)
        {
            st.flag_score = td.flag_time.max(i32::from(td.score));
        }
        st.remaining_vitality = (0..view.unit_count())
            .filter_map(|i| view.unit(i))
            .filter(|u| u.alive && u.team == st.sim_team && u.health > 0)
            .map(|u| u.health)
            .sum();
    }
}

fn populate_final_statistics_m3(sim: &M3Sim, sides: &mut [SideTelemetry]) {
    let view = M3WorldView::new(sim);
    for st in sides.iter_mut() {
        let mut dmg = 0i32;
        let mut kills = 0i32;
        let mut ff = 0i32;
        if let Ok(att) = usize::try_from(st.sim_team)
            && att < M3_MAX_STAT_TEAMS
        {
            for vic in 0..M3_MAX_STAT_TEAMS {
                if vic == att {
                    ff = ff.saturating_add(sim.statistics.totals.damage[att][att]);
                } else {
                    dmg = dmg.saturating_add(sim.statistics.totals.damage[att][vic]);
                    kills = kills.saturating_add(sim.statistics.totals.kills[att][vic]);
                }
            }
        }
        if let Some(tr) = sim
            .mp_state
            .team_rankings
            .iter()
            .find(|r| r.team == st.sim_team)
        {
            dmg = dmg.max(tr.damage_dealt as i32);
            kills = kills.max(tr.kills as i32);
        }
        st.enemy_damage_dealt = dmg;
        st.kills = kills;
        st.own_friendly_fire_damage = ff;
        if let Some(tm) = sim.mp_state.teams.iter().find(|t| t.team == st.sim_team) {
            st.flag_score = tm.flag_time.max(tm.score);
        }
        st.remaining_vitality = (0..view.unit_count())
            .filter_map(|i| view.unit(i))
            .filter(|u| u.alive && u.team == st.sim_team && u.health > 0)
            .map(|u| u.health)
            .sum();
    }
}

fn populate_final_statistics(sim: &Simulation, sides: &mut [SideTelemetry]) {
    let world = &sim.engine;
    let stats = &world.statistics;
    let active_sample = usize::try_from(stats.sample)
        .ok()
        .and_then(|idx| stats.samples.get(idx));

    for st in sides.iter_mut() {
        if let Ok(t_idx) = usize::try_from(st.sim_team) {
            let mut dmg = stats.totals.teams.get(t_idx).map_or(0, |t| t.damage);
            let mut kills = stats.totals.teams.get(t_idx).map_or(0, |t| t.kills);
            if let Some(cur) = active_sample.and_then(|s| s.teams.get(t_idx)) {
                dmg = dmg.saturating_add(cur.damage);
                kills = kills.saturating_add(cur.kills);
            }
            if let Some(tr) = stats.team_rankings.iter().find(|r| r.team == st.sim_team) {
                dmg = dmg.max(tr.damage_dealt);
                kills = kills.max(tr.kills);
            }
            st.enemy_damage_dealt = dmg;
            st.kills = kills;
            if let Some(ts) = stats.team_scores.get(t_idx) {
                st.flag_score = ts.flag_time.max(i32::from(ts.score));
            }
        }
        if let Ok(p_idx) = usize::try_from(st.player_index) {
            let mut ff = stats.totals.players.get(p_idx).map_or(0, |p| p.own_damage);
            if let Some(cur) = active_sample.and_then(|s| s.players.get(p_idx)) {
                ff = ff.saturating_add(cur.own_damage);
            }
            st.own_friendly_fire_damage = ff;
        }
        st.remaining_vitality = world
            .monsters
            .iter()
            .filter(|m| {
                m.identifier != 0
                    && m.team == st.sim_team
                    && !matches!(m.mode, 13 | 14)
                    && m.object.vitality > 0
            })
            .map(|m| m.object.vitality)
            .sum();
    }
}

fn determine_winner_side(
    sim: &Simulation,
    game_type: i16,
    sides: &[SideTelemetry],
) -> Option<usize> {
    let held_flag_team = sim
        .engine
        .flag_data
        .records
        .iter()
        .flatten()
        .next()
        .map(|f| f.team);
    determine_winner_side_common(
        sim.engine.game.game_over,
        (sim.engine.game.winner >= 0).then_some(sim.engine.game.winner),
        held_flag_team,
        game_type,
        sides,
    )
}

pub(crate) fn determine_winner_side_common(
    game_over: bool,
    winning_team: Option<i16>,
    held_flag_team: Option<i16>,
    game_type: i16,
    sides: &[SideTelemetry],
) -> Option<usize> {
    if game_over
        && let Some(wt) = winning_team
        && wt >= 0
    {
        return sides.iter().position(|s| s.sim_team == wt);
    }
    if sides.len() != 2 {
        return None;
    }
    let a = &sides[0];
    let b = &sides[1];
    if a.remaining_vitality > 0 && b.remaining_vitality == 0 {
        return Some(0);
    }
    if b.remaining_vitality > 0 && a.remaining_vitality == 0 {
        return Some(1);
    }
    match game_type {
        9 => {
            if a.flag_score > b.flag_score + 30 {
                Some(0)
            } else if b.flag_score > a.flag_score + 30 {
                Some(1)
            } else {
                None
            }
        }
        2 => {
            let held_team = held_flag_team.unwrap_or(-1);
            sides.iter().position(|s| s.sim_team == held_team)
        }
        _ => {
            let score_a = i64::from(a.enemy_damage_dealt) - i64::from(a.own_friendly_fire_damage)
                + i64::from(a.remaining_vitality) / 2;
            let score_b = i64::from(b.enemy_damage_dealt) - i64::from(b.own_friendly_fire_damage)
                + i64::from(b.remaining_vitality) / 2;
            if score_a > score_b + 150 {
                Some(0)
            } else if score_b > score_a + 150 {
                Some(1)
            } else {
                None
            }
        }
    }
}
