use mandrake_common::FourCC;
use mandrake_common::game_options;
use mandrake_net::lobby::{ChatTo, FLAG_NO_TEAM_CHANGE};
use mandrake_net::metaserver::wire::{
    DEFAULT_LOGIN_PORT, GameAuxData, GameListEntry, MetaserverGameBlob, MetaserverPlayerData,
    PlayerAuxData, RoomInfo, verb,
};
use mandrake_net::ours::{BOT_MARK, CLIENT_MARK, SERVER_MARK};
use mandrake_session::catalog::{Campaign, Catalog, ENTRY_NET_MASK, ListEntry};
use mandrake_session::chat_commands::{self, BOTS_DEDICATED_ONLY, DotCommand};
use mandrake_session::m3::{M3Game, M3Prefs};
use mandrake_session::metaserver::{
    DEFAULT_METASERVER_PLUGIN, GAME_FLAG_CLOSED, MetaserverAction, MetaserverConfig,
    MetaserverEvent, MetaserverPlugin, MetaserverRequest, MetaserverSettings,
};
use mandrake_session::net::{
    CODE_START, ChatKind, GameKind, M3_HOST_OBSERVER, NetEvent, NetRequest, NetScreen, NetSettings,
    Networking, PlayerData, host_description,
};
use mandrake_session::tfl::{TflGame, TflPrefs};
use mandrake_session::{Action, GameEvent, Progress, Request, Screen, Session, Text};
use mandrake_tag::TagArchive;
use mandrake_tag::header::{SBEntryTag, SBMonoHeader, SBTagHeader, encode_c_string};
use mandrake_tag::tfl::gor::{GorHeader, GorTagHeader};

fn text(s: &str) -> Text {
    Text(s.as_bytes().to_vec())
}

fn myth2_catalog() -> Catalog {
    Catalog {
        campaigns: Vec::new(),
        net_mapsets: vec![Campaign {
            name: text("Myth II"),
            checksum: -1,
            plugins: Vec::new(),
            entries: vec![
                ListEntry {
                    mesh: FourCC(*b"85gi"),
                    name: text("Gimble in the Wabe"),
                    flags: ENTRY_NET_MASK | 0x2_0000,
                    order: 1,
                    extra_flags: 0,
                    plugin_checksum: -1,
                },
                ListEntry {
                    mesh: FourCC(*b"10ph"),
                    name: text("The Pools of Iron"),
                    flags: ENTRY_NET_MASK | 0x2_0000,
                    order: 2,
                    extra_flags: 0,
                    plugin_checksum: -1,
                },
            ],
        }],
        net_max_teams: vec![((-1, FourCC(*b"85gi")), 6), ((-1, FourCC(*b"10ph")), 4)],
        m3_virtual_plugins: Vec::new(),
        levels: Vec::new(),
        listed_plugins: Vec::new(),
        difficulties: Vec::new(),
        ..Catalog::default()
    }
}

