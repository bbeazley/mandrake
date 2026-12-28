use mandrake_rec::{CommandPacket, MAX_WAYPOINTS, WORLD_UNITS_PER_CELL};
use mandrake_sim::Simulation;
use mandrake_sim::engine_move::{arctangent, distance2d};
use mandrake_sim::formations::FormationDefinition;

use super::allocator::AssignedSquadTask;
use super::formation_spacing::{
    DetonatorGoalSpec, DetonatorPocketQuery, GoalSeparationSpec, SquadMoveProposal,
    SupportGoalSpec, best_detonator_strike_pocket, choose_detonator_goal, choose_squad_formation,
    is_enemy_aoe_nearby, is_melee_locked_in_close_combat, is_overextended_vanguard_unit,
    merge_unsafe_flank_wings, offset_relative_to_axis, partition_stretched_vanguard,
    record_squad_move, resolve_support_squad_goal, ring_rim_goal, separate_squad_goal,
    should_send_squad_move, squad_center_for_indices, update_squad_stuck_progress,
};
use super::posture_bridge::synthesize_assignments_from_posture;
use super::tasks::{SquadSlot, SquadTaskKind};
use super::{
    CARRIER_THREAT_WEIGHT, DETONATOR_THREAT_WEIGHT, FLANK_THREAT_WEIGHT, MAX_ADVANCE_STEP_WU,
    SquadMemoryState, StrategicPlan, StrategicPosture,
};
use crate::commands::{FORMATION_LONG_LINE, FORMATION_LOOSE_LINE, FORMATION_SHORT_LINE};
use crate::micro::MicroMemoryState;
use crate::myth2::Myth2WorldView;
use crate::params::BotParams;
use crate::roles::{RoleCache, UnitRole};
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
    issue_squad_tactical_orders_view(
        &mut SquadOrderCtx {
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
        },
        budget_left,
    )
}

