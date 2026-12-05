use crate::app::frame_budget::{FrameClock, GpuTimer};
use crate::corpse;
use crate::landscape_edit::{apply_landscape_edit, apply_stain};
use crate::map_load::build_terrain_mesh;
use crate::media;
use crate::model_instances::{
    ModelInstance, ModelMeshKey, animating_shadow_overlays, attach_model_media,
    changed_animating_shadow_rects, follow_sim_model_animations, load_model_instances,
    tick_model_animations,
};
use crate::object_bounds;
use crate::particles::ParticleField;
use crate::projectile_local::LocalProjectiles;
use crate::render_passes::{PassRule, WorldPasses, WorldTargets};
use crate::scenery;
use crate::scenery_billboards::{
    ObjectShadow, ReflectionRipple, SceneryPart, SceneryView, apply_reflection_ripples,
    generate_connector_billboards, generate_scenery_billboards_with_fire,
};
use crate::sprite_manager::ClientSpriteManager;
use crate::ui_scale::{Sampling, UiFilter};
use crate::unit_anim::UnitAnimator;
use crate::world_assembly::{LocalOverlays, Myth2Gpu, Myth2Lighting, Myth2View, Myth2World};
use mandrake_common::LocalRandom;
use mandrake_render::{
    BillboardRenderer, LandscapeTexture, ModelMesh, ModelRenderer, RenderPipelineConfig,
    TerrainMesh, TerrainRenderer, TranslucentBatch,
};
use mandrake_sim::Simulation;
use mandrake_tag::collection::TerrainTexture;
use mandrake_tag::{InterfaceColorTable, MeshConnectorList, MeshTag, TagArchive};
use mandrake_view::billboard::BillboardInstance;
use mandrake_view::camera::Camera;
use mandrake_view::landscape::{LandscapeTexels, PixelRect, ShadeOverlay, changed_overlay_rects};
use mandrake_view::selection;
use mandrake_view::view_region::{RegionView, ViewRegion};
use std::collections::BTreeMap;
use std::sync::Arc;
use tracing::info;

const CELL_SIZE: f32 = 1.0;

pub(crate) struct Myth2WorldPipelines {
    terrain: TerrainRenderer,
    models: ModelRenderer,
    billboards: BillboardRenderer,
    reflection_edge: std::cell::OnceCell<mandrake_render::ReflectionEdge>,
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
            reflection_edge: std::cell::OnceCell::new(),
        }
    }
}

// D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT is 512 bytes; keeping every copy
// offset 512-byte aligned avoids DX12's intermediate copy-buffer fallback
// and its upstream wgpu-hal allocation leak.
const TEXTURE_COPY_OFFSET_ALIGNMENT: usize = 512;

#[derive(Default)]
pub(crate) struct LandscapeUpload {
    bytes: Vec<u8>,
    copies: Vec<(PixelRect, u64)>,
}

impl LandscapeUpload {
    pub(crate) fn clear(&mut self) {
        self.bytes.clear();
        self.copies.clear();
    }

    fn padded_row(rect: PixelRect) -> usize {
        (rect.width as usize * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize)
    }

    pub(crate) fn add(&mut self, rect: PixelRect, rgba: &[u8]) {
        if rect.width == 0 || rect.height == 0 {
            return;
        }
        let row = rect.width as usize * 4;
        let padded = Self::padded_row(rect);
        let offset = self
            .bytes
            .len()
            .next_multiple_of(TEXTURE_COPY_OFFSET_ALIGNMENT);
        self.bytes.resize(offset, 0);
        self.copies.push((rect, offset as u64));
        for line in rgba.chunks_exact(row) {
            self.bytes.extend_from_slice(line);
            self.bytes.resize(self.bytes.len() + padded - row, 0);
        }
    }

