use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_sim::engine_move::distance2d;

use super::formation_spacing::{enemy_strength_near, is_vanguard_flank_worthwhile};
use super::lookahead::{LookaheadCtx, LookaheadOutcome, evaluate_squad_task_lookahead_view};
pub use super::posture_bridge::derive_posture_from_allocation;
use super::snapshot::WorldSnapshot;
use super::tasks::{
    CLUSTER_AXIS_FLANK, CLUSTER_AXIS_SCOUT, SquadGroup, SquadSlot, SquadTask, SquadTaskKind,
    TaskKey, build_squad_group_from_units_view,
};
use super::{GAME_TYPE_KING_OF_THE_HILL, GAME_TYPE_LAST_MAN_ON_THE_HILL, SquadMemoryState};
use crate::params::BotParams;
use crate::plan::{GamePlan, we_hold_any_objective_flag};
use crate::policy::{
    PolicyEvaluation, TacticalPolicyNet, TaskFeatureCtx, extract_task_features_view,
    is_lmoth_endgame_override_view,
};
use crate::roles::{RoleCache, UnitRole};
use crate::terrain::{InfluenceGrid, MediaDepth, TerrainGrid};
use crate::world::BotWorldView;

pub const DEFAULT_TASK_INERTIA_BONUS: i32 = 180;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssignedSquadTask {
    pub slot: SquadSlot,
    pub role: UnitRole,
    pub unit_indices: Vec<usize>,
    pub task: SquadTask,
    pub lookahead: LookaheadOutcome,
    pub utility_score: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TacticalAllocation {
    pub candidates: Vec<SquadTask>,
    pub assignments: Vec<AssignedSquadTask>,
    pub primary_task: Option<SquadTask>,
}

pub struct AllocationCtx<'a, W: BotWorldView + ?Sized> {
    pub world: &'a W,
    pub tick: u32,
    pub bot_team: i16,
    pub params: &'a BotParams,
    pub snapshot: &'a WorldSnapshot,
    pub terrain: &'a TerrainGrid,
    pub influence: &'a InfluenceGrid,
    pub roles: &'a mut RoleCache,
    pub policy: Option<&'a TacticalPolicyNet>,
    pub policy_eval: Option<&'a PolicyEvaluation>,
    pub game_plan: Option<&'a GamePlan>,
    pub squad_memory: Option<&'a SquadMemoryState>,
}

pub fn marginal_objective_utility(
    base_urgency: i32,
    saturation_value: i32,
    allocated_value: i32,
) -> i32 {
    let base = base_urgency.max(0);
    if allocated_value <= 0 {
        return base;
    }
    let sat = saturation_value.max(1);
    if allocated_value >= sat {
        return (base * 12) / 100;
    }
    let filled_pct = ((i64::from(allocated_value) * 85) / i64::from(sat)) as i32;
    let factor_pct = (100 - filled_pct).clamp(15, 100);
    (base * factor_pct) / 100
}

