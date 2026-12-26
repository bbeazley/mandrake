use mandrake_rec::{CommandPacket, MAX_WAYPOINTS, WORLD_UNITS_PER_CELL};
use mandrake_sim::Simulation;
use mandrake_sim::engine_move::{arctangent, distance2d};
use mandrake_sim::formations::FormationDefinition;

use super::body_count::{is_enemy_aoe_nearby, partition_vanguard_wings};
use super::formation_spacing::{
    DetonatorGoalSpec, GoalSeparationSpec, choose_detonator_goal, enemy_strength_near,
    is_melee_locked_in_close_combat, is_overextended_vanguard_unit, offset_relative_to_axis,
    partition_stretched_vanguard, record_squad_move, separate_squad_goal, should_send_squad_move,
    unit_ids_combat_value,
};
use super::snapshot::nearest_enemy_position;
use super::{
    CARRIER_THREAT_WEIGHT, DETONATOR_THREAT_WEIGHT, FLANK_THREAT_WEIGHT, MAX_ADVANCE_STEP_WU,
    SquadMemoryState, StrategicPlan, StrategicPosture,
};
use crate::commands::{
    FORMATION_LONG_LINE, FORMATION_LOOSE_LINE, FORMATION_SHORT_LINE, FORMATION_STAGGERED_LINE,
};
use crate::micro::MicroMemoryState;
use crate::myth2::Myth2WorldView;
use crate::params::BotParams;
use crate::roles::RoleCache;
use crate::strategy::WorldSnapshot;
use crate::terrain::{InfluenceGrid, MediaDepth, PathOptions, TerrainGrid};
use crate::world::{BotCommandEncoder, BotWorldView};

pub struct SquadOrderCtx<'a, W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized> {
    pub world: &'a W,
    pub encoder: &'a E,
    pub tick: u32,
    pub bot_net_id: u8,
    pub params: &'a BotParams,
    pub roles: &'a mut RoleCache,
    pub plan: &'a StrategicPlan,
    pub snapshot: &'a WorldSnapshot,
    pub terrain: &'a TerrainGrid,
    pub influence: &'a InfluenceGrid,
    pub micro_memory: &'a MicroMemoryState,
    pub memory: &'a mut SquadMemoryState,
}

pub struct Myth2SquadOrderCtx<'a> {
    pub sim: &'a Simulation,
    pub tick: u32,
    pub bot_net_id: u8,
    pub bot_formation: &'a FormationDefinition,
    pub params: &'a BotParams,
    pub roles: &'a mut RoleCache,
    pub plan: &'a StrategicPlan,
    pub snapshot: &'a WorldSnapshot,
    pub terrain: &'a TerrainGrid,
    pub influence: &'a InfluenceGrid,
    pub micro_memory: &'a MicroMemoryState,
    pub memory: &'a mut SquadMemoryState,
}

pub fn issue_squad_tactical_orders(
    ctx: &mut Myth2SquadOrderCtx<'_>,
    budget_left: usize,
) -> Vec<CommandPacket> {
    let view = Myth2WorldView::with_formation_definition(ctx.sim, *ctx.bot_formation);
    let mut view_ctx = SquadOrderCtx {
        world: &view,
        encoder: &view,
        tick: ctx.tick,
        bot_net_id: ctx.bot_net_id,
        params: ctx.params,
        roles: ctx.roles,
        plan: ctx.plan,
        snapshot: ctx.snapshot,
        terrain: ctx.terrain,
        influence: ctx.influence,
        micro_memory: ctx.micro_memory,
        memory: ctx.memory,
    };
    issue_squad_tactical_orders_view(&mut view_ctx, budget_left)
}

