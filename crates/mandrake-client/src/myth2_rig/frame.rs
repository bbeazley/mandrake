use crate::app::frame_budget::{FrameClock, GpuTimer};
use crate::corpse;
use crate::landscape_edit::{apply_landscape_edit, apply_stain};
use crate::map_load::build_terrain_mesh;
use crate::media;
use crate::model_instances::animating_shadow_overlays;
use crate::particles::ParticleField;
use crate::projectile_local::LocalProjectiles;
use crate::render_passes::{PassRule, WorldPasses, WorldTargets};
use crate::scenery;
use crate::scenery_billboards::{
    ObjectShadow, SceneryPart, SceneryView, apply_reflection_ripples, baked_shadow_scale_for_sun,
    generate_connector_billboards, generate_scenery_billboards_with_fire,
    generate_scenery_billboards_with_options, scale_darken_overlay,
};
use crate::ui_scale::{Sampling, UiFilter};
use crate::unit_anim::UnitAnimator;
use crate::world_assembly::{
    FrameScenery, LocalOverlays, Myth2Gpu, Myth2Lighting, Myth2PrepareState, Myth2View, Myth2World,
    StagedStaticScenery, StaticSceneryIndex, WorldEncodePass,
};
use mandrake_common::LocalRandom;
use mandrake_render::TerrainRenderer;
use mandrake_sim::Simulation;
use mandrake_tag::collection::TerrainTexture;
use mandrake_tag::{MeshConnectorList, MeshTag, TagArchive};
use mandrake_view::billboard::BillboardInstance;
use mandrake_view::camera::Camera;
use mandrake_view::landscape::{LandscapeTexels, ShadeOverlay};
use mandrake_view::selection;
use mandrake_view::view_region::{RegionView, ViewRegion};

use super::landscape::{
    DeferredLandscapeTiles, LandscapeChangeContext, repainted_water_bed, resolve_water_map_rgba,
    update_water_terrain, upload_landscape_changes,
};
use super::{CELL_SIZE, Myth2RenderRig};

pub(crate) enum RigLandscapeMode<'a> {
    Incremental {
        edits: &'a [corpse::LandscapeEdit],
    },
    Whole {
        texture: Option<&'a TerrainTexture>,
        water_color_texture: Option<&'a TerrainTexture>,
        water_settings: Option<&'a mandrake_view::water::WaterSettings>,
        edits: &'a [corpse::LandscapeEdit],
    },
}

pub(crate) struct RigFrame<'a> {
    pub(crate) mesh_tag: &'a MeshTag,
    pub(crate) sim: &'a Simulation,
    pub(crate) world: &'a crate::world_view::WorldView,
    pub(crate) camera: &'a Camera,
    pub(crate) scene_size: (u32, u32),
    pub(crate) bars: (i32, i32),
    pub(crate) animator: &'a UnitAnimator,
    pub(crate) interface: &'a crate::interface_state::InterfaceView,
    pub(crate) local_time: i32,
    pub(crate) band: Option<selection::PixelRect>,
    pub(crate) gesture: Option<&'a crate::overlays::MoveGesture>,
    pub(crate) markers: &'a crate::move_marker::LocalSprites,
    pub(crate) particles: Option<&'a ParticleField>,
    pub(crate) local_projectiles: Option<&'a LocalProjectiles>,
    pub(crate) local_overlays: LocalOverlays,
    pub(crate) sampling: Sampling,
    pub(crate) sprite_filter: Option<UiFilter>,
    pub(crate) fog: (&'a crate::fog::MapFog, f32),
    pub(crate) lighting: crate::lighting::MapLighting,
    pub(crate) fire_time: f32,
    pub(crate) fire_paused: bool,
    pub(crate) fire_state: Option<&'a mut crate::fire_fx::FireFxState>,
    pub(crate) scenery: (Vec<BillboardInstance>, Vec<ObjectShadow>),
    pub(crate) lightning_random: &'a mut LocalRandom,
    pub(crate) landscape: RigLandscapeMode<'a>,
    pub(crate) m3_lightmap: Option<&'a mandrake_m3_in_m2_render::M3TerrainLightmap>,
}