pub fn issue_squad_tactical_orders_view<W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized>(
    ctx: &mut SquadOrderCtx<'_, W, E>,
    budget_left: usize,
) -> Vec<CommandPacket> {
    if budget_left == 0 {
        return Vec::new();
    }
    let synthesized;
    let raw_assignments: &[AssignedSquadTask] = match ctx.plan.allocation.as_ref() {
        Some(alloc) => &alloc.assignments,
        None => {
            synthesized = synthesize_assignments_from_posture(
                ctx.world,
                ctx.roles,
                ctx.params,
                ctx.snapshot,
                ctx.plan.posture,
            );
            &synthesized
        }
    };
    if raw_assignments.is_empty() {
        return Vec::new();
    }

    let mut assignments =
        merge_unsafe_flank_wings(ctx.world, ctx.roles, ctx.snapshot, raw_assignments);
    assignments.sort_by_key(execution_priority_key);

    let urgent_ring_goal = assignments
        .iter()
        .find(|a| {
            a.task.kind == SquadTaskKind::HoldZone
                && a.task.forbid_kiting_exit
                && a.task.base_urgency >= 990
                && a.task.zone_radius_wu > 0
        })
        .map(|a| (a.task.goal_pos, a.task.zone_radius_wu))
        .or(match ctx.plan.posture {
            StrategicPosture::CommitHill {
                hill_pos,
                capture_radius,
                ..
            } => Some((hill_pos, capture_radius)),
            _ => None,
        });
    let urgent_ring_commit = urgent_ring_goal.is_some();

    let mut out = Vec::new();
    let mut claimed_vanguard = Vec::new();
    handle_vanguard_cohesion_and_regroup(
        ctx,
        &assignments,
        urgent_ring_goal,
        budget_left,
        &mut claimed_vanguard,
        &mut out,
    );

    let hysteresis_wu = ctx.params.move_hysteresis_wu.max(WORLD_UNITS_PER_CELL);
    let mut friendly_anchors: Vec<(i32, i32)> = Vec::new();
    let mut claimed_pickups: Vec<(i16, i16)> = Vec::new();
    let mut front_anchor: Option<(i32, i32)> = None;
    let mut vip_anchor: Option<(i32, i32)> = None;

    for assigned in &assignments {
        if out.len() >= budget_left {
            break;
        }
        let prelim_goal = preliminary_vanguard_goal(ctx, assigned);
        let active_indices = filter_executable_units(
            ctx,
            assigned,
            prelim_goal,
            urgent_ring_goal,
            urgent_ring_commit,
            &claimed_vanguard,
        );
        let unit_ids: Vec<u16> = active_indices
            .iter()
            .filter_map(|&idx| ctx.world.unit(idx).map(|u| u.id))
            .collect();
        if unit_ids.is_empty() {
            continue;
        }

        let start = squad_center_for_indices(ctx.world, &active_indices, ctx.snapshot.army_center);
        let layout = AnchorLayout {
            front_anchor,
            vip_anchor,
            friendly_anchors: &friendly_anchors,
            urgent_ring_commit,
        };
        let goal = resolve_assignment_goal(ctx, assigned, &active_indices, start, &layout);

        if assigned.slot == SquadSlot::VipSelf {
            vip_anchor = Some(goal);
            friendly_anchors.push(goal);
        } else {
            if assigned.role == UnitRole::MeleeVanguard && front_anchor.is_none() {
                front_anchor = Some(goal);
            }
            if assigned.role != UnitRole::Detonator {
                friendly_anchors.push(goal);
            }
        }

        let threat_pos = assigned.task.facing_pos;
        let facing = if assigned.task.pickup_object.is_some()
            || (assigned.task.kind == SquadTaskKind::FetchObject && unit_ids.len() == 1)
        {
            arctangent(goal.0.wrapping_sub(start.0), goal.1.wrapping_sub(start.1))
        } else {
            arctangent(
                threat_pos.0.wrapping_sub(goal.0),
                threat_pos.1.wrapping_sub(goal.1),
            )
        };

        let in_deep_water = assigned.role == UnitRole::ExplosiveArtillery
            && active_indices.iter().any(|&idx| {
                ctx.world.unit(idx).is_some_and(|u| {
                    ctx.terrain.tile_at_world(u.position.0, u.position.1).media == MediaDepth::Deep
                })
            });

        let (stuck_triggered, stuck_count) = {
            let mem = ctx.memory.slot_mut(assigned.slot);
            if mem.last_task_key != Some(assigned.task.key) {
                mem.last_task_key = Some(assigned.task.key);
                mem.task_entered_tick = ctx.tick;
            }
            let triggered = update_squad_stuck_progress(mem, start, goal, ctx.tick);
            (triggered, mem.stuck_count)
        };
        let formation = choose_squad_formation(
            ctx.snapshot,
            ctx.params,
            ctx.plan,
            assigned,
            start,
            goal,
            unit_ids.len(),
        );
        let proposal = SquadMoveProposal {
            squad_center: start,
            goal,
            facing,
            formation,
            unit_count: unit_ids.len(),
            tick: ctx.tick,
            hysteresis_wu,
        };
        let should_move = in_deep_water
            || stuck_triggered
            || should_send_squad_move(ctx.memory.slot(assigned.slot), &proposal);
        if !should_move {
            continue;
        }

        let can_pickup = assigned.task.pickup_object.is_some()
            && (assigned.role == UnitRole::MeleeVanguard
                || ctx.snapshot.friendly_vanguard.is_empty());
        let mut emitted_pkt = can_pickup
            .then_some(assigned.task.pickup_object)
            .flatten()
            .filter(|pair| !claimed_pickups.contains(pair))
            .and_then(|(obj_idx, obj_id)| {
                let pkt =
                    ctx.encoder
                        .encode_pick_up(ctx.bot_net_id, obj_idx, obj_id, &unit_ids[..1]);
                if pkt.is_some() {
                    claimed_pickups.push((obj_idx, obj_id));
                }
                pkt
            });

        if emitted_pkt.is_none() {
            let (use_inf, path_opts) = path_options_for_assignment(assigned);
            let waypoints = if stuck_count > 0 {
                ctx.terrain.plan_stuck_recovery_waypoints(
                    start,
                    goal,
                    use_inf.then_some(ctx.influence),
                    path_opts,
                    stuck_count,
                )
            } else {
                ctx.terrain
                    .plan_waypoints(start, goal, use_inf.then_some(ctx.influence), path_opts)
            };
            emitted_pkt = ctx.encoder.encode_movement(
                ctx.bot_net_id,
                &unit_ids,
                &waypoints,
                formation,
                Some(facing),
            );
        }
        if let Some(pkt) = emitted_pkt {
            record_squad_move(ctx.memory.slot_mut(assigned.slot), &proposal);
            out.push(pkt);
        }
    }
    out
}

