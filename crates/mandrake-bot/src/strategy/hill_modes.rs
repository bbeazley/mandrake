use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_sim::engine_move::distance2d;

use super::body_count::{
    compute_screen_position, evaluate_body_count_posture, evaluate_body_count_posture_with_plan,
};
use super::formation_spacing::{
    enemy_strength_near, melee_under_ranged_threat, nearest_enemy_ranged_threat,
    safe_ranged_standoff_wu,
};
use super::snapshot::{friendly_unit_count, nearest_enemy_position};
use super::{
    KOTH_CAPTURE_RADIUS, LMOTH_CAPTURE_RADIUS, LMOTH_ENDGAME_TICKS,
    LMOTH_HILL_WATCH_EXIT_HYSTERESIS_WU, LMOTH_OPENING_STAGE_TICKS, MAX_ADVANCE_STEP_WU,
    ModePostureCtx, STAMPEDE_CAPTURE_RADIUS, StrategicPosture,
};
use crate::plan::{
    EMERGENCY_CONTACT_DIST_WU, GameDoctrine, GamePhase, KOTH_APPROACH_RADIUS_WU,
    KOTH_STALEMATE_TICKS, LMOTH_CONTROL_HOLD_TICKS, LMOTH_STAGE_HOLD_TICKS,
    LMOTH_STAGE_POKE_HOLD_TICKS,
};
use crate::policy::MacroAction;
use crate::world::BotWorldView;

pub(super) fn evaluate_koth_posture<W: BotWorldView + ?Sized>(
    ctx: &mut ModePostureCtx<'_, W>,
) -> StrategicPosture {
    let ModePostureCtx {
        world,
        tick,
        bot_team,
        params,
        snapshot,
        primary_threat,
        active_enemy_teams,
        policy_eval,
        game_plan,
        ..
    } = ctx;
    let (tick, bot_team, primary_threat, active_enemy_teams) =
        (*tick, *bot_team, *primary_threat, *active_enemy_teams);
    let (world, params, snapshot, policy_eval, game_plan) =
        (*world, *params, *snapshot, *policy_eval, *game_plan);

    let Some(hill_pos) = select_hill_flag(world, bot_team, snapshot.army_center) else {
        return evaluate_body_count_posture_with_plan(ctx);
    };
    let threat_pos = nearest_enemy_position(snapshot, hill_pos).unwrap_or(primary_threat);

    let we_hold_hill = (0..world.objective_flag_count())
        .filter_map(|i| world.objective_flag(i))
        .any(|f| f.position == hill_pos && f.holder_team == bot_team);
    let is_endgame = match world.game_state() {
        2 => world.game_timer() <= LMOTH_ENDGAME_TICKS,
        1 | 3 | 4 => true,
        _ => false,
    };

    if active_enemy_teams == 1 {
        let enemy_value: i32 = snapshot.enemy_by_team.values().copied().sum();
        let enemy_far_from_hill = distance2d(threat_pos.0 - hill_pos.0, threat_pos.1 - hill_pos.1)
            > KOTH_APPROACH_RADIUS_WU;
        let uncontested_ticks = game_plan
            .and_then(|gp| gp.koth_uncontested_since_tick)
            .map_or(0, |since| tick.saturating_sub(since));
        let behind_or_tied =
            game_plan.is_some_and(|gp| gp.koth_our_hold_ticks <= gp.koth_enemy_hold_ticks);
        let has_value_lead = snapshot.our_value >= enemy_value;
        if we_hold_hill
            && enemy_far_from_hill
            && uncontested_ticks > KOTH_STALEMATE_TICKS
            && (behind_or_tied || has_value_lead)
        {
            return StrategicPosture::Advance {
                target_pos: threat_pos,
            };
        }
    }

    if we_hold_hill
        && !is_endgame
        && let Some(counter) =
            hill_holder_counter_engage_posture(hill_pos, KOTH_CAPTURE_RADIUS, threat_pos, ctx)
    {
        return counter;
    }

    if active_enemy_teams >= 2 {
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
        if !we_hold_hill && rival_teams_on_hill.len() >= 2 {
            if active_enemy_teams >= 3
                && crate::plan::healthy_enemy_team_count(snapshot) >= 3
                && game_plan.is_none_or(|gp| gp.doctrine != GameDoctrine::TempoPush)
            {
                return resolve_stage_outside_hill_posture(hill_pos, KOTH_CAPTURE_RADIUS, ctx);
            }
            if let Some(gp) = game_plan
                && gp.doctrine == GameDoctrine::PatientThirdParty
                && matches!(
                    gp.phase,
                    GamePhase::ClaimPosition { .. } | GamePhase::SkirmishAndTrade
                )
            {
                return resolve_stage_outside_hill_posture(hill_pos, KOTH_CAPTURE_RADIUS, ctx);
            }
            let outnumbered = i64::from(snapshot.our_value) * 100
                < i64::from(strongest_enemy) * i64::from(params.ffa_hold_value_ratio_pct);
            if outnumbered && let Some(eval) = policy_eval {
                let w = params.policy_weight_pct.clamp(0, 100);
                let contest_s =
                    ((eval.macro_logits[MacroAction::ContestObjective.index()] * w) / 100) + 250;
                let stage_s =
                    ((eval.macro_logits[MacroAction::StageNearObjective.index()] * w) / 100) + 200;
                if stage_s > contest_s {
                    return resolve_stage_outside_hill_posture(hill_pos, KOTH_CAPTURE_RADIUS, ctx);
                }
            }
        }
    }

    StrategicPosture::ControlHill {
        hill_pos,
        capture_radius: KOTH_CAPTURE_RADIUS,
        threat_pos,
    }
}

