use std::collections::BTreeMap;

use mandrake_rec::{CommandPacket, WORLD_UNITS_PER_CELL};
use mandrake_sim::engine_move::distance2d;

use super::artillery::{has_friendly_in_firing_corridor_view, is_impact_wet_with_roll};
use super::ballistics::{friendly_fire_score_projected_view, projected_impact_point_view};
use super::evasion::{point_to_segment_distance, radial_step_away};
use super::focus_fire::{enemy_ball_carrier_bonus, enemy_vip_bonus};
use super::kiting::choose_best_kite_destination;
use super::{
    ActiveWightPop, COMBAT_SPECIAL_COOLDOWN_TICKS, FRIENDLY_DETONATOR_FF_MIN_VALUE,
    HEAL_TARGET_RESERVATION_TICKS, HEALER_SPECIAL_COOLDOWN_TICKS, KITE_MOVE_PROTECT_TICKS,
    MicroTickCtx, RANGED_FOCUS_SWITCH_COOLDOWN_TICKS, SATCHEL_RETREAT_DELAY_TICKS,
    SATCHEL_TRAP_COOLDOWN_TICKS, SCAVENGE_EXPLOSIVE_PRIORITY_THRESHOLD,
    SCAVENGED_CLOSE_IN_COOLDOWN_TICKS, SCAVENGED_CLOSE_IN_DEST_HYSTERESIS_TICKS,
    SCAVENGED_CLOSE_IN_MAX_DIST_WU, SCAVENGED_EQUIP_COOLDOWN_TICKS, SCAVENGED_USE_COOLDOWN_TICKS,
    SPECIAL_COOLDOWN_TICKS, SPECIAL_ORDER_PROTECT_TICKS, SatchelRetreat,
    WIGHT_POP_CARRIER_MAX_RECRUIT_DIST_WU, WIGHT_POP_CARRIER_STAGE_DIST_WU,
    WIGHT_POP_ENEMY_ABORT_DIST_WU, WIGHT_POP_MAX_CARRIERS, WIGHT_POP_OPENING_SECS,
    WIGHT_POP_SCOOP_MAX_SECS, WIGHT_POP_SCOOP_SETTLE_SECS,
};
use crate::commands::{GENERAL_SPECIAL, TARGET_FLAG_SPECIAL};
use crate::params::BotParams;
use crate::roles::{DEFAULT_PROJECTILE_SPEED_WU, RoleCache, UnitRole};
use crate::strategy::GAME_TYPE_ASSASSIN;
use crate::world::{BotCommandEncoder, BotWorldView, HealerAction, UnitSpecialAction};

const SATCHEL_ALLY_LEAD_TICKS: i32 = 20;
const UNTARGETED_SPECIAL_ALLY_LEAD_TICKS: i32 = 12;

#[derive(Debug, Clone, Copy)]
pub(super) struct SpecialWeaponSpec {
    pub min_range_wu: i32,
    pub range_wu: i32,
    pub blast_radius_wu: i32,
    pub projectile_speed: i32,
    pub media_extinguished: bool,
    pub high_arc: bool,
    pub require_high_value_or_cluster: bool,
    pub min_value_threshold: i32,
    pub prefer_ranged_artillery: bool,
    pub preferred_target_id: Option<u16>,
}

#[derive(Debug, Clone, Copy)]
struct UntargetedSpecialSpec {
    origin: (i32, i32),
    effect_radius_wu: i32,
    friendly_fire_hazard: bool,
}