pub fn role_task_affinity(role: UnitRole, slot: SquadSlot, task: &SquadTask) -> i32 {
    if slot == SquadSlot::VipSelf {
        return match task.kind {
            SquadTaskKind::RetreatSafe => 680,
            SquadTaskKind::StageHighGround => 420,
            SquadTaskKind::HoldZone => -320,
            SquadTaskKind::PerchOverwatch
            | SquadTaskKind::ScreenBetween
            | SquadTaskKind::EscortTarget => -520,
            SquadTaskKind::AttackCluster | SquadTaskKind::FetchObject => -1_600,
            SquadTaskKind::RoamExplore => -120,
        };
    }

    let sub_axis = task.key.cluster_sub_axis();
    match role {
        UnitRole::MeleeVanguard => match task.kind {
            SquadTaskKind::HoldZone => 130,
            SquadTaskKind::ScreenBetween => {
                if slot == SquadSlot::VanguardCenter {
                    155
                } else {
                    125
                }
            }
            SquadTaskKind::EscortTarget => 135,
            SquadTaskKind::FetchObject => match slot {
                SquadSlot::VanguardScout => 265,
                SquadSlot::VanguardFlank
                    if task.pickup_object.is_some() || task.saturation_value <= 420 =>
                {
                    265
                }
                _ => 125,
            },
            SquadTaskKind::AttackCluster => match sub_axis {
                Some(CLUSTER_AXIS_SCOUT) => {
                    if slot == SquadSlot::VanguardScout {
                        260
                    } else {
                        -220
                    }
                }
                Some(CLUSTER_AXIS_FLANK) => match slot {
                    SquadSlot::VanguardFlank => 190,
                    SquadSlot::VanguardScout => 140,
                    _ => -50,
                },
                _ => match slot {
                    SquadSlot::VanguardCenter => 125,
                    SquadSlot::VanguardFlank => 45,
                    _ => 20,
                },
            },
            SquadTaskKind::StageHighGround => 100,
            SquadTaskKind::RetreatSafe => 85,
            SquadTaskKind::RoamExplore => 90,
            SquadTaskKind::PerchOverwatch => -280,
        },
        UnitRole::RangedDirect | UnitRole::ExplosiveArtillery => match task.kind {
            SquadTaskKind::PerchOverwatch => 215,
            SquadTaskKind::AttackCluster => {
                if sub_axis == Some(CLUSTER_AXIS_SCOUT) {
                    -260
                } else {
                    125
                }
            }
            SquadTaskKind::StageHighGround => 135,
            SquadTaskKind::RetreatSafe => 95,
            SquadTaskKind::HoldZone | SquadTaskKind::FetchObject | SquadTaskKind::EscortTarget => {
                110
            }
            SquadTaskKind::RoamExplore => 75,
            SquadTaskKind::ScreenBetween => -240,
        },
        UnitRole::HealerSupport => match task.kind {
            SquadTaskKind::StageHighGround
            | SquadTaskKind::HoldZone
            | SquadTaskKind::EscortTarget
            | SquadTaskKind::PerchOverwatch => 145,
            SquadTaskKind::AttackCluster => {
                if sub_axis == Some(CLUSTER_AXIS_SCOUT) {
                    -260
                } else {
                    85
                }
            }
            SquadTaskKind::RetreatSafe => 120,
            SquadTaskKind::RoamExplore => 70,
            SquadTaskKind::FetchObject => -160,
            SquadTaskKind::ScreenBetween => -150,
        },
        UnitRole::Detonator => match task.kind {
            SquadTaskKind::AttackCluster => match sub_axis {
                Some(CLUSTER_AXIS_FLANK) => 220,
                Some(CLUSTER_AXIS_SCOUT) => -180,
                _ => 140,
            },
            SquadTaskKind::StageHighGround | SquadTaskKind::RetreatSafe => 130,
            SquadTaskKind::RoamExplore => 60,
            SquadTaskKind::PerchOverwatch => -120,
            SquadTaskKind::HoldZone
            | SquadTaskKind::ScreenBetween
            | SquadTaskKind::EscortTarget
            | SquadTaskKind::FetchObject => -280,
        },
    }
}

pub fn build_allocator_squads_view<W: BotWorldView + ?Sized>(
    ctx: &mut AllocationCtx<'_, W>,
    candidates: &[SquadTask],
) -> Vec<SquadGroup> {
    let mut groups = Vec::with_capacity(10);

    if let Some(vip_group) = build_squad_group_from_units_view(
        ctx.world,
        ctx.roles,
        SquadSlot::VipSelf,
        &ctx.snapshot.friendly_vips,
    ) {
        groups.push(vip_group);
    }

    let vanguard_alive: Vec<usize> = ctx
        .snapshot
        .friendly_vanguard
        .iter()
        .copied()
        .filter(|&idx| ctx.world.unit(idx).is_some_and(|u| u.alive && u.id != 0))
        .collect();

    let hold_zones: Vec<&SquadTask> = candidates
        .iter()
        .filter(|t| t.kind == SquadTaskKind::HoldZone)
        .collect();
    let mut fetch_tasks: Vec<&SquadTask> = candidates
        .iter()
        .filter(|t| t.kind == SquadTaskKind::FetchObject)
        .collect();
    fetch_tasks.sort_by_key(|t| std::cmp::Reverse(t.base_urgency));
    let mut pickup_tasks: Vec<&SquadTask> = fetch_tasks
        .iter()
        .copied()
        .filter(|t| t.pickup_object.is_some())
        .collect();
    pickup_tasks.sort_by_key(|t| std::cmp::Reverse(t.base_urgency));
    let multi_zone = (hold_zones.len() + fetch_tasks.len()) >= 2
        && (!hold_zones.is_empty() || fetch_tasks.len() >= 2);
    let anchor_zone_pos = hold_zones
        .iter()
        .min_by_key(|t| {
            distance2d(
                t.goal_pos.0 - ctx.snapshot.army_center.0,
                t.goal_pos.1 - ctx.snapshot.army_center.1,
            )
        })
        .map(|t| t.goal_pos);

    let spec = VanguardPartitionSpec {
        candidates,
        pickup_tasks: &pickup_tasks,
        fetch_tasks: &fetch_tasks,
        multi_zone,
        anchor_zone_pos,
    };
    partition_vanguard_for_allocator(ctx, &vanguard_alive, &spec, &mut groups);

    let split_support = multi_zone && pickup_tasks.is_empty();
    push_support_groups_for_allocator(
        ctx.world,
        ctx.roles,
        &ctx.snapshot.friendly_ranged,
        split_support,
        anchor_zone_pos,
        (SquadSlot::RangedMain, SquadSlot::RangedSecondary),
        &mut groups,
    );
    push_support_groups_for_allocator(
        ctx.world,
        ctx.roles,
        &ctx.snapshot.friendly_artillery,
        split_support,
        anchor_zone_pos,
        (SquadSlot::ArtilleryMain, SquadSlot::ArtillerySecondary),
        &mut groups,
    );

    if let Some(healers) = build_squad_group_from_units_view(
        ctx.world,
        ctx.roles,
        SquadSlot::HealerSupport,
        &ctx.snapshot.friendly_healers,
    ) {
        groups.push(healers);
    }
    if let Some(detonators) = build_squad_group_from_units_view(
        ctx.world,
        ctx.roles,
        SquadSlot::DetonatorStrike,
        &ctx.snapshot.friendly_detonators,
    ) {
        groups.push(detonators);
    }

    groups
}