fn make_tfl_session() -> Session {
    let mut gor = vec![0u8; GorHeader::DATA_START as usize];
    let mut mesh_payload = vec![0xffu8; 0x110];
    mesh_payload[0x4c..0x50].copy_from_slice(&1u32.to_be_bytes());
    mesh_payload[0x54..0x58].copy_from_slice(&4i32.to_be_bytes());
    let mut entry = [0u8; GorTagHeader::SIZE];
    entry[..12].copy_from_slice(b"58cm carnage");
    entry[0x20..0x24].copy_from_slice(b"mesh");
    entry[0x24..0x28].copy_from_slice(b"58cm");
    entry[0x2a..0x2c].copy_from_slice(&1u16.to_be_bytes());
    entry[0x30..0x34].copy_from_slice(&(gor.len() as u32).to_be_bytes());
    entry[0x34..0x38].copy_from_slice(&(mesh_payload.len() as u32).to_be_bytes());
    entry[0x3c..0x40].copy_from_slice(&GorTagHeader::SIGNATURE.0);
    gor.extend_from_slice(&mesh_payload);
    let dir_off = gor.len() as u32;
    gor[2..4].copy_from_slice(&1u16.to_be_bytes());
    gor[4..12].copy_from_slice(b"TAGS.GOR");
    gor[0x24..0x28].copy_from_slice(&0x1234_5678u32.to_be_bytes());
    gor[0x28..0x2c].copy_from_slice(&dir_off.to_be_bytes());
    gor[0x2c..0x2e].copy_from_slice(&1u16.to_be_bytes());
    gor[0x2e..0x30].copy_from_slice(&(GorTagHeader::SIZE as u16).to_be_bytes());
    gor[0x3c..0x40].copy_from_slice(&GorTagHeader::SIGNATURE.0);
    gor.extend_from_slice(&entry);

    let archive = TagArchive::from_bytes(gor).unwrap();
    let game = TflGame::with(
        std::path::Path::new("."),
        archive,
        TflPrefs::default(),
        None,
    );
    Session::new_tfl(game, Some(Progress::default()), [0x1111_2222, 0x3333_4444])
}

fn make_m3_session() -> Session {
    let mut mesh_data = vec![0u8; 0x260];
    mesh_data[0x4c..0x50].copy_from_slice(&0x0010_0fffu32.to_be_bytes());
    mesh_data[0x54..0x58].copy_from_slice(&4i32.to_be_bytes());
    let data_offset = SBMonoHeader::SIZE + SBEntryTag::SIZE + SBTagHeader::SIZE;
    let total_size = data_offset + mesh_data.len();
    let mut raw = Vec::new();
    SBMonoHeader {
        r#type: 0,
        version: 2,
        name: encode_c_string("small.tag"),
        description: encode_c_string(""),
        entry_tag_count: 1,
        tag_list_count: 1,
        checksum: 0x8dd8_5b9cu32.to_be_bytes(),
        flags: 1,
        size: total_size as u32,
        header_checksum: [0; 4],
        padding: [0; 4],
        signature: SBMonoHeader::SIG_DNG2,
    }
    .write(&mut raw)
    .unwrap();
    let mut display_name = [0u8; 32];
    display_name[..8].copy_from_slice(b"Carnage!");
    SBEntryTag {
        tag_id: FourCC(*b"20ca"),
        reserved1: [0; 12],
        internal_name: encode_c_string("20ca"),
        display_name,
        description: [0; 32],
    }
    .write(&mut raw)
    .unwrap();
    SBTagHeader {
        identifier: 0,
        flags: 0,
        tag_type_idx: 0,
        name: encode_c_string("20ca"),
        tag_type: FourCC(*b"mesh"),
        tag_id: FourCC(*b"20ca"),
        tag_data_offset: data_offset as i32,
        tag_data_size: mesh_data.len() as i32,
        user_data: 0,
        version: 2,
        destination: 0,
        owner_index: 0,
        signature: SBTagHeader::SIGNATURE,
    }
    .write(&mut raw)
    .unwrap();
    raw.extend_from_slice(&mesh_data);

    let archive = std::sync::Arc::new(TagArchive::from_bytes(raw).unwrap());
    let m3 = M3Game::with_shared_archive(
        std::path::Path::new("."),
        archive,
        M3Prefs::default(),
        None,
        None,
    );
    let mut s = Session::new_m3(m3, Some(Progress::default()));
    s.set_m3_net(0x8dd8_5b9c);
    s
}

fn enable_net(session: &mut Session, foundation_checksum: u32) {
    let mut settings = NetSettings::default();
    settings.set_name(&text("Alric"));
    settings.set_team(&text("Legion"));
    session.game_event(GameEvent::Net(NetEvent::Available(Box::new(Networking {
        settings,
        plugins: Vec::new(),
        foundation_checksum,
        allow_downloads: false,
        server: None,
    }))));
    let _ = session.take_requests();
}