pub(super) fn handle_wight_pop_opening<W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized>(
    ctx: &mut MicroTickCtx<'_, W, E>,
    budget_left: usize,
) -> Vec<CommandPacket> {
    let MicroTickCtx {
        world,
        encoder,
        tick,
        bot_net_id,
        bot_team,
        roles,
        snapshot,
        rng,
        memory,
        ..
    } = ctx;
    let (tick, bot_net_id, bot_team) = (*tick, *bot_net_id, *bot_team);
    let (world, encoder, snapshot) = (*world, *encoder, *snapshot);

    if memory.wight_pop.completed || memory.wight_pop.rolled == Some(false) {
        return Vec::new();
    }

    let tps = world.ticks_per_second().max(1);
    let opening_origin = memory.opening_origin_tick(world.planning_time());
    let opening_elapsed = tick.saturating_sub(opening_origin);
    if opening_elapsed > WIGHT_POP_OPENING_SECS * tps {
        memory.wight_pop.active = None;
        memory.wight_pop.completed = true;
        return Vec::new();
    }

    let enemy_near =
        |pos: (i32, i32)| -> bool {
            snapshot.enemy_points.iter().any(|&(ep, _)| {
                distance2d(ep.0 - pos.0, ep.1 - pos.1) <= WIGHT_POP_ENEMY_ABORT_DIST_WU
            }) || (0..world.unit_count()).any(|idx| {
                world.unit(idx).is_some_and(|u| {
                    u.is_enemy_perceivable(world, bot_team)
                        && distance2d(u.position.0 - pos.0, u.position.1 - pos.1)
                            <= WIGHT_POP_ENEMY_ABORT_DIST_WU
                })
            })
        };

    if memory.wight_pop.active.is_none() {
        if snapshot.friendly_detonators.is_empty() || snapshot.friendly_healers.is_empty() {
            return Vec::new();
        }

        let ready_healers: Vec<(usize, u16, (i32, i32))> = snapshot
            .friendly_healers
            .iter()
            .copied()
            .filter_map(|idx| {
                let u = world.unit(idx)?;
                let action = world.healer_action(idx)?;
                match action {
                    HealerAction::Ready { untargeted: false }
                    | HealerAction::EquipInventorySlot { .. } => Some((idx, u.id, u.position)),
                    HealerAction::Ready { untargeted: true } => None,
                }
            })
            .collect();
        if ready_healers.is_empty() {
            return Vec::new();
        }

        let undead_wights: Vec<(usize, u16, (i32, i32))> = snapshot
            .friendly_detonators
            .iter()
            .copied()
            .filter_map(|idx| {
                let u = world.unit(idx)?;
                let p = roles.unit_profile(world, idx);
                (p.role == UnitRole::Detonator && p.is_undead).then_some((idx, u.id, u.position))
            })
            .collect();
        if undead_wights.is_empty() {
            return Vec::new();
        }

        let all_carriers: Vec<(usize, u16, (i32, i32))> = snapshot
            .friendly_vanguard
            .iter()
            .chain(snapshot.friendly_ranged.iter())
            .copied()
            .filter_map(|idx| {
                let u = world.unit(idx)?;
                let p = roles.unit_profile(world, idx);
                p.can_throw_carried.then_some((idx, u.id, u.position))
            })
            .collect();
        if all_carriers.is_empty() {
            return Vec::new();
        }

        let Some(&(wight_idx, wight_id, wight_pos)) =
            undead_wights.iter().min_by_key(|&&(_, wid, wpos)| {
                let min_h = ready_healers
                    .iter()
                    .map(|&(_, _, hpos)| distance2d(wpos.0 - hpos.0, wpos.1 - hpos.1))
                    .min()
                    .unwrap_or(i32::MAX);
                (min_h, wid)
            })
        else {
            return Vec::new();
        };
        let _ = wight_idx;

        if enemy_near(wight_pos) {
            memory.wight_pop.completed = true;
            return Vec::new();
        }

        let rolled = match memory.wight_pop.rolled {
            Some(v) => v,
            None => {
                let v = rng.next_range(0, 100) < 50;
                memory.wight_pop.rolled = Some(v);
                v
            }
        };
        if !rolled {
            memory.wight_pop.completed = true;
            return Vec::new();
        }

        let Some(&(_, healer_id, _)) = ready_healers.iter().min_by_key(|&&(_, hid, hpos)| {
            (distance2d(wight_pos.0 - hpos.0, wight_pos.1 - hpos.1), hid)
        }) else {
            return Vec::new();
        };

        let mut nearby_carriers: Vec<(i32, u16)> = all_carriers
            .iter()
            .filter_map(|&(_, cid, cpos)| {
                let d = distance2d(wight_pos.0 - cpos.0, wight_pos.1 - cpos.1);
                (d <= WIGHT_POP_CARRIER_MAX_RECRUIT_DIST_WU).then_some((d, cid))
            })
            .collect();
        if nearby_carriers.is_empty() {
            nearby_carriers = all_carriers
                .iter()
                .map(|&(_, cid, cpos)| {
                    (distance2d(wight_pos.0 - cpos.0, wight_pos.1 - cpos.1), cid)
                })
                .collect();
        }
        nearby_carriers.sort_unstable();
        let carrier_ids: Vec<u16> = nearby_carriers
            .into_iter()
            .take(WIGHT_POP_MAX_CARRIERS)
            .map(|(_, cid)| cid)
            .collect();

        memory.wight_pop.active = Some(ActiveWightPop {
            wight_id,
            healer_id,
            carrier_ids,
            pop_pos: wight_pos,
            popped_at_tick: None,
            carriers_staged_until: 0,
        });
    }

    let Some(mut state) = memory.wight_pop.active.clone() else {
        return Vec::new();
    };

    let live_wight = snapshot
        .friendly_detonators
        .iter()
        .copied()
        .find_map(|idx| {
            let u = world.unit(idx)?;
            (u.id == state.wight_id).then_some((idx, u))
        });

    if let Some((_, wight)) = live_wight {
        state.pop_pos = wight.position;
    }

    if enemy_near(state.pop_pos) {
        memory.wight_pop.active = None;
        memory.wight_pop.completed = true;
        return Vec::new();
    }

    let mut out = Vec::new();

    if let Some((wight_idx, wight)) = live_wight {
        let live_healer = snapshot.friendly_healers.iter().copied().find_map(|idx| {
            let u = world.unit(idx)?;
            (u.id == state.healer_id).then_some((idx, u))
        });
        let Some((healer_idx, healer)) = live_healer else {
            memory.wight_pop.active = None;
            memory.wight_pop.completed = true;
            return Vec::new();
        };

        let Some(action) = world.healer_action(healer_idx) else {
            memory.wight_pop.active = None;
            memory.wight_pop.completed = true;
            return Vec::new();
        };

        if out.len() < budget_left
            && tick >= memory.special_until.get(&healer.id).copied().unwrap_or(0)
            && !(healer.has_target_order && healer.target_slot == Some(wight_idx))
        {
            match action {
                HealerAction::EquipInventorySlot {
                    projectile_def_index,
                    slot,
                } => {
                    if projectile_def_index >= 0
                        && let Some(pkt) = encoder.encode_inventory(
                            bot_net_id,
                            projectile_def_index,
                            slot,
                            &[healer.id],
                        )
                    {
                        memory.special_until.insert(healer.id, tick + 10);
                        out.push(pkt);
                    }
                }
                HealerAction::Ready { untargeted: false } => {
                    if let Some(pkt) = encoder.encode_target(
                        bot_net_id,
                        TARGET_FLAG_SPECIAL,
                        &[healer.id],
                        &[wight.id],
                    ) {
                        memory
                            .special_until
                            .insert(healer.id, tick + SPECIAL_COOLDOWN_TICKS);
                        memory
                            .special_order_protect_until
                            .insert(healer.id, tick + SPECIAL_ORDER_PROTECT_TICKS);
                        out.push(pkt);
                    }
                }
                HealerAction::Ready { untargeted: true } => {
                    memory.wight_pop.active = None;
                    memory.wight_pop.completed = true;
                    return Vec::new();
                }
            }
        }

        if out.len() < budget_left && tick >= state.carriers_staged_until {
            let far_carriers: Vec<u16> = snapshot
                .friendly_vanguard
                .iter()
                .chain(snapshot.friendly_ranged.iter())
                .copied()
                .filter_map(|idx| {
                    let u = world.unit(idx)?;
                    if !state.carrier_ids.contains(&u.id) || memory.is_unit_micro_moving(u.id, tick)
                    {
                        return None;
                    }
                    let d = distance2d(
                        u.position.0 - wight.position.0,
                        u.position.1 - wight.position.1,
                    );
                    (d > WIGHT_POP_CARRIER_STAGE_DIST_WU).then_some(u.id)
                })
                .collect();
            if !far_carriers.is_empty()
                && let Some(pkt) = encoder.encode_movement(
                    bot_net_id,
                    &far_carriers,
                    &[wight.position],
                    None,
                    None,
                )
            {
                state.carriers_staged_until = tick + 60;
                out.push(pkt);
            }
        }

        memory.wight_pop.active = Some(state);
    } else {
        let popped_at = *state.popped_at_tick.get_or_insert(tick);
        let since_pop = tick.saturating_sub(popped_at);
        if since_pop >= WIGHT_POP_SCOOP_MAX_SECS * tps {
            memory.wight_pop.active = None;
            memory.wight_pop.completed = true;
        } else if since_pop >= WIGHT_POP_SCOOP_SETTLE_SECS * tps {
            let pus_nearby = world.pickable_items().iter().any(|item| {
                (item.is_explosive || item.priority >= SCAVENGE_EXPLOSIVE_PRIORITY_THRESHOLD)
                    && distance2d(
                        item.position.0 - state.pop_pos.0,
                        item.position.1 - state.pop_pos.1,
                    ) <= 10 * WORLD_UNITS_PER_CELL
            });
            let carrier_picking_up = state.carrier_ids.iter().any(|&cid| {
                memory
                    .pickup_move_until
                    .get(&cid)
                    .is_some_and(|r| tick < r.until)
            });
            if !pus_nearby && !carrier_picking_up {
                memory.wight_pop.active = None;
                memory.wight_pop.completed = true;
            } else {
                memory.wight_pop.active = Some(state);
            }
        } else {
            memory.wight_pop.active = Some(state);
        }
    }

    out
}

