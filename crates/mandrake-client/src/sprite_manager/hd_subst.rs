use crate::scenery;
use crate::unit_anim::FrameVisual;
use mandrake_common::FourCC;
use mandrake_tag::collection::CollectionTag;
use mandrake_tag::{BoundDetailCollection, DetailCollection, TagArchive};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use tracing::info;

use super::atlas_builder::{
    BitmapPixelKey, PARALLEL_DECODE_MIN_ITEMS, SpriteAtlasBuilder, map_decode_jobs,
};

pub(super) fn hd_registration_offset(
    bound: &BoundDetailCollection,
    bitmap_idx: usize,
    f: &mandrake_tag::BitmapFrame,
    hd_w: u16,
    hd_h: u16,
) -> (i16, i16) {
    if let Some(bref) = bound.bitmap_ref(bitmap_idx) {
        return bref.hd_registration_point(f.offset_x, f.offset_y, f.width, f.height, hd_w, hd_h);
    }
    let ox = (f64::from(f.offset_x) * f64::from(hd_w) / f64::from(f.width.max(1))).round() as i16;
    let oy = (f64::from(f.offset_y) * f64::from(hd_h) / f64::from(f.height.max(1))).round() as i16;
    (ox, oy)
}

pub(super) fn apply_hd_size_ratios(frames: &mut [FrameVisual], ratios: &BTreeMap<usize, [f32; 2]>) {
    for frame in frames {
        for view in frame.views.iter_mut().flatten() {
            if let Some(&[rx, ry]) = ratios.get(&view.atlas_index) {
                view.world_size[0] *= rx;
                view.world_size[1] *= ry;
            }
        }
    }
}

pub(crate) fn find_detail_collection(
    small_archive: &TagArchive,
    large_archive: Option<&TagArchive>,
    hd_sprite_packs: &[Arc<TagArchive>],
    coll_id: FourCC,
    coll: &CollectionTag,
) -> Option<Arc<BoundDetailCollection>> {
    let d256 = FourCC::new(*b"d256");
    let mut candidates = Vec::new();
    for archive in hd_sprite_packs
        .iter()
        .map(Arc::as_ref)
        .chain(std::iter::once(small_archive))
        .chain(large_archive)
    {
        for entry in archive.find_tags_by_subgroup(d256, coll_id) {
            if let Ok(bytes) = archive.get_tag_data(entry)
                && let Ok(detail) = DetailCollection::from_bytes(&bytes)
            {
                candidates.push(detail);
            }
        }
    }
    if candidates.is_empty() {
        return None;
    }
    let c_bytes =
        crate::map_load::find_tag_data(small_archive, large_archive, *b".256", coll_id, true)?;
    BoundDetailCollection::bind_many(&candidates, coll, &c_bytes).map(Arc::new)
}

