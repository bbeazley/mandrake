use std::path::PathBuf;

use mandrake_m3_sim::monsters::{
    ACTION_MOVING, ACTION_STANDING, ACTION_TURNING, MONS_FLAG_FACE_GOAL, MONS_FLAG_LOOP_WAYPOINTS,
    MONS_FLAG_PINGPONG_WAYPOINTS, ModelAnimationState, SITE_MONSTER_SET_ACTION_IDLE,
    advance_monster_waypoint, monster_is_at_destination, monster_moving, update_model_animations,
};
use mandrake_m3_sim::projectiles::SITE_SKAN_ANIM;
use mandrake_m3_sim::{M3Rng, M3Sim, m3_dir, m3_films_dir};

fn require_m3_film(name: &str) -> Option<(PathBuf, Vec<u8>)> {
    let dir = m3_dir();
    let film_path = m3_films_dir().join(name);
    if !dir.join("tags/small.tag").is_file() || !film_path.is_file() {
        eprintln!(
            "Notice: Myth III data or film {name} not found ({}, {}), skipping",
            dir.display(),
            film_path.display()
        );
        return None;
    }
    let bytes = std::fs::read(&film_path).expect("read film");
    Some((dir, bytes))
}

#[test]
fn film_02ci_short_matches_setup_draws_and_first_sync_at_tick_171() {
    let Some((dir, bytes)) = require_m3_film("02ci_short") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 02ci_short");
    assert_eq!(sim.objects.len(), 2858);
    assert_eq!(sim.monsters.len(), 282);
    assert_eq!(sim.rng.log.len(), 12964);
    assert_eq!(sim.rng.state(), 0xd985_1a7b);

    sim.run_to_tick(171)
        .expect("02ci_short should pass tick 171 SYNC without divergence");
    assert_eq!(sim.sync_checks_passed, 1);
    assert_eq!(sim.last_sync_tick, Some(171));
    assert_eq!(sim.sync_tick, 0);
    assert_eq!(sim.sync_seed, 0x002f_b2b7);

    sim.run_to_end()
        .expect("02ci_short should replay to end_game at tick 722 with zero SYNC misses");
    assert_eq!(sim.tick, 722);
    assert_eq!(sim.sync_checks_passed, 3);
    assert_eq!(sim.last_sync_tick, Some(684));
    assert_eq!(sim.sync_tick, 512);
    assert_eq!(sim.sync_seed, 0x42fa_5dce);
}

