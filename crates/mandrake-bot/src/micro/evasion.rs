use mandrake_rec::{CommandPacket, WORLD_UNITS_PER_CELL};
use mandrake_sim::engine_move::distance2d;

use super::kiting::explosive_carrier_blast_radius;
use super::{
    DETONATOR_EVADE_RADIUS_WU, ENGAGED_MELEE_RANGE_WU, EVASION_COOLDOWN_TICKS,
    EVASION_MOVE_PROTECT_TICKS, FAST_UNDODGEABLE_LINEAR_SPEED_WU, MicroTickCtx,
    SCATTER_EVASION_COOLDOWN_TICKS,
};
use crate::commands::{FORMATION_LOOSE_LINE, GENERAL_SCATTER};
use crate::roles::UnitRole;
use crate::strategy::WorldSnapshot;
use crate::terrain::{MediaDepth, TerrainGrid};
use crate::world::{BotCommandEncoder, BotWorldView, ProjectileFlightView, unit_centerpoint};

struct JukeQuery<'a> {
    origin: (i32, i32),
    velocity: (i32, i32),
    impact: (i32, i32),
    is_explosive: bool,
    step_wu: i32,
    threatened_indices: &'a [usize],
}

#[derive(Debug, Clone, Copy)]
pub(super) struct FlightHazard {
    pub(super) key: i32,
    pub(super) start: (i32, i32),
    pub(super) low_corridor_start: (i32, i32),
    pub(super) impact: (i32, i32),
    pub(super) velocity: (i32, i32),
    pub(super) radius: i32,
    pub(super) corridor_radius: i32,
    pub(super) countdown: i32,
    pub(super) is_explosive: bool,
    pub(super) is_stationary_explosive: bool,
    pub(super) enemy_owned: bool,
}

pub(super) fn point_in_any_hazard(pos: (i32, i32), hazards: &[FlightHazard]) -> bool {
    hazards.iter().any(|fh| {
        distance2d(pos.0 - fh.impact.0, pos.1 - fh.impact.1) <= fh.radius
            || (fh.corridor_radius > 0
                && point_to_segment_distance(pos, fh.low_corridor_start, fh.impact)
                    <= fh.corridor_radius)
    })
}

pub(super) fn segment_hits_any_hazard(
    a: (i32, i32),
    b: (i32, i32),
    hazards: &[FlightHazard],
) -> bool {
    hazards
        .iter()
        .any(|fh| point_to_segment_distance(fh.impact, a, b) <= fh.radius)
}

