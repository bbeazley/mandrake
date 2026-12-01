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
fn film_18tu_leg_clears_snapshot_512() {
    let Some((dir, bytes)) = require_m3_film("legendary/18 - 1.3.1 Spider God") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 18tu_leg");
    assert_eq!(sim.difficulty, 4);
    assert_eq!(sim.rng.log.len(), 7_262);
    assert_eq!(sim.rng.state(), 0x040d_7ad4);

    for tick in 0..=1_000u32 {
        sim.step()
            .unwrap_or_else(|stop| panic!("18tu_leg stopped at tick {tick}: {stop}"));
        if tick == 0 {
            assert_eq!(sim.rng.state(), 0x7561_6c70);
        }
        if tick == 122 {
            assert_eq!(sim.rng.state(), 0x6051_4943);
        }
        if tick == 204 {
            assert_eq!(sim.rng.state(), 0x6e48_224a);
        }
    }
    assert!(sim.sync_checks_passed >= 2);
}

#[test]
fn film_01yu_leg_plays_to_end() {
    let Some((dir, bytes)) = require_m3_film("legendary/01 - 1.3.1 Yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_leg");
    assert_eq!(sim.difficulty, 4);
    let end = sim.data.film.header.end_tick;
    assert_eq!(end, 20_879);

    for tick in 0..end {
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_leg stopped at tick {tick}: {stop}"));
        if tick == 3_071 {
            assert_eq!(sim.rng.state(), 0xf669_e904);
        }
        if tick == 3_583 {
            assert_eq!(sim.rng.state(), 0xf3e5_8c07);
        }
    }
    assert_eq!(sim.tick, end);
    assert!(sim.sync_checks_passed >= 40);
}

#[test]
fn film_23fo_leg_clears_snapshots_512_and_1024() {
    let Some((dir, bytes)) = require_m3_film("legendary/23 - 1.3.1 Fall crown") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 23fo_leg");
    assert_eq!(sim.difficulty, 4);
    assert_eq!(sim.rng.log.len(), 3_633);
    assert_eq!(sim.rng.state(), 0x2d6f_2c13);

    for tick in 0..=1_600u32 {
        sim.step()
            .unwrap_or_else(|stop| panic!("23fo_leg stopped at tick {tick}: {stop}"));
        if tick == 511 {
            assert_eq!(sim.rng.state(), 0xa642_dc58);
        }
    }
}

#[test]
fn film_24ve_leg_clears_snapshot_512() {
    let Some((dir, bytes)) = require_m3_film("legendary/24 - 1.3.1 Vengeance") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 24ve_leg");
    assert_eq!(sim.difficulty, 4);
    assert_eq!(sim.rng.log.len(), 8_453);
    assert_eq!(sim.rng.state(), 0x3f9b_8044);

    for tick in 0..=1_100u32 {
        sim.step()
            .unwrap_or_else(|stop| panic!("24ve_leg stopped at tick {tick}: {stop}"));
        if tick == 511 {
            assert_eq!(sim.rng.state(), 0xcf77_6d8a);
        }
    }
}

#[test]
fn film_25tr_leg_clears_snapshots_512_through_2048() {
    let Some((dir, bytes)) = require_m3_film("legendary/25 - 1.3.1 Traitor") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 25tr_leg");
    assert_eq!(sim.difficulty, 4);
    assert_eq!(sim.rng.log.len(), 1_224);
    assert_eq!(sim.rng.state(), 0x77ed_36d5);

    for tick in 0..=2_500u32 {
        sim.step()
            .unwrap_or_else(|stop| panic!("25tr_leg stopped at tick {tick}: {stop}"));
        if tick == 511 {
            assert_eq!(sim.rng.state(), 0xe99a_858f);
        }
    }
}

#[test]
fn film_02ci_leg_clears_snapshots_through_2048() {
    let Some((dir, bytes)) = require_m3_film("legendary/02 - 1.3.1 The Nest") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 02ci_leg");
    assert_eq!(sim.difficulty, 4);

    for tick in 0..=2_100u32 {
        sim.step()
            .unwrap_or_else(|stop| panic!("02ci_leg stopped at tick {tick}: {stop}"));
        if tick == 662 {
            assert_eq!(sim.rng.state(), 0xe87b_d356);
        }
    }
    assert!(sim.sync_checks_passed >= 4);
}

#[test]
fn angle_delta_exact_180_is_positive() {
    assert_eq!(
        mandrake_m3_sim::monsters::angle_delta(45_758, 12_990),
        0x8000
    );
    assert_eq!(
        mandrake_m3_sim::monsters::angle_delta(12_990, 45_758),
        0x8000
    );
    assert_eq!(mandrake_m3_sim::monsters::angle_delta(0, 0x8000), 0x8000);
    assert_eq!(mandrake_m3_sim::monsters::angle_delta(0x8000, 0), 0x8000);
    assert_eq!(mandrake_m3_sim::monsters::angle_delta(0, 0x7fff), 0x7fff);
    assert_eq!(mandrake_m3_sim::monsters::angle_delta(0, 0x8001), -0x7fff);
}
