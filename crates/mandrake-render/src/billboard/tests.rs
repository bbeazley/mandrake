use super::atlas::{
    atlas_cell_sizes, fit_atlas_images, fit_shared_atlas_images, grown_layout,
    grown_sharded_layout, scale_offset_i16, sharded_atlas_frames, sharded_shared_atlas_frames,
};
use super::atlas_pack::{
    build_shard_band_tasks, pack_chunks_parallel, partition_row_bands,
    run_shard_band_tasks_parallel,
};
use super::mipmap::{
    MipRectMut, MipRectRef, atlas_cell_image, blit_atlas_cell_into_page,
    downsample_rect_general_into, downsample_rect_into,
};
use super::multi_shard::{MULTI_SHARD_BG_CACHE_CAP, MultiShardLruCache};
use super::renderer::billboard_diff_range;
use super::*;
use crate::vertex::VertexLayout;
use mandrake_tag::collection::BitmapFrame;
use mandrake_view::selection::PixelRect;

#[test]
fn a_mip_level_by_rows_is_the_per_texel_sample() {
    fn per_texel(src: &image::RgbaImage, w: u32, h: u32) -> image::RgbaImage {
        let (sw, sh) = (src.width().max(1), src.height().max(1));
        let mut dst = image::RgbaImage::new(w.max(1), h.max(1));
        let axis = |i: u32, dn: u32, sn: u32| -> (u32, u32, f32) {
            let s = ((i as f32 + 0.5) * sn as f32 / dn as f32 - 0.5).clamp(0.0, (sn - 1) as f32);
            let i0 = s.floor() as u32;
            (i0, (i0 + 1).min(sn - 1), s - i0 as f32)
        };
        for y in 0..dst.height() {
            let (y0, y1, fy) = axis(y, dst.height(), sh);
            for x in 0..dst.width() {
                let (x0, x1, fx) = axis(x, dst.width(), sw);
                let (a, b) = (src.get_pixel(x0, y0).0, src.get_pixel(x1, y0).0);
                let (c, d) = (src.get_pixel(x0, y1).0, src.get_pixel(x1, y1).0);
                let mut out = [0u8; 4];
                for ch in 0..4 {
                    let top = a[ch] as f32 + (b[ch] as f32 - a[ch] as f32) * fx;
                    let bottom = c[ch] as f32 + (d[ch] as f32 - c[ch] as f32) * fx;
                    out[ch] = (top + (bottom - top) * fy).round().clamp(0.0, 255.0) as u8;
                }
                dst.put_pixel(x, y, image::Rgba(out));
            }
        }
        dst
    }
    for (w, h) in [
        (1, 1),
        (2, 1),
        (5, 3),
        (37, 64),
        (64, 37),
        (90, 71),
        (128, 128),
    ] {
        let img = image::RgbaImage::from_fn(w, h, |x, y| {
            let v = (x * 97 + y * 61 + w * 13) as u8;
            image::Rgba([
                v,
                v ^ 0x5a,
                (x * y) as u8,
                if (x + y) % 3 == 0 { 0 } else { 200 },
            ])
        });
        for &(lw, lh) in &sprite_mip_sizes(w, h)[1..] {
            assert_eq!(
                downsample_mip_level(&img, lw, lh),
                per_texel(&img, lw, lh),
                "{w}x{h} to {lw}x{lh}"
            );
        }
    }
}

#[test]
fn an_atlas_grows_in_place_until_it_widens() {
    let sizes: Vec<(u32, u32)> = (0..300u32)
        .map(|i| (20 + i % 37 * 7, 30 + i % 11 * 9))
        .collect();
    let old = atlas_layout(&sizes[..120], 8192);
    let grown = grown_layout(
        (old.width, old.height, old.layers),
        &sizes[..200],
        120,
        8192,
    )
    .unwrap();
    assert_eq!(grown.placements[..120], old.placements[..]);
    assert_eq!(grown, atlas_layout(&sizes[..200], 8192));
    assert!(
        grown_layout(
            (old.width, old.height + 1, old.layers),
            &sizes[..200],
            120,
            8192
        )
        .is_none()
    );
    let tall = vec![(1000u32, 300u32); 40];
    let narrow = atlas_layout(&tall[..3], 1024);
    let spilled = grown_layout(
        (narrow.width, narrow.height, narrow.layers),
        &tall[..5],
        3,
        1024,
    )
    .unwrap();
    assert_eq!(spilled.layers, 2);
    assert_eq!(spilled.placements[..3], narrow.placements[..]);
}

#[test]
fn atlas_layout_widens_past_the_texture_limit() {
    let sizes = vec![(256u32, 300u32); 140];
    assert_eq!(pack_shelves(&sizes, 1024).height, 35 * 300);
    let l = atlas_layout(&sizes, 8192);
    assert_eq!((l.width, l.height, l.layers), (2048, 18 * 300, 1));
    assert!(
        l.placements
            .iter()
            .all(|p| p.x + p.width <= 2048 && p.y + p.height <= l.height && p.layer == 0)
    );
    let small = atlas_layout(&sizes[..8], 8192);
    assert_eq!((small.width, small.height, small.layers), (1024, 600, 1));
    let wide = atlas_layout(&[(1500, 10)], 8192);
    assert_eq!((wide.width, wide.layers), (1500, 1));
}

#[test]
fn atlas_layout_packs_densely_past_the_texture_limit() {
    let sizes: Vec<(u32, u32)> = (0..64)
        .map(|i| if i % 2 == 0 { (2000, 1000) } else { (2000, 10) })
        .collect();
    assert_eq!(pack_shelves(&sizes, 8192).height, 16 * 1000);
    let l = atlas_layout(&sizes, 8192);
    assert_eq!((l.width, l.height, l.layers), (8000, 8 * 1000 + 8 * 10, 1));
    assert_eq!(l.placements.len(), sizes.len());
    for (i, p) in l.placements.iter().enumerate() {
        assert_eq!((p.width, p.height), sizes[i]);
        assert!(p.x + p.width <= l.width && p.y + p.height <= l.height && p.layer == 0);
        for p2 in &l.placements[..i] {
            assert!(
                p.x + p.width <= p2.x
                    || p2.x + p2.width <= p.x
                    || p.y + p.height <= p2.y
                    || p2.y + p2.height <= p.y
            );
        }
    }
    let filled = pack_shelves_ffdh(&[(600, 500), (500, 400), (400, 20)], 1024);
    assert_eq!(
        filled.placements,
        vec![
            AtlasPlacement {
                x: 0,
                y: 0,
                width: 600,
                height: 500,
                layer: 0,
            },
            AtlasPlacement {
                x: 0,
                y: 500,
                width: 500,
                height: 400,
                layer: 0,
            },
            AtlasPlacement {
                x: 600,
                y: 0,
                width: 400,
                height: 20,
                layer: 0,
            },
        ]
    );
    assert_eq!(filled.height, 900);
}

#[test]
fn atlas_layout_spills_into_multiple_pages_within_max_dim() {
    let sizes = vec![(64u32, 64u32); 37];
    let l = atlas_layout(&sizes, 256);
    assert_eq!(l.width, 256);
    assert_eq!(l.height, 256);
    assert_eq!(l.layers, 3);
    assert_eq!(l.placements.len(), 37);
    for (i, p) in l.placements.iter().enumerate() {
        assert_eq!((p.width, p.height), (64, 64));
        assert!(p.x + p.width <= 256 && p.y + p.height <= 256);
        assert!(p.layer < l.layers);
        for p2 in &l.placements[..i] {
            if p.layer == p2.layer {
                assert!(
                    p.x + p.width <= p2.x
                        || p2.x + p2.width <= p.x
                        || p.y + p.height <= p2.y
                        || p2.y + p2.height <= p.y
                );
            }
        }
    }
    assert_eq!(l.placements[0].layer, 0);
    assert_eq!(l.placements[15].layer, 0);
    assert_eq!(l.placements[16].layer, 1);
    assert_eq!(l.placements[32].layer, 2);

    let opaque = |w, h, c: u8| image::RgbaImage::from_pixel(w, h, image::Rgba([c, c, c, 255]));
    let images: Vec<_> = (0..25u8).map(|i| opaque(40, 40, 50 + i * 5)).collect();
    let (pages, frames) = build_atlas_pages(&images, &[], 256);
    assert!(pages.len() >= 2);
    assert!(pages.iter().all(|p| p.width() <= 256 && p.height() <= 256));
    assert!(frames.iter().any(|f| f.layer == 0));
    assert!(frames.iter().any(|f| f.layer >= 1));
    for (f, img) in frames.iter().zip(&images) {
        let page = &pages[f.layer as usize];
        let x0 = (f.uv_min[0] * page.width() as f32).round() as u32;
        let y0 = (f.uv_min[1] * page.height() as f32).round() as u32;
        assert_eq!(page.get_pixel(x0, y0), img.get_pixel(0, 0));
        assert_eq!(page.get_pixel(x0 - 1, y0 - 1).0, [0, 0, 0, 0]);
    }
}

#[test]
fn grown_layout_and_gpu_atlas_grow_across_page_boundaries() {
    let sizes = vec![(64u32, 64u32); 37];
    let p1 = atlas_layout(&sizes[..12], 256);
    assert_eq!((p1.width, p1.height, p1.layers), (256, 192, 1));
    let p2 = grown_layout((p1.width, p1.height, p1.layers), &sizes[..20], 12, 256).unwrap();
    assert_eq!((p2.width, p2.height, p2.layers), (256, 256, 2));
    assert_eq!(p2.placements[..12], p1.placements[..]);
    assert_eq!(p2, atlas_layout(&sizes[..20], 256));

    let p3 = grown_layout((p2.width, p2.height, p2.layers), &sizes[..37], 20, 256).unwrap();
    assert_eq!((p3.width, p3.height, p3.layers), (256, 256, 3));
    assert_eq!(p3.placements[..20], p2.placements[..]);
    assert_eq!(p3, atlas_layout(&sizes[..37], 256));
}

