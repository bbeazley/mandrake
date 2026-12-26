use crate::lighting::projectiles::{
    BlastLightResolution, DEFAULT_BLAST_AMBIENT_COLOR, DEFAULT_BLAST_AMBIENT_LIFETIME,
    DEFAULT_BLAST_COLOR, DEFAULT_SHOCKWAVE_STRENGTH, ResolvedBlastLight, SparkStyle,
};
use mandrake_common::FourCC;
use mandrake_render::PointLight;
use mandrake_sim::{CombatEvent, Simulation};
use mandrake_tag::projectile::{DAMAGE_FLAG_AREA, DAMAGE_FLAG_DELAYED_EXPLOSION};
use mandrake_tag::tfl::Game;
use mandrake_view::model_surfaces::WorldFrame;

use super::FireFxState;
use super::classify::{
    FireLightEnvironment, flicker_factor, is_fiery_explosion, lerp_f32, smoothstep_f32,
    spatial_hash,
};
use super::embers::{ARCANE_MOTE_LIFETIME_MAX, BLAST_MAX_LIFETIME, ELECTRIC_SPARK_LIFETIME_MAX};

const BLAST_LIGHT_LIFETIME: f32 = 0.58;
pub(crate) const BLAST_AMBIENT_ATTACK_SECONDS: f32 = 0.12;
pub(super) const SHOCKWAVE_LIFETIME: f32 = 0.44;
const SEEN_BLAST_RETENTION_TICKS: u32 = 180;
const SEEN_LIGHTNING_RETENTION_TICKS: u32 = 90;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExplosionKey {
    Record {
        created: u32,
        slot: i16,
        point: [i32; 3],
    },
    Detonation {
        tick: u32,
        projectile_id: u32,
    },
}

#[derive(Clone, Copy, Debug)]
struct BlastParams {
    color: [f32; 3],
    radius_override: Option<f32>,
    intensity_override: Option<f32>,
    lifetime: f32,
    spark_style: SparkStyle,
    shockwave: bool,
    shockwave_radius: Option<f32>,
    shockwave_strength: f32,
    ambient_darkness: f32,
    ambient_color: [f32; 3],
    ambient_lifetime: f32,
}

