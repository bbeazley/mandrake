use std::io::Write;
use std::net::{Ipv4Addr, TcpListener};
use std::time::{Duration, Instant};

use mandrake_net::game_kind::GameKind;
use mandrake_net::spectator::{
    DEFAULT_SPECTATOR_PORT, FRAME_HEADER_BYTES, MAX_BUFFER_BYTES, MAX_FRAME_BYTES,
    MAX_PASSWORD_LEN, SPECTATOR_MAGIC, SPECTATOR_PROTOCOL_VERSION, SpectatorClient,
    SpectatorClientError, SpectatorCommand, SpectatorFrameSplitter, SpectatorLobbyPlayer,
    SpectatorMessage, SpectatorPluginRef, SpectatorWelcome, SpectatorWireError, decode_frame,
    encode_frame, read_client_hello, read_frame_blocking, write_frame,
};

fn all_sample_messages() -> Vec<SpectatorMessage> {
    vec![
        SpectatorMessage::Hello {
            version: SPECTATOR_PROTOCOL_VERSION,
            password: "secret-pass".to_owned(),
        },
        SpectatorMessage::Welcome {
            game_kind: GameKind::Myth2,
            delay_ticks: 900,
            server_name: "Gimble's Watch".to_owned(),
            match_active: false,
        },
        SpectatorMessage::Welcome {
            game_kind: GameKind::Tfl,
            delay_ticks: 0,
            server_name: "TFL Arena".to_owned(),
            match_active: true,
        },
        SpectatorMessage::Welcome {
            game_kind: GameKind::Myth3,
            delay_ticks: 300,
            server_name: "Wolf Age".to_owned(),
            match_active: true,
        },
        SpectatorMessage::Denied {
            reason: "incorrect password".to_owned(),
        },
        SpectatorMessage::LobbyStatus {
            map_name: "Willow Creek".to_owned(),
            game_type: 3,
            players: vec![
                SpectatorLobbyPlayer {
                    name: "Alric".to_owned(),
                    team_name: "Legion".to_owned(),
                    primary_color: [0x1234, 0x5678, 0x9abc],
                    secondary_color: [0xffff, 0x0000, 0x8080],
                    is_bot: false,
                    ready: true,
                },
                SpectatorLobbyPlayer {
                    name: "Bot-1".to_owned(),
                    team_name: "Dark".to_owned(),
                    primary_color: [0, 0, 0],
                    secondary_color: [1, 2, 3],
                    is_bot: true,
                    ready: false,
                },
            ],
            waiting_reason: "Waiting for host to start".to_owned(),
        },
        SpectatorMessage::MatchStart {
            game_kind: GameKind::Myth2,
            match_id: 42,
            new_game_data: vec![0xaa; 256],
            vets: vec![1, 2, 3, 4, 5],
            plugins: vec![SpectatorPluginRef {
                checksum: 0xdead_beef,
                name: "ww2_recon.gor".to_owned(),
                url: "https://plugins.example.com/ww2_recon.gor".to_owned(),
            }],
            delay_ticks: 1800,
        },
        SpectatorMessage::CommandBatch {
            match_id: 42,
            horizon_tick: 120,
            commands: vec![
                SpectatorCommand {
                    kind: 2,
                    player: 0,
                    tick: 118,
                    payload: vec![10, 20, 30],
                },
                SpectatorCommand {
                    kind: 10,
                    player: 1,
                    tick: 120,
                    payload: Vec::new(),
                },
            ],
        },
        SpectatorMessage::Heartbeat {
            match_id: 42,
            horizon_tick: 150,
        },
        SpectatorMessage::MatchEnd {
            match_id: 42,
            end_tick: 9000,
        },
        SpectatorMessage::Ping { seq: 7 },
        SpectatorMessage::Pong { seq: 7 },
    ]
}

#[test]
fn constants_match_spec() {
    assert_eq!(SPECTATOR_MAGIC, *b"M2SP");
    assert_eq!(SPECTATOR_PROTOCOL_VERSION, 1);
    assert_eq!(DEFAULT_SPECTATOR_PORT, 3454);
}

#[test]
fn round_trips_every_message_variant() {
    for msg in all_sample_messages() {
        let encoded = encode_frame(&msg).unwrap();
        assert_eq!(&encoded[..4], &SPECTATOR_MAGIC);
        assert_eq!(
            u16::from_be_bytes([encoded[4], encoded[5]]),
            SPECTATOR_PROTOCOL_VERSION
        );
        let decoded = decode_frame(&encoded).unwrap();
        assert_eq!(decoded, msg);
    }
}

