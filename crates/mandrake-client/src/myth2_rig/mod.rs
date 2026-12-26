mod frame;
mod landscape;
mod streaming;

#[cfg(test)]
mod tests;

use crate::corpse;
use crate::map_load::build_terrain_mesh;
use crate::media;
use crate::model_instances::{
    ModelInstance, ModelMeshKey, animating_shadow_overlays, attach_model_media,
    follow_sim_model_animations, load_model_instances_with_hd_sprites, tick_model_animations,
};
use crate::object_bounds;
use crate::scenery;
use crate::scenery_billboards::{
    ObjectShadow, ReflectionRipple, StaticSceneryCache, baked_shadow_scale_for_sun,
    scale_darken_overlay,
};
use crate::sprite_manager::ClientSpriteManager;
use crate::world_assembly::{Myth2FrameCaches, StaticSceneryIndex};
use mandrake_common::LocalRandom;
use mandrake_render::{
    BillboardRenderer, LandscapeTexture, ModelMesh, ModelRenderer, RenderPipelineConfig,
    TerrainMesh, TerrainRenderer, TranslucentBatch,
};
use mandrake_sim::Simulation;
use mandrake_tag::collection::TerrainTexture;
use mandrake_tag::{InterfaceColorTable, MeshConnectorList, MeshTag, TagArchive};
use mandrake_view::billboard::BillboardInstance;
use mandrake_view::landscape::{LandscapeTexels, OverlayDiffScratch, PixelRect, ShadeOverlay};
use std::collections::BTreeMap;
use std::sync::Arc;
use tracing::info;

pub(crate) use frame::{RigFrame, RigLandscapeMode, RigTargets};
pub(crate) use landscape::{
    DeferredLandscapeTiles, LandscapeUpload, StaticShadowGridCache, resolve_water_map_rgba,
    shadows_equal_scaled,
};

use frame::DynamicSceneryCache;
use landscape::{repainted_water_bed, update_water_terrain};
use streaming::PendingLandscapeDetail;

pub(super) const CELL_SIZE: f32 = 1.0;

pub(crate) struct Myth2WorldPipelines {
    terrain: TerrainRenderer,
    models: ModelRenderer,
    billboards: BillboardRenderer,
    reflection_edge: std::sync::OnceLock<mandrake_render::ReflectionEdge>,
    point_shadow: Arc<std::sync::OnceLock<mandrake_render::PointShadowPipelines>>,
    water: std::sync::OnceLock<mandrake_render::water::SharedWaterPipelines>,
}

impl Myth2WorldPipelines {
    pub(crate) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        config: &RenderPipelineConfig,
        interface_format: wgpu::TextureFormat,
    ) -> Self {
        Self {
            terrain: TerrainRenderer::new(device, queue, config),
            models: ModelRenderer::with_reflection_format(device, queue, config, interface_format),
            billboards: BillboardRenderer::with_interface_format(
                device,
                queue,
                config,
                interface_format,
            ),
            reflection_edge: std::sync::OnceLock::new(),
            point_shadow: Arc::new(std::sync::OnceLock::new()),
            water: std::sync::OnceLock::new(),
        }
    }
}

pub(crate) struct SingleFrameBuild {
    pub(crate) ticks: u32,
    pub(crate) ticks_without_engine: u32,
    pub(crate) mesh_ripple: crate::mesh_ripple::MeshRipple,
    pub(crate) projfx_log: Option<crate::projfx_log::ProjfxLog>,
}

pub(crate) enum RigBuildMode {
    Incremental,
    SingleFrame(Box<SingleFrameBuild>),
}

