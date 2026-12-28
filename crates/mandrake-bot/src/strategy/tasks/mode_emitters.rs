use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_sim::engine_move::distance2d;

use super::{
    CLUSTER_AXIS_DIRECT, CLUSTER_AXIS_VIP, SquadTask, SquadTaskKind, TaskEmitCtx, TaskKey,
    clamp_to_map_bounds, count_rival_teams_near, flag_pickup_object, goal_zone_center,
    is_team_ours_or_allied, lead_toward_threat, point_in_goal_zone, push_or_upgrade_task,
};
use crate::plan::{
    GameDoctrine, GamePhase, KOTH_APPROACH_RADIUS_WU, KOTH_STALEMATE_TICKS,
    LMOTH_ENEMY_HOLD_CONTEST_TICKS, LMOTH_STALEMATE_TICKS, healthy_enemy_team_count,
    is_1v1_underdog_all_in,
};
use crate::policy::is_lmoth_endgame_override_view;
use crate::strategy::formation_spacing::{
    compute_screen_position, enemy_strength_near, melee_under_ranged_threat,
    offset_relative_to_axis, safe_ranged_standoff_wu,
};
use crate::strategy::snapshot::{friendly_unit_count, nearest_enemy_position};
use crate::strategy::{
    EnemyCluster, GAME_TYPE_FLAG_RALLY, KOTH_CAPTURE_RADIUS, LMOTH_CAPTURE_RADIUS,
    LMOTH_ENDGAME_TICKS, LMOTH_HILL_WATCH_EXIT_HYSTERESIS_WU, LMOTH_OPENING_STAGE_TICKS,
    MAX_ADVANCE_STEP_WU, STAMPEDE_CAPTURE_RADIUS,
};
use crate::terrain::MediaDepth;
use crate::world::{BotWorldView, ObjectiveFlagView};

fn choose_hill_staging_pos<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    hill_pos: (i32, i32),
    capture_radius: i32,
) -> (i32, i32) {
    let max_weapon_range = ctx
        .snapshot
        .our_max_range_wu
        .max(ctx.snapshot.enemy_max_range_wu);
    let extra_range = max_weapon_range
        .saturating_sub(10 * WORLD_UNITS_PER_CELL)
        .max(0);
    let base_min = capture_radius + 2 * WORLD_UNITS_PER_CELL;
    let base_max = capture_radius + 7 * WORLD_UNITS_PER_CELL;
    let (map_w, map_h) = ctx.world.map_cells();
    let margin = 3 * WORLD_UNITS_PER_CELL;
    let max_x_dist = hill_pos.0.max(map_w * WORLD_UNITS_PER_CELL - hill_pos.0) - margin;
    let max_y_dist = hill_pos.1.max(map_h * WORLD_UNITS_PER_CELL - hill_pos.1) - margin;
    let map_reach = max_x_dist.max(max_y_dist).max(base_max);
    let min_standoff = (base_min + extra_range)
        .min(map_reach.saturating_sub(4 * WORLD_UNITS_PER_CELL))
        .max(base_min);
    let max_standoff = (min_standoff + 5 * WORLD_UNITS_PER_CELL)
        .min(map_reach)
        .max(min_standoff + 2 * WORLD_UNITS_PER_CELL);

    let underdog_all_in = is_1v1_underdog_all_in(ctx.snapshot, false);

    if !underdog_all_in
        && let Some((ranged_pos, ranged_dist, ranged_range)) =
            melee_under_ranged_threat(ctx.snapshot, ctx.snapshot.army_center)
    {
        let (local_enemy_val, _) =
            enemy_strength_near(ctx.snapshot, ranged_pos, 10 * WORLD_UNITS_PER_CELL);
        if ctx.snapshot.our_value < local_enemy_val {
            let min_safe =
                safe_ranged_standoff_wu(ranged_range).max(ranged_dist + 3 * WORLD_UNITS_PER_CELL);
            let safe_max = max_standoff.max(capture_radius + 14 * WORLD_UNITS_PER_CELL);
            if let Some(safe_stage) = ctx.terrain.choose_safe_high_ground_staging(
                ctx.snapshot.army_center,
                hill_pos,
                min_standoff,
                safe_max,
                ranged_pos,
                min_safe,
                ctx.influence,
            ) && melee_under_ranged_threat(ctx.snapshot, safe_stage).is_none()
            {
                return safe_stage;
            }
        }
    }

    if !underdog_all_in
        && let Some(nearest_enemy) = nearest_enemy_position(ctx.snapshot, ctx.snapshot.army_center)
    {
        let d_enemy = distance2d(
            nearest_enemy.0 - ctx.snapshot.army_center.0,
            nearest_enemy.1 - ctx.snapshot.army_center.1,
        );
        if d_enemy <= 11 * WORLD_UNITS_PER_CELL {
            let (local_enemy_val, _) =
                enemy_strength_near(ctx.snapshot, nearest_enemy, 10 * WORLD_UNITS_PER_CELL);
            if ctx.snapshot.our_value < local_enemy_val {
                let min_safe = (d_enemy + 3 * WORLD_UNITS_PER_CELL).max(11 * WORLD_UNITS_PER_CELL);
                if let Some(safe_stage) = ctx.terrain.choose_safe_high_ground_staging(
                    ctx.snapshot.army_center,
                    hill_pos,
                    min_standoff,
                    max_standoff.max(capture_radius + 12 * WORLD_UNITS_PER_CELL),
                    nearest_enemy,
                    min_safe,
                    ctx.influence,
                ) {
                    return safe_stage;
                }
            }
        }
    }

    ctx.terrain.choose_high_ground_staging(
        ctx.snapshot.army_center,
        hill_pos,
        min_standoff,
        max_standoff,
        ctx.influence,
    )
}

