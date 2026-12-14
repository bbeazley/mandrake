use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use mandrake_common::FourCC;
use mandrake_m3_render::M3LocalBounds;
use mandrake_render::{
    AO_RADIUS_MAX, AO_RADIUS_MIN, AO_STRENGTH_MAX, AO_STRENGTH_MIN, BillboardRenderer, GtaoConfig,
    GtaoPass, LandscapeTexture, ModelMesh, ModelRenderer, PointLight, RenderPipelineConfig,
    SceneUniforms, SunShadowConfig, SunShadowMap, TerrainMesh, TerrainRenderer, TextureAtlas,
    TextureSampling, TranslucentBatch, create_atlas_from_images_with_offsets,
    sun_shadow_bounds_for_camera,
};
use mandrake_tag::collection::{BITMAP_FLAG_COLOR_ALPHA, CollectionTag, TerrainTexture};
use mandrake_tag::media::MediaDefinition;
use mandrake_tag::mesh::{MarkerEntry, MarkerPaletteEntry, MeshFog, MeshTag};
use mandrake_tag::model_hit::model_world_matrix;
use mandrake_tag::object::ObjectDefinition;
use mandrake_tag::projectile::ProjectileDefinition;
use mandrake_tag::scenery::SceneryTag;
use mandrake_tag::unit::UnitTag;
use mandrake_tag::{GeometryTag, ModelTag};
use mandrake_view::billboard::BillboardInstance;
use mandrake_view::landscape::LandscapeTexels;
use mandrake_view::media::{MediaSurface, MediaWobble};
use mandrake_view::rotation::port_model_matrix;
use mandrake_view::water::light_from_angles;

use crate::camera::EditorCamera;
use crate::catalog::TagKey;
use crate::m2_studio::catalog::{M2Catalog, M2PluginProject};
use crate::m2_studio::preset::{M2PresetFogMode, M2PresetState};
use crate::mesh_edit::AxisMode;
use crate::overlays::{
    GridOverlayKind, MarkerDisplayMode, MarkerOverlayInput, OverlayGpuRenderer, OverlayMeshBuffer,
    ViewportDisplayOptions, build_grid_wireframe_lines, build_marker_overlay_lines,
    build_selected_markers_overlay, build_terrain_type_triangles, default_marker_local_bounds,
};
use crate::picking::pick_marker_ray;

