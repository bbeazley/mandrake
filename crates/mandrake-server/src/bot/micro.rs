use std::collections::BTreeMap;

use mandrake_common::FourCC;
use mandrake_rec::{CommandPacket, WORLD_UNITS_PER_CELL};
use mandrake_sim::Simulation;
use mandrake_sim::attack_ai::AttackDefinition;
use mandrake_sim::engine_move::{distance2d, trig_tables};
use mandrake_sim::engine_rng::{EngineMonster, EngineWorld};
use mandrake_sim::formations::FormationDefinition;
use mandrake_sim::projectiles::{FlightProjectile, OBJECT_AT_REST};

use crate::bot::commands::{
    GENERAL_SCATTER, GENERAL_SPECIAL, GENERAL_STOP, TARGET_FLAG_SPECIAL, encode_general,
    encode_inventory, encode_movement, encode_target,
};
use crate::bot::roles::{
    RoleCache, UnitProfile, UnitRole, is_enemy_perceivable, is_explosive_projectile,
    is_friendly_or_allied_present, monster_combat_value, monster_hp_percent,
    projectile_heals_or_artifact_heals,
};
use crate::bot::strategy::WorldSnapshot;

const FF_MARGIN_WU: i32 = WORLD_UNITS_PER_CELL + (WORLD_UNITS_PER_CELL / 2);
const DETONATOR_EVADE_RADIUS_WU: i32 = 5 * WORLD_UNITS_PER_CELL;
const HEAL_HP_PERCENT_THRESHOLD: i32 = 60;
const EVASION_COOLDOWN_TICKS: u32 = 30;
const SPECIAL_COOLDOWN_TICKS: u32 = 25;
const FF_STOP_COOLDOWN_TICKS: u32 = 20;

#[derive(Debug, Clone, Default)]
pub struct MicroMemoryState {
    evasion_until: BTreeMap<u16, u32>,
    special_until: BTreeMap<u16, u32>,
    ff_stop_until: BTreeMap<u16, u32>,
    last_ranged_target: Option<(u16, u32)>,
}

pub fn projected_impact_point(
    shooter_pos: (i32, i32),
    target_monster: &EngineMonster,
    projectile_speed: i32,
) -> (i32, i32) {
    let dist = distance2d(
        target_monster.position.0 - shooter_pos.0,
        target_monster.position.1 - shooter_pos.1,
    );
    let speed = projectile_speed.max(128);
    let tof = (dist / speed).clamp(0, 45);
    let (vx, vy) = estimate_monster_velocity(target_monster);
    (
        target_monster
            .position
            .0
            .saturating_add(vx.saturating_mul(tof)),
        target_monster
            .position
            .1
            .saturating_add(vy.saturating_mul(tof)),
    )
}

pub fn friendly_fire_score(
    world: &EngineWorld,
    roles: &mut RoleCache,
    bot_team: i16,
    impact_pos: (i32, i32),
    blast_radius: i32,
) -> i32 {
    let check_radius = blast_radius.max(WORLD_UNITS_PER_CELL) + FF_MARGIN_WU;
    let mut enemy_value = 0i32;
    let mut friendly_value = 0i32;

    for idx in 0..world.monsters.len() {
        let m = &world.monsters[idx];
        let d = distance2d(m.position.0 - impact_pos.0, m.position.1 - impact_pos.1);
        if d > check_radius {
            continue;
        }
        if is_enemy_perceivable(world, idx, bot_team) {
            let profile = roles.monster_profile(world, idx);
            enemy_value = enemy_value.saturating_add(monster_combat_value(m, &profile));
        } else if is_friendly_or_allied_present(world, idx, bot_team) {
            let profile = roles.monster_profile(world, idx);
            friendly_value = friendly_value.saturating_add(monster_combat_value(m, &profile));
        }
    }

    enemy_value.saturating_sub(friendly_value.saturating_mul(2))
}

