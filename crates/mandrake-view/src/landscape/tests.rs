use super::grid::{MERGE_SLACK, merge_overlapping_rects};
use super::raster::{FilteredWindow, rasterize_filtered_scalar};
use super::texels::{RegionScratch, build_blend_table, closest_color, pack_table_rgba};
use super::*;
use mandrake_tag::collection::TerrainTexture;

fn overlay(pixels: &[u8], w: i16, h: i16, x: i32, y: i32, mode: OverlayMode) -> ShadeOverlay<'_> {
    ShadeOverlay {
        x,
        y,
        pixels,
        width: w,
        height: h,
        row_bytes: w,
        intensity: 0xfeff,
        mode,
    }
}

fn all(w: u32, h: u32) -> PixelRect {
    PixelRect {
        x: 0,
        y: 0,
        width: w,
        height: h,
    }
}

#[test]
fn darken_aligned_single_pixel() {
    let mut buf = vec![200u8; 4 * 4];
    let src = [128u8];
    overlay(&src, 1, 1, 64, 64, OverlayMode::Darken).rasterize(&mut buf, all(4, 4));
    let a = (128 * 0xfeff) >> 16;
    let v = (63 * 63 * a) >> 12;
    assert_eq!(i32::from(buf[5]), (((255 - v) * 200) >> 8).max(0x40));
    assert_eq!(buf.iter().filter(|&&b| b != 200).count(), 1);
    let mut buf = vec![200u8, 0x30];
    overlay(&[255, 255], 2, 1, 0, 0, OverlayMode::Darken).rasterize(&mut buf, all(2, 1));
    assert_eq!(buf, [0x40, 0x30]);
}

#[test]
fn darken_subpixel_carries() {
    let src = [0u8, 255, 0];
    let mut buf = vec![255u8; 3];
    overlay(&src, 3, 1, 32, 0, OverlayMode::Darken).rasterize(&mut buf, all(3, 1));
    let a = (255 * 0xfeff) >> 16;
    let h1 = 31 * a;
    let v1 = (63 * h1) >> 12;
    assert_eq!(buf[0], 255);
    assert_eq!(i32::from(buf[1]), ((255 - v1) * 255) >> 8);
    assert_eq!(buf[2], 255);
    let mut buf = vec![10u8; 3];
    overlay(&src, 3, 1, 32, 0, OverlayMode::Lighten).rasterize(&mut buf, all(3, 1));
    let h2 = 32 * a;
    assert_eq!(
        buf,
        [
            10,
            (10 + v1).min(255) as u8,
            (10 + ((63 * h2) >> 12)).min(255) as u8
        ]
    );
}

#[test]
fn min_mode_and_window() {
    let src = [10u8, 250, 30, 40];
    let mut buf = vec![100u8; 2];
    let o = overlay(&src, 2, 2, 0, 0, OverlayMode::Min);
    o.rasterize(
        &mut buf,
        PixelRect {
            x: 1,
            y: 0,
            width: 1,
            height: 2,
        },
    );
    assert_eq!(buf, [100, 40]);
    assert_eq!(
        o.pixel_rect(1, 8),
        Some(PixelRect {
            x: 0,
            y: 0,
            width: 1,
            height: 2
        })
    );
}

#[test]
fn the_callers_opacity_scales_the_overlay_by_its_high_byte() {
    assert_eq!(
        map_overlay_intensity_of(0x80ff, 0, true, 0, 0),
        Some((((0x80 * 0xffff) >> 8) as u16, 0))
    );
    assert_eq!(map_overlay_intensity_of(0x00ff, 0, true, 0, 0), None);
}

#[test]
fn grounded_shadow_intensity() {
    assert_eq!(map_overlay_intensity(0, false, 0, 0), Some((0xfeff, 0)));
    assert_eq!(map_overlay_intensity(3072, false, 0, 0), None);
    let (i, s) = map_overlay_intensity(1536, false, 0, 0).unwrap();
    assert_eq!((i, s), (((0xff * 0x8000) >> 8) as u16, 768));
    assert_eq!(
        map_overlay_intensity(512, true, 0, 0),
        Some((((0xff * 0x8000) >> 8) as u16, 0))
    );
    assert_eq!(
        map_overlay_intensity(-256, false, 0, 0),
        Some((((0xff * 0x8000) >> 8) as u16, 0))
    );
}

#[test]
fn tfl_shadow_record_intensity() {
    let place = |above_ground, drawn_height, in_water_top, transfer| TflShadowPlace {
        above_ground,
        drawn_height,
        in_water_top,
        transfer,
    };
    assert_eq!(
        tfl_shadow_intensity(&place(0, 0, None, (0, 0))),
        Some(0xffff)
    );
    assert_eq!(
        tfl_shadow_intensity(&place(-40, 0, None, (0, 0))),
        Some(0xffff)
    );
    assert_eq!(
        tfl_shadow_intensity(&place(1024, 0, None, (0, 0))),
        Some(0x8000)
    );
    assert_eq!(tfl_shadow_intensity(&place(2048, 0, None, (0, 0))), None);
    assert_eq!(tfl_shadow_intensity(&place(0, -300, Some(0), (0, 0))), None);
    assert_eq!(
        tfl_shadow_intensity(&place(0, -256, Some(40), (0, 0))),
        Some(0x8000)
    );
    assert_eq!(
        tfl_shadow_intensity(&place(0, -512, Some(40), (0, 0))),
        None
    );
    assert_eq!(
        tfl_shadow_intensity(&place(-90, 10, Some(40), (0, 0))),
        Some(0xffff)
    );
    assert_eq!(
        tfl_shadow_intensity(&place(0, 0, None, (2, 0xc000))),
        Some(0xc0 * 0xff)
    );
    assert_eq!(
        tfl_shadow_intensity(&place(0, 0, None, (1, 0x8000))),
        Some((-129_i32 * 0xff) as u16)
    );
}

