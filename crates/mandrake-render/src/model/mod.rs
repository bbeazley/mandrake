pub(crate) use mandrake_view::model::*;

mod draw;
mod mesh_build;
mod pipelines;
#[cfg(test)]
mod tests;
mod translucent;

pub use draw::{SpriteTriangleDraw, TflOpaqueBatchDraw, TrianglePassState};
pub use mesh_build::{ModelCollectionBuildCtx, decode_model_bitmap};
pub use translucent::{
    ReflectionBatch, ReflectionRun, TranslucentBatch, TranslucentTriangle,
    sort_translucent_triangles, sort_translucent_triangles_on_screen,
};

use crate::vertex::VertexLayout;
use bytemuck::{Pod, Zeroable};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use wgpu::util::DeviceExt;

static NEXT_MODEL_MESH_ID: AtomicU64 = AtomicU64::new(1);

pub(super) fn next_model_mesh_id() -> u64 {
    NEXT_MODEL_MESH_ID.fetch_add(1, Ordering::Relaxed)
}

pub(super) struct CachedModelEntry {
    pub model_bg: wgpu::BindGroup,
    pub mesh_id: u64,
    pub submesh_bgs: Vec<wgpu::BindGroup>,
}

pub(super) struct CachedModelBundle {
    pub color_format: wgpu::TextureFormat,
    pub scene_bg: wgpu::BindGroup,
    pub entries: Vec<CachedModelEntry>,
    pub bundle: wgpu::RenderBundle,
}

pub(super) fn coalesced_opaque_submesh_runs<'a>(
    mesh: &'a ModelMesh,
    fallback_tex_bg: &'a wgpu::BindGroup,
    mut f: impl FnMut(&'a wgpu::BindGroup, core::ops::Range<u32>),
) {
    if mesh.num_indices == 0 {
        return;
    }
    if mesh.submeshes.is_empty() {
        f(fallback_tex_bg, 0..mesh.num_indices);
        return;
    }
    let mut run_bg: Option<&'a wgpu::BindGroup> = None;
    let mut run_start = 0u32;
    let mut run_end = 0u32;
    for sub in &mesh.submeshes {
        if sub.index_count == 0
            || sub.translucent
            || sub.category2
            || (sub.bitmap_index.is_none()
                && sub.texture_bind_group.is_none()
                && mesh.texture_bind_group.is_none())
        {
            continue;
        }
        let sub_tex_bg = sub.texture_bind_group.as_ref().unwrap_or(fallback_tex_bg);
        let start = sub.index_offset;
        let end = start + sub.index_count;
        if let Some(prev_bg) = run_bg {
            if prev_bg == sub_tex_bg && start == run_end {
                run_end = end;
                continue;
            }
            f(prev_bg, run_start..run_end);
        }
        run_bg = Some(sub_tex_bg);
        run_start = start;
        run_end = end;
    }
    if let Some(prev_bg) = run_bg {
        f(prev_bg, run_start..run_end);
    }
}

pub const MODEL_VERTEX_ATTRIBS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
    0 => Float32x3,
    1 => Float32x3,
    2 => Float32x2,
    3 => Float32,
];

impl VertexLayout for ModelVertex {
    fn desc() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: core::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &MODEL_VERTEX_ATTRIBS,
        }
    }
}

pub const MODEL_SLOT0_TINT: [u8; 8] = [0xff, 0, 0, 0, 0, 0, 0, 0];

pub const MODEL_TEXTURE_ANISOTROPY: u16 = 8;

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct ModelUniforms {
    pub model_matrix: [[f32; 4]; 4],
    pub tint: [f32; 4],
    pub shade_kpqr: [f32; 4],
    pub shade_xyz: [f32; 4],
}

impl Default for ModelUniforms {
    fn default() -> Self {
        Self {
            model_matrix: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            tint: [1.0, 1.0, 1.0, 1.0],
            shade_kpqr: crate::media::tint_factors(MODEL_SLOT0_TINT).0,
            shade_xyz: crate::media::tint_factors(MODEL_SLOT0_TINT).1,
        }
    }
}

impl ModelUniforms {
    pub fn from_matrix(matrix: [[f32; 4]; 4]) -> Self {
        Self {
            model_matrix: matrix,
            ..Default::default()
        }
    }