pub(super) fn emit_steal_the_bacon_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let strongest_enemy = ctx
        .snapshot
        .enemy_by_team
        .values()
        .copied()
        .max()
        .unwrap_or(0);
    let active_enemy_teams = ctx.snapshot.enemy_by_team.len();
    let has_movable = (0..ctx.world.objective_flag_count())
        .filter_map(|i| ctx.world.objective_flag(i))
        .any(|f| f.is_movable_ball);

    for idx in 0..ctx.world.objective_flag_count() {
        let Some(flag) = ctx.world.objective_flag(idx) else {
            continue;
        };
        if has_movable && !flag.is_movable_ball {
            continue;
        }
        let ball_pos = flag.position;
        let threat_pos = nearest_enemy_position(ctx.snapshot, ball_pos).unwrap_or(primary_threat);
        let we_hold = is_team_ours_or_allied(ctx.world, ctx.bot_team, flag.holder_team);
        let endgame = clock_pct >= 100;

        if we_hold {
            let keep_away = if !ctx.snapshot.enemy_points.is_empty() {
                let raw = clamp_to_map_bounds(
                    ctx.world,
                    offset_relative_to_axis(ball_pos, threat_pos, 6 * WORLD_UNITS_PER_CELL, 0),
                );
                let tile = ctx.terrain.tile_at_world(raw.0, raw.1);
                if tile.is_walkable() && tile.media != MediaDepth::Deep {
                    raw
                } else {
                    ctx.terrain.choose_high_ground_staging(
                        ball_pos,
                        threat_pos,
                        6 * WORLD_UNITS_PER_CELL,
                        14 * WORLD_UNITS_PER_CELL,
                        ctx.influence,
                    )
                }
            } else {
                ball_pos
            };
            let escort_pos = if ctx.snapshot.enemy_points.is_empty() {
                ball_pos
            } else {
                lead_toward_threat(
                    ball_pos,
                    threat_pos,
                    3 * WORLD_UNITS_PER_CELL,
                    ctx.terrain,
                    ctx.influence,
                )
            };

            push_or_upgrade_task(
                tasks,
                SquadTask::new(
                    TaskKey::for_object(SquadTaskKind::HoldZone, flag.object_identifier, idx),
                    keep_away,
                    threat_pos,
                    3 * WORLD_UNITS_PER_CELL,
                    890 + (clock_pct * 110) / 100,
                    350,
                )
                .with_assignees(1, 1),
            );
            push_or_upgrade_task(
                tasks,
                SquadTask::new(
                    TaskKey::for_object(SquadTaskKind::EscortTarget, flag.object_identifier, idx),
                    escort_pos,
                    threat_pos,
                    4 * WORLD_UNITS_PER_CELL,
                    820 + (clock_pct * 160) / 100,
                    (our_val * 70) / 100,
                )
                .with_assignees(1, 6)
                .with_ring(false, endgame),
            );
        } else {
            let is_loose = flag.holder_team < 0;
            let outnumbered_ffa = active_enemy_teams >= 2
                && !endgame
                && i64::from(ctx.snapshot.our_value) * 100
                    < i64::from(strongest_enemy) * i64::from(ctx.params.ffa_hold_value_ratio_pct);
            let mut urgency = if is_loose {
                860 + (clock_pct * 140) / 100
            } else {
                680 + (clock_pct * 320) / 100
            };
            if !is_loose && outnumbered_ffa && clock_pct < 70 {
                urgency -= 220;
                let stage_pos = choose_hill_staging_pos(ctx, ball_pos, LMOTH_CAPTURE_RADIUS);
                push_or_upgrade_task(
                    tasks,
                    SquadTask::new(
                        TaskKey::for_object(
                            SquadTaskKind::StageHighGround,
                            flag.object_identifier,
                            idx,
                        ),
                        stage_pos,
                        ball_pos,
                        4 * WORLD_UNITS_PER_CELL,
                        790 - (clock_pct * 3),
                        our_val,
                    ),
                );
            }

            let pickup = is_loose.then(|| flag_pickup_object(&flag)).flatten();
            let sat = if pickup.is_some() {
                380
            } else if endgame {
                our_val
            } else {
                (our_val * 80) / 100
            };
            push_or_upgrade_task(
                tasks,
                SquadTask::new(
                    TaskKey::for_object(SquadTaskKind::FetchObject, flag.object_identifier, idx),
                    ball_pos,
                    threat_pos,
                    2 * WORLD_UNITS_PER_CELL,
                    urgency,
                    sat,
                )
                .with_pickup(pickup)
                .with_assignees(1, if pickup.is_some() { 2 } else { 8 })
                .with_ring(is_loose, endgame)
                .with_target_team((!is_loose).then_some(flag.holder_team)),
            );

            if is_loose && !ctx.snapshot.enemy_points.is_empty() {
                let escort_pos = lead_toward_threat(
                    ball_pos,
                    threat_pos,
                    2 * WORLD_UNITS_PER_CELL,
                    ctx.terrain,
                    ctx.influence,
                );
                push_or_upgrade_task(
                    tasks,
                    SquadTask::new(
                        TaskKey::for_object(
                            SquadTaskKind::ScreenBetween,
                            flag.object_identifier,
                            idx,
                        ),
                        escort_pos,
                        threat_pos,
                        3 * WORLD_UNITS_PER_CELL,
                        770 + (clock_pct * 100) / 100,
                        (our_val * 65) / 100,
                    ),
                );
            }
        }
    }
}

