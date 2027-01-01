use mandrake_render::RenderPipelineConfig;
use mandrake_view::camera::Camera;

use crate::render_passes::{PassSkips, SpriteAtlases, WorldPasses, WorldTargets};
use crate::tfl_game::TflReplay;
use crate::tfl_map::TflMap;
use crate::world_assembly::{WorldFeed, WorldFrame, WorldGpu, WorldModels};

use super::ground::tfl_ground_height_at;
use super::{RULES, TflScene, world_frame};

pub(super) const TFL_DAYTIME_LOCAL_LIGHT_INTENSITY: f32 = 0.20;
const TFL_DAYTIME_DEDUP_RADIUS_SQ: f32 = 4.0 * 4.0;

pub(super) fn tfl_projectile_light(
    scale: crate::lighting::LightScaleMode,
    resolution: crate::lighting::ProjectileLightResolution,
    world_pos: [f32; 3],
    is_moving: bool,
    obj_idx: u32,
    time_seconds: f32,
) -> Option<mandrake_render::PointLight> {
    match resolution {
        crate::lighting::ProjectileLightResolution::Configured(Some(spec)) => {
            let base_intensity = scale.projectile_intensity(&spec);
            if base_intensity == 0.0 {
                return None;
            }
            let flick = if spec.flicker > 0.0 {
                let phase = crate::fire_fx::hash_f32(obj_idx) * core::f32::consts::TAU;
                crate::fire_fx::flicker_factor(time_seconds, phase, spec.flicker).max(0.25)
            } else {
                1.0
            };
            Some(mandrake_render::PointLight {
                pos: [
                    world_pos[0],
                    world_pos[1],
                    world_pos[2],
                    scale.radius(spec.radius),
                ],
                color: [
                    spec.color[0],
                    spec.color[1],
                    spec.color[2],
                    base_intensity * flick,
                ],
            })
        }
        crate::lighting::ProjectileLightResolution::Heuristic => match scale {
            crate::lighting::LightScaleMode::Night(_) => {
                let base = if is_moving { 1.85 } else { 1.0 };
                let intensity = scale.heuristic_intensity(base);
                (intensity > 0.0).then(|| crate::lighting::fire_light_at(world_pos, intensity))
            }
            crate::lighting::LightScaleMode::Daytime
            | crate::lighting::LightScaleMode::Blended { .. } => None,
        },
        crate::lighting::ProjectileLightResolution::Disabled
        | crate::lighting::ProjectileLightResolution::Configured(None) => None,
    }
}

pub(super) fn push_tfl_daytime_deduped(
    lights: &mut Vec<mandrake_render::PointLight>,
    candidate: mandrake_render::PointLight,
) {
    if let Some(existing) = lights.iter_mut().find(|other| {
        let dx = other.pos[0] - candidate.pos[0];
        let dy = other.pos[1] - candidate.pos[1];
        let dz = other.pos[2] - candidate.pos[2];
        dx * dx + dy * dy + dz * dz <= TFL_DAYTIME_DEDUP_RADIUS_SQ
            && other.color[3] * candidate.color[3] > 0.0
    }) {
        if candidate.color[3].abs() > existing.color[3].abs() {
            *existing = candidate;
        }
    } else {
        lights.push(candidate);
    }
}

