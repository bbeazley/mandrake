mod encode;
mod pipelines;
mod targets;
#[cfg(test)]
mod tests;

pub use encode::{FireAtlasSet, FireEncodeCtx};

use crate::billboard::BILLBOARD_FLAG_FIRE_ANY;
use bytemuck::{Pod, Zeroable};
use mandrake_view::billboard::{
    BILLBOARD_FLAG_FACING_ARROW, BILLBOARD_FLAG_FIRE_SMOKE, BILLBOARD_FLAG_INTERFACE_RECT,
    BILLBOARD_FLAG_MEDIA_EFFECT, BILLBOARD_FLAG_PRERENDER_LAYER, BILLBOARD_FLAG_REFLECTION,
    BILLBOARD_FLAG_SCREEN_OVERLAY, BILLBOARD_FLAG_SUBMERGED, BillboardInstance,
};
use std::ops::Range;
use targets::FireTargets;

pub(super) const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub(super) const BLOOM_LEVELS: usize = 4;
const FIRE_HDR_EXCLUDED_FLAGS: u32 =
    BILLBOARD_FLAG_INTERFACE_RECT | BILLBOARD_FLAG_REFLECTION | BILLBOARD_FLAG_SUBMERGED;
const FIRE_NON_SOLID_MASK: u32 = BILLBOARD_FLAG_FIRE_SMOKE
    | BILLBOARD_FLAG_INTERFACE_RECT
    | BILLBOARD_FLAG_FACING_ARROW
    | BILLBOARD_FLAG_FIRE_ANY
    | BILLBOARD_FLAG_SCREEN_OVERLAY
    | BILLBOARD_FLAG_REFLECTION
    | BILLBOARD_FLAG_SUBMERGED
    | BILLBOARD_FLAG_PRERENDER_LAYER
    | BILLBOARD_FLAG_MEDIA_EFFECT;
pub const MAX_FIRE_EMBERS: usize = 384;
pub const MAX_FIRE_DISTORTIONS: usize = 128;

pub fn encodes_srgb_for_format(format: wgpu::TextureFormat) -> bool {
    !format.is_srgb()
}

pub(super) fn needs_scene_copy(distort_count: u32, encode_srgb: bool) -> bool {
    distort_count > 0 || encode_srgb
}

pub(super) fn is_fire_hdr_instance(instance: &BillboardInstance) -> bool {
    (instance.flags & BILLBOARD_FLAG_FIRE_ANY) != 0
        && (instance.flags & FIRE_HDR_EXCLUDED_FLAGS) == 0
}

pub(super) fn is_solid_depth_stamp_instance(instance: &BillboardInstance) -> bool {
    (instance.flags & FIRE_NON_SOLID_MASK) == 0 && instance.tint[3] >= 0.85
}

