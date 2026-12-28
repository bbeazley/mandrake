use std::time::Duration;

use mandrake_common::game_options::{COOPERATIVE, HOST_OBSERVER};
use mandrake_host::autohost::{
    AUTOHOST_RESTART, AUTOHOST_RESTART_LINE, Action, Autohost, PostgameAction, PostgameAutohost,
    Seat, counts_ready, seats_from_host,
};
use mandrake_host::capacity::{Policy, PolicyKind, reconcile_bots_for_description};
use mandrake_host::metaserver::{metaserver_game_snapshot, metaserver_player_ids};
use mandrake_net::endpoint::{Host, HostMode, HostOptions, Joiner};
use mandrake_net::game_description::{FLAG_CLOSED, FLAG_PASSWORD};
use mandrake_net::game_kind::GameKind;
use mandrake_net::ours::{CLIENT_MARK, SERVER_MARK};
use mandrake_net::player_data::{JoinRequest, PlayerData};

use crate::support::{SynthM2Dir, connect_guest, m2_description, make_host};

#[test]
fn autohost_countdown_seats_from_host_and_reset() {
    assert!(!counts_ready(GameKind::Myth2, 0));
    assert!(counts_ready(GameKind::Myth2, 1));
    assert!(counts_ready(GameKind::Tfl, 0));

    let desc = m2_description(*b"4arm", b"Four Armies", 8, HOST_OBSERVER);
    let mut host = make_host(GameKind::Myth2, false, desc);
    let (g1, mut j1) = connect_guest(&mut host, GameKind::Myth2, b"Alpha", 10);
    let (g2, mut j2) = connect_guest(&mut host, GameKind::Myth2, b"Beta", 20);
    let (_g3, _j3) = connect_guest(&mut host, GameKind::Myth2, b"Gamma", 30);

    assert!(j1.set_ready(true));
    assert!(j2.set_ready(true));
    host.receive(g1, &j1.take_outgoing());
    host.receive(g2, &j2.take_outgoing());
    let _ = host.poll(40);

    let seats = seats_from_host(&host);
    assert_eq!(seats.len(), 4);
    assert!(Autohost::holds(&seats, 0, false));

    let mut rule = Autohost::new(0);
    assert!(rule.poll_host(4_999, &host).is_empty());
    assert_eq!(
        rule.poll_host(5_000, &host),
        vec![Action::Say("Game will begin in 20 seconds...".into())]
    );
    assert!(rule.is_counting_down());
    assert_eq!(
        rule.poll_host(15_000, &host),
        vec![Action::Say("Game will begin in 10 seconds...".into())]
    );
    assert_eq!(
        rule.poll_host(20_000, &host),
        vec![Action::Say("Game will begin in 5 seconds...".into())]
    );
    assert_eq!(
        rule.poll_host(25_000, &host),
        vec![
            Action::Say("Starting game...".into()),
            Action::Start { unready: vec![3] },
        ]
    );
    assert!(!rule.is_counting_down());

    let _ = rule.poll_host(26_000, &host);
    assert!(rule.is_counting_down());
    rule.reset(30_000);
    assert!(!rule.is_counting_down());
    assert!(rule.poll_host(34_000, &host).is_empty());

    let bot = |id| Seat {
        id,
        team: -1,
        ready: true,
        bot: true,
    };
    let obs = Seat {
        id: 0,
        team: -1,
        ready: true,
        bot: false,
    };
    assert!(!Autohost::holds(&[obs, bot(1), bot(2)], 0, false));
    assert!(Autohost::holds(
        &[
            obs,
            Seat {
                id: 1,
                team: 1,
                ready: true,
                bot: false,
            },
            Seat {
                id: 2,
                team: 1,
                ready: true,
                bot: false,
            },
        ],
        0,
        COOPERATIVE != 0
    ));
}