struct VanguardPartitionSpec<'a> {
    candidates: &'a [SquadTask],
    pickup_tasks: &'a [&'a SquadTask],
    fetch_tasks: &'a [&'a SquadTask],
    multi_zone: bool,
    anchor_zone_pos: Option<(i32, i32)>,
}

fn partition_vanguard_for_allocator<W: BotWorldView + ?Sized>(
    ctx: &mut AllocationCtx<'_, W>,
    vanguard_alive: &[usize],
    spec: &VanguardPartitionSpec<'_>,
    out: &mut Vec<SquadGroup>,
) {
    if vanguard_alive.is_empty() {
        return;
    }
    if vanguard_alive.len() == 1 {
        if let Some(g) = build_squad_group_from_units_view(
            ctx.world,
            ctx.roles,
            SquadSlot::VanguardCenter,
            vanguard_alive,
        ) {
            out.push(g);
        }
        return;
    }

    let mut vip_runners = Vec::new();
    let mut non_vip = Vec::new();
    for &idx in vanguard_alive {
        if ctx.world.unit(idx).is_some_and(|u| u.is_vip) {
            vip_runners.push(idx);
        } else {
            non_vip.push(idx);
        }
    }
    if !vip_runners.is_empty() && !non_vip.is_empty() {
        if let Some(g) = build_squad_group_from_units_view(
            ctx.world,
            ctx.roles,
            SquadSlot::VanguardFlank,
            &vip_runners,
        ) {
            out.push(g);
        }
        if let Some(g) = build_squad_group_from_units_view(
            ctx.world,
            ctx.roles,
            SquadSlot::VanguardCenter,
            &non_vip,
        ) {
            out.push(g);
        }
        return;
    }

    let mut remaining = vanguard_alive.to_vec();
    let mut scout_slot_taken = false;
    let mut flank_slot_taken = false;

    let carried_balls = friendly_held_movable_ball_positions(ctx.world, ctx.bot_team);
    for ball_pos in carried_balls {
        if remaining.len() < 2 || (scout_slot_taken && flank_slot_taken) {
            break;
        }
        let best_carrier = remaining
            .iter()
            .enumerate()
            .filter_map(|(pos, &idx)| {
                let u = ctx.world.unit(idx)?;
                let d = distance2d(u.position.0 - ball_pos.0, u.position.1 - ball_pos.1);
                (d <= 2 * WORLD_UNITS_PER_CELL).then_some((d, pos))
            })
            .min_by_key(|&(d, _)| d)
            .map(|(_, pos)| pos);
        if let Some(pos) = best_carrier {
            let carrier_idx = remaining.remove(pos);
            let slot = if !scout_slot_taken {
                scout_slot_taken = true;
                SquadSlot::VanguardScout
            } else {
                flank_slot_taken = true;
                SquadSlot::VanguardFlank
            };
            if let Some(g) =
                build_squad_group_from_units_view(ctx.world, ctx.roles, slot, &[carrier_idx])
            {
                out.push(g);
            }
        }
    }

    let runner_targets: &[&SquadTask] = if !spec.pickup_tasks.is_empty() {
        spec.pickup_tasks
    } else if spec.anchor_zone_pos.is_none() && !spec.fetch_tasks.is_empty() {
        spec.fetch_tasks
    } else {
        &[]
    };
    for &target_task in runner_targets.iter().take(2) {
        if remaining.len() < 2 || (scout_slot_taken && flank_slot_taken) {
            break;
        }
        let best_runner = remaining
            .iter()
            .enumerate()
            .max_by_key(|&(_, &idx)| {
                let p = ctx.roles.unit_profile(ctx.world, idx);
                let (hp, dist) = ctx.world.unit(idx).map_or((0, i32::MAX), |u| {
                    (
                        u.health,
                        distance2d(
                            u.position.0 - target_task.goal_pos.0,
                            u.position.1 - target_task.goal_pos.1,
                        ),
                    )
                });
                p.base_speed * 2 + hp / 8 - dist / 16
            })
            .map(|(pos, _)| pos);
        if let Some(pos) = best_runner {
            let runner_idx = remaining.remove(pos);
            let slot = if !scout_slot_taken {
                scout_slot_taken = true;
                SquadSlot::VanguardScout
            } else {
                flank_slot_taken = true;
                SquadSlot::VanguardFlank
            };
            if let Some(g) =
                build_squad_group_from_units_view(ctx.world, ctx.roles, slot, &[runner_idx])
            {
                out.push(g);
            }
        }
    }

    if scout_slot_taken || flank_slot_taken {
        if let Some(g) = build_squad_group_from_units_view(
            ctx.world,
            ctx.roles,
            SquadSlot::VanguardCenter,
            &remaining,
        ) {
            out.push(g);
        }
        return;
    }

    if spec.multi_zone && remaining.len() >= 2 {
        let anchor = spec.anchor_zone_pos.unwrap_or(ctx.snapshot.army_center);
        remaining.sort_by_key(|&idx| {
            ctx.world.unit(idx).map_or((i32::MAX, 0), |u| {
                (
                    distance2d(u.position.0 - anchor.0, u.position.1 - anchor.1),
                    u.id,
                )
            })
        });
        let anchor_count = (remaining.len() / 3).max(1).min(remaining.len() - 1);
        if let Some(g) = build_squad_group_from_units_view(
            ctx.world,
            ctx.roles,
            SquadSlot::VanguardFlank,
            &remaining[..anchor_count],
        ) {
            out.push(g);
        }
        if let Some(g) = build_squad_group_from_units_view(
            ctx.world,
            ctx.roles,
            SquadSlot::VanguardCenter,
            &remaining[anchor_count..],
        ) {
            out.push(g);
        }
        return;
    }

    let has_flank_candidate = spec.candidates.iter().any(|t| {
        t.kind == SquadTaskKind::AttackCluster
            && t.key.cluster_sub_axis() == Some(CLUSTER_AXIS_FLANK)
    });
    let has_scout_candidate = spec.candidates.iter().any(|t| {
        t.kind == SquadTaskKind::AttackCluster
            && t.key.cluster_sub_axis() == Some(CLUSTER_AXIS_SCOUT)
    });
    let min_flank = ctx.params.flank_min_vanguard.max(3) as usize;
    let primary_cluster = ctx
        .snapshot
        .enemy_clusters
        .iter()
        .max_by_key(|c| c.combat_value);
    let flank_worthwhile = primary_cluster.is_some_and(|c| {
        is_vanguard_flank_worthwhile(
            ctx.world,
            ctx.snapshot,
            ctx.terrain,
            ctx.params,
            remaining.len(),
            c.center,
            c.combat_value,
        )
    });
    if ctx.params.enable_flanking
        && has_flank_candidate
        && flank_worthwhile
        && remaining.len() >= min_flank
    {
        if has_scout_candidate && remaining.len() >= (min_flank + 1).max(4) {
            let best_scout = remaining
                .iter()
                .enumerate()
                .max_by_key(|&(_, &idx)| {
                    let p = ctx.roles.unit_profile(ctx.world, idx);
                    let id = ctx.world.unit(idx).map_or(0, |u| u.id);
                    (p.base_speed, -p.unit_weight, -i32::from(id as i16))
                })
                .map(|(pos, _)| pos);
            if let Some(pos) = best_scout {
                let s_idx = remaining.remove(pos);
                if let Some(g) = build_squad_group_from_units_view(
                    ctx.world,
                    ctx.roles,
                    SquadSlot::VanguardScout,
                    &[s_idx],
                ) {
                    out.push(g);
                }
            }
        }
        remaining.sort_by_key(|&idx| {
            ctx.world
                .unit(idx)
                .map_or((0, 0), |u| (u.position.0 + u.position.1, u.id))
        });
        let flank_pct = ctx.params.flank_wing_pct.clamp(20, 50) as usize;
        let flank_count = ((remaining.len() * flank_pct) / 100)
            .max(1)
            .min(remaining.len().saturating_sub(1));
        let center_count = remaining.len() - flank_count;
        if let Some(g) = build_squad_group_from_units_view(
            ctx.world,
            ctx.roles,
            SquadSlot::VanguardCenter,
            &remaining[..center_count],
        ) {
            out.push(g);
        }
        if let Some(g) = build_squad_group_from_units_view(
            ctx.world,
            ctx.roles,
            SquadSlot::VanguardFlank,
            &remaining[center_count..],
        ) {
            out.push(g);
        }
        return;
    }

    if let Some(g) = build_squad_group_from_units_view(
        ctx.world,
        ctx.roles,
        SquadSlot::VanguardCenter,
        &remaining,
    ) {
        out.push(g);
    }
}