    pub fn from_translation_and_scale(pos: [f32; 3], scale: [f32; 3]) -> Self {
        Self {
            model_matrix: [
                [scale[0], 0.0, 0.0, 0.0],
                [0.0, scale[1], 0.0, 0.0],
                [0.0, 0.0, scale[2], 0.0],
                [pos[0], pos[1], pos[2], 1.0],
            ],
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct ModelSubMesh {
    pub index_offset: u32,
    pub index_count: u32,
    pub bitmap_index: Option<usize>,
    pub texture_bind_group: Option<wgpu::BindGroup>,
    pub two_sided: bool,
    pub translucent: bool,
    pub category2: bool,
    pub material: Option<usize>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModelSubmeshes {
    #[default]
    ByBitmap,
    ByMaterial,
}

#[derive(Debug, Clone)]
pub struct AnimatedSubmeshFrames {
    pub submesh_index: usize,
    pub material_index: usize,
    pub ticks_per_frame: u32,
    pub frames: Vec<(usize, Option<wgpu::BindGroup>)>,
}

pub(super) struct OwnedBuffer(pub(super) wgpu::Buffer);

impl Drop for OwnedBuffer {
    fn drop(&mut self) {
        self.0.destroy();
    }
}

pub(super) struct OwnedTexture(pub(super) wgpu::Texture);

impl Drop for OwnedTexture {
    fn drop(&mut self) {
        self.0.destroy();
    }
}

pub struct ModelMesh {
    pub id: u64,
    pub vertex_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    pub num_indices: u32,
    pub submeshes: Vec<ModelSubMesh>,
    pub texture_bind_group: Option<wgpu::BindGroup>,
    pub translucent_triangles: Vec<TranslucentTriangle>,
    pub engine: Option<crate::model_surfaces::EngineGeometry>,
    pub cpu_vertices: Vec<ModelVertex>,
    pub texture_words: Vec<u32>,
    pub depth_keys: Option<wgpu::Buffer>,
    pub animated_submeshes: Option<std::sync::Arc<Vec<AnimatedSubmeshFrames>>>,
    pub local_bounds: ([f32; 3], f32),
    _vertex_guard: std::sync::Arc<OwnedBuffer>,
    _index_guard: std::sync::Arc<OwnedBuffer>,
    _depth_keys_guard: Option<std::sync::Arc<OwnedBuffer>>,
}

fn compute_local_bounds(vertices: &[ModelVertex]) -> ([f32; 3], f32) {
    if vertices.is_empty() {
        return ([0.0; 3], 0.0);
    }
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for v in vertices {
        for k in 0..3 {
            min[k] = min[k].min(v.position[k]);
            max[k] = max[k].max(v.position[k]);
        }
    }
    let center = [
        (min[0] + max[0]) * 0.5,
        (min[1] + max[1]) * 0.5,
        (min[2] + max[2]) * 0.5,
    ];
    let mut max_r2 = 0.0f32;
    for v in vertices {
        let dx = v.position[0] - center[0];
        let dy = v.position[1] - center[1];
        let dz = v.position[2] - center[2];
        max_r2 = max_r2.max(dx * dx + dy * dy + dz * dz);
    }
    (center, max_r2.sqrt())
}

pub(super) const DEPTH_KEY_LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: core::mem::size_of::<f32>() as wgpu::BufferAddress,
    step_mode: wgpu::VertexStepMode::Vertex,
    attributes: &[wgpu::VertexAttribute {
        offset: 0,
        shader_location: 4,
        format: wgpu::VertexFormat::Float32,
    }],
};

impl ModelMesh {
    pub fn write_vertices(&self, queue: &wgpu::Queue, first: usize, vertices: &[ModelVertex]) {
        queue.write_buffer(
            &self.vertex_buffer,
            (first * core::mem::size_of::<ModelVertex>()) as u64,
            bytemuck::cast_slice(vertices),
        );
    }

    pub fn from_raw(
        device: &wgpu::Device,
        label: &str,
        vertices: &[ModelVertex],
        indices: &[u32],
    ) -> Self {
        Self::from_submeshes(device, label, vertices, indices, Vec::new())
    }

    pub fn from_submeshes(
        device: &wgpu::Device,
        label: &str,
        vertices: &[ModelVertex],
        indices: &[u32],
        submeshes: Vec<ModelSubMesh>,
    ) -> Self {
        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(&format!("{} Vertex Buffer", label)),
            contents: bytemuck::cast_slice(vertices),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        });

        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(&format!("{} Index Buffer", label)),
            contents: bytemuck::cast_slice(indices),
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
        });