#[test]
fn film_02ci_short_monster_moving_waypoint_and_arrival() {
    let Some((dir, bytes)) = require_m3_film("02ci_short") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 02ci_short");
    let mi =
        sim.monsters
            .iter()
            .position(|m| {
                m.alive
                    && m.action == ACTION_MOVING
                    && m.movement_speed > 0
                    && sim.data.monster_defs.get(&m.monster_tag).is_some_and(|d| {
                        d.ambient_life_tag == Some(mandrake_common::FourCC(*b"deer"))
                    })
            })
            .expect("moving deer in 02ci_short");
    let oi = sim.monsters[mi].object_index;
    let start_x = sim.objects[oi].x;
    let start_y = sim.objects[oi].y;

    sim.objects[oi].facing = 0;
    sim.monsters[mi].desired_facing = 0;
    sim.monsters[mi].dest_x = start_x + 16;
    sim.monsters[mi].dest_y = start_y;
    sim.monsters[mi].dist_to_dest = 16;
    sim.monsters[mi].waypoints = vec![[start_x + 16, start_y], [start_x + 256, start_y]];
    sim.monsters[mi].waypoint_count = 2;
    sim.monsters[mi].waypoint_index = 0;
    sim.monsters[mi].flags &=
        !(MONS_FLAG_LOOP_WAYPOINTS | MONS_FLAG_PINGPONG_WAYPOINTS | MONS_FLAG_FACE_GOAL);

    monster_moving(
        &sim.data,
        &mut sim.rng,
        &mut sim.objects,
        &mut sim.monsters,
        mi,
    );
    assert_eq!(sim.objects[oi].x, start_x + 16);
    assert_eq!(sim.monsters[mi].dist_to_dest, 0);

    monster_is_at_destination(
        &sim.data,
        &mut sim.rng,
        &mut sim.objects,
        &mut sim.monsters,
        mi,
    );
    assert_eq!(sim.monsters[mi].waypoint_index, 1);

    let before = sim.rng.log.len();
    monster_is_at_destination(
        &sim.data,
        &mut sim.rng,
        &mut sim.objects,
        &mut sim.monsters,
        mi,
    );
    assert_eq!(sim.monsters[mi].action, ACTION_STANDING);
    assert_eq!(sim.monsters[mi].waypoint_count, 0);
    let sites: Vec<u32> = sim.rng.log[before..].iter().map(|d| d.site).collect();
    assert!(sites.contains(&SITE_MONSTER_SET_ACTION_IDLE));
    assert!(sites.contains(&SITE_SKAN_ANIM));

    sim.monsters[mi].waypoints = vec![[0, 0], [100, 0], [200, 0]];
    sim.monsters[mi].waypoint_count = 3;
    sim.monsters[mi].waypoint_index = 2;
    sim.monsters[mi].flags |= MONS_FLAG_LOOP_WAYPOINTS;
    advance_monster_waypoint(
        &sim.data,
        &mut sim.rng,
        &mut sim.objects,
        &mut sim.monsters,
        mi,
    );
    assert_eq!(sim.monsters[mi].waypoint_index, 0);

    sim.monsters[mi].waypoint_index = 2;
    sim.monsters[mi].flags |= MONS_FLAG_PINGPONG_WAYPOINTS;
    advance_monster_waypoint(
        &sim.data,
        &mut sim.rng,
        &mut sim.objects,
        &mut sim.monsters,
        mi,
    );
    assert_eq!(sim.monsters[mi].waypoint_index, 1);

    sim.monsters[mi].flags &= !(MONS_FLAG_LOOP_WAYPOINTS | MONS_FLAG_PINGPONG_WAYPOINTS | 0x800);
    sim.monsters[mi].flags |= MONS_FLAG_FACE_GOAL;
    sim.monsters[mi].goal_facing = 0x4000;
    sim.monsters[mi].waypoint_index = 2;
    advance_monster_waypoint(
        &sim.data,
        &mut sim.rng,
        &mut sim.objects,
        &mut sim.monsters,
        mi,
    );
    assert_eq!(sim.monsters[mi].action, ACTION_TURNING);
    assert_eq!(sim.monsters[mi].desired_facing, 0x4000);
}

#[test]
fn update_model_animations_steps_and_rerolls() {
    let mut rng = M3Rng::new_recording(0x1234_5678);
    let mut state = Some(ModelAnimationState {
        timer_base: 10,
        timer_range: 5,
        step: 256,
        base: [0x100, 0x200, 0x300],
        range: [0x400, 0x400, 0x400],
        timer: 1,
        current: [0, 0, 0],
        target: [0, 0, 0],
    });
    update_model_animations(&mut state, &mut rng);
    let s = state.as_ref().unwrap();
    assert_eq!(rng.log.len(), 4);
    assert!(s.timer >= 10 && s.timer < 15);
    assert_eq!(s.current[0], 256.min(s.target[0]));
}

#[test]
fn film_01yu_matches_first_sync_at_tick_171() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    sim.run_to_tick(171)
        .expect("01yu_yursgrad should pass tick 171 SYNC without divergence");
    assert_eq!(sim.sync_checks_passed, 1);
    assert_eq!(sim.last_sync_tick, Some(171));
    assert_eq!(sim.sync_seed, 0x0058_a4b2);
}

#[test]
fn film_01yu_matches_rng_through_tick_512_and_clears_tick_684_sync() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=684 {
        match tick {
            0 => assert_eq!(sim.rng.state(), 0x3856_1342),
            212 => assert_eq!(sim.rng.state(), 0x4bac_41be),
            445 => assert_eq!(sim.rng.state(), 0x3220_c38d),
            512 => assert_eq!(sim.rng.state(), 0x11f7_b575),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.sync_checks_passed, 3);
    assert_eq!(sim.last_sync_tick, Some(684));
    assert_eq!(sim.sync_tick, 512);
    assert_eq!(sim.sync_seed, 0x11f7_b575);
}

#[test]
fn film_02ci_short_matches_rng_through_tick_348() {
    let Some((dir, bytes)) = require_m3_film("02ci_short") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 02ci_short");
    for tick in 0..=348 {
        sim.step().expect("step tick");
        match tick {
            0 => assert_eq!(sim.rng.state(), 0x6c33_9c1e),
            187 => assert_eq!(sim.rng.state(), 0x1867_ef50),
            267 => assert_eq!(sim.rng.state(), 0x745b_6365),
            348 => assert_eq!(sim.rng.state(), 0xc3af_fee1),
            _ => {}
        }
    }
}

