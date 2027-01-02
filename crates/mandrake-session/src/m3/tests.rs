use std::path::{Path, PathBuf};
use std::sync::Arc;

use mandrake_common::{FourCC, game_options};
use mandrake_net::m3::M3_HOST_OBSERVER;
use mandrake_rec::m3::M3RecordingHeader;
use mandrake_tag::TagArchive;
use mandrake_tag::m3::M3MeshHeader;

use crate::films::{FilmGame, FilmPlugin};
use crate::text::Text;

use super::prefs::{PREFS_DATA_OFFSET_AT, PREFS_DEFAULT_DIFFICULTY, PREFS_GROUP_AT, PREFS_HEADER};
use super::*;

#[test]
fn preferences_parse_valid_and_malformed_inputs() {
    let mut f = vec![0u8; PREFS_HEADER + 0x40];
    f[PREFS_GROUP_AT..PREFS_GROUP_AT + 8].copy_from_slice(b"prefgame");
    f[PREFS_DATA_OFFSET_AT..PREFS_DATA_OFFSET_AT + 4]
        .copy_from_slice(&(PREFS_HEADER as u32).to_be_bytes());
    f[0x3c..0x40].copy_from_slice(b"mth2");
    let body = &mut f[PREFS_HEADER..];
    body[0..4].copy_from_slice(&0x013eu32.to_be_bytes());
    body[4..6].copy_from_slice(&3i16.to_be_bytes());
    body[6..8].copy_from_slice(&2u16.to_be_bytes());
    body[8..12].copy_from_slice(b"01yu");
    body[12..16].copy_from_slice(b"02ci");

    let prefs = M3Prefs::from_file(&f);
    assert_eq!(prefs.flags, 0x013e);
    assert_eq!(prefs.difficulty, 3);
    assert_eq!(prefs.visited, [FourCC(*b"01yu"), FourCC(*b"02ci")]);
    assert!(prefs.visited(FourCC(*b"01yu")));
    assert!(!prefs.visited(FourCC(*b"03co")));

    assert_eq!(M3Prefs::from_file(&[]), M3Prefs::default());
    assert_eq!(M3Prefs::from_file(&[0u8; 80]), M3Prefs::default());
}

#[test]
fn preferences_clamp_invalid_difficulty_and_skip_sentinel_entries() {
    let mut f = vec![0u8; PREFS_HEADER + 32];
    f[PREFS_GROUP_AT..PREFS_GROUP_AT + 8].copy_from_slice(b"prefgame");
    let body = &mut f[PREFS_HEADER..];
    body[4..6].copy_from_slice(&99i16.to_be_bytes());
    body[6..8].copy_from_slice(&4u16.to_be_bytes());
    body[8..12].copy_from_slice(b"01yu");
    body[12..16].copy_from_slice(&[0xff; 4]);
    body[16..20].copy_from_slice(&[0x00; 4]);
    body[20..24].copy_from_slice(b"01yu");

    let prefs = M3Prefs::from_file(&f);
    assert_eq!(prefs.difficulty, PREFS_DEFAULT_DIFFICULTY);
    assert_eq!(prefs.visited, [FourCC(*b"01yu")]);
}

