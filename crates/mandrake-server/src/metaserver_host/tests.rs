use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Instant;

use mandrake_m3_sim::scoring::{M3PlayerRuntime, M3TeamScoreSnapshot};
use mandrake_net::game_description::{FLAG_CLOSED, FLAG_IN_PROGRESS, GameDescription};
use mandrake_net::game_kind::GameKind;
use mandrake_net::metaserver::client::MetaserverClient;
use mandrake_net::metaserver::declaration::ClientKind;
use mandrake_net::metaserver::wire::{
    GameListEntry, GamePlayerTeamEntry, HostProxyConnect, MetaserverGameBlob, MetaserverPlayerData,
    verb,
};
use mandrake_net::player_data::PlayerData;
use mandrake_rec::CommandPacket;
use mandrake_rec::m3::M3PlayerInfo;
use mandrake_rec::writer::NewGameData;
use mandrake_sim::Simulation;

use super::connection::{ActiveGame, ConnState, configure_stream};
use super::proxy_dial::{ActiveDialGuard, connect_tcp_addrs};
use super::*;
use crate::config::MetaserverHostConfig;

#[test]
fn ssrf_guard_blocks_private_loopback_link_local_and_mapped_v6() {
    let blocked = [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(172, 16, 5, 4)),
        IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)),
        IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
        IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(224, 0, 0, 1)),
        IpAddr::V4(Ipv4Addr::BROADCAST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        IpAddr::V6("fe80::1".parse().unwrap()),
        IpAddr::V6("fc00::1".parse().unwrap()),
        IpAddr::V6("fec0::1".parse().unwrap()),
        IpAddr::V6("2001:db8::1".parse().unwrap()),
        IpAddr::V6("2001::1".parse().unwrap()),
        IpAddr::V6("::ffff:127.0.0.1".parse().unwrap()),
        IpAddr::V6("::ffff:10.0.0.1".parse().unwrap()),
        IpAddr::V6("::ffff:93.184.216.34".parse().unwrap()),
        IpAddr::V6("::ffff:0:10.0.0.1".parse().unwrap()),
        IpAddr::V6("::127.0.0.1".parse().unwrap()),
        IpAddr::V6("64:ff9b::127.0.0.1".parse().unwrap()),
        IpAddr::V6("64:ff9b:1::10.0.0.1".parse().unwrap()),
        IpAddr::V6("2002:7f00:0001::1".parse().unwrap()),
    ];
    for ip in blocked {
        assert!(
            !proxy_target_allowed(ip, false),
            "expected {ip} to be blocked when allow_private=false"
        );
        assert!(
            proxy_target_allowed(ip, true),
            "expected {ip} to be allowed when allow_private=true"
        );
    }

    let public = [
        IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
        IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
        IpAddr::V6("2606:2800:220:1:248:1893:25c8:1946".parse().unwrap()),
    ];
    for ip in public {
        assert!(
            proxy_target_allowed(ip, false),
            "expected public {ip} to be allowed"
        );
    }
}

#[test]
fn active_dial_guard_tracks_live_threads_across_cap_and_drop() {
    let counter = Arc::new(AtomicUsize::new(0));
    let mut guards = Vec::new();
    for i in 0..MAX_PENDING_PROXY_DIALS {
        let g = ActiveDialGuard::try_acquire(&counter, MAX_PENDING_PROXY_DIALS)
            .unwrap_or_else(|| panic!("expected slot {i}"));
        guards.push(g);
    }
    assert_eq!(counter.load(Ordering::Acquire), MAX_PENDING_PROXY_DIALS);
    assert!(ActiveDialGuard::try_acquire(&counter, MAX_PENDING_PROXY_DIALS).is_none());

    drop(guards.pop());
    assert_eq!(counter.load(Ordering::Acquire), MAX_PENDING_PROXY_DIALS - 1);
    let replacement = ActiveDialGuard::try_acquire(&counter, MAX_PENDING_PROXY_DIALS);
    assert!(replacement.is_some());
    drop(replacement);
    drop(guards);
    assert_eq!(counter.load(Ordering::Acquire), 0);

    let mut host = DedicatedMetaserver {
        config: MetaserverHostConfig {
            host: "127.0.0.1".to_owned(),
            port: 6321,
            login: String::new(),
            password: String::new(),
            room_id: 0,
            advertised_port: None,
            allow_private_proxy_connect: true,
        },
        game_kind: GameKind::Myth2,
        server_name: "GuardTest".to_owned(),
        epoch: Instant::now(),
        initial_backoff: INITIAL_RECONNECT_BACKOFF,
        max_backoff: MAX_RECONNECT_BACKOFF,
        current_backoff: INITIAL_RECONNECT_BACKOFF,
        conn: ConnState::Idle {
            next_attempt: Instant::now() + Duration::from_secs(60),
            in_backoff: false,
        },
        user_id: None,
        active_room_id: 0,
        room_flags: 0,
        active_game: None,
        pending_end: None,
        recording_stream: MetaserverRecordingStream::new(),
        pending_proxy_dials: Vec::new(),
        active_proxy_dials: Arc::new(AtomicUsize::new(0)),
    };
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Arc::new(std::sync::Mutex::new(release_rx));
    let mut handles = Vec::new();
    for _ in 0..MAX_PENDING_PROXY_DIALS {
        let guard = ActiveDialGuard::try_acquire(&host.active_proxy_dials, MAX_PENDING_PROXY_DIALS)
            .unwrap();
        let rx = release_rx.clone();
        handles.push(thread::spawn(move || {
            let _guard = guard;
            let _ = rx.lock().unwrap().recv();
        }));
    }
    assert!(host.pending_proxy_dials.is_empty());
    assert_eq!(host.active_proxy_dial_count(), MAX_PENDING_PROXY_DIALS);
    host.handle_proxy_connect(
        HostProxyConnect {
            port: 3453,
            host: b"127.0.0.1".to_vec(),
        },
        true,
    );
    assert!(
        host.pending_proxy_dials.is_empty(),
        "cap must still block spawns while live dial threads hold RAII guards"
    );
    drop(release_tx);
    for h in handles {
        h.join().unwrap();
    }
    assert_eq!(host.active_proxy_dial_count(), 0);
}