fn hill_holder_counter_engage_posture<W: BotWorldView + ?Sized>(
    hill_pos: (i32, i32),
    capture_radius: i32,
    threat_pos: (i32, i32),
    ctx: &ModePostureCtx<'_, W>,
) -> Option<StrategicPosture> {
    let (tick, params, snapshot, terrain, influence, game_plan) = (
        ctx.tick,
        ctx.params,
        ctx.snapshot,
        ctx.terrain,
        ctx.influence,
        ctx.game_plan,
    );
    if snapshot.enemy_points.is_empty() {
        return None;
    }

    let close_hill_rad = capture_radius + 3 * WORLD_UNITS_PER_CELL;
    if distance2d(threat_pos.0 - hill_pos.0, threat_pos.1 - hill_pos.1) <= close_hill_rad {
        return None;
    }
    let d_threat_army = distance2d(
        threat_pos.0 - snapshot.army_center.0,
        threat_pos.1 - snapshot.army_center.1,
    );
    if d_threat_army <= 5 * WORLD_UNITS_PER_CELL {
        return None;
    }

    let ring_offset = (capture_radius / 3).min(WORLD_UNITS_PER_CELL + 256);
    let taking_unreturned_fire =
        game_plan.is_some_and(|gp| gp.took_recent_unreturned_loss(tick, snapshot.our_value));
    let ranged_threat = nearest_enemy_ranged_threat(snapshot, snapshot.army_center)
        .or_else(|| nearest_enemy_ranged_threat(snapshot, hill_pos));

    let engage_pos = if let Some((rpos, rdist_army, _)) = ranged_threat {
        let d_rpos_hill = distance2d(rpos.0 - hill_pos.0, rpos.1 - hill_pos.1);
        if d_rpos_hill <= close_hill_rad {
            return None;
        }
        let rim_dist = d_rpos_hill.saturating_sub(ring_offset).min(rdist_army);
        let outside_our_reach = snapshot.our_ranged_value == 0
            || rim_dist
                > snapshot
                    .our_max_range_wu
                    .saturating_sub(WORLD_UNITS_PER_CELL);
        if !outside_our_reach && !taking_unreturned_fire {
            return None;
        }
        rpos
    } else if taking_unreturned_fire
        && d_threat_army
            > snapshot
                .our_max_range_wu
                .saturating_sub(WORLD_UNITS_PER_CELL)
    {
        threat_pos
    } else {
        return None;
    };

    if params.enable_poke_and_screen
        && snapshot.our_ranged_value > 0
        && snapshot.our_ranged_value >= snapshot.enemy_ranged_value
        && snapshot.our_max_range_wu >= snapshot.enemy_max_range_wu
    {
        let desired_standoff = (snapshot.our_max_range_wu - WORLD_UNITS_PER_CELL)
            .clamp(6 * WORLD_UNITS_PER_CELL, 22 * WORLD_UNITS_PER_CELL);
        let perch_pos = terrain.choose_high_ground_staging(
            snapshot.army_center,
            engage_pos,
            (desired_standoff - 2 * WORLD_UNITS_PER_CELL).max(5 * WORLD_UNITS_PER_CELL),
            desired_standoff + params.poke_standoff_margin_wu,
            influence,
        );
        let screen_pos = compute_screen_position(perch_pos, engage_pos, terrain);
        Some(StrategicPosture::PokeAndScreen {
            perch_pos,
            screen_pos,
            threat_pos: engage_pos,
        })
    } else {
        Some(StrategicPosture::Advance {
            target_pos: engage_pos,
        })
    }
}

