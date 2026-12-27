use mandrake_rec::{CommandPacket, WORLD_UNITS_PER_CELL};
use mandrake_sim::engine_move::{arctangent, distance2d};

use super::evasion::point_to_segment_distance;
use super::{
    KITE_MOVE_PROTECT_TICKS, MicroTickCtx, SINGLE_UNIT_KITE_COOLDOWN_TICKS,
    URGENT_EXPLOSIVE_THREAT_RANGE_WU,
};
use crate::commands::FORMATION_LOOSE_LINE;
use crate::roles::{RoleCache, UnitRole};
use crate::strategy::{
    GAME_TYPE_HUNTING, KOTH_CAPTURE_RADIUS, SquadTaskKind, StrategicPlan, StrategicPosture,
    WorldSnapshot,
};
use crate::terrain::{MediaDepth, TerrainGrid};
use crate::world::{BotCommandEncoder, BotWorldView, UnitSpecialAction, unit_centerpoint};

pub(super) fn handle_ranged_kiting<W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized>(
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
        strategic_plan,
        memory,
        ..
    } = ctx;
    let (tick, bot_net_id, bot_team, focus_pos) = (*tick, *bot_net_id, *bot_team, *focus_pos);
    let (world, encoder, params, terrain, snapshot, strategic_plan) = (
        *world,
        *encoder,
        *params,
        *terrain,
        *snapshot,
        *strategic_plan,
    );

    if budget_left == 0
        || (snapshot.friendly_ranged.is_empty() && snapshot.friendly_artillery.is_empty())
    {
        return Vec::new();
    }
    struct ThreatenedRangedUnit {
        unit_idx: usize,
        threat_pos: (i32, i32),
        locked_zone: Option<((i32, i32), i32)>,
    }

    let trigger_wu = params.kite_trigger_wu.max(2 * WORLD_UNITS_PER_CELL);
    let mut threatened: Vec<ThreatenedRangedUnit> = Vec::new();

    for &f_idx in snapshot
        .friendly_ranged
        .iter()
        .chain(snapshot.friendly_artillery.iter())
    {
        let Some(u) = world.unit(f_idx) else {
            continue;
        };
        if u.in_melee_swing {
            continue;
        }
        let id = u.id;
        if !memory.is_unit_held_for_wight_pop(u.id)
            && distance2d(u.position.0 - focus_pos.0, u.position.1 - focus_pos.1)
                > params.attention_radius_wu
        {
            continue;
        }
        if tick < memory.kite_until.get(&id).copied().unwrap_or(0)
            || memory.is_unit_micro_moving(id, tick)
        {
            continue;
        }
        let my_profile = roles.unit_profile(world, f_idx);
        let is_artillery = my_profile.role == UnitRole::ExplosiveArtillery;
        let unit_trigger = if is_artillery {
            trigger_wu.max(
                (my_profile.min_range + 3 * WORLD_UNITS_PER_CELL)
                    .clamp(6 * WORLD_UNITS_PER_CELL, 6 * WORLD_UNITS_PER_CELL + 256),
            )
        } else {
            trigger_wu
        };

        let mut nearest_melee: Option<(i32, (i32, i32))> = None;
        for idx in 0..world.unit_count() {
            let Some(enemy) = world.unit(idx) else {
                continue;
            };
            if !enemy.is_enemy_perceivable(world, bot_team) {
                continue;
            };
            if world.game_type() == GAME_TYPE_HUNTING && enemy.is_prey {
                continue;
            }
            let e_role = roles.unit_profile(world, idx).role;
            if !matches!(e_role, UnitRole::MeleeVanguard | UnitRole::Detonator) {
                continue;
            }
            let epos = enemy.position;
            let d = distance2d(epos.0 - u.position.0, epos.1 - u.position.1);
            if d > unit_trigger {
                continue;
            }
            let screened_by_vanguard = snapshot.friendly_vanguard.iter().any(|&v_idx| {
                world.unit(v_idx).is_some_and(|vu| {
                    let dv = distance2d(vu.position.0 - epos.0, vu.position.1 - epos.1);
                    if dv <= 3 * WORLD_UNITS_PER_CELL / 2 && dv < d {
                        return true;
                    }
                    is_artillery
                        && d > 3 * WORLD_UNITS_PER_CELL + 256
                        && dv + WORLD_UNITS_PER_CELL < d
                        && point_to_segment_distance(vu.position, u.position, epos)
                            <= 2 * WORLD_UNITS_PER_CELL
                })
            });
            if screened_by_vanguard {
                continue;
            }
            if nearest_melee.is_none_or(|(bd, _)| d < bd) {
                nearest_melee = Some((d, epos));
            }
        }
        if let Some((_, epos)) = nearest_melee {
            let locked_zone = unit_forbidden_kiting_zone(strategic_plan, f_idx);
            threatened.push(ThreatenedRangedUnit {
                unit_idx: f_idx,
                threat_pos: epos,
                locked_zone,
            });
        }
    }

    if threatened.is_empty() {
        return Vec::new();
    }

    let restricted_zone = threatened.iter().find_map(|t| t.locked_zone);
    let unit_indices: Vec<usize> = threatened.iter().map(|t| t.unit_idx).collect();
    let any_duds_in_water = unit_indices
        .iter()
        .any(|&idx| roles.unit_profile(world, idx).duds_in_water);
    let group_center = unit_centerpoint(world, &unit_indices);
    let threat_pos = threatened[0].threat_pos;
    let mut retreat_dx = group_center.0 - threat_pos.0;
    let mut retreat_dy = group_center.1 - threat_pos.1;
    let vanguard_screen = (!snapshot.friendly_vanguard.is_empty())
        .then(|| unit_centerpoint(world, &snapshot.friendly_vanguard));

    if let Some(screen_center) = vanguard_screen {
        if any_duds_in_water {
            let sdx = screen_center.0 - threat_pos.0;
            let sdy = screen_center.1 - threat_pos.1;
            let slen = distance2d(sdx, sdy).max(1);
            let behind_screen = (
                screen_center.0
                    + ((i64::from(sdx) * i64::from(2 * WORLD_UNITS_PER_CELL)) / i64::from(slen))
                        as i32,
                screen_center.1
                    + ((i64::from(sdy) * i64::from(2 * WORLD_UNITS_PER_CELL)) / i64::from(slen))
                        as i32,
            );
            retreat_dx = retreat_dx.saturating_add(behind_screen.0 - group_center.0);
            retreat_dy = retreat_dy.saturating_add(behind_screen.1 - group_center.1);
        } else {
            retreat_dx = retreat_dx.saturating_add((screen_center.0 - threat_pos.0) / 2);
            retreat_dy = retreat_dy.saturating_add((screen_center.1 - threat_pos.1) / 2);
        }
    }

    let rlen = distance2d(retreat_dx, retreat_dy).max(1);
    let step_wu = params.kite_step_wu.max(2 * WORLD_UNITS_PER_CELL);
    let raw_dest = if retreat_dx == 0 && retreat_dy == 0 {
        (group_center.0 + step_wu, group_center.1)
    } else {
        (
            group_center.0
                + ((i64::from(retreat_dx) * i64::from(step_wu)) / i64::from(rlen)) as i32,
            group_center.1
                + ((i64::from(retreat_dy) * i64::from(step_wu)) / i64::from(rlen)) as i32,
        )
    };
    let dest = match restricted_zone {
        Some((zone_center, zone_radius)) => {
            match choose_kite_destination(
                terrain,
                group_center,
                raw_dest,
                threat_pos,
                Some((zone_center, zone_radius)),
                any_duds_in_water,
                vanguard_screen,
            ) {
                Some(in_zone) => in_zone,
                None => return Vec::new(),
            }
        }
        None => choose_kite_destination(
            terrain,
            group_center,
            raw_dest,
            threat_pos,
            None,
            any_duds_in_water,
            vanguard_screen,
        )
        .unwrap_or(raw_dest),
    };
    if distance2d(dest.0 - group_center.0, dest.1 - group_center.1) < WORLD_UNITS_PER_CELL {
        return Vec::new();
    }
    let facing = arctangent(
        threat_pos.0.wrapping_sub(dest.0),
        threat_pos.1.wrapping_sub(dest.1),
    );
    let ids: Vec<u16> = unit_indices
        .iter()
        .filter_map(|&idx| world.unit(idx).map(|u| u.id))
        .collect();
    let form = (ids.len() >= 2).then_some(FORMATION_LOOSE_LINE);

    if let Some(pkt) = encoder.encode_movement(bot_net_id, &ids, &[dest], form, Some(facing)) {
        let min_cooldown = if ids.len() == 1 {
            SINGLE_UNIT_KITE_COOLDOWN_TICKS
        } else {
            20
        };
        let cooldown = params.kite_cooldown_ticks.max(min_cooldown) as u32;
        for &id in &ids {
            memory.kite_until.insert(id, tick + cooldown);
            memory
                .kite_move_until
                .insert(id, tick + KITE_MOVE_PROTECT_TICKS.min(cooldown));
        }
        return vec![pkt];
    }

    Vec::new()
}

