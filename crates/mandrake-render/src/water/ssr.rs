use std::sync::Mutex;

use bytemuck::{Pod, Zeroable};

pub const SSR_HALF_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub const SHADER_SRC: &str = include_str!("../../shaders/water_ssr.wgsl");

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
struct SsrPackUniforms {
    dims: [i32; 4],
    flags: [u32; 4],
}

struct SsrSourceCache {
    src_size: (u32, u32),
    src_format: wgpu::TextureFormat,
    color_copy: wgpu::Texture,
    color_copy_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    uniforms: SsrPackUniforms,
    bind_group: wgpu::BindGroup,
}

pub(super) struct WaterSsr {
    bgl: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    depth_sampler: wgpu::Sampler,
    _dummy_texture: wgpu::Texture,
    dummy_view: wgpu::TextureView,
    half_target: Option<(wgpu::Texture, wgpu::TextureView, (u32, u32))>,
    bound_dummy: bool,
    cache: Mutex<Option<SsrSourceCache>>,
}

impl WaterSsr {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        use wgpu::util::DeviceExt;

        let dummy_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Water SSR Invalid Dummy"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SSR_HALF_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let neg_one_alpha: [u16; 4] = [0, 0, 0, 0xbc00];
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &dummy_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&neg_one_alpha),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let dummy_view = dummy_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Water SSR Pack Uniforms"),
            contents: bytemuck::bytes_of(&SsrPackUniforms::default()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let depth_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Water SSR Depth Nearest Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Water SSR Pack Bind Group Layout"),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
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
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
            ],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Water SSR Pack WGSL"),
            source: wgpu::ShaderSource::Wgsl(SHADER_SRC.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Water SSR Pack Pipeline Layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Water SSR Pack Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_ssr_pack"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_ssr_pack"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: SSR_HALF_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        Self {
            bgl,
            pipeline,
            uniform_buffer,
            depth_sampler,
            _dummy_texture: dummy_texture,
            dummy_view,
            half_target: None,
            bound_dummy: true,
            cache: Mutex::new(None),
        }
    }

    pub(super) fn dummy_view(&self) -> wgpu::TextureView {
        self.dummy_view.clone()
    }

    pub(super) fn ensure_target(
        &mut self,
        device: &wgpu::Device,
        (full_w, full_h): (u32, u32),
        active: bool,
    ) -> Option<wgpu::TextureView> {
        if !active {
            self.half_target = None;
            if let Ok(mut guard) = self.cache.lock() {
                *guard = None;
            }
            if !self.bound_dummy {
                self.bound_dummy = true;
                return Some(self.dummy_view.clone());
            }
            return None;
        }
        let half = ((full_w.max(1) / 2).max(1), (full_h.max(1) / 2).max(1));
        if let Some((_, view, cur)) = &self.half_target
            && *cur == half
        {
            if self.bound_dummy {
                self.bound_dummy = false;
                return Some(view.clone());
            }
            return None;
        }
        let mut usage =
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        if cfg!(test) {
            usage |= wgpu::TextureUsages::COPY_SRC;
        }
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Water SSR Half-Res Scene"),
            size: wgpu::Extent3d {
                width: half.0,
                height: half.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SSR_HALF_FORMAT,
            usage,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        self.half_target = Some((tex, view.clone(), half));
        self.bound_dummy = false;
        Some(view)
    }

    pub(super) fn capture(
        &self,
        device: Option<&wgpu::Device>,
        queue: Option<&wgpu::Queue>,
        encoder: &mut wgpu::CommandEncoder,
        color_texture: Option<&wgpu::Texture>,
        depth_view: &wgpu::TextureView,
        active: bool,
    ) {
        if !active {
            return;
        }
        let Some((_, half_view, half_size)) = &self.half_target else {
            return;
        };
        let valid_src = color_texture.filter(|t| {
            t.usage().contains(wgpu::TextureUsages::COPY_SRC) && t.width() > 0 && t.height() > 0
        });
        let (Some(device), Some(queue), Some(src_tex)) = (device, queue, valid_src) else {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Water SSR Invalid Clear Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: half_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: -1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            return;
        };

        let src_size = (src_tex.width(), src_tex.height());
        let src_format = src_tex.format();
        let wanted_uniforms = SsrPackUniforms {
            dims: [
                src_size.0 as i32,
                src_size.1 as i32,
                half_size.0 as i32,
                half_size.1 as i32,
            ],
            flags: [u32::from(!src_format.is_srgb()), 0, 0, 0],
        };

        let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let need_new_copy = guard
            .as_ref()
            .is_none_or(|c| c.src_size != src_size || c.src_format != src_format);
        if need_new_copy {
            let color_copy = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Water SSR Color Copy"),
                size: wgpu::Extent3d {
                    width: src_size.0,
                    height: src_size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: src_format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let color_copy_view = color_copy.create_view(&wgpu::TextureViewDescriptor::default());
            queue.write_buffer(
                &self.uniform_buffer,
                0,
                bytemuck::bytes_of(&wanted_uniforms),
            );
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Water SSR Pack Bind Group"),
                layout: &self.bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.uniform_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&color_copy_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(depth_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&self.depth_sampler),
                    },
                ],
            });
            *guard = Some(SsrSourceCache {
                src_size,
                src_format,
                color_copy,
                color_copy_view,
                depth_view: depth_view.clone(),
                uniforms: wanted_uniforms,
                bind_group,
            });
        } else if let Some(cached) = guard.as_mut() {
            if cached.uniforms != wanted_uniforms {
                cached.uniforms = wanted_uniforms;
                queue.write_buffer(
                    &self.uniform_buffer,
                    0,
                    bytemuck::bytes_of(&wanted_uniforms),
                );
            }
            if cached.depth_view != *depth_view {
                cached.depth_view = depth_view.clone();
                cached.bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Water SSR Pack Bind Group"),
                    layout: &self.bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: self.uniform_buffer.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&cached.color_copy_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(depth_view),
                        },
                    ],
                });
            }
        }

        let cached = guard.as_ref().expect("populated");
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: src_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &cached.color_copy,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: src_size.0,
                height: src_size.1,
                depth_or_array_layers: 1,
            },
        );

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Water SSR Half-Res Pack Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: half_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: -1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &cached.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    #[cfg(test)]
    pub(super) fn half_texture(&self) -> Option<&wgpu::Texture> {
        self.half_target.as_ref().map(|(t, _, _)| t)
    }
}