#[allow(clippy::too_many_arguments)]
pub fn issue_micro_orders(
    sim: &Simulation,
    tick: u32,
    bot_net_id: u8,
    bot_team: i16,
    bot_formation: &FormationDefinition,
    roles: &mut RoleCache,
    snapshot: &WorldSnapshot,
    memory: &mut MicroMemoryState,
    budget_left: usize,
) -> Vec<CommandPacket> {
    if budget_left == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();

    if out.len() < budget_left {
        out.extend(handle_detonator_specials(
            sim,
            tick,
            bot_net_id,
            bot_team,
            roles,
            snapshot,
            memory,
            budget_left - out.len(),
        ));
    }

    if out.len() < budget_left {
        out.extend(handle_friendly_fire_gate_and_artillery(
            sim,
            tick,
            bot_net_id,
            bot_team,
            roles,
            snapshot,
            memory,
            budget_left - out.len(),
        ));
    }

    if out.len() < budget_left {
        out.extend(handle_hazard_evasion(
            sim,
            tick,
            bot_net_id,
            bot_team,
            bot_formation,
            roles,
            snapshot,
            memory,
            budget_left - out.len(),
        ));
    }

    if out.len() < budget_left {
        out.extend(handle_healer_specials(
            sim,
            tick,
            bot_net_id,
            roles,
            snapshot,
            memory,
            budget_left - out.len(),
        ));
    }

    if out.len() < budget_left {
        out.extend(handle_ranged_focus_fire(
            sim,
            tick,
            bot_net_id,
            bot_team,
            roles,
            snapshot,
            memory,
            budget_left - out.len(),
        ));
    }

    out
}

#[allow(clippy::too_many_arguments)]
fn handle_friendly_fire_gate_and_artillery(
    sim: &Simulation,
    tick: u32,
    bot_net_id: u8,
    bot_team: i16,
    roles: &mut RoleCache,
    snapshot: &WorldSnapshot,
    memory: &mut MicroMemoryState,
    budget_left: usize,
) -> Vec<CommandPacket> {
    if budget_left == 0 || snapshot.friendly_artillery.is_empty() {
        return Vec::new();
    }
    let world = &sim.engine;
    let mut out = Vec::new();
    let mut stop_units: Vec<u16> = Vec::new();
    let mut retarget_groups: BTreeMap<u16, Vec<u16>> = BTreeMap::new();

    for &art_idx in &snapshot.friendly_artillery {
        let art = &world.monsters[art_idx];
        let art_id = art.identifier as u16;
        let profile = roles.monster_profile(world, art_idx);

        let current_unsafe =
            is_current_artillery_aim_unsafe(world, roles, bot_team, art_idx, &profile);
        let best_safe_target =
            find_best_safe_artillery_target(world, roles, bot_team, art_idx, &profile);

        if let Some((safe_target_idx, _score)) = best_safe_target {
            let safe_target_id = world.monsters[safe_target_idx].identifier as u16;
            let already_on_safe =
                art.flags & 0x08 != 0 && world.combat(art_idx).target == safe_target_idx as i16;
            if !already_on_safe {
                retarget_groups
                    .entry(safe_target_id)
                    .or_default()
                    .push(art_id);
            }
        } else if current_unsafe {
            let cooldown_end = memory.ff_stop_until.get(&art_id).copied().unwrap_or(0);
            if tick >= cooldown_end {
                stop_units.push(art_id);
                memory
                    .ff_stop_until
                    .insert(art_id, tick + FF_STOP_COOLDOWN_TICKS);
            }
        }
    }

    if !stop_units.is_empty()
        && out.len() < budget_left
        && let Some(pkt) = encode_general(bot_net_id, GENERAL_STOP, &stop_units)
    {
        out.push(pkt);
    }

    for (target_id, attackers) in retarget_groups {
        if out.len() >= budget_left {
            break;
        }
        if let Some(pkt) = encode_target(world, bot_net_id, 0, &attackers, &[target_id]) {
            out.push(pkt);
        }
    }

    out
}

