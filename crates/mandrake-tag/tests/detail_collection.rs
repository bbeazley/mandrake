use mandrake_common::FourCC;
use mandrake_tag::detail_collection::{
    BoundDetailCollection, DetailCollection, HueSlot, collection_bitmap_identities,
    decode_hsv_pixel, myth_crc32,
};
use mandrake_tag::tfl::gor::GorTagHeader;
use mandrake_tag::{CollectionTag, TagArchive};

struct SyntheticD256Bitmap<'a> {
    orig_crc: u32,
    orig_dims: u32,
    width: i16,
    height: i16,
    raw_enc: u16,
    payload: &'a [u8],
}

fn synthetic_d256(width: i16, height: i16, raw_enc: u16, payload: &[u8]) -> Vec<u8> {
    synthetic_d256_multi(
        0,
        0,
        &[SyntheticD256Bitmap {
            orig_crc: 0,
            orig_dims: 0,
            width,
            height,
            raw_enc,
            payload,
        }],
    )
}

fn synthetic_d256_multi(
    flags: u32,
    hue_change_count: i32,
    entries: &[SyntheticD256Bitmap<'_>],
) -> Vec<u8> {
    let mut buf = vec![0u8; 0x40];
    let bcount = entries.len() as i32;
    let refs_size = (entries.len() * 0x80) as i32;
    buf[0x00..0x04].copy_from_slice(&flags.to_be_bytes());
    buf[0x08..0x0c].copy_from_slice(&bcount.to_be_bytes());
    buf[0x0c..0x10].copy_from_slice(&0i32.to_be_bytes());
    buf[0x10..0x14].copy_from_slice(&refs_size.to_be_bytes());

    let mut data_block = Vec::new();
    let base_data_off = entries.len() * 0x80;
    for (i, entry) in entries.iter().enumerate() {
        let bmp_off = (base_data_off + data_block.len()) as u32;
        let bmp_size = (0x34 + entry.payload.len()) as u32;

        let mut bref = vec![0u8; 0x80];
        let name = format!("bm{i}");
        bref[..name.len()].copy_from_slice(name.as_bytes());
        bref[0x40..0x44].copy_from_slice(&bmp_off.to_be_bytes());
        bref[0x44..0x48].copy_from_slice(&bmp_size.to_be_bytes());
        bref[0x54..0x58].copy_from_slice(&entry.orig_crc.to_be_bytes());
        bref[0x64..0x68].copy_from_slice(&entry.orig_dims.to_be_bytes());
        buf.extend_from_slice(&bref);

        let mut bm = vec![0u8; 0x34];
        bm[0x00..0x02].copy_from_slice(&entry.width.to_be_bytes());
        bm[0x02..0x04].copy_from_slice(&entry.height.to_be_bytes());
        bm[0x06..0x08].copy_from_slice(&0x4020u16.to_be_bytes());
        bm[0x10..0x12].copy_from_slice(&entry.raw_enc.to_be_bytes());
        data_block.extend_from_slice(&bm);
        data_block.extend_from_slice(entry.payload);
    }
    buf.extend_from_slice(&data_block);

    if hue_change_count > 0 {
        let hue_off = (buf.len() - 0x40) as i32;
        let hue_size = hue_change_count * 0x80;
        buf[0x34..0x38].copy_from_slice(&hue_change_count.to_be_bytes());
        buf[0x38..0x3c].copy_from_slice(&hue_off.to_be_bytes());
        buf[0x3c..0x40].copy_from_slice(&hue_size.to_be_bytes());
        buf.resize(buf.len() + hue_size as usize, 0);
    }
    buf
}

fn synthetic_collection_256(bitmaps: &[(i16, i16, &[u8])]) -> Vec<u8> {
    let mut buf = vec![0u8; 0x140];
    let bcount = bitmaps.len() as i32;
    let refs_size = (bitmaps.len() * 0x80) as i32;
    buf[0x60..0x64].copy_from_slice(&bcount.to_be_bytes());
    buf[0x64..0x68].copy_from_slice(&0i32.to_be_bytes());
    buf[0x68..0x6c].copy_from_slice(&refs_size.to_be_bytes());

    let mut data_block = Vec::new();
    let base_data_off = bitmaps.len() * 0x80;
    for &(w, h, pixels) in bitmaps {
        let boff = (base_data_off + data_block.len()) as i32;
        let bsize = (0x34 + pixels.len()) as i32;
        let orig_dims = ((w as u32) << 16) | (h as u32);

        let mut bref = vec![0u8; 0x80];
        bref[0x40..0x44].copy_from_slice(&boff.to_be_bytes());
        bref[0x44..0x48].copy_from_slice(&bsize.to_be_bytes());
        bref[0x4c..0x50].copy_from_slice(&orig_dims.to_be_bytes());
        buf.extend_from_slice(&bref);

        let mut bm = vec![0u8; 0x34];
        bm[0x00..0x02].copy_from_slice(&w.to_be_bytes());
        bm[0x02..0x04].copy_from_slice(&h.to_be_bytes());
        bm[0x06..0x08].copy_from_slice(&0x0020u16.to_be_bytes());
        data_block.extend_from_slice(&bm);
        data_block.extend_from_slice(pixels);
    }
    buf.extend_from_slice(&data_block);
    buf
}

#[test]
fn synthetic_encodings_decode_correctly() {
    let raw_rgb = [10u8, 20, 30, 40, 50, 60];
    let d_rgb = DetailCollection::from_bytes(&synthetic_d256(2, 1, 3, &raw_rgb)).unwrap();
    let bm_rgb = d_rgb.decode_bitmap(0, &[], None).unwrap();
    assert_eq!((bm_rgb.width, bm_rgb.height), (2, 1));
    assert_eq!(bm_rgb.rgba, vec![10, 20, 30, 255, 40, 50, 60, 255]);

    let raw_bgra = [30u8, 20, 10, 128, 60, 50, 40, 255];
    let d_bgra = DetailCollection::from_bytes(&synthetic_d256(2, 1, 2, &raw_bgra)).unwrap();
    let bm_bgra = d_bgra.decode_bitmap(0, &[], None).unwrap();
    assert_eq!(bm_bgra.rgba, vec![10, 20, 30, 128, 40, 50, 60, 255]);

    // Compressed RGBA: 1 transparent pixel (run=1), then opaque pixel (hdr=0x1f, B=30,G=20,R=10),
    // then run=1 opaque pixel (B=60,G=50,R=40).
    let stream = [
        1u8, // 1 transparent pixel
        0x1f, 30, 20, 10, // opaque literal BGR (B=30 is even -> no 2nd layer)
        1, 60, 50, 40, // opaque run of 1
    ];
    let d_comp = DetailCollection::from_bytes(&synthetic_d256(3, 1, 1, &stream)).unwrap();
    let bm_comp = d_comp.decode_bitmap(0, &[], None).unwrap();
    assert_eq!(
        bm_comp.rgba,
        vec![0, 0, 0, 0, 10, 20, 30, 255, 40, 50, 60, 255]
    );
}

#[test]
fn hsv_hue_shift_recolours_pure_red_to_blue() {
    // Pure red in HSV: H=0, V=255, S=255 -> raw = 0x00_ff_ff.
    let identity = HueSlot::default();
    let red = decode_hsv_pixel(0x00_ff_ff, &identity);
    assert_eq!((red >> 16) & 0xff, 0xff);
    assert_eq!((red >> 8) & 0xff, 0x00);
    assert_eq!(red & 0xff, 0x00);

    // Shift hue from 0 to ~170 (blue = 240 deg).
    let to_blue = HueSlot {
        mode: 1,
        invert_mask: 0,
        base_hue: 0,
        target_hue: 170,
        target_sat: 0xffff,
        target_val: 0xffff,
    };
    let blue = decode_hsv_pixel(0x00_ff_ff, &to_blue);
    assert!(
        (blue & 0xff) > 240 && ((blue >> 16) & 0xff) < 20,
        "expected blue, got {blue:#08x}"
    );
}

#[test]
fn myth_crc32_matches_uninverted_ieee() {
    // Standard IEEE CRC32("123456789") = 0xcbf43926; without final XOR = !0xcbf43926.
    assert_eq!(myth_crc32(b"123456789"), !0xcbf4_3926u32);
}

#[test]
fn bind_many_merges_candidates_respects_priority_and_skips_invalid() {
    let coll_bytes = synthetic_collection_256(&[(2, 2, &[1, 2, 3, 4]), (2, 2, &[5, 6, 7, 8])]);
    let coll = CollectionTag::from_bytes(&coll_bytes).unwrap();
    let ids = collection_bitmap_identities(&coll_bytes);
    assert_eq!(ids.len(), 2);

    let invalid = DetailCollection::from_bytes(&synthetic_d256_multi(
        0x04,
        1,
        &[SyntheticD256Bitmap {
            orig_crc: ids[0].0,
            orig_dims: ids[0].1,
            width: 1,
            height: 1,
            raw_enc: 3,
            payload: &[9, 9, 9],
        }],
    ))
    .unwrap();
    assert!(!invalid.is_valid_for(&coll));

    let high_prio = DetailCollection::from_bytes(&synthetic_d256_multi(
        0,
        0,
        &[SyntheticD256Bitmap {
            orig_crc: ids[0].0,
            orig_dims: ids[0].1,
            width: 1,
            height: 1,
            raw_enc: 3,
            payload: &[255, 0, 0],
        }],
    ))
    .unwrap();

    let low_prio = DetailCollection::from_bytes(&synthetic_d256_multi(
        0,
        0,
        &[
            SyntheticD256Bitmap {
                orig_crc: ids[0].0,
                orig_dims: ids[0].1,
                width: 1,
                height: 1,
                raw_enc: 3,
                payload: &[0, 255, 0],
            },
            SyntheticD256Bitmap {
                orig_crc: ids[1].0,
                orig_dims: ids[1].1,
                width: 1,
                height: 1,
                raw_enc: 3,
                payload: &[0, 0, 255],
            },
        ],
    ))
    .unwrap();

    let bound =
        BoundDetailCollection::bind_many(&[invalid, high_prio, low_prio], &coll, &coll_bytes)
            .unwrap();
    assert_eq!(bound.matched_count(), 2);
    assert_eq!(
        bound.decode_for_bitmap(0, &[], None).unwrap().rgba,
        vec![255, 0, 0, 255]
    );
    assert_eq!(
        bound.decode_for_bitmap(1, &[], None).unwrap().rgba,
        vec![0, 0, 255, 255]
    );
}

#[test]
fn archive_find_tags_by_subgroup_matches_user_data_fallback_and_overrides() {
    let mk_header = |id: [u8; 4], user_data: u32| GorTagHeader {
        name: String::from_utf8_lossy(&id).into_owned(),
        name_bytes: [0; 32],
        group: FourCC::new(*b"d256"),
        id: FourCC::new(id),
        reserved: 0,
        version: 1,
        unknown_2c: 0,
        flags: 0,
        offset: 0,
        size: 0,
        user_data,
    };
    let jour_u32 = u32::from_be_bytes(*b"jour");
    let other_u32 = u32::from_be_bytes(*b"othr");

    let base = TagArchive::from_tfl_tags(
        "base",
        vec![
            (mk_header(*b"hgm2", jour_u32), vec![1]),
            (mk_header(*b"jour", 0), vec![2]),
            (mk_header(*b"jour", other_u32), vec![3]),
        ],
    );
    let patch = TagArchive::from_tfl_tags(
        "patch",
        vec![
            (mk_header(*b"IDhg", jour_u32), vec![4]),
            (mk_header(*b"hgm2", jour_u32), vec![5]),
        ],
    );
    let merged = base.with_overrides(vec![patch]);

    let matches = merged.find_tags_by_subgroup(FourCC::new(*b"d256"), FourCC::new(*b"jour"));
    let ids: Vec<FourCC> = matches.iter().map(|e| e.tag_id).collect();
    assert_eq!(
        ids,
        vec![
            FourCC::new(*b"IDhg"),
            FourCC::new(*b"hgm2"),
            FourCC::new(*b"jour"),
        ]
    );
    assert_eq!(merged.get_tag_data(matches[1]).unwrap(), vec![5]);
}

#[test]
fn detail_bitmap_ref_scale_and_registration_point() {
    let mut raw = synthetic_d256(81, 9, 3, &[0u8; 81 * 9 * 3]);
    let ro = 0x40;
    raw[ro + 0x50..ro + 0x52].copy_from_slice(&81u16.to_be_bytes());
    raw[ro + 0x52..ro + 0x54].copy_from_slice(&9u16.to_be_bytes());
    raw[ro + 0x58..ro + 0x5a].copy_from_slice(&16i16.to_be_bytes());
    raw[ro + 0x5a..ro + 0x5c].copy_from_slice(&7i16.to_be_bytes());
    raw[ro + 0x5c..ro + 0x5e].copy_from_slice(&43i16.to_be_bytes());
    raw[ro + 0x5e..ro + 0x60].copy_from_slice(&12i16.to_be_bytes());
    raw[ro + 0x60..ro + 0x64].copy_from_slice(&0x0000_6666u32.to_be_bytes());

    let detail = DetailCollection::from_bytes(&raw).unwrap();
    let bref = &detail.bitmaps[0];
    assert_eq!((bref.hd_width, bref.hd_height), (81, 9));
    assert_eq!((bref.orig_reg_x, bref.orig_reg_y), (16, 7));
    assert_eq!((bref.hd_reg_x, bref.hd_reg_y), (43, 12));
    assert_eq!(bref.scale, 0x0000_6666);

    let [rx, ry] = bref.world_size_ratio(32, 8, 81, 9);
    assert!((rx - 32.4 / 32.0).abs() < 1e-3, "rx={rx}");
    assert!((ry - 3.6 / 8.0).abs() < 1e-3, "ry={ry}");

    assert_eq!(bref.hd_registration_point(16, 7, 32, 8, 81, 9), (43, 12));
    assert_eq!(bref.hd_registration_point(18, 5, 32, 8, 81, 9), (48, 7));

    let zero_scale =
        DetailCollection::from_bytes(&synthetic_d256(64, 32, 3, &[0u8; 64 * 32 * 3])).unwrap();
    let zbref = &zero_scale.bitmaps[0];
    assert_eq!(zbref.scale, 0);
    assert_eq!(zbref.world_size_ratio(32, 16, 64, 32), [1.0, 1.0]);
    assert_eq!(zbref.hd_registration_point(10, 5, 32, 16, 64, 32), (20, 10));
}

#[test]
fn detail_collection_rejects_empty_truncated_and_oversized_payloads() {
    for enc in [1u16, 2, 3] {
        let empty = synthetic_d256(4096, 4096, enc, &[]);
        assert!(
            DetailCollection::from_bytes(&empty).is_err(),
            "0-byte payload for encoding {enc} must be rejected"
        );
    }

    let trunc_bgra = synthetic_d256(4, 4, 2, &[0u8; 4 * 4 * 4 - 1]);
    assert!(DetailCollection::from_bytes(&trunc_bgra).is_err());

    let trunc_rgb = synthetic_d256(4, 4, 3, &[0u8; 4 * 4 * 3 - 1]);
    assert!(DetailCollection::from_bytes(&trunc_rgb).is_err());

    let short_comp = synthetic_d256(4096, 4096, 1, &[255]);
    assert!(DetailCollection::from_bytes(&short_comp).is_err());

    let mut comp_payload = vec![0u8; 131_072];
    for pair in comp_payload.as_chunks_mut::<2>().0 {
        pair[0] = 255;
        pair[1] = 0;
    }
    let single_max = synthetic_d256(4096, 4096, 1, &comp_payload);
    assert!(DetailCollection::from_bytes(&single_max).is_ok());

    let bcount = 9usize;
    let mut aliased = vec![0u8; 0x40];
    aliased[0x08..0x0c].copy_from_slice(&(bcount as i32).to_be_bytes());
    aliased[0x0c..0x10].copy_from_slice(&0i32.to_be_bytes());
    aliased[0x10..0x14].copy_from_slice(&((bcount * 0x80) as i32).to_be_bytes());
    let shared_off = (bcount * 0x80) as u32;
    let shared_size = (0x34 + comp_payload.len()) as u32;
    for _ in 0..bcount {
        let mut bref = vec![0u8; 0x80];
        bref[0x40..0x44].copy_from_slice(&shared_off.to_be_bytes());
        bref[0x44..0x48].copy_from_slice(&shared_size.to_be_bytes());
        aliased.extend_from_slice(&bref);
    }
    let mut bm = vec![0u8; 0x34];
    bm[0x00..0x02].copy_from_slice(&4096i16.to_be_bytes());
    bm[0x02..0x04].copy_from_slice(&4096i16.to_be_bytes());
    bm[0x06..0x08].copy_from_slice(&0x4020u16.to_be_bytes());
    bm[0x10..0x12].copy_from_slice(&1u16.to_be_bytes());
    aliased.extend_from_slice(&bm);
    aliased.extend_from_slice(&comp_payload);

    assert!(
        DetailCollection::from_bytes(&aliased).is_err(),
        "aliased bitmaps exceeding total pixel budget must be rejected"
    );
}
