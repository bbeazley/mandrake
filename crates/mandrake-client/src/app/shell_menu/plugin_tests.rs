use super::tests::*;
use super::*;
use mandrake_session::FrameOutput;
use std::rc::Rc;

fn write_synthetic_archive(path: &Path, archive_type: i16, tags: &[(FourCC, FourCC, Vec<u8>)]) {
    let header = mandrake_tag::SBMonoHeader {
        r#type: archive_type,
        version: 1,
        name: mandrake_tag::encode_c_string("synthetic"),
        description: [0; 64],
        entry_tag_count: 0,
        tag_list_count: tags.len() as u16,
        checksum: [0; 4],
        flags: 0,
        size: 0,
        header_checksum: [0; 4],
        padding: [0; 4],
        signature: mandrake_tag::SBMonoHeader::SIG_MTH2,
    };
    let mono_tags: Vec<mandrake_tag::MonolithTag> = tags
        .iter()
        .map(|(group, id, data)| mandrake_tag::MonolithTag {
            header: mandrake_tag::SBTagHeader {
                identifier: 0,
                flags: 0,
                tag_type_idx: 0,
                name: mandrake_tag::encode_c_string("tag"),
                tag_type: *group,
                tag_id: *id,
                tag_data_offset: 0,
                tag_data_size: 0,
                user_data: 0,
                version: 1,
                destination: -1,
                owner_index: -1,
                signature: mandrake_tag::SBTagHeader::SIGNATURE,
            },
            data: data.clone(),
        })
        .collect();
    let bytes = mandrake_tag::write_monolith(&header, &[], &mono_tags).unwrap();
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn campaign_art_includes_active_interface_plugin_before_campaign_plugins() {
    let dir = std::env::temp_dir().join(format!(
        "m2-campaign-art-iface-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(dir.join("tags")).unwrap();
    std::fs::create_dir_all(dir.join("plugins")).unwrap();

    let art = FourCC(*b".256");
    let inge = FourCC(*b"inge");
    let shared = FourCC(*b"shrd");
    let iface_only = FourCC(*b"ifac");
    let mod_art = FourCC(*b"M&0n");

    write_synthetic_archive(
        &dir.join("tags/small install"),
        0,
        &[
            (art, inge, b"stock-inge".to_vec()),
            (art, shared, b"stock-shrd".to_vec()),
        ],
    );
    write_synthetic_archive(
        &dir.join("plugins/Custom Interface"),
        mandrake_tag::tag_files::TYPE_INTERFACE,
        &[
            (art, inge, b"iface-inge".to_vec()),
            (art, shared, b"iface-shrd".to_vec()),
            (art, iface_only, b"iface-only".to_vec()),
        ],
    );
    write_synthetic_archive(
        &dir.join("plugins/Campaign Mod"),
        mandrake_tag::tag_files::TYPE_PLUGIN,
        &[
            (art, shared, b"campaign-shrd".to_vec()),
            (art, mod_art, b"campaign-m0n".to_vec()),
        ],
    );

    let plugins = vec!["Campaign Mod".to_owned()];
    let cache = RefCell::new(None);
    assert_eq!(
        campaign_art(
            &dir,
            &cache,
            0,
            Some("Custom Interface"),
            None,
            &plugins,
            inge
        )
        .as_deref(),
        Some(b"iface-inge".as_slice())
    );
    assert_eq!(
        campaign_art(
            &dir,
            &cache,
            0,
            Some("Custom Interface"),
            None,
            &plugins,
            iface_only
        )
        .as_deref(),
        Some(b"iface-only".as_slice())
    );
    assert_eq!(
        campaign_art(
            &dir,
            &cache,
            0,
            Some("Custom Interface"),
            None,
            &plugins,
            shared
        )
        .as_deref(),
        Some(b"campaign-shrd".as_slice())
    );
    assert_eq!(
        campaign_art(
            &dir,
            &cache,
            0,
            Some("Custom Interface"),
            None,
            &plugins,
            mod_art
        )
        .as_deref(),
        Some(b"campaign-m0n".as_slice())
    );

    let no_iface_cache = RefCell::new(None);
    assert_eq!(
        campaign_art(&dir, &no_iface_cache, 0, None, None, &plugins, inge).as_deref(),
        Some(b"stock-inge".as_slice())
    );
    assert_eq!(
        campaign_art(&dir, &no_iface_cache, 0, None, None, &plugins, iface_only),
        None
    );
    assert_eq!(
        campaign_art(&dir, &no_iface_cache, 0, None, None, &plugins, mod_art).as_deref(),
        Some(b"campaign-m0n".as_slice())
    );

    write_synthetic_archive(
        &dir.join("plugins/Custom Metaserver"),
        mandrake_tag::tagset::TYPE_COMPONENT,
        &[(art, inge, b"meta-inge".to_vec())],
    );
    let meta_cache = RefCell::new(None);
    assert_eq!(
        campaign_art(
            &dir,
            &meta_cache,
            0,
            None,
            Some("Custom Metaserver"),
            &[],
            inge
        )
        .as_deref(),
        Some(b"meta-inge".as_slice())
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn postgame_screen_sets_menu_sound_plugins() {
    use crate::audio_out::CallbackStats;
    use mandrake_audio::SharedAudio;
    use mandrake_session::catalog::{Campaign, Level, ListEntry};
    use mandrake_session::rules::{ENTRY_LISTED, ENTRY_SOLO};
    use mandrake_session::{GameEvent, PostgameReport, SoundCue, text::Text};
    use std::sync::Arc;

    let dir = std::env::temp_dir().join(format!(
        "m2-postgame-sound-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(dir.join("tags")).unwrap();
    std::fs::create_dir_all(dir.join("plugins")).unwrap();

    let perm_off = 0x40usize;
    let data_off = perm_off + 32;
    let data_size = 32 + 34;
    let mut soun = vec![0u8; data_off + data_size];
    soun[0..4].copy_from_slice(&1u32.to_be_bytes());
    soun[4..6].copy_from_slice(&2i16.to_be_bytes());
    soun[6..8].copy_from_slice(&0xffffu16.to_be_bytes());
    soun[8..10].copy_from_slice(&0x0100i16.to_be_bytes());
    soun[10..12].copy_from_slice(&0x0100i16.to_be_bytes());
    soun[14..16].copy_from_slice(&0x0100i16.to_be_bytes());
    soun[18..20].copy_from_slice(&(-2i16).to_be_bytes());
    soun[20..24].copy_from_slice(&(data_off as u32).to_be_bytes());
    soun[24..28].copy_from_slice(&(data_size as u32).to_be_bytes());
    soun[28..32].copy_from_slice(&[0xff; 4]);
    soun[36..40].copy_from_slice(&1u32.to_be_bytes());
    soun[40..44].copy_from_slice(&(perm_off as u32).to_be_bytes());
    soun[44..48].copy_from_slice(&32u32.to_be_bytes());
    soun[perm_off + 6..perm_off + 10].copy_from_slice(b"tone");
    soun[data_off..data_off + 4].copy_from_slice(&1u32.to_be_bytes());
    soun[data_off + 4..data_off + 6].copy_from_slice(&16u16.to_be_bytes());
    soun[data_off + 6..data_off + 8].copy_from_slice(&1u16.to_be_bytes());
    soun[data_off + 8..data_off + 10].copy_from_slice(&1u16.to_be_bytes());
    soun[data_off + 12..data_off + 16].copy_from_slice(&0x5622_0000u32.to_be_bytes());
    soun[data_off + 16..data_off + 20].copy_from_slice(&1u32.to_be_bytes());
    soun[data_off + 32..data_off + 34].copy_from_slice(&0x2000u16.to_be_bytes());

    let sound_id = FourCC(*b"m&pg");
    write_synthetic_archive(&dir.join("tags/small install"), 0, &[]);
    write_synthetic_archive(
        &dir.join("plugins/Campaign Mod"),
        mandrake_tag::tag_files::TYPE_PLUGIN,
        &[(FourCC(*b"soun"), sound_id, soun)],
    );

    struct PostgameCue(FourCC);
    impl FrontEnd for PostgameCue {
        fn frame(&mut self, screen: &Screen<'_>, _input: &FrameInput<'_>) -> FrameOutput {
            let sounds = match screen {
                Screen::Postgame(_) => vec![SoundCue::Music(self.0)],
                _ => Vec::new(),
            };
            FrameOutput {
                actions: Vec::new(),
                sounds,
            }
        }
    }
    impl DrawInterface for PostgameCue {
        fn draw(&mut self, _frame: &mut InterfaceFrame<'_>) {}
    }
    impl WindowFrontEnd for PostgameCue {}

    let mesh = FourCC(*b"yewh");
    let catalog = Catalog {
        campaigns: vec![Campaign {
            plugins: vec!["Campaign Mod".to_owned()],
            entries: vec![ListEntry {
                mesh,
                name: Text::default(),
                flags: ENTRY_SOLO | ENTRY_LISTED,
                order: 1,
                extra_flags: 0,
                plugin_checksum: 1,
            }],
            checksum: 1,
            ..Campaign::default()
        }],
        levels: vec![Level {
            mesh,
            plugin_checksum: 1,
            ..Level::new(mesh)
        }],
        difficulties: vec![mandrake_session::Difficulty::default()],
        ..Catalog::default()
    };

    let audio = SharedAudio::new(44100, 1.0);
    let link = AudioLink {
        audio,
        stats: Arc::new(CallbackStats::default()),
    };
    let mut menu = Menu::with(
        Box::new(PostgameCue(sound_id)),
        catalog,
        Progress::default(),
    );
    menu.sound = MenuSound::new(Some(link), dir.clone(), None, 1);

    menu.session.act(Action::NewGame {
        all_levels: true,
        include_secret: false,
    });
    menu.session.act(Action::StartLevel);
    menu.game_event(GameEvent::Loaded);
    menu.game_event(GameEvent::MapOver {
        report: PostgameReport {
            end_code: 1,
            ..PostgameReport::default()
        },
        veterans: Vec::new(),
    });
    assert!(matches!(menu.session.screen(), Screen::Postgame(_)));
    assert!(!menu.sound.busy());
    menu.step((800, 600), false, false, None);
    assert!(menu.sound.busy());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn disabled_plugins_hide_menu_campaigns_and_mapsets_without_affecting_film_tags() {
    let dir = std::env::temp_dir().join(format!(
        "m2-disabled-plugins-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(dir.join("tags")).unwrap();
    std::fs::create_dir_all(dir.join("plugins")).unwrap();

    let write_map_archive =
        |path: &Path, archive_type: i16, checksum: i32, mesh: FourCC, name: &str| {
            let mut mesh_header = vec![0xffu8; mandrake_tag::mesh_links::MESH_HEADER_SIZE];
            let flags: u32 = mandrake_session::rules::ENTRY_SOLO
                | mandrake_session::rules::ENTRY_LISTED
                | 0x0001;
            mesh_header[0x4c..0x50].copy_from_slice(&flags.to_be_bytes());
            mesh_header[0x54..0x58].copy_from_slice(&2i32.to_be_bytes());
            mesh_header[0x224..0x228].copy_from_slice(&0u32.to_be_bytes());

            let header = mandrake_tag::SBMonoHeader {
                r#type: archive_type,
                version: 1,
                name: mandrake_tag::encode_c_string(name),
                description: [0; 64],
                entry_tag_count: 1,
                tag_list_count: 1,
                checksum: checksum.to_be_bytes(),
                flags: 1,
                size: 0,
                header_checksum: [0; 4],
                padding: [0; 4],
                signature: mandrake_tag::SBMonoHeader::SIG_DNG2,
            };
            let entry = mandrake_tag::SBEntryTag {
                tag_id: mesh,
                reserved1: [0; 12],
                internal_name: mandrake_tag::encode_c_string("01 level"),
                display_name: mandrake_tag::encode_c_string(name),
                description: [0; 32],
            };
            let tag = mandrake_tag::MonolithTag {
                header: mandrake_tag::SBTagHeader {
                    identifier: 0,
                    flags: 0,
                    tag_type_idx: archive_type as i8,
                    name: mandrake_tag::encode_c_string("mesh"),
                    tag_type: FourCC(*b"mesh"),
                    tag_id: mesh,
                    tag_data_offset: 0,
                    tag_data_size: 0,
                    user_data: 0,
                    version: 1,
                    destination: 0,
                    owner_index: 0,
                    signature: mandrake_tag::SBTagHeader::SIGNATURE,
                },
                data: mesh_header,
            };
            let bytes = mandrake_tag::write_monolith(&header, &[entry], &[tag]).unwrap();
            std::fs::write(path, bytes).unwrap();
        };

    write_map_archive(
        &dir.join("tags/small install"),
        3,
        1,
        FourCC(*b"b001"),
        "Base Level",
    );
    write_map_archive(
        &dir.join("plugins/Hidden Campaign"),
        mandrake_tag::tag_files::TYPE_PLUGIN,
        10,
        FourCC(*b"h001"),
        "Hidden Campaign",
    );
    write_map_archive(
        &dir.join("plugins/Visible Campaign"),
        mandrake_tag::tag_files::TYPE_PLUGIN,
        20,
        FourCC(*b"v001"),
        "Visible Campaign",
    );

    let (all_tags, catalog) =
        build_menu_tags_and_catalog(&dir, None, &["hidden campaign".to_owned()]);

    let campaign_names: Vec<String> = catalog
        .campaigns
        .iter()
        .map(|c| c.name.to_plain_utf8())
        .collect();
    assert!(campaign_names.iter().any(|n| n == "Visible Campaign"));
    assert!(!campaign_names.iter().any(|n| n == "Hidden Campaign"));

    let net_names: Vec<String> = catalog
        .net_mapsets
        .iter()
        .map(|c| c.name.to_plain_utf8())
        .collect();
    assert!(net_names.iter().any(|n| n == "Visible Campaign"));
    assert!(!net_names.iter().any(|n| n == "Hidden Campaign"));

    let all_tag_plugin_names: Vec<&str> =
        all_tags.plugins.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        all_tag_plugin_names,
        vec!["Hidden Campaign", "Visible Campaign"]
    );
    assert!(dir.join("plugins/Hidden Campaign").is_file());

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn awaiting_first_briefing_frame_clears_only_after_first_briefing_draw() {
    use mandrake_session::catalog::{Campaign, Level, ListEntry};
    use mandrake_session::rules::{ENTRY_LISTED, ENTRY_SOLO};
    use mandrake_session::text::Text;

    let mesh = FourCC(*b"01wc");
    let catalog = Catalog {
        campaigns: vec![Campaign {
            entries: vec![ListEntry {
                mesh,
                name: Text::default(),
                flags: ENTRY_SOLO | ENTRY_LISTED,
                order: 1,
                extra_flags: 0,
                plugin_checksum: -1,
            }],
            checksum: -1,
            ..Campaign::default()
        }],
        levels: vec![Level {
            mesh,
            pre_art: Some(FourCC(*b"01pr")),
            briefing_text: Some(Text(b"Willow Creek".to_vec())),
            ..Level::new(mesh)
        }],
        difficulties: vec![mandrake_session::Difficulty::default()],
        ..Catalog::default()
    };

    let seen = Rc::new(RefCell::new(Seen::default()));
    let mut menu = Menu::with(Box::new(Fake(seen.clone())), catalog, Progress::default());
    menu.session.act(Action::NewGame {
        all_levels: true,
        include_secret: false,
    });
    assert!(!menu.awaiting_first_briefing_frame());

    seen.borrow_mut().answers.push(Action::StartLevel);
    let _ = menu.step((800, 600), false, false, None);
    assert!(matches!(menu.session.screen(), Screen::Briefing(_)));
    assert!(menu.awaiting_first_briefing_frame());

    menu.mark_frame_drawn();
    assert!(
        menu.awaiting_first_briefing_frame(),
        "drawing the NewGame click frame does not count as drawing Briefing"
    );

    let _ = menu.step((800, 600), false, false, None);
    assert!(menu.awaiting_first_briefing_frame());

    menu.mark_frame_drawn();
    assert!(!menu.awaiting_first_briefing_frame());

    menu.session.act(Action::BriefingDone);
    let _ = menu.step((800, 600), false, false, None);
    assert!(!menu.awaiting_first_briefing_frame());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn hot_mount_refresh_plugins_updates_catalog_films_and_networking() {
    let dir = std::env::temp_dir().join(format!(
        "m2-hot-mount-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("tags")).unwrap();
    std::fs::create_dir_all(dir.join("plugins")).unwrap();
    std::fs::create_dir_all(dir.join("recordings")).unwrap();

    let write_map_archive =
        |path: &Path, archive_type: i16, checksum: i32, mesh: FourCC, name: &str| {
            let mut mesh_header = vec![0xffu8; mandrake_tag::mesh_links::MESH_HEADER_SIZE];
            let flags: u32 = mandrake_session::rules::ENTRY_SOLO
                | mandrake_session::rules::ENTRY_LISTED
                | 0x0001;
            mesh_header[0x4c..0x50].copy_from_slice(&flags.to_be_bytes());
            mesh_header[0x54..0x58].copy_from_slice(&2i32.to_be_bytes());
            mesh_header[0x224..0x228].copy_from_slice(&0u32.to_be_bytes());

            let header = mandrake_tag::SBMonoHeader {
                r#type: archive_type,
                version: 1,
                name: mandrake_tag::encode_c_string(name),
                description: [0; 64],
                entry_tag_count: 1,
                tag_list_count: 1,
                checksum: checksum.to_be_bytes(),
                flags: 1,
                size: 0,
                header_checksum: [0; 4],
                padding: [0; 4],
                signature: mandrake_tag::SBMonoHeader::SIG_DNG2,
            };
            let entry = mandrake_tag::SBEntryTag {
                tag_id: mesh,
                reserved1: [0; 12],
                internal_name: mandrake_tag::encode_c_string("01 level"),
                display_name: mandrake_tag::encode_c_string(name),
                description: [0; 32],
            };
            let tag = mandrake_tag::MonolithTag {
                header: mandrake_tag::SBTagHeader {
                    identifier: 0,
                    flags: 0,
                    tag_type_idx: archive_type as i8,
                    name: mandrake_tag::encode_c_string("mesh"),
                    tag_type: FourCC(*b"mesh"),
                    tag_id: mesh,
                    tag_data_offset: 0,
                    tag_data_size: 0,
                    user_data: 0,
                    version: 1,
                    destination: 0,
                    owner_index: 0,
                    signature: mandrake_tag::SBTagHeader::SIGNATURE,
                },
                data: mesh_header,
            };
            let bytes = mandrake_tag::write_monolith(&header, &[entry], &[tag]).unwrap();
            std::fs::write(path, bytes).unwrap();
        };

    let base_mesh = FourCC(*b"b001");
    let plugin_mesh = FourCC(*b"h002");
    let plugin_checksum = 0x3344_5566u32;
    write_map_archive(
        &dir.join("tags/small install"),
        3,
        1,
        base_mesh,
        "Base Level",
    );

    let new_game = mandrake_rec::writer::NewGameData::solo(&mandrake_rec::writer::SoloNewGame {
        mesh: plugin_mesh,
        difficulty: 2,
        seed: 42,
        options: 0,
        plugins: vec![mandrake_rec::header::PluginInfo {
            name: "Hot Mounted Campaign".to_owned(),
            url: String::new(),
            checksum: plugin_checksum,
        }],
    });
    let rec_header = mandrake_rec::writer::recording_header(
        3,
        &new_game,
        120,
        mandrake_rec::writer::BlockSizes::default(),
        false,
    );
    let film_bytes = mandrake_rec::writer::film_file(b"DesertReplay", plugin_mesh, &rec_header);
    std::fs::write(dir.join("recordings/DesertReplay.m2rec"), film_bytes).unwrap();

    let (tags, catalog) = build_menu_tags_and_catalog(&dir, None, &[]);
    assert!(
        !catalog
            .campaigns
            .iter()
            .any(|c| c.name.to_plain_utf8() == "Hot Mounted Campaign")
    );

    let seen = Rc::new(RefCell::new(Seen::default()));
    let mut menu = Menu::with(Box::new(Fake(seen)), catalog, Progress::default());
    menu.game_dir = dir.clone();
    menu.tags = Some(tags);
    menu.list_films();
    menu.session.act(Action::OpenFilms);
    menu.list_films();
    let Screen::Films(films_before) = menu.session.screen() else {
        panic!("expected Films screen");
    };
    assert!(films_before.can_view);
    assert!(films_before.find_plugins);
    assert!(films_before.details.as_ref().unwrap().game.plugins_missing);

    write_map_archive(
        &dir.join("plugins/Hot Mounted Campaign"),
        mandrake_tag::tag_files::TYPE_PLUGIN,
        plugin_checksum as i32,
        plugin_mesh,
        "Hot Mounted Campaign",
    );

    let mut args = crate::conf::parse_args(vec![
        std::ffi::OsString::from("mandrake"),
        std::ffi::OsString::from("--headless"),
    ])
    .unwrap();
    args.archive = dir.join("tags/small install");
    let count = menu.refresh_plugins(&args).len();
    assert_eq!(count, 1);

    let Screen::Films(films_after) = menu.session.screen() else {
        panic!("expected Films screen after refresh");
    };
    assert!(films_after.can_view);
    assert!(!films_after.find_plugins);
    assert!(!films_after.details.as_ref().unwrap().game.plugins_missing);
    assert!(films_after.details.as_ref().unwrap().game.plugins_present);

    menu.session.act(Action::Cancel);
    menu.session.act(Action::NewGame {
        all_levels: true,
        include_secret: false,
    });
    let Screen::NewGame(ng) = menu.session.screen() else {
        panic!("expected NewGame screen");
    };
    assert!(
        ng.campaigns
            .iter()
            .any(|c| c.to_plain_utf8() == "Hot Mounted Campaign")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn step_with_quit_hook_reports_metaserver_score_before_quit_clears_active_game() {
    use mandrake_net::metaserver::client::MetaserverEvent;
    use mandrake_net::metaserver::wire::{
        GameAuxData, GameListEntry, GameScorePacket, MetaserverGameBlob, MetaserverPlayerData,
        PlayerAuxData, RoomInfo, verb,
    };
    use mandrake_session::metaserver::{
        MetaserverAction, MetaserverConfig, MetaserverPlugin, MetaserverRequest,
    };
    use mandrake_session::net::{CODE_START, NetEvent, NetSettings, Networking, host_description};

    let setup_active_metaserver_match = || {
        let (mut menu, seen) = menu();
        let mut settings = NetSettings::default();
        settings.set_name(&mandrake_session::Text(b"Alric".to_vec()));
        settings.set_team(&mandrake_session::Text(b"Legion".to_vec()));
        let _ = menu.game_event(GameEvent::Net(NetEvent::Available(Box::new(Networking {
            settings,
            plugins: Vec::new(),
            foundation_checksum: 0x1234,
            allow_downloads: false,
            server: None,
        }))));
        menu.session.set_metaserver_config(MetaserverConfig {
            installed_plugins: vec![MetaserverPlugin::from_host_spec(
                "Bagrada",
                "127.0.0.1:6321",
            )],
            active_plugin: Some("Bagrada".to_owned()),
            default_host: "127.0.0.1".to_owned(),
            default_port: 6321,
            ..MetaserverConfig::default()
        });
        let _ = menu.drain_metaserver_requests();

        menu.act(Action::Multiplayer);
        menu.session.metaserver_action(MetaserverAction::Connect {
            login: mandrake_session::Text(b"alric".to_vec()),
            password: mandrake_session::Text(b"pw".to_vec()),
            guest: false,
            save_password: false,
            update_appearance: false,
        });
        let _ = menu.drain_metaserver_requests();
        menu.session
            .metaserver_wire_event(MetaserverEvent::LoggedIn {
                user_id: 101,
                order_id: 0,
            });
        let pd = MetaserverPlayerData {
            name: b"Alric".to_vec(),
            team_name: b"Legion".to_vec(),
            ..MetaserverPlayerData::default()
        };
        menu.session
            .metaserver_wire_event(MetaserverEvent::CanonicalPlayerData {
                aux: PlayerAuxData {
                    player_id: 101,
                    ..PlayerAuxData::default()
                },
                data: pd.to_bytes(),
            });
        menu.session
            .metaserver_wire_event(MetaserverEvent::RoomList(vec![RoomInfo {
                room_id: 1,
                port: 6322,
                ..RoomInfo::default()
            }]));
        let _ = menu.drain_metaserver_requests();
        menu.session
            .metaserver_wire_event(MetaserverEvent::RoomEntered {
                room_id: 1,
                user_id: 101,
                max_players_per_room: 50,
            });
        let _ = menu.drain_metaserver_requests();

        menu.session.metaserver_action(MetaserverAction::HostGame {
            name: mandrake_session::Text(b"Midgame Quit".to_vec()),
            password: mandrake_session::Text::default(),
            port: 3453,
            autohost: false,
        });
        let _ = menu.session.take_requests();
        let _ = menu.drain_metaserver_requests();
        let _ = menu.game_event(GameEvent::Net(NetEvent::Listening));
        let _ = menu.drain_metaserver_requests();

        let mut desc = host_description(
            &mandrake_session::Text(b"Midgame Quit".to_vec()),
            &mandrake_session::Text::default(),
            0x1234,
        );
        desc.parameters.field_28 = 1;
        let blob = MetaserverGameBlob::from_game_description(&desc, 1);
        let raw_data = blob.to_bytes();
        menu.session
            .metaserver_wire_event(MetaserverEvent::GameList(vec![GameListEntry {
                aux: GameAuxData {
                    game_id: 777,
                    port: 3453,
                    verb: verb::ADD as u8,
                    creating_player_id: 101,
                    game_data_length: raw_data.len() as u16,
                    ..GameAuxData::default()
                },
                raw_data,
            }]));
        let _ = menu.game_event(GameEvent::Net(NetEvent::Configuration(CODE_START)));
        let _ = menu.drain_metaserver_requests();
        let _ = menu.game_event(GameEvent::Loaded);
        let _ = menu.game_event(GameEvent::Net(NetEvent::AllSynced));
        assert!(menu.active_game_is_metaserver());
        (menu, seen)
    };

    let (mut menu, seen) = setup_active_metaserver_match();
    menu.act(Action::OpenPause);
    seen.borrow_mut().answers.push(Action::QuitToMenu);
    let reqs = menu.step_with_quit_hook((800, 600), false, false, Some(90), |m| {
        let _ = crate::metaserver::report_metaserver_score_once(
            &mut m.session,
            &mut m.score_reported_for_match,
            true,
            || GameScorePacket {
                game_id: 777,
                ..GameScorePacket::default()
            },
        );
    });
    assert!(reqs.contains(&Request::DropGame));
    assert!(!menu.active_game_is_metaserver());
    let mreqs = menu.drain_metaserver_requests();
    let score_pos = mreqs
        .iter()
        .position(|r| matches!(r, MetaserverRequest::SendGameScore(s) if s.game_id == 777))
        .expect("SendGameScore queued");
    let remove_pos = mreqs
        .iter()
        .position(|r| matches!(r, MetaserverRequest::SyncGameRemove))
        .expect("SyncGameRemove queued");
    assert!(score_pos < remove_pos);

    let (mut scripted_menu, _seen2) = setup_active_metaserver_match();
    scripted_menu.script = [ScriptStep::PauseQuit(10)].into_iter().collect();
    let reqs = scripted_menu.step_with_quit_hook((800, 600), false, false, Some(10), |m| {
        let _ = crate::metaserver::report_metaserver_score_once(
            &mut m.session,
            &mut m.score_reported_for_match,
            true,
            || GameScorePacket {
                game_id: 777,
                ..GameScorePacket::default()
            },
        );
    });
    assert!(reqs.contains(&Request::DropGame));
    let mreqs = scripted_menu.drain_metaserver_requests();
    let score_pos = mreqs
        .iter()
        .position(|r| matches!(r, MetaserverRequest::SendGameScore(s) if s.game_id == 777))
        .expect("scripted SendGameScore queued");
    let remove_pos = mreqs
        .iter()
        .position(|r| matches!(r, MetaserverRequest::SyncGameRemove))
        .expect("scripted SyncGameRemove queued");
    assert!(score_pos < remove_pos);
}

#[test]
fn myth2_menu_seeds_and_updates_metaserver_game_name_from_net_settings() {
    use mandrake_session::net::NetSettings;

    let (mut m, seen) = menu();
    let unset = NetSettings::default();
    m.set_metaserver_host_port(unset.port);
    m.set_metaserver_game_name(crate::metaserver::default_metaserver_game_name(&unset));
    assert_eq!(
        seen.borrow().metaserver_host_port,
        Some(mandrake_session::net::DEFAULT_PORT)
    );
    assert_eq!(
        seen.borrow().metaserver_game_name,
        Some(mandrake_session::Text::default())
    );

    let mut player = NetSettings {
        port: 3461,
        ..NetSettings::default()
    };
    player.set_name(&mandrake_session::Text(b"Connacht".to_vec()));
    m.set_metaserver_host_port(player.port);
    m.set_metaserver_game_name(crate::metaserver::default_metaserver_game_name(&player));
    assert_eq!(seen.borrow().metaserver_host_port, Some(3461));
    assert_eq!(
        seen.borrow().metaserver_game_name,
        Some(mandrake_session::Text(b"Connacht's Game".to_vec()))
    );

    let mut long_player = NetSettings::default();
    long_player.set_name(&mandrake_session::Text(
        b"CommanderOfTheWesternLegion1234".to_vec(),
    ));
    let truncated = crate::metaserver::default_metaserver_game_name(&long_player);
    assert_eq!(truncated.0.len(), 31);
}

#[test]
fn myth2_menu_metaserver_startup_arms_target_and_auto_connects_transiently() {
    use clap::Parser;
    use mandrake_session::metaserver::{
        MetaserverConfig, MetaserverRequest, MetaserverScreen, MetaserverSettings,
        MetaserverStartupAction, MetaserverStartupTarget,
    };
    use mandrake_session::net::{NetEvent, NetSettings, Networking};

    let args = Args::try_parse_from([
        "mandrake",
        "--metaserver-room",
        "2",
        "--metaserver-join-host",
        "42",
        "--metaserver-guest",
    ])
    .unwrap();

    let (mut m, _seen) = menu();
    let mut saved_ms = MetaserverSettings {
        login: mandrake_session::Text(b"Alric".to_vec()),
        save_password: true,
        last_room: Some(1),
        ..MetaserverSettings::default()
    };
    saved_ms.set_password_plaintext(b"keep-me");
    let original_ms = saved_ms.clone();
    m.session.set_metaserver_config(MetaserverConfig {
        settings: saved_ms,
        default_host: "meta.bagrada.net".to_owned(),
        ..MetaserverConfig::default()
    });
    let _ = m.game_event(GameEvent::Net(NetEvent::Available(Box::new(Networking {
        settings: NetSettings::default(),
        plugins: Vec::new(),
        foundation_checksum: 0xabcd,
        allow_downloads: false,
        server: None,
    }))));

    let target = crate::metaserver::build_metaserver_startup_target(
        &args,
        mandrake_session::Text(b"Alric's Game".to_vec()),
        3453,
    );
    m.set_metaserver_startup_target(target);
    let active_ms = m.metaserver_settings().cloned().unwrap_or_default();
    let active_host = m.metaserver_active_host();
    let connect_action =
        crate::metaserver::resolve_startup_connect_action(&args, &active_ms, &active_host, None);
    let _ = m.act(Action::Multiplayer);
    if let Some(action) = connect_action {
        let _ = m.metaserver_action(action);
    }

    assert_eq!(
        m.session.metaserver_startup_target(),
        Some(&MetaserverStartupTarget {
            room_id: Some(2),
            action: MetaserverStartupAction::JoinGame {
                host_user_id: Some(42),
                game_name: None,
            },
        })
    );
    assert!(matches!(
        m.session.metaserver_screen(),
        Some(MetaserverScreen::Connecting(_))
    ));
    let reqs = m.drain_metaserver_requests();
    assert!(
        !reqs
            .iter()
            .any(|r| matches!(r, MetaserverRequest::SaveSettings(_)))
    );
    assert_eq!(m.metaserver_settings(), Some(&original_ms));
}
