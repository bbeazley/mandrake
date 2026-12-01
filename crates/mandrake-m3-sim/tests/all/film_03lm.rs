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
fn film_03lm_leg_clears_thirteen_sync_windows_through_6656() {
    let Some((dir, bytes)) = require_m3_film("legendary/03 - 1.3.1 Journey") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 03lm_leg");
    assert_eq!(sim.difficulty, 4);
    assert_eq!(sim.rng.log.len(), 8671);
    assert_eq!(sim.rng.state(), 0x45e4_0740);

    for tick in 0..=8628 {
        match tick {
            0 => assert_eq!(sim.rng.state(), 0x45e4_0740),
            1 => assert_eq!(sim.rng.state(), 0x5f5d_61ee),
            39 => assert_eq!(sim.rng.state(), 0xa823_7647),
            40 => assert_eq!(sim.rng.state(), 0x4ec4_f10d),
            42 => assert_eq!(sim.rng.state(), 0x6298_a01e),
            338 => assert_eq!(sim.rng.state(), 0x6259_0d51),
            339 => assert_eq!(sim.rng.state(), 0x61cb_0f8e),
            343 => assert_eq!(sim.rng.state(), 0x3afc_bd53),
            344 => assert_eq!(sim.rng.state(), 0x93f2_f9c9),
            376 => assert_eq!(sim.rng.state(), 0x16c4_6771),
            377 => assert_eq!(sim.rng.state(), 0x0f1f_d9b9),
            378 => assert_eq!(sim.rng.state(), 0x6f9b_9244),
            512 => assert_eq!(sim.rng.state(), 0x7e63_c8a1),
            3072 => assert_eq!(sim.rng.state(), 0x8b7a_9ef3),
            5632 => assert_eq!(sim.rng.state(), 0xe812_4d61),
            6144 => assert_eq!(sim.rng.state(), 0x8af5_4d37),
            6176 => assert_eq!(sim.rng.state(), 0xd5ac_aa7f),
            6177 => assert_eq!(sim.rng.state(), 0xc10c_0ea5),
            6210 => assert_eq!(sim.rng.state(), 0x9b62_1021),
            6266 => assert_eq!(sim.rng.state(), 0xef13_7bfa),
            6267 => assert_eq!(sim.rng.state(), 0xd111_39b6),
            6656 => assert_eq!(sim.rng.state(), 0xefd8_0d03),
            6862 => assert_eq!(sim.rng.state(), 0x0b28_1bc2),
            6869 => assert_eq!(sim.rng.state(), 0x3293_554b),
            8192 => assert_eq!(sim.rng.state(), 0x1024_69ae),
            8519 => assert_eq!(sim.rng.state(), 0x668c_d977),
            8520 => assert_eq!(sim.rng.state(), 0x6f76_f130),
            8628 => assert_eq!(sim.rng.state(), 0xab22_0ecc),
            _ => {}
        }
        if tick == 8628 {
            break;
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("03lm_leg stopped at tick {tick}: {stop}"));
    }
    assert!(sim.sync_checks_passed >= 16);
}

#[test]
fn film_03lm_initial_uncontrollable_and_ambient_life_flags() {
    let dir = m3_dir();
    if !dir.join("tags/small.tag").is_file() {
        return;
    }
    let sim = M3Sim::new_solo_from_dir(&dir, mandrake_common::FourCC(*b"03lm"), 2, 0x1234_5678)
        .expect("load 03lm");
    let snap = sim.snapshot();

    let mut active_team0_non_ambient = 0usize;
    let mut active_ambient = 0usize;
    for m in &snap.monsters {
        if !m.active {
            continue;
        }
        if m.is_ambient {
            active_ambient += 1;
            assert!(
                !m.controllable,
                "ambient monster {} ({}) must not be controllable",
                m.monster_id, m.unit_tag
            );
        } else if m.team_index == 0 {
            active_team0_non_ambient += 1;
            assert!(
                !m.controllable,
                "03lm start unit {} ({}) must be uncontrollable during intro",
                m.monster_id, m.unit_tag
            );
        }
    }
    assert!(
        active_team0_non_ambient > 0,
        "expected active team-0 units on 03lm"
    );
    assert!(
        active_ambient > 0,
        "expected active ambient life units on 03lm"
    );
}
