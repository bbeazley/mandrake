use std::collections::BTreeMap;

use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_sim::engine_move::distance2d;

use super::{
    CLUSTER_AXIS_DIRECT, CLUSTER_AXIS_FLANK, CLUSTER_AXIS_SCOUT, SquadTask, SquadTaskKind,
    TaskEmitCtx, TaskKey, clamp_to_map_bounds, push_or_upgrade_task,
};
use crate::plan::{
    EMERGENCY_CONTACT_DIST_WU, FFA_CLASH_PAIR_DIST_WU, FFA_CLASH_VALUE_LOSS_MIN, GameDoctrine,
    GamePhase, effective_body_count_stalemate_ticks, healthy_enemy_team_count,
    is_1v1_overwhelming_closeout, is_1v1_underdog_all_in, we_hold_any_objective_flag,
};
use crate::policy::is_lmoth_endgame_override_view;
use crate::roles::MELEE_RANGE_THRESHOLD_WU;
use crate::strategy::formation_spacing::{
    compute_screen_position, enemy_strength_near, is_vanguard_flank_worthwhile,
    melee_under_ranged_threat, safe_ranged_standoff_wu,
};
use crate::strategy::snapshot::{
    estimate_engagement_trade, is_healthy_unengaged_human_cluster, is_sandwiched_in_ffa,
    nearest_enemy_position, rivals_actively_brawling, rivals_closer_to_each_other_than_us,
};
use crate::strategy::{
    EnemyCluster, GAME_TYPE_BODY_COUNT, GAME_TYPE_HUNTING, GAME_TYPE_KING_OF_THE_HILL,
    GAME_TYPE_LAST_MAN_ON_THE_HILL, MAX_ADVANCE_STEP_WU,
};
use crate::terrain::MediaDepth;
use crate::world::BotWorldView;