pub(super) fn handle_assassin_vip_retreat<
    W: BotWorldView + ?Sized,
    E: BotCommandEncoder + ?Sized,
>(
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
        snapshot,
        memory,
        ..
    } = ctx;
    let (tick, bot_net_id, bot_team) = (*tick, *bot_net_id, *bot_team);
    let (world, encoder, params, terrain, snapshot) =
        (*world, *encoder, *params, *terrain, *snapshot);

    if budget_left == 0 || snapshot.friendly_vips.is_empty() {
        return Vec::new();
    }
    let trigger_wu = (6 * WORLD_UNITS_PER_CELL).max(params.kite_trigger_wu);
    let mut threatened: Vec<(usize, (i32, i32))> = Vec::new();

    for &vip_idx in &snapshot.friendly_vips {
        let Some(u) = world.unit(vip_idx) else {
            continue;
        };
        if tick < memory.kite_until.get(&u.id).copied().unwrap_or(0)
            || memory.is_unit_micro_moving(u.id, tick)
        {
            continue;
        }
        let mut nearest_enemy: Option<(i32, (i32, i32))> = None;
        for idx in 0..world.unit_count() {
            let Some(enemy) = world.unit(idx) else {
                continue;
            };
            if !enemy.is_enemy_perceivable(world, bot_team) {
                continue;
            }
            let d = distance2d(
                enemy.position.0 - u.position.0,
                enemy.position.1 - u.position.1,
            );
            if d <= trigger_wu && nearest_enemy.is_none_or(|(bd, _)| d < bd) {
                nearest_enemy = Some((d, enemy.position));
            }
        }
        if let Some((_, epos)) = nearest_enemy {
            threatened.push((vip_idx, epos));
        }
    }

    if threatened.is_empty() {
        return Vec::new();
    }

    let unit_indices: Vec<usize> = threatened.iter().map(|&(idx, _)| idx).collect();
    let group_center = unit_centerpoint(world, &unit_indices);
    let threat_pos = threatened[0].1;
    let dx = group_center.0 - threat_pos.0;
    let dy = group_center.1 - threat_pos.1;
    let len = distance2d(dx, dy).max(1);
    let step_wu = (5 * WORLD_UNITS_PER_CELL).max(params.kite_step_wu);
    let raw_dest = if dx == 0 && dy == 0 {
        (group_center.0 + step_wu, group_center.1)
    } else {
        (
            group_center.0 + ((i64::from(dx) * i64::from(step_wu)) / i64::from(len)) as i32,
            group_center.1 + ((i64::from(dy) * i64::from(step_wu)) / i64::from(len)) as i32,
        )
    };
    let dest = choose_best_kite_destination(terrain, group_center, raw_dest, threat_pos);
    let facing = arctangent(
        threat_pos.0.wrapping_sub(dest.0),
        threat_pos.1.wrapping_sub(dest.1),
    );
    let ids: Vec<u16> = unit_indices
        .iter()
        .filter_map(|&idx| world.unit(idx).map(|u| u.id))
        .collect();

    if let Some(pkt) = encoder.encode_movement(bot_net_id, &ids, &[dest], None, Some(facing)) {
        let cooldown = params.kite_cooldown_ticks.max(20) as u32;
        for &id in &ids {
            memory.kite_until.insert(id, tick + cooldown);
            memory
                .kite_move_until
                .insert(id, tick + KITE_MOVE_PROTECT_TICKS.min(cooldown));
        }
        return vec![pkt];
    }

    Vec::new()
}