#[derive(Clone, Debug)]
pub(super) struct TrackedBlast {
    pub(super) id: u64,
    pub(super) pos: [f32; 3],
    pub(super) birth_tick: f32,
    pub(super) radius_cells: f32,
    pub(super) color: [f32; 3],
    pub(super) radius_override: Option<f32>,
    pub(super) intensity_override: Option<f32>,
    pub(super) lifetime: f32,
    pub(super) spark_style: SparkStyle,
    pub(super) shockwave: bool,
    pub(super) shockwave_radius: Option<f32>,
    pub(super) shockwave_strength: f32,
    pub(super) ambient_darkness: f32,
    pub(super) ambient_color: [f32; 3],
    pub(super) ambient_lifetime: f32,
    pub(super) sparks_spawned: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AmbientPulse {
    pub(crate) darkness: f32,
    pub(crate) color: [f32; 3],
}

pub(crate) fn blast_ambient_envelope(age_seconds: f32, lifetime_seconds: f32) -> f32 {
    if !age_seconds.is_finite()
        || !lifetime_seconds.is_finite()
        || age_seconds <= 0.0
        || lifetime_seconds <= 0.0
        || age_seconds >= lifetime_seconds
    {
        return 0.0;
    }
    let attack_end = BLAST_AMBIENT_ATTACK_SECONDS.min(lifetime_seconds * 0.35);
    if age_seconds < attack_end {
        smoothstep_f32(0.0, attack_end, age_seconds)
    } else {
        let decay_t = ((age_seconds - attack_end) / (lifetime_seconds - attack_end).max(1.0e-4))
            .clamp(0.0, 1.0);
        1.0 - smoothstep_f32(0.0, 1.0, decay_t)
    }
}

pub(crate) fn combine_ambient_pulses(
    pulses: impl IntoIterator<Item = (f32, [f32; 3])>,
) -> Option<AmbientPulse> {
    let mut max_darkness = 0.0f32;
    let mut color_sum = [0.0f32; 3];
    let mut weight_sum = 0.0f32;
    for (darkness, color) in pulses {
        if !darkness.is_finite() || darkness <= 0.0 {
            continue;
        }
        let d = darkness.clamp(0.0, 1.0);
        if d > max_darkness {
            max_darkness = d;
        }
        let w = d * d;
        color_sum[0] += color[0] * w;
        color_sum[1] += color[1] * w;
        color_sum[2] += color[2] * w;
        weight_sum += w;
    }
    if max_darkness <= 1.0e-4 || weight_sum <= 0.0 {
        return None;
    }
    Some(AmbientPulse {
        darkness: max_darkness,
        color: [
            (color_sum[0] / weight_sum).clamp(0.0, 1.0),
            (color_sum[1] / weight_sum).clamp(0.0, 1.0),
            (color_sum[2] / weight_sum).clamp(0.0, 1.0),
        ],
    })
}

fn blast_params_from_spec(
    definition: FourCC,
    damage_type: i16,
    spec: ResolvedBlastLight,
) -> BlastParams {
    let spark_style = spec.spark_style.unwrap_or_else(|| {
        if is_fiery_explosion(definition, damage_type) {
            SparkStyle::Fire
        } else {
            SparkStyle::None
        }
    });
    BlastParams {
        color: spec.color,
        radius_override: spec.radius,
        intensity_override: spec.intensity,
        lifetime: spec.lifetime,
        spark_style,
        shockwave: spec.shockwave,
        shockwave_radius: spec.shockwave_radius,
        shockwave_strength: spec.shockwave_strength,
        ambient_darkness: spec.ambient_darkness,
        ambient_color: spec.ambient_color,
        ambient_lifetime: spec.ambient_lifetime,
    }
}

impl FireFxState {
    pub(super) fn prune(&mut self, sim_tick_f: f32, current_tick: u32) {
        self.blasts.retain(|b| {
            let age = (sim_tick_f - b.birth_tick) / 30.0;
            let mut max_life = b.lifetime;
            match b.spark_style {
                SparkStyle::None => {}
                SparkStyle::Fire => max_life = max_life.max(BLAST_MAX_LIFETIME),
                SparkStyle::Electric => max_life = max_life.max(ELECTRIC_SPARK_LIFETIME_MAX),
                SparkStyle::Arcane => max_life = max_life.max(ARCANE_MOTE_LIFETIME_MAX),
            }
            if b.shockwave {
                max_life = max_life.max(SHOCKWAVE_LIFETIME);
            }
            if b.ambient_darkness > 0.0 {
                max_life = max_life.max(b.ambient_lifetime);
            }
            (-0.04..max_life).contains(&age)
        });
        self.seen_blasts
            .retain(|&(_, tick)| current_tick.saturating_sub(tick) <= SEEN_BLAST_RETENTION_TICKS);
        self.seen_lightning_impacts.retain(|&(_, _, tick)| {
            current_tick.saturating_sub(tick) <= SEEN_LIGHTNING_RETENTION_TICKS
        });
    }

    fn classify_blast(&self, definition: FourCC, damage_type: i16) -> Option<BlastParams> {
        match self
            .projectile_lighting
            .resolve_blast(Game::Myth2, definition)
        {
            BlastLightResolution::Disabled => None,
            BlastLightResolution::Configured(spec) => {
                Some(blast_params_from_spec(definition, damage_type, spec))
            }
            BlastLightResolution::Heuristic => is_fiery_explosion(definition, damage_type)
                .then_some(BlastParams {
                    color: DEFAULT_BLAST_COLOR,
                    radius_override: None,
                    intensity_override: None,
                    lifetime: BLAST_LIGHT_LIFETIME,
                    spark_style: SparkStyle::Fire,
                    shockwave: false,
                    shockwave_radius: None,
                    shockwave_strength: DEFAULT_SHOCKWAVE_STRENGTH,
                    ambient_darkness: 0.0,
                    ambient_color: DEFAULT_BLAST_AMBIENT_COLOR,
                    ambient_lifetime: DEFAULT_BLAST_AMBIENT_LIFETIME,
                }),
        }
    }

    fn record_blast(
        &mut self,
        key: ExplosionKey,
        pos: [f32; 3],
        birth_tick: u32,
        radius_world: i16,
        params: BlastParams,
    ) {
        if self.seen_blasts.iter().any(|(k, _)| *k == key) {
            return;
        }
        let radius_cells = (f32::from(radius_world.max(256)) / 512.0).clamp(1.2, 6.0);
        let id = self.next_blast_id;
        self.next_blast_id = self.next_blast_id.wrapping_add(1);
        self.seen_blasts.push((key, birth_tick));
        self.blasts.push(TrackedBlast {
            id,
            pos,
            birth_tick: birth_tick as f32,
            radius_cells,
            color: params.color,
            radius_override: params.radius_override,
            intensity_override: params.intensity_override,
            lifetime: params.lifetime,
            spark_style: params.spark_style,
            shockwave: params.shockwave,
            shockwave_radius: params.shockwave_radius,
            shockwave_strength: params.shockwave_strength,
            ambient_darkness: params.ambient_darkness,
            ambient_color: params.ambient_color,
            ambient_lifetime: params.ambient_lifetime,
            sparks_spawned: false,
        });
    }