pub(super) fn handle_hazard_evasion<W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized>(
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
        focus_pos,
        terrain,
        roles,
        snapshot,
        rng,
        memory,
        ..
    } = ctx;
    let (tick, bot_net_id, bot_team, focus_pos) = (*tick, *bot_net_id, *bot_team, *focus_pos);
    let (world, encoder, params, terrain, snapshot) =
        (*world, *encoder, *params, *terrain, *snapshot);

    if budget_left == 0 {
        return Vec::new();
    }
    let mut point_hazards: Vec<((i32, i32), i32)> = Vec::new();
    let mut flight_hazards: Vec<FlightHazard> = Vec::new();

    if params.juke_chance_pct > 0 {
        for idx in 0..world.unit_count() {
            let Some(u) = world.unit(idx) else {
                continue;
            };
            if u.is_enemy_perceivable(world, bot_team) {
                let profile = roles.unit_profile(world, idx);
                if profile.role == UnitRole::Detonator {
                    point_hazards.push((u.position, DETONATOR_EVADE_RADIUS_WU));
                } else if let Some(action) = world.scavenged_item_action(idx) {
                    let blast_radius_wu = explosive_carrier_blast_radius(action);
                    if blast_radius_wu > 0 {
                        point_hazards.push((
                            u.position,
                            (blast_radius_wu + 2 * WORLD_UNITS_PER_CELL)
                                .max(DETONATOR_EVADE_RADIUS_WU),
                        ));
                    }
                }
            } else if u.is_friendly_or_allied_present(world, bot_team)
                && u.health < u.max_health
                && !memory.is_unit_held_for_wight_pop(u.id)
            {
                let profile = roles.unit_profile(world, idx);
                if profile.role == UnitRole::Detonator {
                    point_hazards.push((
                        u.position,
                        (profile.blast_radius + 2 * WORLD_UNITS_PER_CELL)
                            .max(DETONATOR_EVADE_RADIUS_WU),
                    ));
                }
            }
        }

        let min_flight_age = params.reaction_delay_ticks.max(0) as u32;
        for idx in 0..world.flight_count() {
            let Some(proj) = world.flight(idx) else {
                continue;
            };
            let Some(mut fh) = inspect_flight_hazard(world, &proj) else {
                continue;
            };
            if !fh.is_stationary_explosive {
                let first_seen = memory
                    .first_seen_flight_tick
                    .get(&proj.tracking_key)
                    .copied()
                    .unwrap_or(tick);
                if tick.saturating_sub(first_seen) < min_flight_age {
                    continue;
                }
            }
            fh.key = proj.tracking_key;
            fh.enemy_owned = proj
                .owner_team
                .is_some_and(|t| t != bot_team && !world.teams_are_allied(bot_team, t));
            flight_hazards.push(fh);
        }
    }

    if point_hazards.is_empty() && flight_hazards.is_empty() {
        return Vec::new();
    }

    let pickable_items = if flight_hazards.iter().any(|fh| fh.is_stationary_explosive) {
        world.pickable_items()
    } else {
        Vec::new()
    };

    let friendly_non_detonators = snapshot
        .friendly_vanguard
        .iter()
        .chain(snapshot.friendly_ranged.iter())
        .chain(snapshot.friendly_artillery.iter())
        .chain(snapshot.friendly_healers.iter())
        .chain(snapshot.friendly_vips.iter())
        .copied();

    let mut threatened_by_flight: Vec<usize> = Vec::new();
    let mut primary_flight: Option<FlightHazard> = None;
    let mut threatened_by_point: Vec<usize> = Vec::new();
    let mut primary_point_pos = (0, 0);

    for f_idx in friendly_non_detonators {
        let Some(u) = world.unit(f_idx) else {
            continue;
        };
        let id = u.id;
        if !memory.is_unit_held_for_wight_pop(u.id)
            && distance2d(u.position.0 - focus_pos.0, u.position.1 - focus_pos.1)
                > params.attention_radius_wu
        {
            continue;
        }
        if tick < memory.evasion_until.get(&id).copied().unwrap_or(0) {
            continue;
        }
        let locked_in_swordfight = u.in_melee_swing
            && snapshot.enemy_points.iter().any(|&(ep, _)| {
                distance2d(ep.0 - u.position.0, ep.1 - u.position.1)
                    <= WORLD_UNITS_PER_CELL + (WORLD_UNITS_PER_CELL * 3) / 4
            });
        let engaged_melee = snapshot.friendly_vanguard.contains(&f_idx)
            && (u.in_melee_swing
                || snapshot.enemy_points.iter().any(|&(ep, _)| {
                    distance2d(ep.0 - u.position.0, ep.1 - u.position.1) <= ENGAGED_MELEE_RANGE_WU
                }));

        let mut hit_flight = None;
        for fh in &flight_hazards {
            if (u.in_melee_swing || locked_in_swordfight) && !fh.is_explosive {
                continue;
            }
            if engaged_melee && fh.is_explosive {
                continue;
            }
            if fh.is_stationary_explosive && fh.countdown <= 0 && !fh.enemy_owned {
                if memory.is_unit_picking_up_near(id, fh.impact, tick) {
                    continue;
                }
                let is_harmless_pickable = pickable_items.iter().any(|item| {
                    distance2d(item.position.0 - fh.impact.0, item.position.1 - fh.impact.1)
                        <= WORLD_UNITS_PER_CELL / 2
                        && world.can_unit_pick_up(f_idx, item)
                });
                if is_harmless_pickable {
                    continue;
                }
            }
            let in_impact =
                distance2d(u.position.0 - fh.impact.0, u.position.1 - fh.impact.1) <= fh.radius;
            let in_corridor = fh.corridor_radius > 0
                && point_to_segment_distance(u.position, fh.low_corridor_start, fh.impact)
                    <= fh.corridor_radius;
            if in_impact || in_corridor {
                let will_juke = if params.juke_chance_pct >= 100 || fh.is_stationary_explosive {
                    true
                } else {
                    *memory
                        .flight_juke_rolls
                        .entry((id, fh.key))
                        .or_insert_with(|| rng.next_range(0, 100) < params.juke_chance_pct)
                };
                if will_juke {
                    hit_flight = Some(*fh);
                    break;
                }
            }
        }

        if let Some(fh) = hit_flight {
            if primary_flight.is_none() {
                primary_flight = Some(fh);
            }
            threatened_by_flight.push(f_idx);
            continue;
        }

        for &(hpos, hrad) in &point_hazards {
            if distance2d(u.position.0 - hpos.0, u.position.1 - hpos.1) <= hrad {
                if threatened_by_point.is_empty() {
                    primary_point_pos = hpos;
                }
                threatened_by_point.push(f_idx);
                break;
            }
        }
    }

    if let Some(fh) = primary_flight
        && !threatened_by_flight.is_empty()
    {
        let ids: Vec<u16> = threatened_by_flight
            .iter()
            .filter_map(|&idx| world.unit(idx).map(|u| u.id))
            .collect();

        if fh.is_explosive && ids.len() >= 3 {
            if let Some(pkt) = encoder.encode_general(bot_net_id, GENERAL_SCATTER, &ids) {
                for &id in &ids {
                    memory
                        .evasion_until
                        .insert(id, tick + SCATTER_EVASION_COOLDOWN_TICKS);
                    memory
                        .evasion_move_until
                        .insert(id, tick + EVASION_MOVE_PROTECT_TICKS);
                }
                return vec![pkt];
            }
        } else if fh.velocity.0 != 0 || fh.velocity.1 != 0 {
            let group_center = unit_centerpoint(world, &threatened_by_flight);
            let Some(juke_dest) = choose_perpendicular_juke_point(
                world,
                terrain,
                snapshot,
                &JukeQuery {
                    origin: group_center,
                    velocity: fh.velocity,
                    impact: fh.impact,
                    is_explosive: fh.is_explosive,
                    step_wu: params.juke_step_wu,
                    threatened_indices: &threatened_by_flight,
                },
            ) else {
                return Vec::new();
            };
            let form = (ids.len() >= 2).then_some(FORMATION_LOOSE_LINE);
            if let Some(pkt) = encoder.encode_movement(bot_net_id, &ids, &[juke_dest], form, None) {
                for &id in &ids {
                    memory
                        .evasion_until
                        .insert(id, tick + EVASION_COOLDOWN_TICKS);
                    memory
                        .evasion_move_until
                        .insert(id, tick + EVASION_MOVE_PROTECT_TICKS);
                }
                return vec![pkt];
            }
        } else if fh.is_stationary_explosive {
            let group_center = unit_centerpoint(world, &threatened_by_flight);
            let step = params.juke_step_wu.max(fh.radius + WORLD_UNITS_PER_CELL);
            let escape = radial_step_away(group_center, fh.impact, step);
            let form = (ids.len() >= 2).then_some(FORMATION_LOOSE_LINE);
            if let Some(pkt) = encoder.encode_movement(bot_net_id, &ids, &[escape], form, None) {
                for &id in &ids {
                    memory
                        .evasion_until
                        .insert(id, tick + EVASION_COOLDOWN_TICKS);
                    memory
                        .evasion_move_until
                        .insert(id, tick + EVASION_MOVE_PROTECT_TICKS);
                }
                return vec![pkt];
            }
        } else if ids.len() >= 2 {
            if let Some(pkt) = encoder.encode_general(bot_net_id, GENERAL_SCATTER, &ids) {
                for &id in &ids {
                    memory
                        .evasion_until
                        .insert(id, tick + SCATTER_EVASION_COOLDOWN_TICKS);
                    memory
                        .evasion_move_until
                        .insert(id, tick + EVASION_MOVE_PROTECT_TICKS);
                }
                return vec![pkt];
            }
        } else if let Some(u0) = world.unit(threatened_by_flight[0]) {
            let fallback = radial_step_away(u0.position, fh.impact, params.juke_step_wu);
            if let Some(pkt) = encoder.encode_movement(bot_net_id, &ids, &[fallback], None, None) {
                for &id in &ids {
                    memory
                        .evasion_until
                        .insert(id, tick + EVASION_COOLDOWN_TICKS);
                    memory
                        .evasion_move_until
                        .insert(id, tick + EVASION_MOVE_PROTECT_TICKS);
                }
                return vec![pkt];
            }
        }
    }

    if !threatened_by_point.is_empty() {
        let ids: Vec<u16> = threatened_by_point
            .iter()
            .filter_map(|&idx| world.unit(idx).map(|u| u.id))
            .collect();

        if ids.len() >= 2 {
            if let Some(pkt) = encoder.encode_general(bot_net_id, GENERAL_SCATTER, &ids) {
                for &id in &ids {
                    memory
                        .evasion_until
                        .insert(id, tick + SCATTER_EVASION_COOLDOWN_TICKS);
                    memory
                        .evasion_move_until
                        .insert(id, tick + EVASION_MOVE_PROTECT_TICKS);
                }
                return vec![pkt];
            }
        } else if let Some(u0) = world.unit(threatened_by_point[0]) {
            let fallback =
                radial_step_away(u0.position, primary_point_pos, 4 * WORLD_UNITS_PER_CELL);
            if let Some(pkt) = encoder.encode_movement(bot_net_id, &ids, &[fallback], None, None) {
                for &id in &ids {
                    memory
                        .evasion_until
                        .insert(id, tick + EVASION_COOLDOWN_TICKS);
                    memory
                        .evasion_move_until
                        .insert(id, tick + EVASION_MOVE_PROTECT_TICKS);
                }
                return vec![pkt];
            }
        }
    }

    Vec::new()
}