fn push_support_groups_for_allocator<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    raw_indices: &[usize],
    allow_split: bool,
    anchor_pos: Option<(i32, i32)>,
    slots: (SquadSlot, SquadSlot),
    out: &mut Vec<SquadGroup>,
) {
    let (main_slot, secondary_slot) = slots;
    let mut alive: Vec<usize> = raw_indices
        .iter()
        .copied()
        .filter(|&idx| world.unit(idx).is_some_and(|u| u.alive && u.id != 0))
        .collect();
    if alive.is_empty() {
        return;
    }
    if let Some(anchor) = anchor_pos {
        alive.sort_by_key(|&idx| {
            world.unit(idx).map_or((i32::MAX, 0), |u| {
                (
                    distance2d(u.position.0 - anchor.0, u.position.1 - anchor.1),
                    u.id,
                )
            })
        });
    } else {
        alive.sort_by_key(|&idx| {
            world
                .unit(idx)
                .map_or((0, 0), |u| (u.position.0 + u.position.1, u.id))
        });
    }
    if allow_split && alive.len() >= 2 {
        let main_count = (alive.len() / 3).max(1).min(alive.len() - 1);
        if let Some(g) =
            build_squad_group_from_units_view(world, roles, main_slot, &alive[..main_count])
        {
            out.push(g);
        }
        if let Some(g) =
            build_squad_group_from_units_view(world, roles, secondary_slot, &alive[main_count..])
        {
            out.push(g);
        }
    } else if let Some(g) = build_squad_group_from_units_view(world, roles, main_slot, &alive) {
        out.push(g);
    }
}

