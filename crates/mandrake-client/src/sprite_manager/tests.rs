use crate::corpse;
use crate::fast_hash::FxHashMap;
use crate::unit_anim::{FrameVisual, SequenceVisual, UnitSpriteVisual, ViewSprite};
use mandrake_common::FourCC;
use mandrake_tag::collection::CollectionTag;
use mandrake_tag::{DetailCollection, MeshTag, TagArchive};
use mandrake_view::selection;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use super::archetype_scan::{
    collect_unit_archetypes_and_morphs, extract_artifact_attack_sequences,
    matching_artifact_attack_sequences, scenery_only_core_permutations,
};
use super::atlas_builder::PalettedGroup;
use super::hd_subst::prescan_deferred_hd_bitmaps;
use super::*;

#[test]
fn artifact_special_ability_attack_sequences_extract_and_match_carriers() {
    let make_arti = |flags: u32, carrier: Option<FourCC>, seqs: [i16; 4]| {
        let mut raw = vec![0u8; 0x9c];
        raw[0..4].copy_from_slice(&flags.to_be_bytes());
        match carrier {
            Some(c) => raw[4..8].copy_from_slice(&c.0),
            None => raw[4..8].copy_from_slice(&u32::MAX.to_be_bytes()),
        }
        for (j, s) in seqs.iter().enumerate() {
            let off = 0x54 + 0x0e + 8 * j;
            raw[off..off + 2].copy_from_slice(&s.to_be_bytes());
        }
        raw
    };

    let zealot = FourCC(*b"zeal");
    let zealot_variant = FourCC(*b"zea2");
    let morph_target = FourCC(*b"mrph");
    let other = FourCC(*b"othr");
    let coll_a = FourCC(*b"colA");
    let coll_b = FourCC(*b"colB");
    let mons_collection = |m: FourCC| match m {
        m if m == zealot || m == zealot_variant => Some(coll_a),
        m if m == morph_target || m == other => Some(coll_b),
        _ => None,
    };

    assert!(extract_artifact_attack_sequences(&[0u8; 0x93]).is_none());
    assert!(
        extract_artifact_attack_sequences(&make_arti(0x4, Some(zealot), [14, -1, -1, -1]))
            .is_none()
    );

    let exact =
        extract_artifact_attack_sequences(&make_arti(0x0020_000b, Some(zealot), [14, -1, 14, 15]))
            .expect("special-ability artifact with flags & 1 != 0 and flags & 4 == 0");
    assert_eq!(exact.carrier, Some(zealot));
    assert!(!exact.same_collection);
    assert_eq!(exact.sequences, vec![14, 15]);

    let same_coll =
        extract_artifact_attack_sequences(&make_arti(0x0101, Some(zealot), [21, -1, -1, -1]))
            .expect("same-collection special-ability artifact");
    assert!(same_coll.same_collection);

    let any_monster = extract_artifact_attack_sequences(&make_arti(0x0001, None, [30, -1, -1, -1]))
        .expect("any-monster special-ability artifact");
    assert_eq!(any_monster.carrier, None);

    let morph_only =
        extract_artifact_attack_sequences(&make_arti(0x0001, Some(morph_target), [42, -1, -1, -1]))
            .expect("morph-target special-ability artifact");

    let all = vec![exact, same_coll, any_monster, morph_only];

    let zealot_seqs =
        matching_artifact_attack_sequences(&all, &[(zealot, Some(coll_a))], &mons_collection);
    assert_eq!(zealot_seqs, vec![14, 15, 21, 30]);

    let variant_seqs = matching_artifact_attack_sequences(
        &all,
        &[(zealot_variant, Some(coll_a))],
        &mons_collection,
    );
    assert_eq!(variant_seqs, vec![21, 30]);

    let other_seqs =
        matching_artifact_attack_sequences(&all, &[(other, Some(coll_b))], &mons_collection);
    assert_eq!(other_seqs, vec![30]);

    let morphed_seqs = matching_artifact_attack_sequences(
        &all,
        &[(zealot_variant, Some(coll_a)), (morph_target, Some(coll_b))],
        &mons_collection,
    );
    assert_eq!(morphed_seqs, vec![21, 30, 42]);
}

