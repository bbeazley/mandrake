use mandrake_rec::{CommandPacket, WORLD_UNITS_PER_CELL};
use mandrake_sim::engine_move::distance2d;

use super::evasion::{point_to_segment_distance, radial_step_away};
use super::{
    DETONATOR_SAFETY_COOLDOWN_TICKS, DETONATOR_SAFETY_FRIENDLY_VALUE_MIN,
    DETONATOR_SAFETY_MIN_CLEARANCE_WU, DETONATOR_SAFETY_MOVE_PROTECT_TICKS,
    DETONATOR_SAFETY_STEEP_Z_STEP_WU, DETONATOR_SAFETY_STUCK_MIN_PROGRESS_WU,
    DETONATOR_SAFETY_THREAT_RANGE_WU, DETONATOR_SAFETY_WOUNDED_COOLDOWN_TICKS, DetonatorSafetyMove,
    MicroTickCtx, SPECIAL_COOLDOWN_TICKS, SPECIAL_ORDER_PROTECT_TICKS,
};
use crate::commands::GENERAL_SPECIAL;
use crate::roles::UnitRole;
use crate::strategy::{
    DetonatorPocketQuery, best_detonator_strike_pocket, detonator_segment_clear_of_friendlies,
};
use crate::terrain::{MediaDepth, PathOptions, TerrainGrid};
use crate::world::{BotCommandEncoder, BotWorldView};

const DETONATOR_ALLY_LEAD_TICKS: i32 = 12;

struct DetonatorEscapeQuery<'a> {
    det_pos: (i32, i32),
    friendly_center: (i32, i32),
    enemy_pos: Option<(i32, i32)>,
    strike_target: Option<(i32, i32)>,
    blast_radius: i32,
    friendly_positions: &'a [(i32, i32)],
    safe_clearance: i32,
    blocked_dir: Option<(i32, i32)>,
    stuck_count: u8,
}

