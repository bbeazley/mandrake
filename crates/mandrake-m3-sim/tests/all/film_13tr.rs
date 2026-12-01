use std::path::PathBuf;

use mandrake_m3_sim::{M3Sim, m3_dir, m3_films_dir};

fn require_m3_film(name: &str) -> Option<(PathBuf, Vec<u8>)> {
    let dir = m3_dir();
    if !dir.join("tags/small.tag").is_file() {
        return None;
    }
    let path = m3_films_dir().join(name);
    let bytes = std::fs::read(&path).ok()?;
    Some((dir, bytes))
}

#[test]
fn film_13tr_leg_setup_and_early_ticks_bit_exact() {
    let Some((dir, bytes)) = require_m3_film("legendary/13 - 1.3.1 Rod Callieach") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 13tr_leg");
    assert_eq!(sim.difficulty, 4);
    assert_eq!(sim.rng.log.len(), 19_881);
    assert_eq!(sim.rng.state(), 0xa891_a5bf);

    for tick in 0..81u32 {
        sim.step()
            .unwrap_or_else(|stop| panic!("13tr_leg stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.rng.state(), 0x33ba_7768);

    sim.step()
        .unwrap_or_else(|stop| panic!("13tr_leg stopped at tick 81: {stop}"));
    assert_eq!(sim.rng.state(), 0x72c7_2964);

    let draws_before_82 = sim.rng.log.len();
    sim.step()
        .unwrap_or_else(|stop| panic!("13tr_leg stopped at tick 82: {stop}"));
    assert_eq!(sim.rng.log.len() - draws_before_82, 127);
    assert_eq!(sim.rng.state(), 0xcc24_ae59);
    let p1_obj = sim.projectiles[1].object_index;
    assert_eq!(sim.objects[p1_obj].z, -1263);

    for tick in 83..=383u32 {
        sim.step()
            .unwrap_or_else(|stop| panic!("13tr_leg stopped at tick {tick}: {stop}"));
        if tick == 189 {
            assert_eq!(sim.rng.state(), 0xadf0_3db9);
        }
        if tick == 275 {
            assert_eq!(sim.rng.state(), 0xda32_d723);
        }
        if tick == 288 {
            assert_eq!(sim.rng.state(), 0xe296_a234);
        }
    }
    assert_eq!(sim.rng.state(), 0x3ffb_8e72);
    for tick in 384..=3_500u32 {
        sim.step()
            .unwrap_or_else(|stop| panic!("13tr_leg stopped at tick {tick}: {stop}"));
        if tick == 384 {
            assert_eq!(sim.rng.state(), 0xf4bb_b1e7);
        }
        if tick == 387 {
            assert_eq!(sim.rng.state(), 0xd4ab_b629);
        }
        if tick == 511 {
            assert_eq!(sim.rng.state(), 0x8de5_e8e0);
        }
    }
}

#[test]
fn film_22dd_leg_setup_and_clears_snapshot_512() {
    let Some((dir, bytes)) = require_m3_film("legendary/22 - 1.3.1 Dream duel") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 22dd_leg");
    assert_eq!(sim.difficulty, 4);
    assert_eq!(sim.rng.log.len(), 6_548);
    assert_eq!(sim.rng.state(), 0x0ec6_299c);

    for tick in 0..=1_000u32 {
        sim.step()
            .unwrap_or_else(|stop| panic!("22dd_leg stopped at tick {tick}: {stop}"));
        if tick == 84 {
            assert_eq!(sim.rng.state(), 0xe62b_90a6);
        }
        if tick == 85 {
            assert_eq!(sim.rng.state(), 0x5eea_245d);
        }
        if tick == 265 {
            assert_eq!(sim.rng.state(), 0x1c4b_70e6);
        }
        if tick == 288 {
            assert_eq!(sim.rng.state(), 0x8391_fd2c);
        }
        if tick == 355 {
            assert_eq!(sim.rng.state(), 0x7a6e_e457);
        }
        if tick == 511 {
            assert_eq!(sim.rng.state(), 0xb4d7_dcfa);
        }
    }
}

#[test]
fn film_21th_leg_clears_snapshots_512_through_1536() {
    let Some((dir, bytes)) = require_m3_film("legendary/21 - 1.3.1 Heartstone Nyx") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 21th_leg");
    assert_eq!(sim.difficulty, 4);

    for tick in 0..=2_000u32 {
        sim.step()
            .unwrap_or_else(|stop| panic!("21th_leg stopped at tick {tick}: {stop}"));
    }
}

#[test]
fn film_14bo_leg_clears_snapshots_512_and_1024() {
    for name in [
        "legendary/14 - 1.3.1 Bonds Oghre",
        "legendary/14 - 1.3.1 No damage taken!",
    ] {
        let Some((dir, bytes)) = require_m3_film(name) else {
            return;
        };
        let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 14bo");
        assert_eq!(sim.difficulty, 4);
        assert_eq!(sim.rng.log.len(), 1_696);
        assert_eq!(sim.rng.state(), 0x12bf_01f2);

        for tick in 0..=1_600u32 {
            if tick == 36 {
                assert_eq!(sim.rng.state(), 0xfd03_1caa);
            }
            sim.step()
                .unwrap_or_else(|stop| panic!("{name} stopped at tick {tick}: {stop}"));
        }
    }
}

#[test]
fn film_15re_leg_clears_snapshots_512_through_4608() {
    let Some((dir, bytes)) = require_m3_film("legendary/15 - 1.3.1 Rebellion") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 15re_leg");
    assert_eq!(sim.difficulty, 4);
    assert_eq!(sim.rng.log.len(), 7_642);
    assert_eq!(sim.rng.state(), 0x7c43_d1f5);

    for tick in 0..=5_000u32 {
        if tick == 6 {
            assert_eq!(sim.rng.state(), 0xf329_c035);
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("15re_leg stopped at tick {tick}: {stop}"));
    }
}
