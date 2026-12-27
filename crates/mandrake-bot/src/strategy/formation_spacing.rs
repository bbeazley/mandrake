use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_sim::engine_move::distance2d;

use super::allocator::AssignedSquadTask;
use super::snapshot::nearest_enemy_position;
use super::tasks::{SquadSlot, SquadTaskKind};
use super::{MAX_ADVANCE_STEP_WU, SquadOrderMemory, StrategicPlan};
use crate::commands::{
    FORMATION_LONG_LINE, FORMATION_LOOSE_LINE, FORMATION_SHORT_LINE, FORMATION_STAGGERED_LINE,
};
use crate::params::BotParams;
use crate::roles::{RoleCache, UnitRole};
use crate::strategy::WorldSnapshot;
use crate::terrain::{InfluenceGrid, MediaDepth, TerrainGrid};
use crate::world::BotWorldView;

pub(super) struct GoalSeparationSpec<'a> {
    pub goal: (i32, i32),
    pub anchor: (i32, i32),
    pub threat: (i32, i32),
    pub avoid: &'a [(i32, i32)],
    pub min_sep_wu: i32,
    pub preferred_lateral_sign: i32,
    pub forbid_deep_media: bool,
}

pub(super) struct DetonatorGoalSpec<'a> {
    pub front_anchor: (i32, i32),
    pub threat_pos: (i32, i32),
    pub friendly_anchors: &'a [(i32, i32)],
    pub hold_detonators: bool,
}

pub(super) fn safe_ranged_standoff_wu(ranged_max_range: i32) -> i32 {
    (ranged_max_range + 3 * WORLD_UNITS_PER_CELL)
        .clamp(14 * WORLD_UNITS_PER_CELL, 22 * WORLD_UNITS_PER_CELL)
}

pub(super) fn nearest_enemy_ranged_threat(
    snapshot: &WorldSnapshot,
    from: (i32, i32),
) -> Option<((i32, i32), i32, i32)> {
    let mut best: Option<((i32, i32), i32, i32)> = None;
    for &(pos, max_range) in &snapshot.enemy_ranged_units {
        let effective_range = max_range.max(10 * WORLD_UNITS_PER_CELL);
        let dist = distance2d(pos.0 - from.0, pos.1 - from.1);
        if dist <= effective_range + 2 * WORLD_UNITS_PER_CELL
            && best.is_none_or(|(_, bd, _)| dist < bd)
        {
            best = Some((pos, dist, effective_range));
        }
    }
    best
}

pub(super) fn melee_under_ranged_threat(
    snapshot: &WorldSnapshot,
    pos: (i32, i32),
) -> Option<((i32, i32), i32, i32)> {
    if snapshot.our_ranged_value > 0 || snapshot.friendly_vanguard.is_empty() {
        return None;
    }
    nearest_enemy_ranged_threat(snapshot, pos)
}

pub(super) const STALLED_SQUAD_REISSUE_TICKS: u32 = 180;
pub(super) const STALLED_SQUAD_GOAL_TOLERANCE_WU: i32 = 2 * WORLD_UNITS_PER_CELL;

pub(super) fn should_send_squad_move(
    mem: &SquadOrderMemory,
    squad_center: (i32, i32),
    goal: (i32, i32),
    facing: u16,
    unit_count: usize,
    tick: u32,
    hysteresis_wu: i32,
) -> bool {
    let Some(last_goal) = mem.last_goal else {
        return true;
    };
    let shifted = distance2d(goal.0 - last_goal.0, goal.1 - last_goal.1);
    let elapsed = tick.saturating_sub(mem.last_tick);
    if elapsed >= STALLED_SQUAD_REISSUE_TICKS
        && distance2d(squad_center.0 - goal.0, squad_center.1 - goal.1)
            > STALLED_SQUAD_GOAL_TOLERANCE_WU
    {
        return true;
    }
    if unit_count == 1 {
        let single_hysteresis = hysteresis_wu.max(3 * WORLD_UNITS_PER_CELL);
        if shifted >= single_hysteresis.saturating_mul(2) {
            return true;
        }
        if shifted >= single_hysteresis && elapsed >= 45 {
            return true;
        }
        let facing_diff = mandrake_sim::engine_rng::angular_difference(facing, mem.last_facing);
        return facing_diff >= 0x2000 && elapsed >= 60;
    }
    if shifted >= hysteresis_wu {
        return true;
    }
    let facing_diff = mandrake_sim::engine_rng::angular_difference(facing, mem.last_facing);
    if facing_diff >= 0x2000 && elapsed >= 40 {
        return true;
    }
    unit_count > mem.unit_count && elapsed >= 40
}

pub(super) fn record_squad_move(
    mem: &mut SquadOrderMemory,
    goal: (i32, i32),
    facing: u16,
    unit_count: usize,
    tick: u32,
) {
    mem.last_goal = Some(goal);
    mem.last_facing = facing;
    mem.last_tick = tick;
    mem.unit_count = unit_count;
}