fn execution_priority_key(a: &AssignedSquadTask) -> (u8, i32, SquadSlot) {
    let tier = if a.slot == SquadSlot::VipSelf {
        0
    } else if a.task.pickup_object.is_some() {
        1
    } else {
        match a.role {
            UnitRole::MeleeVanguard => 2,
            UnitRole::RangedDirect => 3,
            UnitRole::ExplosiveArtillery => 4,
            UnitRole::HealerSupport => 5,
            UnitRole::Detonator => 6,
        }
    };
    (tier, -a.utility_score, a.slot)
}

fn handle_vanguard_cohesion_and_regroup<W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized>(
    ctx: &mut SquadOrderCtx<'_, W, E>,
    assignments: &[AssignedSquadTask],
    urgent_ring_goal: Option<((i32, i32), i32)>,
    budget_left: usize,
    claimed_vanguard: &mut Vec<usize>,
    out: &mut Vec<CommandPacket>,
) {
    if urgent_ring_goal.is_some()
        || ctx.snapshot.enemy_clusters.is_empty()
        || out.len() >= budget_left
    {
        return;
    }
    let Some(primary_van) = assignments
        .iter()
        .find(|a| a.role == UnitRole::MeleeVanguard && a.slot != SquadSlot::VipSelf)
    else {
        return;
    };
    let threat_pos = primary_van.task.facing_pos;
    let prelim_goal = preliminary_vanguard_goal(ctx, primary_van);

    let mut free_vanguard = Vec::new();
    for a in assignments {
        if a.role != UnitRole::MeleeVanguard
            || a.slot == SquadSlot::VipSelf
            || ((a.task.pickup_object.is_some() || a.task.kind == SquadTaskKind::FetchObject)
                && a.unit_indices.len() == 1)
        {
            continue;
        }
        let g = preliminary_vanguard_goal(ctx, a);
        for &idx in &a.unit_indices {
            if let Some(u) = ctx.world.unit(idx)
                && u.alive
                && u.id != 0
                && !u.skip_ranged_squad_move
                && !ctx.micro_memory.is_unit_micro_moving(u.id, ctx.tick)
                && !ctx.micro_memory.is_unit_melee_focusing(u.id, ctx.tick)
                && !ctx.micro_memory.is_unit_held_for_wight_pop(u.id)
                && !is_melee_locked_in_close_combat(
                    ctx.world,
                    ctx.roles,
                    idx,
                    urgent_ring_goal,
                    ctx.snapshot,
                    g,
                )
            {
                free_vanguard.push(idx);
            }
        }
    }
    if free_vanguard.is_empty() {
        return;
    }

    if ctx.snapshot.friendly_points.len() >= 4 {
        let overextended: Vec<usize> = free_vanguard
            .iter()
            .copied()
            .filter(|&idx| is_overextended_vanguard_unit(ctx.world, idx, ctx.snapshot))
            .collect();
        if !overextended.is_empty() {
            claimed_vanguard.extend_from_slice(&overextended);
            let opts = PathOptions {
                avoid_wet: false,
                enemy_threat_weight: FLANK_THREAT_WEIGHT,
                max_waypoints: MAX_WAYPOINTS,
            };
            emit_regroup_move(
                ctx,
                &overextended,
                ctx.snapshot.army_center,
                threat_pos,
                FORMATION_SHORT_LINE,
                (true, opts),
                out,
            );
            return;
        }
    }

    let cohesive = matches!(
        primary_van.task.kind,
        SquadTaskKind::AttackCluster
            | SquadTaskKind::HoldZone
            | SquadTaskKind::FetchObject
            | SquadTaskKind::ScreenBetween
            | SquadTaskKind::StageHighGround
    );
    if cohesive
        && free_vanguard.len() >= 2
        && let Some((paced, rally_goal)) = partition_stretched_vanguard(
            ctx.world,
            ctx.roles,
            &free_vanguard,
            ctx.snapshot,
            ctx.terrain,
            ctx.influence,
            threat_pos,
        )
    {
        claimed_vanguard.extend_from_slice(&paced);
        let aoe = is_enemy_aoe_nearby(
            ctx.snapshot,
            prelim_goal,
            ctx.params.aoe_loose_formation_radius_wu,
        );
        let form = if aoe {
            FORMATION_LOOSE_LINE
        } else if paced.len() <= 5 {
            FORMATION_SHORT_LINE
        } else {
            FORMATION_LONG_LINE
        };
        emit_regroup_move(
            ctx,
            &paced,
            rally_goal,
            threat_pos,
            form,
            (false, PathOptions::default()),
            out,
        );
    }
}

