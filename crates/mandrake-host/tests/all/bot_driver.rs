use std::net::{Ipv4Addr, SocketAddr};

use mandrake_bot::{BotDifficulty, start_sim};
use mandrake_common::game_options::TEAMS;
use mandrake_host::HostBotDriver;
use mandrake_m3_sim::M3Sim;
use mandrake_net::endpoint::{Endpoint, Event, HostMode, HostOptions};
use mandrake_net::game_kind::GameKind;
use mandrake_net::lobby::{BarrierKind, code};
use mandrake_net::ours::CLIENT_MARK;
use mandrake_net::player_data::{
    JoinRequest, M3_BUILD_NUMBER, M3_PLAYER_VERSION, PlayerData, TFL_BUILD_NUMBER,
    TFL_PLAYER_VERSION,
};
use mandrake_tfl_sim::TflSim;

use crate::support::{
    SynthM2Dir, SynthM3Dir, SynthTflDir, m2_description, m3_description, tfl_description,
};

fn make_client_host_endpoint(
    kind: GameKind,
    description: mandrake_net::game_description::GameDescription,
) -> Endpoint {
    let mut pd = PlayerData::new(b"ClientHost", b"HostTeam", [0; 8]);
    pd.field_22 = CLIENT_MARK;
    match kind {
        GameKind::Tfl => {
            pd.version = TFL_PLAYER_VERSION;
            pd.build = TFL_BUILD_NUMBER;
        }
        GameKind::Myth3 => {
            pd.version = M3_PLAYER_VERSION;
            pd.build = M3_BUILD_NUMBER;
        }
        GameKind::Myth2 => {}
    }
    let mut ep = Endpoint::host_at_with_mode(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        HostOptions {
            player: JoinRequest {
                name: b"ClientHost".to_vec(),
                password: Vec::new(),
                player: pd,
            },
            password: Vec::new(),
            description,
        },
        HostMode::LAN.with_kind(kind),
        0,
    )
    .unwrap();
    let _ = ep.poll(0);
    ep
}

fn start_and_sync_host_with_bots(ep: &mut Endpoint, seed: u32, now_ms: &mut u64) {
    ep.as_host_mut().unwrap().start(seed);
    *now_ms += 10;
    for ev in ep.poll(*now_ms) {
        if matches!(
            ev,
            Event::Configuration {
                flags: 0,
                code: code::START,
                ..
            }
        ) {
            ep.joiner_mut().new_map();
        }
    }
    ep.as_host_mut().unwrap().begin_barrier(BarrierKind::Start);
    *now_ms += 10;
    let _ = ep.poll(*now_ms);
    let _ = ep.joiner_mut().loaded();
    *now_ms += 10;
    let _ = ep.poll(*now_ms);
    *now_ms += 10;
    let _ = ep.poll(*now_ms);
    assert!(ep.as_host().unwrap().server().is_running());
}

fn drain_non_null_wire_commands(ep: &mut Endpoint, now_ms: &mut u64) -> Vec<(u8, u8)> {
    let mut out = Vec::new();
    for _ in 0..3 {
        *now_ms += 5;
        for ev in ep.poll(*now_ms) {
            if let Event::Commands { commands, .. } = ev {
                for c in commands {
                    if c.kind != 0 {
                        out.push((c.player, c.kind));
                    }
                }
            }
        }
    }
    out
}

#[test]
fn host_bot_driver_steps_myth2_client_host_match_and_loads_bot_overrides() {
    let dir = SynthM2Dir::new("bot-driver");
    let bots_dir = dir.root.join("bots");
    std::fs::create_dir_all(&bots_dir).unwrap();
    std::fs::write(
        bots_dir.join("4arm.bot.toml"),
        "max_commands_per_second = 3\nreaction_delay_ticks = 17\n",
    )
    .unwrap();

    let desc = m2_description(*b"4arm", b"Four Armies", 8, TEAMS);
    let mut ep = make_client_host_endpoint(GameKind::Myth2, desc);
    let b1 = ep.add_bot(b"[Bot] Mauriac", [0; 8], 10).unwrap();
    let b2 = ep.add_bot(b"[Bot] Rabican", [0; 8], 20).unwrap();
    let mut now = 30u64;
    let _ = ep.poll(now);

    start_and_sync_host_with_bots(&mut ep, 0x1234_5678, &mut now);
    let game = ep.joiner().new_game_data().unwrap().unwrap();
    let header = mandrake_net::client::film(game.clone(), &[], 0, b"Client Host Match");
    let mut sim = start_sim(&header, &dir.root).unwrap();

    let bot_ids = ep.bot_ids();
    assert_eq!(bot_ids, vec![b1, b2]);
    let mut driver = HostBotDriver::from_myth2(
        &sim,
        &game,
        &dir.root,
        &bot_ids,
        BotDifficulty::Hard,
        None,
        None,
    );
    assert_eq!(driver.len(), 2);
    assert_eq!(driver.next_bot_tick(), 0);
    assert_eq!(driver.roster().bots()[0].params().reaction_delay_ticks, 17);

    let sent0 = driver.step_myth2(&sim, &mut ep);
    assert!(sent0);
    assert_eq!(driver.next_bot_tick(), 1);
    assert!(
        !driver.step_myth2(&sim, &mut ep),
        "same tick must not step bots twice"
    );

    let mut seen = drain_non_null_wire_commands(&mut ep, &mut now);
    for _ in 0..25 {
        sim.step();
        if driver.step_myth2(&sim, &mut ep) {
            seen.extend(drain_non_null_wire_commands(&mut ep, &mut now));
        }
    }
    assert!(
        !seen.is_empty(),
        "Myth II HostBotDriver must emit wire commands into client host Endpoint"
    );
    ep.leave();
}