pub(crate) struct RigBuildSpec<'a> {
    pub(crate) output_size: (u32, u32),
    pub(crate) scene_format: wgpu::TextureFormat,
    pub(crate) interface_format: wgpu::TextureFormat,
    pub(crate) resolution_scale: f32,
    pub(crate) reflection_soft_edge: bool,
    pub(crate) fire_enhanced: bool,
    pub(crate) ao_config: mandrake_render::GtaoConfig,
    pub(crate) sun_shadow_strength: Option<f32>,
    pub(crate) water: Option<&'a mandrake_view::water::WaterSettings>,
    pub(crate) terrain_texture: Option<&'a TerrainTexture>,
    pub(crate) water_color_texture: Option<&'a TerrainTexture>,
    pub(crate) landscape_detail: Option<&'a mandrake_render::detail::LandscapeDetail>,
    pub(crate) detail_textures: bool,
    pub(crate) detail_packs: &'a [Arc<TagArchive>],
    pub(crate) hd_sprites: bool,
    pub(crate) hd_sprite_packs: &'a [Arc<TagArchive>],
    pub(crate) async_streaming: bool,
    pub(crate) stream_budget_mb: f32,
    pub(crate) archive: &'a TagArchive,
    pub(crate) large_archive: Option<&'a TagArchive>,
    pub(crate) mesh_tag: &'a MeshTag,
    pub(crate) connectors: &'a MeshConnectorList,
    pub(crate) interface_collection: Option<&'a mandrake_tag::CollectionTag>,
    pub(crate) interface_colors: Option<InterfaceColorTable>,
    pub(crate) scenery_objects: scenery::SceneryObjects,
    pub(crate) sim: &'a Simulation,
    pub(crate) camera_eye: [f32; 3],
    pub(crate) mode: RigBuildMode,
    pub(crate) progress: Option<&'a crate::startup::LoadProgress>,
    pub(crate) m3_map: Option<&'a crate::m3_in_m2_adapter::LoadedM3InM2>,
}

pub(crate) struct Myth2RenderRig {
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pub(crate) terrain_renderer: TerrainRenderer,
    pub(crate) terrain_mesh: TerrainMesh,
    pub(crate) mesh_ripple: crate::mesh_ripple::MeshRipple,
    pub(crate) media_time: Option<i32>,
    pub(crate) landscape: Option<(LandscapeTexels, LandscapeTexture)>,
    pub(crate) static_shadows: Vec<ObjectShadow>,
    pub(crate) static_lights: Vec<mandrake_render::PointLight>,
    pub(crate) moving_shadows: Vec<ObjectShadow>,
    pub(crate) baked_shadow_scale_256: u16,
    pub(crate) landscape_edits_applied: usize,
    pub(crate) stain_random: LocalRandom,
    pub(crate) scene_scale: Option<mandrake_render::SceneScaleTarget>,
    pub(crate) reflection_edge: Option<mandrake_render::ReflectionEdge>,
    pub(crate) m3_gpu: Option<mandrake_m3_in_m2_render::M3InM2Gpu>,
    pub(crate) point_shadow_atlas: mandrake_render::PointLightShadowAtlas,
    pub(crate) sun_shadow_map: mandrake_render::SunShadowMap,
    pub(crate) water: Option<mandrake_render::water::WaterShading>,
    pub(crate) water_enabled: bool,
    pub(crate) fire: Option<mandrake_render::fire::FireShading>,
    pub(crate) gtao: Option<mandrake_render::GtaoPass>,
    pub(crate) ao_config: mandrake_render::GtaoConfig,
    render_config: RenderPipelineConfig,
    pub(crate) ripple_sources: crate::water_ripples_input::RippleSources,
    pub(crate) ripple_clock: Option<u128>,
    pub(crate) model_renderer: ModelRenderer,
    pub(crate) model_meshes: BTreeMap<ModelMeshKey, ModelMesh>,
    pub(crate) model_instances: Vec<ModelInstance>,
    pub(crate) model_effect_meshes: crate::model_effects::EffectMeshCache,
    pub(crate) translucent_batch: TranslucentBatch,
    pub(crate) category2_batch: TranslucentBatch,
    pub(crate) reflection_batch: mandrake_render::ReflectionBatch,
    pub(crate) billboard_renderer: BillboardRenderer,
    pub(crate) sprite_mgr: ClientSpriteManager,
    pub(crate) team_cache_tick: Option<u32>,
    pub(crate) scenery_billboards: Vec<BillboardInstance>,
    pub(crate) billboard_scratch: Vec<BillboardInstance>,
    pub(crate) scenery_ripples: Vec<ReflectionRipple>,
    pub(crate) scenery_ripples_time: Option<i32>,
    pub(crate) scenery_animator: scenery::SceneryAnimator,
    pub(crate) scenery_shadow_rects: Vec<PixelRect>,
    pub(crate) landscape_upload: LandscapeUpload,
    static_shadow_grid: StaticShadowGridCache,
    overlay_diff_scratch: OverlayDiffScratch,
    deferred_tiles: DeferredLandscapeTiles,
    static_scenery_index: StaticSceneryIndex,
    static_scenery_gen: u64,
    static_ripples_gen: u64,
    pub(crate) static_scenery_cache: StaticSceneryCache,
    dynamic_scenery_cache: DynamicSceneryCache,
    frame_caches: Myth2FrameCaches,
    pub(crate) streamer: crate::asset_stream::AssetStreamer,
    pending_detail: Option<PendingLandscapeDetail>,
    scenery_hd_dirty: bool,
}

