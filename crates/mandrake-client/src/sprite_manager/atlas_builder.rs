use mandrake_common::FourCC;
use mandrake_render::TextureAtlas;
use mandrake_render::billboard::{AtlasFrameRef, create_atlas_from_shared_images};
use mandrake_tag::BoundDetailCollection;
use mandrake_tag::collection::CollectionTag;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use super::hd_subst::hd_registration_offset;
use super::visuals::sprite_texels;

#[derive(Clone, Debug)]
struct ArcSliceKey<T>(Arc<[T]>);

impl<T> PartialEq for ArcSliceKey<T> {
    fn eq(&self, other: &Self) -> bool {
        if self.0.is_empty() && other.0.is_empty() {
            true
        } else {
            Arc::ptr_eq(&self.0, &other.0)
        }
    }
}

impl<T> Eq for ArcSliceKey<T> {}

impl<T> std::hash::Hash for ArcSliceKey<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.0.is_empty() {
            0usize.hash(state);
        } else {
            (self.0.as_ptr() as usize).hash(state);
            self.0.len().hash(state);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct BitmapPixelKey {
    coll_id: FourCC,
    pixels: ArcSliceKey<u8>,
    wide_pixels: ArcSliceKey<u16>,
    width: u16,
    height: u16,
    flags: u16,
}

impl BitmapPixelKey {
    pub(super) fn of(coll_id: FourCC, f: &mandrake_tag::BitmapFrame) -> Self {
        Self {
            coll_id,
            pixels: ArcSliceKey(Arc::clone(&f.pixels)),
            wide_pixels: ArcSliceKey(Arc::clone(&f.wide_pixels)),
            width: f.width,
            height: f.height,
            flags: f.flags,
        }
    }
}

type PaletteMask = [u64; 4];

fn used_palette_mask(f: &mandrake_tag::BitmapFrame) -> PaletteMask {
    let mut mask = [0u64; 4];
    let total = usize::from(f.width) * usize::from(f.height);
    for &px in f.pixels.iter().take(total) {
        if px != 0 {
            mask[usize::from(px >> 6)] |= 1u64 << (px & 63);
        }
    }
    mask
}

fn palette_entry(palette: &[[u8; 4]], idx: usize) -> [u8; 4] {
    let b = idx as u8;
    palette.get(idx).copied().unwrap_or([b, b, b, 255])
}

fn palette_diff_mask(a: &[[u8; 4]], b: &[[u8; 4]]) -> PaletteMask {
    let mut mask = [0u64; 4];
    for i in 1..256 {
        if palette_entry(a, i) != palette_entry(b, i) {
            mask[i >> 6] |= 1u64 << (i & 63);
        }
    }
    mask
}

fn masks_disjoint(a: PaletteMask, b: PaletteMask) -> bool {
    (a[0] & b[0]) | (a[1] & b[1]) | (a[2] & b[2]) | (a[3] & b[3]) == 0
}

fn effective_palette_colors(palette: &[[u8; 4]], mask: PaletteMask) -> Box<[[u8; 4]]> {
    let count: usize = mask.iter().map(|w| w.count_ones() as usize).sum();
    let mut colors = Vec::with_capacity(count);
    for (chunk, &word) in mask.iter().enumerate() {
        let mut w = word;
        let base = chunk << 6;
        while w != 0 {
            let bit = w.trailing_zeros() as usize;
            colors.push(palette_entry(palette, base + bit));
            w &= w - 1;
        }
    }
    colors.into_boxed_slice()
}

pub(super) fn normalized_hd_target_colors(
    target_colors: &[[u16; 4]],
    hue_change_count: usize,
) -> Arc<[[u16; 4]]> {
    let limit = target_colors.len().min(hue_change_count).min(8);
    let mut out = Vec::with_capacity(limit);
    for &c in &target_colors[..limit] {
        if c[3] & 4 != 0 {
            out.push([0, 0, 0, 4]);
        } else {
            out.push([c[0], c[1], c[2], c[3] & 1]);
        }
    }
    while matches!(out.last(), Some(&[0, 0, 0, 4])) {
        out.pop();
    }
    Arc::from(out)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum PaletteImageKey {
    Indexed {
        pixel: BitmapPixelKey,
        colors: Box<[[u8; 4]]>,
    },
    Wide {
        pixel: BitmapPixelKey,
        palette: Arc<[[u8; 4]]>,
    },
    Hd {
        coll_id: FourCC,
        bitmap: usize,
        target_colors: Arc<[[u16; 4]]>,
    },
}

#[derive(Default)]
pub(crate) struct SpriteAtlasBuilder {
    pub(crate) images: Vec<image::RgbaImage>,
    pub(crate) frame_refs: Vec<AtlasFrameRef>,
    pub(super) base_pixel_images: HashMap<BitmapPixelKey, usize>,
    pixel_used_masks: HashMap<BitmapPixelKey, PaletteMask>,
    palette_images: HashMap<PaletteImageKey, usize>,
    deferred_hd_frames: HashMap<PaletteImageKey, usize>,
    frame_by_image_offset: HashMap<(usize, i16, i16), usize>,
    pub(crate) atlas_of: BTreeMap<(FourCC, usize), usize>,
}

impl SpriteAtlasBuilder {
    fn used_mask_for(
        &mut self,
        pixel_key: &BitmapPixelKey,
        f: &mandrake_tag::BitmapFrame,
    ) -> PaletteMask {
        if let Some(&mask) = self.pixel_used_masks.get(pixel_key) {
            return mask;
        }
        let mask = used_palette_mask(f);
        self.pixel_used_masks.insert(pixel_key.clone(), mask);
        mask
    }

    fn intern_frame(&mut self, image_index: usize, offset_x: i16, offset_y: i16) -> usize {
        if let Some(&frame_idx) = self
            .frame_by_image_offset
            .get(&(image_index, offset_x, offset_y))
        {
            return frame_idx;
        }
        let frame_idx = self.frame_refs.len();
        self.frame_refs.push(AtlasFrameRef {
            image_index,
            offset_x,
            offset_y,
        });
        self.frame_by_image_offset
            .insert((image_index, offset_x, offset_y), frame_idx);
        frame_idx
    }

    fn intern_deferred_hd_frame(
        &mut self,
        hd_key: PaletteImageKey,
        image_index: usize,
        offset_x: i16,
        offset_y: i16,
    ) -> usize {
        if let Some(&existing) = self.deferred_hd_frames.get(&hd_key) {
            return existing;
        }
        let frame_idx = self.frame_refs.len();
        self.frame_refs.push(AtlasFrameRef {
            image_index,
            offset_x,
            offset_y,
        });
        self.deferred_hd_frames.insert(hd_key, frame_idx);
        frame_idx
    }

    pub(crate) fn push_unique_frame(&mut self, img: image::RgbaImage, offset: (i16, i16)) -> usize {
        let image_index = self.images.len();
        self.images.push(img);
        let frame_idx = self.frame_refs.len();
        self.frame_refs.push(AtlasFrameRef {
            image_index,
            offset_x: offset.0,
            offset_y: offset.1,
        });
        frame_idx
    }

    pub(super) fn upload_base(
        &mut self,
        coll_id: FourCC,
        coll: &CollectionTag,
        bitmap_idx: usize,
        f: &mandrake_tag::BitmapFrame,
    ) -> Option<usize> {
        if let Some(&atlas_idx) = self.atlas_of.get(&(coll_id, bitmap_idx)) {
            return Some(atlas_idx);
        }
        let pixel_key = BitmapPixelKey::of(coll_id, f);
        let image_index = match self.base_pixel_images.get(&pixel_key) {
            Some(&img_idx) => img_idx,
            None => {
                let rgba = sprite_texels(f, coll.palette(), &coll.color_table);
                let img = image::RgbaImage::from_raw(
                    f.width.max(1) as u32,
                    f.height.max(1) as u32,
                    rgba,
                )?;
                let img_idx = self.images.len();
                self.images.push(img);
                self.base_pixel_images.insert(pixel_key, img_idx);
                img_idx
            }
        };
        let atlas_idx = self.intern_frame(image_index, f.offset_x, f.offset_y);
        self.atlas_of.insert((coll_id, bitmap_idx), atlas_idx);
        Some(atlas_idx)
    }

    #[cfg(test)]
    pub(super) fn decode_paletted(
        &mut self,
        coll_id: FourCC,
        coll: &CollectionTag,
        detail: Option<&BoundDetailCollection>,
        bitmaps: &[(usize, usize)],
        palette: &[[u8; 4]],
        target_colors: &[[u16; 4]],
    ) -> Vec<(usize, usize)> {
        let group = PalettedGroup {
            tag: (),
            coll_id,
            coll,
            detail,
            deferred_hd_bitmaps: None,
            bitmaps,
            palette: Cow::Borrowed(palette),
            target_colors: Cow::Borrowed(target_colors),
        };
        self.decode_paletted_groups(&[group])
            .into_iter()
            .map(|((), base, frame_idx)| (base, frame_idx))
            .collect()
    }

    pub(super) fn decode_paletted_groups<Tag: Copy>(
        &mut self,
        groups: &[PalettedGroup<'_, Tag>],
    ) -> Vec<(Tag, usize, usize)> {
        let mut pending_jobs: HashMap<PaletteImageKey, usize> = HashMap::new();
        let mut jobs: Vec<PalettedDecodeJob<'_>> = Vec::new();
        let mut steps: Vec<PalettedPlanStep<'_, Tag>> = Vec::new();

        for group in groups {
            let palette = group.palette.as_ref();
            let target_colors = group.target_colors.as_ref();
            let has_active_hue = target_colors.iter().any(|c| c[3] & 4 == 0);
            let has_deferred_hd = group
                .deferred_hd_bitmaps
                .is_some_and(|m| m.iter().any(|&b| b));
            if palette == group.coll.palette.as_slice()
                && !((group.detail.is_some() || has_deferred_hd) && has_active_hue)
            {
                continue;
            }
            let base_diff = palette_diff_mask(palette, group.coll.palette());
            let palette_key: Arc<[[u8; 4]]> = Arc::from(palette);
            let hd_target_colors = (group.detail.is_some() || (has_deferred_hd && has_active_hue))
                .then(|| normalized_hd_target_colors(target_colors, group.coll.hue_changes.len()));

            for &(bitmap, base) in group.bitmaps {
                let Some(f) = group
                    .coll
                    .frame(bitmap)
                    .filter(|f| f.flags & mandrake_tag::BITMAP_FLAG_RAW_COLOR_TABLE == 0)
                else {
                    continue;
                };
                let hd_detail = group.detail.filter(|d| d.has_bitmap(bitmap));
                if let (Some(d), Some(hd_colors)) = (hd_detail, hd_target_colors.as_ref()) {
                    let key = PaletteImageKey::Hd {
                        coll_id: group.coll_id,
                        bitmap,
                        target_colors: Arc::clone(hd_colors),
                    };
                    if let Some(&img_idx) = self.palette_images.get(&key) {
                        let img = &self.images[img_idx];
                        let offset = hd_registration_offset(
                            d,
                            bitmap,
                            f,
                            img.width() as u16,
                            img.height() as u16,
                        );
                        steps.push(PalettedPlanStep::Cached {
                            tag: group.tag,
                            base,
                            image_index: img_idx,
                            offset,
                        });
                    } else {
                        let job_index = match pending_jobs.get(&key) {
                            Some(&idx) => idx,
                            None => {
                                let idx = jobs.len();
                                pending_jobs.insert(key.clone(), idx);
                                jobs.push(PalettedDecodeJob::Hd {
                                    key,
                                    detail: d,
                                    coll: group.coll,
                                    bitmap,
                                    target_colors,
                                });
                                idx
                            }
                        };
                        steps.push(PalettedPlanStep::HdJob {
                            tag: group.tag,
                            base,
                            job_index,
                            coll_id: group.coll_id,
                            coll: group.coll,
                            detail: d,
                            bitmap,
                            frame: f,
                            palette,
                            palette_key: Arc::clone(&palette_key),
                            base_diff,
                        });
                    }
                    continue;
                }

                let is_deferred_hd_variant = group.detail.is_none()
                    && has_active_hue
                    && group
                        .deferred_hd_bitmaps
                        .and_then(|m| m.get(bitmap).copied())
                        .unwrap_or(false);
                if is_deferred_hd_variant && let Some(hd_colors) = hd_target_colors.as_ref() {
                    let hd_key = PaletteImageKey::Hd {
                        coll_id: group.coll_id,
                        bitmap,
                        target_colors: Arc::clone(hd_colors),
                    };
                    if let Some(&frame_idx) = self.deferred_hd_frames.get(&hd_key) {
                        steps.push(PalettedPlanStep::DeferredHdCachedFrame {
                            tag: group.tag,
                            base,
                            frame_idx,
                        });
                        continue;
                    }
                    let pixel_key = BitmapPixelKey::of(group.coll_id, f);
                    let offset = (f.offset_x, f.offset_y);
                    if !f.wide_pixels.is_empty() {
                        let key = PaletteImageKey::Wide {
                            pixel: pixel_key,
                            palette: Arc::clone(&palette_key),
                        };
                        if let Some(&img_idx) = self.palette_images.get(&key) {
                            steps.push(PalettedPlanStep::DeferredHdCachedImage {
                                tag: group.tag,
                                base,
                                hd_key,
                                image_index: img_idx,
                                offset,
                            });
                        } else {
                            let job_index = match pending_jobs.get(&key) {
                                Some(&idx) => idx,
                                None => {
                                    let idx = jobs.len();
                                    pending_jobs.insert(key.clone(), idx);
                                    jobs.push(PalettedDecodeJob::Standard {
                                        key,
                                        frame: f,
                                        palette,
                                        color_table: &group.coll.color_table,
                                    });
                                    idx
                                }
                            };
                            steps.push(PalettedPlanStep::DeferredHdStandardJob {
                                tag: group.tag,
                                base,
                                hd_key,
                                job_index,
                                offset,
                            });
                        }
                        continue;
                    }

                    let used_mask = self.used_mask_for(&pixel_key, f);
                    if masks_disjoint(used_mask, base_diff)
                        && let Some(img_idx) = self
                            .base_pixel_images
                            .get(&pixel_key)
                            .copied()
                            .or_else(|| self.frame_refs.get(base).map(|r| r.image_index))
                    {
                        steps.push(PalettedPlanStep::DeferredHdCachedImage {
                            tag: group.tag,
                            base,
                            hd_key,
                            image_index: img_idx,
                            offset,
                        });
                        continue;
                    }

                    let key = PaletteImageKey::Indexed {
                        pixel: pixel_key,
                        colors: effective_palette_colors(palette, used_mask),
                    };
                    if let Some(&img_idx) = self.palette_images.get(&key) {
                        steps.push(PalettedPlanStep::DeferredHdCachedImage {
                            tag: group.tag,
                            base,
                            hd_key,
                            image_index: img_idx,
                            offset,
                        });
                    } else {
                        let job_index = match pending_jobs.get(&key) {
                            Some(&idx) => idx,
                            None => {
                                let idx = jobs.len();
                                pending_jobs.insert(key.clone(), idx);
                                jobs.push(PalettedDecodeJob::Standard {
                                    key,
                                    frame: f,
                                    palette,
                                    color_table: &group.coll.color_table,
                                });
                                idx
                            }
                        };
                        steps.push(PalettedPlanStep::DeferredHdStandardJob {
                            tag: group.tag,
                            base,
                            hd_key,
                            job_index,
                            offset,
                        });
                    }
                    continue;
                }

                let pixel_key = BitmapPixelKey::of(group.coll_id, f);
                if !f.wide_pixels.is_empty() {
                    let key = PaletteImageKey::Wide {
                        pixel: pixel_key,
                        palette: Arc::clone(&palette_key),
                    };
                    if let Some(&img_idx) = self.palette_images.get(&key) {
                        steps.push(PalettedPlanStep::Cached {
                            tag: group.tag,
                            base,
                            image_index: img_idx,
                            offset: (f.offset_x, f.offset_y),
                        });
                    } else {
                        let job_index = match pending_jobs.get(&key) {
                            Some(&idx) => idx,
                            None => {
                                let idx = jobs.len();
                                pending_jobs.insert(key.clone(), idx);
                                jobs.push(PalettedDecodeJob::Standard {
                                    key,
                                    frame: f,
                                    palette,
                                    color_table: &group.coll.color_table,
                                });
                                idx
                            }
                        };
                        steps.push(PalettedPlanStep::StandardJob {
                            tag: group.tag,
                            base,
                            job_index,
                            offset: (f.offset_x, f.offset_y),
                        });
                    }
                    continue;
                }

                let used_mask = self.used_mask_for(&pixel_key, f);
                if masks_disjoint(used_mask, base_diff) {
                    if let Some(&img_idx) = self.base_pixel_images.get(&pixel_key) {
                        steps.push(PalettedPlanStep::Cached {
                            tag: group.tag,
                            base,
                            image_index: img_idx,
                            offset: (f.offset_x, f.offset_y),
                        });
                    }
                    continue;
                }

                let key = PaletteImageKey::Indexed {
                    pixel: pixel_key,
                    colors: effective_palette_colors(palette, used_mask),
                };
                if let Some(&img_idx) = self.palette_images.get(&key) {
                    steps.push(PalettedPlanStep::Cached {
                        tag: group.tag,
                        base,
                        image_index: img_idx,
                        offset: (f.offset_x, f.offset_y),
                    });
                } else {
                    let job_index = match pending_jobs.get(&key) {
                        Some(&idx) => idx,
                        None => {
                            let idx = jobs.len();
                            pending_jobs.insert(key.clone(), idx);
                            jobs.push(PalettedDecodeJob::Standard {
                                key,
                                frame: f,
                                palette,
                                color_table: &group.coll.color_table,
                            });
                            idx
                        }
                    };
                    steps.push(PalettedPlanStep::StandardJob {
                        tag: group.tag,
                        base,
                        job_index,
                        offset: (f.offset_x, f.offset_y),
                    });
                }
            }
        }

        let mut decoded = map_decode_jobs(&jobs, 8, PARALLEL_DECODE_MIN_ITEMS, |job| match job {
            PalettedDecodeJob::Hd {
                detail,
                coll,
                bitmap,
                target_colors,
                ..
            } => detail
                .decode_for_bitmap(*bitmap, &coll.hue_changes, Some(*target_colors))
                .and_then(|hd| {
                    image::RgbaImage::from_raw(u32::from(hd.width), u32::from(hd.height), hd.rgba)
                }),
            PalettedDecodeJob::Standard {
                frame,
                palette,
                color_table,
                ..
            } => image::RgbaImage::from_raw(
                frame.width.max(1) as u32,
                frame.height.max(1) as u32,
                sprite_texels(frame, palette, color_table),
            ),
        });
        let mut job_keys: Vec<Option<PaletteImageKey>> = jobs
            .into_iter()
            .map(|job| match job {
                PalettedDecodeJob::Hd { key, .. } | PalettedDecodeJob::Standard { key, .. } => {
                    Some(key)
                }
            })
            .collect();
        let mut committed_job_image: Vec<Option<usize>> = vec![None; decoded.len()];

        let mut out = Vec::with_capacity(steps.len());
        for step in steps {
            match step {
                PalettedPlanStep::Cached {
                    tag,
                    base,
                    image_index,
                    offset,
                } => {
                    let frame_idx = self.intern_frame(image_index, offset.0, offset.1);
                    out.push((tag, base, frame_idx));
                }
                PalettedPlanStep::HdJob {
                    tag,
                    base,
                    job_index,
                    coll_id,
                    coll,
                    detail,
                    bitmap,
                    frame,
                    palette,
                    palette_key,
                    base_diff,
                } => {
                    if let Some(img_idx) = committed_job_image[job_index] {
                        let img = &self.images[img_idx];
                        let off = hd_registration_offset(
                            detail,
                            bitmap,
                            frame,
                            img.width() as u16,
                            img.height() as u16,
                        );
                        let frame_idx = self.intern_frame(img_idx, off.0, off.1);
                        out.push((tag, base, frame_idx));
                    } else if let Some(img) = decoded[job_index].take() {
                        let off = hd_registration_offset(
                            detail,
                            bitmap,
                            frame,
                            img.width() as u16,
                            img.height() as u16,
                        );
                        let img_idx = self.images.len();
                        self.images.push(img);
                        if let Some(key) = job_keys[job_index].take() {
                            self.palette_images.insert(key, img_idx);
                        }
                        committed_job_image[job_index] = Some(img_idx);
                        let frame_idx = self.intern_frame(img_idx, off.0, off.1);
                        out.push((tag, base, frame_idx));
                    } else if let Some(img_idx) = self.decode_standard_paletted_image(
                        coll_id,
                        coll,
                        frame,
                        palette,
                        &palette_key,
                        base_diff,
                    ) {
                        let frame_idx = self.intern_frame(img_idx, frame.offset_x, frame.offset_y);
                        out.push((tag, base, frame_idx));
                    }
                }
                PalettedPlanStep::StandardJob {
                    tag,
                    base,
                    job_index,
                    offset,
                } => {
                    let img_idx = if let Some(idx) = committed_job_image[job_index] {
                        idx
                    } else if let Some(img) = decoded[job_index].take() {
                        let key = job_keys[job_index].take();
                        let existing = key
                            .as_ref()
                            .and_then(|k| self.palette_images.get(k).copied());
                        let idx = match existing {
                            Some(idx) => idx,
                            None => {
                                let idx = self.images.len();
                                self.images.push(img);
                                if let Some(k) = key {
                                    self.palette_images.insert(k, idx);
                                }
                                idx
                            }
                        };
                        committed_job_image[job_index] = Some(idx);
                        idx
                    } else {
                        continue;
                    };
                    let frame_idx = self.intern_frame(img_idx, offset.0, offset.1);
                    out.push((tag, base, frame_idx));
                }
                PalettedPlanStep::DeferredHdCachedFrame {
                    tag,
                    base,
                    frame_idx,
                } => {
                    out.push((tag, base, frame_idx));
                }
                PalettedPlanStep::DeferredHdCachedImage {
                    tag,
                    base,
                    hd_key,
                    image_index,
                    offset,
                } => {
                    let frame_idx =
                        self.intern_deferred_hd_frame(hd_key, image_index, offset.0, offset.1);
                    out.push((tag, base, frame_idx));
                }
                PalettedPlanStep::DeferredHdStandardJob {
                    tag,
                    base,
                    hd_key,
                    job_index,
                    offset,
                } => {
                    let img_idx = if let Some(idx) = committed_job_image[job_index] {
                        idx
                    } else if let Some(img) = decoded[job_index].take() {
                        let key = job_keys[job_index].take();
                        let existing = key
                            .as_ref()
                            .and_then(|k| self.palette_images.get(k).copied());
                        let idx = match existing {
                            Some(idx) => idx,
                            None => {
                                let idx = self.images.len();
                                self.images.push(img);
                                if let Some(k) = key {
                                    self.palette_images.insert(k, idx);
                                }
                                idx
                            }
                        };
                        committed_job_image[job_index] = Some(idx);
                        idx
                    } else {
                        continue;
                    };
                    let frame_idx =
                        self.intern_deferred_hd_frame(hd_key, img_idx, offset.0, offset.1);
                    out.push((tag, base, frame_idx));
                }
            }
        }
        out
    }

    fn decode_standard_paletted_image(
        &mut self,
        coll_id: FourCC,
        coll: &CollectionTag,
        f: &mandrake_tag::BitmapFrame,
        palette: &[[u8; 4]],
        palette_key: &Arc<[[u8; 4]]>,
        base_diff: PaletteMask,
    ) -> Option<usize> {
        let pixel_key = BitmapPixelKey::of(coll_id, f);
        if !f.wide_pixels.is_empty() {
            let key = PaletteImageKey::Wide {
                pixel: pixel_key,
                palette: Arc::clone(palette_key),
            };
            if let Some(&img_idx) = self.palette_images.get(&key) {
                return Some(img_idx);
            }
            let img = image::RgbaImage::from_raw(
                f.width.max(1) as u32,
                f.height.max(1) as u32,
                sprite_texels(f, palette, &coll.color_table),
            )?;
            let img_idx = self.images.len();
            self.images.push(img);
            self.palette_images.insert(key, img_idx);
            return Some(img_idx);
        }

        let used_mask = self.used_mask_for(&pixel_key, f);
        if masks_disjoint(used_mask, base_diff) {
            return self.base_pixel_images.get(&pixel_key).copied();
        }

        let key = PaletteImageKey::Indexed {
            pixel: pixel_key,
            colors: effective_palette_colors(palette, used_mask),
        };
        if let Some(&img_idx) = self.palette_images.get(&key) {
            return Some(img_idx);
        }
        let img = image::RgbaImage::from_raw(
            f.width.max(1) as u32,
            f.height.max(1) as u32,
            sprite_texels(f, palette, &coll.color_table),
        )?;
        let img_idx = self.images.len();
        self.images.push(img);
        self.palette_images.insert(key, img_idx);
        Some(img_idx)
    }

    pub(crate) fn build_atlas(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
    ) -> TextureAtlas {
        create_atlas_from_shared_images(device, queue, layout, &self.images, &self.frame_refs)
    }

    pub(crate) fn build_atlas_with_progress(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        on_progress: &mut dyn FnMut(usize, usize),
    ) -> TextureAtlas {
        mandrake_render::billboard::create_atlas_from_shared_images_with_progress(
            device,
            queue,
            layout,
            &self.images,
            &self.frame_refs,
            on_progress,
        )
    }
}

pub(super) const PARALLEL_DECODE_MIN_ITEMS: usize = 16;

pub(super) fn map_decode_jobs<T, R, F>(
    items: &[T],
    batch_size: usize,
    min_parallel: usize,
    f: F,
) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    if items.is_empty() {
        return Vec::new();
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        if threads > 1 && items.len() >= min_parallel.max(2) {
            let workers = threads.min(items.len());
            let step = batch_size.max(1);
            let next = std::sync::atomic::AtomicUsize::new(0);
            let mut slots: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
            let buckets: Vec<Vec<(usize, R)>> = std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(workers - 1);
                for _ in 1..workers {
                    let next = &next;
                    let f = &f;
                    handles.push(scope.spawn(move || {
                        let mut local = Vec::new();
                        loop {
                            let start = next.fetch_add(step, std::sync::atomic::Ordering::Relaxed);
                            if start >= items.len() {
                                break;
                            }
                            let end = (start + step).min(items.len());
                            for (idx, item) in items[start..end].iter().enumerate() {
                                local.push((start + idx, f(item)));
                            }
                        }
                        local
                    }));
                }
                let mut local = Vec::new();
                loop {
                    let start = next.fetch_add(step, std::sync::atomic::Ordering::Relaxed);
                    if start >= items.len() {
                        break;
                    }
                    let end = (start + step).min(items.len());
                    for (idx, item) in items[start..end].iter().enumerate() {
                        local.push((start + idx, f(item)));
                    }
                }
                let mut all = Vec::with_capacity(workers);
                all.push(local);
                for h in handles {
                    all.push(h.join().expect("sprite decode worker panicked"));
                }
                all
            });
            for bucket in buckets {
                for (idx, val) in bucket {
                    slots[idx] = Some(val);
                }
            }
            return slots
                .into_iter()
                .map(|v| v.expect("every decode job produces an output"))
                .collect();
        }
    }
    let _ = (batch_size, min_parallel);
    items.iter().map(f).collect()
}