fn is_current_artillery_aim_unsafe(
    world: &EngineWorld,
    roles: &mut RoleCache,
    bot_team: i16,
    art_idx: usize,
    profile: &UnitProfile,
) -> bool {
    let art = &world.monsters[art_idx];
    let c = world.combat(art_idx);

    if art.flags & 0x10 != 0 {
        let score = friendly_fire_score(world, roles, bot_team, c.location, profile.blast_radius);
        return score <= 0;
    }

    if let Ok(target_idx) = usize::try_from(c.target)
        && let Some(target_mon) = world.monsters.get(target_idx)
        && target_mon.identifier != 0
    {
        let impact = projected_impact_point(art.position, target_mon, profile.projectile_speed);
        let score = friendly_fire_score(world, roles, bot_team, impact, profile.blast_radius);
        if score <= 0 {
            return true;
        }
    }

    let def = &world.monster_definitions[art.definition];
    let auto_engage_range = i32::from(def.ai.engage_distance)
        .max(i32::from(def.ai.alert_radius))
        .max(profile.max_range);
    let mut nearest_enemy: Option<(i32, usize)> = None;
    for idx in 0..world.monsters.len() {
        if !is_enemy_perceivable(world, idx, bot_team) {
            continue;
        }
        let d = distance2d(
            world.monsters[idx].position.0 - art.position.0,
            world.monsters[idx].position.1 - art.position.1,
        );
        if d <= auto_engage_range && nearest_enemy.is_none_or(|(bd, _)| d < bd) {
            nearest_enemy = Some((d, idx));
        }
    }
    if let Some((_, enemy_idx)) = nearest_enemy {
        let impact = projected_impact_point(
            art.position,
            &world.monsters[enemy_idx],
            profile.projectile_speed,
        );
        return friendly_fire_score(world, roles, bot_team, impact, profile.blast_radius) <= 0;
    }

    false
}

fn find_best_safe_artillery_target(
    world: &EngineWorld,
    roles: &mut RoleCache,
    bot_team: i16,
    art_idx: usize,
    profile: &UnitProfile,
) -> Option<(usize, i32)> {
    let art_pos = world.monsters[art_idx].position;
    let max_reach = profile.max_range + 2 * WORLD_UNITS_PER_CELL;
    let mut best: Option<(i32, usize)> = None;

    for idx in 0..world.monsters.len() {
        if !is_enemy_perceivable(world, idx, bot_team) {
            continue;
        }
        let enemy = &world.monsters[idx];
        let dist = distance2d(enemy.position.0 - art_pos.0, enemy.position.1 - art_pos.1);
        if dist < profile.min_range || dist > max_reach {
            continue;
        }
        let impact = projected_impact_point(art_pos, enemy, profile.projectile_speed);
        let ff = friendly_fire_score(world, roles, bot_team, impact, profile.blast_radius);
        if ff <= 0 {
            continue;
        }
        let enemy_role = roles.monster_profile(world, idx).role;
        let role_bonus = match enemy_role {
            UnitRole::Detonator => 500,
            UnitRole::ExplosiveArtillery => 350,
            UnitRole::RangedDirect | UnitRole::HealerSupport => 250,
            UnitRole::MeleeVanguard => 0,
        };
        let total_score = ff + role_bonus - (dist / 16);
        if best.is_none_or(|(b, _)| total_score > b) {
            best = Some((total_score, idx));
        }
    }

    best.map(|(score, idx)| (idx, score))
}

