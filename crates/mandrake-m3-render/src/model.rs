use std::sync::Mutex;

use bytemuck::{Pod, Zeroable};
use mandrake_render::detail::build_rgba_mip_chain;
use mandrake_render::model::MODEL_TEXTURE_ANISOTROPY;
use mandrake_render::pipeline::RenderPipelineConfig;
use mandrake_render::vertex::VertexLayout;
use mandrake_render::{FOG_WGSL, SCENE_UNIFORMS_WGSL, scene_constants};
use mandrake_view::m3::M3GlobalLight;
use mandrake_view::model::ModelVertex;
use wgpu::util::DeviceExt;

use crate::util::{normalize_vec3, validate_rgba_texture};

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct M3LightUniforms {
    pub shadow_color: [f32; 4],
    pub ambient_color: [f32; 4],
    pub sun_dir: [f32; 4],
    pub sun_color: [f32; 4],
    pub fill_dir: [f32; 4],
    pub fill_color: [f32; 4],
}

impl From<&M3GlobalLight> for M3LightUniforms {
    fn from(light: &M3GlobalLight) -> Self {
        let sun = normalize_vec3(light.sun_dir, [0.0, 1.0, 0.0]);
        let fill = normalize_vec3(light.fill_dir, [0.0, 1.0, 0.0]);
        Self {
            shadow_color: [
                light.shadow_color[0],
                light.shadow_color[1],
                light.shadow_color[2],
                1.0,
            ],
            ambient_color: [
                light.ambient_color[0],
                light.ambient_color[1],
                light.ambient_color[2],
                1.0,
            ],
            sun_dir: [sun[0], sun[1], sun[2], 0.0],
            sun_color: [
                light.sun_color[0],
                light.sun_color[1],
                light.sun_color[2],
                1.0,
            ],
            fill_dir: [fill[0], fill[1], fill[2], 0.0],
            fill_color: [
                light.fill_color[0],
                light.fill_color[1],
                light.fill_color[2],
                1.0,
            ],
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct M3ModelUniforms {
    pub model_matrix: [[f32; 4]; 4],
    pub tint: [f32; 4],
}

impl M3ModelUniforms {
    pub fn from_matrix(model_matrix: [[f32; 4]; 4]) -> Self {
        Self {
            model_matrix,
            tint: [1.0, 1.0, 1.0, 1.0],
        }
    }
}

pub struct M3GpuStaticPart {
    pub index_buffer: wgpu::Buffer,
    pub index_count: u32,
    pub texture_bind_group: wgpu::BindGroup,
    pub alpha_tested: bool,
}

pub struct M3ModelRenderer {
    pub pipeline: wgpu::RenderPipeline,
    pub alpha_pipeline: wgpu::RenderPipeline,
    pub texture_bind_group_layout: wgpu::BindGroupLayout,
    pub model_bind_group_layout: wgpu::BindGroupLayout,
    pub light_bind_group_layout: wgpu::BindGroupLayout,
    pub light_buffer: wgpu::Buffer,
    pub light_bind_group: wgpu::BindGroup,
    pub default_texture_bind_group: wgpu::BindGroup,
    default_mask_view: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
    pending_texture_alpha: Mutex<Vec<(wgpu::BindGroup, bool)>>,
}

impl M3ModelRenderer {
    pub fn shader_src() -> String {
        format!(
            "{}{}{}",
            SCENE_UNIFORMS_WGSL,
            include_str!("../shaders/m3_model.wgsl"),
            FOG_WGSL
        )
    }

    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene_bind_group_layout: &wgpu::BindGroupLayout,
        config: &RenderPipelineConfig,
    ) -> Self {
        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("M3 Model Texture Bind Group Layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                ],
            });

        let model_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("M3 Model Uniform Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

        let light_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("M3 Light Uniform Bind Group Layout"),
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
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("M3 Model Sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: MODEL_TEXTURE_ANISOTROPY,
            ..Default::default()
        });

        let default_light = M3LightUniforms::from(&M3GlobalLight::default());
        let light_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("M3 Global Light Buffer"),
            contents: bytemuck::bytes_of(&default_light),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let default_env_view = Self::upload_rgba_texture_view(
            device,
            queue,
            1,
            1,
            &[0, 0, 0, 255],
            "M3 Default Envmap",
        );
        let light_bind_group = Self::create_light_bind_group(
            device,
            &light_bind_group_layout,
            &light_buffer,
            &default_env_view,
            &sampler,
        );

        let default_mask_view = Self::upload_rgba_texture_view(
            device,
            queue,
            1,
            1,
            &[0, 0, 0, 255],
            "M3 Default Material Mask",
        );

        let default_texture_bind_group = Self::create_texture_bind_group_with(
            device,
            queue,
            &texture_bind_group_layout,
            &sampler,
            1,
            1,
            &[255, 255, 255, 255],
            &default_mask_view,
        );

        let shader_src = Self::shader_src();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("M3 Model Shader"),
            source: wgpu::ShaderSource::Wgsl(shader_src.into()),
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("M3 Model Pipeline Layout"),
            bind_group_layouts: &[
                Some(scene_bind_group_layout),
                Some(&texture_bind_group_layout),
                Some(&model_bind_group_layout),
                Some(&light_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let constants = scene_constants(config.target_format);
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("M3 Model Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(ModelVertex::desc())],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.target_format,
                    blend: Some(wgpu::BlendState::REPLACE),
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
                cull_mode: None,
                polygon_mode: wgpu::PolygonMode::Fill,
                unclipped_depth: false,
                conservative: false,
            },
            depth_stencil: config.depth_format.map(|format| wgpu::DepthStencilState {
                format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let alpha_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("M3 Model Translucent Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(ModelVertex::desc())],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main_translucent"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: scene_constants(config.target_format),
                    ..Default::default()
                },
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                polygon_mode: wgpu::PolygonMode::Fill,
                unclipped_depth: false,
                conservative: false,
            },
            depth_stencil: config.depth_format.map(|format| wgpu::DepthStencilState {
                format,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        Self {
            pipeline,
            alpha_pipeline,
            texture_bind_group_layout,
            model_bind_group_layout,
            light_bind_group_layout,
            light_buffer,
            light_bind_group,
            default_texture_bind_group,
            default_mask_view,
            sampler,
            pending_texture_alpha: Mutex::new(Vec::new()),
        }
    }

    pub fn update_light(&self, queue: &wgpu::Queue, light: &M3GlobalLight) {
        let u = M3LightUniforms::from(light);
        queue.write_buffer(&self.light_buffer, 0, bytemuck::bytes_of(&u));
    }

    pub fn set_envmap(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) {
        let env_view =
            Self::upload_rgba_texture_view(device, queue, width, height, rgba, "M3 Envmap");
        self.light_bind_group = Self::create_light_bind_group(
            device,
            &self.light_bind_group_layout,
            &self.light_buffer,
            &env_view,
            &self.sampler,
        );
    }

    fn create_light_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        light_buffer: &wgpu::Buffer,
        env_view: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("M3 Global Light Bind Group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: light_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(env_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    }

    fn upload_rgba_texture_view(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        rgba: &[u8],
        label: &str,
    ) -> wgpu::TextureView {
        let fallback = [255u8, 255, 255, 255];
        let (w, h, pixels) = if validate_rgba_texture(device, width, height, rgba) {
            (width, height, rgba)
        } else {
            (1u32, 1u32, &fallback[..])
        };
        let mip_levels = build_rgba_mip_chain(w, h, pixels.to_vec())
            .unwrap_or_else(|| vec![(1, 1, fallback.to_vec())]);
        let (base_w, base_h) = (mip_levels[0].0, mip_levels[0].1);
        let size = wgpu::Extent3d {
            width: base_w,
            height: base_h,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size,
            mip_level_count: mip_levels.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // Model textures are modulated with display-space vertex lighting like OpenGL GL_MODULATE.
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (level, (lw, lh, level_pixels)) in mip_levels.iter().enumerate() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                level_pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(*lw * 4),
                    rows_per_image: Some(*lh),
                },
                wgpu::Extent3d {
                    width: *lw,
                    height: *lh,
                    depth_or_array_layers: 1,
                },
            );
        }
        texture.create_view(&wgpu::TextureViewDescriptor::default())
    }

    #[allow(clippy::too_many_arguments)]
    fn create_texture_bind_group_with(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        width: u32,
        height: u32,
        rgba: &[u8],
        mask_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let view =
            Self::upload_rgba_texture_view(device, queue, width, height, rgba, "M3 Model Texture");
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("M3 Model Texture Bind Group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(mask_view),
                },
            ],
        })
    }

    pub fn create_texture_bind_group(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> wgpu::BindGroup {
        self.create_texture_bind_group_with_mask(device, queue, width, height, rgba, None)
    }

    pub fn create_texture_bind_group_with_mask(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        rgba: &[u8],
        mask: Option<(u32, u32, &[u8])>,
    ) -> wgpu::BindGroup {
        let valid = validate_rgba_texture(device, width, height, rgba);
        let alpha_tested = valid && rgba.as_chunks::<4>().0.iter().any(|px| px[3] < 128);
        let uploaded_mask = mask.map(|(mw, mh, mrgba)| {
            Self::upload_rgba_texture_view(device, queue, mw, mh, mrgba, "M3 Model Material Mask")
        });
        let mask_view = uploaded_mask.as_ref().unwrap_or(&self.default_mask_view);
        let bg = Self::create_texture_bind_group_with(
            device,
            queue,
            &self.texture_bind_group_layout,
            &self.sampler,
            width,
            height,
            rgba,
            mask_view,
        );
        if let Ok(mut pending) = self.pending_texture_alpha.lock() {
            if pending.len() >= 64 {
                pending.clear();
            }
            pending.push((bg.clone(), alpha_tested));
        }
        bg
    }

    pub fn create_instance_bind_group(
        &self,
        device: &wgpu::Device,
        uniforms: &M3ModelUniforms,
    ) -> wgpu::BindGroup {
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("M3 Model Instance Buffer"),
            contents: bytemuck::bytes_of(uniforms),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("M3 Model Instance Bind Group"),
            layout: &self.model_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        })
    }

    pub fn create_dynamic_instance_bind_group(
        &self,
        device: &wgpu::Device,
        uniforms: &M3ModelUniforms,
    ) -> (wgpu::Buffer, wgpu::BindGroup) {
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("M3 Dynamic Model Instance Buffer"),
            contents: bytemuck::bytes_of(uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("M3 Dynamic Model Instance Bind Group"),
            layout: &self.model_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        (buffer, bind_group)
    }

    pub fn update_dynamic_instance(
        &self,
        queue: &wgpu::Queue,
        buffer: &wgpu::Buffer,
        uniforms: &M3ModelUniforms,
    ) {
        let bytes = bytemuck::bytes_of(uniforms);
        if bytes.len() as u64 <= buffer.size() {
            queue.write_buffer(buffer, 0, bytes);
        }
    }

    pub fn upload_static_part(
        &self,
        device: &wgpu::Device,
        indices: &[u32],
        texture_bind_group: wgpu::BindGroup,
    ) -> M3GpuStaticPart {
        let alpha_tested = self
            .pending_texture_alpha
            .lock()
            .ok()
            .and_then(|mut pending| {
                let pos = pending
                    .iter()
                    .rposition(|(bg, _)| bg == &texture_bind_group)?;
                Some(pending.swap_remove(pos).1)
            })
            .unwrap_or(true);
        self.upload_static_part_with_alpha(device, indices, texture_bind_group, alpha_tested)
    }

    pub fn upload_static_part_with_alpha(
        &self,
        device: &wgpu::Device,
        indices: &[u32],
        texture_bind_group: wgpu::BindGroup,
        alpha_tested: bool,
    ) -> M3GpuStaticPart {
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("M3 Model Static Index Buffer"),
            contents: bytemuck::cast_slice(indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        M3GpuStaticPart {
            index_buffer,
            index_count: indices.len() as u32,
            texture_bind_group,
            alpha_tested,
        }
    }

    pub fn upload_vertices(&self, device: &wgpu::Device, vertices: &[ModelVertex]) -> wgpu::Buffer {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("M3 Model Pose Vertex Buffer"),
            contents: bytemuck::cast_slice(vertices),
            usage: wgpu::BufferUsages::VERTEX,
        })
    }

    pub fn create_dynamic_vertex_buffer(
        &self,
        device: &wgpu::Device,
        capacity_bytes: usize,
    ) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("M3 Dynamic Pose Vertex Buffer"),
            size: capacity_bytes.max(std::mem::size_of::<ModelVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub fn update_dynamic_vertices(
        &self,
        queue: &wgpu::Queue,
        buffer: &wgpu::Buffer,
        vertices: &[ModelVertex],
    ) {
        if vertices.is_empty() {
            return;
        }
        let bytes = bytemuck::cast_slice(vertices);
        if bytes.len() as u64 <= buffer.size() {
            queue.write_buffer(buffer, 0, bytes);
        }
    }

    pub fn draw_posed_instances<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        draws: &'a [(&'a M3GpuStaticPart, &'a wgpu::Buffer, &'a wgpu::BindGroup)],
    ) {
        self.draw_posed_instances_with_pipeline(&self.pipeline, pass, scene_bind_group, draws);
    }

    pub fn draw_posed_instances_translucent<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        draws: &'a [(&'a M3GpuStaticPart, &'a wgpu::Buffer, &'a wgpu::BindGroup)],
    ) {
        self.draw_posed_instances_with_pipeline(
            &self.alpha_pipeline,
            pass,
            scene_bind_group,
            draws,
        );
    }

    fn draw_posed_instances_with_pipeline<'a>(
        &'a self,
        pipeline: &'a wgpu::RenderPipeline,
        pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
        draws: &'a [(&'a M3GpuStaticPart, &'a wgpu::Buffer, &'a wgpu::BindGroup)],
    ) {
        if draws.is_empty() {
            return;
        }
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, scene_bind_group, &[]);
        pass.set_bind_group(3, &self.light_bind_group, &[]);
        let mut last_tex: Option<&wgpu::BindGroup> = None;
        let mut last_inst: Option<&wgpu::BindGroup> = None;
        let mut last_vb: Option<&wgpu::Buffer> = None;
        let mut last_ib: Option<&wgpu::Buffer> = None;
        for &(part, vertex_buffer, instance_bg) in draws {
            if last_tex != Some(&part.texture_bind_group) {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m3_model_wgsl_parses_cleanly() {
        let src = M3ModelRenderer::shader_src();
        let module = naga::front::wgsl::parse_str(&src);
        assert!(
            module.is_ok(),
            "M3 model WGSL parse failed: {:?}",
            module.err()
        );
    }

    #[test]
    fn light_uniforms_pre_normalize_directions() {
        let light = M3GlobalLight {
            sun_dir: [3.0, 4.0, 0.0],
            fill_dir: [0.0, 0.0, 0.0],
            ..M3GlobalLight::default()
        };
        let u = M3LightUniforms::from(&light);
        assert!((u.sun_dir[0] - 0.6).abs() < 1e-6);
        assert!((u.sun_dir[1] - 0.8).abs() < 1e-6);
        assert!((u.fill_dir[1] - 1.0).abs() < 1e-6);
    }
}