#[test]
fn update_game_id_from_list_does_not_overwrite_already_bound_id() {
    use mandrake_net::game_description::{GameParameters, PARAMETERS_SIZE, PluginList};
    use mandrake_net::metaserver::wire::GameAuxData;

    let mut params = GameParameters::read(&[0; PARAMETERS_SIZE]);
    params.max_players = 4;
    let desc = GameDescription {
        parameters: params,
        plugins: PluginList::default(),
        foundation_checksum: 0,
        field_230: 0,
        flags: 0,
        player_count: 1,
        game_name: b"Shared Name".to_vec(),
        map_name: b"Map".to_vec(),
    };
    let blob = build_hosted_game_blob(&desc, 0, false, false);
    let raw_data = blob.to_bytes();

    let make_entry = |game_id: u32, verb_code: u16| GameListEntry {
        aux: GameAuxData {
            game_id,
            host_ip: u32::from(Ipv4Addr::LOCALHOST),
            port: 3453,
            verb: verb_code as u8,
            game_version: 0,
            seconds_remaining: 0,
            creating_player_id: 0,
            game_data_length: raw_data.len() as u16,
            unused_16: [0; 2],
            unused_18: [0; 8],
        },
        raw_data: raw_data.clone(),
    };

    let mut host = DedicatedMetaserver {
        config: MetaserverHostConfig {
            host: "127.0.0.1".to_owned(),
            port: 6321,
            login: String::new(),
            password: String::new(),
            room_id: 0,
            advertised_port: None,
            allow_private_proxy_connect: false,
        },
        game_kind: GameKind::Myth2,
        server_name: "Test".to_owned(),
        epoch: Instant::now(),
        initial_backoff: INITIAL_RECONNECT_BACKOFF,
        max_backoff: MAX_RECONNECT_BACKOFF,
        current_backoff: INITIAL_RECONNECT_BACKOFF,
        conn: ConnState::Idle {
            next_attempt: Instant::now() + Duration::from_secs(60),
            in_backoff: false,
        },
        user_id: None,
        active_room_id: 0,
        room_flags: 0,
        active_game: Some(ActiveGame {
            port: 3453,
            description: desc,
            locked: false,
            in_progress: false,
            game_id: 0,
            player_metaserver_ids: Vec::new(),
            player_teams: None,
            score_sent: false,
            recording_header: Vec::new(),
        }),
        pending_end: None,
        recording_stream: MetaserverRecordingStream::new(),
        pending_proxy_dials: Vec::new(),
        active_proxy_dials: Arc::new(AtomicUsize::new(0)),
    };

    host.update_game_id_from_list(&[make_entry(101, verb::ADD)]);
    assert_eq!(host.game_id(), Some(101));

    host.update_game_id_from_list(&[make_entry(202, verb::ADD)]);
    assert_eq!(
        host.game_id(),
        Some(101),
        "another host with same port and name must not hijack bound game_id"
    );

    host.update_game_id_from_list(&[make_entry(202, verb::DELETE)]);
    assert_eq!(host.game_id(), Some(101));

    host.update_game_id_from_list(&[make_entry(101, verb::DELETE)]);
    assert_eq!(host.game_id(), None);

    host.update_game_id_from_list(&[make_entry(303, verb::ADD)]);
    assert_eq!(host.game_id(), Some(303));
}

#[test]
fn update_game_id_from_list_truncates_long_names_and_prefers_creating_player_id() {
    use mandrake_net::game_description::{GameParameters, PARAMETERS_SIZE, PluginList};
    use mandrake_net::metaserver::wire::GameAuxData;

    let mut params = GameParameters::read(&[0; PARAMETERS_SIZE]);
    params.max_players = 4;
    let long_name = b"Dedicated Tournament Match With Name Longer Than 31 Bytes".to_vec();
    let desc = GameDescription {
        parameters: params,
        plugins: PluginList::default(),
        foundation_checksum: 0,
        field_230: 0,
        flags: 0,
        player_count: 1,
        game_name: long_name,
        map_name: b"Map".to_vec(),
    };
    let blob = build_hosted_game_blob(&desc, 0, false, false);
    let raw_data = blob.to_bytes();
    assert_eq!(
        MetaserverGameBlob::read(&raw_data).unwrap().game_name.len(),
        31
    );

    let make_entry = |game_id: u32, creating_player_id: u32| GameListEntry {
        aux: GameAuxData {
            game_id,
            host_ip: u32::from(Ipv4Addr::LOCALHOST),
            port: 3453,
            verb: verb::ADD as u8,
            game_version: 0,
            seconds_remaining: 0,
            creating_player_id,
            game_data_length: raw_data.len() as u16,
            unused_16: [0; 2],
            unused_18: [0; 8],
        },
        raw_data: raw_data.clone(),
    };

    let mut host = DedicatedMetaserver {
        config: MetaserverHostConfig {
            host: "127.0.0.1".to_owned(),
            port: 6321,
            login: String::new(),
            password: String::new(),
            room_id: 0,
            advertised_port: None,
            allow_private_proxy_connect: false,
        },
        game_kind: GameKind::Myth2,
        server_name: "Test".to_owned(),
        epoch: Instant::now(),
        initial_backoff: INITIAL_RECONNECT_BACKOFF,
        max_backoff: MAX_RECONNECT_BACKOFF,
        current_backoff: INITIAL_RECONNECT_BACKOFF,
        conn: ConnState::Idle {
            next_attempt: Instant::now() + Duration::from_secs(60),
            in_backoff: false,
        },
        user_id: Some(777),
        active_room_id: 0,
        room_flags: 0,
        active_game: Some(ActiveGame {
            port: 3453,
            description: desc,
            locked: false,
            in_progress: false,
            game_id: 0,
            player_metaserver_ids: Vec::new(),
            player_teams: None,
            score_sent: false,
            recording_header: Vec::new(),
        }),
        pending_end: None,
        recording_stream: MetaserverRecordingStream::new(),
        pending_proxy_dials: Vec::new(),
        active_proxy_dials: Arc::new(AtomicUsize::new(0)),
    };

    host.update_game_id_from_list(&[make_entry(111, 888)]);
    assert_eq!(
        host.game_id(),
        None,
        "entry created by a different player_id must not bind"
    );

    host.update_game_id_from_list(&[
        make_entry(111, 888),
        make_entry(222, 0),
        make_entry(333, 777),
    ]);
    assert_eq!(
        host.game_id(),
        Some(333),
        "exact creating_player_id match must win over creator=0 fallback"
    );
}

