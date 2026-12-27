use mandrake_rec::{CommandPacket, WORLD_UNITS_PER_CELL};
use mandrake_sim::engine_move::distance2d;

use super::artillery::damage_modifier_score_adjustment;
use super::evasion::{
    FlightHazard, inspect_flight_hazard, point_in_any_hazard, segment_hits_any_hazard,
};
use super::kiting::{
    explosive_carrier_blast_radius, has_friendly_blocking_ranged_shot_view,
    is_urgent_explosive_threat, objective_advance_goal,
};
use super::{
    MELEE_FOCUS_PROTECT_TICKS, MELEE_POUNCE_GLOBAL_COOLDOWN_TICKS,
    MELEE_POUNCE_SAME_TARGET_COOLDOWN_TICKS, MicroTickCtx, RANGED_FOCUS_SAME_TARGET_COOLDOWN_TICKS,
    RANGED_FOCUS_STICKINESS_BONUS, RANGED_FOCUS_SWITCH_COOLDOWN_TICKS,
    URGENT_EXPLOSIVE_THREAT_BONUS,
};
use crate::policy::extract_target_features_view;
use crate::roles::{UnitRole, effective_damage_modifier};
use crate::strategy::{
    GAME_TYPE_ASSASSIN, GAME_TYPE_BALLS_ON_PARADE, GAME_TYPE_CAPTURES, GAME_TYPE_HUNTING,
    GAME_TYPE_STEAL_THE_BACON, WorldSnapshot,
};
use crate::world::{BotCommandEncoder, BotWorldView, unit_centerpoint};

