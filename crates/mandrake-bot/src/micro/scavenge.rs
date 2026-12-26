use std::collections::BTreeSet;

use mandrake_rec::{CommandPacket, WORLD_UNITS_PER_CELL};
use mandrake_sim::engine_move::distance2d;

use super::evasion::{
    FlightHazard, inspect_flight_hazard, point_in_any_hazard, segment_hits_any_hazard,
};
use super::{
    DETONATOR_EVADE_RADIUS_WU, MAX_PICKUP_ATTEMPTS_PER_ITEM, MAX_RECENT_PICKUP_SPOTS_PER_UNIT,
    MicroTickCtx, PICKUP_EXPLOSIVE_MOVE_PROTECT_TICKS, PICKUP_ITEM_RESERVATION_TICKS,
    PICKUP_ITEM_RETRY_RESERVATION_TICKS, PICKUP_MOVE_PROTECT_TICKS,
    PICKUP_SPATIAL_COOLDOWN_RADIUS_WU, PICKUP_SPATIAL_COOLDOWN_TICKS, PICKUP_UNIT_COOLDOWN_TICKS,
    PickupReservation, PickupSpotCooldown, SCAVENGE_ARMY_COMBAT_SUPPRESS_RANGE_WU,
    SCAVENGE_ENEMY_CLOSE_RANGE_WU, SCAVENGE_EXPLOSIVE_MAX_DIST_WU,
    SCAVENGE_EXPLOSIVE_PRIORITY_THRESHOLD, SCAVENGE_MAX_DIST_WU, SCAVENGE_URGENT_HEAL_HP_PCT,
    SCAVENGE_URGENT_HEAL_MAX_DIST_WU,
};
use crate::roles::{RoleCache, UnitRole};
use crate::world::{BotCommandEncoder, BotWorldView, PickableItemView};

fn pickup_reservation_ticks(attempt: u8) -> u32 {
    if attempt <= 1 {
        PICKUP_ITEM_RESERVATION_TICKS
    } else {
        PICKUP_ITEM_RETRY_RESERVATION_TICKS
    }
}

