use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use mandrake_common::FourCC;
use mandrake_tag::archive_writer::{MonolithTag, write_monolith};
use mandrake_tag::header::{SBMonoHeader, SBTagHeader, encode_c_string};
use mandrake_tag::m3::{
    GlliTag, GrspSlot, GrspTag, LoliTag, M3_TERRAIN_TILE_INNER, M3_TERRAIN_TILE_SIZE, M3AmsoTag,
    M3EditableMesh, M3JpegTag, M3MediTag, M3MeshTag, M3TempTag, M3TextTag, M3WindTag, TxstFormat,
    TxstStack, TxstTag, TxstTexture, build_m3_entry_tags_from_tags, build_m3_plugin,
    collapse_terrain_detail, collect_m3_dependencies, m3_crc32, m3_entry_tag_display_name,
    m3_installed_plugins, m3_local_archive, open_m3_tags_with_plugins, read_loose_m3_tag,
    save_loose_m3_tag, slice_colormap_to_txst, write_loose_m3_tag,
};
use mandrake_tag::map_action::{MapActionParameter, MapActionRecord};
use mandrake_tag::mesh::{MarkerEntry, MarkerPaletteEntry};
use mandrake_tag::{StringListTag, TagArchive};

#[path = "../../mandrake-common/tests/support/require_data.rs"]
mod test_data;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "mandrake_m3_writers_{label}_{}_{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("tags")).expect("create tags dir");
        fs::create_dir_all(path.join("plugins")).expect("create plugins dir");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_tag_header(group: &[u8; 4], id: &[u8; 4], name: &str, version: i16) -> SBTagHeader {
    SBTagHeader {
        identifier: 0,
        flags: 0,
        tag_type_idx: 3,
        name: encode_c_string(name),
        tag_type: FourCC(*group),
        tag_id: FourCC(*id),
        tag_data_offset: 0,
        tag_data_size: 0,
        user_data: 0,
        version,
        destination: 0,
        owner_index: -1,
        signature: SBTagHeader::SIGNATURE,
    }
}

fn fc(bytes: &[u8; 4]) -> FourCC {
    FourCC(*bytes)
}

#[test]
fn jpeg_and_txst_encoding_round_trip_rgb_rgba_luma() {
    let w = 32u16;
    let h = 24u16;
    let mut rgb = Vec::with_capacity(usize::from(w) * usize::from(h) * 3);
    let mut rgba = Vec::with_capacity(usize::from(w) * usize::from(h) * 4);
    let mut luma = Vec::with_capacity(usize::from(w) * usize::from(h));
    for y in 0..h {
        for x in 0..w {
            let r = if x < w / 2 { 220u8 } else { 40u8 };
            let g = if y < h / 2 { 180u8 } else { 50u8 };
            let b = 128u8;
            let a = if (x + y) % 16 < 8 { 240u8 } else { 30u8 };
            rgb.extend_from_slice(&[r, g, b]);
            rgba.extend_from_slice(&[r, g, b, a]);
            luma.push(a);
        }
    }

    let tex_rgb = TxstTexture::encode_jpeg_rgb(w, h, &rgb, 95).expect("encode rgb");
    assert_eq!(tex_rgb.format, TxstFormat::JpegRgb);
    let dec_rgb = tex_rgb.decode_rgba().expect("decode rgb");
    assert_eq!(dec_rgb.len(), usize::from(w) * usize::from(h) * 4);
    assert!(dec_rgb[0] > 180 && dec_rgb[1] > 140 && dec_rgb[3] == 255);

    let tex_rgba = TxstTexture::encode_jpeg_rgba(w, h, &rgba, 95).expect("encode rgba");
    assert_eq!(tex_rgba.format, TxstFormat::JpegRgba);
    let dec_rgba = tex_rgba.decode_rgba().expect("decode rgba");
    assert_eq!(dec_rgba.len(), rgba.len());
    assert!(dec_rgba[0] > 180 && dec_rgba[3] > 180);

    let tex_luma = TxstTexture::encode_jpeg_luma(w, h, &luma, 95).expect("encode luma");
    assert_eq!(tex_luma.format, TxstFormat::Jpeg8);
    let dec_luma = tex_luma.decode_luma().expect("decode luma");
    assert_eq!(dec_luma.len(), luma.len());
    assert!(dec_luma[0] > 180);

    let txst = TxstTag {
        stacks: vec![
            TxstStack {
                flags: 1,
                textures: vec![tex_rgb, tex_luma],
            },
            TxstStack {
                flags: 0,
                textures: vec![tex_rgba],
            },
        ],
    };
    let bytes = txst.to_bytes().expect("txst to_bytes");
    let reparsed = TxstTag::from_bytes(&bytes).expect("txst reparse");
    assert_eq!(reparsed, txst);

    let jpg = M3JpegTag::encode_rgb(w, h, &rgb, 90).expect("jpeg encode");
    let jpg_bytes = jpg.to_bytes();
    let jpg2 = M3JpegTag::from_bytes(&jpg_bytes).expect("jpeg reparse");
    assert_eq!(jpg2.dimensions().expect("dims"), (w, h));
    assert_eq!(jpg2, jpg);
}