#[test]
fn splitter_handles_byte_by_byte_and_chunked_streams() {
    let messages = all_sample_messages();
    let mut stream = Vec::new();
    for msg in &messages {
        stream.extend_from_slice(&encode_frame(msg).unwrap());
    }

    for chunk_size in [1usize, 2, 3, 7, 13, 64, 512] {
        let mut splitter = SpectatorFrameSplitter::new();
        let mut decoded = Vec::new();
        for chunk in stream.chunks(chunk_size) {
            splitter.push(chunk).unwrap();
            while let Some(msg) = splitter.next_message().unwrap() {
                decoded.push(msg);
            }
        }
        assert!(splitter.is_empty());
        assert_eq!(decoded, messages, "failed for chunk_size={chunk_size}");
    }
}

#[test]
fn rejects_malformed_headers_and_limits() {
    let mut bad_magic = encode_frame(&SpectatorMessage::Ping { seq: 1 }).unwrap();
    bad_magic[0] = b'X';
    assert_eq!(
        decode_frame(&bad_magic),
        Err(SpectatorWireError::InvalidMagic)
    );
    let mut splitter = SpectatorFrameSplitter::new();
    splitter.push(&bad_magic[..4]).unwrap();
    assert_eq!(
        splitter.next_message(),
        Err(SpectatorWireError::InvalidMagic)
    );

    let mut bad_ver = encode_frame(&SpectatorMessage::Ping { seq: 1 }).unwrap();
    bad_ver[4..6].copy_from_slice(&2u16.to_be_bytes());
    assert_eq!(
        decode_frame(&bad_ver),
        Err(SpectatorWireError::UnsupportedVersion(2))
    );

    let mut zero_len = Vec::new();
    zero_len.extend_from_slice(&SPECTATOR_MAGIC);
    zero_len.extend_from_slice(&SPECTATOR_PROTOCOL_VERSION.to_be_bytes());
    zero_len.extend_from_slice(&0u32.to_be_bytes());
    assert_eq!(decode_frame(&zero_len), Err(SpectatorWireError::EmptyFrame));

    let mut oversized = Vec::new();
    oversized.extend_from_slice(&SPECTATOR_MAGIC);
    oversized.extend_from_slice(&SPECTATOR_PROTOCOL_VERSION.to_be_bytes());
    oversized.extend_from_slice(&((MAX_FRAME_BYTES as u32) + 1).to_be_bytes());
    assert_eq!(
        decode_frame(&oversized),
        Err(SpectatorWireError::FrameTooLarge {
            size: MAX_FRAME_BYTES + 1,
            max: MAX_FRAME_BYTES,
        })
    );

    let mut splitter = SpectatorFrameSplitter::new();
    splitter.push(&oversized).unwrap();
    assert_eq!(
        splitter.next_message(),
        Err(SpectatorWireError::FrameTooLarge {
            size: MAX_FRAME_BYTES + 1,
            max: MAX_FRAME_BYTES,
        })
    );

    let mut overflow_splitter = SpectatorFrameSplitter::new();
    let chunk = vec![0u8; MAX_BUFFER_BYTES];
    overflow_splitter.push(&chunk).unwrap();
    assert_eq!(
        overflow_splitter.push(&[0u8]),
        Err(SpectatorWireError::BufferOverflow {
            size: MAX_BUFFER_BYTES + 1,
            max: MAX_BUFFER_BYTES,
        })
    );

    let valid = encode_frame(&SpectatorMessage::Ping { seq: 9 }).unwrap();
    assert_eq!(
        decode_frame(&valid[..valid.len() - 1]),
        Err(SpectatorWireError::Truncated)
    );
    let mut with_extra = valid.clone();
    with_extra.push(0x99);
    assert_eq!(
        decode_frame(&with_extra),
        Err(SpectatorWireError::TrailingBytes(1))
    );

    let mut bad_tag = valid.clone();
    bad_tag[FRAME_HEADER_BYTES] = 250;
    assert_eq!(
        decode_frame(&bad_tag),
        Err(SpectatorWireError::UnknownTag(250))
    );

    let too_long_pw = SpectatorMessage::Hello {
        version: SPECTATOR_PROTOCOL_VERSION,
        password: "a".repeat(MAX_PASSWORD_LEN + 1),
    };
    assert_eq!(
        encode_frame(&too_long_pw),
        Err(SpectatorWireError::LimitExceeded {
            field: "password",
            len: MAX_PASSWORD_LEN + 1,
            max: MAX_PASSWORD_LEN,
        })
    );

    let mut bad_utf8 = encode_frame(&SpectatorMessage::Denied {
        reason: "ok".to_owned(),
    })
    .unwrap();
    let last = bad_utf8.len();
    bad_utf8[last - 2] = 0xff;
    bad_utf8[last - 1] = 0xfe;
    assert_eq!(
        decode_frame(&bad_utf8),
        Err(SpectatorWireError::InvalidUtf8)
    );

    let mut bad_bool = encode_frame(&SpectatorMessage::Welcome {
        game_kind: GameKind::Myth2,
        delay_ticks: 0,
        server_name: "s".to_owned(),
        match_active: true,
    })
    .unwrap();
    *bad_bool.last_mut().unwrap() = 2;
    assert_eq!(
        decode_frame(&bad_bool),
        Err(SpectatorWireError::InvalidBool(2))
    );
}