pub(super) fn emit_combat_and_terrain_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let active_enemy_teams = ctx.snapshot.enemy_by_team.len();
    let strongest_enemy = ctx
        .snapshot
        .enemy_by_team
        .values()
        .copied()
        .max()
        .unwrap_or(0);
    let nearest_enemy_dist = if ctx.snapshot.enemy_points.is_empty() {
        i32::MAX
    } else {
        distance2d(
            primary_threat.0 - ctx.snapshot.army_center.0,
            primary_threat.1 - ctx.snapshot.army_center.1,
        )
    };
    let has_obj_tasks = tasks.iter().any(|t| t.kind.is_objective());
    let has_urgent_obj_tasks = tasks
        .iter()
        .any(|t| t.kind.is_objective() && t.base_urgency >= 350);
    let has_active_obj_zone = tasks.iter().any(|t| {
        matches!(
            t.kind,
            SquadTaskKind::HoldZone | SquadTaskKind::FetchObject | SquadTaskKind::EscortTarget
        )
    });
    let base_combat_urgency = if has_urgent_obj_tasks { 510 } else { 740 };
    let we_hold_obj = we_hold_any_objective_flag(ctx.world, ctx.bot_team);
    let holding_secure_zone = has_obj_tasks
        && (we_hold_obj || ctx.world.objective_flag_count() == 0)
        && tasks.iter().any(|t| {
            t.kind == SquadTaskKind::HoldZone && t.base_urgency >= 800 && t.target_team.is_none()
        });
    let lmoth_endgame =
        is_lmoth_endgame_override_view(ctx.world, ctx.bot_team, ctx.snapshot.army_center);
    let severe_underdog_1v1 = active_enemy_teams == 1
        && !we_hold_obj
        && strongest_enemy > 0
        && i64::from(ctx.snapshot.our_value) * 100 <= i64::from(strongest_enemy) * 48;
    let urgent_obj_override = tasks.iter().any(|t| {
        matches!(
            t.kind,
            SquadTaskKind::HoldZone | SquadTaskKind::FetchObject | SquadTaskKind::EscortTarget
        ) && t.base_urgency >= 900
    });
    let in_opening_or_committed_skirmish = ctx.game_plan.is_some_and(|gp| {
        matches!(gp.phase, GamePhase::OpeningFormUp)
            || (matches!(gp.phase, GamePhase::SkirmishAndTrade) && gp.is_committed(ctx.tick))
    });
    let closeout_hunt_1v1 = !in_opening_or_committed_skirmish
        && is_1v1_overwhelming_closeout(ctx.world, ctx.bot_team, ctx.snapshot)
        && !holding_secure_zone
        && !lmoth_endgame
        && !urgent_obj_override;

    let preferred_team = ctx.game_plan.and_then(|gp| match gp.phase {
        GamePhase::DecisiveCommit { target_team } => target_team,
        _ => None,
    });
    let stale_window = effective_body_count_stalemate_ticks(ctx.world, ctx.bot_team, ctx.snapshot);
    let combat_stale = ctx
        .game_plan
        .is_some_and(|gp| gp.is_combat_stale(ctx.tick, stale_window));
    let took_unreturned_loss = ctx
        .game_plan
        .is_some_and(|gp| gp.took_recent_unreturned_loss(ctx.tick, ctx.snapshot.our_value));
    let lmoth_staging = ctx.world.game_type() == GAME_TYPE_LAST_MAN_ON_THE_HILL
        && !we_hold_obj
        && !holding_secure_zone
        && tasks
            .iter()
            .any(|t| t.kind == SquadTaskKind::StageHighGround)
        && !tasks
            .iter()
            .any(|t| t.kind == SquadTaskKind::HoldZone && t.base_urgency >= 780);
    let max_weapon_range = ctx
        .snapshot
        .our_max_range_wu
        .max(ctx.snapshot.enemy_max_range_wu);
    let stage_skirmish_range = if max_weapon_range > 4 * WORLD_UNITS_PER_CELL {
        max_weapon_range
            .saturating_add(2 * WORLD_UNITS_PER_CELL)
            .clamp(12 * WORLD_UNITS_PER_CELL, 20 * WORLD_UNITS_PER_CELL)
    } else {
        11 * WORLD_UNITS_PER_CELL
    };

    let mut by_team_ord: BTreeMap<i16, Vec<&EnemyCluster>> = BTreeMap::new();
    for c in &ctx.snapshot.enemy_clusters {
        if ctx.world.game_type() == GAME_TYPE_HUNTING && c.team < 0 {
            continue;
        }
        by_team_ord.entry(c.team).or_default().push(c);
    }
    for list in by_team_ord.values_mut() {
        list.sort_by(|a, b| {
            b.combat_value
                .cmp(&a.combat_value)
                .then_with(|| a.members.first().cmp(&b.members.first()))
        });
    }

    let contact_rad = if lmoth_staging {
        stage_skirmish_range.min(18 * WORLD_UNITS_PER_CELL)
    } else if has_obj_tasks {
        10 * WORLD_UNITS_PER_CELL
    } else {
        EMERGENCY_CONTACT_DIST_WU
    };
    let mut scored_clusters: Vec<(&EnemyCluster, u8, i32, bool, bool)> = Vec::new();
    let mut any_human_in_reach = false;
    for (&team, list) in &by_team_ord {
        for (ord, &cluster) in list.iter().enumerate().take(8) {
            let team_total = ctx
                .snapshot
                .enemy_by_team
                .get(&team)
                .copied()
                .unwrap_or(cluster.combat_value);
            let is_minor_decoy = has_obj_tasks
                && !closeout_hunt_1v1
                && cluster.members.len() <= 2
                && (i64::from(cluster.combat_value) * 3 < i64::from(team_total)
                    || i64::from(cluster.combat_value) * 4 < i64::from(ctx.snapshot.our_value));
            let dist = distance2d(
                cluster.center.0 - ctx.snapshot.army_center.0,
                cluster.center.1 - ctx.snapshot.army_center.1,
            );
            let is_primary_enemy_force = cluster.combat_value >= 900
                || i64::from(cluster.combat_value) * 100 >= i64::from(team_total.max(1)) * 50;
            let is_1v1_close_rush = has_obj_tasks
                && active_enemy_teams == 1
                && !we_hold_obj
                && !holding_secure_zone
                && !is_minor_decoy
                && !lmoth_endgame
                && clock_pct < 90
                && is_primary_enemy_force
                && dist <= 13 * WORLD_UNITS_PER_CELL;
            let other_support: i32 = ctx
                .snapshot
                .enemy_clusters
                .iter()
                .filter(|other| other.team != team && other.team >= 0)
                .filter(|other| {
                    distance2d(
                        other.center.0 - cluster.center.0,
                        other.center.1 - cluster.center.1,
                    ) < FFA_CLASH_PAIR_DIST_WU
                })
                .map(|other| other.combat_value)
                .sum();
            let healthy_human = active_enemy_teams >= 2
                && is_healthy_unengaged_human_cluster(
                    ctx.snapshot,
                    cluster,
                    strongest_enemy,
                    other_support,
                );
            if healthy_human
                && ctx.params.human_target_bias_pct > 0
                && dist <= 22 * WORLD_UNITS_PER_CELL
                && i64::from(ctx.snapshot.our_value) * 100
                    >= i64::from(cluster.combat_value.max(1)) * 85
            {
                any_human_in_reach = true;
            }
            let recent_loss = ctx.game_plan.map_or(0, |gp| {
                let prev = gp.prev_enemy_by_team.get(&team).copied().unwrap_or(0);
                let cur = ctx.snapshot.enemy_by_team.get(&team).copied().unwrap_or(0);
                prev.saturating_sub(cur)
            });

            let mut u = base_combat_urgency - (dist / (3 * WORLD_UNITS_PER_CELL)).min(140);
            if preferred_team == Some(team) {
                u += if has_obj_tasks && !combat_stale {
                    45
                } else {
                    150
                };
            }
            if healthy_human && ctx.params.human_target_bias_pct > 0 {
                u += ctx.params.human_target_bias_pct.clamp(0, 50) * 5;
            }
            if other_support > 0 && recent_loss >= FFA_CLASH_VALUE_LOSS_MIN {
                u += 140;
            }
            if combat_stale {
                u += 110;
            }
            if dist <= contact_rad && !holding_secure_zone {
                let on_held_zone = tasks.iter().any(|t| {
                    t.kind == SquadTaskKind::HoldZone
                        && t.base_urgency >= 820
                        && distance2d(
                            cluster.center.0 - t.goal_pos.0,
                            cluster.center.1 - t.goal_pos.1,
                        ) <= t.zone_radius_wu + 4 * WORLD_UNITS_PER_CELL
                });
                let near_active_obj = tasks.iter().any(|t| {
                    matches!(t.kind, SquadTaskKind::HoldZone | SquadTaskKind::FetchObject)
                        && distance2d(
                            cluster.center.0 - t.goal_pos.0,
                            cluster.center.1 - t.goal_pos.1,
                        ) <= t.zone_radius_wu + 5 * WORLD_UNITS_PER_CELL
                });
                if !on_held_zone && (!is_minor_decoy || near_active_obj || took_unreturned_loss) {
                    let (local_enemy_val, _) = enemy_strength_near(
                        ctx.snapshot,
                        cluster.center,
                        10 * WORLD_UNITS_PER_CELL,
                    );
                    if took_unreturned_loss {
                        u += 260;
                    } else if ctx.snapshot.our_value >= local_enemy_val
                        || dist <= 7 * WORLD_UNITS_PER_CELL
                        || (lmoth_staging
                            && (i64::from(ctx.snapshot.our_value) * 100
                                >= i64::from(local_enemy_val) * 85
                                || dist <= 9 * WORLD_UNITS_PER_CELL))
                    {
                        u += 220;
                    }
                }
            } else if took_unreturned_loss
                && !holding_secure_zone
                && dist <= 20 * WORLD_UNITS_PER_CELL
            {
                u += 220;
            }
            if is_1v1_close_rush {
                let rush_u = (910
                    + ((13 * WORLD_UNITS_PER_CELL - dist).max(0) * 55)
                        / (13 * WORLD_UNITS_PER_CELL))
                    .clamp(890, 965);
                u = u.max(rush_u).min(965);
            } else if closeout_hunt_1v1 {
                u = u.max(if has_urgent_obj_tasks { 840 } else { 880 });
            } else if severe_underdog_1v1 && !is_minor_decoy && is_primary_enemy_force {
                u = u.max(880);
            }
            scored_clusters.push((cluster, ord as u8, u, is_minor_decoy, is_1v1_close_rush));
        }
    }
    scored_clusters.sort_by_key(|a| std::cmp::Reverse(a.2));

    let watch_target_opt = scored_clusters
        .first()
        .map(|&(c, ord, _, _, _)| (c.center, c.combat_value, Some((c.team, ord))))
        .or_else(|| (!ctx.snapshot.enemy_points.is_empty()).then_some((primary_threat, 0, None)));

    let stage_intruder_pressure = if has_obj_tasks
        && ctx.params.enable_poke_and_screen
        && ctx.snapshot.our_ranged_value > 0
        && tasks
            .iter()
            .any(|t| t.kind == SquadTaskKind::StageHighGround)
        && !tasks
            .iter()
            .any(|t| t.kind == SquadTaskKind::HoldZone && t.base_urgency >= 780)
    {
        let range_pressure =
            if (5 * WORLD_UNITS_PER_CELL..stage_skirmish_range).contains(&nearest_enemy_dist) {
                let span = (stage_skirmish_range / 3).max(4 * WORLD_UNITS_PER_CELL);
                (((stage_skirmish_range - nearest_enemy_dist) * 360) / span).clamp(0, 360)
            } else {
                0
            };
        if took_unreturned_loss && nearest_enemy_dist <= 20 * WORLD_UNITS_PER_CELL {
            range_pressure.max(300)
        } else {
            range_pressure
        }
    } else {
        0
    };
    let poke_preferred = !closeout_hunt_1v1
        && (stage_intruder_pressure >= 240
            || (!has_obj_tasks
                && watch_target_opt.is_some_and(|(tpos, tval, _)| {
                    is_poke_and_screen_preferred(ctx, nearest_enemy_dist, tpos, tval, combat_stale)
                })));

    let min_flank = ctx.params.flank_min_vanguard.max(3) as usize;
    let vanguard_len = ctx.snapshot.friendly_vanguard.len();
    let r3 = 3 * WORLD_UNITS_PER_CELL;
    let primary_ball_allows_flank = ctx
        .snapshot
        .enemy_clusters
        .iter()
        .max_by_key(|c| c.combat_value)
        .is_none_or(|primary| {
            is_vanguard_flank_worthwhile(
                ctx.world,
                ctx.snapshot,
                ctx.terrain,
                ctx.params,
                vanguard_len,
                primary.center,
                primary.combat_value,
            )
        });

    for &(cluster, ord, raw_urgency, is_minor_decoy, is_1v1_close_rush) in
        scored_clusters.iter().take(4)
    {
        let direct_urgency = if poke_preferred && !is_1v1_close_rush && !severe_underdog_1v1 {
            raw_urgency - 85
        } else {
            raw_urgency
        };
        let (sat, max_direct_assignees) = if is_minor_decoy {
            (((cluster.combat_value * 220) / 100).max(350), 1)
        } else if closeout_hunt_1v1 {
            (our_val.saturating_mul(2), 8)
        } else if is_1v1_close_rush {
            (our_val, 8)
        } else {
            (
                our_val
                    .saturating_add(our_val / 4)
                    .max((cluster.combat_value * 130) / 100)
                    .max(400),
                8,
            )
        };
        let t_team = (cluster.team >= 0).then_some(cluster.team);
        push_or_upgrade_task(
            tasks,
            SquadTask::new(
                TaskKey::for_cluster(
                    SquadTaskKind::AttackCluster,
                    cluster.team,
                    ord,
                    CLUSTER_AXIS_DIRECT,
                ),
                cluster.center,
                cluster.center,
                r3,
                direct_urgency,
                sat,
            )
            .with_assignees(0, max_direct_assignees)
            .with_target_team(t_team),
        );

        let van_can_flank = !is_1v1_close_rush
            && primary_ball_allows_flank
            && is_vanguard_flank_worthwhile(
                ctx.world,
                ctx.snapshot,
                ctx.terrain,
                ctx.params,
                vanguard_len,
                cluster.center,
                cluster.combat_value,
            );
        let can_emit_flank = !is_minor_decoy
            && !is_1v1_close_rush
            && !(closeout_hunt_1v1 && cluster.members.len() <= 3)
            && (van_can_flank || !ctx.snapshot.friendly_detonators.is_empty());
        let can_emit_scout = van_can_flank
            && ctx.params.enable_scout_decoy
            && !ctx.snapshot.enemy_aoe_positions.is_empty()
            && vanguard_len >= (min_flank + 1).max(4);

        if can_emit_flank {
            let (flank_goal, scout_goal) =
                compute_flank_and_scout_goals(ctx, cluster.center, can_emit_scout);
            let flank_bonus = if !ctx.snapshot.enemy_aoe_positions.is_empty()
                || ctx
                    .game_plan
                    .is_some_and(|gp| gp.doctrine == GameDoctrine::WideFlankPincer)
            {
                35
            } else {
                -25
            };
            push_or_upgrade_task(
                tasks,
                SquadTask::new(
                    TaskKey::for_cluster(
                        SquadTaskKind::AttackCluster,
                        cluster.team,
                        ord,
                        CLUSTER_AXIS_FLANK,
                    ),
                    flank_goal,
                    cluster.center,
                    r3,
                    direct_urgency + flank_bonus,
                    ((our_val * 45) / 100).max(250),
                )
                .with_assignees(0, if van_can_flank { 4 } else { 1 })
                .with_target_team(t_team),
            );

            if let Some(s_goal) = scout_goal {
                push_or_upgrade_task(
                    tasks,
                    SquadTask::new(
                        TaskKey::for_cluster(
                            SquadTaskKind::AttackCluster,
                            cluster.team,
                            ord,
                            CLUSTER_AXIS_SCOUT,
                        ),
                        s_goal,
                        cluster.center,
                        2 * WORLD_UNITS_PER_CELL,
                        direct_urgency + 45,
                        350,
                    )
                    .with_assignees(0, 1)
                    .with_target_team(t_team),
                );
            }
        }
    }

    let mut chosen_perch = None;
    if ctx.snapshot.our_max_range_wu > MELEE_RANGE_THRESHOLD_WU
        && let Some((watch_pos, _, cluster_tag)) = watch_target_opt
        && let Some((perch_pos, elev_gain)) =
            choose_overwatch_perch(ctx, watch_pos, has_active_obj_zone, true)
    {
        chosen_perch = Some((perch_pos, watch_pos, cluster_tag));
        let key = match cluster_tag {
            Some((team, ord)) => TaskKey::for_cluster(
                SquadTaskKind::PerchOverwatch,
                team,
                ord,
                CLUSTER_AXIS_DIRECT,
            ),
            None => TaskKey::for_tile(SquadTaskKind::PerchOverwatch, ctx.terrain, perch_pos),
        };
        let elev_bonus = ((elev_gain.max(0) * 90) / WORLD_UNITS_PER_CELL).clamp(0, 140);
        let perch_urgency = if closeout_hunt_1v1 {
            200
        } else if poke_preferred {
            825 + (elev_bonus / 2)
        } else if stage_intruder_pressure > 0 {
            485 + stage_intruder_pressure + (elev_bonus / 2)
        } else {
            430 + (elev_bonus / 2)
        };
        push_or_upgrade_task(
            tasks,
            SquadTask::new(
                key,
                perch_pos,
                watch_pos,
                r3,
                perch_urgency,
                ctx.snapshot.our_ranged_value.max(300),
            )
            .with_assignees(0, 4)
            .with_target_team(cluster_tag.and_then(|(t, _)| (t >= 0).then_some(t))),
        );
    }

    if !ctx.snapshot.friendly_vanguard.is_empty()
        && (ctx.snapshot.our_ranged_value > 0 || !ctx.snapshot.friendly_healers.is_empty())
        && let Some((watch_pos, _, cluster_tag)) = watch_target_opt
    {
        let anchor = chosen_perch.map_or(ctx.snapshot.army_center, |(p, _, _)| p);
        let screen_pos = compute_screen_position(anchor, watch_pos, ctx.terrain);
        let key = match cluster_tag {
            Some((team, ord)) => {
                TaskKey::for_cluster(SquadTaskKind::ScreenBetween, team, ord, CLUSTER_AXIS_DIRECT)
            }
            None => TaskKey::for_tile(SquadTaskKind::ScreenBetween, ctx.terrain, screen_pos),
        };
        let screen_urgency = if closeout_hunt_1v1 {
            200
        } else if poke_preferred {
            795
        } else if stage_intruder_pressure > 0 {
            455 + stage_intruder_pressure
        } else {
            410
        };
        push_or_upgrade_task(
            tasks,
            SquadTask::new(
                key,
                screen_pos,
                watch_pos,
                r3,
                screen_urgency,
                our_val
                    .saturating_sub(ctx.snapshot.our_ranged_value)
                    .max(250),
            )
            .with_assignees(0, 4)
            .with_target_team(cluster_tag.and_then(|(t, _)| (t >= 0).then_some(t))),
        );
    }

    if ctx.world.game_type() == GAME_TYPE_BODY_COUNT && !ctx.snapshot.enemy_points.is_empty() {
        emit_body_count_staging_task(
            ctx,
            clock_pct,
            primary_threat,
            nearest_enemy_dist,
            (combat_stale, any_human_in_reach, poke_preferred),
            tasks,
        );
    }

    emit_retreat_safe_task(ctx, primary_threat, tasks);
}