#[test]
fn billboard_instance_layer_survives_shade_reflection_and_submerged() {
    let frame = AtlasFrame {
        index: 7,
        uv_min: [0.1, 0.2],
        uv_max: [0.3, 0.4],
        width: 32,
        height: 32,
        offset_x: 16,
        offset_y: 32,
        layer: 3,
        shard: 5,
    };
    let base = BillboardInstance::from_atlas_frame(&frame, [1.0, 0.5, 2.0], [1.0, 1.0], false);
    assert_eq!(base.layer(), 3);
    assert_eq!(base.atlas_shard(), 5);
    let shaded = base.with_shade([63, 10, 20, 30, 40, 50, 60, 70]);
    assert_eq!(shaded.layer(), 3);
    assert_eq!(base.atlas_shard(), 5);
    let refl = base.reflection(0.0, 0.0, true, [63, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(refl.layer(), 3);
    assert_eq!(refl.atlas_shard(), 5);
    let sub = base.with_media_clip(0.0).submerged_copy(0xe000);
    assert_eq!(sub.layer(), 3);
    assert_eq!(sub.atlas_shard(), 5);
}

#[test]
fn sprite_quad_growth_truncates_and_clips() {
    assert_eq!(sprite_quad_growth(266, 10), 13);
    assert_eq!(sprite_quad_growth(-170, 17), -5);
    assert_eq!(sprite_quad_growth(291, 27), 5);
    assert!((sprite_growth_cells(266.0 / 512.0, 10) * 512.0 - 13.0).abs() < 1e-3);
    let q = engine_sprite_quad([0, 170, 200, 0], [120, -32768], (20, 17), 0);
    assert_eq!((q[0].x, q[0].y, q[1].y, q[2].x), (-5, 120, -5, 205));
    let (v0, dv) = sprite_border_uv(17);
    assert!((q[0].v - (v0 + dv * 50.0 / 170.0)).abs() < 1e-6);
    assert!((q[1].v - (v0 + dv)).abs() < 1e-6);
    let q = engine_sprite_quad([0, 170, 200, 0], [172, -32768], (20, 17), 0);
    assert_eq!(q[0].y, 172);
    assert!((q[0].v - v0).abs() < 1e-6);
}

#[test]
fn atlas_frames_have_transparent_rings_and_mip_columns() {
    assert_eq!(
        sprite_mip_sizes(20, 17),
        vec![(20, 17), (10, 8), (5, 4), (2, 2), (1, 1)]
    );
    assert_eq!(sprite_mip_sizes(96, 3).len(), 7);
    assert_eq!(sprite_mip_sizes(1, 1), vec![(1, 1)]);
    assert_eq!(
        frame_level_offsets(20, 17),
        vec![(0, 0), (21, 0), (21, 9), (21, 14), (21, 17)]
    );
    assert_eq!(frame_cell_size(20, 17), (20 + 10 + 3, 17 + 1 + 2));
    let opaque = |w, h, c: u8| image::RgbaImage::from_pixel(w, h, image::Rgba([c, c, c, 255]));
    let images = vec![
        opaque(20, 17, 200),
        opaque(7, 30, 100),
        opaque(1, 1, 50),
        opaque(64, 2, 10),
    ];
    let (pages, frames) = build_atlas_pages(&images, &[], 8192);
    assert_eq!(pages.len(), 1);
    let atlas = &pages[0];
    let mut owner = vec![usize::MAX; (atlas.width() * atlas.height()) as usize];
    for (f, img) in frames.iter().zip(images.iter()) {
        let x0 = (f.uv_min[0] * atlas.width() as f32).round() as u32;
        let y0 = (f.uv_min[1] * atlas.height() as f32).round() as u32;
        assert_eq!((f.width, f.height), img.dimensions());
        for (&(lw, lh), &(ox, oy)) in sprite_mip_sizes(f.width, f.height)
            .iter()
            .zip(frame_level_offsets(f.width, f.height).iter())
        {
            let (lx, ly) = (x0 + ox, y0 + oy);
            for y in ly - 1..ly + lh + 1 {
                for x in lx - 1..lx + lw + 1 {
                    let inside = x >= lx && x < lx + lw && y >= ly && y < ly + lh;
                    let p = atlas.get_pixel(x, y).0;
                    if inside {
                        assert_eq!(p[3], 255, "frame {} level texel {x},{y}", f.index);
                        let o = &mut owner[(y * atlas.width() + x) as usize];
                        assert_eq!(*o, usize::MAX, "overlap at {x},{y}");
                        *o = f.index;
                    } else {
                        assert_eq!(p, [0, 0, 0, 0], "ring texel {x},{y} of frame {}", f.index);
                    }
                }
            }
        }
    }
}

#[test]
fn mip_levels_follow_the_linear_blit() {
    let mut img = image::RgbaImage::new(4, 2);
    img.put_pixel(0, 0, image::Rgba([200, 100, 0, 255]));
    let l1 = downsample_mip_level(&img, 2, 1);
    assert_eq!(l1.get_pixel(0, 0).0, [50, 25, 0, 64]);
    assert_eq!(l1.get_pixel(1, 0).0, [0, 0, 0, 0]);
    let mut row = image::RgbaImage::new(3, 1);
    row.put_pixel(1, 0, image::Rgba([90, 90, 90, 255]));
    assert_eq!(
        downsample_mip_level(&row, 1, 1).get_pixel(0, 0).0,
        [90, 90, 90, 255]
    );
    let mut five = image::RgbaImage::new(5, 1);
    five.put_pixel(1, 0, image::Rgba([100, 100, 100, 255]));
    assert_eq!(
        downsample_mip_level(&five, 2, 1).get_pixel(0, 0).0,
        [75, 75, 75, 191]
    );
    assert_eq!(sprite_mip_chain(&five).len(), 3);
}

#[test]
fn test_order_for_sprite_pass_groups_and_sorts_back_to_front() {
    let sprite = |z: f32| {
        BillboardInstance::new([0.0, 0.0, z], [1.0, 1.0], [0.0; 2], [1.0; 2])
            .with_screen_aligned(true)
    };
    let band =
        BillboardInstance::screen_overlay_rect(PixelRect::new(0, 0, 1, 1), [1.0, 1.0, 0.0, 1.0]);
    let mut list = vec![band, sprite(-2.0), sprite(-9.0), sprite(-5.0)];
    let order = order_for_sprite_pass(&mut list, [0.0; 3], [0.0, 0.0, -1.0]);
    assert_eq!(order.sorted, 0..3);
    assert_eq!(order.overlay, 3..4);
    assert_eq!(order.keys, [9.0, 5.0, 2.0]);
    assert_eq!(order.interface, [false; 3]);
    let zs: Vec<f32> = list[0..3].iter().map(|i| i.position[2]).collect();
    assert_eq!(zs, [-9.0, -5.0, -2.0]);
    assert_eq!(
        list[3].flags,
        BILLBOARD_FLAG_INTERFACE_RECT | BILLBOARD_FLAG_SCREEN_OVERLAY
    );
}

#[test]
fn test_order_for_sprite_pass_interleaves_object_overlays() {
    let sprite = |z: f32| {
        BillboardInstance::new([0.0, 0.0, z], [1.0, 1.0], [0.0; 2], [1.0; 2])
            .with_screen_aligned(true)
    };
    let rect = |z: f32, x: i32| {
        BillboardInstance::interface_rect(
            [0.0, 0.0, z],
            PixelRect::new(x, 0, x + 1, 1),
            [1.0, 1.0, 0.0, 1.0],
        )
    };
    let band =
        BillboardInstance::screen_overlay_rect(PixelRect::new(5, 5, 50, 50), [1.0, 1.0, 0.0, 0.5]);
    let mut list = vec![
        sprite(-2.0),
        rect(-2.0, 1),
        rect(-2.0, 2),
        sprite(-5.0),
        sprite(-8.0),
        rect(-8.0, 3),
        band,
    ];
    let order = order_for_sprite_pass(&mut list, [0.0; 3], [0.0, 0.0, -1.0]);
    assert_eq!(order.sorted, 0..6);
    assert_eq!(order.overlay, 6..7);
    assert_eq!(order.interface, [false, true, false, false, true, true]);
    let seq: Vec<(f32, bool)> = list[..6]
        .iter()
        .map(|i| (i.position[2], i.is_interface_rect()))
        .collect();
    assert_eq!(
        seq,
        [
            (-8.0, false),
            (-8.0, true),
            (-5.0, false),
            (-2.0, false),
            (-2.0, true),
            (-2.0, true)
        ]
    );
    assert_eq!((list[4].uv_min[0], list[5].uv_min[0]), (1.0, 2.0));

    let steps = sprite_category_steps(&list, &order, &[]);
    assert_eq!(
        steps,
        [
            SpriteStep::Billboards(0..1),
            SpriteStep::Interface(1..2),
            SpriteStep::Billboards(2..4),
            SpriteStep::Interface(4..6),
            SpriteStep::Interface(6..7),
        ]
    );
}

#[test]
fn test_sprite_category_steps_keep_overlays_with_their_sprite() {
    let sprite = |z: f32| {
        BillboardInstance::new([0.0, 0.0, z], [1.0, 1.0], [0.0; 2], [1.0; 2])
            .with_screen_aligned(true)
    };
    let rect = |z: f32| {
        BillboardInstance::interface_rect([0.0, 0.0, z], PixelRect::new(0, 0, 1, 1), [1.0; 4])
    };
    let arrow = BillboardInstance::facing_arrow([0.0; 3], 0.0, [1.0; 4]);
    let mut list = vec![sprite(-6.0), rect(-6.0), sprite(-3.0), rect(-3.0), arrow];
    let order = order_for_sprite_pass(&mut list, [0.0; 3], [0.0, 0.0, -1.0]);
    let steps = sprite_category_steps(&list, &order, &[7.0, 6.0, 4.0, 1.0]);
    assert_eq!(
        steps,
        [
            SpriteStep::Triangles(0..2),
            SpriteStep::Billboards(0..1),
            SpriteStep::Interface(1..2),
            SpriteStep::Triangles(2..3),
            SpriteStep::Billboards(2..3),
            SpriteStep::Interface(3..4),
            SpriteStep::Triangles(3..4),
            SpriteStep::Billboards(4..5),
        ]
    );
}

#[test]
fn test_merge_sprite_steps_only_moves_triangles_over_disjoint_billboards() {
    let vp = crate::camera::Mat4::perspective_rh_zo(1.0, 1.0, 0.1, 100.0);
    let sprite = |x: f32, z: f32| {
        BillboardInstance::new([x, 0.0, z], [0.2, 0.2], [0.0; 2], [1.0; 2])
            .with_screen_aligned(true)
    };
    let list = [sprite(-2.0, -6.0), sprite(2.0, -5.0), sprite(-2.0, -4.0)];
    let steps = || {
        vec![
            SpriteStep::Triangles(0..1),
            SpriteStep::Billboards(0..1),
            SpriteStep::Triangles(1..2),
            SpriteStep::Billboards(1..2),
            SpriteStep::Triangles(2..3),
            SpriteStep::Billboards(2..3),
        ]
    };
    let right = [0.5, -0.1, 0.6, 0.1];
    let left = [-0.6, -0.1, -0.5, 0.1];
    let bounds = |r: core::ops::Range<u32>| Some(if r.start == 2 { left } else { right });
    assert!(list[0].screen_bounds(&vp).unwrap()[2] < 0.0);
    assert!(list[1].screen_bounds(&vp).unwrap()[0] > 0.0);
    assert_eq!(
        merge_sprite_steps(steps(), &list, &vp, bounds),
        [
            SpriteStep::Triangles(0..2),
            SpriteStep::Billboards(0..2),
            SpriteStep::Triangles(2..3),
            SpriteStep::Billboards(2..3),
        ]
    );
    let all_right = |_: core::ops::Range<u32>| Some(right);
    assert_eq!(
        merge_sprite_steps(steps(), &list, &vp, all_right),
        [
            SpriteStep::Triangles(0..2),
            SpriteStep::Billboards(0..2),
            SpriteStep::Triangles(2..3),
            SpriteStep::Billboards(2..3),
        ]
    );
    assert_eq!(merge_sprite_steps(steps(), &list, &vp, |_| None), steps());
    let with_interface = vec![
        SpriteStep::Triangles(0..1),
        SpriteStep::Interface(0..1),
        SpriteStep::Triangles(1..2),
    ];
    assert_eq!(
        merge_sprite_steps(with_interface.clone(), &list, &vp, bounds),
        with_interface
    );
}

#[test]
fn test_screen_bounds_hold_the_sprite_quad() {
    let (cam, mut sprite) = reference_sprite();
    let vp = cam.view_proj_matrix(16.0 / 9.0);
    let (right, up, _) = cam.view_axes();
    for flags in [
        BILLBOARD_FLAG_SCREEN_ALIGNED,
        BILLBOARD_FLAG_SCREEN_ALIGNED | BILLBOARD_FLAG_FLIP_X,
        0,
    ] {
        sprite.flags = flags;
        let (r, u) = if flags & BILLBOARD_FLAG_SCREEN_ALIGNED != 0 {
            (right, up)
        } else {
            sprite.sprite_basis(cam.eye_position())
        };
        let b = sprite.screen_bounds(&vp).expect("in front of the eye");
        let ([x0, x1], [y0, y1]) = sprite.effective_quad_bounds();
        let p = sprite.position;
        let corners = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)]
            .map(|(ox, oy)| core::array::from_fn(|k| p[k] + r[k] * ox + u[k] * oy));
        let q = ndc_rect(&vp, corners).unwrap();
        assert!(
            b[0] <= q[0] && b[1] <= q[1] && b[2] >= q[2] && b[3] >= q[3],
            "{b:?} {q:?}"
        );
    }
    sprite.flags = BILLBOARD_FLAG_INTERFACE_RECT;
    assert_eq!(sprite.screen_bounds(&vp), None);
}