#[test]
fn connect_tcp_addrs_falls_through_dead_addr_and_connects_to_live() {
    use std::net::TcpListener;

    let dead = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let dead_addr = dead.local_addr().unwrap();
    drop(dead);

    let live = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let live_addr = live.local_addr().unwrap();

    // Windows Winsock retries SYN to a closed loopback port for ~2-2.5 s before returning WSAECONNREFUSED.
    let stream = connect_tcp_addrs(&[dead_addr, live_addr], Duration::from_secs(10)).unwrap();
    assert_eq!(stream.peer_addr().unwrap(), live_addr);
}

#[test]
fn poll_connected_caps_bytes_read_per_poll_to_128_kib() {
    use mandrake_net::metaserver::client::LoginConfig;
    use std::net::TcpListener;

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let client_stream = TcpStream::connect(addr).unwrap();
    let (mut server_stream, _) = listener.accept().unwrap();
    configure_stream(&client_stream).unwrap();

    let keepalive = mandrake_net::metaserver::wire::encode_frame(
        mandrake_net::metaserver::wire::kind::KEEPALIVE,
        &[],
        None,
    )
    .unwrap();
    let mut flood = Vec::with_capacity(MAX_METASERVER_READ_BYTES_PER_POLL + 32 * 1024);
    while flood.len() < MAX_METASERVER_READ_BYTES_PER_POLL + 32 * 1024 {
        flood.extend_from_slice(&keepalive);
    }
    let writer = thread::spawn(move || {
        let _ = server_stream.write_all(&flood);
        server_stream
    });

    let mut host = DedicatedMetaserver {
        config: MetaserverHostConfig {
            host: "127.0.0.1".to_owned(),
            port: 6321,
            login: String::new(),
            password: String::new(),
            room_id: 0,
            advertised_port: None,
            allow_private_proxy_connect: false,
        },
        game_kind: GameKind::Myth2,
        server_name: "FloodTest".to_owned(),
        epoch: Instant::now(),
        initial_backoff: INITIAL_RECONNECT_BACKOFF,
        max_backoff: MAX_RECONNECT_BACKOFF,
        current_backoff: INITIAL_RECONNECT_BACKOFF,
        conn: ConnState::Connected {
            stream: client_stream,
            client: Box::new(MetaserverClient::new(
                LoginConfig {
                    game_kind: mandrake_net::game_kind::GameKind::Myth2,
                    login_host: "127.0.0.1".to_owned(),
                    login_port: 6321,
                    login: b"FloodTest".to_vec(),
                    password: Vec::new(),
                    guest: true,
                    update_appearance: false,
                    player_data: MetaserverPlayerData::default(),
                    language: 0,
                    declaration: None,
                },
                0,
            )),
            room_flags: 0,
        },
        user_id: None,
        active_room_id: 0,
        room_flags: 0,
        active_game: None,
        pending_end: None,
        recording_stream: MetaserverRecordingStream::new(),
        pending_proxy_dials: Vec::new(),
        active_proxy_dials: Arc::new(AtomicUsize::new(0)),
    };

    let _server = writer.join().unwrap();
    host.poll_connected(false);
    assert!(matches!(host.conn, ConnState::Connected { .. }));

    let ConnState::Connected { stream, .. } = &mut host.conn else {
        panic!("expected still connected");
    };
    let mut leftover = [0u8; 4096];
    let n = stream
        .read(&mut leftover)
        .expect("expected leftover bytes after 128 KiB cap");
    assert!(n > 0);
}

use mandrake_net::metaserver::wire::MetaserverPacket;

/// A fake metaserver connection, server side.
struct FakeMeta {
    stream: TcpStream,
    split: mandrake_net::metaserver::wire::FrameSplitter,
    key: Option<[u8; mandrake_net::metaserver::crypto::SESSION_KEY_LEN]>,
}

impl FakeMeta {
    fn accept(listener: &std::net::TcpListener) -> Self {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut this = Self {
            stream,
            split: mandrake_net::metaserver::wire::FrameSplitter::new(),
            key: None,
        };
        let MetaserverPacket::SessionKey(client_pub) = this.recv() else {
            panic!("expected the client's session key");
        };
        let dh = mandrake_net::metaserver::crypto::DhKeyPair::generate();
        this.send(MetaserverPacket::SessionKey(dh.public_key));
        let key = dh.derive_session_key(&client_pub);
        this.split.set_session_key(Some(key));
        this.key = Some(key);
        this
    }

