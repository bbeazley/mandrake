use super::{
    BLOOM_LEVELS, FireShading, for_each_fire_range, is_fire_hdr_instance,
    is_solid_depth_stamp_instance, needs_scene_copy,
};
use crate::billboard::{BillboardRenderer, TextureAtlas, for_each_multi_shard_chunk};
use mandrake_view::billboard::{BillboardInstance, SpritePassOrder};
use std::ops::Range;

pub struct FireEncodeCtx<'a> {
    pub color_target: &'a wgpu::TextureView,
    pub color_texture: Option<&'a wgpu::Texture>,
    pub depth_target: &'a wgpu::TextureView,
    pub scene_bind_group: &'a wgpu::BindGroup,
    pub billboard_buf: &'a wgpu::Buffer,
    pub billboards: &'a [BillboardInstance],
    pub sprite_order: &'a SpritePassOrder,
}

pub struct FireAtlasSet<'a> {
    pub billboard_renderer: &'a BillboardRenderer,
    pub atlas: &'a TextureAtlas,
    pub team: Option<&'a TextureAtlas>,
    pub team_flag: u32,
}

enum FireDrawMode<'b, 'a> {
    SingleAtlas(&'a wgpu::BindGroup),
    MultiAtlas {
        renderer: &'b BillboardRenderer,
        atlas: &'a TextureAtlas,
        team: Option<&'a TextureAtlas>,
        team_flag: u32,
    },
    #[allow(clippy::type_complexity)]
    Callback(&'b mut dyn FnMut(Range<u32>, &mut dyn FnMut(&'a wgpu::BindGroup, Range<u32>))),
}