#[test]
fn test_band_is_drawn_before_facing_arrows() {
    let sprite = BillboardInstance::new([0.0, 0.0, -4.0], [1.0, 1.0], [0.0; 2], [1.0; 2])
        .with_screen_aligned(true);
    let band = |x: i32| {
        BillboardInstance::screen_overlay_rect(
            PixelRect::new(x, 0, x + 10, 10),
            [1.0, 1.0, 0.0, 0.5],
        )
    };
    let arrow = BillboardInstance::facing_arrow([0.0; 3], 0.0, [1.0; 4]);
    let mut list = vec![band(0), band(20), arrow, sprite];
    let order = order_for_sprite_pass(&mut list, [0.0; 3], [0.0, 0.0, -1.0]);
    assert_eq!(order.sorted, 0..1);
    assert_eq!(order.overlay, 1..4);
    assert!(list[1].flags & BILLBOARD_FLAG_SCREEN_OVERLAY != 0);
    assert!(list[2].flags & BILLBOARD_FLAG_SCREEN_OVERLAY != 0);
    assert!(list[3].flags & BILLBOARD_FLAG_FACING_ARROW != 0);
    let steps = sprite_category_steps(&list, &order, &[]);
    assert_eq!(
        steps,
        [
            SpriteStep::Billboards(0..1),
            SpriteStep::Interface(1..3),
            SpriteStep::Billboards(3..4),
        ]
    );
}

fn reference_sprite() -> (crate::camera::Camera, BillboardInstance) {
    use crate::camera::Camera;
    let eye = [64.0 - 11547.0 / 512.0, 8.0, 45198.0 / 512.0 - 64.0];
    let cam = Camera::from_myth_observer(eye, 5.326173, 5.81187 - std::f32::consts::TAU, 0.0);
    let world = [64.0 - 14828.0 / 512.0, 50.0 / 512.0, 42149.0 / 512.0 - 64.0];
    let mut sprite =
        BillboardInstance::new(world, [310.0 / 512.0, 610.0 / 512.0], [0.0; 2], [1.0; 2])
            .with_screen_aligned(true);
    sprite.anchor = [170.0 / 310.0, 570.0 / 610.0];
    (cam, sprite)
}

fn view_corners(cam: &crate::camera::Camera, sprite: &BillboardInstance) -> [[f32; 2]; 2] {
    let (r, u, f) = cam.view_axes();
    let eye = cam.eye_position();
    let v = cam.view_matrix();
    [[0.0, 0.0], [1.0, 1.0]].map(|corner| {
        let (q, _) = sprite.screen_aligned_corner(eye, r, u, f, corner);
        let [x, y, _] = v.transform_point3(q);
        [x * 512.0, y * 512.0]
    })
}

fn assert_near(a: [[f32; 2]; 2], b: [[f32; 2]; 2]) {
    for (a, b) in a.iter().flatten().zip(b.iter().flatten()) {
        assert!((a - b).abs() < 0.05, "{a} {b}");
    }
}

#[test]
fn test_in_engine_view_gives_the_reference_vertices() {
    let (cam, sprite) = reference_sprite();
    let placed = sprite.in_engine_view(&EngineSpriteView::of(&cam));
    assert_near(
        view_corners(&cam, &placed),
        [[-1097.0, -1656.0], [-787.0, -1046.0]],
    );
}

#[test]
fn test_in_engine_view_rounds_the_scaled_words_down() {
    let (cam, mut sprite) = reference_sprite();
    sprite.size = [311.0 / 512.0, 610.0 / 512.0];
    sprite.anchor = [170.5 / 311.0, 570.0 / 610.0];
    let placed = sprite.in_engine_view(&EngineSpriteView::of(&cam));
    assert_near(
        view_corners(&cam, &placed),
        [[-927.0 - 171.0, -1656.0], [-927.0 + 140.0, -1046.0]],
    );
    let flipped = sprite
        .with_flip_x(true)
        .in_engine_view(&EngineSpriteView::of(&cam));
    assert_near(
        view_corners(&cam, &flipped),
        [[-927.0 - 141.0, -1656.0], [-927.0 + 170.0, -1046.0]],
    );
}

#[test]
fn test_in_engine_view_leaves_other_instances_alone() {
    let (cam, sprite) = reference_sprite();
    let view = EngineSpriteView::of(&cam);
    let centered = sprite.with_flags(sprite.flags | BILLBOARD_FLAG_CENTERED);
    assert_eq!(centered.in_engine_view(&view).position, centered.position);
    let plain = sprite.with_flags(0);
    assert_eq!(plain.in_engine_view(&view).size, plain.size);
}

#[test]
fn test_in_engine_view_clip_height_is_whole_units() {
    let (cam, sprite) = reference_sprite();
    let surface = 100.0 / 512.0;
    let view = EngineSpriteView::of(&cam);
    let placed = sprite.with_media_clip(surface).in_engine_view(&view);
    let (_, up, _) = cam.view_axes();
    let along = (placed.media[0] - placed.position[1]) * up[1] * 512.0;
    let engine = cam.engine_view();
    let expected = engine.view_coords([sprite.position[0], surface, sprite.position[2]])[1]
        - engine.view_coords(sprite.position)[1];
    assert!((along - expected as f32).abs() < 0.05, "{along} {expected}");
}

#[test]
fn sprite_plane_depth_follows_the_sprite_proc() {
    assert_eq!(sprite_plane_depth_units(-321.0, -321.0, 234.0), 234.0);
    assert_eq!(sprite_plane_depth_units(-321.0, -642.0, 235.0), 117.0);
    assert_eq!(sprite_plane_depth_units(-321.0, 311.0, 234.0), 0.0);
    assert_eq!(sprite_plane_depth_units(1.0, 1000.0, 234.0), 0.0);
    assert_eq!(sprite_plane_depth_units(-321.0, 0.0, 234.0), 0.0);
    assert!(sprite_plane_depth_units(321.0, 0.0, 234.0) > 360.0 * 512.0);
}

#[test]
fn test_screen_aligned_corner_view_plane_and_vertical_depth_plane() {
    let mut cam = mandrake_view::camera::Camera::new([3.0, 0.0, -2.0], 10.0, 0.4, 0.6);
    cam.fov_y = mandrake_view::camera::Camera::myth_fov_y();
    let (r, u, f) = cam.view_axes();
    let eye = cam.eye_position();
    let sprite = BillboardInstance::new([4.5, 0.3, -1.0], [0.6, 1.3], [0.0; 2], [1.0; 2])
        .with_anchor([0.5, 0.9])
        .with_screen_aligned(true);
    let p = sprite.position;
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let n = {
        let l = (f[0] * f[0] + f[2] * f[2]).sqrt();
        [f[0] / l, 0.0, f[2] / l]
    };
    for corner in [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]] {
        let (q, z) = sprite.screen_aligned_corner(eye, r, u, f, corner);
        assert!((dot(sub(q, eye), f) - dot(sub(p, eye), f)).abs() < 1e-4);
        let z = z.expect("plane hit");
        assert!(dot(sub(z, p), n).abs() < 1e-4);
        let a = sub(q, eye);
        let b = sub(z, eye);
        let c = [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ];
        assert!(dot(c, c).sqrt() < 1e-3);
    }
    let (_, bottom) = sprite.screen_aligned_corner(eye, r, u, f, [0.5, 0.0]);
    let (_, top) = sprite.screen_aligned_corner(eye, r, u, f, [0.5, 1.0]);
    let d0 = dot(sub(p, eye), f);
    assert!(dot(sub(bottom.unwrap(), eye), f) > d0);
    assert!(dot(sub(top.unwrap(), eye), f) < d0);
}

#[test]
fn test_billboard_instance_layout_stride_and_offsets() {
    assert_eq!(core::mem::size_of::<BillboardInstance>(), 112);
    let desc = BillboardInstance::desc();
    assert_eq!(desc.array_stride, 112);
    assert_eq!(desc.step_mode, wgpu::VertexStepMode::Instance);
    assert_eq!(desc.attributes.len(), 10);
    assert_eq!(desc.attributes[0].offset, 0);
    assert_eq!(desc.attributes[1].offset, 12);
    assert_eq!(desc.attributes[2].offset, 16);
    assert_eq!(desc.attributes[3].offset, 24);
    assert_eq!(desc.attributes[4].offset, 32);
    assert_eq!(desc.attributes[5].offset, 40);
    assert_eq!(desc.attributes[6].offset, 56);
    assert_eq!(desc.attributes[7].offset, 64);
    assert_eq!(desc.attributes[8].offset, 80);
    assert_eq!(desc.attributes[9].offset, 96);
}