#[test]
fn registration_point_clones_share_base_and_permuted_rgba_with_distinct_offsets() {
    let shared_pixels: Arc<[u8]> = Arc::from([1u8, 2, 1, 2, 0, 1, 2, 0, 1, 1, 2, 2]);
    let distinct_pixels: Arc<[u8]> = Arc::from([2u8, 2, 2, 2, 0, 2, 2, 0, 2, 2, 2, 2]);
    let make_frame = |index: usize, offset_x: i16, offset_y: i16, flags: u16, pixels: Arc<[u8]>| {
        mandrake_tag::BitmapFrame {
            index,
            name: format!("f{index}"),
            width: 4,
            height: 3,
            offset_x,
            offset_y,
            flags,
            pixel_data_offset: 0,
            pixel_data_size: pixels.len(),
            pixels,
            wide_pixels: Arc::default(),
        }
    };

    let mut palette = vec![[0u8, 0, 0, 0]; 256];
    palette[1] = [200, 40, 40, 255];
    palette[2] = [40, 200, 40, 255];
    let mut color_table = vec![[0u16; 4]; 256];
    color_table[1] = [0xc800, 0x2800, 0x2800, 0];
    color_table[2] = [0x2800, 0xc800, 0x2800, 0];
    let mut mask = [0u8; 32];
    mask[0] = 0b0000_0010;
    let coll = CollectionTag {
        bitmap_count: 4,
        pixels_to_world: 10,
        palette,
        color_table,
        hue_changes: vec![mandrake_tag::collection::HueChange {
            name: "hc0".into(),
            hue_range: (0, 0),
            mask,
            min_saturation: 0,
            base_hue: 0,
            flags: 0,
        }],
        frames: vec![
            make_frame(0, 1, 2, 0x0002, Arc::clone(&shared_pixels)),
            make_frame(1, 3, 4, 0x0002, Arc::clone(&shared_pixels)),
            make_frame(2, 1, 2, 0x0002, Arc::clone(&distinct_pixels)),
            make_frame(3, 5, 6, 0x0802, Arc::clone(&shared_pixels)),
        ],
        sequences: vec![mandrake_tag::CollectionSequence {
            index: 0,
            name: "s0".into(),
            flags: 0,
            pixels_to_world: 10,
            num_views: 1,
            frames_per_view: 4,
            ticks_per_frame: 1,
            loop_frame: 0,
            bitmap_indices: vec![0, 1, 2, 3],
            shadow_indices: Vec::new(),
            bounds: mandrake_tag::collection::SequenceBounds::default(),
            key_frame: -1,
        }],
        shadow_descriptors: Vec::new(),
        sequence_instance_flags: Vec::new(),
        sequence_missing_bitmaps: Vec::new(),
    };

    let coll_id = FourCC(*b"tcls");
    let mut builder = SpriteAtlasBuilder::default();
    let visuals = sequence_frame_visuals_into(
        coll_id,
        &coll,
        &coll.sequences[0],
        selection::OBJECT_SCALE_ONE as u16,
        &mut builder,
    );
    assert_eq!(visuals.len(), 4);
    let idx0 = visuals[0].views[0].as_ref().unwrap().atlas_index;
    let idx1 = visuals[1].views[0].as_ref().unwrap().atlas_index;
    let idx2 = visuals[2].views[0].as_ref().unwrap().atlas_index;
    let idx3 = visuals[3].views[0].as_ref().unwrap().atlas_index;

    assert_eq!(builder.images.len(), 3);
    assert_eq!(builder.frame_refs.len(), 4);
    assert_ne!(idx0, idx1);
    assert_eq!(
        builder.frame_refs[idx0].image_index,
        builder.frame_refs[idx1].image_index
    );
    assert_eq!(
        (
            builder.frame_refs[idx0].offset_x,
            builder.frame_refs[idx0].offset_y
        ),
        (1, 2)
    );
    assert_eq!(
        (
            builder.frame_refs[idx1].offset_x,
            builder.frame_refs[idx1].offset_y
        ),
        (3, 4)
    );
    assert_ne!(
        builder.frame_refs[idx0].image_index,
        builder.frame_refs[idx2].image_index
    );
    assert_ne!(
        builder.frame_refs[idx0].image_index,
        builder.frame_refs[idx3].image_index
    );

    let target_colors = [[0x2000u16, 0x2000, 0xe000, 0]];
    let perm_palette = coll.palette_of_colors(&target_colors);
    let bitmaps: Vec<(usize, usize)> = builder
        .atlas_of
        .iter()
        .map(|(&(_, b), &a)| (b, a))
        .collect();
    let images_before = builder.images.len();
    let mapped: BTreeMap<usize, usize> = builder
        .decode_paletted(
            coll_id,
            &coll,
            None,
            &bitmaps,
            &perm_palette,
            &target_colors,
        )
        .into_iter()
        .collect();
    assert_eq!(builder.images.len() - images_before, 2);
    assert_eq!(mapped[&idx2], idx2);
    let p0 = mapped[&idx0];
    let p1 = mapped[&idx1];
    assert_ne!(p0, p1);
    assert_eq!(
        builder.frame_refs[p0].image_index,
        builder.frame_refs[p1].image_index
    );
    assert_eq!(
        (
            builder.frame_refs[p0].offset_x,
            builder.frame_refs[p0].offset_y
        ),
        (1, 2)
    );
    assert_eq!(
        (
            builder.frame_refs[p1].offset_x,
            builder.frame_refs[p1].offset_y
        ),
        (3, 4)
    );

    let images_after_first = builder.images.len();
    let frames_after_first = builder.frame_refs.len();
    let mapped_again: BTreeMap<usize, usize> = builder
        .decode_paletted(
            coll_id,
            &coll,
            None,
            &bitmaps,
            &perm_palette,
            &target_colors,
        )
        .into_iter()
        .collect();
    assert_eq!(builder.images.len(), images_after_first);
    assert_eq!(builder.frame_refs.len(), frames_after_first);
    assert_eq!(mapped_again, mapped);
}

