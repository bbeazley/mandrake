use crate::lighting::projectiles::{
    DEFAULT_BLAST_COLOR, DEFAULT_SHOCKWAVE_RADIUS_SCALE, SparkStyle,
};
use crate::object_sprites::DrawnObject;
use crate::projectile_local::LocalSurface;
use mandrake_render::PointLight;
use mandrake_render::fire::{FireDistortion, FireEmber, MAX_FIRE_DISTORTIONS, MAX_FIRE_EMBERS};
use mandrake_sim::Simulation;
use mandrake_tag::tfl::Game;
use mandrake_view::model_surfaces::WorldFrame;

use super::blasts::{SHOCKWAVE_LIFETIME, append_blast_lights};
use super::classify::{
    FireLightEnvironment, dot3, ember_hdr_color, flicker_factor, is_continuous_fire_source,
    lerp_f32, rand_unit, spatial_hash, sub3,
};
use super::embers::{
    ARCANE_MOTE_LIFETIME_MAX, ActiveLightningSource, ActiveProjectileTrailSource,
    ELECTRIC_SPARK_LIFETIME_MAX, EmberKind, MAX_ELECTRIC_SPARKS,
};
use super::{DEFAULT_RNG_STATE, FireFxState};

pub(super) const MAX_FIRE_LIGHTS: usize = mandrake_render::MAX_LIGHTS;
const LEGACY_LIGHT_DEDUP_RADIUS_SQ: f32 = 3.5 * 3.5;
const DEFAULT_FIRE_EMBER_COLOR: [f32; 3] = [1.0, 0.52, 0.14];
const MAX_STEP_DT: f32 = 0.05;
const MAX_SUBSTEP_SPAN: f32 = 1.0;

#[derive(Default)]
pub(crate) struct FireFrameEffects {
    #[cfg(test)]
    pub(crate) lights: Vec<PointLight>,
    pub(crate) blast_lights: Vec<PointLight>,
    pub(crate) ambient_lights: Vec<PointLight>,
    pub(crate) embers: Vec<FireEmber>,
    pub(crate) distortions: Vec<FireDistortion>,
}