#[test]
fn submerged_copy_keeps_the_rows_below_the_surface() {
    let base = BillboardInstance::new([0.0, -0.25, 0.0], [0.5, 1.0], [0.0, 0.0], [1.0, 1.0])
        .with_anchor([0.5, 1.0])
        .with_screen_aligned(true);
    let (s, c) = (30f32.to_radians().sin(), 30f32.to_radians().cos());
    let up = [0.0, c, s];
    let own = base.with_media_clip(0.0);
    let copy = own.submerged_copy(crate::media::SUBMERGED_COPY_TRANSPARENCY);
    assert_eq!(
        copy.flags & (BILLBOARD_FLAG_MEDIA_CLIP | BILLBOARD_FLAG_SUBMERGED),
        BILLBOARD_FLAG_MEDIA_CLIP | BILLBOARD_FLAG_SUBMERGED
    );
    assert_eq!(copy.tint[3], 31.0 / 255.0);
    let t0 = own.media_span(up).3.unwrap()[0];
    assert_eq!(copy.media_span(up).3, Some([0.0, t0]));
    let deep = BillboardInstance {
        position: [0.0, -2.0, 0.0],
        ..base
    }
    .with_media_clip(0.0);
    assert_eq!(deep.submerged_copy(0xe000).media_span(up).3, None);
    let dry = BillboardInstance {
        position: [0.0, 0.5, 0.0],
        ..base
    }
    .with_media_clip(0.0);
    assert_eq!(dry.submerged_copy(0xe000).media_span(up).3, None);
    let refl = base.reflection(0.0, 0.0, true, [63, 0, 0, 0, 0, 0, 0, 0]);
    let mut v = vec![copy, own, refl];
    let order = order_for_sprite_pass(&mut v, [0.0, 5.0, 5.0], [0.0, -0.5, -0.8]);
    assert_eq!(order.sorted, 0..1);
    assert_eq!(order.reflections, 1..3);
    assert_eq!(v[1], copy);
    assert_eq!(v[2], refl);
    assert_eq!(crate::media::surface_opacity(0), 255.0 / 255.0);
}