pub(super) fn merge_tfl_daytime_lights(
    mut lightning: Vec<mandrake_render::PointLight>,
    fire_lights: &mut [mandrake_render::PointLight],
    local_lights: Vec<mandrake_render::PointLight>,
    focus: [f32; 3],
) -> Vec<mandrake_render::PointLight> {
    let dist_sq = |l: &mandrake_render::PointLight| {
        (l.pos[0] - focus[0]).powi(2)
            + (l.pos[1] - focus[1]).powi(2)
            + (l.pos[2] - focus[2]).powi(2)
    };
    lightning.sort_by(|a, b| {
        dist_sq(a)
            .partial_cmp(&dist_sq(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    fire_lights.sort_by(|a, b| {
        dist_sq(a)
            .partial_cmp(&dist_sq(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut out = Vec::with_capacity(crate::lighting::MAX_ACTIVE_LIGHTS);
    for light in lightning {
        if out.len() >= crate::lighting::MAX_ACTIVE_LIGHTS {
            return out;
        }
        out.push(light);
    }
    for &light in fire_lights.iter() {
        if out.len() >= crate::lighting::MAX_ACTIVE_LIGHTS {
            return out;
        }
        out.push(light);
    }
    let scale = crate::lighting::LightScaleMode::Daytime;
    for mut light in local_lights {
        if out.len() >= crate::lighting::MAX_ACTIVE_LIGHTS {
            break;
        }
        light.pos[3] = scale.radius(light.pos[3]);
        let overlapped = out.iter().any(|existing| {
            let dx = existing.pos[0] - light.pos[0];
            let dy = existing.pos[1] - light.pos[1];
            let dz = existing.pos[2] - light.pos[2];
            dx * dx + dy * dy + dz * dz <= TFL_DAYTIME_DEDUP_RADIUS_SQ
                && existing.color[3] * light.color[3] > 0.0
        });
        if !overlapped {
            out.push(light);
        }
    }
    out
}

impl TflScene {
    pub(super) fn follow_detail(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        map: &TflMap,
    ) {
        if !std::mem::replace(&mut self.detail_applied, true) {
            self.terrain_renderer
                .set_detail(device, queue, self.look.detail.as_deref());
        }
        let next_detail = self
            .look
            .detail
            .as_ref()
            .map(|d| std::sync::Arc::as_ptr(d) as usize);
        if self.applied_detail != next_detail {
            self.terrain_mesh = crate::tfl_landscape::tfl_terrain_mesh(
                device,
                map,
                &self.cell_flags,
                self.look.detail.as_deref(),
            );
            self.applied_detail = next_detail;
            if let Some(w) = self.waves.as_mut() {
                w.invalidate();
            }
            self.water_followed = false;
            self.prepared_sun_bounds = None;
        }
    }

    pub(super) fn follow_water(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        map: &TflMap,
    ) {
        if std::mem::replace(&mut self.water_followed, true) {
            return;
        }
        self.water = self.look.water.as_ref().and_then(|settings| {
            let shared = self
                .water_pipelines
                .get_or_init(|| mandrake_render::water::SharedWaterPipelines::new(device));
            crate::tfl_water::TflWater::new(
                &crate::tfl_water::WaterGpu {
                    device,
                    queue,
                    terrain: &self.terrain_renderer,
                    billboards: &self.billboard_renderer,
                    shared: Some(shared),
                },
                map,
                &self.cell_flags,
                &mut self.terrain_mesh,
                settings,
                self.ground.as_ref().map(|g| &g.stains.texels),
                map.water_color_texture.as_ref(),
            )
        });
    }

    pub(super) fn follow_soft_edge(&mut self, device: &wgpu::Device, (w, h): (u32, u32)) {
        if !self.look.view.reflection_soft_edge {
            self.reflection_edge = None;
            return;
        }
        match &mut self.reflection_edge {
            Some((size, _)) if *size == (w, h) => {}
            Some((size, edge)) => {
                edge.resize(device, w, h);
                *size = (w, h);
            }
            None => {
                let config = RenderPipelineConfig {
                    width: w,
                    height: h,
                    ..self.terrain_renderer.config.clone()
                };
                self.reflection_edge = Some((
                    (w, h),
                    mandrake_render::ReflectionEdge::new(device, &config),
                ));
            }
        }
    }

    pub(super) fn poll_reloads_and_apply(&mut self, queue: &wgpu::Queue) {
        let reloaded = self.look.poll_reloads();
        if reloaded.any_changed {
            self.prepared = None;
            self.prepared_sun_bounds = None;
        }
        if let Some(dir) = reloaded.water_light_changed
            && let Some(water) = self.water.as_mut()
        {
            water.set_light_direction(queue, dir);
        }
        if self.look.water_settings_dirty {
            self.look.water_settings_dirty = false;
            if let (Some(water), Some(settings)) = (self.water.as_mut(), self.look.water.as_ref()) {
                let _ = water.update_settings(queue, settings);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        targets: &WorldTargets<'_>,
        size: (u32, u32),
        camera: &Camera,
    ) {
        self.poll_reloads_and_apply(queue);
        self.pump_streaming(device, queue);
        let lists = self.lists(camera, size);
        self.follow_soft_edge(device, size);
        if let Some(w) = self.water.as_mut() {
            w.before_passes(
                device,
                queue,
                encoder,
                (size, self.water_time),
                self.fixed_frames,
                self.water_clock_override,
            );
        }
        if !std::mem::replace(&mut self.detail_applied, true) {
            self.terrain_renderer
                .set_detail(device, queue, self.look.detail.as_deref());
        }
        let (pending_static, pending_dynamic) = self.caches.take_pending_shadows();
        let ground = &mut self.ground;
        let models = &self.models;
        let has_category2 = !self.first_pass_batch.keys().is_empty();
        let has_reflections = !self.model_reflections.keys().is_empty();
        let need_opaque = self.look.view.ao_config.is_enabled();
        let cells = self.cells;
        let cell_flags = &self.cell_flags;
        let sun = self.look.lighting.as_ref().and_then(|l| l.sun);
        let baked_shadow_scale =
            crate::scenery_billboards::baked_shadow_scale_for_sun(sun.map(|s| s.shadow_strength));
        let precomputed_sun_bounds = self
            .prepared_sun_bounds
            .as_ref()
            .filter(|p| p.camera == *camera && p.size == size && p.sun == sun)
            .map(|p| p.bounds);
        let frame = WorldFrame::prepare(
            crate::world_assembly::WorldPrepareGpu {
                device,
                queue,
                terrain_renderer: &self.terrain_renderer,
                billboard_renderer: &mut self.billboard_renderer,
            },
            WorldFeed {
                rules: RULES,
                camera,
                size,
                look: self.look.world_look(&self.lights),
                lists,
                shadows: Vec::new(),
                sun_shadow_bounds: precomputed_sun_bounds,
            },
            &mut None,
            |x, z| tfl_ground_height_at(cells, cell_flags, x, z),
            |_| {
                if let Some(g) = ground.as_mut() {
                    g.upload_changes(
                        device,
                        queue,
                        encoder,
                        camera,
                        size,
                        pending_static,
                        pending_dynamic,
                        baked_shadow_scale,
                    );
                }
            },
            || {
                if models.is_empty() {
                    return WorldModels::default();
                }
                let draws = models.draws();
                WorldModels {
                    opaque: if need_opaque {
                        draws.clone()
                    } else {
                        Vec::new()
                    },
                    category2: if has_category2 {
                        draws.clone()
                    } else {
                        Vec::new()
                    },
                    translucent: draws,
                    reflections: if has_reflections {
                        models.reflection_draws()
                    } else {
                        Vec::new()
                    },
                    ..Default::default()
                }
            },
        );
        if !frame.point_shadows.is_empty() && self.point_shadow_atlas.ensure_allocated(device) {
            self.terrain_renderer
                .attach_point_shadow_atlas(device, &self.point_shadow_atlas);
        }
        if frame.sun_shadow.is_some() && self.sun_shadow_map.ensure_allocated(device) {
            self.terrain_renderer
                .attach_sun_shadow_map(device, &self.sun_shadow_map);
        }
        mandrake_render::GtaoPass::prepare_slot(
            &mut self.gtao,
            device,
            queue,
            targets.depth,
            size,
            self.terrain_renderer.config.target_format,
            camera,
            self.look.view.ao_config,
        );
        frame.encode(
            &WorldGpu {
                terrain_renderer: &self.terrain_renderer,
                terrain_mesh: &self.terrain_mesh,
                model_renderer: &self.model_renderer,
                billboard_renderer: &self.billboard_renderer,
                atlases: SpriteAtlases {
                    atlas: &self.atlas,
                    team: None,
                },
                category2: &self.first_pass_batch,
                reflections: &self.model_reflections,
                soft_edge: self.reflection_edge.as_ref().map(|(_, edge)| edge),
                translucent: &self.translucent_batch,
                device: Some(device),
                queue: Some(queue),
                point_shadow_atlas: Some(&self.point_shadow_atlas),
                sun_shadow_map: Some(&self.sun_shadow_map),
                gtao: self.gtao.as_ref(),
            },
            encoder,
            targets,
            crate::world_assembly::WorldEncodePass {
                landscape: self.ground.as_ref().map(|g| &g.texture.bind_group),
                water: self.water.as_ref().map(crate::tfl_water::TflWater::shading),
                fire: None,
                passes: WorldPasses {
                    rule: RULES.pass,
                    clear: wgpu::Color::BLACK,
                    skip: PassSkips::default(),
                },
                timer: None,
            },
        );
    }

    pub(super) fn follow_lights(
        &mut self,
        map: &TflMap,
        replay: Option<&TflReplay>,
        camera: &Camera,
    ) {
        self.lights.clear();
        self.look
            .update_ambient_pulse(replay, self.water_time.fraction);
        let (scale, local_light_intensity) = match self.look.lit().copied() {
            Some(lighting) => (
                crate::lighting::LightScaleMode::Night(lighting.light_intensity),
                lighting.light_intensity,
            ),
            None if self.look.daytime_bounce_enabled() => match self.look.active_ambient_pulse() {
                Some(pulse) => {
                    let resolved =
                        crate::lighting::apply_ambient_pulse([1.0, 1.0, 1.0], false, Some(pulse));
                    let map_intensity = crate::lighting::DEFAULT_LIGHT_INTENSITY;
                    (
                        crate::lighting::LightScaleMode::Blended {
                            blend: resolved.ambient_blend,
                            map_intensity,
                        },
                        crate::fire_fx::lerp_f32(
                            TFL_DAYTIME_LOCAL_LIGHT_INTENSITY,
                            map_intensity,
                            resolved.ambient_blend,
                        ),
                    )
                }
                None => (
                    crate::lighting::LightScaleMode::Daytime,
                    TFL_DAYTIME_LOCAL_LIGHT_INTENSITY,
                ),
            },
            None => return,
        };
        let frame = world_frame(self.cells);
        let proj_config = &self.look.projectile_lighting;
        let fires = self
            .fires
            .get_or_insert_with(|| crate::lighting::tfl::TflFires::of(&map.archive));
        let live_ver = replay.map(|_| self.caches.live.version());
        let cache_key = (live_ver, self.look.projectile_lighting_gen);
        if self.caches.lit_projectiles_version != Some(cache_key) {
            self.caches.lit_projectiles.clear();
            if let Some(sim) = replay.and_then(TflReplay::sim) {
                for (_, p) in sim.projectiles.iter() {
                    let Some(def) = p.definition else {
                        continue;
                    };
                    let emits = match proj_config
                        .resolve_projectile(mandrake_tag::tfl::Game::Tfl, def)
                    {
                        crate::lighting::ProjectileLightResolution::Configured(Some(_)) => true,
                        crate::lighting::ProjectileLightResolution::Heuristic => fires.lights(def),
                        crate::lighting::ProjectileLightResolution::Disabled
                        | crate::lighting::ProjectileLightResolution::Configured(None) => false,
                    };
                    if emits {
                        self.caches.lit_projectiles.push((p.object, def));
                    }
                }
            }
            self.caches.lit_projectiles_version = Some(cache_key);
        }

        let time_seconds =
            self.water_time.live as f32 / 30.0 + (self.water_time.fraction as f32 / 65536.0) / 30.0;

        let mut lightning_lights = Vec::new();
        if let Some(sim) = replay.and_then(TflReplay::sim) {
            lightning_lights = crate::lighting::tfl_lightning_lights_from(
                sim.lightning.iter().map(|(_, b)| b),
                |tag| {
                    map.tag(b"ligh", tag)
                        .and_then(|d| {
                            d.get(0x0c..0x10)
                                .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as i32)
                        })
                        .unwrap_or(8)
                },
                frame,
                scale,
                time_seconds,
                proj_config,
            );
        }

        self.scratch.fire_lights.clear();
        if !self.caches.lit_projectiles.is_empty() {
            for &(obj_idx, def) in &self.caches.lit_projectiles {
                let target = obj_idx as i32;
                let found = self
                    .scratch
                    .dynamic_objects
                    .binary_search_by_key(&target, |(o, _, _)| o.object)
                    .ok()
                    .map(|i| {
                        let (o, rule, _) = &self.scratch.dynamic_objects[i];
                        (o, *rule)
                    })
                    .or_else(|| {
                        self.caches
                            .tick
                            .static_objects
                            .binary_search_by_key(&target, |s| s.drawn.object)
                            .ok()
                            .map(|i| {
                                let s = &self.caches.tick.static_objects[i];
                                (&s.drawn, s.rule)
                            })
                    });
                if let Some((o, rule)) = found
                    && rule.own
                    && !o.hidden
                    && o.sequence != 0xff
                {
                    let world_pos = frame.from_engine(o.world.map(|c| c as f32));
                    let res = proj_config.resolve_projectile(mandrake_tag::tfl::Game::Tfl, def);
                    if let Some(light) = tfl_projectile_light(
                        scale,
                        res,
                        world_pos,
                        o.velocity != [0, 0, 0],
                        obj_idx as u32,
                        time_seconds,
                    ) {
                        match scale {
                            crate::lighting::LightScaleMode::Daytime
                            | crate::lighting::LightScaleMode::Blended { .. } => {
                                push_tfl_daytime_deduped(&mut self.scratch.fire_lights, light);
                            }
                            crate::lighting::LightScaleMode::Night(_) => {
                                self.scratch.fire_lights.push(light);
                            }
                        }
                    }
                }
            }
        }
        let focus = camera.target;
        let (surfaces, sprites) = match self.local.as_ref() {
            Some(l) => (l.surfaces.as_slice(), l.sprites.as_ref()),
            None => (&[][..], None),
        };
        let none = crate::projectile_local::LocalSprites::default();
        if matches!(
            scale,
            crate::lighting::LightScaleMode::Daytime
                | crate::lighting::LightScaleMode::Blended { .. }
        ) {
            let local_lights = crate::lighting::scene_lights_with_config(
                surfaces,
                sprites.unwrap_or(&none),
                frame,
                focus,
                &[],
                local_light_intensity,
                mandrake_tag::tfl::Game::Tfl,
                Some(proj_config),
            );
            self.lights = merge_tfl_daytime_lights(
                lightning_lights,
                &mut self.scratch.fire_lights,
                local_lights,
                focus,
            );
            return;
        }
        lightning_lights.sort_by(|a, b| {
            let da = (a.pos[0] - focus[0]).powi(2)
                + (a.pos[1] - focus[1]).powi(2)
                + (a.pos[2] - focus[2]).powi(2);
            let db = (b.pos[0] - focus[0]).powi(2)
                + (b.pos[1] - focus[1]).powi(2)
                + (b.pos[2] - focus[2]).powi(2);
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        });
        lightning_lights.truncate(crate::lighting::MAX_ACTIVE_LIGHTS);

        let remaining = crate::lighting::MAX_ACTIVE_LIGHTS.saturating_sub(lightning_lights.len());
        if remaining > 0 {
            let rest = crate::lighting::scene_lights_with_config(
                surfaces,
                sprites.unwrap_or(&none),
                frame,
                focus,
                &self.scratch.fire_lights,
                local_light_intensity,
                mandrake_tag::tfl::Game::Tfl,
                Some(proj_config),
            );
            lightning_lights.extend(rest.into_iter().take(remaining));
        }
        self.lights = lightning_lights;
    }
}

#[cfg(test)]
mod negative_light_tests {
    use super::*;
    use crate::lighting::projectiles::SparkStyle;
    use crate::lighting::{DAYTIME_BOUNCE_SCALE, LightScaleMode, ProjectileLightResolution};

    #[test]
    fn tfl_negative_projectile_lights_emit_and_preserve_polarity() {
        let spec = crate::lighting::ProjectileLightSpec {
            color: [1.0, 1.0, 1.0],
            radius: 12.0,
            intensity: -2.0,
            daytime_intensity: None,
            flicker: 0.0,
            glow: None,
            spark_style: SparkStyle::None,
        };
        let res = ProjectileLightResolution::Configured(Some(spec));
        let night = tfl_projectile_light(
            LightScaleMode::Night(1.0),
            res,
            [5.0, 1.0, 5.0],
            true,
            1,
            0.0,
        )
        .expect("night negative light");
        assert!((night.color[3] - (-2.0)).abs() < 1e-6);

        let day = tfl_projectile_light(LightScaleMode::Daytime, res, [5.0, 1.0, 5.0], true, 1, 0.0)
            .expect("daytime negative light");
        assert!((day.color[3] - (-2.0 * DAYTIME_BOUNCE_SCALE)).abs() < 1e-6);

        let zero_spec = crate::lighting::ProjectileLightSpec {
            intensity: 0.0,
            daytime_intensity: Some(-1.2),
            ..spec
        };
        assert!(
            tfl_projectile_light(
                LightScaleMode::Night(1.0),
                ProjectileLightResolution::Configured(Some(zero_spec)),
                [5.0, 1.0, 5.0],
                false,
                2,
                0.0,
            )
            .is_none()
        );
        let day_only = tfl_projectile_light(
            LightScaleMode::Daytime,
            ProjectileLightResolution::Configured(Some(zero_spec)),
            [5.0, 1.0, 5.0],
            false,
            2,
            0.0,
        )
        .expect("daytime-only negative light");
        assert!((day_only.color[3] - (-1.2)).abs() < 1e-6);

        let mut fire_lights = Vec::new();
        let neg_weak = mandrake_render::PointLight {
            pos: [5.0, 1.0, 5.0, 8.0],
            color: [1.0, 1.0, 1.0, -0.8],
        };
        let neg_strong = mandrake_render::PointLight {
            pos: [5.5, 1.0, 5.0, 10.0],
            color: [1.0, 1.0, 0.2, -2.2],
        };
        let pos_overlap = mandrake_render::PointLight {
            pos: [5.2, 1.0, 5.0, 8.0],
            color: [1.0, 0.55, 0.15, 0.9],
        };
        push_tfl_daytime_deduped(&mut fire_lights, neg_weak);
        push_tfl_daytime_deduped(&mut fire_lights, neg_strong);
        push_tfl_daytime_deduped(&mut fire_lights, pos_overlap);
        assert_eq!(fire_lights.len(), 2);
        assert!(fire_lights.contains(&neg_strong));
        assert!(fire_lights.contains(&pos_overlap));

        let local_pos = mandrake_render::PointLight {
            pos: [5.1, 1.0, 5.0, 8.0],
            color: [1.0, 0.55, 0.15, 0.2],
        };
        let mut neg_only = vec![neg_strong];
        let merged =
            merge_tfl_daytime_lights(Vec::new(), &mut neg_only, vec![local_pos], [5.0, 0.0, 5.0]);
        assert_eq!(merged.len(), 2);
        assert!(merged.iter().any(|l| l.color[3] < 0.0));
        assert!(merged.iter().any(|l| l.color[3] > 0.0));
    }
}