pub(super) fn choose_best_kite_destination(
    terrain: &TerrainGrid,
    origin: (i32, i32),
    desired: (i32, i32),
    threat_pos: (i32, i32),
) -> (i32, i32) {
    choose_kite_destination(terrain, origin, desired, threat_pos, None, false, None)
        .unwrap_or(desired)
}

fn choose_kite_destination(
    terrain: &TerrainGrid,
    origin: (i32, i32),
    desired: (i32, i32),
    threat_pos: (i32, i32),
    zone_limit: Option<((i32, i32), i32)>,
    prefer_dry: bool,
    vanguard_screen: Option<(i32, i32)>,
) -> Option<(i32, i32)> {
    let max_desired_dist = if prefer_dry {
        6 * WORLD_UNITS_PER_CELL
    } else {
        4 * WORLD_UNITS_PER_CELL
    };
    let d_origin_threat = distance2d(origin.0 - threat_pos.0, origin.1 - threat_pos.1);
    let screen_threat_dist =
        vanguard_screen.map(|sc| distance2d(sc.0 - threat_pos.0, sc.1 - threat_pos.1));
    let mut best: Option<(i64, (i32, i32))> = None;
    for tile in terrain.tiles() {
        if !tile.is_walkable() || tile.media == MediaDepth::Deep {
            continue;
        }
        if let Some((zone_center, zone_radius)) = zone_limit
            && distance2d(tile.center.0 - zone_center.0, tile.center.1 - zone_center.1)
                > zone_radius
        {
            continue;
        }
        let d_desired = distance2d(tile.center.0 - desired.0, tile.center.1 - desired.1);
        if d_desired > max_desired_dist {
            continue;
        }
        let d_threat = distance2d(tile.center.0 - threat_pos.0, tile.center.1 - threat_pos.1);
        if d_threat <= d_origin_threat {
            continue;
        }
        let dry_bonus = match (prefer_dry, tile.media) {
            (true, MediaDepth::Dry) => 3_600i64,
            (true, _) => -2_800,
            (false, MediaDepth::Dry) => 800,
            (false, _) => -200,
        };
        let screen_bonus = if prefer_dry && let Some(sc) = vanguard_screen {
            let d_screen = distance2d(tile.center.0 - sc.0, tile.center.1 - sc.1);
            let behind_bonus = if screen_threat_dist.is_some_and(|sd| sd < d_threat) {
                900i64
            } else {
                0
            };
            behind_bonus - i64::from(d_screen) / 2
        } else {
            0
        };
        let score = dry_bonus + screen_bonus + i64::from(tile.mean_z) * 4 + i64::from(d_threat) / 2
            - i64::from(d_desired);
        if best.is_none_or(|(b, _)| score > b) {
            best = Some((score, tile.center));
        }
    }
    if let Some((_, pos)) = best {
        return Some(pos);
    }
    if let Some((zone_center, zone_radius)) = zone_limit {
        let d_zone = distance2d(desired.0 - zone_center.0, desired.1 - zone_center.1);
        let d_threat = distance2d(desired.0 - threat_pos.0, desired.1 - threat_pos.1);
        if d_zone <= zone_radius && d_threat > d_origin_threat {
            return Some(desired);
        }
        return None;
    }
    Some(desired)
}

