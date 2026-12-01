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
fn film_08tm_leg_clears_snapshot_512() {
    let Some((dir, bytes)) = require_m3_film("legendary/08 - 1.3.1 Battle Myrgard") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 08tm_leg");
    assert_eq!(sim.difficulty, 4);
    assert_eq!(sim.rng.log.len(), 12_745);
    assert_eq!(sim.rng.state(), 0x5f0e_7e24);

    for tick in 0..=684u32 {
        match tick {
            0 => assert_eq!(sim.rng.state(), 0x5f0e_7e24),
            1 => {
                assert_eq!(sim.rng.log.len(), 12_945);
                assert_eq!(sim.rng.state(), 0xfb88_620c);
            }
            44 => assert_eq!(sim.rng.state(), 0xd15c_621c),
            100 => assert_eq!(sim.rng.state(), 0x838b_8c0a),
            200 => assert_eq!(sim.rng.state(), 0xeef1_b79c),
            300 => assert_eq!(sim.rng.state(), 0x9a4c_2147),
            400 => assert_eq!(sim.rng.state(), 0x6ff6_947e),
            500 => assert_eq!(sim.rng.state(), 0x8e86_b41f),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("08tm_leg stopped at tick {tick}: {stop}"));
    }
}