    fn recv(&mut self) -> MetaserverPacket {
        loop {
            if let Ok(Some(frame)) = self.split.next_frame() {
                return MetaserverPacket::decode_raw(&frame).unwrap();
            }
            let mut buf = [0u8; 8192];
            let n = self.stream.read(&mut buf).expect("read from the host");
            assert!(n > 0, "the host closed the connection");
            self.split.push(&buf[..n]);
        }
    }

    fn send(&mut self, packet: MetaserverPacket) {
        let key = self.key;
        self.stream
            .write_all(&packet.encode(key.as_ref()).unwrap())
            .unwrap();
    }

    /// Room login: returns the player data the host sent with it.
    fn room_login(listener: &std::net::TcpListener) -> (Self, Vec<u8>) {
        let mut room = Self::accept(listener);
        let mut player_data = None;
        while player_data.is_none() {
            match room.recv() {
                MetaserverPacket::SetPlayerData(raw) => player_data = Some(raw),
                MetaserverPacket::RoomLogin { .. } => {}
                other => panic!("unexpected {other:?} at room login"),
            }
        }
        room.send(MetaserverPacket::RoomLoginSuccessful {
            user_id: 9001,
            unused: 0,
            max_players_per_room: 64,
            extra: Vec::new(),
        });
        (room, player_data.unwrap())
    }
}