#[test]
fn slice_colormap_to_txst_matches_m3_tile_orientation_and_overlap() {
    let submesh_w = 2u16;
    let submesh_h = 2u16;
    let tiles_x = usize::from(submesh_w) * 2;
    let tiles_y = usize::from(submesh_h) * 2;
    let w = (tiles_x * M3_TERRAIN_TILE_INNER) as u32;
    let h = (tiles_y * M3_TERRAIN_TILE_INNER) as u32;

    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    for y in 0..h as usize {
        for x in 0..w as usize {
            let color = match (x < (w as usize) / 2, y < (h as usize) / 2) {
                (true, true) => [220, 30, 30, 255],
                (false, true) => [30, 220, 30, 255],
                (true, false) => [30, 30, 220, 255],
                (false, false) => [220, 220, 30, 255],
            };
            let idx = (y * (w as usize) + x) * 4;
            rgba[idx..idx + 4].copy_from_slice(&color);
        }
    }

    let txst = slice_colormap_to_txst(&rgba, w, h, submesh_w, submesh_h, 95)
        .expect("slice 504x504 colormap");
    assert_eq!(txst.stacks.len(), tiles_x * tiles_y);

    let out_w = tiles_x * M3_TERRAIN_TILE_SIZE;
    let out_h = tiles_y * M3_TERRAIN_TILE_SIZE;
    let mut stitched = vec![0u8; out_w * out_h * 4];
    for ty in 0..tiles_y {
        for tx in 0..tiles_x {
            let stack_idx = ty * tiles_x + (tiles_x - 1 - tx);
            let tex = &txst.stacks[stack_idx].textures[0];
            assert_eq!(tex.width, M3_TERRAIN_TILE_SIZE as u16);
            assert_eq!(tex.height, M3_TERRAIN_TILE_SIZE as u16);
            let tile_px = tex.decode_rgba().expect("decode tile");
            for y in 0..M3_TERRAIN_TILE_SIZE {
                for x in 0..M3_TERRAIN_TILE_SIZE {
                    let src = (y * M3_TERRAIN_TILE_SIZE + x) * 4;
                    let dst = ((ty * M3_TERRAIN_TILE_SIZE + y) * out_w
                        + tx * M3_TERRAIN_TILE_SIZE
                        + (M3_TERRAIN_TILE_SIZE - 1 - x))
                        * 4;
                    stitched[dst..dst + 4].copy_from_slice(&tile_px[src..src + 4]);
                }
            }
        }
    }

    let sample = |x: usize, y: usize| -> [u8; 3] {
        let i = (y * out_w + x) * 4;
        [stitched[i], stitched[i + 1], stitched[i + 2]]
    };

    let tl = sample(64, 64);
    let tr = sample(out_w - 64, 64);
    let bl = sample(64, out_h - 64);
    let br = sample(out_w - 64, out_h - 64);
    assert!(tl[0] > 180 && tl[1] < 70 && tl[2] < 70, "top-left={tl:?}");
    assert!(tr[0] < 70 && tr[1] > 180 && tr[2] < 70, "top-right={tr:?}");
    assert!(
        bl[0] < 70 && bl[1] < 70 && bl[2] > 180,
        "bottom-left={bl:?}"
    );
    assert!(
        br[0] > 180 && br[1] > 180 && br[2] < 70,
        "bottom-right={br:?}"
    );

    // 1px overlap seam: right edge of tile (1, 0) crosses into the green right half.
    let seam_r = sample(2 * M3_TERRAIN_TILE_SIZE - 1, 64);
    assert!(
        seam_r[1] > 140,
        "expected 1px overlap into right half, got {seam_r:?}"
    );

    // Arbitrary dimensions and 256px/submesh dimensions also slice cleanly.
    let small_rgba = vec![100u8; 64 * 64 * 4];
    let resampled = slice_colormap_to_txst(&small_rgba, 64, 64, 1, 1, 85).expect("slice 64x64");
    assert_eq!(resampled.stacks.len(), 4);
    assert!(slice_colormap_to_txst(&small_rgba, 64, 64, 0, 1, 85).is_err());
    assert!(slice_colormap_to_txst(&small_rgba, 64, 64, 17, 1, 85).is_err());
}