fn connect_session_to_metaserver_room(session: &mut Session, user_id: u32, room_id: i16) {
    session.set_metaserver_config(MetaserverConfig {
        settings: MetaserverSettings {
            plugin: DEFAULT_METASERVER_PLUGIN.to_string(),
            use_metaserver: true,
            ..MetaserverSettings::default()
        },
        installed_plugins: vec![MetaserverPlugin::from_host_spec(
            DEFAULT_METASERVER_PLUGIN,
            "metaserver.example:6321",
        )],
        active_plugin: Some(DEFAULT_METASERVER_PLUGIN.to_string()),
        default_host: "default.example".to_string(),
        default_port: DEFAULT_LOGIN_PORT,
        ..MetaserverConfig::default()
    });
    session.act(Action::Multiplayer);
    session.metaserver_action(MetaserverAction::Connect {
        login: text("Alric"),
        password: text("pw"),
        guest: false,
        save_password: false,
        update_appearance: false,
    });
    let _ = session.drain_metaserver_requests();
    session.metaserver_wire_event(MetaserverEvent::LoggedIn {
        user_id,
        order_id: 0,
    });
    let canonical = MetaserverPlayerData {
        name: b"Alric".to_vec(),
        team_name: b"Legion".to_vec(),
        ..MetaserverPlayerData::default()
    };
    session.metaserver_wire_event(MetaserverEvent::CanonicalPlayerData {
        aux: PlayerAuxData {
            player_id: user_id,
            ..PlayerAuxData::default()
        },
        data: canonical.to_bytes(),
    });
    session.metaserver_wire_event(MetaserverEvent::RoomList(vec![RoomInfo {
        room_id,
        player_count: 1,
        host_ip: u32::from_be_bytes([127, 0, 0, 1]),
        port: 6322,
        game_count: 0,
        room_type: 0,
        room_flags: 0,
        unused: [0; 4],
    }]));
    let _ = session.drain_metaserver_requests();
    session.metaserver_wire_event(MetaserverEvent::RoomEntered {
        room_id,
        user_id,
        max_players_per_room: 50,
    });
    let _ = session.drain_metaserver_requests();
}

