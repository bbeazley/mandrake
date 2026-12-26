use crate::shadowgen;
use crate::unit_anim::{FrameVisual, ShadowSprite, ViewSprite};
use mandrake_common::FourCC;
use mandrake_tag::collection::CollectionTag;
use mandrake_view::selection;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use super::atlas_builder::{BitmapPixelKey, SpriteAtlasBuilder};

pub(crate) fn sequence_instance_flags(
    coll: &CollectionTag,
    sequence_index: usize,
    seq: &mandrake_tag::CollectionSequence,
) -> Vec<u32> {
    (0..usize::from(seq.num_views))
        .flat_map(|v| (0..usize::from(seq.frames_per_view)).map(move |f| (v, f)))
        .map(|(v, f)| coll.instance_flags(sequence_index, v, f))
        .collect()
}

pub(crate) fn atlas_anchor(atlas: &mandrake_render::TextureAtlas, index: usize) -> [f32; 2] {
    atlas
        .create_instance_with_world_size(index, [0.0; 3], [1.0; 2], false)
        .map_or([0.0; 2], |i| i.anchor)
}

pub(crate) fn frame_flags(flags: &[u32], frames: usize) -> impl Fn(usize, usize) -> u32 + '_ {
    move |view, frame| flags.get(view * frames + frame).copied().unwrap_or(0)
}

const BITMAP_FLAG_RLE: u16 = 0x04;
const BITMAP_FLAG_KEYED_OR_RLE: u16 = 0x06;

pub(crate) fn keeps_color_alpha(f: &mandrake_tag::BitmapFrame) -> bool {
    let tiled =
        f.flags & BITMAP_FLAG_RLE == 0 && f.width.is_power_of_two() && f.height.is_power_of_two();
    f.flags & mandrake_tag::collection::BITMAP_FLAG_COLOR_ALPHA != 0 && !tiled
}

pub(crate) fn sprite_texels(
    f: &mandrake_tag::BitmapFrame,
    palette: &[[u8; 4]],
    color_table: &[[u16; 4]],
) -> Vec<u8> {
    if !keeps_color_alpha(f) {
        if !f.wide_pixels.is_empty() {
            return f.to_rgba_wide(palette);
        }
        let mut rgba = f.to_rgba(palette);
        if f.flags & BITMAP_FLAG_KEYED_OR_RLE == 0 {
            for (px, &i) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(f.pixels.iter()) {
                if i == 0 {
                    *px = [0; 4];
                }
            }
        }
        return rgba;
    }
    let mut rgba = f.to_rgba_color_alpha(palette, color_table);
    for px in rgba.as_chunks_mut::<4>().0 {
        let scale = px[3] as u32 + 1;
        for c in &mut px[..3] {
            *c = ((*c as u32 * scale) >> 8) as u8;
        }
    }
    rgba
}

pub(crate) fn sequence_frame_visuals_into(
    coll_id: FourCC,
    coll: &CollectionTag,
    seq: &mandrake_tag::CollectionSequence,
    object_scale: u16,
    atlas: &mut SpriteAtlasBuilder,
) -> Vec<FrameVisual> {
    build_sequence_frame_visuals(coll_id, coll, seq, object_scale, &mut |b, f| {
        atlas.upload_base(coll_id, coll, b, f)
    })
}

pub(crate) fn sequence_frame_visuals(
    coll_id: FourCC,
    coll: &CollectionTag,
    seq: &mandrake_tag::CollectionSequence,
    object_scale: u16,
    images: &mut Vec<image::RgbaImage>,
    offsets: &mut Vec<(i16, i16)>,
    atlas_of: &mut BTreeMap<(FourCC, usize), usize>,
) -> Vec<FrameVisual> {
    build_sequence_frame_visuals(coll_id, coll, seq, object_scale, &mut |b, f| {
        if let Some(&i) = atlas_of.get(&(coll_id, b)) {
            return Some(i);
        }
        let rgba = sprite_texels(f, coll.palette(), &coll.color_table);
        let img = image::RgbaImage::from_raw(f.width.max(1) as u32, f.height.max(1) as u32, rgba)?;
        let i = images.len();
        images.push(img);
        offsets.push((f.offset_x, f.offset_y));
        atlas_of.insert((coll_id, b), i);
        Some(i)
    })
}

fn build_sequence_frame_visuals(
    coll_id: FourCC,
    coll: &CollectionTag,
    seq: &mandrake_tag::CollectionSequence,
    object_scale: u16,
    upload: &mut dyn FnMut(usize, &mandrake_tag::BitmapFrame) -> Option<usize>,
) -> Vec<FrameVisual> {
    let nv = (seq.num_views as usize).max(1);
    let mut frames = Vec::new();
    let mut coverage_of: HashMap<BitmapPixelKey, Arc<[u8]>> = HashMap::new();
    for frame in 0..seq.frames_per_view as usize {
        let mut fv = FrameVisual::default();
        for view in 0..nv {
            if seq.resolve_view(view) != (view, false) {
                fv.views.push(None);
                continue;
            }
            fv.views.push(
                seq.bitmap_index(view, frame)
                    .filter(|_| coll.has_bitmap(seq.index, view, frame))
                    .and_then(|b| coll.frame(b).map(|f| (b, f)))
                    .and_then(|(b, f)| {
                        Some(ViewSprite {
                            atlas_index: upload(b, f)?,
                            world_size: object_bitmap_world_size(
                                f,
                                seq,
                                coll.pixels_to_world,
                                object_scale,
                            ),
                        })
                    }),
            );
        }
        fv.shadow = seq
            .shadow_descriptor_index(frame)
            .and_then(|d| coll.shadow_descriptors().get(d))
            .and_then(|d| {
                let f = coll.frame(usize::try_from(d.shadow_bitmap_index).ok()?)?;
                Some(ShadowSprite {
                    flags: d.flags,
                    offset_x: d.offset_x,
                    offset_y: d.offset_y,
                    width: f.width,
                    height: f.height,
                    pixels: Arc::clone(&f.pixels),
                })
            });
        if fv.shadow.as_ref().is_some_and(|s| s.flags & 1 == 0) {
            fv.shadow_sources = (0..nv)
                .map(|view| {
                    let (stored, mirrored) = seq.resolve_view(view);
                    let b = seq
                        .bitmap_index(stored, frame)
                        .filter(|_| coll.has_bitmap(seq.index, stored, frame))?;
                    let f = coll.frame(b)?;
                    let alpha = coverage_of
                        .entry(BitmapPixelKey::of(coll_id, f))
                        .or_insert_with(|| shadowgen::coverage(f))
                        .clone();
                    let flags = coll.instance_flags(seq.index, stored, frame);
                    shadowgen::source_for_view(seq, f, alpha, flags, mirrored).map(Arc::new)
                })
                .collect();
        }
        frames.push(fv);
    }
    frames
}

pub(crate) fn object_bitmap_world_size(
    frame: &mandrake_tag::BitmapFrame,
    seq: &mandrake_tag::CollectionSequence,
    collection_pixels_to_world: i16,
    object_scale: u16,
) -> [f32; 2] {
    let units_per_px = seq.bounds.world_units_per_pixel_fixed();
    if units_per_px <= 0 {
        let (w, h) = frame.world_size(collection_pixels_to_world);
        return [w, h];
    }
    let per_px = units_per_px as f32 / 65536.0 * (object_scale as f32 / 256.0)
        / selection::WORLD_UNITS_PER_CELL;
    [frame.width as f32 * per_px, frame.height as f32 * per_px]
}
