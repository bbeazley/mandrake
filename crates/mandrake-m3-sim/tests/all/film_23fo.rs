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
fn film_23fo_leg_bit_exact_through_tick_26715() {
    let Some((dir, bytes)) = require_m3_film("legendary/23 - 1.3.1 Fall crown") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 23fo_leg");
    assert_eq!(sim.difficulty, 4);
    assert_eq!(sim.rng.log.len(), 3_633);
    assert_eq!(sim.rng.state(), 0x2d6f_2c13);

    for tick in 0..=26_715u32 {
        match tick {
            10_199 => assert_eq!(sim.rng.state(), 0xde5e_3636),
            10_200 => assert_eq!(sim.rng.state(), 0x94c3_85c9),
            12_656 => assert_eq!(sim.rng.state(), 0x9351_b7e7),
            12_657 => assert_eq!(sim.rng.state(), 0xaeb4_8a2a),
            15_259 => assert_eq!(sim.rng.state(), 0x1dd5_2095),
            16_338 => assert_eq!(sim.rng.state(), 0xe80d_6827),
            18_107 => assert_eq!(sim.rng.state(), 0x2d46_ece5),
            26_241 => assert_eq!(sim.rng.state(), 0x9d18_ca57),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("23fo_leg stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.tick, 26_716);
    assert_eq!(sim.rng.state(), 0xc4e3_a1a1);
    assert!(sim.sync_checks_passed >= 150);
}
