use std::collections::HashMap;

use mandrake_common::FourCC;
use mandrake_rec::m3::M3MonsterInitializer;
use mandrake_tag::mesh::{MarkerEntry, MarkerPaletteEntry};

use crate::data::M3Data;
use crate::physics::{MeshHeightMode, OBJE_FLAG_FOLLOWS_GROUND, get_mesh_height};
use crate::rng::M3Rng;

pub(super) const MARKER_TYPE_SCENERY: i16 = 1;
pub(super) const MARKER_TYPE_UNIT: i16 = 3;
pub(super) const MARKER_TYPE_PROJECTILE: i16 = 9;

pub(super) const SCENERY_FLAG_RANDOM_FACING: u32 = 0x2;
pub(super) const AMBIENT_LIFE_SOAR: FourCC = FourCC(*b"soar");

pub const SITE_PARTICLE_INIT: u32 = 1;
pub const SITE_PARTICLE_CLOCK: u32 = 82;
pub const SITE_PARTICLE_DENSITY: u32 = 83;
pub const SITE_SCENERY_SCALE: u32 = 2;
pub const SITE_SCENERY_FACING: u32 = 3;
pub const SITE_SKMD_PART: u32 = 4;
pub const SITE_SKMD_TXST_PERM: u32 = 5;
pub const SITE_OBJECT_RADIUS: u32 = 6;
pub const SITE_MONSTER_SCALE: u32 = 7;
pub const SITE_MONSTER_UNIT_PERM: u32 = 8;
pub const SITE_MONSTER_COUNTER_INIT: u32 = 9;
pub const SITE_MONSTER_COUNTER_STEP: u32 = 10;
pub const SITE_MONSTER_LEFT_HANDED: u32 = 11;
pub const SITE_MONSTER_ACTION_TIMER: u32 = 12;
pub const SITE_MONSTER_ANIM_STATE: u32 = 13;
pub const SITE_MONSTER_SOARING: u32 = 14;
pub const SITE_MONSTER_SPEED_JITTER: u32 = 15;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttachedSkmdParts {
    inline: [u16; 4],
    len: u8,
    overflow: Option<Box<[u16]>>,
}

impl AttachedSkmdParts {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, value: u16) {
        if let Some(ov) = self.overflow.take() {
            let mut v = ov.into_vec();
            v.push(value);
            self.overflow = Some(v.into_boxed_slice());
            return;
        }
        let n = usize::from(self.len);
        if n < self.inline.len() {
            self.inline[n] = value;
            self.len += 1;
        } else {
            let mut v = Vec::with_capacity(5);
            v.extend_from_slice(&self.inline);
            v.push(value);
            self.overflow = Some(v.into_boxed_slice());
        }
    }

    pub fn as_slice(&self) -> &[u16] {
        if let Some(ov) = self.overflow.as_deref() {
            ov
        } else {
            &self.inline[..usize::from(self.len)]
        }
    }

    pub fn to_vec_fast(&self) -> Vec<u16> {
        let s = self.as_slice();
        if s.is_empty() { Vec::new() } else { s.to_vec() }
    }
}

impl std::ops::Deref for AttachedSkmdParts {
    type Target = [u16];

    fn deref(&self) -> &[u16] {
        self.as_slice()
    }
}