pub(super) fn handle_healer_specials<W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized>(
    ctx: &mut MicroTickCtx<'_, W, E>,
    budget_left: usize,
) -> Vec<CommandPacket> {
    let MicroTickCtx {
        world,
        encoder,
        tick,
        bot_net_id,
        params,
        roles,
        snapshot,
        memory,
        ..
    } = ctx;
    let (tick, bot_net_id) = (*tick, *bot_net_id);
    let (world, encoder, params, snapshot) = (*world, *encoder, *params, *snapshot);

    if budget_left == 0 || snapshot.friendly_healers.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let hp_threshold = params.heal_hp_threshold_pct.clamp(25, 90);
    memory.healed_target_until.retain(|_, until| tick < *until);

    let candidates: Vec<(usize, u16, i32)> = snapshot
        .friendly_vanguard
        .iter()
        .chain(snapshot.friendly_ranged.iter())
        .chain(snapshot.friendly_artillery.iter())
        .chain(snapshot.friendly_healers.iter())
        .chain(snapshot.friendly_vips.iter())
        .copied()
        .filter_map(|idx| {
            let u = world.unit(idx)?;
            let pct = u.hp_percent();
            let is_assassin_vip = world.game_type() == GAME_TYPE_ASSASSIN && u.is_vip;
            let unit_threshold = if is_assassin_vip {
                hp_threshold.max(90)
            } else {
                hp_threshold
            };
            if pct >= unit_threshold {
                return None;
            }
            let profile = roles.unit_profile(world, idx);
            if profile.is_undead {
                return None;
            }
            if tick < memory.healed_target_until.get(&u.id).copied().unwrap_or(0) {
                return None;
            }
            let vip_bonus = if is_assassin_vip { 10_000 } else { 0 };
            let missing_priority = (100 - pct) * (profile.unit_weight / 10).max(10) + vip_bonus;
            Some((idx, u.id, missing_priority))
        })
        .collect();

    if candidates.is_empty() {
        return Vec::new();
    }

    for &healer_idx in &snapshot.friendly_healers {
        if out.len() >= budget_left {
            break;
        }
        let Some(healer) = world.unit(healer_idx) else {
            continue;
        };
        let healer_id = healer.id;
        if tick < memory.special_until.get(&healer_id).copied().unwrap_or(0) {
            continue;
        }
        if healer.has_target_order {
            continue;
        }

        let Some(&(wounded_idx, wounded_id, _)) = candidates
            .iter()
            .filter(|&&(idx, uid, _)| {
                tick >= memory.healed_target_until.get(&uid).copied().unwrap_or(0)
                    && world.unit(idx).is_some_and(|u| {
                        distance2d(
                            u.position.0 - healer.position.0,
                            u.position.1 - healer.position.1,
                        ) <= 14 * WORLD_UNITS_PER_CELL
                    })
            })
            .max_by_key(|&&(idx, _, prio)| {
                let pos = world.unit(idx).map_or(healer.position, |u| u.position);
                let dist = distance2d(pos.0 - healer.position.0, pos.1 - healer.position.1);
                prio - dist / 16
            })
        else {
            continue;
        };

        match world.healer_action(healer_idx) {
            Some(HealerAction::EquipInventorySlot {
                projectile_def_index,
                slot,
            }) => {
                if projectile_def_index >= 0
                    && let Some(pkt) = encoder.encode_inventory(
                        bot_net_id,
                        projectile_def_index,
                        slot,
                        &[healer_id],
                    )
                {
                    memory.special_until.insert(healer_id, tick + 10);
                    out.push(pkt);
                }
            }
            Some(HealerAction::Ready { untargeted }) => {
                let pkt = if untargeted {
                    encoder.encode_general(bot_net_id, GENERAL_SPECIAL, &[healer_id])
                } else if let Some(wounded) = world.unit(wounded_idx) {
                    encoder.encode_target(
                        bot_net_id,
                        TARGET_FLAG_SPECIAL,
                        &[healer_id],
                        &[wounded.id],
                    )
                } else {
                    None
                };
                if let Some(pkt) = pkt {
                    memory
                        .special_until
                        .insert(healer_id, tick + HEALER_SPECIAL_COOLDOWN_TICKS);
                    memory
                        .special_order_protect_until
                        .insert(healer_id, tick + SPECIAL_ORDER_PROTECT_TICKS);
                    if !untargeted {
                        memory
                            .healed_target_until
                            .insert(wounded_id, tick + HEAL_TARGET_RESERVATION_TICKS);
                    }
                    out.push(pkt);
                }
            }
            None => {}
        }
    }

    out
}