pub(super) fn emit_lmoth_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let strongest_enemy = ctx
        .snapshot
        .enemy_by_team
        .values()
        .copied()
        .max()
        .unwrap_or(0);
    let active_enemy_teams = ctx.snapshot.enemy_by_team.len();
    let endgame = clock_pct >= 100
        || is_lmoth_endgame_override_view(ctx.world, ctx.bot_team, ctx.snapshot.army_center);

    let healthy_rivals = healthy_enemy_team_count(ctx.snapshot);
    let non_aggressor = ctx.game_plan.is_none_or(|gp| {
        gp.doctrine != GameDoctrine::TempoPush
            && !matches!(gp.phase, GamePhase::DecisiveCommit { .. })
    });
    let decisive_commit = ctx
        .game_plan
        .is_some_and(|gp| matches!(gp.phase, GamePhase::DecisiveCommit { .. }));
    let patient_doctrine = ctx
        .game_plan
        .is_none_or(|gp| gp.doctrine == GameDoctrine::PatientThirdParty);
    let opening_stage_active = active_enemy_teams >= 2
        && ctx.world.game_state() == 2
        && ctx.world.game_timer() > LMOTH_ENDGAME_TICKS * 2
        && ctx
            .game_plan
            .map_or(ctx.tick < LMOTH_OPENING_STAGE_TICKS, |gp| {
                let start = gp.active_play_start_tick.unwrap_or(ctx.tick);
                ctx.tick.saturating_sub(start) < LMOTH_OPENING_STAGE_TICKS
            });
    let outnumbered = i64::from(ctx.snapshot.our_value) * 100
        < i64::from(strongest_enemy) * i64::from(ctx.params.ffa_hold_value_ratio_pct);
    let took_unreturned_loss = ctx
        .game_plan
        .is_some_and(|gp| gp.took_recent_unreturned_loss(ctx.tick, ctx.snapshot.our_value));
    let enemy_held_long = ctx
        .game_plan
        .is_some_and(|gp| gp.koth_enemy_hold_ticks >= LMOTH_ENEMY_HOLD_CONTEST_TICKS);
    let lmoth_stale = ctx
        .game_plan
        .is_some_and(|gp| gp.is_combat_stale(ctx.tick, LMOTH_STALEMATE_TICKS));
    let max_weapon_range = ctx
        .snapshot
        .our_max_range_wu
        .max(ctx.snapshot.enemy_max_range_wu);
    let skirmish_range = if max_weapon_range > 4 * WORLD_UNITS_PER_CELL {
        max_weapon_range
            .saturating_add(2 * WORLD_UNITS_PER_CELL)
            .clamp(12 * WORLD_UNITS_PER_CELL, 20 * WORLD_UNITS_PER_CELL)
    } else {
        11 * WORLD_UNITS_PER_CELL
    };

    for idx in 0..ctx.world.objective_flag_count() {
        let Some(flag) = ctx.world.objective_flag(idx) else {
            continue;
        };
        let hill_pos = flag.position;
        let we_hold = is_team_ours_or_allied(ctx.world, ctx.bot_team, flag.holder_team);
        let threat_pos = nearest_enemy_position(ctx.snapshot, hill_pos).unwrap_or(primary_threat);
        let watch_rad = LMOTH_CAPTURE_RADIUS + 5 * WORLD_UNITS_PER_CELL;
        let exit_rad = watch_rad + LMOTH_HILL_WATCH_EXIT_HYSTERESIS_WU;
        let (contested_rivals, enemy_val_on_hill) =
            count_rival_teams_near(ctx.snapshot, hill_pos, watch_rad);
        let (near_rivals, _) = count_rival_teams_near(ctx.snapshot, hill_pos, exit_rad);

        let vulnerable_melee_under_fire = !endgame
            && active_enemy_teams >= 2
            && we_hold
            && melee_under_ranged_threat(ctx.snapshot, ctx.snapshot.army_center).is_some()
            && (ctx.snapshot.our_value < strongest_enemy || friendly_unit_count(ctx.snapshot) <= 6);
        let underdog_all_in = is_1v1_underdog_all_in(ctx.snapshot, we_hold);
        let d_hill_army = distance2d(
            hill_pos.0 - ctx.snapshot.army_center.0,
            hill_pos.1 - ctx.snapshot.army_center.1,
        );
        let close_1v1_rush = !we_hold
            && !endgame
            && clock_pct < 90
            && active_enemy_teams == 1
            && ctx.snapshot.enemy_clusters.iter().any(|c| {
                let team_total = ctx
                    .snapshot
                    .enemy_by_team
                    .get(&c.team)
                    .copied()
                    .unwrap_or(c.combat_value);
                let primary = c.combat_value >= 900
                    || i64::from(c.combat_value) * 100 >= i64::from(team_total.max(1)) * 50;
                let d_enemy = distance2d(
                    c.center.0 - ctx.snapshot.army_center.0,
                    c.center.1 - ctx.snapshot.army_center.1,
                );
                primary
                    && d_enemy <= 13 * WORLD_UNITS_PER_CELL
                    && d_enemy <= d_hill_army + 4 * WORLD_UNITS_PER_CELL
            });

        let weak_holder = contested_rivals == 1
            && i64::from(enemy_val_on_hill) * 100
                <= i64::from(ctx.snapshot.our_value)
                    * i64::from(ctx.params.lmoth_early_push_ratio_pct);
        let clear_holder_advantage = contested_rivals == 1
            && i64::from(ctx.snapshot.our_value) * 100 >= i64::from(strongest_enemy) * 115
            && i64::from(ctx.snapshot.our_value) * 100 >= i64::from(enemy_val_on_hill) * 105;
        let stale_or_long_hold_contest = contested_rivals == 1
            && ((enemy_held_long
                && i64::from(ctx.snapshot.our_value) * 100 >= i64::from(enemy_val_on_hill) * 90)
                || (lmoth_stale
                    && i64::from(ctx.snapshot.our_value) * 100 >= i64::from(strongest_enemy) * 90));
        let multi_ffa_early_stage = !we_hold
            && contested_rivals >= 1
            && active_enemy_teams >= 3
            && healthy_rivals >= 3
            && ctx.world.game_state() == 2
            && ctx.world.game_timer() > LMOTH_ENDGAME_TICKS * 2
            && non_aggressor
            && !clear_holder_advantage
            && !stale_or_long_hold_contest;

        let d_threat_hill = distance2d(threat_pos.0 - hill_pos.0, threat_pos.1 - hill_pos.1);
        let close_hill_contest = d_threat_hill <= LMOTH_CAPTURE_RADIUS + 4 * WORLD_UNITS_PER_CELL;

        let intruder_pressure = if !we_hold {
            nearest_enemy_position(ctx.snapshot, ctx.snapshot.army_center).map_or(0, |ep| {
                let d_army = distance2d(
                    ep.0 - ctx.snapshot.army_center.0,
                    ep.1 - ctx.snapshot.army_center.1,
                );
                let d_hill = distance2d(ep.0 - hill_pos.0, ep.1 - hill_pos.1);
                if d_army >= skirmish_range
                    || (d_hill <= LMOTH_CAPTURE_RADIUS + 4 * WORLD_UNITS_PER_CELL
                        && d_army > 10 * WORLD_UNITS_PER_CELL)
                {
                    return 0;
                }
                let (local_val, _) =
                    enemy_strength_near(ctx.snapshot, ep, 10 * WORLD_UNITS_PER_CELL);
                if i64::from(ctx.snapshot.our_value) * 100 < i64::from(local_val) * 80
                    && ctx.snapshot.our_ranged_value == 0
                    && d_army > 10 * WORLD_UNITS_PER_CELL
                {
                    return 0;
                }
                let span = (skirmish_range / 3).max(4 * WORLD_UNITS_PER_CELL);
                (((skirmish_range - d_army) * 420) / span).clamp(0, 420)
            })
        } else {
            0
        };

        let (hold_urgency, stage_urgency) = if endgame {
            (1_000, 0)
        } else if vulnerable_melee_under_fire {
            (450, 880)
        } else if we_hold {
            let base_hold = if close_hill_contest { 940 } else { 820 };
            (base_hold + (clock_pct * 60) / 100, 260)
        } else if active_enemy_teams <= 1 {
            let mut u = if underdog_all_in {
                860 + (clock_pct * 120) / 100
            } else if contested_rivals == 0 || weak_holder {
                810 + (clock_pct * 150) / 100
            } else {
                680 + (clock_pct * 240) / 100
            };
            if close_1v1_rush {
                u = (u - 220).max(580);
            }
            (u, 180)
        } else if contested_rivals >= 2 {
            let hu = 340 + (clock_pct * 560) / 100 - ((100 - clock_pct) * 180) / 100;
            let su = 860 - (clock_pct * 220) / 100;
            (hu, su)
        } else if multi_ffa_early_stage {
            (480 + (clock_pct * 300) / 100, 830)
        } else if contested_rivals == 1 && near_rivals >= 2 {
            (610 + (clock_pct * 260) / 100, 690)
        } else if contested_rivals == 0 {
            if opening_stage_active {
                (520 + (clock_pct * 200) / 100, 820)
            } else if !decisive_commit
                && ctx.snapshot.our_value < strongest_enemy
                && patient_doctrine
                && outnumbered
            {
                (540 + (clock_pct * 220) / 100, 790)
            } else {
                (830 + (clock_pct * 140) / 100, 420)
            }
        } else if weak_holder || clear_holder_advantage {
            (810 + (clock_pct * 150) / 100, 440)
        } else if decisive_commit || stale_or_long_hold_contest {
            (800 + (clock_pct * 160) / 100, 460)
        } else if ctx.snapshot.our_value >= enemy_val_on_hill || clock_pct >= 50 {
            (780 + (clock_pct * 160) / 100, 460)
        } else {
            (600 + (clock_pct * 320) / 100, 740 - (clock_pct * 220) / 100)
        };
        let final_stage_urgency = if underdog_all_in {
            stage_urgency.min(180)
        } else if took_unreturned_loss && !we_hold {
            stage_urgency.min(280)
        } else if intruder_pressure > 0 {
            (stage_urgency - intruder_pressure).max(240)
        } else {
            stage_urgency
        };

        push_or_upgrade_task(
            tasks,
            SquadTask::new(
                TaskKey::for_flag(SquadTaskKind::HoldZone, idx),
                hill_pos,
                threat_pos,
                LMOTH_CAPTURE_RADIUS,
                hold_urgency,
                if endgame {
                    our_val
                } else {
                    (our_val * 75) / 100
                },
            )
            .with_assignees(1, 8)
            .with_ring(true, endgame)
            .with_target_team((flag.holder_team >= 0 && !we_hold).then_some(flag.holder_team)),
        );

        if !endgame {
            let stage_pos = choose_hill_staging_pos(ctx, hill_pos, LMOTH_CAPTURE_RADIUS);
            push_or_upgrade_task(
                tasks,
                SquadTask::new(
                    TaskKey::for_flag(SquadTaskKind::StageHighGround, idx),
                    stage_pos,
                    hill_pos,
                    4 * WORLD_UNITS_PER_CELL,
                    final_stage_urgency,
                    our_val,
                ),
            );
        }
    }
}

pub(super) fn koth_urgent_catchup_floor<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
) -> Option<i32> {
    let lead = ctx.world.team_objective_clock_lead(ctx.bot_team)?;
    if lead >= 0 {
        return None;
    }
    let deficit = -i64::from(lead);
    let timer = i64::from(ctx.world.game_timer());
    let timed_clock_urgent = ctx.world.game_state() == 2 && timer > 0 && deficit * 2 >= timer;
    let alive_enemy_holds_any_flag = (0..ctx.world.objective_flag_count())
        .filter_map(|i| ctx.world.objective_flag(i))
        .any(|f| {
            f.holder_team >= 0
                && !is_team_ours_or_allied(ctx.world, ctx.bot_team, f.holder_team)
                && ctx.snapshot.enemy_by_team.contains_key(&f.holder_team)
        });
    if timed_clock_urgent || !alive_enemy_holds_any_flag {
        Some(if deficit * 3 >= timer.max(1) {
            980
        } else {
            930
        })
    } else {
        None
    }
}

