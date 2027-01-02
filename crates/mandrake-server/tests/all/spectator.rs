use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

use mandrake_net::game_kind::GameKind;
use mandrake_net::spectator::{
    DEFAULT_SPECTATOR_PORT, MAX_MAP_NAME_LEN, MAX_PLAYER_NAME_LEN, MAX_PLUGIN_NAME_LEN,
    MAX_PLUGIN_URL_LEN, MAX_REASON_LEN, MAX_SERVER_NAME_LEN, MAX_TEAM_NAME_LEN,
    SPECTATOR_PROTOCOL_VERSION, SpectatorClient, SpectatorClientError, SpectatorCommand,
    SpectatorLobbyPlayer, SpectatorMessage, SpectatorPluginRef, read_frame_blocking, write_frame,
};
use mandrake_server::config::{Config, DEFAULT_SPECTATOR_MAX_CLIENTS, SpectatorConfig};
use mandrake_server::spectator::SpectatorHub;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const POLL_TIMEOUT: Duration = Duration::from_secs(5);

fn local_config(password: &str, delay_seconds: u32, max_spectators: usize) -> SpectatorConfig {
    SpectatorConfig {
        enabled: true,
        bind: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        password: password.to_owned(),
        delay_seconds,
        max_spectators,
    }
}

fn recv_until<F>(
    client: &mut SpectatorClient,
    timeout: Duration,
    mut pred: F,
) -> Vec<SpectatorMessage>
where
    F: FnMut(&[SpectatorMessage]) -> bool,
{
    let deadline = Instant::now() + timeout;
    let mut collected = Vec::new();
    while Instant::now() < deadline {
        match client.poll() {
            Ok(batch) => {
                collected.extend(batch);
                if pred(&collected) {
                    return collected;
                }
            }
            Err(e) => panic!("unexpected spectator poll error: {e} (collected {collected:?})"),
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for spectator messages; collected: {collected:?}");
}

fn drain_for(client: &mut SpectatorClient, duration: Duration) -> Vec<SpectatorMessage> {
    let deadline = Instant::now() + duration;
    let mut collected = Vec::new();
    while Instant::now() < deadline {
        collected.extend(client.poll().expect("poll during quiet window"));
        std::thread::sleep(Duration::from_millis(5));
    }
    collected
}

fn sample_cmd(tick: u32, player: u8, payload: &[u8]) -> SpectatorCommand {
    SpectatorCommand {
        kind: 5,
        player,
        tick,
        payload: payload.to_vec(),
    }
}

#[test]
fn spectator_config_parsing_defaults_validation_and_debug_redaction() {
    let base = Path::new("/");

    let defaults = Config::parse("data_dir = \"d\"\n", base).unwrap();
    assert!(!defaults.spectator.enabled);
    assert_eq!(
        defaults.spectator.bind,
        SocketAddr::from((Ipv4Addr::UNSPECIFIED, DEFAULT_SPECTATOR_PORT))
    );
    assert_eq!(defaults.spectator.password, "");
    assert_eq!(defaults.spectator.delay_seconds, 0);
    assert_eq!(defaults.spectator.delay_ticks(), 0);
    assert_eq!(
        defaults.spectator.max_spectators,
        DEFAULT_SPECTATOR_MAX_CLIENTS
    );

    let custom = Config::parse(
        "data_dir = \"d\"\n\
         [spectator]\n\
         enabled = true\n\
         bind = \"127.0.0.1:4555\"\n\
         password = \"top-secret-spec\"\n\
         delay_seconds = 120\n\
         max_spectators = 64\n",
        base,
    )
    .unwrap();
    assert!(custom.spectator.enabled);
    assert_eq!(custom.spectator.bind, "127.0.0.1:4555".parse().unwrap());
    assert_eq!(custom.spectator.password, "top-secret-spec");
    assert_eq!(custom.spectator.delay_seconds, 120);
    assert_eq!(custom.spectator.delay_ticks(), 3600);
    assert_eq!(custom.spectator.max_spectators, 64);

    let dbg = format!("{:?}", custom.spectator);
    assert!(
        !dbg.contains("top-secret-spec"),
        "password leaked in Debug: {dbg}"
    );
    assert!(
        dbg.contains("<redacted>"),
        "expected <redacted> in Debug: {dbg}"
    );

    assert!(Config::parse("data_dir = \"d\"\n[spectator]\ndelay_seconds = 301\n", base).is_err());
    assert!(Config::parse("data_dir = \"d\"\n[spectator]\ndelay_seconds = -1\n", base).is_err());
    assert!(Config::parse("data_dir = \"d\"\n[spectator]\nmax_spectators = 0\n", base).is_err());
    assert!(
        Config::parse(
            "data_dir = \"d\"\n[spectator]\nmax_spectators = 257\n",
            base
        )
        .is_err()
    );
    assert!(
        Config::parse(
            "data_dir = \"d\"\n[spectator]\nbind = \"not-an-addr\"\n",
            base
        )
        .is_err()
    );
    assert!(Config::parse("data_dir = \"d\"\n[spectator]\nunknown_key = 1\n", base).is_err());
    assert!(
        Config::parse(
            "data_dir = \"d\"\n[rooms]\nenabled = true\n[spectator]\nenabled = true\n",
            base
        )
        .is_err(),
        "[spectator] enabled + [rooms] enabled must be rejected"
    );
    assert!(
        Config::parse(
            "data_dir = \"d\"\n[rooms]\nenabled = true\n[spectator]\nenabled = false\n",
            base
        )
        .is_ok(),
        "[spectator] disabled + [rooms] enabled should remain valid"
    );
}

#[test]
fn spectator_hub_password_auth_accepts_matching_and_denies_wrong_password() {
    let hub = SpectatorHub::start(
        local_config("watch-pass", 0, 8),
        GameKind::Myth2,
        "Auth Test Server".to_owned(),
    )
    .unwrap();
    let addr = hub.bound_addr();

    let wrong = SpectatorClient::connect(addr, "wrong-pass", CONNECT_TIMEOUT);
    assert!(
        matches!(wrong, Err(SpectatorClientError::Denied(_))),
        "expected Denied for wrong password"
    );

    let empty = SpectatorClient::connect(addr, "", CONNECT_TIMEOUT);
    assert!(
        matches!(empty, Err(SpectatorClientError::Denied(_))),
        "expected Denied for empty password"
    );

    let (mut client, welcome) =
        SpectatorClient::connect(addr, "watch-pass", CONNECT_TIMEOUT).unwrap();
    assert_eq!(welcome.game_kind, GameKind::Myth2);
    assert_eq!(welcome.delay_ticks, 0);
    assert_eq!(welcome.server_name, "Auth Test Server");
    assert!(!welcome.match_active);
    client.shutdown();
}

#[test]
fn spectator_hub_enforces_max_spectators_cap() {
    let hub = SpectatorHub::start(
        local_config("", 0, 2),
        GameKind::Tfl,
        "Cap Server".to_owned(),
    )
    .unwrap();
    let addr = hub.bound_addr();

    let (mut c1, _) = SpectatorClient::connect(addr, "", CONNECT_TIMEOUT).unwrap();
    let (mut c2, _) = SpectatorClient::connect(addr, "", CONNECT_TIMEOUT).unwrap();

    let c3 = SpectatorClient::connect(addr, "", CONNECT_TIMEOUT);
    assert!(
        matches!(c3, Err(SpectatorClientError::Denied(_))),
        "expected Denied when spectator cap is full"
    );

    c1.shutdown();
    let deadline = Instant::now() + Duration::from_secs(2);
    while hub.spectator_count() > 1 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(hub.spectator_count(), 1);

    let (mut c4, _) = SpectatorClient::connect(addr, "", CONNECT_TIMEOUT).unwrap();
    assert_eq!(hub.spectator_count(), 2);
    c2.shutdown();
    c4.shutdown();
}

#[test]
fn spectator_hub_streams_live_commands_heartbeats_match_end_and_pong() {
    let hub = SpectatorHub::start(
        local_config("", 0, 8),
        GameKind::Myth2,
        "Live Server".to_owned(),
    )
    .unwrap();
    let addr = hub.bound_addr();

    hub.update_lobby(
        "Gimble in the Wabe".to_owned(),
        0,
        vec![SpectatorLobbyPlayer {
            name: "Alice".to_owned(),
            team_name: "Red".to_owned(),
            primary_color: [0xffff, 0, 0],
            secondary_color: [0, 0, 0xffff],
            is_bot: false,
            ready: true,
        }],
        "Waiting for match start...".to_owned(),
    );

    let (mut client, welcome) = SpectatorClient::connect(addr, "", CONNECT_TIMEOUT).unwrap();
    assert!(!welcome.match_active);

    let lobby_msgs = recv_until(&mut client, POLL_TIMEOUT, |msgs| {
        msgs.iter()
            .any(|m| matches!(m, SpectatorMessage::LobbyStatus { map_name, .. } if map_name == "Gimble in the Wabe"))
    });
    assert!(lobby_msgs.iter().any(|m| matches!(
        m,
        SpectatorMessage::LobbyStatus { players, .. } if players.len() == 1 && players[0].name == "Alice"
    )));

    client.send_ping(42).unwrap();
    let pong_msgs = recv_until(&mut client, POLL_TIMEOUT, |msgs| {
        msgs.iter()
            .any(|m| matches!(m, SpectatorMessage::Pong { seq: 42 }))
    });
    assert!(
        pong_msgs
            .iter()
            .any(|m| matches!(m, SpectatorMessage::Pong { seq: 42 }))
    );

    let match_id = hub.begin_match(
        GameKind::Myth2,
        vec![1, 2, 3, 4],
        vec![9, 8],
        vec![SpectatorPluginRef {
            checksum: 0x1234_5678,
            name: "MapPack".to_owned(),
            url: "https://example.com/mappack".to_owned(),
        }],
    );
    let start_msgs = recv_until(&mut client, POLL_TIMEOUT, |msgs| {
        msgs.iter().any(
            |m| matches!(m, SpectatorMessage::MatchStart { match_id: id, .. } if *id == match_id),
        )
    });
    assert!(start_msgs.iter().any(|m| matches!(
        m,
        SpectatorMessage::MatchStart {
            game_kind: GameKind::Myth2,
            new_game_data,
            vets,
            plugins,
            delay_ticks: 0,
            ..
        } if new_game_data == &[1, 2, 3, 4] && vets == &[9, 8] && plugins.len() == 1
    )));

    let c1 = sample_cmd(5, 1, &[0xaa, 0xbb]);
    let c2 = sample_cmd(10, 2, &[0xcc]);
    hub.push_command(c1.clone());
    hub.push_command(c2.clone());
    let cmd_msgs = recv_until(&mut client, POLL_TIMEOUT, |msgs| {
        let count: usize = msgs
            .iter()
            .map(|m| match m {
                SpectatorMessage::CommandBatch { commands, .. } => commands.len(),
                _ => 0,
            })
            .sum();
        count >= 2
    });
    let received_cmds: Vec<SpectatorCommand> = cmd_msgs
        .into_iter()
        .flat_map(|m| match m {
            SpectatorMessage::CommandBatch { commands, .. } => commands,
            _ => Vec::new(),
        })
        .collect();
    assert_eq!(received_cmds, vec![c1, c2]);

    hub.advance_tick(25);
    let hb_msgs = recv_until(&mut client, POLL_TIMEOUT, |msgs| {
        msgs.iter().any(|m| {
            matches!(
                m,
                SpectatorMessage::Heartbeat {
                    match_id: id,
                    horizon_tick: 25
                } if *id == match_id
            )
        })
    });
    assert!(hb_msgs.iter().any(|m| matches!(
        m,
        SpectatorMessage::Heartbeat {
            horizon_tick: 25,
            ..
        }
    )));

    hub.end_match(30);
    let end_msgs = recv_until(&mut client, POLL_TIMEOUT, |msgs| {
        msgs.iter()
            .any(|m| matches!(m, SpectatorMessage::MatchEnd { .. }))
            && msgs
                .iter()
                .any(|m| matches!(m, SpectatorMessage::LobbyStatus { .. }))
    });
    assert!(end_msgs.iter().any(|m| matches!(
        m,
        SpectatorMessage::MatchEnd {
            match_id: id,
            end_tick: 30
        } if *id == match_id
    )));
    client.shutdown();
}

#[test]
fn spectator_hub_enforces_anti_sniping_delay_and_drains_on_match_end() {
    // 1 second delay = 30 ticks; fast to verify in tests while exercising the full delay buffer.
    let delay_seconds = 1;
    let delay_ticks = delay_seconds * 30;
    let hub = SpectatorHub::start(
        local_config("", delay_seconds, 8),
        GameKind::Myth2,
        "Delayed Server".to_owned(),
    )
    .unwrap();
    let addr = hub.bound_addr();

    let (mut client, welcome) = SpectatorClient::connect(addr, "", CONNECT_TIMEOUT).unwrap();
    assert_eq!(welcome.delay_ticks, delay_ticks);
    let _ = recv_until(&mut client, POLL_TIMEOUT, |msgs| {
        msgs.iter()
            .any(|m| matches!(m, SpectatorMessage::LobbyStatus { .. }))
    });

    let match_id = hub.begin_match(GameKind::Myth2, vec![7, 7], Vec::new(), Vec::new());
    let _ = recv_until(&mut client, POLL_TIMEOUT, |msgs| {
        msgs.iter()
            .any(|m| matches!(m, SpectatorMessage::MatchStart { match_id: id, delay_ticks: d, .. } if *id == match_id && *d == delay_ticks))
    });

    // Push a command at tick 10 and advance server_tick to 39 (< 10 + 30 = 40).
    let cmd10 = sample_cmd(10, 1, &[1, 2, 3]);
    hub.push_command(cmd10.clone());
    hub.advance_tick(39);

    let early = drain_for(&mut client, Duration::from_millis(120));
    for msg in &early {
        match msg {
            SpectatorMessage::CommandBatch { commands, .. } => {
                panic!("command at tick 10 leaked early before server_tick 40: {commands:?}");
            }
            SpectatorMessage::Heartbeat { horizon_tick, .. } => {
                assert!(
                    *horizon_tick <= 9,
                    "heartbeat leaked horizon {horizon_tick} > 9 at server_tick 39"
                );
            }
            SpectatorMessage::MatchEnd { .. } => panic!("MatchEnd leaked early"),
            _ => {}
        }
    }

    // Advance server_tick to 40 -> released_horizon becomes 10 -> cmd10 must be released now!
    hub.advance_tick(40);
    let released = recv_until(&mut client, POLL_TIMEOUT, |msgs| {
        msgs.iter()
            .any(|m| matches!(m, SpectatorMessage::CommandBatch { .. }))
    });
    let got_cmds: Vec<SpectatorCommand> = released
        .into_iter()
        .flat_map(|m| match m {
            SpectatorMessage::CommandBatch { commands, .. } => commands,
            _ => Vec::new(),
        })
        .collect();
    assert_eq!(got_cmds, vec![cmd10]);

    // End the match at tick 40: MatchEnd must be held for ~1s while the 30-tick delay drains.
    let end_started = Instant::now();
    hub.end_match(40);
    let early_end = drain_for(&mut client, Duration::from_millis(250));
    assert!(
        !early_end
            .iter()
            .any(|m| matches!(m, SpectatorMessage::MatchEnd { .. })),
        "MatchEnd arrived too early before delay drained: {early_end:?}"
    );

    let drained = recv_until(&mut client, Duration::from_secs(3), |msgs| {
        msgs.iter().any(|m| {
            matches!(
                m,
                SpectatorMessage::MatchEnd {
                    match_id: id,
                    end_tick: 40
                } if *id == match_id
            )
        })
    });
    assert!(
        end_started.elapsed() >= Duration::from_millis(800),
        "MatchEnd drained too fast: {:?}",
        end_started.elapsed()
    );
    assert!(drained.iter().any(|m| matches!(
        m,
        SpectatorMessage::MatchEnd {
            match_id: id,
            end_tick: 40
        } if *id == match_id
    )));
    client.shutdown();
}

#[test]
fn spectator_hub_catches_up_mid_match_joiner_in_batches_and_streams_live() {
    let hub = SpectatorHub::start(
        local_config("", 0, 8),
        GameKind::Myth3,
        "Catchup Server".to_owned(),
    )
    .unwrap();
    let addr = hub.bound_addr();

    let match_id = hub.begin_match(GameKind::Myth3, vec![0xde, 0xad], Vec::new(), Vec::new());
    // Push 300 historical commands (> 256 batch size) up to tick 200.
    let mut expected = Vec::with_capacity(300);
    for i in 0..300u32 {
        let tick = (i * 200) / 300;
        let cmd = sample_cmd(tick, (i % 4) as u8 + 1, &i.to_be_bytes());
        hub.push_command(cmd.clone());
        expected.push(cmd);
    }
    hub.advance_tick(200);
    // Give the hub loop a moment to process all queued commands into released history.
    std::thread::sleep(Duration::from_millis(60));

    let (mut client, welcome) = SpectatorClient::connect(addr, "", CONNECT_TIMEOUT).unwrap();
    assert_eq!(welcome.game_kind, GameKind::Myth3);
    assert!(welcome.match_active);

    let catchup = recv_until(&mut client, POLL_TIMEOUT, |msgs| {
        let count: usize = msgs
            .iter()
            .map(|m| match m {
                SpectatorMessage::CommandBatch { commands, .. } => commands.len(),
                _ => 0,
            })
            .sum();
        count >= 300
    });
    assert!(catchup.iter().any(|m| matches!(
        m,
        SpectatorMessage::MatchStart {
            game_kind: GameKind::Myth3,
            match_id: id,
            ..
        } if *id == match_id
    )));
    let batch_count = catchup
        .iter()
        .filter(|m| matches!(m, SpectatorMessage::CommandBatch { .. }))
        .count();
    assert!(
        batch_count >= 2,
        "expected catch-up commands to be chunked across multiple batches, got {batch_count}"
    );
    let mut got: Vec<SpectatorCommand> = catchup
        .into_iter()
        .flat_map(|m| match m {
            SpectatorMessage::CommandBatch { commands, .. } => commands,
            _ => Vec::new(),
        })
        .collect();
    assert_eq!(got, expected);

    // Subsequent live command arrives seamlessly after catch-up.
    let live_cmd = sample_cmd(205, 1, &[0x42]);
    hub.push_command(live_cmd.clone());
    let live_msgs = recv_until(&mut client, POLL_TIMEOUT, |msgs| {
        msgs.iter()
            .any(|m| matches!(m, SpectatorMessage::CommandBatch { .. }))
    });
    for m in live_msgs {
        if let SpectatorMessage::CommandBatch { commands, .. } = m {
            got.extend(commands);
        }
    }
    assert_eq!(got.last(), Some(&live_cmd));
    client.shutdown();
}

#[test]
fn spectator_hub_maintains_single_connection_across_multiple_matches() {
    let hub = SpectatorHub::start(
        local_config("", 0, 8),
        GameKind::Myth2,
        "Multi-Match Server".to_owned(),
    )
    .unwrap();
    let addr = hub.bound_addr();

    let (mut client, welcome) = SpectatorClient::connect(addr, "", CONNECT_TIMEOUT).unwrap();
    assert!(!welcome.match_active);
    let _ = recv_until(&mut client, POLL_TIMEOUT, |msgs| {
        msgs.iter()
            .any(|m| matches!(m, SpectatorMessage::LobbyStatus { .. }))
    });

    // Match 1
    let m1 = hub.begin_match(GameKind::Myth2, vec![1], Vec::new(), Vec::new());
    hub.push_command(sample_cmd(3, 1, &[0x11]));
    hub.end_match(10);

    let m1_msgs = recv_until(&mut client, POLL_TIMEOUT, |msgs| {
        msgs.iter()
            .any(|m| matches!(m, SpectatorMessage::MatchEnd { match_id, .. } if *match_id == m1))
            && msgs
                .iter()
                .any(|m| matches!(m, SpectatorMessage::LobbyStatus { .. }))
    });
    assert!(m1_msgs.iter().any(|m| matches!(
        m,
        SpectatorMessage::MatchStart { match_id, .. } if *match_id == m1
    )));
    assert!(m1_msgs.iter().any(|m| matches!(
        m,
        SpectatorMessage::CommandBatch { match_id, commands, .. }
            if *match_id == m1 && commands.len() == 1 && commands[0].tick == 3
    )));

    // Match 2 on the exact same TCP connection (no reconnect!)
    let m2 = hub.begin_match(GameKind::Tfl, vec![2, 3], Vec::new(), Vec::new());
    assert!(m2 > m1);
    hub.push_command(sample_cmd(7, 2, &[0x22]));
    hub.end_match(20);

    let m2_msgs = recv_until(&mut client, POLL_TIMEOUT, |msgs| {
        msgs.iter()
            .any(|m| matches!(m, SpectatorMessage::MatchEnd { match_id, .. } if *match_id == m2))
    });
    assert!(m2_msgs.iter().any(|m| matches!(
        m,
        SpectatorMessage::MatchStart {
            game_kind: GameKind::Tfl,
            match_id,
            ..
        } if *match_id == m2
    )));
    assert!(m2_msgs.iter().any(|m| matches!(
        m,
        SpectatorMessage::CommandBatch { match_id, commands, .. }
            if *match_id == m2 && commands.len() == 1 && commands[0].tick == 7
    )));
    client.shutdown();
}

#[test]
fn spectator_hub_truncates_oversized_utf8_wire_strings() {
    // Use 4-byte UTF-8 characters so truncation must respect char boundaries.
    let long_server = "🔥".repeat(MAX_SERVER_NAME_LEN);
    let hub = SpectatorHub::start(local_config("", 0, 8), GameKind::Myth2, long_server).unwrap();
    let addr = hub.bound_addr();

    hub.update_lobby(
        "🗺".repeat(MAX_MAP_NAME_LEN),
        0,
        vec![SpectatorLobbyPlayer {
            name: "⚔".repeat(MAX_PLAYER_NAME_LEN),
            team_name: "🛡".repeat(MAX_TEAM_NAME_LEN),
            primary_color: [0; 3],
            secondary_color: [0; 3],
            is_bot: false,
            ready: true,
        }],
        "⏳".repeat(MAX_REASON_LEN),
    );

    let (mut client, welcome) = SpectatorClient::connect(addr, "", CONNECT_TIMEOUT).unwrap();
    assert!(welcome.server_name.len() <= MAX_SERVER_NAME_LEN);
    assert!(!welcome.server_name.is_empty());

    let lobby = recv_until(&mut client, POLL_TIMEOUT, |msgs| {
        msgs.iter()
            .any(|m| matches!(m, SpectatorMessage::LobbyStatus { .. }))
    });
    let Some(SpectatorMessage::LobbyStatus {
        map_name,
        players,
        waiting_reason,
        ..
    }) = lobby
        .into_iter()
        .find(|m| matches!(m, SpectatorMessage::LobbyStatus { .. }))
    else {
        panic!("expected LobbyStatus");
    };
    assert!(map_name.len() <= MAX_MAP_NAME_LEN && !map_name.is_empty());
    assert_eq!(players.len(), 1);
    assert!(players[0].name.len() <= MAX_PLAYER_NAME_LEN && !players[0].name.is_empty());
    assert!(players[0].team_name.len() <= MAX_TEAM_NAME_LEN && !players[0].team_name.is_empty());
    assert!(waiting_reason.len() <= MAX_REASON_LEN && !waiting_reason.is_empty());

    let match_id = hub.begin_match(
        GameKind::Myth2,
        vec![1, 2],
        Vec::new(),
        vec![SpectatorPluginRef {
            checksum: 1,
            name: "📦".repeat(MAX_PLUGIN_NAME_LEN),
            url: "🔗".repeat(MAX_PLUGIN_URL_LEN),
        }],
    );
    let started = recv_until(&mut client, POLL_TIMEOUT, |msgs| {
        msgs.iter().any(
            |m| matches!(m, SpectatorMessage::MatchStart { match_id: id, .. } if *id == match_id),
        )
    });
    let Some(SpectatorMessage::MatchStart { plugins, .. }) = started
        .into_iter()
        .find(|m| matches!(m, SpectatorMessage::MatchStart { .. }))
    else {
        panic!("expected MatchStart");
    };
    assert_eq!(plugins.len(), 1);
    assert!(plugins[0].name.len() <= MAX_PLUGIN_NAME_LEN && !plugins[0].name.is_empty());
    assert!(plugins[0].url.len() <= MAX_PLUGIN_URL_LEN && !plugins[0].url.is_empty());
    client.shutdown();
}

#[test]
fn spectator_hub_disconnects_client_on_unexpected_frame() {
    let hub = SpectatorHub::start(
        local_config("", 0, 8),
        GameKind::Myth2,
        "Strict Hub".to_owned(),
    )
    .unwrap();
    let addr = hub.bound_addr();

    let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).unwrap();
    write_frame(
        &mut stream,
        &SpectatorMessage::Hello {
            version: SPECTATOR_PROTOCOL_VERSION,
            password: String::new(),
        },
    )
    .unwrap();
    let welcome = read_frame_blocking(&mut stream, CONNECT_TIMEOUT).unwrap();
    assert!(matches!(welcome, SpectatorMessage::Welcome { .. }));
    assert_eq!(hub.spectator_count(), 1);

    // Connected spectators may only send Ping; sending Heartbeat must disconnect them.
    write_frame(
        &mut stream,
        &SpectatorMessage::Heartbeat {
            match_id: 1,
            horizon_tick: 10,
        },
    )
    .unwrap();

    let deadline = Instant::now() + Duration::from_secs(2);
    while hub.spectator_count() > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        hub.spectator_count(),
        0,
        "hub must disconnect client after unexpected non-Ping frame"
    );
}