pub(super) fn handle_satchel_traps<W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized>(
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
        snapshot,
        memory,
        ..
    } = ctx;
    let (tick, bot_net_id, bot_team, focus_pos) = (*tick, *bot_net_id, *bot_team, *focus_pos);
    let (world, encoder, params, terrain, snapshot) =
        (*world, *encoder, *params, *terrain, *snapshot);

    if budget_left == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();

    let due_retreats: Vec<(u16, SatchelRetreat)> = memory
        .pending_satchel_retreat
        .iter()
        .filter(|&(_, r)| tick >= r.execute_at)
        .map(|(&id, &r)| (id, r))
        .collect();
    for (unit_id, retreat) in due_retreats {
        if out.len() >= budget_left {
            break;
        }
        if tick >= retreat.execute_at + 40 {
            memory.pending_satchel_retreat.remove(&unit_id);
            continue;
        }
        let unit = (0..world.unit_count())
            .filter_map(|idx| world.unit(idx))
            .find(|u| u.id == unit_id && u.alive);
        let Some(u) = unit else {
            memory.pending_satchel_retreat.remove(&unit_id);
            continue;
        };
        let dist = distance2d(
            u.position.0 - retreat.drop_pos.0,
            u.position.1 - retreat.drop_pos.1,
        );
        if dist > retreat.blast_radius + WORLD_UNITS_PER_CELL {
            memory.pending_satchel_retreat.remove(&unit_id);
            continue;
        }
        if u.in_melee_swing {
            continue;
        }
        let step = (retreat.blast_radius + 2 * WORLD_UNITS_PER_CELL).max(params.kite_step_wu);
        let raw_dest = radial_step_away(u.position, retreat.drop_pos, step);
        let dest = choose_best_kite_destination(terrain, u.position, raw_dest, retreat.drop_pos);
        if let Some(pkt) = encoder.encode_movement(bot_net_id, &[unit_id], &[dest], None, None) {
            memory
                .kite_move_until
                .insert(unit_id, tick + KITE_MOVE_PROTECT_TICKS);
            memory.pending_satchel_retreat.remove(&unit_id);
            out.push(pkt);
        }
    }

    if out.len() >= budget_left {
        return out;
    }

    let objective_positions: Vec<(i32, i32)> = (0..world.objective_flag_count())
        .filter_map(|idx| world.objective_flag(idx))
        .map(|f| f.position)
        .collect();

    let candidates = snapshot
        .friendly_artillery
        .iter()
        .chain(snapshot.friendly_ranged.iter())
        .chain(snapshot.friendly_vanguard.iter())
        .copied();

    for u_idx in candidates {
        if out.len() >= budget_left {
            break;
        }
        let Some(u) = world.unit(u_idx) else {
            continue;
        };
        if u.in_melee_swing
            || memory.is_unit_micro_moving(u.id, tick)
            || tick
                < memory
                    .satchel_cooldown_until
                    .get(&u.id)
                    .copied()
                    .unwrap_or(0)
        {
            continue;
        }
        if !memory.is_unit_held_for_wight_pop(u.id)
            && distance2d(u.position.0 - focus_pos.0, u.position.1 - focus_pos.1)
                > params.attention_radius_wu
        {
            continue;
        }
        let Some(action) = world.satchel_trap_action(u_idx) else {
            continue;
        };

        let (deploy_range, blast_radius) = match action {
            UnitSpecialAction::EquipInventorySlot {
                range_wu,
                blast_radius_wu,
                ..
            }
            | UnitSpecialAction::ReadyTargeted {
                range_wu,
                blast_radius_wu,
                ..
            } => (
                range_wu.max(WORLD_UNITS_PER_CELL),
                blast_radius_wu.max(2 * WORLD_UNITS_PER_CELL),
            ),
            UnitSpecialAction::ReadyUntargeted {
                effect_radius_wu, ..
            } => (
                WORLD_UNITS_PER_CELL,
                effect_radius_wu.max(2 * WORLD_UNITS_PER_CELL),
            ),
        };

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
            if nearest_enemy.is_none_or(|(bd, _)| d < bd) {
                nearest_enemy = Some((d, enemy.position));
            }
        }

        let enemy_approaching = nearest_enemy.is_some_and(|(d, _)| {
            (2 * WORLD_UNITS_PER_CELL..=7 * WORLD_UNITS_PER_CELL).contains(&d)
        });
        let near_contested_objective = objective_positions.iter().any(|&obj_pos| {
            distance2d(u.position.0 - obj_pos.0, u.position.1 - obj_pos.1)
                <= 4 * WORLD_UNITS_PER_CELL
                && nearest_enemy.is_some_and(|(_, epos)| {
                    distance2d(epos.0 - obj_pos.0, epos.1 - obj_pos.1) <= 12 * WORLD_UNITS_PER_CELL
                })
        });

        if !enemy_approaching && !near_contested_objective {
            continue;
        }

        let drop_pos = if let Some((edist, epos)) = nearest_enemy
            && deploy_range >= WORLD_UNITS_PER_CELL
            && edist > WORLD_UNITS_PER_CELL
        {
            let step = deploy_range.min(2 * WORLD_UNITS_PER_CELL).min(edist / 2);
            let dx = epos.0 - u.position.0;
            let dy = epos.1 - u.position.1;
            let len = distance2d(dx, dy).max(1);
            (
                u.position.0 + ((i64::from(dx) * i64::from(step)) / i64::from(len)) as i32,
                u.position.1 + ((i64::from(dy) * i64::from(step)) / i64::from(len)) as i32,
            )
        } else {
            u.position
        };

        if world.is_point_wet_for_explosives(drop_pos) {
            continue;
        }

        let safe_radius = blast_radius + params.ff_margin_wu.max(WORLD_UNITS_PER_CELL);
        let friendly_in_blast = (0..world.unit_count()).any(|idx| {
            idx != u_idx
                && world.unit(idx).is_some_and(|other| {
                    if !other.is_friendly_or_allied_present(world, bot_team) {
                        return false;
                    }
                    let d_ally = if other.velocity != (0, 0) {
                        let proj = (
                            other.position.0.saturating_add(
                                other.velocity.0.saturating_mul(SATCHEL_ALLY_LEAD_TICKS),
                            ),
                            other.position.1.saturating_add(
                                other.velocity.1.saturating_mul(SATCHEL_ALLY_LEAD_TICKS),
                            ),
                        );
                        point_to_segment_distance(drop_pos, other.position, proj)
                    } else {
                        distance2d(other.position.0 - drop_pos.0, other.position.1 - drop_pos.1)
                    };
                    d_ally <= safe_radius
                })
        });
        if friendly_in_blast {
            continue;
        }

        match action {
            UnitSpecialAction::EquipInventorySlot {
                projectile_def_index,
                slot,
                ..
            } => {
                if projectile_def_index >= 0
                    && let Some(pkt) =
                        encoder.encode_inventory(bot_net_id, projectile_def_index, slot, &[u.id])
                {
                    memory
                        .satchel_cooldown_until
                        .insert(u.id, tick + SCAVENGED_EQUIP_COOLDOWN_TICKS);
                    out.push(pkt);
                }
            }
            UnitSpecialAction::ReadyTargeted {
                use_special_flag, ..
            } => {
                if let Some(pkt) =
                    encoder.encode_attack_location(bot_net_id, drop_pos, use_special_flag, &[u.id])
                {
                    memory
                        .satchel_cooldown_until
                        .insert(u.id, tick + SATCHEL_TRAP_COOLDOWN_TICKS);
                    if distance2d(u.position.0 - drop_pos.0, u.position.1 - drop_pos.1)
                        <= blast_radius + WORLD_UNITS_PER_CELL / 2
                    {
                        memory.pending_satchel_retreat.insert(
                            u.id,
                            SatchelRetreat {
                                execute_at: tick + SATCHEL_RETREAT_DELAY_TICKS,
                                drop_pos,
                                blast_radius,
                            },
                        );
                    }
                    out.push(pkt);
                }
            }
            UnitSpecialAction::ReadyUntargeted { .. } => {
                if let Some(pkt) = encoder.encode_general(bot_net_id, GENERAL_SPECIAL, &[u.id]) {
                    memory
                        .satchel_cooldown_until
                        .insert(u.id, tick + SATCHEL_TRAP_COOLDOWN_TICKS);
                    memory.pending_satchel_retreat.insert(
                        u.id,
                        SatchelRetreat {
                            execute_at: tick + SATCHEL_RETREAT_DELAY_TICKS,
                            drop_pos: u.position,
                            blast_radius,
                        },
                    );
                    out.push(pkt);
                }
            }
        }
    }

    out
}

struct SpecialTargetBatch {
    unit_ids: Vec<u16>,
    impact_pos: (i32, i32),
    use_special_flag: bool,
    has_ranged: bool,
}

struct SpecialAttackLocBatch {
    impact_pos: (i32, i32),
    unit_ids: Vec<u16>,
}