pub(crate) struct RigTargets<'a> {
    pub(crate) fallback: WorldTargets<'a>,
    pub(crate) dst_color: &'a wgpu::TextureView,
}

pub(crate) struct RigFrameOutput {
    pub(crate) region_view: Option<RegionView>,
    pub(crate) view_region: Option<ViewRegion>,
    pub(crate) billboard_count: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct DynamicSceneryShadowKey {
    objects_gen: u64,
    anim_gen: u64,
    history_shape: bool,
    media_ptr: usize,
    media_revision: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct DynamicSceneryBillboardKey {
    shadow: DynamicSceneryShadowKey,
    camera_ground: (i32, i32),
    local_time: i32,
    fire_enhanced: bool,
}

#[derive(Default)]
pub(super) struct DynamicSceneryCache {
    pub(super) shadow_key: Option<DynamicSceneryShadowKey>,
    pub(super) shadows: Vec<ObjectShadow>,
    pub(super) billboard_key: Option<DynamicSceneryBillboardKey>,
    pub(super) billboards: Vec<BillboardInstance>,
    pub(super) staged: bool,
}

impl Myth2RenderRig {
    pub(crate) fn set_fire_enhanced(&mut self, enabled: bool) {
        if enabled {
            if self.fire.is_none() {
                self.fire = Some(mandrake_render::fire::FireShading::new(
                    &self.device,
                    &self.render_config,
                    &self.billboard_renderer,
                ));
            }
        } else {
            self.fire = None;
        }
    }

    pub(crate) fn set_ao_config(&mut self, config: mandrake_render::GtaoConfig) {
        self.ao_config = config;
        if config.is_enabled() {
            if self.gtao.is_none() {
                self.gtao = Some(mandrake_render::GtaoPass::new(
                    &self.device,
                    self.render_config.target_format,
                ));
            }
        } else if let Some(gtao) = self.gtao.as_mut() {
            gtao.release_targets();
        }
    }

    pub(crate) fn set_water_enabled(&mut self, enabled: bool) -> bool {
        self.water_enabled = enabled;
        !enabled || self.water.is_some()
    }

    pub(crate) fn scene_size(&self, output_size: (u32, u32)) -> (u32, u32) {
        self.scene_scale
            .as_ref()
            .map_or(output_size, mandrake_render::SceneScaleTarget::size)
    }

    pub(crate) fn ensure_scene_scale(
        &mut self,
        output_size: (u32, u32),
        resolution_scale: f32,
        scene_format: wgpu::TextureFormat,
        interface_format: wgpu::TextureFormat,
    ) -> (u32, u32) {
        mandrake_render::SceneScaleTarget::ensure(
            &mut self.scene_scale,
            &self.device,
            output_size,
            resolution_scale,
            scene_format,
            interface_format,
        )
        .map_or(output_size, mandrake_render::SceneScaleTarget::size)
    }

    pub(crate) fn sync_media(&mut self, encoder: &mut wgpu::CommandEncoder, local_time: i32) {
        if self.media_time != Some(local_time) {
            self.media_time = Some(local_time);
            self.terrain_mesh.update_media(
                &self.device,
                &self.queue,
                encoder,
                local_time,
                &mandrake_math::engine::trig_tables().sine,
            );
        }
    }

    pub(crate) fn sync_media_now(&mut self, local_time: i32) {
        if self.media_time == Some(local_time) {
            return;
        }
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Media Update Encoder"),
            });
        self.sync_media(&mut encoder, local_time);
        self.queue.submit(std::iter::once(encoder.finish()));
    }

    pub(crate) fn update_water_frame(
        &mut self,
        local_time: i32,
        scene_size: (u32, u32),
        wall_seconds: f64,
        wind: Option<[i32; 3]>,
        flush_waves: bool,
    ) {
        if let Some(water) = self.water.as_mut() {
            water.update(&self.queue, local_time);
            water.ensure_reflection_layer(&self.device, scene_size);
            water.set_wind(&self.queue, wall_seconds, wind);
            if flush_waves {
                water.flush_waves(&self.queue);
                water.set_wind(&self.queue, wall_seconds, wind);
            }
        }
    }