fn unit_forbidden_kiting_zone(
    plan: Option<&StrategicPlan>,
    unit_idx: usize,
) -> Option<((i32, i32), i32)> {
    let plan = plan?;
    if let Some(alloc) = plan.allocation.as_ref() {
        return alloc
            .assignments
            .iter()
            .find(|a| {
                a.unit_indices.contains(&unit_idx)
                    && a.task.forbid_kiting_exit
                    && a.task.zone_radius_wu > 0
            })
            .map(|a| (a.task.goal_pos, a.task.zone_radius_wu));
    }
    match plan.posture {
        StrategicPosture::CommitHill {
            hill_pos,
            capture_radius,
            ..
        } => Some((hill_pos, capture_radius)),
        _ => None,
    }
}

pub(super) fn explosive_carrier_blast_radius(action: UnitSpecialAction) -> i32 {
    match action {
        UnitSpecialAction::EquipInventorySlot {
            blast_radius_wu, ..
        }
        | UnitSpecialAction::ReadyTargeted {
            blast_radius_wu, ..
        } => blast_radius_wu,
        UnitSpecialAction::ReadyUntargeted {
            effect_radius_wu,
            friendly_fire_hazard,
        } => {
            if friendly_fire_hazard {
                effect_radius_wu
            } else {
                0
            }
        }
    }
}