pub(super) fn handle_ranged_focus_fire<W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized>(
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
        focus_pos,
        roles,
        snapshot,
        strategic_plan,
        memory,
        ..
    } = ctx;
    let (tick, bot_net_id, bot_team, focus_pos) = (*tick, *bot_net_id, *bot_team, *focus_pos);
    let (world, encoder, params, policy, snapshot, strategic_plan) = (
        *world,
        *encoder,
        *params,
        *policy,
        *snapshot,
        *strategic_plan,
    );

    if budget_left == 0 || snapshot.friendly_ranged.is_empty() {
        return Vec::new();
    }
    let focused_ranged: Vec<usize> = snapshot
        .friendly_ranged
        .iter()
        .copied()
        .filter(|&idx| {
            world.unit(idx).is_some_and(|u| {
                !memory.is_unit_micro_moving(u.id, tick)
                    && distance2d(u.position.0 - focus_pos.0, u.position.1 - focus_pos.1)
                        <= params.attention_radius_wu
            })
        })
        .collect();
    if focused_ranged.is_empty() {
        return Vec::new();
    }

    let ranged_center = unit_centerpoint(world, &focused_ranged);
    let ranged_z = world.sample_ground_z(ranged_center);
    let max_range = focused_ranged
        .iter()
        .map(|&idx| roles.unit_profile(world, idx).max_range)
        .max()
        .unwrap_or(8 * WORLD_UNITS_PER_CELL);
    let engage_window = max_range + 2 * WORLD_UNITS_PER_CELL;

    let prev_ranged_target = memory.last_ranged_target;
    let mut prev_target_alive_in_window = false;
    let mut prev_target_is_urgent = false;
    let mut best_target: Option<(i32, usize, bool)> = None;
    for idx in 0..world.unit_count() {
        let Some(enemy) = world.unit(idx) else {
            continue;
        };
        if !enemy.is_enemy_perceivable(world, bot_team) {
            continue;
        }
        let target_mods = world.unit_damage_modifiers(idx);
        let mut can_damage_count = 0i32;
        let mut mod_sum = 0i32;
        for &r_idx in &focused_ranged {
            let mask = roles.unit_profile(world, r_idx).primary_damage_mod_mask;
            let m = effective_damage_modifier(mask, &target_mods);
            if m > 0 {
                can_damage_count += 1;
                mod_sum += i32::from(m);
            }
        }
        if can_damage_count == 0 {
            continue;
        }
        let avg_dmg_mod = (mod_sum / focused_ranged.len().max(1) as i32) as i16;
        let dist = distance2d(
            enemy.position.0 - ranged_center.0,
            enemy.position.1 - ranged_center.1,
        );
        if dist > engage_window {
            continue;
        }
        if params.enable_ballistic_los {
            let enemy_z = enemy.z.max(world.sample_ground_z(enemy.position));
            if !world.has_clear_ballistic_los(
                ranged_center,
                ranged_z,
                enemy.position,
                enemy_z,
                false,
            ) {
                continue;
            }
        }
        let is_urgent = is_urgent_explosive_threat(world, roles, snapshot, idx, enemy.position);
        let is_prev_target = prev_ranged_target.is_some_and(|(last_id, _)| last_id == enemy.id);
        if is_prev_target {
            prev_target_alive_in_window = true;
            prev_target_is_urgent = is_urgent;
        }
        let enemy_profile = roles.unit_profile(world, idx);
        let is_explosive_carrier = world
            .scavenged_item_action(idx)
            .is_some_and(|action| explosive_carrier_blast_radius(action) > 0);
        let base_role_priority = match enemy_profile.role {
            UnitRole::Detonator => 2_000,
            UnitRole::ExplosiveArtillery => 1_200,
            UnitRole::HealerSupport => 900,
            UnitRole::RangedDirect => 600,
            UnitRole::MeleeVanguard => 200,
        };
        let role_priority = if is_explosive_carrier {
            base_role_priority.max(1_200)
        } else {
            base_role_priority
        };
        let low_hp_bonus = (100 - enemy.hp_percent()).clamp(0, 100) * 6;
        let in_range_bonus = if dist <= max_range { 400 } else { 0 };
        let prey_bonus = if world.game_type() == GAME_TYPE_HUNTING && enemy.is_prey {
            2_500
        } else {
            0
        };
        let objective_bonus = prey_bonus
            + enemy_vip_bonus(world, enemy.is_vip, 3_000)
            + enemy_ball_carrier_bonus(world, bot_team, enemy.position, 1_500);
        let heuristic_score = role_priority
            + objective_bonus
            + low_hp_bonus
            + in_range_bonus
            + damage_modifier_score_adjustment(avg_dmg_mod)
            - (dist / 8);
        let stickiness_bonus = if is_prev_target {
            RANGED_FOCUS_STICKINESS_BONUS
        } else {
            0
        };
        let urgent_bonus = if is_urgent {
            URGENT_EXPLOSIVE_THREAT_BONUS
        } else {
            0
        };
        let score = if params.use_learned_policy && params.policy_weight_pct > 0 {
            let w = params.policy_weight_pct.clamp(0, 100);
            let t_feats = extract_target_features_view(
                world,
                roles,
                ranged_center,
                ranged_z,
                max_range,
                false,
                idx,
            );
            let learned = policy.score_target(&t_feats);
            ((heuristic_score * (100 - w / 2)) / 100)
                + ((learned * 2 * w) / 100)
                + stickiness_bonus
                + urgent_bonus
        } else {
            heuristic_score + stickiness_bonus + urgent_bonus
        };
        if best_target.is_none_or(|(b, _, _)| score > b) {
            best_target = Some((score, idx, is_urgent));
        }
    }

    let Some((_, target_idx, target_is_urgent)) = best_target else {
        return Vec::new();
    };
    let Some(target) = world.unit(target_idx) else {
        return Vec::new();
    };
    let target_pos = target.position;
    let target_z = target.z.max(world.sample_ground_z(target_pos));
    let target_id = target.id;
    if let Some((last_id, last_tick)) = memory.last_ranged_target {
        let elapsed = tick.saturating_sub(last_tick);
        if last_id == target_id && elapsed < RANGED_FOCUS_SAME_TARGET_COOLDOWN_TICKS {
            return Vec::new();
        }
        let urgent_override = target_is_urgent && !prev_target_is_urgent;
        if last_id != target_id
            && prev_target_alive_in_window
            && elapsed < RANGED_FOCUS_SWITCH_COOLDOWN_TICKS
            && !urgent_override
        {
            return Vec::new();
        }
    }

    let target_mods = world.unit_damage_modifiers(target_idx);
    let obj_goal = objective_advance_goal(strategic_plan);
    let attackers: Vec<u16> = focused_ranged
        .into_iter()
        .filter_map(|idx| {
            let u = world.unit(idx)?;
            if u.in_melee_swing {
                return None;
            }
            let profile = roles.unit_profile(world, idx);
            let mask = profile.primary_damage_mod_mask;
            if effective_damage_modifier(mask, &target_mods) <= 0 {
                return None;
            }
            let unit_dist = distance2d(target_pos.0 - u.position.0, target_pos.1 - u.position.1);
            let allowed_range = if target_is_urgent {
                profile.max_range + WORLD_UNITS_PER_CELL
            } else {
                profile.max_range
            };
            if unit_dist > allowed_range {
                return None;
            }
            if !target_is_urgent && let Some((obj_pos, obj_radius)) = obj_goal {
                let unit_obj_dist = distance2d(u.position.0 - obj_pos.0, u.position.1 - obj_pos.1);
                let target_obj_dist =
                    distance2d(target_pos.0 - obj_pos.0, target_pos.1 - obj_pos.1);
                let comfortable_range =
                    ((profile.max_range * 2) / 3).min(12 * WORLD_UNITS_PER_CELL);
                if unit_obj_dist > obj_radius + 8 * WORLD_UNITS_PER_CELL
                    && target_obj_dist > obj_radius + 6 * WORLD_UNITS_PER_CELL
                    && unit_dist > comfortable_range
                {
                    return None;
                }
            }
            if has_friendly_blocking_ranged_shot_view(world, bot_team, idx, u.position, target_pos)
            {
                return None;
            }
            if u.has_target_order {
                if u.target_slot == Some(target_idx) {
                    return None;
                }
                if let Some(cur_slot) = u.target_slot
                    && let Some(cur_enemy) = world.unit(cur_slot)
                    && cur_enemy.is_enemy_perceivable(world, bot_team)
                    && distance2d(
                        cur_enemy.position.0 - u.position.0,
                        cur_enemy.position.1 - u.position.1,
                    ) <= profile.max_range + WORLD_UNITS_PER_CELL
                    && !(target_is_urgent
                        && !is_urgent_explosive_threat(
                            world,
                            roles,
                            snapshot,
                            cur_slot,
                            cur_enemy.position,
                        ))
                {
                    return None;
                }
            }
            if params.enable_ballistic_los {
                let sz = u.z.max(world.sample_ground_z(u.position));
                if !world.has_clear_ballistic_los(u.position, sz, target_pos, target_z, false) {
                    return None;
                }
            }
            Some(u.id)
        })
        .collect();
    if attackers.is_empty() {
        return Vec::new();
    }

    if let Some(pkt) = encoder.encode_target(bot_net_id, 0, &attackers, &[target_id]) {
        memory.last_ranged_target = Some((target_id, tick));
        return vec![pkt];
    }
    Vec::new()
}