fn make_test_hue_collection(frames: Vec<mandrake_tag::BitmapFrame>) -> CollectionTag {
    let mut palette = vec![[0u8, 0, 0, 0]; 256];
    palette[1] = [200, 40, 40, 255];
    palette[2] = [40, 200, 40, 255];
    palette[3] = [40, 40, 200, 255];
    let mut color_table = vec![[0u16; 4]; 256];
    color_table[1] = [0xc800, 0x2800, 0x2800, 0];
    color_table[2] = [0x2800, 0xc800, 0x2800, 0];
    color_table[3] = [0x2800, 0x2800, 0xc800, 0];
    let mut mask0 = [0u8; 32];
    mask0[0] = 0b0000_0010;
    let mut mask1 = [0u8; 32];
    mask1[0] = 0b0000_0100;
    let bitmap_indices: Vec<usize> = (0..frames.len()).collect();
    CollectionTag {
        bitmap_count: frames.len(),
        pixels_to_world: 10,
        palette,
        color_table,
        hue_changes: vec![
            mandrake_tag::collection::HueChange {
                name: "hc0".into(),
                hue_range: (0, 0),
                mask: mask0,
                min_saturation: 0,
                base_hue: 0,
                flags: 0,
            },
            mandrake_tag::collection::HueChange {
                name: "hc1".into(),
                hue_range: (0, 0),
                mask: mask1,
                min_saturation: 0,
                base_hue: 0,
                flags: 0,
            },
        ],
        frames,
        sequences: vec![mandrake_tag::CollectionSequence {
            index: 0,
            name: "s0".into(),
            flags: 0,
            pixels_to_world: 10,
            num_views: 1,
            frames_per_view: bitmap_indices.len() as u16,
            ticks_per_frame: 1,
            loop_frame: 0,
            bitmap_indices,
            shadow_indices: Vec::new(),
            bounds: mandrake_tag::collection::SequenceBounds::default(),
            key_frame: -1,
        }],
        shadow_descriptors: Vec::new(),
        sequence_instance_flags: Vec::new(),
        sequence_missing_bitmaps: Vec::new(),
    }
}

#[test]
fn unaffected_and_matching_effective_palettes_deduplicate_without_breaking_affected_recolors() {
    let make_frame = |index: usize, pixels: &[u8]| mandrake_tag::BitmapFrame {
        index,
        name: format!("f{index}"),
        width: 2,
        height: 2,
        offset_x: index as i16,
        offset_y: 0,
        flags: 0x0002,
        pixel_data_offset: 0,
        pixel_data_size: pixels.len(),
        pixels: Arc::from(pixels),
        wide_pixels: Arc::default(),
    };
    let coll = make_test_hue_collection(vec![
        make_frame(0, &[0, 3, 3, 0]),
        make_frame(1, &[0, 1, 3, 0]),
        make_frame(2, &[0, 1, 2, 0]),
    ]);
    let coll_id = FourCC(*b"thue");
    let mut builder = SpriteAtlasBuilder::default();
    let visuals = sequence_frame_visuals_into(
        coll_id,
        &coll,
        &coll.sequences[0],
        selection::OBJECT_SCALE_ONE as u16,
        &mut builder,
    );
    let idx_unaffected = visuals[0].views[0].as_ref().unwrap().atlas_index;
    let idx_hc0_only = visuals[1].views[0].as_ref().unwrap().atlas_index;
    let idx_both = visuals[2].views[0].as_ref().unwrap().atlas_index;
    assert_eq!(builder.images.len(), 3);

    let bitmaps: Vec<(usize, usize)> = builder
        .atlas_of
        .iter()
        .map(|(&(_, b), &a)| (b, a))
        .collect();

    let p1_colors = [[0x2000u16, 0xe000, 0x2000, 0], [0xe000, 0x2000, 0x2000, 0]];
    let p1_palette = coll.palette_of_colors(&p1_colors);
    let p1_map: BTreeMap<usize, usize> = builder
        .decode_paletted(coll_id, &coll, None, &bitmaps, &p1_palette, &p1_colors)
        .into_iter()
        .collect();
    assert_eq!(p1_map[&idx_unaffected], idx_unaffected);
    assert_ne!(p1_map[&idx_hc0_only], idx_hc0_only);
    assert_ne!(p1_map[&idx_both], idx_both);
    assert_eq!(builder.images.len(), 5);

    let p1_hc0_img = &builder.images[builder.frame_refs[p1_map[&idx_hc0_only]].image_index];
    assert_eq!(
        p1_hc0_img.as_raw(),
        &sprite_texels(&coll.frames[1], &p1_palette, &coll.color_table)
    );

    let p2_colors = [[0x2000u16, 0xe000, 0x2000, 0], [0x2000, 0x2000, 0xe000, 0]];
    let p2_palette = coll.palette_of_colors(&p2_colors);
    assert_ne!(p1_palette, p2_palette);
    let p2_map: BTreeMap<usize, usize> = builder
        .decode_paletted(coll_id, &coll, None, &bitmaps, &p2_palette, &p2_colors)
        .into_iter()
        .collect();
    assert_eq!(p2_map[&idx_unaffected], idx_unaffected);
    assert_eq!(p2_map[&idx_hc0_only], p1_map[&idx_hc0_only]);
    assert_ne!(p2_map[&idx_both], p1_map[&idx_both]);
    assert_eq!(builder.images.len(), 6);

    let mut team_cache_builder = SpriteAtlasBuilder::default();
    let cache_map: BTreeMap<usize, usize> = team_cache_builder
        .decode_paletted(coll_id, &coll, None, &bitmaps, &p1_palette, &p1_colors)
        .into_iter()
        .collect();
    assert!(!cache_map.contains_key(&idx_unaffected));
    assert!(cache_map.contains_key(&idx_hc0_only));
    assert!(cache_map.contains_key(&idx_both));
    assert_eq!(team_cache_builder.images.len(), 2);
}