    pub(crate) fn step_water_ripples(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        world: &crate::world_view::WorldView,
        dt: f32,
    ) {
        if let Some(water) = self.water.as_mut().filter(|w| w.has_ripples()) {
            let effects = self
                .sprite_mgr
                .scenery_objects
                .media
                .as_deref()
                .map_or(&[][..], |m| &m.effect_sprites[..]);
            let disturbances = self.ripple_sources.gather(world, effects);
            water.step_ripples(&self.queue, encoder, dt, &disturbances);
        }
    }

    pub(crate) fn update_team_cache(&mut self, sim: &Simulation) {
        if self.team_cache_tick != Some(sim.current_tick) {
            self.team_cache_tick = Some(sim.current_tick);
            self.sprite_mgr.update_team_cache(
                &self.device,
                &self.queue,
                &self.billboard_renderer.texture_bind_group_layout,
                sim,
            );
        }
    }

    pub(crate) fn on_static_scenery_rebuilt(&mut self, mesh_tag: &MeshTag) {
        self.static_scenery_index = StaticSceneryIndex::build(
            &self.scenery_billboards,
            mesh_tag.cell_width,
            mesh_tag.cell_height,
        );
        self.static_scenery_gen = self.static_scenery_gen.wrapping_add(1);
    }

    pub(crate) fn scenery_billboards_for_frame(
        &mut self,
        mesh_tag: &MeshTag,
        local_time: i32,
        eye: [f32; 3],
        fraction: i32,
    ) -> (Vec<BillboardInstance>, Vec<ObjectShadow>) {
        if self.scenery_ripples_time != Some(local_time) {
            self.scenery_ripples_time = Some(local_time);
            if !self.scenery_ripples.is_empty()
                && let Some(map_media) = self.sprite_mgr.scenery_objects.media.as_deref()
            {
                apply_reflection_ripples(
                    &mut self.scenery_billboards,
                    &self.scenery_ripples,
                    map_media,
                    local_time,
                );
                self.static_ripples_gen = self.static_ripples_gen.wrapping_add(1);
            }
        }
        let history_shape = !self.sprite_mgr.scenery_objects.history.is_empty()
            && crate::object_history::shows_history_shape(fraction);
        let media_ptr = self
            .sprite_mgr
            .scenery_objects
            .media
            .as_deref()
            .map_or(0, |m| m as *const _ as usize);
        let shadow_key = DynamicSceneryShadowKey {
            objects_gen: self.sprite_mgr.scenery_objects.generation,
            anim_gen: self.scenery_animator.generation(),
            history_shape,
            media_ptr,
            media_revision: self.frame_caches.media_revision,
        };
        let camera_ground = scenery::engine_ground_point(mesh_tag, [eye[0], eye[2]]);
        let fire_enhanced = self.fire.is_some();
        let billboard_key = DynamicSceneryBillboardKey {
            shadow: shadow_key,
            camera_ground,
            local_time: if media_ptr != 0 { local_time } else { 0 },
            fire_enhanced,
        };
        let need_shadows = self.dynamic_scenery_cache.shadow_key != Some(shadow_key);
        let need_billboards =
            need_shadows || self.dynamic_scenery_cache.billboard_key != Some(billboard_key);
        if need_billboards {
            let (mut dynamic_scenery, dynamic_ripples, moving_shadows) =
                generate_scenery_billboards_with_options(
                    mesh_tag,
                    &self.sprite_mgr,
                    local_time,
                    SceneryView {
                        camera: camera_ground,
                        animator: &self.scenery_animator,
                        history_shape,
                    },
                    SceneryPart::Dynamic,
                    fire_enhanced,
                    need_shadows,
                );
            if let Some(map_media) = self.sprite_mgr.scenery_objects.media.as_deref() {
                apply_reflection_ripples(
                    &mut dynamic_scenery,
                    &dynamic_ripples,
                    map_media,
                    local_time,
                );
            }
            self.dynamic_scenery_cache.billboards = dynamic_scenery;
            self.dynamic_scenery_cache.billboard_key = Some(billboard_key);
            if need_shadows {
                self.dynamic_scenery_cache.shadows = moving_shadows;
                self.dynamic_scenery_cache.shadow_key = Some(shadow_key);
            }
        }
        self.dynamic_scenery_cache.staged = true;
        (Vec::new(), Vec::new())
    }

