use super::*;
use clap::Parser;

#[test]
fn tfl_non_menu_startup_requires_map() {
    let args = Args::parse_from([
        "mandrake",
        "--game",
        "tfl",
        "--mesh",
        "01",
        "--tfl-data",
        "/nonexistent",
    ]);
    assert!(!opens_menus(&args));
    let setup = SceneSetup {
        audio: None,
        view: ViewSettings::of(&args),
        menu_filter: InterfaceFilter::Nearest,
        cutscene_filter: InterfaceFilter::Nearest,
    };
    let err = TflApp::new(&args, setup, None, None, Controls::default())
        .err()
        .expect("non-menu startup without map must error");
    assert!(err.to_string().contains("no map loaded"), "{err}");
}

fn tfl_hosted_playing_metaserver_session() -> mandrake_session::Session {
    use mandrake_net::metaserver::client::MetaserverEvent;
    use mandrake_net::metaserver::wire::{DEFAULT_LOGIN_PORT, RoomInfo};
    use mandrake_net::tfl::NO_PLUGIN;
    use mandrake_session::metaserver::{MetaserverAction, MetaserverConfig, MetaserverSettings};
    use mandrake_session::net::{CODE_START, NetEvent, NetSettings, Networking};
    use mandrake_session::tfl::{TflGame, TflPrefs};
    use mandrake_session::{Action, GameEvent, Screen, Session, Text};
    use mandrake_tag::TagArchive;

    let archive = TagArchive::from_tfl_tags("synthetic", Vec::new());
    let game = TflGame::with(
        std::path::Path::new("/nonexistent"),
        archive,
        TflPrefs::default(),
        None,
    );
    let mut session = Session::new_tfl(game, None, [0x1122_3344, NO_PLUGIN]);
    let mut net_settings = NetSettings::default();
    net_settings.set_name(&Text(b"Alric".to_vec()));
    net_settings.set_team(&Text(b"Legion".to_vec()));
    session.game_event(GameEvent::Net(NetEvent::Available(Box::new(Networking {
        settings: net_settings,
        plugins: Vec::new(),
        foundation_checksum: 0,
        allow_downloads: false,
        server: None,
    }))));
    session.enable_metaserver(MetaserverConfig {
        settings: MetaserverSettings::default(),
        installed_plugins: Vec::new(),
        active_plugin: None,
        default_host: "meta.invalid".to_owned(),
        default_port: DEFAULT_LOGIN_PORT,
        room_names: std::collections::BTreeMap::new(),
    });
    session.act(Action::Multiplayer);
    session.metaserver_action(MetaserverAction::Connect {
        login: Text(b"Alric".to_vec()),
        password: Text(b"sword".to_vec()),
        guest: false,
        save_password: false,
        update_appearance: false,
    });
    let _ = session.drain_metaserver_requests();
    session.metaserver_wire_event(MetaserverEvent::LoggedIn {
        user_id: 101,
        order_id: 0,
    });
    session.metaserver_wire_event(MetaserverEvent::RoomList(vec![RoomInfo {
        room_id: 1,
        player_count: 1,
        host_ip: 0,
        port: 6322,
        game_count: 0,
        room_type: 1,
        room_flags: 0,
        unused: [0; 4],
    }]));
    let _ = session.drain_metaserver_requests();
    session.metaserver_wire_event(MetaserverEvent::RoomEntered {
        room_id: 1,
        user_id: 101,
        max_players_per_room: 64,
    });
    let _ = session.drain_metaserver_requests();

    session.metaserver_action(MetaserverAction::HostGame {
        name: Text(b"TFL Host Quit".to_vec()),
        password: Text::default(),
        port: 3453,
        autohost: false,
    });
    let _ = session.take_requests();
    let _ = session.drain_metaserver_requests();
    session.game_event(GameEvent::Net(NetEvent::Listening));
    let _ = session.drain_metaserver_requests();
    session.game_event(GameEvent::Net(NetEvent::Configuration(CODE_START)));
    let _ = session.drain_metaserver_requests();
    session.game_event(GameEvent::Loaded);
    session.game_event(GameEvent::Net(NetEvent::AllSynced));
    let _ = session.drain_metaserver_requests();
    assert!(matches!(
        session.screen(),
        Screen::Playing { overlay: None }
    ));
    session.act(Action::OpenPause);
    assert!(matches!(
        session.screen(),
        Screen::Playing {
            overlay: Some(mandrake_session::Overlay::Paused(_))
        }
    ));
    session
}

