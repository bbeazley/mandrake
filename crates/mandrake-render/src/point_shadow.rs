use crate::billboard::{BillboardRenderer, TextureAtlas, for_each_multi_shard_chunk};
use crate::mesh::TerrainMesh;
use crate::model::{ModelMesh, ModelRenderer};
use crate::uniforms::PointLight;
use crate::vertex::{TerrainVertex, VertexLayout};
use bytemuck::{Pod, Zeroable};
use mandrake_view::billboard::{
    BILLBOARD_FLAG_FACING_ARROW, BILLBOARD_FLAG_FIRE_ANY, BILLBOARD_FLAG_FIRE_SMOKE,
    BILLBOARD_FLAG_INTERFACE_RECT, BILLBOARD_FLAG_MEDIA_EFFECT, BILLBOARD_FLAG_REFLECTION,
    BILLBOARD_FLAG_SCREEN_OVERLAY, BILLBOARD_FLAG_SUBMERGED, BILLBOARD_FLAG_VELOCITY_QUAD,
    BILLBOARD_FLAG_WORLD_QUAD, BillboardInstance,
};
use mandrake_view::model::ModelVertex;
use std::sync::Mutex;
use wgpu::util::DeviceExt;

pub const MAX_SHADOWED_POINT_LIGHTS: usize = 6;
pub const POINT_SHADOW_FACES: usize = 4;
pub const POINT_SHADOW_FACE_SIZE: u32 = 256;
pub const POINT_SHADOW_ATLAS_WIDTH: u32 = POINT_SHADOW_FACE_SIZE * POINT_SHADOW_FACES as u32;
pub const POINT_SHADOW_ATLAS_HEIGHT: u32 =
    POINT_SHADOW_FACE_SIZE * MAX_SHADOWED_POINT_LIGHTS as u32;
pub const POINT_SHADOW_TAN_HALF_X: f32 = 1.04;
pub const POINT_SHADOW_TAN_HALF_Y: f32 = 1.75;
pub const POINT_SHADOW_Z_NEAR: f32 = 0.42;
pub const POINT_SHADOW_NO_SLOT: u32 = u32::MAX;
pub const POINT_SHADOW_MAX_LIGHT_INDICES: usize = 64;
pub const POINT_SHADOW_DEFAULT_BIAS: f32 = 0.0025;
pub const POINT_SHADOW_ALPHA_CUTOFF: f32 = 0.45;
pub const POINT_SHADOW_DEDUP_RADIUS: f32 = 0.5;
pub const POINT_SHADOW_GROUND_LIFT: f32 = 0.45;

const BILLBOARD_FLAG_ADDITIVE_EFFECT: u32 = 1 << 21;

pub const BILLBOARD_SHADOW_SKIP_MASK: u32 = BILLBOARD_FLAG_FIRE_SMOKE
    | BILLBOARD_FLAG_INTERFACE_RECT
    | BILLBOARD_FLAG_FACING_ARROW
    | BILLBOARD_FLAG_FIRE_ANY
    | BILLBOARD_FLAG_SCREEN_OVERLAY
    | BILLBOARD_FLAG_REFLECTION
    | BILLBOARD_FLAG_SUBMERGED
    | BILLBOARD_FLAG_VELOCITY_QUAD
    | BILLBOARD_FLAG_MEDIA_EFFECT
    | BILLBOARD_FLAG_WORLD_QUAD
    | BILLBOARD_FLAG_ADDITIVE_EFFECT;

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct PointShadowLight {
    pub origin_near: [f32; 4],
    pub far_bias_strength: [f32; 4],
}