#[test]
fn collapse_terrain_detail_blends_masked_areas_and_strips_masks() {
    let base_rgb = vec![200u8; 16 * 16 * 3];
    let mut mask = vec![0u8; 16 * 16];
    for y in 0..16 {
        for x in 0..8 {
            mask[y * 16 + x] = 255;
        }
    }
    let terrain = TxstTag {
        stacks: vec![TxstStack {
            flags: 0,
            textures: vec![
                TxstTexture {
                    format: TxstFormat::RawRgb24,
                    flags: 0,
                    width: 16,
                    height: 16,
                    metadata: [0; 3],
                    data: base_rgb,
                },
                TxstTexture {
                    format: TxstFormat::Raw8,
                    flags: 0x0100,
                    width: 16,
                    height: 16,
                    metadata: [0; 3],
                    data: mask,
                },
            ],
        }],
    };
    let detail = TxstTag {
        stacks: vec![TxstStack {
            flags: 0,
            textures: vec![TxstTexture {
                format: TxstFormat::RawRgb24,
                flags: 0,
                width: 16,
                height: 16,
                metadata: [0; 3],
                data: vec![128u8; 16 * 16 * 3],
            }],
        }],
    };

    let collapsed = collapse_terrain_detail(&terrain, &detail, 95).expect("collapse detail");
    assert_eq!(collapsed.stacks.len(), 1);
    assert_eq!(collapsed.stacks[0].textures.len(), 1);
    let rgba = collapsed.stacks[0].textures[0]
        .decode_rgba()
        .expect("decode collapsed");
    // Left side (masked with 255, detail=128 -> ~50% darken) should be ~100; right side ~200.
    let left_r = rgba[(8 * 16 + 2) * 4];
    let right_r = rgba[(8 * 16 + 13) * 4];
    assert!((80..=120).contains(&left_r), "left_r={left_r}");
    assert!((185..=215).contains(&right_r), "right_r={right_r}");
}

