use std::collections::BTreeMap;

use mandrake_rec::{CommandPacket, WORLD_UNITS_PER_CELL};
use mandrake_sim::engine_move::distance2d;
use mandrake_sim::engine_rng::EngineWorld;

use super::ballistics::{friendly_fire_score_projected_view, projected_impact_point_view};
use super::evasion::point_to_segment_distance;
use super::focus_fire::{enemy_ball_carrier_bonus, enemy_vip_bonus};
use super::{
    ARTILLERY_ATKLOC_COOLDOWN_TICKS, ARTILLERY_FALLBACK_MOVE_PROTECT_TICKS,
    ARTILLERY_FIRE_PROTECT_TICKS, ARTILLERY_REPOSITION_COOLDOWN_TICKS, CORRIDOR_LEAD_TICKS,
    FF_PASSIVE_STOP_COOLDOWN_TICKS, FF_STOP_COOLDOWN_TICKS, MicroTickCtx,
};
use crate::commands::GENERAL_STOP;
use crate::myth2::Myth2EngineWorldView;
use crate::params::BotParams;
use crate::policy::{TacticalPolicyNet, extract_target_features_view};
use crate::roles::{
    NORMAL_DAMAGE_MODIFIER, RoleCache, UnitProfile, UnitRole, effective_damage_modifier,
};
use crate::strategy::GAME_TYPE_HUNTING;
use crate::terrain::{MediaDepth, TerrainGrid};
use crate::world::{BotCommandEncoder, BotWorldView};