impl PartialEq<Vec<u16>> for AttachedSkmdParts {
    fn eq(&self, other: &Vec<u16>) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl PartialEq<AttachedSkmdParts> for Vec<u16> {
    fn eq(&self, other: &AttachedSkmdParts) -> bool {
        self.as_slice() == other.as_slice()
    }
}

#[derive(Debug, Clone)]
pub struct M3Object {
    pub object_tag: Option<FourCC>,
    pub skmd_tag: Option<FourCC>,
    pub is_skeletal: bool,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub vx: i16,
    pub vy: i16,
    pub vz: i16,
    pub height_above_mesh: i16,
    pub facing: u16,
    pub pitch: i16,
    pub roll: i16,
    pub scale: i16,
    pub radius: i16,
    pub vitality: i16,
    pub max_vitality: i16,
    pub col_radius: i16,
    pub min_z: i16,
    pub max_z: i16,
    pub hover_height: i16,
    pub fade_counter: i8,
    pub owner_object: Option<usize>,
    pub attached_object: Option<usize>,
    pub identifier: i16,
    pub owner_type: u8,
    pub owner_index: Option<usize>,
    pub dormant_proj_tag: Option<FourCC>,
    pub dormant_visual_owner: Option<(i16, FourCC)>,
    pub active_proj_tag: Option<FourCC>,
    pub scenery_tag: Option<FourCC>,
    pub scenery_impassable: bool,
    pub animating_scenery: bool,
    pub sway: bool,
    pub skmd_part: u16,
    pub attached_skmd_parts: AttachedSkmdParts,
    pub attached_skmds: Vec<AttachedSkmd>,
    pub txst_perm: u16,
    pub flags: u32,
    pub activation_flags: u16,
    pub current_state: i16,
    pub current_anim: Option<u16>,
    pub current_frame: i16,
    pub prev_anim: Option<u16>,
    pub prev_frame: i16,
    pub anim_speed: i32,
    pub anim_accum: i32,
    pub blend_weight: f32,
    pub blend_duration: f32,
    pub anim_just_changed: bool,
    pub anim_finished: bool,
    pub anim_origin: [i32; 3],
    pub anim_prev_facing: u16,
    pub cell_order: u32,
    pub generation: u32,
    pub skelmodel_id: u64,
    pub artifact_charges: i8,
}

#[derive(Debug, Clone)]
pub struct M3Monster {
    pub identifier: i16,
    pub unit_tag: FourCC,
    pub monster_tag: FourCC,
    pub object_index: usize,
    pub team: i16,
    pub owner_player: i16,
    pub marker_index: Option<usize>,
    pub flags: u32,
    pub flags2: u32,
    pub desired_facing: u16,
    pub goal_facing: u16,
    pub action: u8,
    pub sub_action: u8,
    pub field_0f: i8,
    pub blocked_ticks: i16,
    pub dist_to_dest: i16,
    pub waypoint_count: i8,
    pub waypoint_index: i8,
    pub waypoints: Vec<[i32; 2]>,
    pub has_path: bool,
    pub dest_x: i32,
    pub dest_y: i32,
    pub path_dest_x: i32,
    pub path_dest_y: i32,
    pub timer_b2: i16,
    pub mana: i16,
    pub ammo_remaining: i8,
    pub movement_speed: i16,
    pub field_df: u8,
    pub confusion_timer: i16,
    pub idle_timer: i16,
    pub alive: bool,
    pub target: Option<usize>,
    pub formation_id: u16,
    pub formation_type: i16,
    pub formation_slot: i16,
    pub formation_facing: u16,
    pub attack_index: i8,
    pub attack_cooldown: i16,
    pub attack_vel: i16,
    pub attack_flight_time: i16,
    pub attack_pitch: u16,
    pub attack_target_pos: Option<[i32; 3]>,
    pub guard_pos: Option<[i32; 2]>,
    pub special_requested: bool,
    pub kills: u32,
    pub damage_dealt: u32,
    pub damage_taken: u32,
    pub experience: i16,
    pub levels_survived: u8,
    pub unit_perm: u8,
    pub name_index: u8,
    pub custom_name: String,
    pub last_attacker: Option<(usize, i16)>,
    pub controllable: bool,
    pub is_winning_team: bool,
    pub map_action_waypoint_reached: bool,
    pub map_action_index: Option<usize>,
    pub pickup_object: Option<usize>,
    pub pickup_object_gen: u32,
    pub carried_object: Option<usize>,
    pub carried_artifact: Option<FourCC>,
    pub cell_impassability_flags: u8,
}

#[derive(Debug, Clone)]
pub struct InitializerSlot {
    pub init: M3MonsterInitializer,
    pub used: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct ParticleClockState {
    pub phase: usize,
    pub clock: i32,
    pub transitioning: bool,
    pub transition_duration: i16,
    pub start_density: u16,
    pub target_density: u16,
}

fn cos_pi_ratio_q60(elapsed: i64, dur: i16) -> i128 {
    const Q: u32 = 60;
    const ONE: i128 = 1i128 << Q;
    // pi * 2^60 rounded to nearest integer.
    const PI_Q60: i128 = 3_622_009_729_038_561_421;

    let d = i128::from(dur);
    let period = 2 * d;
    let mut rem = i128::from(elapsed).rem_euclid(period);
    if rem > d {
        rem = period - rem;
    }
    let negate = 2 * rem > d;
    if negate {
        rem = d - rem;
    }
    let x = (PI_Q60 * rem) / d;
    let x2 = (x * x) >> Q;

    let mut sum = ONE;
    let mut term = ONE;
    for k in 1..=12i128 {
        term = -((term * x2) >> Q) / ((2 * k - 1) * (2 * k));
        sum += term;
    }
    if negate { -sum } else { sum }
}

impl ParticleClockState {
    pub fn init(def: crate::data::ParticleClockDef, rng: &mut M3Rng) -> Self {
        let p0 = def.phases[0];
        let delta = if p0.density_range != 0 {
            rng.draw_scaled(SITE_PARTICLE_INIT, i32::from(p0.density_range)) as u16
        } else {
            0
        };
        let mut state = Self {
            phase: 0,
            clock: 0,
            transitioning: false,
            transition_duration: 0,
            start_density: 0,
            target_density: p0.density_base.wrapping_add(delta),
        };
        state.reset_clock(def, false, rng);
        state
    }