        let translucent_triangles = TranslucentTriangle::collect(vertices, indices, &submeshes);
        let local_bounds = compute_local_bounds(vertices);
        #[allow(clippy::arc_with_non_send_sync)]
        let _vertex_guard = std::sync::Arc::new(OwnedBuffer(vertex_buffer.clone()));
        #[allow(clippy::arc_with_non_send_sync)]
        let _index_guard = std::sync::Arc::new(OwnedBuffer(index_buffer.clone()));

        Self {
            id: next_model_mesh_id(),
            vertex_buffer,
            index_buffer,
            num_indices: indices.len() as u32,
            submeshes,
            texture_bind_group: None,
            translucent_triangles,
            engine: None,
            cpu_vertices: vertices.to_vec(),
            texture_words: Vec::new(),
            depth_keys: None,
            animated_submeshes: None,
            local_bounds,
            _vertex_guard,
            _index_guard,
            _depth_keys_guard: None,
        }
    }

    pub fn world_bounding_sphere(&self, model_matrix: &[[f32; 4]; 4]) -> ([f32; 3], f32) {
        let (c, r) = self.local_bounds;
        let cx = model_matrix[0][0] * c[0]
            + model_matrix[1][0] * c[1]
            + model_matrix[2][0] * c[2]
            + model_matrix[3][0];
        let cy = model_matrix[0][1] * c[0]
            + model_matrix[1][1] * c[1]
            + model_matrix[2][1] * c[2]
            + model_matrix[3][1];
        let cz = model_matrix[0][2] * c[0]
            + model_matrix[1][2] * c[1]
            + model_matrix[2][2] * c[2]
            + model_matrix[3][2];
        let sx2 = model_matrix[0][0] * model_matrix[0][0]
            + model_matrix[0][1] * model_matrix[0][1]
            + model_matrix[0][2] * model_matrix[0][2];
        let sy2 = model_matrix[1][0] * model_matrix[1][0]
            + model_matrix[1][1] * model_matrix[1][1]
            + model_matrix[1][2] * model_matrix[1][2];
        let sz2 = model_matrix[2][0] * model_matrix[2][0]
            + model_matrix[2][1] * model_matrix[2][1]
            + model_matrix[2][2] * model_matrix[2][2];
        let max_scale = sx2.max(sy2).max(sz2).sqrt();
        ([cx, cy, cz], r * max_scale)
    }

    pub fn with_depth_keys(mut self, device: &wgpu::Device) -> Self {
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Model Depth Keys"),
            size: (self.cpu_vertices.len().max(1) * core::mem::size_of::<f32>())
                as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        #[allow(clippy::arc_with_non_send_sync)]
        let guard = std::sync::Arc::new(OwnedBuffer(buf.clone()));
        self._depth_keys_guard = Some(guard);
        self.depth_keys = Some(buf);
        self
    }

    pub fn write_depth_keys(&self, queue: &wgpu::Queue, keys: &[f32]) {
        if let Some(buffer) = &self.depth_keys {
            queue.write_buffer(buffer, 0, bytemuck::cast_slice(keys));
        }
    }

    pub fn with_engine_geometry(
        mut self,
        engine: crate::model_surfaces::EngineGeometry,
        texture_words: Vec<u32>,
    ) -> Self {
        self.engine = Some(engine);
        self.texture_words = texture_words;
        self
    }

    pub fn with_texture_bind_group(mut self, bind_group: wgpu::BindGroup) -> Self {
        self.texture_bind_group = Some(bind_group);
        self
    }

    pub fn with_submeshes(mut self, submeshes: Vec<ModelSubMesh>) -> Self {
        self.submeshes = submeshes;
        self
    }

    pub fn has_animated_materials(&self) -> bool {
        self.animated_submeshes
            .as_ref()
            .is_some_and(|a| !a.is_empty())
    }

    pub fn clone_for_instance(&self) -> Self {
        Self {
            id: next_model_mesh_id(),
            vertex_buffer: self.vertex_buffer.clone(),
            index_buffer: self.index_buffer.clone(),
            num_indices: self.num_indices,
            submeshes: self.submeshes.clone(),
            texture_bind_group: self.texture_bind_group.clone(),
            translucent_triangles: self.translucent_triangles.clone(),
            engine: self.engine.clone(),
            cpu_vertices: self.cpu_vertices.clone(),
            texture_words: self.texture_words.clone(),
            depth_keys: self.depth_keys.clone(),
            animated_submeshes: self.animated_submeshes.clone(),
            local_bounds: self.local_bounds,
            _vertex_guard: self._vertex_guard.clone(),
            _index_guard: self._index_guard.clone(),
            _depth_keys_guard: self._depth_keys_guard.clone(),
        }
    }

    pub fn update_animated_materials(&mut self, local_time: i32, model_index: usize) -> bool {
        let Some(animated) = self.animated_submeshes.as_ref() else {
            return false;
        };
        let mut changed = false;
        for anim in animated.iter() {
            if anim.frames.is_empty() {
                continue;
            }
            let frame_idx = mandrake_tag::model::material_animation_frame(
                local_time,
                model_index,
                anim.material_index,
                anim.ticks_per_frame,
                anim.frames.len(),
            );
            let (bitmap_index, ref bg) = anim.frames[frame_idx];
            if let Some(sub) = self.submeshes.get_mut(anim.submesh_index)
                && (sub.bitmap_index != Some(bitmap_index)
                    || (sub.texture_bind_group.is_none() && bg.is_some()))
            {
                sub.bitmap_index = Some(bitmap_index);
                sub.texture_bind_group = bg.clone();
                if let Some(word) = self.texture_words.get_mut(anim.submesh_index) {
                    *word = (*word & !(0x3fff << 8)) | (((bitmap_index as u32) & 0x3fff) << 8);
                }
                changed = true;
            }
        }
        changed
    }

    pub fn has_translucent(&self) -> bool {
        self.submeshes
            .iter()
            .any(|s| s.translucent && s.index_count > 0)
    }

    pub fn draw<'a>(&'a self, render_pass: &mut wgpu::RenderPass<'a>) {
        if self.num_indices == 0 {
            return;
        }
        render_pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        render_pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        render_pass.draw_indexed(0..self.num_indices, 0, 0..1);
    }
}