#[test]
fn postgame_autohost_announces_at_250ms_restarts_at_30s_and_supports_cancel_and_reset() {
    let mut pg = PostgameAutohost::new(1_000);
    assert!(pg.is_active());
    assert_eq!(AUTOHOST_RESTART, Duration::from_secs(30));

    assert!(pg.poll(1_249).is_empty());
    assert_eq!(
        pg.poll(1_250),
        vec![PostgameAction::Announce(AUTOHOST_RESTART_LINE)]
    );
    assert!(pg.poll(10_000).is_empty());
    assert!(pg.poll(30_999).is_empty());
    assert_eq!(pg.poll(31_000), vec![PostgameAction::Restart]);
    assert!(!pg.is_active());
    assert!(pg.poll(40_000).is_empty());

    pg.reset(50_000);
    assert!(pg.is_active());
    assert_eq!(
        pg.poll(50_250),
        vec![PostgameAction::Announce(AUTOHOST_RESTART_LINE)]
    );
    pg.cancel();
    assert!(!pg.is_active());
    assert!(pg.poll(85_000).is_empty());

    let mut fast = PostgameAutohost::with_restart_delay(100, Duration::from_millis(100));
    assert_eq!(
        fast.poll(200),
        vec![
            PostgameAction::Announce(AUTOHOST_RESTART_LINE),
            PostgameAction::Restart,
        ]
    );
}

#[test]
fn metaserver_snapshot_keeps_bot_filled_lobby_open_and_excludes_bots_from_counts_and_ids() {
    let dir = SynthM2Dir::new("meta-snapshot");
    let desc = m2_description(*b"4arm", b"Four Armies", 4, 0);
    let mut host_pd = PlayerData::new(b"ClientHost", b"HostTeam", [0; 8]);
    host_pd.field_22 = CLIENT_MARK;
    host_pd.metaserver = 1;
    host_pd.metaserver_id = 1001;
    let mut host = Host::new_with_mode(
        HostOptions {
            player: JoinRequest {
                name: b"ClientHost".to_vec(),
                password: Vec::new(),
                player: host_pd,
            },
            password: b"pw".to_vec(),
            description: desc.clone(),
        },
        HostMode::METASERVER.with_kind(GameKind::Myth2),
        3453,
        0,
    );
    let _ = host.poll(0);

    let policy = Policy {
        password: b"pw".to_vec(),
        max_players: 4,
        kind: PolicyKind::Myth2,
        m3_in_m2_catalog: None,
    };
    let mut fill_max = true;
    assert!(reconcile_bots_for_description(
        &mut host,
        &dir.root,
        &desc,
        &policy,
        &mut fill_max,
        10,
        false,
        false,
    ));
    assert_eq!(host.bot_ids().len(), 3);
    assert_eq!(host.bot_evict_cap(), Some(4));

    let (snap, locked) = metaserver_game_snapshot(&host, true);
    assert_eq!(snap.player_count, 1);
    assert!(!locked);
    assert_ne!(snap.flags & FLAG_PASSWORD, 0);
    assert_eq!(snap.flags & FLAG_CLOSED, 0);
    assert_eq!(metaserver_player_ids(&host), vec![1001]);

    for i in 0..3u8 {
        let gid = host
            .accept_outbound_peer()
            .expect("accept metaserver guest");
        let name = format!("Guest{i}");
        let mut gpd = PlayerData::new(name.as_bytes(), b"Team", [0; 8]);
        gpd.net_id = i32::from(gid);
        gpd.metaserver = 1;
        gpd.metaserver_id = 2000 + i32::from(i);
        let mut joiner = Joiner::new_with_greeting(
            GameKind::Myth2,
            JoinRequest {
                name: name.into_bytes(),
                password: b"pw".to_vec(),
                player: gpd,
            },
            0,
            20 + u64::from(i) * 10,
            false,
        );
        host.receive(gid, &joiner.take_outgoing());
        let _ = host.poll(25 + u64::from(i) * 10);
        reconcile_bots_for_description(
            &mut host,
            &dir.root,
            &desc,
            &policy,
            &mut fill_max,
            25 + u64::from(i) * 10,
            false,
            false,
        );
    }

    assert!(host.bot_ids().is_empty());
    let (full_snap, full_locked) = metaserver_game_snapshot(&host, false);
    assert_eq!(full_snap.player_count, 4);
    assert!(full_locked);
    assert_eq!(full_snap.flags & FLAG_PASSWORD, 0);
    assert_ne!(full_snap.flags & FLAG_CLOSED, 0);
    assert_eq!(metaserver_player_ids(&host), vec![1001, 2000, 2001, 2002]);

    let to_kick = *host.topology().joined_ids().last().unwrap();
    host.kick(to_kick);
    let _ = host.poll(100);
    host.set_accepting(false);
    let (manual_snap, manual_locked) = metaserver_game_snapshot(&host, false);
    assert_eq!(manual_snap.player_count, 3);
    assert!(manual_locked);
    assert_ne!(manual_snap.flags & FLAG_CLOSED, 0);
}