#[test]
fn media_clip_keeps_the_rows_above_the_surface() {
    let base = BillboardInstance::new([0.0, -0.25, 0.0], [0.5, 1.0], [0.0, 0.0], [1.0, 1.0])
        .with_anchor([0.5, 1.0])
        .with_screen_aligned(true);
    let (s, c) = (30f32.to_radians().sin(), 30f32.to_radians().cos());
    let up = [0.0, c, s];
    assert_eq!(base.media_span(up).3, Some([0.0, 1.0]));
    let clipped = base.with_media_clip(0.0);
    assert_eq!(
        clipped.flags & BILLBOARD_FLAG_MEDIA_CLIP,
        BILLBOARD_FLAG_MEDIA_CLIP
    );
    let (origin, lo, hi, kept) = clipped.media_span(up);
    assert_eq!(origin, base.position);
    assert_eq!((lo, hi), (0.0, 1.0));
    let t0 = kept.unwrap()[0];
    assert!((t0 - 0.25 * c).abs() < 1e-6, "t0 {t0}");
    let deep = BillboardInstance {
        position: [0.0, -2.0, 0.0],
        ..base
    }
    .with_media_clip(0.0);
    assert_eq!(deep.media_span(up).3, None);

    let r = base.reflection(0.0, 0.0, true, [63, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(
        r.flags & (BILLBOARD_FLAG_REFLECTION | BILLBOARD_FLAG_MEDIA_CLIP | BILLBOARD_FLAG_SHADE),
        BILLBOARD_FLAG_REFLECTION | BILLBOARD_FLAG_MEDIA_CLIP | BILLBOARD_FLAG_SHADE
    );
    assert_eq!(
        r.position, base.position,
        "depth from the real origin (z < m)"
    );
    assert!((r.shade_kpqr[0] - 63.0 / 255.0).abs() < 1e-6);
    let (origin, lo, hi, kept) = r.media_span(up);
    let d = 0.5 * c;
    assert!((origin[1] - (-0.25 + up[1] * d)).abs() < 1e-6);
    assert!((origin[2] - up[2] * d).abs() < 1e-6);
    assert_eq!((lo, hi), (-0.0, -1.0));
    assert!((kept.unwrap()[0] - 0.25 * c).abs() < 1e-5);

    let dry = BillboardInstance {
        position: [0.0, 0.5, 0.0],
        ..base
    };
    let r = dry.reflection(0.0, 0.125, false, [63, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(r.position[1], -0.5);
    assert_eq!(r.flags & BILLBOARD_FLAG_MEDIA_CLIP, 0);
    let (origin, lo, hi, kept) = r.media_span(up);
    assert_eq!(origin, [0.0, -0.5, 0.0]);
    assert_eq!((lo, hi), (-0.0, -1.125));
    assert_eq!(kept, Some([0.0, 1.0]));
}

#[test]
fn test_billboard_wgsl_syntax_validation() {
    let src = BillboardRenderer::BILLBOARD_SHADER_SRC;
    let module = naga::front::wgsl::parse_str(src);
    assert!(
        module.is_ok(),
        "Billboard WGSL syntax validation failed: {:?}",
        module.err()
    );
}

#[test]
fn shaders_translate_to_glsl_es_300() {
    use naga::back::glsl;
    for (name, src) in [
        ("billboard", BillboardRenderer::BILLBOARD_SHADER_SRC),
        (
            "billboard_multi",
            BillboardRenderer::BILLBOARD_MULTI_SHADER_SRC,
        ),
        ("model", crate::model::ModelRenderer::MODEL_SHADER_SRC),
        (
            "terrain",
            crate::pipeline::TerrainRenderer::TERRAIN_SHADER_SRC,
        ),
    ] {
        let module = naga::front::wgsl::parse_str(src).unwrap();
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let (module, info) = naga::back::pipeline_constants::process_overrides(
            &module,
            &info,
            None,
            &naga::back::PipelineConstants::default(),
        )
        .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let options = glsl::Options {
            version: glsl::Version::Embedded {
                version: 300,
                is_webgl: true,
            },
            ..Default::default()
        };
        for ep in &module.entry_points {
            let pipeline = glsl::PipelineOptions {
                shader_stage: ep.stage,
                entry_point: ep.name.clone(),
                multiview: None,
            };
            let mut out = String::new();
            glsl::Writer::new(
                &mut out,
                &module,
                &info,
                &options,
                &pipeline,
                naga::proc::BoundsCheckPolicies::default(),
            )
            .and_then(|mut w| w.write().map(|_| ()))
            .unwrap_or_else(|e| panic!("{name} {}: {e:?}", ep.name));
            assert!(out.starts_with("#version 300 es"), "{name} {}", ep.name);
        }
    }
}

#[test]
fn test_sprite_view_selector_8_views() {
    let two_pi = core::f32::consts::PI * 2.0;

    let (view, flip) = select_sprite_view(0.0, 0.0, 8);
    assert_eq!(view, 0);
    assert!(!flip);

    let (view, flip) = select_sprite_view(core::f32::consts::FRAC_PI_2, 0.0, 8);
    assert_eq!(view, 2);
    assert!(!flip);

    let (view, flip) = select_sprite_view(core::f32::consts::PI, 0.0, 8);
    assert_eq!(view, 4);
    assert!(!flip);

    let (view, flip) = select_sprite_view(3.0 * core::f32::consts::FRAC_PI_2, 0.0, 8);
    assert_eq!(view, 6);
    assert!(!flip);

    let (view, flip) = select_sprite_view(0.0, two_pi, 8);
    assert_eq!(view, 0);
    assert!(!flip);
}

#[test]
fn test_sprite_view_selector_symmetrical_5_views() {
    let (view, flip) = select_sprite_view(0.0, 0.0, 5);
    assert_eq!(view, 0);
    assert!(!flip);

    let (view, flip) = select_sprite_view(core::f32::consts::FRAC_PI_4, 0.0, 5);
    assert_eq!(view, 1);
    assert!(!flip);

    let (view, flip) = select_sprite_view(core::f32::consts::FRAC_PI_2, 0.0, 5);
    assert_eq!(view, 2);
    assert!(!flip);

    let (view, flip) = select_sprite_view(core::f32::consts::PI, 0.0, 5);
    assert_eq!(view, 4);
    assert!(!flip);

    let (view, flip) = select_sprite_view(5.0 * core::f32::consts::FRAC_PI_4, 0.0, 5);
    assert_eq!(view, 3);
    assert!(flip);

    let (view, flip) = select_sprite_view(3.0 * core::f32::consts::FRAC_PI_2, 0.0, 5);
    assert_eq!(view, 2);
    assert!(flip);

    let (view, flip) = select_sprite_view(7.0 * core::f32::consts::FRAC_PI_4, 0.0, 5);
    assert_eq!(view, 1);
    assert!(flip);
}

#[test]
fn test_sprite_view_selector_symmetrical_helper() {
    let (view, flip) = select_sprite_view_symmetrical(3.0 * core::f32::consts::FRAC_PI_2, 0.0, 8);
    assert_eq!(view, 2);
    assert!(flip);

    let (view, flip) = select_sprite_view(0.0, 0.0, 9);
    assert_eq!(view, 0);
    assert!(!flip);

    let (view, flip) = select_sprite_view(3.0 * core::f32::consts::FRAC_PI_2, 0.0, 9);
    assert_eq!(view, 4);
    assert!(flip);
}

#[test]
fn test_interface_rect_encoding() {
    let rect = PixelRect::new(1747, 950, 1843, 951);
    let inst = BillboardInstance::interface_rect([1.0, 2.0, 3.0], rect, [1.0, 1.0, 0.0, 0.5]);
    assert_eq!(inst.flags, BILLBOARD_FLAG_INTERFACE_RECT);
    assert_eq!(inst.position, [1.0, 2.0, 3.0]);
    assert_eq!(inst.uv_min, [1747.0, 950.0]);
    assert_eq!(inst.uv_max, [1843.0, 951.0]);
    assert_eq!(inst.tint, [1.0, 1.0, 0.0, 0.5]);
}

#[test]
fn test_facing_arrow_builder() {
    let arrow = BillboardInstance::facing_arrow([10.0, 0.5, 20.0], 1.57, [1.0, 0.9, 0.2, 1.0]);
    assert_eq!(arrow.position, [10.0, 0.5, 20.0]);
    assert_eq!(
        arrow.flags & BILLBOARD_FLAG_FACING_ARROW,
        BILLBOARD_FLAG_FACING_ARROW
    );
    assert_eq!(arrow.tint, [1.0, 0.9, 0.2, 1.0]);
    assert_eq!(arrow.anchor, [1.57, 0.0]);
    assert!((arrow.size[0] - 0.382_683).abs() < 1e-4);
    assert!((arrow.size[1] - 1.75).abs() < 1e-6);
}

#[test]
fn test_facing_arrow_decoded_polygons() {
    let arrow = BillboardInstance::facing_arrow([0.0; 3], 0.0, [1.0; 4]);
    assert!(arrow.facing_arrow_contains(0.0, 0.0));
    assert!(arrow.facing_arrow_contains(0.06, 1.0));
    assert!(!arrow.facing_arrow_contains(0.07, 1.0));
    assert!(!arrow.facing_arrow_contains(0.0, -0.01));
    assert!(arrow.facing_arrow_contains(0.0, 1.74));
    assert!(arrow.facing_arrow_contains(0.18, 1.30));
    assert!(!arrow.facing_arrow_contains(0.18, 1.25));
    assert!(!arrow.facing_arrow_contains(0.0, 1.76));
    assert!(!arrow.facing_arrow_contains(0.2, 1.4));
}

#[test]
fn test_frame_to_rgba_palette_transparency() {
    let palette = vec![[0, 0, 255, 0], [255, 0, 255, 255], [0, 255, 0, 255]];
    let make = |flags: u16, pixels: Vec<u8>| BitmapFrame {
        index: 0,
        name: "test".into(),
        width: 2,
        height: 2,
        offset_x: 0,
        offset_y: 0,
        flags,
        pixel_data_offset: 0,
        pixel_data_size: 4,
        pixels: pixels.into(),
        wide_pixels: Default::default(),
    };

    for flags in [0x0002u16, 0x0004u16] {
        let img = frame_to_rgba_image(&make(flags, vec![0, 1, 2, 0]), &palette);
        assert_eq!(img.width(), 2);
        assert_eq!(img.height(), 2);
        assert_eq!(img.get_pixel(0, 0).0, [0, 0, 0, 0]);
        assert_eq!(img.get_pixel(1, 0).0, [255, 0, 255, 255]);
        assert_eq!(img.get_pixel(0, 1).0, [0, 255, 0, 255]);
        assert_eq!(img.get_pixel(1, 1).0, [0, 0, 0, 0]);
    }

    let opaque = frame_to_rgba_image(&make(0x0040, vec![0, 2, 0, 2]), &palette);
    assert_eq!(opaque.get_pixel(0, 0).0, [0, 0, 0, 255]);
    assert_eq!(opaque.get_pixel(1, 0).0, [0, 255, 0, 255]);
    assert_eq!(opaque.get_pixel(0, 1).0, [0, 0, 0, 255]);
    assert_eq!(opaque.get_pixel(1, 1).0, [0, 255, 0, 255]);
    assert!(opaque.pixels().all(|p| p.0 != [255, 0, 255, 255]));
}

#[test]
fn test_negative_and_wrapping_yaw_angles() {
    let two_pi = core::f32::consts::PI * 2.0;

    let (view, flip) = select_sprite_view(-core::f32::consts::FRAC_PI_2, 0.0, 8);
    assert_eq!(view, 6);
    assert!(!flip);

    let (view, flip) = select_sprite_view(-core::f32::consts::FRAC_PI_2, 0.0, 5);
    assert_eq!(view, 2);
    assert!(flip);

    let (view, flip) = select_sprite_view(two_pi * 5.0, 0.0, 8);
    assert_eq!(view, 0);
    assert!(!flip);
}

#[test]
fn test_billboard_instance_builders() {
    let inst = BillboardInstance::new([1.0, 2.0, 3.0], [2.0, 4.0], [0.0, 0.0], [1.0, 1.0])
        .with_flip_x(true)
        .with_cylindrical(true)
        .with_centered(true)
        .with_tint([1.0, 0.5, 0.25, 0.8]);

    assert_eq!(inst.position, [1.0, 2.0, 3.0]);
    assert_eq!(inst.size, [2.0, 4.0]);
    assert_eq!(
        inst.flags,
        BILLBOARD_FLAG_FLIP_X | BILLBOARD_FLAG_CYLINDRICAL | BILLBOARD_FLAG_CENTERED
    );
    assert_eq!(inst.tint, [1.0, 0.5, 0.25, 0.8]);
}

#[test]
fn test_billboard_anchor_registration_point_and_horizontal_flip() {
    let frame = AtlasFrame {
        index: 0,
        uv_min: [0.1, 0.2],
        uv_max: [0.6, 0.8],
        width: 100,
        height: 80,
        offset_x: 25,
        offset_y: 60,
        layer: 0,
        shard: 0,
    };

    let unflipped =
        BillboardInstance::from_atlas_frame(&frame, [10.0, 0.0, 20.0], [4.0, 3.2], false);
    assert!((unflipped.anchor[0] - 0.25).abs() < 1e-5);
    assert!((unflipped.anchor[1] - 0.75).abs() < 1e-5);
    assert_eq!(unflipped.flags & BILLBOARD_FLAG_FLIP_X, 0);

    let (x_bounds, y_bounds) = unflipped.effective_quad_bounds();
    assert!((x_bounds[0] - (-1.0)).abs() < 1e-5);
    assert!((x_bounds[1] - 3.0).abs() < 1e-5);
    assert!((y_bounds[0] - (-0.8)).abs() < 1e-5);
    assert!((y_bounds[1] - 2.4).abs() < 1e-5);

    let flipped = BillboardInstance::from_atlas_frame(&frame, [10.0, 0.0, 20.0], [4.0, 3.2], true);
    assert_eq!(flipped.flags & BILLBOARD_FLAG_FLIP_X, BILLBOARD_FLAG_FLIP_X);
    let (fx_bounds, fy_bounds) = flipped.effective_quad_bounds();
    assert!((fx_bounds[0] - (-3.0)).abs() < 1e-5);
    assert!((fx_bounds[1] - 1.0).abs() < 1e-5);
    assert!((fy_bounds[0] - (-0.8)).abs() < 1e-5);
    assert!((fy_bounds[1] - 2.4).abs() < 1e-5);
}

#[test]
fn test_billboard_anchor_uses_signed_key_point() {
    let frame = AtlasFrame {
        index: 0,
        uv_min: [0.0, 0.0],
        uv_max: [1.0, 1.0],
        width: 10,
        height: 20,
        offset_x: 5,
        offset_y: 21,
        layer: 0,
        shard: 0,
    };
    let inst = BillboardInstance::from_atlas_frame(&frame, [0.0; 3], [1.0, 2.0], false);
    let (_, y) = inst.effective_quad_bounds();
    assert!((y[0] - 0.1).abs() < 1e-5, "bottom {}", y[0]);
    assert!((y[1] - 2.1).abs() < 1e-5, "top {}", y[1]);

    let frame = AtlasFrame {
        offset_x: -2,
        offset_y: 0,
        ..frame
    };
    let inst = BillboardInstance::from_atlas_frame(&frame, [0.0; 3], [1.0, 2.0], false);
    let (x, y) = inst.effective_quad_bounds();
    assert!(
        (x[0] - 0.2).abs() < 1e-5 && (x[1] - 1.2).abs() < 1e-5,
        "{x:?}"
    );
    assert!((y[0] - (-2.0)).abs() < 1e-5 && y[1].abs() < 1e-5, "{y:?}");
}

#[test]
fn billboard_shader_guards_degenerate_edges() {
    let src = BillboardRenderer::BILLBOARD_SHADER_SRC;
    assert!(src.contains("xz_len > 1.0e-4"));
    assert!(src.contains("max(clip.w, 1.0e-4)"));
}

#[test]
fn sharded_atlas_layout_bounds_shard_bytes_and_preserves_native_resolution() {
    let page_bytes = 256u64 * 256 * 4;
    let max_shard_bytes = page_bytes * 2;
    let sizes = vec![(64u32, 64u32); 80];
    let layout = sharded_atlas_layout(&sizes, 256, max_shard_bytes);
    assert_eq!(layout.shards.len(), 3);
    assert_eq!(layout.placements.len(), 80);
    for spec in &layout.shards {
        assert!(spec.width <= 256 && spec.height <= 256);
        assert!(spec.layers <= 2);
        assert!(spec.estimated_bytes() <= max_shard_bytes);
    }
    assert_eq!(layout.shards[0].layers, 2);
    assert_eq!(layout.shards[1].layers, 2);
    assert_eq!(layout.shards[2].layers, 1);

    for (i, p) in layout.placements.iter().enumerate() {
        let spec = layout.shards[p.shard as usize];
        assert_eq!((p.width, p.height), sizes[i]);
        assert!(p.layer < spec.layers);
        assert!(p.x + p.width <= spec.width && p.y + p.height <= spec.height);
        for p2 in &layout.placements[..i] {
            if p.shard == p2.shard && p.layer == p2.layer {
                assert!(
                    p.x + p.width <= p2.x
                        || p2.x + p2.width <= p.x
                        || p.y + p.height <= p2.y
                        || p2.y + p2.height <= p.y
                );
            }
        }
    }
}

#[test]
fn sharded_atlas_layout_isolates_oversized_sprites_on_dedicated_shards() {
    let mut sizes = vec![(1024u32, 1024u32); 80];
    sizes[10] = (5000, 3000);
    let layout = sharded_atlas_layout(&sizes, 8192, ATLAS_SHARD_MAX_BYTES);
    assert!(layout.shards.len() >= 3);
    let big = layout.placements[10];
    let big_spec = layout.shards[big.shard as usize];
    assert_eq!((big.x, big.y, big.layer), (0, 0, 0));
    assert_eq!(
        (big_spec.width, big_spec.height, big_spec.layers),
        (5000, 3000, 1)
    );
    for (idx, spec) in layout.shards.iter().enumerate() {
        if idx != big.shard as usize {
            assert!(spec.width <= ATLAS_PAGE_CAP && spec.height <= ATLAS_PAGE_CAP);
            assert!(spec.estimated_bytes() <= ATLAS_SHARD_MAX_BYTES);
        }
    }
}

#[test]
fn grown_sharded_layout_keeps_completed_shards_unchanged() {
    let page_bytes = 256u64 * 256 * 4;
    let max_shard_bytes = page_bytes * 2;
    let sizes = vec![(64u32, 64u32); 80];
    let first = sharded_atlas_layout(&sizes[..40], 256, max_shard_bytes);
    assert_eq!(first.shards.len(), 2);
    let grown = grown_sharded_layout(
        &first.shards,
        &sizes,
        40,
        256,
        max_shard_bytes,
        ATLAS_MAX_ARRAY_LAYERS,
    )
    .unwrap();
    assert_eq!(grown.shards.len(), 3);
    assert_eq!(grown.shards[0], first.shards[0]);
    assert_eq!(grown.placements[..40], first.placements[..]);
    assert!(grown.placements[40..].iter().all(|p| p.shard >= 1));
    assert_eq!(grown, sharded_atlas_layout(&sizes, 256, max_shard_bytes));
}

#[test]
fn sharded_atlas_frames_compute_per_shard_uvs() {
    let images = vec![
        image::RgbaImage::from_pixel(40, 40, image::Rgba([255, 0, 0, 255])),
        image::RgbaImage::from_pixel(40, 40, image::Rgba([0, 255, 0, 255])),
        image::RgbaImage::from_pixel(300, 120, image::Rgba([0, 0, 255, 255])),
    ];
    let sizes = atlas_cell_sizes(&images);
    let layout = pack_shelves_sharded(&sizes, 128, 128, 128 * 128 * 4);
    assert_eq!(layout.shards.len(), 2);
    let frames = sharded_atlas_frames(&images, &[(10, 20), (5, 5), (150, 60)], &layout);
    assert_eq!(frames[0].shard, 0);
    assert_eq!(frames[1].shard, 0);
    assert_eq!(frames[2].shard, 1);
    let spec2 = layout.shards[1];
    let expected_u0 = 1.0 / spec2.width as f32;
    let expected_u1 = 301.0 / spec2.width as f32;
    assert!((frames[2].uv_min[0] - expected_u0).abs() < 1e-6);
    assert!((frames[2].uv_max[0] - expected_u1).abs() < 1e-6);
}

#[test]
fn fit_atlas_images_downscales_oversized_single_frame_within_limit() {
    let images = vec![
        image::RgbaImage::from_pixel(64, 32, image::Rgba([10, 20, 30, 255])),
        image::RgbaImage::from_pixel(400, 200, image::Rgba([200, 100, 50, 255])),
    ];
    let offsets = vec![(10i16, 5i16), (200i16, 100i16)];
    let max_dim = 256;
    let fitted = fit_atlas_images(&images, &offsets, max_dim);
    let fitted_offsets = fitted.offsets.as_ref();
    let fitted = fitted.images.as_ref();
    assert_eq!(fitted.len(), 2);
    assert_eq!((fitted[0].width(), fitted[0].height()), (64, 32));
    assert_eq!(fitted_offsets[0], (10, 5));

    let (cw1, ch1) = frame_cell_size(fitted[1].width(), fitted[1].height());
    assert!(cw1 <= max_dim && ch1 <= max_dim);
    assert!(fitted[1].width() < 400 && fitted[1].height() < 200);
    assert!(fitted_offsets[1].0 > 0 && fitted_offsets[1].0 < 200);

    let layout = sharded_atlas_layout_with_limits(
        &atlas_cell_sizes(fitted),
        max_dim,
        ATLAS_SHARD_MAX_BYTES,
        ATLAS_MAX_ARRAY_LAYERS,
    );
    for spec in &layout.shards {
        assert!(spec.width <= max_dim && spec.height <= max_dim);
        assert!(spec.layers <= ATLAS_MAX_ARRAY_LAYERS);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn grow_atlas_append_matches_source_pixels_across_growth_and_sharding() {
    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        let mut f = std::pin::pin!(f);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        loop {
            if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::yield_now();
        }
    }

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let Ok(adapter) = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    })) else {
        return;
    };
    let Ok((device, queue)) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("grow_atlas_append test"),
        required_features: wgpu::Features::empty(),
        required_limits: adapter.limits(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::default(),
        trace: wgpu::Trace::Off,
    })) else {
        return;
    };

    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Test Atlas Layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    multisampled: false,
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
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

    let make_img = |seed: u8, w: u32, h: u32| {
        image::RgbaImage::from_fn(w, h, |x, y| {
            image::Rgba([
                seed.wrapping_mul(37).wrapping_add((x * 7) as u8),
                seed.wrapping_mul(53).wrapping_add((y * 11) as u8),
                seed.wrapping_mul(97).wrapping_add(((x ^ y) * 13) as u8),
                255,
            ])
        })
    };

    let batch1 = vec![
        make_img(1, 24, 24),
        make_img(2, 32, 16),
        make_img(3, 28, 28),
    ];
    let off1 = vec![(12i16, 12i16), (16, 8), (14, 14)];
    let batch2 = vec![
        make_img(4, 40, 48),
        make_img(5, 36, 36),
        make_img(6, 48, 32),
    ];
    let off2 = vec![(20i16, 24i16), (18, 18), (24, 16)];
    let batch3: Vec<image::RgbaImage> = (0..8u8).map(|i| make_img(7 + i, 44, 44)).collect();
    let off3 = vec![(22i16, 22i16); batch3.len()];

    let expected_cells: Vec<image::RgbaImage> = batch1
        .iter()
        .chain(&batch2)
        .chain(&batch3)
        .map(atlas_cell_image)
        .collect();
    let expected_offsets: Vec<(i16, i16)> =
        off1.iter().chain(&off2).chain(&off3).copied().collect();

    let budget = AtlasBudget {
        max_dim: 256,
        max_shard_bytes: 256u64 * 128 * 4,
    };

    let atlas1 =
        grow_atlas_append_with_budget(&device, &queue, &layout, None, &batch1, &off1, budget);
    assert_eq!(atlas1.shards.len(), 1);
    let h1 = atlas1.shards[0].height;
    drop(batch1);
    let atlas2 = grow_atlas_append_with_budget(
        &device,
        &queue,
        &layout,
        Some(&atlas1),
        &batch2,
        &off2,
        budget,
    );
    assert_eq!(atlas2.shards.len(), 1);
    assert!(
        atlas2.shards[0].height > h1,
        "second append must grow trailing shard height ({} -> {})",
        h1,
        atlas2.shards[0].height
    );
    drop(batch2);
    let atlas3 = grow_atlas_append_with_budget(
        &device,
        &queue,
        &layout,
        Some(&atlas2),
        &batch3,
        &off3,
        budget,
    );
    drop(batch3);

    assert_eq!(atlas3.frames.len(), expected_cells.len());
    assert!(
        atlas3.shards.len() >= 2,
        "tight shard byte budget should exercise multi-shard append spill, got {} shards",
        atlas3.shards.len()
    );

    let read_layer = |shard: &AtlasShard, layer: u32| -> Vec<u8> {
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let unpadded = shard.width * 4;
        let padded = unpadded.div_ceil(align) * align;
        let buf_size = u64::from(padded) * u64::from(shard.height);
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Atlas Readback"),
            size: buf_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Atlas Readback Encoder"),
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &shard.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(shard.height),
                },
            },
            wgpu::Extent3d {
                width: shard.width,
                height: shard.height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(std::iter::once(encoder.finish()));
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().unwrap().unwrap();
        let mapped = slice.get_mapped_range().unwrap();
        let mut rgba = Vec::with_capacity((unpadded * shard.height) as usize);
        for row in 0..shard.height as usize {
            let start = row * padded as usize;
            rgba.extend_from_slice(&mapped[start..start + unpadded as usize]);
        }
        drop(mapped);
        staging.unmap();
        rgba
    };

    let mut cached_layers: std::collections::HashMap<(u32, u32), Vec<u8>> =
        std::collections::HashMap::new();
    for (idx, (frame, expected_cell)) in atlas3.frames.iter().zip(&expected_cells).enumerate() {
        assert_eq!(frame.index, idx);
        assert_eq!((frame.offset_x, frame.offset_y), expected_offsets[idx]);
        let shard = &atlas3.shards[frame.shard as usize];
        let layer_rgba = cached_layers
            .entry((frame.shard, frame.layer))
            .or_insert_with(|| read_layer(shard, frame.layer));
        let cell_x = ((frame.uv_min[0] * shard.width as f32).round() as u32)
            .checked_sub(1)
            .expect("1px gutter x");
        let cell_y = ((frame.uv_min[1] * shard.height as f32).round() as u32)
            .checked_sub(1)
            .expect("1px gutter y");
        let cw = expected_cell.width();
        let ch = expected_cell.height();
        for y in 0..ch {
            let dst_start = (((cell_y + y) * shard.width + cell_x) * 4) as usize;
            let src_start = ((y * cw) * 4) as usize;
            let row_len = (cw * 4) as usize;
            assert_eq!(
                &layer_rgba[dst_start..dst_start + row_len],
                &expected_cell.as_raw()[src_start..src_start + row_len],
                "frame {idx} row {y} mismatch on shard {} layer {}",
                frame.shard,
                frame.layer
            );
        }
    }
}