impl FireFrameEffects {
    pub(crate) fn clear(&mut self) {
        #[cfg(test)]
        self.lights.clear();
        self.blast_lights.clear();
        self.ambient_lights.clear();
        self.embers.clear();
        self.distortions.clear();
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct FireFxScratch {
    flame_clusters: Vec<FlameCluster>,
    blast_scored: Vec<(f32, PointLight)>,
    ambient_scored: Vec<(f32, PointLight)>,
    lightning_sources: Vec<ActiveLightningSource>,
    proj_trail_sources: Vec<ActiveProjectileTrailSource>,
    proj_object_positions: crate::fast_hash::FxHashMap<i32, (bool, [f32; 3])>,
    active_clusters: Vec<(usize, f32, f32)>,
    nearby_torches_scored: Vec<(f32, [f32; 3])>,
    nearby_torches: Vec<[f32; 3]>,
}

impl FireFxScratch {
    fn clear(&mut self) {
        self.flame_clusters.clear();
        self.blast_scored.clear();
        self.ambient_scored.clear();
        self.lightning_sources.clear();
        self.proj_trail_sources.clear();
        self.proj_object_positions.clear();
        self.active_clusters.clear();
        self.nearby_torches_scored.clear();
        self.nearby_torches.clear();
    }
}

#[derive(Clone, Debug)]
pub(super) struct FlameCluster {
    pub(super) pos: [f32; 3],
    pub(super) weight: f32,
    pub(super) opacity_sum: f32,
}

impl FlameCluster {
    pub(super) fn add_or_push(
        clusters: &mut Vec<Self>,
        pos: [f32; 3],
        opacity: f32,
        merge_radius: f32,
    ) {
        let r2 = merge_radius * merge_radius;
        for c in clusters.iter_mut() {
            let d = sub3(c.pos, pos);
            if dot3(d, d) <= r2 {
                let new_w = c.weight + 1.0;
                c.pos[0] = (c.pos[0] * c.weight + pos[0]) / new_w;
                c.pos[1] = (c.pos[1] * c.weight + pos[1]) / new_w;
                c.pos[2] = (c.pos[2] * c.weight + pos[2]) / new_w;
                c.weight = new_w;
                c.opacity_sum += opacity;
                return;
            }
        }
        clusters.push(Self {
            pos,
            weight: 1.0,
            opacity_sum: opacity,
        });
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_fire_effects(
    state: &mut FireFxState,
    local_sprites: &[LocalSurface],
    objects: &[DrawnObject],
    sim: &Simulation,
    mesh_cells: (u16, u16),
    static_lights: &[PointLight],
    camera_focus: [f32; 3],
    time_seconds: f32,
    tick_fraction: i32,
    paused: bool,
    light_env: FireLightEnvironment,
) -> FireFrameEffects {
    let in_flight = if sim.combat.flight.flights.is_empty() {
        Vec::new()
    } else {
        sim.projectiles_in_flight()
    };
    let mut out = FireFrameEffects::default();
    collect_fire_effects_into(
        state,
        local_sprites,
        objects,
        sim,
        &in_flight,
        mesh_cells,
        static_lights,
        camera_focus,
        time_seconds,
        tick_fraction,
        paused,
        light_env,
        &mut out,
    );
    out
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_fire_effects_into(
    state: &mut FireFxState,
    local_sprites: &[LocalSurface],
    objects: &[DrawnObject],
    sim: &Simulation,
    in_flight_projectiles: &[mandrake_sim::ProjectileView],
    mesh_cells: (u16, u16),
    static_lights: &[PointLight],
    camera_focus: [f32; 3],
    time_seconds: f32,
    tick_fraction: i32,
    paused: bool,
    light_env: FireLightEnvironment,
    out: &mut FireFrameEffects,
) {
    out.clear();
    let frame = WorldFrame::new(mesh_cells.0, mesh_cells.1);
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

    let mut scratch = std::mem::take(&mut state.scratch);
    scratch.clear();

    for cell in sim.engine.fire.cells.iter().flatten() {
        let wx = i32::from(cell.x) * 512 + 256;
        let wy = i32::from(cell.y) * 512 + 256;
        let wz = sim.mesh_height_at(wx, wy);
        let pos = frame.from_engine([wx as f32, wy as f32, wz as f32]);
        FlameCluster::add_or_push(&mut scratch.flame_clusters, pos, 1.0, 2.5);
    }

    for s in local_sprites {
        if s.reflection.is_some() || s.media_surface {
            continue;
        }
        if !is_continuous_fire_source(s.collection_reference, s.sequence) {
            continue;
        }
        let pos = frame.from_engine(s.world.map(|c| c as f32));
        let opacity = if s.transparency == 0 {
            1.0
        } else {
            mandrake_view::media::surface_opacity(s.transparency)
        };
        FlameCluster::add_or_push(&mut scratch.flame_clusters, pos, opacity, 2.5);
    }

    for o in objects {
        if o.hidden || o.monster.is_some() {
            continue;
        }
        if is_continuous_fire_source(o.collection, o.sequence) {
            FlameCluster::add_or_push(&mut scratch.flame_clusters, o.position, 1.0, 2.4);
        }
    }

    let darkness = light_env.darkness.clamp(0.0, 1.0);
    let intensity_scale = light_env.intensity_scale.max(0.0);
    let flame_int_scale = lerp_f32(0.27, 1.75, darkness) * intensity_scale;
    let torch_radius = lerp_f32(3.2, 10.5, darkness);
    let torch_intensity = lerp_f32(0.34, 2.20, darkness) * intensity_scale;

    append_blast_lights(
        &state.blasts,
        sim_tick_f,
        camera_focus,
        time_seconds,
        darkness,
        intensity_scale,
        &mut scratch.blast_scored,
    );

    for c in &scratch.flame_clusters {
        let qx = c.pos[0].floor();
        let qz = c.pos[2].floor();
        let phase = spatial_hash(qx, qz, 1.0) * core::f32::consts::TAU;
        let mean_opacity = (c.opacity_sum / c.weight.max(1.0)).clamp(0.20, 1.0);
        let weight_excess = (c.weight.sqrt() - 1.0).max(0.0);
        let day_radius = (2.8 + weight_excess * 0.65).min(4.4);
        let night_radius = (5.2 + weight_excess * 1.40).min(8.5);
        let radius = lerp_f32(day_radius, night_radius, darkness);
        let base_intensity =
            (1.18 + weight_excess * 0.36).min(2.25) * mean_opacity * flame_int_scale;
        let flick = flicker_factor(time_seconds, phase, 0.20);
        let jitter_x = (time_seconds * 6.1 + phase).sin() * 0.11;
        let jitter_z = (time_seconds * 6.9 + phase * 1.7).cos() * 0.11;
        let light = PointLight {
            pos: [
                c.pos[0] + jitter_x,
                c.pos[1] + 0.70,
                c.pos[2] + jitter_z,
                radius,
            ],
            color: [1.0, 0.48, 0.10, base_intensity * flick],
        };
        let dx = light.pos[0] - camera_focus[0];
        let dz = light.pos[2] - camera_focus[2];
        let dist = (dx * dx + dz * dz).sqrt();
        let score = (light.color[3].abs() * radius) / (1.0 + dist * 0.07);
        scratch.ambient_scored.push((score, light));
    }

    for &tl in static_lights {
        let phase = spatial_hash(tl.pos[0], tl.pos[2], 3.0) * core::f32::consts::TAU;
        let flick = flicker_factor(time_seconds, phase, 0.16);
        let light = PointLight {
            pos: [tl.pos[0], tl.pos[1], tl.pos[2], torch_radius],
            color: [1.0, 0.54, 0.14, torch_intensity * flick],
        };
        let dx = light.pos[0] - camera_focus[0];
        let dz = light.pos[2] - camera_focus[2];
        let dist = (dx * dx + dz * dz).sqrt();
        let score = (0.95 * light.color[3].abs() * torch_radius) / (1.0 + dist * 0.07);
        scratch.ambient_scored.push((score, light));
    }

    #[cfg(test)]
    {
        let mut scored_lights: Vec<(f32, PointLight)> =
            Vec::with_capacity(scratch.blast_scored.len() + scratch.ambient_scored.len());
        scored_lights.extend_from_slice(&scratch.blast_scored);
        scored_lights.extend_from_slice(&scratch.ambient_scored);
        scored_lights.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        out.lights.extend(
            scored_lights
                .into_iter()
                .take(MAX_FIRE_LIGHTS)
                .map(|(_, l)| l),
        );
    }

    scratch
        .blast_scored
        .sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    out.blast_lights
        .extend(scratch.blast_scored.iter().map(|(_, l)| *l));

    scratch
        .ambient_scored
        .sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    out.ambient_lights
        .extend(scratch.ambient_scored.iter().map(|(_, l)| *l));

    for blast in &state.blasts {
        if !blast.shockwave || blast.shockwave_strength <= 0.0 {
            continue;
        }
        if out.distortions.len() >= MAX_FIRE_DISTORTIONS {
            break;
        }
        let age = (sim_tick_f - blast.birth_tick) / 30.0;
        if !(0.0..SHOCKWAVE_LIFETIME).contains(&age) {
            continue;
        }
        let progress = (age / SHOCKWAVE_LIFETIME).clamp(0.02, 1.0);
        let default_blast_radius = (blast.radius_cells * 3.0).clamp(5.5, 13.0);
        let radius = blast.shockwave_radius.unwrap_or_else(|| {
            blast.radius_override.unwrap_or(default_blast_radius) * DEFAULT_SHOCKWAVE_RADIUS_SCALE
        });
        if radius <= 0.0 {
            continue;
        }
        let seed = spatial_hash(blast.pos[0], blast.pos[2], blast.birth_tick) * 23.0;
        out.distortions.push(FireDistortion {
            pos_radius: [blast.pos[0], blast.pos[1] + 0.45, blast.pos[2], radius],
            params: [radius, blast.shockwave_strength, seed, progress],
        });
    }

    let wind = sim.engine.wind.as_ref().map_or([0.16f32, 0.06f32], |w| {
        [
            (w.velocity[0] as f32 / 65536.0).clamp(-0.7, 0.7),
            (w.velocity[1] as f32 / 65536.0).clamp(-0.7, 0.7),
        ]
    });

    for r in &sim.engine.lightning.records {
        if r.segments <= 0 {
            continue;
        }
        if r.state == 2 && r.state_ticks > 4 {
            continue;
        }
        let Some((style, color)) = state
            .projectile_lighting
            .resolve_lightning_spark(Game::Myth2, r.system)
        else {
            continue;
        };
        let tip_engine = if r.state == 0 { r.head } else { r.end };
        let mid_engine = if r.state == 0 {
            r.last
        } else if (r.index + r.ticks as i16) & 1 == 0 {
            r.mid2
        } else {
            r.mid1
        };
        let tip = frame.from_engine(tip_engine.map(|c| c as f32));
        let mid = frame.from_engine(mid_engine.map(|c| c as f32));
        let impact_just_arrived = r.state == 1
            && !state
                .seen_lightning_impacts
                .iter()
                .any(|&(idx, id, _)| idx == r.index && id == r.identifier);
        scratch.lightning_sources.push(ActiveLightningSource {
            index: r.index,
            identifier: r.identifier,
            tip,
            mid,
            impact_just_arrived,
            style,
            color,
        });
    }

    if !in_flight_projectiles.is_empty() {
        for o in objects {
            if o.kind == crate::object_sprites::ObjectKind::Projectile {
                scratch
                    .proj_object_positions
                    .entry(o.object)
                    .or_insert((o.hidden, o.position));
            }
        }
    }
    for p in in_flight_projectiles {
        if p.hidden {
            continue;
        }
        let Some((style, color)) = state
            .projectile_lighting
            .resolve_projectile_spark(Game::Myth2, p.definition)
        else {
            continue;
        };
        let pos = match scratch.proj_object_positions.get(&p.object) {
            Some(&(true, _)) => continue,
            Some(&(false, pos)) => pos,
            None => frame.from_engine(p.world.map(|c| c as f32)),
        };
        let vel = [
            -(p.velocity[0] as f32) * (30.0 / 512.0),
            (p.velocity[2] as f32) * (30.0 / 512.0),
            (p.velocity[1] as f32) * (30.0 / 512.0),
        ];
        scratch
            .proj_trail_sources
            .push(ActiveProjectileTrailSource {
                id: p.id,
                pos,
                vel,
                style,
                color,
            });
    }

    scratch.flame_clusters.sort_by(|a, b| {
        let da = (a.pos[0] - camera_focus[0]).powi(2) + (a.pos[2] - camera_focus[2]).powi(2);
        let db = (b.pos[0] - camera_focus[0]).powi(2) + (b.pos[2] - camera_focus[2]).powi(2);
        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
    });

    for (cluster_idx, c) in scratch.flame_clusters.iter().take(36).enumerate() {
        let mean_opacity = (c.opacity_sum / c.weight.max(1.0)).clamp(0.0, 1.0);
        if mean_opacity < 0.28 {
            continue;
        }
        if out.distortions.len() < MAX_FIRE_DISTORTIONS {
            let half_w = (1.05 + c.weight.sqrt() * 0.52).min(2.8);
            let height = (2.35 + c.weight.sqrt() * 0.50).min(3.8);
            let strength_px = (4.2 + c.weight.sqrt() * 0.55).min(6.0) * mean_opacity;
            let qx = c.pos[0].floor();
            let qz = c.pos[2].floor();
            let seed = spatial_hash(qx, qz, 11.0) * 23.0;
            out.distortions.push(FireDistortion {
                pos_radius: [c.pos[0], c.pos[1] + 0.25, c.pos[2], half_w],
                params: [height, strength_px, seed, 0.0],
            });
        }
        let target_count = (10.0 + c.weight.sqrt() * 4.5).min(24.0);
        let rate = (target_count / 2.05) * mean_opacity;
        scratch
            .active_clusters
            .push((cluster_idx, mean_opacity, rate));
    }

    for tl in static_lights {
        let dx = tl.pos[0] - camera_focus[0];
        let dz = tl.pos[2] - camera_focus[2];
        let dist_sq = dx * dx + dz * dz;
        if dist_sq <= 45.0 * 45.0 {
            scratch
                .nearby_torches_scored
                .push((dist_sq, [tl.pos[0], tl.pos[1], tl.pos[2]]));
        }
    }
    scratch
        .nearby_torches_scored
        .sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    for &(_, pos) in scratch.nearby_torches_scored.iter().take(16) {
        if out.distortions.len() < MAX_FIRE_DISTORTIONS {
            let seed = spatial_hash(pos[0], pos[2], 29.0) * 19.0;
            out.distortions.push(FireDistortion {
                pos_radius: [pos[0], pos[1], pos[2], 0.85],
                params: [1.85, 3.2, seed, 0.0],
            });
        }
        scratch.nearby_torches.push(pos);
    }

    let (is_first_frame, step_dt, step_count) = match state.last_time_seconds {
        None => (true, 0.0, 0u32),
        Some(prev) => {
            if paused {
                (false, 0.0, 0)
            } else {
                let raw_dt = (time_seconds - prev).max(0.0);
                if raw_dt > MAX_SUBSTEP_SPAN {
                    state.embers.clear();
                    state.ground_spawn_accum = 0.0;
                    state.torch_spawn_accum = 0.0;
                    state.lightning_spawn_accum = 0.0;
                    state.proj_trail_spawn_accum = 0.0;
                    (true, 0.0, 0)
                } else if raw_dt <= MAX_STEP_DT {
                    (false, raw_dt, u32::from(raw_dt > 0.0))
                } else {
                    let steps = (raw_dt / MAX_STEP_DT).ceil() as u32;
                    (false, raw_dt / steps as f32, steps)
                }
            }
        }
    };
    state.last_time_seconds = Some(time_seconds);
    state.last_sim_tick_f = Some(sim_tick_f);

    for _ in 0..step_count {
        state.integrate_embers(step_dt, wind);
    }

    state.spawn_blast_sparks(sim_tick_f, wind);

    if is_first_frame {
        for &(cluster_idx, mean_opacity, _) in &scratch.active_clusters {
            let c = &scratch.flame_clusters[cluster_idx];
            let count = (10 + (c.weight.sqrt() * 4.5) as usize).min(24);
            let weight_factor = c.weight.sqrt().min(2.4) * 0.52;
            for _ in 0..count {
                if state.embers.len() >= MAX_FIRE_EMBERS {
                    break;
                }
                let r_spr = rand_unit(&mut state.rng_state);
                let r_age = rand_unit(&mut state.rng_state);
                let spread = 0.12 + (0.28 + r_spr * 0.48) * weight_factor;
                let phase = 0.08 + r_age * 0.80;
                state.spawn_rising_ember(
                    EmberKind::GroundFlame,
                    c.pos,
                    DEFAULT_FIRE_EMBER_COLOR,
                    spread,
                    wind,
                    mean_opacity,
                    1.0,
                    Some(phase),
                );
            }
        }
        for &pos in &scratch.nearby_torches {
            for _ in 0..4 {
                if state.embers.len() >= MAX_FIRE_EMBERS {
                    break;
                }
                let r_age = rand_unit(&mut state.rng_state);
                let phase = 0.08 + r_age * 0.80;
                state.spawn_rising_ember(
                    EmberKind::Torch,
                    pos,
                    DEFAULT_FIRE_EMBER_COLOR,
                    0.18,
                    wind,
                    1.0,
                    1.0,
                    Some(phase),
                );
            }
        }
        if !scratch.lightning_sources.is_empty() {
            let per_bolt = (MAX_ELECTRIC_SPARKS / scratch.lightning_sources.len()).clamp(3, 12);
            for src in &scratch.lightning_sources {
                if src.impact_just_arrived {
                    state.seen_lightning_impacts.push((
                        src.index,
                        src.identifier,
                        sim.current_tick,
                    ));
                }
                let mut rng = ((src.index as u64) << 32)
                    ^ ((src.identifier as u64) << 16)
                    ^ u64::from(sim.current_tick)
                    ^ DEFAULT_RNG_STATE;
                let tip_count = (per_bolt * 3) / 4;
                let mid_count = per_bolt.saturating_sub(tip_count);
                for _ in 0..tip_count {
                    let phase = 0.06 + rand_unit(&mut rng) * 0.72;
                    match src.style {
                        SparkStyle::Electric => state.spawn_electric_spark_with_rng(
                            &mut rng,
                            src.tip,
                            src.color,
                            src.tip[1] - 0.8,
                            (4.2, 9.2),
                            Some(phase * ELECTRIC_SPARK_LIFETIME_MAX),
                        ),
                        SparkStyle::Arcane => state.spawn_arcane_mote_with_rng(
                            &mut rng,
                            src.tip,
                            src.color,
                            wind,
                            src.tip[1] - 0.8,
                            (1.6, 3.8),
                            (0.6, 2.0),
                            Some(phase * ARCANE_MOTE_LIFETIME_MAX),
                        ),
                        SparkStyle::Fire => state.spawn_electric_spark_with_rng(
                            &mut rng,
                            src.tip,
                            src.color,
                            src.tip[1] - 0.8,
                            (3.0, 6.5),
                            Some(phase * ELECTRIC_SPARK_LIFETIME_MAX),
                        ),
                        SparkStyle::None => {}
                    }
                }
                for _ in 0..mid_count {
                    let phase = 0.08 + rand_unit(&mut rng) * 0.70;
                    if src.style == SparkStyle::Arcane {
                        state.spawn_arcane_mote_with_rng(
                            &mut rng,
                            src.mid,
                            src.color,
                            wind,
                            src.mid[1] - 0.8,
                            (1.0, 2.6),
                            (0.4, 1.4),
                            Some(phase * ARCANE_MOTE_LIFETIME_MAX),
                        );
                    } else if src.style != SparkStyle::None {
                        state.spawn_electric_spark_with_rng(
                            &mut rng,
                            src.mid,
                            src.color,
                            src.mid[1] - 0.8,
                            (3.0, 6.5),
                            Some(phase * ELECTRIC_SPARK_LIFETIME_MAX),
                        );
                    }
                }
            }
        }
        for src in scratch.proj_trail_sources.iter().take(16) {
            let mut rng =
                (u64::from(src.id) << 32) ^ u64::from(sim.current_tick) ^ 0xD1B5_4A32_D192_ED03;
            for _ in 0..6 {
                let phase = 0.05 + rand_unit(&mut rng) * 0.75;
                state.spawn_projectile_trail_ember(&mut rng, src, wind, Some(phase));
            }
        }
    } else if !paused && step_count > 0 {
        let total_dt = step_dt * step_count as f32;
        let total_ground_rate: f32 = scratch.active_clusters.iter().map(|(_, _, r)| *r).sum();
        if total_ground_rate > 0.0 {
            state.ground_spawn_accum =
                (state.ground_spawn_accum + total_ground_rate * total_dt).min(64.0);
            while state.ground_spawn_accum >= 1.0 {
                state.ground_spawn_accum -= 1.0;
                if state.embers.len() >= MAX_FIRE_EMBERS {
                    continue;
                }
                let pick = rand_unit(&mut state.rng_state) * total_ground_rate;
                let mut acc = 0.0;
                let mut chosen = scratch.active_clusters[scratch.active_clusters.len() - 1];
                for &entry in &scratch.active_clusters {
                    acc += entry.2;
                    if pick <= acc {
                        chosen = entry;
                        break;
                    }
                }
                let (cluster_idx, mean_opacity, _) = chosen;
                let c = &scratch.flame_clusters[cluster_idx];
                let r_spr = rand_unit(&mut state.rng_state);
                let spread = 0.12 + (0.28 + r_spr * 0.48) * c.weight.sqrt().min(2.4) * 0.52;
                state.spawn_rising_ember(
                    EmberKind::GroundFlame,
                    c.pos,
                    DEFAULT_FIRE_EMBER_COLOR,
                    spread,
                    wind,
                    mean_opacity,
                    1.0,
                    None,
                );
            }
        }
        if !scratch.nearby_torches.is_empty() {
            let total_torch_rate = scratch.nearby_torches.len() as f32 * (4.0 / 1.85);
            state.torch_spawn_accum =
                (state.torch_spawn_accum + total_torch_rate * total_dt).min(32.0);
            while state.torch_spawn_accum >= 1.0 {
                state.torch_spawn_accum -= 1.0;
                if state.embers.len() >= MAX_FIRE_EMBERS {
                    continue;
                }
                let idx = state.torch_rr % scratch.nearby_torches.len();
                state.torch_rr = state.torch_rr.wrapping_add(1);
                let pos = scratch.nearby_torches[idx];
                state.spawn_rising_ember(
                    EmberKind::Torch,
                    pos,
                    DEFAULT_FIRE_EMBER_COLOR,
                    0.18,
                    wind,
                    1.0,
                    1.0,
                    None,
                );
            }
        }
        if !scratch.lightning_sources.is_empty() {
            let newly_impacted = scratch
                .lightning_sources
                .iter()
                .filter(|s| s.impact_just_arrived)
                .count();
            if let Some(raw_burst) = 24usize.checked_div(newly_impacted) {
                let burst_each = raw_burst.clamp(3, 10);
                for src in &scratch.lightning_sources {
                    if !src.impact_just_arrived {
                        continue;
                    }
                    state.seen_lightning_impacts.push((
                        src.index,
                        src.identifier,
                        sim.current_tick,
                    ));
                    let mut rng = state.rng_state;
                    for _ in 0..burst_each {
                        if src.style == SparkStyle::Arcane {
                            state.spawn_arcane_mote_with_rng(
                                &mut rng,
                                src.tip,
                                src.color,
                                wind,
                                src.tip[1] - 0.8,
                                (1.8, 4.0),
                                (0.7, 2.2),
                                None,
                            );
                        } else {
                            state.spawn_electric_spark_with_rng(
                                &mut rng,
                                src.tip,
                                src.color,
                                src.tip[1] - 0.8,
                                (4.5, 9.5),
                                None,
                            );
                        }
                    }
                    state.rng_state = rng;
                }
            }

            let bolt_rate = (scratch.lightning_sources.len() as f32 * 34.0).min(150.0);
            state.lightning_spawn_accum =
                (state.lightning_spawn_accum + bolt_rate * total_dt).min(24.0);
            let mut rng = state.rng_state;
            while state.lightning_spawn_accum >= 1.0 {
                state.lightning_spawn_accum -= 1.0;
                let pick = (rand_unit(&mut rng) * scratch.lightning_sources.len() as f32) as usize;
                let src = &scratch.lightning_sources[pick.min(scratch.lightning_sources.len() - 1)];
                let at_mid = rand_unit(&mut rng) < 0.28;
                let origin = if at_mid { src.mid } else { src.tip };
                let speeds = if at_mid { (2.8, 6.2) } else { (4.2, 9.2) };
                if src.style == SparkStyle::Arcane {
                    state.spawn_arcane_mote_with_rng(
                        &mut rng,
                        origin,
                        src.color,
                        wind,
                        origin[1] - 0.8,
                        (1.2, 3.2),
                        (0.4, 1.6),
                        None,
                    );
                } else {
                    state.spawn_electric_spark_with_rng(
                        &mut rng,
                        origin,
                        src.color,
                        origin[1] - 0.8,
                        speeds,
                        None,
                    );
                }
            }
            state.rng_state = rng;
        }
        if !scratch.proj_trail_sources.is_empty() {
            let trail_rate = (scratch.proj_trail_sources.len() as f32 * 24.0).min(110.0);
            state.proj_trail_spawn_accum =
                (state.proj_trail_spawn_accum + trail_rate * total_dt).min(24.0);
            let mut rng = state.rng_state;
            while state.proj_trail_spawn_accum >= 1.0 {
                state.proj_trail_spawn_accum -= 1.0;
                let pick = (rand_unit(&mut rng) * scratch.proj_trail_sources.len() as f32) as usize;
                let src =
                    &scratch.proj_trail_sources[pick.min(scratch.proj_trail_sources.len() - 1)];
                state.spawn_projectile_trail_ember(&mut rng, src, wind, None);
            }
            state.rng_state = rng;
        }
    }

    state.scratch = scratch;

    out.embers.reserve(state.embers.len());
    for e in &state.embers {
        let phase = (e.age / e.lifetime.max(1.0e-4)).clamp(0.0, 1.0);
        let mut emit_vel = e.vel;
        let (alpha, radius, hdr_color) = match e.kind {
            EmberKind::BlastSpark => {
                let life = 1.0 - phase;
                let alpha = life * life * 0.92;
                let radius = e.base_radius * (0.55 + 0.45 * life);
                let heat = 0.30 + 0.70 * life;
                let hdr = if e.color == DEFAULT_BLAST_COLOR {
                    [3.6 * heat + 0.52, 1.12 * heat + 0.09, 0.12 * heat]
                } else {
                    ember_hdr_color(e.color, 3.6 * heat + 0.52)
                };
                (alpha, radius, hdr)
            }
            EmberKind::ElectricSpark => {
                let life = 1.0 - phase;
                let alpha = life * 0.96;
                let radius = e.base_radius * (0.45 + 0.55 * life);
                let gain = 1.65 + 3.05 * life;
                (alpha, radius, ember_hdr_color(e.color, gain))
            }
            EmberKind::ArcaneMote => {
                let fade_in = (phase / 0.10).clamp(0.0, 1.0);
                let fade_out = ((1.0 - phase) / 0.45).clamp(0.0, 1.0);
                let alpha = fade_in * fade_out * fade_out * 0.90;
                let radius = e.base_radius * (0.65 + 0.35 * (1.0 - phase));
                let gain = 1.35 + 2.45 * (1.0 - phase * 0.55);
                let curl_x = (e.age * e.swirl_freq + e.seed).cos() * e.swirl_amp;
                let curl_z =
                    (e.age * e.swirl_freq * 0.87 + e.seed + 1.57).sin() * e.swirl_amp * 0.78;
                emit_vel = [
                    e.vel[0] + wind[0] * 0.35 + curl_x,
                    e.vel[1],
                    e.vel[2] + wind[1] * 0.35 + curl_z,
                ];
                (alpha, radius, ember_hdr_color(e.color, gain))
            }
            EmberKind::GroundFlame => {
                let fade_in = (phase / 0.12).clamp(0.0, 1.0);
                let fade_out = ((1.0 - phase) / 0.38).clamp(0.0, 1.0);
                let alpha = fade_in * fade_out * fade_out * e.opacity_scale * 0.88;
                let radius = e.base_radius * (1.0 - phase * 0.34);
                let heat = 1.0 - phase * 0.54;
                let hdr = if e.color == DEFAULT_FIRE_EMBER_COLOR {
                    [2.95 * heat + 0.45, 0.90 * heat + 0.08, 0.09 * heat]
                } else {
                    ember_hdr_color(e.color, 2.95 * heat + 0.45)
                };
                (alpha, radius, hdr)
            }
            EmberKind::Torch => {
                let fade_in = (phase / 0.14).clamp(0.0, 1.0);
                let fade_out = ((1.0 - phase) / 0.40).clamp(0.0, 1.0);
                let alpha = fade_in * fade_out * fade_out * 0.84;
                let radius = e.base_radius * (1.0 - phase * 0.35);
                let heat = 1.0 - phase * 0.55;
                (
                    alpha,
                    radius,
                    [2.85 * heat + 0.45, 1.02 * heat + 0.08, 0.13 * heat],
                )
            }
        };
        if alpha < 0.01 {
            continue;
        }
        out.embers.push(FireEmber {
            pos_size: [e.pos[0], e.pos[1], e.pos[2], radius],
            color_alpha: [hdr_color[0], hdr_color[1], hdr_color[2], alpha],
            velocity: [emit_vel[0], emit_vel[1], emit_vel[2], e.streak_scale],
        });
    }
}

pub(crate) fn deduplicate_legacy_scene_lights(
    legacy_lights: Vec<PointLight>,
    fire_lights: &[PointLight],
) -> Vec<PointLight> {
    if fire_lights.is_empty() {
        return legacy_lights;
    }
    let remaining_slots = MAX_FIRE_LIGHTS.saturating_sub(fire_lights.len());
    if remaining_slots == 0 {
        return Vec::new();
    }
    legacy_lights
        .into_iter()
        .filter(|legacy| {
            !fire_lights.iter().any(|fire| {
                let dx = legacy.pos[0] - fire.pos[0];
                let dy = legacy.pos[1] - fire.pos[1];
                let dz = legacy.pos[2] - fire.pos[2];
                dx * dx + dy * dy + dz * dz <= LEGACY_LIGHT_DEDUP_RADIUS_SQ
                    && legacy.color[3] * fire.color[3] > 0.0
            })
        })
        .take(remaining_slots)
        .collect()
}
