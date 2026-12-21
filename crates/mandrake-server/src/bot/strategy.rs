use std::collections::BTreeMap;

use mandrake_rec::{CommandPacket, WORLD_UNITS_PER_CELL};
use mandrake_sim::Simulation;
use mandrake_sim::engine_move::{arctangent, distance2d};
use mandrake_sim::formations::FormationDefinition;

use crate::bot::commands::{
    FORMATION_LONG_LINE, FORMATION_LOOSE_LINE, FORMATION_SHORT_LINE, FORMATION_STAGGERED_LINE,
    encode_movement,
};
use crate::bot::micro::MicroMemoryState;
use crate::bot::params::BotParams;
use crate::bot::policy::{
    MacroAction, PolicyEvaluation, TacticalPolicyNet, extract_policy_features,
    has_active_objective_flag,
};
use crate::bot::rng::BotRng;
use crate::bot::roles::{
    RoleCache, UnitRole, is_enemy_perceivable, is_friendly_controllable, monster_combat_value,
};
use crate::bot::terrain::{InfluenceGrid, MediaDepth, TerrainGrid};

pub const GAME_TYPE_BODY_COUNT: i16 = 0;
pub const GAME_TYPE_LAST_MAN_ON_THE_HILL: i16 = 2;
pub const GAME_TYPE_KING_OF_THE_HILL: i16 = 9;

pub const KOTH_CAPTURE_RADIUS: i32 = 0x0800;
pub const LMOTH_CAPTURE_RADIUS: i32 = 0x0a00;
pub const LMOTH_ENDGAME_TICKS: i32 = 2_250;
pub const MOVE_HYSTERESIS_WU: i32 = 2 * WORLD_UNITS_PER_CELL;

