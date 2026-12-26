mod grsp;
mod m2_sprites;
mod markers;
mod render;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use mandrake_common::FourCC;
use mandrake_m3_render::{
    M3DetailRenderer, M3InstanceBuffer, M3ModelRenderer, M3ShadowMapRenderer, M3StaticSkmd,
    M3WaterRenderer, load_m3_mesh_envmap_rgba, tag_data,
};
use mandrake_render::{
    BillboardRenderer, LandscapeTexture, PointLight, RenderPipelineConfig, TerrainMesh,
    TerrainRenderer,
};
use mandrake_tag::TagArchive;
use mandrake_tag::m3::{
    GlliTag, LoliTag, M3_MARKER_TYPE_LOCAL_PROJ_GROUP, M3_MARKER_TYPE_PROJECTILE, M3EditableMesh,
    M3MeshTag, TxstTag, m3_ballistic_plugin,
};
use mandrake_tag::media::MediaDefinition;
use mandrake_tag::mesh::{MarkerPaletteEntry, MeshFog};
use mandrake_view::landscape::PixelRect;
use mandrake_view::m3::{
    M3GlobalLight, M3LocalLightParams, M3WaterParams, M3WaterTexture, build_m3_detail_map,
    build_m3_landscape_rgba, build_m3_terrain_lightmap_rgba, extract_m3_water_textures,
    m3_mat4_mul,
};
use mandrake_view::media::{MediaSurface, MediaWobble};
use tracing::warn;

use crate::m2_target::Myth2TargetContext;
use crate::mesh_edit::AxisMode;
use crate::overlays::{
    BrushCursorOverlay, GridOverlayKind, MarkerDisplayMode, MarkerOverlayInput, OverlayGpuRenderer,
    OverlayMeshBuffer, build_brush_cursor_lines, build_grid_wireframe_lines,
    build_selected_cells_overlay, build_selected_markers_overlay, build_terrain_type_triangles,
};

use self::grsp::BallisticGrsp;
use self::m2_sprites::M2UnitBillboards;
use self::markers::{
    PlacedEditorMarker, collect_editor_markers, collect_local_lights_from_markers,
    marker_world_transform,
};
use self::render::BatchSpec;

pub(super) const MARKER_FLAG_INVISIBLE: u32 = 0x0001;
pub(super) const SCENERY_FLAG_RANDOM_FACING: u32 = 0x0002;
pub(super) const MAX_EDITOR_GRSP_INSTANCES: usize = 24_000;

pub const BALLISTIC_SKMD_SOUND: FourCC = FourCC(*b"soso");
pub const BALLISTIC_SKMD_OBSERVER: FourCC = FourCC(*b"obse");
pub const BALLISTIC_SKMD_PROJECTILE: FourCC = FourCC(*b"topm");
pub const BALLISTIC_SKMD_LPGR: FourCC = FourCC(*b"tolm");

pub fn resolve_helper_skmd_id(marker_type: i16) -> Option<FourCC> {
    match marker_type {
        MarkerPaletteEntry::TYPE_SOUND => Some(BALLISTIC_SKMD_SOUND),
        MarkerPaletteEntry::TYPE_OBSERVER => Some(BALLISTIC_SKMD_OBSERVER),
        M3_MARKER_TYPE_PROJECTILE => Some(BALLISTIC_SKMD_PROJECTILE),
        M3_MARKER_TYPE_LOCAL_PROJ_GROUP => Some(BALLISTIC_SKMD_LPGR),
        _ => None,
    }
}