fn is_poke_and_screen_preferred<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    nearest_enemy_dist: i32,
    target_pos: (i32, i32),
    target_val: i32,
    combat_stale: bool,
) -> bool {
    let strongest_enemy = ctx
        .snapshot
        .enemy_by_team
        .values()
        .copied()
        .max()
        .unwrap_or(0);
    let severe_underdog_1v1 = ctx.snapshot.enemy_by_team.len() == 1
        && strongest_enemy > 0
        && !we_hold_any_objective_flag(ctx.world, ctx.bot_team)
        && i64::from(ctx.snapshot.our_value) * 100 <= i64::from(strongest_enemy) * 48;
    let in_opening_or_committed_skirmish = ctx.game_plan.is_some_and(|gp| {
        matches!(gp.phase, GamePhase::OpeningFormUp)
            || (matches!(gp.phase, GamePhase::SkirmishAndTrade) && gp.is_committed(ctx.tick))
    });
    if !ctx.params.enable_poke_and_screen
        || ctx.snapshot.our_ranged_value <= 0
        || severe_underdog_1v1
        || (!in_opening_or_committed_skirmish
            && is_1v1_overwhelming_closeout(ctx.world, ctx.bot_team, ctx.snapshot))
    {
        return false;
    }
    if nearest_enemy_dist <= 8 * WORLD_UNITS_PER_CELL {
        return false;
    }

    let dist_to_target = distance2d(
        target_pos.0 - ctx.snapshot.army_center.0,
        target_pos.1 - ctx.snapshot.army_center.1,
    );
    let trade = estimate_engagement_trade(
        ctx.snapshot.army_center,
        target_pos,
        target_val,
        ctx.snapshot,
        ctx.terrain,
        ctx.params,
    );
    let terrain_pen = trade.uphill_penalty + trade.wet_penalty + trade.choke_penalty;
    let sample_dz =
        ctx.world.sample_ground_z(target_pos) - ctx.world.sample_ground_z(ctx.snapshot.army_center);
    let terrain_dz = ctx.terrain.tile_at_world(target_pos.0, target_pos.1).mean_z
        - ctx
            .terrain
            .tile_at_world(ctx.snapshot.army_center.0, ctx.snapshot.army_center.1)
            .mean_z;
    let dz = if sample_dz != 0 {
        sample_dz
    } else {
        terrain_dz
    };
    let enemy_on_high_ground = dz >= 256;
    let uphill_poke = enemy_on_high_ground
        && i64::from(ctx.snapshot.our_value) * 100 < i64::from(target_val.max(1)) * 140;
    let unfavorable_approach = (dist_to_target >= 8 * WORLD_UNITS_PER_CELL
        && terrain_pen >= 380
        && trade.net_score < -120)
        || uphill_poke;
    if unfavorable_approach {
        return true;
    }

    if nearest_enemy_dist <= EMERGENCY_CONTACT_DIST_WU || combat_stale {
        return false;
    }

    match ctx.game_plan.map(|gp| gp.phase) {
        Some(GamePhase::SkirmishAndTrade | GamePhase::ProtectLead) => true,
        Some(GamePhase::ClaimPosition { .. }) => {
            dist_to_target <= ctx.snapshot.our_max_range_wu + 4 * WORLD_UNITS_PER_CELL
        }
        _ => false,
    }
}