pub(super) fn handle_friendly_fire_gate_and_artillery<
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
        policy,
        terrain,
        roles,
        snapshot,
        memory,
        ..
    } = ctx;
    let (tick, bot_net_id, bot_team) = (*tick, *bot_net_id, *bot_team);
    let (world, encoder, params, policy, terrain, snapshot) =
        (*world, *encoder, *params, *policy, *terrain, *snapshot);

    if budget_left == 0 || snapshot.friendly_artillery.is_empty() {
        return Vec::new();
    }
    memory
        .artillery_atkloc_until
        .retain(|_, until| tick < *until);
    memory.artillery_fire_until.retain(|_, until| tick < *until);
    memory
        .artillery_reposition_until
        .retain(|_, until| tick < *until);
    memory.micro_move_until.retain(|uid, until| {
        let keep = tick < *until;
        if !keep {
            memory.micro_move_dest.remove(uid);
        }
        keep
    });
    let mut out = Vec::new();
    let mut stop_units: Vec<(u16, u32)> = Vec::new();
    let mut fallback_cmds: Vec<(u16, (i32, i32), bool)> = Vec::new();
    let mut atkloc_cmds: Vec<(u16, (i32, i32))> = Vec::new();
    let mut retarget_groups: BTreeMap<u16, Vec<u16>> = BTreeMap::new();

    for &art_idx in &snapshot.friendly_artillery {
        let Some(art) = world.unit(art_idx) else {
            continue;
        };
        let art_id = art.id;
        if memory.is_non_fallback_micro_moving(art_id, tick) {
            continue;
        }
        let on_fallback_move = memory.is_artillery_fallback_moving(art_id, tick);
        let profile = roles.unit_profile(world, art_idx);
        let ff_margin_wu = effective_artillery_ff_margin_wu(&profile, params);
        let art_pos = art.position;
        let art_z = art.z.max(world.sample_ground_z(art_pos));
        let check_wet = params.enable_wet_dud_gate && profile.duds_in_water;
        let atkloc_ready = tick
            >= memory
                .artillery_atkloc_until
                .get(&art_id)
                .copied()
                .unwrap_or(0);

        let active_aim_unsafe =
            is_active_artillery_aim_unsafe(world, roles, bot_team, art_idx, &profile, params);
        let unsafe_auto_enemy_pos =
            unsafe_auto_engage_enemy_pos(world, roles, bot_team, art_idx, &profile, params);
        let current_unsafe = active_aim_unsafe || unsafe_auto_enemy_pos.is_some();
        let best_safe_target = find_best_safe_artillery_target_view(
            world, roles, bot_team, art_idx, &profile, params, policy,
        );

        if let Some((safe_target_idx, _score)) = best_safe_target {
            if params.enable_focus_fire || current_unsafe {
                let Some(safe_target) = world.unit(safe_target_idx) else {
                    continue;
                };
                if on_fallback_move {
                    memory.clear_recorded_micro_move(art_id);
                }
                let impact = projected_impact_point_view(
                    art_pos,
                    safe_target.position,
                    safe_target.velocity,
                    profile.projectile_speed,
                );
                let lead_dist = distance2d(
                    impact.0 - safe_target.position.0,
                    impact.1 - safe_target.position.1,
                );
                let impact_dist = distance2d(impact.0 - art_pos.0, impact.1 - art_pos.1);
                let lead_point_valid = !profile.homing_explosive
                    && lead_dist >= WORLD_UNITS_PER_CELL
                    && impact_dist >= profile.min_range
                    && impact_dist <= profile.max_range
                    && !is_self_blast_unsafe(art_pos, impact, &profile, ff_margin_wu)
                    && !(check_wet && is_impact_wet_with_roll(world, art_pos, impact))
                    && !artillery_corridor_blocked(
                        world, bot_team, art_idx, art_pos, impact, &profile,
                    )
                    && (!params.enable_ballistic_los
                        || world.has_clear_ballistic_los(
                            art_pos,
                            art_z,
                            impact,
                            safe_target.z.max(world.sample_ground_z(impact)),
                            true,
                        ))
                    && friendly_fire_score_projected_view(
                        world,
                        roles,
                        bot_team,
                        art_pos,
                        impact,
                        profile.projectile_speed,
                        profile.blast_radius,
                        ff_margin_wu,
                        params.ff_ally_weight_pct,
                    ) > 0;
                if lead_point_valid {
                    if !art.has_attack_location_order && atkloc_ready {
                        atkloc_cmds.push((art_id, impact));
                    } else if current_unsafe {
                        let already_on_safe =
                            art.has_target_order && art.target_slot == Some(safe_target_idx);
                        if !already_on_safe {
                            retarget_groups
                                .entry(safe_target.id)
                                .or_default()
                                .push(art_id);
                        }
                    }
                } else {
                    let already_on_safe =
                        art.has_target_order && art.target_slot == Some(safe_target_idx);
                    if !already_on_safe {
                        retarget_groups
                            .entry(safe_target.id)
                            .or_default()
                            .push(art_id);
                    }
                }
            }
        } else if !profile.homing_explosive
            && (params.enable_focus_fire || current_unsafe)
            && atkloc_ready
            && (!art.has_attack_location_order || active_aim_unsafe)
            && let Some(edge_pt) =
                find_best_edge_blast_point_view(world, roles, bot_team, art_idx, &profile, params)
        {
            if on_fallback_move {
                memory.clear_recorded_micro_move(art_id);
            }
            atkloc_cmds.push((art_id, edge_pt));
        } else if current_unsafe && !on_fallback_move {
            let has_active_attack =
                art.has_target_order || art.has_attack_location_order || art.in_melee_swing;
            let has_passive_target = !has_active_attack && art.target_slot.is_some();
            let reposition_ready = tick
                >= memory
                    .artillery_reposition_until
                    .get(&art_id)
                    .copied()
                    .unwrap_or(0)
                && tick >= memory.kite_until.get(&art_id).copied().unwrap_or(0);
            let fallback_dest = if !has_active_attack && reposition_ready {
                unsafe_auto_enemy_pos.and_then(|enemy_pos| {
                    choose_artillery_fallback_point(world, terrain, art_pos, enemy_pos, check_wet)
                })
            } else {
                None
            };

            if let Some(dest) = fallback_dest {
                fallback_cmds.push((art_id, dest, has_passive_target));
            } else if has_active_attack || has_passive_target {
                let cooldown_end = memory.ff_stop_until.get(&art_id).copied().unwrap_or(0);
                if tick >= cooldown_end {
                    let stop_cooldown = if has_active_attack {
                        FF_STOP_COOLDOWN_TICKS
                    } else {
                        FF_PASSIVE_STOP_COOLDOWN_TICKS
                    };
                    stop_units.push((art_id, stop_cooldown));
                }
            }
        }
    }

    for (art_id, dest, has_passive_target) in fallback_cmds {
        if out.len() < budget_left
            && let Some(pkt) = encoder.encode_movement(bot_net_id, &[art_id], &[dest], None, None)
        {
            memory.record_micro_move(art_id, dest, tick + ARTILLERY_FALLBACK_MOVE_PROTECT_TICKS);
            memory
                .artillery_reposition_until
                .insert(art_id, tick + ARTILLERY_REPOSITION_COOLDOWN_TICKS);
            memory.artillery_fire_until.remove(&art_id);
            out.push(pkt);
        } else if has_passive_target {
            let cooldown_end = memory.ff_stop_until.get(&art_id).copied().unwrap_or(0);
            if tick >= cooldown_end {
                stop_units.push((art_id, FF_PASSIVE_STOP_COOLDOWN_TICKS));
            }
        }
    }

    if !stop_units.is_empty() && out.len() < budget_left {
        let stop_ids: Vec<u16> = stop_units.iter().map(|&(uid, _)| uid).collect();
        if let Some(pkt) = encoder.encode_general(bot_net_id, GENERAL_STOP, &stop_ids) {
            for &(uid, cooldown) in &stop_units {
                memory.ff_stop_until.insert(uid, tick + cooldown);
                memory.artillery_fire_until.remove(&uid);
            }
            out.push(pkt);
        }
    }

    for (art_id, point) in atkloc_cmds {
        if out.len() >= budget_left {
            break;
        }
        if let Some(pkt) = encoder.encode_attack_location(bot_net_id, point, false, &[art_id]) {
            memory
                .artillery_atkloc_until
                .insert(art_id, tick + ARTILLERY_ATKLOC_COOLDOWN_TICKS);
            memory
                .artillery_fire_until
                .insert(art_id, tick + ARTILLERY_FIRE_PROTECT_TICKS);
            out.push(pkt);
        }
    }

    for (target_id, attackers) in retarget_groups {
        if out.len() >= budget_left {
            break;
        }
        if let Some(pkt) = encoder.encode_target(bot_net_id, 0, &attackers, &[target_id]) {
            for &uid in &attackers {
                memory
                    .artillery_fire_until
                    .insert(uid, tick + ARTILLERY_FIRE_PROTECT_TICKS);
            }
            out.push(pkt);
        }
    }

    out
}