#[test]
fn tfl_host_quit_reports_score_before_game_remove_and_deduplicates() {
    use mandrake_net::metaserver::wire::GameScorePacket;
    use mandrake_session::metaserver::{MetaserverRequest, MetaserverScreen};
    use mandrake_session::{Action, Screen};

    struct Harness {
        session: mandrake_session::Session,
        score_reported_for_match: bool,
        emitted: Vec<MetaserverRequest>,
    }

    let mut h = Harness {
        session: tfl_hosted_playing_metaserver_session(),
        score_reported_for_match: false,
        emitted: Vec::new(),
    };

    // Joiner path must not report a score.
    assert!(!report_metaserver_score_once(
        &mut h.session,
        &mut h.score_reported_for_match,
        false,
        || GameScorePacket {
            game_id: 700,
            ..GameScorePacket::default()
        },
    ));
    assert!(!h.score_reported_for_match);
    assert!(h.session.drain_metaserver_requests().is_empty());

    apply_tfl_quit_actions(
        &mut h,
        [Action::QuitToMenu],
        |h| {
            if report_metaserver_score_once(
                &mut h.session,
                &mut h.score_reported_for_match,
                true,
                || GameScorePacket {
                    game_id: 700,
                    ..GameScorePacket::default()
                },
            ) {
                h.emitted.extend(h.session.drain_metaserver_requests());
            }
        },
        |h, action| h.session.act(action),
    );
    h.emitted.extend(h.session.drain_metaserver_requests());

    assert!(h.score_reported_for_match);
    assert!(matches!(h.session.screen(), Screen::MainMenu(_)));
    assert!(matches!(
        h.session.metaserver_screen(),
        Some(MetaserverScreen::Room(_))
    ));
    assert!(!h.session.active_game_is_metaserver());

    let score_pos = h
        .emitted
        .iter()
        .position(|r| matches!(r, MetaserverRequest::SendGameScore(s) if s.game_id == 700))
        .expect("SendGameScore must be emitted on TFL host quit");
    let remove_pos = h
        .emitted
        .iter()
        .position(|r| matches!(r, MetaserverRequest::SyncGameRemove))
        .expect("SyncGameRemove must be emitted on TFL host quit");
    assert!(
        score_pos < remove_pos,
        "SendGameScore ({score_pos}) must precede SyncGameRemove ({remove_pos})"
    );
    assert_eq!(
        h.emitted
            .iter()
            .filter(|r| matches!(r, MetaserverRequest::SendGameScore(_)))
            .count(),
        1
    );

    // Second report in the same match is suppressed even while active_game is still live,
    // and resetting the flag on a new match allows reporting again.
    let mut session = tfl_hosted_playing_metaserver_session();
    let mut reported = false;
    assert!(report_metaserver_score_once(
        &mut session,
        &mut reported,
        true,
        || GameScorePacket {
            game_id: 701,
            ..GameScorePacket::default()
        },
    ));
    assert!(!report_metaserver_score_once(
        &mut session,
        &mut reported,
        true,
        || GameScorePacket {
            game_id: 701,
            ..GameScorePacket::default()
        },
    ));
    let first_match = session.drain_metaserver_requests();
    assert_eq!(
        first_match
            .iter()
            .filter(|r| matches!(r, MetaserverRequest::SendGameScore(_)))
            .count(),
        1
    );

    reported = false;
    assert!(report_metaserver_score_once(
        &mut session,
        &mut reported,
        true,
        || GameScorePacket {
            game_id: 702,
            ..GameScorePacket::default()
        },
    ));
    let next_match = session.drain_metaserver_requests();
    assert_eq!(
        next_match
            .iter()
            .filter(|r| matches!(r, MetaserverRequest::SendGameScore(s) if s.game_id == 702))
            .count(),
        1
    );
}