fn emit_body_count_staging_task<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    nearest_enemy_dist: i32,
    flags: (bool, bool, bool),
    tasks: &mut Vec<SquadTask>,
) {
    let (combat_stale, any_human_in_reach, poke_preferred) = flags;
    let our_val = ctx.snapshot.our_value.max(300);
    let active_enemy_teams = ctx.snapshot.enemy_by_team.len();
    let strongest_enemy = ctx
        .snapshot
        .enemy_by_team
        .values()
        .copied()
        .max()
        .unwrap_or(0);

    let outnumbered_ffa = active_enemy_teams >= 2
        && i64::from(ctx.snapshot.our_value) * 100
            < i64::from(strongest_enemy) * i64::from(ctx.params.ffa_hold_value_ratio_pct)
        && rivals_closer_to_each_other_than_us(ctx.snapshot);
    let sandwiched_ffa = active_enemy_teams >= 2 && is_sandwiched_in_ffa(ctx.snapshot);
    let healthy_rivals = healthy_enemy_team_count(ctx.snapshot);
    let non_aggressor = ctx
        .game_plan
        .is_none_or(|gp| gp.doctrine != GameDoctrine::TempoPush);
    let third_party_commit = ctx.game_plan.is_some_and(|gp| {
        matches!(
            gp.phase,
            GamePhase::DecisiveCommit {
                target_team: Some(_)
            }
        )
    });
    let multi_ffa_ratio_pct = (ctx.params.ffa_hold_value_ratio_pct + 25).clamp(105, 120);
    let rivals_brawling = rivals_actively_brawling(ctx.snapshot);
    let multi_ffa_patient_hold = !combat_stale
        && !any_human_in_reach
        && active_enemy_teams >= 3
        && healthy_rivals >= 3
        && non_aggressor
        && !third_party_commit
        && if rivals_brawling {
            i64::from(ctx.snapshot.our_value) * 100
                < i64::from(strongest_enemy) * i64::from(multi_ffa_ratio_pct)
        } else {
            i64::from(ctx.snapshot.our_value) * 100
                < i64::from(strongest_enemy) * i64::from(ctx.params.ffa_hold_value_ratio_pct)
        };
    let hold_ffa = ((!combat_stale && outnumbered_ffa) || sandwiched_ffa || multi_ffa_patient_hold)
        && nearest_enemy_dist > 7 * WORLD_UNITS_PER_CELL;

    let phase_hold = nearest_enemy_dist > EMERGENCY_CONTACT_DIST_WU
        && !combat_stale
        && !poke_preferred
        && ctx.game_plan.is_some_and(|gp| match gp.phase {
            GamePhase::OpeningFormUp | GamePhase::ClaimPosition { .. } => true,
            GamePhase::ProtectLead => ctx.snapshot.our_ranged_value == 0,
            GamePhase::SkirmishAndTrade => {
                ctx.snapshot.our_ranged_value == 0
                    && strongest_enemy > 0
                    && i64::from(ctx.snapshot.our_value) * 100
                        < i64::from(strongest_enemy)
                            * i64::from(ctx.params.ffa_hold_value_ratio_pct)
            }
            GamePhase::DecisiveCommit { .. } => false,
        });

    let mut anchor = match ctx.game_plan.map(|gp| gp.phase) {
        Some(GamePhase::OpeningFormUp) if !hold_ffa => ctx.snapshot.army_center,
        Some(GamePhase::ClaimPosition { anchor }) if !hold_ffa => anchor,
        _ => ctx.terrain.choose_high_ground_staging(
            ctx.snapshot.army_center,
            primary_threat,
            7 * WORLD_UNITS_PER_CELL,
            16 * WORLD_UNITS_PER_CELL,
            ctx.influence,
        ),
    };

    let mut force_engage_ranged = false;
    if (hold_ffa || phase_hold)
        && let Some((ranged_pos, ranged_dist, ranged_range)) =
            melee_under_ranged_threat(ctx.snapshot, ctx.snapshot.army_center)
                .or_else(|| melee_under_ranged_threat(ctx.snapshot, anchor))
    {
        let (local_enemy_val, _) =
            enemy_strength_near(ctx.snapshot, ranged_pos, 10 * WORLD_UNITS_PER_CELL);
        if ctx.snapshot.our_value >= local_enemy_val || ranged_dist <= 9 * WORLD_UNITS_PER_CELL {
            force_engage_ranged = true;
        } else {
            let min_safe =
                safe_ranged_standoff_wu(ranged_range).max(ranged_dist + 3 * WORLD_UNITS_PER_CELL);
            if let Some(safe_anchor) = ctx.terrain.choose_safe_high_ground_staging(
                ctx.snapshot.army_center,
                ranged_pos,
                min_safe,
                min_safe + 8 * WORLD_UNITS_PER_CELL,
                ranged_pos,
                min_safe,
                ctx.influence,
            ) && melee_under_ranged_threat(ctx.snapshot, safe_anchor).is_none()
            {
                anchor = safe_anchor;
            } else {
                force_engage_ranged = true;
            }
        }
    }

    let in_opening_or_committed_skirmish = ctx.game_plan.is_some_and(|gp| {
        matches!(gp.phase, GamePhase::OpeningFormUp)
            || (matches!(gp.phase, GamePhase::SkirmishAndTrade) && gp.is_committed(ctx.tick))
    });
    let stage_u = if is_1v1_underdog_all_in(ctx.snapshot, false)
        || (!in_opening_or_committed_skirmish
            && is_1v1_overwhelming_closeout(ctx.world, ctx.bot_team, ctx.snapshot))
    {
        180
    } else if force_engage_ranged || combat_stale {
        260
    } else if hold_ffa {
        890
    } else if phase_hold {
        810
    } else {
        410 + (clock_pct / 5)
    };

    push_or_upgrade_task(
        tasks,
        SquadTask::new(
            TaskKey::new(SquadTaskKind::StageHighGround, 0),
            anchor,
            primary_threat,
            4 * WORLD_UNITS_PER_CELL,
            stage_u,
            our_val,
        ),
    );
}