#[test]
fn normal_and_shift_host_set_client_mark_and_observer_seats_across_titles() {
    for (kind, autohost) in [
        (GameKind::Myth2, false),
        (GameKind::Myth2, true),
        (GameKind::Tfl, false),
        (GameKind::Tfl, true),
        (GameKind::Myth3, false),
        (GameKind::Myth3, true),
    ] {
        let mut s = match kind {
            GameKind::Myth2 => Session::new(myth2_catalog(), Progress::default()),
            GameKind::Tfl => make_tfl_session(),
            GameKind::Myth3 => make_m3_session(),
        };
        enable_net(&mut s, 0x8dd8_5b9c);
        s.act(Action::Multiplayer);
        if kind == GameKind::Myth2 {
            s.act(Action::ChooseOther);
        }
        s.act(Action::Ok);
        s.act(Action::HostGame {
            name: text("Arena"),
            password: Text::default(),
            port: 3453,
            autohost,
        });
        let (req_player, req_desc, req_autohost) = s
            .take_requests()
            .into_iter()
            .find_map(|r| match r {
                Request::Net(NetRequest::Host {
                    player,
                    description,
                    autohost,
                    ..
                }) => Some((*player, *description, autohost)),
                _ => None,
            })
            .expect("NetRequest::Host emitted");
        assert_eq!(req_autohost, autohost);

        s.game_event(GameEvent::Net(NetEvent::Listening));
        let Screen::Net(NetScreen::Lobby(lobby)) = s.screen() else {
            panic!("expected lobby");
        };
        assert_eq!(lobby.autohost, autohost);

        match (kind, autohost) {
            (GameKind::Myth2, false) => {
                assert_eq!(req_player.field_22, CLIENT_MARK);
                assert_eq!(req_desc.parameters.options & game_options::HOST_OBSERVER, 0);
                assert_eq!(req_player.flags & FLAG_NO_TEAM_CHANGE, 0);
            }
            (GameKind::Myth2, true) => {
                assert_eq!(req_player.field_22, CLIENT_MARK);
                assert_ne!(req_desc.parameters.options & game_options::HOST_OBSERVER, 0);
                assert_ne!(req_player.flags & FLAG_NO_TEAM_CHANGE, 0);
            }
            (GameKind::Myth3, false) => {
                assert_eq!(req_player.field_22, CLIENT_MARK);
                assert_eq!(req_desc.parameters.options & M3_HOST_OBSERVER, 0);
                assert_eq!(req_player.flags & FLAG_NO_TEAM_CHANGE, 0);
            }
            (GameKind::Myth3, true) => {
                assert_eq!(req_player.field_22, CLIENT_MARK);
                assert_ne!(req_desc.parameters.options & M3_HOST_OBSERVER, 0);
                assert_ne!(req_player.flags & FLAG_NO_TEAM_CHANGE, 0);
            }
            (GameKind::Tfl, false) => {
                assert_eq!(req_player.field_22, CLIENT_MARK);
            }
            (GameKind::Tfl, true) => {
                assert_eq!(req_player.field_22, SERVER_MARK);
            }
        }
    }

    for kind in [GameKind::Myth2, GameKind::Tfl, GameKind::Myth3] {
        let mut s = match kind {
            GameKind::Myth2 => Session::new(myth2_catalog(), Progress::default()),
            GameKind::Tfl => make_tfl_session(),
            GameKind::Myth3 => make_m3_session(),
        };
        enable_net(&mut s, 0x8dd8_5b9c);
        connect_session_to_metaserver_room(&mut s, 101, 1);
        s.metaserver_action(MetaserverAction::HostGame {
            name: text("Shift Meta"),
            password: Text::default(),
            port: 3453,
            autohost: true,
        });
        let (req_player, req_desc, req_autohost) = s
            .take_requests()
            .into_iter()
            .find_map(|r| match r {
                Request::Net(NetRequest::Host {
                    player,
                    description,
                    autohost,
                    ..
                }) => Some((*player, *description, autohost)),
                _ => None,
            })
            .expect("metaserver NetRequest::Host emitted");
        assert!(req_autohost);
        match kind {
            GameKind::Myth2 => {
                assert_ne!(req_desc.parameters.options & game_options::HOST_OBSERVER, 0);
                assert_ne!(req_player.flags & FLAG_NO_TEAM_CHANGE, 0);
            }
            GameKind::Myth3 => {
                assert_ne!(req_desc.parameters.options & M3_HOST_OBSERVER, 0);
                assert_ne!(req_player.flags & FLAG_NO_TEAM_CHANGE, 0);
            }
            GameKind::Tfl => {
                assert_eq!(req_player.field_22, SERVER_MARK);
            }
        }
    }
}

