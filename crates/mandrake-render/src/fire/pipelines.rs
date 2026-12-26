use super::{
    FireDistortion, FireEmber, FireShading, FireUniforms, HDR_FORMAT, MAX_FIRE_DISTORTIONS,
    MAX_FIRE_EMBERS, encodes_srgb_for_format,
};
use crate::billboard::BillboardRenderer;
use crate::pipeline::RenderPipelineConfig;
use crate::vertex::VertexLayout;
use mandrake_view::billboard::BillboardInstance;

impl FireShading {
    pub fn new(
        device: &wgpu::Device,
        config: &RenderPipelineConfig,
        billboard_renderer: &BillboardRenderer,
    ) -> Self {
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Fire Uniform Buffer"),
            size: core::mem::size_of::<FireUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let ember_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Fire Ember Instance Buffer"),
            size: (core::mem::size_of::<FireEmber>() * MAX_FIRE_EMBERS) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let distort_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Fire Distortion Instance Buffer"),
            size: (core::mem::size_of::<FireDistortion>() * MAX_FIRE_DISTORTIONS) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let empty_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Fire Empty Group 2 Layout"),
            entries: &[],
        });
        let empty_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Fire Empty Group 2"),
            layout: &empty_bgl,
            entries: &[],
        });

        let fire_depth_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Fire Uniform & Depth Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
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
            ],
        });

        let tex_entry = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };

        let post_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Fire Post Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                tex_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                tex_entry(3),
            ],
        });

        let composite_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Fire Composite Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                tex_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                tex_entry(3),
                tex_entry(4),
                tex_entry(5),
            ],
        });

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Fire Linear Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let sprite_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Fire Sprite Shader"),
            source: wgpu::ShaderSource::Wgsl(Self::FIRE_SPRITE_SHADER_SRC.into()),
        });
        let multi_sprite_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Fire Multi-Shard Sprite Shader"),
            source: wgpu::ShaderSource::Wgsl(Self::FIRE_SPRITE_MULTI_SHADER_SRC.into()),
        });
        let ember_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Fire Embers Shader"),
            source: wgpu::ShaderSource::Wgsl(Self::FIRE_EMBERS_SHADER_SRC.into()),
        });
        let distort_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Fire Distort Shader"),
            source: wgpu::ShaderSource::Wgsl(Self::FIRE_DISTORT_SHADER_SRC.into()),
        });
        let post_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Fire Post Shader"),
            source: wgpu::ShaderSource::Wgsl(Self::FIRE_POST_SHADER_SRC.into()),
        });

        let make_depth_stamp_pipeline =
            |label, tex_bgl: &wgpu::BindGroupLayout, module: &wgpu::ShaderModule| {
                let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some(label),
                    bind_group_layouts: &[
                        Some(&billboard_renderer.uniform_bind_group_layout),
                        Some(tex_bgl),
                    ],
                    immediate_size: 0,
                });
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module,
                        entry_point: Some("vs_sprite_depth_stamp"),
                        buffers: &[Some(BillboardInstance::desc())],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module,
                        entry_point: Some("fs_sprite_depth_stamp"),
                        targets: &[],
                        compilation_options: Default::default(),
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: config
                            .depth_format
                            .unwrap_or(wgpu::TextureFormat::Depth32Float),
                        depth_write_enabled: Some(true),
                        depth_compare: Some(wgpu::CompareFunction::LessEqual),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState::default(),
                    }),
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                })
            };
        let depth_stamp_pipeline = make_depth_stamp_pipeline(
            "Fire Sprite Depth Stamp Pipeline",
            &billboard_renderer.texture_bind_group_layout,
            &sprite_shader,
        );
        let multi_depth_stamp_pipeline = make_depth_stamp_pipeline(
            "Fire Multi-Shard Sprite Depth Stamp Pipeline",
            &billboard_renderer.multi_texture_bind_group_layout,
            &multi_sprite_shader,
        );

        let make_fire_hdr_pipeline =
            |label, tex_bgl: &wgpu::BindGroupLayout, module: &wgpu::ShaderModule| {
                let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some(label),
                    bind_group_layouts: &[
                        Some(&billboard_renderer.uniform_bind_group_layout),
                        Some(tex_bgl),
                        Some(&empty_bgl),
                        Some(&fire_depth_bgl),
                    ],
                    immediate_size: 0,
                });
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module,
                        entry_point: Some("vs_fire_hdr"),
                        buffers: &[Some(BillboardInstance::desc())],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module,
                        entry_point: Some("fs_fire_hdr"),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: HDR_FORMAT,
                            blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                        compilation_options: Default::default(),
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                })
            };
        let fire_hdr_pipeline = make_fire_hdr_pipeline(
            "Fire HDR Sprite Pipeline",
            &billboard_renderer.texture_bind_group_layout,
            &sprite_shader,
        );
        let multi_fire_hdr_pipeline = make_fire_hdr_pipeline(
            "Fire Multi-Shard HDR Sprite Pipeline",
            &billboard_renderer.multi_texture_bind_group_layout,
            &multi_sprite_shader,
        );

        let ember_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Fire Ember Pipeline Layout"),
            bind_group_layouts: &[
                Some(&billboard_renderer.uniform_bind_group_layout),
                Some(&fire_depth_bgl),
            ],
            immediate_size: 0,
        });
        let ember_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Fire Ember Pipeline"),
            layout: Some(&ember_layout),
            vertex: wgpu::VertexState {
                module: &ember_shader,
                entry_point: Some("vs_ember"),
                buffers: &[Some(FireEmber::desc())],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &ember_shader,
                entry_point: Some("fs_ember"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let additive_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let distort_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Fire Distortion Pipeline"),
            layout: Some(&ember_layout),
            vertex: wgpu::VertexState {
                module: &distort_shader,
                entry_point: Some("vs_distort"),
                buffers: &[Some(FireDistortion::desc())],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &distort_shader,
                entry_point: Some("fs_distort"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(additive_blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let post_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Fire Post Pipeline Layout"),
            bind_group_layouts: &[Some(&post_bgl)],
            immediate_size: 0,
        });
        let composite_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Fire Composite Pipeline Layout"),
            bind_group_layouts: &[Some(&composite_bgl)],
            immediate_size: 0,
        });

        let make_post = |label: &str,
                         layout: &wgpu::PipelineLayout,
                         entry: &str,
                         format: wgpu::TextureFormat,
                         blend: Option<wgpu::BlendState>,
                         constants: &[(&str, f64)]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &post_shader,
                    entry_point: Some("vs_fullscreen"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &post_shader,
                    entry_point: Some(entry),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants,
                        ..Default::default()
                    },
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };

        let prefilter_pipeline = make_post(
            "Fire Bloom Prefilter",
            &post_layout,
            "fs_prefilter",
            HDR_FORMAT,
            None,
            &[],
        );
        let down_pipeline = make_post(
            "Fire Bloom Downsample",
            &post_layout,
            "fs_kawase_down",
            HDR_FORMAT,
            None,
            &[],
        );
        let up_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::Zero,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let up_pipeline = make_post(
            "Fire Bloom Upsample",
            &post_layout,
            "fs_kawase_up",
            HDR_FORMAT,
            Some(up_blend),
            &[],
        );
        let encode_srgb = encodes_srgb_for_format(config.target_format);
        let composite_constants: &[(&str, f64)] = if encode_srgb {
            &[("FIRE_ENCODE_SRGB", 1.0)]
        } else {
            &[]
        };
        let composite_pipeline = make_post(
            "Fire HDR Composite",
            &composite_layout,
            "fs_composite",
            config.target_format,
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            composite_constants,
        );

        Self {
            target_format: config.target_format,
            encode_srgb,
            uniform_buffer,
            ember_buffer,
            ember_count: 0,
            distort_buffer,
            distort_count: 0,
            empty_bg,
            fire_depth_bgl,
            post_bgl,
            composite_bgl,
            linear_sampler,
            depth_stamp_pipeline,
            multi_depth_stamp_pipeline,
            fire_hdr_pipeline,
            multi_fire_hdr_pipeline,
            ember_pipeline,
            distort_pipeline,
            prefilter_pipeline,
            down_pipeline,
            up_pipeline,
            composite_pipeline,
            targets: None,
        }
    }
}