pub(super) fn emit_koth_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let strongest_enemy = ctx
        .snapshot
        .enemy_by_team
        .values()
        .copied()
        .max()
        .unwrap_or(0);
    let total_enemy_val: i32 = ctx.snapshot.enemy_by_team.values().copied().sum();
    let active_enemy_teams = ctx.snapshot.enemy_by_team.len();
    let is_endgame = match ctx.world.game_state() {
        2 => ctx.world.game_timer() <= LMOTH_ENDGAME_TICKS,
        1 | 3 | 4 => true,
        _ => false,
    };

    let koth_clock_lead = ctx.world.team_objective_clock_lead(ctx.bot_team);
    let urgent_catchup_floor = koth_urgent_catchup_floor(ctx);
    let (hold_deficit_bonus, behind_or_tied) = match koth_clock_lead {
        Some(lead) => {
            let deficit_ticks = (-i64::from(lead)).clamp(0, 1_200) as i32;
            ((deficit_ticks * 180) / 1_200, lead <= 0)
        }
        None => (
            ctx.game_plan.map_or(0, |gp| {
                let deficit = gp
                    .koth_enemy_hold_ticks
                    .saturating_sub(gp.koth_our_hold_ticks)
                    .min(900) as i32;
                (deficit * 120) / 900
            }),
            ctx.game_plan
                .is_some_and(|gp| gp.koth_our_hold_ticks <= gp.koth_enemy_hold_ticks),
        ),
    };
    let uncontested_ticks = ctx
        .game_plan
        .and_then(|gp| gp.koth_uncontested_since_tick)
        .map_or(0, |since| ctx.tick.saturating_sub(since));

    let crowded_ffa_patient = active_enemy_teams >= 3
        && healthy_enemy_team_count(ctx.snapshot) >= 3
        && ctx
            .game_plan
            .is_none_or(|gp| gp.doctrine != GameDoctrine::TempoPush);
    let patient_skirmish = ctx.game_plan.is_some_and(|gp| {
        gp.doctrine == GameDoctrine::PatientThirdParty
            && matches!(
                gp.phase,
                GamePhase::ClaimPosition { .. } | GamePhase::SkirmishAndTrade
            )
    });
    let outnumbered = i64::from(ctx.snapshot.our_value) * 100
        < i64::from(strongest_enemy) * i64::from(ctx.params.ffa_hold_value_ratio_pct);

    for idx in 0..ctx.world.objective_flag_count() {
        let Some(flag) = ctx.world.objective_flag(idx) else {
            continue;
        };
        let hill_pos = flag.position;
        let we_hold = is_team_ours_or_allied(ctx.world, ctx.bot_team, flag.holder_team);
        let threat_pos = nearest_enemy_position(ctx.snapshot, hill_pos).unwrap_or(primary_threat);
        let enemy_far = distance2d(threat_pos.0 - hill_pos.0, threat_pos.1 - hill_pos.1)
            > KOTH_APPROACH_RADIUS_WU;
        let uncontested_stale = we_hold
            && urgent_catchup_floor.is_none()
            && active_enemy_teams == 1
            && enemy_far
            && uncontested_ticks > KOTH_STALEMATE_TICKS
            && (behind_or_tied || ctx.snapshot.our_value >= total_enemy_val);

        let (contested_rivals, _) = count_rival_teams_near(
            ctx.snapshot,
            hill_pos,
            KOTH_CAPTURE_RADIUS + 4 * WORLD_UNITS_PER_CELL,
        );
        let prefer_stage = urgent_catchup_floor.is_none()
            && !we_hold
            && active_enemy_teams >= 2
            && contested_rivals >= 2
            && (crowded_ffa_patient || patient_skirmish);

        let underdog_koth = is_1v1_underdog_all_in(ctx.snapshot, we_hold);
        let d_hill_army = distance2d(
            hill_pos.0 - ctx.snapshot.army_center.0,
            hill_pos.1 - ctx.snapshot.army_center.1,
        );
        let close_1v1_rush = !we_hold
            && !is_endgame
            && clock_pct < 90
            && active_enemy_teams == 1
            && ctx.snapshot.enemy_clusters.iter().any(|c| {
                let team_total = ctx
                    .snapshot
                    .enemy_by_team
                    .get(&c.team)
                    .copied()
                    .unwrap_or(c.combat_value);
                let primary = c.combat_value >= 900
                    || i64::from(c.combat_value) * 100 >= i64::from(team_total.max(1)) * 50;
                let d_enemy = distance2d(
                    c.center.0 - ctx.snapshot.army_center.0,
                    c.center.1 - ctx.snapshot.army_center.1,
                );
                primary
                    && d_enemy <= 13 * WORLD_UNITS_PER_CELL
                    && d_enemy <= d_hill_army + 4 * WORLD_UNITS_PER_CELL
            });

        let mut hold_urgency = if we_hold && is_endgame {
            1_000
        } else if uncontested_stale {
            220
        } else if prefer_stage {
            490
        } else if close_1v1_rush {
            (750 + hold_deficit_bonus + (clock_pct * 180) / 100 - 220).max(580)
        } else if underdog_koth {
            (850 + hold_deficit_bonus + (clock_pct * 130) / 100).min(980)
        } else {
            750 + hold_deficit_bonus + (clock_pct * 180) / 100
        };
        if let Some(floor) = urgent_catchup_floor {
            hold_urgency = hold_urgency.max(floor);
        }

        push_or_upgrade_task(
            tasks,
            SquadTask::new(
                TaskKey::for_flag(SquadTaskKind::HoldZone, idx),
                hill_pos,
                threat_pos,
                KOTH_CAPTURE_RADIUS,
                hold_urgency,
                if uncontested_stale {
                    (our_val * 25) / 100
                } else {
                    (our_val * 75) / 100
                },
            )
            .with_assignees(1, 8)
            .with_ring(true, we_hold && (is_endgame || clock_pct >= 85))
            .with_target_team((flag.holder_team >= 0 && !we_hold).then_some(flag.holder_team)),
        );

        if !we_hold && active_enemy_teams >= 2 && contested_rivals >= 2 {
            let stage_pos = choose_hill_staging_pos(ctx, hill_pos, KOTH_CAPTURE_RADIUS);
            let mut stage_urgency = if prefer_stage {
                810
            } else if outnumbered {
                720
            } else {
                540
            };
            if urgent_catchup_floor.is_some() {
                stage_urgency = stage_urgency.min(320);
            }
            push_or_upgrade_task(
                tasks,
                SquadTask::new(
                    TaskKey::for_flag(SquadTaskKind::StageHighGround, idx),
                    stage_pos,
                    hill_pos,
                    4 * WORLD_UNITS_PER_CELL,
                    stage_urgency,
                    our_val,
                ),
            );
        }
    }
}

pub(super) fn emit_rally_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let is_flag_rally = ctx.world.game_type() == GAME_TYPE_FLAG_RALLY;
    let mut all_flags: Vec<(usize, ObjectiveFlagView)> = Vec::new();
    let mut untouched: Vec<(usize, ObjectiveFlagView, i32)> = Vec::new();
    let mut our_touched_count: usize = 0;
    for idx in 0..ctx.world.objective_flag_count() {
        let Some(flag) = ctx.world.objective_flag(idx) else {
            continue;
        };
        all_flags.push((idx, flag));
        if flag.touched_by_team(ctx.bot_team) {
            our_touched_count += 1;
        } else {
            let d = distance2d(
                flag.position.0 - ctx.snapshot.army_center.0,
                flag.position.1 - ctx.snapshot.army_center.1,
            );
            untouched.push((idx, flag, d));
        }
    }
    untouched.sort_by_key(|&(idx, _, d)| (d, idx));

    let our_remaining = untouched.len();
    let final_push = our_remaining <= 2;

    for (rank, &(idx, flag, dist_from_army)) in untouched.iter().take(5).enumerate() {
        let threat_pos =
            nearest_enemy_position(ctx.snapshot, flag.position).unwrap_or(primary_threat);
        let (enemy_val_near, enemy_cnt_near) =
            enemy_strength_near(ctx.snapshot, flag.position, 8 * WORLD_UNITS_PER_CELL);
        let contested = enemy_cnt_near > 0 || enemy_val_near > 0;

        let (urgency, sat, max_assignees, forbid_kiting_exit) = if our_remaining == 1 {
            let u = (970 + (clock_pct * 20) / 100).min(990);
            let s = if contested {
                ((our_val * 90) / 100)
                    .max((enemy_val_near * 140) / 100)
                    .min(our_val)
                    .max(450)
            } else {
                ((our_val * 80) / 100).max(400)
            };
            (u, s, 6, true)
        } else if contested {
            let u = (935 - (rank as i32 * 30) + (clock_pct * 45) / 100).clamp(850, 975);
            let s = ((our_val * 70) / 100)
                .max((enemy_val_near * 130) / 100)
                .min((our_val * 90) / 100)
                .max(450);
            let lock = final_push || dist_from_army <= 10 * WORLD_UNITS_PER_CELL;
            (u, s, 6, lock)
        } else if final_push {
            let u = (925 - (rank as i32 * 35) + (clock_pct * 50) / 100).clamp(860, 975);
            let (s, max_a) = if rank == 0 {
                (((our_val * 60) / 100).max(400), 6)
            } else {
                (360, 3)
            };
            (u, s, max_a, true)
        } else {
            let u = (910 - (rank as i32 * 35) + (clock_pct * 50) / 100).clamp(790, 960);
            let lock = dist_from_army <= 8 * WORLD_UNITS_PER_CELL;
            (u, 360, 3, lock)
        };

        push_or_upgrade_task(
            tasks,
            SquadTask::new(
                TaskKey::for_flag(SquadTaskKind::FetchObject, idx),
                flag.position,
                threat_pos,
                2 * WORLD_UNITS_PER_CELL,
                urgency,
                sat,
            )
            .with_pickup(flag_pickup_object(&flag))
            .with_assignees(1, max_assignees)
            .with_ring(true, forbid_kiting_exit),
        );

        if rank == 0 && !contested && !final_push && !ctx.snapshot.enemy_points.is_empty() {
            let mid = (
                (flag.position.0 + threat_pos.0) / 2,
                (flag.position.1 + threat_pos.1) / 2,
            );
            let screen_pos = ctx.terrain.choose_vanguard_anchor(
                ctx.snapshot.army_center,
                mid,
                MAX_ADVANCE_STEP_WU,
                ctx.influence,
            );
            push_or_upgrade_task(
                tasks,
                SquadTask::new(
                    TaskKey::for_flag(SquadTaskKind::ScreenBetween, idx),
                    screen_pos,
                    threat_pos,
                    3 * WORLD_UNITS_PER_CELL,
                    680,
                    (our_val * 55) / 100,
                )
                .with_assignees(0, 4),
            );
        }
    }

    if is_flag_rally && !all_flags.is_empty() && !ctx.snapshot.enemy_by_team.is_empty() {
        emit_flag_rally_defense_tasks(
            ctx,
            &all_flags,
            our_touched_count,
            untouched.first().map_or(i32::MAX, |&(_, _, d)| d),
            our_val,
            tasks,
        );
    }
}