pub(super) fn is_melee_locked_in_close_combat<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    idx: usize,
    urgent_ring_goal: Option<((i32, i32), i32)>,
    snapshot: &WorldSnapshot,
    move_goal: (i32, i32),
) -> bool {
    let Some(u) = world.unit(idx) else {
        return false;
    };
    if u.in_melee_swing {
        return true;
    }
    if let Some((ring_pos, ring_radius)) = urgent_ring_goal
        && distance2d(u.position.0 - ring_pos.0, u.position.1 - ring_pos.1)
            > ring_radius + WORLD_UNITS_PER_CELL
    {
        return false;
    }
    if u.has_target_order
        && let Some(t) = u.target_slot
        && let Some(tm) = world.unit(t)
        && distance2d(tm.position.0 - u.position.0, tm.position.1 - u.position.1)
            <= 2 * WORLD_UNITS_PER_CELL
    {
        return true;
    }
    let profile = roles.unit_profile(world, idx);
    let threat_range = if profile.base_speed <= 35 {
        5 * WORLD_UNITS_PER_CELL
    } else {
        4 * WORLD_UNITS_PER_CELL
    };
    let goal_dist = distance2d(move_goal.0 - u.position.0, move_goal.1 - u.position.1);
    if goal_dist > WORLD_UNITS_PER_CELL / 2 {
        let gx = i64::from(move_goal.0 - u.position.0);
        let gy = i64::from(move_goal.1 - u.position.1);
        for &(epos, _) in &snapshot.enemy_points {
            if distance2d(epos.0 - u.position.0, epos.1 - u.position.1) <= threat_range {
                let ex = i64::from(epos.0 - u.position.0);
                let ey = i64::from(epos.1 - u.position.1);
                if ex * gx + ey * gy <= 0 {
                    return true;
                }
            }
        }
    }
    false
}

