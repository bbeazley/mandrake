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
fn film_10im_leg_clears_snapshots_512_and_1024() {
    let Some((dir, bytes)) = require_m3_film("legendary/10 - 1.3.1 Imprisonment") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 10im_leg");
    assert_eq!(sim.difficulty, 4);
    assert_eq!(sim.rng.log.len(), 4_349);
    assert_eq!(sim.rng.state(), 0xe091_252d);

    for tick in 0..=1_100u32 {
        match tick {
            68 => assert_eq!(sim.rng.state(), 0xdd26_1c5f),
            69 => assert_eq!(sim.rng.state(), 0x5768_af28),
            146 => assert_eq!(sim.rng.state(), 0x2581_ada7),
            147 => assert_eq!(sim.rng.state(), 0xfec3_12af),
            148 => assert_eq!(sim.rng.state(), 0x902f_6bde),
            512 => assert_eq!(sim.rng.state(), 0x8ee9_6bec),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("10im_leg stopped at tick {tick}: {stop}"));
    }
}