fn resolve_stage_outside_hill_posture<W: BotWorldView + ?Sized>(
    hill_pos: (i32, i32),
    capture_radius: i32,
    ctx: &ModePostureCtx<'_, W>,
) -> StrategicPosture {
    let (world, tick, params, snapshot, terrain, influence, game_plan) = (
        ctx.world,
        ctx.tick,
        ctx.params,
        ctx.snapshot,
        ctx.terrain,
        ctx.influence,
        ctx.game_plan,
    );
    let max_weapon_range = snapshot.our_max_range_wu.max(snapshot.enemy_max_range_wu);
    let extra_range = max_weapon_range
        .saturating_sub(10 * WORLD_UNITS_PER_CELL)
        .max(0);
    let base_min = capture_radius + 2 * WORLD_UNITS_PER_CELL;
    let base_max = capture_radius + 7 * WORLD_UNITS_PER_CELL;
    let (map_w, map_h) = world.map_cells();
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
    let stage_pos = terrain.choose_high_ground_staging(
        snapshot.army_center,
        hill_pos,
        min_standoff,
        max_standoff,
        influence,
    );

    let Some(nearest_enemy_pos) = nearest_enemy_position(snapshot, snapshot.army_center) else {
        return StrategicPosture::StageOutsideHill {
            hill_pos,
            stage_pos,
            capture_radius,
        };
    };

    let d_enemy_army = distance2d(
        nearest_enemy_pos.0 - snapshot.army_center.0,
        nearest_enemy_pos.1 - snapshot.army_center.1,
    );
    let d_army_stage = distance2d(
        stage_pos.0 - snapshot.army_center.0,
        stage_pos.1 - snapshot.army_center.1,
    );
    let nearest_to_stage = nearest_enemy_position(snapshot, stage_pos).unwrap_or(nearest_enemy_pos);
    let d_enemy_stage = distance2d(
        nearest_to_stage.0 - stage_pos.0,
        nearest_to_stage.1 - stage_pos.1,
    );

    let stage_poke_entered = game_plan.and_then(|gp| gp.lmoth_stage_poke_entered_tick);
    let in_stage_poke = stage_poke_entered.is_some();
    let poke_hold_max_dist = (16 * WORLD_UNITS_PER_CELL).max(
        snapshot
            .our_max_range_wu
            .saturating_add(2 * WORLD_UNITS_PER_CELL),
    );
    let stage_poke_held = stage_poke_entered
        .is_some_and(|entered| tick.saturating_sub(entered) < LMOTH_STAGE_POKE_HOLD_TICKS)
        && d_enemy_army <= poke_hold_max_dist;

    let close_army_radius = if in_stage_poke {
        13 * WORLD_UNITS_PER_CELL
    } else {
        10 * WORLD_UNITS_PER_CELL
    };
    let close_stage_radius = if in_stage_poke {
        13 * WORLD_UNITS_PER_CELL
    } else {
        10 * WORLD_UNITS_PER_CELL
    };
    let close_stage_army_radius = if in_stage_poke {
        15 * WORLD_UNITS_PER_CELL
    } else {
        12 * WORLD_UNITS_PER_CELL
    };

    let enemy_closing_on_army = d_enemy_army <= close_army_radius || stage_poke_held;
    let enemy_closing_on_occupied_stage = d_army_stage <= 6 * WORLD_UNITS_PER_CELL
        && d_enemy_stage <= close_stage_radius
        && d_enemy_army <= close_stage_army_radius;
    let ranged_threat = melee_under_ranged_threat(snapshot, snapshot.army_center).or_else(|| {
        (d_army_stage <= 6 * WORLD_UNITS_PER_CELL)
            .then(|| melee_under_ranged_threat(snapshot, stage_pos))
            .flatten()
    });

    if !enemy_closing_on_army && !enemy_closing_on_occupied_stage && ranged_threat.is_none() {
        return StrategicPosture::StageOutsideHill {
            hill_pos,
            stage_pos,
            capture_radius,
        };
    }

    let threat_pos = if enemy_closing_on_army {
        nearest_enemy_pos
    } else if enemy_closing_on_occupied_stage {
        nearest_to_stage
    } else {
        ranged_threat.map_or(nearest_enemy_pos, |(pos, _, _)| pos)
    };
    let d_threat_army = distance2d(
        threat_pos.0 - snapshot.army_center.0,
        threat_pos.1 - snapshot.army_center.1,
    );
    let (local_enemy_val, _) = enemy_strength_near(snapshot, threat_pos, 10 * WORLD_UNITS_PER_CELL);
    let friendly_units = friendly_unit_count(snapshot);

    let fight_back = || {
        if params.enable_poke_and_screen
            && snapshot.our_ranged_value > 0
            && d_threat_army >= 5 * WORLD_UNITS_PER_CELL
        {
            let desired_standoff = (snapshot.our_max_range_wu - WORLD_UNITS_PER_CELL)
                .clamp(6 * WORLD_UNITS_PER_CELL, 22 * WORLD_UNITS_PER_CELL);
            let perch_pos = terrain.choose_high_ground_staging(
                snapshot.army_center,
                threat_pos,
                (desired_standoff - 2 * WORLD_UNITS_PER_CELL).max(5 * WORLD_UNITS_PER_CELL),
                desired_standoff + params.poke_standoff_margin_wu,
                influence,
            );
            let screen_pos = compute_screen_position(perch_pos, threat_pos, terrain);
            StrategicPosture::PokeAndScreen {
                perch_pos,
                screen_pos,
                threat_pos,
            }
        } else {
            StrategicPosture::Advance {
                target_pos: threat_pos,
            }
        }
    };

    if stage_poke_held {
        return fight_back();
    }

    let has_local_advantage = snapshot.our_value >= local_enemy_val;

    if let Some((_, _, ranged_range)) = ranged_threat {
        if has_local_advantage || d_threat_army <= 9 * WORLD_UNITS_PER_CELL {
            return fight_back();
        }
        let min_safe_dist =
            safe_ranged_standoff_wu(ranged_range).max(d_threat_army + 3 * WORLD_UNITS_PER_CELL);
        let safe_max_standoff = max_standoff.max(capture_radius + 12 * WORLD_UNITS_PER_CELL);
        if let Some(safe_stage_pos) = terrain.choose_safe_high_ground_staging(
            snapshot.army_center,
            hill_pos,
            min_standoff,
            safe_max_standoff,
            threat_pos,
            min_safe_dist,
            influence,
        ) && melee_under_ranged_threat(snapshot, safe_stage_pos).is_none()
        {
            return StrategicPosture::StageOutsideHill {
                hill_pos,
                stage_pos: safe_stage_pos,
                capture_radius,
            };
        }
        return fight_back();
    }

    let cornered_or_remnant = d_threat_army <= 7 * WORLD_UNITS_PER_CELL || friendly_units <= 6;

    if has_local_advantage || cornered_or_remnant {
        return fight_back();
    }

    let min_safe_dist = (d_threat_army + 3 * WORLD_UNITS_PER_CELL).max(11 * WORLD_UNITS_PER_CELL);
    if let Some(safe_stage_pos) = terrain.choose_safe_high_ground_staging(
        snapshot.army_center,
        hill_pos,
        min_standoff,
        max_standoff,
        threat_pos,
        min_safe_dist,
        influence,
    ) {
        return StrategicPosture::StageOutsideHill {
            hill_pos,
            stage_pos: safe_stage_pos,
            capture_radius,
        };
    }

    fight_back()
}