fn clamp_point_to_range(origin: (i32, i32), pt: (i32, i32), max_range: i32) -> (i32, i32) {
    let dx = pt.0 - origin.0;
    let dy = pt.1 - origin.1;
    let d = distance2d(dx, dy);
    if d <= max_range || d <= 0 {
        return pt;
    }
    (
        origin.0 + ((i64::from(dx) * i64::from(max_range)) / i64::from(d)) as i32,
        origin.1 + ((i64::from(dy) * i64::from(max_range)) / i64::from(d)) as i32,
    )
}

fn effective_artillery_ff_margin_wu(profile: &UnitProfile, params: &BotParams) -> i32 {
    let base = params
        .ff_margin_wu
        .max(WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 4);
    if profile.homing_explosive {
        base.saturating_add(2 * WORLD_UNITS_PER_CELL)
    } else {
        base
    }
}

fn is_self_blast_unsafe(
    art_pos: (i32, i32),
    impact: (i32, i32),
    profile: &UnitProfile,
    ff_margin_wu: i32,
) -> bool {
    profile.blast_radius > 0
        && distance2d(art_pos.0 - impact.0, art_pos.1 - impact.1)
            <= profile.blast_radius + ff_margin_wu.max(WORLD_UNITS_PER_CELL / 2)
}

fn artillery_corridor_radius_wu(profile: &UnitProfile) -> i32 {
    if profile.homing_explosive {
        (profile.blast_radius + WORLD_UNITS_PER_CELL)
            .clamp(2 * WORLD_UNITS_PER_CELL, 3 * WORLD_UNITS_PER_CELL)
    } else {
        profile
            .blast_radius
            .clamp(WORLD_UNITS_PER_CELL, 2 * WORLD_UNITS_PER_CELL)
    }
}

