use super::*;

#[test]
fn web_direct_server_for_room_uses_relative_root_query() {
    assert_eq!(
        web_direct_server_for_room(None, "/myth2-ws", Some("Dwarves42")),
        Some(Text(b"/?room=dwarves42".to_vec()))
    );
    assert_eq!(
        web_direct_server_for_room(None, "/myth2-ws", None),
        Some(Text(b"/myth2-ws".to_vec()))
    );
    assert_eq!(
        web_direct_server_for_room(Some("play.example.com"), "/myth2-ws", Some("bad/room")),
        None
    );
    assert_eq!(
        web_direct_server_for_room(Some("play.example.com"), "/myth2-ws", None),
        None
    );
}

#[test]
fn cli_host_override_preserves_disk_override_until_user_edits_host() {
    assert_eq!(normalize_cli_host_override(Some("   ")), None);
    assert_eq!(
        normalize_cli_host_override(Some(" 127.0.0.1:6400 ")).as_deref(),
        Some("127.0.0.1:6400")
    );

    let mut disk = Some("saved.example:6321".to_owned());
    let mut cli = normalize_cli_host_override(Some("127.0.0.1:6400"));

    let saved_with_cli = resolve_metaserver_settings_for_disk_save(
        MetaserverSettings {
            host_override: Some("127.0.0.1:6400".to_owned()),
            ..MetaserverSettings::default()
        },
        &mut disk,
        &mut cli,
    );
    assert_eq!(
        saved_with_cli.host_override.as_deref(),
        Some("saved.example:6321")
    );
    assert_eq!(cli.as_deref(), Some("127.0.0.1:6400"));

    note_metaserver_action_for_cli_override(
        &MetaserverAction::SetHostOverride(Some("custom.example:6322".to_owned())),
        &mut cli,
    );
    assert!(cli.is_none());

    let saved_after_edit = resolve_metaserver_settings_for_disk_save(
        MetaserverSettings {
            host_override: Some("custom.example:6322".to_owned()),
            ..MetaserverSettings::default()
        },
        &mut disk,
        &mut cli,
    );
    assert_eq!(
        saved_after_edit.host_override.as_deref(),
        Some("custom.example:6322")
    );
    assert_eq!(disk.as_deref(), Some("custom.example:6322"));
}

#[test]
fn metaserver_startup_helpers_build_targets_and_resolve_credentials() {
    use crate::args::Args;
    use clap::Parser;

    let bare = Args::try_parse_from(["mandrake"]).unwrap();
    assert_eq!(
        build_metaserver_startup_target(&bare, Text(b"Alric's Game".to_vec()), 3453),
        None
    );
    assert_eq!(
        resolve_startup_connect_action(
            &bare,
            &MetaserverSettings::default(),
            DEFAULT_METASERVER_HOST,
            None,
        ),
        None
    );

    let room_only = Args::try_parse_from(["mandrake", "--metaserver-room", "4"]).unwrap();
    assert_eq!(
        build_metaserver_startup_target(&room_only, Text(b"Alric's Game".to_vec()), 3453),
        Some(MetaserverStartupTarget {
            room_id: Some(4),
            action: MetaserverStartupAction::EnterRoomOnly,
        })
    );

    let host_args = Args::try_parse_from([
        "mandrake",
        "--metaserver-room",
        "2",
        "--metaserver-host-game",
        "--net-password",
        "scrim",
    ])
    .unwrap();
    assert_eq!(
        build_metaserver_startup_target(&host_args, Text::default(), 0),
        Some(MetaserverStartupTarget {
            room_id: Some(2),
            action: MetaserverStartupAction::HostGame {
                name: Text(b"Metaserver Game".to_vec()),
                password: Text(b"scrim".to_vec()),
                port: mandrake_session::net::DEFAULT_PORT,
                autohost: false,
            },
        })
    );

    let join_args = Args::try_parse_from([
        "mandrake",
        "--metaserver-room",
        "1",
        "--metaserver-join-host",
        "77",
        "--metaserver-join-game",
        "Autumn Cup",
    ])
    .unwrap();
    assert_eq!(
        build_metaserver_startup_target(&join_args, Text(b"Alric's Game".to_vec()), 3453),
        Some(MetaserverStartupTarget {
            room_id: Some(1),
            action: MetaserverStartupAction::JoinGame {
                host_user_id: Some(77),
                game_name: Some(Text(b"Autumn Cup".to_vec())),
            },
        })
    );

    let mut saved = MetaserverSettings {
        login: Text(b"Alric".to_vec()),
        save_password: true,
        update_appearance: true,
        ..MetaserverSettings::default()
    };
    saved.set_password_plaintext(b"secret123");

    assert_eq!(
        resolve_startup_connect_action(&room_only, &saved, DEFAULT_METASERVER_HOST, None),
        Some(MetaserverAction::ConnectTransient {
            login: Text(b"Alric".to_vec()),
            password: Text(b"secret123".to_vec()),
            guest: false,
            update_appearance: true,
        })
    );

    let guest_args =
        Args::try_parse_from(["mandrake", "--metaserver-room", "4", "--metaserver-guest"]).unwrap();
    assert_eq!(
        resolve_startup_connect_action(&guest_args, &saved, DEFAULT_METASERVER_HOST, None),
        Some(MetaserverAction::ConnectTransient {
            login: Text::default(),
            password: Text::default(),
            guest: true,
            update_appearance: false,
        })
    );

    let empty_sub = MetaserverSettings {
        update_appearance: false,
        ..MetaserverSettings::default()
    };
    assert_eq!(
        resolve_startup_connect_action(
            &room_only,
            &empty_sub,
            "META.BAGRADA.NET",
            Some((&saved, DEFAULT_METASERVER_HOST)),
        ),
        Some(MetaserverAction::ConnectTransient {
            login: Text(b"Alric".to_vec()),
            password: Text(b"secret123".to_vec()),
            guest: false,
            update_appearance: false,
        })
    );

    assert_eq!(
        resolve_startup_connect_action(
            &room_only,
            &empty_sub,
            DEFAULT_METASERVER_HOST,
            Some((&saved, "gos.example")),
        ),
        None,
        "must not reuse shared Myth II credentials against a different metaserver host"
    );

    let non_empty_unsaved = MetaserverSettings {
        login: Text(b"SubAccount".to_vec()),
        save_password: false,
        ..MetaserverSettings::default()
    };
    assert_eq!(
        resolve_startup_connect_action(
            &room_only,
            &non_empty_unsaved,
            DEFAULT_METASERVER_HOST,
            Some((&saved, DEFAULT_METASERVER_HOST)),
        ),
        None,
        "must not overwrite an explicit sub-game login that has no saved password"
    );

    assert_eq!(
        resolve_shared_m2_metaserver_host(&MetaserverSettings::default(), None),
        DEFAULT_METASERVER_HOST
    );
    assert_eq!(
        resolve_shared_m2_metaserver_host(
            &MetaserverSettings {
                host_override: Some("custom.example:6322".to_owned()),
                ..MetaserverSettings::default()
            },
            None,
        ),
        "custom.example"
    );
    assert_eq!(
        resolve_shared_m2_metaserver_host(
            &MetaserverSettings {
                plugin: "GateofStormsNet".to_owned(),
                ..MetaserverSettings::default()
            },
            None,
        ),
        ""
    );
}
