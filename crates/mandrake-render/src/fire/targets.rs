use super::{BLOOM_LEVELS, FireShading, HDR_FORMAT};
use bytemuck::{Pod, Zeroable};
use std::sync::Mutex;

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct BloomPassParams {
    texel: [f32; 4],
    extra: [f32; 4],
}

pub(super) struct FireTargets {
    pub(super) size: (u32, u32),
    pub(super) scene_copy_format: wgpu::TextureFormat,
    pub(super) _hdr_texture: wgpu::Texture,
    pub(super) hdr_view: wgpu::TextureView,
    pub(super) _empty_hdr_texture: wgpu::Texture,
    pub(super) _distort_texture: wgpu::Texture,
    pub(super) distort_view: wgpu::TextureView,
    pub(super) scene_copy_texture: wgpu::Texture,
    pub(super) _bloom_textures: [wgpu::Texture; BLOOM_LEVELS],
    pub(super) bloom_views: [wgpu::TextureView; BLOOM_LEVELS],
    pub(super) post_buffers: Vec<wgpu::Buffer>,
    pub(super) prefilter_bg: wgpu::BindGroup,
    pub(super) down_bgs: [wgpu::BindGroup; BLOOM_LEVELS - 1],
    pub(super) up_bgs: [wgpu::BindGroup; BLOOM_LEVELS - 1],
    pub(super) composite_bg_with_distort: wgpu::BindGroup,
    pub(super) composite_bg_distort_only: wgpu::BindGroup,
    pub(super) composite_bg_with_copy: wgpu::BindGroup,
    pub(super) composite_bg_no_copy: wgpu::BindGroup,
    pub(super) fire_depth_bg: Mutex<Option<(wgpu::TextureView, wgpu::BindGroup)>>,
}

impl Drop for FireTargets {
    fn drop(&mut self) {
        self._hdr_texture.destroy();
        self._empty_hdr_texture.destroy();
        self._distort_texture.destroy();
        self.scene_copy_texture.destroy();
        for tex in &self._bloom_textures {
            tex.destroy();
        }
        for buf in &self.post_buffers {
            buf.destroy();
        }
    }
}