fn prescan_deferred_hd_collection_bitmaps(
    small_archive: &TagArchive,
    large_archive: Option<&TagArchive>,
    hd_sprite_packs: &[Arc<TagArchive>],
    coll_id: FourCC,
    coll: &CollectionTag,
) -> Option<Arc<[bool]>> {
    const D256_HEADER_SIZE: usize = 0x40;
    const D256_REF_SIZE: usize = 0x80;
    const D256_HUE_SIZE: usize = 0x80;
    const D256_BITMAP_HDR_MIN: u32 = 0x34;
    const MAX_BITMAPS: usize = 0x4000;
    const MAX_CANDIDATES: usize = 32;
    const FLAG_HAS_HUE_CHANGES: u32 = 0x04;

    let d256 = FourCC::new(*b"d256");
    let mut entries = Vec::new();
    for archive in hd_sprite_packs
        .iter()
        .map(Arc::as_ref)
        .chain(std::iter::once(small_archive))
        .chain(large_archive)
    {
        for entry in archive.find_tags_by_subgroup(d256, coll_id) {
            entries.push((archive, entry));
        }
    }
    if entries.is_empty() {
        return None;
    }
    let coll_bytes =
        crate::map_load::find_tag_data(small_archive, large_archive, *b".256", coll_id, true)?;
    let identities = mandrake_tag::detail_collection::collection_bitmap_identities(&coll_bytes);
    if identities.is_empty() {
        return None;
    }

    let be_u32 = |d: &[u8], at: usize| u32::from_be_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]]);
    let be_i32 = |d: &[u8], at: usize| i32::from_be_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]]);
    let be_u16 = |d: &[u8], at: usize| u16::from_be_bytes([d[at], d[at + 1]]);

    let mut valid_candidates = 0usize;
    let mut matched_crc_dims: HashSet<(u32, u32)> = HashSet::new();
    for (archive, entry) in entries {
        if valid_candidates >= MAX_CANDIDATES || (entry.size as usize) < D256_HEADER_SIZE {
            continue;
        }
        let Ok(hdr) = archive.read_tag_prefix(entry, D256_HEADER_SIZE) else {
            continue;
        };
        if hdr.len() < D256_HEADER_SIZE {
            continue;
        }
        let flags = be_u32(&hdr, 0x00);
        let bitmap_count = be_i32(&hdr, 0x08);
        let bitmap_refs_offset = be_i32(&hdr, 0x0c);
        let bitmap_refs_size = be_i32(&hdr, 0x10);
        let hue_count = be_i32(&hdr, 0x34);
        let hue_offset = be_i32(&hdr, 0x38);
        let hue_size = be_i32(&hdr, 0x3c);

        if bitmap_count < 0 || (bitmap_count as usize) > MAX_BITMAPS {
            continue;
        }
        let bcount = bitmap_count as usize;
        let (refs_start, refs_end) = if bcount > 0 {
            if bitmap_refs_offset < 0 || bitmap_refs_size < 0 {
                continue;
            }
            let Some(rs) = D256_HEADER_SIZE.checked_add(bitmap_refs_offset as usize) else {
                continue;
            };
            let Some(needed) = bcount.checked_mul(D256_REF_SIZE) else {
                continue;
            };
            let Some(re) = rs.checked_add(needed) else {
                continue;
            };
            if (bitmap_refs_size as usize) < needed || re > entry.size as usize {
                continue;
            }
            (rs, re)
        } else {
            (D256_HEADER_SIZE, D256_HEADER_SIZE)
        };

        let (parsed_hue_count, hue_start, hue_end) = if flags & FLAG_HAS_HUE_CHANGES != 0
            && hue_count > 0
            && hue_offset >= 0
            && hue_size > 0
            && (hue_size as usize) / (hue_count as usize) == D256_HUE_SIZE
            && (hue_size as usize).is_multiple_of(hue_count as usize)
        {
            let hc = hue_count as usize;
            let Some(hs) = D256_HEADER_SIZE.checked_add(hue_offset as usize) else {
                continue;
            };
            let Some(he) = hs.checked_add(hue_size as usize) else {
                continue;
            };
            if he > entry.size as usize {
                continue;
            }
            (hc, hs, he)
        } else {
            (0usize, D256_HEADER_SIZE, D256_HEADER_SIZE)
        };

        if flags & FLAG_HAS_HUE_CHANGES != 0 && parsed_hue_count != coll.hue_changes.len() {
            continue;
        }

        let prefix_len = refs_end.max(hue_end);
        let Ok(prefix) = archive.read_tag_prefix(entry, prefix_len) else {
            continue;
        };
        if prefix.len() < prefix_len {
            continue;
        }

        if flags & FLAG_HAS_HUE_CHANGES != 0 {
            let mut hues_match = true;
            for (i, c_hue) in coll.hue_changes.iter().enumerate() {
                let ho = hue_start + i * D256_HUE_SIZE;
                let range = (be_u16(&prefix, ho + 0x40), be_u16(&prefix, ho + 0x42));
                let min_sat = be_u16(&prefix, ho + 0x64);
                if range != c_hue.hue_range || min_sat != c_hue.min_saturation {
                    hues_match = false;
                    break;
                }
            }
            if !hues_match {
                continue;
            }
        }

        valid_candidates += 1;
        for i in 0..bcount {
            let ro = refs_start + i * D256_REF_SIZE;
            let ref_flags = be_u16(&prefix, ro + 0x68);
            if ref_flags & 1 != 0 {
                continue;
            }
            let data_offset = be_u32(&prefix, ro + 0x40);
            let data_size = be_u32(&prefix, ro + 0x44);
            let end_in_tag = (D256_HEADER_SIZE as u64)
                .saturating_add(u64::from(data_offset))
                .saturating_add(u64::from(data_size));
            if data_size < D256_BITMAP_HDR_MIN || end_in_tag > u64::from(entry.size) {
                continue;
            }
            let orig_crc = be_u32(&prefix, ro + 0x54);
            let orig_dims = be_u32(&prefix, ro + 0x64);
            matched_crc_dims.insert((orig_crc, orig_dims));
        }
    }

    if matched_crc_dims.is_empty() {
        return None;
    }
    let mask: Vec<bool> = identities
        .into_iter()
        .map(|id| matched_crc_dims.contains(&id))
        .collect();
    mask.iter().any(|&b| b).then(|| Arc::from(mask))
}