pub(super) struct PalettedGroup<'a, Tag> {
    pub(super) tag: Tag,
    pub(super) coll_id: FourCC,
    pub(super) coll: &'a CollectionTag,
    pub(super) detail: Option<&'a BoundDetailCollection>,
    pub(super) deferred_hd_bitmaps: Option<&'a [bool]>,
    pub(super) bitmaps: &'a [(usize, usize)],
    pub(super) palette: Cow<'a, [[u8; 4]]>,
    pub(super) target_colors: Cow<'a, [[u16; 4]]>,
}

enum PalettedDecodeJob<'a> {
    Hd {
        key: PaletteImageKey,
        detail: &'a BoundDetailCollection,
        coll: &'a CollectionTag,
        bitmap: usize,
        target_colors: &'a [[u16; 4]],
    },
    Standard {
        key: PaletteImageKey,
        frame: &'a mandrake_tag::BitmapFrame,
        palette: &'a [[u8; 4]],
        color_table: &'a [[u16; 4]],
    },
}

enum PalettedPlanStep<'a, Tag> {
    Cached {
        tag: Tag,
        base: usize,
        image_index: usize,
        offset: (i16, i16),
    },
    HdJob {
        tag: Tag,
        base: usize,
        job_index: usize,
        coll_id: FourCC,
        coll: &'a CollectionTag,
        detail: &'a BoundDetailCollection,
        bitmap: usize,
        frame: &'a mandrake_tag::BitmapFrame,
        palette: &'a [[u8; 4]],
        palette_key: Arc<[[u8; 4]]>,
        base_diff: PaletteMask,
    },
    StandardJob {
        tag: Tag,
        base: usize,
        job_index: usize,
        offset: (i16, i16),
    },
    DeferredHdCachedFrame {
        tag: Tag,
        base: usize,
        frame_idx: usize,
    },
    DeferredHdCachedImage {
        tag: Tag,
        base: usize,
        hd_key: PaletteImageKey,
        image_index: usize,
        offset: (i16, i16),
    },
    DeferredHdStandardJob {
        tag: Tag,
        base: usize,
        hd_key: PaletteImageKey,
        job_index: usize,
        offset: (i16, i16),
    },
}
