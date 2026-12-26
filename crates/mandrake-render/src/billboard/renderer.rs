use super::BillboardInstance;
use super::atlas::{OwnedTextureGuard, TextureAtlas, create_texture_from_rgba};
use super::multi_shard::{
    AtlasShardSlotsUniform, CachedMultiShardBindGroup, MULTI_ATLAS_SLOTS, MULTI_SHARD_BG_CACHE_CAP,
    MultiShardCacheKey, MultiShardLruCache, OwnedBufferGuard, UNUSED_ATLAS_SLOT_KEY,
};
use crate::gpu_buf::GrowableGpuBuffer;
use crate::pipeline::RenderPipelineConfig;
use crate::vertex::VertexLayout;
use std::sync::{Arc, Mutex};
use wgpu::util::DeviceExt;

pub struct MultiBillboardDraw<'a> {
    pub uniform_bind_group: Option<&'a wgpu::BindGroup>,
    pub atlas: &'a TextureAtlas,
    pub team: Option<&'a TextureAtlas>,
    pub keys: [u32; MULTI_ATLAS_SLOTS],
    pub instance_buffer: &'a wgpu::Buffer,
    pub instances: core::ops::Range<u32>,
    pub skip_fire: bool,
    pub bind_pipeline_and_vb: bool,
}

pub struct MultiReflectionDraw<'a> {
    pub uniform_bind_group: &'a wgpu::BindGroup,
    pub atlas: &'a TextureAtlas,
    pub team: Option<&'a TextureAtlas>,
    pub keys: [u32; MULTI_ATLAS_SLOTS],
    pub instance_buffer: &'a wgpu::Buffer,
    pub instances: core::ops::Range<u32>,
    pub soft_edge: Option<&'a wgpu::BindGroup>,
}

struct BillboardPipelines {
    pipeline: wgpu::RenderPipeline,
    pipeline_skip_fire: wgpu::RenderPipeline,
    multi_pipeline: wgpu::RenderPipeline,
    multi_pipeline_skip_fire: wgpu::RenderPipeline,
    reflection_pipeline: wgpu::RenderPipeline,
    soft_reflection_pipeline: wgpu::RenderPipeline,
    multi_reflection_pipeline: wgpu::RenderPipeline,
    multi_soft_reflection_pipeline: wgpu::RenderPipeline,
    interface_pipeline: wgpu::RenderPipeline,
    interface_format: wgpu::TextureFormat,
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    multi_texture_bind_group_layout: wgpu::BindGroupLayout,
    default_texture_bind_group: wgpu::BindGroup,
    default_texture_guard: Arc<OwnedTextureGuard>,
}

pub struct BillboardRenderer {
    pub pipeline: wgpu::RenderPipeline,
    pub pipeline_skip_fire: wgpu::RenderPipeline,
    pub multi_pipeline: wgpu::RenderPipeline,
    pub multi_pipeline_skip_fire: wgpu::RenderPipeline,
    pub reflection_pipeline: wgpu::RenderPipeline,
    pub soft_reflection_pipeline: wgpu::RenderPipeline,
    pub multi_reflection_pipeline: wgpu::RenderPipeline,
    pub multi_soft_reflection_pipeline: wgpu::RenderPipeline,
    pub interface_pipeline: wgpu::RenderPipeline,
    pub interface_format: wgpu::TextureFormat,
    pub uniform_bind_group_layout: wgpu::BindGroupLayout,
    pub texture_bind_group_layout: wgpu::BindGroupLayout,
    pub multi_texture_bind_group_layout: wgpu::BindGroupLayout,
    pub default_texture_bind_group: wgpu::BindGroup,
    default_texture_guard: Arc<OwnedTextureGuard>,
    instance_buffer: GrowableGpuBuffer<BillboardInstance>,
    uploaded_instances: Vec<u8>,
    multi_bg_cache: Mutex<MultiShardLruCache<MultiShardCacheKey, CachedMultiShardBindGroup>>,
}