pub fn load_ballistic_helper_archive(game_dir: &Path) -> Option<TagArchive> {
    let info = m3_ballistic_plugin(game_dir)?;
    let vfs = mandrake_common::game_vfs();
    TagArchive::open_lazy(vfs, &info.path.to_string_lossy()).ok()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SceneStats {
    pub cell_width: u16,
    pub cell_height: u16,
    pub total_markers: usize,
    pub unit_markers: usize,
    pub scenery_markers: usize,
    pub other_markers: usize,
    pub local_lights: usize,
    pub grsp_instances: usize,
    pub m2_unit_sprites: usize,
    pub has_water: bool,
    pub has_colormap: bool,
    pub ballistic_helpers_loaded: bool,
}

pub struct BallisticMeshScene {
    mesh: M3MeshTag,
    light: M3GlobalLight,
    fog: MeshFog,
    clear_color: wgpu::Color,
    overlay_config: RenderPipelineConfig,
    medi_surface: Option<MediaSurface>,
    water_assets: Option<(M3WaterParams, [Option<M3WaterTexture>; 4])>,
    terrain_renderer: TerrainRenderer,
    detail_renderer: M3DetailRenderer,
    untextured_detail_renderer: M3DetailRenderer,
    model_renderer: M3ModelRenderer,
    shadow_map: M3ShadowMapRenderer,
    water: Option<M3WaterRenderer>,
    billboard_renderer: BillboardRenderer,
    grsp: Option<BallisticGrsp>,
    m2_target_mode: bool,
    m2_unit_billboards: Option<M2UnitBillboards>,
    overlay_renderer: OverlayGpuRenderer,
    terrain_mesh: TerrainMesh,
    lowered_terrain_vb: Option<wgpu::Buffer>,
    landscape_tex: Option<LandscapeTexture>,
    untextured_tex: LandscapeTexture,
    skmd_cache: Vec<M3StaticSkmd>,
    placed_markers: Vec<PlacedEditorMarker>,
    local_lights: Vec<PointLight>,
    opaque_instance_buffer: M3InstanceBuffer,
    translucent_instance_buffer: M3InstanceBuffer,
    opaque_specs: Vec<BatchSpec>,
    translucent_specs: Vec<BatchSpec>,
    marker_revision: u64,
    cached_instance_key: Option<(u64, MarkerDisplayMode, bool)>,
    instance_upload_count: u64,
    skmd_rebuild_count: u64,
    render_grid_buf: OverlayMeshBuffer,
    physics_grid_buf: OverlayMeshBuffer,
    media_grid_buf: OverlayMeshBuffer,
    terrain_type_buf: OverlayMeshBuffer,
    render_grid_dirty: bool,
    physics_grid_dirty: bool,
    media_grid_dirty: bool,
    terrain_type_dirty: bool,
    grid_overlay_upload_count: u64,
    marker_overlay_buf: OverlayMeshBuffer,
    editor_overlay_tris_buf: OverlayMeshBuffer,
    editor_overlay_lines_buf: OverlayMeshBuffer,
    cached_marker_mode: Option<MarkerDisplayMode>,
    stats: SceneStats,
}

impl BallisticMeshScene {
    pub fn build(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        archive: &TagArchive,
        mut mesh: M3MeshTag,
        mesh_id: FourCC,
        ballistic_helper: Option<&TagArchive>,
    ) -> Self {
        mesh.mesh.mesh_id = mesh_id;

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

        let light = mesh
            .global_lighting_tag
            .and_then(|id| tag_data(archive, b"glli", id))
            .and_then(|d| GlliTag::from_bytes(&d).ok())
            .map(|g| M3GlobalLight::from_glli(&g))
            .unwrap_or_default();

        let terrain_renderer = TerrainRenderer::new(device, queue, &scene_config);
        let mut model_renderer = M3ModelRenderer::new(
            device,
            queue,
            &terrain_renderer.uniform_bind_group_layout,
            &scene_config,
        );
        let billboard_renderer = BillboardRenderer::new(device, queue, &overlay_config);
        let overlay_renderer = OverlayGpuRenderer::new(
            device,
            &terrain_renderer.uniform_bind_group_layout,
            wgpu::TextureFormat::Rgba8Unorm,
            Some(wgpu::TextureFormat::Depth32Float),
        );

        let medi_def = mesh.media_tag.and_then(|id| {
            let raw = tag_data(archive, b"medi", id)?;
            let def = MediaDefinition::from_bytes(id, &raw).ok()?;
            let surface = MediaSurface {
                mesh_flags: 0,
                wobble: MediaWobble::from_media_bytes(&raw),
            };
            let water_params = M3WaterParams::from_medi_bytes(&raw).unwrap_or_default();
            Some((def, surface, water_params))
        });

        let medi_surface = medi_def.as_ref().map(|(_, s, _)| *s);
        let water_assets = medi_def.as_ref().and_then(|(def, _, water_params)| {
            let txst_id = def.collection_reference?;
            let data = tag_data(archive, b"txst", txst_id)?;
            let txst = TxstTag::from_bytes(&data).ok()?;
            let textures = extract_m3_water_textures(&txst);
            textures[0].as_ref()?;
            Some((*water_params, textures))
        });

        let terrain_mesh = TerrainMesh::from_mesh_tag(device, &mesh.mesh, 1.0, medi_surface, None);

        let water = if terrain_mesh.num_media_indices > 0 {
            water_assets.as_ref().map(|(water_params, textures)| {
                M3WaterRenderer::new(
                    device,
                    queue,
                    &terrain_renderer.uniform_bind_group_layout,
                    &overlay_config,
                    &mesh.mesh,
                    &light,
                    water_params,
                    textures,
                )
            })
        } else {
            None
        };

        let lowered_terrain_vb =
            if water.is_some() || M3WaterRenderer::mesh_has_render_height_offsets(&mesh.mesh) {
                Some(M3WaterRenderer::create_lowered_terrain_buffer(
                    device,
                    &terrain_mesh,
                    &mesh.mesh,
                ))
            } else {
                None
            };

        let terrain_txst = mesh
            .terrain_txst
            .and_then(|id| tag_data(archive, b"txst", id))
            .and_then(|d| TxstTag::from_bytes(&d).ok());
        let landscape_rgba = terrain_txst
            .as_ref()
            .and_then(|txst| build_m3_landscape_rgba(&mesh.mesh, txst, None));
        let landscape_tex = landscape_rgba.as_ref().map(|(w, h, rgba)| {
            terrain_renderer.create_landscape_texture(device, queue, *w, *h, rgba)
        });
        if mesh.terrain_txst.is_some() && landscape_tex.is_none() {
            warn!(
                "Ballistic viewport: failed to decode terrain txst {:?}",
                mesh.terrain_txst
            );
        }
        let untextured_tex =
            terrain_renderer.create_landscape_texture(device, queue, 1, 1, &[214, 214, 218, 255]);

        let detail_data = terrain_txst.as_ref().and_then(|t_txst| {
            let detail_id = mesh.detail_txst?;
            let d_bytes = tag_data(archive, b"txst", detail_id)?;
            let d_txst = TxstTag::from_bytes(&d_bytes).ok()?;
            build_m3_detail_map(&mesh.mesh, t_txst, &d_txst)
        });
        let (lm_w, lm_h, lm_rgba) = build_m3_terrain_lightmap_rgba(&mesh.mesh, &light);
        let detail_renderer = M3DetailRenderer::new(
            device,
            queue,
            &terrain_renderer,
            detail_data.as_ref(),
            (lm_w, lm_h, &lm_rgba),
        );
        let untextured_detail_renderer = M3DetailRenderer::new(
            device,
            queue,
            &terrain_renderer,
            None,
            (lm_w, lm_h, &lm_rgba),
        );

        model_renderer.update_light(queue, &light);
        if let Some((ew, eh, ergba)) = load_m3_mesh_envmap_rgba(archive, mesh_id) {
            model_renderer.set_envmap(device, queue, ew, eh, &ergba);
        }

        let shadow_map = M3ShadowMapRenderer::new(
            device,
            &terrain_renderer.uniform_bind_group_layout,
            &model_renderer,
            &scene_config,
        );

        let grsp = BallisticGrsp::build(archive, &mesh, device, queue, &billboard_renderer);

        let (
            skmd_cache,
            placed_markers,
            local_lights,
            unit_markers,
            scenery_markers,
            other_markers,
            ballistic_helpers_loaded,
        ) = collect_editor_markers(
            archive,
            ballistic_helper,
            &mesh,
            device,
            queue,
            &model_renderer,
        );

        let render_grid_buf = OverlayMeshBuffer::new(device, "Ballistic Render Grid Buffer");
        let physics_grid_buf = OverlayMeshBuffer::new(device, "Ballistic Physics Grid Buffer");
        let media_grid_buf = OverlayMeshBuffer::new(device, "Ballistic Media Grid Buffer");
        let terrain_type_buf =
            OverlayMeshBuffer::new(device, "Ballistic Terrain Type Overlay Buffer");
        let marker_overlay_buf = OverlayMeshBuffer::new(device, "Ballistic Marker Overlay Buffer");
        let editor_overlay_tris_buf =
            OverlayMeshBuffer::new(device, "Ballistic Editor Overlay Triangles");
        let editor_overlay_lines_buf =
            OverlayMeshBuffer::new(device, "Ballistic Editor Overlay Lines");

        let clear_color = wgpu::Color {
            r: f64::from(light.shadow_color[0].max(0.08)),
            g: f64::from(light.shadow_color[1].max(0.09)),
            b: f64::from(light.shadow_color[2].max(0.11)),
            a: 1.0,
        };

        let stats = SceneStats {
            cell_width: mesh.mesh.cell_width,
            cell_height: mesh.mesh.cell_height,
            total_markers: placed_markers.len(),
            unit_markers,
            scenery_markers,
            other_markers,
            local_lights: local_lights.len(),
            grsp_instances: grsp.as_ref().map_or(0, |g| g.instance_count as usize),
            m2_unit_sprites: 0,
            has_water: water.is_some(),
            has_colormap: landscape_tex.is_some(),
            ballistic_helpers_loaded,
        };
        let fog = mesh.mesh.landscape_shading.fog;

        Self {
            mesh,
            light,
            fog,
            clear_color,
            overlay_config,
            medi_surface,
            water_assets,
            terrain_renderer,
            detail_renderer,
            untextured_detail_renderer,
            model_renderer,
            shadow_map,
            water,
            billboard_renderer,
            grsp,
            m2_target_mode: false,
            m2_unit_billboards: None,
            overlay_renderer,
            terrain_mesh,
            lowered_terrain_vb,
            landscape_tex,
            untextured_tex,
            skmd_cache,
            placed_markers,
            local_lights,
            opaque_instance_buffer: M3InstanceBuffer::new(
                device,
                256,
                "Ballistic Opaque Model Instances",
            ),
            translucent_instance_buffer: M3InstanceBuffer::new(
                device,
                64,
                "Ballistic Translucent Model Instances",
            ),
            opaque_specs: Vec::new(),
            translucent_specs: Vec::new(),
            marker_revision: 1,
            cached_instance_key: None,
            instance_upload_count: 0,
            skmd_rebuild_count: 0,
            render_grid_buf,
            physics_grid_buf,
            media_grid_buf,
            terrain_type_buf,
            render_grid_dirty: true,
            physics_grid_dirty: true,
            media_grid_dirty: true,
            terrain_type_dirty: true,
            grid_overlay_upload_count: 0,
            marker_overlay_buf,
            editor_overlay_tris_buf,
            editor_overlay_lines_buf,
            cached_marker_mode: None,
            stats,
        }
    }

    pub fn mesh(&self) -> &M3MeshTag {
        &self.mesh
    }

    pub fn light(&self) -> M3GlobalLight {
        self.light
    }

    pub fn landscape_dimensions(&self) -> Option<(u32, u32)> {
        self.landscape_tex
            .as_ref()
            .map(|t| (t.texture.width(), t.texture.height()))
    }

    pub fn stats(&self) -> SceneStats {
        self.stats
    }

    pub fn skmd_cache_len(&self) -> usize {
        self.skmd_cache.len()
    }

    pub fn skmd_rebuild_count(&self) -> u64 {
        self.skmd_rebuild_count
    }

    pub fn instance_upload_count(&self) -> u64 {
        self.instance_upload_count
    }

    pub fn grid_overlay_upload_count(&self) -> u64 {
        self.grid_overlay_upload_count
    }

    pub fn marker_revision(&self) -> u64 {
        self.marker_revision
    }

    pub fn half_extents(&self) -> (f32, f32) {
        (
            f32::from(self.mesh.mesh.cell_width) * 0.5,
            f32::from(self.mesh.mesh.cell_height) * 0.5,
        )
    }

    pub fn terrain_height_at(&self, world_x: f32, world_z: f32) -> f32 {
        let (half_w, half_d) = self.half_extents();
        self.mesh
            .mesh
            .terrain_height_at(half_w - world_x, world_z + half_d)
    }

    fn mark_grid_overlays_dirty(&mut self) {
        self.render_grid_dirty = true;
        self.physics_grid_dirty = true;
        self.media_grid_dirty = true;
        self.terrain_type_dirty = true;
    }

    pub fn rebuild_grid_overlays(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.render_grid_buf.upload(
            device,
            queue,
            &build_grid_wireframe_lines(&self.mesh.mesh, GridOverlayKind::Render),
        );
        self.physics_grid_buf.upload(
            device,
            queue,
            &build_grid_wireframe_lines(&self.mesh.mesh, GridOverlayKind::Physics),
        );
        self.media_grid_buf.upload(
            device,
            queue,
            &build_grid_wireframe_lines(&self.mesh.mesh, GridOverlayKind::Media),
        );
        self.terrain_type_buf.upload(
            device,
            queue,
            &build_terrain_type_triangles(&self.mesh.mesh),
        );
        self.render_grid_dirty = false;
        self.physics_grid_dirty = false;
        self.media_grid_dirty = false;
        self.terrain_type_dirty = false;
        self.grid_overlay_upload_count += 4;
    }

    pub fn placed_marker_overlays(&self) -> Vec<MarkerOverlayInput> {
        self.placed_markers
            .iter()
            .map(|m| MarkerOverlayInput {
                marker_type: m.marker_type,
                difficulty_flags: m.difficulty_flags,
                invisible: m.invisible,
                world_pos: m.world_pos,
                model_matrix: m.model_matrix,
                local_bounds: m.local_bounds,
                has_model: m.skmd_idx.is_some(),
            })
            .collect()
    }

    pub fn sync_terrain_and_water(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        editable: &M3EditableMesh,
        rebuild_water: bool,
    ) {
        self.mesh.mesh.cells = editable.mesh.cells.clone();
        self.terrain_mesh =
            TerrainMesh::from_mesh_tag(device, &self.mesh.mesh, 1.0, self.medi_surface, None);
        if rebuild_water {
            self.water = if self.terrain_mesh.num_media_indices > 0 {
                self.water_assets.as_ref().map(|(water_params, textures)| {
                    M3WaterRenderer::new(
                        device,
                        queue,
                        &self.terrain_renderer.uniform_bind_group_layout,
                        &self.overlay_config,
                        &self.mesh.mesh,
                        &self.light,
                        water_params,
                        textures,
                    )
                })
            } else {
                None
            };
            self.stats.has_water = self.water.is_some();
        }
        self.lowered_terrain_vb = if self.water.is_some()
            || M3WaterRenderer::mesh_has_render_height_offsets(&self.mesh.mesh)
        {
            Some(M3WaterRenderer::create_lowered_terrain_buffer(
                device,
                &self.terrain_mesh,
                &self.mesh.mesh,
            ))
        } else {
            None
        };
        let (lm_w, lm_h, lm_rgba) = build_m3_terrain_lightmap_rgba(&self.mesh.mesh, &self.light);
        self.detail_renderer
            .update_lightmap(device, queue, lm_w, lm_h, &lm_rgba);
        self.untextured_detail_renderer
            .update_lightmap(device, queue, lm_w, lm_h, &lm_rgba);
        self.mark_grid_overlays_dirty();
    }

    fn can_update_markers_in_place(&self, editable: &M3EditableMesh) -> bool {
        if self.placed_markers.len() != editable.mesh.markers.len()
            || self.mesh.mesh.markers.len() != editable.mesh.markers.len()
            || self.mesh.mesh.palettes != editable.mesh.palettes
        {
            return false;
        }
        self.mesh
            .mesh
            .markers
            .iter()
            .zip(&editable.mesh.markers)
            .all(|(old, new)| {
                old.marker_type == new.marker_type && old.palette_index == new.palette_index
            })
    }

    pub fn update_marker_transforms(&mut self, editable: &M3EditableMesh) -> bool {
        if !self.can_update_markers_in_place(editable) {
            return false;
        }
        let (half_w, half_d) = self.half_extents();
        self.mesh.mesh.markers = editable.mesh.markers.clone();
        self.mesh.mesh.marker_count = self.mesh.mesh.markers.len() as u32;

        for (placed, marker) in self
            .placed_markers
            .iter_mut()
            .zip(self.mesh.mesh.markers.iter())
        {
            placed.difficulty_flags = marker.difficulty_flags;
            placed.invisible = (marker.flags & MARKER_FLAG_INVISIBLE) != 0;
            let (world_pos, model_matrix) = marker_world_transform(
                marker,
                half_w,
                half_d,
                placed.obj_scale,
                placed.uses_pitch,
                placed.roll_source,
            );
            placed.world_pos = world_pos;
            placed.model_matrix = model_matrix;
            for att in &mut placed.attachments {
                att.world_matrix = m3_mat4_mul(model_matrix, att.local_bone_yup);
            }
        }

        self.local_lights = collect_local_lights_from_markers(&self.placed_markers);
        self.stats.local_lights = self.local_lights.len();
        self.cached_marker_mode = None;
        self.marker_revision = self.marker_revision.wrapping_add(1);
        true
    }

    pub fn sync_markers(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        archive: &TagArchive,
        ballistic_helper: Option<&TagArchive>,
        editable: &M3EditableMesh,
    ) {
        self.mesh.mesh.palettes = editable.mesh.palettes.clone();
        self.mesh.mesh.palette_count = self.mesh.mesh.palettes.len() as u32;
        self.mesh.mesh.markers = editable.mesh.markers.clone();
        self.mesh.mesh.marker_count = self.mesh.mesh.markers.len() as u32;
        self.refresh_markers(device, queue, archive, ballistic_helper);
    }

    pub fn refresh_markers(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        archive: &TagArchive,
        ballistic_helper: Option<&TagArchive>,
    ) {
        let (
            skmd_cache,
            placed_markers,
            local_lights,
            unit_markers,
            scenery_markers,
            other_markers,
            ballistic_helpers_loaded,
        ) = collect_editor_markers(
            archive,
            ballistic_helper,
            &self.mesh,
            device,
            queue,
            &self.model_renderer,
        );
        self.skmd_cache = skmd_cache;
        self.skmd_rebuild_count += 1;
        self.placed_markers = placed_markers;
        self.local_lights = local_lights;
        self.cached_marker_mode = None;
        self.marker_revision = self.marker_revision.wrapping_add(1);
        self.stats.total_markers = self.placed_markers.len();
        self.stats.unit_markers = unit_markers;
        self.stats.scenery_markers = scenery_markers;
        self.stats.other_markers = other_markers;
        self.stats.local_lights = self.local_lights.len();
        self.stats.ballistic_helpers_loaded = ballistic_helpers_loaded;
    }

    pub fn write_landscape_region(
        &self,
        queue: &wgpu::Queue,
        rect: PixelRect,
        rgba: &[u8],
    ) -> bool {
        if rect.width == 0 || rect.height == 0 {
            return false;
        }
        let Some(tex) = self.landscape_tex.as_ref() else {
            return false;
        };
        let tex_w = tex.texture.width();
        let tex_h = tex.texture.height();
        let in_bounds = rect.x.checked_add(rect.width).is_some_and(|x1| x1 <= tex_w)
            && rect
                .y
                .checked_add(rect.height)
                .is_some_and(|y1| y1 <= tex_h);
        if !in_bounds
            || mandrake_render::checked_rgba_len(rect.width, rect.height) != Some(rgba.len())
        {
            tracing::warn!(
                "Skipping misaligned landscape region write ({},{} {}x{}, {} B) for {}x{} texture",
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                rgba.len(),
                tex_w,
                tex_h,
            );
            return false;
        }
        tex.write_region(queue, rect, rgba);
        true
    }

    pub fn replace_landscape_rgba(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) {
        if width == 0
            || height == 0
            || mandrake_render::checked_rgba_len(width, height) != Some(rgba.len())
        {
            return;
        }
        if let Some(tex) = self.landscape_tex.as_ref()
            && tex.texture.width() == width
            && tex.texture.height() == height
        {
            tex.write_region(
                queue,
                PixelRect {
                    x: 0,
                    y: 0,
                    width,
                    height,
                },
                rgba,
            );
        } else {
            self.landscape_tex = Some(
                self.terrain_renderer
                    .create_landscape_texture(device, queue, width, height, rgba),
            );
        }
        self.stats.has_colormap = self.landscape_tex.is_some();
    }

    pub fn sync_terrain_txst(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        txst: &TxstTag,
    ) -> bool {
        let Some((w, h, rgba)) = build_m3_landscape_rgba(&self.mesh.mesh, txst, None) else {
            return false;
        };
        self.replace_landscape_rgba(device, queue, w, h, &rgba);
        true
    }

    pub fn set_custom_lightmap(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) {
        self.detail_renderer
            .update_lightmap(device, queue, width, height, rgba);
        self.untextured_detail_renderer
            .update_lightmap(device, queue, width, height, rgba);
    }

    pub fn restore_glli_lightmap(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let (lm_w, lm_h, lm_rgba) = build_m3_terrain_lightmap_rgba(&self.mesh.mesh, &self.light);
        self.detail_renderer
            .update_lightmap(device, queue, lm_w, lm_h, &lm_rgba);
        self.untextured_detail_renderer
            .update_lightmap(device, queue, lm_w, lm_h, &lm_rgba);
    }

    pub fn sync_glli(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, glli: &GlliTag) {
        self.light = M3GlobalLight::from_glli(glli);
        self.clear_color = wgpu::Color {
            r: f64::from(self.light.shadow_color[0].max(0.08)),
            g: f64::from(self.light.shadow_color[1].max(0.09)),
            b: f64::from(self.light.shadow_color[2].max(0.11)),
            a: 1.0,
        };
        let (lm_w, lm_h, lm_rgba) = build_m3_terrain_lightmap_rgba(&self.mesh.mesh, &self.light);
        self.detail_renderer
            .update_lightmap(device, queue, lm_w, lm_h, &lm_rgba);
        self.untextured_detail_renderer
            .update_lightmap(device, queue, lm_w, lm_h, &lm_rgba);
        self.model_renderer.update_light(queue, &self.light);
        if let Some(water) = self.water.as_mut() {
            water.update_light(queue, &self.light);
        }
    }

    pub fn sync_grsp(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, archive: &TagArchive) {
        self.grsp =
            BallisticGrsp::build(archive, &self.mesh, device, queue, &self.billboard_renderer);
        self.stats.grsp_instances = self.grsp.as_ref().map_or(0, |g| g.instance_count as usize);
    }

    pub fn sync_m2_unit_sprites(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        enabled: bool,
        m2_ctx: Option<&mut Myth2TargetContext>,
        m3_archive: Option<&TagArchive>,
        native_m2_units: bool,
    ) {
        let mode_changed = self.m2_target_mode != enabled;
        self.m2_target_mode = enabled;
        if enabled && let Some(ctx) = m2_ctx {
            let built = M2UnitBillboards::build(
                &self.mesh,
                ctx,
                m3_archive,
                native_m2_units,
                device,
                queue,
                &self.billboard_renderer,
            );
            self.stats.m2_unit_sprites = built.instance_count as usize;
            self.m2_unit_billboards = Some(built);
        } else {
            self.m2_unit_billboards = None;
            self.stats.m2_unit_sprites = 0;
        }
        if mode_changed || enabled {
            self.cached_marker_mode = None;
            self.cached_instance_key = None;
        }
    }

    pub fn m2_fallback_labels(&self) -> &[([f32; 3], String)] {
        if !self.m2_target_mode {
            return &[];
        }
        self.m2_unit_billboards
            .as_ref()
            .map_or(&[], |b| b.fallback_labels.as_slice())
    }

    pub fn sync_local_lights(
        &mut self,
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        archive: &TagArchive,
        _ballistic_helper: Option<&TagArchive>,
    ) {
        let mut loli_cache: HashMap<FourCC, Option<(f32, [f32; 4])>> = HashMap::new();
        for marker in &mut self.placed_markers {
            for att in &mut marker.light_attachments {
                att.params = *loli_cache.entry(att.loli_id).or_insert_with(|| {
                    let raw = tag_data(archive, b"loli", att.loli_id)?;
                    let loli = LoliTag::from_bytes(&raw).ok()?;
                    let lp = M3LocalLightParams::from_loli(&loli);
                    Some((
                        lp.radius_cells,
                        [lp.color[0], lp.color[1], lp.color[2], lp.intensity],
                    ))
                });
            }
        }
        self.local_lights = collect_local_lights_from_markers(&self.placed_markers);
        self.stats.local_lights = self.local_lights.len();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_editor_overlays(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        brush: Option<&BrushCursorOverlay>,
        selected_cells: &HashSet<usize>,
        selected_markers: &HashSet<usize>,
        grid_kind: GridOverlayKind,
        axis_mode: AxisMode,
    ) {
        let (cell_tris, mut lines) =
            build_selected_cells_overlay(&self.mesh.mesh, selected_cells, grid_kind);
        if let Some(cursor) = brush {
            lines.extend(build_brush_cursor_lines(&self.mesh.mesh, cursor));
        }
        if !selected_markers.is_empty() {
            let marker_inputs = self.placed_marker_overlays();
            lines.extend(build_selected_markers_overlay(
                &marker_inputs,
                selected_markers,
                axis_mode,
            ));
        }
        self.editor_overlay_tris_buf
            .upload(device, queue, &cell_tris);
        self.editor_overlay_lines_buf.upload(device, queue, &lines);
    }
}

#[cfg(test)]
mod tests {
    use mandrake_m3_render::M3_BILLBOARD_FLAG_PREMULT_ADDITIVE;

    use super::grsp::{build_grsp_instance, group_atlas_shard_runs};
    use super::*;

    #[test]
    fn ballistic_helper_skmd_ids_map_all_four_editor_marker_types() {
        assert_eq!(
            resolve_helper_skmd_id(MarkerPaletteEntry::TYPE_SOUND),
            Some(BALLISTIC_SKMD_SOUND)
        );
        assert_eq!(
            resolve_helper_skmd_id(MarkerPaletteEntry::TYPE_OBSERVER),
            Some(BALLISTIC_SKMD_OBSERVER)
        );
        assert_eq!(
            resolve_helper_skmd_id(M3_MARKER_TYPE_PROJECTILE),
            Some(BALLISTIC_SKMD_PROJECTILE)
        );
        assert_eq!(
            resolve_helper_skmd_id(M3_MARKER_TYPE_LOCAL_PROJ_GROUP),
            Some(BALLISTIC_SKMD_LPGR)
        );
        assert_eq!(resolve_helper_skmd_id(MarkerPaletteEntry::TYPE_UNIT), None);
        assert_eq!(
            resolve_helper_skmd_id(MarkerPaletteEntry::TYPE_SCENERY),
            None
        );
    }

    #[test]
    fn missing_ballistic_tag_returns_none_cleanly() {
        let dir = std::env::temp_dir().join(format!(
            "mandrake-ballistic-no-helper-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("plugins")).expect("mkdir");
        assert!(load_ballistic_helper_archive(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ballistic_grsp_preserves_layer_shard_and_groups_runs() {
        let frame_a = mandrake_view::billboard::AtlasFrame {
            index: 0,
            uv_min: [0.0, 0.0],
            uv_max: [0.5, 0.5],
            width: 32,
            height: 32,
            offset_x: 16,
            offset_y: 32,
            layer: 3,
            shard: 0,
        };
        let frame_b = mandrake_view::billboard::AtlasFrame {
            layer: 7,
            shard: 2,
            ..frame_a
        };
        let frame_c = mandrake_view::billboard::AtlasFrame {
            layer: 1,
            shard: 1,
            ..frame_a
        };
        let instances = vec![
            build_grsp_instance([0.0; 3], [1.0, 1.0], [0.5, 1.0], [1.0; 4], &frame_a),
            build_grsp_instance([1.0; 3], [1.0, 1.0], [0.5, 1.0], [1.0; 4], &frame_a),
            build_grsp_instance([2.0; 3], [1.0, 1.0], [0.5, 1.0], [1.0; 4], &frame_b),
            build_grsp_instance([3.0; 3], [1.0, 1.0], [0.5, 1.0], [1.0; 4], &frame_c),
            build_grsp_instance([4.0; 3], [1.0, 1.0], [0.5, 1.0], [1.0; 4], &frame_b),
        ];
        assert_eq!(instances[0].layer(), 3);
        assert_eq!(instances[0].atlas_shard(), 0);
        assert_eq!(instances[2].layer(), 7);
        assert_eq!(instances[2].atlas_shard(), 2);
        assert_eq!(instances[3].layer(), 1);
        assert_eq!(instances[3].atlas_shard(), 1);
        assert!(instances.iter().all(|b| {
            (b.flags & !mandrake_view::billboard::BILLBOARD_ATLAS_SHARD_MASK)
                == M3_BILLBOARD_FLAG_PREMULT_ADDITIVE
        }));
        assert_eq!(
            group_atlas_shard_runs(&instances),
            vec![(0, 0..2), (2, 2..3), (1, 3..4), (2, 4..5)]
        );
        assert!(group_atlas_shard_runs(&[]).is_empty());
    }
}