#[test]
fn host_moves_rooms_when_told_and_its_game_and_film_go_along() {
    use mandrake_net::game_description::{GameParameters, PARAMETERS_SIZE, PluginList};
    use mandrake_net::metaserver::declaration::ClientDeclaration;
    use mandrake_net::metaserver::wire::{RoomInfo, RoomMove};
    use std::net::TcpListener;
    use std::sync::mpsc;

    let login = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let room_a = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let room_b = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port_of = |l: &TcpListener| l.local_addr().unwrap().port();
    let (login_port, a_port, b_port) = (port_of(&login), port_of(&room_a), port_of(&room_b));
    let room = |room_id, port| RoomInfo {
        room_id,
        player_count: 0,
        host_ip: u32::from(Ipv4Addr::LOCALHOST),
        port,
        game_count: 0,
        room_type: 0,
        room_flags: RECORDING_STREAM_ROOM_MASK,
        unused: [0; 4],
    };
    let rooms = vec![room(13, a_port), room(29, b_port)];

    let login_thread = thread::spawn(move || {
        let mut meta = FakeMeta::accept(&login);
        assert!(matches!(meta.recv(), MetaserverPacket::Login(_)));
        meta.send(MetaserverPacket::LoginSuccessful {
            user_id: 9001,
            order_id: 0,
            unused: 0,
            token: [0x33; 32],
        });
        meta.send(MetaserverPacket::RoomList(rooms));
        let mut buf = [0u8; 4096];
        while meta.stream.read(&mut buf).is_ok_and(|n| n > 0) {} // the host leaves for its room
    });
    let (a_tx, a_rx) = mpsc::channel();
    let room_a_thread = thread::spawn(move || {
        let (mut room, player_data) = FakeMeta::room_login(&room_a);
        a_tx.send(player_data).unwrap();
        // The room is about to restart.
        room.send(MetaserverPacket::RoomMove(RoomMove {
            room_id: 29,
            port: b_port,
            host: u32::from(Ipv4Addr::LOCALHOST),
            in_seconds: 10,
            reserved: 0,
            reason: b"an update".to_vec(),
        }));
        let mut buf = [0u8; 4096];
        while room.stream.read(&mut buf).is_ok_and(|n| n > 0) {} // the host leaves
    });
    let (b_tx, b_rx) = mpsc::channel();
    let room_b_thread = thread::spawn(move || {
        let (mut room, _) = FakeMeta::room_login(&room_b);
        let mut seen = Vec::new();
        loop {
            let packet = room.recv();
            let done = matches!(packet, MetaserverPacket::RecordingStreamCommand(_));
            seen.push(packet);
            if done
                && seen
                    .iter()
                    .filter(|p| matches!(p, MetaserverPacket::RecordingStreamCommand(_)))
                    .count()
                    == 2
            {
                break;
            }
            if matches!(
                seen.last(),
                Some(MetaserverPacket::RecordingStreamHeader(_))
            ) {
                b_tx.send(()).unwrap();
            }
        }
        seen
    });

    let mut host = DedicatedMetaserver::new(
        MetaserverHostConfig {
            host: "127.0.0.1".to_owned(),
            port: login_port,
            login: String::new(),
            password: String::new(),
            room_id: 13,
            advertised_port: None,
            allow_private_proxy_connect: false,
        },
        "Mover",
        GameKind::Myth2,
    );
    let poll_until = |host: &mut DedicatedMetaserver, done: &mut dyn FnMut() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "timed out");
            host.poll(None, false);
            thread::sleep(Duration::from_millis(5));
        }
    };

    // In room 13 with a game under way, whose film header went out at the start.
    let player_data = {
        let mut got = None;
        poll_until(&mut host, &mut || {
            got = a_rx.try_recv().ok();
            got.is_some()
        });
        got.unwrap()
    };
    let decl = ClientDeclaration::read(&player_data).expect("the host declares itself");
    assert_eq!(decl.kind, ClientKind::Host);
    assert!(decl.takes_room_move());
    let mut params = GameParameters::read(&[0; PARAMETERS_SIZE]);
    params.max_players = 4;
    host.active_game = Some(ActiveGame {
        port: 3453,
        description: GameDescription {
            parameters: params,
            plugins: PluginList::default(),
            foundation_checksum: 0,
            field_230: 0,
            flags: 0,
            player_count: 2,
            game_name: b"Moving Game".to_vec(),
            map_name: b"Map".to_vec(),
        },
        locked: false,
        in_progress: true,
        game_id: 0,
        player_metaserver_ids: vec![9001, 9002],
        player_teams: None,
        score_sent: false,
        recording_header: vec![b"film header".to_vec()],
    });

    // Told to move: it enters room 29, lists the game there and sends the film from the start.
    poll_until(&mut host, &mut || b_rx.try_recv().is_ok());
    let first = CommandPacket::parse(1, 0, 1, &[1, 2, 3, 4]);
    let second = CommandPacket::parse(2, 0, 1, &[5, 6, 7, 8]);
    host.on_sim_commands(&[first.clone(), second.clone()]);
    let seen = room_b_thread.join().unwrap();
    login_thread.join().unwrap();
    room_a_thread.join().unwrap();

    let position = |want: &dyn Fn(&MetaserverPacket) -> bool| {
        seen.iter()
            .position(want)
            .unwrap_or_else(|| panic!("missing in {seen:?}"))
    };
    let listed = position(&|p| matches!(p, MetaserverPacket::GameData { port: 3453, .. }));
    let started = position(&|p| matches!(p, MetaserverPacket::StartGame { .. }));
    let header = position(
        &|p| matches!(p, MetaserverPacket::RecordingStreamHeader(h) if h == b"film header"),
    );
    assert!(listed < started && started < header, "{seen:?}");
    let commands: Vec<_> = seen
        .iter()
        .filter_map(|p| match p {
            MetaserverPacket::RecordingStreamCommand(c) => Some(c.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(commands, vec![first.to_bytes(), second.to_bytes()]);
}

#[test]
fn backoff_doubles_and_caps_at_max() {
    let mut d = INITIAL_RECONNECT_BACKOFF;
    assert_eq!(d, Duration::from_secs(2));
    d = next_backoff(d, MAX_RECONNECT_BACKOFF);
    assert_eq!(d, Duration::from_secs(4));
    d = next_backoff(d, MAX_RECONNECT_BACKOFF);
    assert_eq!(d, Duration::from_secs(8));
    d = next_backoff(d, MAX_RECONNECT_BACKOFF);
    assert_eq!(d, Duration::from_secs(16));
    d = next_backoff(d, MAX_RECONNECT_BACKOFF);
    assert_eq!(d, Duration::from_secs(32));
    d = next_backoff(d, MAX_RECONNECT_BACKOFF);
    assert_eq!(d, Duration::from_secs(60));
    d = next_backoff(d, MAX_RECONNECT_BACKOFF);
    assert_eq!(d, Duration::from_secs(60));
}

#[test]
fn recording_stream_chunks_header_commands_and_end() {
    let game = NewGameData::solo(&mandrake_rec::writer::SoloNewGame {
        mesh: mandrake_common::FourCC(*b"02wi"),
        difficulty: 2,
        seed: 0x1234_5678,
        options: 0,
        plugins: Vec::new(),
    });
    let mut stream = MetaserverRecordingStream::new();
    assert!(stream.build_header_chunks(&game, &[]).is_empty());

    stream.set_active(true);
    let hdr = stream.build_header_chunks(&game, &[]);
    assert!(!hdr.is_empty());
    assert!(stream.header_sent());
    assert!(hdr.iter().all(|c| c.len() <= RECORDING_HEADER_CHUNK_SIZE));

    let first = CommandPacket::parse(1, 0, 1, &[1, 2, 3, 4]);
    let second = CommandPacket::parse(2, 0, 1, &[5, 6, 7, 8]);
    let mid = stream.drain_command_chunks(std::slice::from_ref(&first));
    assert_eq!(mid, vec![first.to_bytes()]);
    let (final_chunks, final_tick) = stream.finish(&[first, second.clone()], 123);
    assert_eq!(final_chunks, vec![second.to_bytes()]);
    assert_eq!(final_tick, Some(123));
    assert!(!stream.is_active());
}

#[test]
fn myth3_login_config_blob_and_recording_stream_suppression() {
    use mandrake_net::game_description::PluginList;
    use mandrake_net::game_kind::M3_GAMEPLAY_VERSION;
    use mandrake_net::player_data::{M3_BUILD_NUMBER, M3_PLAYER_VERSION};

    let mut host = DedicatedMetaserver {
        config: MetaserverHostConfig {
            host: "127.0.0.1".to_owned(),
            port: 6321,
            login: "m3host".to_owned(),
            password: "pw".to_owned(),
            room_id: 1,
            advertised_port: None,
            allow_private_proxy_connect: false,
        },
        game_kind: GameKind::Myth3,
        server_name: "M3 Dedicated".to_owned(),
        epoch: Instant::now(),
        initial_backoff: INITIAL_RECONNECT_BACKOFF,
        max_backoff: MAX_RECONNECT_BACKOFF,
        current_backoff: INITIAL_RECONNECT_BACKOFF,
        conn: ConnState::Idle {
            next_attempt: Instant::now() + Duration::from_secs(60),
            in_backoff: false,
        },
        user_id: Some(101),
        active_room_id: 1,
        room_flags: RECORDING_STREAM_ROOM_MASK,
        active_game: None,
        pending_end: None,
        recording_stream: MetaserverRecordingStream::new(),
        pending_proxy_dials: Vec::new(),
        active_proxy_dials: Arc::new(AtomicUsize::new(0)),
    };

    let cfg = host.login_config();
    assert_eq!(cfg.game_kind, GameKind::Myth3);
    assert_eq!(cfg.player_data.version, M3_PLAYER_VERSION);
    assert_eq!(cfg.player_data.build, M3_BUILD_NUMBER);
    assert_eq!(cfg.player_data.name, b"M3 Dedicated");

    let desc = mandrake_session::net::m3_host_description(
        &mandrake_session::Text(b"M3 Dedicated".to_vec()),
        &mandrake_session::Text::default(),
        0x1234_5678,
        None,
        PluginList::default(),
    );
    let blob = build_hosted_game_blob_for_kind(&desc, 1, true, true, GameKind::Myth3);
    assert_eq!(blob.game_kind(), GameKind::Myth3);
    assert_eq!(blob.parameters.version, M3_GAMEPLAY_VERSION);
    assert_eq!(blob.parameters.field_28, 1);
    assert_ne!(blob.flags & FLAG_CLOSED, 0);
    assert_ne!(blob.flags & FLAG_IN_PROGRESS, 0);

    host.on_lobby_open(3453, desc.clone(), false);
    host.on_game_start(desc, false, vec![101, 202]);
    assert!(
        !host.recording_stream.is_active(),
        "Myth III dedicated hosts must not stream Myth II .m2rec recordings"
    );
}

#[test]
fn m3_player_teams_and_score_packets_cover_mp_ties_and_coop() {
    let mut p1 = PlayerData::new(b"Alric", b"Light", [0; 8]);
    p1.net_id = 1;
    p1.metaserver = 1;
    p1.metaserver_id = 101;
    let mut p2 = PlayerData::new(b"Shiver", b"Dark", [0; 8]);
    p2.net_id = 2;
    p2.metaserver = 1;
    p2.metaserver_id = 202;
    let mut obs = PlayerData::new(b"Server", b"Server", [0; 8]);
    obs.net_id = 0;
    obs.metaserver = 1;
    obs.metaserver_id = 999;
    let lobby = vec![obs, p1, p2];

    let runtime = vec![
        M3PlayerRuntime {
            slot: 0,
            net_id: 1,
            captain: 1,
            team: 0,
            initial_team: 0,
            flags: 0,
            is_observer: false,
            is_computer: false,
            dropped: false,
            name: "Alric".to_owned(),
            team_name: "Light".to_owned(),
            primary_color: [0; 3],
            secondary_color: [0; 3],
        },
        M3PlayerRuntime {
            slot: 1,
            net_id: 2,
            captain: 2,
            team: 1,
            initial_team: 1,
            flags: 0,
            is_observer: false,
            is_computer: false,
            dropped: true,
            name: "Shiver".to_owned(),
            team_name: "Dark".to_owned(),
            primary_color: [0; 3],
            secondary_color: [0; 3],
        },
        M3PlayerRuntime {
            slot: 2,
            net_id: 0,
            captain: 0,
            team: -1,
            initial_team: -1,
            flags: M3PlayerInfo::OBSERVER_FLAG,
            is_observer: true,
            is_computer: false,
            dropped: false,
            name: "Server".to_owned(),
            team_name: "Server".to_owned(),
            primary_color: [0; 3],
            secondary_color: [0; 3],
        },
    ];

    let teams = m3_game_player_teams_from_parts(42, &runtime, &[], &lobby);
    assert_eq!(teams.game_id, 42);
    assert_eq!(
        teams.teams,
        vec![
            GamePlayerTeamEntry {
                player_id: 101,
                team_index: 0,
                unused: 0,
            },
            GamePlayerTeamEntry {
                player_id: 202,
                team_index: 1,
                unused: 0,
            },
        ]
    );

    let rankings = vec![
        M3TeamScoreSnapshot {
            team: 0,
            rank: 0,
            score: 12,
            flags_held: 1,
            flag_time: 100,
            eliminated: false,
            occupied: true,
            active_players: 1,
            kills: 7,
            casualties: 2,
            damage_dealt: 900,
            damage_taken: 250,
            survivors: 5,
        },
        M3TeamScoreSnapshot {
            team: 1,
            rank: 1,
            score: 4,
            flags_held: 0,
            flag_time: 10,
            eliminated: true,
            occupied: true,
            active_players: 0,
            kills: 2,
            casualties: 7,
            damage_dealt: 250,
            damage_taken: 900,
            survivors: 0,
        },
    ];
    let stats = HashMap::new();
    let score = m3_game_score_from_parts(
        42,
        13,
        0,
        18_000,
        4_500,
        999,
        &rankings,
        &[],
        &stats,
        None,
        &runtime,
        &[],
        &lobby,
        &[],
    );
    assert_eq!(score.game_id, 42);
    assert_eq!(score.game_type, 13);
    assert_eq!(score.ended_code, 0);
    assert_eq!(score.time_limit, 18_000);
    assert_eq!(score.elapsed_time, 4_500);
    assert_eq!(score.host_player_id, 999);
    assert_eq!(score.team_count, 2);
    assert_eq!(score.teams[0].place, 0);
    assert_eq!(score.teams[0].captain_index, 0);
    assert!(!score.is_tied(0));
    assert_eq!(score.teams[0].eliminated, 0);
    assert_eq!(score.teams[1].place, 1);
    assert_eq!(score.teams[1].captain_index, 1);
    assert_eq!(score.teams[1].eliminated, 1);
    assert_eq!(score.player_count, 2);
    assert_eq!(score.players[0].finished, 1);
    assert_eq!(score.players[0].metaserver_id, 101);
    assert_eq!(score.players[0].units_killed, 7);
    assert_eq!(score.players[0].damage_given, 900);
    assert_eq!(score.players[1].metaserver_id, 202);
    assert_eq!(score.players[1].finished, 0);

    let header_players = vec![M3PlayerInfo {
        slot: 0,
        team: 0,
        field_02: 0,
        flags: 0,
        captain: 1,
        net_id: 1,
        name: "Alric".to_owned(),
        team_name: "Light".to_owned(),
        primary_color: [0; 3],
        secondary_color: [0; 3],
    }];
    let coop_score = m3_game_score_from_parts(
        43,
        0,
        mandrake_common::game_options::COOPERATIVE,
        0,
        1_200,
        999,
        &[],
        &[],
        &stats,
        Some(true),
        &[],
        &header_players,
        &lobby,
        &[],
    );
    assert_eq!(coop_score.team_count, 1);
    assert_eq!(coop_score.teams[0].place, 0);
    assert_eq!(coop_score.teams[0].eliminated, 0);
    assert_eq!(coop_score.player_count, 1);
    assert_eq!(coop_score.players[0].metaserver_id, 101);

    for outcome in [None, Some(false)] {
        let lost = m3_game_score_from_parts(
            43,
            0,
            mandrake_common::game_options::COOPERATIVE,
            0,
            1_200,
            999,
            &[],
            &[],
            &stats,
            outcome,
            &[],
            &header_players,
            &lobby,
            &[],
        );
        assert_eq!(lost.teams[0].place, 1);
    }

    let dropped_via_slot = m3_game_score_from_parts(
        44,
        0,
        mandrake_common::game_options::COOPERATIVE,
        0,
        1_200,
        999,
        &[],
        &[],
        &stats,
        Some(true),
        &[],
        &header_players,
        &lobby,
        &[0],
    );
    assert_eq!(dropped_via_slot.players[0].finished, 0);
}

#[test]
fn myth2_coop_score_from_sim_treats_non_victory_as_loss() {
    use mandrake_net::game_description::{
        GameDescription, GameParameters, PARAMETERS_SIZE, PluginList, new_game_data,
    };
    use mandrake_sim::players::{Player, Team};
    use mandrake_sim::statistics::{PlayerRanking, TeamRanking};

    let mut params = GameParameters::read(&[0; PARAMETERS_SIZE]);
    params.options = mandrake_common::game_options::COOPERATIVE;
    let desc = GameDescription {
        parameters: params,
        plugins: PluginList::default(),
        foundation_checksum: 0,
        field_230: 0,
        flags: 0,
        player_count: 1,
        game_name: b"Co-op".to_vec(),
        map_name: b"Willow Creek".to_vec(),
    };
    let mut p0 = PlayerData::new(b"Alric", b"Light", [0; 8]);
    p0.net_id = 0;
    p0.metaserver = 1;
    p0.metaserver_id = 101;
    let ngd = new_game_data(&desc, &[p0], 0).expect("new_game_data");

    let build_sim = |game_options: u32, end_code: i16| {
        let mut sim = Simulation::new(0x1234);
        sim.current_tick = 900;
        sim.engine.game_type = 0;
        sim.engine.game_options = game_options;
        sim.engine.game.end_code = end_code;
        sim.engine.players.players = vec![Player {
            flags: 1,
            field_09: 0,
            team: 0,
            field_0b: 0,
            id: 0,
        }];
        sim.engine.players.teams = vec![Team {
            flags: 0,
            players: 1,
            player: 0,
        }];
        sim.engine.statistics.team_rankings = vec![TeamRanking {
            team: 0,
            rank: 0,
            score: 10,
            ..Default::default()
        }];
        sim.engine.statistics.player_rankings = vec![PlayerRanking {
            player: 0,
            parent: -1,
            kills: 5,
            // 1/256 trade points, as the statistics keep them.
            damage_dealt: 14063,
            damage_taken: 8772,
            ..Default::default()
        }];
        sim
    };

    let coop = mandrake_common::game_options::COOPERATIVE;
    let win = game_score_from_sim(901, &build_sim(coop, 1), Some(&ngd), 999);
    assert_eq!(win.team_count, 1);
    assert_eq!(win.teams[0].place, 0);
    // The packet carries whole trade points, like the original game's.
    assert_eq!(win.players[0].damage_given, 55);
    assert_eq!(win.players[0].damage_taken, 34);

    for end_code in [0, 2, 3] {
        let loss = game_score_from_sim(901, &build_sim(coop, end_code), Some(&ngd), 999);
        assert_eq!(
            loss.teams[0].place, 1,
            "dedicated co-op end_code {end_code} should place second"
        );
    }

    for end_code in [0, 2, 3] {
        let mp = game_score_from_sim(902, &build_sim(0, end_code), Some(&ngd), 999);
        assert_eq!(
            mp.teams[0].place, 0,
            "dedicated non-co-op end_code {end_code} should keep first place"
        );
    }
}

#[test]
fn move_room_tracks_active_room_id_and_flushes_offline_game_end_score_and_recording() {
    use mandrake_net::game_description::{GameParameters, PARAMETERS_SIZE, PluginList};
    use mandrake_net::metaserver::wire::{RoomInfo, RoomMove};
    use mandrake_sim::players::{Player, Team};
    use mandrake_sim::statistics::{PlayerRanking, TeamRanking};
    use std::net::TcpListener;

    let login = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let room_a = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let room_b = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port_of = |l: &TcpListener| l.local_addr().unwrap().port();
    let (login_port, a_port, b_port) = (port_of(&login), port_of(&room_a), port_of(&room_b));
    let mk_room = |room_id, port| RoomInfo {
        room_id,
        player_count: 0,
        host_ip: u32::from(Ipv4Addr::LOCALHOST),
        port,
        game_count: 0,
        room_type: 0,
        room_flags: RECORDING_STREAM_ROOM_MASK,
        unused: [0; 4],
    };
    let rooms = vec![mk_room(1, a_port), mk_room(7, b_port)];

    let login_thread = thread::spawn(move || {
        let mut meta = FakeMeta::accept(&login);
        assert!(matches!(meta.recv(), MetaserverPacket::Login(_)));
        meta.send(MetaserverPacket::LoginSuccessful {
            user_id: 500,
            order_id: 0,
            unused: 0,
            token: [0x44; 32],
        });
        meta.send(MetaserverPacket::RoomList(rooms));
        let mut buf = [0u8; 4096];
        while meta.stream.read(&mut buf).is_ok_and(|n| n > 0) {}
    });

    let (moved_tx, moved_rx) = mpsc::channel();
    let room_a_thread = thread::spawn(move || {
        let (mut room, _) = FakeMeta::room_login(&room_a);
        room.send(MetaserverPacket::RoomMove(RoomMove {
            room_id: 7,
            port: b_port,
            host: u32::from(Ipv4Addr::LOCALHOST),
            in_seconds: 5,
            reserved: 0,
            reason: b"drain".to_vec(),
        }));
        moved_tx.send(()).unwrap();
        let mut buf = [0u8; 4096];
        while room.stream.read(&mut buf).is_ok_and(|n| n > 0) {}
    });

    let (gate_tx, gate_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let room_b_thread = thread::spawn(move || {
        gate_rx.recv().unwrap();
        let (mut room, _) = FakeMeta::room_login(&room_b);
        let mut seen = Vec::new();
        loop {
            let packet = room.recv();
            seen.push(packet);
            let has_score = seen
                .iter()
                .any(|p| matches!(p, MetaserverPacket::GameScore(_)));
            if has_score
                && seen
                    .iter()
                    .filter(|p| matches!(p, MetaserverPacket::GameData { .. }))
                    .count()
                    >= 2
            {
                done_tx.send(()).unwrap();
                break;
            }
        }
        seen
    });

    let mut host = DedicatedMetaserver::new(
        MetaserverHostConfig {
            host: "127.0.0.1".to_owned(),
            port: login_port,
            login: String::new(),
            password: String::new(),
            room_id: 1,
            advertised_port: None,
            allow_private_proxy_connect: false,
        },
        "DedHost",
        GameKind::Myth2,
    );

    let deadline = Instant::now() + Duration::from_secs(10);
    while host.active_room_id != 7 || host.is_in_room() {
        assert!(Instant::now() < deadline, "timed out waiting for MoveRoom");
        let _ = moved_rx.try_recv();
        host.poll(None, false);
        thread::sleep(Duration::from_millis(5));
    }

    let mut params = GameParameters::read(&[0; PARAMETERS_SIZE]);
    params.max_players = 4;
    params.time_limit = 300 * 30;
    let desc = GameDescription {
        parameters: params,
        plugins: PluginList::default(),
        foundation_checksum: 0,
        field_230: 0,
        flags: 0,
        player_count: 2,
        game_name: b"Room Move Match".to_vec(),
        map_name: b"Gimble".to_vec(),
    };
    host.on_lobby_open(3453, desc.clone(), false);
    host.on_game_start(desc.clone(), false, vec![500, 601]);

    let new_game = NewGameData::solo(&mandrake_rec::writer::SoloNewGame {
        mesh: mandrake_common::FourCC(*b"85gi"),
        difficulty: 2,
        seed: 0x4321,
        options: 0,
        plugins: Vec::new(),
    });
    let mut sim = Simulation::new(0x4321);
    sim.current_tick = 180;
    sim.engine.players.players = vec![Player {
        flags: 0,
        field_09: 0,
        team: 0,
        field_0b: 0,
        id: 1,
    }];
    sim.engine.players.teams = vec![Team {
        flags: 0,
        players: 1,
        player: 0,
    }];
    sim.engine.statistics.team_rankings = vec![TeamRanking {
        team: 0,
        rank: 0,
        score: 3,
        ..Default::default()
    }];
    sim.engine.statistics.player_rankings = vec![PlayerRanking {
        player: 0,
        parent: -1,
        kills: 3,
        ..Default::default()
    }];
    let sync_cmd = CommandPacket::parse(30, 0, 1, &[0x11, 0x22, 0x33, 0x44]);
    sim.recorded_commands = Some(vec![sync_cmd]);

    host.on_sim_loaded(&sim, &new_game, &[]);
    assert!(
        !host
            .active_game
            .as_ref()
            .unwrap()
            .recording_header
            .is_empty(),
        "on_sim_loaded must build recording_header even while moving rooms"
    );

    host.on_game_end(&sim, &new_game, 180);
    assert!(
        host.pending_end.is_some(),
        "ending a match mid-MoveRoom must queue PendingCompletedGame"
    );
    host.on_return_to_lobby(desc, false);

    gate_tx.send(()).unwrap();
    let deadline2 = Instant::now() + Duration::from_secs(10);
    while done_rx.try_recv().is_err() {
        assert!(Instant::now() < deadline2, "timed out flushing to room 7");
        host.poll(None, false);
        thread::sleep(Duration::from_millis(5));
    }

    let packets = room_b_thread.join().unwrap();
    login_thread.join().unwrap();
    room_a_thread.join().unwrap();

    assert_eq!(host.active_room_id, 7);
    assert!(host.pending_end.is_none());
    assert!(
        packets
            .iter()
            .any(|p| matches!(p, MetaserverPacket::RecordingStreamHeader(_))),
        "packets: {packets:?}"
    );
    assert!(
        packets
            .iter()
            .any(|p| matches!(p, MetaserverPacket::RecordingStreamCommand(_))),
        "packets: {packets:?}"
    );
    assert!(
        packets
            .iter()
            .any(|p| matches!(p, MetaserverPacket::RecordingStreamEnd { final_tick: 180 })),
        "packets: {packets:?}"
    );
    assert!(
        packets
            .iter()
            .any(|p| matches!(p, MetaserverPacket::GameScore(_))),
        "packets: {packets:?}"
    );
    let advertised_rooms: Vec<u16> = packets
        .iter()
        .filter_map(|p| match p {
            MetaserverPacket::GameData { game_data, .. } => MetaserverGameBlob::read(game_data)
                .ok()
                .map(|b| b.parameters.field_28),
            _ => None,
        })
        .collect();
    assert!(advertised_rooms.len() >= 2, "packets: {packets:?}");
    assert!(
        advertised_rooms.iter().all(|&r| r == 7),
        "all advertised game blobs after MoveRoom must carry room_id 7, got {advertised_rooms:?}"
    );
}