    pub(crate) fn sync_active_explosions(&mut self, sim: &Simulation, mesh_cells: (u16, u16)) {
        self.reset_if_rewound(sim.current_tick);
        let frame = WorldFrame::new(mesh_cells.0, mesh_cells.1);
        for e in &sim.combat.explosions {
            let Some(params) = self.classify_blast(e.definition, e.damage.damage_type) else {
                continue;
            };
            let key = ExplosionKey::Record {
                created: e.created,
                slot: e.slot,
                point: e.point,
            };
            let pos = frame.from_engine(e.point.map(|c| c as f32));
            self.record_blast(key, pos, e.created, e.radius, params);
        }
    }

    pub(crate) fn observe_tick(
        &mut self,
        sim: &Simulation,
        events: &[CombatEvent],
        mesh_cells: (u16, u16),
    ) {
        self.sync_active_explosions(sim, mesh_cells);
        for event in events {
            let CombatEvent::ProjectileDetonated {
                tick,
                projectile_id,
                definition,
                position,
                ..
            } = event
            else {
                continue;
            };
            let proj = sim
                .combat
                .definitions
                .projectiles
                .get(definition)
                .or_else(|| sim.engine.catalog.projectiles.get(definition));
            let resolved = self
                .projectile_lighting
                .resolve_blast(Game::Myth2, *definition);
            let (params, radius_world) = match resolved {
                BlastLightResolution::Disabled => continue,
                BlastLightResolution::Configured(spec) => {
                    let dmg_type = proj.map_or(-1, |p| p.damage.damage_type);
                    let radius = proj.map_or(1024, |p| p.damage.radius_lower_bound);
                    (blast_params_from_spec(*definition, dmg_type, spec), radius)
                }
                BlastLightResolution::Heuristic => {
                    let Some(proj) = proj else {
                        continue;
                    };
                    let is_area =
                        proj.damage.flags & (DAMAGE_FLAG_AREA | DAMAGE_FLAG_DELAYED_EXPLOSION) != 0;
                    if !is_area || !is_fiery_explosion(*definition, proj.damage.damage_type) {
                        continue;
                    }
                    (
                        BlastParams {
                            color: DEFAULT_BLAST_COLOR,
                            radius_override: None,
                            intensity_override: None,
                            lifetime: BLAST_LIGHT_LIFETIME,
                            spark_style: SparkStyle::Fire,
                            shockwave: false,
                            shockwave_radius: None,
                            shockwave_strength: DEFAULT_SHOCKWAVE_STRENGTH,
                            ambient_darkness: 0.0,
                            ambient_color: DEFAULT_BLAST_AMBIENT_COLOR,
                            ambient_lifetime: DEFAULT_BLAST_AMBIENT_LIFETIME,
                        },
                        proj.damage.radius_lower_bound,
                    )
                }
            };
            let pos = [
                position.x.to_f32(),
                position.y.to_f32(),
                position.z.to_f32(),
            ];
            let covered_by_record = self.blasts.iter().any(|b| {
                let dt = (b.birth_tick - *tick as f32).abs();
                let dx = b.pos[0] - pos[0];
                let dz = b.pos[2] - pos[2];
                dt <= 1.5 && dx * dx + dz * dz <= 1.5 * 1.5
            });
            if covered_by_record {
                continue;
            }
            let key = ExplosionKey::Detonation {
                tick: *tick,
                projectile_id: *projectile_id,
            };
            self.record_blast(key, pos, *tick, radius_world, params);
        }
        self.prune(sim.current_tick as f32, sim.current_tick);
    }

    pub(crate) fn sync_and_sample_ambient_pulse(
        &mut self,
        sim: &Simulation,
        mesh_cells: (u16, u16),
        tick_fraction: i32,
    ) -> Option<AmbientPulse> {
        let frac = (tick_fraction as f32 / 65536.0).clamp(0.0, 1.0);
        let sim_tick_f = if sim.current_tick == 0 {
            0.0
        } else {
            (sim.current_tick - 1) as f32 + frac
        };
        if self
            .last_sim_tick_f
            .is_some_and(|prev_tick| sim_tick_f + 1.0 < prev_tick)
        {
            self.clear_all();
        }
        self.sync_active_explosions(sim, mesh_cells);
        self.prune(sim_tick_f, sim.current_tick);
        self.last_sim_tick_f = Some(sim_tick_f);
        self.sample_ambient_pulse_at(sim_tick_f)
    }