    pub fn current_density(&self) -> u16 {
        if !self.transitioning || self.transition_duration <= 0 {
            return self.target_density;
        }
        const ONE_Q60: i128 = 1i128 << 60;
        let elapsed = i64::from(self.transition_duration) - i64::from(self.clock);
        let cos_q60 = cos_pi_ratio_q60(elapsed, self.transition_duration);
        let u1 = u32::from(self.start_density);
        let u2 = u32::from(self.target_density);
        if u1 < u2 {
            let frac = ((((ONE_Q60 - cos_q60) * 65535) >> 60) >> 1).clamp(0, 0xffff) as u32;
            (u1 + (((u2 - u1) * frac) >> 16)) as u16
        } else {
            let frac = ((((cos_q60 + ONE_Q60) * 65535) >> 60) >> 1).clamp(0, 0xffff) as u32;
            (u2 + (((u1 - u2) * frac) >> 16)) as u16
        }
    }

    fn reset_clock(
        &mut self,
        def: crate::data::ParticleClockDef,
        transitioning: bool,
        rng: &mut M3Rng,
    ) {
        let p = def.phases[self.phase];
        let (base, range) = if transitioning {
            (i32::from(p.transition_base), i32::from(p.transition_range))
        } else {
            (i32::from(p.duration_base), i32::from(p.duration_range))
        };
        let extra = if range > 0 {
            rng.draw_scaled(SITE_PARTICLE_CLOCK, range)
        } else {
            0
        };
        self.clock = base + extra;
    }

    pub fn start_transition(&mut self, def: crate::data::ParticleClockDef, rng: &mut M3Rng) {
        let next_phase = if self.phase + 1 == 2 {
            0
        } else {
            self.phase + 1
        };
        self.transitioning = true;
        self.reset_clock(def, true, rng);
        self.transition_duration = self.clock as i16;
        self.start_density = self.target_density;
        let dr = def.phases[next_phase].density_range;
        let delta = if dr != 0 {
            rng.draw_scaled(SITE_PARTICLE_DENSITY, i32::from(dr)) as u16
        } else {
            0
        };
        self.target_density = def.phases[next_phase].density_base.wrapping_add(delta);
    }

    pub fn update(&mut self, def: crate::data::ParticleClockDef, rng: &mut M3Rng) {
        if !self.transitioning && (def.flags & 0x1) != 0 {
            return;
        }
        self.clock -= 1;
        if self.clock > 0 {
            return;
        }
        let next_phase = if self.phase + 1 == 2 {
            0
        } else {
            self.phase + 1
        };
        self.transitioning = !self.transitioning;
        self.reset_clock(def, self.transitioning, rng);
        if self.transitioning {
            self.transition_duration = self.clock as i16;
            self.start_density = self.target_density;
            let dr = def.phases[next_phase].density_range;
            let delta = if dr != 0 {
                rng.draw_scaled(SITE_PARTICLE_DENSITY, i32::from(dr)) as u16
            } else {
                0
            };
            self.target_density = def.phases[next_phase].density_base.wrapping_add(delta);
        } else {
            self.phase = next_phase;
        }
    }
}

pub struct SetupResult {
    pub objects: Vec<M3Object>,
    pub monsters: Vec<M3Monster>,
    pub projectiles: Vec<crate::projectiles::M3Projectile>,
    pub mons_counters: HashMap<FourCC, i16>,
    pub initializers: Vec<InitializerSlot>,
    pub particle_clock: Option<ParticleClockState>,
    pub datum_ids: DatumIds,
    pub mp_state: crate::scoring::M3MultiplayerState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttachedSkmd {
    pub bone_slot: u16,
    pub skmd_tag: FourCC,
    pub skmd_part: u16,
}

mod datum_ids;
mod grid;
mod map_load;
mod spawning;
#[cfg(test)]
mod tests;

pub use datum_ids::DatumIds;
pub(crate) use datum_ids::{
    MAX_OBJECTS, alloc_cell_order_opt, alloc_object_slot_opt, assign_monster_identifier,
    current_max_cell_order_opt, delete_object_slot_opt, effective_attack_projectile_opt,
    flush_impassable_updates, mark_cells_for_scenery, reassign_monster_identifier,
    set_object_identifier_opt,
};
pub use grid::{CellObjectIter, ObjectCellGrid};
pub use map_load::set_up_map;
pub(crate) use spawning::{
    MonsterSpawnState, SceneryPlacement, build_initial_attached_skmds, draw_skelmodel_instance,
    skmd_scaled_bounds, spawn_monster_by_marker_id, spawn_monster_by_marker_id_with_inits,
    spawn_monster_from_marker, spawn_scenery_object,
};