fn emit_regroup_move<W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized>(
    ctx: &mut SquadOrderCtx<'_, W, E>,
    indices: &[usize],
    goal: (i32, i32),
    threat_pos: (i32, i32),
    formation: i16,
    path: (bool, PathOptions),
    out: &mut Vec<CommandPacket>,
) {
    let ids: Vec<u16> = indices
        .iter()
        .filter_map(|&idx| ctx.world.unit(idx).map(|u| u.id))
        .collect();
    if ids.is_empty() {
        return;
    }
    let facing = arctangent(
        threat_pos.0.wrapping_sub(goal.0),
        threat_pos.1.wrapping_sub(goal.1),
    );
    let start = squad_center_for_indices(ctx.world, indices, ctx.snapshot.army_center);
    let hyst = ctx.params.move_hysteresis_wu.max(WORLD_UNITS_PER_CELL);
    let proposal = SquadMoveProposal {
        squad_center: start,
        goal,
        facing,
        formation: Some(formation),
        unit_count: ids.len(),
        tick: ctx.tick,
        hysteresis_wu: hyst,
    };
    if should_send_squad_move(&ctx.memory.vanguard_regroup, &proposal) {
        let waypoints =
            ctx.terrain
                .plan_waypoints(start, goal, path.0.then_some(ctx.influence), path.1);
        if let Some(pkt) = ctx.encoder.encode_movement(
            ctx.bot_net_id,
            &ids,
            &waypoints,
            Some(formation),
            Some(facing),
        ) {
            record_squad_move(&mut ctx.memory.vanguard_regroup, &proposal);
            out.push(pkt);
        }
    }
}

fn preliminary_vanguard_goal<W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized>(
    ctx: &SquadOrderCtx<'_, W, E>,
    assigned: &AssignedSquadTask,
) -> (i32, i32) {
    if assigned.task.kind == SquadTaskKind::HoldZone
        && assigned.task.tight_ring
        && assigned.task.zone_radius_wu > 0
    {
        return ring_rim_goal(
            assigned.task.goal_pos,
            assigned.task.facing_pos,
            assigned.task.zone_radius_wu,
        );
    }
    if assigned.task.kind == SquadTaskKind::AttackCluster
        && assigned.slot == SquadSlot::VanguardCenter
    {
        return ctx.terrain.choose_vanguard_anchor(
            ctx.snapshot.army_center,
            assigned.task.goal_pos,
            MAX_ADVANCE_STEP_WU,
            ctx.influence,
        );
    }
    assigned.task.goal_pos
}