fn emit_flag_rally_defense_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    all_flags: &[(usize, ObjectiveFlagView)],
    our_touched_count: usize,
    nearest_untouched_dist: i32,
    our_val: i32,
    tasks: &mut Vec<SquadTask>,
) {
    let total_flags = all_flags.len();
    let mut enemy_remaining: Vec<(i16, usize)> =
        Vec::with_capacity(ctx.snapshot.enemy_by_team.len());
    let mut min_enemy_remaining = total_flags;
    for &enemy_team in ctx.snapshot.enemy_by_team.keys() {
        let rem = all_flags
            .iter()
            .filter(|(_, f)| !f.touched_by_team(enemy_team))
            .count();
        min_enemy_remaining = min_enemy_remaining.min(rem);
        enemy_remaining.push((enemy_team, rem));
    }

    let best_enemy_touched = total_flags.saturating_sub(min_enemy_remaining);
    let ahead_or_tied = our_touched_count >= best_enemy_touched;
    let denial_radius_wu = 4 * WORLD_UNITS_PER_CELL;

    for &(idx, flag) in all_flags {
        if flag.is_movable_ball || !flag.touched_by_team(ctx.bot_team) {
            continue;
        }

        let mut best_emergency: Option<(usize, i32, (i32, i32))> = None;
        let mut nearest_needy: Option<(i32, (i32, i32), usize)> = None;

        for u_idx in 0..ctx.world.unit_count() {
            let Some(u) = ctx.world.unit(u_idx) else {
                continue;
            };
            if !u.is_enemy_perceivable(ctx.world, ctx.bot_team) || flag.touched_by_team(u.team) {
                continue;
            }
            let Some(&(_, team_rem)) = enemy_remaining.iter().find(|&&(t, _)| t == u.team) else {
                continue;
            };
            let d = distance2d(
                u.position.0 - flag.position.0,
                u.position.1 - flag.position.1,
            );
            if nearest_needy.is_none_or(|(bd, _, _)| d < bd) {
                nearest_needy = Some((d, u.position, team_rem));
            }
            if team_rem <= 2 && best_emergency.is_none_or(|(br, bd, _)| (team_rem, d) < (br, bd)) {
                best_emergency = Some((team_rem, d, u.position));
            }
        }

        let our_dist = distance2d(
            flag.position.0 - ctx.snapshot.army_center.0,
            flag.position.1 - ctx.snapshot.army_center.1,
        );

        if let Some((team_rem, enemy_dist, threat_pos)) = best_emergency {
            let urgent_intercept = enemy_dist <= 22 * WORLD_UNITS_PER_CELL
                || (team_rem == 1
                    && (our_dist <= 26 * WORLD_UNITS_PER_CELL
                        || our_dist <= enemy_dist + 10 * WORLD_UNITS_PER_CELL));
            if urgent_intercept {
                let urgency = if team_rem == 1 {
                    if enemy_dist <= 16 * WORLD_UNITS_PER_CELL {
                        975
                    } else {
                        955
                    }
                } else if enemy_dist <= 14 * WORLD_UNITS_PER_CELL {
                    955
                } else {
                    940
                };
                let (enemy_val_near, _) =
                    enemy_strength_near(ctx.snapshot, flag.position, 10 * WORLD_UNITS_PER_CELL);
                let sat = ((our_val * 80) / 100)
                    .max((enemy_val_near * 130) / 100)
                    .min(our_val)
                    .max(400);
                push_or_upgrade_task(
                    tasks,
                    SquadTask::new(
                        TaskKey::for_flag(SquadTaskKind::HoldZone, idx),
                        flag.position,
                        threat_pos,
                        denial_radius_wu,
                        urgency,
                        sat,
                    )
                    .with_assignees(1, 6)
                    .with_ring(true, true),
                );
                continue;
            }
        }

        if let Some((enemy_dist, threat_pos, _)) = nearest_needy
            && enemy_dist <= 16 * WORLD_UNITS_PER_CELL
        {
            let close_enough = (ahead_or_tied && our_dist <= 20 * WORLD_UNITS_PER_CELL)
                || our_dist <= 12 * WORLD_UNITS_PER_CELL;
            let pulls_away_when_behind =
                !ahead_or_tied && nearest_untouched_dist + 8 * WORLD_UNITS_PER_CELL < our_dist;
            if close_enough && !pulls_away_when_behind {
                let base_u = if ahead_or_tied { 860 } else { 825 };
                let prox_bonus =
                    ((16 * WORLD_UNITS_PER_CELL - enemy_dist) * 40) / (16 * WORLD_UNITS_PER_CELL);
                let urgency = (base_u + prox_bonus).clamp(820, 900);
                let sat_pct = if enemy_dist <= 10 * WORLD_UNITS_PER_CELL {
                    65
                } else {
                    55
                };
                let sat = ((our_val * sat_pct) / 100).max(360);
                push_or_upgrade_task(
                    tasks,
                    SquadTask::new(
                        TaskKey::for_flag(SquadTaskKind::HoldZone, idx),
                        flag.position,
                        threat_pos,
                        denial_radius_wu,
                        urgency,
                        sat,
                    )
                    .with_assignees(1, 4)
                    .with_ring(true, enemy_dist <= 8 * WORLD_UNITS_PER_CELL),
                );
            }
        }
    }
}