#[test]
fn loopback_handshake_streaming_ping_pong_and_disconnect() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = listener.local_addr().unwrap();

    let expected_lobby = SpectatorMessage::LobbyStatus {
        map_name: "Gimble in the Wabe".to_owned(),
        game_type: 0,
        players: vec![SpectatorLobbyPlayer {
            name: "Host".to_owned(),
            team_name: "Blue".to_owned(),
            primary_color: [100, 200, 300],
            secondary_color: [400, 500, 600],
            is_bot: false,
            ready: true,
        }],
        waiting_reason: "Preparing match".to_owned(),
    };
    let expected_start = SpectatorMessage::MatchStart {
        game_kind: GameKind::Myth2,
        match_id: 9,
        new_game_data: vec![1, 2, 3, 4],
        vets: vec![5, 6],
        plugins: vec![],
        delay_ticks: 600,
    };
    let expected_batch = SpectatorMessage::CommandBatch {
        match_id: 9,
        horizon_tick: 30,
        commands: vec![SpectatorCommand {
            kind: 2,
            player: 0,
            tick: 15,
            payload: vec![7, 8, 9],
        }],
    };
    let expected_hb = SpectatorMessage::Heartbeat {
        match_id: 9,
        horizon_tick: 60,
    };
    let expected_end = SpectatorMessage::MatchEnd {
        match_id: 9,
        end_tick: 90,
    };

    let lobby_srv = expected_lobby.clone();
    let start_srv = expected_start.clone();
    let batch_srv = expected_batch.clone();
    let hb_srv = expected_hb.clone();
    let end_srv = expected_end.clone();

    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let (ver, pw) = read_client_hello(&mut stream, Duration::from_secs(2)).unwrap();
        assert_eq!(ver, SPECTATOR_PROTOCOL_VERSION);
        assert_eq!(pw, "letmein");

        write_frame(
            &mut stream,
            &SpectatorMessage::Welcome {
                game_kind: GameKind::Myth2,
                delay_ticks: 600,
                server_name: "Test Relay".to_owned(),
                match_active: true,
            },
        )
        .unwrap();

        write_frame(&mut stream, &lobby_srv).unwrap();
        write_frame(&mut stream, &start_srv).unwrap();
        write_frame(&mut stream, &batch_srv).unwrap();
        write_frame(&mut stream, &hb_srv).unwrap();

        let ping = read_frame_blocking(&mut stream, Duration::from_secs(2)).unwrap();
        assert_eq!(ping, SpectatorMessage::Ping { seq: 55 });
        write_frame(&mut stream, &SpectatorMessage::Pong { seq: 55 }).unwrap();
        write_frame(&mut stream, &end_srv).unwrap();
    });

    let (mut client, welcome) =
        SpectatorClient::connect(addr, "letmein", Duration::from_secs(2)).unwrap();
    assert_eq!(
        welcome,
        SpectatorWelcome {
            game_kind: GameKind::Myth2,
            delay_ticks: 600,
            server_name: "Test Relay".to_owned(),
            match_active: true,
        }
    );

    client.send_ping(55).unwrap();

    let mut received = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    let saw_disconnect = loop {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for stream end"
        );
        match client.poll() {
            Ok(msgs) => received.extend(msgs),
            Err(SpectatorClientError::Disconnected) => break true,
            Err(e) => panic!("unexpected poll error: {e}"),
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(saw_disconnect);
    assert_eq!(
        received,
        vec![
            expected_lobby,
            expected_start,
            expected_batch,
            expected_hb,
            SpectatorMessage::Pong { seq: 55 },
            expected_end,
        ]
    );

    server.join().unwrap();
}

#[test]
fn loopback_password_denial_and_timeout() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = listener.local_addr().unwrap();

    let server = std::thread::spawn(move || {
        let (mut s1, _) = listener.accept().unwrap();
        let (_, pw) = read_client_hello(&mut s1, Duration::from_secs(2)).unwrap();
        assert_eq!(pw, "wrong");
        write_frame(
            &mut s1,
            &SpectatorMessage::Denied {
                reason: "bad password".to_owned(),
            },
        )
        .unwrap();

        let (mut s2, _) = listener.accept().unwrap();
        let _ = read_client_hello(&mut s2, Duration::from_secs(2)).unwrap();
        let _ = s2.write_all(&SPECTATOR_MAGIC);
        std::thread::sleep(Duration::from_millis(250));
    });

    match SpectatorClient::connect(addr, "wrong", Duration::from_secs(2)) {
        Err(SpectatorClientError::Denied(reason)) => assert_eq!(reason, "bad password"),
        Ok(_) => panic!("expected denial"),
        Err(other) => panic!("expected Denied, got {other:?}"),
    }

    match SpectatorClient::connect(addr, "ok", Duration::from_millis(80)) {
        Err(SpectatorClientError::Timeout) => {}
        Ok(_) => panic!("expected timeout"),
        Err(other) => panic!("expected Timeout, got {other:?}"),
    }

    server.join().unwrap();
}