fn filter_executable_units<W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized>(
    ctx: &mut SquadOrderCtx<'_, W, E>,
    assigned: &AssignedSquadTask,
    prelim_goal: (i32, i32),
    urgent_ring_goal: Option<((i32, i32), i32)>,
    urgent_ring_commit: bool,
    claimed_vanguard: &[usize],
) -> Vec<usize> {
    assigned
        .unit_indices
        .iter()
        .copied()
        .filter(|&idx| {
            if claimed_vanguard.contains(&idx) {
                return false;
            }
            let Some(u) = ctx.world.unit(idx) else {
                return false;
            };
            if !u.alive || u.id == 0 || ctx.micro_memory.is_unit_micro_moving(u.id, ctx.tick) {
                return false;
            }
            if assigned.slot == SquadSlot::VipSelf {
                return true;
            }
            let held_wight = ctx.micro_memory.is_unit_held_for_wight_pop(u.id);
            match assigned.role {
                UnitRole::MeleeVanguard => {
                    !held_wight
                        && (urgent_ring_commit
                            || (!ctx.micro_memory.is_unit_melee_focusing(u.id, ctx.tick)
                                && !u.skip_ranged_squad_move))
                        && !is_melee_locked_in_close_combat(
                            ctx.world,
                            ctx.roles,
                            idx,
                            urgent_ring_goal,
                            ctx.snapshot,
                            prelim_goal,
                        )
                }
                UnitRole::RangedDirect => urgent_ring_commit || !u.skip_ranged_squad_move,
                UnitRole::ExplosiveArtillery => {
                    is_artillery_executable_for_squad_move(ctx, idx, &u, urgent_ring_commit)
                }
                UnitRole::HealerSupport => {
                    (urgent_ring_commit || (!u.skip_ranged_squad_move && !u.has_target_order))
                        && !held_wight
                }
                UnitRole::Detonator => !held_wight,
            }
        })
        .collect()
}

fn is_artillery_executable_for_squad_move<
    W: BotWorldView + ?Sized,
    E: BotCommandEncoder + ?Sized,
>(
    ctx: &mut SquadOrderCtx<'_, W, E>,
    idx: usize,
    u: &crate::world::UnitView,
    urgent_ring_commit: bool,
) -> bool {
    if urgent_ring_commit {
        return true;
    }
    let tile_media = ctx.terrain.tile_at_world(u.position.0, u.position.1).media;
    if tile_media == MediaDepth::Deep {
        return true;
    }
    if ctx.snapshot.enemy_points.iter().any(|&(ep, _)| {
        distance2d(ep.0 - u.position.0, ep.1 - u.position.1) <= 6 * WORLD_UNITS_PER_CELL
    }) {
        return true;
    }
    if u.skip_ranged_squad_move || ctx.micro_memory.is_unit_artillery_firing(u.id, ctx.tick) {
        return false;
    }
    if tile_media == MediaDepth::Dry {
        let prof = ctx.roles.unit_profile(ctx.world, idx);
        if u.has_attack_location_order {
            let d = distance2d(
                u.position.0 - u.attack_location.0,
                u.position.1 - u.attack_location.1,
            );
            if (prof.min_range..=prof.max_range + WORLD_UNITS_PER_CELL).contains(&d) {
                return false;
            }
        }
        if u.has_target_order
            && let Some(tslot) = u.target_slot
            && let Some(target) = ctx.world.unit(tslot)
            && target.alive
        {
            let d = distance2d(
                u.position.0 - target.position.0,
                u.position.1 - target.position.1,
            );
            if (prof.min_range..=prof.max_range + 2 * WORLD_UNITS_PER_CELL).contains(&d) {
                return false;
            }
        }
    }
    true
}

