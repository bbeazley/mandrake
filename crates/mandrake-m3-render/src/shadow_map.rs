use std::sync::atomic::{AtomicBool, Ordering};

use bytemuck::{Pod, Zeroable};
use mandrake_render::mesh::TerrainMesh;
use mandrake_render::pipeline::RenderPipelineConfig;
use mandrake_render::vertex::{TerrainVertex, VertexLayout};
use mandrake_render::{FOG_WGSL, SCENE_UNIFORMS_WGSL, scene_constants};
use mandrake_view::m3::M3GlobalLight;
use mandrake_view::model::ModelVertex;
use wgpu::util::DeviceExt;

use crate::model::{M3GpuStaticPart, M3ModelRenderer};

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct M3ShadowMapUniforms {
    pub light_view_proj: [[f32; 4]; 4],
    pub shadow_color: [f32; 4],
    pub shadow_params: [f32; 4],
}

impl M3ShadowMapUniforms {
    pub const MAP_SIZE: u32 = 4096;

    pub fn from_light_and_target(
        light: &M3GlobalLight,
        target: [f32; 3],
        half_extent: f32,
    ) -> Self {
        Self::from_light_and_target_with_size(light, target, half_extent, Self::MAP_SIZE)
    }

    pub fn from_light_and_target_with_size(
        light: &M3GlobalLight,
        target: [f32; 3],
        half_extent: f32,
        map_size: u32,
    ) -> Self {
        let mut sun = light.sun_dir;
        if sun[1] < 0.2 {
            sun[1] = 0.2;
        }
        let len = (sun[0] * sun[0] + sun[1] * sun[1] + sun[2] * sun[2]).sqrt();
        let sun_dir = if len > 1e-5 {
            [sun[0] / len, sun[1] / len, sun[2] / len]
        } else {
            [0.4, 0.8, 0.44]
        };
        let forward = [-sun_dir[0], -sun_dir[1], -sun_dir[2]];
        let up_ref = if sun_dir[1].abs() > 0.98 {
            [0.0, 0.0, 1.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let cross = |a: [f32; 3], b: [f32; 3]| {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let norm = |v: [f32; 3]| {
            let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            if l > 1e-6 {
                [v[0] / l, v[1] / l, v[2] / l]
            } else {
                [1.0, 0.0, 0.0]
            }
        };
        let right = norm(cross(forward, up_ref));
        let up = cross(right, forward);

        let map_size = map_size.max(256) as f32;
        let extent = half_extent.clamp(6.0, 48.0);
        let texel = (2.0 * extent) / map_size;
        let rx = (dot(target, right) / texel).floor() * texel;
        let ry = (dot(target, up) / texel).floor() * texel;
        let rz = dot(target, forward);
        let center = [
            right[0] * rx + up[0] * ry + forward[0] * rz,
            right[1] * rx + up[1] * ry + forward[1] * rz,
            right[2] * rx + up[2] * ry + forward[2] * rz,
        ];

        let light_dist = 64.0f32;
        let z_near = 1.0f32;
        let z_far = 128.0f32;
        let eye = [
            center[0] + sun_dir[0] * light_dist,
            center[1] + sun_dir[1] * light_dist,
            center[2] + sun_dir[2] * light_dist,
        ];
        let view = mandrake_view::camera::Mat4::look_at_rh(eye, center, up_ref);
        let inv_ext = 1.0 / extent;
        let inv_z = 1.0 / (z_far - z_near);
        let ortho = mandrake_view::camera::Mat4 {
            cols: [
                [inv_ext, 0.0, 0.0, 0.0],
                [0.0, inv_ext, 0.0, 0.0],
                [0.0, 0.0, -inv_z, 0.0],
                [0.0, 0.0, -z_near * inv_z, 1.0],
            ],
        };
        let light_view_proj = (ortho * view).to_cols_array_2d();
        let srgb_to_lin = |c: f32| {
            let v = c.clamp(0.0, 1.0);
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        let luma = |c: [f32; 3]| c[0] * 0.299 + c[1] * 0.587 + c[2] * 0.114;
        let amb_luma = luma([
            light.shadow_color[0] + light.ambient_color[0],
            light.shadow_color[1] + light.ambient_color[1],
            light.shadow_color[2] + light.ambient_color[2],
        ]);
        let sun_luma = luma(light.sun_color) * sun_dir[1].max(0.25);
        let amb_ratio = (amb_luma / (amb_luma + sun_luma).max(1e-4)).clamp(0.0, 1.0);
        // The original engine blends shadow blobs in display space toward (shadow_color + ambient_color);
        // convert the resulting display-space attenuation to a linear-space blend alpha.
        let srgb_keep = 0.28 + 0.72 * amb_ratio;
        let shadow_alpha = (1.0 - srgb_keep.powf(2.2)).clamp(0.58, 0.76);
        let sc = [
            srgb_to_lin(light.shadow_color[0] * 0.45),
            srgb_to_lin(light.shadow_color[1] * 0.45),
            srgb_to_lin(light.shadow_color[2] * 0.45),
            shadow_alpha,
        ];
        Self {
            light_view_proj,
            shadow_color: sc,
            shadow_params: [1.0 / map_size, 0.00025, 0.88, 0.0],
        }
    }
}

pub struct M3ShadowMapRenderer {
    opaque_caster_pipeline: wgpu::RenderPipeline,
    alpha_caster_pipeline: wgpu::RenderPipeline,
    receiver_pipeline: wgpu::RenderPipeline,
    shadow_view: wgpu::TextureView,
    uniform_buffer: wgpu::Buffer,
    caster_bind_group: wgpu::BindGroup,
    receiver_bind_group: wgpu::BindGroup,
    map_size: u32,
    has_casters: AtomicBool,
}

impl M3ShadowMapRenderer {
    pub const CASTER_SHADER_SRC: &'static str = include_str!("../shaders/m3_shadow_map.wgsl");

    pub fn receiver_shader_src() -> String {
        format!(
            "{}{}{}",
            SCENE_UNIFORMS_WGSL,
            include_str!("../shaders/m3_shadow_recv.wgsl"),
            FOG_WGSL
        )
    }

    pub fn new(
        device: &wgpu::Device,
        scene_bind_group_layout: &wgpu::BindGroupLayout,
        model_renderer: &M3ModelRenderer,
        config: &RenderPipelineConfig,
    ) -> Self {
        let map_size = M3ShadowMapUniforms::MAP_SIZE.min(device.limits().max_texture_dimension_2d);
        let shadow_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("M3 Directional Shadow Map"),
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
        let shadow_view = shadow_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let cmp_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("M3 Shadow Comparison Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });

        let default_u = M3ShadowMapUniforms::from_light_and_target_with_size(
            &M3GlobalLight::default(),
            [0.0; 3],
            16.0,
            map_size,
        );
        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("M3 Shadow Map Uniform Buffer"),
            contents: bytemuck::bytes_of(&default_u),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let caster_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("M3 Shadow Caster Bind Group Layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let caster_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("M3 Shadow Caster Bind Group"),
            layout: &caster_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let receiver_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("M3 Shadow Receiver Bind Group Layout"),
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
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
            ],
        });
        let receiver_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("M3 Shadow Receiver Bind Group"),
            layout: &receiver_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&cmp_sampler),
                },
            ],
        });

        let caster_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("M3 Shadow Caster Shader"),
            source: wgpu::ShaderSource::Wgsl(Self::CASTER_SHADER_SRC.into()),
        });
        let opaque_caster_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("M3 Shadow Opaque Caster Pipeline Layout"),
            bind_group_layouts: &[
                Some(&caster_bgl),
                None,
                Some(&model_renderer.model_bind_group_layout),
            ],
            immediate_size: 0,
        });
        let alpha_caster_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("M3 Shadow Alpha Caster Pipeline Layout"),
            bind_group_layouts: &[
                Some(&caster_bgl),
                Some(&model_renderer.texture_bind_group_layout),
                Some(&model_renderer.model_bind_group_layout),
            ],
            immediate_size: 0,
        });
        let caster_depth = Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState {
                constant: 1,
                slope_scale: 0.5,
                clamp: 0.0,
            },
        });
        let caster_primitive = wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            polygon_mode: wgpu::PolygonMode::Fill,
            unclipped_depth: false,
            conservative: false,
        };
        let opaque_caster_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("M3 Shadow Opaque Caster Pipeline"),
                layout: Some(&opaque_caster_layout),
                vertex: wgpu::VertexState {
                    module: &caster_shader,
                    entry_point: Some("vs_opaque"),
                    buffers: &[Some(ModelVertex::desc())],
                    compilation_options: Default::default(),
                },
                fragment: None,
                primitive: caster_primitive,
                depth_stencil: caster_depth.clone(),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });
        let alpha_caster_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("M3 Shadow Alpha Caster Pipeline"),
                layout: Some(&alpha_caster_layout),
                vertex: wgpu::VertexState {
                    module: &caster_shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(ModelVertex::desc())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &caster_shader,
                    entry_point: Some("fs_main"),
                    targets: &[],
                    compilation_options: Default::default(),
                }),
                primitive: caster_primitive,
                depth_stencil: caster_depth,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });

        let receiver_shader_src = Self::receiver_shader_src();
        let receiver_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("M3 Shadow Receiver Shader"),
            source: wgpu::ShaderSource::Wgsl(receiver_shader_src.into()),
        });
        let receiver_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("M3 Shadow Receiver Pipeline Layout"),
            bind_group_layouts: &[Some(scene_bind_group_layout), Some(&receiver_bgl)],
            immediate_size: 0,
        });
        let constants = scene_constants(config.target_format);
        let receiver_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("M3 Shadow Receiver Pipeline"),
            layout: Some(&receiver_layout),
            vertex: wgpu::VertexState {
                module: &receiver_shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(TerrainVertex::desc())],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &receiver_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants,
                    ..Default::default()
                },
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: Some(wgpu::Face::Back),
                polygon_mode: wgpu::PolygonMode::Fill,
                unclipped_depth: false,
                conservative: false,
            },
            depth_stencil: config.depth_format.map(|format| wgpu::DepthStencilState {
                format,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState {
                    constant: -2,
                    slope_scale: -1.0,
                    clamp: 0.0,
                },
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        Self {
            opaque_caster_pipeline,
            alpha_caster_pipeline,
            receiver_pipeline,
            shadow_view,
            uniform_buffer,
            caster_bind_group,
            receiver_bind_group,
            map_size,
            has_casters: AtomicBool::new(false),
        }
    }

    pub fn update(
        &self,
        queue: &wgpu::Queue,
        light: &M3GlobalLight,
        target: [f32; 3],
        half_extent: f32,
    ) {
        let u = M3ShadowMapUniforms::from_light_and_target_with_size(
            light,
            target,
            half_extent,
            self.map_size,
        );
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&u));
    }

    pub fn render_shadow_map<'a>(
        &'a self,
        encoder: &mut wgpu::CommandEncoder,
        draws: &'a [(&'a M3GpuStaticPart, &'a wgpu::Buffer, &'a wgpu::BindGroup)],
    ) {
        if draws.is_empty() {
            self.has_casters.store(false, Ordering::Relaxed);
            return;
        }
        self.has_casters.store(true, Ordering::Relaxed);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("M3 Shadow Map Pass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.shadow_view,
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
        pass.set_bind_group(0, &self.caster_bind_group, &[]);
        let mut current_alpha: Option<bool> = None;
        let mut last_tex: Option<&wgpu::BindGroup> = None;
        let mut last_inst: Option<&wgpu::BindGroup> = None;
        let mut last_vb: Option<&wgpu::Buffer> = None;
        let mut last_ib: Option<&wgpu::Buffer> = None;
        for &(part, vertex_buffer, instance_bg) in draws {
            if current_alpha != Some(part.alpha_tested) {
                if part.alpha_tested {
                    pass.set_pipeline(&self.alpha_caster_pipeline);
                } else {
                    pass.set_pipeline(&self.opaque_caster_pipeline);
                }
                current_alpha = Some(part.alpha_tested);
                last_tex = None;
                last_inst = None;
            }
            if part.alpha_tested && last_tex != Some(&part.texture_bind_group) {
                pass.set_bind_group(1, &part.texture_bind_group, &[]);
                last_tex = Some(&part.texture_bind_group);
            }
            if last_inst != Some(instance_bg) {
                pass.set_bind_group(2, instance_bg, &[]);
                last_inst = Some(instance_bg);
            }
            if last_vb != Some(vertex_buffer) {
                pass.set_vertex_buffer(0, vertex_buffer.slice(..));
                last_vb = Some(vertex_buffer);
            }
            if last_ib != Some(&part.index_buffer) {
                pass.set_index_buffer(part.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                last_ib = Some(&part.index_buffer);
            }
            pass.draw_indexed(0..part.index_count, 0, 0..1);
        }
    }

    pub fn draw_on_terrain<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        terrain_mesh: &'a TerrainMesh,
        vertex_buffer: &'a wgpu::Buffer,
    ) {
        if !self.has_casters.load(Ordering::Relaxed) || terrain_mesh.num_indices == 0 {
            return;
        }
        pass.set_pipeline(&self.receiver_pipeline);
        pass.set_bind_group(0, scene_bind_group, &[]);
        pass.set_bind_group(1, &self.receiver_bind_group, &[]);
        pass.set_vertex_buffer(0, vertex_buffer.slice(..));
        pass.set_index_buffer(
            terrain_mesh.index_buffer.slice(..),
            wgpu::IndexFormat::Uint32,
        );
        pass.draw_indexed(0..terrain_mesh.num_indices, 0, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m3_shadow_map_wgsl_parses_cleanly() {
        let shadow_caster = naga::front::wgsl::parse_str(M3ShadowMapRenderer::CASTER_SHADER_SRC);
        assert!(
            shadow_caster.is_ok(),
            "M3 shadow caster WGSL parse failed: {:?}",
            shadow_caster.err()
        );
        let shadow_recv_src = M3ShadowMapRenderer::receiver_shader_src();
        let shadow_recv = naga::front::wgsl::parse_str(&shadow_recv_src);
        assert!(
            shadow_recv.is_ok(),
            "M3 shadow receiver WGSL parse failed: {:?}",
            shadow_recv.err()
        );
    }

    #[test]
    fn shadow_map_uniforms_preserve_alpha_and_tinted_floor() {
        let light = M3GlobalLight::default();
        let u = M3ShadowMapUniforms::from_light_and_target(&light, [0.0; 3], 24.0);
        assert!(u.shadow_color[3] >= 0.58 && u.shadow_color[3] <= 0.76);
        assert!(u.shadow_color[0] >= 0.0 && u.shadow_color[0] < 0.05);

        let overcast = M3GlobalLight {
            ambient_color: [0.55, 0.55, 0.55],
            sun_color: [0.45, 0.45, 0.45],
            ..light
        };
        let harsh_sun = M3GlobalLight {
            ambient_color: [0.10, 0.10, 0.10],
            sun_color: [0.95, 0.90, 0.80],
            ..light
        };
        let u_overcast = M3ShadowMapUniforms::from_light_and_target(&overcast, [0.0; 3], 24.0);
        let u_harsh = M3ShadowMapUniforms::from_light_and_target(&harsh_sun, [0.0; 3], 24.0);
        assert!(u_overcast.shadow_color[3] < u_harsh.shadow_color[3]);
    }

    #[test]
    fn shadow_map_uniforms_scale_texel_size_and_clamp_tight_extent() {
        let light = M3GlobalLight::default();
        assert_eq!(M3ShadowMapUniforms::MAP_SIZE, 4096);

        let u_default = M3ShadowMapUniforms::from_light_and_target(&light, [1.0, 0.0, 2.0], 10.0);
        let u_explicit = M3ShadowMapUniforms::from_light_and_target_with_size(
            &light,
            [1.0, 0.0, 2.0],
            10.0,
            4096,
        );
        assert_eq!(u_default, u_explicit);
        assert!((u_default.shadow_params[0] - 1.0 / 4096.0).abs() < 1e-7);

        let u_half = M3ShadowMapUniforms::from_light_and_target_with_size(
            &light,
            [1.0, 0.0, 2.0],
            10.0,
            2048,
        );
        assert!((u_half.shadow_params[0] - 1.0 / 2048.0).abs() < 1e-7);

        let u_clamped_low = M3ShadowMapUniforms::from_light_and_target(&light, [0.0; 3], 2.0);
        let u_min = M3ShadowMapUniforms::from_light_and_target(&light, [0.0; 3], 6.0);
        assert_eq!(u_clamped_low.light_view_proj, u_min.light_view_proj);

        let u_clamped_high = M3ShadowMapUniforms::from_light_and_target(&light, [0.0; 3], 80.0);
        let u_max = M3ShadowMapUniforms::from_light_and_target(&light, [0.0; 3], 48.0);
        assert_eq!(u_clamped_high.light_view_proj, u_max.light_view_proj);

        let u_tight = M3ShadowMapUniforms::from_light_and_target(&light, [0.0; 3], 8.0);
        let u_wide = M3ShadowMapUniforms::from_light_and_target(&light, [0.0; 3], 24.0);
        assert!(
            u_tight.light_view_proj[0][0].abs() > u_wide.light_view_proj[0][0].abs() * 2.5,
            "tighter frustum should increase light-space scale for finer texel density"
        );
    }
}