fn compute_flank_and_scout_goals<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    target_pos: (i32, i32),
    want_scout: bool,
) -> ((i32, i32), Option<(i32, i32)>) {
    let center_goal = ctx.terrain.choose_vanguard_anchor(
        ctx.snapshot.army_center,
        target_pos,
        MAX_ADVANCE_STEP_WU,
        ctx.influence,
    );
    let dx = target_pos.0 - ctx.snapshot.army_center.0;
    let dy = target_pos.1 - ctx.snapshot.army_center.1;
    let len = distance2d(dx, dy).max(1);
    let closing_in = len <= 8 * WORLD_UNITS_PER_CELL;
    let lateral = if closing_in {
        2 * WORLD_UNITS_PER_CELL + 256
    } else {
        ctx.params
            .flank_lateral_offset_wu
            .clamp(3 * WORLD_UNITS_PER_CELL, 10 * WORLD_UNITS_PER_CELL)
    };
    let flank_base = if closing_in {
        ctx.snapshot
            .enemy_aoe_positions
            .iter()
            .copied()
            .min_by_key(|&p| distance2d(p.0 - target_pos.0, p.1 - target_pos.1))
            .filter(|&p| {
                distance2d(p.0 - target_pos.0, p.1 - target_pos.1) <= 8 * WORLD_UNITS_PER_CELL
            })
            .unwrap_or(target_pos)
    } else {
        center_goal
    };
    let perp_x = ((-i64::from(dy) * i64::from(lateral)) / i64::from(len)) as i32;
    let perp_y = ((i64::from(dx) * i64::from(lateral)) / i64::from(len)) as i32;

    let left_raw = clamp_to_map_bounds(ctx.world, (flank_base.0 + perp_x, flank_base.1 + perp_y));
    let right_raw = clamp_to_map_bounds(ctx.world, (flank_base.0 - perp_x, flank_base.1 - perp_y));
    let left_anchor = ctx
        .terrain
        .choose_vanguard_anchor(left_raw, left_raw, 0, ctx.influence);
    let right_anchor = ctx
        .terrain
        .choose_vanguard_anchor(right_raw, right_raw, 0, ctx.influence);

    let score_side = |pt: (i32, i32)| -> i64 {
        let tile = ctx.terrain.tile_at_world(pt.0, pt.1);
        let walk = if tile.is_walkable() { 0i64 } else { -20_000 };
        let media = match tile.media {
            MediaDepth::Dry => 800i64,
            MediaDepth::Shallow => -400,
            MediaDepth::Deep => -8_000,
        };
        let reach = if ctx.terrain.is_direct_segment_passable(center_goal, pt) {
            0i64
        } else {
            -12_000
        };
        walk + media + reach + i64::from(tile.mean_z) * 4
    };
    let left_score = score_side(left_anchor);
    let right_score = score_side(right_anchor);
    let (flank_goal, opp_perp) = if left_score.max(right_score) <= -12_000 {
        (center_goal, (-perp_x, -perp_y))
    } else if left_score >= right_score {
        (left_anchor, (-perp_x, -perp_y))
    } else {
        (right_anchor, (perp_x, perp_y))
    };

    let scout_goal = if want_scout && !closing_in {
        let lead = ctx
            .params
            .scout_lead_offset_wu
            .clamp(3 * WORLD_UNITS_PER_CELL, 8 * WORLD_UNITS_PER_CELL)
            .min(
                len.saturating_sub(2 * WORLD_UNITS_PER_CELL)
                    .max(2 * WORLD_UNITS_PER_CELL),
            );
        let fwd_x = ((i64::from(dx) * i64::from(lead)) / i64::from(len)) as i32;
        let fwd_y = ((i64::from(dy) * i64::from(lead)) / i64::from(len)) as i32;
        let raw_scout = clamp_to_map_bounds(
            ctx.world,
            (
                center_goal.0 + fwd_x + opp_perp.0 / 2,
                center_goal.1 + fwd_y + opp_perp.1 / 2,
            ),
        );
        Some(
            ctx.terrain
                .choose_vanguard_anchor(raw_scout, raw_scout, 0, ctx.influence),
        )
    } else {
        None
    };

    (flank_goal, scout_goal)
}