#[allow(clippy::too_many_arguments)]
fn handle_ranged_focus_fire(
    sim: &Simulation,
    tick: u32,
    bot_net_id: u8,
    bot_team: i16,
    roles: &mut RoleCache,
    snapshot: &WorldSnapshot,
    memory: &mut MicroMemoryState,
    budget_left: usize,
) -> Vec<CommandPacket> {
    if budget_left == 0 || snapshot.friendly_ranged.is_empty() {
        return Vec::new();
    }
    let world = &sim.engine;
    let ranged_center = world.centerpoint(&snapshot.friendly_ranged);
    let max_range = snapshot
        .friendly_ranged
        .iter()
        .map(|&idx| roles.monster_profile(world, idx).max_range)
        .max()
        .unwrap_or(8 * WORLD_UNITS_PER_CELL);
    let engage_window = max_range + 2 * WORLD_UNITS_PER_CELL;

    let mut best_target: Option<(i32, usize)> = None;
    for idx in 0..world.monsters.len() {
        if !is_enemy_perceivable(world, idx, bot_team) {
            continue;
        }
        let enemy = &world.monsters[idx];
        let dist = distance2d(
            enemy.position.0 - ranged_center.0,
            enemy.position.1 - ranged_center.1,
        );
        if dist > engage_window {
            continue;
        }
        let enemy_profile = roles.monster_profile(world, idx);
        let role_priority = match enemy_profile.role {
            UnitRole::Detonator => 2_000,
            UnitRole::ExplosiveArtillery => 1_200,
            UnitRole::HealerSupport => 900,
            UnitRole::RangedDirect => 600,
            UnitRole::MeleeVanguard => 200,
        };
        let low_hp_bonus = (100 - monster_hp_percent(enemy)).clamp(0, 100) * 6;
        let in_range_bonus = if dist <= max_range { 400 } else { 0 };
        let score = role_priority + low_hp_bonus + in_range_bonus - (dist / 8);
        if best_target.is_none_or(|(b, _)| score > b) {
            best_target = Some((score, idx));
        }
    }

    let Some((_, target_idx)) = best_target else {
        return Vec::new();
    };
    let target_id = world.monsters[target_idx].identifier as u16;
    if let Some((last_id, last_tick)) = memory.last_ranged_target
        && last_id == target_id
        && tick.saturating_sub(last_tick) < 30
    {
        return Vec::new();
    }

    let attackers: Vec<u16> = snapshot
        .friendly_ranged
        .iter()
        .copied()
        .filter(|&idx| {
            let m = &world.monsters[idx];
            !(m.flags & 0x08 != 0 && world.combat(idx).target == target_idx as i16)
        })
        .map(|idx| world.monsters[idx].identifier as u16)
        .collect();
    if attackers.is_empty() {
        return Vec::new();
    }

    if let Some(pkt) = encode_target(world, bot_net_id, 0, &attackers, &[target_id]) {
        memory.last_ranged_target = Some((target_id, tick));
        return vec![pkt];
    }
    Vec::new()
}

