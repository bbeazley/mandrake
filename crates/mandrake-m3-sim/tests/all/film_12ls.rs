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
fn film_12ls_leg_plays_to_end_game() {
    let Some((dir, bytes)) = require_m3_film("legendary/12 - 1.3.1 Llancarfan") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 12ls_leg");
    assert_eq!(sim.difficulty, 4);
    assert_eq!(sim.rng.log.len(), 5_003);
    assert_eq!(sim.rng.state(), 0xe9d5_1e9d);

    for tick in 0..=23_510u32 {
        match tick {
            60 => assert_eq!(sim.rng.state(), 0xe740_90b2),
            61 => assert_eq!(sim.rng.state(), 0x70ea_ad87),
            91 => assert_eq!(sim.rng.state(), 0xe8e0_c65c),
            10_299 => assert_eq!(sim.rng.state(), 0x7172_030d),
            10_300 => assert_eq!(sim.rng.state(), 0xed1a_5af3),
            10_323 => assert_eq!(sim.rng.state(), 0xfa45_ab39),
            10_958 => assert_eq!(sim.rng.state(), 0x559e_6cf6),
            10_962 => assert_eq!(sim.rng.state(), 0xc60f_6d82),
            10_963 => assert_eq!(sim.rng.state(), 0xabcc_9d98),
            14_312 => assert_eq!(sim.rng.state(), 0x8d55_0dde),
            14_313 => assert_eq!(sim.rng.state(), 0x0d58_f511),
            16_244 => assert_eq!(sim.rng.state(), 0x874a_9f9d),
            16_245 => assert_eq!(sim.rng.state(), 0x6c2d_dd53),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("12ls_leg stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.rng.state(), 0xbb32_40fe);
}