    pub(crate) fn sample_ambient_pulse_at(&self, sim_tick_f: f32) -> Option<AmbientPulse> {
        combine_ambient_pulses(self.blasts.iter().filter_map(|b| {
            if b.ambient_darkness <= 0.0 {
                return None;
            }
            let age = (sim_tick_f - b.birth_tick) / 30.0;
            let env = blast_ambient_envelope(age, b.ambient_lifetime);
            (env > 0.0).then_some((b.ambient_darkness * env, b.ambient_color))
        }))
    }
}

pub(super) fn append_blast_lights(
    blasts: &[TrackedBlast],
    sim_tick_f: f32,
    camera_focus: [f32; 3],
    time_seconds: f32,
    darkness: f32,
    intensity_scale: f32,
    scored_lights: &mut Vec<(f32, PointLight)>,
) {
    for blast in blasts {
        if blast.radius_override == Some(0.0) || blast.intensity_override == Some(0.0) {
            continue;
        }
        let age = (sim_tick_f - blast.birth_tick) / 30.0;
        if !(0.0..blast.lifetime).contains(&age) {
            continue;
        }
        let t = age / blast.lifetime;
        let flash_decay = (1.0 - t).powf(1.20);
        let radius = match blast.radius_override {
            Some(r) => lerp_f32((r * 0.55).clamp(4.0, r), r, darkness),
            None => {
                let day_radius = (blast.radius_cells * 2.2).clamp(5.0, 7.5);
                let night_radius = (blast.radius_cells * 3.8).clamp(8.5, 14.5);
                lerp_f32(day_radius, night_radius, darkness)
            }
        };
        let base_intensity = match blast.intensity_override {
            Some(i) => lerp_f32(i * 0.22, i, darkness) * intensity_scale * flash_decay,
            None => {
                let day_intensity =
                    (0.65 + (blast.radius_cells - 2.0).max(0.0) * 0.14).clamp(0.65, 1.05);
                let night_intensity =
                    (4.50 + (blast.radius_cells - 2.0).max(0.0) * 0.80).clamp(4.50, 6.80);
                lerp_f32(day_intensity, night_intensity, darkness) * intensity_scale * flash_decay
            }
        };
        let phase =
            spatial_hash(blast.pos[0], blast.pos[2], blast.birth_tick) * core::f32::consts::TAU;
        let flick = flicker_factor(time_seconds, phase, 0.10);
        let light = PointLight {
            pos: [blast.pos[0], blast.pos[1] + 0.95, blast.pos[2], radius],
            color: [
                blast.color[0],
                blast.color[1],
                blast.color[2],
                base_intensity * flick,
            ],
        };
        let dx = light.pos[0] - camera_focus[0];
        let dz = light.pos[2] - camera_focus[2];
        let dist = (dx * dx + dz * dz).sqrt();
        let score = (2.8 * light.color[3].abs() * radius) / (1.0 + dist * 0.07);
        scored_lights.push((score, light));
    }
}

pub(crate) fn collect_blast_lights(
    state: &mut FireFxState,
    sim: &Simulation,
    mesh_cells: (u16, u16),
    camera_focus: [f32; 3],
    time_seconds: f32,
    tick_fraction: i32,
    light_env: FireLightEnvironment,
) -> Vec<PointLight> {
    let frac = (tick_fraction as f32 / 65536.0).clamp(0.0, 1.0);
    let sim_tick_f = if sim.current_tick == 0 {
        0.0
    } else {
        (sim.current_tick - 1) as f32 + frac
    };
    if state
        .last_sim_tick_f
        .is_some_and(|prev_tick| sim_tick_f + 1.0 < prev_tick)
    {
        state.clear_all();
    }
    state.sync_active_explosions(sim, mesh_cells);
    state.prune(sim_tick_f, sim.current_tick);
    state.last_sim_tick_f = Some(sim_tick_f);

    let darkness = light_env.darkness.clamp(0.0, 1.0);
    let intensity_scale = light_env.intensity_scale.max(0.0);
    let mut scored_lights = Vec::with_capacity(state.blasts.len());
    append_blast_lights(
        &state.blasts,
        sim_tick_f,
        camera_focus,
        time_seconds,
        darkness,
        intensity_scale,
        &mut scored_lights,
    );
    scored_lights.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    scored_lights.into_iter().map(|(_, l)| l).collect()
}