pub(super) fn prescan_deferred_hd_bitmaps(
    small_archive: &TagArchive,
    large_archive: Option<&TagArchive>,
    hd_sprite_packs: &[Arc<TagArchive>],
    get_collection: &mut dyn FnMut(FourCC) -> Option<Arc<CollectionTag>>,
    atlas_of: &BTreeMap<(FourCC, usize), usize>,
) -> BTreeMap<FourCC, Arc<[bool]>> {
    let coll_ids: std::collections::BTreeSet<FourCC> =
        atlas_of.keys().map(|&(coll_id, _)| coll_id).collect();
    let mut out = BTreeMap::new();
    for coll_id in coll_ids {
        let Some(coll) = get_collection(coll_id).filter(|c| c.has_hue_changes()) else {
            continue;
        };
        if let Some(mask) = prescan_deferred_hd_collection_bitmaps(
            small_archive,
            large_archive,
            hd_sprite_packs,
            coll_id,
            &coll,
        ) {
            out.insert(coll_id, mask);
        }
    }
    out
}

pub(super) fn substitute_hd_sprites(
    small_archive: &TagArchive,
    large_archive: Option<&TagArchive>,
    hd_sprite_packs: &[Arc<TagArchive>],
    get_collection: &mut dyn FnMut(FourCC) -> Option<Arc<CollectionTag>>,
    atlas: &mut SpriteAtlasBuilder,
) -> (
    BTreeMap<FourCC, Arc<BoundDetailCollection>>,
    BTreeMap<usize, [f32; 2]>,
) {
    let coll_ids: std::collections::BTreeSet<FourCC> =
        atlas.atlas_of.keys().map(|&(coll_id, _)| coll_id).collect();
    let colls: BTreeMap<FourCC, Arc<CollectionTag>> = coll_ids
        .into_iter()
        .filter_map(|coll_id| Some((coll_id, get_collection(coll_id)?)))
        .collect();
    let coll_list: Vec<(FourCC, &CollectionTag)> = colls
        .iter()
        .map(|(&coll_id, coll)| (coll_id, coll.as_ref()))
        .collect();
    let bound_results = map_decode_jobs(&coll_list, 1, 2, |&(coll_id, coll)| {
        find_detail_collection(small_archive, large_archive, hd_sprite_packs, coll_id, coll)
    });
    let mut detail_of = BTreeMap::new();
    for ((coll_id, _), bound) in coll_list.iter().zip(bound_results) {
        if let Some(bound) = bound {
            detail_of.insert(*coll_id, bound);
        }
    }

    struct HdSubJob<'a> {
        coll_id: FourCC,
        bitmap_idx: usize,
        atlas_idx: usize,
        bound: &'a BoundDetailCollection,
        coll: &'a CollectionTag,
        frame: &'a mandrake_tag::BitmapFrame,
    }

    let jobs: Vec<HdSubJob<'_>> = atlas
        .atlas_of
        .iter()
        .filter_map(|(&(coll_id, bitmap_idx), &atlas_idx)| {
            let bound = detail_of.get(&coll_id)?.as_ref();
            let coll = colls.get(&coll_id)?.as_ref();
            let frame = coll.frame(bitmap_idx)?;
            Some(HdSubJob {
                coll_id,
                bitmap_idx,
                atlas_idx,
                bound,
                coll,
                frame,
            })
        })
        .collect();

    let decoded = map_decode_jobs(&jobs, 8, PARALLEL_DECODE_MIN_ITEMS, |job| {
        let hd = job
            .bound
            .decode_for_bitmap(job.bitmap_idx, &job.coll.hue_changes, None)?;
        let img = image::RgbaImage::from_raw(u32::from(hd.width), u32::from(hd.height), hd.rgba)?;
        Some((img, hd.width, hd.height))
    });

    let mut ref_counts = vec![0u32; atlas.images.len()];
    for fref in &atlas.frame_refs {
        ref_counts[fref.image_index] += 1;
    }
    let mut replaced = 0usize;
    let mut per_coll: BTreeMap<FourCC, usize> = BTreeMap::new();
    let mut size_ratios: BTreeMap<usize, [f32; 2]> = BTreeMap::new();
    for (job, result) in jobs.iter().zip(decoded) {
        let Some((img, hd_w, hd_h)) = result else {
            continue;
        };
        let old_img_idx = atlas.frame_refs[job.atlas_idx].image_index;
        let (ox, oy) = hd_registration_offset(job.bound, job.bitmap_idx, job.frame, hd_w, hd_h);
        if ref_counts[old_img_idx] == 1 {
            atlas.images[old_img_idx] = img;
            atlas
                .base_pixel_images
                .remove(&BitmapPixelKey::of(job.coll_id, job.frame));
        } else {
            ref_counts[old_img_idx] -= 1;
            let new_img_idx = atlas.images.len();
            atlas.images.push(img);
            ref_counts.push(1);
            atlas.frame_refs[job.atlas_idx].image_index = new_img_idx;
        }
        atlas.frame_refs[job.atlas_idx].offset_x = ox;
        atlas.frame_refs[job.atlas_idx].offset_y = oy;
        if let Some(bref) = job.bound.bitmap_ref(job.bitmap_idx) {
            let ratio = bref.world_size_ratio(job.frame.width, job.frame.height, hd_w, hd_h);
            if ratio != [1.0, 1.0] {
                size_ratios.insert(job.atlas_idx, ratio);
            }
        }
        replaced += 1;
        *per_coll.entry(job.coll_id).or_default() += 1;
    }
    let summary: Vec<String> = per_coll.iter().map(|(id, n)| format!("{id}:{n}")).collect();
    info!(
        "HD sprites: substituted {} bitmaps across {} collections ({})",
        replaced,
        detail_of.len(),
        summary.join(", ")
    );
    (detail_of, size_ratios)
}