pub(super) fn emit_ctf_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let max_weapon_range = ctx
        .snapshot
        .our_max_range_wu
        .max(ctx.snapshot.enemy_max_range_wu);
    let threat_radius_wu =
        (18 * WORLD_UNITS_PER_CELL).max(max_weapon_range.saturating_add(4 * WORLD_UNITS_PER_CELL));
    let contest_bound_wu = (24 * WORLD_UNITS_PER_CELL).max(threat_radius_wu);

    let mut enemy_flags: Vec<(usize, ObjectiveFlagView, i32, i64)> = Vec::new();
    for idx in 0..ctx.world.objective_flag_count() {
        let Some(flag) = ctx.world.objective_flag(idx) else {
            continue;
        };
        let orig_ours = is_team_ours_or_allied(ctx.world, ctx.bot_team, flag.original_team);
        let held_ours = is_team_ours_or_allied(ctx.world, ctx.bot_team, flag.holder_team);
        let is_home = orig_ours || (flag.original_team < 0 && held_ours);
        let threat_pos =
            nearest_enemy_position(ctx.snapshot, flag.position).unwrap_or(primary_threat);

        if is_home {
            let enemy_holds_home = flag.holder_team >= 0 && !held_ours;
            let nearest_enemy_home = ctx
                .snapshot
                .enemy_points
                .iter()
                .map(|&(ep, _)| distance2d(ep.0 - flag.position.0, ep.1 - flag.position.1))
                .min();
            let nearest_friendly_home = ctx
                .snapshot
                .friendly_points
                .iter()
                .map(|&(fp, _)| distance2d(fp.0 - flag.position.0, fp.1 - flag.position.1))
                .min()
                .unwrap_or(i32::MAX);
            let under_threat = enemy_holds_home
                || nearest_enemy_home.is_some_and(|d| d <= threat_radius_wu)
                || nearest_enemy_home
                    .is_some_and(|d| d <= contest_bound_wu && d < nearest_friendly_home);
            let defense_pos = lead_toward_threat(
                flag.position,
                threat_pos,
                2 * WORLD_UNITS_PER_CELL,
                ctx.terrain,
                ctx.influence,
            );
            let (urgency, sat_pct) = if enemy_holds_home {
                (970, 80)
            } else if under_threat {
                (910 + (clock_pct * 70) / 100, 75)
            } else {
                (740, 30)
            };
            push_or_upgrade_task(
                tasks,
                SquadTask::new(
                    TaskKey::for_flag(SquadTaskKind::HoldZone, idx),
                    defense_pos,
                    threat_pos,
                    LMOTH_CAPTURE_RADIUS,
                    urgency,
                    (our_val * sat_pct) / 100,
                )
                .with_assignees(1, 5)
                .with_ring(!enemy_holds_home, under_threat)
                .with_target_team(enemy_holds_home.then_some(flag.holder_team)),
            );
        } else if !held_ours {
            let (defender_val, _) =
                enemy_strength_near(ctx.snapshot, flag.position, 8 * WORLD_UNITS_PER_CELL);
            let dist = distance2d(
                flag.position.0 - ctx.snapshot.army_center.0,
                flag.position.1 - ctx.snapshot.army_center.1,
            );
            let cost = i64::from(dist) + i64::from(defender_val) * 3;
            enemy_flags.push((idx, flag, defender_val, cost));
        }
    }

    enemy_flags.sort_by_key(|&(idx, _, _, cost)| (cost, idx));
    for (rank, &(idx, flag, defender_val, _)) in enemy_flags.iter().enumerate() {
        let threat_pos =
            nearest_enemy_position(ctx.snapshot, flag.position).unwrap_or(primary_threat);
        let defender_discount = (defender_val / 15).min(130);
        let rank_step = (rank.min(4) as i32) * 150;
        push_or_upgrade_task(
            tasks,
            SquadTask::new(
                TaskKey::for_flag(SquadTaskKind::FetchObject, idx),
                flag.position,
                threat_pos,
                2 * WORLD_UNITS_PER_CELL,
                820 + (clock_pct * 160) / 100 - defender_discount - rank_step,
                (our_val * 65) / 100,
            )
            .with_pickup(flag_pickup_object(&flag))
            .with_assignees(1, 6)
            .with_ring(true, false)
            .with_target_team((flag.holder_team >= 0).then_some(flag.holder_team)),
        );
    }
}

pub(super) fn emit_balls_on_parade_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let our_goal_zone = ctx.world.goal_zone_for_team(ctx.bot_team);
    let mut balls: Vec<(usize, ObjectiveFlagView)> = Vec::new();
    for idx in 0..ctx.world.objective_flag_count() {
        if let Some(f) = ctx.world.objective_flag(idx)
            && f.is_movable_ball
        {
            balls.push((idx, f));
        }
    }
    if balls.is_empty() {
        for idx in 0..ctx.world.objective_flag_count() {
            if let Some(f) = ctx.world.objective_flag(idx) {
                balls.push((idx, f));
            }
        }
    }
    if balls.is_empty() {
        return;
    }

    let any_orig_team = balls.iter().any(|(_, b)| b.original_team >= 0);
    let mut first_our_pos = None;
    let mut any_displaced = false;

    for &(idx, ball) in &balls {
        let is_ours = if any_orig_team {
            is_team_ours_or_allied(ctx.world, ctx.bot_team, ball.original_team)
        } else {
            our_goal_zone.is_some_and(|z| point_in_goal_zone(ball.position, z))
                || is_team_ours_or_allied(ctx.world, ctx.bot_team, ball.holder_team)
        };
        if is_ours && first_our_pos.is_none() {
            first_our_pos = Some(ball.position);
        }
        let home_center = our_goal_zone.map_or_else(
            || first_our_pos.unwrap_or(ctx.snapshot.army_center),
            goal_zone_center,
        );
        let threat_pos =
            nearest_enemy_position(ctx.snapshot, ball.position).unwrap_or(primary_threat);
        let held_by_us = is_team_ours_or_allied(ctx.world, ctx.bot_team, ball.holder_team);
        let enemy_held = ball.holder_team >= 0 && !held_by_us;
        let enemy_carrier_on_ball = enemy_held
            && ctx.snapshot.enemy_points.iter().any(|&(ep, _)| {
                distance2d(ep.0 - ball.position.0, ep.1 - ball.position.1)
                    <= 2 * WORLD_UNITS_PER_CELL
            });
        let friendly_adjacent = ctx.snapshot.friendly_points.iter().any(|&(fp, _)| {
            distance2d(fp.0 - ball.position.0, fp.1 - ball.position.1) <= 2 * WORLD_UNITS_PER_CELL
        });

        if is_ours {
            let in_home = our_goal_zone.map_or_else(
                || {
                    distance2d(
                        ball.position.0 - home_center.0,
                        ball.position.1 - home_center.1,
                    ) <= 3 * WORLD_UNITS_PER_CELL
                        && !enemy_held
                },
                |z| point_in_goal_zone(ball.position, z),
            );
            if in_home {
                continue;
            }
            any_displaced = true;
            if held_by_us && friendly_adjacent {
                push_or_upgrade_task(
                    tasks,
                    SquadTask::new(
                        TaskKey::for_object(
                            SquadTaskKind::EscortTarget,
                            ball.object_identifier,
                            idx,
                        ),
                        home_center,
                        threat_pos,
                        3 * WORLD_UNITS_PER_CELL,
                        975,
                        360,
                    )
                    .with_assignees(1, 2),
                );
            } else {
                let pickup = (!enemy_carrier_on_ball)
                    .then(|| flag_pickup_object(&ball))
                    .flatten();
                push_or_upgrade_task(
                    tasks,
                    SquadTask::new(
                        TaskKey::for_object(
                            SquadTaskKind::FetchObject,
                            ball.object_identifier,
                            idx,
                        ),
                        ball.position,
                        threat_pos,
                        2 * WORLD_UNITS_PER_CELL,
                        960,
                        if pickup.is_some() {
                            360
                        } else {
                            (our_val * 60) / 100
                        },
                    )
                    .with_pickup(pickup)
                    .with_assignees(1, if pickup.is_some() { 1 } else { 5 })
                    .with_ring(!enemy_carrier_on_ball, false)
                    .with_target_team(enemy_carrier_on_ball.then_some(ball.holder_team)),
                );
            }
        } else {
            if our_goal_zone.is_some_and(|z| point_in_goal_zone(ball.position, z)) {
                continue;
            }
            if held_by_us && friendly_adjacent {
                push_or_upgrade_task(
                    tasks,
                    SquadTask::new(
                        TaskKey::for_object(
                            SquadTaskKind::EscortTarget,
                            ball.object_identifier,
                            idx,
                        ),
                        home_center,
                        threat_pos,
                        3 * WORLD_UNITS_PER_CELL,
                        925,
                        360,
                    )
                    .with_assignees(1, 2),
                );
            } else {
                let pickup = (!enemy_carrier_on_ball)
                    .then(|| flag_pickup_object(&ball))
                    .flatten();
                let (defender_val, _) =
                    enemy_strength_near(ctx.snapshot, ball.position, 8 * WORLD_UNITS_PER_CELL);
                let defender_discount = (defender_val / 18).min(110);
                push_or_upgrade_task(
                    tasks,
                    SquadTask::new(
                        TaskKey::for_object(
                            SquadTaskKind::FetchObject,
                            ball.object_identifier,
                            idx,
                        ),
                        ball.position,
                        threat_pos,
                        2 * WORLD_UNITS_PER_CELL,
                        800 + (clock_pct * 110) / 100 - defender_discount,
                        if pickup.is_some() {
                            360
                        } else {
                            (our_val * 60) / 100
                        },
                    )
                    .with_pickup(pickup)
                    .with_assignees(1, if pickup.is_some() { 1 } else { 5 })
                    .with_ring(!enemy_carrier_on_ball, false)
                    .with_target_team(enemy_carrier_on_ball.then_some(ball.holder_team)),
                );
            }
        }
    }

    let home_center = our_goal_zone.map_or_else(
        || first_our_pos.unwrap_or(ctx.snapshot.army_center),
        goal_zone_center,
    );
    let enemy_near_home = ctx.snapshot.enemy_points.iter().any(|&(ep, _)| {
        distance2d(ep.0 - home_center.0, ep.1 - home_center.1) <= 12 * WORLD_UNITS_PER_CELL
    });
    let home_threat = nearest_enemy_position(ctx.snapshot, home_center).unwrap_or(primary_threat);
    let under_threat = enemy_near_home || any_displaced;
    let defense_pos = lead_toward_threat(
        home_center,
        home_threat,
        3 * WORLD_UNITS_PER_CELL,
        ctx.terrain,
        ctx.influence,
    );
    push_or_upgrade_task(
        tasks,
        SquadTask::new(
            TaskKey::new(SquadTaskKind::HoldZone, 0),
            defense_pos,
            home_threat,
            4 * WORLD_UNITS_PER_CELL,
            if enemy_near_home { 880 } else { 730 },
            if enemy_near_home {
                (our_val * 55) / 100
            } else {
                (our_val * 35) / 100
            },
        )
        .with_assignees(1, 4)
        .with_ring(false, under_threat),
    );
}