#[test]
fn a_stain_darkens_the_shading_and_blends_the_colours() {
    let mut texture = mandrake_tag::collection::TerrainTexture {
        width: 4,
        height: 2,
        color_index: vec![1; 8],
        shadow_map: vec![200; 8],
        palette16: [[0; 3]; 256],
        color_count: 4,
        blood_remap: None,
    };
    texture.palette16[1] = [0x8000, 0x8000, 0x8000];
    texture.palette16[2] = [0xffff, 0xffff, 0xffff];
    texture.palette16[3] = [0xc000, 0xc000, 0xc000];
    let mut texels = LandscapeTexels::new(&texture, &mandrake_tag::LandscapeShading::default());
    let stain = StainBitmap {
        width: 2,
        height: 1,
        key_x: 1,
        key_y: 0,
        color: vec![5, 0],
        mask: vec![128, 64],
    };
    let mut table = vec![[0u16; 4]; 6];
    table[5] = [0xffff, 0xffff, 0xffff, 0];
    let rect = texels
        .apply_stain(&stain, &table, (2 * 64 + 5, 64), (false, false), &|_, _| {
            false
        })
        .unwrap();
    assert_eq!(
        rect,
        PixelRect {
            x: 1,
            y: 1,
            width: 2,
            height: 1
        }
    );
    assert_eq!(texels.color_index[4 + 1], 3);
    assert_eq!(texels.shade[4 + 1], ((200 * (255 - 128)) >> 8) as u8);
    assert_eq!(texels.color_index[4 + 2], 1);
    assert_eq!(texels.shade[4 + 2], ((200 * (255 - 64)) >> 8) as u8);
    assert_eq!(texels.color_index[0], 1);
    assert_eq!(texels.shade[0], 200);
}

#[test]
fn a_stain_is_the_same_with_the_blend_table_built_early() {
    let mut texture = mandrake_tag::collection::TerrainTexture {
        width: 3,
        height: 1,
        color_index: vec![1, 2, 3],
        shadow_map: vec![200; 3],
        palette16: [[0; 3]; 256],
        color_count: 4,
        blood_remap: None,
    };
    texture.palette16[1] = [0x8000, 0x8000, 0x8000];
    texture.palette16[2] = [0xffff, 0xffff, 0xffff];
    texture.palette16[3] = [0xc000, 0xc000, 0xc000];
    let mut lazy = LandscapeTexels::new(&texture, &mandrake_tag::LandscapeShading::default());
    let mut early = lazy.clone();
    early.prepare_stains();
    assert!(early.blend.is_some() && lazy.blend.is_none());
    let stain = StainBitmap {
        width: 3,
        height: 1,
        key_x: 0,
        key_y: 0,
        color: vec![1, 2, 3],
        mask: vec![128, 64, 32],
    };
    let table = vec![[0xffffu16; 4]; 4];
    let stain_on = |t: &mut LandscapeTexels| {
        t.apply_stain(&stain, &table, (0, 0), (false, false), &|_, _| false)
    };
    assert_eq!(stain_on(&mut early), stain_on(&mut lazy));
    assert_eq!(early.blend, lazy.blend);
    assert_eq!(early.color_index, lazy.color_index);
    assert_eq!(early.shade, lazy.shade);
}

#[test]
fn a_stain_mirrors_and_skips_media_pixels() {
    let texture = mandrake_tag::collection::TerrainTexture {
        width: 3,
        height: 1,
        color_index: vec![0; 3],
        shadow_map: vec![255; 3],
        palette16: [[0; 3]; 256],
        color_count: 1,
        blood_remap: None,
    };
    let mut texels = LandscapeTexels::new(&texture, &mandrake_tag::LandscapeShading::default());
    let stain = StainBitmap {
        width: 3,
        height: 1,
        key_x: 0,
        key_y: 0,
        color: vec![0; 3],
        mask: vec![0, 128, 255],
    };
    texels.apply_stain(&stain, &[], (0, 0), (true, false), &|x, _| x == 1);
    assert_eq!(texels.shade[0], 0, "mask 255 lands on pixel 0");
    assert_eq!(texels.shade[1], 255, "media is skipped");
    assert_eq!(texels.shade[2], 254, "mask 0 leaves 255 * 255 >> 8");
}

fn blood_texels(remap: bool) -> LandscapeTexels {
    let mut table = [0u8; 256];
    for (i, t) in table.iter_mut().enumerate() {
        *t = if i >= 200 { 202 } else { 200 + (i % 2) as u8 };
    }
    let texture = mandrake_tag::collection::TerrainTexture {
        width: 512,
        height: 256,
        color_index: vec![70; 512 * 256],
        shadow_map: vec![211; 512 * 256],
        palette16: [[0; 3]; 256],
        color_count: 256,
        blood_remap: remap.then(|| Box::new(table)),
    };
    LandscapeTexels::new(&texture, &mandrake_tag::LandscapeShading::default())
}

#[test]
fn a_footstep_above_a_passed_threshold_stops_there() {
    let mut t = blood_texels(true);
    let (point, o) = ((229 * 64, 66 * 64), 66 * 512 + 229);
    let mut random = || 0xfff6u16;
    t.shade[o] = 0x30;
    assert!(t.footstep(point, &mut random).is_none());
    assert!(t.footstep_above(point, 0x28, &mut random).is_some());
    assert_eq!(t.shade[o], 0x30 - 8);
    assert!(t.footstep_above(point, 0x28, &mut random).is_none());
    assert_eq!(t.shade[o], 0x28);
}

