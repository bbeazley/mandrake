use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_sim::engine_move::distance2d;

use super::body_count::evaluate_body_count_posture;
use super::formation_spacing::{offset_relative_to_axis, roam_waypoint};
use super::snapshot::nearest_enemy_position;
use super::{
    LMOTH_CAPTURE_RADIUS, LMOTH_ENDGAME_TICKS, MAX_ADVANCE_STEP_WU, ModePostureCtx,
    StrategicPosture,
};
use crate::params::BotParams;
use crate::rng::BotRng;
use crate::strategy::WorldSnapshot;
use crate::terrain::{InfluenceGrid, MediaDepth, TerrainGrid};
use crate::world::BotWorldView;

pub(super) fn evaluate_steal_the_bacon_posture<W: BotWorldView + ?Sized>(
    ctx: &mut ModePostureCtx<'_, W>,
) -> StrategicPosture {
    let (world, bot_team, params, snapshot, terrain, influence, primary_threat, active_enemy_teams) = (
        ctx.world,
        ctx.bot_team,
        ctx.params,
        ctx.snapshot,
        ctx.terrain,
        ctx.influence,
        ctx.primary_threat,
        ctx.active_enemy_teams,
    );

    let mut best_ball = None;
    for idx in 0..world.objective_flag_count() {
        let Some(flag) = world.objective_flag(idx) else {
            continue;
        };
        let ball_bonus = if flag.is_movable_ball { 100_000i64 } else { 0 };
        let held_bonus = if flag.holder_team == bot_team {
            2_000i64
        } else {
            0
        };
        let dist = distance2d(
            flag.position.0 - snapshot.army_center.0,
            flag.position.1 - snapshot.army_center.1,
        );
        let score = ball_bonus + held_bonus - i64::from(dist);
        if best_ball.is_none_or(|(b, _)| score > b) {
            best_ball = Some((score, flag));
        }
    }
    let Some((_, ball)) = best_ball else {
        return evaluate_body_count_posture(ctx);
    };

    let ball_pos = ball.position;
    let ball_object = (ball.object_index >= 0 && ball.object_identifier != 0)
        .then_some((ball.object_index, ball.object_identifier));
    let we_hold = ball.holder_team == bot_team
        || (ball.holder_team >= 0 && world.teams_are_allied(bot_team, ball.holder_team));
    let endgame = match world.game_state() {
        2 => world.game_timer() <= LMOTH_ENDGAME_TICKS,
        1 | 3 | 4 => true,
        _ => false,
    };
    let threat_pos = nearest_enemy_position(snapshot, ball_pos).unwrap_or(primary_threat);

    let keep_away_pos = if we_hold && !snapshot.enemy_points.is_empty() {
        let raw = offset_relative_to_axis(ball_pos, threat_pos, 6 * WORLD_UNITS_PER_CELL, 0);
        let tile = terrain.tile_at_world(raw.0, raw.1);
        if tile.is_walkable() && tile.media != MediaDepth::Deep {
            raw
        } else {
            terrain.choose_high_ground_staging(
                ball_pos,
                threat_pos,
                6 * WORLD_UNITS_PER_CELL,
                14 * WORLD_UNITS_PER_CELL,
                influence,
            )
        }
    } else {
        ball_pos
    };

    let escort_pos = if we_hold {
        if snapshot.enemy_points.is_empty() {
            ball_pos
        } else {
            let dx = threat_pos.0 - ball_pos.0;
            let dy = threat_pos.1 - ball_pos.1;
            let d = distance2d(dx, dy).max(1);
            let lead = (3 * WORLD_UNITS_PER_CELL).min(d / 2);
            let raw = (
                ball_pos.0 + ((i64::from(dx) * i64::from(lead)) / i64::from(d)) as i32,
                ball_pos.1 + ((i64::from(dy) * i64::from(lead)) / i64::from(d)) as i32,
            );
            terrain.choose_vanguard_anchor(
                snapshot.army_center,
                raw,
                MAX_ADVANCE_STEP_WU,
                influence,
            )
        }
    } else if ball.holder_team < 0 {
        if snapshot.enemy_points.is_empty() {
            ball_pos
        } else {
            let dx = threat_pos.0 - ball_pos.0;
            let dy = threat_pos.1 - ball_pos.1;
            let d = distance2d(dx, dy).max(1);
            let lead = (2 * WORLD_UNITS_PER_CELL).min(d / 2);
            let raw = (
                ball_pos.0 + ((i64::from(dx) * i64::from(lead)) / i64::from(d)) as i32,
                ball_pos.1 + ((i64::from(dy) * i64::from(lead)) / i64::from(d)) as i32,
            );
            terrain.choose_vanguard_anchor(
                snapshot.army_center,
                raw,
                MAX_ADVANCE_STEP_WU,
                influence,
            )
        }
    } else if endgame || active_enemy_teams <= 1 {
        ball_pos
    } else {
        let strongest_enemy = snapshot.enemy_by_team.values().copied().max().unwrap_or(0);
        let outnumbered = i64::from(snapshot.our_value) * 100
            < i64::from(strongest_enemy) * i64::from(params.ffa_hold_value_ratio_pct);
        if outnumbered {
            terrain.choose_high_ground_staging(
                snapshot.army_center,
                ball_pos,
                LMOTH_CAPTURE_RADIUS + 2 * WORLD_UNITS_PER_CELL,
                LMOTH_CAPTURE_RADIUS + 6 * WORLD_UNITS_PER_CELL,
                influence,
            )
        } else {
            ball_pos
        }
    };

    StrategicPosture::StealTheBacon {
        ball_pos,
        ball_object,
        holder_team: ball.holder_team,
        we_hold,
        escort_pos,
        keep_away_pos,
        endgame,
        threat_pos,
    }
}