#[test]
fn splitter_with_tight_limits_and_cursor_compaction() {
    let mut tight = SpectatorFrameSplitter::with_limits(4096, 512);
    let oversized_frame = encode_frame(&SpectatorMessage::MatchStart {
        game_kind: GameKind::Myth2,
        match_id: 1,
        new_game_data: vec![0xaa; 600],
        vets: Vec::new(),
        plugins: Vec::new(),
        delay_ticks: 0,
    })
    .unwrap();
    tight.push(&oversized_frame[..FRAME_HEADER_BYTES]).unwrap();
    assert_eq!(
        tight.next_message(),
        Err(SpectatorWireError::FrameTooLarge {
            size: oversized_frame.len() - FRAME_HEADER_BYTES,
            max: 512,
        })
    );

    let mut tight_buf = SpectatorFrameSplitter::with_limits(64, 512);
    tight_buf.push(&[0u8; 64]).unwrap();
    assert_eq!(
        tight_buf.push(&[0u8]),
        Err(SpectatorWireError::BufferOverflow { size: 65, max: 64 })
    );

    // Burst 5000 small frames (75 KiB) in one push and drain with cursor compaction.
    let mut bulk = SpectatorFrameSplitter::new();
    let mut stream = Vec::with_capacity(5000 * 15);
    for seq in 0..5000u32 {
        stream.extend_from_slice(&encode_frame(&SpectatorMessage::Ping { seq }).unwrap());
    }
    bulk.push(&stream).unwrap();
    assert_eq!(bulk.buffered_len(), stream.len());
    for seq in 0..5000u32 {
        assert_eq!(
            bulk.next_message().unwrap(),
            Some(SpectatorMessage::Ping { seq })
        );
    }
    assert!(bulk.is_empty());
    assert_eq!(bulk.buffered_len(), 0);
}

#[test]
fn client_poll_handles_over_4mb_catchup_burst_without_buffer_overflow() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = listener.local_addr().unwrap();

    // 100 batches * ~56 KiB = ~5.6 MiB (> MAX_BUFFER_BYTES = 4 MiB).
    let batch_count = 100u32;
    let payload_size = 56 * 1024;
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = read_client_hello(&mut stream, Duration::from_secs(2)).unwrap();
        write_frame(
            &mut stream,
            &SpectatorMessage::Welcome {
                game_kind: GameKind::Myth2,
                delay_ticks: 0,
                server_name: "Burst Relay".to_owned(),
                match_active: true,
            },
        )
        .unwrap();

        for i in 0..batch_count {
            let msg = SpectatorMessage::CommandBatch {
                match_id: 1,
                horizon_tick: i + 1,
                commands: vec![SpectatorCommand {
                    kind: 2,
                    player: 0,
                    tick: i + 1,
                    payload: vec![(i & 0xff) as u8; payload_size],
                }],
            };
            write_frame(&mut stream, &msg).unwrap();
        }
    });

    let (mut client, _) = SpectatorClient::connect(addr, "", Duration::from_secs(2)).unwrap();
    let mut received = 0u32;
    let mut polls_with_msgs = 0u32;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for >4 MiB burst (got {received}/{batch_count})"
        );
        match client.poll() {
            Ok(msgs) => {
                if !msgs.is_empty() {
                    polls_with_msgs += 1;
                }
                for msg in msgs {
                    match msg {
                        SpectatorMessage::CommandBatch {
                            horizon_tick,
                            commands,
                            ..
                        } => {
                            assert_eq!(horizon_tick, received + 1);
                            assert_eq!(commands.len(), 1);
                            assert_eq!(commands[0].payload.len(), payload_size);
                            assert_eq!(commands[0].payload[0], (received & 0xff) as u8);
                            received += 1;
                        }
                        other => panic!("unexpected message: {other:?}"),
                    }
                }
            }
            Err(SpectatorClientError::Disconnected) => break,
            Err(e) => panic!("unexpected poll error during >4 MiB burst: {e}"),
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(received, batch_count);
    assert!(
        polls_with_msgs > 1,
        "expected >4 MiB burst to be paced across multiple poll() calls"
    );
    server.join().unwrap();
}