#[test]
fn scenery_only_core_prunes_unused_permutations_while_lpgr_and_table0_keep_theirs() {
    let scen_tree = FourCC(*b"sttr");
    let scen_bush = FourCC(*b"stbu");
    let scen_debris = FourCC(*b"stdb");
    let scen_flag = FourCC(*b"stfl");
    let core_tree = FourCC(*b"cttr");
    let core_bush = FourCC(*b"ctbu");
    let core_lpgr = FourCC(*b"ctdb");
    let core_flag = FourCC(*b"ctfl");

    let scenery_core_ids = BTreeMap::from([
        (scen_tree, core_tree),
        (scen_bush, core_bush),
        (scen_debris, core_lpgr),
        (scen_flag, core_flag),
    ]);
    let non_scenery_only_cores = HashSet::from([core_lpgr, core_flag]);
    let table0_cores = HashSet::from([core_bush]);

    let make_scenery = |marker: usize, permutation: i16, deleted: bool| {
        let mut obj = mandrake_sim::engine_rng::EngineObject::new(marker as i32, FourCC(*b"test"));
        obj.permutation = permutation;
        mandrake_sim::engine_rng::EngineScenery {
            marker,
            identifier: marker as i16,
            first_draw: 0,
            object: obj,
            position: (0, 0),
            facing: 0,
            scenery_flags: 0,
            projectile: None,
            cell_link: 0,
            deleted,
        }
    };

    let markers = [scen_tree, scen_tree, scen_bush, scen_debris, scen_flag];
    let placed = vec![
        make_scenery(0, 1, false),
        make_scenery(1, 3, true),
        make_scenery(2, 2, false),
        make_scenery(3, 0, false),
        make_scenery(4, 0, false),
    ];

    let pruned = scenery_only_core_permutations(
        &placed,
        |idx| markers.get(idx).copied(),
        &scenery_core_ids,
        &non_scenery_only_cores,
    );
    let is_drawn = |core: FourCC, p: usize| {
        (p == 0 && table0_cores.contains(&core)) || pruned.get(&core).is_none_or(|s| s.contains(&p))
    };

    assert!(!is_drawn(core_tree, 0));
    assert!(is_drawn(core_tree, 1));
    assert!(!is_drawn(core_tree, 2));
    assert!(!is_drawn(core_tree, 3));

    assert!(is_drawn(core_bush, 0));
    assert!(!is_drawn(core_bush, 1));
    assert!(is_drawn(core_bush, 2));

    for p in 0..5 {
        assert!(is_drawn(core_lpgr, p));
        assert!(is_drawn(core_flag, p));
    }

    let fallback = scenery_only_core_permutations(
        &[],
        |idx| markers.get(idx).copied(),
        &scenery_core_ids,
        &non_scenery_only_cores,
    );
    assert!(fallback.is_empty());
}