#[test]
fn billboard_diff_range_skips_identical_and_uploads_only_changed_span() {
    let stride = core::mem::size_of::<BillboardInstance>();
    let make = |x: f32| BillboardInstance {
        position: [x, 0.0, 0.0],
        flags: 0,
        size: [1.0, 1.0],
        uv_min: [0.0, 0.0],
        uv_max: [1.0, 1.0],
        tint: [1.0; 4],
        anchor: [0.5, 0.5],
        media: [0.0; 4],
        shade_kpqr: [1.0, 0.0, 0.0, 0.0],
        shade_xyz: [0.0; 4],
    };
    let mut uploaded = Vec::new();
    let sync = |uploaded: &mut Vec<u8>, next: &[BillboardInstance]| {
        let bytes = bytemuck::cast_slice::<BillboardInstance, u8>(next);
        let range = billboard_diff_range(uploaded, bytes, stride);
        if let Some(ref r) = range {
            let s = r.start * stride;
            let e = r.end * stride;
            if e > uploaded.len() {
                uploaded.resize(e, 0);
            }
            uploaded[s..e].copy_from_slice(&bytes[s..e]);
        }
        range
    };

    assert_eq!(sync(&mut uploaded, &[]), None);

    let initial = [make(1.0), make(2.0), make(3.0), make(4.0)];
    assert_eq!(sync(&mut uploaded, &initial), Some(0..4));
    assert_eq!(sync(&mut uploaded, &initial), None);

    assert_eq!(sync(&mut uploaded, &initial[..2]), None);
    assert_eq!(sync(&mut uploaded, &initial), None);

    let mut mid = initial;
    mid[2] = make(30.0);
    assert_eq!(sync(&mut uploaded, &mid), Some(2..3));
    assert_eq!(sync(&mut uploaded, &mid), None);

    let grown = [mid[0], mid[1], mid[2], mid[3], make(5.0), make(6.0)];
    assert_eq!(sync(&mut uploaded, &grown), Some(4..6));
    assert_eq!(sync(&mut uploaded, &grown), None);

    uploaded.clear();
    assert_eq!(sync(&mut uploaded, &grown), Some(0..6));
}