pub(super) fn friendly_held_movable_ball_positions<W: BotWorldView + ?Sized>(
    world: &W,
    bot_team: i16,
) -> Vec<(i32, i32)> {
    let mut out = Vec::new();
    for idx in 0..world.objective_flag_count() {
        if let Some(flag) = world.objective_flag(idx)
            && flag.is_movable_ball
            && is_team_allied(world, bot_team, flag.holder_team)
        {
            out.push(flag.position);
        }
    }
    out
}

pub(super) fn is_team_allied<W: BotWorldView + ?Sized>(
    world: &W,
    bot_team: i16,
    team: i16,
) -> bool {
    team == bot_team || (team >= 0 && world.teams_are_allied(bot_team, team))
}

pub fn allocate_squad_tasks_view<W: BotWorldView + ?Sized>(
    ctx: &mut AllocationCtx<'_, W>,
    squads: &[SquadGroup],
    candidates: &[SquadTask],
) -> TacticalAllocation {
    if candidates.is_empty() {
        return TacticalAllocation {
            candidates: Vec::new(),
            assignments: Vec::new(),
            primary_task: None,
        };
    }
    if squads.is_empty() {
        let best_cand = candidates.iter().copied().max_by_key(|t| t.base_urgency);
        return TacticalAllocation {
            candidates: candidates.to_vec(),
            assignments: Vec::new(),
            primary_task: best_cand,
        };
    }

    let mut lookahead_matrix: Vec<Vec<LookaheadOutcome>> = Vec::with_capacity(squads.len());
    {
        let mut la_ctx = LookaheadCtx {
            world: ctx.world,
            tick: ctx.tick,
            bot_team: ctx.bot_team,
            params: ctx.params,
            snapshot: ctx.snapshot,
            terrain: ctx.terrain,
            influence: ctx.influence,
            roles: ctx.roles,
            game_plan: ctx.game_plan,
        };
        for squad in squads {
            let mut row = Vec::with_capacity(candidates.len());
            for task in candidates {
                row.push(evaluate_squad_task_lookahead_view(&mut la_ctx, squad, task));
            }
            lookahead_matrix.push(row);
        }
    }

    let carried_balls = friendly_held_movable_ball_positions(ctx.world, ctx.bot_team);
    let has_hold_zone = candidates.iter().any(|t| t.kind == SquadTaskKind::HoldZone);
    let any_runner_task = candidates.iter().any(|t| {
        t.pickup_object.is_some() || (!has_hold_zone && t.kind == SquadTaskKind::FetchObject)
    });
    let vanguard_present = squads
        .iter()
        .any(|s| s.role == UnitRole::MeleeVanguard && s.slot != SquadSlot::VipSelf);

    let mut squad_order: Vec<usize> = (0..squads.len()).collect();
    squad_order.sort_by_key(|&si| {
        let s = &squads[si];
        let is_carrier = s.unit_count == 1
            && carried_balls.iter().any(|&bp| {
                distance2d(s.center.0 - bp.0, s.center.1 - bp.1) <= 2 * WORLD_UNITS_PER_CELL
            });
        let is_solo_runner = s.unit_count == 1
            && any_runner_task
            && matches!(s.slot, SquadSlot::VanguardScout | SquadSlot::VanguardFlank);
        let tier = if s.slot == SquadSlot::VipSelf {
            0
        } else if is_carrier || is_solo_runner {
            1
        } else if s.role == UnitRole::MeleeVanguard {
            2
        } else if matches!(
            s.role,
            UnitRole::RangedDirect | UnitRole::ExplosiveArtillery
        ) {
            3
        } else if s.role == UnitRole::Detonator {
            4
        } else {
            5
        };
        let slot_rank = match s.slot {
            SquadSlot::VanguardScout => 0,
            SquadSlot::VanguardFlank => 1,
            _ => 2 + s.slot as u8,
        };
        (tier, -s.combat_value, slot_rank)
    });

    let mut allocated_value = vec![0i32; candidates.len()];
    let mut assignee_count = vec![0u8; candidates.len()];
    let mut vanguard_covered = vec![false; candidates.len()];
    let mut vanguard_anchor: Option<((i32, i32), (i32, i32))> = None;
    let mut assignments: Vec<AssignedSquadTask> = Vec::with_capacity(squads.len());

    for si in squad_order {
        let squad = &squads[si];
        let is_vip_runner = squad.role == UnitRole::MeleeVanguard
            && squad.slot != SquadSlot::VipSelf
            && squad
                .unit_indices
                .iter()
                .all(|&idx| ctx.world.unit(idx).is_some_and(|u| u.is_vip));
        let is_ball_carrier = squad.unit_count == 1
            && carried_balls.iter().any(|&bp| {
                distance2d(squad.center.0 - bp.0, squad.center.1 - bp.1) <= 2 * WORLD_UNITS_PER_CELL
            });
        let has_screened_perch = vanguard_anchor.is_some_and(|(van_goal, van_facing)| {
            let van_threat_dist = distance2d(van_goal.0 - van_facing.0, van_goal.1 - van_facing.1);
            candidates.iter().any(|cand| {
                if !matches!(
                    cand.kind,
                    SquadTaskKind::PerchOverwatch | SquadTaskKind::StageHighGround
                ) {
                    return false;
                }
                let d_van = distance2d(cand.goal_pos.0 - van_goal.0, cand.goal_pos.1 - van_goal.1);
                let d_threat = distance2d(
                    cand.goal_pos.0 - van_facing.0,
                    cand.goal_pos.1 - van_facing.1,
                );
                d_van <= 14 * WORLD_UNITS_PER_CELL
                    && d_threat + 2 * WORLD_UNITS_PER_CELL >= van_threat_dist
            })
        });

        let mut best_choice: Option<(usize, i32)> = None;
        for (ti, task) in candidates.iter().enumerate() {
            if assignee_count[ti] >= task.max_assignees {
                continue;
            }
            let state = PairScoreState {
                allocated_val: allocated_value[ti],
                vanguard_present,
                covered_by_vanguard: vanguard_covered[ti],
                has_screened_perch,
                vanguard_anchor,
                is_vip_runner,
                is_ball_carrier,
            };
            let score = score_squad_task_pair(ctx, squad, task, &lookahead_matrix[si][ti], &state);
            if best_choice.is_none_or(|(_, b)| score > b) {
                best_choice = Some((ti, score));
            }
        }

        let Some((chosen_ti, utility_score)) = best_choice.or_else(|| {
            candidates
                .iter()
                .enumerate()
                .max_by_key(|&(_, t)| t.base_urgency)
                .map(|(ti, t)| (ti, t.base_urgency))
        }) else {
            continue;
        };

        assignee_count[chosen_ti] = assignee_count[chosen_ti].saturating_add(1);
        if squad.role != UnitRole::HealerSupport {
            allocated_value[chosen_ti] =
                allocated_value[chosen_ti].saturating_add(squad.combat_value);
        }
        if squad.role == UnitRole::MeleeVanguard && squad.slot != SquadSlot::VipSelf {
            vanguard_covered[chosen_ti] = true;
            if !is_vip_runner
                && (squad.slot == SquadSlot::VanguardCenter || vanguard_anchor.is_none())
            {
                vanguard_anchor = Some((
                    candidates[chosen_ti].goal_pos,
                    candidates[chosen_ti].facing_pos,
                ));
            }
        }

        assignments.push(AssignedSquadTask {
            slot: squad.slot,
            role: squad.role,
            unit_indices: squad.unit_indices.clone(),
            task: candidates[chosen_ti],
            lookahead: lookahead_matrix[si][chosen_ti],
            utility_score,
        });
    }

    let primary_task = choose_primary_allocated_task(candidates, &assignments, squads);

    TacticalAllocation {
        candidates: candidates.to_vec(),
        assignments,
        primary_task,
    }
}