#[test]
fn film_01yu_matches_rng_through_tick_1024_and_clears_tick_1197_sync() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=1197 {
        match tick {
            512 => assert_eq!(sim.rng.state(), 0x11f7_b575),
            518 => assert_eq!(sim.rng.state(), 0xf1db_29e8),
            520 => assert_eq!(sim.rng.state(), 0x8319_fa0e),
            980 => assert_eq!(sim.rng.state(), 0x15d5_71ba),
            1024 => assert_eq!(sim.rng.state(), 0x8ff0_5c61),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.sync_checks_passed, 5);
    assert_eq!(sim.last_sync_tick, Some(1197));
    assert_eq!(sim.sync_tick, 1024);
    assert_eq!(sim.sync_seed, 0x8ff0_5c61);
}

#[test]
fn film_01yu_matches_rng_through_tick_1536_and_clears_tick_1710_sync() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=1710 {
        match tick {
            1024 => assert_eq!(sim.rng.state(), 0x8ff0_5c61),
            1182 => assert_eq!(sim.rng.state(), 0xba55_a4f8),
            1183 => assert_eq!(sim.rng.state(), 0xdc90_5c42),
            1477 => assert_eq!(sim.rng.state(), 0x055b_3818),
            1478 => assert_eq!(sim.rng.state(), 0x7756_82e3),
            1536 => assert_eq!(sim.rng.state(), 0xdf90_0b6e),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.sync_checks_passed, 7);
    assert_eq!(sim.last_sync_tick, Some(1710));
    assert_eq!(sim.sync_tick, 1536);
    assert_eq!(sim.sync_seed, 0xdf90_0b6e);
}