const FLAMING_PROJECTILE_FLAG: u32 = 0x1_0000;
const WORLD_UNITS_PER_CELL: f32 = 512.0;
const MARKER_FLAG_INVISIBLE: u32 = 0x0001;
const BITMAP_FLAG_KEYED_OR_RLE: u16 = 0x0006;
const BITMAP_FLAG_RLE: u16 = 0x0004;
const NOISE_QUANTILES: [f32; 21] = [
    -0.5, 0.239, 0.29, 0.327, 0.358, 0.385, 0.41, 0.433, 0.456, 0.478, 0.5, 0.522, 0.544, 0.567,
    0.59, 0.615, 0.642, 0.673, 0.71, 0.761, 1.5,
];
const FALLBACK_FOG_COLOR: [f32; 3] = [0.6, 0.65, 0.7];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct M2SceneStats {
    pub cell_width: u16,
    pub cell_height: u16,
    pub total_markers: usize,
    pub model_markers: usize,
    pub unit_markers: usize,
    pub scenery_markers: usize,
    pub other_markers: usize,
    pub loaded_models: usize,
    pub unit_sprites: usize,
    pub scenery_sprites: usize,
    pub local_lights: usize,
    pub has_water: bool,
    pub has_colormap: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct M2PickedMarker {
    pub marker_index: usize,
    pub marker_type: i16,
    pub marker_id: i16,
    pub world_pos: [f32; 3],
    pub palette_tag: Option<FourCC>,
}

struct PlacedM2Marker {
    marker_index: usize,
    marker_id: i16,
    marker_type: i16,
    difficulty_flags: i16,
    invisible: bool,
    world_pos: [f32; 3],
    model_matrix: [[f32; 4]; 4],
    palette_tag: Option<FourCC>,
    local_bounds: Option<M3LocalBounds>,
    model_idx: Option<usize>,
    has_sprite: bool,
}

struct PlacedModelDraw {
    model_mesh_idx: usize,
    _uniform_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    bound_sphere: ([f32; 3], f32),
    invisible: bool,
}

struct SpriteBillboards {
    atlas: TextureAtlas,
    instance_buffer: wgpu::Buffer,
    shard_runs: Vec<(u32, std::ops::Range<u32>)>,
}

struct DecodedSprite {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    offset_x: i16,
    offset_y: i16,
    world_size: [f32; 2],
}

pub struct M2ViewportScene {
    mesh: MeshTag,
    ground_low: f32,
    ground_high: f32,
    terrain_renderer: TerrainRenderer,
    model_renderer: ModelRenderer,
    billboard_renderer: BillboardRenderer,
    overlay_renderer: OverlayGpuRenderer,
    sun_shadow_map: SunShadowMap,
    gtao: GtaoPass,
    terrain_mesh: TerrainMesh,
    media_surface: Option<MediaSurface>,
    water: Option<mandrake_render::water::WaterShading>,
    landscape_texels: Option<LandscapeTexels>,
    landscape_rgba: Option<Vec<u8>>,
    landscape_tex: Option<LandscapeTexture>,
    untextured_tex: LandscapeTexture,
    model_meshes: Vec<ModelMesh>,
    placed_models: Vec<PlacedModelDraw>,
    empty_translucent: TranslucentBatch,
    sprites: Option<SpriteBillboards>,
    empty_billboard_atlas: TextureAtlas,
    empty_billboard_buf: wgpu::Buffer,
    placed_markers: Vec<PlacedM2Marker>,
    sample_lights: Vec<(PointLight, bool)>,
    preset: M2PresetState,
    clear_color: wgpu::Color,
    render_grid_buf: OverlayMeshBuffer,
    physics_grid_buf: OverlayMeshBuffer,
    media_grid_buf: OverlayMeshBuffer,
    terrain_type_buf: OverlayMeshBuffer,
    marker_overlay_buf: OverlayMeshBuffer,
    selected_overlay_buf: OverlayMeshBuffer,
    render_grid_dirty: bool,
    physics_grid_dirty: bool,
    media_grid_dirty: bool,
    terrain_type_dirty: bool,
    cached_marker_mode: Option<MarkerDisplayMode>,
    stats: M2SceneStats,
    last_water_tick: i32,
}

impl M2ViewportScene {
    pub fn build(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        catalog: Option<&M2Catalog>,
        project: &M2PluginProject,
        mesh_id: FourCC,
        preset: &M2PresetState,
    ) -> Result<Self> {
        let mesh_key = TagKey::new(FourCC(*b"mesh"), mesh_id);
        let raw_mesh = resolve_bytes(catalog, project, mesh_key)
            .with_context(|| format!("Myth II mesh '{mesh_id}' not found"))?;
        let mut mesh = MeshTag::from_bytes(&raw_mesh)
            .map_err(|e| anyhow::anyhow!("Failed to parse Myth II mesh '{mesh_id}': {e}"))?;
        mesh.mesh_id = mesh_id;

        let scene_config = RenderPipelineConfig {
            width: 512,
            height: 512,
            target_format: wgpu::TextureFormat::Rgba8UnormSrgb,
            depth_format: Some(wgpu::TextureFormat::Depth32Float),
        };
        let overlay_config = RenderPipelineConfig {
            target_format: wgpu::TextureFormat::Rgba8Unorm,
            ..scene_config.clone()
        };

        let mut terrain_renderer = TerrainRenderer::new(device, queue, &scene_config);
        let sun_shadow_map = SunShadowMap::new(device);
        terrain_renderer.attach_sun_shadow_map(device, &sun_shadow_map);

        let model_renderer = ModelRenderer::with_reflection_format(
            device,
            queue,
            &scene_config,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let billboard_renderer = BillboardRenderer::new(device, queue, &overlay_config);
        let overlay_renderer = OverlayGpuRenderer::new(
            device,
            &terrain_renderer.uniform_bind_group_layout,
            wgpu::TextureFormat::Rgba8Unorm,
            Some(wgpu::TextureFormat::Depth32Float),
        );
        let gtao = GtaoPass::new(device, wgpu::TextureFormat::Rgba8UnormSrgb);

        let media_surface = resolve_media_surface(catalog, project, &mesh);
        let terrain_mesh = TerrainMesh::from_mesh_tag(device, &mesh, 1.0, media_surface, None);

        let (landscape_texels, landscape_rgba, landscape_tex) =
            load_landscape(catalog, project, &mesh, device, queue, &terrain_renderer);
        let untextured_tex =
            terrain_renderer.create_landscape_texture(device, queue, 1, 1, &[214, 214, 218, 255]);

        let water = if preset.water_enabled
            && terrain_mesh.num_media_indices > 0
            && let Some(surface) = media_surface
        {
            Some(build_water_shading(
                device,
                queue,
                &terrain_renderer,
                &billboard_renderer,
                &mesh,
                &terrain_mesh,
                surface,
                landscape_texels.as_ref(),
                landscape_rgba.as_deref(),
                preset,
            ))
        } else {
            None
        };

        let (model_meshes, placed_models, sprites, placed_markers, sample_lights, counts) =
            build_markers_and_assets(
                device,
                queue,
                catalog,
                project,
                &mesh,
                &model_renderer,
                &billboard_renderer,
            );

        let empty_atlas_img = image::RgbaImage::from_raw(1, 1, vec![0, 0, 0, 0]).expect("1x1");
        let empty_billboard_atlas = create_atlas_from_images_with_offsets(
            device,
            queue,
            &billboard_renderer.texture_bind_group_layout,
            &[empty_atlas_img],
            &[(0, 0)],
        );
        let empty_billboard_buf = BillboardRenderer::create_instance_buffer(device, &[]);

        let (ground_low, ground_high) = ground_range(&mesh);
        let has_water_surface = terrain_mesh.num_media_indices > 0 && media_surface.is_some();

        let stats = M2SceneStats {
            cell_width: mesh.cell_width,
            cell_height: mesh.cell_height,
            total_markers: placed_markers.len(),
            model_markers: counts.model_markers,
            unit_markers: counts.unit_markers,
            scenery_markers: counts.scenery_markers,
            other_markers: counts.other_markers,
            loaded_models: model_meshes.len(),
            unit_sprites: counts.unit_sprites,
            scenery_sprites: counts.scenery_sprites,
            local_lights: sample_lights.len(),
            has_water: has_water_surface,
            has_colormap: landscape_tex.is_some(),
        };

        let clear_color = wgpu::Color {
            r: 0.08,
            g: 0.09,
            b: 0.11,
            a: 1.0,
        };

        Ok(Self {
            mesh,
            ground_low,
            ground_high,
            terrain_renderer,
            model_renderer,
            billboard_renderer,
            overlay_renderer,
            sun_shadow_map,
            gtao,
            terrain_mesh,
            media_surface,
            water,
            landscape_texels,
            landscape_rgba,
            landscape_tex,
            untextured_tex,
            model_meshes,
            placed_models,
            empty_translucent: TranslucentBatch::new(device),
            sprites,
            empty_billboard_atlas,
            empty_billboard_buf,
            placed_markers,
            sample_lights,
            preset: preset.clone(),
            clear_color,
            render_grid_buf: OverlayMeshBuffer::new(device, "M2 Render Grid"),
            physics_grid_buf: OverlayMeshBuffer::new(device, "M2 Physics Grid"),
            media_grid_buf: OverlayMeshBuffer::new(device, "M2 Media Grid"),
            terrain_type_buf: OverlayMeshBuffer::new(device, "M2 Terrain Types"),
            marker_overlay_buf: OverlayMeshBuffer::new(device, "M2 Marker Gizmos"),
            selected_overlay_buf: OverlayMeshBuffer::new(device, "M2 Selected Marker Gizmo"),
            render_grid_dirty: true,
            physics_grid_dirty: true,
            media_grid_dirty: true,
            terrain_type_dirty: true,
            cached_marker_mode: None,
            stats,
            last_water_tick: -1,
        })
    }

    pub fn mesh(&self) -> &MeshTag {
        &self.mesh
    }

    pub fn stats(&self) -> M2SceneStats {
        self.stats
    }

    pub fn half_extents(&self) -> (f32, f32) {
        (
            f32::from(self.mesh.cell_width) * 0.5,
            f32::from(self.mesh.cell_height) * 0.5,
        )
    }

    pub fn preset(&self) -> &M2PresetState {
        &self.preset
    }

    pub fn sync_preset(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        next: &M2PresetState,
    ) {
        self.preset = next.clone();
        let can_water = self.terrain_mesh.num_media_indices > 0 && self.media_surface.is_some();
        if !next.water_enabled || !can_water {
            self.water = None;
        } else {
            let needs_rebuild = match self.water.as_ref() {
                None => true,
                Some(w) => w.requires_rebuild_for(&next.water, 1.0),
            };
            if needs_rebuild {
                self.water = Some(build_water_shading(
                    device,
                    queue,
                    &self.terrain_renderer,
                    &self.billboard_renderer,
                    &self.mesh,
                    &self.terrain_mesh,
                    self.media_surface.expect("checked"),
                    self.landscape_texels.as_ref(),
                    self.landscape_rgba.as_deref(),
                    next,
                ));
            } else if let Some(water) = self.water.as_mut() {
                let _ = water.update_settings(queue, &self.mesh, 1.0, &next.water);
            }
            if let Some(water) = self.water.as_mut() {
                let dir = (next.sun_enabled
                    && (next.sun_intensity > 0.0 || next.sun_shadow_strength > 0.0))
                    .then(|| light_from_angles(next.sun_elevation, next.sun_azimuth));
                water.set_light_direction(queue, dir.or(next.water.light_direction));
            }
        }
    }

    pub fn update_markers(&mut self, mesh: &MeshTag) {
        self.mesh.markers = mesh.markers.clone();
        self.mesh.palettes = mesh.palettes.clone();
        let mut by_idx = HashMap::new();
        for pm in &self.placed_markers {
            by_idx.insert(
                pm.marker_index,
                (pm.model_idx, pm.has_sprite, pm.local_bounds),
            );
        }
        self.placed_markers.clear();
        for (idx, marker) in mesh.markers.iter().enumerate() {
            let world_pos = m2_marker_world_pos(mesh, marker);
            let model_matrix = marker_model_matrix(marker, world_pos);
            let palette_tag = mesh.palette_for_marker(marker).map(|p| p.tag_id);
            let (model_idx, has_sprite, local_bounds) =
                by_idx.get(&idx).copied().unwrap_or((None, false, None));
            self.placed_markers.push(PlacedM2Marker {
                marker_index: idx,
                marker_id: marker.marker_id,
                marker_type: marker.marker_type,
                difficulty_flags: marker.difficulty_flags,
                invisible: (marker.flags & MARKER_FLAG_INVISIBLE) != 0,
                world_pos,
                model_matrix,
                palette_tag,
                local_bounds,
                model_idx,
                has_sprite,
            });
        }
        self.cached_marker_mode = None;
    }

    pub fn update_selection_overlay(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        selected_markers: &HashSet<usize>,
        axis_mode: AxisMode,
    ) {
        if selected_markers.is_empty() {
            self.selected_overlay_buf.upload(device, queue, &[]);
            return;
        }
        let inputs = self.marker_overlay_inputs(MarkerDisplayMode::BoundingBoxes);
        let lines = build_selected_markers_overlay(&inputs, selected_markers, axis_mode);
        self.selected_overlay_buf.upload(device, queue, &lines);
    }

    pub fn pick_marker(
        &self,
        editor_camera: &EditorCamera,
        cursor_px: [f32; 2],
        viewport_px: [f32; 2],
    ) -> Option<M2PickedMarker> {
        let w = viewport_px[0].round().max(1.0) as u32;
        let h = viewport_px[1].round().max(1.0) as u32;
        let (origin, dir) = editor_camera
            .to_camera()
            .screen_ray(cursor_px[0], cursor_px[1], w, h);
        let inputs = self.marker_overlay_inputs(MarkerDisplayMode::BoundingBoxes);
        let idx = pick_marker_ray(&inputs, origin, dir)?;
        let pm = self.placed_markers.get(idx)?;
        Some(M2PickedMarker {
            marker_index: pm.marker_index,
            marker_type: pm.marker_type,
            marker_id: pm.marker_id,
            world_pos: pm.world_pos,
            palette_tag: pm.palette_tag,
        })
    }

    pub fn marker_world_pos(&self, marker_index: usize) -> Option<[f32; 3]> {
        self.placed_markers.get(marker_index).map(|m| m.world_pos)
    }

    fn marker_overlay_inputs(&self, mode: MarkerDisplayMode) -> Vec<MarkerOverlayInput> {
        self.placed_markers
            .iter()
            .map(|m| {
                let has_model = match mode {
                    MarkerDisplayMode::SimpleModels | MarkerDisplayMode::ComplexModels => {
                        m.model_idx.is_some() || m.has_sprite
                    }
                    _ => false,
                };
                MarkerOverlayInput {
                    marker_type: m.marker_type,
                    difficulty_flags: m.difficulty_flags,
                    invisible: m.invisible,
                    world_pos: m.world_pos,
                    model_matrix: m.model_matrix,
                    local_bounds: m.local_bounds,
                    has_model,
                }
            })
            .collect()
    }

    fn ensure_marker_overlay(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mode: MarkerDisplayMode,
    ) {
        if self.cached_marker_mode == Some(mode) {
            return;
        }
        let inputs = self.marker_overlay_inputs(mode);
        let verts = build_marker_overlay_lines(&inputs, mode);
        self.marker_overlay_buf.upload(device, queue, &verts);
        self.cached_marker_mode = Some(mode);
    }

    fn ensure_grid_overlays(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        options: &ViewportDisplayOptions,
    ) {
        if options.show_terrain_type && self.terrain_type_dirty {
            let verts = build_terrain_type_triangles(&self.mesh);
            self.terrain_type_buf.upload(device, queue, &verts);
            self.terrain_type_dirty = false;
        }
        if options.show_render_grid && self.render_grid_dirty {
            let verts = build_grid_wireframe_lines(&self.mesh, GridOverlayKind::Render);
            self.render_grid_buf.upload(device, queue, &verts);
            self.render_grid_dirty = false;
        }
        if options.show_physics_grid && self.physics_grid_dirty {
            let verts = build_grid_wireframe_lines(&self.mesh, GridOverlayKind::Physics);
            self.physics_grid_buf.upload(device, queue, &verts);
            self.physics_grid_dirty = false;
        }
        if options.show_media_grid && self.media_grid_dirty {
            let verts = build_grid_wireframe_lines(&self.mesh, GridOverlayKind::Media);
            self.media_grid_buf.upload(device, queue, &verts);
            self.media_grid_dirty = false;
        }
    }

    fn resolved_point_lights(&self, cam_target: [f32; 3]) -> Vec<PointLight> {
        if !self.preset.dynamic_point_lights || self.sample_lights.is_empty() {
            return Vec::new();
        }
        let day_scale = if self.preset.lighting_enabled {
            self.preset.light_intensity
        } else {
            (self.preset.light_intensity * 0.55).max(0.1)
        };
        let mut ranked: Vec<(f32, PointLight)> = self
            .sample_lights
            .iter()
            .map(|(pl, is_fire)| {
                let dx = pl.pos[0] - cam_target[0];
                let dz = pl.pos[2] - cam_target[2];
                let score = (dx * dx + dz * dz).sqrt() - pl.pos[3];
                let mut scaled = *pl;
                let base_i = if *is_fire && !self.preset.lighting_enabled {
                    pl.color[3] * day_scale
                } else {
                    pl.color[3] * self.preset.light_intensity
                };
                scaled.color[3] = base_i;
                (score, scaled)
            })
            .collect();
        ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
        ranked
            .into_iter()
            .take(mandrake_render::MAX_LIGHTS)
            .map(|(_, pl)| pl)
            .collect()
    }

    fn build_scene_uniforms(
        &self,
        camera: &mandrake_view::camera::Camera,
        aspect: f32,
        width: u32,
        height: u32,
        time_sec: f32,
    ) -> SceneUniforms {
        let mut uniforms = SceneUniforms::from_camera(camera, aspect)
            .with_viewport(width, height)
            .with_sampling(TextureSampling::Linear);

        match self.preset.fog_mode {
            M2PresetFogMode::Off => {
                uniforms = uniforms.with_fog(&MeshFog::default());
            }
            M2PresetFogMode::Engine => {
                uniforms = uniforms.with_fog(&self.mesh.landscape_shading.fog);
            }
            M2PresetFogMode::HeightFog => {
                let mesh_fog = self.mesh.landscape_shading.fog;
                let color = if self.preset.fog_use_custom_color {
                    self.preset.fog_color
                } else {
                    let tc = mesh_fog.color.map(|v| f32::from(v) / 65535.0);
                    if mesh_fog.density() == 0.0 && tc == [0.0, 0.0, 0.0] {
                        FALLBACK_FOG_COLOR
                    } else {
                        tc
                    }
                };
                let falloff =
                    ((self.ground_high - self.ground_low) * self.preset.fog_falloff).max(0.01);
                let tau = -(1.0 - self.preset.fog_opacity.clamp(0.0, 0.999)).ln();
                let shape = [
                    tau / falloff,
                    self.ground_low + self.preset.fog_base,
                    1.0 / falloff,
                ];
                let motion = [
                    self.preset.fog_patch_size.max(0.1),
                    self.preset.fog_patchiness.clamp(0.0, 1.0),
                    self.preset.fog_speed * 0.93,
                    self.preset.fog_speed * 0.37,
                ];
                let edges = fog_patch_edges(self.preset.fog_coverage, self.preset.fog_softness);
                uniforms = uniforms.with_fog(&mesh_fog).with_height_fog(
                    color,
                    [shape[0], shape[1], shape[2], time_sec],
                    motion,
                    edges,
                );
            }
        }

        let lights = self.resolved_point_lights(camera.target);
        let effective_tint = self.preset.apply_night_brightness_tint();
        if self.preset.lighting_enabled {
            uniforms = uniforms.with_blended_lighting(effective_tint, 1.0, &lights);
        } else {
            let _ = effective_tint;
            uniforms = uniforms.with_blended_lighting([1.0, 1.0, 1.0], 0.0, &[]);
            if !lights.is_empty() {
                uniforms = uniforms.with_fire_bounce_lights(&lights);
            }
        }
        uniforms
    }

    fn sun_shadow_config(
        &self,
        camera: &mandrake_view::camera::Camera,
        aspect: f32,
    ) -> Option<SunShadowConfig> {
        if !self.preset.sun_enabled {
            return None;
        }
        if self.preset.sun_intensity <= 0.0 && self.preset.sun_shadow_strength <= 0.0 {
            return None;
        }
        let dir = light_from_angles(self.preset.sun_elevation, self.preset.sun_azimuth);
        let bounds = sun_shadow_bounds_for_camera(camera, aspect, dir);
        Some(SunShadowConfig {
            sun_dir: dir,
            sun_color: self.preset.sun_color,
            sun_intensity: self.preset.sun_intensity,
            sun_shadow_strength: self.preset.sun_shadow_strength,
            focus: bounds.focus,
            half_x: bounds.half_x,
            half_y: bounds.half_y,
            cam_right_xz: bounds.cam_right_xz,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color_srgb: &wgpu::TextureView,
        color_unorm: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        size: (u32, u32),
        editor_camera: &EditorCamera,
        options: &ViewportDisplayOptions,
        time_sec: f32,
    ) {
        let (width, height) = (size.0.max(1), size.1.max(1));
        let aspect = width as f32 / height as f32;
        let camera = editor_camera.to_camera();

        let uniforms = self.build_scene_uniforms(&camera, aspect, width, height, time_sec);
        self.terrain_renderer.update_uniforms(queue, &uniforms);

        if let Some(water) = self.water.as_mut() {
            let tick = (time_sec * 30.0).round() as i32;
            if tick != self.last_water_tick {
                water.update(queue, tick);
                self.last_water_tick = tick;
            }
            water.set_wind(queue, f64::from(time_sec), None);
        }

        self.ensure_marker_overlay(device, queue, options.marker_mode);
        self.ensure_grid_overlays(device, queue, options);

        let show_models = options.marker_mode.shows_models();
        let mut opaque_draws: Vec<(&wgpu::BindGroup, &ModelMesh)> = Vec::new();
        let mut opaque_bounds: Vec<([f32; 3], f32)> = Vec::new();
        if show_models {
            for draw in &self.placed_models {
                if !draw.invisible
                    && let Some(mesh) = self.model_meshes.get(draw.model_mesh_idx)
                {
                    opaque_draws.push((&draw.bind_group, mesh));
                    opaque_bounds.push(draw.bound_sphere);
                }
            }
        }

        if let Some(sun_cfg) = self.sun_shadow_config(&camera, aspect) {
            self.sun_shadow_map.render_myth2_tfl_with_bounds(
                Some(device),
                queue,
                encoder,
                &sun_cfg,
                &self.terrain_mesh,
                &opaque_draws,
                Some(&opaque_bounds),
                &self.billboard_renderer,
                &self.empty_billboard_atlas,
                None,
                0,
                &self.empty_billboard_buf,
                &[],
                0..0,
            );
        } else {
            self.sun_shadow_map.upload_disabled(queue);
        }

        let landscape_bg = if options.show_colormap {
            self.landscape_tex
                .as_ref()
                .map(|t| &t.bind_group)
                .or(Some(&self.untextured_tex.bind_group))
        } else {
            Some(&self.untextured_tex.bind_group)
        };

        let use_enhanced_water = options.show_water
            && self.preset.water_enabled
            && self
                .water
                .as_ref()
                .is_some_and(|w| w.lowered_buffer().is_some())
            && self.terrain_mesh.num_media_indices > 0;

        if use_enhanced_water {
            let water = self.water.as_ref().expect("checked");
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("M2 Water Bed Scene Pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: color_srgb,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(self.clear_color),
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: depth,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                water.render_bed(
                    &mut pass,
                    &self.terrain_renderer,
                    &self.terrain_mesh,
                    landscape_bg,
                );
            }
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("M2 Water Under Pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: color_unorm,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: depth,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                water.render_under(
                    &mut pass,
                    &self.terrain_renderer,
                    &self.terrain_mesh,
                    landscape_bg,
                );
            }
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("M2 Opaque Water/Models Pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: color_srgb,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: depth,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                water.render_dry(
                    &mut pass,
                    &self.terrain_renderer,
                    &self.terrain_mesh,
                    landscape_bg,
                );
                water.render_wet(
                    &mut pass,
                    &self.terrain_renderer,
                    &self.terrain_mesh,
                    landscape_bg,
                );
                water.render_surface_depth(
                    &mut pass,
                    &self.terrain_renderer,
                    &self.terrain_mesh,
                    landscape_bg,
                );
                if !opaque_draws.is_empty() {
                    self.model_renderer.render_opaque_batch(
                        Some(device),
                        &mut pass,
                        &self.terrain_renderer.uniform_bind_group,
                        &opaque_draws,
                    );
                }
            }
        } else {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("M2 Plain Terrain/Models Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_srgb,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(self.clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            self.terrain_renderer
                .render_terrain_media(&mut pass, &self.terrain_mesh, landscape_bg);
            self.terrain_renderer
                .render_terrain_dry(&mut pass, &self.terrain_mesh, landscape_bg);
            if !opaque_draws.is_empty() {
                self.model_renderer.render_opaque_batch(
                    Some(device),
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    &opaque_draws,
                );
            }
        }

        if self.preset.ao_quality.is_enabled() {
            let ao_cfg = GtaoConfig {
                quality: self.preset.ao_quality,
                radius: self.preset.ao_radius.clamp(AO_RADIUS_MIN, AO_RADIUS_MAX),
                strength: self
                    .preset
                    .ao_strength
                    .clamp(AO_STRENGTH_MIN, AO_STRENGTH_MAX),
                ..Default::default()
            };
            self.gtao.prepare(
                device,
                queue,
                depth,
                (width, height),
                Some(wgpu::TextureFormat::Rgba8UnormSrgb),
                &camera,
                ao_cfg,
            );
            if self.gtao.is_active() {
                self.gtao.encode(encoder, color_srgb);
            }
        } else {
            self.gtao.release_targets();
        }

        let has_sprites = show_models && self.sprites.is_some();
        let has_overlays = has_sprites
            || options.show_terrain_type
            || options.show_render_grid
            || options.show_physics_grid
            || options.show_media_grid
            || !self.marker_overlay_buf.is_empty()
            || !self.selected_overlay_buf.is_empty();

        if has_overlays {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("M2 Billboard & Overlay Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_unorm,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if has_sprites && let Some(sprites) = &self.sprites {
                for (shard, range) in &sprites.shard_runs {
                    self.billboard_renderer.render_range(
                        &mut pass,
                        Some(&self.terrain_renderer.uniform_bind_group),
                        Some(sprites.atlas.shard_bind_group(*shard)),
                        &sprites.instance_buffer,
                        range.clone(),
                    );
                }
            }
            if options.show_terrain_type {
                self.overlay_renderer.draw_triangles(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    &self.terrain_type_buf,
                );
            }
            if options.show_render_grid {
                self.overlay_renderer.draw_lines(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    &self.render_grid_buf,
                );
            }
            if options.show_physics_grid {
                self.overlay_renderer.draw_lines(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    &self.physics_grid_buf,
                );
            }
            if options.show_media_grid {
                self.overlay_renderer.draw_lines(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    &self.media_grid_buf,
                );
            }
            if !self.marker_overlay_buf.is_empty() {
                self.overlay_renderer.draw_lines(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    &self.marker_overlay_buf,
                );
            }
            if !self.selected_overlay_buf.is_empty() {
                self.overlay_renderer.draw_lines(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    &self.selected_overlay_buf,
                );
            }
        }
        let _ = &self.empty_translucent;
    }
}

fn resolve_bytes(
    catalog: Option<&M2Catalog>,
    project: &M2PluginProject,
    key: TagKey,
) -> Option<Vec<u8>> {
    if let Some(tag) = project.get_tag(key) {
        return Some(tag.data.clone());
    }
    catalog.and_then(|c| c.read_tag_data(key).ok().map(|(_, _, data)| data))
}

fn resolve_media_surface(
    catalog: Option<&M2Catalog>,
    project: &M2PluginProject,
    mesh: &MeshTag,
) -> Option<MediaSurface> {
    let key = TagKey::new(FourCC(*b"medi"), mesh.media_tag);
    if let Some(raw) = resolve_bytes(catalog, project, key)
        && MediaDefinition::from_bytes(mesh.media_tag, &raw).is_ok()
    {
        return Some(MediaSurface {
            mesh_flags: 0,
            wobble: MediaWobble::from_media_bytes(&raw),
        });
    }
    let has_media_cells = mesh.cells.iter().any(|c| (c.flags & 0x1800) != 0);
    has_media_cells.then(MediaSurface::default)
}

fn load_landscape(
    catalog: Option<&M2Catalog>,
    project: &M2PluginProject,
    mesh: &MeshTag,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    terrain_renderer: &TerrainRenderer,
) -> (
    Option<LandscapeTexels>,
    Option<Vec<u8>>,
    Option<LandscapeTexture>,
) {
    let key = TagKey::new(FourCC(*b".256"), mesh.landscape_tag);
    let Some(bytes) = resolve_bytes(catalog, project, key) else {
        return (None, None, None);
    };
    let Ok(tex) =
        TerrainTexture::from_dot256(&bytes, u32::from(mesh.submesh_w), u32::from(mesh.submesh_h))
    else {
        return (None, None, None);
    };
    let texels = LandscapeTexels::new(&tex, &mesh.landscape_shading);
    let rgba = texels.rgba(&[]);
    let gpu = terrain_renderer.create_landscape_texture(
        device,
        queue,
        texels.width,
        texels.height,
        &rgba,
    );
    (Some(texels), Some(rgba), Some(gpu))
}

#[allow(clippy::too_many_arguments)]
fn build_water_shading(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    terrain_renderer: &TerrainRenderer,
    billboard_renderer: &BillboardRenderer,
    mesh: &MeshTag,
    terrain_mesh: &TerrainMesh,
    surface: MediaSurface,
    texels: Option<&LandscapeTexels>,
    rgba: Option<&[u8]>,
    preset: &M2PresetState,
) -> mandrake_render::water::WaterShading {
    let mut settings = preset.water;
    if preset.sun_enabled && (preset.sun_intensity > 0.0 || preset.sun_shadow_strength > 0.0) {
        settings.light_direction =
            Some(light_from_angles(preset.sun_elevation, preset.sun_azimuth));
    }
    let mut water = mandrake_render::water::WaterShading::new(
        device,
        queue,
        terrain_renderer,
        mesh,
        1.0,
        surface,
        &settings,
        billboard_renderer.interface_format,
        billboard_renderer,
    );
    water.update_terrain(device, queue, mesh, terrain_mesh);
    if let (Some(texels), Some(rgba)) = (texels, rgba) {
        water.set_landscape(queue, mesh, texels, rgba);
    }
    water
}

struct MarkerCounts {
    model_markers: usize,
    unit_markers: usize,
    scenery_markers: usize,
    other_markers: usize,
    unit_sprites: usize,
    scenery_sprites: usize,
}

fn load_cached_collection<'a>(
    cache: &'a mut HashMap<FourCC, Option<CollectionTag>>,
    catalog: Option<&M2Catalog>,
    project: &M2PluginProject,
    coll_id: FourCC,
) -> Option<&'a CollectionTag> {
    cache
        .entry(coll_id)
        .or_insert_with(|| {
            resolve_bytes(catalog, project, TagKey::new(FourCC(*b".256"), coll_id))
                .and_then(|b| CollectionTag::from_bytes(&b).ok())
        })
        .as_ref()
}

#[allow(clippy::too_many_arguments)]
fn get_or_decode_sprite_slot(
    sprite_slot_cache: &mut HashMap<(FourCC, i16, i16), Option<usize>>,
    coll_cache: &mut HashMap<FourCC, Option<CollectionTag>>,
    catalog: Option<&M2Catalog>,
    project: &M2PluginProject,
    coll_id: FourCC,
    seq_idx: i16,
    obj_scale: i16,
    images: &mut Vec<image::RgbaImage>,
    offsets: &mut Vec<(i16, i16)>,
    world_sizes: &mut Vec<[f32; 2]>,
) -> Option<usize> {
    let key = (coll_id, seq_idx, obj_scale);
    if let Some(&cached) = sprite_slot_cache.get(&key) {
        return cached;
    }
    let slot = load_cached_collection(coll_cache, catalog, project, coll_id)
        .and_then(|coll| decode_sprite_frame(coll, seq_idx, obj_scale))
        .and_then(|decoded| {
            let img = image::RgbaImage::from_raw(decoded.width, decoded.height, decoded.rgba)?;
            let si = images.len();
            images.push(img);
            offsets.push((decoded.offset_x, decoded.offset_y));
            world_sizes.push(decoded.world_size);
            Some(si)
        });
    sprite_slot_cache.insert(key, slot);
    slot
}

#[allow(clippy::type_complexity)]
fn build_markers_and_assets(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    catalog: Option<&M2Catalog>,
    project: &M2PluginProject,
    mesh: &MeshTag,
    model_renderer: &ModelRenderer,
    billboard_renderer: &BillboardRenderer,
) -> (
    Vec<ModelMesh>,
    Vec<PlacedModelDraw>,
    Option<SpriteBillboards>,
    Vec<PlacedM2Marker>,
    Vec<(PointLight, bool)>,
    MarkerCounts,
) {
    let mut coll_cache: HashMap<FourCC, Option<CollectionTag>> = HashMap::new();

    let mut geom_cache: HashMap<(FourCC, usize), Option<(usize, M3LocalBounds)>> = HashMap::new();
    let mut model_meshes: Vec<ModelMesh> = Vec::new();
    let mut placed_models: Vec<PlacedModelDraw> = Vec::new();

    let mut images: Vec<image::RgbaImage> = Vec::new();
    let mut offsets: Vec<(i16, i16)> = Vec::new();
    let mut world_sizes: Vec<[f32; 2]> = Vec::new();
    let mut sprite_slot_cache: HashMap<(FourCC, i16, i16), Option<usize>> = HashMap::new();
    let mut pending_sprites: Vec<(usize, [f32; 3], bool)> = Vec::new();

    let mut placed_markers = Vec::with_capacity(mesh.markers.len());
    let mut sample_lights = Vec::new();
    let mut counts = MarkerCounts {
        model_markers: 0,
        unit_markers: 0,
        scenery_markers: 0,
        other_markers: 0,
        unit_sprites: 0,
        scenery_sprites: 0,
    };

    let mut unit_cache: HashMap<FourCC, Option<(FourCC, i16, i16)>> = HashMap::new();
    let mut scen_cache: HashMap<FourCC, Option<(FourCC, i16, bool)>> = HashMap::new();
    let mut proj_fire_cache: HashMap<FourCC, bool> = HashMap::new();

    for (idx, marker) in mesh.markers.iter().enumerate() {
        let palette = mesh.palette_for_marker(marker);
        let palette_tag = palette.map(|p| p.tag_id);
        let world_pos = m2_marker_world_pos(mesh, marker);
        let model_matrix = marker_model_matrix(marker, world_pos);
        let invisible = (marker.flags & MARKER_FLAG_INVISIBLE) != 0;

        let mut model_idx = None;
        let mut local_bounds = None;
        let mut has_sprite = false;

        match marker.marker_type {
            MarkerPaletteEntry::TYPE_MODEL | MarkerPaletteEntry::TYPE_MODEL_ANIM => {
                counts.model_markers += 1;
                if let Some(tag_id) = palette_tag {
                    let mode_tag =
                        resolve_bytes(catalog, project, TagKey::new(FourCC(*b"mode"), tag_id))
                            .and_then(|b| ModelTag::from_bytes(&b).ok());
                    let geom_id = mode_tag.as_ref().map_or(tag_id, |m| m.geometry_tag);
                    let perm_idx = mode_tag
                        .as_ref()
                        .map_or(0, |m| m.permutation_index(marker.model_permutation()));
                    let cached = *geom_cache.entry((geom_id, perm_idx)).or_insert_with(|| {
                        let gbytes = resolve_bytes(
                            catalog,
                            project,
                            TagKey::new(FourCC(*b"geom"), geom_id),
                        )?;
                        let geom = GeometryTag::from_bytes(&gbytes).ok()?;
                        let perm = mode_tag
                            .as_ref()
                            .and_then(|m| m.permutation(marker.model_permutation()))
                            .cloned();
                        let tex_id = resolve_core_collection(catalog, project, geom.texture_tag);
                        let built = if let Some(coll) =
                            load_cached_collection(&mut coll_cache, catalog, project, tex_id)
                        {
                            ModelMesh::from_geometry_with_collection(
                                device,
                                queue,
                                model_renderer,
                                &format!("{geom_id}#{perm_idx}"),
                                &geom,
                                coll,
                                perm.as_ref(),
                            )
                        } else {
                            ModelMesh::from_geometry(device, &format!("{geom_id}"), &geom, None)
                        };
                        let bounds = M3LocalBounds::from_vertices(&built.cpu_vertices)
                            .unwrap_or_else(|| default_marker_local_bounds(marker.marker_type));
                        let mi = model_meshes.len();
                        model_meshes.push(built);
                        Some((mi, bounds))
                    });
                    if let Some((mi, bounds)) = cached {
                        model_idx = Some(mi);
                        local_bounds = Some(bounds);
                        let tint = if invisible {
                            [0.75, 0.85, 1.0, 0.55]
                        } else {
                            [1.0, 1.0, 1.0, 1.0]
                        };
                        let (ubuf, bg) =
                            model_renderer.create_model_bind_group(device, &model_matrix, &tint);
                        let sphere = model_meshes[mi].world_bounding_sphere(&model_matrix);
                        placed_models.push(PlacedModelDraw {
                            model_mesh_idx: mi,
                            _uniform_buf: ubuf,
                            bind_group: bg,
                            bound_sphere: sphere,
                            invisible,
                        });
                    }
                }
            }
            MarkerPaletteEntry::TYPE_UNIT => {
                counts.unit_markers += 1;
                if let Some(unit_id) = palette_tag {
                    let info = *unit_cache.entry(unit_id).or_insert_with(|| {
                        let ubytes = resolve_bytes(
                            catalog,
                            project,
                            TagKey::new(FourCC(*b"unit"), unit_id),
                        )?;
                        let unit = UnitTag::from_unit_bytes(&ubytes).ok()?;
                        let mbytes = resolve_bytes(
                            catalog,
                            project,
                            TagKey::new(FourCC(*b"mons"), unit.monster_tag_id),
                        )?;
                        let mons = UnitTag::from_mons_bytes(&mbytes).ok()?;
                        let coll =
                            resolve_core_collection(catalog, project, mons.animation_collection);
                        let scale = mons
                            .object_tag
                            .and_then(|oid| {
                                resolve_bytes(catalog, project, TagKey::new(FourCC(*b"obje"), oid))
                                    .and_then(|ob| ObjectDefinition::from_bytes(oid, &ob).ok())
                            })
                            .map_or(256i16, |o| o.scale.clamp(64, 1024) as i16);
                        Some((coll, mons.standing_sequence, scale))
                    });
                    if let Some((coll_id, seq_idx, obj_scale)) = info
                        && let Some(si) = get_or_decode_sprite_slot(
                            &mut sprite_slot_cache,
                            &mut coll_cache,
                            catalog,
                            project,
                            coll_id,
                            seq_idx,
                            obj_scale,
                            &mut images,
                            &mut offsets,
                            &mut world_sizes,
                        )
                    {
                        has_sprite = true;
                        counts.unit_sprites += 1;
                        pending_sprites.push((si, world_pos, invisible));
                    }
                }
            }
            MarkerPaletteEntry::TYPE_SCENERY => {
                counts.scenery_markers += 1;
                if let Some(scen_id) = palette_tag {
                    let info = *scen_cache.entry(scen_id).or_insert_with(|| {
                        let sbytes = resolve_bytes(
                            catalog,
                            project,
                            TagKey::new(FourCC(*b"scen"), scen_id),
                        )?;
                        let scen = SceneryTag::from_bytes(&sbytes).ok()?;
                        let coll_id =
                            resolve_core_collection(catalog, project, scen.collection_tag);
                        let is_fire = scen.projectile_tag.is_some_and(|pid| {
                            *proj_fire_cache.entry(pid).or_insert_with(|| {
                                resolve_bytes(catalog, project, TagKey::new(FourCC(*b"proj"), pid))
                                    .and_then(|pb| ProjectileDefinition::from_bytes(pid, &pb).ok())
                                    .is_some_and(|p| p.flags & FLAMING_PROJECTILE_FLAG != 0)
                            })
                        });
                        Some((coll_id, scen.sequence_index, is_fire))
                    });
                    if let Some((coll_id, seq_idx, is_fire)) = info {
                        if is_fire {
                            sample_lights.push((
                                PointLight {
                                    pos: [world_pos[0], world_pos[1] + 0.75, world_pos[2], 12.0],
                                    color: [1.0, 0.56, 0.18, 1.0],
                                },
                                true,
                            ));
                        }
                        if let Some(si) = get_or_decode_sprite_slot(
                            &mut sprite_slot_cache,
                            &mut coll_cache,
                            catalog,
                            project,
                            coll_id,
                            seq_idx,
                            256,
                            &mut images,
                            &mut offsets,
                            &mut world_sizes,
                        ) {
                            has_sprite = true;
                            counts.scenery_sprites += 1;
                            pending_sprites.push((si, world_pos, invisible));
                        }
                    }
                }
            }
            _ => {
                counts.other_markers += 1;
                if let Some(proj_id) = palette_tag {
                    let is_fire = *proj_fire_cache.entry(proj_id).or_insert_with(|| {
                        resolve_bytes(catalog, project, TagKey::new(FourCC(*b"proj"), proj_id))
                            .and_then(|pb| ProjectileDefinition::from_bytes(proj_id, &pb).ok())
                            .is_some_and(|p| p.flags & FLAMING_PROJECTILE_FLAG != 0)
                    });
                    if is_fire {
                        sample_lights.push((
                            PointLight {
                                pos: [world_pos[0], world_pos[1] + 0.5, world_pos[2], 10.0],
                                color: [1.0, 0.62, 0.25, 0.9],
                            },
                            true,
                        ));
                    }
                }
            }
        }

        placed_markers.push(PlacedM2Marker {
            marker_index: idx,
            marker_id: marker.marker_id,
            marker_type: marker.marker_type,
            difficulty_flags: marker.difficulty_flags,
            invisible,
            world_pos,
            model_matrix,
            palette_tag,
            local_bounds,
            model_idx,
            has_sprite,
        });
    }

    let sprites = if !images.is_empty() && !pending_sprites.is_empty() {
        let atlas = create_atlas_from_images_with_offsets(
            device,
            queue,
            &billboard_renderer.texture_bind_group_layout,
            &images,
            &offsets,
        );
        let mut instances = Vec::with_capacity(pending_sprites.len());
        for (slot, pos, invisible) in pending_sprites {
            if let Some(mut inst) =
                atlas.create_instance_with_world_size(slot, pos, world_sizes[slot], false)
            {
                if invisible {
                    inst.tint = [0.75, 0.85, 1.0, 0.55];
                }
                instances.push(inst);
            }
        }
        let shard_runs = group_atlas_shard_runs(&instances);
        let instance_buffer = BillboardRenderer::create_instance_buffer(device, &instances);
        Some(SpriteBillboards {
            atlas,
            instance_buffer,
            shard_runs,
        })
    } else {
        None
    };

    (
        model_meshes,
        placed_models,
        sprites,
        placed_markers,
        sample_lights,
        counts,
    )
}

fn resolve_core_collection(
    catalog: Option<&M2Catalog>,
    project: &M2PluginProject,
    core_or_coll: FourCC,
) -> FourCC {
    if let Some(core_bytes) = resolve_bytes(
        catalog,
        project,
        TagKey::new(FourCC(*b"core"), core_or_coll),
    ) && core_bytes.len() >= 4
        && core_bytes[..4]
            .iter()
            .all(|b| b.is_ascii_graphic() || *b == b' ')
        && core_bytes[..4] != [0xff; 4]
    {
        return FourCC([core_bytes[0], core_bytes[1], core_bytes[2], core_bytes[3]]);
    }
    core_or_coll
}

fn decode_sprite_frame(
    coll: &CollectionTag,
    seq_hint: i16,
    object_scale: i16,
) -> Option<DecodedSprite> {
    let seq_idx = usize::try_from(seq_hint)
        .ok()
        .filter(|&i| i < coll.sequences.len() && coll.sequences[i].frames_per_view > 0)
        .or_else(|| {
            coll.sequences
                .iter()
                .position(|s| s.num_views > 0 && s.frames_per_view > 0)
        })?;
    let seq = coll.sequence(seq_idx)?;
    let num_views = usize::from(seq.num_views.max(1));
    let num_frames = usize::from(seq.frames_per_view.max(1));

    let mut picked = None;
    'search: for view in 0..num_views {
        for frame_i in 0..num_frames {
            if !coll.has_bitmap(seq_idx, view, frame_i) {
                continue;
            }
            if let Some(f) = coll.sequence_frame(seq_idx, view, frame_i)
                && f.width > 0
                && f.height > 0
            {
                picked = Some(f);
                break 'search;
            }
        }
    }
    let frame = picked?;

    let tiled = (frame.flags & BITMAP_FLAG_RLE) == 0
        && frame.width.is_power_of_two()
        && frame.height.is_power_of_two();
    let keeps_color_alpha = (frame.flags & BITMAP_FLAG_COLOR_ALPHA) != 0 && !tiled;
    let rgba = if !keeps_color_alpha {
        if !frame.wide_pixels.is_empty() {
            frame.to_rgba_wide(&coll.palette)
        } else {
            let mut out = frame.to_rgba(&coll.palette);
            if (frame.flags & BITMAP_FLAG_KEYED_OR_RLE) == 0 {
                for (px, &idx) in out
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(frame.pixels.iter())
                {
                    if idx == 0 {
                        *px = [0; 4];
                    }
                }
            }
            out
        }
    } else {
        let mut out = frame.to_rgba_color_alpha(&coll.palette, &coll.color_table);
        for px in out.as_chunks_mut::<4>().0 {
            let scale = u32::from(px[3]) + 1;
            for c in &mut px[..3] {
                *c = ((u32::from(*c) * scale) >> 8) as u8;
            }
        }
        out
    };

    let units_per_px = seq.bounds.world_units_per_pixel_fixed();
    let scale = f32::from(object_scale) / 256.0;
    let world_size = if units_per_px > 0 {
        let per_px = units_per_px as f32 / 65536.0 * scale / WORLD_UNITS_PER_CELL;
        [
            (f32::from(frame.width) * per_px).clamp(0.15, 6.0),
            (f32::from(frame.height) * per_px).clamp(0.15, 6.0),
        ]
    } else {
        let (w, h) = frame.world_size(coll.pixels_to_world);
        [(w * scale).clamp(0.15, 6.0), (h * scale).clamp(0.15, 6.0)]
    };

    Some(DecodedSprite {
        width: u32::from(frame.width),
        height: u32::from(frame.height),
        rgba,
        offset_x: frame.offset_x,
        offset_y: frame.offset_y,
        world_size,
    })
}