const CLUSTER_MERGE_RADIUS_WU: i32 = 8 * WORLD_UNITS_PER_CELL;
const MAX_ADVANCE_STEP_WU: i32 = 16 * WORLD_UNITS_PER_CELL;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameModeKind {
    BodyCount,
    KingOfTheHill,
    LastManOnTheHill,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrategicPosture {
    Advance {
        target_pos: (i32, i32),
    },
    FlankAttack {
        center_goal: (i32, i32),
        flank_goal: (i32, i32),
        scout_goal: Option<(i32, i32)>,
        threat_pos: (i32, i32),
    },
    PokeAndScreen {
        perch_pos: (i32, i32),
        screen_pos: (i32, i32),
        threat_pos: (i32, i32),
    },
    HoldHighGround {
        anchor_pos: (i32, i32),
        threat_pos: (i32, i32),
    },
    ControlHill {
        hill_pos: (i32, i32),
        capture_radius: i32,
        threat_pos: (i32, i32),
    },
    StageOutsideHill {
        hill_pos: (i32, i32),
        stage_pos: (i32, i32),
        capture_radius: i32,
    },
    CommitHill {
        hill_pos: (i32, i32),
        capture_radius: i32,
        threat_pos: (i32, i32),
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngagementTrade {
    pub army_delta: i32,
    pub ranged_delta: i32,
    pub uphill_penalty: i32,
    pub wet_penalty: i32,
    pub choke_penalty: i32,
    pub net_score: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnemyCluster {
    pub team: i16,
    pub center: (i32, i32),
    pub combat_value: i32,
    pub members: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrategicPlan {
    pub mode: GameModeKind,
    pub posture: StrategicPosture,
    pub our_value: i32,
    pub total_enemy_value: i32,
    pub active_enemy_teams: usize,
    pub learned_macro: Option<MacroAction>,
    pub recommended_formation: Option<i16>,
    pub updated_tick: u32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SquadOrderMemory {
    pub last_goal: Option<(i32, i32)>,
    pub last_facing: u16,
    pub last_tick: u32,
    pub unit_count: usize,
}

#[derive(Debug, Clone, Default)]
pub struct SquadMemoryState {
    pub vanguard: SquadOrderMemory,
    pub vanguard_flank: SquadOrderMemory,
    pub vanguard_scout: SquadOrderMemory,
    pub ranged: SquadOrderMemory,
    pub artillery: SquadOrderMemory,
    pub detonator: SquadOrderMemory,
}

pub struct WorldSnapshot {
    pub army_center: (i32, i32),
    pub our_value: i32,
    pub our_ranged_value: i32,
    pub our_max_range_wu: i32,
    pub enemy_ranged_value: i32,
    pub enemy_max_range_wu: i32,
    pub enemy_aoe_positions: Vec<(i32, i32)>,
    pub friendly_vanguard: Vec<usize>,
    pub friendly_ranged: Vec<usize>,
    pub friendly_artillery: Vec<usize>,
    pub friendly_healers: Vec<usize>,
    pub friendly_detonators: Vec<usize>,
    pub friendly_points: Vec<((i32, i32), i32)>,
    pub enemy_points: Vec<((i32, i32), i32)>,
    pub enemy_by_team: BTreeMap<i16, i32>,
    pub enemy_clusters: Vec<EnemyCluster>,
}

pub fn build_world_snapshot(
    sim: &Simulation,
    roles: &mut RoleCache,
    bot_player_index: i16,
    bot_team: i16,
) -> WorldSnapshot {
    let world = &sim.engine;
    let mut friendly_vanguard = Vec::new();
    let mut friendly_ranged = Vec::new();
    let mut friendly_artillery = Vec::new();
    let mut friendly_healers = Vec::new();
    let mut friendly_detonators = Vec::new();
    let mut friendly_points = Vec::new();
    let mut enemy_points = Vec::new();
    let mut enemy_aoe_positions = Vec::new();
    let mut enemy_by_team: BTreeMap<i16, i32> = BTreeMap::new();
    let mut raw_enemies: Vec<(usize, i16, (i32, i32), i32)> = Vec::new();

    let mut sum_x = 0i64;
    let mut sum_y = 0i64;
    let mut count_core = 0i64;
    let mut all_sum_x = 0i64;
    let mut all_sum_y = 0i64;
    let mut all_count = 0i64;
    let mut our_value = 0i32;
    let mut our_ranged_value = 0i32;
    let mut our_max_range_wu = 0i32;
    let mut enemy_ranged_value = 0i32;
    let mut enemy_max_range_wu = 0i32;

    for idx in 0..world.monsters.len() {
        if is_friendly_controllable(world, idx, bot_player_index, bot_team) {
            let profile = roles.monster_profile(world, idx);
            let m = &world.monsters[idx];
            let val = monster_combat_value(m, &profile);
            our_value = our_value.saturating_add(val);
            friendly_points.push((m.position, val));
            all_sum_x += i64::from(m.position.0);
            all_sum_y += i64::from(m.position.1);
            all_count += 1;

            if profile.role != UnitRole::Detonator {
                sum_x += i64::from(m.position.0);
                sum_y += i64::from(m.position.1);
                count_core += 1;
            }
            if matches!(
                profile.role,
                UnitRole::RangedDirect | UnitRole::ExplosiveArtillery
            ) {
                our_ranged_value = our_ranged_value.saturating_add(val);
                our_max_range_wu = our_max_range_wu.max(profile.max_range);
            }

            match profile.role {
                UnitRole::MeleeVanguard => friendly_vanguard.push(idx),
                UnitRole::RangedDirect => friendly_ranged.push(idx),
                UnitRole::ExplosiveArtillery => friendly_artillery.push(idx),
                UnitRole::HealerSupport => friendly_healers.push(idx),
                UnitRole::Detonator => friendly_detonators.push(idx),
            }
        } else if is_enemy_perceivable(world, idx, bot_team) {
            let profile = roles.monster_profile(world, idx);
            let m = &world.monsters[idx];
            let val = monster_combat_value(m, &profile);
            enemy_points.push((m.position, val));
            if matches!(
                profile.role,
                UnitRole::RangedDirect | UnitRole::ExplosiveArtillery
            ) {
                enemy_ranged_value = enemy_ranged_value.saturating_add(val);
                enemy_max_range_wu = enemy_max_range_wu.max(profile.max_range);
            }
            if matches!(
                profile.role,
                UnitRole::ExplosiveArtillery | UnitRole::Detonator
            ) {
                enemy_aoe_positions.push(m.position);
            }
            *enemy_by_team.entry(m.team).or_insert(0) += val;
            raw_enemies.push((idx, m.team, m.position, val));
        }
    }

    let army_center = if count_core > 0 {
        ((sum_x / count_core) as i32, (sum_y / count_core) as i32)
    } else if all_count > 0 {
        (
            (all_sum_x / all_count) as i32,
            (all_sum_y / all_count) as i32,
        )
    } else {
        map_center(sim)
    };

    let enemy_clusters = cluster_enemies(&raw_enemies);

    WorldSnapshot {
        army_center,
        our_value,
        our_ranged_value,
        our_max_range_wu,
        enemy_ranged_value,
        enemy_max_range_wu,
        enemy_aoe_positions,
        friendly_vanguard,
        friendly_ranged,
        friendly_artillery,
        friendly_healers,
        friendly_detonators,
        friendly_points,
        enemy_points,
        enemy_by_team,
        enemy_clusters,
    }
}

pub fn estimate_engagement_trade(
    our_center: (i32, i32),
    target_pos: (i32, i32),
    target_enemy_value: i32,
    snapshot: &WorldSnapshot,
    terrain: &TerrainGrid,
    params: &BotParams,
) -> EngagementTrade {
    let army_delta = snapshot.our_value.saturating_sub(target_enemy_value);
    let base_ranged_delta = ((i64::from(snapshot.our_ranged_value - snapshot.enemy_ranged_value)
        * i64::from(params.trade_ranged_advantage_weight))
        / 100) as i32;
    let range_bonus = if snapshot.our_ranged_value > 0
        && snapshot.our_max_range_wu > snapshot.enemy_max_range_wu + WORLD_UNITS_PER_CELL
    {
        params.trade_ranged_advantage_weight
    } else {
        0
    };
    let ranged_delta = base_ranged_delta.saturating_add(range_bonus);

    let (climb_z, min_passable) = terrain.corridor_approach_penalty(our_center, target_pos);
    let uphill_penalty = ((i64::from(climb_z.max(0))
        * i64::from(params.trade_uphill_penalty_per_100z))
        / 100) as i32;
    let wet_penalty = if terrain.corridor_has_wet_crossing(our_center, target_pos)
        && (snapshot.enemy_ranged_value > 0 || !snapshot.enemy_aoe_positions.is_empty())
    {
        params.trade_wet_crossing_penalty
    } else {
        0
    };
    let choke_penalty = if !snapshot.enemy_aoe_positions.is_empty() && min_passable < 750 {
        ((750 - i32::from(min_passable)) * params.trade_choke_aoe_penalty) / 400
    } else {
        0
    };

    let net_score = army_delta
        .saturating_add(ranged_delta)
        .saturating_sub(uphill_penalty)
        .saturating_sub(wet_penalty)
        .saturating_sub(choke_penalty);

    EngagementTrade {
        army_delta,
        ranged_delta,
        uphill_penalty,
        wet_penalty,
        choke_penalty,
        net_score,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn evaluate_strategic_plan(
    sim: &Simulation,
    tick: u32,
    bot_team: i16,
    params: &BotParams,
    snapshot: &WorldSnapshot,
    terrain: &TerrainGrid,
    influence: &InfluenceGrid,
    rng: &mut BotRng,
) -> StrategicPlan {
    let mut roles = RoleCache::default();
    evaluate_strategic_plan_with_policy(
        sim,
        tick,
        bot_team,
        params,
        snapshot,
        terrain,
        influence,
        &mut roles,
        &TacticalPolicyNet::TRAINED_V3,
        rng,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn evaluate_strategic_plan_with_policy(
    sim: &Simulation,
    tick: u32,
    bot_team: i16,
    params: &BotParams,
    snapshot: &WorldSnapshot,
    terrain: &TerrainGrid,
    influence: &InfluenceGrid,
    roles: &mut RoleCache,
    policy: &TacticalPolicyNet,
    rng: &mut BotRng,
) -> StrategicPlan {
    let raw_game_type = if sim.engine.game_type != 0 {
        sim.engine.game_type
    } else {
        sim.game_type.unwrap_or(GAME_TYPE_BODY_COUNT)
    };
    let mode = match raw_game_type {
        GAME_TYPE_KING_OF_THE_HILL => GameModeKind::KingOfTheHill,
        GAME_TYPE_LAST_MAN_ON_THE_HILL => GameModeKind::LastManOnTheHill,
        _ => GameModeKind::BodyCount,
    };

    let policy_eval = if params.use_learned_policy && params.policy_weight_pct > 0 {
        let feats = extract_policy_features(sim, bot_team, snapshot, terrain, influence, roles);
        let has_obj = mode != GameModeKind::BodyCount
            && has_active_objective_flag(sim, bot_team, snapshot.army_center);
        Some(policy.evaluate(&feats, has_obj))
    } else {
        None
    };

    let total_enemy_value: i32 = snapshot.enemy_by_team.values().copied().sum();
    let active_enemy_teams = snapshot.enemy_by_team.len();
    let primary_threat =
        nearest_enemy_position(snapshot, snapshot.army_center).unwrap_or_else(|| map_center(sim));

    let posture = match mode {
        GameModeKind::BodyCount => evaluate_body_count_posture(
            sim,
            params,
            snapshot,
            terrain,
            influence,
            primary_threat,
            active_enemy_teams,
            policy_eval.as_ref(),
            rng,
        ),
        GameModeKind::KingOfTheHill => evaluate_koth_posture(
            sim,
            bot_team,
            params,
            snapshot,
            terrain,
            influence,
            primary_threat,
            active_enemy_teams,
            policy_eval.as_ref(),
            rng,
        ),
        GameModeKind::LastManOnTheHill => evaluate_lmoth_posture(
            sim,
            bot_team,
            params,
            snapshot,
            terrain,
            influence,
            primary_threat,
            active_enemy_teams,
            policy_eval.as_ref(),
            rng,
        ),
    };

    StrategicPlan {
        mode,
        posture,
        our_value: snapshot.our_value,
        total_enemy_value,
        active_enemy_teams,
        learned_macro: policy_eval.map(|e| e.best_macro),
        recommended_formation: policy_eval.map(|e| e.best_formation.to_formation_id()),
        updated_tick: tick,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn issue_squad_tactical_orders(
    sim: &Simulation,
    tick: u32,
    bot_net_id: u8,
    bot_formation: &FormationDefinition,
    params: &BotParams,
    roles: &mut RoleCache,
    plan: &StrategicPlan,
    snapshot: &WorldSnapshot,
    terrain: &TerrainGrid,
    influence: &InfluenceGrid,
    micro_memory: &MicroMemoryState,
    memory: &mut SquadMemoryState,
    budget_left: usize,
) -> Vec<CommandPacket> {
    if budget_left == 0 {
        return Vec::new();
    }
    let world = &sim.engine;
    let mut out = Vec::new();
    let hysteresis_wu = params.move_hysteresis_wu.max(WORLD_UNITS_PER_CELL);
    let los_world = params.enable_ballistic_los.then_some(world);

    let (vanguard_goal, threat_pos, tight_ring, explicit_perch) = match plan.posture {
        StrategicPosture::Advance { target_pos } => {
            let anchor = terrain.choose_vanguard_anchor(
                snapshot.army_center,
                target_pos,
                MAX_ADVANCE_STEP_WU,
                influence,
            );
            (anchor, target_pos, false, None)
        }
        StrategicPosture::FlankAttack {
            center_goal,
            threat_pos,
            ..
        } => (center_goal, threat_pos, false, None),
        StrategicPosture::PokeAndScreen {
            perch_pos,
            screen_pos,
            threat_pos,
        } => (screen_pos, threat_pos, false, Some(perch_pos)),
        StrategicPosture::HoldHighGround {
            anchor_pos,
            threat_pos,
        } => (anchor_pos, threat_pos, false, None),
        StrategicPosture::ControlHill {
            hill_pos,
            capture_radius,
            threat_pos,
        }
        | StrategicPosture::CommitHill {
            hill_pos,
            capture_radius,
            threat_pos,
        } => {
            let dx = threat_pos.0 - hill_pos.0;
            let dy = threat_pos.1 - hill_pos.1;
            let d = distance2d(dx, dy).max(1);
            let ring_offset = (capture_radius / 3).min(WORLD_UNITS_PER_CELL + 256);
            let rim = (
                hill_pos.0 + ((i64::from(dx) * i64::from(ring_offset)) / i64::from(d)) as i32,
                hill_pos.1 + ((i64::from(dy) * i64::from(ring_offset)) / i64::from(d)) as i32,
            );
            (rim, threat_pos, true, None)
        }
        StrategicPosture::StageOutsideHill {
            hill_pos,
            stage_pos,
            ..
        } => (stage_pos, hill_pos, false, None),
    };

    let aoe_nearby = is_enemy_aoe_nearby(
        snapshot,
        vanguard_goal,
        params.aoe_loose_formation_radius_wu,
    );

    if !snapshot.friendly_vanguard.is_empty() && out.len() < budget_left {
        let free_indices: Vec<usize> = snapshot
            .friendly_vanguard
            .iter()
            .copied()
            .filter(|&idx| {
                let id = world.monsters[idx].identifier as u16;
                !micro_memory.is_unit_micro_moving(id, tick)
                    && !is_melee_locked_in_close_combat(world, idx, tight_ring)
            })
            .collect();

        if let StrategicPosture::FlankAttack {
            center_goal,
            flank_goal,
            scout_goal,
            threat_pos,
        } = plan.posture
            && free_indices.len() >= 2
        {
            let (center_ids, flank_ids, scout_id) =
                partition_vanguard_wings(world, roles, &free_indices, params, scout_goal.is_some());

            let center_facing = arctangent(
                threat_pos.0.wrapping_sub(center_goal.0),
                threat_pos.1.wrapping_sub(center_goal.1),
            );
            let center_form = if aoe_nearby {
                if plan.recommended_formation == Some(FORMATION_STAGGERED_LINE) {
                    FORMATION_STAGGERED_LINE
                } else {
                    FORMATION_LOOSE_LINE
                }
            } else if let Some(rec) = plan.recommended_formation
                && center_ids.len() >= 3
            {
                rec
            } else if center_ids.len() <= 5 {
                FORMATION_SHORT_LINE
            } else {
                FORMATION_LONG_LINE
            };
            if !center_ids.is_empty()
                && out.len() < budget_left
                && should_send_squad_move(
                    &memory.vanguard,
                    center_goal,
                    center_facing,
                    center_ids.len(),
                    tick,
                    hysteresis_wu,
                )
                && let Some(pkt) = encode_movement(
                    world,
                    bot_net_id,
                    bot_formation,
                    &center_ids,
                    &[center_goal],
                    Some(center_form),
                    Some(center_facing),
                )
            {
                record_squad_move(
                    &mut memory.vanguard,
                    center_goal,
                    center_facing,
                    center_ids.len(),
                    tick,
                );
                out.push(pkt);
            }

            let flank_facing = arctangent(
                threat_pos.0.wrapping_sub(flank_goal.0),
                threat_pos.1.wrapping_sub(flank_goal.1),
            );
            let flank_form = if aoe_nearby {
                if plan.recommended_formation == Some(FORMATION_LOOSE_LINE) {
                    FORMATION_LOOSE_LINE
                } else {
                    FORMATION_STAGGERED_LINE
                }
            } else if plan.recommended_formation == Some(FORMATION_STAGGERED_LINE) {
                FORMATION_STAGGERED_LINE
            } else {
                FORMATION_SHORT_LINE
            };
            if !flank_ids.is_empty()
                && out.len() < budget_left
                && should_send_squad_move(
                    &memory.vanguard_flank,
                    flank_goal,
                    flank_facing,
                    flank_ids.len(),
                    tick,
                    hysteresis_wu,
                )
                && let Some(pkt) = encode_movement(
                    world,
                    bot_net_id,
                    bot_formation,
                    &flank_ids,
                    &[flank_goal],
                    Some(flank_form),
                    Some(flank_facing),
                )
            {
                record_squad_move(
                    &mut memory.vanguard_flank,
                    flank_goal,
                    flank_facing,
                    flank_ids.len(),
                    tick,
                );
                out.push(pkt);
            }

            if let (Some(sid), Some(s_goal)) = (scout_id, scout_goal)
                && out.len() < budget_left
            {
                let s_facing = arctangent(
                    threat_pos.0.wrapping_sub(s_goal.0),
                    threat_pos.1.wrapping_sub(s_goal.1),
                );
                if should_send_squad_move(
                    &memory.vanguard_scout,
                    s_goal,
                    s_facing,
                    1,
                    tick,
                    hysteresis_wu,
                ) && let Some(pkt) = encode_movement(
                    world,
                    bot_net_id,
                    bot_formation,
                    &[sid],
                    &[s_goal],
                    None,
                    Some(s_facing),
                ) {
                    record_squad_move(&mut memory.vanguard_scout, s_goal, s_facing, 1, tick);
                    out.push(pkt);
                }
            }
        } else if !free_indices.is_empty() {
            let free_vanguard: Vec<u16> = free_indices
                .into_iter()
                .map(|idx| world.monsters[idx].identifier as u16)
                .collect();
            let vanguard_facing = arctangent(
                threat_pos.0.wrapping_sub(vanguard_goal.0),
                threat_pos.1.wrapping_sub(vanguard_goal.1),
            );
            if should_send_squad_move(
                &memory.vanguard,
                vanguard_goal,
                vanguard_facing,
                free_vanguard.len(),
                tick,
                hysteresis_wu,
            ) {
                let formation = if aoe_nearby && !tight_ring {
                    if plan.recommended_formation == Some(FORMATION_STAGGERED_LINE) {
                        FORMATION_STAGGERED_LINE
                    } else {
                        FORMATION_LOOSE_LINE
                    }
                } else if tight_ring || free_vanguard.len() <= 2 {
                    FORMATION_SHORT_LINE
                } else if let Some(rec) = plan.recommended_formation {
                    rec
                } else if free_vanguard.len() <= 5 {
                    FORMATION_SHORT_LINE
                } else {
                    FORMATION_LONG_LINE
                };
                if let Some(pkt) = encode_movement(
                    world,
                    bot_net_id,
                    bot_formation,
                    &free_vanguard,
                    &[vanguard_goal],
                    Some(formation),
                    Some(vanguard_facing),
                ) {
                    record_squad_move(
                        &mut memory.vanguard,
                        vanguard_goal,
                        vanguard_facing,
                        free_vanguard.len(),
                        tick,
                    );
                    out.push(pkt);
                }
            }
        }
    }

    let front_anchor = if !snapshot.friendly_vanguard.is_empty() {
        vanguard_goal
    } else if let Some(perch) = explicit_perch {
        perch
    } else {
        terrain.choose_high_ground_staging(
            snapshot.army_center,
            threat_pos,
            5 * WORLD_UNITS_PER_CELL,
            10 * WORLD_UNITS_PER_CELL,
            influence,
        )
    };

    let mut ranged_and_healers: Vec<usize> = snapshot.friendly_ranged.clone();
    ranged_and_healers.extend(snapshot.friendly_healers.iter().copied());
    if !ranged_and_healers.is_empty() && out.len() < budget_left {
        let max_range = ranged_and_healers
            .iter()
            .map(|&idx| roles.monster_profile(world, idx).max_range)
            .max()
            .unwrap_or(8 * WORLD_UNITS_PER_CELL);
        let perch = if let Some(perch) = explicit_perch {
            perch
        } else if !snapshot.friendly_vanguard.is_empty() {
            terrain.choose_support_perch_with_los(
                los_world,
                front_anchor,
                threat_pos,
                false,
                max_range,
                false,
                params.support_standoff_wu,
                params.perch_elevation_weight,
                influence,
            )
        } else {
            front_anchor
        };
        let facing = arctangent(
            threat_pos.0.wrapping_sub(perch.0),
            threat_pos.1.wrapping_sub(perch.1),
        );
        let ids: Vec<u16> = ranged_and_healers
            .iter()
            .copied()
            .filter(|&idx| {
                let m = &world.monsters[idx];
                let id = m.identifier as u16;
                m.flags & 0x0080_0000 == 0 && !micro_memory.is_unit_micro_moving(id, tick)
            })
            .map(|idx| world.monsters[idx].identifier as u16)
            .collect();
        let ranged_form = if aoe_nearby {
            FORMATION_LOOSE_LINE
        } else if let Some(rec) = plan.recommended_formation
            && matches!(
                rec,
                FORMATION_LOOSE_LINE | FORMATION_STAGGERED_LINE | FORMATION_LONG_LINE
            )
        {
            rec
        } else {
            FORMATION_STAGGERED_LINE
        };
        if !ids.is_empty()
            && should_send_squad_move(
                &memory.ranged,
                perch,
                facing,
                ids.len(),
                tick,
                hysteresis_wu,
            )
            && let Some(pkt) = encode_movement(
                world,
                bot_net_id,
                bot_formation,
                &ids,
                &[perch],
                Some(ranged_form),
                Some(facing),
            )
        {
            record_squad_move(&mut memory.ranged, perch, facing, ids.len(), tick);
            out.push(pkt);
        }
    }

    if !snapshot.friendly_artillery.is_empty() && out.len() < budget_left {
        let max_range = snapshot
            .friendly_artillery
            .iter()
            .map(|&idx| roles.monster_profile(world, idx).max_range)
            .max()
            .unwrap_or(7 * WORLD_UNITS_PER_CELL);
        let perch = explicit_perch.unwrap_or_else(|| {
            terrain.choose_support_perch_with_los(
                los_world,
                front_anchor,
                threat_pos,
                true,
                max_range,
                true,
                params.support_standoff_wu,
                params.perch_elevation_weight,
                influence,
            )
        });
        let facing = arctangent(
            threat_pos.0.wrapping_sub(perch.0),
            threat_pos.1.wrapping_sub(perch.1),
        );
        let ids: Vec<u16> = snapshot
            .friendly_artillery
            .iter()
            .copied()
            .filter(|&idx| {
                let id = world.monsters[idx].identifier as u16;
                !micro_memory.is_unit_micro_moving(id, tick)
            })
            .map(|idx| world.monsters[idx].identifier as u16)
            .collect();
        let in_deep_water = snapshot.friendly_artillery.iter().any(|&idx| {
            let p = world.monsters[idx].position;
            terrain.tile_at_world(p.0, p.1).media == MediaDepth::Deep
        });
        if !ids.is_empty()
            && (in_deep_water
                || should_send_squad_move(
                    &memory.artillery,
                    perch,
                    facing,
                    ids.len(),
                    tick,
                    hysteresis_wu,
                ))
            && let Some(pkt) = encode_movement(
                world,
                bot_net_id,
                bot_formation,
                &ids,
                &[perch],
                Some(FORMATION_LOOSE_LINE),
                Some(facing),
            )
        {
            record_squad_move(&mut memory.artillery, perch, facing, ids.len(), tick);
            out.push(pkt);
        }
    }

    if !snapshot.friendly_detonators.is_empty()
        && !snapshot.enemy_clusters.is_empty()
        && out.len() < budget_left
    {
        let hold_detonators = matches!(
            plan.posture,
            StrategicPosture::HoldHighGround { .. }
                | StrategicPosture::StageOutsideHill { .. }
                | StrategicPosture::PokeAndScreen { .. }
        );
        let det_goal = if hold_detonators {
            flank_standby_point(front_anchor, threat_pos, 5 * WORLD_UNITS_PER_CELL)
        } else {
            best_detonator_target_point(snapshot, front_anchor)
        };
        let det_facing = arctangent(
            threat_pos.0.wrapping_sub(det_goal.0),
            threat_pos.1.wrapping_sub(det_goal.1),
        );
        let ids: Vec<u16> = snapshot
            .friendly_detonators
            .iter()
            .map(|&idx| world.monsters[idx].identifier as u16)
            .collect();
        if should_send_squad_move(
            &memory.detonator,
            det_goal,
            det_facing,
            ids.len(),
            tick,
            hysteresis_wu,
        ) && let Some(pkt) = encode_movement(
            world,
            bot_net_id,
            bot_formation,
            &ids,
            &[det_goal],
            Some(FORMATION_LOOSE_LINE),
            Some(det_facing),
        ) {
            record_squad_move(&mut memory.detonator, det_goal, det_facing, ids.len(), tick);
            out.push(pkt);
        }
    }

    out
}

#[allow(clippy::too_many_arguments)]
fn evaluate_body_count_posture(
    sim: &Simulation,
    params: &BotParams,
    snapshot: &WorldSnapshot,
    terrain: &TerrainGrid,
    influence: &InfluenceGrid,
    primary_threat: (i32, i32),
    active_enemy_teams: usize,
    policy_eval: Option<&PolicyEvaluation>,
    rng: &mut BotRng,
) -> StrategicPosture {
    if snapshot.enemy_clusters.is_empty() {
        let roam = roam_waypoint(sim, snapshot.army_center, rng);
        return StrategicPosture::Advance { target_pos: roam };
    }

    let strongest_enemy = snapshot.enemy_by_team.values().copied().max().unwrap_or(0);
    let nearest_enemy_dist = distance2d(
        primary_threat.0 - snapshot.army_center.0,
        primary_threat.1 - snapshot.army_center.1,
    );
    let outnumbered_ffa = active_enemy_teams >= 2
        && i64::from(snapshot.our_value) * 100
            < i64::from(strongest_enemy) * i64::from(params.ffa_hold_value_ratio_pct)
        && rivals_closer_to_each_other_than_us(snapshot);

    let (target_pos, target_val) = select_target_enemy_cluster(snapshot, params);
    let trade = estimate_engagement_trade(
        snapshot.army_center,
        target_pos,
        target_val,
        snapshot,
        terrain,
        params,
    );
    let dist_to_target = distance2d(
        target_pos.0 - snapshot.army_center.0,
        target_pos.1 - snapshot.army_center.1,
    );
    let terrain_pen = trade.uphill_penalty + trade.wet_penalty + trade.choke_penalty;
    let unfavorable_approach = nearest_enemy_dist >= 8 * WORLD_UNITS_PER_CELL
        && dist_to_target >= 8 * WORLD_UNITS_PER_CELL
        && terrain_pen >= 420
        && trade.net_score < -150;
    let can_flank = params.enable_flanking
        && snapshot.friendly_vanguard.len() >= params.flank_min_vanguard.max(2) as usize;

    if let Some(eval) = policy_eval {
        let w = params.policy_weight_pct.clamp(0, 100);
        let mut priors = [0i32; 4];
        if outnumbered_ffa && nearest_enemy_dist > 7 * WORLD_UNITS_PER_CELL {
            priors[MacroAction::HoldOrCrestPerch.index()] += 950;
            priors[MacroAction::RetreatOrDisengage.index()] += 700;
        }
        if params.enable_poke_and_screen && snapshot.our_ranged_value > 0 && unfavorable_approach {
            priors[MacroAction::HoldOrCrestPerch.index()] += 900;
        }
        if can_flank {
            if !snapshot.enemy_aoe_positions.is_empty() {
                priors[MacroAction::FlankMove.index()] += 700;
            } else {
                priors[MacroAction::FlankMove.index()] += 120;
            }
        } else {
            priors[MacroAction::FlankMove.index()] -= 1_400;
        }
        if active_enemy_teams == 1
            && trade.net_score >= 150
            && snapshot.enemy_aoe_positions.is_empty()
        {
            priors[MacroAction::DirectAdvance.index()] += 550;
        }

        let mut best_action = MacroAction::DirectAdvance;
        let mut best_score = i32::MIN;
        for action in [
            MacroAction::DirectAdvance,
            MacroAction::FlankMove,
            MacroAction::HoldOrCrestPerch,
            MacroAction::RetreatOrDisengage,
        ] {
            let idx = action.index();
            let s = ((eval.macro_logits[idx] * w) / 100).saturating_add(priors[idx]);
            if s > best_score {
                best_score = s;
                best_action = action;
            }
        }

        let make_poke = || {
            let desired_standoff = (snapshot.our_max_range_wu - WORLD_UNITS_PER_CELL)
                .clamp(6 * WORLD_UNITS_PER_CELL, 13 * WORLD_UNITS_PER_CELL);
            let perch_pos = terrain.choose_high_ground_staging(
                snapshot.army_center,
                target_pos,
                (desired_standoff - 2 * WORLD_UNITS_PER_CELL).max(5 * WORLD_UNITS_PER_CELL),
                desired_standoff + params.poke_standoff_margin_wu,
                influence,
            );
            let screen_pos = compute_screen_position(perch_pos, target_pos, terrain);
            StrategicPosture::PokeAndScreen {
                perch_pos,
                screen_pos,
                threat_pos: target_pos,
            }
        };
        let make_hold = || {
            let anchor_pos = terrain.choose_high_ground_staging(
                snapshot.army_center,
                primary_threat,
                7 * WORLD_UNITS_PER_CELL,
                16 * WORLD_UNITS_PER_CELL,
                influence,
            );
            StrategicPosture::HoldHighGround {
                anchor_pos,
                threat_pos: primary_threat,
            }
        };

        return match best_action {
            MacroAction::DirectAdvance => StrategicPosture::Advance { target_pos },
            MacroAction::FlankMove => {
                if can_flank {
                    build_flank_posture(snapshot, terrain, influence, target_pos, params)
                } else {
                    StrategicPosture::Advance { target_pos }
                }
            }
            MacroAction::HoldOrCrestPerch => {
                if params.enable_poke_and_screen
                    && snapshot.our_ranged_value > 0
                    && nearest_enemy_dist >= 7 * WORLD_UNITS_PER_CELL
                    && terrain_pen >= 340
                    && trade.net_score < -100
                {
                    make_poke()
                } else if (outnumbered_ffa || trade.net_score < -450)
                    && nearest_enemy_dist > 7 * WORLD_UNITS_PER_CELL
                {
                    make_hold()
                } else if can_flank && !snapshot.enemy_aoe_positions.is_empty() {
                    build_flank_posture(snapshot, terrain, influence, target_pos, params)
                } else {
                    StrategicPosture::Advance { target_pos }
                }
            }
            MacroAction::RetreatOrDisengage => {
                if (outnumbered_ffa || trade.net_score < -450)
                    && nearest_enemy_dist > 7 * WORLD_UNITS_PER_CELL
                {
                    make_hold()
                } else if params.enable_poke_and_screen
                    && snapshot.our_ranged_value > 0
                    && nearest_enemy_dist >= 7 * WORLD_UNITS_PER_CELL
                    && terrain_pen >= 340
                    && trade.net_score < -100
                {
                    make_poke()
                } else if can_flank && !snapshot.enemy_aoe_positions.is_empty() {
                    build_flank_posture(snapshot, terrain, influence, target_pos, params)
                } else {
                    StrategicPosture::Advance { target_pos }
                }
            }
            MacroAction::ContestObjective | MacroAction::StageNearObjective => {
                StrategicPosture::Advance { target_pos }
            }
        };
    }

    if outnumbered_ffa && nearest_enemy_dist > 7 * WORLD_UNITS_PER_CELL {
        let anchor_pos = terrain.choose_high_ground_staging(
            snapshot.army_center,
            primary_threat,
            7 * WORLD_UNITS_PER_CELL,
            16 * WORLD_UNITS_PER_CELL,
            influence,
        );
        return StrategicPosture::HoldHighGround {
            anchor_pos,
            threat_pos: primary_threat,
        };
    }

    if params.enable_poke_and_screen && snapshot.our_ranged_value > 0 && unfavorable_approach {
        let desired_standoff = (snapshot.our_max_range_wu - WORLD_UNITS_PER_CELL)
            .clamp(6 * WORLD_UNITS_PER_CELL, 13 * WORLD_UNITS_PER_CELL);
        let perch_pos = terrain.choose_high_ground_staging(
            snapshot.army_center,
            target_pos,
            (desired_standoff - 2 * WORLD_UNITS_PER_CELL).max(5 * WORLD_UNITS_PER_CELL),
            desired_standoff + params.poke_standoff_margin_wu,
            influence,
        );
        let screen_pos = compute_screen_position(perch_pos, target_pos, terrain);
        return StrategicPosture::PokeAndScreen {
            perch_pos,
            screen_pos,
            threat_pos: target_pos,
        };
    }

    if can_flank && !snapshot.enemy_aoe_positions.is_empty() {
        return build_flank_posture(snapshot, terrain, influence, target_pos, params);
    }

    StrategicPosture::Advance { target_pos }
}

fn compute_screen_position(
    perch_pos: (i32, i32),
    threat_pos: (i32, i32),
    terrain: &TerrainGrid,
) -> (i32, i32) {
    let dx = threat_pos.0 - perch_pos.0;
    let dy = threat_pos.1 - perch_pos.1;
    let d = distance2d(dx, dy).max(1);
    let screen_lead = (3 * WORLD_UNITS_PER_CELL).min(d / 2);
    let raw = (
        perch_pos.0 + ((i64::from(dx) * i64::from(screen_lead)) / i64::from(d)) as i32,
        perch_pos.1 + ((i64::from(dy) * i64::from(screen_lead)) / i64::from(d)) as i32,
    );
    if terrain.tile_at_world(raw.0, raw.1).is_walkable() {
        raw
    } else {
        perch_pos
    }
}

fn build_flank_posture(
    snapshot: &WorldSnapshot,
    terrain: &TerrainGrid,
    influence: &InfluenceGrid,
    target_pos: (i32, i32),
    params: &BotParams,
) -> StrategicPosture {
    let center_goal = terrain.choose_vanguard_anchor(
        snapshot.army_center,
        target_pos,
        MAX_ADVANCE_STEP_WU,
        influence,
    );
    let dx = target_pos.0 - snapshot.army_center.0;
    let dy = target_pos.1 - snapshot.army_center.1;
    let len = distance2d(dx, dy).max(1);
    let base_lateral = params
        .flank_lateral_offset_wu
        .clamp(3 * WORLD_UNITS_PER_CELL, 10 * WORLD_UNITS_PER_CELL);
    let closing_in = len <= 8 * WORLD_UNITS_PER_CELL;
    let lateral = if closing_in {
        2 * WORLD_UNITS_PER_CELL + 256
    } else {
        base_lateral
    };
    let flank_base = if closing_in {
        if let Some(&aoe_pos) = snapshot
            .enemy_aoe_positions
            .iter()
            .min_by_key(|&&p| distance2d(p.0 - target_pos.0, p.1 - target_pos.1))
            .filter(|&&p| {
                distance2d(p.0 - target_pos.0, p.1 - target_pos.1) <= 8 * WORLD_UNITS_PER_CELL
            })
        {
            aoe_pos
        } else {
            target_pos
        }
    } else {
        center_goal
    };
    let perp_x = ((-i64::from(dy) * i64::from(lateral)) / i64::from(len)) as i32;
    let perp_y = ((i64::from(dx) * i64::from(lateral)) / i64::from(len)) as i32;

    let left_raw = (flank_base.0 + perp_x, flank_base.1 + perp_y);
    let right_raw = (flank_base.0 - perp_x, flank_base.1 - perp_y);
    let left_anchor = terrain.choose_vanguard_anchor(left_raw, left_raw, 0, influence);
    let right_anchor = terrain.choose_vanguard_anchor(right_raw, right_raw, 0, influence);

    let score_flank = |pt: (i32, i32)| -> i64 {
        let tile = terrain.tile_at_world(pt.0, pt.1);
        let walk = if tile.is_walkable() { 0i64 } else { -20_000 };
        let media = match tile.media {
            MediaDepth::Dry => 800i64,
            MediaDepth::Shallow => -400,
            MediaDepth::Deep => -8_000,
        };
        walk + media + i64::from(tile.mean_z) * 4
    };

    let (flank_goal, opp_perp) = if score_flank(left_anchor) >= score_flank(right_anchor) {
        (left_anchor, (-perp_x, -perp_y))
    } else {
        (right_anchor, (perp_x, perp_y))
    };

    let want_scout = params.enable_scout_decoy
        && !closing_in
        && snapshot.friendly_vanguard.len() >= (params.flank_min_vanguard.max(3) + 1) as usize
        && !snapshot.enemy_aoe_positions.is_empty();
    let scout_goal = if want_scout {
        let lead = params
            .scout_lead_offset_wu
            .clamp(3 * WORLD_UNITS_PER_CELL, 8 * WORLD_UNITS_PER_CELL)
            .min(
                len.saturating_sub(2 * WORLD_UNITS_PER_CELL)
                    .max(2 * WORLD_UNITS_PER_CELL),
            );
        let fwd_x = ((i64::from(dx) * i64::from(lead)) / i64::from(len)) as i32;
        let fwd_y = ((i64::from(dy) * i64::from(lead)) / i64::from(len)) as i32;
        let raw_scout = (
            center_goal.0 + fwd_x + opp_perp.0 / 2,
            center_goal.1 + fwd_y + opp_perp.1 / 2,
        );
        Some(terrain.choose_vanguard_anchor(raw_scout, raw_scout, 0, influence))
    } else {
        None
    };

    StrategicPosture::FlankAttack {
        center_goal,
        flank_goal,
        scout_goal,
        threat_pos: target_pos,
    }
}

fn partition_vanguard_wings(
    world: &mandrake_sim::engine_rng::EngineWorld,
    roles: &mut RoleCache,
    free_indices: &[usize],
    params: &BotParams,
    want_scout: bool,
) -> (Vec<u16>, Vec<u16>, Option<u16>) {
    let mut ordered = free_indices.to_vec();
    let mut scout_id = None;

    if want_scout && ordered.len() >= 4 {
        let best_scout_pos = ordered
            .iter()
            .enumerate()
            .max_by_key(|&(_, &idx)| {
                let p = roles.monster_profile(world, idx);
                let id = world.monsters[idx].identifier;
                (p.base_speed, -p.unit_weight, -i32::from(id))
            })
            .map(|(pos, _)| pos);
        if let Some(pos) = best_scout_pos {
            let s_idx = ordered.remove(pos);
            scout_id = Some(world.monsters[s_idx].identifier as u16);
        }
    }

    ordered.sort_by_key(|&idx| world.monsters[idx].position.0 + world.monsters[idx].position.1);
    let flank_pct = params.flank_wing_pct.clamp(20, 50) as usize;
    let flank_count = ((ordered.len() * flank_pct) / 100)
        .max(1)
        .min(ordered.len().saturating_sub(1));
    let center_count = ordered.len() - flank_count;

    let center_ids = ordered[..center_count]
        .iter()
        .map(|&idx| world.monsters[idx].identifier as u16)
        .collect();
    let flank_ids = ordered[center_count..]
        .iter()
        .map(|&idx| world.monsters[idx].identifier as u16)
        .collect();
    (center_ids, flank_ids, scout_id)
}

fn is_enemy_aoe_nearby(snapshot: &WorldSnapshot, pos: (i32, i32), radius_wu: i32) -> bool {
    let check = radius_wu.max(4 * WORLD_UNITS_PER_CELL);
    snapshot.enemy_aoe_positions.iter().any(|&epos| {
        distance2d(epos.0 - pos.0, epos.1 - pos.1) <= check
            || distance2d(
                epos.0 - snapshot.army_center.0,
                epos.1 - snapshot.army_center.1,
            ) <= check
    })
}

#[allow(clippy::too_many_arguments)]
fn evaluate_koth_posture(
    sim: &Simulation,
    bot_team: i16,
    params: &BotParams,
    snapshot: &WorldSnapshot,
    terrain: &TerrainGrid,
    influence: &InfluenceGrid,
    primary_threat: (i32, i32),
    active_enemy_teams: usize,
    policy_eval: Option<&PolicyEvaluation>,
    rng: &mut BotRng,
) -> StrategicPosture {
    let Some(hill_pos) = select_hill_flag(sim, bot_team, snapshot.army_center) else {
        return evaluate_body_count_posture(
            sim,
            params,
            snapshot,
            terrain,
            influence,
            primary_threat,
            active_enemy_teams,
            policy_eval,
            rng,
        );
    };
    let threat_pos = nearest_enemy_position(snapshot, hill_pos).unwrap_or(primary_threat);

    if let Some(eval) = policy_eval
        && active_enemy_teams >= 2
    {
        let we_hold_hill = sim
            .engine
            .flag_data
            .records
            .iter()
            .flatten()
            .any(|f| f.position == hill_pos && f.team == bot_team);
        let strongest_enemy = snapshot.enemy_by_team.values().copied().max().unwrap_or(0);
        let watch_rad = KOTH_CAPTURE_RADIUS + 4 * WORLD_UNITS_PER_CELL;
        let mut rival_teams_on_hill = Vec::new();
        for cluster in &snapshot.enemy_clusters {
            if distance2d(cluster.center.0 - hill_pos.0, cluster.center.1 - hill_pos.1) <= watch_rad
                && !rival_teams_on_hill.contains(&cluster.team)
            {
                rival_teams_on_hill.push(cluster.team);
            }
        }
        let outnumbered = i64::from(snapshot.our_value) * 100
            < i64::from(strongest_enemy) * i64::from(params.ffa_hold_value_ratio_pct);
        if !we_hold_hill && outnumbered && rival_teams_on_hill.len() >= 2 {
            let w = params.policy_weight_pct.clamp(0, 100);
            let contest_s =
                ((eval.macro_logits[MacroAction::ContestObjective.index()] * w) / 100) + 250;
            let stage_s =
                ((eval.macro_logits[MacroAction::StageNearObjective.index()] * w) / 100) + 200;
            if stage_s > contest_s {
                let stage_pos = terrain.choose_high_ground_staging(
                    snapshot.army_center,
                    hill_pos,
                    KOTH_CAPTURE_RADIUS + 2 * WORLD_UNITS_PER_CELL,
                    KOTH_CAPTURE_RADIUS + 7 * WORLD_UNITS_PER_CELL,
                    influence,
                );
                return StrategicPosture::StageOutsideHill {
                    hill_pos,
                    stage_pos,
                    capture_radius: KOTH_CAPTURE_RADIUS,
                };
            }
        }
    }

    StrategicPosture::ControlHill {
        hill_pos,
        capture_radius: KOTH_CAPTURE_RADIUS,
        threat_pos,
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_lmoth_posture(
    sim: &Simulation,
    bot_team: i16,
    params: &BotParams,
    snapshot: &WorldSnapshot,
    terrain: &TerrainGrid,
    influence: &InfluenceGrid,
    primary_threat: (i32, i32),
    active_enemy_teams: usize,
    policy_eval: Option<&PolicyEvaluation>,
    rng: &mut BotRng,
) -> StrategicPosture {
    let Some(hill_pos) = select_hill_flag(sim, bot_team, snapshot.army_center) else {
        return evaluate_body_count_posture(
            sim,
            params,
            snapshot,
            terrain,
            influence,
            primary_threat,
            active_enemy_teams,
            policy_eval,
            rng,
        );
    };

    let game = &sim.engine.game;
    let is_endgame = match game.state {
        2 => game.timer <= LMOTH_ENDGAME_TICKS,
        3 | 4 | 1 => true,
        _ => false,
    };
    let threat_pos = nearest_enemy_position(snapshot, hill_pos).unwrap_or(primary_threat);

    if is_endgame {
        return StrategicPosture::CommitHill {
            hill_pos,
            capture_radius: LMOTH_CAPTURE_RADIUS,
            threat_pos,
        };
    }

    let hill_watch_radius = LMOTH_CAPTURE_RADIUS + 5 * WORLD_UNITS_PER_CELL;
    let mut rival_teams_on_hill = Vec::new();
    let mut enemy_value_on_hill = 0i32;
    for cluster in &snapshot.enemy_clusters {
        let d = distance2d(cluster.center.0 - hill_pos.0, cluster.center.1 - hill_pos.1);
        if d <= hill_watch_radius {
            enemy_value_on_hill = enemy_value_on_hill.saturating_add(cluster.combat_value);
            if !rival_teams_on_hill.contains(&cluster.team) {
                rival_teams_on_hill.push(cluster.team);
            }
        }
    }

    let lone_weak_holder = active_enemy_teams == 1
        && rival_teams_on_hill.len() == 1
        && i64::from(enemy_value_on_hill) * 100
            <= i64::from(snapshot.our_value) * i64::from(params.lmoth_early_push_ratio_pct);

    if let Some(eval) = policy_eval
        && !(active_enemy_teams >= 2 && rival_teams_on_hill.len() >= 2)
    {
        let w = params.policy_weight_pct.clamp(0, 100);
        let contest_prior = if lone_weak_holder { 550 } else { 0 };
        let stage_prior = if active_enemy_teams >= 2 { 450 } else { 180 };
        let contest_s =
            ((eval.macro_logits[MacroAction::ContestObjective.index()] * w) / 100) + contest_prior;
        let stage_logit = eval.macro_logits[MacroAction::StageNearObjective.index()]
            .max(eval.macro_logits[MacroAction::HoldOrCrestPerch.index()]);
        let stage_s = ((stage_logit * w) / 100) + stage_prior;
        if contest_s >= stage_s && (lone_weak_holder || active_enemy_teams <= 1) {
            return StrategicPosture::ControlHill {
                hill_pos,
                capture_radius: LMOTH_CAPTURE_RADIUS,
                threat_pos,
            };
        }
    } else if lone_weak_holder {
        return StrategicPosture::ControlHill {
            hill_pos,
            capture_radius: LMOTH_CAPTURE_RADIUS,
            threat_pos,
        };
    }

    let stage_pos = terrain.choose_high_ground_staging(
        snapshot.army_center,
        hill_pos,
        LMOTH_CAPTURE_RADIUS + 2 * WORLD_UNITS_PER_CELL,
        LMOTH_CAPTURE_RADIUS + 7 * WORLD_UNITS_PER_CELL,
        influence,
    );
    StrategicPosture::StageOutsideHill {
        hill_pos,
        stage_pos,
        capture_radius: LMOTH_CAPTURE_RADIUS,
    }
}

fn select_hill_flag(
    sim: &Simulation,
    bot_team: i16,
    army_center: (i32, i32),
) -> Option<(i32, i32)> {
    let mut best: Option<(i64, (i32, i32))> = None;
    for flag in sim.engine.flag_data.records.iter().flatten() {
        let d = distance2d(
            flag.position.0 - army_center.0,
            flag.position.1 - army_center.1,
        );
        let held_bonus = if flag.team == bot_team { 1_500i64 } else { 0 };
        let score = held_bonus - i64::from(d);
        if best.is_none_or(|(b, _)| score > b) {
            best = Some((score, flag.position));
        }
    }
    best.map(|(_, pos)| pos)
}

fn cluster_enemies(raw: &[(usize, i16, (i32, i32), i32)]) -> Vec<EnemyCluster> {
    let mut clusters: Vec<EnemyCluster> = Vec::new();
    for &(idx, team, pos, val) in raw {
        let found = clusters.iter_mut().find(|c| {
            c.team == team
                && distance2d(c.center.0 - pos.0, c.center.1 - pos.1) <= CLUSTER_MERGE_RADIUS_WU
        });
        if let Some(c) = found {
            let old_n = c.members.len() as i64;
            let new_n = old_n + 1;
            c.center = (
                ((i64::from(c.center.0) * old_n + i64::from(pos.0)) / new_n) as i32,
                ((i64::from(c.center.1) * old_n + i64::from(pos.1)) / new_n) as i32,
            );
            c.combat_value = c.combat_value.saturating_add(val);
            c.members.push(idx);
        } else {
            clusters.push(EnemyCluster {
                team,
                center: pos,
                combat_value: val,
                members: vec![idx],
            });
        }
    }
    clusters
}

fn rivals_closer_to_each_other_than_us(snapshot: &WorldSnapshot) -> bool {
    let mut best_rival_pair: Option<i32> = None;
    for (i, a) in snapshot.enemy_clusters.iter().enumerate() {
        for b in snapshot.enemy_clusters.iter().skip(i + 1) {
            if a.team == b.team {
                continue;
            }
            let d = distance2d(a.center.0 - b.center.0, a.center.1 - b.center.1);
            best_rival_pair = Some(best_rival_pair.map_or(d, |prev| prev.min(d)));
        }
    }
    let Some(rival_dist) = best_rival_pair else {
        return false;
    };
    let our_nearest = snapshot
        .enemy_clusters
        .iter()
        .map(|c| {
            distance2d(
                c.center.0 - snapshot.army_center.0,
                c.center.1 - snapshot.army_center.1,
            )
        })
        .min()
        .unwrap_or(i32::MAX);
    rival_dist <= our_nearest + 4 * WORLD_UNITS_PER_CELL
}

fn select_target_enemy_cluster(snapshot: &WorldSnapshot, params: &BotParams) -> ((i32, i32), i32) {
    let dist_w = i64::from(params.cluster_distance_weight.max(1));
    let mut best: Option<(i64, (i32, i32), i32)> = None;
    for c in &snapshot.enemy_clusters {
        let dist = distance2d(
            c.center.0 - snapshot.army_center.0,
            c.center.1 - snapshot.army_center.1,
        );
        let other_enemy_support: i32 = snapshot
            .enemy_clusters
            .iter()
            .filter(|other| other.center != c.center)
            .filter(|other| {
                distance2d(other.center.0 - c.center.0, other.center.1 - c.center.1)
                    < 10 * WORLD_UNITS_PER_CELL
            })
            .map(|other| other.combat_value)
            .sum();
        let cost = (i64::from(dist) * dist_w) / 2
            + i64::from(c.combat_value) * 3
            + i64::from(other_enemy_support) * 2;
        let score = -cost;
        if best.is_none_or(|(b, _, _)| score > b) {
            best = Some((score, c.center, c.combat_value));
        }
    }
    best.map_or((snapshot.army_center, 0), |(_, pos, val)| (pos, val))
}

fn nearest_enemy_position(snapshot: &WorldSnapshot, from: (i32, i32)) -> Option<(i32, i32)> {
    snapshot
        .enemy_points
        .iter()
        .min_by_key(|&&(pos, _)| distance2d(pos.0 - from.0, pos.1 - from.1))
        .map(|&(pos, _)| pos)
}

fn should_send_squad_move(
    mem: &SquadOrderMemory,
    goal: (i32, i32),
    facing: u16,
    unit_count: usize,
    tick: u32,
    hysteresis_wu: i32,
) -> bool {
    let Some(last_goal) = mem.last_goal else {
        return true;
    };
    let shifted = distance2d(goal.0 - last_goal.0, goal.1 - last_goal.1);
    if shifted >= hysteresis_wu {
        return true;
    }
    let facing_diff = mandrake_sim::engine_rng::angular_difference(facing, mem.last_facing);
    if facing_diff >= 0x2000 && tick.saturating_sub(mem.last_tick) >= 40 {
        return true;
    }
    unit_count > mem.unit_count && tick.saturating_sub(mem.last_tick) >= 40
}

fn record_squad_move(
    mem: &mut SquadOrderMemory,
    goal: (i32, i32),
    facing: u16,
    unit_count: usize,
    tick: u32,
) {
    mem.last_goal = Some(goal);
    mem.last_facing = facing;
    mem.last_tick = tick;
    mem.unit_count = unit_count;
}

fn is_melee_locked_in_close_combat(
    world: &mandrake_sim::engine_rng::EngineWorld,
    idx: usize,
    on_hill_duty: bool,
) -> bool {
    if on_hill_duty {
        return false;
    }
    let m = &world.monsters[idx];
    if matches!(m.mode, 7 | 8) {
        return true;
    }
    let c = world.combat(idx);
    if m.flags & 0x08 != 0
        && let Ok(t) = usize::try_from(c.target)
        && let Some(tm) = world.monsters.get(t)
    {
        return distance2d(tm.position.0 - m.position.0, tm.position.1 - m.position.1)
            <= 2 * WORLD_UNITS_PER_CELL;
    }
    false
}

fn flank_standby_point(anchor: (i32, i32), threat: (i32, i32), lateral_wu: i32) -> (i32, i32) {
    let dx = threat.0 - anchor.0;
    let dy = threat.1 - anchor.1;
    let len = distance2d(dx, dy).max(1);
    let perp_x = (-i64::from(dy) * i64::from(lateral_wu) / i64::from(len)) as i32;
    let perp_y = (i64::from(dx) * i64::from(lateral_wu) / i64::from(len)) as i32;
    (anchor.0 + perp_x, anchor.1 + perp_y)
}

fn best_detonator_target_point(
    snapshot: &WorldSnapshot,
    friendly_anchor: (i32, i32),
) -> (i32, i32) {
    let mut best: Option<(i64, (i32, i32))> = None;
    for c in &snapshot.enemy_clusters {
        let friendly_splash: i32 = snapshot
            .friendly_points
            .iter()
            .filter(|&&(fp, _)| {
                distance2d(fp.0 - c.center.0, fp.1 - c.center.1) < 4 * WORLD_UNITS_PER_CELL
            })
            .map(|&(_, fv)| fv)
            .sum();
        let d = distance2d(
            c.center.0 - friendly_anchor.0,
            c.center.1 - friendly_anchor.1,
        );
        let score =
            i64::from(c.combat_value) * 3 - i64::from(friendly_splash) * 4 - i64::from(d) / 2;
        if best.is_none_or(|(b, _)| score > b) {
            best = Some((score, c.center));
        }
    }
    best.map_or(friendly_anchor, |(_, pos)| pos)
}

fn roam_waypoint(sim: &Simulation, origin: (i32, i32), rng: &mut BotRng) -> (i32, i32) {
    let center = map_center(sim);
    let jitter_x = rng.next_range(-4 * WORLD_UNITS_PER_CELL, 4 * WORLD_UNITS_PER_CELL);
    let jitter_y = rng.next_range(-4 * WORLD_UNITS_PER_CELL, 4 * WORLD_UNITS_PER_CELL);
    if distance2d(center.0 - origin.0, center.1 - origin.1) < 5 * WORLD_UNITS_PER_CELL {
        (center.0 + jitter_x, center.1 + jitter_y)
    } else {
        center
    }
}

fn map_center(sim: &Simulation) -> (i32, i32) {
    let cw = sim.engine.cells.width.max(sim.engine.mesh_cells.0).max(32);
    let ch = sim.engine.cells.height.max(sim.engine.mesh_cells.1).max(32);
    (
        (cw * WORLD_UNITS_PER_CELL) / 2,
        (ch * WORLD_UNITS_PER_CELL) / 2,
    )
}
