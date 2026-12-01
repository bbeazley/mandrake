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
fn film_09th_leg_clears_snapshot_512() {
    let Some((dir, bytes)) = require_m3_film("legendary/09 - 1.3.1 Gates Myrgard") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 09th_leg");
    assert_eq!(sim.difficulty, 4);
    assert_eq!(sim.rng.log.len(), 17_433);
    assert_eq!(sim.rng.state(), 0xc5ec_b4ec);

    for tick in 0..=684u32 {
        sim.step()
            .unwrap_or_else(|stop| panic!("09th_leg stopped at tick {tick}: {stop}"));
    }
}