fn artillery_corridor_blocked<W: BotWorldView + ?Sized>(
    world: &W,
    bot_team: i16,
    art_idx: usize,
    art_pos: (i32, i32),
    impact: (i32, i32),
    profile: &UnitProfile,
) -> bool {
    (profile.flat_trajectory_explosive || profile.homing_explosive)
        && has_friendly_in_firing_corridor_with_radius_view(
            world,
            bot_team,
            art_idx,
            art_pos,
            impact,
            artillery_corridor_radius_wu(profile),
        )
}

fn choose_artillery_fallback_point<W: BotWorldView + ?Sized>(
    world: &W,
    terrain: &TerrainGrid,
    art_pos: (i32, i32),
    enemy_pos: (i32, i32),
    prefer_dry: bool,
) -> Option<(i32, i32)> {
    let mut dx = art_pos.0 - enemy_pos.0;
    let dy = art_pos.1 - enemy_pos.1;
    if dx == 0 && dy == 0 {
        dx = WORLD_UNITS_PER_CELL;
    }
    let cur_dist = distance2d(art_pos.0 - enemy_pos.0, art_pos.1 - enemy_pos.1);
    let (cw, ch) = world.map_cells();
    let min_wu = WORLD_UNITS_PER_CELL;
    let max_x = ((cw.max(4) - 1) * WORLD_UNITS_PER_CELL).max(min_wu);
    let max_y = ((ch.max(4) - 1) * WORLD_UNITS_PER_CELL).max(min_wu);

    let rays = [
        (dx, dy, 400i64),
        (dx - dy / 2, dy + dx / 2, 220),
        (dx + dy / 2, dy - dx / 2, 220),
        (-dy, dx, 0),
        (dy, -dx, 0),
    ];
    let steps = [
        4 * WORLD_UNITS_PER_CELL,
        3 * WORLD_UNITS_PER_CELL,
        5 * WORLD_UNITS_PER_CELL,
    ];

    let mut best: Option<(i64, (i32, i32))> = None;
    for &(rx, ry, ray_bonus) in &rays {
        let rlen = distance2d(rx, ry);
        if rlen <= 0 {
            continue;
        }
        for &step in &steps {
            let cand = (
                (art_pos.0 + ((i64::from(rx) * i64::from(step)) / i64::from(rlen)) as i32)
                    .clamp(min_wu, max_x),
                (art_pos.1 + ((i64::from(ry) * i64::from(step)) / i64::from(rlen)) as i32)
                    .clamp(min_wu, max_y),
            );
            let move_dist = distance2d(cand.0 - art_pos.0, cand.1 - art_pos.1);
            let new_enemy_dist = distance2d(cand.0 - enemy_pos.0, cand.1 - enemy_pos.1);
            if move_dist < 2 * WORLD_UNITS_PER_CELL
                || new_enemy_dist <= cur_dist + WORLD_UNITS_PER_CELL
            {
                continue;
            }
            let tile = terrain.tile_at_world(cand.0, cand.1);
            if !tile.is_walkable() || tile.media == MediaDepth::Deep {
                continue;
            }
            let mut media = tile.media;
            if world.has_terrain_cells() {
                let cx = (cand.0 / WORLD_UNITS_PER_CELL).clamp(0, cw.max(1) - 1);
                let cy = (cand.1 / WORLD_UNITS_PER_CELL).clamp(0, ch.max(1) - 1);
                let cell = world.sample_cell_terrain(cx, cy);
                if cell.killed || cell.walkable_halves == 0 || cell.media == MediaDepth::Deep {
                    continue;
                }
                if cell.media > media {
                    media = cell.media;
                }
            }
            let dry_score = match (prefer_dry, media) {
                (true, MediaDepth::Dry) => 2_400i64,
                (true, _) => -1_200,
                (false, MediaDepth::Dry) => 600,
                (false, _) => 0,
            };
            let score = dry_score
                + ray_bonus
                + i64::from(new_enemy_dist - cur_dist)
                + i64::from(tile.mean_z);
            if best.is_none_or(|(b, _)| score > b) {
                best = Some((score, cand));
            }
        }
    }
    best.map(|(_, pt)| pt)
}