#[test]
fn level_header_reads_campaign_fields() {
    let mut d = vec![0xffu8; M3MeshHeader::HEADER_SIZE];
    d[0x4c..0x50].copy_from_slice(&(LEVEL_SOLO | LEVEL_LISTED).to_be_bytes());
    d[0x54..0x58].copy_from_slice(&4i32.to_be_bytes());
    d[0x8c..0x90].copy_from_slice(b"01do");
    d[0x9c..0xa0].copy_from_slice(b"02ci");
    d[0x1ec..0x1f0].copy_from_slice(b"01hj");
    d[0x210..0x214].copy_from_slice(b"LP01");
    d[0x224..0x228].copy_from_slice(&3u32.to_be_bytes());
    d[0x228..0x22c].copy_from_slice(b"l0sj");
    d[0x22c..0x230].copy_from_slice(b"l0fj");
    d[0x230..0x234].copy_from_slice(b"01sv");
    d[0x234..0x238].copy_from_slice(b"01fa");
    d[0x238..0x23c].copy_from_slice(b"01ss");
    d[0x23c..0x240].copy_from_slice(b"01ff");

    let h = M3LevelHeader::from_mesh(&d).unwrap();
    assert_eq!(h.flags, LEVEL_SOLO | LEVEL_LISTED);
    assert_eq!(h.starting_locations, 4);
    assert_eq!(h.string_list_tag, Some(FourCC(*b"01do")));
    assert_eq!(h.next_mesh, Some(FourCC(*b"02ci")));
    assert_eq!(h.hints_stli, Some(FourCC(*b"01hj")));
    assert_eq!(h.level_picture_256, Some(FourCC(*b"LP01")));
    assert_eq!(h.campaign_flags, 3);
    assert_eq!(h.victory_jpeg, Some(FourCC(*b"l0sj")));
    assert_eq!(h.defeat_jpeg, Some(FourCC(*b"l0fj")));
    assert_eq!(h.victory_text, Some(FourCC(*b"01sv")));
    assert_eq!(h.defeat_text, Some(FourCC(*b"01fa")));
    assert_eq!(h.victory_audio, Some(FourCC(*b"01ss")));
    assert_eq!(h.defeat_audio, Some(FourCC(*b"01ff")));

    assert!(M3LevelHeader::from_mesh(&d[..0x100]).is_none());
}

fn minimal_m3_header_bytes(tag_type: FourCC, name: &str, mesh: FourCC) -> Vec<u8> {
    let thumb_size = 320 * 240 * 4 + 4;
    let commands_offset = M3RecordingHeader::FIXED_HEADER_SIZE + thumb_size;
    let mut file = vec![0u8; M3RecordingHeader::TAG_HEADER_SIZE + commands_offset];
    let name_bytes = name.as_bytes();
    let copy_len = name_bytes.len().min(31);
    file[4..4 + copy_len].copy_from_slice(&name_bytes[..copy_len]);
    file[36..40].copy_from_slice(&tag_type.0);
    file[40..44].copy_from_slice(b"test");
    file[44..48].copy_from_slice(&(M3RecordingHeader::TAG_HEADER_SIZE as u32).to_be_bytes());
    file[60..64].copy_from_slice(&M3RecordingHeader::SIGNATURE.0);

    let hdr = &mut file[M3RecordingHeader::TAG_HEADER_SIZE..];
    hdr[0..2].copy_from_slice(&3u16.to_be_bytes());
    hdr[0x04..0x08].copy_from_slice(&(commands_offset as u32).to_be_bytes());
    hdr[0x0c..0x10].copy_from_slice(&(M3RecordingHeader::FIXED_HEADER_SIZE as u32).to_be_bytes());
    hdr[0x10..0x14].copy_from_slice(&(thumb_size as u32).to_be_bytes());
    hdr[0x30..0x34].copy_from_slice(&mesh.0);
    file
}