fn synthetic_tfl_gor_bytes(
    name: &str,
    checksum: u32,
    tags: &[(&[u8; 4], &[u8; 4], &[u8])],
) -> Vec<u8> {
    let mut out = vec![0u8; mandrake_tag::tfl::GorHeader::DATA_START as usize];
    let mut dir = Vec::new();
    for (group, id, data) in tags {
        let mut e = [0u8; mandrake_tag::tfl::GorTagHeader::SIZE];
        e[..4].copy_from_slice(&id[..]);
        e[0x20..0x24].copy_from_slice(&group[..]);
        e[0x24..0x28].copy_from_slice(&id[..]);
        e[0x2a..0x2c].copy_from_slice(&1u16.to_be_bytes());
        e[0x30..0x34].copy_from_slice(&(out.len() as u32).to_be_bytes());
        e[0x34..0x38].copy_from_slice(&(data.len() as u32).to_be_bytes());
        e[0x3c..0x40].copy_from_slice(b"myth");
        out.extend_from_slice(data);
        dir.extend_from_slice(&e);
    }
    let dir_off = out.len() as u32;
    out[0..2].copy_from_slice(&1u16.to_be_bytes());
    out[2..4].copy_from_slice(&1u16.to_be_bytes());
    let name_bytes = name.as_bytes();
    let copy_len = name_bytes.len().min(31);
    out[4..4 + copy_len].copy_from_slice(&name_bytes[..copy_len]);
    out[0x24..0x28].copy_from_slice(&checksum.to_be_bytes());
    out[0x28..0x2c].copy_from_slice(&dir_off.to_be_bytes());
    out[0x2c..0x2e].copy_from_slice(&(tags.len() as u16).to_be_bytes());
    out[0x2e..0x30].copy_from_slice(&(mandrake_tag::tfl::GorTagHeader::SIZE as u16).to_be_bytes());
    out.extend_from_slice(&dir);
    out
}

fn synthetic_tfl_map(archive: mandrake_tag::TagArchive) -> TflMap {
    let tfl_mesh = mandrake_tag::tfl::TflMesh {
        landscape_tag: FourCC(*b"00tm"),
        media_tag: None,
        submesh_w: 4,
        submesh_h: 4,
        cell_width: 64,
        cell_height: 64,
        cells: Vec::new(),
        palettes: Vec::new(),
        markers: Vec::new(),
        ambient_sound_tag: None,
        map_action_count: 0,
        string_list_tag: None,
        postgame_tag: None,
        pregame_tag: None,
        overhead_tag: None,
        next_mesh_tag: None,
    };
    let mesh = mandrake_tag::MeshTag {
        mesh_id: FourCC(*b"00tm"),
        landscape_tag: FourCC(*b"00tm"),
        media_tag: FourCC(*b"00tm"),
        submesh_w: 4,
        submesh_h: 4,
        cell_width: 64,
        cell_height: 64,
        total_cells: 0,
        mesh_offset: 0,
        mesh_size: 0,
        cells: Vec::new(),
        palette_count: 0,
        palette_offset: 0,
        marker_count: 0,
        marker_offset: 0,
        palettes: Vec::new(),
        markers: Vec::new(),
        string_list_tag: None,
        overhead_tag: None,
        pregame_story_tag: None,
        postgame_tag: None,
        next_mesh_id: None,
        landscape_shading: Default::default(),
        reverb: None,
    };
    TflMap {
        tfl_mesh,
        mesh,
        mesh_name: "Test TFL Map".to_owned(),
        texture: None,
        water_color_texture: None,
        landscape_blend_table: None,
        archive,
        film: None,
        film_bytes: None,
        active_plugin: None,
    }
}