fn find_best_edge_blast_point_view<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    bot_team: i16,
    art_idx: usize,
    profile: &UnitProfile,
    params: &BotParams,
) -> Option<(i32, i32)> {
    let blast = profile.blast_radius;
    if profile.homing_explosive || blast <= 0 {
        return None;
    }
    let ff_margin_wu = effective_artillery_ff_margin_wu(profile, params);
    let art = world.unit(art_idx)?;
    let art_pos = art.position;
    let art_z = art.z.max(world.sample_ground_z(art_pos));
    let check_wet = params.enable_wet_dud_gate && profile.duds_in_water;

    let friendly_positions: Vec<(i32, i32)> = (0..world.unit_count())
        .filter_map(|idx| world.unit(idx))
        .filter(|u| u.is_friendly_or_allied_present(world, bot_team))
        .map(|u| u.position)
        .collect();
    if friendly_positions.is_empty() {
        return None;
    }

    let mut best: Option<(i32, (i32, i32))> = None;
    for idx in 0..world.unit_count() {
        let Some(enemy) = world.unit(idx) else {
            continue;
        };
        if !enemy.is_enemy_perceivable(world, bot_team) {
            continue;
        }
        let target_mods = world.unit_damage_modifiers(idx);
        let dmg_mod = effective_damage_modifier(profile.primary_damage_mod_mask, &target_mods);
        if dmg_mod <= 0 {
            continue;
        }
        let dist = distance2d(enemy.position.0 - art_pos.0, enemy.position.1 - art_pos.1);
        if dist + blast < profile.min_range || dist > profile.max_range + blast {
            continue;
        }
        let Some(nearest_friendly) = friendly_positions
            .iter()
            .copied()
            .min_by_key(|&fp| distance2d(fp.0 - enemy.position.0, fp.1 - enemy.position.1))
        else {
            continue;
        };
        let dx = enemy.position.0 - nearest_friendly.0;
        let dy = enemy.position.1 - nearest_friendly.1;
        if distance2d(dx, dy) <= 0 {
            continue;
        }
        let candidate_rays = [
            (dx, dy),
            (dx - dy, dx + dy),
            (dx + dy, dy - dx),
            (-dy, dx),
            (dy, -dx),
        ];
        let offsets = [blast / 2, (blast * 3) / 4, blast.saturating_sub(64)];
        for (rx, ry) in candidate_rays {
            let ray_len = distance2d(rx, ry);
            if ray_len <= 0 {
                continue;
            }
            for offset in offsets {
                if offset <= 0 {
                    continue;
                }
                let raw_pt = (
                    enemy.position.0
                        + ((i64::from(rx) * i64::from(offset)) / i64::from(ray_len)) as i32,
                    enemy.position.1
                        + ((i64::from(ry) * i64::from(offset)) / i64::from(ray_len)) as i32,
                );
                let pt = clamp_point_to_range(art_pos, raw_pt, profile.max_range);
                let pt_dist = distance2d(pt.0 - art_pos.0, pt.1 - art_pos.1);
                if pt_dist < profile.min_range || pt_dist > profile.max_range {
                    continue;
                }
                if is_self_blast_unsafe(art_pos, pt, profile, ff_margin_wu) {
                    continue;
                }
                if check_wet && is_impact_wet_with_roll(world, art_pos, pt) {
                    continue;
                }
                if artillery_corridor_blocked(world, bot_team, art_idx, art_pos, pt, profile) {
                    continue;
                }
                if params.enable_ballistic_los {
                    let pt_z = world.sample_ground_z(pt);
                    if !world.has_clear_ballistic_los(art_pos, art_z, pt, pt_z, true) {
                        continue;
                    }
                }
                let ff = friendly_fire_score_projected_view(
                    world,
                    roles,
                    bot_team,
                    art_pos,
                    pt,
                    profile.projectile_speed,
                    profile.blast_radius,
                    ff_margin_wu,
                    params.ff_ally_weight_pct,
                );
                if ff <= 0 {
                    continue;
                }
                let score = ff - (pt_dist / 32);
                if best.is_none_or(|(b, _)| score > b) {
                    best = Some((score, pt));
                }
            }
        }
    }

    best.map(|(_, pt)| pt)
}