pub(super) fn handle_scavenged_items<W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized>(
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
        roles,
        snapshot,
        memory,
        ..
    } = ctx;
    let (tick, bot_net_id, bot_team, focus_pos) = (*tick, *bot_net_id, *bot_team, *focus_pos);
    let (world, encoder, params, snapshot) = (*world, *encoder, *params, *snapshot);

    if budget_left == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let candidates = snapshot
        .friendly_vanguard
        .iter()
        .chain(snapshot.friendly_ranged.iter())
        .chain(snapshot.friendly_artillery.iter())
        .copied();

    let mut equip_batches: BTreeMap<(i16, i16), Vec<u16>> = BTreeMap::new();
    let mut target_batches: BTreeMap<(u16, u16), SpecialTargetBatch> = BTreeMap::new();
    let mut attack_loc_batches: BTreeMap<(u16, bool), SpecialAttackLocBatch> = BTreeMap::new();
    let mut untargeted_units: Vec<u16> = Vec::new();

    for u_idx in candidates {
        let Some(u) = world.unit(u_idx) else {
            continue;
        };
        if u.in_melee_swing
            || memory.is_unit_micro_moving(u.id, tick)
            || tick
                < memory
                    .scavenged_cooldown_until
                    .get(&u.id)
                    .copied()
                    .unwrap_or(0)
        {
            continue;
        }
        if !memory.is_unit_held_for_wight_pop(u.id)
            && distance2d(u.position.0 - focus_pos.0, u.position.1 - focus_pos.1)
                > params.attention_radius_wu
        {
            continue;
        }
        let Some(action) = world.scavenged_item_action(u_idx) else {
            continue;
        };

        match action {
            UnitSpecialAction::EquipInventorySlot {
                projectile_def_index,
                slot,
                range_wu,
                blast_radius_wu,
                media_extinguished,
                high_arc,
                untargeted,
            } => {
                if projectile_def_index < 0 {
                    continue;
                }
                let has_target = if untargeted {
                    evaluate_untargeted_special(
                        world,
                        roles,
                        bot_team,
                        u_idx,
                        UntargetedSpecialSpec {
                            origin: u.position,
                            effect_radius_wu: range_wu
                                .max(blast_radius_wu)
                                .max(2 * WORLD_UNITS_PER_CELL),
                            friendly_fire_hazard: blast_radius_wu > 0,
                        },
                        params,
                    )
                    .is_some_and(|(val, _)| val > 0)
                } else {
                    find_best_safe_special_target(
                        world,
                        roles,
                        bot_team,
                        u_idx,
                        &SpecialWeaponSpec {
                            min_range_wu: 0,
                            range_wu,
                            blast_radius_wu,
                            projectile_speed: DEFAULT_PROJECTILE_SPEED_WU,
                            media_extinguished,
                            high_arc,
                            require_high_value_or_cluster: false,
                            min_value_threshold: 0,
                            prefer_ranged_artillery: blast_radius_wu > 0,
                            preferred_target_id: None,
                        },
                        params,
                    )
                    .is_some()
                };
                if has_target {
                    equip_batches
                        .entry((projectile_def_index, slot))
                        .or_default()
                        .push(u.id);
                }
            }
            UnitSpecialAction::ReadyTargeted {
                min_range_wu,
                range_wu,
                blast_radius_wu,
                projectile_speed,
                media_extinguished,
                high_arc,
                attack_location_only,
                use_special_flag,
            } => {
                let prefer_ranged = blast_radius_wu > 0;
                let spec = SpecialWeaponSpec {
                    min_range_wu,
                    range_wu,
                    blast_radius_wu,
                    projectile_speed,
                    media_extinguished,
                    high_arc,
                    require_high_value_or_cluster: false,
                    min_value_threshold: 0,
                    prefer_ranged_artillery: prefer_ranged,
                    preferred_target_id: None,
                };
                let Some((target_idx, target_id, impact_pos)) =
                    find_best_safe_special_target(world, roles, bot_team, u_idx, &spec, params)
                else {
                    if out.len() < budget_left
                        && prefer_ranged
                        && let Some(move_pos) = find_scavenged_close_in_position(
                            world, roles, bot_team, u_idx, &spec, params,
                        )
                    {
                        let same_dest_recent = memory.scavenged_move_dest.get(&u.id).is_some_and(
                            |&(prev_pos, until)| {
                                tick < until
                                    && distance2d(move_pos.0 - prev_pos.0, move_pos.1 - prev_pos.1)
                                        < 2 * WORLD_UNITS_PER_CELL
                            },
                        );
                        if !same_dest_recent
                            && let Some(pkt) = encoder.encode_movement(
                                bot_net_id,
                                &[u.id],
                                &[move_pos],
                                None,
                                None,
                            )
                        {
                            memory
                                .scavenged_move_until
                                .insert(u.id, tick + SCAVENGED_CLOSE_IN_COOLDOWN_TICKS);
                            memory
                                .scavenged_cooldown_until
                                .insert(u.id, tick + SCAVENGED_CLOSE_IN_COOLDOWN_TICKS);
                            memory.scavenged_move_dest.insert(
                                u.id,
                                (move_pos, tick + SCAVENGED_CLOSE_IN_DEST_HYSTERESIS_TICKS),
                            );
                            out.push(pkt);
                        }
                    }
                    continue;
                };
                if attack_location_only {
                    if u.has_attack_location_order
                        && distance2d(
                            u.attack_location.0 - impact_pos.0,
                            u.attack_location.1 - impact_pos.1,
                        ) <= WORLD_UNITS_PER_CELL
                    {
                        continue;
                    }
                    attack_loc_batches
                        .entry((target_id, use_special_flag))
                        .or_insert_with(|| SpecialAttackLocBatch {
                            impact_pos,
                            unit_ids: Vec::new(),
                        })
                        .unit_ids
                        .push(u.id);
                } else {
                    if u.has_target_order && u.target_slot == Some(target_idx) {
                        continue;
                    }
                    let flags = if use_special_flag {
                        TARGET_FLAG_SPECIAL
                    } else {
                        0
                    };
                    target_batches
                        .entry((target_id, flags))
                        .or_insert_with(|| SpecialTargetBatch {
                            unit_ids: Vec::new(),
                            impact_pos,
                            use_special_flag,
                            has_ranged: false,
                        })
                        .unit_ids
                        .push(u.id);
                }
            }
            UnitSpecialAction::ReadyUntargeted {
                effect_radius_wu,
                friendly_fire_hazard,
            } => {
                if evaluate_untargeted_special(
                    world,
                    roles,
                    bot_team,
                    u_idx,
                    UntargetedSpecialSpec {
                        origin: u.position,
                        effect_radius_wu,
                        friendly_fire_hazard,
                    },
                    params,
                )
                .is_some_and(|(val, _)| val > 0)
                {
                    untargeted_units.push(u.id);
                }
            }
        }
    }

    let mut target_list: Vec<_> = target_batches.into_iter().collect();
    target_list.sort_by(|a, b| {
        b.1.unit_ids
            .len()
            .cmp(&a.1.unit_ids.len())
            .then_with(|| a.0.cmp(&b.0))
    });
    for ((target_id, flags), batch) in target_list {
        if out.len() >= budget_left {
            break;
        }
        let pkt = encoder
            .encode_target(bot_net_id, flags, &batch.unit_ids, &[target_id])
            .or_else(|| {
                encoder.encode_attack_location(
                    bot_net_id,
                    batch.impact_pos,
                    batch.use_special_flag,
                    &batch.unit_ids,
                )
            });
        if let Some(pkt) = pkt {
            for uid in batch.unit_ids {
                memory
                    .scavenged_cooldown_until
                    .insert(uid, tick + SCAVENGED_USE_COOLDOWN_TICKS);
                memory
                    .special_until
                    .insert(uid, tick + SPECIAL_COOLDOWN_TICKS);
                memory
                    .special_order_protect_until
                    .insert(uid, tick + SPECIAL_ORDER_PROTECT_TICKS);
            }
            out.push(pkt);
        }
    }

    let mut attack_loc_list: Vec<_> = attack_loc_batches.into_iter().collect();
    attack_loc_list.sort_by(|a, b| {
        b.1.unit_ids
            .len()
            .cmp(&a.1.unit_ids.len())
            .then_with(|| a.0.cmp(&b.0))
    });
    for ((_, use_special_flag), batch) in attack_loc_list {
        if out.len() >= budget_left {
            break;
        }
        if let Some(pkt) = encoder.encode_attack_location(
            bot_net_id,
            batch.impact_pos,
            use_special_flag,
            &batch.unit_ids,
        ) {
            for uid in batch.unit_ids {
                memory
                    .scavenged_cooldown_until
                    .insert(uid, tick + SCAVENGED_USE_COOLDOWN_TICKS);
                memory
                    .special_until
                    .insert(uid, tick + SPECIAL_COOLDOWN_TICKS);
                memory
                    .special_order_protect_until
                    .insert(uid, tick + SPECIAL_ORDER_PROTECT_TICKS);
            }
            out.push(pkt);
        }
    }

    if out.len() < budget_left
        && !untargeted_units.is_empty()
        && let Some(pkt) = encoder.encode_general(bot_net_id, GENERAL_SPECIAL, &untargeted_units)
    {
        for uid in untargeted_units {
            memory
                .scavenged_cooldown_until
                .insert(uid, tick + SCAVENGED_USE_COOLDOWN_TICKS);
            memory
                .special_until
                .insert(uid, tick + SPECIAL_COOLDOWN_TICKS);
            memory
                .special_order_protect_until
                .insert(uid, tick + SPECIAL_ORDER_PROTECT_TICKS);
        }
        out.push(pkt);
    }

    let mut equip_list: Vec<_> = equip_batches.into_iter().collect();
    equip_list.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));
    for ((projectile_def_index, slot), unit_ids) in equip_list {
        if out.len() >= budget_left {
            break;
        }
        if let Some(pkt) =
            encoder.encode_inventory(bot_net_id, projectile_def_index, slot, &unit_ids)
        {
            for uid in unit_ids {
                memory
                    .scavenged_cooldown_until
                    .insert(uid, tick + SCAVENGED_EQUIP_COOLDOWN_TICKS);
                memory
                    .special_order_protect_until
                    .insert(uid, tick + SCAVENGED_EQUIP_COOLDOWN_TICKS);
            }
            out.push(pkt);
        }
    }

    out
}