pub(super) struct CollectedHdVariant {
    pub(super) coll_id: FourCC,
    pub(super) base_atlas_idx: usize,
    pub(super) target_atlas_idx: usize,
    pub(super) target_colors: Arc<[[u16; 4]]>,
}

pub(crate) struct DeferredHdSpritesPlan {
    pub(crate) jobs: Vec<(
        mandrake_render::upload_budget::UploadPriority,
        crate::asset_stream::HdCollectionBindJob,
    )>,
}

pub(super) struct DeferredHdPlanInputs<'a, 'f> {
    pub(super) device: &'a wgpu::Device,
    pub(super) small_archive: &'a TagArchive,
    pub(super) large_archive: Option<&'a TagArchive>,
    pub(super) hd_sprite_packs: &'a [Arc<TagArchive>],
    pub(super) get_collection: &'f mut dyn FnMut(FourCC) -> Option<Arc<CollectionTag>>,
    pub(super) atlas_of: &'a BTreeMap<(FourCC, usize), usize>,
    pub(super) scenery_visuals: &'a BTreeMap<FourCC, scenery::SceneryVisual>,
    pub(super) scenery_collections: &'a BTreeMap<FourCC, FourCC>,
    pub(super) unit_collections: &'a BTreeMap<FourCC, (FourCC, FourCC)>,
    pub(super) variants: &'a [CollectedHdVariant],
}