#[test]
fn new_flat_mesh_and_map_actions_round_trip() {
    assert!(M3EditableMesh::new_flat(0, 1).is_err());
    assert!(M3EditableMesh::new_flat(1, 17).is_err());

    let mut mesh = M3EditableMesh::new_flat(2, 1).expect("new flat 2x1");
    assert_eq!(mesh.mesh.cell_width, 64);
    assert_eq!(mesh.mesh.cell_height, 32);
    assert_eq!(mesh.mesh.cells.len(), 64 * 32);
    assert_eq!(mesh.mesh.cells[0].flags, 0x0066);
    assert_eq!(mesh.mesh.cells[0].model_index, -1);
    assert_eq!(mesh.header.starting_locations, 2);
    assert_eq!(mesh.header.edge_margins, [32, 32, 32, 32]);

    mesh.header.terrain_txst = Some(fc(b"cmap"));
    mesh.header.global_lighting_tag = Some(fc(b"glli"));
    mesh.header.string_list_tag = Some(fc(b"desc"));
    mesh.mesh.cells[10].physical_height = 512;
    mesh.mesh.cells[10].media_height = 256;
    mesh.mesh.palettes.push(MarkerPaletteEntry {
        marker_type: MarkerPaletteEntry::TYPE_UNIT,
        flags: 3,
        tag_id: fc(b"warr"),
        user_data: [0; 24],
    });
    mesh.mesh.markers.push(MarkerEntry {
        flags: 1,
        marker_type: MarkerPaletteEntry::TYPE_UNIT,
        palette_index: 0,
        marker_id: 1000,
        difficulty_flags: 2,
        x: 4096,
        y: 8192,
        z: 512,
        yaw: 0,
        pitch: 0,
        roll: 0,
        type_data: [0; 32],
    });
    mesh.set_marker_orientation(0, 1234, -456, 789);
    mesh.set_marker_height(0, -120);

    mesh.map_actions.actions.push(MapActionRecord {
        identifier: 42,
        kind: 2,
        tag: u32::from_be_bytes(*b"mact"),
        flags: 7,
        delay: 30,
        delay_range: 15,
        field_1c: 9,
        time: 100,
        param_offset: 0,
        param_size: 0,
        parameters: vec![
            MapActionParameter {
                kind: 0,
                count: 3,
                name: fc(b"flag"),
                values: vec![1, 0, 1],
            },
            MapActionParameter {
                kind: 21,
                count: 2,
                name: fc(b"scid"),
                values: vec![12, -3],
            },
            MapActionParameter {
                kind: 22,
                count: 1,
                name: fc(b"scen"),
                values: vec![i32::from_be_bytes(*b"tree")],
            },
            MapActionParameter {
                kind: 13,
                count: 1,
                name: fc(b"pt2d"),
                values: vec![1024, 2048],
            },
            MapActionParameter {
                kind: 18,
                count: 1,
                name: fc(b"pt3d"),
                values: vec![100, 200, 300],
            },
            MapActionParameter {
                kind: 14,
                count: 1,
                name: fc(b"rect"),
                values: vec![1, 2, 3, 4],
            },
        ],
    });

    let bytes = mesh.to_bytes().expect("mesh to_bytes");
    let reparsed = M3EditableMesh::from_bytes(&bytes).expect("mesh reparse");
    assert_eq!(reparsed.header, mesh.header);
    assert_eq!(reparsed.mesh.cells, mesh.mesh.cells);
    assert_eq!(reparsed.mesh.palettes, mesh.mesh.palettes);
    assert_eq!(reparsed.mesh.markers, mesh.mesh.markers);
    assert_eq!(reparsed.marker_roll(0), Some(789));
    assert_eq!(reparsed.marker_height(0), -120);
    assert_eq!(reparsed.map_actions.actions.len(), 1);
    assert_eq!(
        reparsed.map_actions.actions[0].parameters,
        mesh.map_actions.actions[0].parameters
    );

    let direct_tag = M3MeshTag::from_bytes(&bytes).expect("parse M3MeshTag");
    let direct_bytes = direct_tag.to_bytes().expect("M3MeshTag to_bytes");
    let direct_reparsed = M3MeshTag::from_bytes(&direct_bytes).expect("reparse M3MeshTag");
    assert_eq!(direct_reparsed.header, direct_tag.header);
    assert_eq!(direct_reparsed.mesh.cells, direct_tag.mesh.cells);
    assert_eq!(direct_reparsed.mesh.palettes, direct_tag.mesh.palettes);
    assert_eq!(direct_reparsed.mesh.markers, direct_tag.mesh.markers);
}

#[test]
fn env_tags_preserve_raw_bytes_while_patching_edited_fields() {
    let mut raw_medi = [0x5au8; M3MediTag::SIZE];
    raw_medi[0x00..0x04].copy_from_slice(&1u32.to_be_bytes());
    let mut medi = M3MediTag::from_bytes(&raw_medi).expect("parse medi");
    medi.texture_stack = Some(fc(b"watr"));
    medi.reflection_transparency = 0x4321;
    medi.tex_layers[2].base_speed = [12, -34];
    let medi_bytes = medi.to_bytes();
    assert_eq!(medi_bytes[0x08], 0x5a);
    assert_eq!(medi_bytes[0xf0], 0x5a);
    let medi2 = M3MediTag::from_bytes(&medi_bytes).expect("reparse medi");
    assert_eq!(medi2.texture_stack, Some(fc(b"watr")));
    assert_eq!(medi2.reflection_transparency, 0x4321);
    assert_eq!(medi2.tex_layers[2].base_speed, [12, -34]);

    let raw_amso = [0x3cu8; M3AmsoTag::SIZE];
    let mut amso = M3AmsoTag::from_bytes(&raw_amso).expect("parse amso");
    amso.inner_radius = 256;
    amso.sound_tags[0] = Some(fc(b"snd0"));
    amso.sound_tags[1] = None;
    let amso_bytes = amso.to_bytes();
    assert_eq!(amso_bytes[0x30], 0x3c);
    let amso2 = M3AmsoTag::from_bytes(&amso_bytes).expect("reparse amso");
    assert_eq!(amso2.inner_radius, 256);
    assert_eq!(amso2.sound_tags[0], Some(fc(b"snd0")));
    assert_eq!(amso2.sound_tags[1], None);

    let raw_wind = [0x7eu8; M3WindTag::SIZE];
    let mut wind = M3WindTag::from_bytes(&raw_wind).expect("parse wind");
    wind.maximum_adjustment_per_tick = 12345;
    wind.velocity_delta = [10, -20, 30];
    let wind_bytes = wind.to_bytes();
    assert_eq!(wind_bytes[0x60], 0x7e);
    let wind2 = M3WindTag::from_bytes(&wind_bytes).expect("reparse wind");
    assert_eq!(wind2.maximum_adjustment_per_tick, 12345);
    assert_eq!(wind2.velocity_delta, [10, -20, 30]);
}