#[allow(clippy::too_many_arguments)]
fn handle_hazard_evasion(
    sim: &Simulation,
    tick: u32,
    bot_net_id: u8,
    bot_team: i16,
    bot_formation: &FormationDefinition,
    roles: &mut RoleCache,
    snapshot: &WorldSnapshot,
    memory: &mut MicroMemoryState,
    budget_left: usize,
) -> Vec<CommandPacket> {
    if budget_left == 0 {
        return Vec::new();
    }
    let world = &sim.engine;
    let mut hazards: Vec<((i32, i32), i32)> = Vec::new();

    for idx in 0..world.monsters.len() {
        if !is_enemy_perceivable(world, idx, bot_team) {
            continue;
        }
        let profile = roles.monster_profile(world, idx);
        if profile.role == UnitRole::Detonator {
            hazards.push((world.monsters[idx].position, DETONATOR_EVADE_RADIUS_WU));
        }
    }

    for proj in sim
        .combat
        .flight
        .flights
        .iter()
        .chain(world.projectile_records.iter())
    {
        if let Some((impact, radius)) = incoming_explosive_flight_hazard(world, proj.as_ref()) {
            hazards.push((impact, radius));
        }
    }

    if hazards.is_empty() {
        return Vec::new();
    }

    let friendly_non_detonators = snapshot
        .friendly_vanguard
        .iter()
        .chain(snapshot.friendly_ranged.iter())
        .chain(snapshot.friendly_artillery.iter())
        .chain(snapshot.friendly_healers.iter())
        .copied();

    let mut threatened: Vec<usize> = Vec::new();
    let mut primary_hazard_pos = (0, 0);

    for f_idx in friendly_non_detonators {
        let m = &world.monsters[f_idx];
        let id = m.identifier as u16;
        if tick < memory.evasion_until.get(&id).copied().unwrap_or(0) {
            continue;
        }
        for &(hpos, hrad) in &hazards {
            if distance2d(m.position.0 - hpos.0, m.position.1 - hpos.1) <= hrad {
                if threatened.is_empty() {
                    primary_hazard_pos = hpos;
                }
                threatened.push(f_idx);
                break;
            }
        }
    }

    if threatened.is_empty() {
        return Vec::new();
    }

    let ids: Vec<u16> = threatened
        .iter()
        .map(|&idx| world.monsters[idx].identifier as u16)
        .collect();
    for &id in &ids {
        memory
            .evasion_until
            .insert(id, tick + EVASION_COOLDOWN_TICKS);
    }

    if ids.len() >= 2 {
        if let Some(pkt) = encode_general(bot_net_id, GENERAL_SCATTER, &ids) {
            return vec![pkt];
        }
    } else {
        let pos = world.monsters[threatened[0]].position;
        let dx = pos.0 - primary_hazard_pos.0;
        let dy = pos.1 - primary_hazard_pos.1;
        let len = distance2d(dx, dy).max(1);
        let retreat_dist = 4 * WORLD_UNITS_PER_CELL;
        let fallback = if dx == 0 && dy == 0 {
            (pos.0 + retreat_dist, pos.1)
        } else {
            (
                pos.0 + ((i64::from(dx) * i64::from(retreat_dist)) / i64::from(len)) as i32,
                pos.1 + ((i64::from(dy) * i64::from(retreat_dist)) / i64::from(len)) as i32,
            )
        };
        if let Some(pkt) = encode_movement(
            world,
            bot_net_id,
            bot_formation,
            &ids,
            &[fallback],
            None,
            None,
        ) {
            return vec![pkt];
        }
    }

    Vec::new()
}

fn incoming_explosive_flight_hazard(
    world: &EngineWorld,
    proj: &FlightProjectile,
) -> Option<((i32, i32), i32)> {
    let blast_radius = is_explosive_projectile(&world.catalog, proj.definition)?;
    let o = &proj.object;
    let at_rest = o.shape_flags & OBJECT_AT_REST != 0;
    let stationary = o.vx == 0 && o.vy == 0 && o.vz == 0;
    if (at_rest || stationary) && proj.countdown <= 0 {
        return None;
    }

    let danger_radius = blast_radius.max(2 * WORLD_UNITS_PER_CELL) + WORLD_UNITS_PER_CELL;
    if stationary {
        return Some(((o.x, o.y), danger_radius));
    }

    let lookahead_ticks = if o.vz < 0 && o.above_ground > 0 {
        (i32::from(o.above_ground) / (-i32::from(o.vz)).max(1)).clamp(1, 25)
    } else {
        12
    };
    let impact_x =
        o.x.saturating_add(i32::from(o.vx).saturating_mul(lookahead_ticks));
    let impact_y =
        o.y.saturating_add(i32::from(o.vy).saturating_mul(lookahead_ticks));
    Some(((impact_x, impact_y), danger_radius))
}

