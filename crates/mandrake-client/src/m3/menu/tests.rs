use super::storage::{read_bounded_film, scan_taken_subgroups};
use super::*;
use clap::Parser;
use mandrake_rec::m3::M3RecordingHeader;
use mandrake_session::Text;

#[test]
fn scan_taken_subgroups_reads_header_prefix_and_bounded_read_caps_size() {
    let dir = std::env::temp_dir().join(format!("mandrake_m3_menu_bounded_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut prefix_only = vec![0u8; M3RecordingHeader::TAG_HEADER_SIZE + 0x1c];
    prefix_only[4..11].copy_from_slice(b"My Film");
    prefix_only[36..40].copy_from_slice(&M3RecordingHeader::TAG_TYPE.0);
    prefix_only[40..44].copy_from_slice(b"mf01");
    prefix_only[44..48].copy_from_slice(&(M3RecordingHeader::TAG_HEADER_SIZE as u32).to_be_bytes());
    prefix_only[60..64].copy_from_slice(&M3RecordingHeader::SIGNATURE.0);
    let body = &mut prefix_only[M3RecordingHeader::TAG_HEADER_SIZE..];
    body[0..2].copy_from_slice(&3u16.to_be_bytes());
    body[0x0c..0x10].copy_from_slice(&(M3RecordingHeader::FIXED_HEADER_SIZE as u32).to_be_bytes());
    body[0x10..0x14].copy_from_slice(&((320u32 * 240 * 4) + 4).to_be_bytes());

    std::fs::write(dir.join("prefix_only"), &prefix_only).unwrap();
    std::fs::write(dir.join("short_junk"), b"short").unwrap();

    let taken = scan_taken_subgroups(&dir);
    assert_eq!(taken, vec![(b"My Film".to_vec(), FourCC(*b"mf01"))]);

    let bounded_path = dir.join("bounded_test");
    std::fs::write(&bounded_path, vec![0xab; 32]).unwrap();
    assert_eq!(read_bounded_film(&bounded_path, 32).unwrap().len(), 32);
    let err = read_bounded_film(&bounded_path, 31).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn menus_surface_plugin_solo_maps_and_local_overrides() {
    use mandrake_session::m3::{LEVEL_LISTED, LEVEL_SOLO};
    use mandrake_tag::archive_writer::{MonolithTag, write_monolith};
    use mandrake_tag::header::{SBEntryTag, SBMonoHeader, SBTagHeader, encode_c_string};
    use mandrake_tag::m3::M3MeshTag;
    use mandrake_tag::tag_files::TYPE_PLUGIN;

    let dir = std::env::temp_dir().join(format!("mandrake_m3_menu_plugin_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("tags")).unwrap();
    std::fs::create_dir_all(dir.join("plugins")).unwrap();
    std::fs::create_dir_all(dir.join("local/stli")).unwrap();

    let make_solo_mesh = |stli_id: [u8; 4]| -> Vec<u8> {
        let mut raw = vec![0u8; M3MeshTag::HEADER_SIZE + 32 * 32 * 32];
        raw[0x08..0x0a].copy_from_slice(&1u16.to_be_bytes());
        raw[0x0a..0x0c].copy_from_slice(&1u16.to_be_bytes());
        raw[0x18..0x1c].copy_from_slice(&(M3MeshTag::HEADER_SIZE as u32).to_be_bytes());
        raw[0x1c..0x20].copy_from_slice(&((32 * 32 * 32) as u32).to_be_bytes());
        raw[0x4c..0x50].copy_from_slice(&(LEVEL_SOLO | LEVEL_LISTED).to_be_bytes());
        raw[0x8c..0x90].copy_from_slice(&stli_id);
        raw
    };

    let make_tag = |group: &[u8; 4], id: &[u8; 4], name: &str, data: Vec<u8>| MonolithTag {
        header: SBTagHeader {
            identifier: 0,
            flags: 0,
            tag_type_idx: 0,
            name: encode_c_string(name),
            tag_type: FourCC::new(*group),
            tag_id: FourCC::new(*id),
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

    let write_mono =
        |path: &Path, ty: i16, name: &str, entries: &[SBEntryTag], tags: &[MonolithTag]| {
            let header = SBMonoHeader {
                r#type: ty,
                version: 0,
                name: encode_c_string(name),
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
            let bytes = write_monolith(&header, entries, tags).expect("write monolith");
            std::fs::write(path, bytes).expect("write archive");
        };

    write_mono(
        &dir.join("tags/small.tag"),
        3,
        "small",
        &[],
        &[
            make_tag(b"mesh", b"01yu", "01 stock", make_solo_mesh(*b"s01y")),
            make_tag(b"stli", b"s01y", "stock name", b"Stock Level\r\n".to_vec()),
        ],
    );

    let entry_tag = SBEntryTag {
        tag_id: FourCC::new(*b"50cm"),
        reserved1: [0; 12],
        internal_name: encode_c_string("50 custom"),
        display_name: encode_c_string("Custom Plugin Level"),
        description: [0; 32],
    };
    write_mono(
        &dir.join("plugins/CustomSolo.tag"),
        TYPE_PLUGIN,
        "CustomSolo",
        std::slice::from_ref(&entry_tag),
        &[
            make_tag(b"mesh", b"50cm", "50 custom", make_solo_mesh(*b"s50c")),
            make_tag(
                b"stli",
                b"s50c",
                "plugin stli",
                b"Plugin Level Name\r\n".to_vec(),
            ),
        ],
    );

    let local_stli = b"Local Renamed Level\r\n";
    let mut loose = Vec::new();
    SBTagHeader {
        identifier: 0,
        flags: 0,
        tag_type_idx: 0,
        name: encode_c_string("local stli"),
        tag_type: FourCC::new(*b"stli"),
        tag_id: FourCC::new(*b"s50c"),
        tag_data_offset: SBTagHeader::SIZE as i32,
        tag_data_size: local_stli.len() as i32,
        user_data: 0,
        version: 1,
        destination: 0,
        owner_index: 0,
        signature: SBTagHeader::SIGNATURE,
    }
    .write(&mut loose)
    .unwrap();
    loose.extend_from_slice(local_stli);
    std::fs::write(dir.join("local/stli/s50c"), loose).unwrap();

    let args = Args::parse_from([
        "mandrake",
        "--game",
        "myth3",
        "--mute",
        "--plugin",
        "CustomSolo",
        "--m3-local",
    ]);
    let mut menus = M3Menus::new_with_dirs(
        &dir,
        &args,
        None,
        InterfaceFilter::default(),
        None,
        None,
        None,
    )
    .expect("create M3Menus with plugin and local");
    menus.act(Action::NewGame {
        all_levels: true,
        include_secret: false,
    });
    match menus.session().screen() {
        Screen::NewGame(ng) => {
            let custom = ng
                .levels
                .iter()
                .find(|l| l.mesh == FourCC(*b"50cm"))
                .expect("plugin solo level listed in New Game");
            assert_eq!(custom.name.to_plain_utf8(), "Local Renamed Level");
        }
        other => panic!("expected Screen::NewGame, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn m3_menus_metaserver_startup_selects_playmyth_and_uses_shared_m2_fallback() {
    use mandrake_session::metaserver::{MetaserverStartupAction, MetaserverStartupTarget};
    use mandrake_session::{MetaserverScreen, NetScreen};

    let tmp = std::env::temp_dir().join(format!(
        "mandrake_m3_ms_startup_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(tmp.join("tags")).unwrap();
    let mono = mandrake_tag::write_monolith(
        &mandrake_tag::SBMonoHeader {
            r#type: 3,
            version: 0,
            name: mandrake_tag::encode_c_string("small"),
            description: [0; 64],
            entry_tag_count: 0,
            tag_list_count: 0,
            checksum: [0; 4],
            flags: 0,
            size: 0,
            header_checksum: [0; 4],
            padding: [0; 4],
            signature: mandrake_tag::SBMonoHeader::SIG_DNG2,
        },
        &[],
        &[],
    )
    .unwrap();
    std::fs::write(tmp.join("tags/small.tag"), mono).unwrap();

    let profile_path = tmp.join("net_profile.toml");
    let unauth_args = <Args as clap::Parser>::parse_from([
        "mandrake",
        "--game",
        "myth3",
        "--mute",
        "--metaserver-room",
        "2",
        "--metaserver-join-host",
        "77",
    ]);
    let mut unauth_menus = M3Menus::new_headless(&tmp, &unauth_args, Some(profile_path.clone()))
        .expect("open headless M3Menus without saved credentials");
    assert!(unauth_menus.metaserver_settings().use_metaserver);
    assert_eq!(
        unauth_menus.session().metaserver_startup_target(),
        Some(&MetaserverStartupTarget {
            room_id: Some(2),
            action: MetaserverStartupAction::JoinGame {
                host_user_id: Some(77),
                game_name: None,
            },
        })
    );
    let _ = unauth_menus.step_headless((800, 600));
    assert!(matches!(
        unauth_menus.session().screen(),
        Screen::Net(NetScreen::Player(_))
    ));
    assert!(unauth_menus.session().metaserver_screen().is_none());
    assert!(!profile_path.exists());

    let mut shared_m2 = MetaserverSettings {
        login: Text(b"Connacht".to_vec()),
        save_password: true,
        host_override: Some("127.0.0.1:1".to_owned()),
        ..MetaserverSettings::default()
    };
    shared_m2.set_password_plaintext(b"wolfage");
    crate::settings::save_metaserver_settings(&profile_path, &shared_m2).unwrap();
    let before_disk = std::fs::read_to_string(&profile_path).unwrap();

    let auto_args = <Args as clap::Parser>::parse_from([
        "mandrake",
        "--game",
        "myth3",
        "--mute",
        "--metaserver-host",
        "127.0.0.1:1",
        "--metaserver-room",
        "1",
        "--metaserver-host-game",
    ]);
    let mut auto_menus = M3Menus::new_headless(&tmp, &auto_args, Some(profile_path.clone()))
        .expect("open headless M3Menus with shared Myth II metaserver profile");
    let _ = auto_menus.step_headless((800, 600));
    assert!(matches!(
        auto_menus.session().metaserver_screen(),
        Some(MetaserverScreen::Connecting(_) | MetaserverScreen::Error(_, _))
    ));
    let after_disk = std::fs::read_to_string(&profile_path).unwrap();
    assert_eq!(before_disk, after_disk);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[cfg(feature = "slow-tests")]
#[test]
fn m3_menus_read_m3_sound_preferences_instead_of_myth2() {
    let base = std::env::temp_dir().join(format!(
        "mandrake_m3_sound_prefs_menu_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    let m2_dir = base.join("myth2");
    let m3_dir = base.join("myth3");
    std::fs::create_dir_all(m2_dir.join("preferences")).unwrap();
    std::fs::create_dir_all(m3_dir.join("preferences")).unwrap();
    std::fs::create_dir_all(m3_dir.join("tags")).unwrap();

    let mono = mandrake_tag::write_monolith(
        &mandrake_tag::SBMonoHeader {
            r#type: 3,
            version: 0,
            name: mandrake_tag::encode_c_string("small"),
            description: [0; 64],
            entry_tag_count: 0,
            tag_list_count: 0,
            checksum: [0; 4],
            flags: 0,
            size: 0,
            header_checksum: [0; 4],
            padding: [0; 4],
            signature: mandrake_tag::SBMonoHeader::SIG_DNG2,
        },
        &[],
        &[],
    )
    .unwrap();
    std::fs::write(m3_dir.join("tags/small.tag"), mono).unwrap();

    let write_sound_prefs = |dir: &Path, flags: u16| {
        let mut file = vec![0u8; 0x48];
        file[0x24..0x2c].copy_from_slice(b"prefsoun");
        file[0x38..0x3a].copy_from_slice(&[0, 1]);
        file[0x40..0x42].copy_from_slice(&flags.to_be_bytes());
        std::fs::write(dir.join("preferences/sound"), &file).unwrap();
    };

    let mut args = <Args as clap::Parser>::parse_from([
        "mandrake",
        "--game",
        "myth3",
        "--archive",
        m2_dir.to_str().unwrap(),
    ]);
    args.no_local = true;

    write_sound_prefs(&m2_dir, NO_MENU_MUSIC);
    write_sound_prefs(&m3_dir, 0);
    let enabled = M3Menus::new_with_dirs(
        &m3_dir,
        &args,
        None,
        InterfaceFilter::Nearest,
        None,
        None,
        None,
    )
    .expect("open synthetic m3 menus");
    assert!(
        enabled.music_enabled,
        "Myth II NO_MENU_MUSIC must not mute Myth III menu music"
    );

    write_sound_prefs(&m2_dir, 0);
    write_sound_prefs(&m3_dir, NO_MENU_MUSIC);
    let disabled = M3Menus::new_with_dirs(
        &m3_dir,
        &args,
        None,
        InterfaceFilter::Nearest,
        None,
        None,
        None,
    )
    .expect("open synthetic m3 menus");
    assert!(
        !disabled.music_enabled,
        "Myth III NO_MENU_MUSIC must disable Myth III menu music"
    );

    let _ = std::fs::remove_dir_all(&base);
}