fn point_in_goal_zone(pos: (i32, i32), zone: [i32; 4]) -> bool {
    let min_x = zone[0].min(zone[2]);
    let max_x = zone[0].max(zone[2]);
    let min_y = zone[1].min(zone[3]);
    let max_y = zone[1].max(zone[3]);
    pos.0 >= min_x && pos.0 <= max_x && pos.1 >= min_y && pos.1 <= max_y
}

fn goal_zone_center(zone: [i32; 4]) -> (i32, i32) {
    (
        ((i64::from(zone[0]) + i64::from(zone[2])) / 2) as i32,
        ((i64::from(zone[1]) + i64::from(zone[3])) / 2) as i32,
    )
}

pub(super) fn evaluate_captures_posture<W: BotWorldView + ?Sized>(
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

    let mut balls = Vec::new();
    for idx in 0..world.objective_flag_count() {
        let Some(flag) = world.objective_flag(idx) else {
            continue;
        };
        if flag.is_movable_ball {
            balls.push(flag);
        }
    }
    if balls.is_empty() {
        for idx in 0..world.objective_flag_count() {
            if let Some(flag) = world.objective_flag(idx) {
                balls.push(flag);
            }
        }
    }
    if balls.is_empty() {
        return evaluate_body_count_posture(ctx);
    }

    let our_goal_zone = world.goal_zone_for_team(bot_team);
    let goal_center = our_goal_zone.map_or_else(
        || {
            terrain.choose_high_ground_staging(
                snapshot.army_center,
                primary_threat,
                5 * WORLD_UNITS_PER_CELL,
                10 * WORLD_UNITS_PER_CELL,
                influence,
            )
        },
        goal_zone_center,
    );

    let mut carried_ball_pos: Option<(i32, i32)> = None;
    let mut best_pickup: Option<(i64, usize)> = None;
    let mut nearest_enemy_carrier: Option<(i32, (i32, i32))> = None;

    for (ball_idx, ball) in balls.iter().enumerate() {
        if our_goal_zone.is_some_and(|z| point_in_goal_zone(ball.position, z)) {
            continue;
        }
        let held_by_us = ball.holder_team == bot_team
            || (ball.holder_team >= 0 && world.teams_are_allied(bot_team, ball.holder_team));
        let friendly_adjacent = snapshot.friendly_points.iter().any(|&(fp, _)| {
            distance2d(fp.0 - ball.position.0, fp.1 - ball.position.1) <= 2 * WORLD_UNITS_PER_CELL
        });

        if held_by_us && friendly_adjacent {
            if carried_ball_pos.is_none() {
                carried_ball_pos = Some(ball.position);
            }
            continue;
        }

        let enemy_held = ball.holder_team >= 0
            && ball.holder_team != bot_team
            && !world.teams_are_allied(bot_team, ball.holder_team);
        if enemy_held {
            let d_goal = distance2d(
                ball.position.0 - goal_center.0,
                ball.position.1 - goal_center.1,
            );
            if nearest_enemy_carrier.is_none_or(|(bd, _)| d_goal < bd) {
                nearest_enemy_carrier = Some((d_goal, ball.position));
            }
        }

        let neutral_bonus = if ball.holder_team < 0 { 2_000i64 } else { 0 };
        let dist = distance2d(
            ball.position.0 - snapshot.army_center.0,
            ball.position.1 - snapshot.army_center.1,
        );
        let score = neutral_bonus - i64::from(dist);
        if best_pickup.is_none_or(|(b, _)| score > b) {
            best_pickup = Some((score, ball_idx));
        }
    }

    let (pickup_ball_pos, pickup_ball_object) = match best_pickup {
        Some((_, idx)) => {
            let b = balls[idx];
            let obj = (b.object_index >= 0 && b.object_identifier != 0)
                .then_some((b.object_index, b.object_identifier));
            (Some(b.position), obj)
        }
        None => (None, None),
    };

    let threat_pos = nearest_enemy_carrier
        .map(|(_, pos)| pos)
        .or_else(|| nearest_enemy_position(snapshot, goal_center))
        .unwrap_or(primary_threat);

    let defend_pos = if let Some((_, carrier_pos)) = nearest_enemy_carrier
        && distance2d(carrier_pos.0 - goal_center.0, carrier_pos.1 - goal_center.1)
            <= 12 * WORLD_UNITS_PER_CELL
    {
        terrain.choose_vanguard_anchor(
            snapshot.army_center,
            carrier_pos,
            MAX_ADVANCE_STEP_WU,
            influence,
        )
    } else if snapshot.enemy_points.is_empty() {
        goal_center
    } else {
        let dx = threat_pos.0 - goal_center.0;
        let dy = threat_pos.1 - goal_center.1;
        let d = distance2d(dx, dy).max(1);
        let lead = (3 * WORLD_UNITS_PER_CELL).min(d / 2);
        let raw = (
            goal_center.0 + ((i64::from(dx) * i64::from(lead)) / i64::from(d)) as i32,
            goal_center.1 + ((i64::from(dy) * i64::from(lead)) / i64::from(d)) as i32,
        );
        terrain.choose_vanguard_anchor(snapshot.army_center, raw, MAX_ADVANCE_STEP_WU, influence)
    };

    StrategicPosture::CaptureBalls {
        goal_center,
        pickup_ball_pos,
        pickup_ball_object,
        carried_ball_pos,
        defend_pos,
        threat_pos,
    }
}