pub(super) fn partition_stretched_vanguard<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    free_indices: &[usize],
    snapshot: &WorldSnapshot,
    terrain: &TerrainGrid,
    influence: &InfluenceGrid,
    threat_pos: (i32, i32),
) -> Option<(Vec<usize>, (i32, i32))> {
    const PACE_LEAD_TRIGGER_WU: i32 = 2 * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2;
    const PACE_LEAD_PULL_WU: i32 = 2 * WORLD_UNITS_PER_CELL;
    const PACE_MIN_ENEMY_DIST_WU: i32 = 2 * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2;
    const PACE_RALLY_AHEAD_WU: i32 = WORLD_UNITS_PER_CELL / 2;
    const RANGED_GAP_TRIGGER_WU: i32 = 10 * WORLD_UNITS_PER_CELL;
    const RANGED_GAP_MIN_ENEMY_DIST_WU: i32 = 3 * WORLD_UNITS_PER_CELL;
    const RANGED_STAGING_AHEAD_WU: i32 = 6 * WORLD_UNITS_PER_CELL;

    let mut units: Vec<(usize, (i32, i32), i32)> = Vec::with_capacity(free_indices.len());
    for &idx in free_indices {
        if let Some(u) = world.unit(idx) {
            let speed = roles.unit_profile(world, idx).base_speed;
            units.push((idx, u.position, speed));
        }
    }
    if units.len() < 2 {
        return None;
    }

    let min_speed = units.iter().map(|&(_, _, s)| s).min().unwrap_or(0);
    let max_speed = units.iter().map(|&(_, _, s)| s).max().unwrap_or(0);
    let bulk_center = if max_speed - min_speed >= 4 {
        let slow_thresh = min_speed + (max_speed - min_speed) / 3;
        let mut sx = 0i64;
        let mut sy = 0i64;
        let mut count = 0i64;
        for &(_, pos, speed) in &units {
            if speed <= slow_thresh {
                sx += i64::from(pos.0);
                sy += i64::from(pos.1);
                count += 1;
            }
        }
        if count > 0 {
            ((sx / count) as i32, (sy / count) as i32)
        } else {
            snapshot.army_center
        }
    } else {
        snapshot.army_center
    };

    let adx = threat_pos.0 - bulk_center.0;
    let ady = threat_pos.1 - bulk_center.1;
    let alen = distance2d(adx, ady);
    if alen < 2 * WORLD_UNITS_PER_CELL {
        return None;
    }

    let ranged_axis = if !snapshot.friendly_ranged.is_empty() {
        let mut rx = 0i64;
        let mut ry = 0i64;
        let mut rcount = 0i64;
        for &idx in &snapshot.friendly_ranged {
            if let Some(u) = world.unit(idx)
                && u.alive
            {
                rx += i64::from(u.position.0);
                ry += i64::from(u.position.1);
                rcount += 1;
            }
        }
        if rcount > 0 {
            let rc = ((rx / rcount) as i32, (ry / rcount) as i32);
            let rdx = threat_pos.0 - rc.0;
            let rdy = threat_pos.1 - rc.1;
            let rlen = distance2d(rdx, rdy);
            if rlen > alen && rlen >= 2 * WORLD_UNITS_PER_CELL {
                Some((rc, rdx, rdy, rlen))
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let mut speed_triggered = false;
    let mut ranged_triggered = false;
    let mut paced = Vec::new();
    for &(idx, pos, _) in &units {
        let ux = pos.0 - bulk_center.0;
        let uy = pos.1 - bulk_center.1;
        let proj = ((i64::from(ux) * i64::from(adx) + i64::from(uy) * i64::from(ady))
            / i64::from(alen)) as i32;
        let enemy_dist = nearest_enemy_position(snapshot, pos)
            .map_or(i32::MAX, |ep| distance2d(ep.0 - pos.0, ep.1 - pos.1));

        let mut pull = false;
        if enemy_dist > PACE_MIN_ENEMY_DIST_WU {
            if proj > PACE_LEAD_TRIGGER_WU {
                speed_triggered = true;
            }
            if proj > PACE_LEAD_PULL_WU {
                pull = true;
            }
        }
        if let Some((rc, rdx, rdy, rlen)) = ranged_axis
            && enemy_dist > RANGED_GAP_MIN_ENEMY_DIST_WU
        {
            let rux = pos.0 - rc.0;
            let ruy = pos.1 - rc.1;
            let rproj = ((i64::from(rux) * i64::from(rdx) + i64::from(ruy) * i64::from(rdy))
                / i64::from(rlen)) as i32;
            if rproj > RANGED_GAP_TRIGGER_WU {
                ranged_triggered = true;
                pull = true;
            }
        }
        if pull {
            paced.push(idx);
        }
    }

    if (!speed_triggered && !ranged_triggered) || paced.is_empty() {
        return None;
    }

    let bulk_rally = (
        bulk_center.0
            + ((i64::from(adx) * i64::from(PACE_RALLY_AHEAD_WU)) / i64::from(alen)) as i32,
        bulk_center.1
            + ((i64::from(ady) * i64::from(PACE_RALLY_AHEAD_WU)) / i64::from(alen)) as i32,
    );
    let (anchor_center, raw_rally, rally_offset) = if ranged_triggered
        && let Some((rc, rdx, rdy, rlen)) = ranged_axis
    {
        let ranged_rally = (
            rc.0 + ((i64::from(rdx) * i64::from(RANGED_STAGING_AHEAD_WU)) / i64::from(rlen)) as i32,
            rc.1 + ((i64::from(rdy) * i64::from(RANGED_STAGING_AHEAD_WU)) / i64::from(rlen)) as i32,
        );
        let bulk_to_threat = distance2d(threat_pos.0 - bulk_rally.0, threat_pos.1 - bulk_rally.1);
        let ranged_to_threat =
            distance2d(threat_pos.0 - ranged_rally.0, threat_pos.1 - ranged_rally.1);
        if ranged_to_threat > bulk_to_threat {
            (rc, ranged_rally, RANGED_STAGING_AHEAD_WU)
        } else {
            (bulk_center, bulk_rally, PACE_RALLY_AHEAD_WU)
        }
    } else {
        (bulk_center, bulk_rally, PACE_RALLY_AHEAD_WU)
    };
    let rally_goal = if terrain
        .tile_at_world(raw_rally.0, raw_rally.1)
        .is_walkable()
    {
        raw_rally
    } else {
        terrain.choose_vanguard_anchor(anchor_center, raw_rally, rally_offset, influence)
    };

    Some((paced, rally_goal))
}

pub(super) fn is_overextended_vanguard_unit<W: BotWorldView + ?Sized>(
    world: &W,
    idx: usize,
    snapshot: &WorldSnapshot,
) -> bool {
    const OVEREXTEND_FROM_ARMY_WU: i32 = 9 * WORLD_UNITS_PER_CELL;
    const LOCAL_SUPPORT_RADIUS_WU: i32 = 8 * WORLD_UNITS_PER_CELL;
    const ENEMY_APPROACH_RADIUS_WU: i32 = 14 * WORLD_UNITS_PER_CELL;

    let Some(u) = world.unit(idx) else {
        return false;
    };
    let dist_from_army = distance2d(
        u.position.0 - snapshot.army_center.0,
        u.position.1 - snapshot.army_center.1,
    );
    if dist_from_army <= OVEREXTEND_FROM_ARMY_WU {
        return false;
    }

    let local_friendly_val: i32 = snapshot
        .friendly_points
        .iter()
        .filter(|&&(fpos, _)| {
            distance2d(fpos.0 - u.position.0, fpos.1 - u.position.1) <= LOCAL_SUPPORT_RADIUS_WU
        })
        .map(|&(_, val)| val)
        .fold(0i32, i32::saturating_add);
    if snapshot.our_value <= local_friendly_val.saturating_mul(2) {
        return false;
    }

    snapshot.enemy_clusters.iter().any(|cluster| {
        let unit_to_enemy = distance2d(
            cluster.center.0 - u.position.0,
            cluster.center.1 - u.position.1,
        );
        let army_to_enemy = distance2d(
            cluster.center.0 - snapshot.army_center.0,
            cluster.center.1 - snapshot.army_center.1,
        );
        unit_to_enemy <= ENEMY_APPROACH_RADIUS_WU
            && unit_to_enemy + 4 * WORLD_UNITS_PER_CELL < army_to_enemy
            && cluster.combat_value > local_friendly_val.saturating_mul(2)
    })
}

pub(super) fn enemy_strength_near(
    snapshot: &WorldSnapshot,
    pos: (i32, i32),
    radius_wu: i32,
) -> (i32, usize) {
    let mut val = 0i32;
    let mut count = 0usize;
    for &(epos, eval) in &snapshot.enemy_points {
        if distance2d(epos.0 - pos.0, epos.1 - pos.1) <= radius_wu {
            val = val.saturating_add(eval);
            count += 1;
        }
    }
    (val, count)
}

pub(super) fn unit_ids_combat_value<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    indices: &[usize],
    ids: &[u16],
) -> i32 {
    let mut total = 0i32;
    for &idx in indices {
        if let Some(u) = world.unit(idx)
            && ids.contains(&u.id)
        {
            let profile = roles.unit_profile(world, idx);
            total = total.saturating_add(u.combat_value(&profile));
        }
    }
    total
}

pub(super) fn offset_relative_to_axis(
    anchor: (i32, i32),
    threat: (i32, i32),
    back_wu: i32,
    lateral_wu: i32,
) -> (i32, i32) {
    let bx = anchor.0 - threat.0;
    let by = anchor.1 - threat.1;
    let len = distance2d(bx, by).max(1);
    let back_x = ((i64::from(bx) * i64::from(back_wu)) / i64::from(len)) as i32;
    let back_y = ((i64::from(by) * i64::from(back_wu)) / i64::from(len)) as i32;
    let lat_x = ((-i64::from(by) * i64::from(lateral_wu)) / i64::from(len)) as i32;
    let lat_y = ((i64::from(bx) * i64::from(lateral_wu)) / i64::from(len)) as i32;
    (anchor.0 + back_x + lat_x, anchor.1 + back_y + lat_y)
}

pub(super) fn separate_squad_goal(
    spec: &GoalSeparationSpec<'_>,
    terrain: &TerrainGrid,
) -> (i32, i32) {
    let &GoalSeparationSpec {
        goal,
        anchor,
        threat,
        avoid,
        min_sep_wu,
        preferred_lateral_sign,
        forbid_deep_media,
    } = spec;
    let is_clear = |pt: (i32, i32)| -> bool {
        avoid
            .iter()
            .all(|&a| distance2d(pt.0 - a.0, pt.1 - a.1) >= min_sep_wu)
    };
    let tile_ok = |pt: (i32, i32)| -> bool {
        let tile = terrain.tile_at_world(pt.0, pt.1);
        tile.is_walkable() && (!forbid_deep_media || tile.media != MediaDepth::Deep)
    };
    if is_clear(goal) && tile_ok(goal) {
        return goal;
    }

    let sign = if preferred_lateral_sign < 0 { -1 } else { 1 };
    let step = min_sep_wu.max(2 * WORLD_UNITS_PER_CELL);
    let wide = step + 2 * WORLD_UNITS_PER_CELL;
    let offsets = [
        (0, sign * step),
        (step, sign * step),
        (0, -sign * step),
        (step, -sign * step),
        (step, 0),
        (0, sign * wide),
        (wide, sign * step),
        (0, -sign * wide),
        (wide, 0),
    ];

    let mut best: Option<(i64, (i32, i32))> = None;
    for &(back, lat) in &offsets {
        let cand = offset_relative_to_axis(goal, threat, back, lat);
        let tile = terrain.tile_at_world(cand.0, cand.1);
        if !tile.is_walkable() || (forbid_deep_media && tile.media == MediaDepth::Deep) {
            continue;
        }
        let min_d = avoid
            .iter()
            .map(|&a| distance2d(cand.0 - a.0, cand.1 - a.1))
            .min()
            .unwrap_or(min_sep_wu);
        let clear_bonus = if min_d >= min_sep_wu {
            10_000i64
        } else {
            i64::from(min_d) * 2
        };
        let media_bonus = match tile.media {
            MediaDepth::Dry => 800i64,
            MediaDepth::Shallow => -300,
            MediaDepth::Deep => -8_000,
        };
        let dist_anchor = distance2d(cand.0 - anchor.0, cand.1 - anchor.1);
        let score =
            clear_bonus + media_bonus + i64::from(tile.mean_z) * 2 - i64::from(dist_anchor) / 4;
        if best.is_none_or(|(b, _)| score > b) {
            best = Some((score, cand));
        }
    }

    best.map_or(goal, |(_, pos)| pos)
}

pub(super) fn choose_detonator_goal<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    snapshot: &WorldSnapshot,
    terrain: &TerrainGrid,
    spec: &DetonatorGoalSpec<'_>,
) -> (i32, i32) {
    let &DetonatorGoalSpec {
        front_anchor,
        threat_pos,
        friendly_anchors,
        hold_detonators,
    } = spec;
    let max_blast = snapshot
        .friendly_detonators
        .iter()
        .map(|&idx| roles.unit_profile(world, idx).blast_radius)
        .max()
        .unwrap_or(3 * WORLD_UNITS_PER_CELL)
        .max(3 * WORLD_UNITS_PER_CELL);
    let safe_sep = (max_blast + 3 * WORLD_UNITS_PER_CELL).max(9 * WORLD_UNITS_PER_CELL);

    let mut repel_points: Vec<(i32, i32)> = friendly_anchors.to_vec();
    let mut friendly_unit_positions: Vec<(i32, i32)> = Vec::new();
    for squad in [
        &snapshot.friendly_vanguard,
        &snapshot.friendly_ranged,
        &snapshot.friendly_artillery,
        &snapshot.friendly_healers,
        &snapshot.friendly_vips,
    ] {
        if !squad.is_empty() {
            repel_points.push(crate::world::unit_centerpoint(world, squad));
            for &idx in squad {
                if let Some(u) = world.unit(idx) {
                    friendly_unit_positions.push(u.position);
                }
            }
        }
    }
    if !friendly_unit_positions.is_empty() {
        repel_points.push(snapshot.army_center);
    }

    let det_center = crate::world::unit_centerpoint(world, &snapshot.friendly_detonators);
    let target_cluster = best_detonator_target_point(snapshot, front_anchor);
    let dist_to_target = distance2d(
        det_center.0 - target_cluster.0,
        det_center.1 - target_cluster.1,
    );
    let min_clearance = |pt: (i32, i32)| -> i32 {
        repel_points
            .iter()
            .chain(friendly_unit_positions.iter())
            .map(|&fp| distance2d(pt.0 - fp.0, pt.1 - fp.1))
            .min()
            .unwrap_or(i32::MAX)
    };

    if !hold_detonators
        && dist_to_target <= 6 * WORLD_UNITS_PER_CELL
        && min_clearance(target_cluster) >= safe_sep
    {
        return target_cluster;
    }

    let (map_w, map_h) = world.map_cells();
    let min_bound = WORLD_UNITS_PER_CELL;
    let max_x = ((map_w - 1).max(1) * WORLD_UNITS_PER_CELL).max(min_bound);
    let max_y = ((map_h - 1).max(1) * WORLD_UNITS_PER_CELL).max(min_bound);
    let clamp_to_map = |pt: (i32, i32)| -> (i32, i32) {
        (pt.0.clamp(min_bound, max_x), pt.1.clamp(min_bound, max_y))
    };

    let flank_lat = safe_sep + 2 * WORLD_UNITS_PER_CELL;
    let wide_lat = flank_lat + 2 * WORLD_UNITS_PER_CELL;
    let forward_off = if hold_detonators {
        0
    } else {
        2 * WORLD_UNITS_PER_CELL
    };
    let base_point = if hold_detonators {
        front_anchor
    } else {
        (
            (front_anchor.0 + target_cluster.0) / 2,
            (front_anchor.1 + target_cluster.1) / 2,
        )
    };
    let axis_threat = if distance2d(base_point.0 - threat_pos.0, base_point.1 - threat_pos.1)
        >= WORLD_UNITS_PER_CELL
    {
        threat_pos
    } else {
        (base_point.0 + WORLD_UNITS_PER_CELL, base_point.1)
    };

    let point_to_seg_dist = |p: (i32, i32), a: (i32, i32), b: (i32, i32)| -> i32 {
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
    };

    let score_flank = |pt: (i32, i32)| -> i64 {
        let tile = terrain.tile_at_world(pt.0, pt.1);
        let walk = if tile.is_walkable() { 0i64 } else { -20_000 };
        let media = match tile.media {
            MediaDepth::Dry => 800i64,
            MediaDepth::Shallow => -400,
            MediaDepth::Deep => -12_000,
        };
        let clr = min_clearance(pt);
        let clearance = if clr >= safe_sep {
            6_000i64 + i64::from(clr.min(safe_sep + 4 * WORLD_UNITS_PER_CELL)) * 2
        } else {
            i64::from(clr) * 3 - 6_000
        };
        let crosses_friendly = repel_points.iter().any(|&fp| {
            let start_d = distance2d(det_center.0 - fp.0, det_center.1 - fp.1);
            start_d >= safe_sep && point_to_seg_dist(fp, det_center, pt) < safe_sep
        });
        let crossing_penalty = if crosses_friendly { 12_000i64 } else { 0 };
        let dist_det = i64::from(distance2d(pt.0 - det_center.0, pt.1 - det_center.1));
        walk + media + clearance - crossing_penalty - dist_det / 2
    };

    let candidates = [
        (0, flank_lat, 1),
        (0, -flank_lat, -1),
        (-forward_off, flank_lat, 1),
        (-forward_off, -flank_lat, -1),
        (0, wide_lat, 1),
        (0, -wide_lat, -1),
    ];
    let mut best_cand: Option<(i64, (i32, i32), i32)> = None;
    for &(back, lat, sign) in &candidates {
        let pt = clamp_to_map(offset_relative_to_axis(base_point, axis_threat, back, lat));
        let score = score_flank(pt);
        if best_cand.is_none_or(|(b, _, _)| score > b) {
            best_cand = Some((score, pt, sign));
        }
    }
    let (mut goal, preferred_sign) = best_cand.map_or_else(
        || {
            (
                clamp_to_map(offset_relative_to_axis(
                    base_point,
                    axis_threat,
                    0,
                    flank_lat,
                )),
                1,
            )
        },
        |(_, pt, sign)| (pt, sign),
    );

    for _ in 0..3 {
        let mut push_x = 0i64;
        let mut push_y = 0i64;
        let mut pushed = false;
        for &fp in &repel_points {
            let dx = goal.0 - fp.0;
            let dy = goal.1 - fp.1;
            let d = distance2d(dx, dy);
            if d < safe_sep {
                let deficit = safe_sep - d + WORLD_UNITS_PER_CELL / 2;
                if d > 0 {
                    push_x += (i64::from(dx) * i64::from(deficit)) / i64::from(d);
                    push_y += (i64::from(dy) * i64::from(deficit)) / i64::from(d);
                } else {
                    let fallback =
                        offset_relative_to_axis(fp, axis_threat, 0, preferred_sign * safe_sep);
                    push_x += i64::from(fallback.0 - fp.0);
                    push_y += i64::from(fallback.1 - fp.1);
                }
                pushed = true;
            }
        }
        if !pushed {
            break;
        }
        goal = clamp_to_map((
            goal.0.saturating_add(push_x as i32),
            goal.1.saturating_add(push_y as i32),
        ));
    }

    if !terrain.tile_at_world(goal.0, goal.1).is_walkable()
        || terrain.tile_at_world(goal.0, goal.1).media == MediaDepth::Deep
        || min_clearance(goal) < safe_sep
    {
        goal = clamp_to_map(separate_squad_goal(
            &GoalSeparationSpec {
                goal,
                anchor: base_point,
                threat: axis_threat,
                avoid: &repel_points,
                min_sep_wu: safe_sep,
                preferred_lateral_sign: preferred_sign,
                forbid_deep_media: true,
            },
            terrain,
        ));
    }

    goal
}

pub(super) fn best_detonator_target_point(
    snapshot: &WorldSnapshot,
    friendly_anchor: (i32, i32),
) -> (i32, i32) {
    let mut best: Option<(i64, (i32, i32))> = None;
    for c in &snapshot.enemy_clusters {
        let friendly_splash: i32 = snapshot
            .friendly_points
            .iter()
            .filter(|&&(fp, _)| {
                distance2d(fp.0 - c.center.0, fp.1 - c.center.1) < 4 * WORLD_UNITS_PER_CELL
            })
            .map(|&(_, fv)| fv)
            .sum();
        let d = distance2d(
            c.center.0 - friendly_anchor.0,
            c.center.1 - friendly_anchor.1,
        );
        let score =
            i64::from(c.combat_value) * 3 - i64::from(friendly_splash) * 4 - i64::from(d) / 2;
        if best.is_none_or(|(b, _)| score > b) {
            best = Some((score, c.center));
        }
    }
    best.map_or(friendly_anchor, |(_, pos)| pos)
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

pub(super) fn ring_rim_goal(center: (i32, i32), threat: (i32, i32), radius: i32) -> (i32, i32) {
    let dx = threat.0 - center.0;
    let dy = threat.1 - center.1;
    let d = distance2d(dx, dy).max(1);
    let offset = (radius / 3).min(WORLD_UNITS_PER_CELL + 256);
    (
        center.0 + ((i64::from(dx) * i64::from(offset)) / i64::from(d)) as i32,
        center.1 + ((i64::from(dy) * i64::from(offset)) / i64::from(d)) as i32,
    )
}

pub(super) fn squad_center_for_indices<W: BotWorldView + ?Sized>(
    world: &W,
    indices: &[usize],
    fallback: (i32, i32),
) -> (i32, i32) {
    let (mut sx, mut sy, mut count) = (0i64, 0i64, 0i64);
    for &idx in indices {
        if let Some(u) = world.unit(idx)
            && u.alive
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

pub(super) fn is_vanguard_flank_worthwhile<W: BotWorldView + ?Sized>(
    world: &W,
    snapshot: &WorldSnapshot,
    terrain: &TerrainGrid,
    params: &BotParams,
    vanguard_len: usize,
    target_pos: (i32, i32),
    target_val: i32,
) -> bool {
    if !params.enable_flanking {
        return false;
    }
    let sample_dz = world.sample_ground_z(target_pos) - world.sample_ground_z(snapshot.army_center);
    let terrain_dz = terrain.tile_at_world(target_pos.0, target_pos.1).mean_z
        - terrain
            .tile_at_world(snapshot.army_center.0, snapshot.army_center.1)
            .mean_z;
    let dz = if sample_dz != 0 {
        sample_dz
    } else {
        terrain_dz
    };
    let enemy_on_high_ground = dz >= 256;
    let (_, compact_count) = enemy_strength_near(snapshot, target_pos, 8 * WORLD_UNITS_PER_CELL);
    let compact_high_ball = compact_count >= 6 && enemy_on_high_ground;
    let clear_adv = i64::from(snapshot.our_value) * 100 >= i64::from(target_val.max(1)) * 125;
    let overwhelming_adv =
        i64::from(snapshot.our_value) * 100 >= i64::from(target_val.max(1)) * 150;
    let big_vanguard = vanguard_len >= 10 && (clear_adv || !compact_high_ball);
    let min_flank = params.flank_min_vanguard.max(4) as usize;
    let anti_aoe = !snapshot.enemy_aoe_positions.is_empty()
        && vanguard_len >= min_flank
        && overwhelming_adv
        && !compact_high_ball;
    big_vanguard || anti_aoe
}

pub(super) struct SupportGoalSpec<'a> {
    pub assigned: &'a AssignedSquadTask,
    pub active_indices: &'a [usize],
    pub start: (i32, i32),
    pub front_anchor: Option<(i32, i32)>,
    pub friendly_anchors: &'a [(i32, i32)],
    pub urgent_ring_commit: bool,
}

pub(super) fn resolve_support_squad_goal<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    params: &BotParams,
    snapshot: &WorldSnapshot,
    terrain: &TerrainGrid,
    influence: &InfluenceGrid,
    spec: &SupportGoalSpec<'_>,
) -> (i32, i32) {
    let assigned = spec.assigned;
    let threat_pos = assigned.task.facing_pos;
    let is_art = assigned.role == UnitRole::ExplosiveArtillery;
    let max_range = spec
        .active_indices
        .iter()
        .map(|&idx| roles.unit_profile(world, idx).max_range)
        .max()
        .unwrap_or(8 * WORLD_UNITS_PER_CELL);
    let standoff = if is_art {
        (params.support_standoff_wu + 2 * WORLD_UNITS_PER_CELL)
            .clamp(6 * WORLD_UNITS_PER_CELL, 9 * WORLD_UNITS_PER_CELL)
    } else {
        params.support_standoff_wu.max(4 * WORLD_UNITS_PER_CELL)
    };
    let los_world = params.enable_ballistic_los.then_some(world);
    let has_both = !snapshot.friendly_ranged.is_empty() && !snapshot.friendly_artillery.is_empty();
    let lat_sign = if is_art { -1 } else { 1 };

    let raw_perch = if spec.urgent_ring_commit
        && assigned.task.kind == SquadTaskKind::HoldZone
        && assigned.task.zone_radius_wu > 0
    {
        ring_rim_goal(
            assigned.task.goal_pos,
            threat_pos,
            assigned.task.zone_radius_wu,
        )
    } else if assigned.task.kind == SquadTaskKind::PerchOverwatch {
        if has_both {
            let back = if is_art { WORLD_UNITS_PER_CELL } else { 0 };
            offset_relative_to_axis(
                assigned.task.goal_pos,
                threat_pos,
                back,
                lat_sign * (2 * WORLD_UNITS_PER_CELL + 256),
            )
        } else {
            assigned.task.goal_pos
        }
    } else {
        let base_anchor = if matches!(
            assigned.slot,
            SquadSlot::RangedSecondary | SquadSlot::ArtillerySecondary
        ) {
            terrain.choose_vanguard_anchor(
                spec.start,
                assigned.task.goal_pos,
                MAX_ADVANCE_STEP_WU,
                influence,
            )
        } else if let Some(fa) = spec.front_anchor {
            fa
        } else if assigned.task.tight_ring
            || matches!(
                assigned.task.kind,
                SquadTaskKind::HoldZone
                    | SquadTaskKind::StageHighGround
                    | SquadTaskKind::RetreatSafe
            )
        {
            assigned.task.goal_pos
        } else {
            terrain.choose_high_ground_staging(
                spec.start,
                threat_pos,
                5 * WORLD_UNITS_PER_CELL,
                10 * WORLD_UNITS_PER_CELL,
                influence,
            )
        };
        let shifted = if has_both {
            offset_relative_to_axis(
                base_anchor,
                threat_pos,
                0,
                lat_sign * 3 * WORLD_UNITS_PER_CELL,
            )
        } else {
            base_anchor
        };
        if !snapshot.friendly_vanguard.is_empty() || is_art {
            terrain.choose_support_perch_with_los_view(
                los_world,
                shifted,
                threat_pos,
                is_art,
                max_range,
                is_art,
                standoff,
                params.perch_elevation_weight,
                influence,
            )
        } else if assigned.task.kind == SquadTaskKind::HoldZone
            && assigned.task.tight_ring
            && assigned.task.zone_radius_wu > 0
        {
            ring_rim_goal(
                assigned.task.goal_pos,
                threat_pos,
                assigned.task.zone_radius_wu,
            )
        } else {
            shifted
        }
    };

    separate_squad_goal(
        &GoalSeparationSpec {
            goal: raw_perch,
            anchor: spec.front_anchor.unwrap_or(assigned.task.goal_pos),
            threat: threat_pos,
            avoid: spec.friendly_anchors,
            min_sep_wu: 3 * WORLD_UNITS_PER_CELL,
            preferred_lateral_sign: lat_sign,
            forbid_deep_media: is_art,
        },
        terrain,
    )
}

pub(super) fn choose_squad_formation(
    snapshot: &WorldSnapshot,
    params: &BotParams,
    plan: &StrategicPlan,
    assigned: &AssignedSquadTask,
    goal: (i32, i32),
    unit_count: usize,
) -> Option<i16> {
    if unit_count <= 1
        && (matches!(assigned.slot, SquadSlot::VipSelf | SquadSlot::VanguardScout)
            || assigned.task.pickup_object.is_some())
    {
        return None;
    }
    let aoe_hazard = assigned.lookahead.aoe_and_choke_penalty > 0
        || is_enemy_aoe_nearby(snapshot, goal, params.aoe_loose_formation_radius_wu);
    let form = match assigned.role {
        UnitRole::ExplosiveArtillery | UnitRole::HealerSupport | UnitRole::Detonator => {
            FORMATION_LOOSE_LINE
        }
        UnitRole::RangedDirect => {
            if aoe_hazard {
                FORMATION_LOOSE_LINE
            } else {
                plan.recommended_formation
                    .filter(|&f| f != FORMATION_SHORT_LINE)
                    .unwrap_or(FORMATION_STAGGERED_LINE)
            }
        }
        UnitRole::MeleeVanguard => {
            if aoe_hazard && !assigned.task.tight_ring {
                let want_staggered = (assigned.slot == SquadSlot::VanguardFlank
                    && plan.recommended_formation != Some(FORMATION_LOOSE_LINE))
                    || plan.recommended_formation == Some(FORMATION_STAGGERED_LINE);
                if want_staggered {
                    FORMATION_STAGGERED_LINE
                } else {
                    FORMATION_LOOSE_LINE
                }
            } else if assigned.task.tight_ring || unit_count <= 2 {
                FORMATION_SHORT_LINE
            } else {
                plan.recommended_formation.unwrap_or(if unit_count <= 5 {
                    FORMATION_SHORT_LINE
                } else {
                    FORMATION_LONG_LINE
                })
            }
        }
    };
    Some(form)
}

pub(super) fn merge_unsafe_flank_wings<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    snapshot: &WorldSnapshot,
    raw: &[AssignedSquadTask],
) -> Vec<AssignedSquadTask> {
    let mut list = raw.to_vec();
    let Some(center_pos) = list
        .iter()
        .position(|a| a.slot == SquadSlot::VanguardCenter)
    else {
        return list;
    };
    let mut absorbed = Vec::new();
    for (idx, a) in list.iter_mut().enumerate() {
        let is_small_wing = matches!(a.slot, SquadSlot::VanguardFlank | SquadSlot::VanguardScout)
            && a.task.kind == SquadTaskKind::AttackCluster
            && a.task.pickup_object.is_none()
            && a.unit_indices.len() <= 2;
        if !is_small_wing || idx == center_pos {
            continue;
        }
        let ids: Vec<u16> = a
            .unit_indices
            .iter()
            .filter_map(|&i| world.unit(i).map(|u| u.id))
            .collect();
        let wing_val = unit_ids_combat_value(world, roles, &a.unit_indices, &ids);
        let (enemy_val, enemy_count) =
            enemy_strength_near(snapshot, a.task.goal_pos, 7 * WORLD_UNITS_PER_CELL);
        let (min_e, mult) = if a.slot == SquadSlot::VanguardScout {
            (4, 3)
        } else {
            (3, 2)
        };
        if enemy_count >= min_e
            && enemy_val > wing_val.saturating_mul(mult)
            && snapshot.our_value > wing_val.saturating_mul(2)
        {
            absorbed.extend_from_slice(&a.unit_indices);
            a.unit_indices.clear();
        }
    }
    if !absorbed.is_empty() {
        list[center_pos].unit_indices.extend(absorbed);
    }
    list.retain(|a| !a.unit_indices.is_empty());
    list
}