pub(super) fn handle_combat_specials<W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized>(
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
        roles,
        snapshot,
        memory,
        ..
    } = ctx;
    let (tick, bot_net_id, bot_team, focus_pos) = (*tick, *bot_net_id, *bot_team, *focus_pos);
    let (world, encoder, params, snapshot) = (*world, *encoder, *params, *snapshot);

    if budget_left == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let conservative = params.max_commands_per_second < 2;
    let min_value_threshold = if conservative { 500 } else { 300 };
    let min_cluster_count = if conservative { 3 } else { 2 };

    let candidates = snapshot
        .friendly_vanguard
        .iter()
        .chain(snapshot.friendly_ranged.iter())
        .chain(snapshot.friendly_artillery.iter())
        .copied();

    let mut equip_batches: BTreeMap<(i16, i16), Vec<u16>> = BTreeMap::new();
    let mut target_batches: BTreeMap<(u16, u16), SpecialTargetBatch> = BTreeMap::new();
    let mut attack_loc_batches: BTreeMap<(u16, bool), SpecialAttackLocBatch> = BTreeMap::new();
    let mut untargeted_units: Vec<u16> = Vec::new();

    let fresh_ranged_target_id = memory
        .last_ranged_target
        .filter(|&(_, last_tick)| {
            tick.saturating_sub(last_tick) < RANGED_FOCUS_SWITCH_COOLDOWN_TICKS
        })
        .map(|(last_id, _)| last_id);

    for u_idx in candidates {
        let Some(u) = world.unit(u_idx) else {
            continue;
        };
        if u.in_melee_swing
            || memory.is_unit_micro_moving(u.id, tick)
            || tick < memory.special_until.get(&u.id).copied().unwrap_or(0)
            || tick
                < memory
                    .combat_special_cooldown_until
                    .get(&u.id)
                    .copied()
                    .unwrap_or(0)
        {
            continue;
        }
        if !memory.is_unit_held_for_wight_pop(u.id)
            && distance2d(u.position.0 - focus_pos.0, u.position.1 - focus_pos.1)
                > params.attention_radius_wu
        {
            continue;
        }
        let Some(action) = world.combat_special_action(u_idx) else {
            continue;
        };
        let is_ranged = roles.unit_profile(world, u_idx).role == UnitRole::RangedDirect;
        let preferred_target_id = if is_ranged {
            fresh_ranged_target_id
        } else {
            None
        };

        match action {
            UnitSpecialAction::EquipInventorySlot {
                projectile_def_index,
                slot,
                range_wu,
                blast_radius_wu,
                media_extinguished,
                high_arc,
                untargeted,
            } => {
                if projectile_def_index < 0 {
                    continue;
                }
                let worthy = if untargeted {
                    evaluate_untargeted_special(
                        world,
                        roles,
                        bot_team,
                        u_idx,
                        UntargetedSpecialSpec {
                            origin: u.position,
                            effect_radius_wu: range_wu
                                .max(blast_radius_wu)
                                .max(2 * WORLD_UNITS_PER_CELL),
                            friendly_fire_hazard: blast_radius_wu > 0,
                        },
                        params,
                    )
                    .is_some_and(|(val, cnt)| {
                        val >= min_value_threshold || cnt >= min_cluster_count
                    })
                } else {
                    find_best_safe_special_target(
                        world,
                        roles,
                        bot_team,
                        u_idx,
                        &SpecialWeaponSpec {
                            min_range_wu: 0,
                            range_wu,
                            blast_radius_wu,
                            projectile_speed: DEFAULT_PROJECTILE_SPEED_WU,
                            media_extinguished,
                            high_arc,
                            require_high_value_or_cluster: true,
                            min_value_threshold,
                            prefer_ranged_artillery: false,
                            preferred_target_id,
                        },
                        params,
                    )
                    .is_some()
                };
                if worthy {
                    equip_batches
                        .entry((projectile_def_index, slot))
                        .or_default()
                        .push(u.id);
                }
            }
            UnitSpecialAction::ReadyTargeted {
                min_range_wu,
                range_wu,
                blast_radius_wu,
                projectile_speed,
                media_extinguished,
                high_arc,
                attack_location_only,
                use_special_flag,
            } => {
                let Some((target_idx, target_id, impact_pos)) = find_best_safe_special_target(
                    world,
                    roles,
                    bot_team,
                    u_idx,
                    &SpecialWeaponSpec {
                        min_range_wu,
                        range_wu,
                        blast_radius_wu,
                        projectile_speed,
                        media_extinguished,
                        high_arc,
                        require_high_value_or_cluster: true,
                        min_value_threshold,
                        prefer_ranged_artillery: false,
                        preferred_target_id,
                    },
                    params,
                ) else {
                    continue;
                };
                if attack_location_only {
                    if u.has_attack_location_order
                        && distance2d(
                            u.attack_location.0 - impact_pos.0,
                            u.attack_location.1 - impact_pos.1,
                        ) <= WORLD_UNITS_PER_CELL
                    {
                        continue;
                    }
                    attack_loc_batches
                        .entry((target_id, use_special_flag))
                        .or_insert_with(|| SpecialAttackLocBatch {
                            impact_pos,
                            unit_ids: Vec::new(),
                        })
                        .unit_ids
                        .push(u.id);
                } else {
                    if u.has_target_order && u.target_slot == Some(target_idx) {
                        continue;
                    }
                    let flags = if use_special_flag {
                        TARGET_FLAG_SPECIAL
                    } else {
                        0
                    };
                    let batch = target_batches.entry((target_id, flags)).or_insert_with(|| {
                        SpecialTargetBatch {
                            unit_ids: Vec::new(),
                            impact_pos,
                            use_special_flag,
                            has_ranged: false,
                        }
                    });
                    batch.has_ranged |= is_ranged;
                    batch.unit_ids.push(u.id);
                }
            }
            UnitSpecialAction::ReadyUntargeted {
                effect_radius_wu,
                friendly_fire_hazard,
            } => {
                if evaluate_untargeted_special(
                    world,
                    roles,
                    bot_team,
                    u_idx,
                    UntargetedSpecialSpec {
                        origin: u.position,
                        effect_radius_wu,
                        friendly_fire_hazard,
                    },
                    params,
                )
                .is_some_and(|(val, cnt)| val >= min_value_threshold || cnt >= min_cluster_count)
                {
                    untargeted_units.push(u.id);
                }
            }
        }
    }

    let mut target_list: Vec<_> = target_batches.into_iter().collect();
    target_list.sort_by(|a, b| {
        b.1.unit_ids
            .len()
            .cmp(&a.1.unit_ids.len())
            .then_with(|| a.0.cmp(&b.0))
    });
    for ((target_id, flags), batch) in target_list {
        if out.len() >= budget_left {
            break;
        }
        let pkt = encoder
            .encode_target(bot_net_id, flags, &batch.unit_ids, &[target_id])
            .or_else(|| {
                encoder.encode_attack_location(
                    bot_net_id,
                    batch.impact_pos,
                    batch.use_special_flag,
                    &batch.unit_ids,
                )
            });
        if let Some(pkt) = pkt {
            if batch.has_ranged
                && !memory
                    .last_ranged_target
                    .is_some_and(|(last_id, last_tick)| {
                        last_id == target_id
                            && tick.saturating_sub(last_tick) < RANGED_FOCUS_SWITCH_COOLDOWN_TICKS
                    })
            {
                memory.last_ranged_target = Some((target_id, tick));
            }
            for uid in batch.unit_ids {
                memory
                    .combat_special_cooldown_until
                    .insert(uid, tick + COMBAT_SPECIAL_COOLDOWN_TICKS);
                memory
                    .special_until
                    .insert(uid, tick + SPECIAL_COOLDOWN_TICKS);
                memory
                    .special_order_protect_until
                    .insert(uid, tick + SPECIAL_ORDER_PROTECT_TICKS);
            }
            out.push(pkt);
        }
    }

    let mut attack_loc_list: Vec<_> = attack_loc_batches.into_iter().collect();
    attack_loc_list.sort_by(|a, b| {
        b.1.unit_ids
            .len()
            .cmp(&a.1.unit_ids.len())
            .then_with(|| a.0.cmp(&b.0))
    });
    for ((_, use_special_flag), batch) in attack_loc_list {
        if out.len() >= budget_left {
            break;
        }
        if let Some(pkt) = encoder.encode_attack_location(
            bot_net_id,
            batch.impact_pos,
            use_special_flag,
            &batch.unit_ids,
        ) {
            for uid in batch.unit_ids {
                memory
                    .combat_special_cooldown_until
                    .insert(uid, tick + COMBAT_SPECIAL_COOLDOWN_TICKS);
                memory
                    .special_until
                    .insert(uid, tick + SPECIAL_COOLDOWN_TICKS);
                memory
                    .special_order_protect_until
                    .insert(uid, tick + SPECIAL_ORDER_PROTECT_TICKS);
            }
            out.push(pkt);
        }
    }

    if out.len() < budget_left
        && !untargeted_units.is_empty()
        && let Some(pkt) = encoder.encode_general(bot_net_id, GENERAL_SPECIAL, &untargeted_units)
    {
        for uid in untargeted_units {
            memory
                .combat_special_cooldown_until
                .insert(uid, tick + COMBAT_SPECIAL_COOLDOWN_TICKS);
            memory
                .special_until
                .insert(uid, tick + SPECIAL_COOLDOWN_TICKS);
            memory
                .special_order_protect_until
                .insert(uid, tick + SPECIAL_ORDER_PROTECT_TICKS);
        }
        out.push(pkt);
    }

    let mut equip_list: Vec<_> = equip_batches.into_iter().collect();
    equip_list.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));
    for ((projectile_def_index, slot), unit_ids) in equip_list {
        if out.len() >= budget_left {
            break;
        }
        if let Some(pkt) =
            encoder.encode_inventory(bot_net_id, projectile_def_index, slot, &unit_ids)
        {
            for uid in unit_ids {
                memory
                    .combat_special_cooldown_until
                    .insert(uid, tick + SCAVENGED_EQUIP_COOLDOWN_TICKS);
                memory
                    .special_order_protect_until
                    .insert(uid, tick + SCAVENGED_EQUIP_COOLDOWN_TICKS);
            }
            out.push(pkt);
        }
    }

    out
}