struct PairScoreState {
    allocated_val: i32,
    vanguard_present: bool,
    covered_by_vanguard: bool,
    has_screened_perch: bool,
    vanguard_anchor: Option<((i32, i32), (i32, i32))>,
    is_vip_runner: bool,
    is_ball_carrier: bool,
}

fn score_squad_task_pair<W: BotWorldView + ?Sized>(
    ctx: &AllocationCtx<'_, W>,
    squad: &SquadGroup,
    task: &SquadTask,
    lookahead: &LookaheadOutcome,
    state: &PairScoreState,
) -> i32 {
    let effective_alloc = if squad.role == UnitRole::HealerSupport {
        0
    } else {
        state.allocated_val
    };
    let marginal =
        marginal_objective_utility(task.base_urgency, task.saturation_value, effective_alloc);

    let mut affinity = role_task_affinity(squad.role, squad.slot, task);
    if state.is_vip_runner {
        if task.kind == SquadTaskKind::EscortTarget {
            affinity += 280;
        } else {
            affinity -= 140;
        }
    }
    if state.is_ball_carrier {
        if matches!(
            task.kind,
            SquadTaskKind::EscortTarget | SquadTaskKind::HoldZone
        ) && task.max_assignees <= 2
        {
            affinity += 320;
        } else if task.kind == SquadTaskKind::AttackCluster {
            affinity -= 220;
        }
    }
    if matches!(
        squad.role,
        UnitRole::RangedDirect | UnitRole::ExplosiveArtillery
    ) && state.vanguard_present
        && state.covered_by_vanguard
        && state.has_screened_perch
        && matches!(
            task.kind,
            SquadTaskKind::HoldZone | SquadTaskKind::FetchObject | SquadTaskKind::EscortTarget
        )
        && !(task.forbid_kiting_exit && task.base_urgency >= 990)
    {
        affinity -= 190;
    }
    if matches!(squad.slot, SquadSlot::RangedMain | SquadSlot::ArtilleryMain)
        && !state.covered_by_vanguard
        && let Some((van_goal, van_facing)) = state.vanguard_anchor
    {
        let dist_van = distance2d(task.goal_pos.0 - van_goal.0, task.goal_pos.1 - van_goal.1);
        if dist_van > 14 * WORLD_UNITS_PER_CELL {
            let over = dist_van - 14 * WORLD_UNITS_PER_CELL;
            let split_pen =
                180 + ((i64::from(over) * 16) / i64::from(WORLD_UNITS_PER_CELL)).min(340) as i32;
            affinity -= split_pen;
        }
        let task_threat_dist = distance2d(
            task.goal_pos.0 - van_facing.0,
            task.goal_pos.1 - van_facing.1,
        );
        let van_threat_dist = distance2d(van_goal.0 - van_facing.0, van_goal.1 - van_facing.1);
        if task_threat_dist + 3 * WORLD_UNITS_PER_CELL < van_threat_dist {
            affinity -= 240;
        }
    }
    if squad.role == UnitRole::HealerSupport && state.covered_by_vanguard {
        affinity += 120;
    }
    if task.key == TaskKey::new(SquadTaskKind::RetreatSafe, 0x0f00)
        && squad.slot != SquadSlot::VipSelf
    {
        affinity -= 600;
    }
    if task.kind == SquadTaskKind::StageHighGround
        && squad.slot != SquadSlot::VipSelf
        && ctx.snapshot.enemy_by_team.len() <= 1
        && matches!(
            ctx.world.game_type(),
            GAME_TYPE_LAST_MAN_ON_THE_HILL | GAME_TYPE_KING_OF_THE_HILL
        )
        && we_hold_any_objective_flag(ctx.world, ctx.bot_team)
    {
        affinity -= 900;
    }
    if squad.role == UnitRole::ExplosiveArtillery
        && squad.duds_in_water
        && ctx
            .terrain
            .tile_at_world(task.goal_pos.0, task.goal_pos.1)
            .media
            == MediaDepth::Deep
    {
        affinity -= 600;
    }
    if squad.role == UnitRole::Detonator && task.kind == SquadTaskKind::AttackCluster {
        let min_worth = (squad.combat_value * ctx.params.detonator_worth_ratio_pct.max(80)) / 100;
        let (local_enemy_val, _) =
            enemy_strength_near(ctx.snapshot, task.facing_pos, 5 * WORLD_UNITS_PER_CELL);
        if local_enemy_val < min_worth && lookahead.expected_damage_dealt < min_worth / 2 {
            affinity -= 320;
        }
    }

    let is_endgame_must_hold =
        task.kind == SquadTaskKind::HoldZone && task.forbid_kiting_exit && task.base_urgency >= 990;
    let endgame_bonus = if is_endgame_must_hold { 750 } else { 0 };
    let raw_trade_score = if is_endgame_must_hold {
        lookahead
            .net_trade_score
            .saturating_add(lookahead.unreturned_poke_penalty)
    } else {
        lookahead.net_trade_score
    };
    let trade_weight_pct = ctx.params.lookahead_trade_weight_pct.clamp(25, 250);
    let trade_score = ((i64::from(raw_trade_score) * i64::from(trade_weight_pct)) / 100) as i32;

    let dist_weight = if task.kind == SquadTaskKind::AttackCluster {
        ctx.params.cluster_distance_weight.clamp(1, 6)
    } else {
        2
    };
    let travel_cost = ((lookahead.travel_ticks * dist_weight) / 9).clamp(0, 260);

    let has_task_continuity = ctx
        .squad_memory
        .is_some_and(|mem| mem.slot(squad.slot).last_task_key == Some(task.key));
    let inertia_bonus = if has_task_continuity {
        ctx.params.task_inertia_bonus.clamp(0, 600)
    } else {
        0
    };

    let policy_bonus = if ctx.params.use_learned_policy
        && ctx.params.policy_weight_pct > 0
        && !is_lmoth_endgame_override_view(ctx.world, ctx.bot_team, ctx.snapshot.army_center)
        && let Some(policy) = ctx.policy
    {
        let task_feats = extract_task_features_view(&TaskFeatureCtx {
            squad,
            task,
            lookahead,
            allocated_value: effective_alloc,
            role_affinity: affinity,
            has_task_continuity,
        });
        let raw_task_score = policy.score_task(&task_feats);
        ((i64::from(raw_task_score) * i64::from(ctx.params.policy_weight_pct.clamp(0, 100))) / 100)
            as i32
    } else {
        0
    };

    marginal
        .saturating_add(affinity)
        .saturating_add(endgame_bonus)
        .saturating_add(trade_score)
        .saturating_sub(travel_cost)
        .saturating_add(inertia_bonus)
        .saturating_add(policy_bonus)
}