impl FireShading {
    pub fn encode_scene(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        ctx: &FireEncodeCtx<'_>,
        atlases: &FireAtlasSet<'_>,
    ) {
        let use_multi = atlases.team.is_some() || atlases.atlas.shard_count() > 1;
        if !use_multi {
            let bg = atlases.atlas.shard_bind_group(0);
            self.encode_inner(device, encoder, ctx, FireDrawMode::SingleAtlas(bg));
        } else {
            self.encode_inner(
                device,
                encoder,
                ctx,
                FireDrawMode::MultiAtlas {
                    renderer: atlases.billboard_renderer,
                    atlas: atlases.atlas,
                    team: atlases.team,
                    team_flag: atlases.team_flag,
                },
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode_batched(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        color_target: &wgpu::TextureView,
        color_texture: Option<&wgpu::Texture>,
        depth_target: &wgpu::TextureView,
        scene_bind_group: &wgpu::BindGroup,
        billboard_renderer: &BillboardRenderer,
        atlas: &TextureAtlas,
        team: Option<&TextureAtlas>,
        team_flag: u32,
        billboard_buf: &wgpu::Buffer,
        billboards: &[BillboardInstance],
        sprite_order: &SpritePassOrder,
    ) {
        self.encode_scene(
            device,
            encoder,
            &FireEncodeCtx {
                color_target,
                color_texture,
                depth_target,
                scene_bind_group,
                billboard_buf,
                billboards,
                sprite_order,
            },
            &FireAtlasSet {
                billboard_renderer,
                atlas,
                team,
                team_flag,
            },
        );
    }

    pub fn encode<'a>(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        ctx: &FireEncodeCtx<'_>,
        mut for_each_atlas_run: impl FnMut(Range<u32>, &mut dyn FnMut(&'a wgpu::BindGroup, Range<u32>)),
    ) {
        self.encode_inner(
            device,
            encoder,
            ctx,
            FireDrawMode::Callback(&mut for_each_atlas_run),
        );
    }

    fn encode_inner<'a>(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        ctx: &FireEncodeCtx<'_>,
        mut draw_mode: FireDrawMode<'_, 'a>,
    ) {
        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        let sorted_end = ctx.sprite_order.sorted.end.min(ctx.billboards.len() as u32);
        let sorted_start = ctx.sprite_order.sorted.start.min(sorted_end);
        let sorted = sorted_start..sorted_end;
        let mut fire_first = u32::MAX;
        let mut fire_last = 0u32;
        for (offset, b) in ctx.billboards[sorted_start as usize..sorted_end as usize]
            .iter()
            .enumerate()
        {
            if is_fire_hdr_instance(b) {
                let idx = sorted_start + offset as u32;
                fire_first = fire_first.min(idx);
                fire_last = idx + 1;
            }
        }
        let has_fire_sprites = fire_first < fire_last;
        let has_hdr_energy = has_fire_sprites || self.ember_count > 0;
        let need_copy = needs_scene_copy(self.distort_count, self.encode_srgb);
        let copy_src = ctx.color_texture.filter(|tex| {
            need_copy
                && tex.usage().contains(wgpu::TextureUsages::COPY_SRC)
                && tex.format() == targets.scene_copy_format
                && tex.width() == targets.size.0
                && tex.height() == targets.size.1
        });
        let has_scene_copy = copy_src.is_some();
        let use_distortion = has_scene_copy && self.distort_count > 0;
        if !has_hdr_energy && !use_distortion {
            return;
        }

        if !sorted.is_empty() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Fire Foreground Depth Stamp Pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: ctx.depth_target,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, ctx.scene_bind_group, &[]);
            pass.set_vertex_buffer(0, ctx.billboard_buf.slice(..));
            match &mut draw_mode {
                FireDrawMode::SingleAtlas(bg) => {
                    pass.set_pipeline(&self.depth_stamp_pipeline);
                    pass.set_bind_group(1, *bg, &[]);
                    pass.draw(0..6, sorted.clone());
                }
                FireDrawMode::MultiAtlas {
                    renderer,
                    atlas,
                    team,
                    team_flag,
                } => {
                    pass.set_pipeline(&self.multi_depth_stamp_pipeline);
                    for_each_multi_shard_chunk(
                        ctx.billboards,
                        sorted.clone(),
                        team.is_some(),
                        *team_flag,
                        is_solid_depth_stamp_instance,
                        |keys, run| {
                            let bg = renderer.multi_shard_bind_group(device, atlas, *team, keys);
                            pass.set_bind_group(1, &bg, &[]);
                            pass.draw(0..6, run);
                        },
                    );
                }
                FireDrawMode::Callback(for_each_atlas_run) => {
                    pass.set_pipeline(&self.depth_stamp_pipeline);
                    for_each_atlas_run(sorted.clone(), &mut |atlas, run| {
                        if !run.is_empty() {
                            pass.set_bind_group(1, atlas, &[]);
                            pass.draw(0..6, run);
                        }
                    });
                }
            }
        }

        let fire_depth_bg = self.fire_depth_bind_group(device, targets, ctx.depth_target);

        if has_hdr_energy {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Fire HDR Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: &targets.hdr_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            if has_fire_sprites {
                pass.set_bind_group(0, ctx.scene_bind_group, &[]);
                pass.set_bind_group(2, &self.empty_bg, &[]);
                pass.set_bind_group(3, &fire_depth_bg, &[]);
                pass.set_vertex_buffer(0, ctx.billboard_buf.slice(..));
                let fire_span = fire_first..fire_last;
                match &mut draw_mode {
                    FireDrawMode::SingleAtlas(bg) => {
                        pass.set_pipeline(&self.fire_hdr_pipeline);
                        pass.set_bind_group(1, *bg, &[]);
                        pass.draw(0..6, fire_span);
                    }
                    FireDrawMode::MultiAtlas {
                        renderer,
                        atlas,
                        team,
                        team_flag,
                    } => {
                        pass.set_pipeline(&self.multi_fire_hdr_pipeline);
                        for_each_multi_shard_chunk(
                            ctx.billboards,
                            fire_span,
                            team.is_some(),
                            *team_flag,
                            is_fire_hdr_instance,
                            |keys, run| {
                                let bg =
                                    renderer.multi_shard_bind_group(device, atlas, *team, keys);
                                pass.set_bind_group(1, &bg, &[]);
                                pass.draw(0..6, run);
                            },
                        );
                    }
                    FireDrawMode::Callback(for_each_atlas_run) => {
                        pass.set_pipeline(&self.fire_hdr_pipeline);
                        let mut last_atlas: Option<*const wgpu::BindGroup> = None;
                        for_each_fire_range(ctx.billboards, sorted, |seg| {
                            for_each_atlas_run(seg, &mut |atlas, run| {
                                if !run.is_empty() {
                                    let ptr = core::ptr::from_ref(atlas);
                                    if last_atlas != Some(ptr) {
                                        pass.set_bind_group(1, atlas, &[]);
                                        last_atlas = Some(ptr);
                                    }
                                    pass.draw(0..6, run);
                                }
                            });
                        });
                    }
                }
            }
            if self.ember_count > 0 {
                pass.set_pipeline(&self.ember_pipeline);
                pass.set_bind_group(0, ctx.scene_bind_group, &[]);
                pass.set_bind_group(1, &fire_depth_bg, &[]);
                pass.set_vertex_buffer(0, self.ember_buffer.slice(..));
                pass.draw(0..6, 0..self.ember_count);
            }
        }

        if let Some(src_tex) = copy_src {
            encoder.copy_texture_to_texture(
                src_tex.as_image_copy(),
                targets.scene_copy_texture.as_image_copy(),
                wgpu::Extent3d {
                    width: targets.size.0,
                    height: targets.size.1,
                    depth_or_array_layers: 1,
                },
            );
        }
        if use_distortion {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Fire Distortion Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: &targets.distort_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.distort_pipeline);
            pass.set_bind_group(0, ctx.scene_bind_group, &[]);
            pass.set_bind_group(1, &fire_depth_bg, &[]);
            pass.set_vertex_buffer(0, self.distort_buffer.slice(..));
            pass.draw(0..6, 0..self.distort_count);
        }

        let run_post = |encoder: &mut wgpu::CommandEncoder,
                        label: &str,
                        pipeline: &wgpu::RenderPipeline,
                        bg: &wgpu::BindGroup,
                        dst: &wgpu::TextureView,
                        load: wgpu::LoadOp<wgpu::Color>| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: dst,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bg, &[]);
            pass.draw(0..3, 0..1);
        };

        if has_hdr_energy {
            let clear = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
            run_post(
                encoder,
                "Fire Bloom Prefilter",
                &self.prefilter_pipeline,
                &targets.prefilter_bg,
                &targets.bloom_views[0],
                clear,
            );
            for level in 0..(BLOOM_LEVELS - 1) {
                run_post(
                    encoder,
                    "Fire Bloom Downsample",
                    &self.down_pipeline,
                    &targets.down_bgs[level],
                    &targets.bloom_views[level + 1],
                    clear,
                );
            }
            for level in (0..(BLOOM_LEVELS - 1)).rev() {
                run_post(
                    encoder,
                    "Fire Bloom Upsample",
                    &self.up_pipeline,
                    &targets.up_bgs[BLOOM_LEVELS - 2 - level],
                    &targets.bloom_views[level],
                    wgpu::LoadOp::Load,
                );
            }
        }

        let composite_bg = match (has_hdr_energy, has_scene_copy, use_distortion) {
            (false, _, true) => &targets.composite_bg_distort_only,
            (true, true, true) => &targets.composite_bg_with_distort,
            (true, true, false) => &targets.composite_bg_with_copy,
            _ => &targets.composite_bg_no_copy,
        };
        run_post(
            encoder,
            "Fire HDR Composite",
            &self.composite_pipeline,
            composite_bg,
            ctx.color_target,
            wgpu::LoadOp::Load,
        );
    }
}