#[test]
fn tfl_plugins_reports_mounted_external_gor_and_addon_checksums() {
    use crate::dev_console::{DevConsoleHost, PluginInfo};

    let vfs = mandrake_common::MemoryVfs::new();
    vfs.insert(
        "tfl/tags/ARTSOUND.GOR",
        synthetic_tfl_gor_bytes("artsound.gor", 0x1111_0001, &[(b"soun", b"0801", b"pcm")]),
    );
    vfs.insert(
        "tfl/tags/TAGS.GOR",
        synthetic_tfl_gor_bytes("tags.gor", 0x1111_0002, &[(b"mesh", b"00tm", b"cells")]),
    );
    vfs.insert(
        "tfl/tags/PRIVATE.GOR",
        synthetic_tfl_gor_bytes("private.gor", 0x1111_0003, &[(b"stli", b"inmn", b"ok\0")]),
    );
    vfs.insert(
        "tfl/tags/plugins/bagrada_tfl.gor",
        synthetic_tfl_gor_bytes(
            "Bagrada TFL",
            0x89ab_cdef,
            &[(b"mesh", b"00tm", b"plugin cells")],
        ),
    );

    let addon_header = mandrake_tag::SBMonoHeader {
        r#type: mandrake_tag::tag_files::TYPE_ADDON,
        version: 1,
        name: mandrake_tag::encode_c_string("TFL HD Sprites"),
        description: [0; 64],
        entry_tag_count: 0,
        tag_list_count: 0,
        checksum: 0x4242_1337u32.to_be_bytes(),
        flags: 0,
        size: mandrake_tag::SBMonoHeader::SIZE as u32,
        header_checksum: [0; 4],
        padding: [0; 4],
        signature: mandrake_tag::SBMonoHeader::SIG_MTH2,
    };
    let addon_bytes = mandrake_tag::write_monolith(&addon_header, &[], &[]).unwrap();
    vfs.insert("tfl/plugins/tfl_hd_pack", addon_bytes);

    let stock_archive = mandrake_tag::tag_files::open_tfl_tags_with_plugin_in_vfs(
        &vfs,
        std::path::Path::new("tfl"),
        None,
    )
    .unwrap();
    let plugin_archive = mandrake_tag::tag_files::open_tfl_tags_with_plugin_in_vfs(
        &vfs,
        std::path::Path::new("tfl"),
        Some(std::path::Path::new("tfl/tags/plugins/bagrada_tfl.gor")),
    )
    .unwrap();
    let addon_archive = mandrake_tag::TagArchive::open(&vfs, "tfl/plugins/tfl_hd_pack").unwrap();

    let args = Args::parse_from([
        "mandrake",
        "--game",
        "tfl",
        "--mesh",
        "00tm",
        "--tfl-data",
        "/nonexistent",
        "--plugin",
        "MissingCliPlugin",
    ]);
    let setup_for = |a: &Args| SceneSetup {
        audio: None,
        view: ViewSettings::of(a),
        menu_filter: InterfaceFilter::Nearest,
        cutscene_filter: InterfaceFilter::Nearest,
    };

    let stock_app = TflApp::new(
        &args,
        setup_for(&args),
        synthetic_tfl_map(stock_archive),
        None,
        Controls::default(),
    )
    .unwrap();
    assert!(stock_app.plugins().is_empty());

    let mounted_archive = plugin_archive.with_overrides(vec![addon_archive]);
    let plugin_app = TflApp::new(
        &args,
        setup_for(&args),
        synthetic_tfl_map(mounted_archive),
        None,
        Controls::default(),
    )
    .unwrap();
    assert_eq!(
        plugin_app.plugins(),
        vec![
            PluginInfo {
                name: "Bagrada TFL".to_owned(),
                checksum: 0x89ab_cdef,
            },
            PluginInfo {
                name: "TFL HD Sprites".to_owned(),
                checksum: 0x4242_1337,
            },
        ]
    );
}

