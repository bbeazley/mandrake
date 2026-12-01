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
fn film_11te_leg_bit_exact_through_tick_12701() {
    let Some((dir, bytes)) = require_m3_film("legendary/11 - 1.3.1 Eye of Thalor") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 11te_leg");
    assert_eq!(sim.difficulty, 4);
    assert_eq!(sim.rng.log.len(), 887);
    assert_eq!(sim.rng.state(), 0x8332_6157);

    for tick in 0..=12_701u32 {
        match tick {
            3_221 => assert_eq!(sim.rng.state(), 0x4b5e_ef8b),
            3_222 => assert_eq!(sim.rng.state(), 0xb29b_44bb),
            5_401 => assert_eq!(sim.rng.state(), 0x23dc_eaad),
            5_402 => assert_eq!(sim.rng.state(), 0xed10_d9ab),
            5_403 => assert_eq!(sim.rng.state(), 0x725f_ec16),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("11te_leg stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.tick, 12_702);
    assert_eq!(sim.rng.state(), 0xba21_b20c);
    assert!(sim.sync_checks_passed >= 24);
}