#[allow(clippy::too_many_arguments)]
fn handle_healer_specials(
    sim: &Simulation,
    tick: u32,
    bot_net_id: u8,
    roles: &mut RoleCache,
    snapshot: &WorldSnapshot,
    memory: &mut MicroMemoryState,
    budget_left: usize,
) -> Vec<CommandPacket> {
    if budget_left == 0 || snapshot.friendly_healers.is_empty() {
        return Vec::new();
    }
    let world = &sim.engine;
    let mut out = Vec::new();

    let candidates: Vec<(usize, i32, i32)> = snapshot
        .friendly_vanguard
        .iter()
        .chain(snapshot.friendly_ranged.iter())
        .chain(snapshot.friendly_artillery.iter())
        .chain(snapshot.friendly_healers.iter())
        .copied()
        .filter_map(|idx| {
            let m = &world.monsters[idx];
            let pct = monster_hp_percent(m);
            if pct >= HEAL_HP_PERCENT_THRESHOLD {
                return None;
            }
            let profile = roles.monster_profile(world, idx);
            let missing_priority = (100 - pct) * (profile.unit_weight / 10).max(10);
            Some((idx, pct, missing_priority))
        })
        .collect();

    if candidates.is_empty() {
        return Vec::new();
    }

    for &healer_idx in &snapshot.friendly_healers {
        if out.len() >= budget_left {
            break;
        }
        let healer = &world.monsters[healer_idx];
        let healer_id = healer.identifier as u16;
        if tick < memory.special_until.get(&healer_id).copied().unwrap_or(0) {
            continue;
        }

        let Some(&(wounded_idx, _, _)) = candidates
            .iter()
            .filter(|&&(idx, _, _)| {
                let pos = world.monsters[idx].position;
                distance2d(pos.0 - healer.position.0, pos.1 - healer.position.1)
                    <= 14 * WORLD_UNITS_PER_CELL
            })
            .max_by_key(|&&(idx, _, prio)| {
                let pos = world.monsters[idx].position;
                let dist = distance2d(pos.0 - healer.position.0, pos.1 - healer.position.1);
                prio - dist / 16
            })
        else {
            continue;
        };

        match resolve_healer_action(world, healer_idx) {
            Some(HealerCapability::EquipInventorySlot { proj_tag, slot }) => {
                let def_index = world.projectile_definition_index(proj_tag);
                if def_index >= 0
                    && let Some(pkt) = encode_inventory(bot_net_id, def_index, slot, &[healer_id])
                {
                    memory.special_until.insert(healer_id, tick + 10);
                    out.push(pkt);
                }
            }
            Some(HealerCapability::Ready { untargeted }) => {
                let pkt = if untargeted {
                    encode_general(bot_net_id, GENERAL_SPECIAL, &[healer_id])
                } else {
                    let ally_id = world.monsters[wounded_idx].identifier as u16;
                    encode_target(
                        world,
                        bot_net_id,
                        TARGET_FLAG_SPECIAL,
                        &[healer_id],
                        &[ally_id],
                    )
                };
                if let Some(pkt) = pkt {
                    memory
                        .special_until
                        .insert(healer_id, tick + SPECIAL_COOLDOWN_TICKS);
                    out.push(pkt);
                }
            }
            None => {}
        }
    }

    out
}

enum HealerCapability {
    Ready { untargeted: bool },
    EquipInventorySlot { proj_tag: FourCC, slot: i16 },
}

fn resolve_healer_action(world: &EngineWorld, healer_idx: usize) -> Option<HealerCapability> {
    let c = world.combat(healer_idx);
    if c.carried != -1
        && let Some(held) = world
            .projectiles
            .iter()
            .find(|p| p.object.index == i32::from(c.carried))
        && (held.object.charges > 0 || held.object.charges == -1)
        && let Some(atk) = projectile_heals_or_artifact_heals(&world.catalog, held.definition)
    {
        return Some(HealerCapability::Ready {
            untargeted: atk.flags & 0x0040 != 0,
        });
    }

    for (slot_idx, &obj_idx) in c.inventory.objects().iter().enumerate() {
        if obj_idx == -1 {
            continue;
        }
        let Some(held) = world
            .projectiles
            .iter()
            .find(|p| p.object.index == i32::from(obj_idx))
        else {
            continue;
        };
        if (held.object.charges > 0 || held.object.charges == -1)
            && projectile_heals_or_artifact_heals(&world.catalog, held.definition).is_some()
        {
            return Some(HealerCapability::EquipInventorySlot {
                proj_tag: held.definition,
                slot: slot_idx as i16,
            });
        }
    }

    let def = &world.monster_definitions[world.monsters[healer_idx].definition];
    for atk in &def.ai.attacks {
        if innate_attack_heals(world, atk) && c.mana >= atk.mana {
            return Some(HealerCapability::Ready {
                untargeted: atk.flags & 0x0040 != 0,
            });
        }
    }

    None
}