pub(super) fn handle_melee_assault_focus<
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
        focus_pos,
        roles,
        snapshot,
        memory,
        ..
    } = ctx;
    let (tick, bot_net_id, bot_team, focus_pos) = (*tick, *bot_net_id, *bot_team, *focus_pos);
    let (world, encoder, params, policy, snapshot) =
        (*world, *encoder, *params, *policy, *snapshot);

    if budget_left == 0 || snapshot.friendly_vanguard.is_empty() {
        return Vec::new();
    }
    if let Some((_, last_tick)) = memory.last_melee_target
        && tick.saturating_sub(last_tick) < MELEE_POUNCE_GLOBAL_COOLDOWN_TICKS
    {
        return Vec::new();
    }
    let ready_melee: Vec<usize> = snapshot
        .friendly_vanguard
        .iter()
        .copied()
        .filter(|&idx| {
            let Some(u) = world.unit(idx) else {
                return false;
            };
            if memory.is_unit_micro_moving(u.id, tick)
                || distance2d(u.position.0 - focus_pos.0, u.position.1 - focus_pos.1)
                    > params.attention_radius_wu
            {
                return false;
            }
            if u.in_melee_swing || (world.game_type() == GAME_TYPE_ASSASSIN && u.is_vip) {
                return false;
            }
            if u.has_target_order
                && let Some(t) = u.target_slot
                && let Some(tu) = world.unit(t)
                && tu.is_enemy_perceivable(world, bot_team)
            {
                let mask = roles.unit_profile(world, idx).primary_damage_mod_mask;
                let cur_mod = effective_damage_modifier(mask, &world.unit_damage_modifiers(t));
                let d = distance2d(tu.position.0 - u.position.0, tu.position.1 - u.position.1);
                let can_switch_from_healthy_melee = roles.unit_profile(world, t).role
                    == UnitRole::MeleeVanguard
                    && tu.hp_percent() > 80
                    && enemy_vip_bonus(world, tu.is_vip, 1) == 0;
                if cur_mod > 0 && d <= 4 * WORLD_UNITS_PER_CELL && !can_switch_from_healthy_melee {
                    return false;
                }
            }
            true
        })
        .collect();
    if ready_melee.is_empty() {
        return Vec::new();
    }

    let melee_center = unit_centerpoint(world, &ready_melee);
    let melee_z = world.sample_ground_z(melee_center);
    let pounce_window = 5 * WORLD_UNITS_PER_CELL + 256;
    let max_line_reach = 10 * WORLD_UNITS_PER_CELL;
    let explosive_hazards: Vec<FlightHazard> = (0..world.flight_count())
        .filter_map(|idx| world.flight(idx))
        .filter(|proj| proj.explosive_blast_radius.is_some())
        .filter_map(|proj| inspect_flight_hazard(world, &proj))
        .collect();
    let enemy_melee_positions: Vec<(i32, i32)> = (0..world.unit_count())
        .filter_map(|e_idx| {
            let eu = world.unit(e_idx)?;
            (eu.is_enemy_perceivable(world, bot_team)
                && roles.unit_profile(world, e_idx).role == UnitRole::MeleeVanguard)
                .then_some(eu.position)
        })
        .collect();
    let friendly_clash_active = snapshot
        .friendly_vanguard
        .iter()
        .filter(|&&f_idx| {
            world.unit(f_idx).is_some_and(|fu| {
                fu.alive
                    && enemy_melee_positions.iter().any(|&epos| {
                        distance2d(fu.position.0 - epos.0, fu.position.1 - epos.1)
                            <= 2 * WORLD_UNITS_PER_CELL + 256
                    })
            })
        })
        .count()
        >= 2;
    let mut best_target: Option<(i32, usize, bool)> = None;
    for idx in 0..world.unit_count() {
        let Some(enemy) = world.unit(idx) else {
            continue;
        };
        if !enemy.is_enemy_perceivable(world, bot_team) {
            continue;
        };
        let target_mods = world.unit_damage_modifiers(idx);
        let mut can_damage_count = 0i32;
        let mut mod_sum = 0i32;
        for &m_idx in &ready_melee {
            let mask = roles.unit_profile(world, m_idx).primary_damage_mod_mask;
            let m = effective_damage_modifier(mask, &target_mods);
            if m > 0 {
                can_damage_count += 1;
                mod_sum += i32::from(m);
            }
        }
        if can_damage_count == 0 {
            continue;
        }
        let avg_dmg_mod = (mod_sum / ready_melee.len().max(1) as i32) as i16;
        let ep = roles.unit_profile(world, idx);
        if ep.role == UnitRole::Detonator {
            continue;
        }
        if point_in_any_hazard(enemy.position, &explosive_hazards) {
            continue;
        }
        let dist = distance2d(
            enemy.position.0 - melee_center.0,
            enemy.position.1 - melee_center.1,
        );
        if dist > max_line_reach {
            continue;
        }
        let mut nearest_ready: Option<(i32, (i32, i32))> = None;
        let mut close_ready_4c = 0usize;
        for &m_idx in &ready_melee {
            if let Some(u) = world.unit(m_idx) {
                let d = distance2d(
                    enemy.position.0 - u.position.0,
                    enemy.position.1 - u.position.1,
                );
                if d <= 4 * WORLD_UNITS_PER_CELL {
                    close_ready_4c += 1;
                }
                if nearest_ready.is_none_or(|(bd, _)| d < bd) {
                    nearest_ready = Some((d, u.position));
                }
            }
        }
        let Some((min_ready_dist, nearest_ready_pos)) = nearest_ready else {
            continue;
        };
        if min_ready_dist > pounce_window {
            continue;
        }
        let local_enemy_value =
            local_enemy_value_near(snapshot, enemy.position, 8 * WORLD_UNITS_PER_CELL);
        let any_safe_attacker = ready_melee.iter().any(|&m_idx| {
            world.unit(m_idx).is_some_and(|u| {
                distance2d(
                    enemy.position.0 - u.position.0,
                    enemy.position.1 - u.position.1,
                ) <= 6 * WORLD_UNITS_PER_CELL
                    && !is_isolated_melee_suicide(
                        u.position,
                        enemy.position,
                        local_enemy_value,
                        snapshot,
                    )
            })
        });
        if !any_safe_attacker {
            continue;
        }
        let prey_bonus = if world.game_type() == GAME_TYPE_HUNTING && enemy.is_prey {
            2_000
        } else {
            0
        };
        let objective_bonus = prey_bonus
            + enemy_vip_bonus(world, enemy.is_vip, 2_500)
            + enemy_ball_carrier_bonus(world, bot_team, enemy.position, 1_200);
        if ep.role != UnitRole::MeleeVanguard
            && objective_bonus == 0
            && friendly_clash_active
            && min_ready_dist > 3 * WORLD_UNITS_PER_CELL + 256
        {
            let blockers = enemy_melee_positions
                .iter()
                .filter(|&&epos| {
                    distance2d(epos.0 - nearest_ready_pos.0, epos.1 - nearest_ready_pos.1)
                        + WORLD_UNITS_PER_CELL / 2
                        < min_ready_dist
                        && super::evasion::point_to_segment_distance(
                            epos,
                            nearest_ready_pos,
                            enemy.position,
                        ) <= 2 * WORLD_UNITS_PER_CELL + 256
                })
                .count();
            if blockers >= 2 {
                continue;
            }
        }
        let adjacent_friendly_melee = snapshot
            .friendly_vanguard
            .iter()
            .filter(|&&f_idx| {
                world.unit(f_idx).is_some_and(|fu| {
                    fu.alive
                        && distance2d(
                            fu.position.0 - enemy.position.0,
                            fu.position.1 - enemy.position.1,
                        ) <= 3 * WORLD_UNITS_PER_CELL + 256
                })
            })
            .count() as i32;
        let engaged_front_rank = ep.role == UnitRole::MeleeVanguard
            && objective_bonus == 0
            && adjacent_friendly_melee >= 2
            && close_ready_4c >= 2
            && (enemy.hp_percent() <= 85 || enemy.in_melee_swing);
        if ep.role == UnitRole::MeleeVanguard && objective_bonus == 0 && !engaged_front_rank {
            if enemy.hp_percent() > 40 {
                continue;
            }
            let in_melee_ball = enemy_melee_positions.iter().any(|&other_pos| {
                other_pos != enemy.position
                    && distance2d(
                        other_pos.0 - enemy.position.0,
                        other_pos.1 - enemy.position.1,
                    ) <= 3 * WORLD_UNITS_PER_CELL
            });
            if in_melee_ball {
                continue;
            }
        }
        let (role_bonus, wounded_bonus) = if engaged_front_rank {
            (
                320 + adjacent_friendly_melee.min(4) * 110,
                (100 - enemy.hp_percent()).clamp(0, 100) * 6,
            )
        } else {
            (
                match ep.role {
                    UnitRole::ExplosiveArtillery => 1_400,
                    UnitRole::HealerSupport => 1_100,
                    UnitRole::RangedDirect => 850,
                    UnitRole::MeleeVanguard => 250,
                    UnitRole::Detonator => -5_000,
                } + objective_bonus,
                (100 - enemy.hp_percent()).clamp(0, 100) * 5,
            )
        };
        let heuristic_score =
            role_bonus + wounded_bonus + damage_modifier_score_adjustment(avg_dmg_mod)
                - (min_ready_dist / 4);
        let score = if params.use_learned_policy && params.policy_weight_pct > 0 {
            let w = params.policy_weight_pct.clamp(0, 100);
            let t_feats = extract_target_features_view(
                world,
                roles,
                melee_center,
                melee_z,
                pounce_window,
                false,
                idx,
            );
            let learned = policy.score_target(&t_feats);
            ((heuristic_score * (100 - w / 2)) / 100) + ((learned * w) / 100)
        } else {
            heuristic_score
        };
        if best_target.is_none_or(|(b, _, _)| score > b) {
            best_target = Some((score, idx, engaged_front_rank));
        }
    }

    let Some((_, target_idx, target_engaged_front_rank)) = best_target else {
        return Vec::new();
    };
    let Some(target) = world.unit(target_idx) else {
        return Vec::new();
    };
    let target_id = target.id;
    if let Some((last_id, last_tick)) = memory.last_melee_target
        && last_id == target_id
        && tick.saturating_sub(last_tick) < MELEE_POUNCE_SAME_TARGET_COOLDOWN_TICKS
    {
        return Vec::new();
    }

    let target_pos = target.position;
    let target_role = roles.unit_profile(world, target_idx).role;
    let target_is_high_value = matches!(
        target_role,
        UnitRole::ExplosiveArtillery | UnitRole::HealerSupport
    ) || (world.game_type() == GAME_TYPE_HUNTING && target.is_prey)
        || enemy_vip_bonus(world, target.is_vip, 1) > 0
        || enemy_ball_carrier_bonus(world, bot_team, target_pos, 1) > 0;
    let max_attackers = if target_is_high_value || target_engaged_front_rank {
        3
    } else {
        2
    };
    let max_attacker_dist = if target_engaged_front_rank {
        4 * WORLD_UNITS_PER_CELL
    } else {
        6 * WORLD_UNITS_PER_CELL
    };
    let target_mods = world.unit_damage_modifiers(target_idx);
    let local_enemy_value = local_enemy_value_near(snapshot, target_pos, 8 * WORLD_UNITS_PER_CELL);
    let mut ranked_attackers: Vec<(i32, u16, bool)> = ready_melee
        .into_iter()
        .filter_map(|idx| {
            let u = world.unit(idx)?;
            let mask = roles.unit_profile(world, idx).primary_damage_mod_mask;
            if effective_damage_modifier(mask, &target_mods) <= 0 {
                return None;
            }
            let d = distance2d(u.position.0 - target_pos.0, u.position.1 - target_pos.1);
            if d > max_attacker_dist {
                return None;
            }
            if is_isolated_melee_suicide(u.position, target_pos, local_enemy_value, snapshot) {
                return None;
            }
            if segment_hits_any_hazard(u.position, target_pos, &explosive_hazards) {
                return None;
            }
            let already_on_target = u.has_target_order && u.target_slot == Some(target_idx);
            Some((d, u.id, already_on_target))
        })
        .collect();
    ranked_attackers.sort_by_key(|&(d, id, _)| (d, id));
    let chosen: Vec<(u16, bool)> = ranked_attackers
        .into_iter()
        .take(max_attackers)
        .map(|(_, id, already)| (id, already))
        .collect();
    if chosen.is_empty() || chosen.iter().all(|&(_, already)| already) {
        return Vec::new();
    }
    let attackers: Vec<u16> = chosen.into_iter().map(|(id, _)| id).collect();

    if let Some(pkt) = encoder.encode_target(bot_net_id, 0, &attackers, &[target_id]) {
        memory.last_melee_target = Some((target_id, tick));
        for &uid in &attackers {
            memory
                .melee_focus_until
                .insert(uid, tick + MELEE_FOCUS_PROTECT_TICKS);
        }
        return vec![pkt];
    }
    Vec::new()
}

