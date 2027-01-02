use clap::Parser;
use mandrake_net::game_kind::GameKind;
use mandrake_net::spectator::DEFAULT_SPECTATOR_PORT;

use crate::args::{Args, wants_menu};

use super::{SpectatorPhase, game_from_kind};

#[test]
fn cli_spectate_parses_host_port_default_port_ipv6_and_password() {
    let a = Args::try_parse_from(["mandrake", "--spectate", "play.example.com"]).unwrap();
    assert_eq!(
        a.spectate.as_deref(),
        Some(format!("play.example.com:{DEFAULT_SPECTATOR_PORT}").as_str())
    );
    assert_eq!(a.spectate_password, None);
    assert!(!wants_menu(&a));

    let b = Args::try_parse_from([
        "mandrake",
        "--spectate",
        "127.0.0.1:4567",
        "--spectate-password",
        "secret-pass",
    ])
    .unwrap();
    assert_eq!(b.spectate.as_deref(), Some("127.0.0.1:4567"));
    assert_eq!(b.spectate_password.as_deref(), Some("secret-pass"));
    assert!(!wants_menu(&b));

    let v6_def = Args::try_parse_from(["mandrake", "--spectate", "[::1]"]).unwrap();
    assert_eq!(
        v6_def.spectate.as_deref(),
        Some(format!("[::1]:{DEFAULT_SPECTATOR_PORT}").as_str())
    );

    let v6_port = Args::try_parse_from(["mandrake", "--spectate", "[::1]:4000"]).unwrap();
    assert_eq!(v6_port.spectate.as_deref(), Some("[::1]:4000"));

    for bad in ["", "   ", "host:0", "host:notaport", ":3454", "::1", "[::1"] {
        assert!(
            Args::try_parse_from(["mandrake", "--spectate", bad]).is_err(),
            "expected '{bad}' to fail"
        );
    }

    assert!(
        Args::try_parse_from([
            "mandrake",
            "--spectate",
            "127.0.0.1",
            "--net-join",
            "127.0.0.1:3453"
        ])
        .is_err()
    );
    assert!(
        Args::try_parse_from(["mandrake", "--spectate", "127.0.0.1", "--play", "cr01"]).is_err()
    );
    assert!(
        Args::try_parse_from([
            "mandrake",
            "--spectate",
            "127.0.0.1",
            "--open-url",
            "mandrake://spectate/127.0.0.1"
        ])
        .is_err()
    );
}

#[test]
fn open_url_spectate_parses_and_resolves_to_spectate_address() {
    let args = Args::try_parse_from([
        "mandrake",
        "--open-url",
        "mandrake://spectate/play.example.com",
    ])
    .unwrap();
    assert_eq!(
        args.open_url.as_deref(),
        Some("mandrake://spectate/play.example.com")
    );

    let target =
        mandrake_conf::InviteTarget::parse("mandrake://spectate/play.example.com").unwrap();
    assert_eq!(
        target,
        mandrake_conf::InviteTarget::Spectate {
            host: "play.example.com".to_owned(),
            port: DEFAULT_SPECTATOR_PORT,
        }
    );

    let target_port =
        mandrake_conf::InviteTarget::parse("mandrake://spectate/play.example.com:4000").unwrap();
    assert_eq!(
        target_port,
        mandrake_conf::InviteTarget::Spectate {
            host: "play.example.com".to_owned(),
            port: 4000,
        }
    );
}

#[test]
fn game_from_kind_maps_all_three_titles() {
    assert_eq!(
        game_from_kind(GameKind::Myth2),
        mandrake_tag::tfl::Game::Myth2
    );
    assert_eq!(game_from_kind(GameKind::Tfl), mandrake_tag::tfl::Game::Tfl);
    assert_eq!(
        game_from_kind(GameKind::Myth3),
        mandrake_tag::tfl::Game::Myth3
    );
}

#[cfg(not(target_arch = "wasm32"))]
mod loopback_tests {
    use std::net::{Ipv4Addr, TcpListener};
    use std::thread;
    use std::time::Duration;

    use mandrake_net::spectator::{
        SPECTATOR_PROTOCOL_VERSION, SpectatorCommand, SpectatorLobbyPlayer, SpectatorMessage,
        read_client_hello, write_frame,
    };

    use super::super::session::{
        CATCHUP_MAX_TICKS_PER_FRAME, CATCHUP_THRESHOLD_TICKS, SpectatorSession,
        ticks_to_advance_for,
    };
    use super::*;