#[test]
fn spectator_hub_streams_over_4mb_mid_match_catchup_incrementally() {
    let hub = SpectatorHub::start(
        local_config("", 0, 8),
        GameKind::Myth2,
        "Large Catchup".to_owned(),
    )
    .unwrap();
    let addr = hub.bound_addr();

    let match_id = hub.begin_match(GameKind::Myth2, vec![1, 2, 3], Vec::new(), Vec::new());
    // 200 commands * 32 KiB = 6.4 MiB (> 4 MiB client queue limit AND > 2 MiB max frame size).
    let total_cmds = 200u32;
    let payload_len = 32 * 1024;
    for i in 0..total_cmds {
        hub.push_command(SpectatorCommand {
            kind: 5,
            player: (i % 4) as u8,
            tick: i + 1,
            payload: vec![(i & 0xff) as u8; payload_len],
        });
    }
    hub.advance_tick(total_cmds);
    std::thread::sleep(Duration::from_millis(80));

    let (mut client, welcome) = SpectatorClient::connect(addr, "", CONNECT_TIMEOUT).unwrap();
    assert!(welcome.match_active);

    let catchup = recv_until(&mut client, Duration::from_secs(10), |msgs| {
        let count: usize = msgs
            .iter()
            .map(|m| match m {
                SpectatorMessage::CommandBatch { commands, .. } => commands.len(),
                _ => 0,
            })
            .sum();
        count >= total_cmds as usize
    });
    assert!(catchup.iter().any(|m| matches!(
        m,
        SpectatorMessage::MatchStart { match_id: id, .. } if *id == match_id
    )));
    let cmds: Vec<SpectatorCommand> = catchup
        .into_iter()
        .flat_map(|m| match m {
            SpectatorMessage::CommandBatch { commands, .. } => commands,
            _ => Vec::new(),
        })
        .collect();
    assert_eq!(cmds.len(), total_cmds as usize);
    for (idx, cmd) in cmds.iter().enumerate() {
        assert_eq!(cmd.tick, idx as u32 + 1);
        assert_eq!(cmd.payload.len(), payload_len);
        assert_eq!(cmd.payload[0], (idx & 0xff) as u8);
    }

    // Live command after >4 MiB catch-up arrives seamlessly in order.
    let live_cmd = sample_cmd(total_cmds + 5, 1, &[0x99]);
    hub.push_command(live_cmd.clone());
    let live = recv_until(&mut client, POLL_TIMEOUT, |msgs| {
        msgs.iter()
            .any(|m| matches!(m, SpectatorMessage::CommandBatch { .. }))
    });
    let live_cmds: Vec<SpectatorCommand> = live
        .into_iter()
        .flat_map(|m| match m {
            SpectatorMessage::CommandBatch { commands, .. } => commands,
            _ => Vec::new(),
        })
        .collect();
    assert_eq!(live_cmds, vec![live_cmd]);
    client.shutdown();
}