#[test]
fn parallel_paletted_group_decode_is_deterministic_and_matches_single_item_order() {
    let mut frames = Vec::new();
    for i in 0..24usize {
        let pixels: Arc<[u8]> = Arc::from([
            0u8,
            1,
            if i % 3 == 0 { 2 } else { 3 },
            if i % 2 == 0 { 1 } else { 2 },
        ]);
        frames.push(mandrake_tag::BitmapFrame {
            index: i,
            name: format!("f{i}"),
            width: 2,
            height: 2,
            offset_x: (i as i16) * 2,
            offset_y: -(i as i16),
            flags: 0x0002,
            pixel_data_offset: 0,
            pixel_data_size: pixels.len(),
            pixels,
            wide_pixels: Arc::default(),
        });
    }
    let coll = make_test_hue_collection(frames);
    let coll_id = FourCC(*b"pdet");

    let mut par_builder = SpriteAtlasBuilder::default();
    let mut seq_builder = SpriteAtlasBuilder::default();
    sequence_frame_visuals_into(
        coll_id,
        &coll,
        &coll.sequences[0],
        selection::OBJECT_SCALE_ONE as u16,
        &mut par_builder,
    );
    sequence_frame_visuals_into(
        coll_id,
        &coll,
        &coll.sequences[0],
        selection::OBJECT_SCALE_ONE as u16,
        &mut seq_builder,
    );
    let bitmaps: Vec<(usize, usize)> = par_builder
        .atlas_of
        .iter()
        .map(|(&(_, b), &a)| (b, a))
        .collect();

    let color_sets = [
        [[0x2000u16, 0xe000, 0x2000, 0], [0xe000, 0x2000, 0x2000, 0]],
        [[0x2000u16, 0x2000, 0xe000, 0], [0xe000, 0xe000, 0x2000, 0]],
        [[0x2000u16, 0xe000, 0x2000, 0], [0x2000, 0xe000, 0xe000, 0]],
    ];
    let groups: Vec<PalettedGroup<'_, usize>> = color_sets
        .iter()
        .enumerate()
        .map(|(p, colors)| PalettedGroup {
            tag: p,
            coll_id,
            coll: &coll,
            detail: None,
            deferred_hd_bitmaps: None,
            bitmaps: &bitmaps,
            palette: Cow::Owned(coll.palette_of_colors(colors)),
            target_colors: Cow::Owned(colors.to_vec()),
        })
        .collect();
    let par_out = par_builder.decode_paletted_groups(&groups);

    let mut seq_out = Vec::new();
    for (p, colors) in color_sets.iter().enumerate() {
        let palette = coll.palette_of_colors(colors);
        for &entry in &bitmaps {
            for (base, idx) in seq_builder.decode_paletted(
                coll_id,
                &coll,
                None,
                std::slice::from_ref(&entry),
                &palette,
                colors,
            ) {
                seq_out.push((p, base, idx));
            }
        }
    }

    assert_eq!(par_out, seq_out);
    assert_eq!(par_builder.frame_refs, seq_builder.frame_refs);
    assert_eq!(par_builder.images.len(), seq_builder.images.len());
    for (idx, (a, b)) in par_builder
        .images
        .iter()
        .zip(&seq_builder.images)
        .enumerate()
    {
        assert_eq!(a.dimensions(), b.dimensions(), "image {idx} dims");
        assert_eq!(a.as_raw(), b.as_raw(), "image {idx} pixels");
    }
}

#[test]
fn hd_palette_cache_keys_on_normalized_target_colors_not_8bit_palette() {
    let orig_pixels = [1u8, 1, 1, 1];
    let orig_w = 2u16;
    let orig_h = 2u16;
    let orig_dims = (u32::from(orig_w) << 16) | u32::from(orig_h);
    let orig_crc = mandrake_tag::detail_collection::myth_crc32(&orig_pixels);

    let mut coll_bytes = vec![0u8; 0x140 + 0x80 + 0x34 + orig_pixels.len()];
    coll_bytes[0x60..0x64].copy_from_slice(&1i32.to_be_bytes());
    coll_bytes[0x64..0x68].copy_from_slice(&0i32.to_be_bytes());
    let ro = 0x140;
    coll_bytes[ro + 0x40..ro + 0x44].copy_from_slice(&0x80i32.to_be_bytes());
    coll_bytes[ro + 0x44..ro + 0x48]
        .copy_from_slice(&((0x34 + orig_pixels.len()) as i32).to_be_bytes());
    coll_bytes[ro + 0x4c..ro + 0x50].copy_from_slice(&orig_dims.to_be_bytes());
    let bo = 0x140 + 0x80;
    coll_bytes[bo..bo + 2].copy_from_slice(&(orig_w as i16).to_be_bytes());
    coll_bytes[bo + 2..bo + 4].copy_from_slice(&(orig_h as i16).to_be_bytes());
    coll_bytes[bo + 6..bo + 8].copy_from_slice(&0x0020u16.to_be_bytes());
    coll_bytes[bo + 0x34..bo + 0x34 + orig_pixels.len()].copy_from_slice(&orig_pixels);

    let hd_payload = [0x00u8, 0x3e, 0xfe, 0xff, 0x00];
    let mut d256 = vec![0u8; 0x40 + 0x80 + 0x34 + hd_payload.len()];
    d256[0x08..0x0c].copy_from_slice(&1i32.to_be_bytes());
    d256[0x0c..0x10].copy_from_slice(&0i32.to_be_bytes());
    d256[0x10..0x14].copy_from_slice(&0x80i32.to_be_bytes());
    let dro = 0x40;
    d256[dro + 0x40..dro + 0x44].copy_from_slice(&0x80u32.to_be_bytes());
    d256[dro + 0x44..dro + 0x48].copy_from_slice(&((0x34 + hd_payload.len()) as u32).to_be_bytes());
    d256[dro + 0x50..dro + 0x52].copy_from_slice(&1u16.to_be_bytes());
    d256[dro + 0x52..dro + 0x54].copy_from_slice(&1u16.to_be_bytes());
    d256[dro + 0x54..dro + 0x58].copy_from_slice(&orig_crc.to_be_bytes());
    d256[dro + 0x64..dro + 0x68].copy_from_slice(&orig_dims.to_be_bytes());
    let dbo = 0x40 + 0x80;
    d256[dbo..dbo + 2].copy_from_slice(&1i16.to_be_bytes());
    d256[dbo + 2..dbo + 4].copy_from_slice(&1i16.to_be_bytes());
    d256[dbo + 6..dbo + 8].copy_from_slice(&0x0020u16.to_be_bytes());
    d256[dbo + 0x10..dbo + 0x12].copy_from_slice(&14u16.to_be_bytes());
    d256[dbo + 0x34..dbo + 0x34 + hd_payload.len()].copy_from_slice(&hd_payload);

    let coll = make_test_hue_collection(vec![mandrake_tag::BitmapFrame {
        index: 0,
        name: "f0".to_string(),
        width: orig_w,
        height: orig_h,
        offset_x: 0,
        offset_y: 0,
        flags: 0x0002,
        pixel_data_offset: 0,
        pixel_data_size: orig_pixels.len(),
        pixels: Arc::from(orig_pixels.as_slice()),
        wide_pixels: Arc::default(),
    }]);
    let detail = DetailCollection::from_bytes(&d256).expect("synthetic d256 parses");
    let bound = detail
        .bind_to_collection(&coll, &coll_bytes)
        .expect("synthetic d256 binds");

    let coll_id = FourCC(*b"thdc");
    let mut builder = SpriteAtlasBuilder::default();
    let bitmaps = [(0usize, 0usize)];
    let shared_palette = coll.palette.clone();

    let green_a = [[0x1000u16, 0xf000, 0x1000, 0], [0xaaaa, 0xbbbb, 0xcccc, 4]];
    let green_b = [[0x1000u16, 0xf000, 0x1000, 0], [0x1111, 0x2222, 0x3333, 6]];
    let blue = [[0x1000u16, 0x1000, 0xf000, 0], [0xaaaa, 0xbbbb, 0xcccc, 4]];

    let out_green_a = builder.decode_paletted(
        coll_id,
        &coll,
        Some(&bound),
        &bitmaps,
        &shared_palette,
        &green_a,
    );
    let out_blue = builder.decode_paletted(
        coll_id,
        &coll,
        Some(&bound),
        &bitmaps,
        &shared_palette,
        &blue,
    );
    let out_green_b = builder.decode_paletted(
        coll_id,
        &coll,
        Some(&bound),
        &bitmaps,
        &shared_palette,
        &green_b,
    );

    assert_eq!(out_green_a.len(), 1);
    assert_eq!(out_blue.len(), 1);
    assert_eq!(out_green_b.len(), 1);
    let img_green_a = builder.frame_refs[out_green_a[0].1].image_index;
    let img_blue = builder.frame_refs[out_blue[0].1].image_index;
    let img_green_b = builder.frame_refs[out_green_b[0].1].image_index;

    assert_ne!(img_green_a, img_blue);
    assert_ne!(
        builder.images[img_green_a].as_raw(),
        builder.images[img_blue].as_raw(),
    );
    assert_eq!(img_green_a, img_green_b);
    assert_eq!(builder.images.len(), 2);
}