    fn poll_until(session: &mut SpectatorSession, mut pred: impl FnMut(&SpectatorSession) -> bool) {
        for _ in 0..200 {
            session.poll();
            if pred(session) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!(
            "timed out waiting for spectator state; status={:?}",
            session.status()
        );
    }

    #[test]
    fn pacing_invariants_cover_buffering_live_and_catchup() {
        assert_eq!(ticks_to_advance_for(false, 0, 100, 1), 0);
        assert_eq!(ticks_to_advance_for(true, 50, 50, 2), 0);
        assert_eq!(ticks_to_advance_for(true, 55, 50, 2), 0);

        // Live pacing (within threshold): advances smoothly by polls, never past horizon.
        assert_eq!(ticks_to_advance_for(true, 100, 105, 1), 1);
        assert_eq!(ticks_to_advance_for(true, 100, 102, 4), 2);
        assert_eq!(
            ticks_to_advance_for(true, 100, 100 + CATCHUP_THRESHOLD_TICKS, 1),
            1
        );

        // Catch-up pacing (beyond threshold): fast-forwards up to CATCHUP_MAX_TICKS_PER_FRAME.
        assert_eq!(
            ticks_to_advance_for(true, 100, 100 + CATCHUP_THRESHOLD_TICKS + 1, 1),
            CATCHUP_THRESHOLD_TICKS + 1
        );
        assert_eq!(
            ticks_to_advance_for(true, 100, 500, 1),
            CATCHUP_MAX_TICKS_PER_FRAME
        );
    }

    #[test]
    fn handshake_detects_all_game_kinds_and_rejects_denied() {
        for kind in [GameKind::Myth2, GameKind::Tfl, GameKind::Myth3] {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let addr = listener.local_addr().unwrap();
            let srv = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let (ver, pass) = read_client_hello(&mut stream, Duration::from_secs(2)).unwrap();
                assert_eq!(ver, SPECTATOR_PROTOCOL_VERSION);
                assert_eq!(pass, "pw");
                write_frame(
                    &mut stream,
                    &SpectatorMessage::Welcome {
                        game_kind: kind,
                        delay_ticks: 0,
                        server_name: format!("Server-{kind:?}"),
                        match_active: false,
                    },
                )
                .unwrap();
            });

            let session = SpectatorSession::connect_with_timeout(
                &addr.to_string(),
                "pw",
                Duration::from_secs(2),
            )
            .unwrap();
            assert_eq!(session.game_kind(), kind);
            assert_eq!(session.status().phase, SpectatorPhase::WaitingForMatch);
            srv.join().unwrap();
        }

