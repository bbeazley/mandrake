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
fn film_14bo_leg_bit_exact_to_end_game() {
    let Some((dir, bytes)) = require_m3_film("legendary/14 - 1.3.1 Bonds Oghre") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 14bo_leg");
    assert_eq!(sim.difficulty, 4);
    assert_eq!(sim.rng.log.len(), 1_696);
    assert_eq!(sim.rng.state(), 0x12bf_01f2);
    let end = sim.data.film.header.end_tick;
    assert_eq!(end, 23_887);

    while sim.tick < end {
        match sim.tick {
            4_559 => assert_eq!(sim.rng.state(), 0x3e46_a7aa),
            4_623 => assert_eq!(sim.rng.state(), 0xe4c1_f270),
            4_624 => assert_eq!(sim.rng.state(), 0x9e20_b17a),
            7_883 => assert_eq!(sim.rng.state(), 0x93b2_81e6),
            7_884 => assert_eq!(sim.rng.state(), 0x256b_b62b),
            10_259 => assert_eq!(sim.rng.state(), 0xbefc_2737),
            10_260 => assert_eq!(sim.rng.state(), 0x7835_bf0e),
            14_403 => assert_eq!(sim.rng.state(), 0x06cf_5fce),
            14_404 => assert_eq!(sim.rng.state(), 0xee9b_0246),
            16_328 => assert_eq!(sim.rng.state(), 0x7dc7_92eb),
            16_329 => assert_eq!(sim.rng.state(), 0x1811_d140),
            18_043 => assert_eq!(sim.rng.state(), 0x6714_d18c),
            18_044 => assert_eq!(sim.rng.state(), 0x3b9f_0ea6),
            18_178 => assert_eq!(sim.rng.state(), 0x7060_c1ee),
            18_179 => assert_eq!(sim.rng.state(), 0xc40d_9220),
            20_073 => assert_eq!(sim.rng.state(), 0xce2f_f8f7),
            20_074 => assert_eq!(sim.rng.state(), 0xe1a8_af27),
            23_588 => assert_eq!(sim.rng.state(), 0xdf6d_f273),
            23_589 => assert_eq!(sim.rng.state(), 0x12fe_6e1f),
            _ => {}
        }
        let t = sim.tick;
        sim.step()
            .unwrap_or_else(|stop| panic!("14bo_leg stopped at tick {t}: {stop}"));
    }
    assert_eq!(sim.tick, 23_887);
    assert_eq!(sim.rng.state(), 0x7a0c_40a8);
}