pub(super) fn emit_territories_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let mut flags: Vec<(usize, ObjectiveFlagView, bool)> = Vec::new();
    let mut held_count = 0usize;
    for idx in 0..ctx.world.objective_flag_count() {
        let Some(flag) = ctx.world.objective_flag(idx) else {
            continue;
        };
        let we_hold = is_team_ours_or_allied(ctx.world, ctx.bot_team, flag.holder_team);
        if we_hold {
            held_count += 1;
        }
        flags.push((idx, flag, we_hold));
    }
    if flags.is_empty() {
        return;
    }

    let majority = flags.len() / 2 + 1;
    let have_majority = held_count >= majority;
    let deficit_bonus = if have_majority {
        0
    } else {
        ((majority - held_count) as i32 * 85).min(240)
    };

    flags.sort_by_key(|&(idx, flag, _)| {
        (
            distance2d(
                flag.position.0 - ctx.snapshot.army_center.0,
                flag.position.1 - ctx.snapshot.army_center.1,
            ),
            idx,
        )
    });

    for (rank, &(idx, flag, we_hold)) in flags.iter().enumerate() {
        let threat_pos =
            nearest_enemy_position(ctx.snapshot, flag.position).unwrap_or(primary_threat);
        let enemy_dist = ctx
            .snapshot
            .enemy_points
            .iter()
            .map(|&(ep, _)| distance2d(ep.0 - flag.position.0, ep.1 - flag.position.1))
            .min()
            .unwrap_or(i32::MAX);
        let threatened = enemy_dist <= 14 * WORLD_UNITS_PER_CELL;

        let (urgency, sat_pct) = if !we_hold {
            let base = if have_majority {
                520
            } else {
                770 + deficit_bonus
            };
            (
                base + (clock_pct * 150) / 100 - (rank.min(4) as i32 * 40),
                60,
            )
        } else if threatened {
            (
                800 + if have_majority { 80 } else { 0 } + (clock_pct * 120) / 100,
                60,
            )
        } else {
            (if have_majority { 720 } else { 360 }, 35)
        };

        push_or_upgrade_task(
            tasks,
            SquadTask::new(
                TaskKey::for_flag(SquadTaskKind::HoldZone, idx),
                flag.position,
                threat_pos,
                LMOTH_CAPTURE_RADIUS,
                urgency,
                (our_val * sat_pct) / 100,
            )
            .with_assignees(0, 5)
            .with_ring(true, we_hold && threatened)
            .with_target_team((flag.holder_team >= 0 && !we_hold).then_some(flag.holder_team)),
        );
    }
}

pub(super) fn emit_captures_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let our_goal_zone = ctx.world.goal_zone_for_team(ctx.bot_team);
    let goal_center = our_goal_zone.map_or_else(
        || {
            ctx.terrain.choose_high_ground_staging(
                ctx.snapshot.army_center,
                primary_threat,
                5 * WORLD_UNITS_PER_CELL,
                10 * WORLD_UNITS_PER_CELL,
                ctx.influence,
            )
        },
        goal_zone_center,
    );

    let mut balls: Vec<(usize, ObjectiveFlagView)> = Vec::new();
    for idx in 0..ctx.world.objective_flag_count() {
        if let Some(f) = ctx.world.objective_flag(idx)
            && f.is_movable_ball
        {
            balls.push((idx, f));
        }
    }
    if balls.is_empty() {
        for idx in 0..ctx.world.objective_flag_count() {
            if let Some(f) = ctx.world.objective_flag(idx) {
                balls.push((idx, f));
            }
        }
    }
    if balls.is_empty() {
        return;
    }

    let mut enemy_carrier_near_goal = false;
    for &(idx, ball) in &balls {
        if our_goal_zone.is_some_and(|z| point_in_goal_zone(ball.position, z)) {
            continue;
        }
        let held_by_us = is_team_ours_or_allied(ctx.world, ctx.bot_team, ball.holder_team);
        let enemy_held = ball.holder_team >= 0 && !held_by_us;
        let enemy_carrier_on_ball = enemy_held
            && ctx.snapshot.enemy_points.iter().any(|&(ep, _)| {
                distance2d(ep.0 - ball.position.0, ep.1 - ball.position.1)
                    <= 2 * WORLD_UNITS_PER_CELL
            });
        if enemy_carrier_on_ball
            && distance2d(
                ball.position.0 - goal_center.0,
                ball.position.1 - goal_center.1,
            ) <= 14 * WORLD_UNITS_PER_CELL
        {
            enemy_carrier_near_goal = true;
        }
        let friendly_adjacent = ctx.snapshot.friendly_points.iter().any(|&(fp, _)| {
            distance2d(fp.0 - ball.position.0, fp.1 - ball.position.1) <= 2 * WORLD_UNITS_PER_CELL
        });
        let threat_pos =
            nearest_enemy_position(ctx.snapshot, ball.position).unwrap_or(primary_threat);

        if held_by_us && friendly_adjacent {
            push_or_upgrade_task(
                tasks,
                SquadTask::new(
                    TaskKey::for_object(SquadTaskKind::EscortTarget, ball.object_identifier, idx),
                    goal_center,
                    threat_pos,
                    3 * WORLD_UNITS_PER_CELL,
                    940,
                    360,
                )
                .with_assignees(1, 2),
            );
        } else {
            let is_loose = ball.holder_team < 0;
            let pickup = (!enemy_carrier_on_ball)
                .then(|| flag_pickup_object(&ball))
                .flatten();
            push_or_upgrade_task(
                tasks,
                SquadTask::new(
                    TaskKey::for_object(SquadTaskKind::FetchObject, ball.object_identifier, idx),
                    ball.position,
                    threat_pos,
                    2 * WORLD_UNITS_PER_CELL,
                    (if is_loose { 860 } else { 780 }) + (clock_pct * 130) / 100,
                    if pickup.is_some() {
                        360
                    } else {
                        (our_val * 55) / 100
                    },
                )
                .with_pickup(pickup)
                .with_assignees(1, if pickup.is_some() { 1 } else { 5 })
                .with_ring(is_loose, false)
                .with_target_team(enemy_carrier_on_ball.then_some(ball.holder_team)),
            );
        }
    }

    let goal_threat = nearest_enemy_position(ctx.snapshot, goal_center).unwrap_or(primary_threat);
    let defend_pos = lead_toward_threat(
        goal_center,
        goal_threat,
        3 * WORLD_UNITS_PER_CELL,
        ctx.terrain,
        ctx.influence,
    );
    push_or_upgrade_task(
        tasks,
        SquadTask::new(
            TaskKey::new(SquadTaskKind::HoldZone, 0),
            defend_pos,
            goal_threat,
            4 * WORLD_UNITS_PER_CELL,
            if enemy_carrier_near_goal { 880 } else { 720 },
            (our_val * 45) / 100,
        )
        .with_assignees(0, 4)
        .with_ring(false, enemy_carrier_near_goal),
    );
}