pub(super) fn evaluate_assassin_posture<W: BotWorldView + ?Sized>(
    world: &W,
    _params: &BotParams,
    snapshot: &WorldSnapshot,
    terrain: &TerrainGrid,
    influence: &InfluenceGrid,
    primary_threat: (i32, i32),
    rng: &mut BotRng,
) -> StrategicPosture {
    let enemy_vip_pos = snapshot
        .enemy_vips
        .iter()
        .min_by_key(|&&(_, pos)| {
            distance2d(
                pos.0 - snapshot.army_center.0,
                pos.1 - snapshot.army_center.1,
            )
        })
        .map(|&(_, pos)| pos)
        .unwrap_or_else(|| {
            if snapshot.enemy_points.is_empty() {
                roam_waypoint(world, snapshot.army_center, rng)
            } else {
                primary_threat
            }
        });

    let vip_threat = snapshot
        .friendly_vips
        .first()
        .and_then(|&slot| world.unit(slot))
        .and_then(|u| nearest_enemy_position(snapshot, u.position))
        .unwrap_or(enemy_vip_pos);

    let raw_vip_safe = offset_relative_to_axis(
        snapshot.army_center,
        vip_threat,
        6 * WORLD_UNITS_PER_CELL,
        0,
    );
    let safe_tile = terrain.tile_at_world(raw_vip_safe.0, raw_vip_safe.1);
    let vip_safe_pos = if safe_tile.is_walkable() && safe_tile.media != MediaDepth::Deep {
        raw_vip_safe
    } else {
        terrain.choose_high_ground_staging(
            snapshot.army_center,
            vip_threat,
            6 * WORLD_UNITS_PER_CELL,
            12 * WORLD_UNITS_PER_CELL,
            influence,
        )
    };

    StrategicPosture::AssassinHunt {
        enemy_vip_pos,
        vip_safe_pos,
        threat_pos: vip_threat,
    }
}