#[test]
fn tfl_confined_cursor_on_leave_gates_fullscreen_focus_console_and_menus() {
    use crate::app::game_scene::FrameScene;

    let args = Args::parse_from([
        "mandrake",
        "--game",
        "tfl",
        "--mesh",
        "00tm",
        "--tfl-data",
        "/nonexistent",
    ]);
    let setup = SceneSetup {
        audio: None,
        view: ViewSettings::of(&args),
        menu_filter: InterfaceFilter::Nearest,
        cutscene_filter: InterfaceFilter::Nearest,
    };
    let mut controls = Controls::default();
    controls.options.confine_cursor = true;
    let mut app = TflApp::new(
        &args,
        setup,
        synthetic_tfl_map(mandrake_tag::TagArchive::from_tfl_tags("test", Vec::new())),
        None,
        controls,
    )
    .unwrap();
    app.size = (1920, 1080);
    app.mouse = Some((1918, 240));

    assert_eq!(app.confined_cursor_on_leave(true), Some((1919.0, 240.0)));
    assert_eq!(app.confined_cursor_on_leave(false), None);

    app.controls.options.confine_cursor = false;
    assert_eq!(app.confined_cursor_on_leave(true), None);
    app.controls.options.confine_cursor = true;

    app.window_event(&WindowEvent::Focused(false), (1920, 1080));
    app.mouse = Some((1918, 240));
    assert_eq!(app.confined_cursor_on_leave(true), None);
    app.window_event(&WindowEvent::Focused(true), (1920, 1080));
    assert_eq!(app.confined_cursor_on_leave(true), Some((1919.0, 240.0)));

    app.dev_console.open();
    assert_eq!(app.confined_cursor_on_leave(true), None);
    app.dev_console.close();

    let saved_game = app.game.take();
    assert_eq!(app.confined_cursor_on_leave(true), None);
    app.game = saved_game;
    assert_eq!(app.confined_cursor_on_leave(true), Some((1919.0, 240.0)));
}

#[test]
fn tfl_net_menu_tracks_metaserver_game_name_on_player_save() {
    use mandrake_session::net::NetSettings;
    use mandrake_session::{Request, Text};

    assert_eq!(
        crate::metaserver::default_metaserver_game_name(&NetSettings::default()),
        Text::default()
    );

    let archive = std::sync::Arc::new(mandrake_tag::TagArchive::from_tfl_tags("test", Vec::new()));
    let mut net = crate::tfl_net::menu::TflMenuNet::new_with_options(
        archive,
        true,
        None,
        None,
        mandrake_net::tfl::TflWireMode::Mandrake,
        None,
    );
    let mut initial = NetSettings {
        port: 3453,
        ..NetSettings::default()
    };
    initial.set_name(&Text(b"Alric".to_vec()));
    net.set_host_defaults(
        initial.port,
        crate::metaserver::default_metaserver_game_name(&initial),
    );
    assert_eq!(net.host_port(), 3453);
    assert_eq!(net.host_game_name(), &Text(b"Alric's Game".to_vec()));

    let mut updated = NetSettings {
        port: 3459,
        ..NetSettings::default()
    };
    updated.set_name(&Text(b"Rabican".to_vec()));
    let _ = net.perform(Request::SaveNetPlayer(updated), None, true);
    assert_eq!(net.host_port(), 3459);
    assert_eq!(net.host_game_name(), &Text(b"Rabican's Game".to_vec()));
}