impl Myth2RenderRig {
    pub(crate) fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        spec: RigBuildSpec<'_>,
        shared: Option<&Myth2WorldPipelines>,
    ) -> Self {
        Self::try_new(device, queue, spec, shared).expect("uncancelled rig build")
    }

    pub(crate) fn try_new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        spec: RigBuildSpec<'_>,
        shared: Option<&Myth2WorldPipelines>,
    ) -> Option<Self> {
        let cancelled = || {
            spec.progress
                .is_some_and(crate::startup::LoadProgress::is_cancelled)
        };
        if cancelled() {
            return None;
        }
        let mut scene_scale = None;
        let scene_size = mandrake_render::SceneScaleTarget::ensure(
            &mut scene_scale,
            &device,
            spec.output_size,
            spec.resolution_scale,
            spec.scene_format,
            spec.interface_format,
        )
        .map_or(spec.output_size, mandrake_render::SceneScaleTarget::size);

        let render_config = RenderPipelineConfig {
            width: scene_size.0,
            height: scene_size.1,
            target_format: spec.scene_format,
            depth_format: Some(wgpu::TextureFormat::Depth32Float),
        };

        let (mut terrain_renderer, model_renderer, billboard_renderer, reflection_edge) =
            match shared {
                Some(s) => (
                    s.terrain.sharing_pipelines(&device, &queue, &render_config),
                    s.models.sharing_pipelines(&device, &queue),
                    s.billboards.sharing_pipelines(&device, &queue),
                    spec.reflection_soft_edge.then(|| {
                        s.reflection_edge
                            .get_or_init(|| {
                                mandrake_render::ReflectionEdge::new(&device, &render_config)
                            })
                            .sharing_pipelines(&device, &render_config)
                    }),
                ),
                None => (
                    TerrainRenderer::new(&device, &queue, &render_config),
                    ModelRenderer::with_reflection_format(
                        &device,
                        &queue,
                        &render_config,
                        spec.interface_format,
                    ),
                    BillboardRenderer::with_interface_format(
                        &device,
                        &queue,
                        &render_config,
                        spec.interface_format,
                    ),
                    spec.reflection_soft_edge
                        .then(|| mandrake_render::ReflectionEdge::new(&device, &render_config)),
                ),
            };
        terrain_renderer.set_detail(&device, &queue, spec.landscape_detail);
        let point_shadow_atlas = mandrake_render::PointLightShadowAtlas::new_lazy(
            shared.map(|s| Arc::clone(&s.point_shadow)),
        );
        let sun_shadow_map =
            mandrake_render::SunShadowMap::new_lazy(Some(point_shadow_atlas.shared_pipelines()));

        let translucent_batch = TranslucentBatch::new(&device);
        let category2_batch = TranslucentBatch::new(&device);
        let reflection_batch = mandrake_render::ReflectionBatch::new(&device);
        if cancelled() {
            return None;
        }
        let (mut model_meshes, mut model_instances) = load_model_instances_with_hd_sprites(
            &device,
            &queue,
            &model_renderer,
            spec.archive,
            spec.large_archive,
            spec.mesh_tag,
            spec.hd_sprites,
            spec.hd_sprite_packs,
        );
        if cancelled() {
            return None;
        }
        if let Some(progress) = spec.progress {
            progress.set_fraction(36);
        }

        let mut streamer =
            crate::asset_stream::AssetStreamer::new(spec.async_streaming, spec.stream_budget_mb);
        let incremental_streaming =
            matches!(spec.mode, RigBuildMode::Incremental) && spec.async_streaming;

        let engine_groups = corpse::EngineDeathGroups::of(&spec.sim.engine);
        let (mut sprite_mgr, deferred_hd_plan) = ClientSpriteManager::build_streaming(
            crate::sprite_manager::SpriteBuildGpu {
                device: &device,
                queue: &queue,
                layout: &billboard_renderer.texture_bind_group_layout,
            },
            crate::sprite_manager::SpriteBuildSpec {
                small_archive: spec.archive,
                large_archive: spec.large_archive,
                mesh_tag: spec.mesh_tag,
                connectors: spec.connectors,
                interface_collection: spec.interface_collection,
                engine_groups: Some(&engine_groups),
                mons_postprocess: object_bounds::mons_postprocess_of(spec.sim),
                team_colours: &spec.scenery_objects.team_colours,
                hd_sprites: spec.hd_sprites,
                hd_sprite_packs: spec.hd_sprite_packs,
                progress: spec.progress,
                defer_hd_sprites: incremental_streaming && spec.hd_sprites,
            },
        );
        if cancelled() {
            return None;
        }
        if let Some(plan) = deferred_hd_plan {
            for (priority, job) in plan.jobs {
                streamer.submit(
                    priority,
                    crate::asset_stream::StreamDecodeJob::BindHdCollection(Box::new(job)),
                );
            }
        }
        if incremental_streaming && spec.detail_textures && spec.landscape_detail.is_none() {
            let limits = device.limits();
            let batch_id = streamer.next_batch_id();
            if let Some(job) = crate::map_load::prepare_landscape_detail_job(
                batch_id,
                mandrake_render::upload_budget::UploadPriority::High,
                spec.detail_packs,
                spec.archive,
                spec.large_archive,
                spec.mesh_tag,
                (
                    limits.max_texture_dimension_2d,
                    limits.max_texture_array_layers,
                ),
            ) {
                streamer.submit(
                    mandrake_render::upload_budget::UploadPriority::High,
                    crate::asset_stream::StreamDecodeJob::LandscapeDetail(Box::new(job)),
                );
            }
        }
        sprite_mgr.interface_colors = spec.interface_colors;
        sprite_mgr.scenery_objects = spec.scenery_objects;

        let (ticks_without_engine, single_frame_ticks, supplied_ripple) = match spec.mode {
            RigBuildMode::Incremental => (0, None, None),
            RigBuildMode::SingleFrame(single) => {
                sprite_mgr.projfx_log = single.projfx_log;
                (
                    single.ticks_without_engine,
                    Some(single.ticks),
                    Some(single.mesh_ripple),
                )
            }
        };

        {
            let archives: Vec<&TagArchive> = spec
                .large_archive
                .into_iter()
                .chain(std::iter::once(spec.archive))
                .collect();
            attach_model_media(
                &device,
                &model_renderer,
                &mut model_instances,
                &model_meshes,
                &archives,
                &mut sprite_mgr.scenery_objects.media,
            );
        }

        follow_sim_model_animations(
            &mut model_instances,
            spec.sim,
            &mut sprite_mgr.scenery_objects.media,
        );
        for _ in 0..ticks_without_engine {
            tick_model_animations(&mut model_instances);
        }

        let mut model_effect_meshes = crate::model_effects::EffectMeshCache::default();
        let _ = crate::model_effects::follow_sim_model_effects(
            &mut model_instances,
            &mut model_meshes,
            spec.sim,
            &mut crate::model_effects::EffectMeshes {
                device: &device,
                queue: &queue,
                renderer: &model_renderer,
                source: crate::model_instances::ModelTagSource {
                    small: spec.archive,
                    large: spec.large_archive,
                },
                cache: &mut model_effect_meshes,
            },
            &mut sprite_mgr.scenery_objects.media,
        );

        let mesh_ripple = supplied_ripple.unwrap_or_else(|| {
            crate::mesh_ripple::MeshRipple::new(
                sprite_mgr
                    .scenery_objects
                    .media
                    .as_deref()
                    .and_then(|m| m.lod.as_ref()),
            )
        });
        if cancelled() {
            return None;
        }
        let mut terrain_mesh = build_terrain_mesh(
            &device,
            mesh_ripple.mesh(spec.mesh_tag),
            CELL_SIZE,
            sprite_mgr.scenery_objects.media.as_deref(),
            spec.landscape_detail,
            mesh_ripple.lod(),
        );
        if cancelled() {
            return None;
        }

        let mut water = match (
            spec.m3_map,
            spec.water,
            sprite_mgr.scenery_objects.media.as_deref(),
        ) {
            (None, Some(settings), Some(map)) => {
                let shared_water = shared.map(|s| {
                    s.water
                        .get_or_init(|| mandrake_render::water::SharedWaterPipelines::new(&device))
                });
                let mut water = mandrake_render::water::WaterShading::new_with_shared(
                    &device,
                    &queue,
                    &terrain_renderer,
                    mesh_ripple.mesh(spec.mesh_tag),
                    CELL_SIZE,
                    map.surface,
                    settings,
                    billboard_renderer.interface_format,
                    &billboard_renderer,
                    shared_water,
                );
                update_water_terrain(
                    &mut water,
                    &device,
                    &queue,
                    mesh_ripple.mesh(spec.mesh_tag),
                    &mut terrain_mesh,
                );
                if cancelled() {
                    return None;
                }
                let has_detail = !terrain_mesh.is_plain_grid()
                    && terrain_renderer.detail_textures.is_some()
                    && terrain_mesh.detail_buffer.is_some();
                water.prewarm(has_detail, spec.reflection_soft_edge);
                Some(water)
            }
            _ => None,
        };
        if cancelled() {
            return None;
        }

        let fire = spec.fire_enhanced.then(|| {
            mandrake_render::fire::FireShading::new(&device, &render_config, &billboard_renderer)
        });
        if cancelled() {
            return None;
        }
        let gtao = spec
            .ao_config
            .is_enabled()
            .then(|| mandrake_render::GtaoPass::new(&device, render_config.target_format));
        if let Some(progress) = spec.progress {
            progress.set_fraction(250);
        }

        let mut scenery_animator = scenery::SceneryAnimator::new(
            spec.mesh_tag,
            &sprite_mgr.scenery_objects,
            &sprite_mgr.scenery_visuals,
        );
        info!(
            "{} animating scenery objects (scen flag 0x40)",
            scenery_animator.count()
        );

        let baked_shadow_scale_256 = baked_shadow_scale_for_sun(spec.sun_shadow_strength);
        let initial_local_time = media::local_time(spec.sim.current_tick);
        let (
            static_scenery_cache,
            scenery_billboards,
            scenery_ripples,
            scenery_ripples_time,
            static_shadows,
            static_lights,
            landscape,
        ) = if let Some(ticks) = single_frame_ticks {
            for _ in 0..ticks {
                scenery_animator.tick(&sprite_mgr.scenery_visuals);
            }
            (
                StaticSceneryCache::default(),
                Vec::new(),
                Vec::new(),
                None,
                Vec::new(),
                Vec::new(),
                None,
            )
        } else {
            if cancelled() {
                return None;
            }
            let (static_scenery_cache, scenery_billboards, scenery_ripples, static_shadows) =
                StaticSceneryCache::build_initial(
                    spec.mesh_tag,
                    spec.connectors,
                    &mut sprite_mgr,
                    &scenery_animator,
                    initial_local_time,
                    spec.camera_eye,
                    spec.fire_enhanced,
                    0,
                );
            if cancelled() {
                return None;
            }
            let bed = repainted_water_bed(
                spec.terrain_texture,
                water.as_ref(),
                spec.water,
                sprite_mgr.scenery_objects.media.as_deref(),
                spec.mesh_tag,
            );
            if cancelled() {
                return None;
            }
            let landscape = match spec.terrain_texture {
                Some(original) => {
                    let tex = bed.as_ref().unwrap_or(original);
                    let mut texels = LandscapeTexels::new(tex, &spec.mesh_tag.landscape_shading);
                    texels.prepare_stains();
                    let overlays: Vec<ShadeOverlay<'_>> = static_shadows
                        .iter()
                        .map(|s| s.overlay_scaled(baked_shadow_scale_256))
                        .chain(
                            animating_shadow_overlays(&model_instances)
                                .into_iter()
                                .map(|o| scale_darken_overlay(o, baked_shadow_scale_256)),
                        )
                        .collect();
                    if cancelled() {
                        return None;
                    }
                    let rgba = texels.rgba_tracking(&overlays);
                    if cancelled() {
                        return None;
                    }
                    if let Some(water) = water.as_mut() {
                        let map_rgba = resolve_water_map_rgba(
                            spec.water_color_texture,
                            bed.as_ref(),
                            original,
                            &texels,
                            &rgba,
                            &spec.mesh_tag.landscape_shading,
                            &overlays,
                        );
                        water.set_landscape(&queue, spec.mesh_tag, &texels, &map_rgba);
                    }
                    let texture = terrain_renderer.create_landscape_texture(
                        &device,
                        &queue,
                        texels.width,
                        texels.height,
                        &rgba,
                    );
                    Some((texels, texture))
                }
                None => None,
            };
            let static_lights = crate::lighting::extract_static_torch_lights(
                &static_shadows,
                spec.sim,
                spec.mesh_tag,
            );
            (
                static_scenery_cache,
                scenery_billboards,
                scenery_ripples,
                Some(initial_local_time),
                static_shadows,
                static_lights,
                landscape,
            )
        };

        let deferred_tiles = landscape
            .as_ref()
            .map(|(texels, _)| {
                DeferredLandscapeTiles::from_mesh(spec.mesh_tag, texels.width, texels.height)
            })
            .unwrap_or_default();

        if cancelled() {
            return None;
        }
        let m3_gpu = spec.m3_map.map(|loaded| {
            mandrake_m3_in_m2_render::M3InM2Gpu::new(
                &device,
                &queue,
                &terrain_renderer,
                &render_config,
                spec.interface_format,
                &loaded.map,
                &loaded.visuals,
            )
        });

        let static_scenery_index = StaticSceneryIndex::build(
            &scenery_billboards,
            spec.mesh_tag.cell_width,
            spec.mesh_tag.cell_height,
        );

        Some(Self {
            device,
            queue,
            terrain_renderer,
            terrain_mesh,
            mesh_ripple,
            media_time: None,
            landscape,
            static_shadows,
            static_lights,
            moving_shadows: Vec::new(),
            baked_shadow_scale_256,
            landscape_edits_applied: 0,
            stain_random: LocalRandom::new(0),
            scene_scale,
            reflection_edge,
            m3_gpu,
            point_shadow_atlas,
            sun_shadow_map,
            water,
            water_enabled: true,
            fire,
            gtao,
            ao_config: spec.ao_config,
            render_config,
            ripple_sources: Default::default(),
            ripple_clock: None,
            model_renderer,
            model_meshes,
            model_instances,
            model_effect_meshes,
            translucent_batch,
            category2_batch,
            reflection_batch,
            billboard_renderer,
            sprite_mgr,
            team_cache_tick: None,
            scenery_billboards,
            billboard_scratch: Vec::new(),
            scenery_ripples,
            scenery_ripples_time,
            scenery_animator,
            scenery_shadow_rects: Vec::new(),
            landscape_upload: LandscapeUpload::default(),
            static_shadow_grid: StaticShadowGridCache::default(),
            overlay_diff_scratch: OverlayDiffScratch::default(),
            deferred_tiles,
            static_scenery_index,
            static_scenery_gen: 0,
            static_ripples_gen: 0,
            static_scenery_cache,
            dynamic_scenery_cache: DynamicSceneryCache::default(),
            frame_caches: Myth2FrameCaches::default(),
            streamer,
            pending_detail: None,
            scenery_hd_dirty: false,
        })
    }
}