fn find_scavenged_close_in_position<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    bot_team: i16,
    shooter_idx: usize,
    spec: &SpecialWeaponSpec,
    params: &BotParams,
) -> Option<(i32, i32)> {
    let range_wu = spec.range_wu;
    let blast_radius_wu = spec.blast_radius_wu;
    let media_extinguished = spec.media_extinguished;
    let shooter = world.unit(shooter_idx)?;
    let shooter_pos = shooter.position;
    let max_reach = range_wu.max(WORLD_UNITS_PER_CELL);
    if max_reach >= SCAVENGED_CLOSE_IN_MAX_DIST_WU {
        return None;
    }
    let check_wet = media_extinguished && params.enable_wet_dud_gate;
    let mut best: Option<(i32, (i32, i32))> = None;

    for idx in 0..world.unit_count() {
        let Some(enemy) = world.unit(idx) else {
            continue;
        };
        if !enemy.is_enemy_perceivable(world, bot_team) {
            continue;
        }
        let ep = roles.unit_profile(world, idx);
        let role_bonus = match ep.role {
            UnitRole::ExplosiveArtillery => 1_200,
            UnitRole::RangedDirect => 900,
            _ => continue,
        };
        let dist = distance2d(
            enemy.position.0 - shooter_pos.0,
            enemy.position.1 - shooter_pos.1,
        );
        if dist <= max_reach || dist > SCAVENGED_CLOSE_IN_MAX_DIST_WU {
            continue;
        }
        if check_wet && world.is_point_wet_for_explosives(enemy.position) {
            continue;
        }
        let ff = friendly_fire_score_projected_view(
            world,
            roles,
            bot_team,
            shooter_pos,
            enemy.position,
            spec.projectile_speed.max(DEFAULT_PROJECTILE_SPEED_WU),
            blast_radius_wu,
            params.ff_margin_wu,
            params.ff_ally_weight_pct,
        );
        if ff <= 0 {
            continue;
        }
        let score = role_bonus + ff - dist / 16;
        if best.is_none_or(|(b, _)| score > b) {
            best = Some((score, enemy.position));
        }
    }

    let (_, target_pos) = best?;
    let dx = target_pos.0 - shooter_pos.0;
    let dy = target_pos.1 - shooter_pos.1;
    let dist = distance2d(dx, dy).max(1);
    let desired_standoff = (max_reach - WORLD_UNITS_PER_CELL).max(WORLD_UNITS_PER_CELL);
    let step = (dist - desired_standoff).max(WORLD_UNITS_PER_CELL);
    let move_x = shooter_pos.0 + ((i64::from(dx) * i64::from(step)) / i64::from(dist)) as i32;
    let move_y = shooter_pos.1 + ((i64::from(dy) * i64::from(step)) / i64::from(dist)) as i32;
    Some((move_x, move_y))
}