impl FireShading {
    pub(super) fn fire_depth_bind_group(
        &self,
        device: &wgpu::Device,
        targets: &FireTargets,
        depth_target: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let mut cache = targets
            .fire_depth_bg
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((cached_view, cached_bg)) = cache.as_ref()
            && cached_view == depth_target
        {
            return cached_bg.clone();
        }
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Fire Depth Bind Group"),
            layout: &self.fire_depth_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(depth_target),
                },
            ],
        });
        *cache = Some((depth_target.clone(), bg.clone()));
        bg
    }

    pub fn ensure_targets(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        size: (u32, u32),
        copy_format: Option<wgpu::TextureFormat>,
    ) {
        let (w, h, _) = crate::gpu_buf::clamp_extent_to_limits(&device.limits(), size.0, size.1, 1);
        let size = (w, h);
        let scene_copy_format = copy_format.unwrap_or(self.target_format);
        if self
            .targets
            .as_ref()
            .is_some_and(|t| t.size == size && t.scene_copy_format == scene_copy_format)
        {
            return;
        }
        let make_tex = |label: &str, (w, h): (u32, u32)| {
            #[cfg(test)]
            let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC;
            #[cfg(not(test))]
            let usage =
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: w.max(1),
                    height: h.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: HDR_FORMAT,
                usage,
                view_formats: &[],
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            (tex, view)
        };

        let (hdr_texture, hdr_view) = make_tex("Fire HDR Color", size);
        let empty_hdr_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Fire Empty HDR 1x1"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &empty_hdr_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[0u8; 8],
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
        let empty_hdr_view = empty_hdr_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let half_size = ((size.0 / 2).max(1), (size.1 / 2).max(1));
        let (distort_texture, distort_view) = make_tex("Fire Distortion Half-Res", half_size);

        let view_formats_storage = [self.target_format];
        let view_formats: &[wgpu::TextureFormat] = if scene_copy_format != self.target_format {
            &view_formats_storage
        } else {
            &[]
        };
        let scene_copy_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Fire Scene Copy"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: scene_copy_format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats,
        });
        let scene_copy_view = scene_copy_texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.target_format),
            ..Default::default()
        });

        let mut mip_sizes = [(1u32, 1u32); BLOOM_LEVELS];
        let mut mw = size.0;
        let mut mh = size.1;
        for slot in &mut mip_sizes {
            mw = (mw / 2).max(1);
            mh = (mh / 2).max(1);
            *slot = (mw, mh);
        }
        let m0 = make_tex("Fire Bloom Mip 0", mip_sizes[0]);
        let m1 = make_tex("Fire Bloom Mip 1", mip_sizes[1]);
        let m2 = make_tex("Fire Bloom Mip 2", mip_sizes[2]);
        let m3 = make_tex("Fire Bloom Mip 3", mip_sizes[3]);
        let bloom_textures = [m0.0, m1.0, m2.0, m3.0];
        let bloom_views = [m0.1, m1.1, m2.1, m3.1];

        let mut post_buffers = Vec::with_capacity(11);
        let mut make_post_bg = |label: &str,
                                params: BloomPassParams,
                                src: &wgpu::TextureView,
                                extra_tex: &wgpu::TextureView| {
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: core::mem::size_of::<BloomPassParams>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buf, 0, bytemuck::bytes_of(&params));
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &self.post_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(src),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(extra_tex),
                    },
                ],
            });
            post_buffers.push(buf);
            bg
        };

        let prefilter_bg = make_post_bg(
            "Fire Prefilter BG",
            BloomPassParams {
                texel: [1.0 / size.0 as f32, 1.0 / size.1 as f32, 1.0, 0.72],
                extra: [0.28, 0.0, 0.0, 0.0],
            },
            &hdr_view,
            &hdr_view,
        );

        let down_bgs = [
            make_post_bg(
                "Fire Down 0->1",
                BloomPassParams {
                    texel: [
                        1.0 / mip_sizes[0].0 as f32,
                        1.0 / mip_sizes[0].1 as f32,
                        1.0,
                        1.0,
                    ],
                    extra: [0.0; 4],
                },
                &bloom_views[0],
                &bloom_views[0],
            ),
            make_post_bg(
                "Fire Down 1->2",
                BloomPassParams {
                    texel: [
                        1.0 / mip_sizes[1].0 as f32,
                        1.0 / mip_sizes[1].1 as f32,
                        1.0,
                        1.0,
                    ],
                    extra: [0.0; 4],
                },
                &bloom_views[1],
                &bloom_views[1],
            ),
            make_post_bg(
                "Fire Down 2->3",
                BloomPassParams {
                    texel: [
                        1.0 / mip_sizes[2].0 as f32,
                        1.0 / mip_sizes[2].1 as f32,
                        1.0,
                        1.0,
                    ],
                    extra: [0.0; 4],
                },
                &bloom_views[2],
                &bloom_views[2],
            ),
        ];

        let up_bgs = [
            make_post_bg(
                "Fire Up 3->2",
                BloomPassParams {
                    texel: [
                        1.0 / mip_sizes[3].0 as f32,
                        1.0 / mip_sizes[3].1 as f32,
                        0.92,
                        0.70,
                    ],
                    extra: [0.0; 4],
                },
                &bloom_views[3],
                &bloom_views[3],
            ),
            make_post_bg(
                "Fire Up 2->1",
                BloomPassParams {
                    texel: [
                        1.0 / mip_sizes[2].0 as f32,
                        1.0 / mip_sizes[2].1 as f32,
                        0.92,
                        0.76,
                    ],
                    extra: [0.0; 4],
                },
                &bloom_views[2],
                &bloom_views[2],
            ),
            make_post_bg(
                "Fire Up 1->0",
                BloomPassParams {
                    texel: [
                        1.0 / mip_sizes[1].0 as f32,
                        1.0 / mip_sizes[1].1 as f32,
                        0.92,
                        0.80,
                    ],
                    extra: [0.0; 4],
                },
                &bloom_views[1],
                &bloom_views[1],
            ),
        ];

        let mut make_composite_bg =
            |label: &str,
             has_scene_copy: f32,
             bloom_strength: f32,
             has_distort: f32,
             src_view: &wgpu::TextureView,
             bloom_view: &wgpu::TextureView| {
                let params = BloomPassParams {
                    texel: [1.0 / size.0 as f32, 1.0 / size.1 as f32, 1.0, 1.0],
                    extra: [has_scene_copy, bloom_strength, has_distort, 0.0],
                };
                let buf = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: core::mem::size_of::<BloomPassParams>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                queue.write_buffer(&buf, 0, bytemuck::bytes_of(&params));
                let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(label),
                    layout: &self.composite_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(src_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::TextureView(bloom_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::TextureView(&distort_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 5,
                            resource: wgpu::BindingResource::TextureView(&scene_copy_view),
                        },
                    ],
                });
                post_buffers.push(buf);
                bg
            };

        let composite_bg_with_distort = make_composite_bg(
            "Fire Composite BG (Distort)",
            1.0,
            0.40,
            1.0,
            &hdr_view,
            &bloom_views[0],
        );
        let composite_bg_distort_only = make_composite_bg(
            "Fire Composite BG (Distort Only)",
            1.0,
            0.0,
            1.0,
            &empty_hdr_view,
            &empty_hdr_view,
        );
        let composite_bg_with_copy = make_composite_bg(
            "Fire Composite BG (Copy)",
            1.0,
            0.40,
            0.0,
            &hdr_view,
            &bloom_views[0],
        );
        let composite_bg_no_copy = make_composite_bg(
            "Fire Composite BG",
            0.0,
            0.40,
            0.0,
            &hdr_view,
            &bloom_views[0],
        );

        self.targets = Some(FireTargets {
            size,
            scene_copy_format,
            _hdr_texture: hdr_texture,
            hdr_view,
            _empty_hdr_texture: empty_hdr_texture,
            _distort_texture: distort_texture,
            distort_view,
            scene_copy_texture,
            _bloom_textures: bloom_textures,
            bloom_views,
            post_buffers,
            prefilter_bg,
            down_bgs,
            up_bgs,
            composite_bg_with_distort,
            composite_bg_distort_only,
            composite_bg_with_copy,
            composite_bg_no_copy,
            fire_depth_bg: Mutex::new(None),
        });
    }
}
