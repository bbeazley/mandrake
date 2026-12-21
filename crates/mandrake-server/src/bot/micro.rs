use std::collections::{BTreeMap, BTreeSet};

use mandrake_common::FourCC;
use mandrake_rec::{CommandPacket, WORLD_UNITS_PER_CELL};
use mandrake_sim::Simulation;
use mandrake_sim::attack_ai::AttackDefinition;
use mandrake_sim::engine_move::{arctangent, distance2d, trig_tables};
use mandrake_sim::engine_rng::{EngineMonster, EngineWorld};
use mandrake_sim::formations::FormationDefinition;
use mandrake_sim::projectiles::{FlightProjectile, OBJECT_AT_REST};

use crate::bot::commands::{
    FORMATION_LOOSE_LINE, GENERAL_SCATTER, GENERAL_SPECIAL, GENERAL_STOP, TARGET_FLAG_SPECIAL,
    encode_general, encode_inventory, encode_movement, encode_target,
};
use crate::bot::params::BotParams;
use crate::bot::policy::{TacticalPolicyNet, extract_target_features};
use crate::bot::rng::BotRng;
use crate::bot::roles::{
    RoleCache, UnitProfile, UnitRole, is_enemy_perceivable, is_explosive_projectile,
    is_friendly_or_allied_present, is_high_damage_linear_projectile, monster_combat_value,
    monster_hp_percent, projectile_heals_or_artifact_heals,
};
use crate::bot::strategy::WorldSnapshot;
use crate::bot::terrain::{
    MediaDepth, TerrainGrid, has_clear_ballistic_los, is_point_wet_for_explosives, sample_ground_z,
};

const DEFAULT_FF_MARGIN_WU: i32 = WORLD_UNITS_PER_CELL + (WORLD_UNITS_PER_CELL / 2);
const DETONATOR_EVADE_RADIUS_WU: i32 = 5 * WORLD_UNITS_PER_CELL;
const EVASION_COOLDOWN_TICKS: u32 = 24;
const EVASION_MOVE_PROTECT_TICKS: u32 = 16;
const KITE_MOVE_PROTECT_TICKS: u32 = 14;
const SPECIAL_COOLDOWN_TICKS: u32 = 25;
const FF_STOP_COOLDOWN_TICKS: u32 = 10;
const FOCUS_HYSTERESIS_TICKS: u32 = 20;

#[derive(Debug, Clone, Default)]
pub struct MicroMemoryState {
    evasion_until: BTreeMap<u16, u32>,
    evasion_move_until: BTreeMap<u16, u32>,
    kite_until: BTreeMap<u16, u32>,
    kite_move_until: BTreeMap<u16, u32>,
    special_until: BTreeMap<u16, u32>,
    ff_stop_until: BTreeMap<u16, u32>,
    last_ranged_target: Option<(u16, u32)>,
    last_melee_target: Option<(u16, u32)>,
    first_seen_flight_tick: BTreeMap<i32, u32>,
    flight_juke_rolls: BTreeMap<(u16, i32), bool>,
    focus_pos: Option<(i32, i32)>,
    focus_updated_tick: u32,
}

impl MicroMemoryState {
    pub fn first_seen_flight_ticks(&self) -> &BTreeMap<i32, u32> {
        &self.first_seen_flight_tick
    }

    pub fn has_newly_matured_flight(&self, sim: &Simulation, tick: u32, delay_ticks: i32) -> bool {
        if delay_ticks < 0 {
            return false;
        }
        let min_age = delay_ticks as u32;
        let catalog = &sim.engine.catalog;
        for (slot, proj) in sim
            .combat
            .flight
            .flights
            .iter()
            .chain(sim.engine.projectile_records.iter())
            .enumerate()
        {
            if is_explosive_projectile(catalog, proj.definition).is_none()
                && !is_high_damage_linear_projectile(catalog, proj.definition)
            {
                continue;
            }
            let key = flight_tracking_key(proj.as_ref(), slot);
            if let Some(&seen) = self.first_seen_flight_tick.get(&key)
                && tick.saturating_sub(seen) == min_age
            {
                return true;
            }
        }
        false
    }

    pub fn focus_pos(&self) -> Option<(i32, i32)> {
        self.focus_pos
    }

    pub fn is_unit_micro_moving(&self, unit_id: u16, tick: u32) -> bool {
        tick < self.evasion_move_until.get(&unit_id).copied().unwrap_or(0)
            || tick < self.kite_move_until.get(&unit_id).copied().unwrap_or(0)
    }

    pub fn sync_active_flights(&mut self, sim: &Simulation, tick: u32) {
        let mut active_keys = BTreeSet::new();
        for (slot, proj) in sim
            .combat
            .flight
            .flights
            .iter()
            .chain(sim.engine.projectile_records.iter())
            .enumerate()
        {
            let key = flight_tracking_key(proj.as_ref(), slot);
            active_keys.insert(key);
            self.first_seen_flight_tick.entry(key).or_insert(tick);
        }
        self.first_seen_flight_tick
            .retain(|k, _| active_keys.contains(k));
        self.flight_juke_rolls
            .retain(|&(_, k), _| active_keys.contains(&k));
    }