impl BillboardRenderer {
    pub const BILLBOARD_SHADER_SRC: &'static str = concat!(
        include_str!("../../shaders/scene_uniforms.wgsl"),
        include_str!("../../shaders/filter_helpers.wgsl"),
        include_str!("../../shaders/billboard_atlas_single.wgsl"),
        include_str!("../../shaders/billboard.wgsl"),
        include_str!("../../shaders/reflection_edge_fade.wgsl"),
        include_str!("../../shaders/fog.wgsl")
    );

    pub const BILLBOARD_MULTI_SHADER_SRC: &'static str = concat!(
        include_str!("../../shaders/scene_uniforms.wgsl"),
        include_str!("../../shaders/filter_helpers.wgsl"),
        include_str!("../../shaders/billboard_atlas_multi.wgsl"),
        include_str!("../../shaders/billboard.wgsl"),
        include_str!("../../shaders/reflection_edge_fade.wgsl"),
        include_str!("../../shaders/fog.wgsl")
    );

    pub fn interface_view_format(target_format: wgpu::TextureFormat) -> wgpu::TextureFormat {
        target_format.remove_srgb_suffix()
    }

    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, config: &RenderPipelineConfig) -> Self {
        Self::with_interface_format(
            device,
            queue,
            config,
            Self::interface_view_format(config.target_format),
        )
    }

    pub(crate) fn single_texture_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Billboard Texture Bind Group Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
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
        })
    }

    pub(crate) fn multi_texture_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        let mut multi_entries = Vec::with_capacity(MULTI_ATLAS_SLOTS + 2);
        for binding in 0..MULTI_ATLAS_SLOTS as u32 {
            multi_entries.push(wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            });
        }
        multi_entries.push(wgpu::BindGroupLayoutEntry {
            binding: MULTI_ATLAS_SLOTS as u32,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        });
        multi_entries.push(wgpu::BindGroupLayoutEntry {
            binding: (MULTI_ATLAS_SLOTS + 1) as u32,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: core::num::NonZeroU64::new(core::mem::size_of::<
                    AtlasShardSlotsUniform,
                >() as u64),
            },
            count: None,
        });
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Billboard Multi-Shard Texture Bind Group Layout"),
            entries: &multi_entries,
        })
    }

    pub fn with_interface_format(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        config: &RenderPipelineConfig,
        interface_format: wgpu::TextureFormat,
    ) -> Self {
        let uniform_bind_group_layout =
            crate::point_shadow::scene_uniform_bind_group_layout(device);
        let texture_bind_group_layout = Self::single_texture_bind_group_layout(device);
        let multi_texture_bind_group_layout = Self::multi_texture_bind_group_layout(device);

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Billboard Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&texture_bind_group_layout),
            ],
            immediate_size: 0,
        });
        let multi_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Billboard Multi-Shard Pipeline Layout"),
                bind_group_layouts: &[
                    Some(&uniform_bind_group_layout),
                    Some(&multi_texture_bind_group_layout),
                ],
                immediate_size: 0,
            });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Billboard WGSL Shader"),
            source: wgpu::ShaderSource::Wgsl(Self::BILLBOARD_SHADER_SRC.into()),
        });
        let multi_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Billboard Multi-Shard WGSL Shader"),
            source: wgpu::ShaderSource::Wgsl(Self::BILLBOARD_MULTI_SHADER_SRC.into()),
        });

        let depth_stencil = config.depth_format.map(|format| wgpu::DepthStencilState {
            format,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        });

        let sprite_entry = if interface_format.is_srgb() {
            "fs_main_srgb"
        } else {
            "fs_main"
        };
        let make_sprite_pipeline =
            |label, layout: &wgpu::PipelineLayout, module: &wgpu::ShaderModule, skip_fire: bool| {
                let constants: &[(&str, f64)] = if skip_fire {
                    &[("SKIP_FIRE_BILLBOARDS", 1.0)]
                } else {
                    &[]
                };
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(layout),
                    vertex: wgpu::VertexState {
                        module,
                        entry_point: Some("vs_main"),
                        buffers: &[Some(BillboardInstance::desc())],
                        compilation_options: wgpu::PipelineCompilationOptions {
                            constants,
                            ..Default::default()
                        },
                    },
                    fragment: Some(wgpu::FragmentState {
                        module,
                        entry_point: Some(sprite_entry),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: interface_format,
                            blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                        compilation_options: Default::default(),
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
                    depth_stencil: depth_stencil.clone(),
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                })
            };
        let pipeline = make_sprite_pipeline(
            "Billboard Render Pipeline",
            &pipeline_layout,
            &shader,
            false,
        );
        let pipeline_skip_fire = make_sprite_pipeline(
            "Billboard Render Pipeline (Skip Fire)",
            &pipeline_layout,
            &shader,
            true,
        );
        let multi_pipeline = make_sprite_pipeline(
            "Billboard Multi-Shard Render Pipeline",
            &multi_pipeline_layout,
            &multi_shader,
            false,
        );
        let multi_pipeline_skip_fire = make_sprite_pipeline(
            "Billboard Multi-Shard Render Pipeline (Skip Fire)",
            &multi_pipeline_layout,
            &multi_shader,
            true,
        );

        let category4_pipeline =
            |label, layout: &wgpu::PipelineLayout, module: &wgpu::ShaderModule, entry| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(layout),
                    vertex: wgpu::VertexState {
                        module,
                        entry_point: Some("vs_main"),
                        buffers: &[Some(BillboardInstance::desc())],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module,
                        entry_point: Some(entry),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: interface_format,
                            blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                        compilation_options: Default::default(),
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
                    depth_stencil: config.depth_format.map(|format| wgpu::DepthStencilState {
                        format,
                        depth_write_enabled: Some(false),
                        depth_compare: Some(wgpu::CompareFunction::Always),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState::default(),
                    }),
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                })
            };
        let reflection_edge_bgl = crate::reflection_edge::ReflectionEdge::bind_group_layout(device);
        let soft_entry = if interface_format.is_srgb() {
            "fs_reflection_soft_srgb"
        } else {
            "fs_reflection_soft"
        };
        let reflection_pipeline = category4_pipeline(
            "Billboard Reflection Pipeline",
            &pipeline_layout,
            &shader,
            sprite_entry,
        );
        let soft_reflection_pipeline = category4_pipeline(
            "Billboard Soft Reflection Pipeline",
            &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Billboard Soft Reflection Pipeline Layout"),
                bind_group_layouts: &[
                    Some(&uniform_bind_group_layout),
                    Some(&texture_bind_group_layout),
                    Some(&reflection_edge_bgl),
                ],
                immediate_size: 0,
            }),
            &shader,
            soft_entry,
        );
        let multi_reflection_pipeline = category4_pipeline(
            "Billboard Multi-Shard Reflection Pipeline",
            &multi_pipeline_layout,
            &multi_shader,
            sprite_entry,
        );
        let multi_soft_reflection_pipeline = category4_pipeline(
            "Billboard Multi-Shard Soft Reflection Pipeline",
            &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Billboard Multi-Shard Soft Reflection Pipeline Layout"),
                bind_group_layouts: &[
                    Some(&uniform_bind_group_layout),
                    Some(&multi_texture_bind_group_layout),
                    Some(&reflection_edge_bgl),
                ],
                immediate_size: 0,
            }),
            &multi_shader,
            soft_entry,
        );

        let interface_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Billboard Interface Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_interface"),
                buffers: &[Some(BillboardInstance::desc())],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(if interface_format.is_srgb() {
                    "fs_interface_srgb"
                } else {
                    "fs_interface"
                }),
                targets: &[Some(wgpu::ColorTargetState {
                    format: interface_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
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

        let default_img = image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 255, 255, 255]));
        let (default_tex, _view, default_texture_bind_group) = create_texture_from_rgba(
            device,
            queue,
            &texture_bind_group_layout,
            &default_img,
            Some("Default Billboard Texture"),
        );
        #[allow(clippy::arc_with_non_send_sync)]
        let default_texture_guard = Arc::new(OwnedTextureGuard(default_tex));

        Self::with_pipelines(BillboardPipelines {
            pipeline,
            pipeline_skip_fire,
            multi_pipeline,
            multi_pipeline_skip_fire,
            reflection_pipeline,
            soft_reflection_pipeline,
            multi_reflection_pipeline,
            multi_soft_reflection_pipeline,
            interface_pipeline,
            interface_format,
            uniform_bind_group_layout,
            texture_bind_group_layout,
            multi_texture_bind_group_layout,
            default_texture_bind_group,
            default_texture_guard,
        })
    }

    pub fn sharing_pipelines(&self, _device: &wgpu::Device, _queue: &wgpu::Queue) -> Self {
        Self::with_pipelines(BillboardPipelines {
            pipeline: self.pipeline.clone(),
            pipeline_skip_fire: self.pipeline_skip_fire.clone(),
            multi_pipeline: self.multi_pipeline.clone(),
            multi_pipeline_skip_fire: self.multi_pipeline_skip_fire.clone(),
            reflection_pipeline: self.reflection_pipeline.clone(),
            soft_reflection_pipeline: self.soft_reflection_pipeline.clone(),
            multi_reflection_pipeline: self.multi_reflection_pipeline.clone(),
            multi_soft_reflection_pipeline: self.multi_soft_reflection_pipeline.clone(),
            interface_pipeline: self.interface_pipeline.clone(),
            interface_format: self.interface_format,
            uniform_bind_group_layout: self.uniform_bind_group_layout.clone(),
            texture_bind_group_layout: self.texture_bind_group_layout.clone(),
            multi_texture_bind_group_layout: self.multi_texture_bind_group_layout.clone(),
            default_texture_bind_group: self.default_texture_bind_group.clone(),
            default_texture_guard: Arc::clone(&self.default_texture_guard),
        })
    }

    fn with_pipelines(pipelines: BillboardPipelines) -> Self {
        let BillboardPipelines {
            pipeline,
            pipeline_skip_fire,
            multi_pipeline,
            multi_pipeline_skip_fire,
            reflection_pipeline,
            soft_reflection_pipeline,
            multi_reflection_pipeline,
            multi_soft_reflection_pipeline,
            interface_pipeline,
            interface_format,
            uniform_bind_group_layout,
            texture_bind_group_layout,
            multi_texture_bind_group_layout,
            default_texture_bind_group,
            default_texture_guard,
        } = pipelines;

        Self {
            pipeline,
            pipeline_skip_fire,
            multi_pipeline,
            multi_pipeline_skip_fire,
            reflection_pipeline,
            soft_reflection_pipeline,
            multi_reflection_pipeline,
            multi_soft_reflection_pipeline,
            interface_pipeline,
            interface_format,
            uniform_bind_group_layout,
            texture_bind_group_layout,
            multi_texture_bind_group_layout,
            default_texture_bind_group,
            default_texture_guard,
            instance_buffer: GrowableGpuBuffer::new(
                wgpu::BufferUsages::VERTEX,
                256,
                "Billboard Instance Buffer",
            ),
            uploaded_instances: Vec::new(),
            multi_bg_cache: Mutex::new(MultiShardLruCache::new(MULTI_SHARD_BG_CACHE_CAP)),
        }
    }

    pub fn multi_shard_bind_group(
        &self,
        device: &wgpu::Device,
        atlas: &TextureAtlas,
        team: Option<&TextureAtlas>,
        keys: [u32; MULTI_ATLAS_SLOTS],
    ) -> wgpu::BindGroup {
        let cache_key = MultiShardCacheKey {
            atlas_id: atlas.id,
            team_id: team.map(|t| t.id),
            keys,
        };
        let mut cache = self
            .multi_bg_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.get_promote(&cache_key) {
            return entry.bind_group;
        }
        let fallback_view = atlas.shard_view(0);
        let view_for_key = |key: u32| -> &wgpu::TextureView {
            if key == UNUSED_ATLAS_SLOT_KEY {
                return fallback_view;
            }
            let is_team = (key >> 9) != 0;
            let shard = key & 0x1ff;
            match (is_team, team) {
                (true, Some(team_atlas)) => team_atlas.shard_view(shard),
                _ => atlas.shard_view(shard),
            }
        };
        let views: [&wgpu::TextureView; MULTI_ATLAS_SLOTS] =
            core::array::from_fn(|i| view_for_key(keys[i]));
        let uniform = AtlasShardSlotsUniform { keys };
        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Billboard Multi-Shard Slots Uniform"),
            contents: bytemuck::bytes_of(&uniform),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let mut entries = Vec::with_capacity(MULTI_ATLAS_SLOTS + 2);
        for (i, &view) in views.iter().enumerate() {
            entries.push(wgpu::BindGroupEntry {
                binding: i as u32,
                resource: wgpu::BindingResource::TextureView(view),
            });
        }
        entries.push(wgpu::BindGroupEntry {
            binding: MULTI_ATLAS_SLOTS as u32,
            resource: wgpu::BindingResource::Sampler(&atlas.sampler),
        });
        entries.push(wgpu::BindGroupEntry {
            binding: (MULTI_ATLAS_SLOTS + 1) as u32,
            resource: uniform_buf.as_entire_binding(),
        });
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Billboard Multi-Shard Texture Bind Group"),
            layout: &self.multi_texture_bind_group_layout,
            entries: &entries,
        });
        #[allow(clippy::arc_with_non_send_sync)]
        let uniform_guard = Arc::new(OwnedBufferGuard(uniform_buf));
        cache.insert(
            cache_key,
            CachedMultiShardBindGroup {
                bind_group: bg.clone(),
                _uniform_guard: uniform_guard,
            },
        );
        bg
    }

    pub fn create_instance_buffer(
        device: &wgpu::Device,
        instances: &[BillboardInstance],
    ) -> wgpu::Buffer {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Billboard Instance Buffer"),
            contents: bytemuck::cast_slice(instances),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        })
    }

    pub fn upload_instances(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        instances: &[BillboardInstance],
    ) -> wgpu::Buffer {
        if instances.is_empty() {
            let had_buffer = self.instance_buffer.buffer().is_some();
            if let Some(buf) = self.instance_buffer.ensure_capacity(device, 1) {
                if !had_buffer {
                    self.uploaded_instances.clear();
                }
                return buf.clone();
            }
        } else {
            let reallocating = self.instance_buffer.buffer().is_none()
                || instances.len() > self.instance_buffer.capacity();
            if reallocating {
                self.uploaded_instances.clear();
            }
            let bytes = bytemuck::cast_slice::<BillboardInstance, u8>(instances);
            let stride = core::mem::size_of::<BillboardInstance>();
            match billboard_diff_range(&self.uploaded_instances, bytes, stride) {
                None => {
                    if let Some(buf) = self.instance_buffer.buffer() {
                        return buf.clone();
                    }
                }
                Some(range) => {
                    if self
                        .instance_buffer
                        .upload_at(device, queue, range.start, &instances[range.clone()])
                        .is_some()
                        && let Some(buf) = self.instance_buffer.buffer()
                    {
                        let start_byte = range.start * stride;
                        let end_byte = range.end * stride;
                        if end_byte > self.uploaded_instances.len() {
                            self.uploaded_instances.resize(end_byte, 0);
                        }
                        self.uploaded_instances[start_byte..end_byte]
                            .copy_from_slice(&bytes[start_byte..end_byte]);
                        return buf.clone();
                    }
                    self.uploaded_instances.clear();
                }
            }
        }
        self.instance_buffer
            .ensure_capacity(device, 1)
            .expect("minimum billboard instance buffer")
            .clone()
    }

    pub fn render<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        uniform_bind_group: &'a wgpu::BindGroup,
        texture_bind_group: Option<&'a wgpu::BindGroup>,
        instance_buffer: &'a wgpu::Buffer,
        instance_count: u32,
    ) {
        if instance_count == 0 {
            return;
        }

        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_bind_group(0, uniform_bind_group, &[]);
        let tex_bg = texture_bind_group.unwrap_or(&self.default_texture_bind_group);
        render_pass.set_bind_group(1, tex_bg, &[]);
        render_pass.set_vertex_buffer(0, instance_buffer.slice(..));
        render_pass.draw(0..6, 0..instance_count);
    }

    pub fn render_range<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        uniform_bind_group: Option<&'a wgpu::BindGroup>,
        texture_bind_group: Option<&'a wgpu::BindGroup>,
        instance_buffer: &'a wgpu::Buffer,
        instances: core::ops::Range<u32>,
    ) {
        self.render_range_with_fire_skip(
            render_pass,
            uniform_bind_group,
            texture_bind_group,
            instance_buffer,
            instances,
            false,
        );
    }

    pub fn render_range_with_fire_skip<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        uniform_bind_group: Option<&'a wgpu::BindGroup>,
        texture_bind_group: Option<&'a wgpu::BindGroup>,
        instance_buffer: &'a wgpu::Buffer,
        instances: core::ops::Range<u32>,
        skip_fire: bool,
    ) {
        if instances.is_empty() {
            return;
        }
        render_pass.set_pipeline(if skip_fire {
            &self.pipeline_skip_fire
        } else {
            &self.pipeline
        });
        if let Some(scene) = uniform_bind_group {
            render_pass.set_bind_group(0, scene, &[]);
        }
        let tex_bg = texture_bind_group.unwrap_or(&self.default_texture_bind_group);
        render_pass.set_bind_group(1, tex_bg, &[]);
        render_pass.set_vertex_buffer(0, instance_buffer.slice(..));
        render_pass.draw(0..6, instances);
    }

    pub fn draw_multi_range(
        &self,
        device: &wgpu::Device,
        render_pass: &mut wgpu::RenderPass<'_>,
        draw: &MultiBillboardDraw<'_>,
    ) {
        if draw.instances.is_empty() {
            return;
        }
        if draw.bind_pipeline_and_vb {
            render_pass.set_pipeline(if draw.skip_fire {
                &self.multi_pipeline_skip_fire
            } else {
                &self.multi_pipeline
            });
            render_pass.set_vertex_buffer(0, draw.instance_buffer.slice(..));
        }
        if let Some(scene) = draw.uniform_bind_group {
            render_pass.set_bind_group(0, scene, &[]);
        }
        let tex_bg = self.multi_shard_bind_group(device, draw.atlas, draw.team, draw.keys);
        render_pass.set_bind_group(1, &tex_bg, &[]);
        render_pass.draw(0..6, draw.instances.clone());
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_multi_range(
        &self,
        device: &wgpu::Device,
        render_pass: &mut wgpu::RenderPass<'_>,
        uniform_bind_group: Option<&wgpu::BindGroup>,
        atlas: &TextureAtlas,
        team: Option<&TextureAtlas>,
        keys: [u32; MULTI_ATLAS_SLOTS],
        instance_buffer: &wgpu::Buffer,
        instances: core::ops::Range<u32>,
        skip_fire: bool,
        bind_pipeline_and_vb: bool,
    ) {
        self.draw_multi_range(
            device,
            render_pass,
            &MultiBillboardDraw {
                uniform_bind_group,
                atlas,
                team,
                keys,
                instance_buffer,
                instances,
                skip_fire,
                bind_pipeline_and_vb,
            },
        );
    }

    pub fn draw_multi_reflections(
        &self,
        device: &wgpu::Device,
        render_pass: &mut wgpu::RenderPass<'_>,
        draw: &MultiReflectionDraw<'_>,
    ) {
        if draw.instances.is_empty() {
            return;
        }
        match draw.soft_edge {
            Some(edge) => {
                render_pass.set_pipeline(&self.multi_soft_reflection_pipeline);
                render_pass.set_bind_group(2, edge, &[]);
            }
            None => render_pass.set_pipeline(&self.multi_reflection_pipeline),
        }
        render_pass.set_bind_group(0, draw.uniform_bind_group, &[]);
        let tex_bg = self.multi_shard_bind_group(device, draw.atlas, draw.team, draw.keys);
        render_pass.set_bind_group(1, &tex_bg, &[]);
        render_pass.set_vertex_buffer(0, draw.instance_buffer.slice(..));
        render_pass.draw(0..6, draw.instances.clone());
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_multi_reflections(
        &self,
        device: &wgpu::Device,
        render_pass: &mut wgpu::RenderPass<'_>,
        uniform_bind_group: &wgpu::BindGroup,
        atlas: &TextureAtlas,
        team: Option<&TextureAtlas>,
        keys: [u32; MULTI_ATLAS_SLOTS],
        instance_buffer: &wgpu::Buffer,
        instances: core::ops::Range<u32>,
        soft_edge: Option<&wgpu::BindGroup>,
    ) {
        self.draw_multi_reflections(
            device,
            render_pass,
            &MultiReflectionDraw {
                uniform_bind_group,
                atlas,
                team,
                keys,
                instance_buffer,
                instances,
                soft_edge,
            },
        );
    }

    pub fn render_reflections(
        &self,
        render_pass: &mut wgpu::RenderPass<'_>,
        uniform_bind_group: &wgpu::BindGroup,
        texture_bind_group: Option<&wgpu::BindGroup>,
        instance_buffer: &wgpu::Buffer,
        instances: core::ops::Range<u32>,
        soft_edge: Option<&wgpu::BindGroup>,
    ) {
        if instances.is_empty() {
            return;
        }
        match soft_edge {
            Some(edge) => {
                render_pass.set_pipeline(&self.soft_reflection_pipeline);
                render_pass.set_bind_group(2, edge, &[]);
            }
            None => render_pass.set_pipeline(&self.reflection_pipeline),
        }
        render_pass.set_bind_group(0, uniform_bind_group, &[]);
        let tex_bg = texture_bind_group.unwrap_or(&self.default_texture_bind_group);
        render_pass.set_bind_group(1, tex_bg, &[]);
        render_pass.set_vertex_buffer(0, instance_buffer.slice(..));
        render_pass.draw(0..6, instances);
    }

    pub fn render_interface_range<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        uniform_bind_group: Option<&'a wgpu::BindGroup>,
        instance_buffer: &'a wgpu::Buffer,
        instances: core::ops::Range<u32>,
    ) {
        if instances.is_empty() {
            return;
        }
        render_pass.set_pipeline(&self.interface_pipeline);
        if let Some(scene) = uniform_bind_group {
            render_pass.set_bind_group(0, scene, &[]);
        }
        render_pass.set_bind_group(1, &self.default_texture_bind_group, &[]);
        render_pass.set_vertex_buffer(0, instance_buffer.slice(..));
        render_pass.draw(0..6, instances);
    }

    pub fn render_interface<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        uniform_bind_group: &'a wgpu::BindGroup,
        instance_buffer: &'a wgpu::Buffer,
        instance_count: u32,
    ) {
        if instance_count == 0 {
            return;
        }

        render_pass.set_pipeline(&self.interface_pipeline);
        render_pass.set_bind_group(0, uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &self.default_texture_bind_group, &[]);
        render_pass.set_vertex_buffer(0, instance_buffer.slice(..));
        render_pass.draw(0..6, 0..instance_count);
    }
}

pub(super) fn billboard_diff_range(
    uploaded: &[u8],
    next: &[u8],
    stride: usize,
) -> Option<core::ops::Range<usize>> {
    if stride == 0 || next.is_empty() {
        return None;
    }
    let next_count = next.len() / stride;
    if next_count == 0 {
        return None;
    }
    if next.len() <= uploaded.len() && next == &uploaded[..next.len()] {
        return None;
    }
    let uploaded_count = uploaded.len() / stride;
    let common = next_count.min(uploaded_count);
    let first = (0..common)
        .find(|&i| {
            let s = i * stride;
            next[s..s + stride] != uploaded[s..s + stride]
        })
        .unwrap_or(common);
    if first >= next_count {
        return None;
    }
    let end = if next_count > uploaded_count {
        next_count
    } else {
        (first..next_count)
            .rev()
            .find(|&i| {
                let s = i * stride;
                next[s..s + stride] != uploaded[s..s + stride]
            })
            .map_or(first, |i| i + 1)
    };
    (first < end).then_some(first..end)
}