pub(super) fn is_urgent_explosive_threat<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    snapshot: &WorldSnapshot,
    unit_idx: usize,
    unit_pos: (i32, i32),
) -> bool {
    let is_explosive = roles.unit_profile(world, unit_idx).role == UnitRole::Detonator
        || world
            .scavenged_item_action(unit_idx)
            .is_some_and(|action| explosive_carrier_blast_radius(action) > 0);
    is_explosive
        && snapshot.friendly_points.iter().any(|&(fp, _)| {
            distance2d(fp.0 - unit_pos.0, fp.1 - unit_pos.1) <= URGENT_EXPLOSIVE_THREAT_RANGE_WU
        })
}

pub(super) fn objective_advance_goal(plan: Option<&StrategicPlan>) -> Option<((i32, i32), i32)> {
    let plan = plan?;
    if let Some(alloc) = plan.allocation.as_ref() {
        let obj_task = alloc
            .primary_task
            .filter(|t| {
                matches!(
                    t.kind,
                    SquadTaskKind::HoldZone
                        | SquadTaskKind::StageHighGround
                        | SquadTaskKind::EscortTarget
                        | SquadTaskKind::FetchObject
                )
            })
            .or_else(|| {
                alloc
                    .assignments
                    .iter()
                    .map(|a| a.task)
                    .find(|t| t.kind.is_objective())
            });
        return obj_task.map(|t| (t.goal_pos, t.zone_radius_wu.max(KOTH_CAPTURE_RADIUS)));
    }
    match plan.posture {
        StrategicPosture::ControlHill {
            hill_pos,
            capture_radius,
            ..
        }
        | StrategicPosture::CommitHill {
            hill_pos,
            capture_radius,
            ..
        } => Some((hill_pos, capture_radius)),
        StrategicPosture::StageOutsideHill {
            stage_pos,
            capture_radius,
            ..
        } => Some((stage_pos, capture_radius)),
        StrategicPosture::ControlTerritories {
            primary_flag,
            capture_radius,
            ..
        } => Some((primary_flag, capture_radius)),
        StrategicPosture::RallyFlags { primary_flag, .. } => {
            Some((primary_flag, KOTH_CAPTURE_RADIUS))
        }
        StrategicPosture::EscortStampede {
            goal_flag,
            capture_radius,
            ..
        } => Some((goal_flag, capture_radius)),
        _ => None,
    }
}

pub(super) fn has_friendly_blocking_ranged_shot_view<W: BotWorldView + ?Sized>(
    world: &W,
    bot_team: i16,
    shooter_idx: usize,
    shooter_pos: (i32, i32),
    target_pos: (i32, i32),
) -> bool {
    let abx = i64::from(target_pos.0 - shooter_pos.0);
    let aby = i64::from(target_pos.1 - shooter_pos.1);
    let ab_len = i64::from(distance2d(
        target_pos.0 - shooter_pos.0,
        target_pos.1 - shooter_pos.1,
    ));
    if ab_len <= WORLD_UNITS_PER_CELL as i64 {
        return false;
    }
    let max_ally_dist = (WORLD_UNITS_PER_CELL * 7) / 8;
    let corridor_half_width = 192;

    for idx in 0..world.unit_count() {
        if idx == shooter_idx {
            continue;
        }
        let Some(u) = world.unit(idx) else {
            continue;
        };
        if !u.is_friendly_or_allied_present(world, bot_team) {
            continue;
        }
        let apx = u.position.0 - shooter_pos.0;
        let apy = u.position.1 - shooter_pos.1;
        let d_ally = distance2d(apx, apy);
        if d_ally <= 0 || d_ally > max_ally_dist {
            continue;
        }
        let dot = i64::from(apx) * abx + i64::from(apy) * aby;
        if dot <= 0 {
            continue;
        }
        let fwd = dot / ab_len;
        if fwd > 48
            && fwd < ab_len
            && point_to_segment_distance(u.position, shooter_pos, target_pos) <= corridor_half_width
        {
            return true;
        }
    }
    false
}
