use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_sim::engine_move::distance2d;

use super::formation_spacing::{
    enemy_strength_near, melee_under_ranged_threat, roam_waypoint, safe_ranged_standoff_wu,
};
use super::snapshot::{
    estimate_engagement_trade, is_sandwiched_in_ffa, rivals_actively_brawling,
    rivals_closer_to_each_other_than_us, select_target_enemy_cluster_detail,
};
use super::{MAX_ADVANCE_STEP_WU, ModePostureCtx, StrategicPosture};
use crate::params::BotParams;
use crate::plan::{
    BODY_COUNT_POSTURE_HOLD_TICKS, BODY_COUNT_STALEMATE_TICKS, BodyCountPostureKind,
    EMERGENCY_CONTACT_DIST_WU, GameDoctrine, GamePhase,
};
use crate::policy::MacroAction;
use crate::roles::RoleCache;
use crate::strategy::WorldSnapshot;
use crate::terrain::{InfluenceGrid, MediaDepth, TerrainGrid};
use crate::world::BotWorldView;

pub(super) fn evaluate_body_count_posture<W: BotWorldView + ?Sized>(
    ctx: &mut ModePostureCtx<'_, W>,
) -> StrategicPosture {
    let mut fallback = ModePostureCtx {
        world: ctx.world,
        tick: ctx.world.current_tick(),
        bot_team: ctx.bot_team,
        params: ctx.params,
        snapshot: ctx.snapshot,
        terrain: ctx.terrain,
        influence: ctx.influence,
        primary_threat: ctx.primary_threat,
        active_enemy_teams: ctx.active_enemy_teams,
        policy_eval: ctx.policy_eval,
        game_plan: None,
        rng: ctx.rng,
    };
    evaluate_body_count_posture_with_plan(&mut fallback)
}