pub(super) fn handle_detonator_specials<W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized>(
    ctx: &mut MicroTickCtx<'_, W, E>,
    budget_left: usize,
) -> Vec<CommandPacket> {
    let MicroTickCtx {
        world,
        encoder,
        tick,
        bot_net_id,
        bot_team,
        params,
        terrain,
        roles,
        snapshot,
        memory,
        ..
    } = ctx;
    let (tick, bot_net_id, bot_team) = (*tick, *bot_net_id, *bot_team);
    let (world, encoder, params, terrain, snapshot) =
        (*world, *encoder, *params, *terrain, *snapshot);

    if budget_left == 0 || snapshot.friendly_detonators.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let worth_ratio = i64::from(params.detonator_worth_ratio_pct.max(80));
    let mut proactive_safety_issued = 0usize;

    for &det_idx in &snapshot.friendly_detonators {
        if out.len() >= budget_left {
            break;
        }
        let Some(det) = world.unit(det_idx) else {
            continue;
        };
        let det_id = det.id;
        let det_profile = roles.unit_profile(world, det_idx);
        let blast = det_profile.blast_radius.max(3 * WORLD_UNITS_PER_CELL);
        let pus_radius = (blast * 3) / 4;
        let fringe_outer = blast + WORLD_UNITS_PER_CELL;
        let undead_pus = det_profile.is_undead && det_profile.self_detonation_untargeted;
        let safe_clearance = (det_profile.blast_radius + 2 * WORLD_UNITS_PER_CELL)
            .max(DETONATOR_SAFETY_MIN_CLEARANCE_WU);

        let mut adj_enemy_effective = 0i32;
        let mut nearest_enemy_in_blast: Option<(i32, u16)> = None;
        let mut nearest_enemy: Option<(i32, (i32, i32))> = None;
        let mut enemy_swinging_close = false;
        let mut core_friendly_val = 0i32;
        let mut fringe_friendly_val = 0i32;
        let mut nearby_friendly_value = 0i32;
        let mut friendly_sum_x = 0i64;
        let mut friendly_sum_y = 0i64;
        let mut friendly_weight_sum = 0i64;
        let mut nearby_friendly_positions: Vec<(i32, i32)> = Vec::new();
        let mut all_friendly_non_det_positions: Vec<(i32, i32)> = Vec::new();
        let mut has_other_friendly_or_allied_non_det = false;
        let mut has_other_friendly_or_allied_det = false;

        for idx in 0..world.unit_count() {
            if idx == det_idx {
                continue;
            }
            let Some(u) = world.unit(idx) else {
                continue;
            };
            let d = distance2d(u.position.0 - det.position.0, u.position.1 - det.position.1);
            if u.is_enemy_perceivable(world, bot_team) {
                if nearest_enemy.is_none_or(|(bd, _)| d < bd) {
                    nearest_enemy = Some((d, u.position));
                }
                if d <= 2 * WORLD_UNITS_PER_CELL + 128 && u.in_melee_swing {
                    enemy_swinging_close = true;
                }
                if d <= blast {
                    let p = roles.unit_profile(world, idx);
                    let val = u.combat_value(&p);
                    let eff = if undead_pus && !p.is_undead && d <= pus_radius {
                        (val * 125) / 100
                    } else {
                        val
                    };
                    adj_enemy_effective = adj_enemy_effective.saturating_add(eff);
                    if nearest_enemy_in_blast.is_none_or(|(bd, _)| d < bd) {
                        nearest_enemy_in_blast = Some((d, u.id));
                    }
                }
            } else if u.is_friendly_or_allied_present(world, bot_team) {
                let p = roles.unit_profile(world, idx);
                let val = u.combat_value(&p);
                let ff_val = p.unit_weight.max(val);
                let d_ally = if u.velocity != (0, 0) {
                    let proj = (
                        u.position
                            .0
                            .saturating_add(u.velocity.0.saturating_mul(DETONATOR_ALLY_LEAD_TICKS)),
                        u.position
                            .1
                            .saturating_add(u.velocity.1.saturating_mul(DETONATOR_ALLY_LEAD_TICKS)),
                    );
                    point_to_segment_distance(det.position, u.position, proj)
                } else {
                    d
                };
                if p.role != UnitRole::Detonator {
                    has_other_friendly_or_allied_non_det = true;
                    all_friendly_non_det_positions.push(u.position);
                    if d_ally <= blast {
                        core_friendly_val = core_friendly_val.saturating_add(ff_val);
                    } else if d_ally <= fringe_outer {
                        fringe_friendly_val = fringe_friendly_val.saturating_add(ff_val);
                    }
                    if d <= safe_clearance {
                        let w = i64::from(val.max(1));
                        nearby_friendly_value = nearby_friendly_value.saturating_add(val);
                        friendly_sum_x += i64::from(u.position.0) * w;
                        friendly_sum_y += i64::from(u.position.1) * w;
                        friendly_weight_sum += w;
                    }
                    if d <= safe_clearance + 6 * WORLD_UNITS_PER_CELL {
                        nearby_friendly_positions.push(u.position);
                    }
                } else {
                    has_other_friendly_or_allied_det = true;
                    if d_ally <= blast {
                        core_friendly_val = core_friendly_val.saturating_add(ff_val);
                    }
                }
            }
        }

        let cost = i64::from(det_profile.unit_weight.max(100));
        let can_detonate = tick >= memory.special_until.get(&det_id).copied().unwrap_or(0);
        if can_detonate {
            let weighted_friendly = core_friendly_val.saturating_add(fringe_friendly_val / 2);
            let enemy_eff = i64::from(adj_enemy_effective);
            let core_ff = i64::from(core_friendly_val);
            let weighted_ff = i64::from(weighted_friendly);
            let nearest_enemy_dist = nearest_enemy.map_or(i32::MAX, |(d, _)| d);

            let standard_strike = enemy_eff * 100 >= cost * worth_ratio
                && core_ff * 4 <= enemy_eff
                && weighted_ff * 3 <= enemy_eff;
            let melee_pinned = nearest_enemy_dist <= 2 * WORLD_UNITS_PER_CELL + 128
                && (det.health < det.max_health || enemy_swinging_close);
            let last_stand = (det.hp_percent() <= 55 || melee_pinned)
                && enemy_eff >= cost
                && core_ff * 4 <= enemy_eff
                && weighted_ff * 3 <= enemy_eff;
            let etiquette_concede_pop = !world.is_pre_game()
                && det_profile.self_detonation_untargeted
                && snapshot.friendly_detonators.len() == 1
                && !has_other_friendly_or_allied_non_det
                && !has_other_friendly_or_allied_det
                && snapshot.enemy_by_team.len() == 1
                && !snapshot.enemy_points.is_empty()
                && !(world.game_state() == 2
                    && world.game_timer() > 0
                    && world.game_timer() <= 450);

            if standard_strike || last_stand || etiquette_concede_pop {
                let pkt = if det_profile.self_detonation_untargeted || etiquette_concede_pop {
                    encoder.encode_general(bot_net_id, GENERAL_SPECIAL, &[det_id])
                } else if let Some((_, eid)) = nearest_enemy_in_blast {
                    encoder.encode_target(bot_net_id, 0, &[det_id], &[eid])
                } else {
                    encoder.encode_general(bot_net_id, GENERAL_SPECIAL, &[det_id])
                };
                if let Some(pkt) = pkt {
                    memory
                        .special_until
                        .insert(det_id, tick + SPECIAL_COOLDOWN_TICKS);
                    memory
                        .special_order_protect_until
                        .insert(det_id, tick + SPECIAL_ORDER_PROTECT_TICKS);
                    out.push(pkt);
                    continue;
                }
            }
        }

        if memory.is_unit_held_for_wight_pop(det_id) {
            continue;
        }

        let enemy_in_threat_range =
            nearest_enemy.is_some_and(|(d, _)| d <= DETONATOR_SAFETY_THREAT_RANGE_WU);
        let waiting_for_wight_pop_roll = !enemy_in_threat_range
            && !memory.wight_pop.completed
            && memory.wight_pop.rolled.is_none()
            && !snapshot.friendly_healers.is_empty();
        if world.is_pre_game() || waiting_for_wight_pop_roll {
            continue;
        }

        let is_wounded = det.health < det.max_health;
        let check_interval = if is_wounded {
            DETONATOR_SAFETY_WOUNDED_COOLDOWN_TICKS
        } else {
            DETONATOR_SAFETY_COOLDOWN_TICKS
        };

        let strike_pocket = best_detonator_strike_pocket(
            world,
            roles,
            &DetonatorPocketQuery {
                det_slot: Some(det_idx),
                det_pos: det.position,
                det_profile,
                bot_team,
                friendly_anchor: snapshot.army_center,
                worth_ratio_pct: params.detonator_worth_ratio_pct,
                max_dist_from_anchor_wu: 14 * WORLD_UNITS_PER_CELL,
                snapshot,
                terrain,
            },
        )
        .or_else(|| {
            best_detonator_strike_pocket(
                world,
                roles,
                &DetonatorPocketQuery {
                    det_slot: Some(det_idx),
                    det_pos: det.position,
                    det_profile,
                    bot_team,
                    friendly_anchor: det.position,
                    worth_ratio_pct: params.detonator_worth_ratio_pct,
                    max_dist_from_anchor_wu: 12 * WORLD_UNITS_PER_CELL,
                    snapshot,
                    terrain,
                },
            )
        })
        .filter(|p| p.enemy_count >= 2 || i64::from(p.enemy_val) >= cost * 2);

        if let Some(pocket) = strike_pocket {
            memory
                .detonator_safety_move_until
                .insert(det_id, tick + DETONATOR_SAFETY_MOVE_PROTECT_TICKS);

            let direct_clear = detonator_segment_clear_of_friendlies(
                det.position,
                pocket.pos,
                pocket.core_friendly_val,
                blast,
                &all_friendly_non_det_positions,
            );
            let direct_stuck = memory
                .detonator_last_safety_move
                .get(&det_id)
                .is_some_and(|prev| {
                    distance2d(prev.dest.0 - pocket.pos.0, prev.dest.1 - pocket.pos.1)
                        <= WORLD_UNITS_PER_CELL + 256
                        && tick.saturating_sub(prev.last_check_tick) >= check_interval
                        && distance2d(
                            det.position.0 - prev.last_check_pos.0,
                            det.position.1 - prev.last_check_pos.1,
                        ) < DETONATOR_SAFETY_STUCK_MIN_PROGRESS_WU
                });
            if direct_clear && !direct_stuck {
                if let Some(prev) = memory.detonator_last_safety_move.get_mut(&det_id) {
                    let same_dest =
                        distance2d(prev.dest.0 - pocket.pos.0, prev.dest.1 - pocket.pos.1)
                            <= WORLD_UNITS_PER_CELL + 256;
                    let elapsed = tick.saturating_sub(prev.last_check_tick);
                    if same_dest && elapsed < check_interval {
                        continue;
                    }
                    if same_dest {
                        let moved = distance2d(
                            det.position.0 - prev.last_check_pos.0,
                            det.position.1 - prev.last_check_pos.1,
                        );
                        if moved >= DETONATOR_SAFETY_STUCK_MIN_PROGRESS_WU {
                            prev.last_check_pos = det.position;
                            prev.last_check_tick = tick;
                            prev.stuck_count = 0;
                            continue;
                        }
                    }
                }
                let waypoints =
                    terrain.plan_waypoints(det.position, pocket.pos, None, PathOptions::default());
                if let Some(pkt) =
                    encoder.encode_movement(bot_net_id, &[det_id], &waypoints, None, None)
                {
                    memory
                        .detonator_safety_until
                        .insert(det_id, tick + check_interval);
                    memory
                        .detonator_safety_move_until
                        .insert(det_id, tick + DETONATOR_SAFETY_MOVE_PROTECT_TICKS);
                    memory.detonator_last_safety_move.insert(
                        det_id,
                        DetonatorSafetyMove {
                            origin: det.position,
                            dest: pocket.pos,
                            last_check_pos: det.position,
                            last_check_tick: tick,
                            stuck_count: 0,
                        },
                    );
                    out.push(pkt);
                    continue;
                }
            } else {
                let mut blocked_dir = None;
                let mut stuck_count = 0u8;
                let flank_min_req =
                    (blast + WORLD_UNITS_PER_CELL + 256).max(4 * WORLD_UNITS_PER_CELL + 256);
                if let Some(prev) = memory.detonator_last_safety_move.get_mut(&det_id) {
                    let dest_clear = all_friendly_non_det_positions.iter().all(|&fp| {
                        distance2d(prev.dest.0 - fp.0, prev.dest.1 - fp.1) >= flank_min_req
                    });
                    let dist_to_dest =
                        distance2d(det.position.0 - prev.dest.0, det.position.1 - prev.dest.1);
                    let elapsed = tick.saturating_sub(prev.last_check_tick);
                    if dest_clear && dist_to_dest > 2 * WORLD_UNITS_PER_CELL {
                        if elapsed < check_interval {
                            continue;
                        }
                        let moved = distance2d(
                            det.position.0 - prev.last_check_pos.0,
                            det.position.1 - prev.last_check_pos.1,
                        );
                        if moved >= DETONATOR_SAFETY_STUCK_MIN_PROGRESS_WU {
                            prev.last_check_pos = det.position;
                            prev.last_check_tick = tick;
                            prev.stuck_count = 0;
                            continue;
                        }
                        blocked_dir =
                            Some((prev.dest.0 - prev.origin.0, prev.dest.1 - prev.origin.1));
                        stuck_count = prev.stuck_count.saturating_add(1);
                    } else if elapsed < check_interval
                        && dist_to_dest > WORLD_UNITS_PER_CELL
                        && !is_wounded
                    {
                        continue;
                    }
                }
                let ref_friendly_center = if friendly_weight_sum > 0 {
                    (
                        (friendly_sum_x / friendly_weight_sum) as i32,
                        (friendly_sum_y / friendly_weight_sum) as i32,
                    )
                } else {
                    snapshot.army_center
                };
                let flank_pos = choose_detonator_escape_point(
                    world,
                    terrain,
                    &DetonatorEscapeQuery {
                        det_pos: det.position,
                        friendly_center: ref_friendly_center,
                        enemy_pos: Some(pocket.pos),
                        strike_target: Some(pocket.pos),
                        blast_radius: blast,
                        friendly_positions: &all_friendly_non_det_positions,
                        safe_clearance,
                        blocked_dir,
                        stuck_count,
                    },
                );
                let second_leg_clear = detonator_segment_clear_of_friendlies(
                    flank_pos,
                    pocket.pos,
                    pocket.core_friendly_val,
                    blast,
                    &all_friendly_non_det_positions,
                );
                let (wps, tracked_dest): (&[(i32, i32)], (i32, i32)) = if second_leg_clear {
                    (&[flank_pos, pocket.pos], pocket.pos)
                } else {
                    (&[flank_pos], flank_pos)
                };
                let wp_vec = wps.to_vec();
                if let Some(pkt) =
                    encoder.encode_movement(bot_net_id, &[det_id], &wp_vec, None, None)
                {
                    memory
                        .detonator_safety_until
                        .insert(det_id, tick + check_interval);
                    memory
                        .detonator_safety_move_until
                        .insert(det_id, tick + DETONATOR_SAFETY_MOVE_PROTECT_TICKS);
                    memory.detonator_last_safety_move.insert(
                        det_id,
                        DetonatorSafetyMove {
                            origin: det.position,
                            dest: tracked_dest,
                            last_check_pos: det.position,
                            last_check_tick: tick,
                            stuck_count,
                        },
                    );
                    out.push(pkt);
                    continue;
                }
            }
        }

        if nearby_friendly_value < DETONATOR_SAFETY_FRIENDLY_VALUE_MIN || friendly_weight_sum <= 0 {
            memory.detonator_last_safety_move.remove(&det_id);
            continue;
        }

        memory
            .detonator_safety_move_until
            .insert(det_id, tick + DETONATOR_SAFETY_MOVE_PROTECT_TICKS);

        if !enemy_in_threat_range && !is_wounded && proactive_safety_issued >= 1 {
            continue;
        }

        let mut blocked_dir = None;
        let mut stuck_count = 0u8;
        if let Some(prev) = memory.detonator_last_safety_move.get_mut(&det_id) {
            let min_clear_req = if strike_pocket.is_some() {
                (blast + WORLD_UNITS_PER_CELL + 256).max(4 * WORLD_UNITS_PER_CELL + 256)
            } else {
                safe_clearance.saturating_sub(WORLD_UNITS_PER_CELL)
            };
            let dest_clear = nearby_friendly_positions
                .iter()
                .all(|&fp| distance2d(prev.dest.0 - fp.0, prev.dest.1 - fp.1) >= min_clear_req);
            let dist_to_dest =
                distance2d(det.position.0 - prev.dest.0, det.position.1 - prev.dest.1);
            let elapsed = tick.saturating_sub(prev.last_check_tick);
            if dest_clear && dist_to_dest > 2 * WORLD_UNITS_PER_CELL {
                if elapsed < check_interval {
                    continue;
                }
                let moved = distance2d(
                    det.position.0 - prev.last_check_pos.0,
                    det.position.1 - prev.last_check_pos.1,
                );
                if moved >= DETONATOR_SAFETY_STUCK_MIN_PROGRESS_WU {
                    prev.last_check_pos = det.position;
                    prev.last_check_tick = tick;
                    prev.stuck_count = 0;
                    continue;
                }
                blocked_dir = Some((prev.dest.0 - prev.origin.0, prev.dest.1 - prev.origin.1));
                stuck_count = prev.stuck_count.saturating_add(1);
            } else if elapsed < check_interval && !is_wounded {
                continue;
            }
        }

        let friendly_center = (
            (friendly_sum_x / friendly_weight_sum) as i32,
            (friendly_sum_y / friendly_weight_sum) as i32,
        );
        let escape_pos = choose_detonator_escape_point(
            world,
            terrain,
            &DetonatorEscapeQuery {
                det_pos: det.position,
                friendly_center,
                enemy_pos: nearest_enemy.map(|(_, pos)| pos),
                strike_target: strike_pocket.map(|p| p.pos),
                blast_radius: blast,
                friendly_positions: &nearby_friendly_positions,
                safe_clearance,
                blocked_dir,
                stuck_count,
            },
        );
        if let Some(pkt) = encoder.encode_movement(bot_net_id, &[det_id], &[escape_pos], None, None)
        {
            memory
                .detonator_safety_until
                .insert(det_id, tick + check_interval);
            memory
                .detonator_safety_move_until
                .insert(det_id, tick + DETONATOR_SAFETY_MOVE_PROTECT_TICKS);
            memory.detonator_last_safety_move.insert(
                det_id,
                DetonatorSafetyMove {
                    origin: det.position,
                    dest: escape_pos,
                    last_check_pos: det.position,
                    last_check_tick: tick,
                    stuck_count,
                },
            );
            if !enemy_in_threat_range && !is_wounded {
                proactive_safety_issued += 1;
            }
            out.push(pkt);
        }
    }

    out
}

