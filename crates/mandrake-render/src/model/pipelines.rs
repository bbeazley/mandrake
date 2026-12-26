use super::{
    DEPTH_KEY_LAYOUT, MODEL_TEXTURE_ANISOTROPY, ModelRenderer, ModelUniforms, ModelVertex,
    OwnedTexture,
};
use crate::pipeline::RenderPipelineConfig;
use crate::vertex::VertexLayout;
use std::sync::Mutex;
use wgpu::util::DeviceExt;

pub(super) struct ModelPipelines {
    pipeline: wgpu::RenderPipeline,
    tfl_opaque_pipeline: wgpu::RenderPipeline,
    translucent_pipeline: wgpu::RenderPipeline,
    keyed_pipeline: wgpu::RenderPipeline,
    depth_only_pipeline: wgpu::RenderPipeline,
    keyed_depth_only_pipeline: wgpu::RenderPipeline,
    interface_depth_only_pipeline: Option<wgpu::RenderPipeline>,
    interface_keyed_depth_only_pipeline: Option<wgpu::RenderPipeline>,
    category2_pipeline: wgpu::RenderPipeline,
    reflection_pipeline: wgpu::RenderPipeline,
    soft_reflection_pipeline: wgpu::RenderPipeline,
    target_format: wgpu::TextureFormat,
    depth_format: Option<wgpu::TextureFormat>,
    reflection_format: wgpu::TextureFormat,
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    model_bind_group_layout: wgpu::BindGroupLayout,
    default_texture_bind_group: wgpu::BindGroup,
    default_texture: std::sync::Arc<OwnedTexture>,
    surface_sampler: wgpu::Sampler,
}

struct ModelPipelineDesc<'a> {
    config: &'a RenderPipelineConfig,
    layout: &'a wgpu::PipelineLayout,
    shader: &'a wgpu::ShaderModule,
    label: &'a str,
    blend: wgpu::BlendState,
    write_mask: wgpu::ColorWrites,
    depth_write_enabled: bool,
    depth_compare: wgpu::CompareFunction,
    vertex_entry: &'a str,
    fragment_entry: &'a str,
}