pub(super) fn is_impact_wet_with_roll<W: BotWorldView + ?Sized>(
    world: &W,
    shooter_pos: (i32, i32),
    impact: (i32, i32),
) -> bool {
    if world.is_point_wet_for_explosives(impact) {
        return true;
    }
    let dx = impact.0 - shooter_pos.0;
    let dy = impact.1 - shooter_pos.1;
    let d = distance2d(dx, dy).max(1);
    let roll = 384i64;
    let ahead = (
        impact.0 + ((i64::from(dx) * roll) / i64::from(d)) as i32,
        impact.1 + ((i64::from(dy) * roll) / i64::from(d)) as i32,
    );
    world.is_point_wet_for_explosives(ahead)
}

pub(super) fn has_friendly_in_firing_corridor_view<W: BotWorldView + ?Sized>(
    world: &W,
    bot_team: i16,
    art_idx: usize,
    art_pos: (i32, i32),
    impact: (i32, i32),
    blast_radius: i32,
) -> bool {
    let corridor_radius = blast_radius.clamp(WORLD_UNITS_PER_CELL, 2 * WORLD_UNITS_PER_CELL);
    has_friendly_in_firing_corridor_with_radius_view(
        world,
        bot_team,
        art_idx,
        art_pos,
        impact,
        corridor_radius,
    )
}

fn has_friendly_in_firing_corridor_with_radius_view<W: BotWorldView + ?Sized>(
    world: &W,
    bot_team: i16,
    art_idx: usize,
    art_pos: (i32, i32),
    impact: (i32, i32),
    corridor_radius: i32,
) -> bool {
    let min_shooter_dist = WORLD_UNITS_PER_CELL;
    let close_corridor_radius = if corridor_radius > 2 * WORLD_UNITS_PER_CELL {
        WORLD_UNITS_PER_CELL
    } else {
        WORLD_UNITS_PER_CELL / 2
    };
    let abx = i64::from(impact.0 - art_pos.0);
    let aby = i64::from(impact.1 - art_pos.1);
    let blocks_point = |p: (i32, i32)| -> bool {
        let dot = i64::from(p.0 - art_pos.0) * abx + i64::from(p.1 - art_pos.1) * aby;
        if dot <= 0 {
            return false;
        }
        let d_shooter = distance2d(p.0 - art_pos.0, p.1 - art_pos.1);
        let seg_dist = point_to_segment_distance(p, art_pos, impact);
        if d_shooter <= min_shooter_dist {
            seg_dist <= close_corridor_radius
        } else {
            seg_dist <= corridor_radius
        }
    };

    for idx in 0..world.unit_count() {
        if idx == art_idx {
            continue;
        }
        let Some(u) = world.unit(idx) else {
            continue;
        };
        if !u.is_friendly_or_allied_present(world, bot_team) {
            continue;
        }
        if blocks_point(u.position) {
            return true;
        }
        if u.velocity != (0, 0) {
            let projected = (
                u.position
                    .0
                    .saturating_add(u.velocity.0.saturating_mul(CORRIDOR_LEAD_TICKS)),
                u.position
                    .1
                    .saturating_add(u.velocity.1.saturating_mul(CORRIDOR_LEAD_TICKS)),
            );
            if blocks_point(projected) {
                return true;
            }
        }
    }
    false
}