fn choose_detonator_escape_point<W: BotWorldView + ?Sized>(
    world: &W,
    terrain: &TerrainGrid,
    query: &DetonatorEscapeQuery<'_>,
) -> (i32, i32) {
    let &DetonatorEscapeQuery {
        det_pos,
        friendly_center,
        enemy_pos,
        strike_target,
        blast_radius,
        friendly_positions,
        safe_clearance,
        blocked_dir,
        stuck_count,
    } = query;
    let (map_w, map_h) = world.map_cells();
    let min_bound = WORLD_UNITS_PER_CELL;
    let max_x = ((map_w - 1).max(1) * WORLD_UNITS_PER_CELL).max(min_bound);
    let max_y = ((map_h - 1).max(1) * WORLD_UNITS_PER_CELL).max(min_bound);
    let clamp_to_map = |pt: (i32, i32)| -> (i32, i32) {
        (pt.0.clamp(min_bound, max_x), pt.1.clamp(min_bound, max_y))
    };

    let step = safe_clearance.max(6 * WORLD_UNITS_PER_CELL);
    let mut candidates: Vec<(i32, i32)> = Vec::with_capacity(if stuck_count > 0 { 34 } else { 26 });

    if let Some(sp) = strike_target {
        let sx = sp.0 - det_pos.0;
        let sy = sp.1 - det_pos.1;
        let slen = distance2d(sx, sy).max(1);
        for flk in [6 * WORLD_UNITS_PER_CELL, 8 * WORLD_UNITS_PER_CELL + 256] {
            let fx = ((i64::from(sx) * i64::from(flk)) / i64::from(slen)) as i32;
            let fy = ((i64::from(sy) * i64::from(flk)) / i64::from(slen)) as i32;
            let lx = -fy;
            let ly = fx;
            for &(dx, dy) in &[
                ((fx * 6 + lx * 8) / 10, (fy * 6 + ly * 8) / 10),
                ((fx * 6 - lx * 8) / 10, (fy * 6 - ly * 8) / 10),
                ((fx * 8 + lx * 6) / 10, (fy * 8 + ly * 6) / 10),
                ((fx * 8 - lx * 6) / 10, (fy * 8 - ly * 6) / 10),
                (lx, ly),
                (-lx, -ly),
            ] {
                candidates.push(clamp_to_map((
                    det_pos.0.saturating_add(dx),
                    det_pos.1.saturating_add(dy),
                )));
            }
        }
    }

    let ax = det_pos.0 - friendly_center.0;
    let ay = det_pos.1 - friendly_center.1;
    let (ux, uy) = if ax != 0 || ay != 0 {
        let len = distance2d(ax, ay).max(1);
        (
            ((i64::from(ax) * i64::from(step)) / i64::from(len)) as i32,
            ((i64::from(ay) * i64::from(step)) / i64::from(len)) as i32,
        )
    } else if let Some(ep) = enemy_pos {
        let ex = ep.0 - det_pos.0;
        let ey = ep.1 - det_pos.1;
        let len = distance2d(ex, ey).max(1);
        if ex != 0 || ey != 0 {
            (
                ((-i64::from(ey) * i64::from(step)) / i64::from(len)) as i32,
                ((i64::from(ex) * i64::from(step)) / i64::from(len)) as i32,
            )
        } else {
            (step, 0)
        }
    } else {
        (step, 0)
    };
    let px = -uy;
    let py = ux;

    for &(dx, dy) in &[
        (ux, uy),
        ((ux * 7 + px * 7) / 10, (uy * 7 + py * 7) / 10),
        ((ux * 7 - px * 7) / 10, (uy * 7 - py * 7) / 10),
        (px, py),
        (-px, -py),
        (step, 0),
        (-step, 0),
        (0, step),
        (0, -step),
        ((step * 7) / 10, (step * 7) / 10),
        ((step * 7) / 10, -(step * 7) / 10),
        (-(step * 7) / 10, (step * 7) / 10),
        (-(step * 7) / 10, -(step * 7) / 10),
    ] {
        candidates.push(clamp_to_map((
            det_pos.0.saturating_add(dx),
            det_pos.1.saturating_add(dy),
        )));
    }
    if stuck_count > 0 {
        let half = (step / 2).max(3 * WORLD_UNITS_PER_CELL);
        for &(dx, dy) in &[
            (half, 0),
            (-half, 0),
            (0, half),
            (0, -half),
            ((half * 7) / 10, (half * 7) / 10),
            ((half * 7) / 10, -(half * 7) / 10),
            (-(half * 7) / 10, (half * 7) / 10),
            (-(half * 7) / 10, -(half * 7) / 10),
        ] {
            candidates.push(clamp_to_map((
                det_pos.0.saturating_add(dx),
                det_pos.1.saturating_add(dy),
            )));
        }
    }

    let mut best: Option<(i64, (i32, i32))> = None;
    let cur_enemy_dist = enemy_pos.map(|ep| distance2d(ep.0 - det_pos.0, ep.1 - det_pos.1));
    let has_cells = world.has_terrain_cells();
    let blocked_len = blocked_dir
        .map(|(bx, by)| distance2d(bx, by).max(1))
        .unwrap_or(1);

    for cand in candidates {
        let seg_dx = cand.0 - det_pos.0;
        let seg_dy = cand.1 - det_pos.1;
        let seg_len = distance2d(seg_dx, seg_dy);
        if seg_len < WORLD_UNITS_PER_CELL {
            continue;
        }

        let mut walk_score = 0i64;
        let mut media_score = 0i64;
        let mut prev_z = terrain.tile_at_world(det_pos.0, det_pos.1).mean_z;
        for sample in 1..=4 {
            let sx = det_pos.0 + (seg_dx * sample) / 4;
            let sy = det_pos.1 + (seg_dy * sample) / 4;
            let tile = terrain.tile_at_world(sx, sy);
            let cell_passable = if has_cells {
                let cell =
                    world.sample_cell_terrain(sx / WORLD_UNITS_PER_CELL, sy / WORLD_UNITS_PER_CELL);
                cell.walkable_halves > 0 && !cell.killed
            } else {
                true
            };
            if !tile.is_walkable() || !cell_passable {
                walk_score -= if sample == 4 { 50_000 } else { 18_000 };
            }
            match tile.media {
                MediaDepth::Dry => {
                    if sample == 4 {
                        media_score += 800;
                    }
                }
                MediaDepth::Shallow => {
                    if sample == 4 {
                        media_score -= 500;
                    }
                }
                MediaDepth::Deep => {
                    media_score -= if sample == 4 { 20_000 } else { 12_000 };
                }
            }
            if (tile.mean_z - prev_z).abs() > DETONATOR_SAFETY_STEEP_Z_STEP_WU {
                walk_score -= 10_000;
            }
            prev_z = tile.mean_z;
        }

        let min_friendly_dist = friendly_positions
            .iter()
            .map(|&fp| distance2d(cand.0 - fp.0, cand.1 - fp.1))
            .min()
            .unwrap_or(step);
        let flank_safe_min =
            (blast_radius + WORLD_UNITS_PER_CELL + 256).max(4 * WORLD_UNITS_PER_CELL + 256);
        let clear_bonus = if strike_target.is_some() {
            if min_friendly_dist >= flank_safe_min {
                12_000i64
            } else {
                i64::from(min_friendly_dist) * 3 - 8_000
            }
        } else if min_friendly_dist >= safe_clearance {
            10_000i64
                + i64::from(min_friendly_dist.min(safe_clearance + 3 * WORLD_UNITS_PER_CELL)) * 2
        } else {
            i64::from(min_friendly_dist) * 3 - 8_000
        };

        let mut closer_penalty = 0i64;
        let mut corridor_block_penalty = 0i64;
        let seg_len_sq =
            i64::from(seg_dx) * i64::from(seg_dx) + i64::from(seg_dy) * i64::from(seg_dy);
        for &fp in friendly_positions {
            let fx = fp.0 - det_pos.0;
            let fy = fp.1 - det_pos.1;
            let d_now = distance2d(fx, fy);
            let d_cand = distance2d(cand.0 - fp.0, cand.1 - fp.1);
            let min_req = if strike_target.is_some() {
                flank_safe_min
            } else {
                safe_clearance
            };
            if d_cand < d_now && d_cand < min_req {
                closer_penalty += i64::from(min_req - d_cand) * 2;
            }
            let dot = i64::from(fx) * i64::from(seg_dx) + i64::from(fy) * i64::from(seg_dy);
            if dot > 0 && dot < seg_len_sq {
                let perp = point_to_segment_distance(fp, det_pos, cand);
                if d_now <= (WORLD_UNITS_PER_CELL * 3) / 2 && perp <= (WORLD_UNITS_PER_CELL * 3) / 4
                {
                    corridor_block_penalty += 12_000;
                } else if perp <= WORLD_UNITS_PER_CELL {
                    corridor_block_penalty += 2_500;
                }
            }
        }

        let stuck_dir_penalty = if let Some((bx, by)) = blocked_dir {
            let dot = i64::from(seg_dx) * i64::from(bx) + i64::from(seg_dy) * i64::from(by);
            if dot > 0 {
                let denom = (i64::from(seg_len) * i64::from(blocked_len)).max(1);
                let align_pct = (dot * 100) / denom;
                let weight = 180i64 * i64::from(stuck_count.min(3));
                align_pct * weight
            } else {
                0
            }
        } else {
            0
        };

        let center_dist = if strike_target.is_some() {
            0
        } else {
            distance2d(cand.0 - friendly_center.0, cand.1 - friendly_center.1)
        };
        let flank_bias = if let Some(sp) = strike_target {
            let cand_sd = distance2d(sp.0 - cand.0, sp.1 - cand.1);
            4_000i64 - i64::from(cand_sd) * 4
        } else if let (Some(ep), Some(cur_ed)) = (enemy_pos, cur_enemy_dist) {
            let cand_enemy_dist = distance2d(ep.0 - cand.0, ep.1 - cand.1);
            if cand_enemy_dist <= cur_ed + 2 * WORLD_UNITS_PER_CELL {
                600i64
            } else {
                0
            }
        } else {
            0
        };

        let score = walk_score + media_score + clear_bonus + i64::from(center_dist) + flank_bias
            - closer_penalty
            - corridor_block_penalty
            - stuck_dir_penalty;
        if best.is_none_or(|(b, _)| score > b) {
            best = Some((score, cand));
        }
    }

    best.map_or_else(
        || clamp_to_map(radial_step_away(det_pos, friendly_center, step)),
        |(_, pos)| pos,
    )
}