pub(super) fn for_each_fire_range(
    billboards: &[BillboardInstance],
    range: Range<u32>,
    mut f: impl FnMut(Range<u32>),
) {
    let end = range.end.min(billboards.len() as u32);
    let mut cursor = range.start.min(end);
    while cursor < end {
        while cursor < end && !is_fire_hdr_instance(&billboards[cursor as usize]) {
            cursor += 1;
        }
        let seg_start = cursor;
        while cursor < end && is_fire_hdr_instance(&billboards[cursor as usize]) {
            cursor += 1;
        }
        if seg_start < cursor {
            f(seg_start..cursor);
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct FireUniforms {
    pub params: [f32; 4],
    pub tuning: [f32; 4],
}

impl FireUniforms {
    pub fn new(time_seconds: f32, near: f32, far: f32) -> Self {
        let denom = (far - near).max(1.0e-3);
        let proj_a = far / denom;
        let proj_b = (near * far) / denom;
        Self {
            params: [time_seconds, proj_a, proj_b, 0.40],
            tuning: [0.32, 0.54, 1.00, 2.25],
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, Default, Pod, Zeroable)]
pub struct FireEmber {
    pub pos_size: [f32; 4],
    pub color_alpha: [f32; 4],
    pub velocity: [f32; 4],
}

const EMBER_ATTRIBS: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![
    0 => Float32x4,
    1 => Float32x4,
    2 => Float32x4,
];

impl FireEmber {
    pub(super) fn desc() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: core::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &EMBER_ATTRIBS,
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, Default, Pod, Zeroable)]
pub struct FireDistortion {
    pub pos_radius: [f32; 4],
    pub params: [f32; 4],
}

const DISTORT_ATTRIBS: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![
    0 => Float32x4,
    1 => Float32x4,
];

impl FireDistortion {
    pub(super) fn desc() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: core::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &DISTORT_ATTRIBS,
        }
    }
}

pub struct FireShading {
    target_format: wgpu::TextureFormat,
    encode_srgb: bool,
    uniform_buffer: wgpu::Buffer,
    ember_buffer: wgpu::Buffer,
    ember_count: u32,
    distort_buffer: wgpu::Buffer,
    distort_count: u32,
    empty_bg: wgpu::BindGroup,
    fire_depth_bgl: wgpu::BindGroupLayout,
    post_bgl: wgpu::BindGroupLayout,
    composite_bgl: wgpu::BindGroupLayout,
    linear_sampler: wgpu::Sampler,
    depth_stamp_pipeline: wgpu::RenderPipeline,
    multi_depth_stamp_pipeline: wgpu::RenderPipeline,
    fire_hdr_pipeline: wgpu::RenderPipeline,
    multi_fire_hdr_pipeline: wgpu::RenderPipeline,
    ember_pipeline: wgpu::RenderPipeline,
    distort_pipeline: wgpu::RenderPipeline,
    prefilter_pipeline: wgpu::RenderPipeline,
    down_pipeline: wgpu::RenderPipeline,
    up_pipeline: wgpu::RenderPipeline,
    composite_pipeline: wgpu::RenderPipeline,
    targets: Option<FireTargets>,
}

impl Drop for FireShading {
    fn drop(&mut self) {
        self.uniform_buffer.destroy();
        self.ember_buffer.destroy();
        self.distort_buffer.destroy();
    }
}

impl FireShading {
    pub const FIRE_SPRITE_SHADER_SRC: &'static str = concat!(
        include_str!("../../shaders/scene_uniforms.wgsl"),
        include_str!("../../shaders/filter_helpers.wgsl"),
        include_str!("../../shaders/billboard_atlas_single.wgsl"),
        include_str!("../../shaders/billboard.wgsl"),
        include_str!("../../shaders/reflection_edge_fade.wgsl"),
        include_str!("../../shaders/fog.wgsl"),
        include_str!("../../shaders/fire_sprite.wgsl"),
    );

    pub const FIRE_SPRITE_MULTI_SHADER_SRC: &'static str = concat!(
        include_str!("../../shaders/scene_uniforms.wgsl"),
        include_str!("../../shaders/filter_helpers.wgsl"),
        include_str!("../../shaders/billboard_atlas_multi.wgsl"),
        include_str!("../../shaders/billboard.wgsl"),
        include_str!("../../shaders/reflection_edge_fade.wgsl"),
        include_str!("../../shaders/fog.wgsl"),
        include_str!("../../shaders/fire_sprite.wgsl"),
    );

    pub const FIRE_EMBERS_SHADER_SRC: &'static str = concat!(
        include_str!("../../shaders/scene_uniforms.wgsl"),
        include_str!("../../shaders/fog.wgsl"),
        include_str!("../../shaders/fire_embers.wgsl"),
    );

    pub const FIRE_DISTORT_SHADER_SRC: &'static str = concat!(
        include_str!("../../shaders/scene_uniforms.wgsl"),
        include_str!("../../shaders/fog.wgsl"),
        include_str!("../../shaders/fire_distort.wgsl"),
    );

    pub const FIRE_POST_SHADER_SRC: &'static str = include_str!("../../shaders/fire_post.wgsl");

    pub fn target_format(&self) -> wgpu::TextureFormat {
        self.target_format
    }

    pub fn encodes_srgb(&self) -> bool {
        self.encode_srgb
    }

    pub fn update(
        &mut self,
        queue: &wgpu::Queue,
        uniforms: FireUniforms,
        embers: &[FireEmber],
        distortions: &[FireDistortion],
    ) {
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));
        let e_count = embers.len().min(MAX_FIRE_EMBERS);
        self.ember_count = e_count as u32;
        if e_count > 0 {
            queue.write_buffer(
                &self.ember_buffer,
                0,
                bytemuck::cast_slice(&embers[..e_count]),
            );
        }
        let d_count = distortions.len().min(MAX_FIRE_DISTORTIONS);
        self.distort_count = d_count as u32;
        if d_count > 0 {
            queue.write_buffer(
                &self.distort_buffer,
                0,
                bytemuck::cast_slice(&distortions[..d_count]),
            );
        }
    }
}