impl ModelRenderer {
    pub const MODEL_SHADER_SRC: &'static str = concat!(
        include_str!("../../shaders/scene_uniforms.wgsl"),
        include_str!("../../shaders/filter_helpers.wgsl"),
        include_str!("../../shaders/model.wgsl"),
        include_str!("../../shaders/reflection_edge_fade.wgsl"),
        include_str!("../../shaders/fog.wgsl")
    );

    fn create_pipeline(
        device: &wgpu::Device,
        config: &RenderPipelineConfig,
        layout: &wgpu::PipelineLayout,
        shader: &wgpu::ShaderModule,
        label: &str,
        (blend, write_mask): (wgpu::BlendState, wgpu::ColorWrites),
        depth_write_enabled: bool,
    ) -> wgpu::RenderPipeline {
        Self::create_pipeline_with(
            device,
            &ModelPipelineDesc {
                config,
                layout,
                shader,
                label,
                blend,
                write_mask,
                depth_write_enabled,
                depth_compare: wgpu::CompareFunction::Less,
                vertex_entry: "vs_main",
                fragment_entry: "fs_main",
            },
        )
    }

    fn create_pipeline_with(
        device: &wgpu::Device,
        desc: &ModelPipelineDesc<'_>,
    ) -> wgpu::RenderPipeline {
        let depth_stencil = desc
            .config
            .depth_format
            .map(|format| wgpu::DepthStencilState {
                format,
                depth_write_enabled: Some(desc.depth_write_enabled),
                depth_compare: Some(desc.depth_compare),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            });
        let keyed_buffers = [Some(ModelVertex::desc()), Some(DEPTH_KEY_LAYOUT)];
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(desc.label),
            layout: Some(desc.layout),
            vertex: wgpu::VertexState {
                module: desc.shader,
                entry_point: Some(desc.vertex_entry),
                buffers: if desc.vertex_entry == "vs_keyed" {
                    &keyed_buffers
                } else {
                    &keyed_buffers[..1]
                },
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: desc.shader,
                entry_point: Some(desc.fragment_entry),
                targets: &[Some(wgpu::ColorTargetState {
                    format: desc.config.target_format,
                    blend: Some(desc.blend),
                    write_mask: desc.write_mask,
                })],
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: crate::scene_constants(desc.config.target_format),
                    ..Default::default()
                },
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    }

    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, config: &RenderPipelineConfig) -> Self {
        Self::with_reflection_format(
            device,
            queue,
            config,
            config.target_format.remove_srgb_suffix(),
        )
    }

    pub(crate) fn create_model_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Model Uniform Bind Group Layout"),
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
        })
    }

    pub fn with_reflection_format(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        config: &RenderPipelineConfig,
        reflection_format: wgpu::TextureFormat,
    ) -> Self {
        let uniform_bind_group_layout =
            crate::point_shadow::scene_uniform_bind_group_layout(device);

        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Model Texture Bind Group Layout"),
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
                ],
            });

        let model_bind_group_layout = Self::create_model_bind_group_layout(device);

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Model Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&texture_bind_group_layout),
                Some(&model_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Model WGSL Shader"),
            source: wgpu::ShaderSource::Wgsl(Self::MODEL_SHADER_SRC.into()),
        });

        let pipeline = Self::create_pipeline(
            device,
            config,
            &pipeline_layout,
            &shader,
            "Model Render Pipeline",
            (wgpu::BlendState::REPLACE, wgpu::ColorWrites::ALL),
            true,
        );
        let tfl_opaque_pipeline = Self::create_pipeline_with(
            device,
            &ModelPipelineDesc {
                config,
                layout: &pipeline_layout,
                shader: &shader,
                label: "Model TFL Opaque Render Pipeline",
                blend: wgpu::BlendState::ALPHA_BLENDING,
                write_mask: wgpu::ColorWrites::ALL,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::LessEqual,
                vertex_entry: "vs_main",
                fragment_entry: "fs_main",
            },
        );
        let refl_config = RenderPipelineConfig {
            target_format: reflection_format,
            ..*config
        };
        let refl_frag = if reflection_format.is_srgb() {
            "fs_main"
        } else {
            "fs_media_display"
        };
        let translucent_pipeline = Self::create_pipeline_with(
            device,
            &ModelPipelineDesc {
                config: &refl_config,
                layout: &pipeline_layout,
                shader: &shader,
                label: "Model Translucent Render Pipeline",
                blend: wgpu::BlendState::ALPHA_BLENDING,
                write_mask: wgpu::ColorWrites::ALL,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::LessEqual,
                vertex_entry: "vs_main",
                fragment_entry: refl_frag,
            },
        );
        let keyed_pipeline = Self::create_pipeline_with(
            device,
            &ModelPipelineDesc {
                config: &refl_config,
                layout: &pipeline_layout,
                shader: &shader,
                label: "Model Keyed Translucent Render Pipeline",
                blend: wgpu::BlendState::ALPHA_BLENDING,
                write_mask: wgpu::ColorWrites::ALL,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::LessEqual,
                vertex_entry: "vs_keyed",
                fragment_entry: refl_frag,
            },
        );
        let depth_only_pipeline = Self::create_pipeline(
            device,
            config,
            &pipeline_layout,
            &shader,
            "Model Depth-Only Pipeline",
            (wgpu::BlendState::REPLACE, wgpu::ColorWrites::empty()),
            true,
        );
        let keyed_depth_only_pipeline = Self::create_pipeline_with(
            device,
            &ModelPipelineDesc {
                config,
                layout: &pipeline_layout,
                shader: &shader,
                label: "Model Keyed Depth-Only Pipeline",
                blend: wgpu::BlendState::REPLACE,
                write_mask: wgpu::ColorWrites::empty(),
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::LessEqual,
                vertex_entry: "vs_keyed",
                fragment_entry: "fs_main",
            },
        );
        let (interface_depth_only_pipeline, interface_keyed_depth_only_pipeline) =
            if reflection_format != config.target_format {
                (
                    Some(Self::create_pipeline(
                        device,
                        &refl_config,
                        &pipeline_layout,
                        &shader,
                        "Model Interface Depth-Only Pipeline",
                        (wgpu::BlendState::REPLACE, wgpu::ColorWrites::empty()),
                        true,
                    )),
                    Some(Self::create_pipeline_with(
                        device,
                        &ModelPipelineDesc {
                            config: &refl_config,
                            layout: &pipeline_layout,
                            shader: &shader,
                            label: "Model Interface Keyed Depth-Only Pipeline",
                            blend: wgpu::BlendState::REPLACE,
                            write_mask: wgpu::ColorWrites::empty(),
                            depth_write_enabled: true,
                            depth_compare: wgpu::CompareFunction::LessEqual,
                            vertex_entry: "vs_keyed",
                            fragment_entry: "fs_main",
                        },
                    )),
                )
            } else {
                (None, None)
            };
        let category2_pipeline = Self::create_pipeline(
            device,
            config,
            &pipeline_layout,
            &shader,
            "Model Category 2 Pipeline",
            (wgpu::BlendState::REPLACE, wgpu::ColorWrites::ALL),
            false,
        );
        let reflection_pipeline = Self::create_pipeline_with(
            device,
            &ModelPipelineDesc {
                config: &refl_config,
                layout: &pipeline_layout,
                shader: &shader,
                label: "Model Reflection Pipeline",
                blend: wgpu::BlendState::ALPHA_BLENDING,
                write_mask: wgpu::ColorWrites::ALL,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::Always,
                vertex_entry: "vs_reflection",
                fragment_entry: refl_frag,
            },
        );
        let soft_refl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Model Soft Reflection Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&texture_bind_group_layout),
                Some(&model_bind_group_layout),
                Some(&crate::reflection_edge::ReflectionEdge::bind_group_layout(
                    device,
                )),
            ],
            immediate_size: 0,
        });
        let soft_reflection_pipeline = Self::create_pipeline_with(
            device,
            &ModelPipelineDesc {
                config: &refl_config,
                layout: &soft_refl_layout,
                shader: &shader,
                label: "Model Soft Reflection Pipeline",
                blend: wgpu::BlendState::ALPHA_BLENDING,
                write_mask: wgpu::ColorWrites::ALL,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::Always,
                vertex_entry: "vs_reflection",
                fragment_entry: if reflection_format.is_srgb() {
                    "fs_main_soft"
                } else {
                    "fs_media_display_soft"
                },
            },
        );

        let default_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Default Model Texture"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &default_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[255, 255, 255, 255],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let default_view = default_texture.create_view(&wgpu::TextureViewDescriptor::default());
        #[allow(clippy::arc_with_non_send_sync)]
        let default_texture = std::sync::Arc::new(OwnedTexture(default_texture));
        let default_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Model Default Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let default_texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Model Default Texture Bind Group"),
            layout: &texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&default_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&default_sampler),
                },
            ],
        });
        let surface_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Model Surface Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: MODEL_TEXTURE_ANISOTROPY,
            ..Default::default()
        });

        Self::with_pipelines(
            device,
            ModelPipelines {
                pipeline,
                tfl_opaque_pipeline,
                translucent_pipeline,
                keyed_pipeline,
                depth_only_pipeline,
                keyed_depth_only_pipeline,
                interface_depth_only_pipeline,
                interface_keyed_depth_only_pipeline,
                category2_pipeline,
                reflection_pipeline,
                soft_reflection_pipeline,
                target_format: config.target_format,
                depth_format: config.depth_format,
                reflection_format,
                uniform_bind_group_layout,
                texture_bind_group_layout,
                model_bind_group_layout,
                default_texture_bind_group,
                default_texture,
                surface_sampler,
            },
        )
    }

    pub fn sharing_pipelines(&self, device: &wgpu::Device, _queue: &wgpu::Queue) -> Self {
        Self::with_pipelines(
            device,
            ModelPipelines {
                pipeline: self.pipeline.clone(),
                tfl_opaque_pipeline: self.tfl_opaque_pipeline.clone(),
                translucent_pipeline: self.translucent_pipeline.clone(),
                keyed_pipeline: self.keyed_pipeline.clone(),
                depth_only_pipeline: self.depth_only_pipeline.clone(),
                keyed_depth_only_pipeline: self.keyed_depth_only_pipeline.clone(),
                interface_depth_only_pipeline: self.interface_depth_only_pipeline.clone(),
                interface_keyed_depth_only_pipeline: self
                    .interface_keyed_depth_only_pipeline
                    .clone(),
                category2_pipeline: self.category2_pipeline.clone(),
                reflection_pipeline: self.reflection_pipeline.clone(),
                soft_reflection_pipeline: self.soft_reflection_pipeline.clone(),
                target_format: self.target_format,
                depth_format: self.depth_format,
                reflection_format: self.reflection_format,
                uniform_bind_group_layout: self.uniform_bind_group_layout.clone(),
                texture_bind_group_layout: self.texture_bind_group_layout.clone(),
                model_bind_group_layout: self.model_bind_group_layout.clone(),
                default_texture_bind_group: self.default_texture_bind_group.clone(),
                default_texture: self._default_texture.clone(),
                surface_sampler: self.surface_sampler.clone(),
            },
        )
    }

    fn with_pipelines(device: &wgpu::Device, pipelines: ModelPipelines) -> Self {
        let ModelPipelines {
            pipeline,
            tfl_opaque_pipeline,
            translucent_pipeline,
            keyed_pipeline,
            depth_only_pipeline,
            keyed_depth_only_pipeline,
            interface_depth_only_pipeline,
            interface_keyed_depth_only_pipeline,
            category2_pipeline,
            reflection_pipeline,
            soft_reflection_pipeline,
            target_format,
            depth_format,
            reflection_format,
            uniform_bind_group_layout,
            texture_bind_group_layout,
            model_bind_group_layout,
            default_texture_bind_group,
            default_texture,
            surface_sampler,
        } = pipelines;

        let default_uniforms = ModelUniforms::default();
        let default_model_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Default Model Uniform Buffer"),
            contents: bytemuck::bytes_of(&default_uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let default_model_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Default Model Uniform Bind Group"),
            layout: &model_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: default_model_buffer.as_entire_binding(),
            }],
        });

        Self {
            pipeline,
            tfl_opaque_pipeline,
            translucent_pipeline,
            keyed_pipeline,
            depth_only_pipeline,
            keyed_depth_only_pipeline,
            interface_depth_only_pipeline,
            interface_keyed_depth_only_pipeline,
            category2_pipeline,
            reflection_pipeline,
            soft_reflection_pipeline,
            target_format,
            depth_format,
            reflection_format,
            uniform_bind_group_layout,
            texture_bind_group_layout,
            model_bind_group_layout,
            default_texture_bind_group,
            _default_texture: default_texture,
            surface_sampler,
            default_model_bind_group,
            default_model_buffer,
            opaque_bundle: Mutex::new(None),
            depth_only_bundle: Mutex::new(None),
            owned_textures: Mutex::new(Vec::new()),
        }
    }

    pub fn create_texture_bind_group(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        img: &image::RgbaImage,
        label: Option<&str>,
    ) -> wgpu::BindGroup {
        let max_dim = device.limits().max_texture_dimension_2d.max(1);
        let fitted = crate::gpu_buf::clamp_rgba_image_to_limit(img, max_dim);
        if fitted.width() != img.width() || fitted.height() != img.height() {
            tracing::warn!(
                "Clamping model surface texture '{}' from {}x{} to {}x{} to fit max_texture_dimension_2d={}",
                label.unwrap_or("Model Surface Texture"),
                img.width(),
                img.height(),
                fitted.width(),
                fitted.height(),
                max_dim,
            );
        }
        let non_empty = fitted.width() > 0 && fitted.height() > 0;
        let chain = non_empty.then(|| crate::billboard::sprite_mip_chain(&fitted));
        let width = fitted.width().max(1);
        let height = fitted.height().max(1);
        let mip_level_count = chain.as_ref().map_or(1, |c| c.len() as u32);

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: label.or(Some("Model Surface Texture")),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        if let Some(chain) = chain {
            for (level, data) in chain.iter().enumerate() {
                let (w, h) = (data.width(), data.height());
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: level as u32,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    data.as_raw(),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(w * 4),
                        rows_per_image: Some(h),
                    },
                    wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                );
            }
        }

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        if let Ok(mut textures) = self.owned_textures.lock() {
            textures.push(texture);
        }

        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Model Surface Texture Bind Group"),
            layout: &self.texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.surface_sampler),
                },
            ],
        })
    }

    pub fn create_model_bind_group(
        &self,
        device: &wgpu::Device,
        model_matrix: &[[f32; 4]; 4],
        tint: &[f32; 4],
    ) -> (wgpu::Buffer, wgpu::BindGroup) {
        let uniforms = ModelUniforms {
            model_matrix: *model_matrix,
            tint: *tint,
            ..Default::default()
        };

        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Model Instance Uniform Buffer"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Model Instance Bind Group"),
            layout: &self.model_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });

        (buffer, bind_group)
    }

    pub fn update_model_uniforms(
        &self,
        queue: &wgpu::Queue,
        buffer: &wgpu::Buffer,
        model_matrix: &[[f32; 4]; 4],
        tint: &[f32; 4],
    ) {
        let uniforms = ModelUniforms {
            model_matrix: *model_matrix,
            tint: *tint,
            ..Default::default()
        };
        queue.write_buffer(buffer, 0, bytemuck::bytes_of(&uniforms));
    }

    pub fn create_shaded_bind_group(
        &self,
        device: &wgpu::Device,
        model_matrix: &[[f32; 4]; 4],
        shade: [u8; 8],
    ) -> (wgpu::Buffer, wgpu::BindGroup) {
        self.create_faded_bind_group(device, model_matrix, shade, 1.0)
    }

    pub fn create_faded_bind_group(
        &self,
        device: &wgpu::Device,
        model_matrix: &[[f32; 4]; 4],
        shade: [u8; 8],
        opacity: f32,
    ) -> (wgpu::Buffer, wgpu::BindGroup) {
        let (kpqr, xyz) = crate::media::tint_factors(shade);
        let uniforms = ModelUniforms {
            model_matrix: *model_matrix,
            tint: [1.0, 1.0, 1.0, opacity],
            shade_kpqr: kpqr,
            shade_xyz: xyz,
        };
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Model Shaded Uniform Buffer"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Model Shaded Bind Group"),
            layout: &self.model_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        (buffer, bind_group)
    }

    pub fn supports_depth_only_format(&self, format: wgpu::TextureFormat) -> bool {
        format == self.target_format
            || (format == self.reflection_format && self.interface_depth_only_pipeline.is_some())
    }

    pub(super) fn depth_only_pipelines_for_format(
        &self,
        format: wgpu::TextureFormat,
    ) -> Option<(&wgpu::RenderPipeline, &wgpu::RenderPipeline)> {
        if format == self.target_format {
            Some((&self.depth_only_pipeline, &self.keyed_depth_only_pipeline))
        } else if format == self.reflection_format {
            Some((
                self.interface_depth_only_pipeline.as_ref()?,
                self.interface_keyed_depth_only_pipeline.as_ref()?,
            ))
        } else {
            None
        }
    }
}