#[test]
fn loose_tag_writer_round_trips_through_local_archive() {
    let tmp = TempDir::new("loose");
    let header = make_tag_header(b"text", b"t001", "custom briefing", 1);
    let text_tag = M3TextTag {
        text: "Line one\nLine two — Mac Roman".to_string(),
    };
    let payload = text_tag.to_bytes();

    let raw = write_loose_m3_tag(&header, &payload).expect("write loose bytes");
    let (parsed_hdr, parsed_payload) = read_loose_m3_tag(&raw).expect("read loose bytes");
    assert_eq!(parsed_hdr.tag_data_offset, SBTagHeader::SIZE as i32);
    assert_eq!(parsed_hdr.tag_data_size, payload.len() as i32);
    assert_eq!(parsed_payload, payload);

    let saved_path = save_loose_m3_tag(&tmp.0, &header, &payload).expect("save loose tag");
    assert!(saved_path.starts_with(tmp.0.join("local").join("text")));

    let local = m3_local_archive(&tmp.0).expect("open local archive");
    assert_eq!(local.tag_count(), 1);
    let entry = local
        .find_tag_by_id(fc(b"text"), fc(b"t001"))
        .expect("find loose tag");
    let round_tripped = M3TextTag::from_bytes(&local.get_tag_data(entry).expect("read data"));
    assert_eq!(round_tripped, text_tag);
}

