use std::collections::{BTreeMap, BTreeSet};

use mandrake_rec::{CommandPacket, WORLD_UNITS_PER_CELL};
use mandrake_sim::Simulation;
use mandrake_sim::engine_move::distance2d;
use mandrake_sim::formations::FormationDefinition;
use mandrake_sim::projectiles::FlightProjectile;

#[cfg(test)]
use crate::commands::{FORMATION_LOOSE_LINE, GENERAL_SCATTER, TARGET_FLAG_SPECIAL};
use crate::myth2::{self, Myth2WorldView};
use crate::params::BotParams;
use crate::policy::TacticalPolicyNet;
use crate::rng::BotRng;
use crate::roles::RoleCache;
#[cfg(test)]
use crate::roles::{UnitProfile, UnitRole};
use crate::strategy::{GAME_TYPE_ASSASSIN, StrategicPlan, WorldSnapshot};
#[cfg(test)]
use crate::strategy::{KOTH_CAPTURE_RADIUS, StrategicPosture};
use crate::terrain::TerrainGrid;
use crate::world::{BotCommandEncoder, BotWorldView};
#[cfg(test)]
use crate::world::{PickableItemView, ProjectileFlightView, UnitSpecialAction};
use evasion::{inspect_flight_hazard, point_to_segment_distance};

pub(super) mod artillery;
mod ballistics;
mod detonators;
mod evasion;
mod focus_fire;
mod kiting;
mod scavenge;
mod specials;
#[cfg(test)]
mod tests;

pub use artillery::{
    find_best_safe_artillery_target, find_best_safe_artillery_target_view,
    find_best_safe_artillery_target_with_policy,
};
pub use ballistics::{
    friendly_fire_score, friendly_fire_score_projected_view, friendly_fire_score_view,
    friendly_fire_score_with_weights, friendly_fire_score_with_weights_view,
    projected_impact_point, projected_impact_point_view,
};

pub(super) const DEFAULT_FF_MARGIN_WU: i32 = WORLD_UNITS_PER_CELL + (WORLD_UNITS_PER_CELL / 2);
pub(super) const DETONATOR_EVADE_RADIUS_WU: i32 = 5 * WORLD_UNITS_PER_CELL;
pub(super) const DETONATOR_SAFETY_MIN_CLEARANCE_WU: i32 = 8 * WORLD_UNITS_PER_CELL;
pub(super) const DETONATOR_SAFETY_THREAT_RANGE_WU: i32 = 18 * WORLD_UNITS_PER_CELL;
pub(super) const DETONATOR_SAFETY_FRIENDLY_VALUE_MIN: i32 = 300;
pub(super) const DETONATOR_SAFETY_COOLDOWN_TICKS: u32 = 45;
pub(super) const DETONATOR_SAFETY_WOUNDED_COOLDOWN_TICKS: u32 = 18;
pub(super) const DETONATOR_SAFETY_MOVE_PROTECT_TICKS: u32 = 60;
pub(super) const DETONATOR_SAFETY_STUCK_MIN_PROGRESS_WU: i32 = WORLD_UNITS_PER_CELL / 2;
pub(super) const DETONATOR_SAFETY_STEEP_Z_STEP_WU: i32 = 384;
pub(super) const FRIENDLY_DETONATOR_FF_MIN_VALUE: i32 = 800;
pub(super) const URGENT_EXPLOSIVE_THREAT_RANGE_WU: i32 = 12 * WORLD_UNITS_PER_CELL;
pub(super) const URGENT_EXPLOSIVE_THREAT_BONUS: i32 = 350;
pub(super) const EVASION_COOLDOWN_TICKS: u32 = 24;
pub(super) const SCATTER_EVASION_COOLDOWN_TICKS: u32 = 75;
pub(super) const EVASION_MOVE_PROTECT_TICKS: u32 = 16;
pub(super) const FAST_UNDODGEABLE_LINEAR_SPEED_WU: i32 = WORLD_UNITS_PER_CELL;
pub(super) const SCAVENGE_URGENT_HEAL_MAX_DIST_WU: i32 = 3 * WORLD_UNITS_PER_CELL;
pub(super) const SCAVENGE_URGENT_HEAL_HP_PCT: i32 = 70;
pub(super) const ENGAGED_MELEE_RANGE_WU: i32 =
    2 * WORLD_UNITS_PER_CELL + (WORLD_UNITS_PER_CELL / 2);
