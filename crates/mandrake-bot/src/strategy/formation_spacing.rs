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
use crate::roles::{RoleCache, UnitProfile, UnitRole};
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
    pub bot_team: i16,
    pub worth_ratio_pct: i32,
    pub front_anchor: (i32, i32),
    pub threat_pos: (i32, i32),
    pub friendly_anchors: &'a [(i32, i32)],
    pub hold_detonators: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DetonatorStrikePocket {
    pub pos: (i32, i32),
    pub enemy_val: i32,
    pub enemy_count: usize,
    pub core_friendly_val: i32,
    pub fringe_friendly_val: i32,
    pub weighted_friendly: i32,
}

pub(crate) struct DetonatorPocketQuery<'a> {
    pub det_slot: Option<usize>,
    pub det_pos: (i32, i32),
    pub det_profile: UnitProfile,
    pub bot_team: i16,
    pub friendly_anchor: (i32, i32),
    pub worth_ratio_pct: i32,
    pub max_dist_from_anchor_wu: i32,
    pub snapshot: &'a WorldSnapshot,
    pub terrain: &'a TerrainGrid,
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
pub(super) const SQUAD_STUCK_MIN_GOAL_DIST_WU: i32 = 4 * WORLD_UNITS_PER_CELL;
pub(super) const SQUAD_STUCK_PROGRESS_WINDOW_TICKS: u32 = 120;
pub(super) const SQUAD_STUCK_MIN_PROGRESS_WU: i32 = 2 * WORLD_UNITS_PER_CELL;

#[derive(Debug, Clone, Copy)]
pub(super) struct SquadMoveProposal {
    pub squad_center: (i32, i32),
    pub goal: (i32, i32),
    pub facing: u16,
    pub formation: Option<i16>,
    pub unit_count: usize,
    pub tick: u32,
    pub hysteresis_wu: i32,
}

pub(super) fn update_squad_stuck_progress(
    mem: &mut SquadOrderMemory,
    squad_center: (i32, i32),
    goal: (i32, i32),
    tick: u32,
) -> bool {
    if distance2d(squad_center.0 - goal.0, squad_center.1 - goal.1) <= SQUAD_STUCK_MIN_GOAL_DIST_WU
    {
        mem.progress_anchor = Some(squad_center);
        mem.progress_tick = tick;
        mem.stuck_count = 0;
        return false;
    }
    let Some(anchor) = mem.progress_anchor else {
        mem.progress_anchor = Some(squad_center);
        mem.progress_tick = tick;
        mem.stuck_count = 0;
        return false;
    };
    let moved = distance2d(squad_center.0 - anchor.0, squad_center.1 - anchor.1);
    if moved >= SQUAD_STUCK_MIN_PROGRESS_WU {
        mem.progress_anchor = Some(squad_center);
        mem.progress_tick = tick;
        mem.stuck_count = 0;
        return false;
    }
    if tick.saturating_sub(mem.progress_tick) >= SQUAD_STUCK_PROGRESS_WINDOW_TICKS {
        mem.stuck_count = mem.stuck_count.saturating_add(1);
        mem.progress_anchor = Some(squad_center);
        mem.progress_tick = tick;
        return true;
    }
    false
}