    pub fn update_attention_focus(
        &mut self,
        sim: &Simulation,
        snapshot: &WorldSnapshot,
        tick: u32,
        attention_radius_wu: i32,
    ) -> (i32, i32) {
        let focus = compute_attention_focus(
            sim,
            snapshot,
            self.focus_pos,
            self.focus_updated_tick,
            tick,
            attention_radius_wu,
        );
        if self.focus_pos != Some(focus) {
            self.focus_pos = Some(focus);
            self.focus_updated_tick = tick;
        }
        focus
    }
}

pub fn flight_tracking_key(proj: &FlightProjectile, fallback_slot: usize) -> i32 {
    if let Some(shape) = proj.shape.as_ref()
        && shape.index != -1
    {
        shape.index
    } else if proj.index != 0 {
        proj.index
    } else if proj.id != 0 {
        (proj.id as i32) ^ 0x4000_0000
    } else {
        (fallback_slot as i32) ^ 0x2000_0000
    }
}

pub fn compute_attention_focus(
    sim: &Simulation,
    snapshot: &WorldSnapshot,
    prev_focus: Option<(i32, i32)>,
    prev_tick: u32,
    tick: u32,
    attention_radius_wu: i32,
) -> (i32, i32) {
    if snapshot.friendly_points.is_empty() {
        return snapshot.army_center;
    }

    if let Some(prev) = prev_focus
        && tick.saturating_sub(prev_tick) < FOCUS_HYSTERESIS_TICKS
    {
        let prev_has_ally = snapshot
            .friendly_points
            .iter()
            .any(|&(fp, _)| distance2d(fp.0 - prev.0, fp.1 - prev.1) <= attention_radius_wu);
        let prev_has_contact = snapshot.enemy_points.iter().any(|&(ep, _)| {
            distance2d(ep.0 - prev.0, ep.1 - prev.1)
                <= attention_radius_wu + 6 * WORLD_UNITS_PER_CELL
        });
        if prev_has_ally && prev_has_contact {
            return cluster_centroid_near(&snapshot.friendly_points, prev);
        }
    }

    if !snapshot.enemy_points.is_empty() {
        let mut best_contact: Option<(i32, (i32, i32))> = None;
        for &(fpos, _) in &snapshot.friendly_points {
            let nearest_enemy = snapshot
                .enemy_points
                .iter()
                .map(|&(epos, _)| distance2d(epos.0 - fpos.0, epos.1 - fpos.1))
                .min()
                .unwrap_or(i32::MAX);
            if best_contact.is_none_or(|(bd, _)| nearest_enemy < bd) {
                best_contact = Some((nearest_enemy, fpos));
            }
        }
        if let Some((_, anchor)) = best_contact {
            return cluster_centroid_near(&snapshot.friendly_points, anchor);
        }
    }

    let world = &sim.engine;
    for proj in sim
        .combat
        .flight
        .flights
        .iter()
        .chain(world.projectile_records.iter())
    {
        if let Some(h) = inspect_flight_hazard(world, proj.as_ref())
            && let Some(&(fpos, _)) = snapshot.friendly_points.iter().find(|&&(fp, _)| {
                point_to_segment_distance(fp, h.start, h.impact)
                    <= h.radius + 2 * WORLD_UNITS_PER_CELL
            })
        {
            return cluster_centroid_near(&snapshot.friendly_points, fpos);
        }
    }

    cluster_centroid_near(&snapshot.friendly_points, snapshot.army_center)
}

fn cluster_centroid_near(points: &[((i32, i32), i32)], anchor: (i32, i32)) -> (i32, i32) {
    let radius = 6 * WORLD_UNITS_PER_CELL;
    let mut sx = 0i64;
    let mut sy = 0i64;
    let mut n = 0i64;
    for &(pos, _) in points {
        if distance2d(pos.0 - anchor.0, pos.1 - anchor.1) <= radius {
            sx += i64::from(pos.0);
            sy += i64::from(pos.1);
            n += 1;
        }
    }
    if n > 0 {
        ((sx / n) as i32, (sy / n) as i32)
    } else {
        anchor
    }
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
    friendly_fire_score_with_weights(
        world,
        roles,
        bot_team,
        impact_pos,
        blast_radius,
        DEFAULT_FF_MARGIN_WU,
        200,
    )
}

pub fn friendly_fire_score_with_weights(
    world: &EngineWorld,
    roles: &mut RoleCache,
    bot_team: i16,
    impact_pos: (i32, i32),
    blast_radius: i32,
    margin_wu: i32,
    ally_weight_pct: i32,
) -> i32 {
    let enemy_radius = blast_radius.max(WORLD_UNITS_PER_CELL);
    let ally_radius = enemy_radius + margin_wu.max(256);
    let mut enemy_value = 0i32;
    let mut friendly_value = 0i32;

    for idx in 0..world.monsters.len() {
        let m = &world.monsters[idx];
        let d = distance2d(m.position.0 - impact_pos.0, m.position.1 - impact_pos.1);
        if d > ally_radius {
            continue;
        }
        if d <= enemy_radius && is_enemy_perceivable(world, idx, bot_team) {
            let profile = roles.monster_profile(world, idx);
            enemy_value = enemy_value.saturating_add(monster_combat_value(m, &profile));
        } else if is_friendly_or_allied_present(world, idx, bot_team) {
            let profile = roles.monster_profile(world, idx);
            friendly_value = friendly_value.saturating_add(monster_combat_value(m, &profile));
        }
    }

    let ally_penalty = ((i64::from(friendly_value) * i64::from(ally_weight_pct.max(100))) / 100)
        .clamp(0, i64::from(i32::MAX)) as i32;
    enemy_value.saturating_sub(ally_penalty)
}

