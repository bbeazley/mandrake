use super::play::{game_save_info, hosts_loss_in_barrier};
use super::*;
use crate::args::Args;
use mandrake_net::game_kind::GameKind;
use mandrake_net::player_data::JoinRequest;
use mandrake_rec::writer::NewGameData;
use mandrake_session::net::NetEvent;
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_join_looks_up_its_host_on_the_connect_thread() {
    let request = JoinRequest {
        name: b"Joiner\0".to_vec(),
        password: vec![0],
        player: crate::settings::net_defaults().player_data(),
    };
    let connecting = Connecting::resolve_and_start("no port here".to_owned(), request, 0);
    assert_eq!(connecting.host_name, "no port here");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let answer = loop {
        if let Some(answer) = connecting.poll() {
            break answer;
        }
        assert!(std::time::Instant::now() < deadline, "no answer");
        std::thread::yield_now();
    };
    let error = answer.expect_err("an address with no port can't connect");
    assert!(error.to_string().contains("no port here"), "{error}");
}

#[test]
fn a_team_line_has_its_own_sound() {
    let mut sim = Simulation::new(1);
    let mut w = mandrake_sim::engine_rng::EngineWorld::default();
    w.mode = 1;
    w.players.players = vec![mandrake_sim::players::Player {
        flags: 0,
        field_09: 0,
        team: 0,
        field_0b: 0,
        id: 0,
    }];
    w.local_player = 0;
    sim.set_engine_world(w);
    let setup = |options| mandrake_sim::players::GameSetup {
        options,
        team_seed: 0,
        maximum_teams: 0,
        local_player: 0,
        players: Vec::new(),
        complete: true,
    };
    sim.game_setup = Some(setup(0x4000));
    assert_eq!(chat_shown(&sim, 0, 0), (true, Some(0x15)));
    assert_eq!(chat_shown(&sim, 0, 1), (true, Some(0x16)));
    let tfl_co_op = mandrake_common::game_options::TFL | mandrake_common::game_options::COOPERATIVE;
    assert_eq!(tfl_co_op, 0x200080);
    sim.game_setup = Some(setup(tfl_co_op));
    assert_eq!(chat_shown(&sim, 0, 0), (true, Some(0x15)));
    assert_eq!(chat_shown(&sim, 0, 1), (true, Some(0x15)));
    sim.engine.mode = 0;
    sim.game_setup = Some(setup(0x4000));
    assert_eq!(chat_shown(&sim, 0, 1), (true, None));
}

#[test]
fn a_loss_with_the_barriers_end_goes_before_it() {
    let lost = NetEvent::HostLost;
    let left = NetEvent::PlayerLeft { id: 1 };
    assert_eq!(
        hosts_loss_in_barrier(vec![left.clone(), NetEvent::AllSynced, lost.clone()]),
        [left.clone(), lost.clone(), NetEvent::AllSynced]
    );
    let kept = vec![lost.clone(), NetEvent::AllSynced];
    assert_eq!(hosts_loss_in_barrier(kept.clone()), kept);
    assert_eq!(
        hosts_loss_in_barrier(vec![left.clone(), lost.clone()]),
        [left, lost]
    );
}

#[test]
fn a_networking_string_takes_the_name() {
    let strings = vec![b"zero".to_vec(), b"\xd2%s\xd3 has left the game.".to_vec()];
    assert_eq!(
        networking_string(&strings, 1, b"Host"),
        b"\xd2Host\xd3 has left the game."
    );
    assert_eq!(networking_string(&strings, 0, b"Host"), b"zero");
    assert!(networking_string(&strings, STRING_HOST_LOST, b"").is_empty());
}

#[test]
fn game_save_info_handles_short_new_game_data() {
    let short = NewGameData(vec![0; 4]);
    assert_eq!(game_save_info(Some(&short)), (false, [0; 4]));
    assert_eq!(game_save_info(None), (false, [0; 4]));
    let mut full = vec![0u8; 16];
    full[7] = 0x80;
    full[0x0c..0x10].copy_from_slice(b"le3e");
    assert_eq!(game_save_info(Some(&NewGameData(full))), (true, *b"le3e"));
}

#[test]
fn headless_join_request_without_conf_does_not_persist_imported_profile() {
    use clap::Parser;
    let root = std::env::temp_dir().join(format!(
        "mandrake-headless-net-profile-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let cfg_dir = root.join("config");
    let game_dir = root.join("game");
    let tags_dir = game_dir.join("tags");
    let prefs_dir = game_dir.join("preferences");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::create_dir_all(&tags_dir).unwrap();
    std::fs::create_dir_all(&prefs_dir).unwrap();

    let mut net_pref = vec![0u8; 0x40 + 0x64c];
    net_pref[0x24..0x28].copy_from_slice(b"pref");
    net_pref[0x28..0x2c].copy_from_slice(b"netw");
    net_pref[0x2c..0x30].copy_from_slice(&0x40u32.to_be_bytes());
    net_pref[0x38..0x3a].copy_from_slice(&3u16.to_be_bytes());
    net_pref[0x3c..0x40].copy_from_slice(b"mth2");
    net_pref[0x40 + 0x2f4..0x40 + 0x2fd].copy_from_slice(b"Headless\0");
    std::fs::write(prefs_dir.join("networking"), &net_pref).unwrap();

    let conf_file = cfg_dir.join("mandrake.toml");
    let profile = cfg_dir.join(crate::settings::NET_PROFILE_NAME);
    let _guard = crate::conf::TestInUseGuard::set(Some(conf_file));

    let archive = tags_dir.join("international");
    let args = Args::try_parse_from([
        "mandrake",
        "--headless",
        "--archive",
        archive.to_str().unwrap(),
    ])
    .unwrap();
    assert!(args.is_headless());
    assert!(args.conf.is_none());

    let req = join_request_for(&args, GameKind::Myth2);

    assert_eq!(req.name, b"Headless");
    assert!(
        !profile.exists(),
        "headless run without --conf must not persist net_profile.toml"
    );
    let _ = std::fs::remove_dir_all(&root);
}