struct AnchorLayout<'a> {
    front_anchor: Option<(i32, i32)>,
    vip_anchor: Option<(i32, i32)>,
    friendly_anchors: &'a [(i32, i32)],
    urgent_ring_commit: bool,
}

fn resolve_assignment_goal<W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized>(
    ctx: &mut SquadOrderCtx<'_, W, E>,
    assigned: &AssignedSquadTask,
    active_indices: &[usize],
    start: (i32, i32),
    layout: &AnchorLayout<'_>,
) -> (i32, i32) {
    let threat_pos = assigned.task.facing_pos;
    if assigned.slot == SquadSlot::VipSelf {
        return assigned.task.goal_pos;
    }
    match assigned.role {
        UnitRole::MeleeVanguard => {
            if assigned.task.pickup_object.is_some()
                || assigned.task.kind == SquadTaskKind::FetchObject
            {
                return assigned.task.goal_pos;
            }
            let raw = if assigned.task.kind == SquadTaskKind::HoldZone
                && assigned.task.tight_ring
                && assigned.task.zone_radius_wu > 0
            {
                ring_rim_goal(
                    assigned.task.goal_pos,
                    threat_pos,
                    assigned.task.zone_radius_wu,
                )
            } else if assigned.task.kind == SquadTaskKind::AttackCluster
                && assigned.slot == SquadSlot::VanguardCenter
            {
                ctx.terrain.choose_vanguard_anchor(
                    start,
                    assigned.task.goal_pos,
                    MAX_ADVANCE_STEP_WU,
                    ctx.influence,
                )
            } else {
                assigned.task.goal_pos
            };
            if assigned.slot != SquadSlot::VanguardCenter && !layout.friendly_anchors.is_empty() {
                separate_squad_goal(
                    &GoalSeparationSpec {
                        goal: raw,
                        anchor: raw,
                        threat: threat_pos,
                        avoid: layout.friendly_anchors,
                        min_sep_wu: 2 * WORLD_UNITS_PER_CELL + 256,
                        preferred_lateral_sign: 1,
                        forbid_deep_media: false,
                    },
                    ctx.terrain,
                )
            } else {
                raw
            }
        }
        UnitRole::RangedDirect | UnitRole::ExplosiveArtillery => resolve_support_squad_goal(
            ctx.world,
            ctx.roles,
            ctx.params,
            ctx.snapshot,
            ctx.terrain,
            ctx.influence,
            &SupportGoalSpec {
                assigned,
                active_indices,
                start,
                front_anchor: layout.front_anchor,
                friendly_anchors: layout.friendly_anchors,
                urgent_ring_commit: layout.urgent_ring_commit,
            },
        ),
        UnitRole::HealerSupport => {
            let standoff = (ctx.params.support_standoff_wu - WORLD_UNITS_PER_CELL)
                .clamp(3 * WORLD_UNITS_PER_CELL, 5 * WORLD_UNITS_PER_CELL);
            let anchor = layout
                .vip_anchor
                .or(layout.front_anchor)
                .unwrap_or(assigned.task.goal_pos);
            let back = if layout.vip_anchor.is_some() {
                -WORLD_UNITS_PER_CELL
            } else {
                standoff
            };
            separate_squad_goal(
                &GoalSeparationSpec {
                    goal: offset_relative_to_axis(anchor, threat_pos, back, 0),
                    anchor,
                    threat: threat_pos,
                    avoid: layout.friendly_anchors,
                    min_sep_wu: 2 * WORLD_UNITS_PER_CELL + 256,
                    preferred_lateral_sign: 1,
                    forbid_deep_media: false,
                },
                ctx.terrain,
            )
        }
        UnitRole::Detonator => {
            let bot_team = resolve_order_bot_team(ctx.world, ctx.bot_net_id, ctx.snapshot);
            let f_anchor = layout.front_anchor.unwrap_or(ctx.snapshot.army_center);
            let has_strike_pocket = active_indices.first().copied().is_some_and(|det_idx| {
                let det_pos = ctx.world.unit(det_idx).map_or(start, |u| u.position);
                let det_profile = ctx.roles.unit_profile(ctx.world, det_idx);
                let cost = i64::from(det_profile.unit_weight.max(100));
                best_detonator_strike_pocket(
                    ctx.world,
                    ctx.roles,
                    &DetonatorPocketQuery {
                        det_slot: Some(det_idx),
                        det_pos,
                        det_profile,
                        bot_team,
                        friendly_anchor: f_anchor,
                        worth_ratio_pct: ctx.params.detonator_worth_ratio_pct,
                        max_dist_from_anchor_wu: 18 * WORLD_UNITS_PER_CELL,
                        snapshot: ctx.snapshot,
                        terrain: ctx.terrain,
                    },
                )
                .is_some_and(|p| p.enemy_count >= 2 || i64::from(p.enemy_val) >= cost * 2)
            });
            let hold_detonators =
                !matches!(assigned.task.kind, SquadTaskKind::AttackCluster) && !has_strike_pocket;
            choose_detonator_goal(
                ctx.world,
                ctx.roles,
                ctx.snapshot,
                ctx.terrain,
                &DetonatorGoalSpec {
                    bot_team,
                    worth_ratio_pct: ctx.params.detonator_worth_ratio_pct,
                    front_anchor: f_anchor,
                    threat_pos,
                    friendly_anchors: layout.friendly_anchors,
                    hold_detonators,
                },
            )
        }
    }
}

