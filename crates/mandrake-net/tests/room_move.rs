//! A client's declaration of itself, and the metaserver's room move packet.

use mandrake_net::metaserver::client::{
    LoginConfig, MetaserverClient, MetaserverEvent, RoomTarget,
};
use mandrake_net::metaserver::crypto::{DhKeyPair, SESSION_KEY_LEN};
use mandrake_net::metaserver::declaration::{ClientDeclaration, ClientKind, FEATURE_ROOM_MOVE};
use mandrake_net::metaserver::wire::{
    FrameSplitter, MetaserverPacket, MetaserverPlayerData, RoomInfo, RoomMove,
};

/// Logs `client` in and enters room 1; returns the SetPlayerData it sent at room login, and the room key.
fn enter_room_1(client: &mut MetaserverClient) -> (Vec<u8>, [u8; SESSION_KEY_LEN]) {
    let login_dh = DhKeyPair::from_private_lanes([5, 6, 7, 8]);
    let mut split = FrameSplitter::new();
    split.push(&client.take_outgoing());
    let MetaserverPacket::SessionKey(client_pub) =
        MetaserverPacket::decode_raw(&split.next_frame().unwrap().unwrap()).unwrap()
    else {
        panic!("expected the client's session key");
    };
    let login_key = login_dh.derive_session_key(&client_pub);
    client.receive(
        &MetaserverPacket::SessionKey(login_dh.public_key)
            .encode(None)
            .unwrap(),
    );
    client.poll(10);
    let _ = client.take_outgoing();
    client.receive(
        &MetaserverPacket::LoginSuccessful {
            user_id: 9001,
            order_id: 0,
            unused: 0,
            token: [0x33; 32],
        }
        .encode(Some(&login_key))
        .unwrap(),
    );
    let room = |room_id, port, room_type, room_flags| RoomInfo {
        room_id,
        player_count: 0,
        host_ip: 0,
        port,
        game_count: 0,
        room_type,
        room_flags,
        unused: [0; 4],
    };
    client.receive(
        &MetaserverPacket::RoomList(vec![room(1, 6601, 0, 3), room(29, 6602, 2, 3)])
            .encode(Some(&login_key))
            .unwrap(),
    );
    client.poll(20);

    let room_dh = DhKeyPair::from_private_lanes([55, 66, 77, 88]);
    client.connect_room(1, 30).expect("room 1");
    let mut split = FrameSplitter::new();
    split.push(&client.take_outgoing());
    let MetaserverPacket::SessionKey(cpub) =
        MetaserverPacket::decode_raw(&split.next_frame().unwrap().unwrap()).unwrap()
    else {
        panic!("expected the client's room session key");
    };
    let room_key = room_dh.derive_session_key(&cpub);
    split.set_session_key(Some(room_key));
    client.receive(
        &MetaserverPacket::SessionKey(room_dh.public_key)
            .encode(None)
            .unwrap(),
    );
    client.poll(40);
    split.push(&client.take_outgoing());
    let mut player_data = None;
    while let Ok(Some(frame)) = split.next_frame() {
        if let Ok(MetaserverPacket::SetPlayerData(raw)) = MetaserverPacket::decode_raw(&frame) {
            player_data = Some(raw);
        }
    }
    client.receive(
        &MetaserverPacket::RoomLoginSuccessful {
            user_id: 9001,
            unused: 0,
            max_players_per_room: 64,
            extra: Vec::new(),
        }
        .encode(Some(&room_key))
        .unwrap(),
    );
    client.poll(50);
    (player_data.expect("SetPlayerData at room login"), room_key)
}

fn config(declaration: Option<ClientDeclaration>) -> LoginConfig {
    LoginConfig {
        login_host: "meta.example.invalid".to_owned(),
        login: b"Host".to_vec(),
        guest: true,
        declaration,
        ..LoginConfig::default()
    }
}

fn move_to_29() -> RoomMove {
    RoomMove {
        room_id: 29,
        port: 6602,
        host: u32::from_be_bytes([10, 0, 0, 5]),
        in_seconds: 20,
        reserved: 0,
        reason: b"an update".to_vec(),
    }
}

#[test]
fn room_move_packet_round_trips() {
    let packet = MetaserverPacket::RoomMove(move_to_29());
    let bytes = packet.encode(None).unwrap();
    let mut split = FrameSplitter::new();
    split.push(&bytes);
    assert_eq!(
        MetaserverPacket::decode_raw(&split.next_frame().unwrap().unwrap()).unwrap(),
        packet
    );
}