fn is_active_artillery_aim_unsafe<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    bot_team: i16,
    art_idx: usize,
    profile: &UnitProfile,
    params: &BotParams,
) -> bool {
    let Some(art) = world.unit(art_idx) else {
        return false;
    };
    let check_wet = params.enable_wet_dud_gate && profile.duds_in_water;
    let ff_margin_wu = effective_artillery_ff_margin_wu(profile, params);

    if art.has_attack_location_order {
        if profile.homing_explosive {
            return true;
        }
        if is_self_blast_unsafe(art.position, art.attack_location, profile, ff_margin_wu) {
            return true;
        }
        if check_wet && is_impact_wet_with_roll(world, art.position, art.attack_location) {
            return true;
        }
        if artillery_corridor_blocked(
            world,
            bot_team,
            art_idx,
            art.position,
            art.attack_location,
            profile,
        ) {
            return true;
        }
        let score = friendly_fire_score_projected_view(
            world,
            roles,
            bot_team,
            art.position,
            art.attack_location,
            profile.projectile_speed,
            profile.blast_radius,
            ff_margin_wu,
            params.ff_ally_weight_pct,
        );
        return score <= 0;
    }

    if (art.has_target_order || art.in_melee_swing)
        && let Some(target_idx) = art.target_slot
        && let Some(target_unit) = world.unit(target_idx)
        && target_unit.id != 0
    {
        let impact = projected_impact_point_view(
            art.position,
            target_unit.position,
            target_unit.velocity,
            profile.projectile_speed,
        );
        if is_self_blast_unsafe(art.position, impact, profile, ff_margin_wu) {
            return true;
        }
        if check_wet && is_impact_wet_with_roll(world, art.position, impact) {
            return true;
        }
        if artillery_corridor_blocked(world, bot_team, art_idx, art.position, impact, profile) {
            return true;
        }
        let score = friendly_fire_score_projected_view(
            world,
            roles,
            bot_team,
            art.position,
            impact,
            profile.projectile_speed,
            profile.blast_radius,
            ff_margin_wu,
            params.ff_ally_weight_pct,
        );
        return score <= 0;
    }

    false
}

fn unsafe_auto_engage_enemy_pos<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    bot_team: i16,
    art_idx: usize,
    profile: &UnitProfile,
    params: &BotParams,
) -> Option<(i32, i32)> {
    let art = world.unit(art_idx)?;
    let check_wet = params.enable_wet_dud_gate && profile.duds_in_water;
    let auto_engage_range = art.auto_engage_range.max(profile.max_range);
    let ff_margin_wu = effective_artillery_ff_margin_wu(profile, params);
    let mut nearest_enemy: Option<(i32, usize)> = None;
    for idx in 0..world.unit_count() {
        let Some(u) = world.unit(idx) else {
            continue;
        };
        if !u.is_enemy_perceivable(world, bot_team) {
            continue;
        }
        let d = distance2d(u.position.0 - art.position.0, u.position.1 - art.position.1);
        if d <= auto_engage_range && nearest_enemy.is_none_or(|(bd, _)| d < bd) {
            nearest_enemy = Some((d, idx));
        }
    }
    let (_, enemy_idx) = nearest_enemy?;
    let enemy = world.unit(enemy_idx)?;
    let impact = projected_impact_point_view(
        art.position,
        enemy.position,
        enemy.velocity,
        profile.projectile_speed,
    );
    let is_unsafe = is_self_blast_unsafe(art.position, impact, profile, ff_margin_wu)
        || (check_wet && is_impact_wet_with_roll(world, art.position, impact))
        || artillery_corridor_blocked(world, bot_team, art_idx, art.position, impact, profile)
        || friendly_fire_score_projected_view(
            world,
            roles,
            bot_team,
            art.position,
            impact,
            profile.projectile_speed,
            profile.blast_radius,
            ff_margin_wu,
            params.ff_ally_weight_pct,
        ) <= 0;
    is_unsafe.then_some(enemy.position)
}

pub fn find_best_safe_artillery_target(
    world: &EngineWorld,
    roles: &mut RoleCache,
    bot_team: i16,
    art_idx: usize,
    profile: &UnitProfile,
    params: &BotParams,
) -> Option<(usize, i32)> {
    find_best_safe_artillery_target_with_policy(
        world,
        roles,
        bot_team,
        art_idx,
        profile,
        params,
        &TacticalPolicyNet::TRAINED_V3,
    )
}

pub fn find_best_safe_artillery_target_with_policy(
    world: &EngineWorld,
    roles: &mut RoleCache,
    bot_team: i16,
    art_idx: usize,
    profile: &UnitProfile,
    params: &BotParams,
    policy: &TacticalPolicyNet,
) -> Option<(usize, i32)> {
    find_best_safe_artillery_target_view(
        &Myth2EngineWorldView::new(world),
        roles,
        bot_team,
        art_idx,
        profile,
        params,
        policy,
    )
}

