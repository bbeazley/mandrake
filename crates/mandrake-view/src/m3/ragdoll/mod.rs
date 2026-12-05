mod corpse_grid;
mod instance;
mod math;
#[cfg(test)]
mod p17_tests;
mod props;
mod rig;
mod solver;

pub use corpse_grid::{Aabb2d, CorpseSphere, SleepingCorpseGrid};
use instance::BodyContact;
pub use instance::RagdollInstance;
use math::*;
use props::*;
pub use props::{
    ActiveRagdollItem, DetachedProp, blend_bones_zup_into, bone_yup_to_zup, bone_zup_to_yup,
    build_ragdoll_bone_remap, ragdoll_visual_hash, ragdoll_visual_unit_f32, remap_bones_zup_into,
    step_active_ragdolls_fixed,
};
pub use rig::{
    AttachmentDef, BoneRole, JointDef, JointKind, RagdollRig, RigidBodyDef, RigidChildDef,
};

use std::collections::HashMap;

use mandrake_common::FourCC;
use mandrake_tag::m3::{SkmdBone, SkmdPart};

use super::math::{
    MAT4_IDENTITY, Mat4Cols, mat4_from_unit_quat_translation, mat4_mul, quat_normalize, quat_slerp,
    vec3_dot, vec3_lerp, vec3_normalize,
};
use super::skinning::PreparedSkmdPart;

pub const RAGDOLL_FIXED_DT: f32 = 1.0 / 60.0;
pub const RAGDOLL_MAX_FRAME_DT: f32 = 0.05;
pub const REANIMATION_BLEND_DURATION: f32 = 0.30;

const SUBSTEPS: usize = 8;
const PROP_SUBSTEPS: usize = 4;
const QUAT_IDENTITY: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
const MAX_BODY_SPEED: f32 = 40.0;
const MAX_BODY_OMEGA: f32 = 25.0;
const MAX_IMPACT_SPEED: f32 = 256.0;
const IMPACT_SPEED_TO_WORLD: f32 = 10.5 / MAX_IMPACT_SPEED;
const MAX_CORE_SPHERES: usize = 8;
const DEFAULT_GRID_CELL_SIZE: f32 = 2.0;
const JOINT_LINEAR_DAMPING: f32 = 4.5;
const CONTACT_SPIN_DAMPING: f32 = 4.0;
const CONTACT_ROLL_FRICTION: f32 = 0.6;
pub const DETACHED_PROP_FRICTION: f32 = 0.65;
pub const DETACHED_PROP_RESTITUTION: f32 = 0.30;
pub const WATER_SPLASH_MIN_SPEED: f32 = 0.75;
const RAGDOLL_SPLASH_COOLDOWN: f32 = 0.15;
const MAX_PROP_ANG_SPEED: f32 = 24.0;
const PROP_SLEEP_ANG_SPEED: f32 = 0.35;

pub type CorpseId = u64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterEntryEvent {
    pub pos_world: [f32; 3],
    pub downward_speed: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerrainSample {
    pub ground_y: f32,
    pub ground_normal: [f32; 3],
    pub water_y: Option<f32>,
}

pub trait RagdollTerrainQuery {
    fn sample(&self, x: f32, z: f32) -> TerrainSample;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RagdollConfig {
    pub gravity: f32,
    pub air_drag: f32,
    pub angular_air_drag: f32,
    pub water_buoyancy: f32,
    pub water_drag: f32,
    pub active_blend_duration: f32,
    pub active_blend_stiffness: f32,
    pub tether_free_radius: f32,
    pub tether_max_radius: f32,
    pub tether_compliance: f32,
    pub corpse_friction: f32,
    pub corpse_restitution: f32,
    pub terrain_friction: f32,
    pub terrain_restitution: f32,
    pub restitution_velocity_threshold: f32,
    pub sleep_speed_threshold: f32,
    pub sleep_ang_speed_threshold: f32,
    pub sleep_quiet_duration: f32,
    pub sleep_hard_cap: f32,
    pub pelvis_separation_compliance: f32,
    pub max_pile_height_factor: f32,
}

impl Default for RagdollConfig {
    fn default() -> Self {
        Self {
            gravity: 12.0,
            air_drag: 0.4,
            angular_air_drag: 0.9,
            water_buoyancy: 7.5,
            water_drag: 5.0,
            active_blend_duration: 0.18,
            active_blend_stiffness: 75.0,
            tether_free_radius: 1.5,
            tether_max_radius: 2.2,
            tether_compliance: 5e-4,
            corpse_friction: 0.95,
            corpse_restitution: 0.0,
            terrain_friction: 0.85,
            terrain_restitution: 0.10,
            restitution_velocity_threshold: 0.35,
            sleep_speed_threshold: 0.06,
            sleep_ang_speed_threshold: 0.30,
            sleep_quiet_duration: 0.45,
            sleep_hard_cap: 4.0,
            pelvis_separation_compliance: 1e-3,
            max_pile_height_factor: 2.5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeathImpulseParams {
    pub unit_pos_world: [f32; 3],
    pub unit_facing_dir_world: [f32; 3],
    pub impact_origin_world: Option<[f32; 3]>,
    pub impact_speed: f32,
    pub from_behind: bool,
    pub is_explode: bool,
    pub object_index: u32,
    pub death_tick: u32,
}