pub(super) fn handle_scavenge_pickups<W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized>(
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

    let items = world.pickable_items();
    let active_item_keys: BTreeSet<(i16, i16)> = items
        .iter()
        .map(|it| (it.object_index, it.object_identifier))
        .collect();
    memory
        .pickup_until
        .retain(|key, until| tick < *until && active_item_keys.contains(key));
    memory
        .pickup_move_until
        .retain(|_, r| tick < r.until && active_item_keys.contains(&r.item_key));
    memory
        .pickup_attempts
        .retain(|key, _| active_item_keys.contains(key));
    memory
        .pickup_unit_tried
        .retain(|(_, key)| active_item_keys.contains(key));
    memory
        .pickup_unit_cooldown_until
        .retain(|_, until| tick < *until);
    memory.pickup_unit_recent_spots.retain(|_, spots| {
        spots.retain(|spot| tick < spot.until);
        !spots.is_empty()
    });

    if budget_left == 0 || items.is_empty() {
        return Vec::new();
    }

    let mut active_hazards: Vec<FlightHazard> = Vec::new();
    for idx in 0..world.flight_count() {
        let Some(proj) = world.flight(idx) else {
            continue;
        };
        let Some(mut fh) = inspect_flight_hazard(world, &proj) else {
            continue;
        };
        fh.enemy_owned = proj
            .owner_team
            .is_some_and(|t| t != bot_team && !world.teams_are_allied(bot_team, t));
        if !fh.is_stationary_explosive || fh.countdown > 0 || fh.enemy_owned {
            active_hazards.push(fh);
        }
    }

    let mut enemy_detonators: Vec<(i32, i32)> = Vec::new();
    let mut enemy_positions: Vec<(i32, i32)> = Vec::new();
    let mut enemy_threats: Vec<((i32, i32), i32)> = Vec::new();
    for idx in 0..world.unit_count() {
        let Some(u) = world.unit(idx) else {
            continue;
        };
        if u.is_enemy_perceivable(world, bot_team) {
            enemy_positions.push(u.position);
            let prof = roles.unit_profile(world, idx);
            let threat_range = prof.max_range.max(SCAVENGE_ENEMY_CLOSE_RANGE_WU);
            enemy_threats.push((u.position, threat_range));
            if prof.role == UnitRole::Detonator {
                enemy_detonators.push(u.position);
            }
        }
    }

    let army_in_close_combat = !enemy_positions.is_empty()
        && snapshot
            .friendly_vanguard
            .iter()
            .chain(snapshot.friendly_ranged.iter())
            .chain(snapshot.friendly_artillery.iter())
            .chain(snapshot.friendly_healers.iter())
            .any(|&f_idx| {
                world.unit(f_idx).is_some_and(|u| {
                    enemy_positions.iter().any(|&epos| {
                        distance2d(u.position.0 - epos.0, u.position.1 - epos.1)
                            <= SCAVENGE_ARMY_COMBAT_SUPPRESS_RANGE_WU
                    })
                })
            });

    let mut candidate_units: Vec<(usize, bool, bool)> = Vec::new();
    for &f_idx in snapshot
        .friendly_vanguard
        .iter()
        .chain(snapshot.friendly_ranged.iter())
        .chain(snapshot.friendly_artillery.iter())
        .chain(snapshot.friendly_healers.iter())
    {
        let Some(u) = world.unit(f_idx) else {
            continue;
        };
        if u.in_melee_swing
            || u.has_target_order
            || u.has_attack_location_order
            || memory.is_unit_micro_moving(u.id, tick)
            || tick < memory.evasion_until.get(&u.id).copied().unwrap_or(0)
            || tick
                < memory
                    .pickup_unit_cooldown_until
                    .get(&u.id)
                    .copied()
                    .unwrap_or(0)
        {
            continue;
        }
        let under_ranged_or_close_threat = enemy_threats.iter().any(|&(epos, erange)| {
            distance2d(u.position.0 - epos.0, u.position.1 - epos.1) <= erange
        });
        let under_combat_threat = !memory.is_unit_held_for_wight_pop(u.id)
            && (army_in_close_combat
                || under_ranged_or_close_threat
                || point_in_any_hazard(u.position, &active_hazards));
        if !memory.is_unit_held_for_wight_pop(u.id)
            && distance2d(u.position.0 - focus_pos.0, u.position.1 - focus_pos.1)
                > params.attention_radius_wu
        {
            continue;
        }
        let carries_scavenged_special = world.scavenged_item_action(f_idx).is_some();
        candidate_units.push((f_idx, under_combat_threat, carries_scavenged_special));
    }

    if candidate_units.is_empty() {
        return Vec::new();
    }

    let mut safe_items: Vec<PickableItemView> = items
        .into_iter()
        .filter(|item| {
            if item.object_index < 0 || item.object_identifier == 0 {
                return false;
            }
            let key = (item.object_index, item.object_identifier);
            if memory.pickup_attempts.get(&key).copied().unwrap_or(0)
                >= MAX_PICKUP_ATTEMPTS_PER_ITEM
            {
                return false;
            }
            if tick < memory.pickup_until.get(&key).copied().unwrap_or(0) {
                return false;
            }
            if point_in_any_hazard(item.position, &active_hazards) {
                return false;
            }
            if enemy_detonators.iter().any(|&dpos| {
                distance2d(dpos.0 - item.position.0, dpos.1 - item.position.1)
                    <= DETONATOR_EVADE_RADIUS_WU
            }) {
                return false;
            }
            !is_pickup_surrounded_by_enemies(world, roles, bot_team, item.position)
        })
        .collect();

    if safe_items.is_empty() {
        return Vec::new();
    }

    safe_items.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| a.object_index.cmp(&b.object_index))
    });

    let mut out = Vec::new();
    let mut assigned_units = BTreeSet::new();

    for item in &safe_items {
        if out.len() >= budget_left {
            break;
        }
        let key = (item.object_index, item.object_identifier);
        let is_high_prio_explosive =
            item.is_explosive || item.priority >= SCAVENGE_EXPLOSIVE_PRIORITY_THRESHOLD;
        let max_dist = if is_high_prio_explosive {
            SCAVENGE_EXPLOSIVE_MAX_DIST_WU
        } else {
            SCAVENGE_MAX_DIST_WU
        };
        let mut best_unit: Option<(i32, usize, u16)> = None;
        for &(u_idx, under_combat_threat, carries_scavenged_special) in &candidate_units {
            if assigned_units.contains(&u_idx) {
                continue;
            }
            let Some(u) = world.unit(u_idx) else {
                continue;
            };
            if memory.pickup_unit_tried.contains(&(u.id, key)) {
                continue;
            }
            let dist = distance2d(
                u.position.0 - item.position.0,
                u.position.1 - item.position.1,
            );
            let urgent_heal = item.is_healing && u.hp_percent() < SCAVENGE_URGENT_HEAL_HP_PCT;
            if !urgent_heal {
                if carries_scavenged_special {
                    continue;
                }
                if memory
                    .pickup_unit_recent_spots
                    .get(&u.id)
                    .is_some_and(|spots| {
                        spots.iter().any(|spot| {
                            tick < spot.until
                                && distance2d(
                                    spot.position.0 - item.position.0,
                                    spot.position.1 - item.position.1,
                                ) <= PICKUP_SPATIAL_COOLDOWN_RADIUS_WU
                        })
                    })
                {
                    continue;
                }
            }
            if under_combat_threat && !(urgent_heal && dist <= SCAVENGE_URGENT_HEAL_MAX_DIST_WU) {
                continue;
            }
            if dist > max_dist {
                continue;
            }
            if segment_hits_any_hazard(u.position, item.position, &active_hazards) {
                continue;
            }
            if !world.can_unit_pick_up(u_idx, item) {
                continue;
            }
            let score = item.priority - dist / 8;
            if best_unit.is_none_or(|(bs, _, _)| score > bs) {
                best_unit = Some((score, u_idx, u.id));
            }
        }

        if let Some((_, u_idx, u_id)) = best_unit
            && let Some(pkt) = encoder.encode_pick_up(
                bot_net_id,
                item.object_index,
                item.object_identifier,
                &[u_id],
            )
        {
            let attempts = memory
                .pickup_attempts
                .get(&key)
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
            memory.pickup_attempts.insert(key, attempts);
            memory.pickup_unit_tried.insert((u_id, key));
            memory
                .pickup_until
                .insert(key, tick + pickup_reservation_ticks(attempts));
            memory
                .pickup_unit_cooldown_until
                .insert(u_id, tick + PICKUP_UNIT_COOLDOWN_TICKS);
            if !item.is_healing {
                let spots = memory.pickup_unit_recent_spots.entry(u_id).or_default();
                spots.push(PickupSpotCooldown {
                    position: item.position,
                    until: tick + PICKUP_SPATIAL_COOLDOWN_TICKS,
                });
                if spots.len() > MAX_RECENT_PICKUP_SPOTS_PER_UNIT {
                    spots.remove(0);
                }
            }
            let protect_ticks = if is_high_prio_explosive {
                PICKUP_EXPLOSIVE_MOVE_PROTECT_TICKS
            } else {
                PICKUP_MOVE_PROTECT_TICKS
            };
            memory.pickup_move_until.insert(
                u_id,
                PickupReservation {
                    until: tick + protect_ticks,
                    item_key: key,
                    position: item.position,
                },
            );
            assigned_units.insert(u_idx);
            out.push(pkt);
        }
    }

    out
}