fn resolve_order_bot_team<W: BotWorldView + ?Sized>(
    world: &W,
    bot_net_id: u8,
    snapshot: &WorldSnapshot,
) -> i16 {
    if let Some(info) = world.resolve_player(bot_net_id) {
        return info.team;
    }
    for group in [
        &snapshot.friendly_detonators,
        &snapshot.friendly_vanguard,
        &snapshot.friendly_ranged,
        &snapshot.friendly_artillery,
        &snapshot.friendly_healers,
        &snapshot.friendly_vips,
    ] {
        for &idx in group {
            if let Some(u) = world.unit(idx) {
                return u.team;
            }
        }
    }
    0
}

fn path_options_for_assignment(assigned: &AssignedSquadTask) -> (bool, PathOptions) {
    let opts = |avoid_wet: bool, enemy_threat_weight: i32| PathOptions {
        avoid_wet,
        enemy_threat_weight,
        max_waypoints: MAX_WAYPOINTS,
    };
    if assigned.slot == SquadSlot::VipSelf
        || (assigned.unit_indices.len() == 1
            && matches!(
                assigned.task.kind,
                SquadTaskKind::EscortTarget | SquadTaskKind::HoldZone | SquadTaskKind::FetchObject
            )
            && assigned.slot != SquadSlot::VanguardCenter)
    {
        return (true, opts(false, CARRIER_THREAT_WEIGHT));
    }
    match assigned.role {
        UnitRole::ExplosiveArtillery => (false, opts(true, 0)),
        UnitRole::Detonator => (true, opts(false, DETONATOR_THREAT_WEIGHT)),
        UnitRole::HealerSupport => (true, opts(false, FLANK_THREAT_WEIGHT / 2)),
        UnitRole::MeleeVanguard | UnitRole::RangedDirect => {
            let flank = matches!(
                assigned.slot,
                SquadSlot::VanguardFlank
                    | SquadSlot::VanguardScout
                    | SquadSlot::RangedSecondary
                    | SquadSlot::ArtillerySecondary
            );
            if flank {
                (true, opts(false, FLANK_THREAT_WEIGHT))
            } else {
                (false, PathOptions::default())
            }
        }
    }
}