pub(super) fn should_send_squad_move(mem: &SquadOrderMemory, prop: &SquadMoveProposal) -> bool {
    let &SquadMoveProposal {
        squad_center,
        goal,
        facing,
        formation,
        unit_count,
        tick,
        hysteresis_wu,
    } = prop;
    let Some(last_goal) = mem.last_goal else {
        return true;
    };
    let shifted = distance2d(goal.0 - last_goal.0, goal.1 - last_goal.1);
    let elapsed = tick.saturating_sub(mem.last_tick);
    if mem.last_formation == Some(FORMATION_LOOSE_LINE)
        && matches!(
            formation,
            Some(FORMATION_SHORT_LINE) | Some(FORMATION_LONG_LINE)
        )
        && elapsed >= 20
    {
        return true;
    }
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

pub(super) fn record_squad_move(mem: &mut SquadOrderMemory, prop: &SquadMoveProposal) {
    mem.last_goal = Some(prop.goal);
    mem.last_facing = prop.facing;
    mem.last_formation = prop.formation;
    mem.last_tick = prop.tick;
    mem.unit_count = prop.unit_count;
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
        && tm.alive
        && distance2d(tm.position.0 - u.position.0, tm.position.1 - u.position.1)
            <= 4 * WORLD_UNITS_PER_CELL
    {
        return true;
    }
    let profile = roles.unit_profile(world, idx);
    let threat_range = if profile.base_speed <= 35 {
        5 * WORLD_UNITS_PER_CELL
    } else {
        4 * WORLD_UNITS_PER_CELL
    };
    let nearby_friendly_swinging = snapshot.friendly_vanguard.iter().any(|&f_idx| {
        f_idx != idx
            && world.unit(f_idx).is_some_and(|fu| {
                fu.alive
                    && fu.in_melee_swing
                    && distance2d(fu.position.0 - u.position.0, fu.position.1 - u.position.1)
                        <= 3 * WORLD_UNITS_PER_CELL
            })
    });
    let goal_dist = distance2d(move_goal.0 - u.position.0, move_goal.1 - u.position.1);
    if goal_dist > WORLD_UNITS_PER_CELL / 2 {
        let gx = i64::from(move_goal.0 - u.position.0);
        let gy = i64::from(move_goal.1 - u.position.1);
        for &(epos, _) in &snapshot.enemy_points {
            let enemy_dist = distance2d(epos.0 - u.position.0, epos.1 - u.position.1);
            if enemy_dist <= threat_range {
                let ex = i64::from(epos.0 - u.position.0);
                let ey = i64::from(epos.1 - u.position.1);
                if ex * gx + ey * gy <= 0 {
                    return true;
                }
            }
            if nearby_friendly_swinging && enemy_dist <= 4 * WORLD_UNITS_PER_CELL + 256 {
                let ex = i64::from(epos.0 - u.position.0);
                let ey = i64::from(epos.1 - u.position.1);
                if ex * gx + ey * gy <= (i64::from(goal_dist) * i64::from(enemy_dist)) / 4 {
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
    if alen < 2 * WORLD_UNITS_PER_CELL
        || !terrain.is_direct_segment_passable(bulk_center, threat_pos)
    {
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

pub(crate) fn point_to_seg_dist_2d(p: (i32, i32), a: (i32, i32), b: (i32, i32)) -> i32 {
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

pub(crate) fn detonator_segment_clear_of_friendlies(
    det_pos: (i32, i32),
    pocket_pos: (i32, i32),
    core_friendly_val_at_pocket: i32,
    blast_wu: i32,
    friendly_non_det_positions: &[(i32, i32)],
) -> bool {
    let strict_clear = blast_wu + WORLD_UNITS_PER_CELL;
    if friendly_non_det_positions
        .iter()
        .all(|&fp| point_to_seg_dist_2d(fp, det_pos, pocket_pos) >= strict_clear)
    {
        return true;
    }
    if core_friendly_val_at_pocket != 0 {
        return false;
    }
    let dx = i64::from(pocket_pos.0 - det_pos.0);
    let dy = i64::from(pocket_pos.1 - det_pos.1);
    let min_corridor = 2 * WORLD_UNITS_PER_CELL + 256;
    friendly_non_det_positions.iter().all(|&fp| {
        let seg_d = point_to_seg_dist_2d(fp, det_pos, pocket_pos);
        if seg_d >= strict_clear {
            return true;
        }
        let fx = i64::from(fp.0 - det_pos.0);
        let fy = i64::from(fp.1 - det_pos.1);
        let behind_det = fx * dx + fy * dy <= 0
            && distance2d(fp.0 - det_pos.0, fp.1 - det_pos.1) >= 2 * WORLD_UNITS_PER_CELL;
        behind_det || seg_d >= min_corridor
    })
}

pub(crate) fn best_detonator_strike_pocket<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    query: &DetonatorPocketQuery<'_>,
) -> Option<DetonatorStrikePocket> {
    let blast = query.det_profile.blast_radius.max(3 * WORLD_UNITS_PER_CELL);
    let pus_radius = (blast * 3) / 4;
    let fringe_outer = blast + WORLD_UNITS_PER_CELL;
    let cost = query.det_profile.unit_weight.max(100);
    let worth_ratio = query.worth_ratio_pct.max(80);
    let min_worth = ((i64::from(cost) * i64::from(worth_ratio)) / 100) as i32;
    let undead_pus = query.det_profile.is_undead && query.det_profile.self_detonation_untargeted;

    let mut enemies: Vec<((i32, i32), i32, bool)> =
        Vec::with_capacity(query.snapshot.enemy_points.len());
    let mut friendlies: Vec<((i32, i32), i32)> =
        Vec::with_capacity(query.snapshot.friendly_points.len());
    for idx in 0..world.unit_count() {
        if query.det_slot == Some(idx) {
            continue;
        }
        let Some(u) = world.unit(idx) else {
            continue;
        };
        if u.is_enemy_perceivable(world, query.bot_team) {
            let p = roles.unit_profile(world, idx);
            enemies.push((u.position, u.combat_value(&p), !p.is_undead));
        } else if u.is_friendly_or_allied_present(world, query.bot_team) {
            let p = roles.unit_profile(world, idx);
            if p.role != UnitRole::Detonator {
                friendlies.push((u.position, u.combat_value(&p)));
            }
        }
    }
    if enemies.is_empty() {
        return None;
    }

    let (map_w, map_h) = world.map_cells();
    let min_bound = WORLD_UNITS_PER_CELL;
    let max_x = ((map_w - 1).max(1) * WORLD_UNITS_PER_CELL).max(min_bound);
    let max_y = ((map_h - 1).max(1) * WORLD_UNITS_PER_CELL).max(min_bound);
    let clamp_to_map = |pt: (i32, i32)| -> (i32, i32) {
        (pt.0.clamp(min_bound, max_x), pt.1.clamp(min_bound, max_y))
    };
    let push_rear_offsets = |cands: &mut Vec<(i32, i32)>, base: (i32, i32), repel: (i32, i32)| {
        let rx = base.0 - repel.0;
        let ry = base.1 - repel.1;
        let rlen = distance2d(rx, ry);
        if rlen > 0 {
            for off in [blast / 2, (blast * 3) / 4] {
                let pt = clamp_to_map((
                    base.0 + ((i64::from(rx) * i64::from(off)) / i64::from(rlen)) as i32,
                    base.1 + ((i64::from(ry) * i64::from(off)) / i64::from(rlen)) as i32,
                ));
                cands.push(pt);
            }
        }
    };

    let mut cands: Vec<(i32, i32)> = Vec::with_capacity(enemies.len().min(32) * 2 + 12);
    for c in &query.snapshot.enemy_clusters {
        cands.push(clamp_to_map(c.center));
        let repel = friendlies
            .iter()
            .min_by_key(|&&(fp, _)| distance2d(fp.0 - c.center.0, fp.1 - c.center.1))
            .map_or(query.friendly_anchor, |&(fp, _)| fp);
        push_rear_offsets(&mut cands, c.center, repel);
    }
    for &(epos, _, _) in enemies.iter().take(32) {
        cands.push(clamp_to_map(epos));
        if let Some(&(nearest_fp, _)) = friendlies
            .iter()
            .min_by_key(|&&(fp, _)| distance2d(fp.0 - epos.0, fp.1 - epos.1))
            && distance2d(nearest_fp.0 - epos.0, nearest_fp.1 - epos.1) <= fringe_outer
        {
            push_rear_offsets(&mut cands, epos, nearest_fp);
        }
    }

    let mut best: Option<(i64, DetonatorStrikePocket)> = None;
    for pt in cands {
        if distance2d(
            pt.0 - query.friendly_anchor.0,
            pt.1 - query.friendly_anchor.1,
        ) > query.max_dist_from_anchor_wu
        {
            continue;
        }
        let tile = query.terrain.tile_at_world(pt.0, pt.1);
        if !tile.is_walkable()
            || tile.media == MediaDepth::Deep
            || (query.det_profile.duds_in_water && world.is_point_wet_for_explosives(pt))
        {
            continue;
        }

        let mut enemy_val = 0i32;
        let mut enemy_count = 0usize;
        for &(epos, val, non_undead) in &enemies {
            let d = distance2d(epos.0 - pt.0, epos.1 - pt.1);
            if d <= blast {
                enemy_count += 1;
                let eff = if undead_pus && non_undead && d <= pus_radius {
                    (val * 125) / 100
                } else {
                    val
                };
                enemy_val = enemy_val.saturating_add(eff);
            }
        }
        if enemy_val < min_worth {
            continue;
        }

        let mut core_friendly_val = 0i32;
        let mut fringe_friendly_val = 0i32;
        for &(fpos, val) in &friendlies {
            let d = distance2d(fpos.0 - pt.0, fpos.1 - pt.1);
            if d <= blast {
                core_friendly_val = core_friendly_val.saturating_add(val);
            } else if d <= fringe_outer {
                fringe_friendly_val = fringe_friendly_val.saturating_add(val);
            }
        }
        let weighted_friendly = core_friendly_val.saturating_add(fringe_friendly_val / 2);
        if i64::from(core_friendly_val) * 4 > i64::from(enemy_val)
            || i64::from(weighted_friendly) * 3 > i64::from(enemy_val)
        {
            continue;
        }

        let dist_det = distance2d(pt.0 - query.det_pos.0, pt.1 - query.det_pos.1);
        let media_bonus = match tile.media {
            MediaDepth::Dry => 800i64,
            MediaDepth::Shallow => -500,
            MediaDepth::Deep => -12_000,
        };
        let score =
            i64::from(enemy_val) * 3 - i64::from(weighted_friendly) * 5 - i64::from(dist_det) / 2
                + media_bonus;
        if best.is_none_or(|(b, _)| score > b) {
            best = Some((
                score,
                DetonatorStrikePocket {
                    pos: pt,
                    enemy_val,
                    enemy_count,
                    core_friendly_val,
                    fringe_friendly_val,
                    weighted_friendly,
                },
            ));
        }
    }

    best.map(|(_, p)| p)
}

pub(super) fn choose_detonator_goal<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    snapshot: &WorldSnapshot,
    terrain: &TerrainGrid,
    spec: &DetonatorGoalSpec<'_>,
) -> (i32, i32) {
    let &DetonatorGoalSpec {
        bot_team,
        worth_ratio_pct,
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
    let strike_pocket = snapshot
        .friendly_detonators
        .first()
        .copied()
        .and_then(|det_idx| {
            let det_profile = roles.unit_profile(world, det_idx);
            best_detonator_strike_pocket(
                world,
                roles,
                &DetonatorPocketQuery {
                    det_slot: Some(det_idx),
                    det_pos: det_center,
                    det_profile,
                    bot_team,
                    friendly_anchor: front_anchor,
                    worth_ratio_pct,
                    max_dist_from_anchor_wu: 32 * WORLD_UNITS_PER_CELL,
                    snapshot,
                    terrain,
                },
            )
        });
    let target_cluster = strike_pocket.map_or_else(
        || best_detonator_target_point(snapshot, front_anchor),
        |p| p.pos,
    );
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

    if !hold_detonators {
        if let Some(pocket) = strike_pocket {
            let direct_range = if pocket.enemy_count >= 2 {
                11 * WORLD_UNITS_PER_CELL
            } else {
                7 * WORLD_UNITS_PER_CELL
            };
            if dist_to_target <= direct_range
                && detonator_segment_clear_of_friendlies(
                    det_center,
                    pocket.pos,
                    pocket.core_friendly_val,
                    max_blast,
                    &friendly_unit_positions,
                )
            {
                return pocket.pos;
            }
        } else if dist_to_target <= 6 * WORLD_UNITS_PER_CELL
            && min_clearance(target_cluster) >= safe_sep
        {
            return target_cluster;
        }
    }

    let (map_w, map_h) = world.map_cells();
    let min_bound = WORLD_UNITS_PER_CELL;
    let max_x = ((map_w - 1).max(1) * WORLD_UNITS_PER_CELL).max(min_bound);
    let max_y = ((map_h - 1).max(1) * WORLD_UNITS_PER_CELL).max(min_bound);
    let clamp_to_map = |pt: (i32, i32)| -> (i32, i32) {
        (pt.0.clamp(min_bound, max_x), pt.1.clamp(min_bound, max_y))
    };

    let engaged_flank = !hold_detonators
        && strike_pocket.is_some()
        && distance2d(
            front_anchor.0 - target_cluster.0,
            front_anchor.1 - target_cluster.1,
        ) <= 8 * WORLD_UNITS_PER_CELL;
    let active_sep = if engaged_flank {
        (max_blast + 2 * WORLD_UNITS_PER_CELL + 256).max(5 * WORLD_UNITS_PER_CELL + 256)
    } else {
        safe_sep
    };
    let flank_lat = if engaged_flank {
        (max_blast + 3 * WORLD_UNITS_PER_CELL).max(6 * WORLD_UNITS_PER_CELL)
    } else {
        safe_sep + 2 * WORLD_UNITS_PER_CELL
    };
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

    let score_flank = |pt: (i32, i32)| -> i64 {
        let tile = terrain.tile_at_world(pt.0, pt.1);
        let walk = if tile.is_walkable() { 0i64 } else { -20_000 };
        let media = match tile.media {
            MediaDepth::Dry => 800i64,
            MediaDepth::Shallow => -400,
            MediaDepth::Deep => -12_000,
        };
        let clr = min_clearance(pt);
        let clearance = if clr >= active_sep {
            6_000i64 + i64::from(clr.min(active_sep + 4 * WORLD_UNITS_PER_CELL)) * 2
        } else {
            i64::from(clr) * 3 - 6_000
        };
        let crosses_friendly = repel_points.iter().any(|&fp| {
            let start_d = distance2d(det_center.0 - fp.0, det_center.1 - fp.1);
            start_d >= active_sep && point_to_seg_dist_2d(fp, det_center, pt) < active_sep
        });
        let crossing_penalty = if crosses_friendly { 12_000i64 } else { 0 };
        let dist_det = i64::from(distance2d(pt.0 - det_center.0, pt.1 - det_center.1));
        let strike_approach = if !hold_detonators && strike_pocket.is_some() {
            -i64::from(distance2d(pt.0 - target_cluster.0, pt.1 - target_cluster.1))
        } else {
            0
        };
        walk + media + clearance - crossing_penalty - dist_det / 2 + strike_approach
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
            if d < active_sep {
                let deficit = active_sep - d + WORLD_UNITS_PER_CELL / 2;
                if d > 0 {
                    push_x += (i64::from(dx) * i64::from(deficit)) / i64::from(d);
                    push_y += (i64::from(dy) * i64::from(deficit)) / i64::from(d);
                } else {
                    let fallback =
                        offset_relative_to_axis(fp, axis_threat, 0, preferred_sign * active_sep);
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
        || min_clearance(goal) < active_sep
    {
        goal = clamp_to_map(separate_squad_goal(
            &GoalSeparationSpec {
                goal,
                anchor: base_point,
                threat: axis_threat,
                avoid: &repel_points,
                min_sep_wu: active_sep,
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
    let our_melee_val = snapshot
        .our_value
        .saturating_sub(snapshot.our_ranged_value)
        .max(1);
    let compact_enemy_ball = compact_count >= 6
        && (i64::from(target_val) * 100 >= i64::from(snapshot.our_value.max(1)) * 75
            || i64::from(target_val) * 100 >= i64::from(our_melee_val) * 85);
    let clear_adv = i64::from(snapshot.our_value) * 100 >= i64::from(target_val.max(1)) * 125
        && (compact_count < 6
            || i64::from(our_melee_val) * 100 >= i64::from(target_val.max(1)) * 125);
    let overwhelming_adv = i64::from(snapshot.our_value) * 100
        >= i64::from(target_val.max(1)) * 150
        && (compact_count < 6
            || i64::from(our_melee_val) * 100 >= i64::from(target_val.max(1)) * 135);
    let big_vanguard =
        vanguard_len >= 10 && (clear_adv || (!compact_high_ball && !compact_enemy_ball));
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
    start: (i32, i32),
    goal: (i32, i32),
    unit_count: usize,
) -> Option<i16> {
    if unit_count <= 1
        && (matches!(assigned.slot, SquadSlot::VipSelf | SquadSlot::VanguardScout)
            || assigned.task.pickup_object.is_some())
    {
        return None;
    }
    let mut aoe_hazard = assigned.lookahead.aoe_and_choke_penalty > 0
        || is_enemy_aoe_nearby(snapshot, goal, params.aoe_loose_formation_radius_wu);
    let mut close_melee_clash = false;
    if assigned.role == UnitRole::MeleeVanguard {
        let immediate_aoe = snapshot.enemy_aoe_positions.iter().any(|&apos| {
            distance2d(apos.0 - goal.0, apos.1 - goal.1) <= 4 * WORLD_UNITS_PER_CELL + 256
                || distance2d(apos.0 - start.0, apos.1 - start.1) <= 4 * WORLD_UNITS_PER_CELL + 256
        });
        if !immediate_aoe {
            let mut near_goal_non_aoe = 0usize;
            let mut near_start_non_aoe = 0usize;
            for &(epos, _) in &snapshot.enemy_points {
                if snapshot.enemy_aoe_positions.contains(&epos) {
                    continue;
                }
                if distance2d(epos.0 - goal.0, epos.1 - goal.1) <= 5 * WORLD_UNITS_PER_CELL {
                    near_goal_non_aoe += 1;
                }
                if distance2d(epos.0 - start.0, epos.1 - start.1) <= 4 * WORLD_UNITS_PER_CELL + 256
                {
                    near_start_non_aoe += 1;
                }
            }
            if near_goal_non_aoe >= 4 || near_start_non_aoe >= 4 {
                close_melee_clash = true;
                aoe_hazard = false;
            }
        }
    }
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
            if close_melee_clash {
                if unit_count <= 8 {
                    FORMATION_SHORT_LINE
                } else {
                    FORMATION_LONG_LINE
                }
            } else if aoe_hazard && !assigned.task.tight_ring {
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