fn is_pickup_surrounded_by_enemies<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    bot_team: i16,
    item_pos: (i32, i32),
) -> bool {
    let mut enemy_count = 0i32;
    let mut close_enemy_count = 0i32;
    let mut enemy_value = 0i32;
    let mut ally_value = 0i32;

    for idx in 0..world.unit_count() {
        let Some(u) = world.unit(idx) else {
            continue;
        };
        let d = distance2d(u.position.0 - item_pos.0, u.position.1 - item_pos.1);
        if d > 5 * WORLD_UNITS_PER_CELL {
            continue;
        }
        if d <= 4 * WORLD_UNITS_PER_CELL && u.is_enemy_perceivable(world, bot_team) {
            let p = roles.unit_profile(world, idx);
            enemy_count += 1;
            if d <= 2 * WORLD_UNITS_PER_CELL {
                close_enemy_count += 1;
            }
            enemy_value = enemy_value.saturating_add(u.combat_value(&p));
        } else if u.is_friendly_or_allied_present(world, bot_team) {
            let p = roles.unit_profile(world, idx);
            ally_value = ally_value.saturating_add(u.combat_value(&p));
        }
    }

    (enemy_count >= 2 && enemy_value > ally_value.saturating_mul(2))
        || (enemy_count >= 3 && enemy_value > ally_value)
        || (close_enemy_count >= 1 && enemy_value > ally_value)
}
