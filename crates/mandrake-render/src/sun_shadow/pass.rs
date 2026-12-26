use super::frustum::SunShadowFrustum;
use super::{
    SUN_SHADOW_MAP_SIZE, SunShadowConfig, SunShadowUniforms, clamped_sun_shadow_map_size,
    is_sun_shadow_caster_billboard,
};
use crate::billboard::{BillboardRenderer, TextureAtlas, for_each_multi_shard_chunk};
use crate::mesh::TerrainMesh;
use crate::model::ModelMesh;
use crate::point_shadow::{
    PointShadowFaceUniforms, PointShadowPipelines, draw_opaque_model_ranges,
};
use mandrake_view::billboard::BillboardInstance;
use std::sync::{Arc, Mutex, OnceLock};
use wgpu::util::DeviceExt;

pub struct Myth2ShadowScene<'a> {
    pub terrain_mesh: &'a TerrainMesh,
    pub terrain_vertices: Option<&'a wgpu::Buffer>,
    pub opaque_models: &'a [(&'a wgpu::BindGroup, &'a ModelMesh)],
    pub opaque_model_bounds: Option<&'a [([f32; 3], f32)]>,
    pub billboard_renderer: &'a BillboardRenderer,
    pub atlas: &'a TextureAtlas,
    pub team_atlas: Option<&'a TextureAtlas>,
    pub team_flag: u32,
    pub billboard_buf: &'a wgpu::Buffer,
    pub billboards: &'a [BillboardInstance],
    pub billboard_range: core::ops::Range<u32>,
}

pub(super) struct SunShadowStorage {
    pub(super) map_size: u32,
    pub(super) _depth_texture: wgpu::Texture,
    depth_view: wgpu::TextureView,
    uniform_buffer: wgpu::Buffer,
    face_uniform_buffer: wgpu::Buffer,
    face_bind_group: wgpu::BindGroup,
}

impl Drop for SunShadowStorage {
    fn drop(&mut self) {
        self._depth_texture.destroy();
        self.uniform_buffer.destroy();
        self.face_uniform_buffer.destroy();
    }
}

impl SunShadowStorage {
    fn new(device: &wgpu::Device, face_bind_group_layout: &wgpu::BindGroupLayout) -> Self {
        let map_size = clamped_sun_shadow_map_size(device.limits().max_texture_dimension_2d);
        let depth_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Directional Sun Shadow Map"),
            size: wgpu::Extent3d {
                width: map_size,
                height: map_size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth_view = depth_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let disabled = SunShadowUniforms::disabled();
        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Directional Sun Shadow Uniform Buffer"),
            contents: bytemuck::bytes_of(&disabled),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let raw_face_size = core::mem::size_of::<PointShadowFaceUniforms>();
        let default_face = PointShadowFaceUniforms::default();
        let face_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Directional Sun Shadow Face Uniform Buffer"),
            contents: bytemuck::bytes_of(&default_face),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let face_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Directional Sun Shadow Face Bind Group"),
            layout: face_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &face_uniform_buffer,
                    offset: 0,
                    size: core::num::NonZeroU64::new(raw_face_size as u64),
                }),
            }],
        });

        Self {
            map_size,
            _depth_texture: depth_texture,
            depth_view,
            uniform_buffer,
            face_uniform_buffer,
            face_bind_group,
        }
    }
}

#[derive(Default)]
struct SunRenderScratch {
    single_runs: Vec<((bool, u32), core::ops::Range<u32>)>,
    multi_runs: Vec<(wgpu::BindGroup, core::ops::Range<u32>)>,
}

pub struct SunShadowMap {
    pipelines: Arc<OnceLock<PointShadowPipelines>>,
    storage: OnceLock<SunShadowStorage>,
    pub(super) last_uniforms: Mutex<[u8; core::mem::size_of::<SunShadowUniforms>()]>,
    last_face: Mutex<[u8; core::mem::size_of::<PointShadowFaceUniforms>()]>,
    render_scratch: Mutex<SunRenderScratch>,
}

impl SunShadowMap {
    pub fn new(device: &wgpu::Device) -> Self {
        let map = Self::new_lazy(None);
        map.ensure_allocated(device);
        map
    }

    pub fn new_lazy(shared_pipelines: Option<Arc<OnceLock<PointShadowPipelines>>>) -> Self {
        Self {
            pipelines: shared_pipelines.unwrap_or_else(|| Arc::new(OnceLock::new())),
            storage: OnceLock::new(),
            last_uniforms: Mutex::new(bytemuck::cast(SunShadowUniforms::disabled())),
            last_face: Mutex::new(bytemuck::cast(PointShadowFaceUniforms::default())),
            render_scratch: Mutex::new(SunRenderScratch::default()),
        }
    }

    pub fn is_allocated(&self) -> bool {
        self.storage.get().is_some()
    }

    pub fn ensure_allocated(&self, device: &wgpu::Device) -> bool {
        let mut newly_allocated = false;
        self.storage.get_or_init(|| {
            newly_allocated = true;
            let pipelines = self
                .pipelines
                .get_or_init(|| PointShadowPipelines::new(device));
            SunShadowStorage::new(device, &pipelines.face_bind_group_layout)
        });
        newly_allocated
    }

