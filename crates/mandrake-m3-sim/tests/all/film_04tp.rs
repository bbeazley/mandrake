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
fn film_04tp_leg_clears_three_sync_windows_through_1547() {
    let Some((dir, bytes)) = require_m3_film("legendary/04 - 1.3.1 Pack mage") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 04tp_leg");
    assert_eq!(sim.difficulty, 4);
    assert_eq!(sim.rng.log.len(), 6872);
    assert_eq!(sim.rng.state(), 0xe0a5_a02a);

    for tick in 0..=1547 {
        match tick {
            0 => assert_eq!(sim.rng.state(), 0xe0a5_a02a),
            1 => assert_eq!(sim.rng.state(), 0x0690_be91),
            212 => assert_eq!(sim.rng.state(), 0x3148_585e),
            213 => assert_eq!(sim.rng.state(), 0x0113_c493),
            512 => assert_eq!(sim.rng.state(), 0xfa13_366b),
            1536 => assert_eq!(sim.rng.state(), 0xfc9b_c6d0),
            1547 => assert_eq!(sim.rng.state(), 0x1c92_1db7),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("04tp_leg stopped at tick {tick}: {stop}"));
    }
    assert!(sim.sync_checks_passed >= 3);
}