#[test]
fn a_declared_client_says_what_it_is_and_follows_a_room_move() {
    let decl = ClientDeclaration::new(ClientKind::Host, FEATURE_ROOM_MOVE);
    let mut client = MetaserverClient::with_keypair(
        config(Some(decl)),
        DhKeyPair::from_private_lanes([1, 2, 3, 4]),
        0,
    );
    let (player_data, room_key) = enter_room_1(&mut client);
    assert_eq!(ClientDeclaration::read(&player_data), Some(decl));
    // Everything else in the player data is as configured.
    let mut plain = player_data.clone();
    plain[0x1a..0x26].fill(0);
    assert_eq!(plain, MetaserverPlayerData::default().to_bytes());

    client.receive(
        &MetaserverPacket::RoomMove(move_to_29())
            .encode(Some(&room_key))
            .unwrap(),
    );
    let events = client.poll(60);
    let request = events
        .iter()
        .find_map(|e| match e {
            MetaserverEvent::MoveRoom(r) => Some(r.clone()),
            _ => None,
        })
        .expect("a MoveRoom event");
    let want = RoomTarget {
        room_id: 29,
        host: "10.0.0.5".to_owned(),
        port: 6602,
        room_type: 2,
        room_flags: 3,
    };
    assert_eq!(request.target, want);
    assert_eq!(request.in_seconds, 20);
    assert_eq!(request.reason, b"an update");

    // The client logs in to the target room by its address.
    assert_eq!(client.connect_room_target(want.clone(), 70), Some(want));
    let mut split = FrameSplitter::new();
    split.push(&client.take_outgoing());
    assert!(matches!(
        MetaserverPacket::decode_raw(&split.next_frame().unwrap().unwrap()).unwrap(),
        MetaserverPacket::SessionKey(_)
    ));
}

#[test]
fn an_undeclared_client_sends_plain_player_data_and_ignores_room_moves() {
    let mut client = MetaserverClient::with_keypair(
        config(None),
        DhKeyPair::from_private_lanes([1, 2, 3, 4]),
        0,
    );
    let (player_data, room_key) = enter_room_1(&mut client);
    assert_eq!(ClientDeclaration::read(&player_data), None);
    client.receive(
        &MetaserverPacket::RoomMove(move_to_29())
            .encode(Some(&room_key))
            .unwrap(),
    );
    assert!(
        !client
            .poll(60)
            .iter()
            .any(|e| matches!(e, MetaserverEvent::MoveRoom(_)))
    );
}

#[test]
fn moving_to_an_unlisted_room_preserves_current_room_type_and_flags() {
    let decl = ClientDeclaration::new(ClientKind::Host, FEATURE_ROOM_MOVE);
    let mut client = MetaserverClient::with_keypair(
        config(Some(decl)),
        DhKeyPair::from_private_lanes([1, 2, 3, 4]),
        0,
    );
    let _ = enter_room_1(&mut client);

    // Enter listed room 29 (room_type=2, room_flags=3) so both fields are non-zero.
    let target_29 = RoomTarget {
        room_id: 29,
        host: "10.0.0.5".to_owned(),
        port: 6602,
        room_type: 2,
        room_flags: 3,
    };
    assert!(client.connect_room_target(target_29, 60).is_some());
    let room_dh = DhKeyPair::from_private_lanes([91, 92, 93, 94]);
    let mut split = FrameSplitter::new();
    split.push(&client.take_outgoing());
    let MetaserverPacket::SessionKey(cpub) =
        MetaserverPacket::decode_raw(&split.next_frame().unwrap().unwrap()).unwrap()
    else {
        panic!("expected room 29 session key");
    };
    let room_key = room_dh.derive_session_key(&cpub);
    client.receive(
        &MetaserverPacket::SessionKey(room_dh.public_key)
            .encode(None)
            .unwrap(),
    );
    client.poll(70);
    let _ = client.take_outgoing();
    client.receive(
        &MetaserverPacket::RoomLoginSuccessful {
            user_id: 9001,
            unused: 0,
            max_players_per_room: 64,
            extra: Vec::new(),
        }
        .encode(Some(&room_key))
        .unwrap(),
    );
    client.poll(80);

    // Move to room 99, which is not in the initial room list.
    client.receive(
        &MetaserverPacket::RoomMove(RoomMove {
            room_id: 99,
            port: 6699,
            host: u32::from_be_bytes([10, 0, 0, 9]),
            in_seconds: 15,
            reserved: 0,
            reason: b"rolling restart".to_vec(),
        })
        .encode(Some(&room_key))
        .unwrap(),
    );
    let events = client.poll(90);
    let request = events
        .iter()
        .find_map(|e| match e {
            MetaserverEvent::MoveRoom(r) => Some(r.clone()),
            _ => None,
        })
        .expect("a MoveRoom event for unlisted room 99");
    assert_eq!(
        request.target,
        RoomTarget {
            room_id: 99,
            host: "10.0.0.9".to_owned(),
            port: 6699,
            room_type: 2,
            room_flags: 3,
        }
    );
}