#[test]
fn deferred_hd_prescan_and_paletted_groups_allocate_dedicated_hue_slots_without_aliasing() {
    use mandrake_tag::tfl::gor::GorTagHeader;

    let orig_pixels = [1u8, 1, 1, 1];
    let orig_w = 2u16;
    let orig_h = 2u16;
    let orig_dims = (u32::from(orig_w) << 16) | u32::from(orig_h);
    let orig_crc = mandrake_tag::detail_collection::myth_crc32(&orig_pixels);

    let mut coll_bytes = vec![0u8; 0x140 + 0x80 + 0x34 + orig_pixels.len()];
    coll_bytes[0x60..0x64].copy_from_slice(&1i32.to_be_bytes());
    coll_bytes[0x64..0x68].copy_from_slice(&0i32.to_be_bytes());
    let ro = 0x140;
    coll_bytes[ro + 0x40..ro + 0x44].copy_from_slice(&0x80i32.to_be_bytes());
    coll_bytes[ro + 0x44..ro + 0x48]
        .copy_from_slice(&((0x34 + orig_pixels.len()) as i32).to_be_bytes());
    coll_bytes[ro + 0x4c..ro + 0x50].copy_from_slice(&orig_dims.to_be_bytes());
    let bo = 0x140 + 0x80;
    coll_bytes[bo..bo + 2].copy_from_slice(&(orig_w as i16).to_be_bytes());
    coll_bytes[bo + 2..bo + 4].copy_from_slice(&(orig_h as i16).to_be_bytes());
    coll_bytes[bo + 6..bo + 8].copy_from_slice(&0x0020u16.to_be_bytes());
    coll_bytes[bo + 0x34..bo + 0x34 + orig_pixels.len()].copy_from_slice(&orig_pixels);

    let hd_payload = [0x00u8, 0x3e, 0xfe, 0xff, 0x00];
    let mut d256 = vec![0u8; 0x40 + 0x80 + 0x34 + hd_payload.len()];
    d256[0x08..0x0c].copy_from_slice(&1i32.to_be_bytes());
    d256[0x0c..0x10].copy_from_slice(&0i32.to_be_bytes());
    d256[0x10..0x14].copy_from_slice(&0x80i32.to_be_bytes());
    let dro = 0x40;
    d256[dro + 0x40..dro + 0x44].copy_from_slice(&0x80u32.to_be_bytes());
    d256[dro + 0x44..dro + 0x48].copy_from_slice(&((0x34 + hd_payload.len()) as u32).to_be_bytes());
    d256[dro + 0x50..dro + 0x52].copy_from_slice(&1u16.to_be_bytes());
    d256[dro + 0x52..dro + 0x54].copy_from_slice(&1u16.to_be_bytes());
    d256[dro + 0x54..dro + 0x58].copy_from_slice(&orig_crc.to_be_bytes());
    d256[dro + 0x64..dro + 0x68].copy_from_slice(&orig_dims.to_be_bytes());
    let dbo = 0x40 + 0x80;
    d256[dbo..dbo + 2].copy_from_slice(&1i16.to_be_bytes());
    d256[dbo + 2..dbo + 4].copy_from_slice(&1i16.to_be_bytes());
    d256[dbo + 6..dbo + 8].copy_from_slice(&0x0020u16.to_be_bytes());
    d256[dbo + 0x10..dbo + 0x12].copy_from_slice(&14u16.to_be_bytes());
    d256[dbo + 0x34..dbo + 0x34 + hd_payload.len()].copy_from_slice(&hd_payload);

    let coll_id = FourCC(*b"dhdc");
    let small = TagArchive::from_tfl_tags(
        "small",
        vec![(
            GorTagHeader {
                name: "dhdc".into(),
                name_bytes: [0; 32],
                group: FourCC::new(*b".256"),
                id: coll_id,
                reserved: 0,
                version: 1,
                unknown_2c: 0,
                flags: 0,
                offset: 0,
                size: coll_bytes.len() as u32,
                user_data: 0,
            },
            coll_bytes,
        )],
    );
    let hd_pack = Arc::new(TagArchive::from_tfl_tags(
        "hd_pack",
        vec![(
            GorTagHeader {
                name: "d256_dhdc".into(),
                name_bytes: [0; 32],
                group: FourCC::new(*b"d256"),
                id: FourCC(*b"dhd0"),
                reserved: 0,
                version: 1,
                unknown_2c: 0,
                flags: 0,
                offset: 0,
                size: d256.len() as u32,
                user_data: u32::from_be_bytes(coll_id.0),
            },
            d256,
        )],
    ));

    let frame0 = mandrake_tag::BitmapFrame {
        index: 0,
        name: "f0".to_string(),
        width: orig_w,
        height: orig_h,
        offset_x: 0,
        offset_y: 0,
        flags: 0x0002,
        pixel_data_offset: 0,
        pixel_data_size: orig_pixels.len(),
        pixels: Arc::from(orig_pixels.as_slice()),
        wide_pixels: Arc::default(),
    };
    let coll = Arc::new(make_test_hue_collection(vec![frame0.clone()]));
    let mut builder = SpriteAtlasBuilder::default();
    let base_idx = builder
        .upload_base(coll_id, &coll, 0, &frame0)
        .expect("base frame uploaded");
    assert_eq!(base_idx, 0);

    let deferred_hd_of = prescan_deferred_hd_bitmaps(
        &small,
        None,
        std::slice::from_ref(&hd_pack),
        &mut |id| (id == coll_id).then(|| Arc::clone(&coll)),
        &builder.atlas_of,
    );
    let mask = deferred_hd_of
        .get(&coll_id)
        .expect("prescan detects d256 replacement without full decode");
    assert_eq!(&**mask, &[true]);

    // All three hue sets share the exact 8-bit base palette (exercising both the
    // palette == coll.palette guard and masks_disjoint base aliasing), while green_a
    // and blue differ in 16-bit HD target_colors and green_b matches green_a after normalization.
    let shared_palette = coll.palette.clone();
    let green_a = [[0x1000u16, 0xf000, 0x1000, 0], [0xaaaa, 0xbbbb, 0xcccc, 4]];
    let green_b = [[0x1000u16, 0xf000, 0x1000, 0], [0x1111, 0x2222, 0x3333, 6]];
    let blue = [[0x1000u16, 0x1000, 0xf000, 0], [0xaaaa, 0xbbbb, 0xcccc, 4]];
    let bitmaps = [(0usize, base_idx)];
    let groups = [
        PalettedGroup {
            tag: 0usize,
            coll_id,
            coll: &coll,
            detail: None,
            deferred_hd_bitmaps: Some(mask),
            bitmaps: &bitmaps,
            palette: Cow::Borrowed(&shared_palette),
            target_colors: Cow::Borrowed(&green_a),
        },
        PalettedGroup {
            tag: 1usize,
            coll_id,
            coll: &coll,
            detail: None,
            deferred_hd_bitmaps: Some(mask),
            bitmaps: &bitmaps,
            palette: Cow::Borrowed(&shared_palette),
            target_colors: Cow::Borrowed(&blue),
        },
        PalettedGroup {
            tag: 2usize,
            coll_id,
            coll: &coll,
            detail: None,
            deferred_hd_bitmaps: Some(mask),
            bitmaps: &bitmaps,
            palette: Cow::Borrowed(&shared_palette),
            target_colors: Cow::Borrowed(&green_b),
        },
    ];
    let results = builder.decode_paletted_groups(&groups);
    assert_eq!(results.len(), 3);
    let idx_green_a = results[0].2;
    let idx_blue = results[1].2;
    let idx_green_b = results[2].2;

    assert_ne!(idx_green_a, base_idx);
    assert_ne!(idx_blue, base_idx);
    assert_ne!(idx_green_a, idx_blue);
    assert_eq!(idx_green_a, idx_green_b);
    assert_eq!(
        builder.images.len(),
        1,
        "8-bit placeholder image is shared without duplicate 8-bit decodes"
    );
}