#[test]
fn synthetic_plugin_end_to_end_round_trips_and_collects_dependencies() {
    let tmp = TempDir::new("e2e_plugin");

    // Create minimal base tags/small.tag so open_m3_tags_with_plugins detects the data dir.
    let base_hdr = SBMonoHeader {
        r#type: 3,
        version: 0,
        name: encode_c_string("small"),
        description: [0; 64],
        entry_tag_count: 0,
        tag_list_count: 0,
        checksum: [0; 4],
        flags: 0,
        size: 0,
        header_checksum: [0; 4],
        padding: [0; 4],
        signature: SBMonoHeader::SIG_DNG2,
    };
    let base_tag = MonolithTag {
        header: make_tag_header(b"text", b"base", "base text", 1),
        data: b"base".to_vec(),
    };
    let base_bytes = write_monolith(&base_hdr, &[], &[base_tag]).expect("write base");
    fs::write(tmp.0.join("tags/small.tag"), base_bytes).expect("write small.tag");

    // Author a complete synthetic Myth III map plugin.
    let mut mesh = M3EditableMesh::new_flat(2, 2).expect("new flat 2x2");
    mesh.header.terrain_txst = Some(fc(b"m00t"));
    mesh.header.global_lighting_tag = Some(fc(b"m00g"));
    mesh.header.string_list_tag = Some(fc(b"m00s"));
    mesh.header.media_tag = Some(fc(b"m00w"));
    mesh.header.ground_sprites_tag = Some(fc(b"m00r"));
    mesh.header.ambient_sound_tag = Some(fc(b"m00a"));
    mesh.header.wind_tag = Some(fc(b"m00n"));
    mesh.header.journal_text_tag = Some(fc(b"m00j"));
    mesh.header.victory_jpeg = Some(fc(b"m00v"));
    mesh.header.starting_locations = 4;

    let colormap = vec![96u8; 504 * 504 * 4];
    let txst = slice_colormap_to_txst(&colormap, 504, 504, 2, 2, 85).expect("slice colormap");
    let glli = GlliTag {
        colors: [
            [40000, 38000, 35000, 0],
            [12000, 14000, 16000, 0],
            [10000, 10000, 12000, 0],
            [8000, 8000, 9000, 0],
        ],
        vectors: [1000, 2000, 3000, -1000, 1500, -2000],
        extension: Some(0),
    };
    let loli = LoliTag {
        flags: 1,
        words: [500; 22],
        extension: Some([1, 2, 3]),
    };
    let mut grsp_slot0 = GrspSlot {
        sprite_or_model_tag: None,
        density: 120,
        mask_filename: "grass_mask.jpg".to_string(),
        mask_jfif: Vec::new(),
    };
    grsp_slot0
        .set_density_mask_luma(16, 16, &vec![200u8; 16 * 16], 90)
        .expect("encode grsp mask");
    let empty_slot = GrspSlot {
        sprite_or_model_tag: None,
        density: 0,
        mask_filename: String::new(),
        mask_jfif: Vec::new(),
    };
    let grsp = GrspTag {
        slots: [
            grsp_slot0,
            empty_slot.clone(),
            empty_slot.clone(),
            empty_slot,
        ],
    };
    let medi = M3MediTag {
        reflection_transparency: 32768,
        ..Default::default()
    };
    let amso = M3AmsoTag {
        inner_radius: 512,
        ..Default::default()
    };
    let wind = M3WindTag {
        velocity_lower_bound: [100, -50, 0],
        ..Default::default()
    };
    let stli = StringListTag {
        strings: vec![
            "Synthetic Ballistic Arena".to_string(),
            "Custom map rules".to_string(),
        ],
    };
    let journal = M3TextTag {
        text: "Opening journal entry\nSecond paragraph".to_string(),
    };
    let temp = M3TempTag {
        text: "Template line 1\nTemplate line 2".to_string(),
    };
    let vpic = M3JpegTag::encode_rgb(16, 16, &vec![180u8; 16 * 16 * 3], 90).expect("encode jpeg");

    let tags = vec![
        MonolithTag {
            header: make_tag_header(b"mesh", b"m001", "99 synthetic arena", 11),
            data: mesh.to_bytes().expect("mesh bytes"),
        },
        MonolithTag {
            header: make_tag_header(b"txst", b"m00t", "arena colormap", 1),
            data: txst.to_bytes().expect("txst bytes"),
        },
        MonolithTag {
            header: make_tag_header(b"glli", b"m00g", "arena lighting", 1),
            data: glli.to_bytes(),
        },
        MonolithTag {
            header: make_tag_header(b"loli", b"m00l", "torch light", 1),
            data: loli.to_bytes(),
        },
        MonolithTag {
            header: make_tag_header(b"grsp", b"m00r", "arena grass", 1),
            data: grsp.to_bytes().expect("grsp bytes"),
        },
        MonolithTag {
            header: make_tag_header(b"medi", b"m00w", "arena water", 1),
            data: medi.to_bytes(),
        },
        MonolithTag {
            header: make_tag_header(b"amso", b"m00a", "arena wind amb", 1),
            data: amso.to_bytes(),
        },
        MonolithTag {
            header: make_tag_header(b"wind", b"m00n", "arena wind", 1),
            data: wind.to_bytes(),
        },
        MonolithTag {
            header: make_tag_header(b"stli", b"m00s", "arena name", 1),
            data: stli.to_bytes(),
        },
        MonolithTag {
            header: make_tag_header(b"text", b"m00j", "arena journal", 1),
            data: journal.to_bytes(),
        },
        MonolithTag {
            header: make_tag_header(b"temp", b"m00p", "arena template", 1),
            data: temp.to_bytes(),
        },
        MonolithTag {
            header: make_tag_header(b"jpeg", b"m00v", "arena victory", 1),
            data: vpic.to_bytes(),
        },
    ];

    let entry_tags = build_m3_entry_tags_from_tags(&tags);
    assert_eq!(entry_tags.len(), 1);
    assert_eq!(entry_tags[0].tag_id, fc(b"m001"));
    assert_eq!(
        m3_entry_tag_display_name(&entry_tags[0]),
        "Synthetic Ballistic Arena"
    );

    let plugin_bytes = build_m3_plugin(
        "Synthetic Arena",
        "https://example.invalid/arena",
        &tags,
        &entry_tags,
    )
    .expect("build plugin");

    // Verify plugin header & CRC-32 checksums.
    let parsed_plugin = TagArchive::from_bytes(plugin_bytes.clone()).expect("parse plugin");
    let ph = parsed_plugin.header();
    assert_eq!(ph.r#type, 1);
    assert_eq!(ph.signature, SBMonoHeader::SIG_DNG2);
    let data_start = SBMonoHeader::SIZE
        + usize::from(ph.entry_tag_count) * 112
        + usize::from(ph.tag_list_count) * 64;
    assert_eq!(
        ph.checksum,
        m3_crc32(&plugin_bytes[data_start..]).to_be_bytes()
    );
    let mut hdr_copy = plugin_bytes[..SBMonoHeader::SIZE].to_vec();
    hdr_copy[116..120].fill(0);
    assert_eq!(ph.header_checksum, m3_crc32(&hdr_copy).to_be_bytes());

    let plugin_path = tmp.0.join("plugins/test.tag");
    fs::write(&plugin_path, &plugin_bytes).expect("write test.tag");

    let discovered = m3_installed_plugins(&tmp.0);
    assert_eq!(discovered.len(), 1);
    assert_eq!(discovered[0].file_name, "test.tag");
    assert_eq!(discovered[0].entry_tags.len(), 1);
    assert_eq!(
        m3_entry_tag_display_name(&discovered[0].entry_tags[0]),
        "Synthetic Ballistic Arena"
    );

    let archive = open_m3_tags_with_plugins(&tmp.0, &["test"], false).expect("open with plugin");
    let mesh_entry = archive
        .find_tag_by_id(fc(b"mesh"), fc(b"m001"))
        .expect("mesh present");
    let reopened_mesh =
        M3MeshTag::from_bytes(&archive.get_tag_data(mesh_entry).unwrap()).expect("parse mesh");
    assert_eq!(reopened_mesh.header, mesh.header);

    let txst_entry = archive
        .find_tag_by_id(fc(b"txst"), fc(b"m00t"))
        .expect("txst present");
    let reopened_txst =
        TxstTag::from_bytes(&archive.get_tag_data(txst_entry).unwrap()).expect("parse txst");
    assert_eq!(reopened_txst.stacks.len(), 16);

    let glli_entry = archive
        .find_tag_by_id(fc(b"glli"), fc(b"m00g"))
        .expect("glli present");
    assert_eq!(
        GlliTag::from_bytes(&archive.get_tag_data(glli_entry).unwrap()).unwrap(),
        glli
    );

    let stli_entry = archive
        .find_tag_by_id(fc(b"stli"), fc(b"m00s"))
        .expect("stli present");
    assert_eq!(
        StringListTag::from_bytes(&archive.get_tag_data(stli_entry).unwrap()).unwrap(),
        stli
    );

    let grsp_entry = archive
        .find_tag_by_id(fc(b"grsp"), fc(b"m00r"))
        .expect("grsp present");
    assert_eq!(
        GrspTag::from_bytes(&archive.get_tag_data(grsp_entry).unwrap()).unwrap(),
        grsp
    );

    let deps: HashSet<(FourCC, FourCC)> =
        collect_m3_dependencies(&archive, &[(fc(b"mesh"), fc(b"m001"))])
            .into_iter()
            .collect();
    for expected in [
        (b"mesh", b"m001"),
        (b"txst", b"m00t"),
        (b"glli", b"m00g"),
        (b"grsp", b"m00r"),
        (b"medi", b"m00w"),
        (b"amso", b"m00a"),
        (b"wind", b"m00n"),
        (b"stli", b"m00s"),
        (b"text", b"m00j"),
        (b"jpeg", b"m00v"),
    ] {
        assert!(
            deps.contains(&(fc(expected.0), fc(expected.1))),
            "missing dependency {:?}/{:?}",
            std::str::from_utf8(expected.0),
            std::str::from_utf8(expected.1)
        );
    }
}