#[test]
fn film_01yu_matches_rng_through_tick_1677() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=1677 {
        match tick {
            1536 => assert_eq!(sim.rng.state(), 0xdf90_0b6e),
            1612 => assert_eq!(sim.rng.state(), 0xf4bb_36cd),
            1613 => assert_eq!(sim.rng.state(), 0x500b_a5d3),
            1637 => assert_eq!(sim.rng.state(), 0x3dfb_0739),
            1638 => assert_eq!(sim.rng.state(), 0x6be4_b31e),
            1656 => assert_eq!(sim.rng.state(), 0xa1c1_b3b6),
            1657 => assert_eq!(sim.rng.state(), 0xa150_5ba0),
            1677 => assert_eq!(sim.rng.state(), 0x1ec4_49fa),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
}

#[test]
fn film_01yu_matches_rng_through_tick_1949() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=1949 {
        match tick {
            1677 => assert_eq!(sim.rng.state(), 0x1ec4_49fa),
            1696 => assert_eq!(sim.rng.state(), 0x22c7_2ef9),
            1820 => assert_eq!(sim.rng.state(), 0xfd0b_f244),
            1904 => assert_eq!(sim.rng.state(), 0xa6e7_97eb),
            1912 => assert_eq!(sim.rng.state(), 0x4741_1d27),
            1949 => assert_eq!(sim.rng.state(), 0x22d4_01b4),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
}

#[test]
fn film_01yu_matches_rng_through_tick_1963() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=1963 {
        match tick {
            1949 => assert_eq!(sim.rng.state(), 0x22d4_01b4),
            1950 => assert_eq!(sim.rng.state(), 0xdd8f_91a4),
            1958 => assert_eq!(sim.rng.state(), 0xdd5e_0284),
            1963 => assert_eq!(sim.rng.state(), 0x010f_3f94),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
}

#[test]
fn film_01yu_matches_rng_through_tick_2003() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=2003 {
        match tick {
            1964 => assert_eq!(sim.rng.state(), 0x2bb3_eebd),
            1969 => assert_eq!(sim.rng.state(), 0xb65c_4b4e),
            1987 => assert_eq!(sim.rng.state(), 0x4e39_231b),
            2002 => assert_eq!(sim.rng.state(), 0xcf47_6771),
            2003 => assert_eq!(sim.rng.state(), 0xd566_4bf9),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(
        sim.monsters[12].action,
        mandrake_m3_sim::monsters::ACTION_ACTION_17
    );
    assert_eq!(sim.objects[sim.monsters[12].object_index].vitality, 201);
}

#[test]
fn film_01yu_skeletal_spear_launch_and_blood_spray_parity() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");

    for tick in 0..=2012 {
        if tick == 1988 {
            let p0 = &sim.objects[sim.projectiles[0].object_index];
            assert_eq!((p0.x, p0.y, p0.z), (54713, 35777, 37));
            assert_eq!((p0.vx, p0.vy, p0.vz), (92, -93, 35));
        } else if tick == 2003 {
            let m12 = &sim.objects[sim.monsters[12].object_index];
            assert_eq!((m12.x, m12.y, m12.z), (57383, 33681, 35));
            assert_eq!(m12.vitality, 201);
        } else if tick == 2012 {
            let p0 = &sim.objects[sim.projectiles[0].object_index];
            assert_eq!((p0.x, p0.y, p0.z), (56921, 33545, 277));
            assert_eq!((p0.vx, p0.vy, p0.vz), (92, -93, -13));
            for (pi, proj) in sim.projectiles.iter().enumerate().take(14).skip(2) {
                assert!(proj.alive, "blood droplet P[{pi}] alive");
            }
            let p2 = &sim.objects[sim.projectiles[2].object_index];
            assert_eq!((p2.x, p2.y, p2.z), (57424, 33212, 573));
            assert_eq!((p2.vx, p2.vy, p2.vz), (0, -13, -11));
            let p7 = &sim.objects[sim.projectiles[7].object_index];
            assert_eq!((p7.x, p7.y, p7.z), (57504, 33116, 1153));
            assert_eq!((p7.vx, p7.vy, p7.vz), (1, -7, -6));
            let p8 = &sim.objects[sim.projectiles[8].object_index];
            assert_eq!((p8.x, p8.y, p8.z), (57189, 33051, 415));
            assert_eq!((p8.vx, p8.vy, p8.vz), (-4, -10, -17));
        }
        let log_before = sim.rng.log.len();
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
        if tick == 2012 {
            assert_eq!(sim.rng.log.len() - log_before, 126);
        }
    }

    assert_eq!(
        sim.monsters[86].action,
        mandrake_m3_sim::monsters::ACTION_ACTION_17
    );
    let m86 = &sim.objects[sim.monsters[86].object_index];
    assert_eq!((m86.x, m86.y, m86.z), (57123, 33345, -180));
}

#[test]
fn film_01yu_matches_rng_through_tick_2048_and_clears_tick_2223_sync() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=2223 {
        match tick {
            2003 => assert_eq!(sim.rng.state(), 0xd566_4bf9),
            2004 => assert_eq!(sim.rng.state(), 0x58f1_bba9),
            2009 => assert_eq!(sim.rng.state(), 0xf403_b971),
            2012 => assert_eq!(sim.rng.state(), 0x530e_952a),
            2016 => assert_eq!(sim.rng.state(), 0xcf8c_7836),
            2026 => assert_eq!(sim.rng.state(), 0x7d57_e083),
            2048 => assert_eq!(sim.rng.state(), 0x8217_e9ea),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.sync_checks_passed, 9);
    assert_eq!(sim.last_sync_tick, Some(2223));
    assert_eq!(sim.sync_tick, 2048);
    assert_eq!(sim.sync_seed, 0x8217_e9ea);
}

#[test]
fn film_01yu_matches_rng_through_tick_2160() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=2160 {
        match tick {
            2048 => assert_eq!(sim.rng.state(), 0x8217_e9ea),
            2064 => assert_eq!(sim.rng.state(), 0x18f5_f475),
            2066 => assert_eq!(sim.rng.state(), 0x6c01_de6b),
            2077 => assert_eq!(sim.rng.state(), 0x906e_1038),
            2081 => assert_eq!(sim.rng.state(), 0xa12c_a4e9),
            2112 => assert_eq!(sim.rng.state(), 0x2049_f161),
            2156 => assert_eq!(sim.rng.state(), 0xa976_76a2),
            2160 => assert_eq!(sim.rng.state(), 0x1c75_fcda),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.rng.state(), 0xd215_be75);
}

#[test]
fn film_01yu_matches_rng_through_tick_2203() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=2203 {
        match tick {
            2161 => assert_eq!(sim.rng.state(), 0xd215_be75),
            2173 => assert_eq!(sim.rng.state(), 0x25ad_ce98),
            2174 => assert_eq!(sim.rng.state(), 0x5473_ad82),
            2178 => assert_eq!(sim.rng.state(), 0x4d80_867e),
            2192 => assert_eq!(sim.rng.state(), 0xb88a_f924),
            2198 => assert_eq!(sim.rng.state(), 0x91f6_1545),
            2203 => assert_eq!(sim.rng.state(), 0xb95a_d1a6),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.rng.state(), 0x4011_6fc9);
}

#[test]
fn film_01yu_matches_rng_through_tick_2275() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=2275 {
        match tick {
            2204 => assert_eq!(sim.rng.state(), 0x4011_6fc9),
            2209 => assert_eq!(sim.rng.state(), 0xd27c_8bb8),
            2219 => assert_eq!(sim.rng.state(), 0x2191_c5a6),
            2264 => assert_eq!(sim.rng.state(), 0x543a_3db9),
            2275 => assert_eq!(sim.rng.state(), 0xc443_8c87),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.rng.state(), 0x3082_69db);
}

#[test]
fn film_01yu_matches_rng_through_tick_2472() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=2472 {
        match tick {
            2276 => assert_eq!(sim.rng.state(), 0x3082_69db),
            2277 => assert_eq!(sim.rng.state(), 0x049d_14d5),
            2312 => assert_eq!(sim.rng.state(), 0xd365_713f),
            2316 => assert_eq!(sim.rng.state(), 0x6163_d5d0),
            2326 => assert_eq!(sim.rng.state(), 0x7af3_3fb8),
            2358 => assert_eq!(sim.rng.state(), 0x4cc7_0076),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.rng.state(), 0xace8_0b95);
}

#[test]
fn film_01yu_matches_rng_through_tick_2560_and_clears_tick_2566_sync() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=2566 {
        match tick {
            2473 => assert_eq!(sim.rng.state(), 0xace8_0b95),
            2474 => assert_eq!(sim.rng.state(), 0x9236_cf5b),
            2495 => assert_eq!(sim.rng.state(), 0xc8c9_ee8a),
            2508 => assert_eq!(sim.rng.state(), 0xc348_398c),
            2533 => assert_eq!(sim.rng.state(), 0x6e78_4038),
            2560 => assert_eq!(sim.rng.state(), 0x793e_2b81),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.sync_checks_passed, 11);
    assert_eq!(sim.last_sync_tick, Some(2566));
    assert_eq!(sim.sync_tick, 2560);
    assert_eq!(sim.sync_seed, 0x793e_2b81);
}

#[test]
fn film_01yu_matches_rng_through_tick_2716() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=2716 {
        match tick {
            2560 => assert_eq!(sim.rng.state(), 0x793e_2b81),
            2621 => assert_eq!(sim.rng.state(), 0x7233_cf42),
            2622 => assert_eq!(sim.rng.state(), 0x4518_58ca),
            2637 => assert_eq!(sim.rng.state(), 0xe91e_683d),
            2638 => assert_eq!(sim.rng.state(), 0x54ae_c7c0),
            2710 => assert_eq!(sim.rng.state(), 0xe698_d640),
            2711 => assert_eq!(sim.rng.state(), 0xe34a_cb75),
            2716 => assert_eq!(sim.rng.state(), 0xc420_30ec),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.rng.state(), 0xef90_4adc);
}

#[test]
fn film_01yu_matches_rng_through_tick_2958() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=2958 {
        match tick {
            2717 => assert_eq!(sim.rng.state(), 0xef90_4adc),
            2718 => assert_eq!(sim.rng.state(), 0x98b2_6270),
            2800 => assert_eq!(sim.rng.state(), 0x2c76_f61f),
            2893 => assert_eq!(sim.rng.state(), 0xc04e_43d3),
            2912 => assert_eq!(sim.rng.state(), 0x1be9_4926),
            2931 => assert_eq!(sim.rng.state(), 0x02b7_b3cf),
            2932 => assert_eq!(sim.rng.state(), 0x3b86_f27c),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.rng.state(), 0x66da_5457);
}

#[test]
fn film_01yu_matches_rng_through_tick_3072_and_clears_tick_3079_sync() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=3079 {
        match tick {
            2959 => assert_eq!(sim.rng.state(), 0x66da_5457),
            2960 => assert_eq!(sim.rng.state(), 0xb45b_625d),
            3000 => assert_eq!(sim.rng.state(), 0xac7a_0cfa),
            3058 => assert_eq!(sim.rng.state(), 0xbbbc_df9a),
            3067 => assert_eq!(sim.rng.state(), 0xdeec_5464),
            3068 => assert_eq!(sim.rng.state(), 0x18da_567a),
            3072 => assert_eq!(sim.rng.state(), 0xa918_def7),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.sync_checks_passed, 14);
    assert_eq!(sim.last_sync_tick, Some(3079));
    assert_eq!(sim.sync_tick, 3072);
    assert_eq!(sim.sync_seed, 0xa918_def7);
}

#[test]
fn film_01yu_matches_rng_through_tick_3262() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=3262 {
        match tick {
            3072 => assert_eq!(sim.rng.state(), 0xa918_def7),
            3076 => assert_eq!(sim.rng.state(), 0x6b2e_7c5c),
            3077 => assert_eq!(sim.rng.state(), 0x9f27_e19c),
            3140 => assert_eq!(sim.rng.state(), 0x8d43_c8a6),
            3141 => assert_eq!(sim.rng.state(), 0x2076_f671),
            3200 => assert_eq!(sim.rng.state(), 0x0033_79e1),
            3262 => assert_eq!(sim.rng.state(), 0x7c02_4347),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.rng.state(), 0x0e82_5c78);
}

#[test]
fn film_01yu_matches_rng_through_tick_3373() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=3373 {
        match tick {
            3263 => assert_eq!(sim.rng.state(), 0x0e82_5c78),
            3264 => assert_eq!(sim.rng.state(), 0x0c20_ce16),
            3300 => assert_eq!(sim.rng.state(), 0x3438_d791),
            3373 => assert_eq!(sim.rng.state(), 0xe050_331e),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.rng.state(), 0xe34f_b3af);
}

#[test]
fn film_01yu_matches_rng_through_tick_3584_and_clears_tick_3592_sync() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=3592 {
        match tick {
            3374 => assert_eq!(sim.rng.state(), 0xe34f_b3af),
            3380 => assert_eq!(sim.rng.state(), 0x9646_99d6),
            3391 => assert_eq!(sim.rng.state(), 0x3f77_34cc),
            3445 => assert_eq!(sim.rng.state(), 0xa5d7_26aa),
            3500 => assert_eq!(sim.rng.state(), 0x80ff_ad8f),
            3584 => assert_eq!(sim.rng.state(), 0x3b5f_9645),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.sync_checks_passed, 17);
    assert_eq!(sim.last_sync_tick, Some(3592));
    assert_eq!(sim.sync_tick, 3584);
    assert_eq!(sim.sync_seed, 0x3b5f_9645);
}

#[test]
fn film_01yu_matches_rng_through_tick_4918() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=4918 {
        match tick {
            4608 => assert_eq!(sim.rng.state(), 0x8673_e467),
            4657 => assert_eq!(sim.rng.state(), 0x4736_fd2b),
            4658 => assert_eq!(sim.rng.state(), 0x19af_0a5b),
            4800 => assert_eq!(sim.rng.state(), 0x0c4a_da2f),
            4918 => assert_eq!(sim.rng.state(), 0xc9b0_1eb2),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.rng.state(), 0xec0c_257c);
    assert_eq!(sim.sync_checks_passed, 24);
    assert_eq!(sim.last_sync_tick, Some(4789));
    assert_eq!(sim.sync_tick, 4608);
    assert_eq!(sim.sync_seed, 0x8673_e467);
}

#[test]
fn film_01yu_matches_rng_through_tick_5060() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=5060 {
        match tick {
            4919 => assert_eq!(sim.rng.state(), 0xec0c_257c),
            4920 => assert_eq!(sim.rng.state(), 0x69f2_12c7),
            4950 => assert_eq!(sim.rng.state(), 0x3efb_5156),
            5000 => assert_eq!(sim.rng.state(), 0xacfc_9a6a),
            5060 => assert_eq!(sim.rng.state(), 0xb695_e39e),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.rng.state(), 0xfe41_b3b7);
    assert_eq!(sim.sync_checks_passed, 25);
    assert_eq!(sim.last_sync_tick, Some(4960));
    assert_eq!(sim.sync_tick, 4608);
    assert_eq!(sim.sync_seed, 0x8673_e467);
}

#[test]
fn film_01yu_matches_rng_through_tick_5120_and_clears_tick_5131_sync() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=5473 {
        match tick {
            5061 => assert_eq!(sim.rng.state(), 0xfe41_b3b7),
            5062 => assert_eq!(sim.rng.state(), 0xa653_9309),
            5102 => assert_eq!(sim.rng.state(), 0x158a_9dab),
            5103 => assert_eq!(sim.rng.state(), 0xb7cd_da5f),
            5120 => assert_eq!(sim.rng.state(), 0xe901_cffd),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.sync_checks_passed, 28);
    assert_eq!(sim.last_sync_tick, Some(5473));
    assert_eq!(sim.sync_tick, 5120);
    assert_eq!(sim.sync_seed, 0xe901_cffd);
}

#[test]
fn film_01yu_matches_rng_through_tick_5632_and_clears_tick_5644_sync() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=5987 {
        match tick {
            5125 => assert_eq!(sim.rng.state(), 0x359a_095e),
            5126 => assert_eq!(sim.rng.state(), 0x3e2d_1afa),
            5472 => assert_eq!(sim.rng.state(), 0x9a11_c195),
            5473 => assert_eq!(sim.rng.state(), 0x3c05_f645),
            5591 => assert_eq!(sim.rng.state(), 0x25b1_adef),
            5592 => assert_eq!(sim.rng.state(), 0x1fed_7bc3),
            5622 => assert_eq!(sim.rng.state(), 0x4c8c_0237),
            5623 => assert_eq!(sim.rng.state(), 0xa147_1277),
            5632 => assert_eq!(sim.rng.state(), 0xdc5d_2b54),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.sync_checks_passed, 31);
    assert_eq!(sim.last_sync_tick, Some(5987));
    assert_eq!(sim.sync_tick, 5632);
    assert_eq!(sim.sync_seed, 0xdc5d_2b54);
}

#[test]
fn film_01yu_matches_rng_through_tick_6144_and_clears_tick_6158_sync() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=6500 {
        match tick {
            5773 => assert_eq!(sim.rng.state(), 0x1f5d_68b9),
            5774 => assert_eq!(sim.rng.state(), 0x17f1_cb80),
            5876 => assert_eq!(sim.rng.state(), 0xb87d_2b65),
            5877 => assert_eq!(sim.rng.state(), 0xd926_9f0f),
            6000 => assert_eq!(sim.rng.state(), 0x6b21_3d31),
            6144 => assert_eq!(sim.rng.state(), 0x3070_fcf5),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.sync_checks_passed, 34);
    assert_eq!(sim.last_sync_tick, Some(6500));
    assert_eq!(sim.sync_tick, 6144);
    assert_eq!(sim.sync_seed, 0x3070_fcf5);
}

#[test]
fn film_01yu_matches_rng_through_tick_6656_and_clears_tick_6671_sync() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=7013 {
        match tick {
            6315 => assert_eq!(sim.rng.state(), 0x5bfb_a8f2),
            6316 => assert_eq!(sim.rng.state(), 0xa9ce_02b0),
            6500 => assert_eq!(sim.rng.state(), 0x8bf3_10ba),
            6656 => assert_eq!(sim.rng.state(), 0x67da_0921),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.sync_checks_passed, 37);
    assert_eq!(sim.last_sync_tick, Some(7013));
    assert_eq!(sim.sync_tick, 6656);
    assert_eq!(sim.sync_seed, 0x67da_0921);
}

#[test]
fn film_01yu_matches_rng_through_tick_7168_and_clears_tick_7184_sync() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=7526 {
        match tick {
            7112 => assert_eq!(sim.rng.state(), 0x0ad6_83ba),
            7113 => assert_eq!(sim.rng.state(), 0xf8a4_5cec),
            7168 => assert_eq!(sim.rng.state(), 0x61c4_82d5),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.sync_checks_passed, 40);
    assert_eq!(sim.last_sync_tick, Some(7526));
    assert_eq!(sim.sync_tick, 7168);
    assert_eq!(sim.sync_seed, 0x61c4_82d5);
}

#[test]
fn film_01yu_matches_rng_through_tick_7211() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=7211 {
        match tick {
            7168 => assert_eq!(sim.rng.state(), 0x61c4_82d5),
            7178 => assert_eq!(sim.rng.state(), 0xf25a_229f),
            7194 => assert_eq!(sim.rng.state(), 0x983a_8459),
            7211 => assert_eq!(sim.rng.state(), 0xbe22_4564),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
}

#[test]
fn film_01yu_matches_rng_through_tick_7680_and_clears_tick_7697_sync() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    for tick in 0..=8039 {
        match tick {
            7212 => assert_eq!(sim.rng.state(), 0x6500_37c8),
            7218 => assert_eq!(sim.rng.state(), 0xcce2_9ac2),
            7234 => assert_eq!(sim.rng.state(), 0x4a13_488a),
            7680 => assert_eq!(sim.rng.state(), 0xb03b_9958),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.sync_checks_passed, 43);
    assert_eq!(sim.last_sync_tick, Some(8039));
    assert_eq!(sim.sync_tick, 7680);
    assert_eq!(sim.sync_seed, 0xb03b_9958);
}

#[test]
fn film_01yu_replays_to_end_game_with_zero_sync_misses() {
    let Some((dir, bytes)) = require_m3_film("01yu_yursgrad") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 01yu_yursgrad");
    assert_eq!(sim.rng.log.len(), 5328);
    assert_eq!(sim.rng.state(), 0x3856_1342);

    let end = sim.data.film.header.end_tick;
    assert_eq!(end, 8719);
    for tick in 0..end {
        match tick {
            7684 => assert_eq!(sim.rng.state(), 0x0819_ef70),
            7685 => assert_eq!(sim.rng.state(), 0x81bb_a5c5),
            8152 => assert_eq!(sim.rng.state(), 0xde0a_76a8),
            8153 => assert_eq!(sim.rng.state(), 0x91a6_769f),
            8192 => assert_eq!(sim.rng.state(), 0x4f5b_de38),
            _ => {}
        }
        sim.step()
            .unwrap_or_else(|stop| panic!("01yu_yursgrad stopped at tick {tick}: {stop}"));
    }
    assert_eq!(sim.tick, 8719);
    assert_eq!(sim.sync_checks_passed, 46);
    assert_eq!(sim.last_sync_tick, Some(8552));
    assert_eq!(sim.sync_tick, 8704);
    assert_eq!(
        sim.map_actions.game_outcome,
        Some(mandrake_m3_sim::M3GameOutcome {
            kind: mandrake_m3_sim::M3GameOutcomeKind::Victory,
            end_tick: 8419,
            failed_objective: false,
        })
    );
    let report = sim.carnage_report();
    assert!(!report.teams.is_empty());
}

#[test]
fn film_02ci_leg_clears_tick_684_sync_and_matches_setup() {
    let Some((dir, bytes)) = require_m3_film("legendary/02 - 1.3.1 The Nest") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 02ci_leg");
    assert_eq!(sim.difficulty, 4);
    assert_eq!(sim.objects.len(), 2874);
    assert_eq!(sim.monsters.len(), 302);
    assert_eq!(sim.rng.log.len(), 13078);
    assert_eq!(sim.rng.state(), 0x1146_c678);

    sim.run_to_tick(684)
        .expect("02ci_leg should clear tick 684 SYNC (snapshot tick 512)");
    assert_eq!(sim.sync_checks_passed, 3);
    assert_eq!(sim.last_sync_tick, Some(684));
    assert_eq!(sim.sync_tick, 512);
    assert_eq!(sim.sync_seed, 0x615c_f36f);
}

#[test]
fn film_02ci_leg_plays_to_end() {
    let Some((dir, bytes)) = require_m3_film("legendary/02 - 1.3.1 The Nest") else {
        return;
    };
    let mut sim = M3Sim::new_recording(&dir, &bytes).expect("set up 02ci_leg");
    assert_eq!(sim.difficulty, 4);
    let end = sim.data.film.header.end_tick;
    assert_eq!(end, 30_455);

    for tick in 0..end {
        sim.step()
            .unwrap_or_else(|stop| panic!("02ci_leg stopped at tick {tick}: {stop}"));
        if tick == 29_899 {
            assert_eq!(sim.rng.state(), 0xc1f9_285d);
        }
        if tick == 30_207 {
            assert_eq!(sim.rng.state(), 0x1457_37c9);
        }
    }
    assert_eq!(sim.tick, end);
    assert!(sim.sync_checks_passed >= 59);
}