#[test]
fn collect_unit_sprites_includes_corpse_sequences_for_matching_collection() {
    let unit = FourCC::new(*b"warr");
    let core = FourCC::new(*b"wcor");
    let coll = FourCC::new(*b"wa01");
    let other_coll = FourCC::new(*b"othr");

    let seq_with = |atlas_index: usize| SequenceVisual {
        sequence: mandrake_tag::CollectionSequence {
            index: 0,
            name: String::new(),
            flags: 0,
            pixels_to_world: 1,
            num_views: 1,
            frames_per_view: 1,
            ticks_per_frame: 1,
            key_frame: -1,
            loop_frame: 0,
            bitmap_indices: vec![0],
            shadow_indices: vec![-1],
            bounds: mandrake_tag::SequenceBounds::default(),
        },
        frames: vec![FrameVisual {
            views: vec![Some(ViewSprite {
                atlas_index,
                world_size: [1.0, 1.0],
            })],
            ..FrameVisual::default()
        }],
        object_bounds: mandrake_tag::SequenceWorldBounds::default(),
    };

    let mut unit_visuals = BTreeMap::new();
    unit_visuals.insert(
        unit,
        UnitSpriteVisual {
            sequences: BTreeMap::from([(0usize, seq_with(10))]),
            ..UnitSpriteVisual::default()
        },
    );
    let unit_collections = BTreeMap::from([(unit, (core, coll))]);
    let mut corpse_sequences = FxHashMap::default();
    corpse_sequences.insert((coll, 5), seq_with(42));
    corpse_sequences.insert((other_coll, 5), seq_with(99));

    let collected = collect_unit_sprites(&unit_visuals, &unit_collections, &corpse_sequences);
    let sprites = collected.get(&unit).expect("unit sprites");
    assert!(sprites.contains(&10));
    assert!(sprites.contains(&42));
    assert!(!sprites.contains(&99));
}