fn choose_overwatch_perch<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    target_pos: (i32, i32),
    has_active_obj_zone: bool,
    allow_staging_fallback: bool,
) -> Option<((i32, i32), i32)> {
    let max_range = ctx.snapshot.our_max_range_wu;
    if max_range <= MELEE_RANGE_THRESHOLD_WU {
        return None;
    }
    if let Some(GamePhase::ClaimPosition { anchor }) = ctx.game_plan.map(|gp| gp.phase) {
        let d = distance2d(anchor.0 - target_pos.0, anchor.1 - target_pos.1);
        let d_army = distance2d(
            anchor.0 - ctx.snapshot.army_center.0,
            anchor.1 - ctx.snapshot.army_center.1,
        );
        let ax = i64::from(ctx.snapshot.army_center.0 - target_pos.0);
        let ay = i64::from(ctx.snapshot.army_center.1 - target_pos.1);
        let tx = i64::from(anchor.0 - target_pos.0);
        let ty = i64::from(anchor.1 - target_pos.1);
        let on_friendly_side = ax * tx + ay * ty > 0;
        let allow_claim_shortcut =
            !has_active_obj_zone || (d_army <= 12 * WORLD_UNITS_PER_CELL && on_friendly_side);
        if allow_claim_shortcut && d <= max_range + 4 * WORLD_UNITS_PER_CELL {
            let az = if ctx.world.has_terrain_heights() {
                ctx.world.sample_ground_z(anchor) - ctx.world.sample_ground_z(target_pos)
            } else {
                ctx.terrain.tile_at_world(anchor.0, anchor.1).mean_z
                    - ctx.terrain.tile_at_world(target_pos.0, target_pos.1).mean_z
            };
            return Some((anchor, az));
        }
    }

    let min_dist = (max_range / 2).max(5 * WORLD_UNITS_PER_CELL);
    let max_dist = max_range.max(min_dist + WORLD_UNITS_PER_CELL);
    let target_z = if ctx.world.has_terrain_heights() {
        ctx.world.sample_ground_z(target_pos)
    } else {
        ctx.terrain.tile_at_world(target_pos.0, target_pos.1).mean_z
    };
    let d_army_target = distance2d(
        ctx.snapshot.army_center.0 - target_pos.0,
        ctx.snapshot.army_center.1 - target_pos.1,
    );
    let ax = i64::from(ctx.snapshot.army_center.0 - target_pos.0);
    let ay = i64::from(ctx.snapshot.army_center.1 - target_pos.1);
    let high_arc =
        !ctx.snapshot.friendly_artillery.is_empty() && ctx.snapshot.friendly_ranged.is_empty();
    let elev_w = i64::from(ctx.params.perch_elevation_weight.max(1));

    let mut best: Option<(i64, (i32, i32), i32)> = None;
    for (idx, tile) in ctx.terrain.tiles().iter().enumerate() {
        if !tile.is_walkable() || tile.media == MediaDepth::Deep {
            continue;
        }
        let d_target = distance2d(tile.center.0 - target_pos.0, tile.center.1 - target_pos.1);
        if d_target < min_dist || d_target > max_dist {
            continue;
        }
        let d_army = distance2d(
            tile.center.0 - ctx.snapshot.army_center.0,
            tile.center.1 - ctx.snapshot.army_center.1,
        );
        if d_army > 12 * WORLD_UNITS_PER_CELL || d_army > d_army_target {
            continue;
        }
        let tx = i64::from(tile.center.0 - target_pos.0);
        let ty = i64::from(tile.center.1 - target_pos.1);
        if ax * tx + ay * ty <= 0 {
            continue;
        }
        if nearest_enemy_position(ctx.snapshot, tile.center).is_some_and(|ep| {
            distance2d(ep.0 - tile.center.0, ep.1 - tile.center.1) < 6 * WORLD_UNITS_PER_CELL
        }) {
            continue;
        }
        let tile_z = if ctx.world.has_terrain_heights() {
            ctx.world.sample_ground_z(tile.center)
        } else {
            tile.mean_z
        };
        if ctx.params.enable_ballistic_los
            && !ctx.world.has_clear_ballistic_los(
                tile.center,
                tile_z,
                target_pos,
                target_z,
                high_arc,
            )
        {
            continue;
        }
        let dz = tile_z - target_z;
        let dry_bonus = if tile.media == MediaDepth::Dry {
            1_400i64
        } else {
            -500
        };
        let threat = ctx.influence.enemy_threat.get(idx).copied().unwrap_or(0);
        let score =
            dry_bonus + i64::from(dz) * elev_w * 4 - i64::from(d_army) / 2 - i64::from(threat) * 2;
        if best.is_none_or(|(b, _, _)| score > b) {
            best = Some((score, tile.center, dz));
        }
    }

    if let Some((_, pos, dz)) = best {
        return Some((pos, dz));
    }
    if allow_staging_fallback {
        let desired_standoff = (max_range - WORLD_UNITS_PER_CELL)
            .clamp(6 * WORLD_UNITS_PER_CELL, 13 * WORLD_UNITS_PER_CELL);
        let perch_pos = ctx.terrain.choose_high_ground_staging(
            ctx.snapshot.army_center,
            target_pos,
            (desired_standoff - 2 * WORLD_UNITS_PER_CELL).max(5 * WORLD_UNITS_PER_CELL),
            desired_standoff + ctx.params.poke_standoff_margin_wu,
            ctx.influence,
        );
        let perch_z = if ctx.world.has_terrain_heights() {
            ctx.world.sample_ground_z(perch_pos)
        } else {
            ctx.terrain.tile_at_world(perch_pos.0, perch_pos.1).mean_z
        };
        return Some((perch_pos, perch_z - target_z));
    }
    None
}