#[test]
fn chat_command_routes_to_host_command_whisper_or_stock_fallback_and_local_notice_appends() {
    let mut host_session = Session::new(myth2_catalog(), Progress::default());
    enable_net(&mut host_session, 0);
    host_session.act(Action::Multiplayer);
    host_session.act(Action::ChooseOther);
    host_session.act(Action::Ok);
    host_session.act(Action::HostGame {
        name: text("Host Lobby"),
        password: Text::default(),
        port: 3453,
        autohost: false,
    });
    let _ = host_session.take_requests();
    host_session.game_event(GameEvent::Net(NetEvent::Listening));
    let _ = host_session.take_requests();

    for raw in [
        ".bot 3",
        ".bots",
        ".mode koth",
        ".modes",
        ".map 85gi",
        ".maps",
        ".next",
    ] {
        let cmd = chat_commands::parse(raw.as_bytes()).unwrap();
        host_session.act(Action::ChatCommand(cmd));
        assert_eq!(
            host_session.take_requests(),
            vec![Request::Net(NetRequest::HostCommand(text(raw)))],
            "local host must dispatch {raw} via NetRequest::HostCommand"
        );
    }

    host_session.act(Action::ChatCommand(DotCommand::Help));
    assert_eq!(
        host_session.take_requests(),
        vec![Request::Net(NetRequest::HostCommand(text(".help")))]
    );
    host_session.game_event(GameEvent::Net(NetEvent::LocalNotice(text(
        "Bots in lobby: 2 / 5 (normal, ffa).",
    ))));
    let Screen::Net(NetScreen::Lobby(lobby)) = host_session.screen() else {
        panic!("expected lobby");
    };
    let reply_texts: Vec<(&[u8], ChatKind)> = lobby
        .replies
        .lines()
        .map(|l| (l.text.0.as_slice(), l.kind))
        .collect();
    assert_eq!(reply_texts.len(), 2);
    assert_eq!(
        reply_texts[1],
        (
            b"Bots in lobby: 2 / 5 (normal, ffa).".as_slice(),
            ChatKind::Notice
        )
    );

    let make_guest_on = |mark: [u8; 6]| -> Session {
        let mut s = Session::new(myth2_catalog(), Progress::default());
        enable_net(&mut s, 0);
        s.act(Action::Multiplayer);
        s.act(Action::ChooseOther);
        s.act(Action::Ok);
        s.act(Action::JoinByAddress {
            address: text("127.0.0.1:3453"),
            password: Text::default(),
        });
        let _ = s.take_requests();
        let mut host_pd = PlayerData::new(b"Host", b"HostTeam", [0; 8]);
        host_pd.net_id = 0;
        host_pd.field_22 = mark;
        let mut me = PlayerData::new(b"Guest", b"GuestTeam", [0; 8]);
        me.net_id = 1;
        let desc = host_description(&text("Room"), &Text::default(), 0);
        s.game_event(GameEvent::Net(NetEvent::Joined { id: 1 }));
        s.game_event(GameEvent::Net(NetEvent::Player(Box::new(host_pd))));
        s.game_event(GameEvent::Net(NetEvent::Player(Box::new(me))));
        s.game_event(GameEvent::Net(NetEvent::Description(Box::new(desc))));
        let _ = s.take_requests();
        s
    };

    for mark in [CLIENT_MARK, SERVER_MARK] {
        let mut guest = make_guest_on(mark);
        for raw in [
            ".bot",
            ".bot 2",
            ".mode koth",
            ".map 85gi",
            ".maps",
            ".next",
        ] {
            let cmd = chat_commands::parse(raw.as_bytes()).unwrap();
            guest.act(Action::ChatCommand(cmd));
            assert_eq!(
                guest.take_requests(),
                vec![Request::NetChatTo(ChatTo::Player(0), text(raw))]
            );
        }
        guest.act(Action::ChatCommand(DotCommand::Help));
        assert_eq!(
            guest.take_requests(),
            vec![Request::NetChatTo(ChatTo::Player(0), text(".help"))]
        );
    }

    let mut stock_guest = make_guest_on([0; 6]);
    stock_guest.act(Action::ChatCommand(
        chat_commands::parse(b".bot 2").unwrap(),
    ));
    assert!(stock_guest.take_requests().is_empty());
    let Screen::Net(NetScreen::Lobby(stock_lobby)) = stock_guest.screen() else {
        panic!("expected lobby");
    };
    assert_eq!(
        stock_lobby.replies.lines().last().unwrap().text.0,
        BOTS_DEDICATED_ONLY
    );
}