pub(super) fn evaluate_lmoth_posture<W: BotWorldView + ?Sized>(
    ctx: &mut ModePostureCtx<'_, W>,
) -> StrategicPosture {
    let ModePostureCtx {
        world,
        tick,
        bot_team,
        params,
        snapshot,
        primary_threat,
        active_enemy_teams,
        policy_eval,
        game_plan,
        ..
    } = ctx;
    let (tick, bot_team, primary_threat, active_enemy_teams) =
        (*tick, *bot_team, *primary_threat, *active_enemy_teams);
    let (world, params, snapshot, policy_eval, game_plan) =
        (*world, *params, *snapshot, *policy_eval, *game_plan);

    let Some(hill_pos) = select_hill_flag(world, bot_team, snapshot.army_center) else {
        return evaluate_body_count_posture_with_plan(ctx);
    };

    let is_endgame = match world.game_state() {
        2 => world.game_timer() <= LMOTH_ENDGAME_TICKS,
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

    let we_hold_hill = (0..world.objective_flag_count())
        .filter_map(|i| world.objective_flag(i))
        .any(|f| f.position == hill_pos && f.holder_team == bot_team);
    if we_hold_hill {
        let strongest_enemy = snapshot.enemy_by_team.values().copied().max().unwrap_or(0);
        let vulnerable_melee_under_fire = !is_endgame
            && melee_under_ranged_threat(snapshot, snapshot.army_center).is_some()
            && (snapshot.our_value < strongest_enemy || friendly_unit_count(snapshot) <= 6);
        if vulnerable_melee_under_fire {
            return resolve_stage_outside_hill_posture(hill_pos, LMOTH_CAPTURE_RADIUS, ctx);
        }
        if let Some(counter) =
            hill_holder_counter_engage_posture(hill_pos, LMOTH_CAPTURE_RADIUS, threat_pos, ctx)
        {
            return counter;
        }
        return StrategicPosture::ControlHill {
            hill_pos,
            capture_radius: LMOTH_CAPTURE_RADIUS,
            threat_pos,
        };
    }

    let nearest_enemy_dist = distance2d(
        primary_threat.0 - snapshot.army_center.0,
        primary_threat.1 - snapshot.army_center.1,
    );
    let emergency_contact = nearest_enemy_dist <= EMERGENCY_CONTACT_DIST_WU;
    let stage_entered_tick = game_plan.and_then(|gp| gp.lmoth_stage_entered_tick);
    let control_entered_tick = game_plan.and_then(|gp| gp.lmoth_control_entered_tick);
    let currently_staging = stage_entered_tick.is_some();

    let hill_watch_radius = LMOTH_CAPTURE_RADIUS + 5 * WORLD_UNITS_PER_CELL;
    let exit_watch_radius = hill_watch_radius + LMOTH_HILL_WATCH_EXIT_HYSTERESIS_WU;
    let mut rival_teams_on_hill = Vec::new();
    let mut rival_teams_near_hill = Vec::new();
    let mut enemy_value_on_hill = 0i32;
    for cluster in &snapshot.enemy_clusters {
        let d = distance2d(cluster.center.0 - hill_pos.0, cluster.center.1 - hill_pos.1);
        if d <= hill_watch_radius {
            enemy_value_on_hill = enemy_value_on_hill.saturating_add(cluster.combat_value);
            if !rival_teams_on_hill.contains(&cluster.team) {
                rival_teams_on_hill.push(cluster.team);
            }
        }
        if currently_staging
            && d <= exit_watch_radius
            && !rival_teams_near_hill.contains(&cluster.team)
        {
            rival_teams_near_hill.push(cluster.team);
        }
    }

    let make_stage_outside_hill =
        || resolve_stage_outside_hill_posture(hill_pos, LMOTH_CAPTURE_RADIUS, ctx);

    if let Some(entered) = stage_entered_tick
        && (emergency_contact || tick.saturating_sub(entered) < LMOTH_STAGE_HOLD_TICKS)
    {
        return make_stage_outside_hill();
    }

    let rivals_brawling_on_hill = if currently_staging {
        rival_teams_near_hill.len() >= 2
    } else {
        rival_teams_on_hill.len() >= 2
    };
    if active_enemy_teams >= 2 && rivals_brawling_on_hill {
        return make_stage_outside_hill();
    }

    if let Some(entered) = control_entered_tick
        && !emergency_contact
        && tick.saturating_sub(entered) < LMOTH_CONTROL_HOLD_TICKS
    {
        return StrategicPosture::ControlHill {
            hill_pos,
            capture_radius: LMOTH_CAPTURE_RADIUS,
            threat_pos,
        };
    }

    let multi_ffa_early_stage = !rival_teams_on_hill.is_empty()
        && active_enemy_teams >= 3
        && crate::plan::healthy_enemy_team_count(snapshot) >= 3
        && world.game_state() == 2
        && world.game_timer() > LMOTH_ENDGAME_TICKS * 2
        && game_plan.is_none_or(|gp| {
            gp.doctrine != GameDoctrine::TempoPush
                && !matches!(gp.phase, GamePhase::DecisiveCommit { .. })
        });
    if multi_ffa_early_stage {
        return make_stage_outside_hill();
    }

    let weak_holder = rival_teams_on_hill.len() == 1
        && i64::from(enemy_value_on_hill) * 100
            <= i64::from(snapshot.our_value) * i64::from(params.lmoth_early_push_ratio_pct);

    if weak_holder || (active_enemy_teams <= 1 && rival_teams_on_hill.is_empty()) {
        return StrategicPosture::ControlHill {
            hill_pos,
            capture_radius: LMOTH_CAPTURE_RADIUS,
            threat_pos,
        };
    }

    if rival_teams_on_hill.is_empty() {
        let opening_stage_active = active_enemy_teams >= 2
            && world.game_state() == 2
            && world.game_timer() > LMOTH_ENDGAME_TICKS * 2
            && game_plan.is_some_and(|gp| {
                let start = gp.active_play_start_tick.unwrap_or(tick);
                tick.saturating_sub(start) < LMOTH_OPENING_STAGE_TICKS
            });
        if opening_stage_active {
            return make_stage_outside_hill();
        }
        let strongest_enemy = snapshot.enemy_by_team.values().copied().max().unwrap_or(0);
        let strong_or_equal = snapshot.our_value >= strongest_enemy;
        let outnumbered = i64::from(snapshot.our_value) * 100
            < i64::from(strongest_enemy) * i64::from(params.ffa_hold_value_ratio_pct);
        let decisive_commit =
            game_plan.is_some_and(|gp| matches!(gp.phase, GamePhase::DecisiveCommit { .. }));
        let patient_doctrine =
            game_plan.is_none_or(|gp| gp.doctrine == GameDoctrine::PatientThirdParty);
        let policy_prefers_stage = policy_eval.is_some_and(|eval| {
            let w = params.policy_weight_pct.clamp(0, 100);
            let stage_s = (eval.macro_logits[MacroAction::StageNearObjective.index()] * w) / 100;
            let contest_s = (eval.macro_logits[MacroAction::ContestObjective.index()] * w) / 100;
            stage_s > contest_s + 150
        });
        if !decisive_commit
            && !strong_or_equal
            && patient_doctrine
            && (outnumbered || policy_prefers_stage)
        {
            return make_stage_outside_hill();
        }
        return StrategicPosture::ControlHill {
            hill_pos,
            capture_radius: LMOTH_CAPTURE_RADIUS,
            threat_pos,
        };
    }

    if active_enemy_teams >= 2 {
        if let Some(gp) = game_plan {
            match gp.phase {
                GamePhase::ClaimPosition { .. }
                | GamePhase::SkirmishAndTrade
                | GamePhase::OpeningFormUp => return make_stage_outside_hill(),
                GamePhase::DecisiveCommit { .. } => {
                    return StrategicPosture::ControlHill {
                        hill_pos,
                        capture_radius: LMOTH_CAPTURE_RADIUS,
                        threat_pos,
                    };
                }
                GamePhase::ProtectLead => {}
            }
        }
        if let Some(eval) = policy_eval {
            let w = params.policy_weight_pct.clamp(0, 100);
            let contest_s = (eval.macro_logits[MacroAction::ContestObjective.index()] * w) / 100;
            let stage_s = (eval.macro_logits[MacroAction::StageNearObjective.index()] * w) / 100;
            if contest_s > stage_s {
                return StrategicPosture::ControlHill {
                    hill_pos,
                    capture_radius: LMOTH_CAPTURE_RADIUS,
                    threat_pos,
                };
            }
        }
        return make_stage_outside_hill();
    }

    if let Some(eval) = policy_eval {
        let w = params.policy_weight_pct.clamp(0, 100);
        let contest_s = (eval.macro_logits[MacroAction::ContestObjective.index()] * w) / 100;
        let engage_logit = eval.macro_logits[MacroAction::DirectAdvance.index()]
            .max(eval.macro_logits[MacroAction::FlankMove.index()]);
        let engage_s = (engage_logit * w) / 100;
        if contest_s > engage_s {
            return StrategicPosture::ControlHill {
                hill_pos,
                capture_radius: LMOTH_CAPTURE_RADIUS,
                threat_pos,
            };
        }
    }

    evaluate_body_count_posture(ctx)
}

pub(super) fn evaluate_territories_posture<W: BotWorldView + ?Sized>(
    ctx: &mut ModePostureCtx<'_, W>,
) -> StrategicPosture {
    let (world, bot_team, snapshot, primary_threat) =
        (ctx.world, ctx.bot_team, ctx.snapshot, ctx.primary_threat);

    let mut held_flags = Vec::new();
    let mut unheld_flags = Vec::new();
    for idx in 0..world.objective_flag_count() {
        let Some(flag) = world.objective_flag(idx) else {
            continue;
        };
        if flag.holder_team == bot_team {
            held_flags.push(flag.position);
        } else {
            unheld_flags.push(flag.position);
        }
    }
    let total_flags = held_flags.len() + unheld_flags.len();
    if total_flags == 0 {
        return evaluate_body_count_posture(ctx);
    }

    let majority = total_flags / 2 + 1;
    let defending_majority = held_flags.len() >= majority || unheld_flags.is_empty();
    let (primary_flag, secondary_flag) = if defending_majority {
        held_flags.sort_by_key(|&pos| {
            nearest_enemy_position(snapshot, pos).map_or_else(
                || {
                    distance2d(
                        pos.0 - snapshot.army_center.0,
                        pos.1 - snapshot.army_center.1,
                    )
                },
                |ep| distance2d(pos.0 - ep.0, pos.1 - ep.1),
            )
        });
        let primary = held_flags[0];
        let secondary =
            (held_flags.len() >= 2 && snapshot.friendly_vanguard.len() >= 4).then(|| held_flags[1]);
        (primary, secondary)
    } else {
        unheld_flags.sort_by_key(|&pos| {
            distance2d(
                pos.0 - snapshot.army_center.0,
                pos.1 - snapshot.army_center.1,
            )
        });
        let primary = unheld_flags[0];
        let secondary = (unheld_flags.len() >= 2 && snapshot.friendly_vanguard.len() >= 4)
            .then(|| unheld_flags[1]);
        (primary, secondary)
    };
    let threat_pos = nearest_enemy_position(snapshot, primary_flag).unwrap_or(primary_threat);

    StrategicPosture::ControlTerritories {
        primary_flag,
        secondary_flag,
        capture_radius: LMOTH_CAPTURE_RADIUS,
        defending_majority,
        threat_pos,
    }
}

pub(super) fn evaluate_rally_posture<W: BotWorldView + ?Sized>(
    ctx: &mut ModePostureCtx<'_, W>,
) -> StrategicPosture {
    let (world, bot_team, snapshot, terrain, influence, primary_threat) = (
        ctx.world,
        ctx.bot_team,
        ctx.snapshot,
        ctx.terrain,
        ctx.influence,
        ctx.primary_threat,
    );

    let mut untouched = Vec::new();
    for idx in 0..world.objective_flag_count() {
        let Some(flag) = world.objective_flag(idx) else {
            continue;
        };
        if !flag.touched_by_team(bot_team) {
            untouched.push(flag.position);
        }
    }
    if untouched.is_empty() {
        return evaluate_body_count_posture(ctx);
    }

    untouched.sort_by_key(|&pos| {
        distance2d(
            pos.0 - snapshot.army_center.0,
            pos.1 - snapshot.army_center.1,
        )
    });
    let primary_flag = untouched[0];
    let secondary_flag = untouched.get(1).copied();
    let threat_pos = nearest_enemy_position(snapshot, primary_flag).unwrap_or(primary_threat);
    let screen_pos = if snapshot.enemy_points.is_empty() {
        primary_flag
    } else {
        let mid = (
            (primary_flag.0 + threat_pos.0) / 2,
            (primary_flag.1 + threat_pos.1) / 2,
        );
        terrain.choose_vanguard_anchor(snapshot.army_center, mid, MAX_ADVANCE_STEP_WU, influence)
    };

    StrategicPosture::RallyFlags {
        primary_flag,
        secondary_flag,
        screen_pos,
        threat_pos,
    }
}

pub(super) fn evaluate_stampede_posture<W: BotWorldView + ?Sized>(
    ctx: &mut ModePostureCtx<'_, W>,
) -> StrategicPosture {
    let (world, bot_team, snapshot, terrain, influence, primary_threat) = (
        ctx.world,
        ctx.bot_team,
        ctx.snapshot,
        ctx.terrain,
        ctx.influence,
        ctx.primary_threat,
    );

    let mut scoring_flags = Vec::new();
    let mut all_flags = Vec::new();
    for idx in 0..world.objective_flag_count() {
        let Some(flag) = world.objective_flag(idx) else {
            continue;
        };
        all_flags.push(flag.position);
        if flag.holder_team == -1 || flag.holder_team == bot_team {
            scoring_flags.push(flag.position);
        }
    }
    let candidates = if scoring_flags.is_empty() {
        all_flags
    } else {
        scoring_flags
    };
    if candidates.is_empty() {
        return evaluate_body_count_posture(ctx);
    }

    let mut runner_sum_x = 0i64;
    let mut runner_sum_y = 0i64;
    let mut runner_count = 0i64;
    for &idx in &snapshot.friendly_vanguard {
        if let Some(u) = world.unit(idx)
            && u.is_vip
        {
            runner_sum_x += i64::from(u.position.0);
            runner_sum_y += i64::from(u.position.1);
            runner_count += 1;
        }
    }
    let origin = if runner_count > 0 {
        (
            (runner_sum_x / runner_count) as i32,
            (runner_sum_y / runner_count) as i32,
        )
    } else {
        snapshot.army_center
    };

    let goal_flag = candidates
        .into_iter()
        .min_by_key(|&pos| distance2d(pos.0 - origin.0, pos.1 - origin.1))
        .unwrap_or(origin);

    let mut nearest_enemy_runner: Option<(i32, (i32, i32))> = None;
    for idx in 0..world.unit_count() {
        let Some(u) = world.unit(idx) else {
            continue;
        };
        if u.is_vip && u.is_enemy_perceivable(world, bot_team) {
            let d = distance2d(u.position.0 - goal_flag.0, u.position.1 - goal_flag.1);
            if nearest_enemy_runner.is_none_or(|(bd, _)| d < bd) {
                nearest_enemy_runner = Some((d, u.position));
            }
        }
    }
    let threat_pos = nearest_enemy_runner
        .map(|(_, pos)| pos)
        .or_else(|| nearest_enemy_position(snapshot, goal_flag))
        .unwrap_or(primary_threat);

    let escort_pos = if snapshot.enemy_points.is_empty() {
        goal_flag
    } else {
        let dx = threat_pos.0 - goal_flag.0;
        let dy = threat_pos.1 - goal_flag.1;
        let d = distance2d(dx, dy).max(1);
        let lead = (2 * WORLD_UNITS_PER_CELL).min(d / 2);
        let raw = (
            goal_flag.0 + ((i64::from(dx) * i64::from(lead)) / i64::from(d)) as i32,
            goal_flag.1 + ((i64::from(dy) * i64::from(lead)) / i64::from(d)) as i32,
        );
        terrain.choose_vanguard_anchor(snapshot.army_center, raw, MAX_ADVANCE_STEP_WU, influence)
    };

    StrategicPosture::EscortStampede {
        goal_flag,
        escort_pos,
        capture_radius: STAMPEDE_CAPTURE_RADIUS,
        threat_pos,
    }
}

pub(super) fn evaluate_hunting_posture<W: BotWorldView + ?Sized>(
    ctx: &mut ModePostureCtx<'_, W>,
) -> StrategicPosture {
    let snapshot = ctx.snapshot;

    if snapshot.prey_clusters.is_empty() {
        return evaluate_body_count_posture(ctx);
    }

    let best_prey = snapshot
        .prey_clusters
        .iter()
        .max_by_key(|c| {
            let dist = distance2d(
                c.center.0 - snapshot.army_center.0,
                c.center.1 - snapshot.army_center.1,
            );
            i64::from(c.members.len() as i32) * 1_200 + i64::from(c.combat_value)
                - i64::from(dist) / 2
        })
        .expect("non-empty prey_clusters");
    let prey_pos = best_prey.center;

    let close_hunter = snapshot
        .enemy_clusters
        .iter()
        .filter(|c| c.team >= 0)
        .filter_map(|c| {
            let d = distance2d(
                c.center.0 - snapshot.army_center.0,
                c.center.1 - snapshot.army_center.1,
            );
            (d <= 6 * WORLD_UNITS_PER_CELL).then_some((d, c.center))
        })
        .min_by_key(|&(d, _)| d)
        .map(|(_, pos)| pos);

    StrategicPosture::HuntPrey {
        prey_pos,
        threat_pos: close_hunter.unwrap_or(prey_pos),
    }
}

fn select_hill_flag<W: BotWorldView + ?Sized>(
    world: &W,
    bot_team: i16,
    army_center: (i32, i32),
) -> Option<(i32, i32)> {
    let mut best: Option<(i64, (i32, i32))> = None;
    for idx in 0..world.objective_flag_count() {
        let Some(flag) = world.objective_flag(idx) else {
            continue;
        };
        let d = distance2d(
            flag.position.0 - army_center.0,
            flag.position.1 - army_center.1,
        );
        let held_bonus = if flag.holder_team == bot_team {
            1_500i64
        } else {
            0
        };
        let score = held_bonus - i64::from(d);
        if best.is_none_or(|(b, _)| score > b) {
            best = Some((score, flag.position));
        }
    }
    best.map(|(_, pos)| pos)
}