pub(super) fn evaluate_ctf_posture<W: BotWorldView + ?Sized>(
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

    let mut home_flags = Vec::new();
    let mut enemy_flags = Vec::new();
    let mut fallback_flags = Vec::new();

    for idx in 0..world.objective_flag_count() {
        let Some(flag) = world.objective_flag(idx) else {
            continue;
        };
        fallback_flags.push(flag);
        let orig_ours = flag.original_team == bot_team
            || (flag.original_team >= 0 && world.teams_are_allied(bot_team, flag.original_team));
        let held_ours = flag.holder_team == bot_team
            || (flag.holder_team >= 0 && world.teams_are_allied(bot_team, flag.holder_team));
        if orig_ours || (flag.original_team < 0 && held_ours) {
            home_flags.push(flag);
        } else if !held_ours {
            enemy_flags.push(flag);
        }
    }

    if fallback_flags.is_empty() {
        return evaluate_body_count_posture(ctx);
    }

    let home_flag_rec = home_flags.iter().copied().min_by_key(|f| {
        nearest_enemy_position(snapshot, f.position).map_or_else(
            || {
                distance2d(
                    f.position.0 - snapshot.army_center.0,
                    f.position.1 - snapshot.army_center.1,
                )
            },
            |ep| distance2d(f.position.0 - ep.0, f.position.1 - ep.1),
        )
    });
    let home_flag = home_flag_rec.map(|f| f.position);

    let max_weapon_range = snapshot.our_max_range_wu.max(snapshot.enemy_max_range_wu);
    let threat_radius_wu =
        (18 * WORLD_UNITS_PER_CELL).max(max_weapon_range.saturating_add(4 * WORLD_UNITS_PER_CELL));
    let contest_bound_wu = (24 * WORLD_UNITS_PER_CELL).max(threat_radius_wu);
    let home_under_threat = home_flag_rec.is_some_and(|hf| {
        let enemy_holds_home = hf.holder_team >= 0
            && hf.holder_team != bot_team
            && !world.teams_are_allied(bot_team, hf.holder_team);
        let nearest_enemy_home = snapshot
            .enemy_points
            .iter()
            .map(|&(ep, _)| distance2d(ep.0 - hf.position.0, ep.1 - hf.position.1))
            .min();
        let nearest_friendly_home = snapshot
            .friendly_points
            .iter()
            .map(|&(fp, _)| distance2d(fp.0 - hf.position.0, fp.1 - hf.position.1))
            .min()
            .unwrap_or(i32::MAX);
        let enemy_near_home = nearest_enemy_home.is_some_and(|d| d <= threat_radius_wu);
        let enemy_closer_to_home =
            nearest_enemy_home.is_some_and(|d| d <= contest_bound_wu && d < nearest_friendly_home);
        enemy_holds_home || enemy_near_home || enemy_closer_to_home
    });

    let attack_flag = enemy_flags
        .iter()
        .max_by_key(|f| {
            let defender_val: i32 = snapshot
                .enemy_points
                .iter()
                .filter(|&&(ep, _)| {
                    distance2d(ep.0 - f.position.0, ep.1 - f.position.1) <= 8 * WORLD_UNITS_PER_CELL
                })
                .map(|&(_, v)| v)
                .sum();
            let dist = distance2d(
                f.position.0 - snapshot.army_center.0,
                f.position.1 - snapshot.army_center.1,
            );
            -(i64::from(dist) + i64::from(defender_val) * 3)
        })
        .map(|f| f.position);

    let threat_pos = if home_under_threat && let Some(hf) = home_flag {
        nearest_enemy_position(snapshot, hf).unwrap_or(primary_threat)
    } else if let Some(af) = attack_flag {
        nearest_enemy_position(snapshot, af).unwrap_or(primary_threat)
    } else {
        primary_threat
    };

    let defense_pos = if let Some(hf) = home_flag {
        if let Some(ep) = nearest_enemy_position(snapshot, hf) {
            let dx = ep.0 - hf.0;
            let dy = ep.1 - hf.1;
            let d = distance2d(dx, dy).max(1);
            let lead = (2 * WORLD_UNITS_PER_CELL).min(d / 2);
            let raw = (
                hf.0 + ((i64::from(dx) * i64::from(lead)) / i64::from(d)) as i32,
                hf.1 + ((i64::from(dy) * i64::from(lead)) / i64::from(d)) as i32,
            );
            terrain.choose_vanguard_anchor(hf, raw, MAX_ADVANCE_STEP_WU, influence)
        } else {
            hf
        }
    } else {
        attack_flag.unwrap_or(primary_threat)
    };

    StrategicPosture::CaptureTheFlag {
        home_flag,
        attack_flag,
        home_under_threat,
        defense_pos,
        threat_pos,
    }
}