#[test]
fn dedicated_metaserver_snapshot_excludes_observer_seat_from_player_count() {
    let dir = SynthM2Dir::new("dedicated-meta-snapshot");
    let desc = m2_description(*b"4arm", b"Four Armies", 4, HOST_OBSERVER);
    let mut srv_pd = PlayerData::new(b"DedicatedServer", b"Server", [0; 8]);
    srv_pd.field_22 = SERVER_MARK;
    srv_pd.metaserver = 1;
    srv_pd.metaserver_id = 1000;
    let mut host = Host::new_with_mode(
        HostOptions {
            player: JoinRequest {
                name: b"DedicatedServer".to_vec(),
                password: Vec::new(),
                player: srv_pd,
            },
            password: Vec::new(),
            description: desc.clone(),
        },
        HostMode::METASERVER.with_kind(GameKind::Myth2),
        3453,
        0,
    );
    let _ = host.poll(0);
    assert!(host.is_dedicated());

    let (empty_snap, empty_locked) = metaserver_game_snapshot(&host, false);
    assert_eq!(empty_snap.player_count, 0);
    assert_eq!(empty_snap.parameters.max_players, 4);
    assert!(!empty_locked);
    assert_eq!(empty_snap.flags & FLAG_CLOSED, 0);

    let policy = Policy {
        password: Vec::new(),
        max_players: 4,
        kind: PolicyKind::Myth2,
        m3_in_m2_catalog: None,
    };
    let mut fill_max = true;
    assert!(reconcile_bots_for_description(
        &mut host,
        &dir.root,
        &desc,
        &policy,
        &mut fill_max,
        10,
        false,
        false,
    ));
    assert_eq!(host.bot_ids().len(), 3);

    let (bot_snap, bot_locked) = metaserver_game_snapshot(&host, false);
    assert_eq!(bot_snap.player_count, 0);
    assert!(!bot_locked);
    assert_eq!(bot_snap.flags & FLAG_CLOSED, 0);

    for i in 0..3u8 {
        let gid = host
            .accept_outbound_peer()
            .expect("accept dedicated metaserver guest");
        let name = format!("Guest{i}");
        let mut gpd = PlayerData::new(name.as_bytes(), b"Team", [0; 8]);
        gpd.net_id = i32::from(gid);
        gpd.metaserver = 1;
        gpd.metaserver_id = 3000 + i32::from(i);
        let mut joiner = Joiner::new_with_greeting(
            GameKind::Myth2,
            JoinRequest {
                name: name.into_bytes(),
                password: Vec::new(),
                player: gpd,
            },
            0,
            20 + u64::from(i) * 10,
            false,
        );
        host.receive(gid, &joiner.take_outgoing());
        let _ = host.poll(25 + u64::from(i) * 10);
        reconcile_bots_for_description(
            &mut host,
            &dir.root,
            &desc,
            &policy,
            &mut fill_max,
            25 + u64::from(i) * 10,
            false,
            false,
        );

        let (snap, locked) = metaserver_game_snapshot(&host, false);
        assert_eq!(snap.player_count, i + 1);
        assert_eq!(snap.parameters.max_players, 4);
        if i < 2 {
            assert!(!locked);
            assert_eq!(snap.flags & FLAG_CLOSED, 0);
        } else {
            assert!(host.bot_ids().is_empty());
            assert!(locked);
            assert_ne!(snap.flags & FLAG_CLOSED, 0);
        }
    }
}