#[test]
fn observer_host_may_start_requires_at_least_two_bot_sides_while_playing_solo_host_can_start() {
    let make_bot = |id: i32, team: i32| -> PlayerData {
        let mut p = PlayerData::new(b"[Bot] Mauriac", b"AI", [0; 8]);
        p.net_id = id;
        p.team = team;
        p.ready = 1;
        p.field_22 = BOT_MARK;
        p
    };

    for kind in [GameKind::Myth2, GameKind::Tfl, GameKind::Myth3] {
        let mut s = match kind {
            GameKind::Myth2 => Session::new(myth2_catalog(), Progress::default()),
            GameKind::Tfl => make_tfl_session(),
            GameKind::Myth3 => make_m3_session(),
        };
        enable_net(&mut s, 0x8dd8_5b9c);
        s.act(Action::Multiplayer);
        if kind == GameKind::Myth2 {
            s.act(Action::ChooseOther);
        }
        s.act(Action::Ok);
        s.act(Action::HostGame {
            name: text("Observer AI"),
            password: Text::default(),
            port: 3453,
            autohost: true,
        });
        let _ = s.take_requests();
        s.game_event(GameEvent::Net(NetEvent::Listening));
        let _ = s.take_requests();

        let Screen::Net(NetScreen::Lobby(lobby)) = s.screen() else {
            panic!("expected lobby");
        };
        assert!(
            !lobby.can_start,
            "observer host alone with 0 bots must not be allowed to start ({kind:?})"
        );
        s.act(Action::StartNetGame);
        assert!(s.take_requests().is_empty());

        s.game_event(GameEvent::Net(NetEvent::Player(Box::new(make_bot(1, 1)))));
        let Screen::Net(NetScreen::Lobby(lobby)) = s.screen() else {
            panic!("expected lobby");
        };
        assert!(
            !lobby.can_start,
            "observer host with only 1 bot must not start ({kind:?})"
        );

        let mut same_team_desc = lobby.description.clone();
        same_team_desc.parameters.options |= game_options::TEAMS;
        s.game_event(GameEvent::Net(NetEvent::Description(Box::new(
            same_team_desc,
        ))));
        let _ = s.take_requests();
        s.game_event(GameEvent::Net(NetEvent::Player(Box::new(make_bot(2, 1)))));
        let Screen::Net(NetScreen::Lobby(lobby)) = s.screen() else {
            panic!("expected lobby");
        };
        assert!(
            !lobby.can_start,
            "observer host with 2 bots on the same team (1 side) must not start ({kind:?})"
        );

        s.game_event(GameEvent::Net(NetEvent::Player(Box::new(make_bot(2, 2)))));
        s.game_event(GameEvent::Net(NetEvent::Player(Box::new(make_bot(3, 2)))));
        let Screen::Net(NetScreen::Lobby(lobby)) = s.screen() else {
            panic!("expected lobby");
        };
        assert!(
            lobby.can_start,
            "observer host with bots on 2 sides must be able to start ({kind:?})"
        );

        s.act(Action::Kick(3));
        let _ = s.take_requests();
        let Screen::Net(NetScreen::Lobby(lobby)) = s.screen() else {
            panic!("expected lobby");
        };
        assert!(lobby.can_start, "remaining 2 bot sides must stay ready");
        s.act(Action::StartNetGame);
        assert!(
            s.take_requests()
                .iter()
                .any(|r| matches!(r, Request::Net(NetRequest::Start { .. })))
        );
    }
}