fn emit_retreat_safe_task<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    if ctx.snapshot.enemy_points.is_empty() {
        return;
    }
    let we_hold_obj = we_hold_any_objective_flag(ctx.world, ctx.bot_team);
    if is_1v1_underdog_all_in(ctx.snapshot, we_hold_obj)
        || is_1v1_overwhelming_closeout(ctx.world, ctx.bot_team, ctx.snapshot)
    {
        return;
    }
    if ctx.snapshot.enemy_by_team.len() <= 1
        && we_hold_obj
        && matches!(
            ctx.world.game_type(),
            GAME_TYPE_LAST_MAN_ON_THE_HILL | GAME_TYPE_KING_OF_THE_HILL
        )
    {
        return;
    }
    let melee_poked = melee_under_ranged_threat(ctx.snapshot, ctx.snapshot.army_center);
    let recent_unreturned = ctx
        .game_plan
        .is_some_and(|gp| gp.took_recent_unreturned_loss(ctx.tick, ctx.snapshot.our_value))
        && ctx.snapshot.enemy_max_range_wu > ctx.snapshot.our_max_range_wu;
    let sandwiched = ctx.snapshot.enemy_by_team.len() >= 2 && is_sandwiched_in_ffa(ctx.snapshot);

    if melee_poked.is_none() && !recent_unreturned && !sandwiched {
        return;
    }

    let (threat_pos, min_safe) = match melee_poked {
        Some((rpos, rdist, rrange)) => {
            let (local_enemy_val, _) =
                enemy_strength_near(ctx.snapshot, rpos, 10 * WORLD_UNITS_PER_CELL);
            if ctx.snapshot.our_value >= local_enemy_val || rdist <= 9 * WORLD_UNITS_PER_CELL {
                return;
            }
            (
                rpos,
                safe_ranged_standoff_wu(rrange).max(rdist + 3 * WORLD_UNITS_PER_CELL),
            )
        }
        None => (
            primary_threat,
            safe_ranged_standoff_wu(ctx.snapshot.enemy_max_range_wu),
        ),
    };

    let Some(safe_pos) = ctx.terrain.choose_safe_high_ground_staging(
        ctx.snapshot.army_center,
        threat_pos,
        min_safe,
        min_safe + 8 * WORLD_UNITS_PER_CELL,
        threat_pos,
        min_safe,
        ctx.influence,
    ) else {
        return;
    };
    if melee_poked.is_some() && melee_under_ranged_threat(ctx.snapshot, safe_pos).is_some() {
        return;
    }

    let lmoth_endgame =
        is_lmoth_endgame_override_view(ctx.world, ctx.bot_team, ctx.snapshot.army_center);
    let mut urgency = if lmoth_endgame {
        220
    } else if melee_poked.is_some() && recent_unreturned {
        800
    } else if sandwiched {
        760
    } else {
        690
    };
    if !lmoth_endgame && ctx.snapshot.our_ranged_value == 0 && melee_poked.is_some() {
        urgency += 40;
    }

    push_or_upgrade_task(
        tasks,
        SquadTask::new(
            TaskKey::new(SquadTaskKind::RetreatSafe, 0),
            safe_pos,
            threat_pos,
            4 * WORLD_UNITS_PER_CELL,
            urgency,
            ctx.snapshot.our_value.max(300),
        )
        .with_assignees(0, 8),
    );
}