fn choose_perpendicular_juke_point<W: BotWorldView + ?Sized>(
    world: &W,
    terrain: &TerrainGrid,
    snapshot: &WorldSnapshot,
    query: &JukeQuery<'_>,
) -> Option<(i32, i32)> {
    let &JukeQuery {
        origin,
        velocity,
        impact,
        is_explosive,
        step_wu,
        threatened_indices,
    } = query;
    let step = step_wu.max(2 * WORLD_UNITS_PER_CELL);
    let vlen = distance2d(velocity.0, velocity.1).max(1);
    let perp_x = ((-i64::from(velocity.1) * i64::from(step)) / i64::from(vlen)) as i32;
    let perp_y = ((i64::from(velocity.0) * i64::from(step)) / i64::from(vlen)) as i32;

    let left = (origin.0 + perp_x, origin.1 + perp_y);
    let right = (origin.0 - perp_x, origin.1 - perp_y);
    let away = radial_step_away(origin, impact, step);
    let away_dx = away.0 - origin.0;
    let away_dy = away.1 - origin.1;
    let diag_left = (
        origin.0 + ((away_dx + perp_x) * 7) / 10,
        origin.1 + ((away_dy + perp_y) * 7) / 10,
    );
    let diag_right = (
        origin.0 + ((away_dx - perp_x) * 7) / 10,
        origin.1 + ((away_dy - perp_y) * 7) / 10,
    );

    let cur_dist_impact = distance2d(origin.0 - impact.0, origin.1 - impact.1);
    let threatened_positions: Vec<(i32, i32)> = threatened_indices
        .iter()
        .filter_map(|&idx| world.unit(idx).map(|u| u.position))
        .collect();

    let pick_best = |candidates: &[(i32, i32)]| -> Option<(i32, i32)> {
        let mut best: Option<(i64, (i32, i32))> = None;
        for &cand in candidates {
            let cand_dist_impact = distance2d(cand.0 - impact.0, cand.1 - impact.1);
            if is_explosive && cand_dist_impact <= cur_dist_impact {
                continue;
            }
            let tile = terrain.tile_at_world(cand.0, cand.1);
            if is_explosive && (!tile.is_walkable() || tile.media == MediaDepth::Deep) {
                continue;
            }
            let walk_score = if tile.is_walkable() { 0i64 } else { -20_000 };
            let media_score = match tile.media {
                MediaDepth::Dry => 600i64,
                MediaDepth::Shallow => -600,
                MediaDepth::Deep => -10_000,
            };
            let path_clip_penalty = if is_explosive
                && cur_dist_impact > 0
                && point_to_segment_distance(impact, origin, cand)
                    < cur_dist_impact.saturating_sub(WORLD_UNITS_PER_CELL / 4)
            {
                10_000i64
            } else {
                0
            };
            let mut ally_crowd_penalty = 0i64;
            for &(fpos, fval) in &snapshot.friendly_points {
                if threatened_positions.contains(&fpos) {
                    continue;
                }
                let d = distance2d(cand.0 - fpos.0, cand.1 - fpos.1);
                if d < 3 * WORLD_UNITS_PER_CELL {
                    ally_crowd_penalty += i64::from(fval) / 2;
                }
            }
            let score = walk_score + media_score + i64::from(cand_dist_impact)
                - path_clip_penalty
                - ally_crowd_penalty;
            if best.is_none_or(|(b, _)| score > b) {
                best = Some((score, cand));
            }
        }
        best.map(|(_, pos)| pos)
    };

    if let Some(pos) = pick_best(&[left, right]) {
        return Some(pos);
    }
    if is_explosive {
        return pick_best(&[away, diag_left, diag_right]);
    }
    None
}