pub struct ModelRenderer {
    pub pipeline: wgpu::RenderPipeline,
    pub tfl_opaque_pipeline: wgpu::RenderPipeline,
    pub translucent_pipeline: wgpu::RenderPipeline,
    pub keyed_pipeline: wgpu::RenderPipeline,
    pub depth_only_pipeline: wgpu::RenderPipeline,
    pub keyed_depth_only_pipeline: wgpu::RenderPipeline,
    pub(super) interface_depth_only_pipeline: Option<wgpu::RenderPipeline>,
    pub(super) interface_keyed_depth_only_pipeline: Option<wgpu::RenderPipeline>,
    pub category2_pipeline: wgpu::RenderPipeline,
    pub reflection_pipeline: wgpu::RenderPipeline,
    pub soft_reflection_pipeline: wgpu::RenderPipeline,
    pub(super) target_format: wgpu::TextureFormat,
    pub(super) depth_format: Option<wgpu::TextureFormat>,
    pub reflection_format: wgpu::TextureFormat,
    pub uniform_bind_group_layout: wgpu::BindGroupLayout,
    pub texture_bind_group_layout: wgpu::BindGroupLayout,
    pub model_bind_group_layout: wgpu::BindGroupLayout,
    pub default_texture_bind_group: wgpu::BindGroup,
    pub(super) _default_texture: std::sync::Arc<OwnedTexture>,
    pub(super) surface_sampler: wgpu::Sampler,
    pub default_model_bind_group: wgpu::BindGroup,
    pub default_model_buffer: wgpu::Buffer,
    pub(super) opaque_bundle: Mutex<Option<CachedModelBundle>>,
    pub(super) depth_only_bundle: Mutex<Option<CachedModelBundle>>,
    pub(super) owned_textures: Mutex<Vec<wgpu::Texture>>,
}

impl Drop for ModelRenderer {
    fn drop(&mut self) {
        self.default_model_buffer.destroy();
        if let Ok(mut textures) = self.owned_textures.lock() {
            for tex in textures.drain(..) {
                tex.destroy();
            }
        }
    }
}