pub(super) fn emit_roam_explore_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    tasks: &mut Vec<SquadTask>,
) {
    let (cw, ch) = ctx.world.map_cells();
    let w_wu = cw.max(16) * WORLD_UNITS_PER_CELL;
    let h_wu = ch.max(16) * WORLD_UNITS_PER_CELL;
    let center = ctx.world.map_center();
    let sectors = [
        center,
        (w_wu / 3, h_wu / 3),
        ((w_wu * 2) / 3, h_wu / 3),
        ((w_wu * 2) / 3, (h_wu * 2) / 3),
        (w_wu / 3, (h_wu * 2) / 3),
    ];

    let near_center = distance2d(
        center.0 - ctx.snapshot.army_center.0,
        center.1 - ctx.snapshot.army_center.1,
    ) <= 5 * WORLD_UNITS_PER_CELL;
    let phase_idx = ((ctx.bot_team.max(0) as u32)
        .wrapping_mul(3)
        .wrapping_add(ctx.tick / 360)) as usize;

    let hunt_goal = if ctx.snapshot.enemy_points.is_empty() {
        ctx.snapshot.remembered_hunt_goal
    } else {
        None
    };
    let primary_raw = hunt_goal.unwrap_or_else(|| {
        if near_center {
            sectors[1 + (phase_idx % 4)]
        } else {
            sectors[phase_idx % 5]
        }
    });
    let secondary_raw = sectors[1 + ((phase_idx + 2) % 4)];

    let primary_pos = ctx.terrain.choose_vanguard_anchor(
        ctx.snapshot.army_center,
        primary_raw,
        MAX_ADVANCE_STEP_WU,
        ctx.influence,
    );
    let secondary_pos = ctx.terrain.choose_vanguard_anchor(
        ctx.snapshot.army_center,
        secondary_raw,
        MAX_ADVANCE_STEP_WU,
        ctx.influence,
    );

    let our_val = ctx.snapshot.our_value.max(300);
    let r4 = 4 * WORLD_UNITS_PER_CELL;
    let (primary_urgency, primary_sat, primary_facing) = if let Some(goal) = hunt_goal {
        let urgency = if ctx.snapshot.remembered_enemy_value >= 200 {
            740
        } else if ctx.world.game_type() == GAME_TYPE_BODY_COUNT {
            640
        } else {
            480
        };
        let facing =
            if distance2d(goal.0 - primary_pos.0, goal.1 - primary_pos.1) > WORLD_UNITS_PER_CELL {
                goal
            } else {
                center
            };
        (urgency, our_val, facing)
    } else {
        (420, (our_val * 65) / 100, center)
    };
    push_or_upgrade_task(
        tasks,
        SquadTask::new(
            TaskKey::for_tile(SquadTaskKind::RoamExplore, ctx.terrain, primary_pos),
            primary_pos,
            primary_facing,
            r4,
            primary_urgency,
            primary_sat,
        )
        .with_assignees(1, 6),
    );
    if secondary_pos != primary_pos
        && !(hunt_goal.is_some() && ctx.snapshot.remembered_enemy_value >= 200)
    {
        push_or_upgrade_task(
            tasks,
            SquadTask::new(
                TaskKey::for_tile(SquadTaskKind::RoamExplore, ctx.terrain, secondary_pos),
                secondary_pos,
                center,
                r4,
                330,
                (our_val * 45) / 100,
            )
            .with_assignees(0, 4),
        );
    }
}