impl Default for PointShadowLight {
    fn default() -> Self {
        Self {
            origin_near: [0.0, 0.0, 0.0, POINT_SHADOW_Z_NEAR],
            far_bias_strength: [1.0, POINT_SHADOW_DEFAULT_BIAS, 0.0, 0.0],
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct PointLightShadowUniforms {
    pub meta: [u32; 4],
    pub proj: [f32; 4],
    pub lights: [PointShadowLight; MAX_SHADOWED_POINT_LIGHTS],
    pub light_slots: [[u32; 4]; POINT_SHADOW_MAX_LIGHT_INDICES / 4],
}

impl Default for PointLightShadowUniforms {
    fn default() -> Self {
        Self::disabled()
    }
}

impl PointLightShadowUniforms {
    pub const fn disabled() -> Self {
        Self {
            meta: [
                0,
                POINT_SHADOW_ATLAS_WIDTH,
                POINT_SHADOW_ATLAS_HEIGHT,
                POINT_SHADOW_FACE_SIZE,
            ],
            proj: [
                POINT_SHADOW_TAN_HALF_X,
                POINT_SHADOW_TAN_HALF_Y,
                1.0 / POINT_SHADOW_ATLAS_WIDTH as f32,
                1.0 / POINT_SHADOW_ATLAS_HEIGHT as f32,
            ],
            lights: [PointShadowLight {
                origin_near: [0.0, 0.0, 0.0, POINT_SHADOW_Z_NEAR],
                far_bias_strength: [1.0, POINT_SHADOW_DEFAULT_BIAS, 0.0, 0.0],
            }; MAX_SHADOWED_POINT_LIGHTS],
            light_slots: [[POINT_SHADOW_NO_SLOT; 4]; POINT_SHADOW_MAX_LIGHT_INDICES / 4],
        }
    }

    pub fn set_light_slot(&mut self, light_index: usize, slot: u32) {
        if light_index < POINT_SHADOW_MAX_LIGHT_INDICES {
            self.light_slots[light_index >> 2][light_index & 3] = slot;
        }
    }

    pub fn slot_for_light(&self, light_index: usize) -> Option<usize> {
        if self.meta[0] == 0 || light_index >= POINT_SHADOW_MAX_LIGHT_INDICES {
            return None;
        }
        let slot = self.light_slots[light_index >> 2][light_index & 3];
        if slot < self.meta[0] && (slot as usize) < MAX_SHADOWED_POINT_LIGHTS {
            Some(slot as usize)
        } else {
            None
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct PointShadowFaceUniforms {
    pub light_view_proj: [[f32; 4]; 4],
    pub light_origin_radius: [f32; 4],
    pub params: [f32; 4],
}

impl Default for PointShadowFaceUniforms {
    fn default() -> Self {
        Self {
            light_view_proj: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            light_origin_radius: [0.0, 0.0, 0.0, 1.0],
            params: [
                POINT_SHADOW_Z_NEAR,
                POINT_SHADOW_ALPHA_CUTOFF,
                POINT_SHADOW_Z_NEAR,
                0.0,
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectedPointShadow {
    pub slot: usize,
    pub light_index: usize,
    pub origin: [f32; 3],
    pub z_near: f32,
    pub z_far: f32,
    pub radius: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SelectedPointShadows {
    pub count: usize,
    pub selected: Vec<SelectedPointShadow>,
    pub uniforms: PointLightShadowUniforms,
}

impl Default for SelectedPointShadows {
    fn default() -> Self {
        Self::empty()
    }
}

impl SelectedPointShadows {
    pub fn empty() -> Self {
        Self {
            count: 0,
            selected: Vec::new(),
            uniforms: PointLightShadowUniforms::disabled(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn len(&self) -> usize {
        self.count
    }
}

pub fn scene_uniform_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Scene Uniform Bind Group Layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: core::num::NonZeroU64::new(core::mem::size_of::<
                        PointLightShadowUniforms,
                    >() as u64),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                count: None,
            },
        ],
    })
}

pub(crate) fn create_scene_uniform_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    scene_buffer: &wgpu::Buffer,
    shadow_uniform_buffer: &wgpu::Buffer,
    shadow_depth_view: &wgpu::TextureView,
    shadow_comparison_sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Scene Uniform Bind Group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: scene_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: shadow_uniform_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(shadow_depth_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(shadow_comparison_sampler),
            },
        ],
    })
}

#[derive(Clone)]
pub(crate) struct DefaultPointShadowBindings {
    pub(crate) uniform_buffer: wgpu::Buffer,
    pub(crate) _depth_texture: wgpu::Texture,
    pub(crate) depth_view: wgpu::TextureView,
    pub(crate) comparison_sampler: wgpu::Sampler,
}

impl DefaultPointShadowBindings {
    pub(crate) fn new(device: &wgpu::Device, _queue: &wgpu::Queue) -> Self {
        let disabled = PointLightShadowUniforms::disabled();
        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Default Point Shadow Uniform Buffer"),
            contents: bytemuck::bytes_of(&disabled),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let depth_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Default 1x1 Point Shadow Depth Texture"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_view = depth_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let comparison_sampler = create_comparison_sampler(device, "Default Point Shadow Sampler");
        Self {
            uniform_buffer,
            _depth_texture: depth_texture,
            depth_view,
            comparison_sampler,
        }
    }
}

fn create_comparison_sampler(device: &wgpu::Device, label: &str) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some(label),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        compare: Some(wgpu::CompareFunction::LessEqual),
        ..Default::default()
    })
}

pub fn face_view_proj(origin: [f32; 3], face: usize, z_near: f32, z_far: f32) -> [[f32; 4]; 4] {
    let (r, f) = match face {
        0 => ([0.0f32, 0.0, 1.0], [1.0f32, 0.0, 0.0]),
        1 => ([0.0f32, 0.0, -1.0], [-1.0f32, 0.0, 0.0]),
        2 => ([-1.0f32, 0.0, 0.0], [0.0f32, 0.0, 1.0]),
        _ => ([1.0f32, 0.0, 0.0], [0.0f32, 0.0, -1.0]),
    };
    let near = z_near.max(0.05);
    let far = z_far.max(near + 0.25);
    let sx = 1.0 / POINT_SHADOW_TAN_HALF_X;
    let sy = 1.0 / POINT_SHADOW_TAN_HALF_Y;
    let a = far / (far - near);
    let b = -near * a;
    let r_dot_o = r[0] * origin[0] + r[2] * origin[2];
    let f_dot_o = f[0] * origin[0] + f[2] * origin[2];

    [
        [sx * r[0], 0.0, a * f[0], f[0]],
        [0.0, sy, 0.0, 0.0],
        [sx * r[2], 0.0, a * f[2], f[2]],
        [-sx * r_dot_o, -sy * origin[1], -a * f_dot_o + b, -f_dot_o],
    ]
}

pub fn select_shadowed_lights(
    lights: &[PointLight],
    camera_target: [f32; 3],
    max_slots: usize,
    ground_height_fn: impl Fn(f32, f32) -> f32,
) -> SelectedPointShadows {
    let slot_cap = max_slots.min(MAX_SHADOWED_POINT_LIGHTS);
    if slot_cap == 0 || lights.is_empty() {
        return SelectedPointShadows::empty();
    }

    let mut ranked: Vec<(usize, f32)> = lights
        .iter()
        .enumerate()
        .take(POINT_SHADOW_MAX_LIGHT_INDICES)
        .filter_map(|(idx, light)| {
            let radius = light.pos[3];
            let intensity = light.color[3];
            let max_rgb = light.color[0].max(light.color[1]).max(light.color[2]);
            if !radius.is_finite()
                || !intensity.is_finite()
                || !light.pos[0].is_finite()
                || !light.pos[1].is_finite()
                || !light.pos[2].is_finite()
                || radius <= POINT_SHADOW_Z_NEAR + 0.08
                || intensity <= 0.0
                || max_rgb <= 0.0
            {
                return None;
            }
            let dx = light.pos[0] - camera_target[0];
            let dy = light.pos[1] - camera_target[1];
            let dz = light.pos[2] - camera_target[2];
            let dist_sq = dx * dx + dy * dy + dz * dz;
            let score = (intensity * radius) / (1.0 + 0.015 * dist_sq);
            Some((idx, score))
        })
        .collect();

    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let dedup_sq = POINT_SHADOW_DEDUP_RADIUS * POINT_SHADOW_DEDUP_RADIUS;
    let mut selected: Vec<SelectedPointShadow> = Vec::with_capacity(slot_cap);
    let mut uniforms = PointLightShadowUniforms::disabled();

    for (light_index, _score) in ranked {
        let light = &lights[light_index];
        let ground_y = ground_height_fn(light.pos[0], light.pos[2]);
        let origin_y = if ground_y.is_finite() {
            light.pos[1].max(ground_y + POINT_SHADOW_GROUND_LIFT)
        } else {
            light.pos[1]
        };
        let origin = [light.pos[0], origin_y, light.pos[2]];
        let radius = light.pos[3];
        let z_near = POINT_SHADOW_Z_NEAR;
        let z_far = radius.max(z_near + 0.5);

        let existing = selected.iter().position(|entry| {
            let dx = entry.origin[0] - origin[0];
            let dy = entry.origin[1] - origin[1];
            let dz = entry.origin[2] - origin[2];
            dx * dx + dy * dy + dz * dz <= dedup_sq
        });

        if let Some(slot) = existing {
            uniforms.set_light_slot(light_index, slot as u32);
            if z_far > selected[slot].z_far {
                selected[slot].z_far = z_far;
                selected[slot].radius = radius;
                uniforms.lights[slot].far_bias_strength[0] = z_far;
            }
            continue;
        }

        if selected.len() >= slot_cap {
            continue;
        }

        let slot = selected.len();
        selected.push(SelectedPointShadow {
            slot,
            light_index,
            origin,
            z_near,
            z_far,
            radius,
        });
        uniforms.lights[slot] = PointShadowLight {
            origin_near: [origin[0], origin[1], origin[2], z_near],
            far_bias_strength: [z_far, POINT_SHADOW_DEFAULT_BIAS, 1.0, 0.0],
        };
        uniforms.set_light_slot(light_index, slot as u32);
    }

    uniforms.meta[0] = selected.len() as u32;
    SelectedPointShadows {
        count: selected.len(),
        selected,
        uniforms,
    }
}

pub struct PointLightShadowAtlas {
    _atlas_texture: wgpu::Texture,
    depth_view: wgpu::TextureView,
    comparison_sampler: wgpu::Sampler,
    uniform_buffer: wgpu::Buffer,
    face_uniform_buffer: wgpu::Buffer,
    face_stride: usize,
    face_bind_group_layout: wgpu::BindGroupLayout,
    face_bind_group: wgpu::BindGroup,
    empty_bind_group: wgpu::BindGroup,
    terrain_pipeline: wgpu::RenderPipeline,
    model_pipeline: wgpu::RenderPipeline,
    billboard_single_pipeline: wgpu::RenderPipeline,
    billboard_multi_pipeline: wgpu::RenderPipeline,
    last_uniforms: Mutex<[u8; core::mem::size_of::<PointLightShadowUniforms>()]>,
}

impl PointLightShadowAtlas {
    pub const DEPTH_SINGLE_SHADER_SRC: &'static str = concat!(
        include_str!("../shaders/billboard_atlas_single.wgsl"),
        include_str!("../shaders/point_shadow_depth.wgsl"),
    );

    pub const DEPTH_MULTI_SHADER_SRC: &'static str = concat!(
        include_str!("../shaders/billboard_atlas_multi.wgsl"),
        include_str!("../shaders/point_shadow_depth.wgsl"),
    );

