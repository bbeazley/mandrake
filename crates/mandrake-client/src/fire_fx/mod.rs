mod blasts;
mod classify;
mod collect;
mod embers;

#[cfg(test)]
mod tests;

use crate::lighting::projectiles::{DEFAULT_PROJECTILE_LIGHTING_CONFIG, ProjectileLightingConfig};
use std::sync::Arc;

#[cfg(test)]
pub(crate) use blasts::BLAST_AMBIENT_ATTACK_SECONDS;
pub(crate) use blasts::{
    AmbientPulse, blast_ambient_envelope, collect_blast_lights, combine_ambient_pulses,
};
pub(crate) use classify::{
    FireKind, FireLightEnvironment, add3, classify_drawn_object_with_config,
    classify_local_surface, classify_scenery, dot3, flicker_factor, hash_f32, len3, lerp_f32,
    lerp3, lightning_glow_flag, normalize3, scale3, smoothstep_f32, sub3,
};
#[cfg(test)]
pub(crate) use classify::{baked_map_darkness, classify_drawn_object, is_fiery_explosion};
#[cfg(test)]
pub(crate) use collect::collect_fire_effects;
pub(crate) use collect::{
    FireFrameEffects, collect_fire_effects_into, deduplicate_legacy_scene_lights,
};

use blasts::{ExplosionKey, TrackedBlast};
use embers::ActiveEmber;

const DEFAULT_RNG_STATE: u64 = 0x9E37_79B9_7F4A_7C15;

#[derive(Clone, Debug)]
pub(crate) struct FireFxState {
    blasts: Vec<TrackedBlast>,
    seen_blasts: Vec<(ExplosionKey, u32)>,
    seen_lightning_impacts: Vec<(i16, i16, u32)>,
    embers: Vec<ActiveEmber>,
    next_blast_id: u64,
    #[cfg(test)]
    next_ember_id: u64,
    rng_state: u64,
    last_tick: u32,
    last_time_seconds: Option<f32>,
    last_sim_tick_f: Option<f32>,
    ground_spawn_accum: f32,
    torch_spawn_accum: f32,
    lightning_spawn_accum: f32,
    proj_trail_spawn_accum: f32,
    torch_rr: usize,
    projectile_lighting: Arc<ProjectileLightingConfig>,
    scratch: collect::FireFxScratch,
}

impl Default for FireFxState {
    fn default() -> Self {
        Self {
            blasts: Vec::new(),
            seen_blasts: Vec::new(),
            seen_lightning_impacts: Vec::new(),
            embers: Vec::new(),
            next_blast_id: 1,
            #[cfg(test)]
            next_ember_id: 1,
            rng_state: DEFAULT_RNG_STATE,
            last_tick: 0,
            last_time_seconds: None,
            last_sim_tick_f: None,
            ground_spawn_accum: 0.0,
            torch_spawn_accum: 0.0,
            lightning_spawn_accum: 0.0,
            proj_trail_spawn_accum: 0.0,
            torch_rr: 0,
            projectile_lighting: Arc::clone(&DEFAULT_PROJECTILE_LIGHTING_CONFIG),
            scratch: collect::FireFxScratch::default(),
        }
    }
}

impl FireFxState {
    #[cfg(test)]
    pub(super) fn alloc_ember_id(&mut self) -> u64 {
        let id = self.next_ember_id;
        self.next_ember_id = self.next_ember_id.wrapping_add(1);
        id
    }

    pub(crate) fn set_projectile_lighting(&mut self, config: Arc<ProjectileLightingConfig>) {
        self.projectile_lighting = config;
    }

    pub(crate) fn projectile_lighting(&self) -> &Arc<ProjectileLightingConfig> {
        &self.projectile_lighting
    }

    pub(crate) fn projectile_lighting_mut(&mut self) -> &mut Arc<ProjectileLightingConfig> {
        &mut self.projectile_lighting
    }

    pub(crate) fn reset_for_rewind(&mut self) {
        self.clear_all();
    }

    pub(super) fn clear_all(&mut self) {
        self.blasts.clear();
        self.seen_blasts.clear();
        self.seen_lightning_impacts.clear();
        self.embers.clear();
        self.last_time_seconds = None;
        self.last_sim_tick_f = None;
        self.ground_spawn_accum = 0.0;
        self.torch_spawn_accum = 0.0;
        self.lightning_spawn_accum = 0.0;
        self.proj_trail_spawn_accum = 0.0;
    }

    pub(super) fn reset_if_rewound(&mut self, current_tick: u32) {
        if current_tick < self.last_tick {
            self.clear_all();
        }
        self.last_tick = current_tick;
    }
}