pub(super) fn emit_stampede_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let mut scoring_flags: Vec<(usize, ObjectiveFlagView)> = Vec::new();
    let mut all_flags: Vec<(usize, ObjectiveFlagView)> = Vec::new();
    for idx in 0..ctx.world.objective_flag_count() {
        let Some(flag) = ctx.world.objective_flag(idx) else {
            continue;
        };
        all_flags.push((idx, flag));
        if flag.holder_team == -1
            || is_team_ours_or_allied(ctx.world, ctx.bot_team, flag.holder_team)
        {
            scoring_flags.push((idx, flag));
        }
    }
    let candidates = if scoring_flags.is_empty() {
        all_flags
    } else {
        scoring_flags
    };
    if candidates.is_empty() {
        return;
    }

    let (mut rx, mut ry, mut rcount) = (0i64, 0i64, 0i64);
    for &idx in &ctx.snapshot.friendly_vanguard {
        if let Some(u) = ctx.world.unit(idx)
            && u.is_vip
        {
            rx += i64::from(u.position.0);
            ry += i64::from(u.position.1);
            rcount += 1;
        }
    }
    let origin = if rcount > 0 {
        ((rx / rcount) as i32, (ry / rcount) as i32)
    } else {
        ctx.snapshot.army_center
    };

    let &(best_idx, best_flag) = candidates
        .iter()
        .min_by_key(|&&(idx, f)| {
            (
                distance2d(f.position.0 - origin.0, f.position.1 - origin.1),
                idx,
            )
        })
        .expect("non-empty stampede flags");

    let mut nearest_enemy_runner: Option<(i32, i16, (i32, i32))> = None;
    for slot in 0..ctx.world.unit_count() {
        let Some(u) = ctx.world.unit(slot) else {
            continue;
        };
        if u.is_vip && u.is_enemy_perceivable(ctx.world, ctx.bot_team) {
            let d = distance2d(
                u.position.0 - best_flag.position.0,
                u.position.1 - best_flag.position.1,
            );
            if nearest_enemy_runner.is_none_or(|(bd, _, _)| d < bd) {
                nearest_enemy_runner = Some((d, u.team, u.position));
            }
        }
    }

    let threat_pos = nearest_enemy_runner
        .map(|(_, _, pos)| pos)
        .or_else(|| nearest_enemy_position(ctx.snapshot, best_flag.position))
        .unwrap_or(primary_threat);

    push_or_upgrade_task(
        tasks,
        SquadTask::new(
            TaskKey::for_flag(SquadTaskKind::EscortTarget, best_idx),
            best_flag.position,
            threat_pos,
            STAMPEDE_CAPTURE_RADIUS,
            870 + (clock_pct * 130) / 100,
            if rcount > 0 {
                (rcount as i32 * 420).max(350)
            } else {
                (our_val * 70) / 100
            },
        )
        .with_assignees(1, 6)
        .with_ring(true, false),
    );

    if !ctx.snapshot.enemy_points.is_empty() {
        let screen_pos = lead_toward_threat(
            best_flag.position,
            threat_pos,
            2 * WORLD_UNITS_PER_CELL,
            ctx.terrain,
            ctx.influence,
        );
        push_or_upgrade_task(
            tasks,
            SquadTask::new(
                TaskKey::for_flag(SquadTaskKind::ScreenBetween, best_idx),
                screen_pos,
                threat_pos,
                3 * WORLD_UNITS_PER_CELL,
                780,
                (our_val * 50) / 100,
            )
            .with_assignees(0, 4)
            .with_target_team(nearest_enemy_runner.and_then(|(_, t, _)| (t >= 0).then_some(t))),
        );
    }
}

pub(super) fn emit_assassin_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);

    if let Some(&vip_slot) = ctx.snapshot.friendly_vips.first()
        && let Some(vip) = ctx.world.unit(vip_slot)
    {
        let vip_threat =
            nearest_enemy_position(ctx.snapshot, vip.position).unwrap_or(primary_threat);
        let threat_dist = distance2d(vip_threat.0 - vip.position.0, vip_threat.1 - vip.position.1);
        let raw_safe = clamp_to_map_bounds(
            ctx.world,
            offset_relative_to_axis(
                ctx.snapshot.army_center,
                vip_threat,
                6 * WORLD_UNITS_PER_CELL,
                0,
            ),
        );
        let safe_tile = ctx.terrain.tile_at_world(raw_safe.0, raw_safe.1);
        let vip_safe_pos = if safe_tile.is_walkable() && safe_tile.media != MediaDepth::Deep {
            raw_safe
        } else {
            ctx.terrain.choose_high_ground_staging(
                ctx.snapshot.army_center,
                vip_threat,
                6 * WORLD_UNITS_PER_CELL,
                12 * WORLD_UNITS_PER_CELL,
                ctx.influence,
            )
        };

        push_or_upgrade_task(
            tasks,
            SquadTask::new(
                TaskKey::new(SquadTaskKind::RetreatSafe, 0x0f00),
                vip_safe_pos,
                vip_threat,
                3 * WORLD_UNITS_PER_CELL,
                if threat_dist <= 16 * WORLD_UNITS_PER_CELL {
                    950
                } else {
                    820
                },
                300,
            )
            .with_assignees(0, 1),
        );

        if !ctx.snapshot.enemy_points.is_empty() {
            let screen_pos = compute_screen_position(vip_safe_pos, vip_threat, ctx.terrain);
            push_or_upgrade_task(
                tasks,
                SquadTask::new(
                    TaskKey::new(SquadTaskKind::ScreenBetween, 0x0f01),
                    screen_pos,
                    vip_threat,
                    3 * WORLD_UNITS_PER_CELL,
                    if threat_dist <= 12 * WORLD_UNITS_PER_CELL {
                        830
                    } else {
                        620
                    },
                    (our_val * 35) / 100,
                )
                .with_assignees(0, 3),
            );
        }
    }

    for (ord, &(vip_slot, vip_pos)) in ctx.snapshot.enemy_vips.iter().take(3).enumerate() {
        let vip_team = ctx.world.unit(vip_slot).map_or(-1, |u| u.team);
        push_or_upgrade_task(
            tasks,
            SquadTask::new(
                TaskKey::for_cluster(
                    SquadTaskKind::AttackCluster,
                    vip_team,
                    ord as u8,
                    CLUSTER_AXIS_VIP,
                ),
                vip_pos,
                vip_pos,
                2 * WORLD_UNITS_PER_CELL,
                900 - (ord as i32 * 40) + clock_pct,
                our_val.max(600),
            )
            .with_assignees(1, 8)
            .with_target_team((vip_team >= 0).then_some(vip_team)),
        );
    }
}

pub(super) fn emit_hunting_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let mut ranked_prey: Vec<(usize, &EnemyCluster, i64)> = ctx
        .snapshot
        .prey_clusters
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let dist = distance2d(
                c.center.0 - ctx.snapshot.army_center.0,
                c.center.1 - ctx.snapshot.army_center.1,
            );
            let score = i64::from(c.members.len() as i32) * 1_200 + i64::from(c.combat_value)
                - i64::from(dist) / 2;
            (i, c, score)
        })
        .collect();
    ranked_prey.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));

    for (rank, &(_, prey, _)) in ranked_prey.iter().take(3).enumerate() {
        let urgency = 860 - (rank as i32 * 65)
            + (prey.members.len().min(6) as i32 * 15)
            + (clock_pct * 80) / 100;
        push_or_upgrade_task(
            tasks,
            SquadTask::new(
                TaskKey::for_cluster(
                    SquadTaskKind::AttackCluster,
                    prey.team,
                    rank as u8,
                    CLUSTER_AXIS_DIRECT,
                ),
                prey.center,
                prey.center,
                3 * WORLD_UNITS_PER_CELL,
                urgency,
                (prey.combat_value * 2).max((our_val * 65) / 100).max(350),
            )
            .with_assignees(1, 6)
            .with_target_team((prey.team >= 0).then_some(prey.team)),
        );
    }
}