    pub(crate) fn encode_into(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        texture: &mut LandscapeTexture,
    ) {
        if self.copies.is_empty() {
            return;
        }
        let (gpu_tex, staging) = texture.texture_and_staging_mut();
        if !staging.upload(device, queue, &self.bytes) {
            return;
        }
        let Some(buffer) = staging.buffer() else {
            return;
        };
        Self::encode_copies(&self.copies, encoder, buffer, gpu_tex);
    }

    fn encode_copies(
        copies: &[(PixelRect, u64)],
        encoder: &mut wgpu::CommandEncoder,
        buffer: &wgpu::Buffer,
        texture: &wgpu::Texture,
    ) {
        let tex_w = texture.width();
        let tex_h = texture.height();
        for &(rect, offset) in copies {
            if rect.width == 0
                || rect.height == 0
                || rect.x.checked_add(rect.width).is_none_or(|x1| x1 > tex_w)
                || rect.y.checked_add(rect.height).is_none_or(|y1| y1 > tex_h)
            {
                continue;
            }
            let to = wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: rect.x,
                    y: rect.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            };
            let size = wgpu::Extent3d {
                width: rect.width,
                height: rect.height,
                depth_or_array_layers: 1,
            };
            encoder.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset,
                        bytes_per_row: Some(Self::padded_row(rect) as u32),
                        rows_per_image: None,
                    },
                },
                to,
                size,
            );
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
    pub(crate) water: Option<&'a mandrake_view::water::WaterSettings>,
    pub(crate) terrain_texture: Option<&'a TerrainTexture>,
    pub(crate) landscape_detail: Option<&'a mandrake_render::detail::LandscapeDetail>,
    pub(crate) hd_sprites: bool,
    pub(crate) hd_sprite_packs: &'a [Arc<TagArchive>],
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
}

pub(crate) enum RigLandscapeMode<'a> {
    Incremental {
        edits: &'a [corpse::LandscapeEdit],
    },
    Whole {
        texture: Option<&'a TerrainTexture>,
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
    pub(crate) landscape_edits_applied: usize,
    pub(crate) stain_random: LocalRandom,
    pub(crate) scene_scale: Option<mandrake_render::SceneScaleTarget>,
    pub(crate) reflection_edge: Option<mandrake_render::ReflectionEdge>,
    pub(crate) water: Option<mandrake_render::water::WaterShading>,
    pub(crate) fire: Option<mandrake_render::fire::FireShading>,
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
}