#[test]
fn tfl_menus_startup_activates_cli_tfl_plugin_and_restores_stock_on_switch() {
    use mandrake_session::net::{NetEvent, NetRequest};
    use mandrake_session::tfl::LEVEL_SOLO;
    use mandrake_session::{Action, Request, Screen};
    use mandrake_tag::tfl::gor::{GorHeader, GorTagHeader};

    type GorTagSpec<'a> = ([u8; 4], [u8; 4], &'a str, u16, &'a [u8]);

    fn build_gor(name: &str, checksum: u32, gor_type: u16, tags: &[GorTagSpec<'_>]) -> Vec<u8> {
        let mut out = vec![0u8; GorHeader::DATA_START as usize];
        let mut dir = Vec::new();
        for &(group, id, tag_name, version, payload) in tags {
            let mut entry = [0u8; GorTagHeader::SIZE];
            let nb = tag_name.as_bytes();
            let nlen = nb.len().min(31);
            entry[..nlen].copy_from_slice(&nb[..nlen]);
            entry[0x20..0x24].copy_from_slice(&group);
            entry[0x24..0x28].copy_from_slice(&id);
            entry[0x2a..0x2c].copy_from_slice(&version.to_be_bytes());
            entry[0x30..0x34].copy_from_slice(&(out.len() as u32).to_be_bytes());
            entry[0x34..0x38].copy_from_slice(&(payload.len() as u32).to_be_bytes());
            entry[0x3c..0x40].copy_from_slice(&GorTagHeader::SIGNATURE.0);
            out.extend_from_slice(payload);
            dir.extend_from_slice(&entry);
        }
        let dir_off = out.len() as u32;
        out[0..2].copy_from_slice(&gor_type.to_be_bytes());
        out[2..4].copy_from_slice(&1u16.to_be_bytes());
        let nb = name.as_bytes();
        let nlen = nb.len().min(31);
        out[4..4 + nlen].copy_from_slice(&nb[..nlen]);
        out[0x24..0x28].copy_from_slice(&checksum.to_be_bytes());
        out[0x28..0x2c].copy_from_slice(&dir_off.to_be_bytes());
        out[0x2c..0x2e].copy_from_slice(&(tags.len() as u16).to_be_bytes());
        out[0x2e..0x30].copy_from_slice(&(GorTagHeader::SIZE as u16).to_be_bytes());
        out.extend_from_slice(&dir);
        out
    }

    fn mesh_payload(flags: u32, names: &[u8; 4]) -> Vec<u8> {
        let mut d = vec![0u8; 0x110];
        d[0x4c..0x50].copy_from_slice(&flags.to_be_bytes());
        d[0x8c..0x90].copy_from_slice(names);
        d
    }

    let tmp = std::env::temp_dir().join(format!(
        "mandrake_tfl_menus_cli_plugin_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let tags_dir = tmp.join("tags");
    let plugins_dir = tags_dir.join("plugins");
    std::fs::create_dir_all(&plugins_dir).unwrap();

    let private_checksum = 0x22cb_50e1;
    let plugin_checksum = 0xcafe_babe;
    let stock_mesh = mesh_payload(LEVEL_SOLO, b"st01");
    let plugin_mesh = mesh_payload(LEVEL_SOLO, b"pl01");

    std::fs::write(
        tags_dir.join("ARTSOUND.GOR"),
        build_gor(
            "ARTSOUND",
            0x1111_0000,
            0,
            &[(*b"soun", *b"s001", "snd", 1, &[1, 2, 3, 4])],
        ),
    )
    .unwrap();
    std::fs::write(
        tags_dir.join("TAGS.GOR"),
        build_gor(
            "TAGS",
            0x0000_2222,
            0,
            &[
                (*b"mesh", *b"ambu", "01 crow's bridge", 7, &stock_mesh),
                (*b"stli", *b"st01", "st01", 1, b"Crow's Bridge\0"),
            ],
        ),
    )
    .unwrap();
    std::fs::write(
        tags_dir.join("PRIVATE.GOR"),
        build_gor(
            "PRIVATE",
            private_checksum,
            0,
            &[(*b"text", *b"t001", "priv", 1, b"hi")],
        ),
    )
    .unwrap();
    let plugin_path = plugins_dir.join("FallenCampaign.gor");
    std::fs::write(
        &plugin_path,
        build_gor(
            "Fallen Campaign",
            plugin_checksum,
            1,
            &[
                (*b"mesh", *b"zm01", "zm01 Prologue", 7, &plugin_mesh),
                (*b"stli", *b"pl01", "pl01", 1, b"~ Prologue ~\0"),
            ],
        ),
    )
    .unwrap();

    let args = Args::parse_from([
        "mandrake",
        "--game",
        "tfl",
        "--tfl-data",
        &tmp.to_string_lossy(),
        "--tfl-plugin",
        "FallenCampaign.gor",
    ]);
    let mut menus = Menus::new(&tmp, &args, None, None).expect("open TFL menus with plugin");

    assert_eq!(menus.session.tfl_data()[1], plugin_checksum);
    assert_eq!(
        menus.session.tfl().unwrap().active_plugin_path(),
        Some(plugin_path.as_path())
    );

    menus.session.act(Action::NewGame {
        all_levels: false,
        include_secret: false,
    });
    let Screen::NewGame(ng) = menus.session.screen() else {
        panic!("expected NewGame");
    };
    assert!(ng.levels.iter().any(|l| l.mesh == FourCC(*b"zm01")));
    assert_eq!(ng.level, Some(FourCC(*b"zm01")));

    let described = menus.net.perform(
        Request::DescribeNetGame(Box::new(mandrake_session::films::FilmGame {
            mesh: FourCC(*b"zm01"),
            ..Default::default()
        })),
        None,
        false,
    );
    assert!(matches!(
        described.as_slice(),
        [NetEvent::GameDescribed(g)] if g.map_name.as_ref().is_some_and(|n| n.0 == b"~ Prologue ~")
    ));

    menus.net.perform(
        Request::Net(NetRequest::SwitchTflPlugin(private_checksum)),
        None,
        false,
    );
    let described_after_stock = menus.net.perform(
        Request::DescribeNetGame(Box::new(mandrake_session::films::FilmGame {
            mesh: FourCC(*b"zm01"),
            ..Default::default()
        })),
        None,
        false,
    );
    assert!(matches!(
        described_after_stock.as_slice(),
        [NetEvent::GameDescribed(g)] if g.map_name.is_none()
    ));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn tfl_menus_metaserver_startup_arms_target_and_uses_shared_m2_fallback() {
    use mandrake_session::metaserver::{MetaserverStartupAction, MetaserverStartupTarget};
    use mandrake_session::{MetaserverScreen, MetaserverSettings, NetScreen, Screen, Text};
    use mandrake_tag::tfl::gor::{GorHeader, GorTagHeader};

    fn minimal_gor(name: &str, checksum: u32) -> Vec<u8> {
        let mut out = vec![0u8; GorHeader::DATA_START as usize];
        let mut entry = [0u8; GorTagHeader::SIZE];
        entry[0..3].copy_from_slice(b"tag");
        entry[0x20..0x24].copy_from_slice(b"text");
        entry[0x24..0x28].copy_from_slice(b"t001");
        entry[0x2a..0x2c].copy_from_slice(&1u16.to_be_bytes());
        entry[0x30..0x34].copy_from_slice(&(out.len() as u32).to_be_bytes());
        entry[0x34..0x38].copy_from_slice(&2u32.to_be_bytes());
        entry[0x3c..0x40].copy_from_slice(&GorTagHeader::SIGNATURE.0);
        out.extend_from_slice(b"hi");
        let dir_off = out.len() as u32;
        out[2..4].copy_from_slice(&1u16.to_be_bytes());
        let nb = name.as_bytes();
        out[4..4 + nb.len().min(31)].copy_from_slice(&nb[..nb.len().min(31)]);
        out[0x24..0x28].copy_from_slice(&checksum.to_be_bytes());
        out[0x28..0x2c].copy_from_slice(&dir_off.to_be_bytes());
        out[0x2c..0x2e].copy_from_slice(&1u16.to_be_bytes());
        out[0x2e..0x30].copy_from_slice(&(GorTagHeader::SIZE as u16).to_be_bytes());
        out.extend_from_slice(&entry);
        out
    }

    let tmp = std::env::temp_dir().join(format!(
        "mandrake_tfl_ms_startup_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let tags_dir = tmp.join("tags");
    std::fs::create_dir_all(&tags_dir).unwrap();
    for (file, csum) in [
        ("ARTSOUND.GOR", 0x1111_0000),
        ("TAGS.GOR", 0x0000_2222),
        ("PRIVATE.GOR", 0x22cb_50e1),
    ] {
        std::fs::write(tags_dir.join(file), minimal_gor(file, csum)).unwrap();
    }

    let profile_path = tmp.join("net_profile.toml");
    let empty_args = Args::parse_from([
        "mandrake",
        "--game",
        "tfl",
        "--tfl-data",
        &tmp.to_string_lossy(),
        "--metaserver-room",
        "2",
        "--metaserver-join-host",
        "88",
    ]);
    let mut unauth_menus =
        Menus::new_with_net_profile(&tmp, &empty_args, None, None, Some(profile_path.clone()))
            .expect("open TFL menus without saved credentials");
    assert_eq!(
        unauth_menus.session.metaserver_startup_target(),
        Some(&MetaserverStartupTarget {
            room_id: Some(2),
            action: MetaserverStartupAction::JoinGame {
                host_user_id: Some(88),
                game_name: None,
            },
        })
    );
    let _ = unauth_menus.frame();
    assert!(matches!(
        unauth_menus.session.screen(),
        Screen::Net(NetScreen::Player(_))
    ));
    assert!(unauth_menus.session.metaserver_screen().is_none());
    assert!(!profile_path.exists());

    let mut shared_m2 = MetaserverSettings {
        login: Text(b"Balin".to_vec()),
        save_password: true,
        host_override: Some("127.0.0.1:1".to_owned()),
        ..MetaserverSettings::default()
    };
    shared_m2.set_password_plaintext(b"secretpw");
    crate::settings::save_metaserver_settings(&profile_path, &shared_m2).unwrap();
    let before_disk = std::fs::read_to_string(&profile_path).unwrap();

    let fallback_args = Args::parse_from([
        "mandrake",
        "--game",
        "tfl",
        "--tfl-data",
        &tmp.to_string_lossy(),
        "--metaserver-host",
        "127.0.0.1:1",
        "--metaserver-room",
        "3",
        "--metaserver-host-game",
    ]);
    let mut auto_menus =
        Menus::new_with_net_profile(&tmp, &fallback_args, None, None, Some(profile_path.clone()))
            .expect("open TFL menus with shared Myth II metaserver profile");
    let _ = auto_menus.frame();
    assert!(matches!(
        auto_menus.session.metaserver_screen(),
        Some(MetaserverScreen::Connecting(_) | MetaserverScreen::Error(_, _))
    ));
    let after_disk = std::fs::read_to_string(&profile_path).unwrap();
    assert_eq!(
        before_disk, after_disk,
        "transient shared-credential auto-connect must not modify net_profile.toml"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn tfl_app_game_tick_reports_none_without_active_sim_and_some_with_live_game() {
    use crate::app::game_scene::GameScene;

    let args = Args::parse_from([
        "mandrake",
        "--game",
        "tfl",
        "--mesh",
        "00tm",
        "--tfl-data",
        "/nonexistent",
    ]);
    let setup = SceneSetup {
        audio: None,
        view: ViewSettings::of(&args),
        menu_filter: InterfaceFilter::Nearest,
        cutscene_filter: InterfaceFilter::Nearest,
    };
    let map = synthetic_tfl_map(mandrake_tag::TagArchive::from_tfl_tags("test", Vec::new()));
    let mut app = TflApp::new(&args, setup, map, None, Controls::default()).unwrap();
    assert_eq!(app.game_tick(), None);

    if let Some(view) = app.game.as_mut() {
        let solo_game = tfl_live::film::SoloGame::now(FourCC::new(*b"00tm"), 2);
        let (live, replay) = tfl_live::TflLive::start_with_plugin(
            std::path::Path::new("/nonexistent"),
            &mut view.map,
            solo_game,
            &tfl_live::TflCarry::default(),
            None,
            None,
        );
        view.replay = replay;
        view.live = Some(Live::start(
            view,
            LiveGame::Solo(live),
            &args,
            None,
            (FourCC::new(*b"00tm"), 2),
        ));
    }
    assert_eq!(app.game_tick(), Some(0));

    app.game = None;
    assert_eq!(app.game_tick(), None);
}