#[test]
fn metaserver_host_excludes_bots_from_player_count_player_list_and_closed_flag() {
    let mut session = Session::new(myth2_catalog(), Progress::default());
    enable_net(&mut session, 0xabcd);
    connect_session_to_metaserver_room(&mut session, 101, 2);

    session.metaserver_action(MetaserverAction::HostGame {
        name: text("Open Bot Room"),
        password: Text::default(),
        port: 3453,
        autohost: false,
    });
    let _ = session.take_requests();
    let _ = session.drain_metaserver_requests();
    session.game_event(GameEvent::Net(NetEvent::Listening));
    let _ = session.drain_metaserver_requests();

    let mut desc = host_description(&text("Open Bot Room"), &Text::default(), 0xabcd);
    desc.parameters.max_players = 4;
    desc.parameters.field_28 = 2;
    let blob = MetaserverGameBlob::from_game_description_for_kind(&desc, 2, GameKind::Myth2);
    let raw_data = blob.to_bytes();
    session.metaserver_wire_event(MetaserverEvent::GameList(vec![GameListEntry {
        aux: GameAuxData {
            game_id: 777,
            host_ip: u32::from_be_bytes([10, 0, 0, 2]),
            port: 3453,
            verb: verb::ADD as u8,
            creating_player_id: 101,
            game_data_length: raw_data.len() as u16,
            ..GameAuxData::default()
        },
        raw_data,
    }]));

    desc.parameters.mesh = *b"10ph";
    desc.map_name = b"The Pools of Iron".to_vec();
    session.game_event(GameEvent::Net(NetEvent::Description(Box::new(desc))));
    let _ = session.take_requests();
    let mreqs = session.drain_metaserver_requests();
    assert!(
        mreqs.iter().any(|r| matches!(
            r,
            MetaserverRequest::SyncGameUpdate { blob, .. }
                if blob.parameters.mesh == *b"10ph" && blob.flags & GAME_FLAG_CLOSED == 0
        )),
        "host-side NetEvent::Description must sync updated map to metaserver"
    );

    for id in 1..=3 {
        let mut bot = PlayerData::new(b"[Bot] Mauriac", b"AI", [0; 8]);
        bot.net_id = id;
        bot.ready = 1;
        bot.field_22 = BOT_MARK;
        bot.metaserver = 1;
        bot.metaserver_id = 900 + id;
        session.game_event(GameEvent::Net(NetEvent::Player(Box::new(bot))));
    }
    let Screen::Net(NetScreen::Lobby(lobby)) = session.screen() else {
        panic!("expected lobby");
    };
    assert_eq!(lobby.players.len(), 4);
    assert_eq!(lobby.description.player_count, 1);
    assert!(!lobby.metaserver_locked());

    let mreqs = session.drain_metaserver_requests();
    let last_blob = mreqs
        .iter()
        .rev()
        .find_map(|r| match r {
            MetaserverRequest::SyncGameUpdate { blob, .. } => Some(blob),
            _ => None,
        })
        .expect("SyncGameUpdate emitted");
    assert_eq!(last_blob.player_count, 1);
    assert_eq!(
        last_blob.flags & GAME_FLAG_CLOSED,
        0,
        "replaceable bot seats must keep metaserver game open"
    );

    session.act(Action::Lock(true));
    let _ = session.take_requests();
    let locked_reqs = session.drain_metaserver_requests();
    assert!(locked_reqs.iter().any(|r| matches!(
        r,
        MetaserverRequest::SyncGameUpdate { blob, .. } if blob.flags & GAME_FLAG_CLOSED != 0
    )));
    session.act(Action::Lock(false));
    let _ = session.take_requests();
    let unlocked_reqs = session.drain_metaserver_requests();
    assert!(unlocked_reqs.iter().any(|r| matches!(
        r,
        MetaserverRequest::SyncGameUpdate { blob, .. } if blob.flags & GAME_FLAG_CLOSED == 0
    )));

    session.game_event(GameEvent::Net(NetEvent::PlayerLeft { id: 3 }));
    let mut guest = PlayerData::new(b"Balin", b"Dwarves", [0; 8]);
    guest.net_id = 3;
    guest.ready = 1;
    guest.metaserver = 1;
    guest.metaserver_id = 202;
    session.game_event(GameEvent::Net(NetEvent::Player(Box::new(guest))));
    let _ = session.drain_metaserver_requests();

    session.game_event(GameEvent::Net(NetEvent::Configuration(CODE_START)));
    let start_reqs = session.drain_metaserver_requests();
    assert!(start_reqs.contains(&MetaserverRequest::SendGamePlayerList {
        game_id: 777,
        player_ids: vec![101, 202],
    }));
}