#[allow(clippy::too_many_arguments)]
pub fn issue_micro_orders(
    sim: &Simulation,
    tick: u32,
    bot_net_id: u8,
    bot_team: i16,
    bot_formation: &FormationDefinition,
    params: &BotParams,
    terrain: &TerrainGrid,
    roles: &mut RoleCache,
    snapshot: &WorldSnapshot,
    rng: &mut BotRng,
    memory: &mut MicroMemoryState,
    budget_left: usize,
) -> Vec<CommandPacket> {
    issue_micro_orders_with_policy(
        sim,
        tick,
        bot_net_id,
        bot_team,
        bot_formation,
        params,
        &TacticalPolicyNet::TRAINED_V3,
        terrain,
        roles,
        snapshot,
        rng,
        memory,
        budget_left,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn issue_micro_orders_with_policy(
    sim: &Simulation,
    tick: u32,
    bot_net_id: u8,
    bot_team: i16,
    bot_formation: &FormationDefinition,
    params: &BotParams,
    policy: &TacticalPolicyNet,
    terrain: &TerrainGrid,
    roles: &mut RoleCache,
    snapshot: &WorldSnapshot,
    rng: &mut BotRng,
    memory: &mut MicroMemoryState,
    budget_left: usize,
) -> Vec<CommandPacket> {
    memory.sync_active_flights(sim, tick);
    let focus_pos = memory.update_attention_focus(sim, snapshot, tick, params.attention_radius_wu);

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
            params,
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
            params,
            focus_pos,
            terrain,
            roles,
            snapshot,
            rng,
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
            params,
            policy,
            roles,
            snapshot,
            memory,
            budget_left - out.len(),
        ));
    }

    if params.enable_kiting && out.len() < budget_left {
        out.extend(handle_ranged_kiting(
            sim,
            tick,
            bot_net_id,
            bot_team,
            bot_formation,
            params,
            focus_pos,
            terrain,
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
            params,
            roles,
            snapshot,
            memory,
            budget_left - out.len(),
        ));
    }

    if params.enable_focus_fire && out.len() < budget_left {
        out.extend(handle_ranged_focus_fire(
            sim,
            tick,
            bot_net_id,
            bot_team,
            params,
            policy,
            focus_pos,
            roles,
            snapshot,
            memory,
            budget_left - out.len(),
        ));
    }

    if params.enable_melee_pounce && out.len() < budget_left {
        out.extend(handle_melee_assault_focus(
            sim,
            tick,
            bot_net_id,
            bot_team,
            params,
            policy,
            focus_pos,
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
    params: &BotParams,
    policy: &TacticalPolicyNet,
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
        if memory.is_unit_micro_moving(art_id, tick) {
            continue;
        }
        let profile = roles.monster_profile(world, art_idx);

        let current_unsafe =
            is_current_artillery_aim_unsafe(world, roles, bot_team, art_idx, &profile, params);
        let best_safe_target = find_best_safe_artillery_target_with_policy(
            world, roles, bot_team, art_idx, &profile, params, policy,
        );

        if let Some((safe_target_idx, _score)) = best_safe_target {
            if params.enable_focus_fire || current_unsafe {
                let safe_target_id = world.monsters[safe_target_idx].identifier as u16;
                let already_on_safe =
                    art.flags & 0x08 != 0 && world.combat(art_idx).target == safe_target_idx as i16;
                if !already_on_safe {
                    retarget_groups
                        .entry(safe_target_id)
                        .or_default()
                        .push(art_id);
                }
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

fn is_impact_wet_with_roll(
    world: &EngineWorld,
    shooter_pos: (i32, i32),
    impact: (i32, i32),
) -> bool {
    if is_point_wet_for_explosives(world, impact) {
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
    is_point_wet_for_explosives(world, ahead)
}

fn is_current_artillery_aim_unsafe(
    world: &EngineWorld,
    roles: &mut RoleCache,
    bot_team: i16,
    art_idx: usize,
    profile: &UnitProfile,
    params: &BotParams,
) -> bool {
    let art = &world.monsters[art_idx];
    let c = world.combat(art_idx);
    let check_wet = params.enable_wet_dud_gate && profile.duds_in_water;

    if art.flags & 0x10 != 0 {
        if check_wet && is_impact_wet_with_roll(world, art.position, c.location) {
            return true;
        }
        let score = friendly_fire_score_with_weights(
            world,
            roles,
            bot_team,
            c.location,
            profile.blast_radius,
            params.ff_margin_wu,
            params.ff_ally_weight_pct,
        );
        return score <= 0;
    }

    if let Ok(target_idx) = usize::try_from(c.target)
        && let Some(target_mon) = world.monsters.get(target_idx)
        && target_mon.identifier != 0
    {
        let impact = projected_impact_point(art.position, target_mon, profile.projectile_speed);
        if check_wet && is_impact_wet_with_roll(world, art.position, impact) {
            return true;
        }
        let score = friendly_fire_score_with_weights(
            world,
            roles,
            bot_team,
            impact,
            profile.blast_radius,
            params.ff_margin_wu,
            params.ff_ally_weight_pct,
        );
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
        if check_wet && is_impact_wet_with_roll(world, art.position, impact) {
            return true;
        }
        return friendly_fire_score_with_weights(
            world,
            roles,
            bot_team,
            impact,
            profile.blast_radius,
            params.ff_margin_wu,
            params.ff_ally_weight_pct,
        ) <= 0;
    }

    false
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
    let art = &world.monsters[art_idx];
    let art_pos = art.position;
    let art_z = art.object.z.max(sample_ground_z(world, art_pos));
    let max_reach = profile.max_range + 2 * WORLD_UNITS_PER_CELL;
    let check_wet = params.enable_wet_dud_gate && profile.duds_in_water;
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
        let impact_wet = check_wet && is_impact_wet_with_roll(world, art_pos, impact);
        if impact_wet && params.wet_dud_penalty >= 2_000 {
            continue;
        }
        if params.enable_ballistic_los {
            let target_z = enemy.object.z.max(sample_ground_z(world, impact));
            if !has_clear_ballistic_los(world, art_pos, art_z, impact, target_z, true) {
                continue;
            }
        }
        let ff = friendly_fire_score_with_weights(
            world,
            roles,
            bot_team,
            impact,
            profile.blast_radius,
            params.ff_margin_wu,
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
        let enemy_role = roles.monster_profile(world, idx).role;
        let role_bonus = match enemy_role {
            UnitRole::Detonator => 500,
            UnitRole::ExplosiveArtillery => 350,
            UnitRole::RangedDirect | UnitRole::HealerSupport => 250,
            UnitRole::MeleeVanguard => 0,
        };
        let policy_bonus = if params.use_learned_policy && params.policy_weight_pct > 0 {
            let t_feats =
                extract_target_features(world, roles, art_pos, art_z, profile.max_range, true, idx);
            (policy.score_target(&t_feats) * params.policy_weight_pct.clamp(0, 100)) / 100
        } else {
            0
        };
        let total_score = ff + role_bonus + policy_bonus - (dist / 32) - wet_pen;
        if best.is_none_or(|(b, _)| total_score > b) {
            best = Some((total_score, idx));
        }
    }

    best.map(|(score, idx)| (idx, score))
}

#[allow(clippy::too_many_arguments)]
fn handle_ranged_kiting(
    sim: &Simulation,
    tick: u32,
    bot_net_id: u8,
    bot_team: i16,
    bot_formation: &FormationDefinition,
    params: &BotParams,
    focus_pos: (i32, i32),
    terrain: &TerrainGrid,
    roles: &mut RoleCache,
    snapshot: &WorldSnapshot,
    memory: &mut MicroMemoryState,
    budget_left: usize,
) -> Vec<CommandPacket> {
    if budget_left == 0
        || (snapshot.friendly_ranged.is_empty() && snapshot.friendly_artillery.is_empty())
    {
        return Vec::new();
    }
    let world = &sim.engine;
    let trigger_wu = params.kite_trigger_wu.max(2 * WORLD_UNITS_PER_CELL);
    let mut threatened: Vec<(usize, (i32, i32))> = Vec::new();

    for &f_idx in snapshot
        .friendly_ranged
        .iter()
        .chain(snapshot.friendly_artillery.iter())
    {
        let m = &world.monsters[f_idx];
        if matches!(m.mode, 7 | 8) {
            continue;
        }
        let id = m.identifier as u16;
        if distance2d(m.position.0 - focus_pos.0, m.position.1 - focus_pos.1)
            > params.attention_radius_wu
        {
            continue;
        }
        if tick < memory.kite_until.get(&id).copied().unwrap_or(0)
            || memory.is_unit_micro_moving(id, tick)
        {
            continue;
        }
        let my_profile = roles.monster_profile(world, f_idx);
        let unit_trigger = if my_profile.role == UnitRole::ExplosiveArtillery {
            trigger_wu.min(
                (my_profile.min_range + WORLD_UNITS_PER_CELL).max(2 * WORLD_UNITS_PER_CELL + 256),
            )
        } else {
            trigger_wu
        };

        let mut nearest_melee: Option<(i32, (i32, i32))> = None;
        for idx in 0..world.monsters.len() {
            if !is_enemy_perceivable(world, idx, bot_team) {
                continue;
            }
            let e_role = roles.monster_profile(world, idx).role;
            if !matches!(e_role, UnitRole::MeleeVanguard | UnitRole::Detonator) {
                continue;
            }
            let epos = world.monsters[idx].position;
            let d = distance2d(epos.0 - m.position.0, epos.1 - m.position.1);
            if d > unit_trigger {
                continue;
            }
            let screened_by_vanguard = snapshot.friendly_vanguard.iter().any(|&v_idx| {
                let vpos = world.monsters[v_idx].position;
                let dv = distance2d(vpos.0 - epos.0, vpos.1 - epos.1);
                dv <= 3 * WORLD_UNITS_PER_CELL / 2 && dv < d
            });
            if screened_by_vanguard {
                continue;
            }
            if nearest_melee.is_none_or(|(bd, _)| d < bd) {
                nearest_melee = Some((d, epos));
            }
        }
        if let Some((_, epos)) = nearest_melee {
            threatened.push((f_idx, epos));
        }
    }

    if threatened.is_empty() {
        return Vec::new();
    }

    let unit_indices: Vec<usize> = threatened.iter().map(|&(idx, _)| idx).collect();
    let group_center = world.centerpoint(&unit_indices);
    let threat_pos = threatened[0].1;
    let mut retreat_dx = group_center.0 - threat_pos.0;
    let mut retreat_dy = group_center.1 - threat_pos.1;

    if !snapshot.friendly_vanguard.is_empty() {
        let screen_center = world.centerpoint(&snapshot.friendly_vanguard);
        retreat_dx = retreat_dx.saturating_add((screen_center.0 - threat_pos.0) / 2);
        retreat_dy = retreat_dy.saturating_add((screen_center.1 - threat_pos.1) / 2);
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
    let dest = choose_best_kite_destination(terrain, group_center, raw_dest, threat_pos);
    let facing = arctangent(
        threat_pos.0.wrapping_sub(dest.0),
        threat_pos.1.wrapping_sub(dest.1),
    );
    let ids: Vec<u16> = unit_indices
        .iter()
        .map(|&idx| world.monsters[idx].identifier as u16)
        .collect();
    let form = (ids.len() >= 2).then_some(FORMATION_LOOSE_LINE);

    if let Some(pkt) = encode_movement(
        world,
        bot_net_id,
        bot_formation,
        &ids,
        &[dest],
        form,
        Some(facing),
    ) {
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

fn choose_best_kite_destination(
    terrain: &TerrainGrid,
    origin: (i32, i32),
    desired: (i32, i32),
    threat_pos: (i32, i32),
) -> (i32, i32) {
    let mut best: Option<(i64, (i32, i32))> = None;
    for tile in terrain.tiles() {
        if !tile.is_walkable() || tile.media == MediaDepth::Deep {
            continue;
        }
        let d_desired = distance2d(tile.center.0 - desired.0, tile.center.1 - desired.1);
        if d_desired > 4 * WORLD_UNITS_PER_CELL {
            continue;
        }
        let d_threat = distance2d(tile.center.0 - threat_pos.0, tile.center.1 - threat_pos.1);
        let d_origin_threat = distance2d(origin.0 - threat_pos.0, origin.1 - threat_pos.1);
        if d_threat <= d_origin_threat {
            continue;
        }
        let dry_bonus = if tile.media == MediaDepth::Dry {
            800i64
        } else {
            -200
        };
        let score =
            dry_bonus + i64::from(tile.mean_z) * 4 + i64::from(d_threat) / 2 - i64::from(d_desired);
        if best.is_none_or(|(b, _)| score > b) {
            best = Some((score, tile.center));
        }
    }
    best.map_or(desired, |(_, pos)| pos)
}

#[allow(clippy::too_many_arguments)]
fn handle_ranged_focus_fire(
    sim: &Simulation,
    tick: u32,
    bot_net_id: u8,
    bot_team: i16,
    params: &BotParams,
    policy: &TacticalPolicyNet,
    focus_pos: (i32, i32),
    roles: &mut RoleCache,
    snapshot: &WorldSnapshot,
    memory: &mut MicroMemoryState,
    budget_left: usize,
) -> Vec<CommandPacket> {
    if budget_left == 0 || snapshot.friendly_ranged.is_empty() {
        return Vec::new();
    }
    let world = &sim.engine;
    let focused_ranged: Vec<usize> = snapshot
        .friendly_ranged
        .iter()
        .copied()
        .filter(|&idx| {
            let m = &world.monsters[idx];
            let id = m.identifier as u16;
            !memory.is_unit_micro_moving(id, tick)
                && distance2d(m.position.0 - focus_pos.0, m.position.1 - focus_pos.1)
                    <= params.attention_radius_wu
        })
        .collect();
    if focused_ranged.is_empty() {
        return Vec::new();
    }

    let ranged_center = world.centerpoint(&focused_ranged);
    let ranged_z = sample_ground_z(world, ranged_center);
    let max_range = focused_ranged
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
        if params.enable_ballistic_los {
            let enemy_z = enemy.object.z.max(sample_ground_z(world, enemy.position));
            if !has_clear_ballistic_los(
                world,
                ranged_center,
                ranged_z,
                enemy.position,
                enemy_z,
                false,
            ) {
                continue;
            }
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
        let heuristic_score = role_priority + low_hp_bonus + in_range_bonus - (dist / 8);
        let score = if params.use_learned_policy && params.policy_weight_pct > 0 {
            let w = params.policy_weight_pct.clamp(0, 100);
            let t_feats = extract_target_features(
                world,
                roles,
                ranged_center,
                ranged_z,
                max_range,
                false,
                idx,
            );
            let learned = policy.score_target(&t_feats);
            ((heuristic_score * (100 - w / 2)) / 100) + ((learned * 2 * w) / 100)
        } else {
            heuristic_score
        };
        if best_target.is_none_or(|(b, _)| score > b) {
            best_target = Some((score, idx));
        }
    }

    let Some((_, target_idx)) = best_target else {
        return Vec::new();
    };
    let target_pos = world.monsters[target_idx].position;
    let target_z = world.monsters[target_idx]
        .object
        .z
        .max(sample_ground_z(world, target_pos));
    let target_id = world.monsters[target_idx].identifier as u16;
    if let Some((last_id, last_tick)) = memory.last_ranged_target
        && last_id == target_id
        && tick.saturating_sub(last_tick) < 30
    {
        return Vec::new();
    }

    let attackers: Vec<u16> = focused_ranged
        .into_iter()
        .filter(|&idx| {
            let m = &world.monsters[idx];
            if m.flags & 0x08 != 0 && world.combat(idx).target == target_idx as i16 {
                return false;
            }
            if params.enable_ballistic_los {
                let sz = m.object.z.max(sample_ground_z(world, m.position));
                if !has_clear_ballistic_los(world, m.position, sz, target_pos, target_z, false) {
                    return false;
                }
            }
            true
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
fn handle_melee_assault_focus(
    sim: &Simulation,
    tick: u32,
    bot_net_id: u8,
    bot_team: i16,
    params: &BotParams,
    policy: &TacticalPolicyNet,
    focus_pos: (i32, i32),
    roles: &mut RoleCache,
    snapshot: &WorldSnapshot,
    memory: &mut MicroMemoryState,
    budget_left: usize,
) -> Vec<CommandPacket> {
    if budget_left == 0 || snapshot.friendly_vanguard.is_empty() {
        return Vec::new();
    }
    let world = &sim.engine;
    let ready_melee: Vec<usize> = snapshot
        .friendly_vanguard
        .iter()
        .copied()
        .filter(|&idx| {
            let m = &world.monsters[idx];
            let id = m.identifier as u16;
            if memory.is_unit_micro_moving(id, tick)
                || distance2d(m.position.0 - focus_pos.0, m.position.1 - focus_pos.1)
                    > params.attention_radius_wu
            {
                return false;
            }
            if matches!(m.mode, 7 | 8) {
                return false;
            }
            if m.flags & 0x08 != 0
                && let Ok(t) = usize::try_from(world.combat(idx).target)
                && is_enemy_perceivable(world, t, bot_team)
            {
                let d = distance2d(
                    world.monsters[t].position.0 - m.position.0,
                    world.monsters[t].position.1 - m.position.1,
                );
                if d <= 4 * WORLD_UNITS_PER_CELL {
                    return false;
                }
            }
            true
        })
        .collect();
    if ready_melee.is_empty() {
        return Vec::new();
    }

    let melee_center = world.centerpoint(&ready_melee);
    let melee_z = sample_ground_z(world, melee_center);
    let pounce_window = 5 * WORLD_UNITS_PER_CELL + 256;
    let mut best_target: Option<(i32, usize)> = None;
    for idx in 0..world.monsters.len() {
        if !is_enemy_perceivable(world, idx, bot_team) {
            continue;
        }
        let enemy = &world.monsters[idx];
        let ep = roles.monster_profile(world, idx);
        if ep.role == UnitRole::Detonator {
            continue;
        }
        let dist = distance2d(
            enemy.position.0 - melee_center.0,
            enemy.position.1 - melee_center.1,
        );
        if dist > pounce_window {
            continue;
        }
        let role_bonus = match ep.role {
            UnitRole::ExplosiveArtillery => 1_400,
            UnitRole::HealerSupport => 1_100,
            UnitRole::RangedDirect => 850,
            UnitRole::MeleeVanguard => 250,
            UnitRole::Detonator => -5_000,
        };
        let wounded_bonus = (100 - monster_hp_percent(enemy)).clamp(0, 100) * 5;
        if role_bonus <= 250 && wounded_bonus < 150 && dist > 3 * WORLD_UNITS_PER_CELL {
            continue;
        }
        let heuristic_score = role_bonus + wounded_bonus - (dist / 4);
        let score = if params.use_learned_policy && params.policy_weight_pct > 0 {
            let w = params.policy_weight_pct.clamp(0, 100);
            let t_feats = extract_target_features(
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
        if best_target.is_none_or(|(b, _)| score > b) {
            best_target = Some((score, idx));
        }
    }

    let Some((_, target_idx)) = best_target else {
        return Vec::new();
    };
    let target_id = world.monsters[target_idx].identifier as u16;
    if let Some((last_id, last_tick)) = memory.last_melee_target
        && last_id == target_id
        && tick.saturating_sub(last_tick) < 25
    {
        return Vec::new();
    }

    let target_pos = world.monsters[target_idx].position;
    let attackers: Vec<u16> = ready_melee
        .into_iter()
        .filter(|&idx| {
            let pos = world.monsters[idx].position;
            distance2d(pos.0 - target_pos.0, pos.1 - target_pos.1) <= 6 * WORLD_UNITS_PER_CELL
        })
        .take(5)
        .map(|idx| world.monsters[idx].identifier as u16)
        .collect();
    if attackers.is_empty() {
        return Vec::new();
    }

    if let Some(pkt) = encode_target(world, bot_net_id, 0, &attackers, &[target_id]) {
        memory.last_melee_target = Some((target_id, tick));
        return vec![pkt];
    }
    Vec::new()
}

#[derive(Debug, Clone, Copy)]
struct FlightHazard {
    key: i32,
    start: (i32, i32),
    low_corridor_start: (i32, i32),
    impact: (i32, i32),
    velocity: (i32, i32),
    radius: i32,
    corridor_radius: i32,
}

#[allow(clippy::too_many_arguments)]
fn handle_hazard_evasion(
    sim: &Simulation,
    tick: u32,
    bot_net_id: u8,
    bot_team: i16,
    bot_formation: &FormationDefinition,
    params: &BotParams,
    focus_pos: (i32, i32),
    terrain: &TerrainGrid,
    roles: &mut RoleCache,
    snapshot: &WorldSnapshot,
    rng: &mut BotRng,
    memory: &mut MicroMemoryState,
    budget_left: usize,
) -> Vec<CommandPacket> {
    if budget_left == 0 {
        return Vec::new();
    }
    let world = &sim.engine;
    let mut point_hazards: Vec<((i32, i32), i32)> = Vec::new();
    let mut flight_hazards: Vec<FlightHazard> = Vec::new();

    if params.juke_chance_pct > 0 {
        for idx in 0..world.monsters.len() {
            if !is_enemy_perceivable(world, idx, bot_team) {
                continue;
            }
            let profile = roles.monster_profile(world, idx);
            if profile.role == UnitRole::Detonator {
                point_hazards.push((world.monsters[idx].position, DETONATOR_EVADE_RADIUS_WU));
            }
        }

        let min_flight_age = params.reaction_delay_ticks.max(0) as u32;
        for (slot, proj) in sim
            .combat
            .flight
            .flights
            .iter()
            .chain(world.projectile_records.iter())
            .enumerate()
        {
            let key = flight_tracking_key(proj.as_ref(), slot);
            let first_seen = memory
                .first_seen_flight_tick
                .get(&key)
                .copied()
                .unwrap_or(tick);
            if tick.saturating_sub(first_seen) < min_flight_age {
                continue;
            }
            if let Some(mut fh) = inspect_flight_hazard(world, proj.as_ref()) {
                fh.key = key;
                flight_hazards.push(fh);
            }
        }
    }

    if point_hazards.is_empty() && flight_hazards.is_empty() {
        return Vec::new();
    }

    let friendly_non_detonators = snapshot
        .friendly_vanguard
        .iter()
        .chain(snapshot.friendly_ranged.iter())
        .chain(snapshot.friendly_artillery.iter())
        .chain(snapshot.friendly_healers.iter())
        .copied();

    let mut threatened_by_flight: Vec<usize> = Vec::new();
    let mut primary_flight: Option<FlightHazard> = None;
    let mut threatened_by_point: Vec<usize> = Vec::new();
    let mut primary_point_pos = (0, 0);

    for f_idx in friendly_non_detonators {
        let m = &world.monsters[f_idx];
        let id = m.identifier as u16;
        if distance2d(m.position.0 - focus_pos.0, m.position.1 - focus_pos.1)
            > params.attention_radius_wu
        {
            continue;
        }
        if tick < memory.evasion_until.get(&id).copied().unwrap_or(0) {
            continue;
        }
        let locked_in_swordfight = matches!(m.mode, 7 | 8)
            && snapshot.enemy_points.iter().any(|&(ep, _)| {
                distance2d(ep.0 - m.position.0, ep.1 - m.position.1)
                    <= WORLD_UNITS_PER_CELL + (WORLD_UNITS_PER_CELL * 3) / 4
            });

        let mut hit_flight = None;
        if !locked_in_swordfight {
            for fh in &flight_hazards {
                let in_impact =
                    distance2d(m.position.0 - fh.impact.0, m.position.1 - fh.impact.1) <= fh.radius;
                let in_corridor = fh.corridor_radius > 0
                    && point_to_segment_distance(m.position, fh.low_corridor_start, fh.impact)
                        <= fh.corridor_radius;
                if in_impact || in_corridor {
                    let will_juke = if params.juke_chance_pct >= 100 {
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
        }

        if let Some(fh) = hit_flight {
            if primary_flight.is_none() {
                primary_flight = Some(fh);
            }
            threatened_by_flight.push(f_idx);
            continue;
        }

        for &(hpos, hrad) in &point_hazards {
            if distance2d(m.position.0 - hpos.0, m.position.1 - hpos.1) <= hrad {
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
            .map(|&idx| world.monsters[idx].identifier as u16)
            .collect();
        for &id in &ids {
            memory
                .evasion_until
                .insert(id, tick + EVASION_COOLDOWN_TICKS);
            memory
                .evasion_move_until
                .insert(id, tick + EVASION_MOVE_PROTECT_TICKS);
        }

        if fh.velocity.0 != 0 || fh.velocity.1 != 0 {
            let group_center = world.centerpoint(&threatened_by_flight);
            let juke_dest = choose_perpendicular_juke_point(
                terrain,
                group_center,
                fh.velocity,
                fh.impact,
                params.juke_step_wu,
                &threatened_by_flight,
                world,
                snapshot,
            );
            if let Some(pkt) = encode_movement(
                world,
                bot_net_id,
                bot_formation,
                &ids,
                &[juke_dest],
                None,
                None,
            ) {
                return vec![pkt];
            }
        } else if ids.len() >= 2 {
            if let Some(pkt) = encode_general(bot_net_id, GENERAL_SCATTER, &ids) {
                return vec![pkt];
            }
        } else {
            let pos = world.monsters[threatened_by_flight[0]].position;
            let fallback = radial_step_away(pos, fh.impact, params.juke_step_wu);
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
    }

    if !threatened_by_point.is_empty() {
        let ids: Vec<u16> = threatened_by_point
            .iter()
            .map(|&idx| world.monsters[idx].identifier as u16)
            .collect();
        for &id in &ids {
            memory
                .evasion_until
                .insert(id, tick + EVASION_COOLDOWN_TICKS);
            memory
                .evasion_move_until
                .insert(id, tick + EVASION_MOVE_PROTECT_TICKS);
        }

        if ids.len() >= 2 {
            if let Some(pkt) = encode_general(bot_net_id, GENERAL_SCATTER, &ids) {
                return vec![pkt];
            }
        } else {
            let pos = world.monsters[threatened_by_point[0]].position;
            let fallback = radial_step_away(pos, primary_point_pos, 4 * WORLD_UNITS_PER_CELL);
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
    }

    Vec::new()
}

#[allow(clippy::too_many_arguments)]
fn choose_perpendicular_juke_point(
    terrain: &TerrainGrid,
    origin: (i32, i32),
    velocity: (i32, i32),
    impact: (i32, i32),
    step_wu: i32,
    threatened_indices: &[usize],
    world: &EngineWorld,
    snapshot: &WorldSnapshot,
) -> (i32, i32) {
    let step = step_wu.max(2 * WORLD_UNITS_PER_CELL);
    let vlen = distance2d(velocity.0, velocity.1).max(1);
    let perp_x = ((-i64::from(velocity.1) * i64::from(step)) / i64::from(vlen)) as i32;
    let perp_y = ((i64::from(velocity.0) * i64::from(step)) / i64::from(vlen)) as i32;

    let left = (origin.0 + perp_x, origin.1 + perp_y);
    let right = (origin.0 - perp_x, origin.1 - perp_y);
    let threatened_positions: Vec<(i32, i32)> = threatened_indices
        .iter()
        .map(|&idx| world.monsters[idx].position)
        .collect();

    let score_side = |cand: (i32, i32)| -> i64 {
        let tile = terrain.tile_at_world(cand.0, cand.1);
        let walk_score = if tile.is_walkable() { 0i64 } else { -20_000 };
        let media_score = match tile.media {
            MediaDepth::Dry => 600i64,
            MediaDepth::Shallow => -600,
            MediaDepth::Deep => -10_000,
        };
        let dist_impact = i64::from(distance2d(cand.0 - impact.0, cand.1 - impact.1));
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
        walk_score + media_score + dist_impact - ally_crowd_penalty
    };

    if score_side(left) >= score_side(right) {
        left
    } else {
        right
    }
}

fn radial_step_away(pos: (i32, i32), hazard: (i32, i32), step_wu: i32) -> (i32, i32) {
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

fn point_to_segment_distance(p: (i32, i32), a: (i32, i32), b: (i32, i32)) -> i32 {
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

fn inspect_flight_hazard(world: &EngineWorld, proj: &FlightProjectile) -> Option<FlightHazard> {
    let (danger_radius, corridor_radius) =
        if let Some(blast) = is_explosive_projectile(&world.catalog, proj.definition) {
            let rad = blast.max(2 * WORLD_UNITS_PER_CELL) + WORLD_UNITS_PER_CELL;
            (rad, WORLD_UNITS_PER_CELL + 128)
        } else if is_high_damage_linear_projectile(&world.catalog, proj.definition) {
            let rad = WORLD_UNITS_PER_CELL + (WORLD_UNITS_PER_CELL / 2);
            (rad, WORLD_UNITS_PER_CELL + 128)
        } else {
            return None;
        };

    let o = &proj.object;
    let at_rest = o.shape_flags & OBJECT_AT_REST != 0;
    let stationary = o.vx == 0 && o.vy == 0 && o.vz == 0;
    if (at_rest || stationary) && proj.countdown <= 0 {
        return None;
    }

    let start = (o.x, o.y);
    if stationary {
        return Some(FlightHazard {
            key: 0,
            start,
            low_corridor_start: start,
            impact: start,
            velocity: (0, 0),
            radius: danger_radius,
            corridor_radius: 0,
        });
    }

    let vx = i32::from(o.vx);
    let vy = i32::from(o.vy);
    let mut x = o.x;
    let mut y = o.y;
    let mut z = o.z;
    let mut vz = i32::from(o.vz);
    let gravity = world
        .catalog
        .flights
        .get(&proj.definition)
        .map_or(-2, |fd| {
            let g = i32::from(fd.physics.gravity);
            if g == 0 { -2 } else { g }
        });
    let mut low_corridor_start: Option<(i32, i32)> = None;
    if z - sample_ground_z(world, start) <= 260 {
        low_corridor_start = Some(start);
    }

    for _ in 0..50 {
        x = x.saturating_add(vx);
        y = y.saturating_add(vy);
        vz = vz.saturating_add(gravity);
        z = z.saturating_add(vz);
        let gz = sample_ground_z(world, (x, y));
        if low_corridor_start.is_none() && z - gz <= 260 {
            low_corridor_start = Some((x, y));
        }
        if z <= gz {
            break;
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
    })
}

#[allow(clippy::too_many_arguments)]
fn handle_healer_specials(
    sim: &Simulation,
    tick: u32,
    bot_net_id: u8,
    params: &BotParams,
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
    let hp_threshold = params.heal_hp_threshold_pct.clamp(25, 90);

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
            if pct >= hp_threshold {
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
    params: &BotParams,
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
    let worth_ratio = i64::from(params.detonator_worth_ratio_pct.max(80));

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

        let cost = i64::from(det_profile.unit_weight.max(100));
        let worth_cost = i64::from(adj_enemy_value) * 100 >= cost * worth_ratio;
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