#[test]
fn a_footstep_darkens_only_the_shade_of_one_texel_down_to_0x50() {
    let mut t = blood_texels(true);
    let (mut draws, point, o) = (0, (229 * 64 + 11, 66 * 64 + 59), 66 * 512 + 229);
    let mut random = || {
        draws += 1;
        0xfff6u16
    };
    assert_eq!(
        t.footstep(point, &mut random),
        Some(PixelRect {
            x: 229,
            y: 66,
            width: 1,
            height: 1
        })
    );
    assert_eq!((t.shade[o], t.color_index[o]), (203, 70));
    t.shade[o] = 0x51;
    assert!(t.footstep(point, &mut random).is_some());
    assert_eq!(t.shade[o], 0x51 - 8);
    t.shade[o] = 0x50;
    assert_eq!(t.footstep(point, &mut random), None);
    assert_eq!(t.shade[o], 0x50);
    assert_eq!(t.footstep((-1, 0), &mut random), None);
    assert_eq!(t.footstep((0, 256 * 64), &mut random), None);
    assert_eq!(draws, 2);
}

#[test]
fn bloody_mesh_remaps_one_texel_and_darkens_it_only_when_it_changed() {
    let mut t = blood_texels(true);
    let mut draws = 0;
    let mut random = || {
        draws += 1;
        0xfff7u16
    };
    let point = (229 * 64 + 11, 66 * 64 + 59);
    let o = 66 * 512 + 229;
    assert_eq!(
        t.bloody_mesh(point, &|_, _| false, &mut random),
        Some(PixelRect {
            x: 229,
            y: 66,
            width: 1,
            height: 1
        })
    );
    assert_eq!((t.color_index[o], t.shade[o]), (200, 211 - 6 - 7));
    assert!(t.bloody_mesh(point, &|_, _| false, &mut random).is_some());
    assert_eq!((t.color_index[o], t.shade[o]), (202, 211 - 26));
    assert_eq!(t.bloody_mesh(point, &|_, _| false, &mut random), None);
    assert_eq!((t.color_index[o], t.shade[o]), (202, 211 - 26));
    assert_eq!(draws, 2);
}

#[test]
fn bloody_mesh_leaves_a_dark_shade_but_still_changes_the_colour() {
    let mut t = blood_texels(true);
    t.shade[0] = 0x28;
    let mut random = || panic!("no local_random at or under 0x28");
    assert!(t.bloody_mesh((0, 0), &|_, _| false, &mut random).is_some());
    assert_eq!((t.color_index[0], t.shade[0]), (200, 0x28));
}

#[test]
fn bloody_mesh_skips_media_no_table_and_points_off_the_map() {
    let mut random = || panic!("no draw");
    let mut t = blood_texels(true);
    let media = |x: i32, y: i32| (x, y) == (3, 4);
    assert_eq!(t.bloody_mesh((3 * 64, 4 * 64), &media, &mut random), None);
    assert_eq!(t.color_index[4 * 512 + 3], 70);
    assert_eq!(t.bloody_mesh((-1, 0), &|_, _| false, &mut random), None);
    assert_eq!(
        t.bloody_mesh((0, 1 << 14), &|_, _| false, &mut random),
        None
    );
    let mut none = blood_texels(false);
    assert_eq!(none.bloody_mesh((0, 0), &|_, _| false, &mut random), None);
    assert_eq!(none.color_index[0], 70);
}

#[test]
fn bloody_mesh_finds_the_texel_through_the_submesh() {
    let mut t = blood_texels(true);
    let mut random = || 0;
    let r = t.bloody_mesh(((1 << 14) + 5 * 64, 6 * 64), &|_, _| false, &mut random);
    assert_eq!(r.map(|r| (r.x, r.y)), Some((261, 6)));
    assert_eq!(
        t.bloody_mesh((2 << 14, 0), &|_, _| false, &mut random),
        None
    );
}

#[test]
fn the_blend_table_gives_the_other_for_index_0() {
    let c = [
        [0, 0, 0],
        [0x1000, 0x1000, 0x1000],
        [0x2000, 0x2000, 0x2000],
    ];
    let t = build_blend_table(&c);
    assert_eq!(t[1 << 8], 1);
    assert_eq!(t[2], 2);
    assert_eq!(t[1 << 8 | 1], 1);
    assert_eq!(
        closest_color(&c, [0x1800, 0x1800, 0x1800]),
        1,
        "the first of equals"
    );
}

fn moving_list<'a>(bitmap: &'a [u8], list: &[(i32, i32, usize)]) -> Vec<ShadeOverlay<'a>> {
    let modes = [OverlayMode::Darken, OverlayMode::Lighten, OverlayMode::Min];
    list.iter()
        .map(|&(x, y, n)| overlay(&bitmap[n..n + 9], 3, 3, x, y, modes[n % 3]))
        .collect()
}