pub(super) fn collect_deferred_hd_plan(
    inputs: DeferredHdPlanInputs<'_, '_>,
) -> DeferredHdSpritesPlan {
    let DeferredHdPlanInputs {
        device,
        small_archive,
        large_archive,
        hd_sprite_packs,
        get_collection,
        atlas_of,
        scenery_visuals,
        scenery_collections,
        unit_collections,
        variants,
    } = inputs;
    use crate::asset_stream::{HdBitmapTarget, HdCollectionBindJob, HdVariantTarget};
    use mandrake_render::upload_budget::UploadPriority;

    let d256 = FourCC::new(*b"d256");
    let max_dim = mandrake_render::billboard::atlas_max_cell_dim(device);
    let mut scenery_indices: HashSet<usize> = HashSet::new();
    for visual in scenery_visuals.values() {
        for frame in &visual.frames {
            for v in frame.views.iter().flatten() {
                scenery_indices.insert(v.atlas_index);
            }
        }
        if let Some(remains) = visual.remains.as_deref() {
            for frame in &remains.frames {
                for v in frame.views.iter().flatten() {
                    scenery_indices.insert(v.atlas_index);
                }
            }
        }
    }
    let high_prio_colls: HashSet<FourCC> = unit_collections
        .values()
        .map(|&(_, coll)| coll)
        .chain(scenery_collections.values().copied())
        .collect();

    let mut variant_groups: HashMap<(FourCC, usize), Vec<HdVariantTarget>> = HashMap::new();
    for v in variants {
        let list = variant_groups
            .entry((v.coll_id, v.base_atlas_idx))
            .or_default();
        if let Some(existing) = list.iter_mut().find(|g| {
            g.target_colors
                .as_deref()
                .is_some_and(|c| c == &*v.target_colors)
        }) {
            if !existing.atlas_indices.contains(&v.target_atlas_idx) {
                existing.atlas_indices.push(v.target_atlas_idx);
            }
        } else {
            list.push(HdVariantTarget {
                target_colors: Some(Arc::clone(&v.target_colors)),
                atlas_indices: vec![v.target_atlas_idx],
            });
        }
    }

    let mut by_coll: BTreeMap<FourCC, Vec<(usize, usize)>> = BTreeMap::new();
    for (&(coll_id, bitmap_idx), &base_atlas_idx) in atlas_of {
        by_coll
            .entry(coll_id)
            .or_default()
            .push((bitmap_idx, base_atlas_idx));
    }

    let mut jobs = Vec::new();
    for (coll_id, bitmaps_raw) in by_coll {
        let has_pack_d256 = hd_sprite_packs
            .iter()
            .any(|a| !a.find_tags_by_subgroup(d256, coll_id).is_empty());
        let mut extra_d256_blobs = Vec::new();
        for archive in std::iter::once(small_archive).chain(large_archive) {
            for entry in archive.find_tags_by_subgroup(d256, coll_id) {
                if let Ok(bytes) = archive.get_tag_data(entry) {
                    extra_d256_blobs.push(bytes);
                }
            }
        }
        if !has_pack_d256 && extra_d256_blobs.is_empty() {
            continue;
        }
        let Some(coll) = get_collection(coll_id) else {
            continue;
        };
        let Some(coll_bytes) =
            crate::map_load::find_tag_data(small_archive, large_archive, *b".256", coll_id, true)
        else {
            continue;
        };
        let mut bitmaps = Vec::with_capacity(bitmaps_raw.len());
        for (bitmap_idx, base_atlas_idx) in bitmaps_raw {
            let mut var_targets = Vec::new();
            var_targets.push(HdVariantTarget {
                target_colors: None,
                atlas_indices: vec![base_atlas_idx],
            });
            if let Some(extra) = variant_groups.remove(&(coll_id, base_atlas_idx)) {
                var_targets.extend(extra);
            }
            bitmaps.push(HdBitmapTarget {
                bitmap_idx,
                base_atlas_idx,
                is_scenery: scenery_indices.contains(&base_atlas_idx),
                variants: var_targets,
            });
        }
        if bitmaps.is_empty() {
            continue;
        }
        let priority = if high_prio_colls.contains(&coll_id) {
            UploadPriority::High
        } else {
            UploadPriority::Normal
        };
        jobs.push((
            priority,
            HdCollectionBindJob {
                coll_id,
                coll,
                coll_bytes,
                hd_sprite_packs: hd_sprite_packs.to_vec(),
                extra_d256_blobs,
                bitmaps,
                atlas_max_dim: max_dim,
                priority,
            },
        ));
    }
    DeferredHdSpritesPlan { jobs }
}