pub(super) fn radial_step_away(pos: (i32, i32), hazard: (i32, i32), step_wu: i32) -> (i32, i32) {
    let dx = pos.0 - hazard.0;
    let dy = pos.1 - hazard.1;
    let len = distance2d(dx, dy).max(1);
    let dist = step_wu.max(2 * WORLD_UNITS_PER_CELL);
    if dx == 0 && dy == 0 {
        (pos.0 + dist, pos.1)
    } else {
        (
            pos.0 + ((i64::from(dx) * i64::from(dist)) / i64::from(len)) as i32,
            pos.1 + ((i64::from(dy) * i64::from(dist)) / i64::from(len)) as i32,
        )
    }
}

pub(super) fn point_to_segment_distance(p: (i32, i32), a: (i32, i32), b: (i32, i32)) -> i32 {
    let abx = i64::from(b.0 - a.0);
    let aby = i64::from(b.1 - a.1);
    let len_sq = abx * abx + aby * aby;
    if len_sq <= 0 {
        return distance2d(p.0 - a.0, p.1 - a.1);
    }
    let apx = i64::from(p.0 - a.0);
    let apy = i64::from(p.1 - a.1);
    let dot = (apx * abx + apy * aby).clamp(0, len_sq);
    let proj_x = a.0 + ((abx * dot) / len_sq) as i32;
    let proj_y = a.1 + ((aby * dot) / len_sq) as i32;
    distance2d(p.0 - proj_x, p.1 - proj_y)
}