pub(super) const RANGED_FOCUS_SAME_TARGET_COOLDOWN_TICKS: u32 = 30;
pub(super) const RANGED_FOCUS_SWITCH_COOLDOWN_TICKS: u32 = 75;
pub(super) const RANGED_FOCUS_STICKINESS_BONUS: i32 = 180;
pub(super) const KITE_MOVE_PROTECT_TICKS: u32 = 14;
pub(super) const SINGLE_UNIT_KITE_COOLDOWN_TICKS: i32 = 35;
pub(super) const SPECIAL_COOLDOWN_TICKS: u32 = 25;
pub(super) const SPECIAL_ORDER_PROTECT_TICKS: u32 = 15;
pub(super) const HEALER_SPECIAL_COOLDOWN_TICKS: u32 = 60;
pub(super) const SCAVENGED_EQUIP_COOLDOWN_TICKS: u32 = 12;
pub(super) const SCAVENGED_USE_COOLDOWN_TICKS: u32 = 45;
pub(super) const SATCHEL_TRAP_COOLDOWN_TICKS: u32 = 90;
pub(super) const SATCHEL_RETREAT_DELAY_TICKS: u32 = 10;
pub(super) const COMBAT_SPECIAL_COOLDOWN_TICKS: u32 = 90;
pub(super) const HEAL_TARGET_RESERVATION_TICKS: u32 = 135;
pub(super) const FF_STOP_COOLDOWN_TICKS: u32 = 15;
pub(super) const FF_PASSIVE_STOP_COOLDOWN_TICKS: u32 = 90;
pub(super) const ARTILLERY_FALLBACK_MOVE_PROTECT_TICKS: u32 = 45;
pub(super) const ARTILLERY_REPOSITION_COOLDOWN_TICKS: u32 = 60;
pub(super) const CORRIDOR_LEAD_TICKS: i32 = 15;
pub(super) const ARTILLERY_ATKLOC_COOLDOWN_TICKS: u32 = 25;
pub(super) const ARTILLERY_FIRE_PROTECT_TICKS: u32 = 36;
pub(super) const FOCUS_HYSTERESIS_TICKS: u32 = 20;
pub(super) const MELEE_POUNCE_GLOBAL_COOLDOWN_TICKS: u32 = 45;
pub(super) const MELEE_POUNCE_SAME_TARGET_COOLDOWN_TICKS: u32 = 90;
pub(super) const MELEE_FOCUS_PROTECT_TICKS: u32 = 45;
pub(super) const SCAVENGE_MAX_DIST_WU: i32 = 12 * WORLD_UNITS_PER_CELL;
pub(super) const SCAVENGE_EXPLOSIVE_MAX_DIST_WU: i32 = 20 * WORLD_UNITS_PER_CELL;
pub(super) const SCAVENGE_EXPLOSIVE_PRIORITY_THRESHOLD: i32 = 700;
pub(super) const SCAVENGE_ENEMY_CLOSE_RANGE_WU: i32 = 5 * WORLD_UNITS_PER_CELL;
pub(super) const SCAVENGE_ARMY_COMBAT_SUPPRESS_RANGE_WU: i32 = 12 * WORLD_UNITS_PER_CELL;
pub(super) const PICKUP_ITEM_RESERVATION_TICKS: u32 = 150;
pub(super) const PICKUP_ITEM_RETRY_RESERVATION_TICKS: u32 = 360;
pub(super) const PICKUP_MOVE_PROTECT_TICKS: u32 = 90;
pub(super) const PICKUP_EXPLOSIVE_MOVE_PROTECT_TICKS: u32 = 150;
pub(super) const PICKUP_UNIT_COOLDOWN_TICKS: u32 = 180;
pub(super) const PICKUP_SPATIAL_COOLDOWN_TICKS: u32 = 900;
pub(super) const PICKUP_SPATIAL_COOLDOWN_RADIUS_WU: i32 = 4 * WORLD_UNITS_PER_CELL;
pub(super) const MAX_RECENT_PICKUP_SPOTS_PER_UNIT: usize = 8;
pub(super) const MAX_PICKUP_ATTEMPTS_PER_ITEM: u8 = 2;
pub(super) const SCAVENGED_CLOSE_IN_MAX_DIST_WU: i32 = 16 * WORLD_UNITS_PER_CELL;
pub(super) const SCAVENGED_CLOSE_IN_COOLDOWN_TICKS: u32 = 45;
pub(super) const SCAVENGED_CLOSE_IN_DEST_HYSTERESIS_TICKS: u32 = 90;
pub(super) const WIGHT_POP_OPENING_SECS: u32 = 30;
pub(super) const WIGHT_POP_ENEMY_ABORT_DIST_WU: i32 = 18 * WORLD_UNITS_PER_CELL;
pub(super) const WIGHT_POP_CARRIER_STAGE_DIST_WU: i32 = 5 * WORLD_UNITS_PER_CELL;
pub(super) const WIGHT_POP_CARRIER_MAX_RECRUIT_DIST_WU: i32 = 20 * WORLD_UNITS_PER_CELL;
pub(super) const WIGHT_POP_SCOOP_SETTLE_SECS: u32 = 2;
pub(super) const WIGHT_POP_SCOOP_MAX_SECS: u32 = 6;
pub(super) const WIGHT_POP_MAX_CARRIERS: usize = 3;