fn innate_attack_heals(world: &EngineWorld, atk: &AttackDefinition) -> bool {
    if atk.flags & 0x0080 != 0 && atk.flags_3c & 0x0001 != 0 {
        return true;
    }
    atk.projectile
        .and_then(|p| world.catalog.projectiles.get(&p))
        .is_some_and(|proj| proj.damage.deals_damage() && proj.damage.damage_lower_bound < 0)
}

#[allow(clippy::too_many_arguments)]
fn handle_detonator_specials(
    sim: &Simulation,
    tick: u32,
    bot_net_id: u8,
    bot_team: i16,
    roles: &mut RoleCache,
    snapshot: &WorldSnapshot,
    memory: &mut MicroMemoryState,
    budget_left: usize,
) -> Vec<CommandPacket> {
    if budget_left == 0 || snapshot.friendly_detonators.is_empty() {
        return Vec::new();
    }
    let world = &sim.engine;
    let mut out = Vec::new();

    for &det_idx in &snapshot.friendly_detonators {
        if out.len() >= budget_left {
            break;
        }
        let det = &world.monsters[det_idx];
        let det_id = det.identifier as u16;
        if tick < memory.special_until.get(&det_id).copied().unwrap_or(0) {
            continue;
        }
        let det_profile = roles.monster_profile(world, det_idx);
        let blast = det_profile.blast_radius.max(3 * WORLD_UNITS_PER_CELL);

        let mut adj_enemy_value = 0i32;
        let mut nearest_enemy_in_blast: Option<(i32, u16)> = None;
        let mut adj_friendly_value = 0i32;

        for idx in 0..world.monsters.len() {
            if idx == det_idx {
                continue;
            }
            let m = &world.monsters[idx];
            let d = distance2d(m.position.0 - det.position.0, m.position.1 - det.position.1);
            if d <= blast && is_enemy_perceivable(world, idx, bot_team) {
                let p = roles.monster_profile(world, idx);
                adj_enemy_value = adj_enemy_value.saturating_add(monster_combat_value(m, &p));
                let eid = m.identifier as u16;
                if nearest_enemy_in_blast.is_none_or(|(bd, _)| d < bd) {
                    nearest_enemy_in_blast = Some((d, eid));
                }
            } else if d <= blast + WORLD_UNITS_PER_CELL
                && is_friendly_or_allied_present(world, idx, bot_team)
            {
                let p = roles.monster_profile(world, idx);
                adj_friendly_value = adj_friendly_value.saturating_add(monster_combat_value(m, &p));
            }
        }

        let cost = det_profile.unit_weight.max(100);
        let worth_cost = adj_enemy_value * 2 >= cost * 3;
        let minimal_friendly_splash = adj_friendly_value * 4 <= adj_enemy_value;

        if worth_cost && minimal_friendly_splash {
            let pkt = if det_profile.self_detonation_untargeted {
                encode_general(bot_net_id, GENERAL_SPECIAL, &[det_id])
            } else if let Some((_, eid)) = nearest_enemy_in_blast {
                encode_target(world, bot_net_id, 0, &[det_id], &[eid])
            } else {
                encode_general(bot_net_id, GENERAL_SPECIAL, &[det_id])
            };
            if let Some(pkt) = pkt {
                memory
                    .special_until
                    .insert(det_id, tick + SPECIAL_COOLDOWN_TICKS);
                out.push(pkt);
            }
        }
    }

    out
}

fn estimate_monster_velocity(m: &EngineMonster) -> (i32, i32) {
    let vx = i32::from(m.object.velocity[0]);
    let vy = i32::from(m.object.velocity[1]);
    if vx != 0 || vy != 0 {
        return (vx, vy);
    }
    if matches!(m.mode, 2..=5) && m.speed > 0 {
        let t = trig_tables();
        let idx = ((m.facing.wrapping_add(0x20)) >> 6) as usize & 0x3ff;
        let wx = (i32::from(t.cosine[idx]) * i32::from(m.speed)) >> 14;
        let wy = (i32::from(t.sine[idx]) * i32::from(m.speed)) >> 14;
        return (wx, wy);
    }
    (0, 0)
}