#[test]
fn collect_unit_archetypes_includes_spawned_monster_unit_tags_from_engine_groups() {
    let palette_unit = FourCC::new(*b"wamo");
    let veteran_unit = FourCC::new(*b"wam1");
    let mesh = MeshTag {
        mesh_id: FourCC::new(*b"test"),
        landscape_tag: FourCC::new(*b"test"),
        media_tag: FourCC::new(*b"test"),
        submesh_w: 1,
        submesh_h: 1,
        cell_width: 1,
        cell_height: 1,
        total_cells: 0,
        mesh_offset: 0,
        mesh_size: 0,
        cells: Vec::new(),
        palette_count: 1,
        palette_offset: 0,
        marker_count: 0,
        marker_offset: 0,
        palettes: vec![mandrake_tag::mesh::MarkerPaletteEntry {
            marker_type: 3,
            flags: 0,
            tag_id: palette_unit,
            user_data: [0; 24],
        }],
        markers: Vec::new(),
        string_list_tag: None,
        overhead_tag: None,
        pregame_story_tag: None,
        postgame_tag: None,
        next_mesh_id: None,
        landscape_shading: Default::default(),
        reverb: None,
    };

    let mut world = mandrake_sim::engine_rng::EngineWorld::default();
    let push_monster = |w: &mut mandrake_sim::engine_rng::EngineWorld, unit: u32| {
        let index = w.monsters.len();
        w.monsters.push(mandrake_sim::engine_rng::EngineMonster {
            index,
            identifier: index as i16 + 1,
            first_draw: 0,
            definition: 0,
            object: mandrake_sim::engine_rng::EngineObject::new(
                index as i32,
                FourCC::new(*b"test"),
            ),
            mode: 0,
            anim_state: 0,
            speed: 0,
            position: (0, 0),
            flags: 0,
            flags_8: 0,
            neighbours: 0,
            impassable: 0,
            ambient: None,
            unmodelled: None,
            mirrored: false,
            team: 0,
            owner: 0,
            facing: 0,
            formation: Default::default(),
            cell_link: 0,
            flying_height: 0,
        });
        w.combat.push(mandrake_sim::attack_ai::MonsterCombat {
            unit: (unit, 0),
            ..Default::default()
        });
    };
    push_monster(&mut world, u32::from_be_bytes(palette_unit.0));
    push_monster(&mut world, u32::from_be_bytes(veteran_unit.0));
    push_monster(&mut world, u32::from_be_bytes(veteran_unit.0));
    push_monster(&mut world, 0);
    push_monster(&mut world, u32::MAX);

    let eg = corpse::EngineDeathGroups::of(&world);
    assert_eq!(eg.monster_unit_tags(), &[veteran_unit, palette_unit]);

    let (without_eg, _, _) = collect_unit_archetypes_and_morphs(&mesh, None);
    assert_eq!(without_eg, vec![palette_unit]);

    let (with_eg, _, _) = collect_unit_archetypes_and_morphs(&mesh, Some(&eg));
    assert_eq!(with_eg, vec![palette_unit, veteran_unit]);
}