    pub(super) fn storage(&self) -> &SunShadowStorage {
        self.storage
            .get()
            .expect("SunShadowMap must be allocated before use")
    }

    fn pipelines(&self) -> &PointShadowPipelines {
        self.pipelines
            .get()
            .expect("SunShadowMap pipelines must be initialized before use")
    }

    pub fn uniform_buffer(&self) -> &wgpu::Buffer {
        &self.storage().uniform_buffer
    }

    pub fn depth_view(&self) -> &wgpu::TextureView {
        &self.storage().depth_view
    }

    pub fn map_size(&self) -> u32 {
        self.storage
            .get()
            .map_or(SUN_SHADOW_MAP_SIZE, |s| s.map_size)
    }

    fn write_uniforms(&self, queue: &wgpu::Queue, uniforms: &SunShadowUniforms) {
        let Some(storage) = self.storage.get() else {
            return;
        };
        let bytes = bytemuck::bytes_of(uniforms);
        let mut last = self.last_uniforms.lock().unwrap_or_else(|e| e.into_inner());
        if *last == bytes {
            return;
        }
        last.copy_from_slice(bytes);
        queue.write_buffer(&storage.uniform_buffer, 0, bytes);
    }

    fn write_face(&self, queue: &wgpu::Queue, face: &PointShadowFaceUniforms) {
        let storage = self.storage();
        let bytes = bytemuck::bytes_of(face);
        let mut last = self.last_face.lock().unwrap_or_else(|e| e.into_inner());
        if *last == bytes {
            return;
        }
        last.copy_from_slice(bytes);
        queue.write_buffer(&storage.face_uniform_buffer, 0, bytes);
    }

    pub fn upload_disabled(&self, queue: &wgpu::Queue) {
        self.write_uniforms(queue, &SunShadowUniforms::disabled());
    }