#[test]
fn for_each_multi_shard_chunk_batches_sorts_filters_and_splits_on_ninth() {
    const TEAM_FLAG: u32 = 1 << 31;
    let make = |shard: u32, team: bool, fire: bool| {
        let mut b = BillboardInstance::default().with_atlas_shard(shard);
        if team {
            b.flags |= TEAM_FLAG;
        }
        if fire {
            b.flags |= BILLBOARD_FLAG_FIRE_FLAME;
        }
        b
    };
    let instances = [
        make(10, false, false),
        make(6, false, true),
        make(0, false, false),
        make(4, false, false),
        make(27, false, false),
        make(26, false, false),
        make(6, false, false),
        make(1, true, false),
        make(2, false, false),
        make(3, false, false),
        make(5, false, false),
    ];

    let mut all_chunks = Vec::new();
    for_each_multi_shard_chunk(
        &instances,
        0..instances.len() as u32,
        true,
        TEAM_FLAG,
        |_| true,
        |keys, range| all_chunks.push((keys, range)),
    );
    assert_eq!(all_chunks.len(), 2);
    assert_eq!(all_chunks[0].1, 0..9);
    assert_eq!(all_chunks[0].0, [0, 2, 4, 6, 10, 26, 27, (1 << 9) | 1]);
    assert_eq!(all_chunks[1].1, 9..11);
    assert_eq!(all_chunks[1].0[0..2], [3, 5]);
    assert!(
        all_chunks[1].0[2..]
            .iter()
            .all(|&k| k == UNUSED_ATLAS_SLOT_KEY)
    );

    let mut fire_only = Vec::new();
    for_each_multi_shard_chunk(
        &instances,
        0..instances.len() as u32,
        true,
        TEAM_FLAG,
        |b| (b.flags & BILLBOARD_FLAG_FIRE_ANY) != 0,
        |keys, range| fire_only.push((keys, range)),
    );
    assert_eq!(fire_only.len(), 1);
    assert_eq!(fire_only[0].1, 1..2);
    assert_eq!(fire_only[0].0[0], 6);
}

#[test]
fn shared_atlas_frames_alias_packed_rect_with_distinct_offsets() {
    let images = vec![
        image::RgbaImage::from_pixel(32, 48, image::Rgba([255, 0, 0, 255])),
        image::RgbaImage::from_pixel(16, 16, image::Rgba([0, 255, 0, 255])),
    ];
    let frame_refs = vec![
        AtlasFrameRef {
            image_index: 0,
            offset_x: 10,
            offset_y: 40,
        },
        AtlasFrameRef {
            image_index: 0,
            offset_x: 22,
            offset_y: 12,
        },
        AtlasFrameRef {
            image_index: 1,
            offset_x: 8,
            offset_y: 8,
        },
    ];
    let layout = sharded_atlas_layout_with_limits(
        &atlas_cell_sizes(&images),
        256,
        ATLAS_SHARD_MAX_BYTES,
        ATLAS_MAX_ARRAY_LAYERS,
    );
    assert_eq!(layout.placements.len(), 2);
    let frames = sharded_shared_atlas_frames(&images, &frame_refs, &layout);
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[0].index, 0);
    assert_eq!(frames[1].index, 1);
    assert_eq!(frames[0].uv_min, frames[1].uv_min);
    assert_eq!(frames[0].uv_max, frames[1].uv_max);
    assert_eq!(frames[0].width, frames[1].width);
    assert_eq!(frames[0].height, frames[1].height);
    assert_eq!(frames[0].layer, frames[1].layer);
    assert_eq!(frames[0].shard, frames[1].shard);
    assert_eq!((frames[0].offset_x, frames[0].offset_y), (10, 40));
    assert_eq!((frames[1].offset_x, frames[1].offset_y), (22, 12));
    assert_ne!(frames[0].uv_min, frames[2].uv_min);
    assert_eq!((frames[2].offset_x, frames[2].offset_y), (8, 8));
}

#[test]
fn fit_shared_atlas_images_scales_all_aliased_frame_offsets() {
    let images = vec![image::RgbaImage::new(100, 100)];
    let frame_refs = vec![
        AtlasFrameRef {
            image_index: 0,
            offset_x: 20,
            offset_y: 80,
        },
        AtlasFrameRef {
            image_index: 0,
            offset_x: 60,
            offset_y: 40,
        },
    ];
    let fitted = fit_shared_atlas_images(&images, &frame_refs, 64);
    let img = &fitted.images[0];
    assert!(img.width() < 100 && img.height() < 100);
    let expected_x0 = scale_offset_i16(20, 100, img.width());
    let expected_y0 = scale_offset_i16(80, 100, img.height());
    let expected_x1 = scale_offset_i16(60, 100, img.width());
    let expected_y1 = scale_offset_i16(40, 100, img.height());
    assert_eq!(
        (fitted.frame_refs[0].offset_x, fitted.frame_refs[0].offset_y),
        (expected_x0, expected_y0)
    );
    assert_eq!(
        (fitted.frame_refs[1].offset_x, fitted.frame_refs[1].offset_y),
        (expected_x1, expected_y1)
    );
}

#[test]
fn blit_atlas_cell_into_page_matches_reference_sequential_and_parallel() {
    let dims: &[(u32, u32)] = &[
        (1, 1),
        (1, 2),
        (2, 1),
        (1, 17),
        (19, 1),
        (2, 2),
        (3, 5),
        (5, 3),
        (7, 7),
        (8, 8),
        (13, 19),
        (16, 16),
        (3, 41),
        (45, 5),
        (32, 24),
        (27, 31),
        (11, 6),
        (9, 14),
        (18, 9),
        (25, 13),
    ];
    let images: Vec<image::RgbaImage> = dims
        .iter()
        .enumerate()
        .map(|(idx, &(w, h))| {
            image::RgbaImage::from_fn(w, h, |x, y| {
                let seed = (idx as u32 * 37 + x * 13 + y * 29) & 0xff;
                let a = if (x + y + idx as u32).is_multiple_of(5) {
                    0
                } else {
                    ((seed * 3 + 55) & 0xff) as u8
                };
                let premul = |c: u8| ((u32::from(c) * u32::from(a)) / 255) as u8;
                image::Rgba([
                    premul((seed.wrapping_mul(5).wrapping_add(17)) as u8),
                    premul((seed.wrapping_mul(11).wrapping_add(73)) as u8),
                    premul((seed.wrapping_mul(19).wrapping_add(131)) as u8),
                    a,
                ])
            })
        })
        .collect();

    let sizes = atlas_cell_sizes(&images);
    let layout = atlas_layout(&sizes, 256);
    assert_eq!(layout.layers, 1);

    let mut reference = image::RgbaImage::new(layout.width, layout.height);
    for (img, p) in images.iter().zip(&layout.placements) {
        let cell = atlas_cell_image(img);
        image::imageops::replace(&mut reference, &cell, p.x.into(), p.y.into());
    }

    let mut direct_seq = image::RgbaImage::new(layout.width, layout.height);
    let mut col_scratch = Vec::new();
    for (img, p) in images.iter().zip(&layout.placements) {
        blit_atlas_cell_into_page(
            direct_seq.as_mut(),
            layout.width,
            0,
            p.x,
            p.y,
            img,
            &mut col_scratch,
        );
    }
    assert_eq!(
        direct_seq.as_raw(),
        reference.as_raw(),
        "single-threaded direct blit must be byte-for-byte identical to atlas_cell_image + replace"
    );

    let indices: Vec<usize> = (0..images.len()).collect();
    let chunks = partition_row_bands(&indices, layout.height, 4, |idx| {
        let p = layout.placements[idx];
        (p.y, p.width, p.height)
    });
    assert!(
        chunks.len() >= 2,
        "multi-row layout should produce multiple disjoint row-band chunks, got {}",
        chunks.len()
    );
    let mut direct_par =
        image::RgbaImage::from_pixel(layout.width, layout.height, image::Rgba([99, 88, 77, 66]));
    pack_chunks_parallel(
        direct_par.as_mut(),
        layout.width,
        layout.height,
        true,
        &images,
        &chunks,
        &|idx| {
            let p = layout.placements[idx];
            (p.x, p.y, p.width, p.height)
        },
    );
    assert_eq!(
        direct_par.as_raw(),
        reference.as_raw(),
        "parallel row-band blit (with dirty-page zeroing) must be byte-for-byte identical to reference"
    );
}

#[test]
fn partition_row_bands_merges_overlapping_intervals_and_preserves_disjoint_shelves() {
    let rects: &[(u32, u32, u32)] = &[
        (80, 40, 20),
        (20, 40, 25),
        (50, 40, 20),
        (10, 40, 20),
        (110, 40, 20),
        (40, 40, 10),
        (50, 40, 15),
    ];
    let indices: Vec<usize> = (0..rects.len()).collect();
    let chunks = partition_row_bands(&indices, 200, 8, |i| rects[i]);

    assert_eq!(chunks.len(), 4);
    assert_eq!((chunks[0].y_start, chunks[0].y_end), (10, 50));
    assert_eq!((chunks[1].y_start, chunks[1].y_end), (50, 70));
    assert_eq!((chunks[2].y_start, chunks[2].y_end), (80, 100));
    assert_eq!((chunks[3].y_start, chunks[3].y_end), (110, 130));

    for pair in chunks.windows(2) {
        assert!(
            pair[0].y_end <= pair[1].y_start,
            "chunks must be disjoint in y: {:?} vs {:?}",
            pair[0],
            pair[1]
        );
    }

    let mut seen: Vec<usize> = chunks
        .iter()
        .flat_map(|c| c.indices.iter().copied())
        .collect();
    seen.sort_unstable();
    assert_eq!(seen, indices);

    for chunk in &chunks {
        for &idx in &chunk.indices {
            let (y, _, h) = rects[idx];
            assert!(y >= chunk.y_start && y + h <= chunk.y_end);
        }
    }

    let balanced = partition_row_bands(&indices, 200, 2, |i| rects[i]);
    assert_eq!(balanced.len(), 2);
    assert!(balanced[0].y_end <= balanced[1].y_start);
    let mut seen_balanced: Vec<usize> = balanced
        .iter()
        .flat_map(|c| c.indices.iter().copied())
        .collect();
    seen_balanced.sort_unstable();
    assert_eq!(seen_balanced, indices);
}