#[derive(Debug, Clone)]
pub(super) struct ActiveWightPop {
    pub(super) wight_id: u16,
    pub(super) healer_id: u16,
    pub(super) carrier_ids: Vec<u16>,
    pub(super) pop_pos: (i32, i32),
    pub(super) popped_at_tick: Option<u32>,
    pub(super) carriers_staged_until: u32,
}

#[derive(Debug, Clone, Default)]
pub(super) struct WightPopState {
    pub(super) rolled: Option<bool>,
    pub(super) active: Option<ActiveWightPop>,
    pub(super) completed: bool,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PickupReservation {
    pub(super) until: u32,
    pub(super) item_key: (i16, i16),
    pub(super) position: (i32, i32),
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PickupSpotCooldown {
    pub(super) position: (i32, i32),
    pub(super) until: u32,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct SatchelRetreat {
    pub(super) execute_at: u32,
    pub(super) drop_pos: (i32, i32),
    pub(super) blast_radius: i32,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct DetonatorSafetyMove {
    pub(super) origin: (i32, i32),
    pub(super) dest: (i32, i32),
    pub(super) last_check_pos: (i32, i32),
    pub(super) last_check_tick: u32,
    pub(super) stuck_count: u8,
}

#[derive(Debug, Clone, Default)]
pub struct MicroMemoryState {
    pub(super) evasion_until: BTreeMap<u16, u32>,
    pub(super) evasion_move_until: BTreeMap<u16, u32>,
    pub(super) kite_until: BTreeMap<u16, u32>,
    pub(super) kite_move_until: BTreeMap<u16, u32>,
    pub(super) special_until: BTreeMap<u16, u32>,
    pub(super) special_order_protect_until: BTreeMap<u16, u32>,
    pub(super) detonator_safety_until: BTreeMap<u16, u32>,
    pub(super) detonator_safety_move_until: BTreeMap<u16, u32>,
    pub(super) detonator_last_safety_move: BTreeMap<u16, DetonatorSafetyMove>,
    pub(super) satchel_cooldown_until: BTreeMap<u16, u32>,
    pub(super) scavenged_cooldown_until: BTreeMap<u16, u32>,
    pub(super) scavenged_move_until: BTreeMap<u16, u32>,
    pub(super) scavenged_move_dest: BTreeMap<u16, ((i32, i32), u32)>,
    pub(super) combat_special_cooldown_until: BTreeMap<u16, u32>,
    pub(super) pending_satchel_retreat: BTreeMap<u16, SatchelRetreat>,
    pub(super) healed_target_until: BTreeMap<u16, u32>,
    pub(super) ff_stop_until: BTreeMap<u16, u32>,
    pub(super) artillery_atkloc_until: BTreeMap<u16, u32>,
    pub(super) artillery_fire_until: BTreeMap<u16, u32>,
    pub(super) artillery_reposition_until: BTreeMap<u16, u32>,
    pub(super) micro_move_until: BTreeMap<u16, u32>,
    pub(super) micro_move_dest: BTreeMap<u16, (i32, i32)>,
    pub(super) pickup_until: BTreeMap<(i16, i16), u32>,
    pub(super) pickup_move_until: BTreeMap<u16, PickupReservation>,
    pub(super) pickup_attempts: BTreeMap<(i16, i16), u8>,
    pub(super) pickup_unit_tried: BTreeSet<(u16, (i16, i16))>,
    pub(super) pickup_unit_cooldown_until: BTreeMap<u16, u32>,
    pub(super) pickup_unit_recent_spots: BTreeMap<u16, Vec<PickupSpotCooldown>>,
    pub(super) last_ranged_target: Option<(u16, u32)>,
    pub(super) last_melee_target: Option<(u16, u32)>,
    pub(super) melee_focus_until: BTreeMap<u16, u32>,
    pub(super) first_seen_flight_tick: BTreeMap<i32, u32>,
    pub(super) flight_juke_rolls: BTreeMap<(u16, i32), bool>,
    pub(super) focus_pos: Option<(i32, i32)>,
    pub(super) focus_updated_tick: u32,
    pub(super) last_pre_game_tick: Option<u32>,
    pub(super) wight_pop: WightPopState,
}

impl MicroMemoryState {
    pub fn first_seen_flight_ticks(&self) -> &BTreeMap<i32, u32> {
        &self.first_seen_flight_tick
    }

    pub fn has_newly_matured_flight(&self, sim: &Simulation, tick: u32, delay_ticks: i32) -> bool {
        self.has_newly_matured_flight_view(&Myth2WorldView::new(sim), tick, delay_ticks)
    }

    pub fn has_newly_matured_flight_view<W: BotWorldView + ?Sized>(
        &self,
        world: &W,
        tick: u32,
        delay_ticks: i32,
    ) -> bool {
        if delay_ticks < 0 {
            return false;
        }
        let min_age = delay_ticks as u32;
        for idx in 0..world.flight_count() {
            let Some(proj) = world.flight(idx) else {
                continue;
            };
            if proj.explosive_blast_radius.is_none() && !proj.is_high_damage_linear {
                continue;
            }
            if let Some(&seen) = self.first_seen_flight_tick.get(&proj.tracking_key)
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

    pub fn note_pre_game_tick(&mut self, tick: u32) {
        self.last_pre_game_tick = Some(self.last_pre_game_tick.map_or(tick, |prev| prev.max(tick)));
    }

    pub(super) fn opening_origin_tick(&self, world_planning_time: u32) -> u32 {
        self.last_pre_game_tick.map_or(world_planning_time, |t| {
            t.saturating_add(1).max(world_planning_time)
        })
    }

    pub fn wight_pop_opening_enabled(&self) -> Option<bool> {
        self.wight_pop.rolled
    }

    pub fn is_unit_artillery_firing(&self, unit_id: u16, tick: u32) -> bool {
        tick < self
            .artillery_fire_until
            .get(&unit_id)
            .copied()
            .unwrap_or(0)
    }

    pub fn is_unit_held_for_wight_pop(&self, unit_id: u16) -> bool {
        let Some(active) = self.wight_pop.active.as_ref() else {
            return false;
        };
        if active.popped_at_tick.is_none() {
            unit_id == active.wight_id
                || unit_id == active.healer_id
                || active.carrier_ids.contains(&unit_id)
        } else {
            active.carrier_ids.contains(&unit_id)
        }
    }

    pub fn is_unit_melee_focusing(&self, unit_id: u16, tick: u32) -> bool {
        tick < self.melee_focus_until.get(&unit_id).copied().unwrap_or(0)
    }

    pub fn record_micro_move(&mut self, unit_id: u16, dest: (i32, i32), until: u32) {
        self.micro_move_until.insert(unit_id, until);
        self.micro_move_dest.insert(unit_id, dest);
    }

    pub fn micro_move_destination(&self, unit_id: u16, tick: u32) -> Option<(i32, i32)> {
        (tick < self.micro_move_until.get(&unit_id).copied().unwrap_or(0))
            .then(|| self.micro_move_dest.get(&unit_id).copied())
            .flatten()
    }

    pub(super) fn clear_recorded_micro_move(&mut self, unit_id: u16) {
        self.micro_move_until.remove(&unit_id);
        self.micro_move_dest.remove(&unit_id);
    }

    pub(super) fn is_artillery_fallback_moving(&self, unit_id: u16, tick: u32) -> bool {
        tick < self.micro_move_until.get(&unit_id).copied().unwrap_or(0)
    }

    pub(super) fn is_non_fallback_micro_moving(&self, unit_id: u16, tick: u32) -> bool {
        tick < self.evasion_move_until.get(&unit_id).copied().unwrap_or(0)
            || tick
                < self
                    .detonator_safety_move_until
                    .get(&unit_id)
                    .copied()
                    .unwrap_or(0)
            || tick < self.kite_move_until.get(&unit_id).copied().unwrap_or(0)
            || tick
                < self
                    .special_order_protect_until
                    .get(&unit_id)
                    .copied()
                    .unwrap_or(0)
            || tick
                < self
                    .scavenged_move_until
                    .get(&unit_id)
                    .copied()
                    .unwrap_or(0)
            || tick < self.pickup_move_until.get(&unit_id).map_or(0, |r| r.until)
            || self
                .pending_satchel_retreat
                .get(&unit_id)
                .is_some_and(|r| tick <= r.execute_at)
    }

    pub fn is_unit_micro_moving(&self, unit_id: u16, tick: u32) -> bool {
        self.is_non_fallback_micro_moving(unit_id, tick)
            || self.is_artillery_fallback_moving(unit_id, tick)
    }

    pub(super) fn is_unit_picking_up_near(&self, unit_id: u16, pos: (i32, i32), tick: u32) -> bool {
        self.pickup_move_until.get(&unit_id).is_some_and(|r| {
            tick < r.until
                && distance2d(pos.0 - r.position.0, pos.1 - r.position.1) <= WORLD_UNITS_PER_CELL
        })
    }

    pub fn sync_active_flights(&mut self, sim: &Simulation, tick: u32) {
        self.sync_active_flights_view(&Myth2WorldView::new(sim), tick);
    }

    pub fn sync_active_flights_view<W: BotWorldView + ?Sized>(&mut self, world: &W, tick: u32) {
        let mut active_keys = BTreeSet::new();
        for idx in 0..world.flight_count() {
            let Some(proj) = world.flight(idx) else {
                continue;
            };
            active_keys.insert(proj.tracking_key);
            self.first_seen_flight_tick
                .entry(proj.tracking_key)
                .or_insert(tick);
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
        self.update_attention_focus_view(
            &Myth2WorldView::new(sim),
            snapshot,
            tick,
            attention_radius_wu,
        )
    }

    pub fn update_attention_focus_view<W: BotWorldView + ?Sized>(
        &mut self,
        world: &W,
        snapshot: &WorldSnapshot,
        tick: u32,
        attention_radius_wu: i32,
    ) -> (i32, i32) {
        let focus = compute_attention_focus_view(
            world,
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
    myth2::flight_tracking_key(proj, fallback_slot)
}

pub fn compute_attention_focus(
    sim: &Simulation,
    snapshot: &WorldSnapshot,
    prev_focus: Option<(i32, i32)>,
    prev_tick: u32,
    tick: u32,
    attention_radius_wu: i32,
) -> (i32, i32) {
    compute_attention_focus_view(
        &Myth2WorldView::new(sim),
        snapshot,
        prev_focus,
        prev_tick,
        tick,
        attention_radius_wu,
    )
}

pub fn compute_attention_focus_view<W: BotWorldView + ?Sized>(
    world: &W,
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

    for idx in 0..world.flight_count() {
        let Some(proj) = world.flight(idx) else {
            continue;
        };
        if let Some(h) = inspect_flight_hazard(world, &proj)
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

pub struct MicroTickCtx<'a, W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized> {
    pub world: &'a W,
    pub encoder: &'a E,
    pub tick: u32,
    pub bot_net_id: u8,
    pub bot_team: i16,
    pub params: &'a BotParams,
    pub policy: &'a TacticalPolicyNet,
    pub focus_pos: (i32, i32),
    pub terrain: &'a TerrainGrid,
    pub roles: &'a mut RoleCache,
    pub snapshot: &'a WorldSnapshot,
    pub strategic_plan: Option<&'a StrategicPlan>,
    pub rng: &'a mut BotRng,
    pub memory: &'a mut MicroMemoryState,
}

pub struct Myth2MicroTickCtx<'a> {
    pub sim: &'a Simulation,
    pub tick: u32,
    pub bot_net_id: u8,
    pub bot_team: i16,
    pub bot_formation: &'a FormationDefinition,
    pub params: &'a BotParams,
    pub terrain: &'a TerrainGrid,
    pub roles: &'a mut RoleCache,
    pub snapshot: &'a WorldSnapshot,
    pub rng: &'a mut BotRng,
    pub memory: &'a mut MicroMemoryState,
}

pub fn issue_micro_orders(
    ctx: &mut Myth2MicroTickCtx<'_>,
    budget_left: usize,
) -> Vec<CommandPacket> {
    issue_micro_orders_with_policy(ctx, &TacticalPolicyNet::TRAINED_V3, budget_left)
}

pub fn issue_micro_orders_with_policy(
    ctx: &mut Myth2MicroTickCtx<'_>,
    policy: &TacticalPolicyNet,
    budget_left: usize,
) -> Vec<CommandPacket> {
    let view = Myth2WorldView::with_formation_definition(ctx.sim, *ctx.bot_formation);
    let mut view_ctx = MicroTickCtx {
        world: &view,
        encoder: &view,
        tick: ctx.tick,
        bot_net_id: ctx.bot_net_id,
        bot_team: ctx.bot_team,
        params: ctx.params,
        policy,
        focus_pos: (0, 0),
        terrain: ctx.terrain,
        roles: ctx.roles,
        snapshot: ctx.snapshot,
        strategic_plan: None,
        rng: ctx.rng,
        memory: ctx.memory,
    };
    issue_micro_orders_view(&mut view_ctx, budget_left)
}

pub fn issue_micro_orders_view<W: BotWorldView + ?Sized, E: BotCommandEncoder + ?Sized>(
    ctx: &mut MicroTickCtx<'_, W, E>,
    budget_left: usize,
) -> Vec<CommandPacket> {
    ctx.memory.sync_active_flights_view(ctx.world, ctx.tick);
    ctx.focus_pos = ctx.memory.update_attention_focus_view(
        ctx.world,
        ctx.snapshot,
        ctx.tick,
        ctx.params.attention_radius_wu,
    );

    if budget_left == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();

    if out.len() < budget_left {
        out.extend(detonators::handle_detonator_specials(
            ctx,
            budget_left - out.len(),
        ));
    }

    if out.len() < budget_left {
        out.extend(evasion::handle_hazard_evasion(ctx, budget_left - out.len()));
    }

    if out.len() < budget_left {
        out.extend(artillery::handle_friendly_fire_gate_and_artillery(
            ctx,
            budget_left - out.len(),
        ));
    }

    if ctx.params.max_commands_per_second >= 2 && out.len() < budget_left {
        out.extend(specials::handle_satchel_traps(ctx, budget_left - out.len()));
    }

    if ctx.params.enable_kiting && out.len() < budget_left {
        out.extend(kiting::handle_ranged_kiting(ctx, budget_left - out.len()));
    }

    if ctx.world.game_type() == GAME_TYPE_ASSASSIN
        && !ctx.snapshot.friendly_vips.is_empty()
        && out.len() < budget_left
    {
        out.extend(kiting::handle_assassin_vip_retreat(
            ctx,
            budget_left - out.len(),
        ));
    }

    if out.len() < budget_left {
        out.extend(specials::handle_wight_pop_opening(
            ctx,
            budget_left - out.len(),
        ));
    }

    if out.len() < budget_left {
        out.extend(specials::handle_healer_specials(
            ctx,
            budget_left - out.len(),
        ));
    }

    if out.len() < budget_left {
        out.extend(specials::handle_scavenged_items(
            ctx,
            budget_left - out.len(),
        ));
    }

    if out.len() < budget_left {
        out.extend(specials::handle_combat_specials(
            ctx,
            budget_left - out.len(),
        ));
    }

    if out.len() < budget_left {
        out.extend(scavenge::handle_scavenge_pickups(
            ctx,
            budget_left - out.len(),
        ));
    }

    if ctx.params.enable_focus_fire && out.len() < budget_left {
        out.extend(focus_fire::handle_ranged_focus_fire(
            ctx,
            budget_left - out.len(),
        ));
    }

    if ctx.params.enable_melee_pounce && out.len() < budget_left {
        out.extend(focus_fire::handle_melee_assault_focus(
            ctx,
            budget_left - out.len(),
        ));
    }

    out
}