    pub fn render_myth2_tfl<'a>(
        &'a self,
        device: Option<&wgpu::Device>,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        config: &SunShadowConfig,
        scene: &Myth2ShadowScene<'a>,
    ) {
        if !config.is_active() {
            self.upload_disabled(queue);
            return;
        }
        if let Some(dev) = device {
            self.ensure_allocated(dev);
        }
        let storage = self.storage();
        let pipelines = self.pipelines();
        let map_size = storage.map_size;

        let frustum = SunShadowFrustum::build_with_map_size(config, map_size);
        let uniforms = frustum.uniforms(config);
        let face = frustum.face_uniforms();
        self.write_uniforms(queue, &uniforms);
        self.write_face(queue, &face);

        let is_caster = is_sun_shadow_caster_billboard;

        let clamped_end = scene.billboard_range.end.min(scene.billboards.len() as u32);
        let clamped_start = scene.billboard_range.start.min(clamped_end);
        let clamped_range = clamped_start..clamped_end;

        let mut scratch = self
            .render_scratch
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        scratch.single_runs.clear();
        scratch.multi_runs.clear();

        if !clamped_range.is_empty() {
            if scene.team_atlas.is_none() && scene.atlas.shard_count() <= 1 {
                if scene.billboards[clamped_range.start as usize..clamped_range.end as usize]
                    .iter()
                    .any(is_caster)
                {
                    scratch.single_runs.push(((false, 0), clamped_range));
                }
            } else if let Some(dev) = device {
                for_each_multi_shard_chunk(
                    scene.billboards,
                    clamped_range,
                    scene.team_atlas.is_some(),
                    scene.team_flag,
                    is_caster,
                    |keys, range| {
                        let bg = scene.billboard_renderer.multi_shard_bind_group(
                            dev,
                            scene.atlas,
                            scene.team_atlas,
                            keys,
                        );
                        scratch.multi_runs.push((bg, range));
                    },
                );
            } else {
                let has_team = scene.team_atlas.is_some();
                let mut cur_key: Option<(bool, u32)> = None;
                let mut run_start = 0u32;
                let mut run_end = 0u32;
                for idx in clamped_range {
                    let inst = &scene.billboards[idx as usize];
                    if !is_caster(inst) {
                        continue;
                    }
                    let key = (
                        has_team && (inst.flags & scene.team_flag) != 0,
                        inst.atlas_shard(),
                    );
                    match cur_key {
                        Some(prev) if prev == key && idx == run_end => {
                            run_end = idx + 1;
                        }
                        Some(prev) => {
                            scratch.single_runs.push((prev, run_start..run_end));
                            cur_key = Some(key);
                            run_start = idx;
                            run_end = idx + 1;
                        }
                        None => {
                            cur_key = Some(key);
                            run_start = idx;
                            run_end = idx + 1;
                        }
                    }
                }
                if let Some(prev) = cur_key {
                    scratch.single_runs.push((prev, run_start..run_end));
                }
            }
        }

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Directional Sun Shadow Pass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &storage.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            occlusion_query_set: None,
            timestamp_writes: None,
            multiview_mask: None,
        });

        let size_f = map_size as f32;
        pass.set_viewport(0.0, 0.0, size_f, size_f, 0.0, 1.0);
        pass.set_scissor_rect(0, 0, map_size, map_size);
        pass.set_bind_group(0, &storage.face_bind_group, &[0]);

        if scene.terrain_mesh.num_indices > 0 {
            let terrain_vb = scene
                .terrain_vertices
                .unwrap_or(&scene.terrain_mesh.vertex_buffer);
            pass.set_pipeline(&pipelines.terrain_pipeline);
            pass.set_vertex_buffer(0, terrain_vb.slice(..));
            let chunks = scene.terrain_mesh.shadow_chunks();
            if chunks.is_empty() {
                pass.set_index_buffer(
                    scene.terrain_mesh.index_buffer.slice(..),
                    wgpu::IndexFormat::Uint32,
                );
                pass.draw_indexed(0..scene.terrain_mesh.num_indices, 0, 0..1);
            } else {
                pass.set_index_buffer(
                    scene.terrain_mesh.shadow_index_buffer().slice(..),
                    wgpu::IndexFormat::Uint32,
                );
                let mut run: Option<core::ops::Range<u32>> = None;
                for chunk in chunks {
                    if chunk.index_count == 0
                        || !frustum.intersects_aabb(
                            [chunk.min_x, chunk.min_y, chunk.min_z],
                            [chunk.max_x, chunk.max_y, chunk.max_z],
                        )
                    {
                        continue;
                    }
                    let start = chunk.index_start;
                    let end = start + chunk.index_count;
                    match run {
                        Some(ref mut prev) if prev.end == start => prev.end = end,
                        Some(prev) => {
                            pass.draw_indexed(prev, 0, 0..1);
                            run = Some(start..end);
                        }
                        None => run = Some(start..end),
                    }
                }
                if let Some(prev) = run {
                    pass.draw_indexed(prev, 0, 0..1);
                }
            }
        }

        if !scene.opaque_models.is_empty() {
            let bounds = scene
                .opaque_model_bounds
                .filter(|b| b.len() == scene.opaque_models.len());
            let mut pipeline_bound = false;
            for (idx, &(model_bg, mesh)) in scene.opaque_models.iter().enumerate() {
                if mesh.num_indices == 0 {
                    continue;
                }
                if let Some(bounds) = bounds {
                    let (center, radius) = bounds[idx];
                    if !frustum.intersects_sphere(center, radius) {
                        continue;
                    }
                }
                if !pipeline_bound {
                    pass.set_pipeline(&pipelines.model_pipeline);
                    pass.set_bind_group(1, &pipelines.empty_bind_group, &[]);
                    pipeline_bound = true;
                }
                pass.set_bind_group(2, model_bg, &[]);
                pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                draw_opaque_model_ranges(&mut pass, mesh);
            }
        }

        if !scratch.multi_runs.is_empty() {
            pass.set_pipeline(&pipelines.billboard_multi_pipeline);
            pass.set_vertex_buffer(0, scene.billboard_buf.slice(..));
            for (tex_bg, range) in &scratch.multi_runs {
                pass.set_bind_group(1, tex_bg, &[]);
                pass.draw(0..6, range.clone());
            }
        } else if !scratch.single_runs.is_empty() {
            let bg_for = |(is_team, shard): (bool, u32)| match (is_team, scene.team_atlas) {
                (true, Some(t)) => t.shard_bind_group(shard),
                _ => scene.atlas.shard_bind_group(shard),
            };
            pass.set_pipeline(&pipelines.billboard_single_pipeline);
            pass.set_vertex_buffer(0, scene.billboard_buf.slice(..));
            for &(key, ref range) in &scratch.single_runs {
                pass.set_bind_group(1, bg_for(key), &[]);
                pass.draw(0..6, range.clone());
            }
        }

        drop(pass);
        scratch.multi_runs.clear();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_myth2_tfl_with_terrain_vertices<'a>(
        &'a self,
        device: Option<&wgpu::Device>,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        config: &SunShadowConfig,
        terrain_mesh: &'a TerrainMesh,
        terrain_vertices: Option<&'a wgpu::Buffer>,
        opaque_models: &'a [(&'a wgpu::BindGroup, &'a ModelMesh)],
        opaque_model_bounds: Option<&'a [([f32; 3], f32)]>,
        billboard_renderer: &'a BillboardRenderer,
        atlas: &'a TextureAtlas,
        team_atlas: Option<&'a TextureAtlas>,
        team_flag: u32,
        billboard_buf: &'a wgpu::Buffer,
        billboards: &'a [BillboardInstance],
        billboard_range: core::ops::Range<u32>,
    ) {
        self.render_myth2_tfl(
            device,
            queue,
            encoder,
            config,
            &Myth2ShadowScene {
                terrain_mesh,
                terrain_vertices,
                opaque_models,
                opaque_model_bounds,
                billboard_renderer,
                atlas,
                team_atlas,
                team_flag,
                billboard_buf,
                billboards,
                billboard_range,
            },
        );
    }
}