fn local_enemy_value_near(snapshot: &WorldSnapshot, pos: (i32, i32), radius_wu: i32) -> i32 {
    snapshot
        .enemy_points
        .iter()
        .filter(|&&(epos, _)| distance2d(epos.0 - pos.0, epos.1 - pos.1) <= radius_wu)
        .map(|&(_, val)| val)
        .fold(0i32, i32::saturating_add)
}

fn is_isolated_melee_suicide(
    unit_pos: (i32, i32),
    target_pos: (i32, i32),
    local_enemy_value: i32,
    snapshot: &WorldSnapshot,
) -> bool {
    const SELF_DEFENSE_RANGE_WU: i32 = 3 * WORLD_UNITS_PER_CELL + (WORLD_UNITS_PER_CELL / 2);
    const LOCAL_FORCE_RADIUS_WU: i32 = 8 * WORLD_UNITS_PER_CELL;
    if distance2d(unit_pos.0 - target_pos.0, unit_pos.1 - target_pos.1) <= SELF_DEFENSE_RANGE_WU {
        return false;
    }
    let local_friendly_value: i32 = snapshot
        .friendly_points
        .iter()
        .filter(|&&(fpos, _)| {
            distance2d(fpos.0 - unit_pos.0, fpos.1 - unit_pos.1) <= LOCAL_FORCE_RADIUS_WU
                || distance2d(fpos.0 - target_pos.0, fpos.1 - target_pos.1) <= LOCAL_FORCE_RADIUS_WU
        })
        .map(|&(_, val)| val)
        .fold(0i32, i32::saturating_add);
    local_enemy_value > local_friendly_value.saturating_mul(2)
        && snapshot.our_value > local_friendly_value.saturating_mul(2)
}