fn group_atlas_shard_runs(instances: &[BillboardInstance]) -> Vec<(u32, std::ops::Range<u32>)> {
    let mut runs: Vec<(u32, std::ops::Range<u32>)> = Vec::new();
    for (idx, inst) in instances.iter().enumerate() {
        let shard = inst.atlas_shard();
        let i = idx as u32;
        if let Some((last_shard, last_range)) = runs.last_mut()
            && *last_shard == shard
            && last_range.end == i
        {
            last_range.end = i + 1;
        } else {
            runs.push((shard, i..i + 1));
        }
    }
    runs
}

fn m2_marker_world_pos(mesh: &MeshTag, marker: &MarkerEntry) -> [f32; 3] {
    let (wx, wy, wz) = mesh.marker_world_position(marker, 1.0);
    if matches!(
        marker.marker_type,
        MarkerPaletteEntry::TYPE_MODEL | MarkerPaletteEntry::TYPE_MODEL_ANIM
    ) {
        [wx, marker.z as f32 / WORLD_UNITS_PER_CELL, wz]
    } else {
        [wx, wy, wz]
    }
}

fn marker_model_matrix(marker: &MarkerEntry, world_pos: [f32; 3]) -> [[f32; 4]; 4] {
    let m = model_world_matrix(marker.yaw as u16, marker.pitch as u16);
    port_model_matrix(&m, world_pos)
}

fn ground_range(mesh: &MeshTag) -> (f32, f32) {
    let mut heights: Vec<f32> = mesh
        .cells
        .iter()
        .map(|c| {
            let h = if c.flags & 0x1800 != 0 {
                c.media_height
            } else {
                c.physical_height
            };
            f32::from(h) / WORLD_UNITS_PER_CELL
        })
        .collect();
    heights.sort_by(f32::total_cmp);
    let low = heights.first().copied().unwrap_or(0.0);
    let high = heights
        .get(heights.len() * 95 / 100)
        .copied()
        .unwrap_or(low);
    (low, high)
}

fn fog_patch_edges(coverage: f32, softness: f32) -> [f32; 4] {
    let at = (1.0 - coverage.clamp(0.0, 1.0)) * 20.0;
    let i = (at.floor() as usize).min(19);
    let t = at - i as f32;
    let middle = NOISE_QUANTILES[i] + (NOISE_QUANTILES[i + 1] - NOISE_QUANTILES[i]) * t;
    let half = softness.clamp(0.01, 1.0) * 0.5;
    [middle - half, 1.0 / (2.0 * half), 0.0, 0.0]
}