    pub(crate) fn single_frame_scenery(
        &self,
        mesh_tag: &MeshTag,
        connectors: &MeshConnectorList,
        _sim: &Simulation,
        local_time: i32,
        eye: [f32; 3],
        fraction: i32,
    ) -> (Vec<BillboardInstance>, Vec<ObjectShadow>) {
        let (mut all_billboards, _, object_shadows) = generate_scenery_billboards_with_fire(
            mesh_tag,
            &self.sprite_mgr,
            local_time,
            SceneryView::new(mesh_tag, eye, &self.scenery_animator, fraction),
            SceneryPart::All,
            self.fire.is_some(),
        );
        all_billboards.extend(generate_connector_billboards(
            mesh_tag,
            connectors,
            &self.sprite_mgr,
        ));
        (all_billboards, object_shadows)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sync_models_and_terrain_after_tick(
        &mut self,
        mesh_tag: &MeshTag,
        sim: &Simulation,
        archive: &TagArchive,
        large_archive: Option<&TagArchive>,
        landscape_detail: Option<&mandrake_render::detail::LandscapeDetail>,
        force_terrain_rebuild: bool,
        submit_media_immediately: bool,
    ) {
        let cells_released = crate::model_effects::follow_sim_model_effects(
            &mut self.model_instances,
            &mut self.model_meshes,
            sim,
            &mut crate::model_effects::EffectMeshes {
                device: &self.device,
                queue: &self.queue,
                renderer: &self.model_renderer,
                source: crate::model_instances::ModelTagSource {
                    small: archive,
                    large: large_archive,
                },
                cache: &mut self.model_effect_meshes,
            },
            &mut self.sprite_mgr.scenery_objects.media,
        );
        if cells_released {
            self.frame_caches.media_revision = self.frame_caches.media_revision.wrapping_add(1);
        }
        let ripple = self.mesh_ripple.follow(mesh_tag, &sim.engine);
        let sine = &mandrake_math::engine::trig_tables().sine;
        let mut rebuild = force_terrain_rebuild || cells_released;
        if !rebuild && (ripple.lod_changed || !ripple.cells.is_empty()) {
            let start = crate::clock::Instant::now();
            let heights = self
                .terrain_mesh
                .apply_cell_heights(&self.queue, &ripple.cells, sine);
            let words = if ripple.lod_changed {
                let upload = self.terrain_mesh.apply_lod_words(
                    &self.device,
                    &self.queue,
                    self.mesh_ripple.lod(),
                    sine,
                );
                rebuild = upload.is_none();
                upload
            } else {
                None
            };
            if let Some(water) = self.water.as_mut() {
                update_water_terrain(
                    water,
                    &self.device,
                    &self.queue,
                    self.mesh_ripple.mesh(mesh_tag),
                    &mut self.terrain_mesh,
                );
            }
            tracing::debug!(
                target: "mesh_ripple",
                "tick {}: {} cells moved, {heights:?}, LOD words {}{words:?} in {:?}",
                sim.current_tick,
                ripple.cells.len(),
                if ripple.lod_changed { "changed " } else { "kept" },
                start.elapsed()
            );
        }
        if rebuild {
            self.terrain_mesh = build_terrain_mesh(
                &self.device,
                self.mesh_ripple.mesh(mesh_tag),
                CELL_SIZE,
                self.sprite_mgr.scenery_objects.media.as_deref(),
                landscape_detail,
                self.mesh_ripple.lod(),
            );
            self.media_time = None;
            if submit_media_immediately {
                self.sync_media_now(media::local_time(sim.current_tick));
            }
            if let Some(water) = self.water.as_mut() {
                update_water_terrain(
                    water,
                    &self.device,
                    &self.queue,
                    self.mesh_ripple.mesh(mesh_tag),
                    &mut self.terrain_mesh,
                );
            }
        }
    }

    pub(crate) fn render_world_frame(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame: RigFrame<'_>,
        targets: RigTargets<'_>,
        passes: WorldPasses,
        timer: Option<&GpuTimer>,
        clock: &mut Option<FrameClock>,
    ) -> RigFrameOutput {
        self.prepare_and_encode_world(
            encoder,
            frame,
            targets,
            passes,
            timer,
            clock,
            |_, _, _, _, _, _, _| {},
        )
    }

    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    pub(crate) fn prepare_and_encode_world(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame: RigFrame<'_>,
        targets: RigTargets<'_>,
        passes: WorldPasses,
        timer: Option<&GpuTimer>,
        clock: &mut Option<FrameClock>,
        after_prepare: impl FnOnce(
            &Myth2Gpu<'_, '_>,
            &Myth2World<'_>,
            &WorldTargets<'_>,
            Option<&wgpu::BindGroup>,
            &mut Option<mandrake_render::water::WaterShading>,
            &mut Option<mandrake_render::fire::FireShading>,
            Option<&mandrake_render::SceneScaleTarget>,
        ),
    ) -> RigFrameOutput {
        crate::model_instances::update_animated_model_materials(
            &mut self.model_instances,
            &self.model_meshes,
            frame.local_time,
        );
        let device = &self.device;
        let queue = &self.queue;
        let terrain_renderer = &mut self.terrain_renderer;
        let terrain_mesh = &self.terrain_mesh;
        let model_renderer = &self.model_renderer;
        let billboard_renderer = &mut self.billboard_renderer;
        let sprite_mgr = &self.sprite_mgr;
        let model_instances = &self.model_instances;
        let model_meshes = &self.model_meshes;
        let category2_batch = &mut self.category2_batch;
        let reflection_batch = &mut self.reflection_batch;
        let translucent_batch = &mut self.translucent_batch;
        let reflection_edge = self.reflection_edge.as_ref();
        let point_shadow_atlas = &self.point_shadow_atlas;
        let sun_shadow_map = &self.sun_shadow_map;
        let static_shadows = &self.static_shadows;
        let static_lights = &self.static_lights;
        let landscape = &mut self.landscape;
        let scenery_shadow_rects = &mut self.scenery_shadow_rects;
        let landscape_upload = &mut self.landscape_upload;
        let static_shadow_grid = &mut self.static_shadow_grid;
        let overlay_diff_scratch = &mut self.overlay_diff_scratch;
        let deferred_tiles = &mut self.deferred_tiles;
        let landscape_edits_applied = &mut self.landscape_edits_applied;
        let stain_random = &mut self.stain_random;
        let moving_shadows = &mut self.moving_shadows;
        let water_enabled = self.water_enabled;
        let baked_shadow_scale_256 = &mut self.baked_shadow_scale_256;
        let next_baked_shadow_scale =
            baked_shadow_scale_for_sun(frame.lighting.sun.map(|s| s.shadow_strength));
        let water = &mut self.water;
        let fire = &mut self.fire;
        let gtao = &mut self.gtao;
        let ao_config = self.ao_config;
        let default_target_format = self.render_config.target_format;
        let m3_gpu = &mut self.m3_gpu;
        let scene_scale = self.scene_scale.as_ref();
        let staged = std::mem::take(&mut self.dynamic_scenery_cache.staged);
        let frame_scenery = if staged && frame.scenery.0.is_empty() && frame.scenery.1.is_empty() {
            FrameScenery::Staged {
                static_scenery: StagedStaticScenery {
                    all: &self.scenery_billboards,
                    index: &self.static_scenery_index,
                    generation: self.static_scenery_gen,
                    ripples_gen: self.static_ripples_gen,
                },
                dynamic_billboards: &self.dynamic_scenery_cache.billboards,
                dynamic_shadows: &self.dynamic_scenery_cache.shadows,
                scratch: std::mem::take(&mut self.billboard_scratch),
            }
        } else {
            FrameScenery::Direct(frame.scenery.0, frame.scenery.1)
        };
        let frame_caches = &mut self.frame_caches;

        let fire_enhanced = fire.is_some();
        let mut fire_state = frame.fire_state;
        let scene_size = frame.scene_size;
        let fire_time = frame.fire_time;
        let camera = frame.camera;
        let mesh_tag = frame.mesh_tag;
        let sim_tick = frame.sim.current_tick;
        let animator_fraction = frame.animator.fraction();
        let landscape_mode = frame.landscape;

        let scene = {
            let terrain_ref: &TerrainRenderer = &*terrain_renderer;
            let mut myth2 = Myth2Gpu {
                device,
                queue,
                terrain_renderer: terrain_ref,
                terrain_mesh,
                model_renderer,
                billboard_renderer,
                sprite_mgr,
                model_instances,
                model_meshes,
                category2_batch,
                reflection_batch,
                translucent_batch,
                reflection_edge,
                point_shadow_atlas,
                sun_shadow_map,
                fire_state: fire_state.as_deref_mut(),
                gtao: None,
            };
            Myth2World::prepare(
                &Myth2View {
                    mesh_tag,
                    sim: frame.sim,
                    world: frame.world,
                    camera,
                    size: scene_size,
                    bars: frame.bars,
                    animator: frame.animator,
                    interface: frame.interface,
                    local_time: frame.local_time,
                    band: frame.band,
                    gesture: frame.gesture,
                    markers: frame.markers,
                    particles: frame.particles,
                    local_projectiles: frame.local_projectiles,
                    local_overlays: frame.local_overlays,
                    sampling: frame.sampling,
                    sprite_filter: frame.sprite_filter,
                    fog: frame.fog,
                    lighting: Some(Myth2Lighting {
                        ambient_tint: frame.lighting.ambient_tint,
                        enabled: frame.lighting.enabled,
                        intensity: frame.lighting.light_intensity,
                        static_lights,
                        point_shadows: frame.lighting.point_shadows,
                        sun: frame.lighting.sun,
                    }),
                    fire_enhanced,
                    fire_time,
                    fire_paused: frame.fire_paused,
                    fire_static_lights: static_lights,
                    m3_lightmap: frame.m3_lightmap,
                },
                &mut myth2,
                frame_scenery,
                Myth2PrepareState {
                    caches: frame_caches,
                    lightning_random: frame.lightning_random,
                    clock,
                },
                |new_shadows| {
                    if let Some(m3_gpu) = m3_gpu.as_mut() {
                        let edits = match landscape_mode {
                            RigLandscapeMode::Incremental { edits }
                            | RigLandscapeMode::Whole { edits, .. } => edits,
                        };
                        crate::m3_in_m2_adapter::update_m3_landscape_edits_and_shadows(
                            m3_gpu,
                            device,
                            queue,
                            encoder,
                            sprite_mgr,
                            edits,
                            &new_shadows,
                        );
                        return;
                    }
                    match landscape_mode {
                        RigLandscapeMode::Incremental { edits } => {
                            upload_landscape_changes(
                                LandscapeChangeContext {
                                    device,
                                    queue,
                                    sprite_mgr,
                                    model_instances,
                                    static_shadows,
                                    landscape,
                                    scenery_shadow_rects,
                                    landscape_upload,
                                    static_shadow_grid,
                                    overlay_diff_scratch,
                                    deferred_tiles,
                                    camera,
                                    scene_size,
                                    landscape_edits_applied,
                                    stain_random,
                                    moving_shadows,
                                    baked_shadow_scale_256,
                                },
                                edits,
                                new_shadows,
                                next_baked_shadow_scale,
                                encoder,
                            );
                        }
                        RigLandscapeMode::Whole {
                            texture,
                            water_color_texture,
                            water_settings,
                            edits,
                        } => {
                            *baked_shadow_scale_256 = next_baked_shadow_scale;
                            let bed = repainted_water_bed(
                                texture,
                                water.as_ref(),
                                water_settings,
                                sprite_mgr.scenery_objects.media.as_deref(),
                                mesh_tag,
                            );
                            *landscape = texture.map(|original| {
                                let tex = bed.as_ref().unwrap_or(original);
                                let mut texels =
                                    LandscapeTexels::new(tex, &mesh_tag.landscape_shading);
                                let mut whole_stain_random = LocalRandom::new(0);
                                match &sprite_mgr.projfx_log {
                                    Some(trace) => {
                                        for s in trace.stains_before(sim_tick) {
                                            apply_stain(
                                                sprite_mgr,
                                                &mut texels,
                                                (s.collection, s.sequence),
                                                s.point,
                                                s.random,
                                                s.mirror,
                                            );
                                        }
                                    }
                                    None => {
                                        for edit in edits {
                                            apply_landscape_edit(
                                                sprite_mgr,
                                                &mut texels,
                                                edit,
                                                &mut whole_stain_random,
                                            );
                                        }
                                    }
                                }
                                let overlays: Vec<ShadeOverlay<'_>> = new_shadows
                                    .iter()
                                    .map(|s| s.overlay_scaled(next_baked_shadow_scale))
                                    .chain(
                                        animating_shadow_overlays(model_instances).into_iter().map(
                                            |o| scale_darken_overlay(o, next_baked_shadow_scale),
                                        ),
                                    )
                                    .collect();
                                let rgba = texels.rgba(&overlays);
                                if let Some(water) = water.as_mut() {
                                    let map_rgba = resolve_water_map_rgba(
                                        water_color_texture,
                                        bed.as_ref(),
                                        original,
                                        &texels,
                                        &rgba,
                                        &mesh_tag.landscape_shading,
                                        &overlays,
                                    );
                                    water.set_landscape(queue, mesh_tag, &texels, &map_rgba);
                                }
                                let gpu_tex = terrain_ref.create_landscape_texture(
                                    device,
                                    queue,
                                    texels.width,
                                    texels.height,
                                    &rgba,
                                );
                                (texels, gpu_tex)
                            });
                        }
                    }
                },
            )
        };

        if !scene.frame.point_shadows.is_empty() && point_shadow_atlas.ensure_allocated(device) {
            terrain_renderer.attach_point_shadow_atlas(device, point_shadow_atlas);
        }
        if scene.frame.sun_shadow.is_some() && sun_shadow_map.ensure_allocated(device) {
            terrain_renderer.attach_sun_shadow_map(device, sun_shadow_map);
        }

        let myth2 = Myth2Gpu {
            device,
            queue,
            terrain_renderer: &*terrain_renderer,
            terrain_mesh,
            model_renderer,
            billboard_renderer,
            sprite_mgr,
            model_instances,
            model_meshes,
            category2_batch,
            reflection_batch,
            translucent_batch,
            reflection_edge,
            point_shadow_atlas,
            sun_shadow_map,
            fire_state,
            gtao: None,
        };

        let world_targets = match scene_scale {
            Some(scaled) => WorldTargets {
                color: scaled.color_view(),
                interface: scaled.interface_view(),
                depth: scaled.depth_view(),
                color_texture: Some(scaled.color_texture()),
            },
            None => targets.fallback,
        };

        let landscape_bg = landscape.as_ref().map(|(_, t)| &t.bind_group);
        after_prepare(
            &myth2,
            &scene,
            &world_targets,
            landscape_bg,
            water,
            fire,
            scene_scale,
        );

        if let Some(fire) = fire.as_mut() {
            fire.ensure_targets(
                device,
                queue,
                scene_size,
                world_targets.color_texture.map(wgpu::Texture::format),
            );
            fire.update(
                queue,
                mandrake_render::fire::FireUniforms::new(fire_time, camera.near, camera.far),
                &scene.fire_embers,
                &scene.fire_distortions,
            );
        }

        mandrake_render::GtaoPass::prepare_slot(
            gtao,
            device,
            queue,
            world_targets.depth,
            scene_size,
            default_target_format,
            camera,
            ao_config,
        );
        let myth2 = Myth2Gpu {
            gtao: gtao.as_ref(),
            ..myth2
        };

        if let Some(timer) = timer {
            timer.mark(encoder, crate::app::frame_budget::Mark::Start);
        }

        if let Some(m3_gpu) = m3_gpu.as_mut() {
            if let Some(timer) = timer {
                use crate::app::frame_budget::Mark;
                for m in [
                    Mark::Category2,
                    Mark::Media,
                    Mark::SoftEdgeMask,
                    Mark::Category4,
                    Mark::OpaqueModels,
                    Mark::DryLandscape,
                    Mark::Gtao,
                    Mark::SpriteOccluders,
                ] {
                    timer.mark(encoder, m);
                }
            }
            let water_time = sim_tick as f32 / 30.0 + animator_fraction as f32 / (65536.0 * 30.0);
            m3_gpu.prepare_frame(device, queue, camera, sim_tick, water_time);
            scene.encode_with_m3(&myth2, m3_gpu, encoder, &world_targets, fire.as_ref());
            if let Some(timer) = timer {
                timer.mark(encoder, crate::app::frame_budget::Mark::Sprites);
            }
        } else {
            scene.encode(
                &myth2,
                encoder,
                &world_targets,
                WorldEncodePass {
                    landscape: landscape_bg,
                    water: water_enabled.then_some(water.as_ref()).flatten(),
                    fire: fire.as_ref(),
                    passes,
                    timer,
                },
            );
        }

        if let Some(scaled) = scene_scale {
            scaled.blit(encoder, targets.dst_color);
        }

        let billboard_count = scene.frame.billboards.len();
        let region_view = scene.region_view;
        let view_region = scene.view_region;
        let mut billboards = scene.frame.billboards;
        billboards.clear();
        self.billboard_scratch = billboards;

        RigFrameOutput {
            region_view,
            view_region,
            billboard_count,
        }
    }

    pub(crate) fn view_region_version(&self) -> u64 {
        self.frame_caches.view_region_version
    }

    pub(crate) fn reset_landscape_for_rewind(
        &mut self,
        terrain_texture: Option<&TerrainTexture>,
        water_color_texture: Option<&TerrainTexture>,
        water_settings: Option<&mandrake_view::water::WaterSettings>,
        mesh_tag: &MeshTag,
    ) {
        let bed = repainted_water_bed(
            terrain_texture,
            self.water.as_ref(),
            water_settings,
            self.sprite_mgr.scenery_objects.media.as_deref(),
            mesh_tag,
        );
        if let Some(original) = terrain_texture {
            let tex = bed.as_ref().unwrap_or(original);
            let mut texels = LandscapeTexels::new(tex, &mesh_tag.landscape_shading);
            texels.prepare_stains();
            let scale = self.baked_shadow_scale_256;
            let overlays: Vec<ShadeOverlay<'_>> = self
                .static_shadows
                .iter()
                .map(|s| s.overlay_scaled(scale))
                .chain(
                    animating_shadow_overlays(&self.model_instances)
                        .into_iter()
                        .map(|o| scale_darken_overlay(o, scale)),
                )
                .collect();
            let rgba = texels.rgba_tracking(&overlays);
            if let Some(water) = self.water.as_mut() {
                let map_rgba = resolve_water_map_rgba(
                    water_color_texture,
                    bed.as_ref(),
                    original,
                    &texels,
                    &rgba,
                    &mesh_tag.landscape_shading,
                    &overlays,
                );
                water.set_landscape(&self.queue, mesh_tag, &texels, &map_rgba);
            }
            let texture = self.terrain_renderer.create_landscape_texture(
                &self.device,
                &self.queue,
                texels.width,
                texels.height,
                &rgba,
            );
            self.deferred_tiles =
                DeferredLandscapeTiles::from_mesh(mesh_tag, texels.width, texels.height);
            self.landscape = Some((texels, texture));
        }
        self.landscape_edits_applied = 0;
        self.stain_random = LocalRandom::new(0);
        self.moving_shadows.clear();
        self.scenery_shadow_rects.clear();
        self.static_shadow_grid.valid = false;
        self.invalidate_dynamic_caches_after_jump();
    }

    pub(crate) fn media_revision(&self) -> u64 {
        self.frame_caches.media_revision
    }

    pub(crate) fn note_static_ripples_updated(&mut self, local_time: i32) {
        self.scenery_ripples_time = Some(local_time);
        self.static_ripples_gen = self.static_ripples_gen.wrapping_add(1);
    }

    pub(crate) fn invalidate_static_scenery_cache(&mut self) {
        self.static_scenery_cache.invalidate();
    }

    pub(crate) fn invalidate_static_shadow_grid(&mut self) {
        self.static_shadow_grid.valid = false;
    }

    pub(crate) fn invalidate_dynamic_caches_after_jump(&mut self) {
        self.team_cache_tick = None;
        self.scenery_ripples_time = None;
        self.dynamic_scenery_cache = DynamicSceneryCache::default();
        self.static_scenery_cache.invalidate();
    }

    pub(crate) fn default_world_passes(
        clear: wgpu::Color,
        skip: crate::render_passes::PassSkips,
    ) -> WorldPasses {
        WorldPasses {
            rule: PassRule::Myth2,
            clear,
            skip,
        }
    }
}