#[test]
fn only_the_changed_rects_rebuild_the_same_landscape() {
    let (w, h) = (16u32, 16u32);
    let bitmap: Vec<u8> = (0..16u32).map(|i| (i * 37 + 40) as u8).collect();
    let table: Vec<[u8; 3]> = (0..65536u32)
        .map(|i| [(i >> 8) as u8, i as u8, (i >> 3) as u8])
        .collect();
    let table_rgba = pack_table_rgba(&table);
    let texels = LandscapeTexels {
        width: w,
        height: h,
        color_index: (0..w * h).map(|i| (i % 4) as u8).collect(),
        shade: (0..w * h).map(|i| (64 + i % 128) as u8).collect(),
        table,
        table_rgba,
        palette16: [[0; 3]; 256],
        color_count: 0,
        blend: None,
        blood_remap: None,
        shown_shade: Vec::new(),
        color_dirty_bits: Vec::new(),
        color_dirty_count: 0,
        scratch: RegionScratch::default(),
    };
    let a = (64, 64, 0);
    let b = (128, 96, 1);
    let c = (96, 128, 2);
    let d = (576, 576, 3);
    let steps: [&[(i32, i32, usize)]; 12] = [
        &[],
        &[a, b, c, d],
        &[a, b, c, d],
        &[(a.0 + 3, a.1, a.2), b, c, d],
        &[(a.0 + 3, a.1, a.2), (b.0, b.1 + 70, b.2), c, d],
        &[a, b, c, (d.0 - 64, d.1, d.2)],
        &[a, (b.0, b.1, 4), c, d],
        &[a, c, d],
        &[b, a, c, d],
        &[a, b, c, d],
        &[b, a, c, d],
        &[a, a, d],
    ];
    let mut shown = texels.rgba(&[]);
    let mut old: Vec<ShadeOverlay<'_>> = Vec::new();
    for (step, list) in steps.iter().enumerate() {
        let new = moving_list(&bitmap, list);
        for rect in changed_overlay_rects(&old, &new, w, h) {
            let rgba = texels.region_rgba(rect, &new);
            for row in 0..rect.height as usize {
                let to = (rect.y as usize + row) * w as usize * 4 + rect.x as usize * 4;
                let width = rect.width as usize * 4;
                shown[to..to + width].copy_from_slice(&rgba[row * width..(row + 1) * width]);
            }
        }
        assert_eq!(shown, texels.rgba(&new), "step {step}");
        old = new;
    }
}