pub(super) fn inspect_flight_hazard<W: BotWorldView + ?Sized>(
    world: &W,
    proj: &ProjectileFlightView,
) -> Option<FlightHazard> {
    let (danger_radius, corridor_radius, is_explosive) =
        if let Some(blast) = proj.explosive_blast_radius {
            if proj.media_extinguished && world.is_point_wet_for_explosives(proj.position) {
                return None;
            }
            let rad = blast.max(2 * WORLD_UNITS_PER_CELL) + WORLD_UNITS_PER_CELL;
            (rad, blast.max(2 * WORLD_UNITS_PER_CELL), true)
        } else if proj.is_high_damage_linear {
            let rad = WORLD_UNITS_PER_CELL + (WORLD_UNITS_PER_CELL / 2);
            (rad, WORLD_UNITS_PER_CELL + 128, false)
        } else {
            return None;
        };

    let (vx, vy, mut vz) = proj.velocity;
    let stationary = vx == 0 && vy == 0 && vz == 0;
    if !is_explosive && distance2d(vx, vy) >= FAST_UNDODGEABLE_LINEAR_SPEED_WU {
        return None;
    }
    if proj.at_rest || stationary {
        if !is_explosive && proj.countdown <= 0 {
            return None;
        }
        let start = proj.position;
        return Some(FlightHazard {
            key: 0,
            start,
            low_corridor_start: start,
            impact: start,
            velocity: (0, 0),
            radius: danger_radius,
            corridor_radius: 0,
            countdown: proj.countdown,
            is_explosive,
            is_stationary_explosive: is_explosive,
            enemy_owned: false,
        });
    }

    let start = proj.position;
    let mut x = start.0;
    let mut y = start.1;
    let mut z = proj.z;
    let gravity = if proj.gravity == 0 { -2 } else { proj.gravity };
    let mut low_corridor_start: Option<(i32, i32)> = None;
    if z - world.sample_ground_z(start) <= 260 {
        low_corridor_start = Some(start);
    }

    let mut hit_ground = false;
    for _ in 0..50 {
        x = x.saturating_add(vx);
        y = y.saturating_add(vy);
        vz = vz.saturating_add(gravity);
        z = z.saturating_add(vz);
        let gz = world.sample_ground_z((x, y));
        if low_corridor_start.is_none() && z - gz <= 260 {
            low_corridor_start = Some((x, y));
        }
        if z <= gz {
            hit_ground = true;
            break;
        }
    }

    if is_explosive && hit_ground && (vx != 0 || vy != 0) {
        let mut rvx = vx;
        let mut rvy = vy;
        let roll_ticks = if proj.countdown > 0 {
            proj.countdown.min(24)
        } else {
            8
        };
        for _ in 0..roll_ticks {
            rvx = (rvx * 7) / 8;
            rvy = (rvy * 7) / 8;
            if rvx == 0 && rvy == 0 {
                break;
            }
            x = x.saturating_add(rvx);
            y = y.saturating_add(rvy);
            if proj.media_extinguished && world.is_point_wet_for_explosives((x, y)) {
                break;
            }
        }
    }

    let impact = (x, y);
    Some(FlightHazard {
        key: 0,
        start,
        low_corridor_start: low_corridor_start.unwrap_or(impact),
        impact,
        velocity: (vx, vy),
        radius: danger_radius,
        corridor_radius,
        countdown: proj.countdown,
        is_explosive,
        is_stationary_explosive: false,
        enemy_owned: false,
    })
}