impl Myth2RenderRig {
    pub(crate) fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        spec: RigBuildSpec<'_>,
        shared: Option<&Myth2WorldPipelines>,
    ) -> Self {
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

        let translucent_batch = TranslucentBatch::new(&device);
        let category2_batch = TranslucentBatch::new(&device);
        let reflection_batch = mandrake_render::ReflectionBatch::new(&device);
        let (mut model_meshes, mut model_instances) = load_model_instances(
            &device,
            &queue,
            &model_renderer,
            spec.archive,
            spec.large_archive,
            spec.mesh_tag,
        );

        let mut sprite_mgr = ClientSpriteManager::build_with_hd_sprites(
            &device,
            &queue,
            &billboard_renderer.texture_bind_group_layout,
            spec.archive,
            spec.large_archive,
            spec.mesh_tag,
            spec.connectors,
            spec.interface_collection,
            Some(&corpse::EngineDeathGroups::of(&spec.sim.engine)),
            object_bounds::mons_postprocess_of(spec.sim),
            &spec.scenery_objects.team_colours,
            spec.hd_sprites,
            spec.hd_sprite_packs,
        );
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
        let terrain_mesh = build_terrain_mesh(
            &device,
            mesh_ripple.mesh(spec.mesh_tag),
            CELL_SIZE,
            sprite_mgr.scenery_objects.media.as_deref(),
            spec.landscape_detail,
            mesh_ripple.lod(),
        );

        let mut water = match (spec.water, sprite_mgr.scenery_objects.media.as_deref()) {
            (Some(settings), Some(map)) => {
                let mut water = mandrake_render::water::WaterShading::new(
                    &device,
                    &queue,
                    &terrain_renderer,
                    mesh_ripple.mesh(spec.mesh_tag),
                    CELL_SIZE,
                    map.surface,
                    settings,
                    billboard_renderer.interface_format,
                    &billboard_renderer,
                );
                water.update_terrain(
                    &device,
                    &queue,
                    mesh_ripple.mesh(spec.mesh_tag),
                    &terrain_mesh,
                );
                Some(water)
            }
            _ => None,
        };

        let fire = spec.fire_enhanced.then(|| {
            mandrake_render::fire::FireShading::new(&device, &render_config, &billboard_renderer)
        });

        let mut scenery_animator = scenery::SceneryAnimator::new(
            spec.mesh_tag,
            &sprite_mgr.scenery_objects,
            &sprite_mgr.scenery_visuals,
        );
        info!(
            "{} animating scenery objects (scen flag 0x40)",
            scenery_animator.count()
        );

        let (scenery_billboards, scenery_ripples, static_shadows, static_lights, landscape) =
            if let Some(ticks) = single_frame_ticks {
                for _ in 0..ticks {
                    scenery_animator.tick(&sprite_mgr.scenery_visuals);
                }
                (Vec::new(), Vec::new(), Vec::new(), Vec::new(), None)
            } else {
                let (mut scenery_billboards, scenery_ripples, static_shadows) =
                    generate_scenery_billboards_with_fire(
                        spec.mesh_tag,
                        &sprite_mgr,
                        media::local_time(spec.sim.current_tick),
                        SceneryView::new(spec.mesh_tag, spec.camera_eye, &scenery_animator, 0),
                        SceneryPart::Static,
                        spec.fire_enhanced,
                    );
                let bed = repainted_water_bed(
                    spec.terrain_texture,
                    water.as_ref(),
                    spec.water,
                    sprite_mgr.scenery_objects.media.as_deref(),
                    spec.mesh_tag,
                );
                let landscape = spec.terrain_texture.map(|original| {
                    let tex = bed.as_ref().unwrap_or(original);
                    let mut texels = LandscapeTexels::new(tex, &spec.mesh_tag.landscape_shading);
                    texels.prepare_stains();
                    let overlays: Vec<ShadeOverlay<'_>> = static_shadows
                        .iter()
                        .map(ObjectShadow::overlay)
                        .chain(animating_shadow_overlays(&model_instances))
                        .collect();
                    let rgba = texels.rgba(&overlays);
                    if let Some(water) = water.as_mut() {
                        let painted = bed.as_ref().map(|_| {
                            crate::water_bed::painted_rgba(&rgba, &texels, &original.color_index)
                        });
                        water.set_landscape(
                            &queue,
                            spec.mesh_tag,
                            &texels,
                            painted.as_deref().unwrap_or(&rgba),
                        );
                    }
                    let texture = terrain_renderer.create_landscape_texture(
                        &device,
                        &queue,
                        texels.width,
                        texels.height,
                        &rgba,
                    );
                    (texels, texture)
                });
                scenery_billboards.extend(generate_connector_billboards(
                    spec.mesh_tag,
                    spec.connectors,
                    &sprite_mgr,
                ));
                let static_lights = crate::lighting::extract_static_torch_lights(
                    &static_shadows,
                    spec.sim,
                    spec.mesh_tag,
                );
                (
                    scenery_billboards,
                    scenery_ripples,
                    static_shadows,
                    static_lights,
                    landscape,
                )
            };

        Self {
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
            landscape_edits_applied: 0,
            stain_random: LocalRandom::new(0),
            scene_scale,
            reflection_edge,
            water,
            fire,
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
            scenery_ripples_time: None,
            scenery_animator,
            scenery_shadow_rects: Vec::new(),
            landscape_upload: LandscapeUpload::default(),
        }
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

    pub(crate) fn scenery_billboards_for_frame(
        &mut self,
        mesh_tag: &MeshTag,
        local_time: i32,
        eye: [f32; 3],
        fraction: i32,
    ) -> (Vec<BillboardInstance>, Vec<ObjectShadow>) {
        if self.scenery_ripples_time != Some(local_time) {
            self.scenery_ripples_time = Some(local_time);
            if let Some(map_media) = self.sprite_mgr.scenery_objects.media.as_deref() {
                apply_reflection_ripples(
                    &mut self.scenery_billboards,
                    &self.scenery_ripples,
                    map_media,
                    local_time,
                );
            }
        }
        let mut active_billboards = std::mem::take(&mut self.billboard_scratch);
        active_billboards.clear();
        active_billboards.extend_from_slice(&self.scenery_billboards);
        let (mut dynamic_scenery, dynamic_ripples, moving_shadows) =
            generate_scenery_billboards_with_fire(
                mesh_tag,
                &self.sprite_mgr,
                local_time,
                SceneryView::new(mesh_tag, eye, &self.scenery_animator, fraction),
                SceneryPart::Dynamic,
                self.fire.is_some(),
            );
        if let Some(map_media) = self.sprite_mgr.scenery_objects.media.as_deref() {
            apply_reflection_ripples(
                &mut dynamic_scenery,
                &dynamic_ripples,
                map_media,
                local_time,
            );
        }
        active_billboards.extend(dynamic_scenery);
        (active_billboards, moving_shadows)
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
                water.update_terrain(
                    &self.device,
                    &self.queue,
                    self.mesh_ripple.mesh(mesh_tag),
                    &self.terrain_mesh,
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
                water.update_terrain(
                    &self.device,
                    &self.queue,
                    self.mesh_ripple.mesh(mesh_tag),
                    &self.terrain_mesh,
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
        let device = &self.device;
        let queue = &self.queue;
        let terrain_renderer = &self.terrain_renderer;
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
        let static_shadows = &self.static_shadows;
        let static_lights = &self.static_lights;
        let landscape = &mut self.landscape;
        let scenery_shadow_rects = &mut self.scenery_shadow_rects;
        let landscape_upload = &mut self.landscape_upload;
        let landscape_edits_applied = &mut self.landscape_edits_applied;
        let stain_random = &mut self.stain_random;
        let moving_shadows = &mut self.moving_shadows;
        let water = &mut self.water;
        let fire = &mut self.fire;
        let scene_scale = self.scene_scale.as_ref();

        let fire_enhanced = fire.is_some();
        let mut myth2 = Myth2Gpu {
            device,
            queue,
            terrain_renderer,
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
            fire_state: frame.fire_state,
        };
        let scene_size = frame.scene_size;
        let fire_time = frame.fire_time;
        let camera = frame.camera;
        let mesh_tag = frame.mesh_tag;
        let sim_tick = frame.sim.current_tick;
        let landscape_mode = frame.landscape;

        let scene = Myth2World::prepare(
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
                }),
                fire_enhanced,
                fire_time,
                fire_paused: frame.fire_paused,
                fire_static_lights: static_lights,
            },
            &mut myth2,
            frame.scenery,
            frame.lightning_random,
            clock,
            |new_shadows| match landscape_mode {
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
                            landscape_edits_applied,
                            stain_random,
                            moving_shadows,
                        },
                        edits,
                        new_shadows,
                        encoder,
                    );
                }
                RigLandscapeMode::Whole {
                    texture,
                    water_settings,
                    edits,
                } => {
                    let bed = repainted_water_bed(
                        texture,
                        water.as_ref(),
                        water_settings,
                        sprite_mgr.scenery_objects.media.as_deref(),
                        mesh_tag,
                    );
                    *landscape = texture.map(|original| {
                        let tex = bed.as_ref().unwrap_or(original);
                        let mut texels = LandscapeTexels::new(tex, &mesh_tag.landscape_shading);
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
                            .map(ObjectShadow::overlay)
                            .chain(animating_shadow_overlays(model_instances))
                            .collect();
                        let rgba = texels.rgba(&overlays);
                        if let Some(water) = water.as_mut() {
                            let painted = bed.as_ref().map(|_| {
                                crate::water_bed::painted_rgba(
                                    &rgba,
                                    &texels,
                                    &original.color_index,
                                )
                            });
                            water.set_landscape(
                                queue,
                                mesh_tag,
                                &texels,
                                painted.as_deref().unwrap_or(&rgba),
                            );
                        }
                        let gpu_tex = terrain_renderer.create_landscape_texture(
                            device,
                            queue,
                            texels.width,
                            texels.height,
                            &rgba,
                        );
                        (texels, gpu_tex)
                    });
                }
            },
        );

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

        if let Some(timer) = timer {
            timer.mark(encoder, crate::app::frame_budget::Mark::Start);
        }

        scene.encode(
            &myth2,
            encoder,
            &world_targets,
            landscape_bg,
            water.as_ref(),
            fire.as_ref(),
            passes,
            timer,
        );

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