fn rasterize_whole_bitmap(o: &ShadeOverlay<'_>, buf: &mut [u8], window: PixelRect) {
    let (w, h) = (i32::from(o.width), i32::from(o.height));
    if w <= 0 || h <= 0 {
        return;
    }
    let px = o.x >> WORLD_UNITS_PER_PIXEL_SHIFT;
    let py = o.y >> WORLD_UNITS_PER_PIXEL_SHIFT;
    let row_bytes = o.row_bytes as isize;
    let src = |r: i32, c: i32| -> i32 {
        let at = r as isize * row_bytes + c as isize;
        usize::try_from(at)
            .ok()
            .and_then(|at| o.pixels.get(at))
            .map_or(0, |&p| i32::from(p))
    };
    let mut put = |c: i32, r: i32, f: &dyn Fn(i32) -> i32| {
        let (x, y) = (px + c, py + r);
        if window.contains(x, y) {
            let at = (y as u32 - window.y) as usize * window.width as usize
                + (x as u32 - window.x) as usize;
            let d = &mut buf[at];
            *d = f(i32::from(*d)) as u8;
        }
    };
    match o.mode {
        OverlayMode::Min => {
            for r in 0..h {
                for c in 0..w {
                    let s = src(r, c);
                    put(c, r, &|d| d.min(s));
                }
            }
        }
        OverlayMode::Darken | OverlayMode::Lighten => {
            let fx = !o.x & 0x3f;
            let fy = !o.y & 0x3f;
            let intensity = i32::from(o.intensity);
            let mut row_carry = vec![0i32; w as usize];
            for r in 0..h {
                let mut col_carry = 0i32;
                for c in 0..w {
                    let a = (src(r, c) * intensity) >> 16;
                    let hs = fx * a;
                    let hv = hs + col_carry;
                    col_carry = 63 * a - hs;
                    let vs = fy * hv;
                    let v = (row_carry[c as usize] + vs) >> 12;
                    row_carry[c as usize] = 63 * hv - vs;
                    match o.mode {
                        OverlayMode::Lighten => put(c, r, &|d| (d + v).min(255)),
                        _ if a != 0 => {
                            put(c, r, &|d| (((255 - v) * d) >> 8).max(DARKEN_FLOOR).min(d))
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

fn region_rgba_whole_list(
    texels: &LandscapeTexels,
    rect: PixelRect,
    overlays: &[ShadeOverlay<'_>],
) -> Vec<u8> {
    let stride = texels.width as usize;
    let mut shade = Vec::new();
    for y in rect.y..rect.y + rect.height {
        let o = y as usize * stride + rect.x as usize;
        shade.extend_from_slice(&texels.shade[o..o + rect.width as usize]);
    }
    let hit = |o: &&ShadeOverlay<'_>| {
        o.pixel_rect(texels.width, texels.height)
            .is_some_and(|r| r.intersects(&rect))
    };
    for last in [false, true] {
        for o in overlays
            .iter()
            .rev()
            .filter(|o| o.mode.drawn_last() == last)
            .filter(hit)
        {
            rasterize_whole_bitmap(o, &mut shade, rect);
        }
    }
    let mut out = Vec::new();
    let mut s = shade.iter();
    for y in rect.y..rect.y + rect.height {
        for x in rect.x..rect.x + rect.width {
            let index = texels.color_index[y as usize * stride + x as usize];
            let rgb = TerrainTexture::texel(&texels.table, *s.next().unwrap_or(&0), index);
            out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    }
    out
}

fn changed_overlay_rects_whole_list(
    old: &[ShadeOverlay<'_>],
    new: &[ShadeOverlay<'_>],
    map_w: u32,
    map_h: u32,
) -> Vec<PixelRect> {
    let same = |(a, b): &(&ShadeOverlay<'_>, &ShadeOverlay<'_>)| a == b;
    let head = old.iter().zip(new).take_while(same).count();
    let (old, new) = (&old[head..], &new[head..]);
    let tail = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(same)
        .count();
    let (old, new) = (&old[..old.len() - tail], &new[..new.len() - tail]);

    let mut dirty = Vec::new();
    let mut unmatched = vec![true; new.len()];
    let mut next = 0;
    let mut in_order = true;
    for o in old {
        let found = (next..new.len())
            .chain(0..next)
            .find(|&i| unmatched[i] && new[i] == *o);
        match found {
            Some(i) => {
                unmatched[i] = false;
                in_order &= i >= next;
                next = i + 1;
            }
            None => dirty.extend(o.pixel_rect(map_w, map_h)),
        }
    }
    if in_order {
        dirty.extend(
            new.iter()
                .zip(&unmatched)
                .filter(|&(_, &came)| came)
                .filter_map(|(o, _)| o.pixel_rect(map_w, map_h)),
        );
    } else {
        dirty = old
            .iter()
            .chain(new)
            .filter_map(|o| o.pixel_rect(map_w, map_h))
            .collect();
    }
    dirty.sort_by_key(|r| (r.y, r.x, r.width, r.height));
    dirty.dedup();
    dirty
}

fn plain_texels(w: u32, h: u32) -> LandscapeTexels {
    let table: Vec<[u8; 3]> = (0..65536u32)
        .map(|i| [(i >> 8) as u8, i as u8, (i >> 3) as u8])
        .collect();
    let table_rgba = pack_table_rgba(&table);
    LandscapeTexels {
        width: w,
        height: h,
        color_index: (0..w * h).map(|i| (i * 7 % 256) as u8).collect(),
        shade: (0..w * h).map(|i| (40 + i * 13 % 216) as u8).collect(),
        table,
        table_rgba,
        palette16: [[0; 3]; 256],
        color_count: 0,
        blend: None,
        blood_remap: None,
        shown_shade: Vec::new(),
        color_dirty_bits: Vec::new(),
        color_dirty_count: 0,
        scratch: RegionScratch::default(),
    }
}

struct Lcg(u64);

impl Lcg {
    fn below(&mut self, n: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as u32) % n
    }
}

fn random_overlay<'a>(rng: &mut Lcg, bitmap: &'a [u8]) -> ShadeOverlay<'a> {
    let (width, height) = (1 + rng.below(40) as i16, 1 + rng.below(40) as i16);
    let row_bytes = width + rng.below(3) as i16;
    let from = rng.below(64) as usize;
    let len = (row_bytes as usize * height as usize).saturating_sub(rng.below(2) as usize * 9);
    ShadeOverlay {
        x: rng.below(64 * 260) as i32 - 64 * 30,
        y: rng.below(64 * 210) as i32 - 64 * 30,
        pixels: &bitmap[from..from + len],
        width,
        height,
        row_bytes,
        intensity: [0xffff, 0x8000, 0x1234, 0][rng.below(4) as usize],
        mode: [OverlayMode::Darken, OverlayMode::Lighten, OverlayMode::Min][rng.below(3) as usize],
    }
}

fn random_bitmap(rng: &mut Lcg) -> Vec<u8> {
    (0..64 + 42 * 40)
        .map(|_| match rng.below(4) {
            0 => 0,
            _ => rng.below(256) as u8,
        })
        .collect()
}

#[test]
fn a_clipped_rasterize_writes_the_whole_bitmaps_values() {
    let mut rng = Lcg(691);
    let bitmap = random_bitmap(&mut rng);
    let (w, h) = (200u32, 150u32);
    for case in 0..4000 {
        let o = random_overlay(&mut rng, &bitmap);
        let x = rng.below(w);
        let y = rng.below(h);
        let window = PixelRect {
            x,
            y,
            width: 1 + rng.below(w - x).min(rng.below(60)),
            height: 1 + rng.below(h - y).min(rng.below(60)),
        };
        let before: Vec<u8> = (0..window.width * window.height)
            .map(|_| rng.below(256) as u8)
            .collect();
        let mut want = before.clone();
        rasterize_whole_bitmap(&o, &mut want, window);
        let mut got = before;
        o.rasterize(&mut got, window);
        assert_eq!(got, want, "case {case}: {o:?} in {window:?}");
    }
}

#[test]
fn fallback_rasterize_handles_stack_and_heap_carry_widths() {
    let mut rng = Lcg(0x257);
    let bitmap: Vec<u8> = (0..360 * 6).map(|_| rng.below(256) as u8).collect();
    for width in [64i16, 256, 257, 258, 320] {
        let height = 6i16;
        let truncated_len = (width as usize * height as usize).saturating_sub(5);
        for mode in [OverlayMode::Darken, OverlayMode::Lighten] {
            let o = ShadeOverlay {
                x: 2 * 64 + 19,
                y: 2 * 64 + 41,
                pixels: &bitmap[..truncated_len],
                width,
                height,
                row_bytes: width,
                intensity: 0xd123,
                mode,
            };
            let window = PixelRect {
                x: 3,
                y: 3,
                width: width as u32,
                height: height as u32,
            };
            let before: Vec<u8> = (0..window.width * window.height)
                .map(|_| (80 + rng.below(150)) as u8)
                .collect();
            let mut want = before.clone();
            rasterize_whole_bitmap(&o, &mut want, window);
            let mut got = before;
            o.rasterize(&mut got, window);
            assert_eq!(got, want, "fallback mismatch width={width} mode={mode:?}");
        }
    }
}

#[test]
fn rebuilt_regions_are_the_texels_of_the_whole_list() {
    let mut rng = Lcg(0x691);
    let bitmap = random_bitmap(&mut rng);
    let (w, h) = (200u32, 150u32);
    let mut texels = plain_texels(w, h);
    let whole = PixelRect {
        x: 0,
        y: 0,
        width: w,
        height: h,
    };
    let fixed: Vec<ShadeOverlay<'_>> = (0..60).map(|_| random_overlay(&mut rng, &bitmap)).collect();
    let mut moving: Vec<ShadeOverlay<'_>> = Vec::new();
    let mut shown = region_rgba_whole_list(&texels, whole, &fixed);
    assert_eq!(texels.rgba(&fixed), shown, "the whole map");
    for frame in 0..300 {
        let mut next = moving.clone();
        match rng.below(8) {
            0..=3 => {
                for o in &mut next {
                    o.x += rng.below(130) as i32 - 64;
                    o.y += rng.below(130) as i32 - 64;
                }
            }
            4 => next.extend((0..rng.below(12)).map(|_| random_overlay(&mut rng, &bitmap))),
            5 if !next.is_empty() => {
                next.remove(rng.below(next.len() as u32) as usize);
            }
            6 if next.len() > 1 => {
                let (a, b) = (rng.below(next.len() as u32), rng.below(next.len() as u32));
                next.swap(a as usize, b as usize);
            }
            7 if !next.is_empty() => {
                let twice = next[rng.below(next.len() as u32) as usize];
                next.insert(rng.below(next.len() as u32) as usize, twice);
            }
            _ => {}
        }
        let mut dirty = changed_overlay_rects(&moving, &next, w, h);
        assert_eq!(
            dirty,
            changed_overlay_rects_whole_list(&moving, &next, w, h),
            "frame {frame}: the rectangles"
        );
        let overlays: Vec<ShadeOverlay<'_>> = fixed.iter().chain(&next).copied().collect();
        if let Some(&rect) = dirty.first() {
            assert_eq!(
                texels.region_rgba(rect, &overlays),
                region_rgba_whole_list(&texels, rect, &overlays),
                "frame {frame}: {rect:?}"
            );
        }
        let asked = dirty.clone();
        texels.rebuild_regions(&mut dirty, &overlays, |rect, rgba| {
            assert_eq!(rgba.len(), (rect.width * rect.height * 4) as usize);
            for row in 0..rect.height as usize {
                let to = ((rect.y as usize + row) * w as usize + rect.x as usize) * 4;
                let width = rect.width as usize * 4;
                shown[to..to + width].copy_from_slice(&rgba[row * width..(row + 1) * width]);
            }
        });
        let area = |r: &[PixelRect]| r.iter().map(|r| r.width * r.height).sum::<u32>();
        let joined = (asked.len() - dirty.len()) as u32;
        assert!(
            area(&dirty) <= area(&asked) + joined * MERGE_SLACK as u32,
            "frame {frame}: more pixels"
        );
        for a in &asked {
            assert!(
                dirty.iter().any(|d| d.x <= a.x
                    && d.y <= a.y
                    && a.x + a.width <= d.x + d.width
                    && a.y + a.height <= d.y + d.height),
                "frame {frame}: {a:?} left out"
            );
        }
        assert_eq!(
            shown,
            region_rgba_whole_list(&texels, whole, &overlays),
            "frame {frame}"
        );
        moving = next;
    }
    assert!(moving.len() > 20, "the list grew: {}", moving.len());
}

#[test]
fn overlapping_and_close_rects_merge_within_the_slack() {
    let r = |x, y, width, height| PixelRect {
        x,
        y,
        width,
        height,
    };
    let mut rects = vec![
        r(150, 50, 4, 4),
        r(10, 10, 8, 8),
        r(11, 10, 8, 8),
        r(80, 30, 5, 5),
        r(80, 30, 5, 5),
        r(151, 51, 2, 2),
    ];
    merge_overlapping_rects(&mut rects);
    assert_eq!(
        rects,
        vec![r(10, 10, 9, 8), r(80, 30, 5, 5), r(150, 50, 4, 4)]
    );
    let mut rects = vec![r(12, 0, 8, 8), r(0, 0, 8, 8), r(52, 0, 8, 8), r(3, 3, 0, 5)];
    merge_overlapping_rects(&mut rects);
    assert_eq!(rects, vec![r(0, 0, 20, 8), r(52, 0, 8, 8)]);
    let mut rects = vec![r(0, 0, 8, 8), r(7, 7, 8, 8)];
    merge_overlapping_rects(&mut rects);
    assert_eq!(rects.len(), 2);
    let mut rects = vec![
        r(0, 0, 8, 2),
        r(0, 5, 8, 2),
        r(100, 0, 8, 2),
        r(100, 6, 8, 2),
    ];
    merge_overlapping_rects(&mut rects);
    assert_eq!(rects, vec![r(0, 0, 8, 7), r(100, 0, 8, 2), r(100, 6, 8, 2)]);
}

#[test]
fn unchanged_overlays_rebuild_nothing() {
    let bitmap = [200u8; 16];
    let list = moving_list(&bitmap, &[(64, 64, 0), (640, 640, 1)]);
    assert!(changed_overlay_rects(&list, &list, 64, 64).is_empty());
    let copy = bitmap;
    let same = moving_list(&copy, &[(64, 64, 0), (640, 640, 1)]);
    assert!(changed_overlay_rects(&list, &same, 64, 64).is_empty());
    let moved = moving_list(&bitmap, &[(64, 64, 0), (704, 640, 1)]);
    assert_eq!(
        changed_overlay_rects(&list, &moved, 64, 64),
        vec![
            PixelRect {
                x: 10,
                y: 10,
                width: 3,
                height: 3
            },
            PixelRect {
                x: 11,
                y: 10,
                width: 3,
                height: 3
            },
        ]
    );
}

#[test]
fn wide_overlays_simd_and_scalar_match_whole_bitmap_reference() {
    let mut rng = Lcg(0x1614);
    let widths = [1i16, 7, 8, 9, 15, 16, 17, 31, 32, 33, 64, 144, 252, 336];
    let max_px = 340 * 24;
    let bitmap: Vec<u8> = (0..max_px)
        .map(|_| match rng.below(3) {
            0 => 0,
            _ => rng.below(256) as u8,
        })
        .collect();
    let map_w = 360u32;
    let map_h = 32u32;
    for &w in &widths {
        let h = 12i16;
        for mode in [OverlayMode::Darken, OverlayMode::Lighten, OverlayMode::Min] {
            for &intensity in &[0u16, 0x6aea, 0xffff] {
                for &(sub_x, sub_y) in &[(0, 0), (1, 63), (31, 32), (63, 1)] {
                    for &(clip_x, clip_y) in &[(0u32, 0u32), (3, 2)] {
                        let o = ShadeOverlay {
                            x: 4 * 64 + sub_x,
                            y: 4 * 64 + sub_y,
                            pixels: &bitmap[..(w as usize * h as usize)],
                            width: w,
                            height: h,
                            row_bytes: w,
                            intensity,
                            mode,
                        };
                        let window = PixelRect {
                            x: (4 + clip_x).min(map_w - 1),
                            y: (4 + clip_y).min(map_h - 1),
                            width: (map_w - (4 + clip_x).min(map_w - 1)).min(w as u32 + 4),
                            height: (map_h - (4 + clip_y).min(map_h - 1)).min(h as u32 + 4),
                        };
                        let before: Vec<u8> = (0..window.width * window.height)
                            .map(|_| rng.below(256) as u8)
                            .collect();
                        let mut want = before.clone();
                        rasterize_whole_bitmap(&o, &mut want, window);

                        let mut got = before.clone();
                        o.rasterize(&mut got, window);
                        assert_eq!(
                            got, want,
                            "rasterize mismatch w={w} mode={mode:?} int={intensity:#x} sub=({sub_x},{sub_y}) clip=({clip_x},{clip_y})"
                        );

                        if mode != OverlayMode::Min && intensity != 0 {
                            let px = o.x >> WORLD_UNITS_PER_PIXEL_SHIFT;
                            let py = o.y >> WORLD_UNITS_PER_PIXEL_SHIFT;
                            let c0 = (i64::from(window.x) - i64::from(px)).clamp(0, i64::from(w))
                                as usize;
                            let c1 = (i64::from(window.x) + i64::from(window.width) - i64::from(px))
                                .clamp(0, i64::from(w))
                                as usize;
                            let r0 = (i64::from(window.y) - i64::from(py)).clamp(0, i64::from(h))
                                as usize;
                            let r1 = (i64::from(window.y) + i64::from(window.height)
                                - i64::from(py))
                            .clamp(0, i64::from(h)) as usize;
                            if c0 < c1 && r0 < r1 {
                                let mut got_scalar = before;
                                let mut row_hv = vec![0i16; c1 - c0];
                                let dst_row_base = (py + r0 as i32 - window.y as i32) as usize
                                    * window.width as usize
                                    + (px + c0 as i32 - window.x as i32) as usize;
                                let win = FilteredWindow {
                                    stride: window.width as usize,
                                    dst_row_base,
                                    r0,
                                    r1,
                                    c0,
                                    visible: c1 - c0,
                                    fx: !o.x & 0x3f,
                                    fy: !o.y & 0x3f,
                                    intensity: i32::from(intensity),
                                    lighten: mode == OverlayMode::Lighten,
                                };
                                rasterize_filtered_scalar(
                                    o.pixels,
                                    w as usize,
                                    &mut got_scalar,
                                    &win,
                                    &mut row_hv,
                                );
                                assert_eq!(
                                    got_scalar, want,
                                    "scalar mismatch w={w} mode={mode:?} int={intensity:#x}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn split_static_grid_and_shown_shade_tracking_match_reference_across_stains_and_edits() {
    let mut rng = Lcg(0x1614_0001);
    let bitmap = random_bitmap(&mut rng);
    let (w, h) = (256u32, 256u32);
    let mut blood_table = [0u8; 256];
    for (i, slot) in blood_table.iter_mut().enumerate() {
        *slot = ((i + 17) % 256) as u8;
    }
    let mut palette16 = [[0u16; 3]; 256];
    for (i, c) in palette16.iter_mut().enumerate() {
        let v = (i as u16) << 8;
        *c = [v, v.wrapping_mul(3), v.wrapping_mul(7)];
    }
    let table: Vec<[u8; 3]> = (0..65536u32)
        .map(|i| [(i >> 8) as u8, i as u8, (i >> 3) as u8])
        .collect();
    let table_rgba = pack_table_rgba(&table);
    let mut texels = LandscapeTexels {
        width: w,
        height: h,
        color_index: (0..w * h).map(|i| (i * 11 % 256) as u8).collect(),
        shade: (0..w * h).map(|i| (60 + i * 19 % 196) as u8).collect(),
        table,
        table_rgba,
        palette16,
        color_count: 16,
        blend: None,
        blood_remap: Some(Box::new(blood_table)),
        shown_shade: Vec::new(),
        color_dirty_bits: Vec::new(),
        color_dirty_count: 0,
        scratch: RegionScratch::default(),
    };
    texels.prepare_stains();
    let whole = PixelRect {
        x: 0,
        y: 0,
        width: w,
        height: h,
    };
    let static_overlays: Vec<ShadeOverlay<'_>> =
        (0..80).map(|_| random_overlay(&mut rng, &bitmap)).collect();
    let mut static_grid = OverlayGrid::default();
    static_grid.build(static_overlays.iter().copied(), w, h);

    let mut shown = texels.rgba_tracking(&static_overlays);
    assert_eq!(
        shown,
        region_rgba_whole_list(&texels, whole, &static_overlays)
    );

    let stain = StainBitmap {
        width: 5,
        height: 5,
        key_x: 2,
        key_y: 2,
        color: (0..25u8).map(|i| i % 8).collect(),
        mask: (0..25u8).map(|i| (i * 10) % 200).collect(),
    };
    let stain_palette: Vec<[u16; 4]> = (0..8u16)
        .map(|i| [i * 8000, i * 6000, i * 4000, 0])
        .collect();
    let mut moving: Vec<ShadeOverlay<'_>> = Vec::new();
    let mut diff_scratch = OverlayDiffScratch::default();

    for frame in 0..120 {
        let mut next = moving.clone();
        let mut dirty = Vec::new();
        match rng.below(7) {
            0..=2 => {
                for o in &mut next {
                    o.x += rng.below(130) as i32 - 64;
                    o.y += rng.below(130) as i32 - 64;
                }
            }
            3 => next.extend((0..rng.below(10)).map(|_| random_overlay(&mut rng, &bitmap))),
            4 if !next.is_empty() => {
                next.remove(rng.below(next.len() as u32) as usize);
            }
            5 if next.len() > 1 => {
                let (a, b) = (rng.below(next.len() as u32), rng.below(next.len() as u32));
                next.swap(a as usize, b as usize);
            }
            _ => {}
        }
        if frame % 9 == 0 {
            let pt = (rng.below(w * 64) as i32, rng.below(h * 64) as i32);
            if let Some(r) = texels.apply_stain(
                &stain,
                &stain_palette,
                pt,
                (frame & 1 != 0, false),
                &|_, _| false,
            ) {
                dirty.push(r);
            }
        }
        if frame % 7 == 0 {
            let pt = (rng.below(w * 64) as i32, rng.below(h * 64) as i32);
            let mut draw = || rng.below(65536) as u16;
            if let Some(r) = texels.bloody_mesh(pt, &|_, _| false, &mut draw) {
                dirty.push(r);
            }
        }
        if frame % 5 == 0 {
            let pt = (rng.below(w * 64) as i32, rng.below(h * 64) as i32);
            let mut draw = || rng.below(65536) as u16;
            if let Some(r) = texels.footstep(pt, &mut draw) {
                dirty.push(r);
            }
        }

        changed_overlay_rects_into(&moving, &next, w, h, &mut diff_scratch, &mut dirty);
        texels.rebuild_regions_with_static(
            &mut dirty,
            &static_grid,
            |i| static_overlays[i],
            &next,
            |rect, write_rgba| {
                let row = rect.width as usize * 4;
                let padded = row.next_multiple_of(256);
                let mut buf = vec![0u8; rect.height as usize * padded];
                write_rgba(&mut buf, padded);
                for r in 0..rect.height as usize {
                    let to = ((rect.y as usize + r) * w as usize + rect.x as usize) * 4;
                    shown[to..to + row].copy_from_slice(&buf[r * padded..r * padded + row]);
                }
            },
        );
        let all_overlays: Vec<ShadeOverlay<'_>> =
            static_overlays.iter().chain(&next).copied().collect();
        assert_eq!(
            shown,
            region_rgba_whole_list(&texels, whole, &all_overlays),
            "frame {frame}"
        );
        moving = next;
    }

    let mut uploads = 0usize;
    let mut noop_dirty = vec![PixelRect {
        x: 10,
        y: 10,
        width: 32,
        height: 32,
    }];
    texels.rebuild_regions_with_static(
        &mut noop_dirty,
        &static_grid,
        |i| static_overlays[i],
        &moving,
        |_, _| uploads += 1,
    );
    assert_eq!(uploads, 0);

    let o = 12 * w as usize + 12;
    texels.shade[o] = 0x20;
    let mut draw = || 0u16;
    let blood_rect = texels
        .bloody_mesh((12 * 64, 12 * 64), &|_, _| false, &mut draw)
        .expect("bloody_mesh changes color_index");
    let mut blood_dirty = vec![blood_rect];
    texels.rebuild_regions_with_static(
        &mut blood_dirty,
        &static_grid,
        |i| static_overlays[i],
        &moving,
        |rect, write_rgba| {
            uploads += 1;
            let row = rect.width as usize * 4;
            let mut buf = vec![0u8; rect.height as usize * row];
            write_rgba(&mut buf, row);
            for r in 0..rect.height as usize {
                let to = ((rect.y as usize + r) * w as usize + rect.x as usize) * 4;
                shown[to..to + row].copy_from_slice(&buf[r * row..(r + 1) * row]);
            }
        },
    );
    assert_eq!(uploads, 1);
    let all_overlays: Vec<ShadeOverlay<'_>> =
        static_overlays.iter().chain(&moving).copied().collect();
    assert_eq!(shown, region_rgba_whole_list(&texels, whole, &all_overlays));
}