#[test]
fn downsample_2x2_integer_fast_path_matches_general_f32_bit_for_bit() {
    for (sw, sh) in [(2u32, 2u32), (4, 6), (16, 16), (64, 32), (128, 96)] {
        let dw = sw / 2;
        let dh = sh / 2;
        let mut src = vec![0u8; sw as usize * sh as usize * 4];
        for y in 0..sh as usize {
            for x in 0..sw as usize {
                let off = (y * sw as usize + x) * 4;
                src[off] = ((x * 53 + y * 97) & 0xff) as u8;
                src[off + 1] = ((x * 131 + y * 17 + 3) & 0xff) as u8;
                src[off + 2] = ((x ^ y).wrapping_mul(29) & 0xff) as u8;
                src[off + 3] = if (x + y) % 5 == 0 { 0 } else { 255 };
            }
        }
        let mut fast = vec![0xaa; dw as usize * dh as usize * 4];
        let mut general = vec![0x55; dw as usize * dh as usize * 4];
        let mut scratch = Vec::new();
        downsample_rect_into(
            MipRectRef {
                data: &src,
                row_stride: sw as usize * 4,
                x_bytes: 0,
                width: sw,
                height: sh,
            },
            MipRectMut {
                data: &mut fast,
                row_stride: dw as usize * 4,
                x_bytes: 0,
                width: dw,
                height: dh,
            },
            &mut scratch,
        );
        downsample_rect_general_into(
            MipRectRef {
                data: &src,
                row_stride: sw as usize * 4,
                x_bytes: 0,
                width: sw,
                height: sh,
            },
            MipRectMut {
                data: &mut general,
                row_stride: dw as usize * 4,
                x_bytes: 0,
                width: dw,
                height: dh,
            },
            &mut scratch,
        );
        assert_eq!(fast, general, "2x2 fast path diverged for {sw}x{sh}");
    }

    let vals = [0u8, 1, 2, 3, 126, 127, 128, 129, 253, 254, 255];
    let mut scratch = Vec::new();
    for &a in &vals {
        for &b in &vals {
            for &c in &vals {
                for &d in &vals {
                    let src = [a, b, c, d, b, c, d, a, c, d, a, b, d, a, b, c];
                    let mut fast = [0u8; 4];
                    let mut general = [0u8; 4];
                    downsample_rect_into(
                        MipRectRef {
                            data: &src,
                            row_stride: 8,
                            x_bytes: 0,
                            width: 2,
                            height: 2,
                        },
                        MipRectMut {
                            data: &mut fast,
                            row_stride: 4,
                            x_bytes: 0,
                            width: 1,
                            height: 1,
                        },
                        &mut scratch,
                    );
                    downsample_rect_general_into(
                        MipRectRef {
                            data: &src,
                            row_stride: 8,
                            x_bytes: 0,
                            width: 2,
                            height: 2,
                        },
                        MipRectMut {
                            data: &mut general,
                            row_stride: 4,
                            x_bytes: 0,
                            width: 1,
                            height: 1,
                        },
                        &mut scratch,
                    );
                    assert_eq!(fast, general, "rounding mismatch on ({a},{b},{c},{d})");
                }
            }
        }
    }
}

#[test]
fn shard_band_tasks_pack_multiple_layers_identically_to_sequential() {
    let images: Vec<image::RgbaImage> = (0..18u32)
        .map(|i| {
            let w = 12 + (i % 5) * 6;
            let h = 10 + (i % 4) * 5;
            image::RgbaImage::from_fn(w, h, |x, y| {
                image::Rgba([
                    (x * 19 + i * 31) as u8,
                    (y * 23 + i * 11) as u8,
                    ((x + y + i) * 7) as u8,
                    if (x + y) % 4 == 0 { 0 } else { 220 },
                ])
            })
        })
        .collect();
    let page_w = 128u32;
    let page_h = 128u32;
    let mut placements = Vec::new();
    let mut by_layer: Vec<Vec<usize>> = vec![Vec::new(), Vec::new(), Vec::new()];
    let mut x = [0u32; 3];
    let mut y = [0u32; 3];
    let mut row_h = [0u32; 3];
    for (idx, img) in images.iter().enumerate() {
        let layer = if idx < 9 { 0 } else { 2 };
        let (cw, ch) = frame_cell_size(img.width(), img.height());
        if x[layer] + cw > page_w {
            x[layer] = 0;
            y[layer] += row_h[layer];
            row_h[layer] = 0;
        }
        placements.push((x[layer], y[layer], cw, ch));
        by_layer[layer].push(idx);
        x[layer] += cw;
        row_h[layer] = row_h[layer].max(ch);
    }

    let mut expected: Vec<Vec<u8>> = (0..3)
        .map(|_| vec![0u8; page_w as usize * page_h as usize * 4])
        .collect();
    let mut col_scratch = Vec::new();
    for (layer, indices) in by_layer.iter().enumerate() {
        for &idx in indices {
            let (px, py, _, _) = placements[idx];
            blit_atlas_cell_into_page(
                &mut expected[layer],
                page_w,
                0,
                px,
                py,
                &images[idx],
                &mut col_scratch,
            );
        }
    }

    let placement_of = |idx: usize| placements[idx];
    let tasks = build_shard_band_tasks(&by_layer, page_h, 4, &placement_of);
    assert!(tasks.len() >= 3);

    let actual = std::sync::Mutex::new(
        (0..3)
            .map(|_| vec![0xfe; page_w as usize * page_h as usize * 4])
            .collect::<Vec<_>>(),
    );
    let row_bytes = page_w as usize * 4;
    run_shard_band_tasks_parallel(
        &tasks,
        page_w,
        &images,
        4,
        &placement_of,
        &|layer, y0, height, band| {
            let mut pages = actual.lock().unwrap();
            let start = y0 as usize * row_bytes;
            let end = start + height as usize * row_bytes;
            pages[layer as usize][start..end].copy_from_slice(band);
        },
    );
    assert_eq!(actual.into_inner().unwrap(), expected);
}

#[test]
fn multi_shard_bg_cache_lru_promotes_hot_entries_past_cap() {
    assert_eq!(MULTI_SHARD_BG_CACHE_CAP, 128);
    let mut cache = MultiShardLruCache::new(MULTI_SHARD_BG_CACHE_CAP);
    for k in 0..MULTI_SHARD_BG_CACHE_CAP {
        cache.insert(k, k * 10);
    }
    assert_eq!(cache.len(), 128);

    assert_eq!(cache.get_promote(&0), Some(0));
    assert_eq!(cache.get_promote(&1), Some(10));

    for k in 128..250 {
        if k % 16 == 0 {
            assert_eq!(cache.get_promote(&0), Some(0));
            assert_eq!(cache.get_promote(&1), Some(10));
        }
        cache.insert(k, k * 10);
    }

    assert_eq!(cache.len(), 128);
    assert_eq!(cache.get_promote(&0), Some(0));
    assert_eq!(cache.get_promote(&1), Some(10));
    assert_eq!(cache.get_promote(&2), None);
    assert_eq!(cache.get_promote(&50), None);
    assert_eq!(cache.get_promote(&249), Some(2490));
}

#[test]
fn multi_shard_lru_eviction_and_dropped_atlas_within_one_encoder_submit_cleanly() {
    fn block_on<F: core::future::Future>(f: F) -> F::Output {
        let mut f = core::pin::pin!(f);
        let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
        loop {
            if let core::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::yield_now();
        }
    }

    let instance = wgpu::Instance::default();
    let Some(adapter) = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .ok()
    .or_else(|| {
        block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            force_fallback_adapter: true,
            ..Default::default()
        }))
        .ok()
    }) else {
        return;
    };
    let Ok((device, queue)) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    })) else {
        return;
    };

    let config = crate::pipeline::RenderPipelineConfig {
        width: 32,
        height: 32,
        target_format: wgpu::TextureFormat::Rgba8Unorm,
        depth_format: None,
    };
    let terrain = crate::pipeline::TerrainRenderer::new(&device, &queue, &config);
    let mut billboards = BillboardRenderer::new(&device, &queue, &config);

    let images = vec![
        image::RgbaImage::from_pixel(16, 16, image::Rgba([220, 40, 40, 255])),
        image::RgbaImage::from_pixel(16, 16, image::Rgba([40, 200, 80, 255])),
        image::RgbaImage::from_pixel(16, 16, image::Rgba([40, 120, 220, 255])),
        image::RgbaImage::from_pixel(16, 16, image::Rgba([220, 180, 40, 255])),
    ];
    let offsets = vec![(8i16, 8i16); images.len()];
    let atlas = create_atlas_from_images_with_offsets_with_budget(
        &device,
        &queue,
        &billboards.texture_bind_group_layout,
        &images,
        &offsets,
        32,
        32 * 32 * 4,
    );
    assert!(
        atlas.shard_count() >= 2,
        "expected multi-shard test atlas, got {} shard(s)",
        atlas.shard_count()
    );

    let temp_atlas = create_atlas_from_images_with_offsets(
        &device,
        &queue,
        &billboards.texture_bind_group_layout,
        &images[..1],
        &offsets[..1],
    );

    let sprite =
        BillboardInstance::from_atlas_frame(&atlas.frames[0], [0.0, 0.0, -3.0], [1.0, 1.0], false);
    let inst_buf = billboards.upload_instances(&device, &queue, &[sprite]);

    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Multi-Shard LRU Eviction Test Target"),
        size: wgpu::Extent3d {
            width: 32,
            height: 32,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());

    let draw_count = MULTI_SHARD_BG_CACHE_CAP + 8;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Multi-Shard LRU Eviction Test Encoder"),
    });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Multi-Shard LRU Eviction Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        billboards.render_range(
            &mut pass,
            Some(&terrain.uniform_bind_group),
            Some(&temp_atlas.bind_group),
            &inst_buf,
            0..1,
        );
        for combo in 0..draw_count {
            let keys: [u32; MULTI_ATLAS_SLOTS] =
                core::array::from_fn(|bit| ((combo >> bit) & 1) as u32);
            billboards.draw_multi_range(
                &device,
                &mut pass,
                &MultiBillboardDraw {
                    uniform_bind_group: (combo == 0).then_some(&terrain.uniform_bind_group),
                    atlas: &atlas,
                    team: None,
                    keys,
                    instance_buffer: &inst_buf,
                    instances: 0..1,
                    skip_fire: false,
                    bind_pipeline_and_vb: combo == 0,
                },
            );
        }
    }
    drop(temp_atlas);
    queue.submit([encoder.finish()]);
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    let err = block_on(scope.pop());
    assert!(
        err.is_none(),
        "expected zero validation errors across {draw_count} distinct multi-shard draws (> cap {MULTI_SHARD_BG_CACHE_CAP}) and dropped atlas in one encoder, got {err:?}"
    );
}