pub(super) fn evaluate_body_count_posture_with_plan<W: BotWorldView + ?Sized>(
    ctx: &mut ModePostureCtx<'_, W>,
) -> StrategicPosture {
    let ModePostureCtx {
        world,
        tick,
        params,
        snapshot,
        terrain,
        influence,
        primary_threat,
        active_enemy_teams,
        policy_eval,
        game_plan,
        rng,
        ..
    } = ctx;
    let (tick, primary_threat, active_enemy_teams) = (*tick, *primary_threat, *active_enemy_teams);
    let (world, params, snapshot, terrain, influence, policy_eval, game_plan) = (
        *world,
        *params,
        *snapshot,
        *terrain,
        *influence,
        *policy_eval,
        *game_plan,
    );

    if snapshot.enemy_clusters.is_empty() {
        let roam = roam_waypoint(world, snapshot.army_center, rng);
        return StrategicPosture::Advance { target_pos: roam };
    }

    let strongest_enemy = snapshot.enemy_by_team.values().copied().max().unwrap_or(0);
    let nearest_enemy_dist = distance2d(
        primary_threat.0 - snapshot.army_center.0,
        primary_threat.1 - snapshot.army_center.1,
    );
    let combat_stale =
        game_plan.is_some_and(|gp| gp.is_combat_stale(tick, BODY_COUNT_STALEMATE_TICKS));
    let outnumbered_ffa = active_enemy_teams >= 2
        && i64::from(snapshot.our_value) * 100
            < i64::from(strongest_enemy) * i64::from(params.ffa_hold_value_ratio_pct)
        && rivals_closer_to_each_other_than_us(snapshot);
    let sandwiched_ffa = active_enemy_teams >= 2 && is_sandwiched_in_ffa(snapshot);
    let healthy_enemy_teams = crate::plan::healthy_enemy_team_count(snapshot);
    let non_aggressor = game_plan.is_none_or(|gp| gp.doctrine != GameDoctrine::TempoPush);
    let third_party_commit = game_plan.is_some_and(|gp| {
        matches!(
            gp.phase,
            GamePhase::DecisiveCommit {
                target_team: Some(_)
            }
        )
    });
    let preferred_team = game_plan.and_then(|gp| match gp.phase {
        GamePhase::DecisiveCommit { target_team } => target_team,
        _ => None,
    });
    let selected_target = select_target_enemy_cluster_detail(snapshot, params, preferred_team);
    let (target_pos, target_val) =
        selected_target.map_or((snapshot.army_center, 0), |t| (t.center, t.combat_value));
    let dist_to_target = distance2d(
        target_pos.0 - snapshot.army_center.0,
        target_pos.1 - snapshot.army_center.1,
    );
    let engage_uncontested_human = params.human_target_bias_pct > 0
        && selected_target.is_some_and(|t| t.healthy_unengaged_human)
        && dist_to_target <= 22 * WORLD_UNITS_PER_CELL
        && i64::from(snapshot.our_value) * 100 >= i64::from(target_val.max(1)) * 85;

    let multi_ffa_hold_ratio_pct = (params.ffa_hold_value_ratio_pct + 25).clamp(105, 120);
    let rivals_brawling = rivals_actively_brawling(snapshot);
    let multi_ffa_patient_hold = !combat_stale
        && !engage_uncontested_human
        && active_enemy_teams >= 3
        && healthy_enemy_teams >= 3
        && non_aggressor
        && !third_party_commit
        && if rivals_brawling {
            i64::from(snapshot.our_value) * 100
                < i64::from(strongest_enemy) * i64::from(multi_ffa_hold_ratio_pct)
        } else {
            i64::from(snapshot.our_value) * 100
                < i64::from(strongest_enemy) * i64::from(params.ffa_hold_value_ratio_pct)
        };
    let hold_ffa = (!combat_stale && outnumbered_ffa) || sandwiched_ffa || multi_ffa_patient_hold;

    let trade = estimate_engagement_trade(
        snapshot.army_center,
        target_pos,
        target_val,
        snapshot,
        terrain,
        params,
    );
    let terrain_pen = trade.uphill_penalty + trade.wet_penalty + trade.choke_penalty;
    let sample_dz = world.sample_ground_z(target_pos) - world.sample_ground_z(snapshot.army_center);
    let terrain_dz = terrain.tile_at_world(target_pos.0, target_pos.1).mean_z
        - terrain
            .tile_at_world(snapshot.army_center.0, snapshot.army_center.1)
            .mean_z;
    let enemy_elevation_advantage = if sample_dz != 0 {
        sample_dz
    } else {
        terrain_dz
    };
    let enemy_on_high_ground = enemy_elevation_advantage >= 256;
    let (_, compact_enemy_count) =
        enemy_strength_near(snapshot, target_pos, 8 * WORLD_UNITS_PER_CELL);
    let enemy_is_compact_ball = compact_enemy_count >= 6;
    let clear_value_advantage =
        i64::from(snapshot.our_value) * 100 >= i64::from(target_val.max(1)) * 125;
    let overwhelming_advantage =
        i64::from(snapshot.our_value) * 100 >= i64::from(target_val.max(1)) * 150;
    let uphill_poke_preferred = enemy_on_high_ground
        && nearest_enemy_dist > 8 * WORLD_UNITS_PER_CELL
        && i64::from(snapshot.our_value) * 100 < i64::from(target_val.max(1)) * 140;
    let unfavorable_approach = nearest_enemy_dist > 8 * WORLD_UNITS_PER_CELL
        && ((dist_to_target >= 8 * WORLD_UNITS_PER_CELL
            && terrain_pen >= 420
            && trade.net_score < -150)
            || uphill_poke_preferred);
    let big_vanguard_flank = snapshot.friendly_vanguard.len() >= 10
        && (clear_value_advantage || !(enemy_is_compact_ball && enemy_on_high_ground));
    let anti_aoe_overwhelming_flank = !snapshot.enemy_aoe_positions.is_empty()
        && snapshot.friendly_vanguard.len() >= params.flank_min_vanguard.max(4) as usize
        && overwhelming_advantage
        && !(enemy_is_compact_ball && enemy_on_high_ground);
    let can_flank = params.enable_flanking && (big_vanguard_flank || anti_aoe_overwhelming_flank);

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
        if let Some((ranged_pos, ranged_dist, ranged_range)) =
            melee_under_ranged_threat(snapshot, snapshot.army_center)
        {
            let (local_enemy_val, _) =
                enemy_strength_near(snapshot, ranged_pos, 10 * WORLD_UNITS_PER_CELL);
            if snapshot.our_value >= local_enemy_val || ranged_dist <= 9 * WORLD_UNITS_PER_CELL {
                return StrategicPosture::Advance {
                    target_pos: ranged_pos,
                };
            }
            let min_safe =
                safe_ranged_standoff_wu(ranged_range).max(ranged_dist + 3 * WORLD_UNITS_PER_CELL);
            if let Some(safe_anchor) = terrain.choose_safe_high_ground_staging(
                snapshot.army_center,
                ranged_pos,
                min_safe,
                min_safe + 8 * WORLD_UNITS_PER_CELL,
                ranged_pos,
                min_safe,
                influence,
            ) && melee_under_ranged_threat(snapshot, safe_anchor).is_none()
            {
                return StrategicPosture::HoldHighGround {
                    anchor_pos: safe_anchor,
                    threat_pos: ranged_pos,
                };
            }
            return StrategicPosture::Advance {
                target_pos: ranged_pos,
            };
        }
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

    if let Some(gp) = game_plan {
        let held_commit = gp
            .body_count_posture
            .zip(gp.body_count_posture_entered_tick)
            .filter(|&(kind, entered)| {
                matches!(
                    kind,
                    BodyCountPostureKind::Advance | BodyCountPostureKind::FlankAttack
                ) && (tick.saturating_sub(entered) < BODY_COUNT_POSTURE_HOLD_TICKS
                    || nearest_enemy_dist <= EMERGENCY_CONTACT_DIST_WU)
            })
            .map(|(kind, _)| kind);
        if let Some(kind) = held_commit
            && (!hold_ffa || nearest_enemy_dist <= EMERGENCY_CONTACT_DIST_WU)
        {
            return match kind {
                BodyCountPostureKind::FlankAttack if can_flank => {
                    build_flank_posture(snapshot, terrain, influence, target_pos, params)
                }
                _ => StrategicPosture::Advance { target_pos },
            };
        }
        if matches!(gp.phase, GamePhase::DecisiveCommit { .. })
            && nearest_enemy_dist <= EMERGENCY_CONTACT_DIST_WU
        {
            if can_flank
                && (gp.doctrine == GameDoctrine::WideFlankPincer
                    || !snapshot.enemy_aoe_positions.is_empty())
            {
                return build_flank_posture(snapshot, terrain, influence, target_pos, params);
            }
            return StrategicPosture::Advance { target_pos };
        }
        if hold_ffa && nearest_enemy_dist > 7 * WORLD_UNITS_PER_CELL {
            return make_hold();
        }
        let held_poke = gp.body_count_posture == Some(BodyCountPostureKind::PokeAndScreen)
            && gp
                .body_count_posture_entered_tick
                .is_some_and(|e| tick.saturating_sub(e) < BODY_COUNT_POSTURE_HOLD_TICKS);
        if held_poke
            && !combat_stale
            && params.enable_poke_and_screen
            && snapshot.our_ranged_value > 0
            && nearest_enemy_dist > 8 * WORLD_UNITS_PER_CELL
            && !matches!(gp.phase, GamePhase::DecisiveCommit { .. })
        {
            return make_poke();
        }
        if params.enable_poke_and_screen && snapshot.our_ranged_value > 0 && unfavorable_approach {
            return make_poke();
        }
        if nearest_enemy_dist > EMERGENCY_CONTACT_DIST_WU {
            match gp.phase {
                GamePhase::OpeningFormUp => {
                    if melee_under_ranged_threat(snapshot, snapshot.army_center).is_some() {
                        return make_hold();
                    }
                    return StrategicPosture::HoldHighGround {
                        anchor_pos: snapshot.army_center,
                        threat_pos: primary_threat,
                    };
                }
                GamePhase::ClaimPosition { anchor } => {
                    if combat_stale {
                        return StrategicPosture::Advance { target_pos };
                    }
                    if params.enable_poke_and_screen
                        && snapshot.our_ranged_value > 0
                        && dist_to_target <= snapshot.our_max_range_wu + 4 * WORLD_UNITS_PER_CELL
                    {
                        let screen_pos = compute_screen_position(anchor, target_pos, terrain);
                        return StrategicPosture::PokeAndScreen {
                            perch_pos: anchor,
                            screen_pos,
                            threat_pos: target_pos,
                        };
                    }
                    if melee_under_ranged_threat(snapshot, snapshot.army_center).is_some()
                        || melee_under_ranged_threat(snapshot, anchor).is_some()
                    {
                        return make_hold();
                    }
                    return StrategicPosture::HoldHighGround {
                        anchor_pos: anchor,
                        threat_pos: primary_threat,
                    };
                }
                GamePhase::SkirmishAndTrade => {
                    if params.enable_poke_and_screen && snapshot.our_ranged_value > 0 {
                        return make_poke();
                    }
                    let not_outnumbered = strongest_enemy == 0
                        || i64::from(snapshot.our_value) * 100
                            >= i64::from(strongest_enemy)
                                * i64::from(params.ffa_hold_value_ratio_pct);
                    if not_outnumbered || combat_stale {
                        return StrategicPosture::Advance { target_pos };
                    }
                    return make_hold();
                }
                GamePhase::ProtectLead => {
                    if params.enable_poke_and_screen && snapshot.our_ranged_value > 0 {
                        return make_poke();
                    }
                    return make_hold();
                }
                GamePhase::DecisiveCommit { .. } => {
                    if can_flank
                        && (gp.doctrine == GameDoctrine::WideFlankPincer
                            || !snapshot.enemy_aoe_positions.is_empty())
                    {
                        return build_flank_posture(
                            snapshot, terrain, influence, target_pos, params,
                        );
                    }
                    return StrategicPosture::Advance { target_pos };
                }
            }
        }
    }

    if let Some(eval) = policy_eval {
        let w = params.policy_weight_pct.clamp(0, 100);
        let mut priors = [0i32; 4];
        if hold_ffa && nearest_enemy_dist > 7 * WORLD_UNITS_PER_CELL {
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
                    && (uphill_poke_preferred
                        || (nearest_enemy_dist > 8 * WORLD_UNITS_PER_CELL
                            && terrain_pen >= 340
                            && trade.net_score < -100))
                {
                    make_poke()
                } else if (hold_ffa || trade.net_score < -450)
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
                if (hold_ffa || trade.net_score < -450)
                    && nearest_enemy_dist > 7 * WORLD_UNITS_PER_CELL
                {
                    make_hold()
                } else if params.enable_poke_and_screen
                    && snapshot.our_ranged_value > 0
                    && (uphill_poke_preferred
                        || (nearest_enemy_dist > 8 * WORLD_UNITS_PER_CELL
                            && terrain_pen >= 340
                            && trade.net_score < -100))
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

    if hold_ffa && nearest_enemy_dist > 7 * WORLD_UNITS_PER_CELL {
        return make_hold();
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

pub(super) fn compute_screen_position(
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

pub(super) fn build_flank_posture(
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

pub(super) fn partition_vanguard_wings<W: BotWorldView + ?Sized>(
    world: &W,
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
                let p = roles.unit_profile(world, idx);
                let id = world.unit(idx).map_or(0, |u| u.id);
                (p.base_speed, -p.unit_weight, -i32::from(id as i16))
            })
            .map(|(pos, _)| pos);
        if let Some(pos) = best_scout_pos {
            let s_idx = ordered.remove(pos);
            scout_id = world.unit(s_idx).map(|u| u.id);
        }
    }

    ordered.sort_by_key(|&idx| world.unit(idx).map_or(0, |u| u.position.0 + u.position.1));
    let flank_pct = params.flank_wing_pct.clamp(20, 50) as usize;
    let flank_count = ((ordered.len() * flank_pct) / 100)
        .max(1)
        .min(ordered.len().saturating_sub(1));
    let center_count = ordered.len() - flank_count;

    let center_ids = ordered[..center_count]
        .iter()
        .filter_map(|&idx| world.unit(idx).map(|u| u.id))
        .collect();
    let flank_ids = ordered[center_count..]
        .iter()
        .filter_map(|&idx| world.unit(idx).map(|u| u.id))
        .collect();
    (center_ids, flank_ids, scout_id)
}

pub(super) fn is_enemy_aoe_nearby(
    snapshot: &WorldSnapshot,
    pos: (i32, i32),
    radius_wu: i32,
) -> bool {
    let check = radius_wu.max(4 * WORLD_UNITS_PER_CELL);
    snapshot.enemy_aoe_positions.iter().any(|&epos| {
        distance2d(epos.0 - pos.0, epos.1 - pos.1) <= check
            || distance2d(
                epos.0 - snapshot.army_center.0,
                epos.1 - snapshot.army_center.1,
            ) <= check
    })
}