fn choose_primary_allocated_task(
    candidates: &[SquadTask],
    assignments: &[AssignedSquadTask],
    squads: &[SquadGroup],
) -> Option<SquadTask> {
    if assignments.is_empty() {
        return candidates.iter().copied().max_by_key(|t| t.base_urgency);
    }

    let has_core = assignments.iter().any(|a| {
        !matches!(
            a.slot,
            SquadSlot::VipSelf | SquadSlot::HealerSupport | SquadSlot::DetonatorStrike
        )
    });

    let mut best: Option<((i32, i32), SquadTask)> = None;
    for cand in candidates {
        let mut val_sum = 0i32;
        let mut best_u = i32::MIN;
        for a in assignments {
            if a.task.key != cand.key {
                continue;
            }
            if has_core
                && matches!(
                    a.slot,
                    SquadSlot::VipSelf | SquadSlot::HealerSupport | SquadSlot::DetonatorStrike
                )
            {
                continue;
            }
            let sq_val = squads
                .iter()
                .find(|s| s.slot == a.slot)
                .map_or(100, |s| s.combat_value);
            val_sum = val_sum.saturating_add(sq_val);
            best_u = best_u.max(a.utility_score);
        }
        if val_sum > 0 {
            let key = (val_sum, best_u);
            if best.is_none_or(|(bk, _)| key > bk) {
                best = Some((key, *cand));
            }
        }
    }

    best.map(|(_, t)| t)
        .or_else(|| assignments.first().map(|a| a.task))
}