fn repainted_water_bed(
    terrain_texture: Option<&TerrainTexture>,
    water: Option<&mandrake_render::water::WaterShading>,
    water_settings: Option<&mandrake_view::water::WaterSettings>,
    media: Option<&crate::media::MapMedia>,
    mesh_tag: &MeshTag,
) -> Option<TerrainTexture> {
    match (terrain_texture, water, water_settings, media) {
        (Some(tex), Some(_), Some(settings), Some(map)) if settings.river_bed => {
            crate::water_bed::repainted_texture(tex, mesh_tag, &map.coverage)
        }
        _ => None,
    }
}

struct LandscapeChangeContext<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    sprite_mgr: &'a ClientSpriteManager,
    model_instances: &'a [ModelInstance],
    static_shadows: &'a [ObjectShadow],
    landscape: &'a mut Option<(LandscapeTexels, LandscapeTexture)>,
    scenery_shadow_rects: &'a mut Vec<PixelRect>,
    landscape_upload: &'a mut LandscapeUpload,
    landscape_edits_applied: &'a mut usize,
    stain_random: &'a mut LocalRandom,
    moving_shadows: &'a mut Vec<ObjectShadow>,
}

fn upload_landscape_changes(
    ctx: LandscapeChangeContext<'_>,
    landscape_edits: &[corpse::LandscapeEdit],
    moving_shadows: Vec<ObjectShadow>,
    encoder: &mut wgpu::CommandEncoder,
) {
    let shadows_changed = *ctx.moving_shadows != moving_shadows;
    if let Some((texels, texture)) = ctx.landscape {
        let mut dirty = std::mem::take(ctx.scenery_shadow_rects);
        for edit in &landscape_edits[*ctx.landscape_edits_applied..] {
            dirty.extend(apply_landscape_edit(
                ctx.sprite_mgr,
                texels,
                edit,
                ctx.stain_random,
            ));
        }
        *ctx.landscape_edits_applied = landscape_edits.len();
        let moving = if shadows_changed {
            let shown: Vec<ShadeOverlay<'_>> = ctx
                .moving_shadows
                .iter()
                .map(ObjectShadow::overlay)
                .collect();
            let moving: Vec<ShadeOverlay<'_>> =
                moving_shadows.iter().map(ObjectShadow::overlay).collect();
            dirty.extend(changed_overlay_rects(
                &shown,
                &moving,
                texels.width,
                texels.height,
            ));
            Some(moving)
        } else {
            None
        };
        dirty.extend(changed_animating_shadow_rects(
            ctx.model_instances,
            texels.width,
            texels.height,
        ));
        if !dirty.is_empty() {
            let moving = moving
                .unwrap_or_else(|| moving_shadows.iter().map(ObjectShadow::overlay).collect());
            let overlays: Vec<ShadeOverlay<'_>> = ctx
                .static_shadows
                .iter()
                .map(ObjectShadow::overlay)
                .chain(moving.iter().copied())
                .chain(animating_shadow_overlays(ctx.model_instances))
                .collect();
            ctx.landscape_upload.clear();
            texels.rebuild_regions(&mut dirty, &overlays, |rect, rgba| {
                ctx.landscape_upload.add(rect, rgba);
            });
            ctx.landscape_upload
                .encode_into(ctx.device, ctx.queue, encoder, texture);
        }
        dirty.clear();
        *ctx.scenery_shadow_rects = dirty;
    }
    if shadows_changed {
        *ctx.moving_shadows = moving_shadows;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_rgba(rect: PixelRect, seed: u8) -> Vec<u8> {
        let len = rect.width as usize * rect.height as usize * 4;
        (0..len)
            .map(|i| seed.wrapping_add((i % 251) as u8))
            .collect()
    }

    #[test]
    fn landscape_upload_aligns_offsets_to_512_bytes() {
        let mut upload = LandscapeUpload::default();
        let rects = [
            PixelRect {
                x: 0,
                y: 0,
                width: 10,
                height: 3,
            },
            PixelRect {
                x: 16,
                y: 4,
                width: 64,
                height: 1,
            },
            PixelRect {
                x: 80,
                y: 8,
                width: 100,
                height: 5,
            },
            PixelRect {
                x: 200,
                y: 20,
                width: 1,
                height: 1,
            },
        ];
        let payloads: Vec<Vec<u8>> = rects
            .iter()
            .enumerate()
            .map(|(i, &r)| make_rgba(r, (i as u8 + 1) * 37))
            .collect();

        for (&rect, rgba) in rects.iter().zip(&payloads) {
            upload.add(rect, rgba);
        }

        assert_eq!(upload.copies.len(), rects.len());
        let mut expected_offset = 0usize;
        for (i, (&(rect, offset), rgba)) in upload.copies.iter().zip(&payloads).enumerate() {
            assert_eq!(rect, rects[i]);
            assert_eq!(offset % TEXTURE_COPY_OFFSET_ALIGNMENT as u64, 0);
            assert_eq!(offset as usize, expected_offset);

            let row = rect.width as usize * 4;
            let padded = LandscapeUpload::padded_row(rect);
            let base = offset as usize;
            for y in 0..rect.height as usize {
                let dst_row = base + y * padded;
                let src_row = y * row;
                assert_eq!(
                    &upload.bytes[dst_row..dst_row + row],
                    &rgba[src_row..src_row + row]
                );
                assert!(
                    upload.bytes[dst_row + row..dst_row + padded]
                        .iter()
                        .all(|&b| b == 0)
                );
            }

            let end = base + rect.height as usize * padded;
            expected_offset = end.next_multiple_of(TEXTURE_COPY_OFFSET_ALIGNMENT);
            if i + 1 < rects.len() {
                assert!(upload.bytes[end..expected_offset].iter().all(|&b| b == 0));
            }
        }
    }

    #[test]
    fn landscape_upload_clear_resets_offsets_and_skips_empty_rects() {
        let mut upload = LandscapeUpload::default();
        let rect = PixelRect {
            x: 2,
            y: 3,
            width: 10,
            height: 1,
        };
        let rgba = make_rgba(rect, 11);
        upload.add(rect, &rgba);
        upload.add(
            PixelRect {
                x: 0,
                y: 0,
                width: 0,
                height: 4,
            },
            &[],
        );
        upload.add(
            PixelRect {
                x: 0,
                y: 0,
                width: 4,
                height: 0,
            },
            &[],
        );
        upload.add(rect, &rgba);

        assert_eq!(upload.copies.len(), 2);
        assert_eq!(upload.copies[0].1, 0);
        assert_eq!(upload.copies[1].1, 512);

        upload.clear();
        assert!(upload.bytes.is_empty());
        assert!(upload.copies.is_empty());

        upload.add(rect, &rgba);
        upload.add(rect, &rgba);
        assert_eq!(upload.copies.len(), 2);
        assert_eq!(upload.copies[0].1, 0);
        assert_eq!(upload.copies[1].1, 512);
    }
}