    pub fn new(device: &wgpu::Device, _queue: &wgpu::Queue) -> Self {
        let atlas_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Point Light Shadow Atlas"),
            size: wgpu::Extent3d {
                width: POINT_SHADOW_ATLAS_WIDTH,
                height: POINT_SHADOW_ATLAS_HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let comparison_sampler =
            create_comparison_sampler(device, "Point Light Shadow Comparison Sampler");

        let disabled = PointLightShadowUniforms::disabled();
        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Point Light Shadow Uniform Buffer"),
            contents: bytemuck::bytes_of(&disabled),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let min_align = device.limits().min_uniform_buffer_offset_alignment.max(1) as usize;
        let raw_face_size = core::mem::size_of::<PointShadowFaceUniforms>();
        let face_stride = raw_face_size.div_ceil(min_align) * min_align;
        let total_face_slots = MAX_SHADOWED_POINT_LIGHTS * POINT_SHADOW_FACES;
        let face_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Point Shadow Face Uniform Buffer"),
            size: (total_face_slots * face_stride) as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let face_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Point Shadow Face Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: core::num::NonZeroU64::new(raw_face_size as u64),
                    },
                    count: None,
                }],
            });

        let face_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Point Shadow Face Bind Group"),
            layout: &face_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &face_uniform_buffer,
                    offset: 0,
                    size: core::num::NonZeroU64::new(raw_face_size as u64),
                }),
            }],
        });

        let empty_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Point Shadow Empty Group Layout"),
            entries: &[],
        });
        let empty_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Point Shadow Empty Group"),
            layout: &empty_bgl,
            entries: &[],
        });

        let model_bgl = ModelRenderer::create_model_bind_group_layout(device);
        let single_atlas_bgl = BillboardRenderer::single_texture_bind_group_layout(device);
        let multi_atlas_bgl = BillboardRenderer::multi_texture_bind_group_layout(device);

        let single_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Point Shadow Depth Shader"),
            source: wgpu::ShaderSource::Wgsl(Self::DEPTH_SINGLE_SHADER_SRC.into()),
        });
        let multi_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Point Shadow Depth Multi-Shard Shader"),
            source: wgpu::ShaderSource::Wgsl(Self::DEPTH_MULTI_SHADER_SRC.into()),
        });

        let terrain_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Point Shadow Terrain Depth Layout"),
            bind_group_layouts: &[Some(&face_bind_group_layout)],
            immediate_size: 0,
        });
        let model_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Point Shadow Model Depth Layout"),
            bind_group_layouts: &[
                Some(&face_bind_group_layout),
                Some(&empty_bgl),
                Some(&model_bgl),
            ],
            immediate_size: 0,
        });
        let billboard_single_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Point Shadow Billboard Single Depth Layout"),
                bind_group_layouts: &[Some(&face_bind_group_layout), Some(&single_atlas_bgl)],
                immediate_size: 0,
            });
        let billboard_multi_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Point Shadow Billboard Multi Depth Layout"),
                bind_group_layouts: &[Some(&face_bind_group_layout), Some(&multi_atlas_bgl)],
                immediate_size: 0,
            });

        let surface_depth_state = wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState {
                constant: 2,
                slope_scale: 1.5,
                clamp: 0.0,
            },
        };

        let terrain_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Point Shadow Terrain Depth Pipeline"),
            layout: Some(&terrain_layout),
            vertex: wgpu::VertexState {
                module: &single_shader,
                entry_point: Some("vs_terrain"),
                buffers: &[Some(TerrainVertex::desc())],
                compilation_options: Default::default(),
            },
            fragment: None,
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(surface_depth_state.clone()),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let model_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Point Shadow Model Depth Pipeline"),
            layout: Some(&model_layout),
            vertex: wgpu::VertexState {
                module: &single_shader,
                entry_point: Some("vs_model"),
                buffers: &[Some(ModelVertex::desc())],
                compilation_options: Default::default(),
            },
            fragment: None,
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(surface_depth_state),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let make_billboard_pipeline =
            |label: &str, layout: &wgpu::PipelineLayout, module: &wgpu::ShaderModule| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(layout),
                    vertex: wgpu::VertexState {
                        module,
                        entry_point: Some("vs_billboard"),
                        buffers: &[Some(BillboardInstance::desc())],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module,
                        entry_point: Some("fs_billboard"),
                        targets: &[],
                        compilation_options: Default::default(),
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        front_face: wgpu::FrontFace::Ccw,
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: wgpu::TextureFormat::Depth32Float,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(wgpu::CompareFunction::Less),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState::default(),
                    }),
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                })
            };

        let billboard_single_pipeline = make_billboard_pipeline(
            "Point Shadow Billboard Single Depth Pipeline",
            &billboard_single_layout,
            &single_shader,
        );
        let billboard_multi_pipeline = make_billboard_pipeline(
            "Point Shadow Billboard Multi Depth Pipeline",
            &billboard_multi_layout,
            &multi_shader,
        );

        Self {
            _atlas_texture: atlas_texture,
            depth_view,
            comparison_sampler,
            uniform_buffer,
            face_uniform_buffer,
            face_stride,
            face_bind_group_layout,
            face_bind_group,
            empty_bind_group,
            terrain_pipeline,
            model_pipeline,
            billboard_single_pipeline,
            billboard_multi_pipeline,
            last_uniforms: Mutex::new(bytemuck::cast(disabled)),
        }
    }

    pub fn uniform_buffer(&self) -> &wgpu::Buffer {
        &self.uniform_buffer
    }

    pub fn depth_view(&self) -> &wgpu::TextureView {
        &self.depth_view
    }

    pub fn comparison_sampler(&self) -> &wgpu::Sampler {
        &self.comparison_sampler
    }

    pub fn face_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.face_bind_group_layout
    }

    pub fn face_bind_group(&self) -> &wgpu::BindGroup {
        &self.face_bind_group
    }

    pub fn face_uniform_offset(&self, slot: usize, face: usize) -> u32 {
        ((slot * POINT_SHADOW_FACES + face) * self.face_stride) as u32
    }

    pub const fn face_viewport(slot: usize, face: usize) -> (u32, u32, u32, u32) {
        (
            face as u32 * POINT_SHADOW_FACE_SIZE,
            slot as u32 * POINT_SHADOW_FACE_SIZE,
            POINT_SHADOW_FACE_SIZE,
            POINT_SHADOW_FACE_SIZE,
        )
    }

    pub fn set_face_viewport(pass: &mut wgpu::RenderPass<'_>, slot: usize, face: usize) {
        let (x, y, w, h) = Self::face_viewport(slot, face);
        pass.set_viewport(x as f32, y as f32, w as f32, h as f32, 0.0, 1.0);
        pass.set_scissor_rect(x, y, w, h);
    }

    fn write_shadow_uniforms(&self, queue: &wgpu::Queue, uniforms: &PointLightShadowUniforms) {
        let bytes = bytemuck::bytes_of(uniforms);
        let mut last = self.last_uniforms.lock().unwrap_or_else(|e| e.into_inner());
        if *last == bytes {
            return;
        }
        last.copy_from_slice(bytes);
        queue.write_buffer(&self.uniform_buffer, 0, bytes);
    }

    pub fn upload_disabled(&self, queue: &wgpu::Queue) {
        self.write_shadow_uniforms(queue, &PointLightShadowUniforms::disabled());
    }

    pub fn prepare_lights(&self, queue: &wgpu::Queue, selected: &SelectedPointShadows) {
        if selected.count == 0 {
            self.upload_disabled(queue);
            return;
        }
        self.write_shadow_uniforms(queue, &selected.uniforms);

        let count = selected.count.min(MAX_SHADOWED_POINT_LIGHTS);
        let total_bytes = count * POINT_SHADOW_FACES * self.face_stride;
        let mut staging = vec![0u8; total_bytes];
        for (slot, entry) in selected.selected.iter().take(count).enumerate() {
            for face in 0..POINT_SHADOW_FACES {
                let face_u = PointShadowFaceUniforms {
                    light_view_proj: face_view_proj(entry.origin, face, entry.z_near, entry.z_far),
                    light_origin_radius: [
                        entry.origin[0],
                        entry.origin[1],
                        entry.origin[2],
                        entry.z_far,
                    ],
                    params: [entry.z_near, POINT_SHADOW_ALPHA_CUTOFF, entry.z_near, 0.0],
                };
                let dst = (slot * POINT_SHADOW_FACES + face) * self.face_stride;
                let src = bytemuck::bytes_of(&face_u);
                staging[dst..dst + src.len()].copy_from_slice(src);
            }
        }
        queue.write_buffer(&self.face_uniform_buffer, 0, &staging);
    }

    pub fn begin_atlas_pass<'a>(
        &'a self,
        encoder: &'a mut wgpu::CommandEncoder,
    ) -> wgpu::RenderPass<'a> {
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Point Light Shadow Atlas Pass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            occlusion_query_set: None,
            timestamp_writes: None,
            multiview_mask: None,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_myth2_tfl<'a>(
        &'a self,
        device: Option<&wgpu::Device>,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        selected: &SelectedPointShadows,
        terrain_mesh: &'a TerrainMesh,
        opaque_models: &[(&'a wgpu::BindGroup, &'a ModelMesh)],
        billboard_renderer: &'a BillboardRenderer,
        atlas: &'a TextureAtlas,
        team_atlas: Option<&'a TextureAtlas>,
        team_flag: u32,
        billboard_buf: &'a wgpu::Buffer,
        billboards: &[BillboardInstance],
        billboard_range: core::ops::Range<u32>,
    ) {
        if selected.count == 0 {
            self.upload_disabled(queue);
            return;
        }
        self.prepare_lights(queue, selected);
        let count = selected.count.min(MAX_SHADOWED_POINT_LIGHTS);

        let is_caster =
            |b: &BillboardInstance| (b.flags & BILLBOARD_SHADOW_SKIP_MASK) == 0 && b.tint[3] >= 0.7;

        let clamped_end = billboard_range.end.min(billboards.len() as u32);
        let clamped_start = billboard_range.start.min(clamped_end);
        let clamped_range = clamped_start..clamped_end;

        let mut single_runs: Vec<(&wgpu::BindGroup, core::ops::Range<u32>)> = Vec::new();
        let mut multi_runs: Vec<(wgpu::BindGroup, core::ops::Range<u32>)> = Vec::new();

        if !clamped_range.is_empty() {
            if team_atlas.is_none() && atlas.shard_count() <= 1 {
                if billboards[clamped_range.start as usize..clamped_range.end as usize]
                    .iter()
                    .any(is_caster)
                {
                    single_runs.push((atlas.shard_bind_group(0), clamped_range));
                }
            } else if let Some(dev) = device {
                for_each_multi_shard_chunk(
                    billboards,
                    clamped_range,
                    team_atlas.is_some(),
                    team_flag,
                    is_caster,
                    |keys, range| {
                        let bg =
                            billboard_renderer.multi_shard_bind_group(dev, atlas, team_atlas, keys);
                        multi_runs.push((bg, range));
                    },
                );
            } else {
                let has_team = team_atlas.is_some();
                let mut cur_key: Option<(bool, u32)> = None;
                let mut run_start = 0u32;
                let mut run_end = 0u32;
                let bg_for = |(is_team, shard): (bool, u32)| match (is_team, team_atlas) {
                    (true, Some(t)) => t.shard_bind_group(shard),
                    _ => atlas.shard_bind_group(shard),
                };
                for idx in clamped_range {
                    let inst = &billboards[idx as usize];
                    if !is_caster(inst) {
                        continue;
                    }
                    let key = (
                        has_team && (inst.flags & team_flag) != 0,
                        inst.atlas_shard(),
                    );
                    match cur_key {
                        Some(prev) if prev == key && idx == run_end => {
                            run_end = idx + 1;
                        }
                        Some(prev) => {
                            single_runs.push((bg_for(prev), run_start..run_end));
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
                    single_runs.push((bg_for(prev), run_start..run_end));
                }
            }
        }

        let mut pass = self.begin_atlas_pass(encoder);

        if terrain_mesh.num_indices > 0 {
            pass.set_pipeline(&self.terrain_pipeline);
            pass.set_vertex_buffer(0, terrain_mesh.vertex_buffer.slice(..));
            pass.set_index_buffer(
                terrain_mesh.index_buffer.slice(..),
                wgpu::IndexFormat::Uint32,
            );
            for slot in 0..count {
                for face in 0..POINT_SHADOW_FACES {
                    Self::set_face_viewport(&mut pass, slot, face);
                    let offset = self.face_uniform_offset(slot, face);
                    pass.set_bind_group(0, &self.face_bind_group, &[offset]);
                    pass.draw_indexed(0..terrain_mesh.num_indices, 0, 0..1);
                }
            }
        }

        if !opaque_models.is_empty() {
            pass.set_pipeline(&self.model_pipeline);
            pass.set_bind_group(1, &self.empty_bind_group, &[]);
            for slot in 0..count {
                for face in 0..POINT_SHADOW_FACES {
                    Self::set_face_viewport(&mut pass, slot, face);
                    let offset = self.face_uniform_offset(slot, face);
                    pass.set_bind_group(0, &self.face_bind_group, &[offset]);
                    for &(model_bg, mesh) in opaque_models {
                        if mesh.num_indices == 0 {
                            continue;
                        }
                        pass.set_bind_group(2, model_bg, &[]);
                        pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                        pass.set_index_buffer(
                            mesh.index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        draw_opaque_model_ranges(&mut pass, mesh);
                    }
                }
            }
        }

        if !multi_runs.is_empty() {
            pass.set_pipeline(&self.billboard_multi_pipeline);
            pass.set_vertex_buffer(0, billboard_buf.slice(..));
            for slot in 0..count {
                for face in 0..POINT_SHADOW_FACES {
                    Self::set_face_viewport(&mut pass, slot, face);
                    let offset = self.face_uniform_offset(slot, face);
                    pass.set_bind_group(0, &self.face_bind_group, &[offset]);
                    for (tex_bg, range) in &multi_runs {
                        pass.set_bind_group(1, tex_bg, &[]);
                        pass.draw(0..6, range.clone());
                    }
                }
            }
        } else if !single_runs.is_empty() {
            pass.set_pipeline(&self.billboard_single_pipeline);
            pass.set_vertex_buffer(0, billboard_buf.slice(..));
            for slot in 0..count {
                for face in 0..POINT_SHADOW_FACES {
                    Self::set_face_viewport(&mut pass, slot, face);
                    let offset = self.face_uniform_offset(slot, face);
                    pass.set_bind_group(0, &self.face_bind_group, &[offset]);
                    for &(tex_bg, ref range) in &single_runs {
                        pass.set_bind_group(1, tex_bg, &[]);
                        pass.draw(0..6, range.clone());
                    }
                }
            }
        }
    }
}

fn draw_opaque_model_ranges(pass: &mut wgpu::RenderPass<'_>, mesh: &ModelMesh) {
    if mesh.submeshes.is_empty() {
        pass.draw_indexed(0..mesh.num_indices, 0, 0..1);
        return;
    }
    let mut run: Option<core::ops::Range<u32>> = None;
    for sub in &mesh.submeshes {
        if sub.index_count == 0 || sub.translucent || sub.category2 {
            continue;
        }
        let start = sub.index_offset;
        let end = start + sub.index_count;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn mul_mat4_vec4(m: [[f32; 4]; 4], v: [f32; 4]) -> [f32; 4] {
        [
            m[0][0] * v[0] + m[1][0] * v[1] + m[2][0] * v[2] + m[3][0] * v[3],
            m[0][1] * v[0] + m[1][1] * v[1] + m[2][1] * v[2] + m[3][1] * v[3],
            m[0][2] * v[0] + m[1][2] * v[1] + m[2][2] * v[2] + m[3][2] * v[3],
            m[0][3] * v[0] + m[1][3] * v[1] + m[2][3] * v[2] + m[3][3] * v[3],
        ]
    }

    fn wgsl_face_project(
        origin: [f32; 3],
        world_pos: [f32; 3],
        z_near: f32,
        z_far: f32,
    ) -> (usize, f32, f32, f32) {
        let d = [
            world_pos[0] - origin[0],
            world_pos[1] - origin[1],
            world_pos[2] - origin[2],
        ];
        let (face, forward_z, local_x) = if d[0].abs() >= d[2].abs() {
            if d[0] >= 0.0 {
                (0usize, d[0], d[2])
            } else {
                (1usize, -d[0], -d[2])
            }
        } else if d[2] >= 0.0 {
            (2usize, d[2], -d[0])
        } else {
            (3usize, -d[2], d[0])
        };
        let ndc_x = local_x / (forward_z * POINT_SHADOW_TAN_HALF_X);
        let ndc_y = d[1] / (forward_z * POINT_SHADOW_TAN_HALF_Y);
        let ndc_z = (z_far / (z_far - z_near)) * (1.0 - z_near / forward_z);
        (face, ndc_x, ndc_y, ndc_z)
    }

    fn validate_wgsl(name: &str, src: &str) {
        let module = naga::front::wgsl::parse_str(src)
            .unwrap_or_else(|e| panic!("{name} WGSL parse failed: {}", e.emit_to_string(src)));
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name} WGSL validation failed: {e:?}"));
    }

    #[test]
    fn uniform_struct_sizes_and_alignment() {
        assert_eq!(core::mem::size_of::<PointShadowLight>(), 32);
        assert_eq!(core::mem::size_of::<PointLightShadowUniforms>(), 480);
        assert_eq!(core::mem::size_of::<PointLightShadowUniforms>() % 16, 0);
        assert_eq!(core::mem::size_of::<PointShadowFaceUniforms>(), 96);
        assert_eq!(core::mem::size_of::<PointShadowFaceUniforms>() % 16, 0);
        assert_eq!(BILLBOARD_SHADOW_SKIP_MASK, 0x002c_d4e6);

        let scene_module = naga::front::wgsl::parse_str(crate::SCENE_UNIFORMS_WGSL).unwrap();
        let find_size = |m: &naga::Module, name: &str| {
            m.types
                .iter()
                .find(|(_, t)| t.name.as_deref() == Some(name))
                .map(|(_, t)| t.inner.size(m.to_ctx()) as usize)
                .unwrap_or_else(|| panic!("missing struct {name}"))
        };
        assert_eq!(
            find_size(&scene_module, "PointShadowLight"),
            core::mem::size_of::<PointShadowLight>()
        );
        assert_eq!(
            find_size(&scene_module, "PointLightShadowUniforms"),
            core::mem::size_of::<PointLightShadowUniforms>()
        );

        let depth_module =
            naga::front::wgsl::parse_str(PointLightShadowAtlas::DEPTH_SINGLE_SHADER_SRC).unwrap();
        assert_eq!(
            find_size(&depth_module, "PointShadowFaceUniforms"),
            core::mem::size_of::<PointShadowFaceUniforms>()
        );
    }

    #[test]
    fn cpu_face_view_proj_matches_wgsl_across_all_faces_and_boundaries() {
        let origin = [12.5, 2.25, -7.75];
        let z_near = POINT_SHADOW_Z_NEAR;
        let z_far = 14.0;

        let samples: &[[f32; 3]] = &[
            [origin[0] + 3.0, origin[1], origin[2]],
            [origin[0] + 4.5, origin[1] + 2.1, origin[2] + 3.8],
            [origin[0] + 2.0, origin[1] - 1.4, origin[2] - 1.9],
            [origin[0] - 5.0, origin[1] + 0.7, origin[2] + 4.1],
            [origin[0] - 1.2, origin[1] - 0.8, origin[2] - 1.1],
            [origin[0] + 2.2, origin[1] + 1.5, origin[2] + 6.0],
            [origin[0] - 3.9, origin[1] - 0.9, origin[2] + 4.2],
            [origin[0] + 1.8, origin[1] + 0.4, origin[2] - 3.5],
            [origin[0] - 2.6, origin[1] - 1.2, origin[2] - 4.0],
            [origin[0] + 4.0, origin[1] + 0.5, origin[2] + 4.0],
            [origin[0] + 4.0, origin[1] - 0.5, origin[2] - 4.0],
            [origin[0] - 4.0, origin[1] + 0.5, origin[2] + 4.0],
            [origin[0] - 4.0, origin[1] - 0.5, origin[2] - 4.0],
            [origin[0] + z_near, origin[1], origin[2]],
            [origin[0] + z_far, origin[1], origin[2]],
        ];

        for &p in samples {
            let (face, w_x, w_y, w_z) = wgsl_face_project(origin, p, z_near, z_far);
            let m = face_view_proj(origin, face, z_near, z_far);
            let clip = mul_mat4_vec4(m, [p[0], p[1], p[2], 1.0]);
            assert!(clip[3] > 0.0, "clip.w must be positive for {p:?}");
            let cpu_x = clip[0] / clip[3];
            let cpu_y = clip[1] / clip[3];
            let cpu_z = clip[2] / clip[3];
            assert!(
                (cpu_x - w_x).abs() < 1e-5,
                "face {face} ndc_x mismatch for {p:?}: cpu={cpu_x} wgsl={w_x}"
            );
            assert!(
                (cpu_y - w_y).abs() < 1e-5,
                "face {face} ndc_y mismatch for {p:?}: cpu={cpu_y} wgsl={w_y}"
            );
            assert!(
                (cpu_z - w_z).abs() < 1e-5,
                "face {face} ndc_z mismatch for {p:?}: cpu={cpu_z} wgsl={w_z}"
            );
            assert!(
                cpu_x.abs() < 1.0,
                "guard-banded face {face} keeps 45-deg corners inside [-1, 1]: {cpu_x}"
            );
        }

        let dirs = [
            [1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
        ];
        for (face, dir) in dirs.iter().enumerate() {
            let m = face_view_proj(origin, face, z_near, z_far);
            let p_near = [
                origin[0] + dir[0] * z_near,
                origin[1],
                origin[2] + dir[2] * z_near,
            ];
            let p_far = [
                origin[0] + dir[0] * z_far,
                origin[1],
                origin[2] + dir[2] * z_far,
            ];
            let c_near = mul_mat4_vec4(m, [p_near[0], p_near[1], p_near[2], 1.0]);
            let c_far = mul_mat4_vec4(m, [p_far[0], p_far[1], p_far[2], 1.0]);
            assert!((c_near[2] / c_near[3]).abs() < 1e-5);
            assert!((c_far[2] / c_far[3] - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn select_shadowed_lights_ranks_dedups_lifts_and_maps_64_indices() {
        let target = [10.0, 0.0, 10.0];
        let mut lights = vec![PointLight::default(); 60];
        lights[0] = PointLight {
            pos: [10.0, 0.1, 10.0, 8.0],
            color: [1.0, 0.5, 0.1, 1.5],
        };
        lights[1] = PointLight {
            pos: [10.2, 0.2, 10.15, 9.5],
            color: [1.0, 0.4, 0.1, 0.8],
        };
        lights[55] = PointLight {
            pos: [12.0, 2.0, 10.0, 10.0],
            color: [1.0, 0.7, 0.3, 3.0],
        };
        lights[5] = PointLight {
            pos: [50.0, 1.0, 50.0, 6.0],
            color: [1.0, 0.5, 0.2, 0.5],
        };
        lights[6] = PointLight {
            pos: [10.0, 1.0, 10.0, 8.0],
            color: [1.0, 0.5, 0.2, 0.0],
        };
        for i in 0..5 {
            lights[10 + i] = PointLight {
                pos: [14.0 + i as f32 * 2.0, 1.5, 10.0, 7.0],
                color: [1.0, 0.6, 0.2, 1.0],
            };
        }

        let res = select_shadowed_lights(&lights, target, MAX_SHADOWED_POINT_LIGHTS, |_, _| 0.0);
        assert_eq!(res.count, MAX_SHADOWED_POINT_LIGHTS);
        assert_eq!(res.uniforms.meta[0], MAX_SHADOWED_POINT_LIGHTS as u32);
        assert_eq!(res.selected[0].light_index, 55);
        assert_eq!(res.selected[0].origin, [12.0, 2.0, 10.0]);
        assert_eq!(res.uniforms.slot_for_light(55), Some(0));

        assert_eq!(res.selected[1].light_index, 0);
        assert!((res.selected[1].origin[1] - POINT_SHADOW_GROUND_LIFT).abs() < 1e-6);
        assert_eq!(res.uniforms.slot_for_light(0), Some(1));

        assert_eq!(res.uniforms.slot_for_light(1), Some(1));
        assert!((res.selected[1].z_far - 9.5).abs() < 1e-6);
        assert!((res.uniforms.lights[1].far_bias_strength[0] - 9.5).abs() < 1e-6);

        assert_eq!(res.uniforms.slot_for_light(6), None);
        assert_eq!(res.uniforms.slot_for_light(5), None);
    }

    #[test]
    fn all_mandrake_render_shaders_validate_with_point_shadows() {
        validate_wgsl("terrain", crate::TerrainRenderer::TERRAIN_SHADER_SRC);
        validate_wgsl("occluder", crate::TerrainRenderer::OCCLUDER_SHADER_SRC);
        validate_wgsl("model", crate::ModelRenderer::MODEL_SHADER_SRC);
        validate_wgsl(
            "billboard_single",
            crate::BillboardRenderer::BILLBOARD_SHADER_SRC,
        );
        validate_wgsl(
            "billboard_multi",
            crate::BillboardRenderer::BILLBOARD_MULTI_SHADER_SRC,
        );
        validate_wgsl("reflection_edge", crate::ReflectionEdge::SHADER_SRC);
        validate_wgsl("water", crate::water::WaterShading::SHADER_SRC);
        validate_wgsl(
            "water_billboard",
            concat!(
                include_str!("../shaders/scene_uniforms.wgsl"),
                include_str!("../shaders/filter_helpers.wgsl"),
                include_str!("../shaders/billboard_atlas_single.wgsl"),
                include_str!("../shaders/billboard.wgsl"),
                include_str!("../shaders/reflection_edge_fade.wgsl"),
                include_str!("../shaders/fog.wgsl"),
                include_str!("../shaders/water_billboard.wgsl"),
            ),
        );
        validate_wgsl(
            "fire_sprite",
            crate::fire::FireShading::FIRE_SPRITE_SHADER_SRC,
        );
        validate_wgsl(
            "fire_sprite_multi",
            crate::fire::FireShading::FIRE_SPRITE_MULTI_SHADER_SRC,
        );
        validate_wgsl(
            "fire_embers",
            crate::fire::FireShading::FIRE_EMBERS_SHADER_SRC,
        );
        validate_wgsl(
            "fire_distort",
            crate::fire::FireShading::FIRE_DISTORT_SHADER_SRC,
        );
        validate_wgsl(
            "point_shadow_depth_single",
            PointLightShadowAtlas::DEPTH_SINGLE_SHADER_SRC,
        );
        validate_wgsl(
            "point_shadow_depth_multi",
            PointLightShadowAtlas::DEPTH_MULTI_SHADER_SRC,
        );

        for (name, src) in [
            (
                "point_shadow_depth_single",
                PointLightShadowAtlas::DEPTH_SINGLE_SHADER_SRC,
            ),
            (
                "point_shadow_depth_multi",
                PointLightShadowAtlas::DEPTH_MULTI_SHADER_SRC,
            ),
        ] {
            let module = naga::front::wgsl::parse_str(src).unwrap();
            let info = naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::empty(),
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name} WebGL2 validation failed: {e:?}"));
            let options = naga::back::glsl::Options {
                version: naga::back::glsl::Version::Embedded {
                    version: 300,
                    is_webgl: true,
                },
                ..Default::default()
            };
            for ep in &module.entry_points {
                let mut out = String::new();
                let pipe = naga::back::glsl::PipelineOptions {
                    shader_stage: ep.stage,
                    entry_point: ep.name.clone(),
                    multiview: None,
                };
                let mut writer = naga::back::glsl::Writer::new(
                    &mut out,
                    &module,
                    &info,
                    &options,
                    &pipe,
                    naga::proc::BoundsCheckPolicies::default(),
                )
                .unwrap_or_else(|e| panic!("{name}::{}: {e:?}", ep.name));
                writer
                    .write()
                    .unwrap_or_else(|e| panic!("{name}::{}: {e:?}", ep.name));
            }
        }
    }
}