pub(super) fn find_best_safe_special_target<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    bot_team: i16,
    shooter_idx: usize,
    spec: &SpecialWeaponSpec,
    params: &BotParams,
) -> Option<(usize, u16, (i32, i32))> {
    let &SpecialWeaponSpec {
        min_range_wu,
        range_wu,
        blast_radius_wu,
        projectile_speed,
        media_extinguished,
        high_arc,
        require_high_value_or_cluster,
        min_value_threshold,
        prefer_ranged_artillery,
        preferred_target_id,
    } = spec;
    let shooter = world.unit(shooter_idx)?;
    let shooter_pos = shooter.position;
    let shooter_z = shooter.z.max(world.sample_ground_z(shooter_pos));
    let max_reach = range_wu.max(WORLD_UNITS_PER_CELL);
    let check_wet = media_extinguished && params.enable_wet_dud_gate;
    let cluster_radius = blast_radius_wu.max(2 * WORLD_UNITS_PER_CELL);
    let mut best: Option<(i32, usize, u16, (i32, i32))> = None;
    let mut preferred_hit: Option<(usize, u16, (i32, i32))> = None;

    for idx in 0..world.unit_count() {
        let Some(enemy) = world.unit(idx) else {
            continue;
        };
        if !enemy.is_enemy_perceivable(world, bot_team) {
            continue;
        }
        let dist = distance2d(
            enemy.position.0 - shooter_pos.0,
            enemy.position.1 - shooter_pos.1,
        );
        if dist < min_range_wu || dist > max_reach {
            continue;
        }
        let impact = projected_impact_point_view(
            shooter_pos,
            enemy.position,
            enemy.velocity,
            projectile_speed.max(DEFAULT_PROJECTILE_SPEED_WU),
        );
        if check_wet && is_impact_wet_with_roll(world, shooter_pos, impact) {
            continue;
        }
        if params.enable_ballistic_los {
            let target_z = enemy.z.max(world.sample_ground_z(impact));
            if !world.has_clear_ballistic_los(shooter_pos, shooter_z, impact, target_z, high_arc) {
                continue;
            }
        }

        let ff = if blast_radius_wu > 0 {
            let self_clearance =
                blast_radius_wu + params.ff_margin_wu.max(WORLD_UNITS_PER_CELL / 2);
            if distance2d(shooter_pos.0 - impact.0, shooter_pos.1 - impact.1) <= self_clearance {
                continue;
            }
            if !high_arc
                && has_friendly_in_firing_corridor_view(
                    world,
                    bot_team,
                    shooter_idx,
                    shooter_pos,
                    impact,
                    blast_radius_wu,
                )
            {
                continue;
            }
            let score = friendly_fire_score_projected_view(
                world,
                roles,
                bot_team,
                shooter_pos,
                impact,
                projectile_speed.max(DEFAULT_PROJECTILE_SPEED_WU),
                blast_radius_wu,
                params.ff_margin_wu,
                params.ff_ally_weight_pct,
            );
            if score <= 0 {
                continue;
            }
            score
        } else {
            let ep = roles.unit_profile(world, idx);
            enemy.combat_value(&ep)
        };

        let mut cluster_count = 0i32;
        let mut cluster_value = 0i32;
        let mut role_priority_bonus = 0i32;
        if prefer_ranged_artillery {
            let ep = roles.unit_profile(world, idx);
            role_priority_bonus += match ep.role {
                UnitRole::ExplosiveArtillery => 1_200,
                UnitRole::RangedDirect => 900,
                _ => 0,
            };
        }
        for other_idx in 0..world.unit_count() {
            let Some(other) = world.unit(other_idx) else {
                continue;
            };
            if !other.is_enemy_perceivable(world, bot_team) {
                continue;
            }
            if distance2d(other.position.0 - impact.0, other.position.1 - impact.1)
                <= cluster_radius
            {
                let op = roles.unit_profile(world, other_idx);
                cluster_count += 1;
                cluster_value = cluster_value.saturating_add(other.combat_value(&op));
                if prefer_ranged_artillery && other_idx != idx {
                    role_priority_bonus += match op.role {
                        UnitRole::ExplosiveArtillery => 400,
                        UnitRole::RangedDirect => 300,
                        _ => 0,
                    };
                }
            }
        }

        let objective_bonus = enemy_vip_bonus(world, enemy.is_vip, 2_000)
            + enemy_ball_carrier_bonus(world, bot_team, enemy.position, 1_000);
        if require_high_value_or_cluster
            && cluster_count < 2
            && cluster_value < min_value_threshold
            && objective_bonus == 0
        {
            continue;
        }

        if preferred_target_id == Some(enemy.id) {
            preferred_hit = Some((idx, enemy.id, impact));
        }

        let total_score = ff + cluster_value + objective_bonus + role_priority_bonus - (dist / 16);
        if best.is_none_or(|(b, _, _, _)| total_score > b) {
            best = Some((total_score, idx, enemy.id, impact));
        }
    }

    preferred_hit.or_else(|| best.map(|(_, idx, id, impact)| (idx, id, impact)))
}

fn evaluate_untargeted_special<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    bot_team: i16,
    caster_idx: usize,
    spec: UntargetedSpecialSpec,
    params: &BotParams,
) -> Option<(i32, i32)> {
    let UntargetedSpecialSpec {
        origin,
        effect_radius_wu,
        friendly_fire_hazard,
    } = spec;
    let radius = effect_radius_wu.max(WORLD_UNITS_PER_CELL);
    let ally_radius = radius + params.ff_margin_wu.max(256);
    let mut enemy_value = 0i32;
    let mut enemy_count = 0i32;
    let mut friendly_value = 0i32;

    for idx in 0..world.unit_count() {
        if idx == caster_idx {
            continue;
        }
        let Some(u) = world.unit(idx) else {
            continue;
        };
        let d = distance2d(u.position.0 - origin.0, u.position.1 - origin.1);
        if d <= radius && u.is_enemy_perceivable(world, bot_team) {
            let p = roles.unit_profile(world, idx);
            enemy_value = enemy_value.saturating_add(u.combat_value(&p));
            enemy_count += 1;
        } else if friendly_fire_hazard && u.is_friendly_or_allied_present(world, bot_team) {
            let d_ally = if u.velocity != (0, 0) {
                let proj = (
                    u.position.0.saturating_add(
                        u.velocity
                            .0
                            .saturating_mul(UNTARGETED_SPECIAL_ALLY_LEAD_TICKS),
                    ),
                    u.position.1.saturating_add(
                        u.velocity
                            .1
                            .saturating_mul(UNTARGETED_SPECIAL_ALLY_LEAD_TICKS),
                    ),
                );
                point_to_segment_distance(origin, u.position, proj)
            } else {
                d
            };
            if d_ally <= ally_radius {
                let p = roles.unit_profile(world, idx);
                let base_val = p.unit_weight.max(u.combat_value(&p));
                let unit_val = if p.role == UnitRole::Detonator {
                    base_val
                        .saturating_mul(4)
                        .max(FRIENDLY_DETONATOR_FF_MIN_VALUE)
                } else if d_ally <= radius {
                    base_val.saturating_add(base_val / 2)
                } else {
                    base_val
                };
                friendly_value = friendly_value.saturating_add(unit_val);
            }
        }
    }

    if friendly_fire_hazard {
        let ally_penalty =
            ((i64::from(friendly_value) * i64::from(params.ff_ally_weight_pct.max(100))) / 100)
                .clamp(0, i64::from(i32::MAX)) as i32;
        if enemy_value <= ally_penalty {
            return None;
        }
    }

    (enemy_count > 0).then_some((enemy_value, enemy_count))
}