#[test]
fn host_bot_driver_steps_tfl_client_host_match() {
    let dir = SynthTflDir::new("bot-driver");
    let desc = tfl_description(*b"4arm", b"Four Armies", 8, TEAMS, dir.words);
    let mut ep = make_client_host_endpoint(GameKind::Tfl, desc);
    let _b1 = ep.add_bot(b"[Bot] Mauriac", [0; 8], 10).unwrap();
    let _b2 = ep.add_bot(b"[Bot] Rabican", [0; 8], 20).unwrap();
    let mut now = 30u64;
    let _ = ep.poll(now);

    start_and_sync_host_with_bots(&mut ep, 0x2233_4455, &mut now);
    let game = ep.joiner().tfl_new_game().unwrap().unwrap();
    assert_eq!(game.players.len(), 3);
    assert!(game.players.iter().any(|p| p.net_id == 0));

    let film_bytes = mandrake_session::tfl::film(&game, dir.words, b"TFL Match", 0, &[], &[]);
    let mut sim = TflSim::network_game_with_plugin(&dir.root, None, &film_bytes).unwrap();

    let bot_ids = ep.bot_ids();
    let mut driver = HostBotDriver::from_tfl(
        &sim,
        &game,
        &dir.root,
        None,
        &bot_ids,
        BotDifficulty::Normal,
        None,
        None,
    );
    assert_eq!(driver.len(), 2);

    let mut seen = Vec::new();
    for _ in 0..30 {
        if driver.step_tfl(&sim, &mut ep) {
            seen.extend(drain_non_null_wire_commands(&mut ep, &mut now));
        }
        sim.step().unwrap();
    }
    assert!(
        !seen.is_empty(),
        "TFL HostBotDriver must emit wire commands into client host Endpoint"
    );
    ep.leave();
}

#[test]
fn host_bot_driver_steps_m3_client_host_match() {
    let dir = SynthM3Dir::new("bot-driver");
    let desc = m3_description(*b"4arm", b"Four Armies", 8, TEAMS, dir.foundation_checksum);
    let mut ep = make_client_host_endpoint(GameKind::Myth3, desc);
    let _b1 = ep.add_bot(b"[Bot] Mauriac", [0; 8], 10).unwrap();
    let _b2 = ep.add_bot(b"[Bot] Rabican", [0; 8], 20).unwrap();
    let mut now = 30u64;
    let _ = ep.poll(now);

    start_and_sync_host_with_bots(&mut ep, 0x3344_5566, &mut now);
    let header = ep.joiner().m3_new_game().unwrap().unwrap();
    assert_eq!(header.players.len(), 3);
    assert!(
        header
            .players
            .iter()
            .any(|p| p.net_id == 0 && !p.is_observer())
    );

    let archive = mandrake_tag::m3::open_m3_tags_with_plugins(&dir.root, &[], false).unwrap();
    let mut sim = M3Sim::new_network(&archive, header.clone()).unwrap();

    let bot_ids = ep.bot_ids();
    let mut driver = HostBotDriver::from_m3(
        &sim,
        &header,
        &dir.root,
        &bot_ids,
        BotDifficulty::Normal,
        None,
        None,
    );
    assert_eq!(driver.len(), 2);

    let mut seen = Vec::new();
    for _ in 0..30 {
        if driver.step_m3(&sim, &mut ep) {
            seen.extend(drain_non_null_wire_commands(&mut ep, &mut now));
        }
        sim.step().unwrap();
    }
    assert!(
        !seen.is_empty(),
        "Myth III HostBotDriver must emit wire commands into client host Endpoint"
    );
    ep.leave();
}