pub(super) fn evaluate_balls_on_parade_posture<W: BotWorldView + ?Sized>(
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

    let mut balls = Vec::new();
    for idx in 0..world.objective_flag_count() {
        let Some(flag) = world.objective_flag(idx) else {
            continue;
        };
        if flag.is_movable_ball {
            balls.push(flag);
        }
    }
    if balls.is_empty() {
        for idx in 0..world.objective_flag_count() {
            if let Some(flag) = world.objective_flag(idx) {
                balls.push(flag);
            }
        }
    }
    if balls.is_empty() {
        return evaluate_body_count_posture(ctx);
    }

    let our_goal_zone = world.goal_zone_for_team(bot_team);
    let any_orig_team = balls.iter().any(|b| b.original_team >= 0);

    let mut our_balls = Vec::new();
    let mut enemy_balls = Vec::new();
    for &ball in &balls {
        let is_ours = if any_orig_team {
            ball.original_team == bot_team
                || (ball.original_team >= 0 && world.teams_are_allied(bot_team, ball.original_team))
        } else {
            our_goal_zone.is_some_and(|z| point_in_goal_zone(ball.position, z))
                || ball.holder_team == bot_team
        };
        if is_ours {
            our_balls.push(ball);
        } else {
            enemy_balls.push(ball);
        }
    }

    let home_center = our_goal_zone.map_or_else(
        || {
            our_balls
                .first()
                .map_or(snapshot.army_center, |b| b.position)
        },
        goal_zone_center,
    );

    let mut carried_home_ball_pos: Option<(i32, i32)> = None;
    let mut best_recovery: Option<(i64, usize)> = None;
    let mut nearest_enemy_carrier: Option<(i32, (i32, i32))> = None;
    let mut any_home_ball_displaced = false;

    for (idx, ball) in our_balls.iter().enumerate() {
        let in_home = our_goal_zone.map_or_else(
            || {
                distance2d(
                    ball.position.0 - home_center.0,
                    ball.position.1 - home_center.1,
                ) <= 3 * WORLD_UNITS_PER_CELL
                    && !(ball.holder_team >= 0
                        && ball.holder_team != bot_team
                        && !world.teams_are_allied(bot_team, ball.holder_team))
            },
            |z| point_in_goal_zone(ball.position, z),
        );
        if in_home {
            continue;
        }
        any_home_ball_displaced = true;

        let held_by_us = ball.holder_team == bot_team
            || (ball.holder_team >= 0 && world.teams_are_allied(bot_team, ball.holder_team));
        let friendly_adjacent = snapshot.friendly_points.iter().any(|&(fp, _)| {
            distance2d(fp.0 - ball.position.0, fp.1 - ball.position.1) <= 2 * WORLD_UNITS_PER_CELL
        });
        if held_by_us && friendly_adjacent {
            if carried_home_ball_pos.is_none() {
                carried_home_ball_pos = Some(ball.position);
            }
            continue;
        }

        let enemy_held = ball.holder_team >= 0
            && ball.holder_team != bot_team
            && !world.teams_are_allied(bot_team, ball.holder_team);
        if enemy_held {
            let d = distance2d(
                ball.position.0 - home_center.0,
                ball.position.1 - home_center.1,
            );
            if nearest_enemy_carrier.is_none_or(|(bd, _)| d < bd) {
                nearest_enemy_carrier = Some((d, ball.position));
            }
        }

        let loose_bonus = if ball.holder_team < 0 { 4_000i64 } else { 0 };
        let dist = distance2d(
            ball.position.0 - snapshot.army_center.0,
            ball.position.1 - snapshot.army_center.1,
        );
        let score = loose_bonus - i64::from(dist);
        if best_recovery.is_none_or(|(b, _)| score > b) {
            best_recovery = Some((score, idx));
        }
    }

    let (home_recovery_pos, home_recovery_object) = match best_recovery {
        Some((_, idx)) => {
            let b = our_balls[idx];
            let enemy_held = b.holder_team >= 0
                && b.holder_team != bot_team
                && !world.teams_are_allied(bot_team, b.holder_team);
            let obj = (!enemy_held && b.object_index >= 0 && b.object_identifier != 0)
                .then_some((b.object_index, b.object_identifier));
            (Some(b.position), obj)
        }
        None => (None, None),
    };

    let mut carried_enemy_ball_pos: Option<(i32, i32)> = None;
    let mut best_raid: Option<(i64, usize)> = None;

    for (idx, ball) in enemy_balls.iter().enumerate() {
        let held_by_us = ball.holder_team == bot_team
            || (ball.holder_team >= 0 && world.teams_are_allied(bot_team, ball.holder_team));
        let friendly_adjacent = snapshot.friendly_points.iter().any(|&(fp, _)| {
            distance2d(fp.0 - ball.position.0, fp.1 - ball.position.1) <= 2 * WORLD_UNITS_PER_CELL
        });
        if held_by_us && friendly_adjacent {
            if carried_enemy_ball_pos.is_none() {
                carried_enemy_ball_pos = Some(ball.position);
            }
            continue;
        }
        if our_goal_zone.is_some_and(|z| point_in_goal_zone(ball.position, z)) {
            continue;
        }

        let enemy_held = ball.holder_team >= 0
            && ball.holder_team != bot_team
            && !world.teams_are_allied(bot_team, ball.holder_team);
        if enemy_held {
            let d = distance2d(
                ball.position.0 - home_center.0,
                ball.position.1 - home_center.1,
            );
            if nearest_enemy_carrier.is_none_or(|(bd, _)| d < bd) {
                nearest_enemy_carrier = Some((d, ball.position));
            }
        }

        let defender_val: i32 = snapshot
            .enemy_points
            .iter()
            .filter(|&&(ep, _)| {
                distance2d(ep.0 - ball.position.0, ep.1 - ball.position.1)
                    <= 8 * WORLD_UNITS_PER_CELL
            })
            .map(|&(_, v)| v)
            .sum();
        let dist = distance2d(
            ball.position.0 - snapshot.army_center.0,
            ball.position.1 - snapshot.army_center.1,
        );
        let score = -(i64::from(dist) + i64::from(defender_val) * 2);
        if best_raid.is_none_or(|(b, _)| score > b) {
            best_raid = Some((score, idx));
        }
    }

    let (raid_ball_pos, raid_ball_object) = match best_raid {
        Some((_, idx)) => {
            let b = enemy_balls[idx];
            let obj = (b.object_index >= 0 && b.object_identifier != 0)
                .then_some((b.object_index, b.object_identifier));
            (Some(b.position), obj)
        }
        None => (None, None),
    };

    let threat_radius_wu = 12 * WORLD_UNITS_PER_CELL;
    let enemy_near_home = snapshot
        .enemy_points
        .iter()
        .any(|&(ep, _)| distance2d(ep.0 - home_center.0, ep.1 - home_center.1) <= threat_radius_wu);
    let home_under_threat =
        enemy_near_home || any_home_ball_displaced || nearest_enemy_carrier.is_some();

    let threat_pos = nearest_enemy_carrier
        .map(|(_, pos)| pos)
        .or_else(|| nearest_enemy_position(snapshot, home_center))
        .unwrap_or(primary_threat);

    let defense_pos = if let Some((_, carrier_pos)) = nearest_enemy_carrier
        && distance2d(carrier_pos.0 - home_center.0, carrier_pos.1 - home_center.1)
            <= 14 * WORLD_UNITS_PER_CELL
    {
        terrain.choose_vanguard_anchor(
            snapshot.army_center,
            carrier_pos,
            MAX_ADVANCE_STEP_WU,
            influence,
        )
    } else if snapshot.enemy_points.is_empty() {
        home_center
    } else {
        let dx = threat_pos.0 - home_center.0;
        let dy = threat_pos.1 - home_center.1;
        let d = distance2d(dx, dy).max(1);
        let lead = (3 * WORLD_UNITS_PER_CELL).min(d / 2);
        let raw = (
            home_center.0 + ((i64::from(dx) * i64::from(lead)) / i64::from(d)) as i32,
            home_center.1 + ((i64::from(dy) * i64::from(lead)) / i64::from(d)) as i32,
        );
        terrain.choose_vanguard_anchor(home_center, raw, MAX_ADVANCE_STEP_WU, influence)
    };

    StrategicPosture::BallsOnParade {
        home_center,
        home_recovery_pos,
        home_recovery_object,
        carried_home_ball_pos,
        raid_ball_pos,
        raid_ball_object,
        carried_enemy_ball_pos,
        carry_away_pos: home_center,
        home_under_threat,
        defense_pos,
        threat_pos,
    }
}