pub fn issue_squad_tactical_orders_view<W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized>(
    ctx: &mut SquadOrderCtx<'_, W, E>,
    budget_left: usize,
) -> Vec<CommandPacket> {
    let SquadOrderCtx {
        world,
        encoder,
        tick,
        bot_net_id,
        params,
        roles,
        plan,
        snapshot,
        terrain,
        influence,
        micro_memory,
        memory,
    } = ctx;
    let (tick, bot_net_id) = (*tick, *bot_net_id);
    let (world, encoder, params, plan, snapshot, terrain, influence, micro_memory) = (
        *world,
        *encoder,
        *params,
        *plan,
        *snapshot,
        *terrain,
        *influence,
        *micro_memory,
    );
    if budget_left == 0 {
        return Vec::new();
    }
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
        } => {
            let threat = nearest_enemy_position(snapshot, snapshot.army_center)
                .or_else(|| nearest_enemy_position(snapshot, stage_pos))
                .unwrap_or(hill_pos);
            (stage_pos, threat, false, None)
        }
        StrategicPosture::ControlTerritories {
            primary_flag,
            capture_radius,
            threat_pos,
            ..
        } => {
            let dx = threat_pos.0 - primary_flag.0;
            let dy = threat_pos.1 - primary_flag.1;
            let d = distance2d(dx, dy).max(1);
            let ring_offset = (capture_radius / 3).min(WORLD_UNITS_PER_CELL + 256);
            let rim = (
                primary_flag.0 + ((i64::from(dx) * i64::from(ring_offset)) / i64::from(d)) as i32,
                primary_flag.1 + ((i64::from(dy) * i64::from(ring_offset)) / i64::from(d)) as i32,
            );
            (rim, threat_pos, true, None)
        }
        StrategicPosture::RallyFlags {
            primary_flag,
            screen_pos,
            threat_pos,
            ..
        } => {
            let anchor = if snapshot.friendly_vanguard.is_empty() {
                primary_flag
            } else {
                screen_pos
            };
            (anchor, threat_pos, true, None)
        }
        StrategicPosture::EscortStampede {
            goal_flag,
            threat_pos,
            ..
        } => (goal_flag, threat_pos, true, None),
        StrategicPosture::HuntPrey {
            prey_pos,
            threat_pos,
        } => {
            let anchor = terrain.choose_vanguard_anchor(
                snapshot.army_center,
                prey_pos,
                MAX_ADVANCE_STEP_WU,
                influence,
            );
            (anchor, threat_pos, false, None)
        }
        StrategicPosture::StealTheBacon {
            we_hold,
            escort_pos,
            endgame,
            threat_pos,
            ..
        } => (escort_pos, threat_pos, endgame || !we_hold, None),
        StrategicPosture::CaptureBalls {
            defend_pos,
            threat_pos,
            ..
        } => (defend_pos, threat_pos, true, None),
        StrategicPosture::AssassinHunt { enemy_vip_pos, .. } => {
            let anchor = terrain.choose_vanguard_anchor(
                snapshot.army_center,
                enemy_vip_pos,
                MAX_ADVANCE_STEP_WU,
                influence,
            );
            (anchor, enemy_vip_pos, false, None)
        }
        StrategicPosture::CaptureTheFlag {
            attack_flag,
            home_under_threat,
            defense_pos,
            threat_pos,
            ..
        } => {
            let anchor = if !home_under_threat && let Some(target) = attack_flag {
                terrain.choose_vanguard_anchor(
                    snapshot.army_center,
                    target,
                    MAX_ADVANCE_STEP_WU,
                    influence,
                )
            } else {
                defense_pos
            };
            (anchor, threat_pos, true, None)
        }
        StrategicPosture::BallsOnParade {
            defense_pos,
            threat_pos,
            ..
        } => (defense_pos, threat_pos, true, None),
    };

    if let StrategicPosture::AssassinHunt {
        vip_safe_pos,
        threat_pos: vip_threat,
        ..
    } = plan.posture
        && !snapshot.friendly_vips.is_empty()
        && out.len() < budget_left
    {
        let vip_ids: Vec<u16> = snapshot
            .friendly_vips
            .iter()
            .copied()
            .filter_map(|idx| {
                let u = world.unit(idx)?;
                (!micro_memory.is_unit_micro_moving(u.id, tick)).then_some(u.id)
            })
            .collect();
        if !vip_ids.is_empty() {
            let vip_facing = arctangent(
                vip_threat.0.wrapping_sub(vip_safe_pos.0),
                vip_threat.1.wrapping_sub(vip_safe_pos.1),
            );
            let start = squad_center_for_ids(
                world,
                &snapshot.friendly_vips,
                &vip_ids,
                snapshot.army_center,
            );
            if should_send_squad_move(
                &memory.vip,
                start,
                vip_safe_pos,
                vip_facing,
                vip_ids.len(),
                tick,
                hysteresis_wu,
            ) {
                let waypoints = terrain.plan_waypoints(
                    start,
                    vip_safe_pos,
                    Some(influence),
                    PathOptions {
                        avoid_wet: false,
                        enemy_threat_weight: CARRIER_THREAT_WEIGHT,
                        max_waypoints: MAX_WAYPOINTS,
                    },
                );
                if let Some(pkt) = encoder.encode_movement(
                    bot_net_id,
                    &vip_ids,
                    &waypoints,
                    None,
                    Some(vip_facing),
                ) {
                    record_squad_move(
                        &mut memory.vip,
                        vip_safe_pos,
                        vip_facing,
                        vip_ids.len(),
                        tick,
                    );
                    out.push(pkt);
                }
            }
        }
    }

    let aoe_nearby = is_enemy_aoe_nearby(
        snapshot,
        vanguard_goal,
        params.aoe_loose_formation_radius_wu,
    );

    if !snapshot.friendly_vanguard.is_empty() && out.len() < budget_left {
        let mut free_indices: Vec<usize> = snapshot
            .friendly_vanguard
            .iter()
            .copied()
            .filter(|&idx| {
                world.unit(idx).is_some_and(|u| {
                    !micro_memory.is_unit_micro_moving(u.id, tick)
                        && !micro_memory.is_unit_held_for_wight_pop(u.id)
                        && !is_melee_locked_in_close_combat(
                            world,
                            roles,
                            idx,
                            plan,
                            snapshot,
                            vanguard_goal,
                        )
                })
            })
            .collect();

        let mut handled_regroup = false;
        if !matches!(plan.posture, StrategicPosture::CommitHill { .. })
            && !snapshot.enemy_clusters.is_empty()
            && snapshot.friendly_points.len() >= 4
        {
            let mut overextended_indices = Vec::new();
            free_indices.retain(|&idx| {
                if is_overextended_vanguard_unit(world, idx, snapshot) {
                    overextended_indices.push(idx);
                    false
                } else {
                    true
                }
            });
            if !overextended_indices.is_empty() && out.len() < budget_left {
                handled_regroup = true;
                let overextended_ids: Vec<u16> = overextended_indices
                    .iter()
                    .filter_map(|&idx| world.unit(idx).map(|u| u.id))
                    .collect();
                if !overextended_ids.is_empty() {
                    let regroup_goal = snapshot.army_center;
                    let regroup_facing = arctangent(
                        threat_pos.0.wrapping_sub(regroup_goal.0),
                        threat_pos.1.wrapping_sub(regroup_goal.1),
                    );
                    let start = squad_center_for_ids(
                        world,
                        &overextended_indices,
                        &overextended_ids,
                        snapshot.army_center,
                    );
                    if should_send_squad_move(
                        &memory.vanguard_regroup,
                        start,
                        regroup_goal,
                        regroup_facing,
                        overextended_ids.len(),
                        tick,
                        hysteresis_wu,
                    ) {
                        let waypoints = terrain.plan_waypoints(
                            start,
                            regroup_goal,
                            Some(influence),
                            PathOptions {
                                avoid_wet: false,
                                enemy_threat_weight: FLANK_THREAT_WEIGHT,
                                max_waypoints: MAX_WAYPOINTS,
                            },
                        );
                        if let Some(pkt) = encoder.encode_movement(
                            bot_net_id,
                            &overextended_ids,
                            &waypoints,
                            Some(FORMATION_SHORT_LINE),
                            Some(regroup_facing),
                        ) {
                            record_squad_move(
                                &mut memory.vanguard_regroup,
                                regroup_goal,
                                regroup_facing,
                                overextended_ids.len(),
                                tick,
                            );
                            out.push(pkt);
                        }
                    }
                }
            }
        }

        let cohesive_march_posture = matches!(
            plan.posture,
            StrategicPosture::Advance { .. }
                | StrategicPosture::FlankAttack { .. }
                | StrategicPosture::ControlHill { .. }
                | StrategicPosture::ControlTerritories { .. }
                | StrategicPosture::HuntPrey { .. }
                | StrategicPosture::AssassinHunt { .. }
                | StrategicPosture::CaptureTheFlag { .. }
        );
        if !handled_regroup
            && cohesive_march_posture
            && !snapshot.enemy_clusters.is_empty()
            && free_indices.len() >= 2
            && out.len() < budget_left
            && let Some((paced_indices, rally_goal)) = partition_stretched_vanguard(
                world,
                roles,
                &free_indices,
                snapshot,
                terrain,
                influence,
                threat_pos,
            )
        {
            free_indices.retain(|idx| !paced_indices.contains(idx));
            let paced_ids: Vec<u16> = paced_indices
                .iter()
                .filter_map(|&idx| world.unit(idx).map(|u| u.id))
                .collect();
            if !paced_ids.is_empty() {
                let rally_facing = arctangent(
                    threat_pos.0.wrapping_sub(rally_goal.0),
                    threat_pos.1.wrapping_sub(rally_goal.1),
                );
                let pace_form = if aoe_nearby {
                    FORMATION_LOOSE_LINE
                } else if paced_ids.len() <= 5 {
                    FORMATION_SHORT_LINE
                } else {
                    FORMATION_LONG_LINE
                };
                let start =
                    squad_center_for_ids(world, &paced_indices, &paced_ids, snapshot.army_center);
                if should_send_squad_move(
                    &memory.vanguard_regroup,
                    start,
                    rally_goal,
                    rally_facing,
                    paced_ids.len(),
                    tick,
                    hysteresis_wu,
                ) {
                    let waypoints =
                        terrain.plan_waypoints(start, rally_goal, None, PathOptions::default());
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &paced_ids,
                        &waypoints,
                        Some(pace_form),
                        Some(rally_facing),
                    ) {
                        record_squad_move(
                            &mut memory.vanguard_regroup,
                            rally_goal,
                            rally_facing,
                            paced_ids.len(),
                            tick,
                        );
                        out.push(pkt);
                    }
                }
            }
        }

        if let StrategicPosture::FlankAttack {
            center_goal,
            flank_goal,
            scout_goal,
            threat_pos,
        } = plan.posture
            && free_indices.len() >= 2
        {
            let (mut center_ids, mut flank_ids, mut scout_id) =
                partition_vanguard_wings(world, roles, &free_indices, params, scout_goal.is_some());

            if !flank_ids.is_empty() && flank_ids.len() <= 2 {
                let flank_val = unit_ids_combat_value(world, roles, &free_indices, &flank_ids);
                let (enemy_val, enemy_count) =
                    enemy_strength_near(snapshot, flank_goal, 7 * WORLD_UNITS_PER_CELL);
                if enemy_count >= 3
                    && enemy_val > flank_val.saturating_mul(2)
                    && snapshot.our_value > flank_val.saturating_mul(2)
                {
                    center_ids.append(&mut flank_ids);
                }
            }
            if let (Some(sid), Some(s_goal)) = (scout_id, scout_goal) {
                let scout_val = unit_ids_combat_value(world, roles, &free_indices, &[sid]);
                let (enemy_val, enemy_count) =
                    enemy_strength_near(snapshot, s_goal, 7 * WORLD_UNITS_PER_CELL);
                if enemy_count >= 4
                    && enemy_val > scout_val.saturating_mul(3)
                    && snapshot.our_value > scout_val.saturating_mul(2)
                {
                    center_ids.push(sid);
                    scout_id = None;
                }
            }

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
            if !center_ids.is_empty() && out.len() < budget_left {
                let start =
                    squad_center_for_ids(world, &free_indices, &center_ids, snapshot.army_center);
                if should_send_squad_move(
                    &memory.vanguard,
                    start,
                    center_goal,
                    center_facing,
                    center_ids.len(),
                    tick,
                    hysteresis_wu,
                ) {
                    let waypoints =
                        terrain.plan_waypoints(start, center_goal, None, PathOptions::default());
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &center_ids,
                        &waypoints,
                        Some(center_form),
                        Some(center_facing),
                    ) {
                        record_squad_move(
                            &mut memory.vanguard,
                            center_goal,
                            center_facing,
                            center_ids.len(),
                            tick,
                        );
                        out.push(pkt);
                    }
                }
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
            if !flank_ids.is_empty() && out.len() < budget_left {
                let start =
                    squad_center_for_ids(world, &free_indices, &flank_ids, snapshot.army_center);
                if should_send_squad_move(
                    &memory.vanguard_flank,
                    start,
                    flank_goal,
                    flank_facing,
                    flank_ids.len(),
                    tick,
                    hysteresis_wu,
                ) {
                    let waypoints = terrain.plan_waypoints(
                        start,
                        flank_goal,
                        Some(influence),
                        PathOptions {
                            avoid_wet: false,
                            enemy_threat_weight: FLANK_THREAT_WEIGHT,
                            max_waypoints: MAX_WAYPOINTS,
                        },
                    );
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &flank_ids,
                        &waypoints,
                        Some(flank_form),
                        Some(flank_facing),
                    ) {
                        record_squad_move(
                            &mut memory.vanguard_flank,
                            flank_goal,
                            flank_facing,
                            flank_ids.len(),
                            tick,
                        );
                        out.push(pkt);
                    }
                }
            }

            if let (Some(sid), Some(s_goal)) = (scout_id, scout_goal)
                && out.len() < budget_left
            {
                let s_facing = arctangent(
                    threat_pos.0.wrapping_sub(s_goal.0),
                    threat_pos.1.wrapping_sub(s_goal.1),
                );
                let start =
                    squad_center_for_ids(world, &free_indices, &[sid], snapshot.army_center);
                if should_send_squad_move(
                    &memory.vanguard_scout,
                    start,
                    s_goal,
                    s_facing,
                    1,
                    tick,
                    hysteresis_wu,
                ) {
                    let waypoints = terrain.plan_waypoints(
                        start,
                        s_goal,
                        Some(influence),
                        PathOptions {
                            avoid_wet: false,
                            enemy_threat_weight: FLANK_THREAT_WEIGHT,
                            max_waypoints: MAX_WAYPOINTS,
                        },
                    );
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &[sid],
                        &waypoints,
                        None,
                        Some(s_facing),
                    ) {
                        record_squad_move(&mut memory.vanguard_scout, s_goal, s_facing, 1, tick);
                        out.push(pkt);
                    }
                }
            }
        } else if let StrategicPosture::ControlTerritories {
            secondary_flag: Some(sec_flag),
            threat_pos,
            ..
        } = plan.posture
            && free_indices.len() >= 2
        {
            let (main_ids, sec_ids, _) =
                partition_vanguard_wings(world, roles, &free_indices, params, false);
            let main_facing = arctangent(
                threat_pos.0.wrapping_sub(vanguard_goal.0),
                threat_pos.1.wrapping_sub(vanguard_goal.1),
            );
            if !main_ids.is_empty() && out.len() < budget_left {
                let start =
                    squad_center_for_ids(world, &free_indices, &main_ids, snapshot.army_center);
                if should_send_squad_move(
                    &memory.vanguard,
                    start,
                    vanguard_goal,
                    main_facing,
                    main_ids.len(),
                    tick,
                    hysteresis_wu,
                ) {
                    let waypoints =
                        terrain.plan_waypoints(start, vanguard_goal, None, PathOptions::default());
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &main_ids,
                        &waypoints,
                        Some(FORMATION_SHORT_LINE),
                        Some(main_facing),
                    ) {
                        record_squad_move(
                            &mut memory.vanguard,
                            vanguard_goal,
                            main_facing,
                            main_ids.len(),
                            tick,
                        );
                        out.push(pkt);
                    }
                }
            }
            let sec_facing = arctangent(
                threat_pos.0.wrapping_sub(sec_flag.0),
                threat_pos.1.wrapping_sub(sec_flag.1),
            );
            if !sec_ids.is_empty() && out.len() < budget_left {
                let start =
                    squad_center_for_ids(world, &free_indices, &sec_ids, snapshot.army_center);
                if should_send_squad_move(
                    &memory.vanguard_flank,
                    start,
                    sec_flag,
                    sec_facing,
                    sec_ids.len(),
                    tick,
                    hysteresis_wu,
                ) {
                    let waypoints = terrain.plan_waypoints(
                        start,
                        sec_flag,
                        Some(influence),
                        PathOptions {
                            avoid_wet: false,
                            enemy_threat_weight: FLANK_THREAT_WEIGHT,
                            max_waypoints: MAX_WAYPOINTS,
                        },
                    );
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &sec_ids,
                        &waypoints,
                        Some(FORMATION_SHORT_LINE),
                        Some(sec_facing),
                    ) {
                        record_squad_move(
                            &mut memory.vanguard_flank,
                            sec_flag,
                            sec_facing,
                            sec_ids.len(),
                            tick,
                        );
                        out.push(pkt);
                    }
                }
            }
        } else if let StrategicPosture::RallyFlags {
            primary_flag,
            secondary_flag,
            screen_pos,
            threat_pos,
        } = plan.posture
            && !free_indices.is_empty()
        {
            let mut by_speed = free_indices.clone();
            by_speed.sort_by_key(|&idx| {
                let p = roles.unit_profile(world, idx);
                let dist = world.unit(idx).map_or(i32::MAX, |u| {
                    distance2d(u.position.0 - primary_flag.0, u.position.1 - primary_flag.1)
                });
                (-p.base_speed, dist)
            });
            let runner1 = by_speed.remove(0);
            if let Some(u) = world.unit(runner1)
                && out.len() < budget_left
            {
                let r1_facing = arctangent(
                    primary_flag.0.wrapping_sub(u.position.0),
                    primary_flag.1.wrapping_sub(u.position.1),
                );
                if should_send_squad_move(
                    &memory.vanguard_scout,
                    u.position,
                    primary_flag,
                    r1_facing,
                    1,
                    tick,
                    hysteresis_wu,
                ) {
                    let waypoints = terrain.plan_waypoints(
                        u.position,
                        primary_flag,
                        Some(influence),
                        PathOptions {
                            avoid_wet: false,
                            enemy_threat_weight: CARRIER_THREAT_WEIGHT,
                            max_waypoints: MAX_WAYPOINTS,
                        },
                    );
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &[u.id],
                        &waypoints,
                        None,
                        Some(r1_facing),
                    ) {
                        record_squad_move(
                            &mut memory.vanguard_scout,
                            primary_flag,
                            r1_facing,
                            1,
                            tick,
                        );
                        out.push(pkt);
                    }
                }
            }
            if let Some(sec_flag) = secondary_flag
                && !by_speed.is_empty()
                && out.len() < budget_left
            {
                by_speed.sort_by_key(|&idx| {
                    let p = roles.unit_profile(world, idx);
                    let dist = world.unit(idx).map_or(i32::MAX, |u| {
                        distance2d(u.position.0 - sec_flag.0, u.position.1 - sec_flag.1)
                    });
                    (-p.base_speed, dist)
                });
                let runner2 = by_speed.remove(0);
                if let Some(u) = world.unit(runner2) {
                    let r2_facing = arctangent(
                        sec_flag.0.wrapping_sub(u.position.0),
                        sec_flag.1.wrapping_sub(u.position.1),
                    );
                    if should_send_squad_move(
                        &memory.vanguard_flank,
                        u.position,
                        sec_flag,
                        r2_facing,
                        1,
                        tick,
                        hysteresis_wu,
                    ) {
                        let waypoints = terrain.plan_waypoints(
                            u.position,
                            sec_flag,
                            Some(influence),
                            PathOptions {
                                avoid_wet: false,
                                enemy_threat_weight: CARRIER_THREAT_WEIGHT,
                                max_waypoints: MAX_WAYPOINTS,
                            },
                        );
                        if let Some(pkt) = encoder.encode_movement(
                            bot_net_id,
                            &[u.id],
                            &waypoints,
                            None,
                            Some(r2_facing),
                        ) {
                            record_squad_move(
                                &mut memory.vanguard_flank,
                                sec_flag,
                                r2_facing,
                                1,
                                tick,
                            );
                            out.push(pkt);
                        }
                    }
                }
            }
            let screen_ids: Vec<u16> = by_speed
                .iter()
                .filter_map(|&idx| world.unit(idx).map(|u| u.id))
                .collect();
            if !screen_ids.is_empty() && out.len() < budget_left {
                let screen_facing = arctangent(
                    threat_pos.0.wrapping_sub(screen_pos.0),
                    threat_pos.1.wrapping_sub(screen_pos.1),
                );
                let form = if screen_ids.len() <= 5 {
                    FORMATION_SHORT_LINE
                } else {
                    FORMATION_LONG_LINE
                };
                let start =
                    squad_center_for_ids(world, &by_speed, &screen_ids, snapshot.army_center);
                if should_send_squad_move(
                    &memory.vanguard,
                    start,
                    screen_pos,
                    screen_facing,
                    screen_ids.len(),
                    tick,
                    hysteresis_wu,
                ) {
                    let waypoints =
                        terrain.plan_waypoints(start, screen_pos, None, PathOptions::default());
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &screen_ids,
                        &waypoints,
                        Some(form),
                        Some(screen_facing),
                    ) {
                        record_squad_move(
                            &mut memory.vanguard,
                            screen_pos,
                            screen_facing,
                            screen_ids.len(),
                            tick,
                        );
                        out.push(pkt);
                    }
                }
            }
        } else if let StrategicPosture::EscortStampede {
            goal_flag,
            escort_pos,
            threat_pos,
            ..
        } = plan.posture
            && !free_indices.is_empty()
        {
            let mut runner_ids = Vec::new();
            let mut escort_ids = Vec::new();
            for &idx in &free_indices {
                if let Some(u) = world.unit(idx) {
                    if u.is_vip {
                        runner_ids.push(u.id);
                    } else {
                        escort_ids.push(u.id);
                    }
                }
            }
            if runner_ids.is_empty() {
                runner_ids = escort_ids;
                escort_ids = Vec::new();
            }
            let run_facing = arctangent(
                goal_flag.0.wrapping_sub(snapshot.army_center.0),
                goal_flag.1.wrapping_sub(snapshot.army_center.1),
            );
            if !runner_ids.is_empty() && out.len() < budget_left {
                let start =
                    squad_center_for_ids(world, &free_indices, &runner_ids, snapshot.army_center);
                if should_send_squad_move(
                    &memory.vanguard_flank,
                    start,
                    goal_flag,
                    run_facing,
                    runner_ids.len(),
                    tick,
                    hysteresis_wu,
                ) {
                    let waypoints = terrain.plan_waypoints(
                        start,
                        goal_flag,
                        Some(influence),
                        PathOptions {
                            avoid_wet: false,
                            enemy_threat_weight: CARRIER_THREAT_WEIGHT,
                            max_waypoints: MAX_WAYPOINTS,
                        },
                    );
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &runner_ids,
                        &waypoints,
                        Some(FORMATION_SHORT_LINE),
                        Some(run_facing),
                    ) {
                        record_squad_move(
                            &mut memory.vanguard_flank,
                            goal_flag,
                            run_facing,
                            runner_ids.len(),
                            tick,
                        );
                        out.push(pkt);
                    }
                }
            }
            if !escort_ids.is_empty() && out.len() < budget_left {
                let escort_facing = arctangent(
                    threat_pos.0.wrapping_sub(escort_pos.0),
                    threat_pos.1.wrapping_sub(escort_pos.1),
                );
                let start =
                    squad_center_for_ids(world, &free_indices, &escort_ids, snapshot.army_center);
                if should_send_squad_move(
                    &memory.vanguard,
                    start,
                    escort_pos,
                    escort_facing,
                    escort_ids.len(),
                    tick,
                    hysteresis_wu,
                ) {
                    let waypoints =
                        terrain.plan_waypoints(start, escort_pos, None, PathOptions::default());
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &escort_ids,
                        &waypoints,
                        Some(FORMATION_SHORT_LINE),
                        Some(escort_facing),
                    ) {
                        record_squad_move(
                            &mut memory.vanguard,
                            escort_pos,
                            escort_facing,
                            escort_ids.len(),
                            tick,
                        );
                        out.push(pkt);
                    }
                }
            }
        } else if let StrategicPosture::StealTheBacon {
            ball_pos,
            ball_object,
            holder_team,
            we_hold,
            escort_pos,
            keep_away_pos,
            threat_pos,
            ..
        } = plan.posture
            && !free_indices.is_empty()
        {
            let mut remaining = free_indices;
            if holder_team < 0 {
                let best_pos = remaining
                    .iter()
                    .enumerate()
                    .max_by_key(|&(_, &idx)| {
                        let p = roles.unit_profile(world, idx);
                        let (hp, dist) = world.unit(idx).map_or((0, i32::MAX), |u| {
                            (
                                u.health,
                                distance2d(u.position.0 - ball_pos.0, u.position.1 - ball_pos.1),
                            )
                        });
                        p.base_speed * 2 + hp / 4 - dist / 16
                    })
                    .map(|(pos, _)| pos);
                if let Some(pos) = best_pos {
                    let carrier_idx = remaining.remove(pos);
                    if let Some(u) = world.unit(carrier_idx)
                        && out.len() < budget_left
                    {
                        let facing = arctangent(
                            ball_pos.0.wrapping_sub(u.position.0),
                            ball_pos.1.wrapping_sub(u.position.1),
                        );
                        if should_send_squad_move(
                            &memory.vanguard_scout,
                            u.position,
                            ball_pos,
                            facing,
                            1,
                            tick,
                            hysteresis_wu,
                        ) {
                            let pkt = ball_object
                                .and_then(|(obj_idx, obj_id)| {
                                    encoder.encode_pick_up(bot_net_id, obj_idx, obj_id, &[u.id])
                                })
                                .or_else(|| {
                                    let waypoints = terrain.plan_waypoints(
                                        u.position,
                                        ball_pos,
                                        Some(influence),
                                        PathOptions {
                                            avoid_wet: false,
                                            enemy_threat_weight: FLANK_THREAT_WEIGHT,
                                            max_waypoints: MAX_WAYPOINTS,
                                        },
                                    );
                                    encoder.encode_movement(
                                        bot_net_id,
                                        &[u.id],
                                        &waypoints,
                                        None,
                                        Some(facing),
                                    )
                                });
                            if let Some(pkt) = pkt {
                                record_squad_move(
                                    &mut memory.vanguard_scout,
                                    ball_pos,
                                    facing,
                                    1,
                                    tick,
                                );
                                out.push(pkt);
                            }
                        }
                    }
                }
            } else if we_hold {
                let carrier_pos = remaining
                    .iter()
                    .enumerate()
                    .filter_map(|(pos, &idx)| {
                        let u = world.unit(idx)?;
                        let d = distance2d(u.position.0 - ball_pos.0, u.position.1 - ball_pos.1);
                        (d <= 2 * WORLD_UNITS_PER_CELL).then_some((d, pos))
                    })
                    .min_by_key(|&(d, _)| d)
                    .map(|(_, pos)| pos);
                if let Some(pos) = carrier_pos {
                    let carrier_idx = remaining.remove(pos);
                    if let Some(u) = world.unit(carrier_idx)
                        && out.len() < budget_left
                    {
                        let facing = arctangent(
                            threat_pos.0.wrapping_sub(keep_away_pos.0),
                            threat_pos.1.wrapping_sub(keep_away_pos.1),
                        );
                        if should_send_squad_move(
                            &memory.vanguard_scout,
                            u.position,
                            keep_away_pos,
                            facing,
                            1,
                            tick,
                            hysteresis_wu,
                        ) {
                            let waypoints = terrain.plan_waypoints(
                                u.position,
                                keep_away_pos,
                                Some(influence),
                                PathOptions {
                                    avoid_wet: false,
                                    enemy_threat_weight: CARRIER_THREAT_WEIGHT,
                                    max_waypoints: MAX_WAYPOINTS,
                                },
                            );
                            if let Some(pkt) = encoder.encode_movement(
                                bot_net_id,
                                &[u.id],
                                &waypoints,
                                None,
                                Some(facing),
                            ) {
                                record_squad_move(
                                    &mut memory.vanguard_scout,
                                    keep_away_pos,
                                    facing,
                                    1,
                                    tick,
                                );
                                out.push(pkt);
                            }
                        }
                    }
                }
            }

            let escort_ids: Vec<u16> = remaining
                .iter()
                .filter_map(|&idx| world.unit(idx).map(|u| u.id))
                .collect();
            if !escort_ids.is_empty() && out.len() < budget_left {
                let escort_facing = arctangent(
                    threat_pos.0.wrapping_sub(escort_pos.0),
                    threat_pos.1.wrapping_sub(escort_pos.1),
                );
                let form = if escort_ids.len() <= 5 {
                    FORMATION_SHORT_LINE
                } else {
                    FORMATION_LONG_LINE
                };
                let start =
                    squad_center_for_ids(world, &remaining, &escort_ids, snapshot.army_center);
                if should_send_squad_move(
                    &memory.vanguard,
                    start,
                    escort_pos,
                    escort_facing,
                    escort_ids.len(),
                    tick,
                    hysteresis_wu,
                ) {
                    let waypoints =
                        terrain.plan_waypoints(start, escort_pos, None, PathOptions::default());
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &escort_ids,
                        &waypoints,
                        Some(form),
                        Some(escort_facing),
                    ) {
                        record_squad_move(
                            &mut memory.vanguard,
                            escort_pos,
                            escort_facing,
                            escort_ids.len(),
                            tick,
                        );
                        out.push(pkt);
                    }
                }
            }
        } else if let StrategicPosture::CaptureBalls {
            goal_center,
            pickup_ball_pos,
            pickup_ball_object,
            carried_ball_pos,
            defend_pos,
            threat_pos,
        } = plan.posture
            && !free_indices.is_empty()
        {
            let mut remaining = free_indices;
            if let Some(cpos) = carried_ball_pos {
                let carrier_pos = remaining
                    .iter()
                    .enumerate()
                    .filter_map(|(pos, &idx)| {
                        let u = world.unit(idx)?;
                        let d = distance2d(u.position.0 - cpos.0, u.position.1 - cpos.1);
                        (d <= 2 * WORLD_UNITS_PER_CELL).then_some((d, pos))
                    })
                    .min_by_key(|&(d, _)| d)
                    .map(|(_, pos)| pos);
                if let Some(pos) = carrier_pos {
                    let carrier_idx = remaining.remove(pos);
                    if let Some(u) = world.unit(carrier_idx)
                        && out.len() < budget_left
                    {
                        let facing = arctangent(
                            goal_center.0.wrapping_sub(u.position.0),
                            goal_center.1.wrapping_sub(u.position.1),
                        );
                        if should_send_squad_move(
                            &memory.vanguard_flank,
                            u.position,
                            goal_center,
                            facing,
                            1,
                            tick,
                            hysteresis_wu,
                        ) {
                            let waypoints = terrain.plan_waypoints(
                                u.position,
                                goal_center,
                                Some(influence),
                                PathOptions {
                                    avoid_wet: false,
                                    enemy_threat_weight: CARRIER_THREAT_WEIGHT,
                                    max_waypoints: MAX_WAYPOINTS,
                                },
                            );
                            if let Some(pkt) = encoder.encode_movement(
                                bot_net_id,
                                &[u.id],
                                &waypoints,
                                None,
                                Some(facing),
                            ) {
                                record_squad_move(
                                    &mut memory.vanguard_flank,
                                    goal_center,
                                    facing,
                                    1,
                                    tick,
                                );
                                out.push(pkt);
                            }
                        }
                    }
                }
            }

            if let Some(ppos) = pickup_ball_pos
                && !remaining.is_empty()
                && out.len() < budget_left
            {
                let runner_pos = remaining
                    .iter()
                    .enumerate()
                    .max_by_key(|&(_, &idx)| {
                        let p = roles.unit_profile(world, idx);
                        let dist = world.unit(idx).map_or(i32::MAX, |u| {
                            distance2d(u.position.0 - ppos.0, u.position.1 - ppos.1)
                        });
                        p.base_speed * 2 - dist / 16
                    })
                    .map(|(pos, _)| pos);
                if let Some(pos) = runner_pos {
                    let runner_idx = remaining.remove(pos);
                    if let Some(u) = world.unit(runner_idx) {
                        let facing = arctangent(
                            ppos.0.wrapping_sub(u.position.0),
                            ppos.1.wrapping_sub(u.position.1),
                        );
                        if should_send_squad_move(
                            &memory.vanguard_scout,
                            u.position,
                            ppos,
                            facing,
                            1,
                            tick,
                            hysteresis_wu,
                        ) {
                            let pkt = pickup_ball_object
                                .and_then(|(obj_idx, obj_id)| {
                                    encoder.encode_pick_up(bot_net_id, obj_idx, obj_id, &[u.id])
                                })
                                .or_else(|| {
                                    let waypoints = terrain.plan_waypoints(
                                        u.position,
                                        ppos,
                                        Some(influence),
                                        PathOptions {
                                            avoid_wet: false,
                                            enemy_threat_weight: FLANK_THREAT_WEIGHT,
                                            max_waypoints: MAX_WAYPOINTS,
                                        },
                                    );
                                    encoder.encode_movement(
                                        bot_net_id,
                                        &[u.id],
                                        &waypoints,
                                        None,
                                        Some(facing),
                                    )
                                });
                            if let Some(pkt) = pkt {
                                record_squad_move(
                                    &mut memory.vanguard_scout,
                                    ppos,
                                    facing,
                                    1,
                                    tick,
                                );
                                out.push(pkt);
                            }
                        }
                    }
                }
            }

            let defend_ids: Vec<u16> = remaining
                .iter()
                .filter_map(|&idx| world.unit(idx).map(|u| u.id))
                .collect();
            if !defend_ids.is_empty() && out.len() < budget_left {
                let defend_facing = arctangent(
                    threat_pos.0.wrapping_sub(defend_pos.0),
                    threat_pos.1.wrapping_sub(defend_pos.1),
                );
                let form = if defend_ids.len() <= 5 {
                    FORMATION_SHORT_LINE
                } else {
                    FORMATION_LONG_LINE
                };
                let start =
                    squad_center_for_ids(world, &remaining, &defend_ids, snapshot.army_center);
                if should_send_squad_move(
                    &memory.vanguard,
                    start,
                    defend_pos,
                    defend_facing,
                    defend_ids.len(),
                    tick,
                    hysteresis_wu,
                ) {
                    let waypoints =
                        terrain.plan_waypoints(start, defend_pos, None, PathOptions::default());
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &defend_ids,
                        &waypoints,
                        Some(form),
                        Some(defend_facing),
                    ) {
                        record_squad_move(
                            &mut memory.vanguard,
                            defend_pos,
                            defend_facing,
                            defend_ids.len(),
                            tick,
                        );
                        out.push(pkt);
                    }
                }
            }
        } else if let StrategicPosture::CaptureTheFlag {
            home_flag: Some(hf),
            attack_flag: Some(af),
            home_under_threat,
            defense_pos,
            threat_pos,
        } = plan.posture
            && free_indices.len() >= 2
        {
            let mut by_home_dist = free_indices;
            by_home_dist.sort_by_key(|&idx| {
                world.unit(idx).map_or(i32::MAX, |u| {
                    distance2d(u.position.0 - hf.0, u.position.1 - hf.1)
                })
            });
            let defense_count = if home_under_threat {
                ((by_home_dist.len() * 3 + 2) / 4).max(1)
            } else {
                (by_home_dist.len() / 3)
                    .max(1)
                    .min(by_home_dist.len().saturating_sub(1))
            };
            let defense_ids: Vec<u16> = by_home_dist[..defense_count]
                .iter()
                .filter_map(|&idx| world.unit(idx).map(|u| u.id))
                .collect();
            let attack_slots = &by_home_dist[defense_count..];
            let attack_ids: Vec<u16> = attack_slots
                .iter()
                .filter_map(|&idx| world.unit(idx).map(|u| u.id))
                .collect();

            if !defense_ids.is_empty() && out.len() < budget_left {
                let def_threat = nearest_enemy_position(snapshot, hf).unwrap_or(threat_pos);
                let def_facing = arctangent(
                    def_threat.0.wrapping_sub(defense_pos.0),
                    def_threat.1.wrapping_sub(defense_pos.1),
                );
                let form = if defense_ids.len() <= 5 {
                    FORMATION_SHORT_LINE
                } else {
                    FORMATION_LONG_LINE
                };
                let start = squad_center_for_ids(
                    world,
                    &by_home_dist[..defense_count],
                    &defense_ids,
                    snapshot.army_center,
                );
                if should_send_squad_move(
                    &memory.vanguard,
                    start,
                    defense_pos,
                    def_facing,
                    defense_ids.len(),
                    tick,
                    hysteresis_wu,
                ) {
                    let waypoints =
                        terrain.plan_waypoints(start, defense_pos, None, PathOptions::default());
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &defense_ids,
                        &waypoints,
                        Some(form),
                        Some(def_facing),
                    ) {
                        record_squad_move(
                            &mut memory.vanguard,
                            defense_pos,
                            def_facing,
                            defense_ids.len(),
                            tick,
                        );
                        out.push(pkt);
                    }
                }
            }

            if !attack_ids.is_empty() && out.len() < budget_left {
                let atk_center = crate::world::unit_centerpoint(world, attack_slots);
                let attack_goal =
                    terrain.choose_vanguard_anchor(atk_center, af, MAX_ADVANCE_STEP_WU, influence);
                let atk_facing = arctangent(
                    af.0.wrapping_sub(attack_goal.0),
                    af.1.wrapping_sub(attack_goal.1),
                );
                let form = if attack_ids.len() <= 5 {
                    FORMATION_SHORT_LINE
                } else {
                    FORMATION_LONG_LINE
                };
                if should_send_squad_move(
                    &memory.vanguard_flank,
                    atk_center,
                    attack_goal,
                    atk_facing,
                    attack_ids.len(),
                    tick,
                    hysteresis_wu,
                ) {
                    let waypoints = terrain.plan_waypoints(
                        atk_center,
                        attack_goal,
                        Some(influence),
                        PathOptions {
                            avoid_wet: false,
                            enemy_threat_weight: FLANK_THREAT_WEIGHT,
                            max_waypoints: MAX_WAYPOINTS,
                        },
                    );
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &attack_ids,
                        &waypoints,
                        Some(form),
                        Some(atk_facing),
                    ) {
                        record_squad_move(
                            &mut memory.vanguard_flank,
                            attack_goal,
                            atk_facing,
                            attack_ids.len(),
                            tick,
                        );
                        out.push(pkt);
                    }
                }
            }
        } else if let StrategicPosture::BallsOnParade {
            home_center,
            home_recovery_pos,
            home_recovery_object,
            carried_home_ball_pos,
            raid_ball_pos,
            raid_ball_object,
            carried_enemy_ball_pos,
            carry_away_pos,
            home_under_threat,
            defense_pos,
            threat_pos,
        } = plan.posture
            && !free_indices.is_empty()
        {
            let mut remaining = free_indices;
            let mut used_flank_mem = false;
            let mut used_scout_mem = false;

            if let Some(cpos) = carried_home_ball_pos {
                let carrier_pos = remaining
                    .iter()
                    .enumerate()
                    .filter_map(|(pos, &idx)| {
                        let u = world.unit(idx)?;
                        let d = distance2d(u.position.0 - cpos.0, u.position.1 - cpos.1);
                        (d <= 2 * WORLD_UNITS_PER_CELL).then_some((d, pos))
                    })
                    .min_by_key(|&(d, _)| d)
                    .map(|(_, pos)| pos);
                if let Some(pos) = carrier_pos {
                    let carrier_idx = remaining.remove(pos);
                    if let Some(u) = world.unit(carrier_idx)
                        && out.len() < budget_left
                    {
                        let facing = arctangent(
                            home_center.0.wrapping_sub(u.position.0),
                            home_center.1.wrapping_sub(u.position.1),
                        );
                        if should_send_squad_move(
                            &memory.vanguard_flank,
                            u.position,
                            home_center,
                            facing,
                            1,
                            tick,
                            hysteresis_wu,
                        ) {
                            let waypoints = terrain.plan_waypoints(
                                u.position,
                                home_center,
                                Some(influence),
                                PathOptions {
                                    avoid_wet: false,
                                    enemy_threat_weight: CARRIER_THREAT_WEIGHT,
                                    max_waypoints: MAX_WAYPOINTS,
                                },
                            );
                            if let Some(pkt) = encoder.encode_movement(
                                bot_net_id,
                                &[u.id],
                                &waypoints,
                                None,
                                Some(facing),
                            ) {
                                record_squad_move(
                                    &mut memory.vanguard_flank,
                                    home_center,
                                    facing,
                                    1,
                                    tick,
                                );
                                used_flank_mem = true;
                                out.push(pkt);
                            }
                        }
                    }
                }
            }

            if let Some(cpos) = carried_enemy_ball_pos
                && !remaining.is_empty()
                && out.len() < budget_left
            {
                let carrier_pos = remaining
                    .iter()
                    .enumerate()
                    .filter_map(|(pos, &idx)| {
                        let u = world.unit(idx)?;
                        let d = distance2d(u.position.0 - cpos.0, u.position.1 - cpos.1);
                        (d <= 2 * WORLD_UNITS_PER_CELL).then_some((d, pos))
                    })
                    .min_by_key(|&(d, _)| d)
                    .map(|(_, pos)| pos);
                if let Some(pos) = carrier_pos {
                    let carrier_idx = remaining.remove(pos);
                    if let Some(u) = world.unit(carrier_idx) {
                        let facing = arctangent(
                            carry_away_pos.0.wrapping_sub(u.position.0),
                            carry_away_pos.1.wrapping_sub(u.position.1),
                        );
                        let mem = if used_flank_mem {
                            used_scout_mem = true;
                            &mut memory.vanguard_scout
                        } else {
                            used_flank_mem = true;
                            &mut memory.vanguard_flank
                        };
                        if should_send_squad_move(
                            mem,
                            u.position,
                            carry_away_pos,
                            facing,
                            1,
                            tick,
                            hysteresis_wu,
                        ) {
                            let waypoints = terrain.plan_waypoints(
                                u.position,
                                carry_away_pos,
                                Some(influence),
                                PathOptions {
                                    avoid_wet: false,
                                    enemy_threat_weight: CARRIER_THREAT_WEIGHT,
                                    max_waypoints: MAX_WAYPOINTS,
                                },
                            );
                            if let Some(pkt) = encoder.encode_movement(
                                bot_net_id,
                                &[u.id],
                                &waypoints,
                                None,
                                Some(facing),
                            ) {
                                record_squad_move(mem, carry_away_pos, facing, 1, tick);
                                out.push(pkt);
                            }
                        }
                    }
                }
            }

            if let Some(rpos) = home_recovery_pos
                && !remaining.is_empty()
                && out.len() < budget_left
            {
                let runner_pos = remaining
                    .iter()
                    .enumerate()
                    .max_by_key(|&(_, &idx)| {
                        let p = roles.unit_profile(world, idx);
                        let dist = world.unit(idx).map_or(i32::MAX, |u| {
                            distance2d(u.position.0 - rpos.0, u.position.1 - rpos.1)
                        });
                        p.base_speed * 2 - dist / 16
                    })
                    .map(|(pos, _)| pos);
                if let Some(pos) = runner_pos {
                    let runner_idx = remaining.remove(pos);
                    if let Some(u) = world.unit(runner_idx) {
                        let facing = arctangent(
                            rpos.0.wrapping_sub(u.position.0),
                            rpos.1.wrapping_sub(u.position.1),
                        );
                        let mem = if !used_scout_mem {
                            &mut memory.vanguard_scout
                        } else {
                            &mut memory.vanguard_flank
                        };
                        if should_send_squad_move(
                            mem,
                            u.position,
                            rpos,
                            facing,
                            1,
                            tick,
                            hysteresis_wu,
                        ) {
                            let pkt = home_recovery_object
                                .and_then(|(obj_idx, obj_id)| {
                                    encoder.encode_pick_up(bot_net_id, obj_idx, obj_id, &[u.id])
                                })
                                .or_else(|| {
                                    let waypoints = terrain.plan_waypoints(
                                        u.position,
                                        rpos,
                                        Some(influence),
                                        PathOptions {
                                            avoid_wet: false,
                                            enemy_threat_weight: FLANK_THREAT_WEIGHT,
                                            max_waypoints: MAX_WAYPOINTS,
                                        },
                                    );
                                    encoder.encode_movement(
                                        bot_net_id,
                                        &[u.id],
                                        &waypoints,
                                        None,
                                        Some(facing),
                                    )
                                });
                            if let Some(pkt) = pkt {
                                record_squad_move(mem, rpos, facing, 1, tick);
                                out.push(pkt);
                            }
                        }
                    }
                }
            }

            if let Some(bpos) = raid_ball_pos
                && (!home_under_threat || remaining.len() >= 2)
                && !remaining.is_empty()
                && out.len() < budget_left
            {
                let raider_pos = remaining
                    .iter()
                    .enumerate()
                    .max_by_key(|&(_, &idx)| {
                        let p = roles.unit_profile(world, idx);
                        let dist = world.unit(idx).map_or(i32::MAX, |u| {
                            distance2d(u.position.0 - bpos.0, u.position.1 - bpos.1)
                        });
                        p.base_speed * 2 - dist / 16
                    })
                    .map(|(pos, _)| pos);
                if let Some(pos) = raider_pos {
                    let raider_idx = remaining.remove(pos);
                    if let Some(u) = world.unit(raider_idx) {
                        let facing = arctangent(
                            bpos.0.wrapping_sub(u.position.0),
                            bpos.1.wrapping_sub(u.position.1),
                        );
                        let mem = if !used_flank_mem {
                            &mut memory.vanguard_flank
                        } else {
                            &mut memory.vanguard_scout
                        };
                        if should_send_squad_move(
                            mem,
                            u.position,
                            bpos,
                            facing,
                            1,
                            tick,
                            hysteresis_wu,
                        ) {
                            let pkt = raid_ball_object
                                .and_then(|(obj_idx, obj_id)| {
                                    encoder.encode_pick_up(bot_net_id, obj_idx, obj_id, &[u.id])
                                })
                                .or_else(|| {
                                    let waypoints = terrain.plan_waypoints(
                                        u.position,
                                        bpos,
                                        Some(influence),
                                        PathOptions {
                                            avoid_wet: false,
                                            enemy_threat_weight: FLANK_THREAT_WEIGHT,
                                            max_waypoints: MAX_WAYPOINTS,
                                        },
                                    );
                                    encoder.encode_movement(
                                        bot_net_id,
                                        &[u.id],
                                        &waypoints,
                                        None,
                                        Some(facing),
                                    )
                                });
                            if let Some(pkt) = pkt {
                                record_squad_move(mem, bpos, facing, 1, tick);
                                out.push(pkt);
                            }
                        }
                    }
                }
            }

            let defend_ids: Vec<u16> = remaining
                .iter()
                .filter_map(|&idx| world.unit(idx).map(|u| u.id))
                .collect();
            if !defend_ids.is_empty() && out.len() < budget_left {
                let defend_facing = arctangent(
                    threat_pos.0.wrapping_sub(defense_pos.0),
                    threat_pos.1.wrapping_sub(defense_pos.1),
                );
                let form = if defend_ids.len() <= 5 {
                    FORMATION_SHORT_LINE
                } else {
                    FORMATION_LONG_LINE
                };
                let start =
                    squad_center_for_ids(world, &remaining, &defend_ids, snapshot.army_center);
                if should_send_squad_move(
                    &memory.vanguard,
                    start,
                    defense_pos,
                    defend_facing,
                    defend_ids.len(),
                    tick,
                    hysteresis_wu,
                ) {
                    let waypoints =
                        terrain.plan_waypoints(start, defense_pos, None, PathOptions::default());
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &defend_ids,
                        &waypoints,
                        Some(form),
                        Some(defend_facing),
                    ) {
                        record_squad_move(
                            &mut memory.vanguard,
                            defense_pos,
                            defend_facing,
                            defend_ids.len(),
                            tick,
                        );
                        out.push(pkt);
                    }
                }
            }
        } else if !free_indices.is_empty() {
            let free_vanguard: Vec<u16> = free_indices
                .iter()
                .filter_map(|&idx| world.unit(idx).map(|u| u.id))
                .collect();
            let vanguard_facing = arctangent(
                threat_pos.0.wrapping_sub(vanguard_goal.0),
                threat_pos.1.wrapping_sub(vanguard_goal.1),
            );
            let start =
                squad_center_for_ids(world, &free_indices, &free_vanguard, snapshot.army_center);
            if should_send_squad_move(
                &memory.vanguard,
                start,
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
                let waypoints =
                    terrain.plan_waypoints(start, vanguard_goal, None, PathOptions::default());
                if let Some(pkt) = encoder.encode_movement(
                    bot_net_id,
                    &free_vanguard,
                    &waypoints,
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

    let mut friendly_anchors: Vec<(i32, i32)> = Vec::new();
    if !snapshot.friendly_vanguard.is_empty() {
        friendly_anchors.push(vanguard_goal);
        if let StrategicPosture::FlankAttack { flank_goal, .. } = plan.posture {
            friendly_anchors.push(flank_goal);
        }
    }

    let front_anchor = if !snapshot.friendly_vanguard.is_empty() {
        vanguard_goal
    } else if let Some(perch) = explicit_perch {
        perch
    } else if tight_ring
        || matches!(
            plan.posture,
            StrategicPosture::StageOutsideHill { .. }
                | StrategicPosture::HoldHighGround { .. }
                | StrategicPosture::HuntPrey { .. }
                | StrategicPosture::AssassinHunt { .. }
        )
    {
        vanguard_goal
    } else {
        terrain.choose_high_ground_staging(
            snapshot.army_center,
            threat_pos,
            5 * WORLD_UNITS_PER_CELL,
            10 * WORLD_UNITS_PER_CELL,
            influence,
        )
    };
    let urgent_hill_commit = matches!(plan.posture, StrategicPosture::CommitHill { .. });

    let has_ranged_and_artillery =
        !snapshot.friendly_ranged.is_empty() && !snapshot.friendly_artillery.is_empty();
    let mut ranged_goal: Option<(i32, i32)> = None;
    let mut artillery_goal: Option<(i32, i32)> = None;

    if !snapshot.friendly_ranged.is_empty() && out.len() < budget_left {
        let max_range = snapshot
            .friendly_ranged
            .iter()
            .map(|&idx| roles.unit_profile(world, idx).max_range)
            .max()
            .unwrap_or(8 * WORLD_UNITS_PER_CELL);
        let ranged_standoff = params.support_standoff_wu.max(4 * WORLD_UNITS_PER_CELL);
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
        let free_ranged: Vec<usize> = snapshot
            .friendly_ranged
            .iter()
            .copied()
            .filter(|&idx| {
                world.unit(idx).is_some_and(|u| {
                    (urgent_hill_commit || !u.skip_ranged_squad_move)
                        && !micro_memory.is_unit_micro_moving(u.id, tick)
                })
            })
            .collect();

        if let StrategicPosture::CaptureTheFlag {
            home_flag: Some(hf),
            attack_flag: Some(af),
            home_under_threat,
            defense_pos,
            threat_pos: ctf_threat,
        } = plan.posture
            && free_ranged.len() >= 2
        {
            let mut by_home_dist = free_ranged;
            by_home_dist.sort_by_key(|&idx| {
                world.unit(idx).map_or(i32::MAX, |u| {
                    distance2d(u.position.0 - hf.0, u.position.1 - hf.1)
                })
            });
            let defense_count = if home_under_threat {
                ((by_home_dist.len() * 3 + 2) / 4).max(1)
            } else {
                (by_home_dist.len() / 3)
                    .max(1)
                    .min(by_home_dist.len().saturating_sub(1))
            };
            let defense_slots = &by_home_dist[..defense_count];
            let attack_slots = &by_home_dist[defense_count..];
            let defense_ids: Vec<u16> = defense_slots
                .iter()
                .filter_map(|&idx| world.unit(idx).map(|u| u.id))
                .collect();
            let attack_ids: Vec<u16> = attack_slots
                .iter()
                .filter_map(|&idx| world.unit(idx).map(|u| u.id))
                .collect();

            if !defense_ids.is_empty() && out.len() < budget_left {
                let def_threat = nearest_enemy_position(snapshot, hf).unwrap_or(ctf_threat);
                let raw_def_perch = if !snapshot.friendly_vanguard.is_empty() {
                    terrain.choose_support_perch_with_los_view(
                        los_world,
                        defense_pos,
                        def_threat,
                        false,
                        max_range,
                        false,
                        ranged_standoff,
                        params.perch_elevation_weight,
                        influence,
                    )
                } else {
                    defense_pos
                };
                let def_perch = separate_squad_goal(
                    &GoalSeparationSpec {
                        goal: raw_def_perch,
                        anchor: defense_pos,
                        threat: def_threat,
                        avoid: &friendly_anchors,
                        min_sep_wu: 3 * WORLD_UNITS_PER_CELL,
                        preferred_lateral_sign: 1,
                        forbid_deep_media: false,
                    },
                    terrain,
                );
                ranged_goal = Some(def_perch);
                friendly_anchors.push(def_perch);
                let def_facing = arctangent(
                    def_threat.0.wrapping_sub(def_perch.0),
                    def_threat.1.wrapping_sub(def_perch.1),
                );
                let start =
                    squad_center_for_ids(world, defense_slots, &defense_ids, snapshot.army_center);
                if should_send_squad_move(
                    &memory.ranged,
                    start,
                    def_perch,
                    def_facing,
                    defense_ids.len(),
                    tick,
                    hysteresis_wu,
                ) {
                    let waypoints =
                        terrain.plan_waypoints(start, def_perch, None, PathOptions::default());
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &defense_ids,
                        &waypoints,
                        Some(ranged_form),
                        Some(def_facing),
                    ) {
                        record_squad_move(
                            &mut memory.ranged,
                            def_perch,
                            def_facing,
                            defense_ids.len(),
                            tick,
                        );
                        out.push(pkt);
                    }
                }
            }

            if !attack_ids.is_empty() && out.len() < budget_left {
                let atk_center = crate::world::unit_centerpoint(world, attack_slots);
                let atk_anchor =
                    terrain.choose_vanguard_anchor(atk_center, af, MAX_ADVANCE_STEP_WU, influence);
                let atk_threat = nearest_enemy_position(snapshot, af).unwrap_or(af);
                let raw_atk_perch = if !snapshot.friendly_vanguard.is_empty() {
                    terrain.choose_support_perch_with_los_view(
                        los_world,
                        atk_anchor,
                        atk_threat,
                        false,
                        max_range,
                        false,
                        ranged_standoff,
                        params.perch_elevation_weight,
                        influence,
                    )
                } else {
                    atk_anchor
                };
                let atk_perch = separate_squad_goal(
                    &GoalSeparationSpec {
                        goal: raw_atk_perch,
                        anchor: atk_anchor,
                        threat: atk_threat,
                        avoid: &friendly_anchors,
                        min_sep_wu: 3 * WORLD_UNITS_PER_CELL,
                        preferred_lateral_sign: 1,
                        forbid_deep_media: false,
                    },
                    terrain,
                );
                friendly_anchors.push(atk_perch);
                let atk_facing = arctangent(
                    atk_threat.0.wrapping_sub(atk_perch.0),
                    atk_threat.1.wrapping_sub(atk_perch.1),
                );
                if should_send_squad_move(
                    &memory.ranged_attack,
                    atk_center,
                    atk_perch,
                    atk_facing,
                    attack_ids.len(),
                    tick,
                    hysteresis_wu,
                ) {
                    let waypoints = terrain.plan_waypoints(
                        atk_center,
                        atk_perch,
                        Some(influence),
                        PathOptions {
                            avoid_wet: false,
                            enemy_threat_weight: FLANK_THREAT_WEIGHT,
                            max_waypoints: MAX_WAYPOINTS,
                        },
                    );
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &attack_ids,
                        &waypoints,
                        Some(ranged_form),
                        Some(atk_facing),
                    ) {
                        record_squad_move(
                            &mut memory.ranged_attack,
                            atk_perch,
                            atk_facing,
                            attack_ids.len(),
                            tick,
                        );
                        out.push(pkt);
                    }
                }
            }
        } else {
            let ranged_anchor = if has_ranged_and_artillery {
                offset_relative_to_axis(front_anchor, threat_pos, 0, 3 * WORLD_UNITS_PER_CELL)
            } else {
                front_anchor
            };
            let raw_perch = if let Some(perch) = explicit_perch {
                if has_ranged_and_artillery {
                    offset_relative_to_axis(perch, threat_pos, 0, 2 * WORLD_UNITS_PER_CELL + 256)
                } else {
                    perch
                }
            } else if !snapshot.friendly_vanguard.is_empty() {
                terrain.choose_support_perch_with_los_view(
                    los_world,
                    ranged_anchor,
                    threat_pos,
                    false,
                    max_range,
                    false,
                    ranged_standoff,
                    params.perch_elevation_weight,
                    influence,
                )
            } else {
                ranged_anchor
            };
            let perch = separate_squad_goal(
                &GoalSeparationSpec {
                    goal: raw_perch,
                    anchor: front_anchor,
                    threat: threat_pos,
                    avoid: &friendly_anchors,
                    min_sep_wu: 3 * WORLD_UNITS_PER_CELL,
                    preferred_lateral_sign: 1,
                    forbid_deep_media: false,
                },
                terrain,
            );
            ranged_goal = Some(perch);
            friendly_anchors.push(perch);
            let facing = arctangent(
                threat_pos.0.wrapping_sub(perch.0),
                threat_pos.1.wrapping_sub(perch.1),
            );
            let ids: Vec<u16> = free_ranged
                .iter()
                .filter_map(|&idx| world.unit(idx).map(|u| u.id))
                .collect();
            if !ids.is_empty() {
                let start = squad_center_for_ids(
                    world,
                    &snapshot.friendly_ranged,
                    &ids,
                    snapshot.army_center,
                );
                if should_send_squad_move(
                    &memory.ranged,
                    start,
                    perch,
                    facing,
                    ids.len(),
                    tick,
                    hysteresis_wu,
                ) {
                    let waypoints =
                        terrain.plan_waypoints(start, perch, None, PathOptions::default());
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &ids,
                        &waypoints,
                        Some(ranged_form),
                        Some(facing),
                    ) {
                        record_squad_move(&mut memory.ranged, perch, facing, ids.len(), tick);
                        out.push(pkt);
                    }
                }
            }
        }
    }

    if !snapshot.friendly_artillery.is_empty() && out.len() < budget_left {
        let max_range = snapshot
            .friendly_artillery
            .iter()
            .map(|&idx| roles.unit_profile(world, idx).max_range)
            .max()
            .unwrap_or(7 * WORLD_UNITS_PER_CELL);
        let art_standoff = (params.support_standoff_wu + 2 * WORLD_UNITS_PER_CELL)
            .clamp(6 * WORLD_UNITS_PER_CELL, 9 * WORLD_UNITS_PER_CELL);
        let free_artillery: Vec<usize> = snapshot
            .friendly_artillery
            .iter()
            .copied()
            .filter(|&idx| {
                world
                    .unit(idx)
                    .is_some_and(|u| !micro_memory.is_unit_micro_moving(u.id, tick))
            })
            .collect();

        if let StrategicPosture::CaptureTheFlag {
            home_flag: Some(hf),
            attack_flag: Some(af),
            home_under_threat,
            defense_pos,
            threat_pos: ctf_threat,
        } = plan.posture
            && free_artillery.len() >= 2
        {
            let mut by_home_dist = free_artillery;
            by_home_dist.sort_by_key(|&idx| {
                world.unit(idx).map_or(i32::MAX, |u| {
                    distance2d(u.position.0 - hf.0, u.position.1 - hf.1)
                })
            });
            let defense_count = if home_under_threat {
                ((by_home_dist.len() * 3 + 2) / 4).max(1)
            } else {
                (by_home_dist.len() / 3)
                    .max(1)
                    .min(by_home_dist.len().saturating_sub(1))
            };
            let defense_slots = &by_home_dist[..defense_count];
            let attack_slots = &by_home_dist[defense_count..];
            let defense_ids: Vec<u16> = defense_slots
                .iter()
                .filter_map(|&idx| world.unit(idx).map(|u| u.id))
                .collect();
            let attack_ids: Vec<u16> = attack_slots
                .iter()
                .filter_map(|&idx| world.unit(idx).map(|u| u.id))
                .collect();

            if !defense_ids.is_empty() && out.len() < budget_left {
                let def_threat = nearest_enemy_position(snapshot, hf).unwrap_or(ctf_threat);
                let raw_def_perch = terrain.choose_support_perch_with_los_view(
                    los_world,
                    defense_pos,
                    def_threat,
                    true,
                    max_range,
                    true,
                    art_standoff,
                    params.perch_elevation_weight,
                    influence,
                );
                let def_perch = separate_squad_goal(
                    &GoalSeparationSpec {
                        goal: raw_def_perch,
                        anchor: defense_pos,
                        threat: def_threat,
                        avoid: &friendly_anchors,
                        min_sep_wu: 3 * WORLD_UNITS_PER_CELL,
                        preferred_lateral_sign: -1,
                        forbid_deep_media: true,
                    },
                    terrain,
                );
                artillery_goal = Some(def_perch);
                friendly_anchors.push(def_perch);
                let def_facing = arctangent(
                    def_threat.0.wrapping_sub(def_perch.0),
                    def_threat.1.wrapping_sub(def_perch.1),
                );
                let in_deep_water = defense_slots.iter().any(|&idx| {
                    world.unit(idx).is_some_and(|u| {
                        terrain.tile_at_world(u.position.0, u.position.1).media == MediaDepth::Deep
                    })
                });
                let start =
                    squad_center_for_ids(world, defense_slots, &defense_ids, snapshot.army_center);
                if in_deep_water
                    || should_send_squad_move(
                        &memory.artillery,
                        start,
                        def_perch,
                        def_facing,
                        defense_ids.len(),
                        tick,
                        hysteresis_wu,
                    )
                {
                    let waypoints = terrain.plan_waypoints(
                        start,
                        def_perch,
                        None,
                        PathOptions {
                            avoid_wet: true,
                            enemy_threat_weight: 0,
                            max_waypoints: MAX_WAYPOINTS,
                        },
                    );
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &defense_ids,
                        &waypoints,
                        Some(FORMATION_LOOSE_LINE),
                        Some(def_facing),
                    ) {
                        record_squad_move(
                            &mut memory.artillery,
                            def_perch,
                            def_facing,
                            defense_ids.len(),
                            tick,
                        );
                        out.push(pkt);
                    }
                }
            }

            if !attack_ids.is_empty() && out.len() < budget_left {
                let atk_center = crate::world::unit_centerpoint(world, attack_slots);
                let atk_anchor =
                    terrain.choose_vanguard_anchor(atk_center, af, MAX_ADVANCE_STEP_WU, influence);
                let atk_threat = nearest_enemy_position(snapshot, af).unwrap_or(af);
                let raw_atk_perch = terrain.choose_support_perch_with_los_view(
                    los_world,
                    atk_anchor,
                    atk_threat,
                    true,
                    max_range,
                    true,
                    art_standoff,
                    params.perch_elevation_weight,
                    influence,
                );
                let atk_perch = separate_squad_goal(
                    &GoalSeparationSpec {
                        goal: raw_atk_perch,
                        anchor: atk_anchor,
                        threat: atk_threat,
                        avoid: &friendly_anchors,
                        min_sep_wu: 3 * WORLD_UNITS_PER_CELL,
                        preferred_lateral_sign: -1,
                        forbid_deep_media: true,
                    },
                    terrain,
                );
                friendly_anchors.push(atk_perch);
                let atk_facing = arctangent(
                    atk_threat.0.wrapping_sub(atk_perch.0),
                    atk_threat.1.wrapping_sub(atk_perch.1),
                );
                let in_deep_water = attack_slots.iter().any(|&idx| {
                    world.unit(idx).is_some_and(|u| {
                        terrain.tile_at_world(u.position.0, u.position.1).media == MediaDepth::Deep
                    })
                });
                if in_deep_water
                    || should_send_squad_move(
                        &memory.artillery_attack,
                        atk_center,
                        atk_perch,
                        atk_facing,
                        attack_ids.len(),
                        tick,
                        hysteresis_wu,
                    )
                {
                    let waypoints = terrain.plan_waypoints(
                        atk_center,
                        atk_perch,
                        None,
                        PathOptions {
                            avoid_wet: true,
                            enemy_threat_weight: 0,
                            max_waypoints: MAX_WAYPOINTS,
                        },
                    );
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &attack_ids,
                        &waypoints,
                        Some(FORMATION_LOOSE_LINE),
                        Some(atk_facing),
                    ) {
                        record_squad_move(
                            &mut memory.artillery_attack,
                            atk_perch,
                            atk_facing,
                            attack_ids.len(),
                            tick,
                        );
                        out.push(pkt);
                    }
                }
            }
        } else {
            let art_anchor = if has_ranged_and_artillery {
                offset_relative_to_axis(front_anchor, threat_pos, 0, -3 * WORLD_UNITS_PER_CELL)
            } else {
                front_anchor
            };
            let raw_perch = explicit_perch
                .map(|p| {
                    if has_ranged_and_artillery {
                        offset_relative_to_axis(
                            p,
                            threat_pos,
                            WORLD_UNITS_PER_CELL,
                            -(2 * WORLD_UNITS_PER_CELL + 256),
                        )
                    } else {
                        p
                    }
                })
                .unwrap_or_else(|| {
                    terrain.choose_support_perch_with_los_view(
                        los_world,
                        art_anchor,
                        threat_pos,
                        true,
                        max_range,
                        true,
                        art_standoff,
                        params.perch_elevation_weight,
                        influence,
                    )
                });
            let perch = separate_squad_goal(
                &GoalSeparationSpec {
                    goal: raw_perch,
                    anchor: front_anchor,
                    threat: threat_pos,
                    avoid: &friendly_anchors,
                    min_sep_wu: 3 * WORLD_UNITS_PER_CELL,
                    preferred_lateral_sign: -1,
                    forbid_deep_media: true,
                },
                terrain,
            );
            artillery_goal = Some(perch);
            friendly_anchors.push(perch);
            let facing = arctangent(
                threat_pos.0.wrapping_sub(perch.0),
                threat_pos.1.wrapping_sub(perch.1),
            );
            let ids: Vec<u16> = free_artillery
                .iter()
                .filter_map(|&idx| world.unit(idx).map(|u| u.id))
                .collect();
            let in_deep_water = snapshot.friendly_artillery.iter().any(|&idx| {
                world.unit(idx).is_some_and(|u| {
                    terrain.tile_at_world(u.position.0, u.position.1).media == MediaDepth::Deep
                })
            });
            if !ids.is_empty() {
                let start = squad_center_for_ids(
                    world,
                    &snapshot.friendly_artillery,
                    &ids,
                    snapshot.army_center,
                );
                if in_deep_water
                    || should_send_squad_move(
                        &memory.artillery,
                        start,
                        perch,
                        facing,
                        ids.len(),
                        tick,
                        hysteresis_wu,
                    )
                {
                    let waypoints = terrain.plan_waypoints(
                        start,
                        perch,
                        None,
                        PathOptions {
                            avoid_wet: true,
                            enemy_threat_weight: 0,
                            max_waypoints: MAX_WAYPOINTS,
                        },
                    );
                    if let Some(pkt) = encoder.encode_movement(
                        bot_net_id,
                        &ids,
                        &waypoints,
                        Some(FORMATION_LOOSE_LINE),
                        Some(facing),
                    ) {
                        record_squad_move(&mut memory.artillery, perch, facing, ids.len(), tick);
                        out.push(pkt);
                    }
                }
            }
        }
    }

    if !snapshot.friendly_healers.is_empty() && out.len() < budget_left {
        let healer_standoff = (params.support_standoff_wu - WORLD_UNITS_PER_CELL)
            .clamp(3 * WORLD_UNITS_PER_CELL, 5 * WORLD_UNITS_PER_CELL);
        let healer_lateral = if ranged_goal.is_some() && artillery_goal.is_none() {
            -(2 * WORLD_UNITS_PER_CELL + 256)
        } else if artillery_goal.is_some() && ranged_goal.is_none() {
            2 * WORLD_UNITS_PER_CELL + 256
        } else {
            0
        };
        let raw_healer_goal = if let StrategicPosture::AssassinHunt { vip_safe_pos, .. } =
            plan.posture
            && !snapshot.friendly_vips.is_empty()
        {
            offset_relative_to_axis(
                vip_safe_pos,
                threat_pos,
                -WORLD_UNITS_PER_CELL,
                healer_lateral,
            )
        } else {
            offset_relative_to_axis(front_anchor, threat_pos, healer_standoff, healer_lateral)
        };
        let healer_goal = separate_squad_goal(
            &GoalSeparationSpec {
                goal: raw_healer_goal,
                anchor: front_anchor,
                threat: threat_pos,
                avoid: &friendly_anchors,
                min_sep_wu: 2 * WORLD_UNITS_PER_CELL + 256,
                preferred_lateral_sign: if healer_lateral < 0 { -1 } else { 1 },
                forbid_deep_media: false,
            },
            terrain,
        );
        friendly_anchors.push(healer_goal);
        let facing = arctangent(
            threat_pos.0.wrapping_sub(healer_goal.0),
            threat_pos.1.wrapping_sub(healer_goal.1),
        );
        let ids: Vec<u16> = snapshot
            .friendly_healers
            .iter()
            .copied()
            .filter_map(|idx| {
                let u = world.unit(idx)?;
                ((urgent_hill_commit || (!u.skip_ranged_squad_move && !u.has_target_order))
                    && !micro_memory.is_unit_micro_moving(u.id, tick)
                    && !micro_memory.is_unit_held_for_wight_pop(u.id))
                .then_some(u.id)
            })
            .collect();
        if !ids.is_empty() {
            let start = squad_center_for_ids(
                world,
                &snapshot.friendly_healers,
                &ids,
                snapshot.army_center,
            );
            if should_send_squad_move(
                &memory.healer,
                start,
                healer_goal,
                facing,
                ids.len(),
                tick,
                hysteresis_wu,
            ) {
                let waypoints = terrain.plan_waypoints(
                    start,
                    healer_goal,
                    Some(influence),
                    PathOptions {
                        avoid_wet: false,
                        enemy_threat_weight: FLANK_THREAT_WEIGHT / 2,
                        max_waypoints: MAX_WAYPOINTS,
                    },
                );
                if let Some(pkt) = encoder.encode_movement(
                    bot_net_id,
                    &ids,
                    &waypoints,
                    Some(FORMATION_LOOSE_LINE),
                    Some(facing),
                ) {
                    record_squad_move(&mut memory.healer, healer_goal, facing, ids.len(), tick);
                    out.push(pkt);
                }
            }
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
        let det_goal = choose_detonator_goal(
            world,
            roles,
            snapshot,
            terrain,
            &DetonatorGoalSpec {
                front_anchor,
                threat_pos,
                friendly_anchors: &friendly_anchors,
                hold_detonators,
            },
        );
        let det_facing = arctangent(
            threat_pos.0.wrapping_sub(det_goal.0),
            threat_pos.1.wrapping_sub(det_goal.1),
        );
        let ids: Vec<u16> = snapshot
            .friendly_detonators
            .iter()
            .filter_map(|&idx| {
                let u = world.unit(idx)?;
                (!micro_memory.is_unit_micro_moving(u.id, tick)
                    && !micro_memory.is_unit_held_for_wight_pop(u.id))
                .then_some(u.id)
            })
            .collect();
        if !ids.is_empty() {
            let start = squad_center_for_ids(
                world,
                &snapshot.friendly_detonators,
                &ids,
                snapshot.army_center,
            );
            if should_send_squad_move(
                &memory.detonator,
                start,
                det_goal,
                det_facing,
                ids.len(),
                tick,
                hysteresis_wu,
            ) {
                let waypoints = terrain.plan_waypoints(
                    start,
                    det_goal,
                    Some(influence),
                    PathOptions {
                        avoid_wet: false,
                        enemy_threat_weight: DETONATOR_THREAT_WEIGHT,
                        max_waypoints: MAX_WAYPOINTS,
                    },
                );
                if let Some(pkt) = encoder.encode_movement(
                    bot_net_id,
                    &ids,
                    &waypoints,
                    Some(FORMATION_LOOSE_LINE),
                    Some(det_facing),
                ) {
                    record_squad_move(&mut memory.detonator, det_goal, det_facing, ids.len(), tick);
                    out.push(pkt);
                }
            }
        }
    }

    out
}

fn squad_center_for_ids<W: BotWorldView + ?Sized>(
    world: &W,
    slots: &[usize],
    unit_ids: &[u16],
    fallback: (i32, i32),
) -> (i32, i32) {
    let mut sx = 0i64;
    let mut sy = 0i64;
    let mut count = 0i64;
    for &idx in slots {
        if let Some(u) = world.unit(idx)
            && unit_ids.contains(&u.id)
        {
            sx += i64::from(u.position.0);
            sy += i64::from(u.position.1);
            count += 1;
        }
    }
    if count > 0 {
        ((sx / count) as i32, (sy / count) as i32)
    } else {
        fallback
    }
}