pub(super) fn damage_modifier_score_adjustment(dmg_mod: i16) -> i32 {
    let normal = i32::from(NORMAL_DAMAGE_MODIFIER);
    let m = i32::from(dmg_mod.max(0));
    if m < normal {
        ((m - normal) * 500) / normal
    } else if m > normal {
        (((m - normal) * 300) / normal).min(500)
    } else {
        0
    }
}

pub fn find_best_safe_artillery_target_view<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    bot_team: i16,
    art_idx: usize,
    profile: &UnitProfile,
    params: &BotParams,
    policy: &TacticalPolicyNet,
) -> Option<(usize, i32)> {
    let art = world.unit(art_idx)?;
    let art_pos = art.position;
    let art_z = art.z.max(world.sample_ground_z(art_pos));
    let max_reach = profile.max_range + 2 * WORLD_UNITS_PER_CELL;
    let check_wet = params.enable_wet_dud_gate && profile.duds_in_water;
    let ff_margin_wu = effective_artillery_ff_margin_wu(profile, params);
    let mut best: Option<(i32, usize)> = None;

    for idx in 0..world.unit_count() {
        let Some(enemy) = world.unit(idx) else {
            continue;
        };
        if !enemy.is_enemy_perceivable(world, bot_team) {
            continue;
        }
        let target_mods = world.unit_damage_modifiers(idx);
        let dmg_mod = effective_damage_modifier(profile.primary_damage_mod_mask, &target_mods);
        if dmg_mod <= 0 {
            continue;
        }
        let dist = distance2d(enemy.position.0 - art_pos.0, enemy.position.1 - art_pos.1);
        if dist < profile.min_range || dist > max_reach {
            continue;
        }
        let impact = projected_impact_point_view(
            art_pos,
            enemy.position,
            enemy.velocity,
            profile.projectile_speed,
        );
        if is_self_blast_unsafe(art_pos, impact, profile, ff_margin_wu) {
            continue;
        }
        let impact_wet = check_wet && is_impact_wet_with_roll(world, art_pos, impact);
        if impact_wet && params.wet_dud_penalty >= 2_000 {
            continue;
        }
        if artillery_corridor_blocked(world, bot_team, art_idx, art_pos, impact, profile) {
            continue;
        }
        if params.enable_ballistic_los {
            let target_z = enemy.z.max(world.sample_ground_z(impact));
            if !world.has_clear_ballistic_los(art_pos, art_z, impact, target_z, true) {
                continue;
            }
        }
        let ff = friendly_fire_score_projected_view(
            world,
            roles,
            bot_team,
            art_pos,
            impact,
            profile.projectile_speed,
            profile.blast_radius,
            ff_margin_wu,
            params.ff_ally_weight_pct,
        );
        if ff <= 0 {
            continue;
        }
        let wet_pen = if impact_wet {
            params.wet_dud_penalty
        } else {
            0
        };
        if ff - wet_pen <= 0 {
            continue;
        }
        let enemy_role = roles.unit_profile(world, idx).role;
        let role_bonus = match enemy_role {
            UnitRole::Detonator => 500,
            UnitRole::ExplosiveArtillery => 350,
            UnitRole::RangedDirect | UnitRole::HealerSupport => 250,
            UnitRole::MeleeVanguard => 0,
        };
        let policy_bonus = if params.use_learned_policy && params.policy_weight_pct > 0 {
            let t_feats = extract_target_features_view(
                world,
                roles,
                art_pos,
                art_z,
                profile.max_range,
                true,
                idx,
            );
            (policy.score_target(&t_feats) * params.policy_weight_pct.clamp(0, 100)) / 100
        } else {
            0
        };
        let prey_bonus = if world.game_type() == GAME_TYPE_HUNTING && enemy.is_prey {
            1_500
        } else {
            0
        };
        let objective_bonus = prey_bonus
            + enemy_vip_bonus(world, enemy.is_vip, 2_000)
            + enemy_ball_carrier_bonus(world, bot_team, enemy.position, 1_000);
        let total_score = ff
            + role_bonus
            + objective_bonus
            + policy_bonus
            + damage_modifier_score_adjustment(dmg_mod)
            - (dist / 32)
            - wet_pen;
        if best.is_none_or(|(b, _)| total_score > b) {
            best = Some((total_score, idx));
        }
    }

    best.map(|(score, idx)| (idx, score))
}