        // Denied password
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_client_hello(&mut stream, Duration::from_secs(2)).unwrap();
            write_frame(
                &mut stream,
                &SpectatorMessage::Denied {
                    reason: "bad password".to_owned(),
                },
            )
            .unwrap();
        });
        let err = match SpectatorSession::connect_with_timeout(
            &addr.to_string(),
            "wrong",
            Duration::from_secs(2),
        ) {
            Ok(_) => panic!("expected Denied error"),
            Err(e) => e,
        };
        assert!(err.to_string().contains("bad password"), "got: {err}");
        srv.join().unwrap();
    }

    #[test]
    fn session_lifecycle_lobby_delay_catchup_live_end_and_next_match() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx_step, rx_step) = std::sync::mpsc::channel::<&'static str>();

        let srv = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_client_hello(&mut stream, Duration::from_secs(2)).unwrap();
            write_frame(
                &mut stream,
                &SpectatorMessage::Welcome {
                    game_kind: GameKind::Myth2,
                    delay_ticks: 900,
                    server_name: "Tournament Relay".to_owned(),
                    match_active: false,
                },
            )
            .unwrap();
            write_frame(
                &mut stream,
                &SpectatorMessage::LobbyStatus {
                    map_name: "Gimble in the Wabe".to_owned(),
                    game_type: 0,
                    players: vec![SpectatorLobbyPlayer {
                        name: "Alice".to_owned(),
                        team_name: "Red".to_owned(),
                        primary_color: [0xffff, 0, 0],
                        secondary_color: [0, 0, 0],
                        is_bot: false,
                        ready: true,
                    }],
                    waiting_reason: "Starting soon".to_owned(),
                },
            )
            .unwrap();

            assert_eq!(rx_step.recv().unwrap(), "start1");
            write_frame(
                &mut stream,
                &SpectatorMessage::MatchStart {
                    game_kind: GameKind::Myth2,
                    match_id: 1,
                    new_game_data: vec![1, 2, 3],
                    vets: vec![4, 5],
                    plugins: Vec::new(),
                    delay_ticks: 900,
                },
            )
            .unwrap();

            assert_eq!(rx_step.recv().unwrap(), "batch1");
            write_frame(
                &mut stream,
                &SpectatorMessage::CommandBatch {
                    match_id: 1,
                    commands: vec![SpectatorCommand {
                        kind: 5,
                        player: 1,
                        tick: 10,
                        payload: vec![0xaa, 0xbb],
                    }],
                    horizon_tick: 100,
                },
            )
            .unwrap();

            assert_eq!(rx_step.recv().unwrap(), "end1");
            write_frame(
                &mut stream,
                &SpectatorMessage::MatchEnd {
                    match_id: 1,
                    end_tick: 100,
                },
            )
            .unwrap();

            assert_eq!(rx_step.recv().unwrap(), "start2");
            write_frame(
                &mut stream,
                &SpectatorMessage::MatchStart {
                    game_kind: GameKind::Myth2,
                    match_id: 2,
                    new_game_data: vec![9, 8, 7],
                    vets: Vec::new(),
                    plugins: Vec::new(),
                    delay_ticks: 0,
                },
            )
            .unwrap();
            // Stale command for match 1 must be ignored after match 2 starts.
            write_frame(
                &mut stream,
                &SpectatorMessage::CommandBatch {
                    match_id: 1,
                    commands: vec![SpectatorCommand {
                        kind: 5,
                        player: 1,
                        tick: 101,
                        payload: vec![0xff],
                    }],
                    horizon_tick: 105,
                },
            )
            .unwrap();
            write_frame(
                &mut stream,
                &SpectatorMessage::Heartbeat {
                    match_id: 2,
                    horizon_tick: 10,
                },
            )
            .unwrap();

            assert_eq!(rx_step.recv().unwrap(), "close");
            drop(stream);
        });

        let mut session =
            SpectatorSession::connect_with_timeout(&addr.to_string(), "", Duration::from_secs(2))
                .unwrap();
        poll_until(&mut session, |s| s.status().lobby_status.is_some());
        let st = session.status();
        assert_eq!(st.phase, SpectatorPhase::WaitingForMatch);
        assert_eq!(
            st.lobby_status.as_ref().unwrap().map_name,
            "Gimble in the Wabe"
        );

        // Match 1 starts with 900-tick delay -> BufferingDelay before horizon arrives.
        tx_step.send("start1").unwrap();
        poll_until(&mut session, SpectatorSession::has_pending_match_start);
        let m1 = session.take_match_start().unwrap();
        assert_eq!(m1.match_id, 1);
        assert_eq!(m1.new_game_data, vec![1, 2, 3]);
        assert_eq!(m1.vets, vec![4, 5]);
        let st = session.status();
        assert!(
            matches!(
                st.phase,
                SpectatorPhase::BufferingDelay { remaining_ticks } if remaining_ticks > 0 && remaining_ticks <= 900
            ),
            "expected BufferingDelay, got {:?}",
            st.phase
        );
        assert_eq!(session.ticks_to_advance(1), 0);

        // CommandBatch arrives with horizon 100 -> CatchingUp.
        tx_step.send("batch1").unwrap();
        poll_until(&mut session, |s| s.status().horizon_tick == 100);
        assert_eq!(
            session.status().phase,
            SpectatorPhase::CatchingUp {
                current_tick: 0,
                target_tick: 100
            }
        );
        assert_eq!(session.ticks_to_advance(1), CATCHUP_MAX_TICKS_PER_FRAME);
        let cmds = session.drain_commands();
        assert_eq!(cmds.len(), 1);
        assert_eq!(cmds[0].tick, 10);

        // Catch up close to horizon -> Live.
        session.note_sim_tick(95);
        assert_eq!(session.status().phase, SpectatorPhase::Live);
        assert_eq!(session.ticks_to_advance(1), 1);

        // Match 1 ends at tick 100.
        tx_step.send("end1").unwrap();
        session.note_sim_tick(100);
        poll_until(&mut session, |s| {
            s.status().phase == SpectatorPhase::MatchEnded
        });
        assert_eq!(session.ticks_to_advance(1), 0);

        // Match 2 starts -> stale match 1 command ignored, match 2 heartbeat accepted.
        tx_step.send("start2").unwrap();
        poll_until(&mut session, |s| {
            s.has_pending_match_start() && s.status().horizon_tick == 10
        });
        let m2 = session.take_match_start().unwrap();
        assert_eq!(m2.match_id, 2);
        assert!(session.drain_commands().is_empty());
        assert_eq!(session.status().phase, SpectatorPhase::Live);

        // Server closes -> Disconnected.
        tx_step.send("close").unwrap();
        poll_until(&mut session, SpectatorSession::is_disconnected);
        assert!(matches!(
            session.status().phase,
            SpectatorPhase::Disconnected(_)
        ));
        srv.join().unwrap();
    }

    #[test]
    fn drain_sim_packets_emits_horizon_heartbeats_dedups_and_resets_across_matches() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx_step, rx_step) = std::sync::mpsc::channel::<&'static str>();

        let srv = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_client_hello(&mut stream, Duration::from_secs(2)).unwrap();
            write_frame(
                &mut stream,
                &SpectatorMessage::Welcome {
                    game_kind: GameKind::Myth2,
                    delay_ticks: 0,
                    server_name: "Horizon Test".to_owned(),
                    match_active: true,
                },
            )
            .unwrap();
            write_frame(
                &mut stream,
                &SpectatorMessage::MatchStart {
                    game_kind: GameKind::Myth2,
                    match_id: 1,
                    new_game_data: vec![1],
                    vets: Vec::new(),
                    plugins: Vec::new(),
                    delay_ticks: 0,
                },
            )
            .unwrap();

            assert_eq!(rx_step.recv().unwrap(), "hb1");
            write_frame(
                &mut stream,
                &SpectatorMessage::Heartbeat {
                    match_id: 1,
                    horizon_tick: 12,
                },
            )
            .unwrap();

            assert_eq!(rx_step.recv().unwrap(), "hb1_dup");
            write_frame(
                &mut stream,
                &SpectatorMessage::Heartbeat {
                    match_id: 1,
                    horizon_tick: 12,
                },
            )
            .unwrap();

            assert_eq!(rx_step.recv().unwrap(), "batch_ahead");
            write_frame(
                &mut stream,
                &SpectatorMessage::CommandBatch {
                    match_id: 1,
                    commands: vec![SpectatorCommand {
                        kind: 5,
                        player: 0,
                        tick: 20,
                        payload: vec![1, 2],
                    }],
                    horizon_tick: 30,
                },
            )
            .unwrap();

            assert_eq!(rx_step.recv().unwrap(), "batch_exact");
            write_frame(
                &mut stream,
                &SpectatorMessage::CommandBatch {
                    match_id: 1,
                    commands: vec![SpectatorCommand {
                        kind: 5,
                        player: 0,
                        tick: 40,
                        payload: vec![3, 4],
                    }],
                    horizon_tick: 40,
                },
            )
            .unwrap();

            assert_eq!(rx_step.recv().unwrap(), "match2");
            write_frame(
                &mut stream,
                &SpectatorMessage::MatchStart {
                    game_kind: GameKind::Myth2,
                    match_id: 2,
                    new_game_data: vec![2],
                    vets: Vec::new(),
                    plugins: Vec::new(),
                    delay_ticks: 0,
                },
            )
            .unwrap();
            write_frame(
                &mut stream,
                &SpectatorMessage::Heartbeat {
                    match_id: 2,
                    horizon_tick: 5,
                },
            )
            .unwrap();

            assert_eq!(rx_step.recv().unwrap(), "close");
            drop(stream);
        });

        let mut session =
            SpectatorSession::connect_with_timeout(&addr.to_string(), "", Duration::from_secs(2))
                .unwrap();
        poll_until(&mut session, SpectatorSession::has_pending_match_start);
        assert_eq!(session.take_match_start().unwrap().match_id, 1);
        assert!(session.drain_sim_packets().is_empty());

        tx_step.send("hb1").unwrap();
        poll_until(&mut session, |s| s.status().horizon_tick == 12);
        let pkts = session.drain_sim_packets();
        assert_eq!(pkts.len(), 1);
        assert_eq!(pkts[0].tick, 12);
        assert_eq!(pkts[0].player_index, 0xff);
        assert_eq!(pkts[0].command_type, mandrake_rec::CommandType::Null);

        assert!(session.drain_sim_packets().is_empty());
        tx_step.send("hb1_dup").unwrap();
        thread::sleep(Duration::from_millis(20));
        session.poll();
        assert!(session.drain_sim_packets().is_empty());

        tx_step.send("batch_ahead").unwrap();
        poll_until(&mut session, |s| s.status().horizon_tick == 30);
        let pkts = session.drain_sim_packets();
        assert_eq!(pkts.len(), 2);
        assert_eq!(pkts[0].tick, 20);
        assert_eq!(pkts[0].command_type.to_u8(), 5);
        assert_eq!(pkts[1].tick, 30);
        assert_eq!(pkts[1].player_index, 0xff);
        assert_eq!(pkts[1].command_type, mandrake_rec::CommandType::Null);

        tx_step.send("batch_exact").unwrap();
        poll_until(&mut session, |s| s.status().horizon_tick == 40);
        let pkts = session.drain_sim_packets();
        assert_eq!(pkts.len(), 1);
        assert_eq!(pkts[0].tick, 40);
        assert_eq!(pkts[0].command_type.to_u8(), 5);

        tx_step.send("match2").unwrap();
        poll_until(&mut session, |s| {
            s.has_pending_match_start() && s.status().horizon_tick == 5
        });
        assert_eq!(session.take_match_start().unwrap().match_id, 2);
        let pkts = session.drain_sim_packets();
        assert_eq!(pkts.len(), 1);
        assert_eq!(pkts[0].tick, 5);
        assert_eq!(pkts[0].player_index, 0xff);
        assert_eq!(pkts[0].command_type, mandrake_rec::CommandType::Null);

        tx_step.send("close").unwrap();
        srv.join().unwrap();
    }

    #[test]
    fn fail_transition_disconnects_and_suppresses_new_match_packets() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx_step, rx_step) = std::sync::mpsc::channel::<&'static str>();

        let srv = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_client_hello(&mut stream, Duration::from_secs(2)).unwrap();
            write_frame(
                &mut stream,
                &SpectatorMessage::Welcome {
                    game_kind: GameKind::Myth2,
                    delay_ticks: 0,
                    server_name: "Fail Transition Test".to_owned(),
                    match_active: true,
                },
            )
            .unwrap();
            write_frame(
                &mut stream,
                &SpectatorMessage::MatchStart {
                    game_kind: GameKind::Myth2,
                    match_id: 2,
                    new_game_data: vec![7, 8, 9],
                    vets: Vec::new(),
                    plugins: Vec::new(),
                    delay_ticks: 0,
                },
            )
            .unwrap();
            write_frame(
                &mut stream,
                &SpectatorMessage::CommandBatch {
                    match_id: 2,
                    commands: vec![SpectatorCommand {
                        kind: 5,
                        player: 0,
                        tick: 15,
                        payload: vec![1, 2, 3],
                    }],
                    horizon_tick: 25,
                },
            )
            .unwrap();

            assert_eq!(rx_step.recv().unwrap(), "more");
            let _ = write_frame(
                &mut stream,
                &SpectatorMessage::CommandBatch {
                    match_id: 2,
                    commands: vec![SpectatorCommand {
                        kind: 5,
                        player: 0,
                        tick: 30,
                        payload: vec![4, 5, 6],
                    }],
                    horizon_tick: 40,
                },
            );
            drop(stream);
        });

        let mut session =
            SpectatorSession::connect_with_timeout(&addr.to_string(), "", Duration::from_secs(2))
                .unwrap();
        poll_until(&mut session, |s| {
            s.has_pending_match_start() && s.status().horizon_tick == 25
        });

        session.fail_transition("Failed to load match 2: missing plugin".to_owned());

        assert!(session.is_disconnected());
        assert_eq!(
            session.status().phase,
            SpectatorPhase::Disconnected("Failed to load match 2: missing plugin".to_owned())
        );
        assert!(!session.has_pending_match_start());
        assert!(session.take_match_start().is_none());
        assert!(session.drain_commands().is_empty());
        assert!(session.drain_sim_packets().is_empty());
        assert_eq!(session.ticks_to_advance(1), 0);

        tx_step.send("more").unwrap();
        thread::sleep(Duration::from_millis(20));
        session.poll();
        session.note_sim_tick(10);

        assert!(session.is_disconnected());
        assert_eq!(
            session.status().phase,
            SpectatorPhase::Disconnected("Failed to load match 2: missing plugin".to_owned())
        );
        assert!(session.drain_sim_packets().is_empty());
        assert_eq!(session.ticks_to_advance(1), 0);

        srv.join().unwrap();
    }
}