pub(super) fn enemy_vip_bonus<W: BotWorldView + ?Sized>(
    world: &W,
    is_vip: bool,
    bonus: i32,
) -> i32 {
    if world.game_type() == GAME_TYPE_ASSASSIN && is_vip {
        bonus
    } else {
        0
    }
}

pub(super) fn enemy_ball_carrier_bonus<W: BotWorldView + ?Sized>(
    world: &W,
    bot_team: i16,
    enemy_pos: (i32, i32),
    bonus: i32,
) -> i32 {
    if !matches!(
        world.game_type(),
        GAME_TYPE_STEAL_THE_BACON | GAME_TYPE_BALLS_ON_PARADE | GAME_TYPE_CAPTURES
    ) {
        return 0;
    }
    for idx in 0..world.objective_flag_count() {
        let Some(flag) = world.objective_flag(idx) else {
            continue;
        };
        if !flag.is_movable_ball {
            continue;
        }
        let enemy_held = flag.holder_team >= 0
            && flag.holder_team != bot_team
            && !world.teams_are_allied(bot_team, flag.holder_team);
        if enemy_held
            && distance2d(enemy_pos.0 - flag.position.0, enemy_pos.1 - flag.position.1)
                <= 2 * WORLD_UNITS_PER_CELL
        {
            return bonus;
        }
    }
    0
}