#[test]
fn has_films_and_has_saves_use_header_only_scan_and_csstrcmp_order() {
    let root = std::env::temp_dir().join(format!("mandrake_m3_header_scan_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let films = root.join("our_films");
    let saves = root.join("our_saves");
    let install = root.join("install");
    std::fs::create_dir_all(&films).unwrap();
    std::fs::create_dir_all(&saves).unwrap();
    std::fs::create_dir_all(&install).unwrap();

    let archive = TagArchive::from_tfl_tags("empty", Vec::new());
    let game = M3Game::with(
        &install,
        archive,
        M3Prefs::default(),
        Some(films.clone()),
        Some(saves.clone()),
    );

    std::fs::write(films.join("garbage"), b"not a film").unwrap();
    std::fs::write(
        films.join("ignored.tmp"),
        minimal_m3_header_bytes(M3RecordingHeader::TAG_TYPE, "Temp", FourCC(*b"01yu")),
    )
    .unwrap();
    assert!(!game.has_films());
    assert!(!game.has_saves());

    // Zeroed thumbnail dimensions (0x0) would fail full thumbnail decode,
    // confirming has_films() and scan_m3_films() skip thumbnail reads.
    std::fs::write(
        films.join("film10"),
        minimal_m3_header_bytes(M3RecordingHeader::TAG_TYPE, "Ten", FourCC(*b"01yu")),
    )
    .unwrap();
    std::fs::write(
        films.join("film2"),
        minimal_m3_header_bytes(M3RecordingHeader::TAG_TYPE, "Two", FourCC(*b"02ci")),
    )
    .unwrap();
    assert!(game.has_films());
    assert!(!game.has_saves());

    let folder = game.film_folder();
    assert_eq!(
        folder.file_names,
        vec![b"film2".to_vec(), b"film10".to_vec()]
    );

    std::fs::write(
        saves.join("save1"),
        minimal_m3_header_bytes(M3RecordingHeader::SAVE_TAG_TYPE, "Save 1", FourCC(*b"01yu")),
    )
    .unwrap();
    assert!(game.has_saves());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn is_our_film_and_is_our_save_reject_traversal_and_nested_paths() {
    let ours_films = PathBuf::from("/tmp/m3_ours/films");
    let ours_saves = PathBuf::from("/tmp/m3_ours/saves");
    let archive = TagArchive::from_tfl_tags("empty", Vec::new());
    let game = M3Game::with(
        Path::new("/tmp/m3_install"),
        archive,
        M3Prefs::default(),
        Some(ours_films.clone()),
        Some(ours_saves.clone()),
    );

    assert!(game.is_our_film(&ours_films.join("replay1")));
    assert!(!game.is_our_film(&ours_films));
    assert!(!game.is_our_film(&ours_films.join(".")));
    assert!(!game.is_our_film(&ours_films.join("..")));
    assert!(!game.is_our_film(&ours_films.join("sub").join("replay1")));
    assert!(!game.is_our_film(Path::new("/tmp/m3_install/recordings/replay1")));

    assert!(game.is_our_save(&ours_saves.join("save1")));
    assert!(!game.is_our_save(&ours_saves));
    assert!(!game.is_our_save(&ours_saves.join(".")));
    assert!(!game.is_our_save(&ours_saves.join("..")));
    assert!(!game.is_our_save(&ours_saves.join("nested").join("save1")));
    assert!(!game.is_our_save(Path::new("/tmp/m3_install/saved games/save1")));
}

#[test]
fn migrated_legacy_m3_saves_and_films_are_discovered_after_upgrade() {
    let root =
        std::env::temp_dir().join(format!("mandrake_m3_legacy_upgrade_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let config_base = root.join("config");
    let legacy = config_base.join(mandrake_common::legacy_config::LEGACY_APP_DIR);
    let current = config_base.join(mandrake_common::legacy_config::APP_DIR);
    let install = root.join("install");
    std::fs::create_dir_all(legacy.join("m3-recordings")).unwrap();
    std::fs::create_dir_all(legacy.join("m3-saves")).unwrap();
    std::fs::create_dir_all(current.join("m3-recordings")).unwrap();
    std::fs::create_dir_all(&install).unwrap();

    std::fs::write(
        legacy.join("m3-recordings").join("OldReplay"),
        minimal_m3_header_bytes(M3RecordingHeader::TAG_TYPE, "Old Replay", FourCC(*b"01yu")),
    )
    .unwrap();
    let mut save_bytes = minimal_m3_header_bytes(
        M3RecordingHeader::SAVE_TAG_TYPE,
        "Old Save",
        FourCC(*b"01yu"),
    );
    let save_hdr = &mut save_bytes[M3RecordingHeader::TAG_HEADER_SIZE..];
    save_hdr[0x04..0x08]
        .copy_from_slice(&(M3RecordingHeader::FIXED_HEADER_SIZE as u32).to_be_bytes());
    save_hdr[0x0c..0x14].fill(0);
    save_bytes.truncate(M3RecordingHeader::TAG_HEADER_SIZE + M3RecordingHeader::FIXED_HEADER_SIZE);
    std::fs::write(legacy.join("m3-saves").join("OldSave"), save_bytes).unwrap();
    std::fs::write(
        current.join("m3-recordings").join("NewReplay"),
        minimal_m3_header_bytes(M3RecordingHeader::TAG_TYPE, "New Replay", FourCC(*b"02ci")),
    )
    .unwrap();

    let report = mandrake_common::legacy_config::migrate_legacy_config_in(&config_base);
    assert_eq!(report.errors, 0);
    assert_eq!(report.files_copied, 2);

    let archive = TagArchive::from_tfl_tags("empty", Vec::new());
    let our_films = current.join("m3-recordings");
    let our_saves = current.join("m3-saves");
    let game = M3Game::with(
        &install,
        archive,
        M3Prefs::default(),
        Some(our_films.clone()),
        Some(our_saves.clone()),
    );

    assert!(game.has_films());
    assert!(game.has_saves());
    let films = game.film_folder();
    assert_eq!(
        films.file_names,
        vec![b"NewReplay".to_vec(), b"OldReplay".to_vec()]
    );
    assert!(game.is_our_film(&our_films.join("OldReplay")));

    let saves = game.save_folder();
    assert_eq!(saves.saves.len(), 1);
    assert_eq!(saves.saves[0].name.0, b"Old Save");
    assert!(game.is_our_save(&our_saves.join("OldSave")));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn solo_levels_shift_and_secret_unlock() {
    use mandrake_tag::header::encode_c_string;
    use mandrake_tag::tfl::gor::GorTagHeader;

    let mesh_tag = |name: &str, id: [u8; 4], flags: u32, campaign_flags: u32| {
        let mut data = vec![0u8; 0x400];
        data[0x4c..0x50].copy_from_slice(&flags.to_be_bytes());
        data[0x224..0x228].copy_from_slice(&campaign_flags.to_be_bytes());
        let hdr = GorTagHeader {
            name: name.to_owned(),
            name_bytes: encode_c_string(name),
            group: FourCC(*b"mesh"),
            id: FourCC(id),
            reserved: 0,
            version: 11,
            unknown_2c: 0,
            flags: 0,
            offset: 0,
            size: data.len() as u32,
            user_data: 0,
        };
        (hdr, data)
    };
    let archive = TagArchive::from_tfl_tags(
        "synthetic",
        vec![
            mesh_tag("00 training", *b"00tr", LEVEL_SOLO | LEVEL_LISTED, 0),
            mesh_tag("01 Yursgard", *b"01yu", LEVEL_SOLO | LEVEL_LISTED, 3),
            mesh_tag("01 Yursgrad sekret!", *b"01ys", LEVEL_LISTED | 0x4_0000, 3),
            mesh_tag("02 Cave", *b"02ci", LEVEL_SOLO | LEVEL_LISTED, 3),
            mesh_tag("07 cutscene map", *b"07cm", LEVEL_LISTED | 0x4_0000, 3),
            mesh_tag("100 Pepper Heights", *b"10ph", LEVEL_LISTED | 0x0ef7, 0),
        ],
    );
    let prefs = M3Prefs::default();
    let rows = |all, secret| -> Vec<(FourCC, bool)> {
        solo_levels(&archive, &prefs, all, secret)
            .into_iter()
            .map(|l| (l.id, l.selectable))
            .collect()
    };
    assert_eq!(
        rows(false, false),
        [
            (M3_TRAINING_LEVEL, true),
            (M3_FIRST_LEVEL, true),
            (FourCC(*b"02ci"), false),
        ]
    );
    assert_eq!(rows(false, true), rows(false, false));
    assert_eq!(
        rows(true, false),
        [
            (M3_TRAINING_LEVEL, true),
            (M3_FIRST_LEVEL, true),
            (FourCC(*b"02ci"), true),
        ]
    );
    assert_eq!(
        rows(true, true),
        [
            (M3_TRAINING_LEVEL, true),
            (M3_FIRST_LEVEL, true),
            (M3_SECRET_LEVEL, true),
            (FourCC(*b"02ci"), true),
        ]
    );
}

#[test]
fn m3_is_our_film_and_save_reject_parent_and_nested_paths() {
    let ours_films = PathBuf::from("/virtual/m3-films");
    let ours_saves = PathBuf::from("/virtual/m3-saves");
    let archive = TagArchive::from_tfl_tags("empty", Vec::new());
    let game = M3Game::with(
        Path::new("/virtual/m3"),
        archive,
        M3Prefs::default(),
        Some(ours_films.clone()),
        Some(ours_saves.clone()),
    );
    assert!(game.is_our_film(&ours_films.join("demo")));
    assert!(!game.is_our_film(&ours_films.join("..")));
    assert!(!game.is_our_film(&ours_films.join("sub/demo")));
    assert!(game.is_our_save(&ours_saves.join("slot1")));
    assert!(!game.is_our_save(&ours_saves.join("..")));
    assert!(!game.is_our_save(&ours_saves.join("../other/slot1")));
}

struct RangeTrackingReader {
    cursor: std::io::Cursor<Vec<u8>>,
    ranges: std::sync::Arc<std::sync::Mutex<Vec<(u64, u64)>>>,
}

impl std::io::Read for RangeTrackingReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let start = self.cursor.position();
        let n = self.cursor.read(buf)?;
        if n > 0 {
            self.ranges.lock().unwrap().push((start, start + n as u64));
        }
        Ok(n)
    }
}

impl std::io::Seek for RangeTrackingReader {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.cursor.seek(pos)
    }
}

#[test]
fn m3_mesh_queries_use_read_tag_prefix() {
    use mandrake_tag::archive_writer::{MonolithTag, write_monolith};
    use mandrake_tag::header::{SBMonoHeader, SBTagHeader, encode_c_string};

    let mono_header = SBMonoHeader {
        r#type: 1,
        version: 2,
        name: encode_c_string("synthetic"),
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
    let make_mesh = |name: &str, id: [u8; 4], flags: u32, preview: [u8; 4]| {
        let mut data = vec![0xcd; 64 * 1024];
        data[0x00..0x400].fill(0xff);
        data[0x4c..0x50].copy_from_slice(&flags.to_be_bytes());
        data[0x54..0x58].copy_from_slice(&2i32.to_be_bytes());
        data[0x74..0x7c].fill(0);
        data[0x210..0x214].copy_from_slice(&preview);
        data[0x218..0x228].fill(0);
        data[0x240..0x244].copy_from_slice(&[0, 5, 0, 6]);
        MonolithTag {
            header: SBTagHeader {
                identifier: 0,
                flags: 0,
                tag_type_idx: 0,
                name: encode_c_string(name),
                tag_type: FourCC(*b"mesh"),
                tag_id: FourCC(id),
                tag_data_offset: 0,
                tag_data_size: 0,
                user_data: 0,
                version: 1,
                destination: 0,
                owner_index: 0,
                signature: SBTagHeader::SIGNATURE,
            },
            data,
        }
    };

    let bytes = write_monolith(
        &mono_header,
        &[],
        &[
            make_mesh(
                "01 first",
                M3_FIRST_LEVEL.0,
                LEVEL_SOLO | LEVEL_LISTED,
                *b"LP01",
            ),
            make_mesh("02 second", *b"02ci", LEVEL_SOLO | LEVEL_LISTED, *b"LP02"),
        ],
    )
    .unwrap();

    let ranges = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let archive = TagArchive::from_reader(Box::new(RangeTrackingReader {
        cursor: std::io::Cursor::new(bytes),
        ranges: std::sync::Arc::clone(&ranges),
    }))
    .unwrap();
    let mesh_spans: Vec<(u64, u64)> = archive
        .list_tags()
        .iter()
        .filter(|e| e.tag_type == FourCC(*b"mesh"))
        .map(|e| (u64::from(e.offset), u64::from(e.offset) + u64::from(e.size)))
        .collect();
    ranges.lock().unwrap().clear();

    let levels = solo_levels(&archive, &M3Prefs::default(), true, false);
    assert_eq!(levels.len(), 2);
    assert_eq!(levels[0].id, M3_FIRST_LEVEL);
    assert_eq!(levels[0].preview, Some(FourCC(*b"LP01")));

    let hdr = level_header(&archive, FourCC(*b"02ci")).expect("header");
    assert_eq!(hdr.level_picture_256, Some(FourCC(*b"LP02")));
    assert_eq!(hdr.victory_scroll_step_ticks, 5);
    assert_eq!(hdr.defeat_scroll_step_ticks, 6);

    let recorded = ranges.lock().unwrap();
    assert!(!recorded.is_empty());
    for &(start, end) in recorded.iter() {
        for &(mesh_start, mesh_end) in &mesh_spans {
            if start < mesh_end && end > mesh_start {
                assert!(
                    end <= mesh_start + M3MeshHeader::HEADER_SIZE as u64,
                    "read [{start}..{end}) crossed M3 mesh header boundary {}",
                    mesh_start + M3MeshHeader::HEADER_SIZE as u64
                );
            }
        }
    }
}

#[test]
fn m3_mp_levels_and_foundation_checksum_and_option_formatting() {
    use mandrake_tag::archive_writer::{MonolithTag, write_monolith};
    use mandrake_tag::header::{SBMonoHeader, SBTagHeader, encode_c_string};
    use mandrake_tag::tag_files::TYPE_PLUGIN;

    const TYPE_BASE: i16 = 3;

    let make_tag = |tag_type: [u8; 4], tag_id: [u8; 4], name: &str, data: Vec<u8>| MonolithTag {
        header: SBTagHeader {
            identifier: 0,
            flags: 0,
            tag_type_idx: 0,
            name: encode_c_string(name),
            tag_type: FourCC(tag_type),
            tag_id: FourCC(tag_id),
            tag_data_offset: 0,
            tag_data_size: 0,
            user_data: 0,
            version: 1,
            destination: 0,
            owner_index: 0,
            signature: SBTagHeader::SIGNATURE,
        },
        data,
    };
    let make_mesh = |id: [u8; 4], name: &str, flags: u32, starts: i32, stli: [u8; 4]| {
        let mut data = vec![0xffu8; M3MeshHeader::HEADER_SIZE];
        data[0x4c..0x50].copy_from_slice(&flags.to_be_bytes());
        data[0x54..0x58].copy_from_slice(&starts.to_be_bytes());
        data[0x8c..0x90].copy_from_slice(&stli);
        data[0x210..0x214].copy_from_slice(b"LM03");
        data[0x224..0x228].fill(0);
        make_tag(*b"mesh", id, name, data)
    };

    let make_mono = |r#type: i16, name: &str, checksum: u32, tags: Vec<MonolithTag>| {
        let hdr = SBMonoHeader {
            r#type,
            version: 1,
            name: encode_c_string(name),
            description: [0; 64],
            entry_tag_count: 0,
            tag_list_count: 0,
            checksum: checksum.to_be_bytes(),
            flags: 0,
            size: 0,
            header_checksum: [0; 4],
            padding: [0; 4],
            signature: SBMonoHeader::SIG_DNG2,
        };
        write_monolith(&hdr, &[], &tags).unwrap()
    };

    let root = std::env::temp_dir().join(format!("mandrake_m3_mp_cat_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("tags")).unwrap();
    std::fs::create_dir_all(root.join("plugins")).unwrap();

    let base_bytes = make_mono(
        TYPE_BASE,
        "small",
        0x1122_3344,
        vec![
            make_tag(
                *b"stli",
                *b"ca_s",
                "ca_s",
                b"Carnage Map\rSubtitle\0".to_vec(),
            ),
            make_tag(*b"stli", *b"ju_s", "ju_s", b"Jungle Map\0".to_vec()),
            make_tag(
                *b"stli",
                *b"innn",
                "innn",
                b"Body Count\rSteal the Bacon\rLast Man on the Hill\rScavenger Hunt\rFlag Rally\rCapture the Flag\rBalls on Parade\rTerritories\rCaptures\rKing of the Hill\rStampede!\rAssassin\rHunting\rNone\r\0"
                    .to_vec(),
            ),
            make_tag(
                *b"stli",
                *b"indl",
                "indl",
                b"Timid\rSimple\rNormal\rHeroic\rLegendary\r\0".to_vec(),
            ),
            make_mesh(*b"01yu", "01 Solo", LEVEL_SOLO | LEVEL_LISTED, 1, *b"____"),
            make_mesh(*b"20ca", "200 carnage", 0x0016_0897, 5, *b"ca_s"),
            make_mesh(*b"45ju", "45 jungle", 0x0016_09ff, 4, *b"ju_s"),
            make_mesh(*b"99hd", "99 hidden", LEVEL_HIDDEN | 0x0001, 2, *b"____"),
        ],
    );
    let large_bytes = make_mono(TYPE_BASE, "large", 0x5566_7788, vec![]);
    let plugin_bytes = make_mono(
        TYPE_PLUGIN,
        "Custom Pack",
        0xabcd_ef01,
        vec![make_mesh(
            *b"pl01",
            "80 Plugin Arena",
            0x0012_0003,
            4,
            *b"____",
        )],
    );
    std::fs::write(root.join("tags/small.tag"), &base_bytes).unwrap();
    std::fs::write(root.join("tags/large.tag"), &large_bytes).unwrap();
    std::fs::write(root.join("plugins/custom_pack.tag"), &plugin_bytes).unwrap();

    assert_eq!(
        m3_foundation_checksum([0x1122_3344, 0x5566_7788]),
        0x1122_3344 ^ 0x5566_7788
    );
    assert_eq!(m3_dir_foundation_checksum(&root), 0x1122_3344 ^ 0x5566_7788);

    let game = M3Game::new(&root, None, None).expect("open synthetic M3");
    let mp = game.mp_levels();
    assert_eq!(mp.len(), 2);
    assert_eq!(mp[0].id, FourCC(*b"20ca"));
    assert_eq!(mp[0].name, b"Carnage Map");
    assert_eq!(mp[0].starting_locations, 5);
    assert_eq!(mp[0].game_types_mask, 0x0897);
    assert!(mp[0].supports_game_type(0));
    assert!(!mp[0].supports_game_type(3));
    assert_eq!(mp[1].id, FourCC(*b"45ju"));
    assert_eq!(mp[1].starting_locations, 4);

    let (mapsets, max_teams) = game.net_mapsets();
    assert_eq!(mapsets.len(), 2);
    assert_eq!(mapsets[0].entries.len(), 2);
    assert_eq!(mapsets[1].name, Text(b"Custom Pack".to_vec()));
    assert_eq!(mapsets[1].plugins, vec!["custom_pack.tag".to_owned()]);
    assert_eq!(mapsets[1].entries.len(), 1);
    assert_eq!(mapsets[1].entries[0].mesh, FourCC(*b"pl01"));
    assert!(max_teams.contains(&((NO_PLUGIN, FourCC(*b"20ca")), 5)));
    assert!(max_teams.contains(&((0xabcd_ef01u32 as i32, FourCC(*b"pl01")), 4)));

    let installed = game.installed_net_plugins();
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].name, b"custom_pack.tag");
    assert_eq!(installed[0].checksum, 0xabcd_ef01);

    let types = game.game_type_names();
    assert_eq!(types.len(), M3_GAME_TYPE_COUNT);
    assert_eq!(types[0], Text(b"Body Count".to_vec()));
    assert_eq!(types[13], Text(b"None".to_vec()));
    assert_eq!(game.game_type_name(5), Text(b"Capture the Flag".to_vec()));

    let mut desc = crate::net::m3_host_description(
        &Text(b"Match".to_vec()),
        &Text::default(),
        game.foundation_checksum(),
        Some((FourCC(*b"20ca"), b"Carnage Map")),
        mandrake_net::game_description::PluginList::default(),
    );
    desc.parameters.options |= M3_HOST_OBSERVER | game_options::TEAMS | game_options::DEATHMATCH;
    desc.parameters.planning_time = 900;
    let formatted: Vec<String> = game
        .format_game_options(&desc)
        .into_iter()
        .map(|t| String::from_utf8_lossy(&t.0).into_owned())
        .collect();
    assert!(formatted.iter().any(|l| l.contains("Unit Trading")));
    assert!(formatted.iter().any(|l| l.contains("Veterans Allowed")));
    assert!(formatted.iter().any(|l| l.contains("Teams Allowed")));
    assert!(
        formatted
            .iter()
            .any(|l| l.contains("Server is Neutral Observer"))
    );
    assert!(formatted.iter().any(|l| l.contains("Deathmatch")));
    assert!(formatted.iter().any(|l| l.contains("10 Minute Time Limit")));
    assert!(
        formatted
            .iter()
            .any(|l| l.contains("30 Second Planning Time"))
    );
    assert!(
        formatted
            .iter()
            .any(|l| l.contains("Normal Difficulty Level"))
    );
    assert!(formatted.iter().any(|l| l.contains("5 starting locations")));

    std::fs::create_dir_all(root.join("local/meshes")).unwrap();
    let mut local_mesh_raw = vec![0u8; M3MeshHeader::HEADER_SIZE];
    local_mesh_raw[0x08..0x0a].copy_from_slice(&1u16.to_be_bytes());
    local_mesh_raw[0x0a..0x0c].copy_from_slice(&1u16.to_be_bytes());
    local_mesh_raw[0x18..0x1c].copy_from_slice(&(M3MeshHeader::HEADER_SIZE as u32).to_be_bytes());
    local_mesh_raw[0x4c..0x50].copy_from_slice(&(LEVEL_SOLO | LEVEL_LISTED | 0x0007).to_be_bytes());
    local_mesh_raw[0x54..0x58].copy_from_slice(&3i32.to_be_bytes());
    let mut loose_tag = Vec::with_capacity(64 + local_mesh_raw.len());
    let mut name_buf = [0u8; 32];
    name_buf[..14].copy_from_slice(b"99 Local Arena");
    loose_tag.extend_from_slice(&0i16.to_be_bytes());
    loose_tag.extend_from_slice(&0u16.to_be_bytes());
    loose_tag.extend_from_slice(&name_buf);
    loose_tag.extend_from_slice(b"mesh");
    loose_tag.extend_from_slice(b"loc1");
    loose_tag.extend_from_slice(&64u32.to_be_bytes());
    loose_tag.extend_from_slice(&(local_mesh_raw.len() as u32).to_be_bytes());
    loose_tag.extend_from_slice(&0u32.to_be_bytes());
    loose_tag.extend_from_slice(&1u16.to_be_bytes());
    loose_tag.extend_from_slice(&0u16.to_be_bytes());
    loose_tag.extend_from_slice(b"mth2");
    loose_tag.extend_from_slice(&local_mesh_raw);
    std::fs::write(root.join("local/meshes/local_arena"), &loose_tag).unwrap();

    let tag_files = mandrake_tag::m3::m3_tag_files_with_plugins(&root, &[]);
    let solo_archive = Arc::new(
        mandrake_tag::m3::open_m3_tag_files(&root, &tag_files, true)
            .expect("open solo archive with local/"),
    );
    let net_base_archive =
        Arc::new(mandrake_tag::m3::open_m3_tags(&root).expect("open clean stock net archive"));
    let isolated = M3Game::with_shared_archives(
        &root,
        Arc::clone(&solo_archive),
        net_base_archive,
        M3Prefs::default(),
        None,
        None,
    );
    let solo_ids: Vec<FourCC> = solo_levels(&isolated.archive, &isolated.prefs, true, false)
        .into_iter()
        .map(|l| l.id)
        .collect();
    assert!(
        solo_ids.contains(&FourCC(*b"loc1")),
        "loose local/ mesh must appear in solo_levels()"
    );
    let (net_campaigns, _) = isolated.net_mapsets();
    for camp in &net_campaigns {
        assert!(
            camp.entries.iter().all(|e| e.mesh != FourCC(*b"loc1")),
            "loose local/ mesh must never leak into net_mapsets()"
        );
    }
    let coop = isolated.coop_mapset();
    assert!(
        coop.maps.iter().all(|m| m.mesh != FourCC(*b"loc1")),
        "loose local/ mesh must never leak into coop_mapset()"
    );
    let mut local_film_game = FilmGame {
        mesh: FourCC(*b"loc1"),
        ..FilmGame::default()
    };
    isolated.describe_net_game(&mut local_film_game);
    assert!(
        local_film_game.map_name.is_none(),
        "describe_net_game() must not resolve loose local/ mesh"
    );
    let mut plugin_film_game = FilmGame {
        mesh: FourCC(*b"pl01"),
        plugins: vec![FilmPlugin {
            name: "custom_pack.tag".to_owned(),
            url: String::new(),
            checksum: 0xabcd_ef01u32 as i32,
        }],
        ..FilmGame::default()
    };
    isolated.describe_net_game(&mut plugin_film_game);
    assert_eq!(
        plugin_film_game.map_name,
        Some(Text(b"80 Plugin Arena".to_vec())),
        "describe_net_game() must resolve selected MP plugin overlay"
    );

    let _ = std::fs::remove_dir_all(&root);
}
