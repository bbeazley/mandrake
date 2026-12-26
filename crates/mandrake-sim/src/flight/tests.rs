use super::*;
use mandrake_common::FourCC;
use std::collections::BTreeMap;

fn copy(n: i32) -> ObjectHistory {
    ObjectHistory {
        position: [n, 0, 0],
        velocity: [0; 3],
        facing: 0,
        elevation: 0,
        scale: 0,
        collection: FourCC::new(*b"test"),
        sequence: 0,
        permutation: 0,
        shading_slot: 0,
        core: None,
        colour_row: None,
        frame: 0,
        view: 0,
    }
}

#[test]
fn the_kept_table_is_the_map_it_replaced() {
    let mut ours = ObjectHistoryMap::default();
    let mut map: BTreeMap<i32, ObjectHistory> = BTreeMap::new();
    let mut seed = 1u32;
    let mut next = |n: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (seed >> 8) % n
    };
    for tick in 0..50 {
        ours.clear();
        map.clear();
        for step in 0..200 {
            let index = match next(10) {
                0 => 70_000 + next(4) as i32,
                1 => -1 - next(3) as i32,
                _ => next(120) as i32,
            };
            let h = copy(tick * 1000 + step);
            match next(3) {
                0 => {
                    ours.put(index, true, h);
                    map.insert(index, h);
                }
                1 => {
                    ours.put(index, false, h);
                    map.entry(index).or_insert(h);
                }
                _ => assert_eq!(ours.remove(&index), map.remove(&index)),
            }
            assert_eq!(ours.len(), map.len());
        }
        for index in -5..130 {
            assert_eq!(ours.get(&index), map.get(&index), "{index}");
        }
        assert_eq!(format!("{ours:?}"), format!("{map:?}"));
        assert_eq!(format!("{ours:#?}"), format!("{map:#?}"));
    }
}

#[test]
fn homing_target_position_does_not_fall_back_to_monster_slot() {
    use super::step::SimUpdate;
    use crate::Simulation;
    use crate::projectiles::UpdateWorld;
    let mut sim = Simulation::new(1);
    let mut w = crate::collide::tests::world((5_000, 6_000), (9_000, 9_000));
    w.monsters[0].identifier = 42;
    sim.set_engine_world(w);
    let u = SimUpdate {
        sim: &mut sim,
        tick: 0,
        pending: None,
        any_solid: false,
        mutated_world: false,
    };
    assert_eq!(u.target_monster_position(42), Some((5_000, 6_000)));
    assert_eq!(u.target_monster_position(0), None);
}

#[test]
fn homing_target_index_position_tracks_renamed_monster_and_rejects_deleted() {
    use super::step::SimUpdate;
    use crate::Simulation;
    use crate::projectiles::UpdateWorld;
    let mut sim = Simulation::new(1);
    let mut w = crate::collide::tests::world((5_000, 6_000), (9_000, 9_000));
    w.monsters[0].identifier = 10057;
    w.rename_monster(0);
    assert_eq!(w.monsters[0].identifier, i16::MIN);
    sim.set_engine_world(w);
    {
        let u = SimUpdate {
            sim: &mut sim,
            tick: 0,
            pending: None,
            any_solid: false,
            mutated_world: false,
        };
        assert_eq!(u.target_monster_index_position(0), Some((5_000, 6_000)));
        assert_eq!(u.target_monster_index_position(-1), None);
        assert_eq!(u.target_monster_index_position(99), None);
    }
    sim.engine.monsters[0].identifier = 0;
    let u = SimUpdate {
        sim: &mut sim,
        tick: 0,
        pending: None,
        any_solid: false,
        mutated_world: false,
    };
    assert_eq!(u.target_monster_index_position(0), None);
}

#[test]
fn homing_projectile_steers_toward_panicked_target_and_flies_unguided_after_death() {
    use crate::Simulation;
    use crate::projectiles::{FlightDefinition, FlightProjectile, FlightTerrain, LaunchDescriptor};
    let mut sim = Simulation::new(1);
    let mut w = crate::collide::tests::world((10_000, 20_000), (20_000, 20_000));
    w.monsters[0].identifier = 10057;
    w.monsters[1].identifier = 10058;
    let mut raw = vec![0u8; 256];
    raw[0x5a..0x5c].copy_from_slice(&64u16.to_be_bytes());
    let proj = mandrake_tag::ProjectileDefinition::from_bytes(FourCC::new(*b"maeb"), &raw).unwrap();
    let mut def = FlightDefinition::new(
        &proj,
        mandrake_tag::object::ObjectPhysics::default(),
        mandrake_tag::SequenceWorldBounds::default(),
    );
    def.flags |= 2;
    def.speed = 0x100;
    def.proj = Some(std::sync::Arc::new(proj));
    sim.set_engine_world(w);
    sim.combat.flight.terrain = Some(FlightTerrain::flat(64, 64, 0));
    sim.combat
        .definitions
        .flights
        .insert(FourCC::new(*b"maeb"), std::sync::Arc::new(def.clone()));

    let desc = LaunchDescriptor {
        flags: 0,
        position: [10_000, 10_000, 500],
        velocity: [100, 0, 0],
        facing: 0,
        elevation: 0,
        owner_object: -1,
    };
    let mut p = FlightProjectile::launch(1, &def, 0, Some(10057), &desc, 0, &mut |_| 0).unwrap();
    p.owner_monster = 1;
    p.target_monster = 0;
    p.homing_speed = 100;
    p.engine = true;
    sim.combat.flight.flights.push(Box::new(p));

    let mut actions = None;
    sim.in_engine_stage(0, &mut actions, 0, |h, _| {
        h.world.rename_monster(0);
        Ok(())
    })
    .unwrap();
    let renamed_key = crate::engine_rng::unit_key(sim.engine.monsters[0].identifier);
    assert_eq!(sim.combat.flight.flights[0].target_monster, 0);
    assert_eq!(sim.combat.flight.flights[0].target, renamed_key);
    assert_eq!(sim.projectiles_in_flight()[0].target, renamed_key);

    sim.update_projectile_flight(7);
    assert!(sim.engine_stop.is_none(), "{:?}", sim.engine_stop);
    let vy_after_homing = sim.combat.flight.flights[0].object.vy;
    assert!(
        vy_after_homing > 0,
        "projectile should turn toward renamed monster"
    );

    sim.in_engine_stage(8, &mut actions, 0, |h, _| h.delete_monster())
        .unwrap();
    assert_eq!(sim.combat.flight.flights[0].target_monster, -1);
    assert_eq!(sim.combat.flight.flights[0].target, None);
    let vx_before = sim.combat.flight.flights[0].object.vx;
    let vy_before = sim.combat.flight.flights[0].object.vy;

    sim.update_projectile_flight(15);
    assert!(sim.engine_stop.is_none(), "{:?}", sim.engine_stop);
    assert_eq!(
        (
            sim.combat.flight.flights[0].object.vx,
            sim.combat.flight.flights[0].object.vy
        ),
        (vx_before, vy_before)
    );
}

#[test]
fn dropped_flight_record_frees_its_object_index() {
    use crate::Simulation;
    use crate::projectiles::{FlightDefinition, FlightProjectile, FlightTerrain, LaunchDescriptor};
    let mut sim = Simulation::new(1);
    let w = crate::collide::tests::world((5_000, 6_000), (9_000, 9_000));
    let mut shape = w.monsters[0].object.clone();
    shape.index = 77;
    sim.set_engine_world(w);
    sim.combat.flight.terrain = Some(FlightTerrain::flat(16, 16, 0));
    let proj =
        mandrake_tag::ProjectileDefinition::from_bytes(FourCC::new(*b"miss"), &vec![0u8; 256])
            .unwrap();
    let def = FlightDefinition::new(
        &proj,
        mandrake_tag::object::ObjectPhysics::default(),
        mandrake_tag::SequenceWorldBounds::default(),
    );
    let desc = LaunchDescriptor {
        flags: 0,
        position: [0, 0, 0],
        velocity: [0, 0, 0],
        facing: 0,
        elevation: 0,
        owner_object: -1,
    };
    let mut p = FlightProjectile::launch(1, &def, 0, None, &desc, 0, &mut |_| 0).unwrap();
    p.shape = Some(shape);
    sim.combat.flight.flights.push(Box::new(p));
    sim.update_projectile_flight(0);
    assert!(sim.engine.free_objects.contains(&77));
}

#[test]
fn a_trail_that_detonates_at_creation_keeps_the_updating_records_index_taken() {
    use crate::projectiles::{FlightProjectile, FlightTerrain, LaunchDescriptor};

    const ALWAYS: [u8; 2] = [0xff; 2];
    let proj = |flags: u32, detonation: [u8; 4], trail: [u8; 4]| {
        let mut d = vec![0u8; 256];
        d[..4].copy_from_slice(&flags.to_be_bytes());
        for at in [0x04, 0x3c, 0x40, 0x5c, 0x60, 0x7c, 0x80] {
            d[at..at + 4].copy_from_slice(&[0xff; 4]);
        }
        d[0x10..0x14].copy_from_slice(&detonation);
        d[0x14..0x18].copy_from_slice(&trail);
        d[0x1a..0x1c].copy_from_slice(&9i16.to_be_bytes());
        d[0x1c..0x20].copy_from_slice(b"obj ");
        d[0x50..0x52].copy_from_slice(&100i16.to_be_bytes());
        d[0x68..0x6a].copy_from_slice(&(-1i16).to_be_bytes());
        d
    };
    let none = [0xff; 4];
    let mut group = vec![0u8; mandrake_tag::projectile::PROJECTILE_GROUP_DEFINITION_SIZE];
    group[0x04..0x06].copy_from_slice(&1i16.to_be_bytes());
    group[0x08..0x14].copy_from_slice(&[0xff; 12]);
    group[0x20..0x24].copy_from_slice(b"flam");
    group[0x28..0x2a].copy_from_slice(&1i16.to_be_bytes());
    group[0x34..0x36].copy_from_slice(&ALWAYS);
    group[0x38..0x3c].copy_from_slice(&none);
    let tags = |g: [u8; 4], id: FourCC| match (&g, &id.0) {
        (b"proj", b"pill") => Some(proj(0, none, *b"burs")),
        (b"proj", b"burs") => Some(proj(0x8000_0000, *b"burs", none)),
        (b"proj", b"flam") => Some(proj(0, none, none)),
        (b"prgr", b"burs") => Some(group.clone()),
        (b"obje", _) => Some(vec![0u8; 0x80]),
        _ => None,
    };

    let mut sim = crate::Simulation::new(1);
    let mut w = crate::collide::tests::world((2_000, 2_000), (4_000, 4_000));
    let pill = FourCC::new(*b"pill");
    w.catalog.add_projectile(&tags, &mut |_| None, pill);
    sim.set_engine_world(w);
    sim.combat.flight.terrain = Some(FlightTerrain::flat(160, 160, -1000));
    let def = std::sync::Arc::clone(&sim.engine.catalog.flights[&pill]);
    let desc = LaunchDescriptor {
        flags: 0,
        position: [10_000, 10_000, 500],
        velocity: [0; 3],
        facing: 0,
        elevation: 0,
        owner_object: -1,
    };
    let mut p = FlightProjectile::launch(1, &def, 0, None, &desc, 0, &mut |_| 0).unwrap();
    p.shape = Some(crate::engine_rng::EngineObject::new(77, pill));
    p.trail_counter = 1;
    p.trail_threshold = u16::MAX;
    sim.combat.flight.flights.push(Box::new(p));
    sim.update_projectile_flight(1);

    let mut records: Vec<_> = (sim.combat.flight.flights.iter())
        .map(|p| (p.index, p.definition.to_string()))
        .collect();
    records.sort();
    // 1 is the burst's, which is deleted after its group.
    assert_eq!(records, [(0, "pill".into()), (2, "flam".into())]);
}

#[test]
fn refresh_collision_objects_cached_scenery_merge_matches_full_sort() {
    use crate::Simulation;
    use crate::flight::CollisionList;
    use crate::projectiles::{CollisionObject, kind};

    let mut sim = Simulation::new(1);
    let mut w = crate::collide::tests::world((2_000, 2_000), (4_000, 4_000));
    w.monsters[0].cell_link = 250;
    let sc_obj = |obj: i32, x: i32| CollisionObject {
        object: obj,
        unit: None,
        monster_index: None,
        kind: kind::SCENERY,
        x,
        y: 2_000,
        z: 0,
        radius: 100,
        bottom: 0,
        top: 200,
        flag_2000: false,
    };
    for (i, (obj, link)) in [(100, 100u64), (101, 300), (102, 200)]
        .into_iter()
        .enumerate()
    {
        let mut o = crate::engine_rng::EngineObject::new(obj, FourCC::new(*b"scen"));
        o.kind = 1;
        w.scenery.push(crate::engine_rng::EngineScenery {
            marker: i,
            identifier: i as i16 + 1,
            first_draw: 0,
            object: o,
            position: (1_000 + i as i32 * 512, 2_000),
            facing: 0,
            cell_link: link,
            deleted: false,
            scenery_flags: 0,
            projectile: None,
        });
        sim.combat
            .flight
            .scenery
            .push(sc_obj(obj, 1_000 + i as i32 * 512));
    }
    sim.set_engine_world(w);

    let mut cached = CollisionList::default();
    sim.refresh_collision_objects(&mut cached);
    assert_eq!(cached.sorted, sim.collision_objects());

    sim.engine.monsters[0].cell_link = 500;
    sim.refresh_collision_objects(&mut cached);
    assert_eq!(cached.sorted, sim.collision_objects());

    sim.combat.flight.scenery.retain(|c| c.object != 101);
    sim.refresh_collision_objects(&mut cached);
    assert_eq!(cached.sorted, sim.collision_objects());

    let old_obj = sim.engine.monsters[0].object.index;
    sim.engine.monsters[0].object.index = 100;
    sim.engine.monsters[0].cell_link = 999;
    sim.refresh_collision_objects(&mut cached);
    assert_eq!(cached.sorted, sim.collision_objects());

    sim.engine.monsters[0].object.index = old_obj;
    sim.refresh_collision_objects(&mut cached);
    assert_eq!(cached.sorted, sim.collision_objects());
}

#[test]
fn renamed_unit_since_ignores_historical_renames_on_reused_identifier() {
    let mut w = crate::collide::tests::world((5_000, 6_000), (9_000, 9_000));
    w.monsters[0].identifier = 100;
    w.monsters[1].identifier = 200;
    w.rename_monster(0);
    w.rename_monster(0);
    w.monsters[0].identifier = 0;
    w.rename_monster(1);
    assert_eq!(w.monsters[1].identifier, i16::MIN);

    let before = w.renamed_monsters.len();
    assert_eq!(w.renamed_unit_since(before, 0x8000), 0x8000);

    w.rename_monster(1);
    assert_eq!(w.monsters[1].identifier, i16::MIN + 1);
    assert_eq!(w.renamed_unit_since(before, 0x8000), 0x8001);
}

#[test]
fn non_lethal_hit_on_zero_vitality_living_monster_keeps_unit_health_positive() {
    use crate::Simulation;
    use crate::engine_damage::DamageInfo;
    use mandrake_math::{Fixed16, Vec3Fixed};

    let mut sim = Simulation::new(1);
    let mut w = crate::collide::tests::world((10_000, 10_000), (20_000, 10_000));
    w.monsters[0].identifier = i16::MIN;
    w.monsters[0].mode = 15;
    w.monsters[0].object.vitality = -1;
    w.monsters[0].object.max_vitality = 0x100;
    let mut u = crate::entities::UnitEntity::spawn_archetype(
        0x8000,
        FourCC::new(*b"warr"),
        0,
        Vec3Fixed::new(Fixed16::ZERO, Fixed16::ZERO, Fixed16::ZERO),
    );
    u.health = Fixed16::from_i32(1);
    u.max_health = Fixed16::from_i32(0x100);
    let mut mv = crate::collide::tests::mover((10_000, 10_000), (0, 0));
    mv.monster_index = Some(0);
    u.engine = Some(mv);
    sim.units.insert(0x8000, u);
    sim.set_engine_world(w);

    let damage = mandrake_tag::projectile::DamageDefinition::from_bytes(&[0u8; 16]).unwrap();
    let info = DamageInfo::new(crate::statistics::UnitRef(-1), -1, 0);
    let mut actions = None;
    sim.record_engine_hit_result(
        (1, 1),
        &mut actions,
        super::detonate::EngineHitRecord {
            v: 0,
            unit: 0x8000,
            hp_before: -1,
            owner: 0,
            definition: FourCC::new(*b"test"),
            damage: &damage,
            info: &info,
            record: None,
        },
    )
    .unwrap();

    assert!(sim.units[&0x8000].health > Fixed16::ZERO);
    sim.lend_movers();
    assert!(sim.engine.movers[0].is_some());
    sim.return_movers();
}

#[test]
fn engine_catalog_flight_definition_overrides_combat_definitions() {
    use crate::Simulation;
    use crate::projectiles::{FlightDefinition, FlightProjectile, FlightTerrain, LaunchDescriptor};

    let tag = FourCC::new(*b"ovrd");
    let fallback_tag = FourCC::new(*b"flbk");
    let mut raw = vec![0u8; 256];
    raw[0x5a..0x5c].copy_from_slice(&64u16.to_be_bytes());
    let proj = mandrake_tag::ProjectileDefinition::from_bytes(tag, &raw).unwrap();
    let fallback_proj = mandrake_tag::ProjectileDefinition::from_bytes(fallback_tag, &raw).unwrap();

    let make_def = |t: FourCC, p: &mandrake_tag::ProjectileDefinition, gravity: i16, flags| {
        let physics = mandrake_tag::object::ObjectPhysics {
            gravity,
            terminal_velocity: -1000,
            ..Default::default()
        };
        let mut def =
            FlightDefinition::new(p, physics, mandrake_tag::SequenceWorldBounds::default());
        def.flags = flags;
        def.speed = 0x100;
        def.proj = Some(std::sync::Arc::new(p.clone()));
        def.tag = t;
        def
    };

    let engine_def = make_def(tag, &proj, -5, 2);
    let legacy_def = make_def(tag, &proj, -50, 0);
    let fallback_def = make_def(fallback_tag, &fallback_proj, -7, 0);

    let mut sim = Simulation::new(1);
    let mut w = crate::collide::tests::world((10_000, 20_000), (20_000, 20_000));
    w.monsters[0].identifier = 10057;
    w.monsters[1].identifier = 10058;
    w.catalog
        .flights
        .insert(tag, std::sync::Arc::new(engine_def.clone()));
    sim.set_engine_world(w);
    sim.combat.flight.terrain = Some(FlightTerrain::flat(64, 64, 0));
    sim.combat
        .definitions
        .flights
        .insert(tag, std::sync::Arc::new(legacy_def));
    sim.combat
        .definitions
        .flights
        .insert(fallback_tag, std::sync::Arc::new(fallback_def.clone()));

    let desc = LaunchDescriptor {
        flags: 0,
        position: [10_000, 10_000, 2000],
        velocity: [100, 0, 0],
        facing: 0,
        elevation: 0,
        owner_object: -1,
    };
    let mut p =
        FlightProjectile::launch(1, &engine_def, 0, Some(10057), &desc, 0, &mut |_| 0).unwrap();
    p.owner_monster = 1;
    p.target_monster = 0;
    p.homing_speed = 100;
    p.engine = true;
    sim.combat.flight.flights.push(Box::new(p));

    let mut fb = FlightProjectile::launch(2, &fallback_def, 0, None, &desc, 0, &mut |_| 0).unwrap();
    fb.index = 1;
    fb.engine = true;
    sim.combat.flight.flights.push(Box::new(fb));

    sim.update_projectile_flight(1);
    assert!(sim.engine_stop.is_none(), "{:?}", sim.engine_stop);
    assert_eq!(sim.combat.flight.flights[0].object.vz, -5);
    assert_eq!(sim.combat.flight.flights[1].object.vz, -7);

    sim.update_projectile_flight(7);
    assert!(sim.engine_stop.is_none(), "{:?}", sim.engine_stop);
    assert_eq!(sim.combat.flight.flights[0].object.vz, -10);
    assert!(sim.combat.flight.flights[0].object.vy > 0);
    assert_eq!(sim.combat.flight.flights[1].object.vz, -14);
}

#[test]
fn in_engine_stage_syncs_dormant_scenery_cells_and_prunes_deleted_units() {
    let mut sim = crate::Simulation::new(1);
    let mut w = crate::collide::tests::world((10_000, 20_000), (20_000, 20_000));
    w.monsters[0].identifier = 1001;
    w.monsters[1].identifier = 1002;
    sim.set_engine_world(w);
    for &(id, pos) in &[(1001u32, (10_000, 20_000)), (1002u32, (20_000, 20_000))] {
        sim.units.insert(
            id,
            crate::UnitEntity::new(
                id,
                FourCC::new(*b"test"),
                0,
                mandrake_math::Vec3Fixed::new(
                    mandrake_math::Fixed16::from_i32(pos.0 >> 9),
                    mandrake_math::Fixed16::ZERO,
                    mandrake_math::Fixed16::from_i32(pos.1 >> 9),
                ),
                mandrake_math::Fixed16::from_i32(10),
                mandrake_math::Fixed16::from_i32(10),
            ),
        );
    }
    let mut dorm_obj = crate::engine_rng::EngineObject::new(500, FourCC::new(*b"test"));
    dorm_obj.identifier = 500;
    sim.combat.flight.dormant.push(super::DormantObject {
        definition: FourCC::new(*b"proj"),
        object: dorm_obj,
        position: [10_000, 20_000, 0],
        facing: 0,
        record_36: 0,
        flags_3d: 0,
        elevation: 0,
        cell_link: 1,
    });
    sim.combat
        .flight
        .scenery
        .push(crate::projectiles::CollisionObject {
            object: 600,
            unit: None,
            monster_index: None,
            kind: 1,
            x: 100,
            y: 200,
            z: 300,
            radius: 32,
            bottom: 0,
            top: 64,
            flag_2000: false,
        });
    sim.combat
        .flight
        .scenery
        .push(crate::projectiles::CollisionObject {
            object: 601,
            unit: None,
            monster_index: None,
            kind: 1,
            x: 10,
            y: 20,
            z: 30,
            radius: 32,
            bottom: 0,
            top: 64,
            flag_2000: false,
        });

    let mut actions = None;
    sim.in_engine_stage(5, &mut actions, 0, |h, _| {
        assert_eq!(h.world.dormant_objects.len(), 1);
        assert!(h.world.solid_elsewhere.is_empty());
        h.world.dormant_objects.clear();
        h.world.scenery_taken.push(600);
        h.world.scenery_moved.push((601, 111, 222, 333));
        h.world.cells_changed = true;
        h.monster = 1;
        h.delete_monster()
    })
    .unwrap();

    assert!(sim.combat.flight.dormant.is_empty());
    assert!(sim.combat.flight.scenery.iter().all(|c| c.object != 600));
    let moved = sim
        .combat
        .flight
        .scenery
        .iter()
        .find(|c| c.object == 601)
        .unwrap();
    assert_eq!((moved.x, moved.y, moved.z), (111, 222, 333));
    assert!(!sim.engine.cells_changed);
    assert!(sim.engine_terrain.is_some());
    assert!(sim.units.contains_key(&1001));
    assert!(!sim.units.contains_key(&1002));
}

#[test]
fn single_target_detonation_on_projectile_object_accelerates_or_completes_cleanly() {
    use crate::projectiles::kind;

    let mut sim = crate::Simulation::new(1);
    let mut w = crate::collide::tests::world((10_000, 10_000), (20_000, 20_000));
    w.formation_globals.gameplay_version = 0x726;

    let coll = FourCC::new(*b"col0");
    let attacker_tag = FourCC::new(*b"attp");
    let victim_tag = FourCC::new(*b"vicp");
    let obje_tag = FourCC::new(*b"obje");

    w.collections.insert(
        coll,
        vec![mandrake_tag::SequenceHeader {
            flags: 0,
            number_of_views: 1,
            frames_per_view: 1,
            ticks_per_frame: 1,
            key_frame: 0,
            loop_frame: 0,
            field_24: 0,
            field_26: 0,
            world_bounds: mandrake_tag::SequenceWorldBounds {
                half_width: 0x80,
                top: 0x100,
                bottom: 0,
            },
        }],
    );

    let mut attacker_raw = vec![0u8; 256];
    for off in [0x10, 0x14, 0x3c, 0x40, 0x5c, 0x60, 0x7c, 0x80, 0x90] {
        attacker_raw[off..off + 4].fill(0xff);
    }
    attacker_raw[0x04..0x08].copy_from_slice(&coll.0);
    attacker_raw[0x0a..0x0c].copy_from_slice(&(-1i16).to_be_bytes());
    attacker_raw[0x0c..0x0e].copy_from_slice(&(-1i16).to_be_bytes());
    attacker_raw[0x68..0x6a].copy_from_slice(&0i16.to_be_bytes());
    attacker_raw[0x6a..0x6c].copy_from_slice(&0u16.to_be_bytes());
    attacker_raw[0x6c..0x6e].copy_from_slice(&0x40i16.to_be_bytes());
    attacker_raw[0x6e..0x70].copy_from_slice(&0i16.to_be_bytes());
    attacker_raw[0x76..0x78].copy_from_slice(&0x1000i16.to_be_bytes());
    let attacker_def =
        mandrake_tag::ProjectileDefinition::from_bytes(attacker_tag, &attacker_raw).unwrap();
    let attacker_flight = crate::projectiles::FlightDefinition::new(
        &attacker_def,
        mandrake_tag::object::ObjectPhysics::default(),
        mandrake_tag::SequenceWorldBounds::default(),
    );
    w.catalog.insert_projectile(attacker_tag, attacker_def);
    w.catalog
        .flights
        .insert(attacker_tag, std::sync::Arc::new(attacker_flight.clone()));

    let mut victim_raw = vec![0u8; 256];
    for off in [0x10, 0x14, 0x3c, 0x40, 0x5c, 0x60, 0x7c, 0x80, 0x90] {
        victim_raw[off..off + 4].fill(0xff);
    }
    victim_raw[0x04..0x08].copy_from_slice(&coll.0);
    victim_raw[0x0a..0x0c].copy_from_slice(&(-1i16).to_be_bytes());
    victim_raw[0x0c..0x0e].copy_from_slice(&(-1i16).to_be_bytes());
    victim_raw[0x1c..0x20].copy_from_slice(&obje_tag.0);
    victim_raw[0x20..0x22].copy_from_slice(&0x0100i16.to_be_bytes());
    victim_raw[0x50..0x52].copy_from_slice(&30i16.to_be_bytes());
    victim_raw[0x68..0x6a].copy_from_slice(&(-1i16).to_be_bytes());
    let victim_def =
        mandrake_tag::ProjectileDefinition::from_bytes(victim_tag, &victim_raw).unwrap();
    let victim_flight = crate::projectiles::FlightDefinition::new(
        &victim_def,
        mandrake_tag::object::ObjectPhysics::default(),
        mandrake_tag::SequenceWorldBounds::default(),
    );
    w.catalog.insert_projectile(victim_tag, victim_def);
    w.catalog
        .flights
        .insert(victim_tag, std::sync::Arc::new(victim_flight.clone()));

    let mut obje_raw = vec![0u8; 64];
    obje_raw[0x08..0x0a].copy_from_slice(&0x100i16.to_be_bytes());
    obje_raw[0x0c..0x0e].copy_from_slice(&0x0100u16.to_be_bytes());
    w.catalog.objects.insert(
        obje_tag,
        mandrake_tag::object::ObjectDefinition::from_bytes(obje_tag, &obje_raw).unwrap(),
    );
    sim.set_engine_world(w);

    let make_flight = |id: u32,
                       index: i32,
                       def: &crate::projectiles::FlightDefinition,
                       obj_index: i32,
                       pos: [i32; 3]| {
        let desc = crate::projectiles::LaunchDescriptor {
            flags: 0,
            position: pos,
            velocity: [0, 0, 0],
            facing: 0,
            elevation: 0,
            owner_object: -1,
        };
        let mut f =
            crate::projectiles::FlightProjectile::launch(id, def, 0, None, &desc, 0, &mut |_| 0)
                .unwrap();
        f.index = index;
        f.engine = true;
        let mut shape = crate::engine_rng::EngineObject::new(obj_index, coll);
        shape.kind = crate::projectiles::kind::PROJECTILE;
        shape.vitality = 0x100;
        shape.max_vitality = 0x100;
        f.shape = Some(shape);
        f
    };

    let target = make_flight(1, 0, &victim_flight, 300, [10_512, 10_000, 100]);
    sim.combat.flight.flights.push(Box::new(target));

    let mut hitter = make_flight(2, 1, &attacker_flight, 301, [10_000, 10_000, 100]);
    let keep = sim
        .detonate_record_hit(
            &mut hitter,
            false,
            true,
            None,
            Some((kind::PROJECTILE, 300)),
            1,
        )
        .unwrap();
    assert!(!keep);
    assert!(sim.combat.flight.flights[0].object.vx > 0);

    let mut dorm_obj = crate::engine_rng::EngineObject::new(302, coll);
    dorm_obj.kind = 4;
    dorm_obj.vitality = 0x100;
    dorm_obj.max_vitality = 0x100;
    sim.combat.flight.dormant.push(super::DormantObject {
        definition: victim_tag,
        object: dorm_obj,
        position: [10_512, 10_000, 100],
        facing: 0,
        record_36: 0,
        flags_3d: 0,
        elevation: 0,
        cell_link: 5,
    });
    let mut stale_hitter = make_flight(3, 2, &attacker_flight, 303, [10_000, 10_000, 100]);
    sim.detonate_record_hit(
        &mut stale_hitter,
        false,
        true,
        None,
        Some((kind::PROJECTILE, 302)),
        2,
    )
    .unwrap();
    assert!(sim.combat.flight.dormant.is_empty());

    let mut gone_hitter = make_flight(4, 3, &attacker_flight, 304, [10_000, 10_000, 100]);
    sim.detonate_record_hit(
        &mut gone_hitter,
        false,
        true,
        None,
        Some((kind::PROJECTILE, 999)),
        3,
    )
    .unwrap();

    let mut missing_target = make_flight(5, 4, &attacker_flight, 305, [10_000, 10_000, 100]);
    sim.detonate_record_hit(&mut missing_target, false, true, None, None, 4)
        .unwrap();
}

#[test]
fn replace_record_reserves_index_across_creation_detonation() {
    let mut sim = crate::Simulation::new(1);
    let mut w = crate::engine_rng::EngineWorld::default();
    w.cells.width = 64;
    w.cells.height = 64;

    let coll = FourCC::new(*b"coll");
    let obje_tag = FourCC::new(*b"obje");
    let old_tag = FourCC::new(*b"pold");
    let mid_tag = FourCC::new(*b"pmid");
    let child_tag = FourCC::new(*b"pchd");
    let group_tag = FourCC::new(*b"gdet");

    let mut obje_raw = vec![0u8; 64];
    obje_raw[0x08..0x0a].copy_from_slice(&0x100i16.to_be_bytes());
    obje_raw[0x0c..0x0e].copy_from_slice(&0x0100u16.to_be_bytes());
    w.catalog.objects.insert(
        obje_tag,
        mandrake_tag::object::ObjectDefinition::from_bytes(obje_tag, &obje_raw).unwrap(),
    );

    let make_proj_raw = |flags: u32, next_5c: Option<FourCC>, det_group: Option<FourCC>| {
        let mut raw = vec![0u8; 256];
        for off in [0x10, 0x14, 0x3c, 0x40, 0x5c, 0x60, 0x7c, 0x80, 0x90] {
            raw[off..off + 4].fill(0xff);
        }
        raw[0x00..0x04].copy_from_slice(&flags.to_be_bytes());
        raw[0x04..0x08].copy_from_slice(&coll.0);
        raw[0x08..0x0a].copy_from_slice(&(-1i16).to_be_bytes());
        raw[0x0a..0x0c].copy_from_slice(&(-1i16).to_be_bytes());
        raw[0x0c..0x0e].copy_from_slice(&(-1i16).to_be_bytes());
        if let Some(g) = det_group {
            raw[0x10..0x14].copy_from_slice(&g.0);
        }
        raw[0x1c..0x20].copy_from_slice(&obje_tag.0);
        raw[0x20..0x22].copy_from_slice(&0x0100i16.to_be_bytes());
        raw[0x50..0x52].copy_from_slice(&30i16.to_be_bytes());
        if let Some(n) = next_5c {
            raw[0x5c..0x60].copy_from_slice(&n.0);
        }
        raw[0x68..0x6a].copy_from_slice(&(-1i16).to_be_bytes());
        raw
    };

    let insert_proj = |w: &mut crate::engine_rng::EngineWorld, tag: FourCC, raw: &[u8]| {
        let def = mandrake_tag::ProjectileDefinition::from_bytes(tag, raw).unwrap();
        let flight = crate::projectiles::FlightDefinition::new(
            &def,
            mandrake_tag::object::ObjectPhysics::default(),
            mandrake_tag::SequenceWorldBounds::default(),
        );
        w.catalog.insert_projectile(tag, def);
        w.catalog
            .flights
            .insert(tag, std::sync::Arc::new(flight.clone()));
        flight
    };

    let old_flight = insert_proj(&mut w, old_tag, &make_proj_raw(0, Some(mid_tag), None));
    insert_proj(
        &mut w,
        mid_tag,
        &make_proj_raw(0x8000_0000, None, Some(group_tag)),
    );
    insert_proj(&mut w, child_tag, &make_proj_raw(0, None, None));

    let mut grp_raw = vec![0u8; mandrake_tag::projectile::PROJECTILE_GROUP_DEFINITION_SIZE];
    grp_raw[0x04..0x06].copy_from_slice(&1i16.to_be_bytes());
    grp_raw[0x08..0x14].fill(0xff);
    grp_raw[0x20..0x24].copy_from_slice(&child_tag.0);
    grp_raw[0x28..0x2a].copy_from_slice(&1i16.to_be_bytes());
    grp_raw[0x34..0x36].copy_from_slice(&0xffffu16.to_be_bytes());
    grp_raw[0x38..0x3c].fill(0xff);
    let grp = mandrake_tag::ProjectileGroupDefinition::from_bytes(group_tag, &grp_raw).unwrap();
    w.catalog.groups.insert(group_tag, grp);

    sim.set_engine_world(w);

    let desc = crate::projectiles::LaunchDescriptor {
        flags: 0,
        position: [10_000, 10_000, 100],
        velocity: [0, 0, 0],
        facing: 0,
        elevation: 0,
        owner_object: -1,
    };
    let mut replaced = crate::projectiles::FlightProjectile::launch(
        99,
        &old_flight,
        0,
        None,
        &desc,
        0,
        &mut |_| 0,
    )
    .unwrap();
    replaced.index = 0;
    replaced.engine = true;
    let mut shape = crate::engine_rng::EngineObject::new(300, coll);
    shape.kind = crate::projectiles::kind::PROJECTILE;
    replaced.shape = Some(shape);

    sim.replace_record(&replaced, 1).unwrap();

    assert!(sim.engine.reserved_records.is_empty());
    assert_eq!(sim.combat.flight.flights.len(), 1);
    assert_eq!(sim.combat.flight.flights[0].definition, child_tag);
    assert_ne!(sim.combat.flight.flights[0].index, replaced.index);
}

#[test]
fn replace_record_keeps_replaced_object_in_explosion_scan() {
    let mut sim = crate::Simulation::new(1);
    let mut w = crate::engine_rng::EngineWorld::default();
    w.cells.width = 64;
    w.cells.height = 64;
    w.mesh_cells = (64, 64);

    let coll = FourCC::new(*b"coll");
    let obje_tag = FourCC::new(*b"obje");
    let old_tag = FourCC::new(*b"pold");
    let mid_tag = FourCC::new(*b"pmid");

    let mut obje_raw = vec![0u8; 64];
    obje_raw[0x08..0x0a].copy_from_slice(&0x100i16.to_be_bytes());
    obje_raw[0x0c..0x0e].copy_from_slice(&0x0100u16.to_be_bytes());
    w.catalog.objects.insert(
        obje_tag,
        mandrake_tag::object::ObjectDefinition::from_bytes(obje_tag, &obje_raw).unwrap(),
    );

    let make_proj_raw = |flags: u32, next_5c: Option<FourCC>, delayed_explosion: bool| {
        let mut raw = vec![0u8; 256];
        for off in [0x10, 0x14, 0x3c, 0x40, 0x5c, 0x60, 0x7c, 0x80, 0x90] {
            raw[off..off + 4].fill(0xff);
        }
        raw[0x00..0x04].copy_from_slice(&flags.to_be_bytes());
        raw[0x04..0x08].copy_from_slice(&coll.0);
        raw[0x08..0x0a].copy_from_slice(&(-1i16).to_be_bytes());
        raw[0x0a..0x0c].copy_from_slice(&(-1i16).to_be_bytes());
        raw[0x0c..0x0e].copy_from_slice(&(-1i16).to_be_bytes());
        raw[0x1c..0x20].copy_from_slice(&obje_tag.0);
        raw[0x20..0x22].copy_from_slice(&0x0100i16.to_be_bytes());
        raw[0x50..0x52].copy_from_slice(&30i16.to_be_bytes());
        if let Some(n) = next_5c {
            raw[0x5c..0x60].copy_from_slice(&n.0);
        }
        if delayed_explosion {
            raw[0x68..0x6a].copy_from_slice(&1i16.to_be_bytes());
            raw[0x6a..0x6c].copy_from_slice(
                &mandrake_tag::projectile::DAMAGE_FLAG_DELAYED_EXPLOSION.to_be_bytes(),
            );
            raw[0x6c..0x6e].copy_from_slice(&10i16.to_be_bytes());
            raw[0x70..0x72].copy_from_slice(&0x400i16.to_be_bytes());
            raw[0x74..0x76].copy_from_slice(&0xc3i16.to_be_bytes());
            raw[0x76..0x78].copy_from_slice(&0x100i16.to_be_bytes());
        } else {
            raw[0x68..0x6a].copy_from_slice(&(-1i16).to_be_bytes());
        }
        raw
    };

    let insert_proj = |w: &mut crate::engine_rng::EngineWorld, tag: FourCC, raw: &[u8]| {
        let def = mandrake_tag::ProjectileDefinition::from_bytes(tag, raw).unwrap();
        let flight = crate::projectiles::FlightDefinition::new(
            &def,
            mandrake_tag::object::ObjectPhysics::default(),
            mandrake_tag::SequenceWorldBounds::default(),
        );
        w.catalog.insert_projectile(tag, def);
        w.catalog
            .flights
            .insert(tag, std::sync::Arc::new(flight.clone()));
        flight
    };

    let old_flight = insert_proj(&mut w, old_tag, &make_proj_raw(0, Some(mid_tag), false));
    insert_proj(&mut w, mid_tag, &make_proj_raw(0x8000_0000, None, true));

    sim.set_engine_world(w);

    let desc = crate::projectiles::LaunchDescriptor {
        flags: 0,
        position: [10_000, 10_000, 100],
        velocity: [0, 0, 0],
        facing: 0,
        elevation: 0,
        owner_object: -1,
    };
    let mut replaced = crate::projectiles::FlightProjectile::launch(
        99,
        &old_flight,
        0,
        None,
        &desc,
        0,
        &mut |_| 0,
    )
    .unwrap();
    replaced.index = 0;
    replaced.engine = true;
    let mut shape = crate::engine_rng::EngineObject::new(300, coll);
    shape.identifier = 42;
    shape.kind = crate::projectiles::kind::PROJECTILE;
    shape.flags = 0x110;
    replaced.shape = Some(shape);

    sim.replace_record(&replaced, 1).unwrap();

    assert!(sim.combat.flight.detonating_records.is_empty());
    assert_eq!(sim.combat.explosions.len(), 1);
    assert!(
        sim.combat.explosions[0]
            .victims
            .iter()
            .any(|v| v.index == 300 && v.identifier == 42),
        "replaced projectile object must remain visible to explosions created during replacement"
    );
}

#[test]
fn resolve_detonation_hit_finds_non_collidable_monster_and_scenery() {
    let mut sim = crate::Simulation::new(1);
    let mut w = crate::engine_rng::EngineWorld::default();
    let coll = FourCC::new(*b"coll");

    let mut monster_obj = crate::engine_rng::EngineObject::new(50, coll);
    monster_obj.kind = crate::projectiles::kind::MONSTER;
    monster_obj.flags = 0;
    w.monsters.push(crate::engine_rng::EngineMonster {
        index: 0,
        identifier: 7,
        first_draw: 0,
        definition: 0,
        object: monster_obj,
        mode: 0,
        anim_state: 0,
        speed: 0,
        position: (10_000, 10_000),
        flags: 0,
        flags_8: 0,
        neighbours: 0,
        impassable: 0,
        ambient: None,
        unmodelled: None,
        mirrored: false,
        team: 0,
        owner: 0,
        facing: 0,
        formation: Default::default(),
        cell_link: 0,
        flying_height: 0,
    });

    let mut scenery_obj = crate::engine_rng::EngineObject::new(60, coll);
    scenery_obj.kind = crate::projectiles::kind::SCENERY;
    w.scenery.push(crate::engine_rng::EngineScenery {
        marker: 0,
        identifier: 1,
        first_draw: 0,
        object: scenery_obj,
        position: (11_000, 11_000),
        facing: 0,
        scenery_flags: 0,
        projectile: None,
        cell_link: 1,
        deleted: false,
    });
    sim.engine = w;

    let empty = super::CollisionList::default();
    assert_eq!(
        sim.resolve_detonation_hit(&empty, Some(crate::projectiles::DetonationHit::Object(50))),
        (true, Some(7), None)
    );
    assert_eq!(
        sim.resolve_detonation_hit(&empty, Some(crate::projectiles::DetonationHit::Object(60))),
        (true, None, Some((crate::projectiles::kind::SCENERY, 60)))
    );
    assert_eq!(
        sim.resolve_detonation_hit(&empty, Some(crate::projectiles::DetonationHit::Object(999)),),
        (false, None, None)
    );
}

#[test]
fn detonate_on_object_group_uses_hit_scenery_midpoint_and_shading() {
    let mut sim = crate::Simulation::new(1);
    let mut w = crate::engine_rng::EngineWorld::default();
    w.cells.width = 64;
    w.cells.height = 64;

    let coll = FourCC::new(*b"coll");
    let obje_tag = FourCC::new(*b"obje");
    let hitter_tag = FourCC::new(*b"phit");
    let child_tag = FourCC::new(*b"pchd");
    let group_tag = FourCC::new(*b"gimp");

    let mut obje_raw = vec![0u8; 64];
    obje_raw[0x08..0x0a].copy_from_slice(&0x100i16.to_be_bytes());
    obje_raw[0x0c..0x0e].copy_from_slice(&0x0100u16.to_be_bytes());
    w.catalog.objects.insert(
        obje_tag,
        mandrake_tag::object::ObjectDefinition::from_bytes(obje_tag, &obje_raw).unwrap(),
    );

    let make_proj_raw = |flags: u32| {
        let mut raw = vec![0u8; 256];
        for off in [0x10, 0x14, 0x3c, 0x40, 0x5c, 0x60, 0x7c, 0x80, 0x90] {
            raw[off..off + 4].fill(0xff);
        }
        raw[0x00..0x04].copy_from_slice(&flags.to_be_bytes());
        raw[0x04..0x08].copy_from_slice(&coll.0);
        raw[0x08..0x0a].copy_from_slice(&(-1i16).to_be_bytes());
        raw[0x0a..0x0c].copy_from_slice(&(-1i16).to_be_bytes());
        raw[0x0c..0x0e].copy_from_slice(&(-1i16).to_be_bytes());
        raw[0x1c..0x20].copy_from_slice(&obje_tag.0);
        raw[0x20..0x22].copy_from_slice(&0x0100i16.to_be_bytes());
        raw[0x50..0x52].copy_from_slice(&30i16.to_be_bytes());
        raw[0x68..0x6a].copy_from_slice(&(-1i16).to_be_bytes());
        raw
    };

    let insert_proj = |w: &mut crate::engine_rng::EngineWorld, tag: FourCC, raw: &[u8]| {
        let def = mandrake_tag::ProjectileDefinition::from_bytes(tag, raw).unwrap();
        let flight = crate::projectiles::FlightDefinition::new(
            &def,
            mandrake_tag::object::ObjectPhysics::default(),
            mandrake_tag::SequenceWorldBounds::default(),
        );
        w.catalog.insert_projectile(tag, def);
        w.catalog
            .flights
            .insert(tag, std::sync::Arc::new(flight.clone()));
        flight
    };

    let hitter_flight = insert_proj(&mut w, hitter_tag, &make_proj_raw(0));
    insert_proj(&mut w, child_tag, &make_proj_raw(1));

    let mut grp_raw = vec![0u8; mandrake_tag::projectile::PROJECTILE_GROUP_DEFINITION_SIZE];
    grp_raw[0x04..0x06].copy_from_slice(&1i16.to_be_bytes());
    grp_raw[0x08..0x14].fill(0xff);
    grp_raw[0x20..0x24].copy_from_slice(&child_tag.0);
    grp_raw[0x28..0x2a].copy_from_slice(&1i16.to_be_bytes());
    grp_raw[0x34..0x36].copy_from_slice(&0xffffu16.to_be_bytes());
    grp_raw[0x38..0x3c].fill(0xff);
    w.catalog.groups.insert(
        group_tag,
        mandrake_tag::ProjectileGroupDefinition::from_bytes(group_tag, &grp_raw).unwrap(),
    );

    let header = mandrake_tag::SequenceHeader {
        flags: 0,
        number_of_views: 1,
        frames_per_view: 1,
        ticks_per_frame: 1,
        key_frame: 0,
        loop_frame: 0,
        field_24: 0,
        field_26: 0,
        world_bounds: mandrake_tag::SequenceWorldBounds {
            half_width: 64,
            bottom: -40,
            top: 120,
        },
    };
    w.collections.insert(coll, vec![header]);

    let mut scenery_obj = crate::engine_rng::EngineObject::new(60, coll);
    scenery_obj.kind = crate::projectiles::kind::SCENERY;
    scenery_obj.sequence = 0;
    scenery_obj.scale = 0x100;
    scenery_obj.z = 200;
    scenery_obj.permutation = 5;
    w.scenery.push(crate::engine_rng::EngineScenery {
        marker: 0,
        identifier: 1,
        first_draw: 0,
        object: scenery_obj,
        position: (12_000, 14_000),
        facing: 0,
        scenery_flags: 0,
        projectile: None,
        cell_link: 1,
        deleted: false,
    });
    sim.engine = w;

    let desc = crate::projectiles::LaunchDescriptor {
        flags: 0,
        position: [10_000, 10_000, 100],
        velocity: [0, 0, 0],
        facing: 0,
        elevation: 0,
        owner_object: -1,
    };
    let mut hitter = crate::projectiles::FlightProjectile::launch(
        1,
        &hitter_flight,
        0,
        None,
        &desc,
        0,
        &mut |_| 0,
    )
    .unwrap();
    hitter.index = 0;
    hitter.engine = true;
    let mut shape = crate::engine_rng::EngineObject::new(300, coll);
    shape.kind = crate::projectiles::kind::PROJECTILE;
    shape.permutation = 1;
    hitter.shape = Some(shape);

    let proj = super::DetonateProjectile {
        flags: 0,
        raw_damage_flags: 0,
        collection: Some(coll),
        stain_sequence: -1,
        damage: mandrake_tag::projectile::DamageDefinition::from_bytes(&[0u8; 20]).unwrap(),
        detonation_group: None,
        group_scale: 0x100,
        impact_frequency: 0,
    };

    sim.detonate_on_object_group(&mut hitter, proj, 60, Some(Some(group_tag)), true, 1)
        .unwrap();
    assert_eq!(sim.combat.flight.flights.len(), 1);
    let child = &sim.combat.flight.flights[0];
    let expected_live = crate::projectile_groups::line_segment_to_vector(
        [10_000, 10_000, 100],
        [12_000, 14_000, 240],
        0x100,
    );
    assert_eq!(
        [child.object.vx, child.object.vy, child.object.vz],
        expected_live
    );
    assert_eq!(child.shape.as_ref().unwrap().permutation, 5);

    sim.combat.flight.flights.clear();
    sim.engine.scenery[0].deleted = true;
    sim.detonate_on_object_group(&mut hitter, proj, 60, Some(Some(group_tag)), true, 2)
        .unwrap();
    assert_eq!(sim.combat.flight.flights.len(), 1);
    let child = &sim.combat.flight.flights[0];
    let expected_dead =
        crate::projectile_groups::line_segment_to_vector([10_000, 10_000, 100], [0, 0, 0], 0x100);
    assert_eq!(
        [child.object.vx, child.object.vy, child.object.vz],
        expected_dead
    );
    assert_eq!(child.shape.as_ref().unwrap().permutation, 0);
}

#[test]
fn collision_list_dirty_tracking_matches_forced_per_projectile_refresh() {
    use crate::Simulation;
    use crate::projectiles::{
        CollisionObject, FlightDefinition, FlightProjectile, FlightTerrain, LaunchDescriptor, kind,
    };

    let build_sim = |force_refresh: bool| -> Simulation {
        let mut sim = Simulation::new(0x1234_5678);
        sim.collision_cache.force_refresh_each_record = force_refresh;
        let mut w = crate::collide::tests::world((10_000, 10_000), (11_024, 10_512));
        w.cells.width = 64;
        w.cells.height = 64;
        w.monsters[0].identifier = 101;
        w.monsters[0].object.flags |= 0x400;
        w.monsters[0].cell_link = 400;
        w.monsters[1].identifier = 102;
        w.monsters[1].object.flags |= 0x400;
        w.monsters[1].cell_link = 150;

        let coll = FourCC::new(*b"coll");
        let bounds = mandrake_tag::SequenceWorldBounds {
            half_width: 48,
            bottom: 0,
            top: 96,
        };
        w.collections.insert(
            coll,
            vec![mandrake_tag::SequenceHeader {
                flags: 0,
                number_of_views: 1,
                frames_per_view: 1,
                ticks_per_frame: 1,
                key_frame: 0,
                loop_frame: 0,
                field_24: 0,
                field_26: 0,
                world_bounds: bounds,
            }],
        );
        w.monsters[0].object.collection = coll;
        w.monsters[0].object.sequence = 0;
        w.monsters[0].object.scale = 0x100;
        w.monsters[1].object.collection = coll;
        w.monsters[1].object.sequence = 0;
        w.monsters[1].object.scale = 0x100;

        let insert_obje = |w: &mut crate::engine_rng::EngineWorld,
                           tag: FourCC,
                           flags: u16,
                           gravity: i16,
                           elasticity: i16| {
            let mut raw = vec![0u8; 64];
            raw[0x00..0x02].copy_from_slice(&flags.to_be_bytes());
            raw[0x02..0x04].copy_from_slice(&gravity.to_be_bytes());
            raw[0x04..0x06].copy_from_slice(&elasticity.to_be_bytes());
            raw[0x06..0x08].copy_from_slice(&(-512i16).to_be_bytes());
            raw[0x08..0x0a].copy_from_slice(&0x100u16.to_be_bytes());
            raw[0x0c..0x0e].copy_from_slice(&0x100u16.to_be_bytes());
            let def = mandrake_tag::object::ObjectDefinition::from_bytes(tag, &raw).unwrap();
            let phys = mandrake_tag::object::ObjectPhysics::from_bytes(&raw).unwrap();
            w.catalog.objects.insert(tag, def);
            phys
        };

        let obje_non_solid = FourCC::new(*b"obns");
        let obje_solid = FourCC::new(*b"obsl");
        let phys_non_solid = insert_obje(&mut w, obje_non_solid, 0, -10, 0x90);
        let phys_solid = insert_obje(&mut w, obje_solid, 0x0400, -14, 0x10);

        let insert_proj = |w: &mut crate::engine_rng::EngineWorld,
                           tag: FourCC,
                           flags: u32,
                           obje: FourCC,
                           phys: mandrake_tag::object::ObjectPhysics,
                           det_group: Option<FourCC>,
                           trail: Option<FourCC>,
                           collision_chance: u16,
                           lifetime: i16| {
            let mut raw = vec![0u8; 256];
            for off in [0x10, 0x14, 0x3c, 0x40, 0x5c, 0x60, 0x7c, 0x80, 0x90] {
                raw[off..off + 4].fill(0xff);
            }
            raw[0x00..0x04].copy_from_slice(&flags.to_be_bytes());
            raw[0x04..0x08].copy_from_slice(&coll.0);
            raw[0x08..0x0a].copy_from_slice(&0i16.to_be_bytes());
            raw[0x0a..0x0c].copy_from_slice(&(-1i16).to_be_bytes());
            raw[0x0c..0x0e].copy_from_slice(&(-1i16).to_be_bytes());
            if let Some(g) = det_group {
                raw[0x10..0x14].copy_from_slice(&g.0);
            }
            if let Some(tr) = trail {
                raw[0x14..0x18].copy_from_slice(&tr.0);
                raw[0x18..0x1a].copy_from_slice(&0i16.to_be_bytes());
                raw[0x1a..0x1c].copy_from_slice(&2i16.to_be_bytes());
                raw[0x54..0x56].copy_from_slice(&(-1i16).to_be_bytes());
            }
            raw[0x1c..0x20].copy_from_slice(&obje.0);
            raw[0x20..0x22].copy_from_slice(&0x0100i16.to_be_bytes());
            raw[0x24..0x26].copy_from_slice(&12i16.to_be_bytes());
            raw[0x2c..0x2e].copy_from_slice(&collision_chance.to_be_bytes());
            raw[0x30..0x32].copy_from_slice(&0x0100i16.to_be_bytes());
            raw[0x50..0x52].copy_from_slice(&lifetime.to_be_bytes());
            raw[0x68..0x6a].copy_from_slice(&(-1i16).to_be_bytes());
            let def = mandrake_tag::ProjectileDefinition::from_bytes(tag, &raw).unwrap();
            let flight = FlightDefinition::new(&def, phys, bounds);
            w.catalog.insert_projectile(tag, def);
            w.catalog
                .flights
                .insert(tag, std::sync::Arc::new(flight.clone()));
            flight
        };

        let spark_tag = FourCC::new(*b"sprk");
        let solid_tag = FourCC::new(*b"sldp");
        let shell_tag = FourCC::new(*b"shll");
        let burst_tag = FourCC::new(*b"brst");
        let trail_tag = FourCC::new(*b"trlp");
        let burst_trail_tag = FourCC::new(*b"btrl");
        let group_tag = FourCC::new(*b"gshl");

        let spark_flight = insert_proj(
            &mut w,
            spark_tag,
            0,
            obje_non_solid,
            phys_non_solid,
            None,
            None,
            0x3000,
            16,
        );
        let solid_flight = insert_proj(
            &mut w, solid_tag, 0x100, obje_solid, phys_solid, None, None, 0, 30,
        );
        let shell_flight = insert_proj(
            &mut w,
            shell_tag,
            0x20,
            obje_non_solid,
            phys_non_solid,
            Some(group_tag),
            None,
            0xffff,
            4,
        );
        insert_proj(
            &mut w,
            burst_tag,
            0x8000_0000,
            obje_non_solid,
            phys_non_solid,
            Some(group_tag),
            None,
            0,
            4,
        );
        let trail_flight = insert_proj(
            &mut w,
            trail_tag,
            0,
            obje_non_solid,
            phys_non_solid,
            None,
            Some(solid_tag),
            0,
            12,
        );
        let burst_trail_flight = insert_proj(
            &mut w,
            burst_trail_tag,
            0,
            obje_non_solid,
            phys_non_solid,
            None,
            Some(burst_tag),
            0,
            12,
        );

        let mut grp_raw = vec![0u8; mandrake_tag::projectile::PROJECTILE_GROUP_DEFINITION_SIZE];
        grp_raw[0x04..0x06].copy_from_slice(&2i16.to_be_bytes());
        grp_raw[0x08..0x14].fill(0xff);
        for (part, (ptag, count)) in [(solid_tag, 2i16), (spark_tag, 6i16)]
            .into_iter()
            .enumerate()
        {
            let at = 0x20 + 0x20 * part;
            grp_raw[at..at + 4].copy_from_slice(&ptag.0);
            grp_raw[at + 0x08..at + 0x0a].copy_from_slice(&count.to_be_bytes());
            grp_raw[at + 0x14..at + 0x16].copy_from_slice(&0xffffu16.to_be_bytes());
            grp_raw[at + 0x18..at + 0x1c].fill(0xff);
        }
        w.catalog.groups.insert(
            group_tag,
            mandrake_tag::ProjectileGroupDefinition::from_bytes(group_tag, &grp_raw).unwrap(),
        );

        for (i, (obj_idx, link, pos)) in [
            (200, 350u64, (9_800, 10_000)),
            (201, 120u64, (10_300, 10_100)),
            (202, 510u64, (10_700, 10_300)),
        ]
        .into_iter()
        .enumerate()
        {
            let mut o = crate::engine_rng::EngineObject::new(obj_idx, coll);
            o.kind = kind::SCENERY;
            o.flags = 0x400;
            o.sequence = 0;
            o.scale = 0x100;
            w.scenery.push(crate::engine_rng::EngineScenery {
                marker: i,
                identifier: i as i16 + 1,
                first_draw: 0,
                object: o,
                position: pos,
                facing: 0,
                cell_link: link,
                deleted: false,
                scenery_flags: 0,
                projectile: None,
            });
        }
        let mut scenery_cyls: Vec<(u64, CollisionObject)> = w
            .scenery
            .iter()
            .map(|s| {
                (
                    s.cell_link,
                    CollisionObject {
                        object: s.object.index,
                        unit: None,
                        monster_index: None,
                        kind: kind::SCENERY,
                        x: s.position.0,
                        y: s.position.1,
                        z: 0,
                        radius: 48,
                        bottom: 0,
                        top: 96,
                        flag_2000: false,
                    },
                )
            })
            .collect();
        scenery_cyls.sort_by_key(|&(link, _)| std::cmp::Reverse(link));

        sim.set_engine_world(w);
        sim.combat.flight.terrain = Some(FlightTerrain::flat(64, 64, 0));
        sim.combat.flight.scenery = scenery_cyls.into_iter().map(|(_, c)| c).collect();

        for &(id, pos, mi) in &[
            (101u32, (10_000, 10_000), 0usize),
            (102u32, (11_024, 10_512), 1usize),
        ] {
            let mut u = crate::UnitEntity::new(
                id,
                FourCC::new(*b"warr"),
                0,
                mandrake_math::Vec3Fixed::new(
                    mandrake_math::Fixed16::from_i32(pos.0 >> 9),
                    mandrake_math::Fixed16::ZERO,
                    mandrake_math::Fixed16::from_i32(pos.1 >> 9),
                ),
                mandrake_math::Fixed16::from_i32(100),
                mandrake_math::Fixed16::from_i32(100),
            );
            let mut mv = crate::collide::tests::mover(pos, (0, 0));
            mv.monster_index = Some(mi);
            u.engine = Some(mv);
            sim.units.insert(id, u);
        }

        let mut dorm_obj = crate::engine_rng::EngineObject::new(400, coll);
        dorm_obj.kind = 4;
        dorm_obj.flags = 0x510;
        dorm_obj.sequence = 0;
        dorm_obj.scale = 0x100;
        sim.combat.flight.dormant.push(super::DormantObject {
            definition: solid_tag,
            object: dorm_obj,
            position: [10_150, 10_020, 0],
            facing: 0,
            record_36: -1,
            flags_3d: 0,
            elevation: 0,
            cell_link: 275,
        });

        let mut next_id = 1u32;
        let mut next_record = 0i32;
        let mut next_obj = 500i32;
        let mut add_flight = |sim: &mut Simulation,
                              def: &FlightDefinition,
                              pos: [i32; 3],
                              vel: [i16; 3],
                              is_solid: bool,
                              countdown: i16,
                              trail_ready: bool| {
            let desc = LaunchDescriptor {
                flags: 0,
                position: pos,
                velocity: vel,
                facing: 0,
                elevation: 0,
                owner_object: -1,
            };
            let mut p =
                FlightProjectile::launch(next_id, def, 0, None, &desc, 0, &mut |_| 0).unwrap();
            next_id += 1;
            p.index = next_record;
            next_record += 1;
            p.engine = true;
            p.cell_link = sim.engine.next_cell_link();
            let mut shape = crate::engine_rng::EngineObject::new(next_obj, coll);
            next_obj += 1;
            shape.kind = kind::PROJECTILE;
            shape.sequence = 0;
            shape.scale = 0x100;
            if is_solid {
                shape.flags |= 0x400;
            }
            if countdown > 0 {
                p.countdown = countdown;
                shape.no_shape = true;
            }
            if trail_ready {
                p.trail_counter = 1;
                p.trail_threshold = u16::MAX;
            }
            p.shape = Some(shape);
            sim.combat.next_projectile_id = next_id;
            sim.combat.flight.flights.push(Box::new(p));
        };

        for k in 0..16 {
            add_flight(
                &mut sim,
                &spark_flight,
                [9_700 + k * 60, 9_960 + (k % 5) * 40, 60 + (k % 4) * 20],
                [45 - (k as i16 % 7) * 8, 12, 8],
                false,
                0,
                false,
            );
        }
        add_flight(
            &mut sim,
            &solid_flight,
            [10_100, 10_050, 40],
            [80, -20, 10],
            true,
            0,
            false,
        );
        add_flight(
            &mut sim,
            &solid_flight,
            [10_240, 10_020, 80],
            [-40, 15, 5],
            true,
            2,
            false,
        );
        add_flight(
            &mut sim,
            &trail_flight,
            [10_050, 10_120, 120],
            [60, 25, 12],
            false,
            0,
            true,
        );
        add_flight(
            &mut sim,
            &burst_trail_flight,
            [10_200, 10_080, 110],
            [-50, 20, 10],
            false,
            0,
            true,
        );
        add_flight(
            &mut sim,
            &shell_flight,
            [10_120, 10_010, 30],
            [20, 0, -40],
            false,
            0,
            false,
        );
        for k in 0..20 {
            add_flight(
                &mut sim,
                &spark_flight,
                [9_900 + k * 45, 9_980 + (k % 6) * 30, 50 + (k % 3) * 25],
                [-35 + (k as i16 % 5) * 14, 18 - (k as i16 % 4) * 9, 6],
                false,
                0,
                false,
            );
        }
        sim.engine.cell_links = 1_000;
        for obj_used in 0..next_obj {
            sim.engine.free_objects.remove(&obj_used);
        }
        sim
    };

    let mut sim_opt = build_sim(false);
    let mut sim_ref = build_sim(true);

    for tick in 1..=10 {
        sim_opt.update_projectile_flight(tick);
        sim_ref.update_projectile_flight(tick);

        assert!(sim_opt.engine_stop.is_none(), "{:?}", sim_opt.engine_stop);
        assert_eq!(sim_opt.rng.state, sim_ref.rng.state, "tick {tick}");
        assert_eq!(sim_opt.engine_sites, sim_ref.engine_sites, "tick {tick}");
        assert_eq!(sim_opt.combat.events, sim_ref.combat.events, "tick {tick}");
        assert_eq!(
            sim_opt.combat.flight.stains, sim_ref.combat.flight.stains,
            "tick {tick}"
        );
        assert_eq!(
            sim_opt.projectile_views(),
            sim_ref.projectile_views(),
            "tick {tick}"
        );
        assert_eq!(
            sim_opt.combat.flight.dormant, sim_ref.combat.flight.dormant,
            "tick {tick}"
        );
        assert_eq!(
            sim_opt.engine.solid_elsewhere, sim_ref.engine.solid_elsewhere,
            "tick {tick}"
        );
        let fresh_objects = sim_ref.collision_objects();
        assert_eq!(sim_opt.collision_objects(), fresh_objects, "tick {tick}");
        if !sim_opt.collision_cache.pending {
            assert_eq!(
                sim_opt.collision_cache.sorted, fresh_objects,
                "cached collision list at tick {tick}"
            );
        }
    }

    assert!(
        sim_opt.collision_cache.refresh_calls * 4 < sim_ref.collision_cache.refresh_calls,
        "expected far fewer refreshes than forced reference: opt={} vs ref={}",
        sim_opt.collision_cache.refresh_calls,
        sim_ref.collision_cache.refresh_calls,
    );
}

#[test]
fn countdown_one_delayed_projectiles_run_full_update_and_invalidate_solid_list() {
    use crate::Simulation;
    use crate::projectiles::{
        FlightDefinition, FlightProjectile, FlightTerrain, LaunchDescriptor, kind,
    };

    let mut sim = Simulation::new(0x4242_4242);
    let mut w = crate::collide::tests::world((10_000, 10_000), (11_024, 10_512));
    w.cells.width = 64;
    w.cells.height = 64;
    w.monsters[0].identifier = 101;
    w.monsters[0].object.flags |= 0x400;
    w.monsters[0].cell_link = 400;
    w.monsters[1].identifier = 102;
    w.monsters[1].object.flags |= 0x400;
    w.monsters[1].cell_link = 150;

    let coll = FourCC::new(*b"coll");
    let bounds = mandrake_tag::SequenceWorldBounds {
        half_width: 48,
        bottom: 0,
        top: 96,
    };
    w.collections.insert(
        coll,
        vec![mandrake_tag::SequenceHeader {
            flags: 0,
            number_of_views: 1,
            frames_per_view: 1,
            ticks_per_frame: 1,
            key_frame: 0,
            loop_frame: 0,
            field_24: 0,
            field_26: 0,
            world_bounds: bounds,
        }],
    );
    for m in &mut w.monsters[..2] {
        m.object.collection = coll;
        m.object.sequence = 0;
        m.object.scale = 0x100;
    }

    let insert_obje = |w: &mut crate::engine_rng::EngineWorld, tag: FourCC, flags: u16| {
        let mut raw = vec![0u8; 64];
        raw[0x00..0x02].copy_from_slice(&flags.to_be_bytes());
        raw[0x02..0x04].copy_from_slice(&0i16.to_be_bytes());
        raw[0x04..0x06].copy_from_slice(&0x10i16.to_be_bytes());
        raw[0x06..0x08].copy_from_slice(&(-512i16).to_be_bytes());
        raw[0x08..0x0a].copy_from_slice(&0x100u16.to_be_bytes());
        raw[0x0c..0x0e].copy_from_slice(&0x100u16.to_be_bytes());
        let def = mandrake_tag::object::ObjectDefinition::from_bytes(tag, &raw).unwrap();
        let phys = mandrake_tag::object::ObjectPhysics::from_bytes(&raw).unwrap();
        w.catalog.objects.insert(tag, def);
        phys
    };
    let obje_non_solid = FourCC::new(*b"obns");
    let obje_solid = FourCC::new(*b"obsl");
    let phys_non_solid = insert_obje(&mut w, obje_non_solid, 0);
    let phys_solid = insert_obje(&mut w, obje_solid, 0x0400);

    let make_proj = |w: &mut crate::engine_rng::EngineWorld,
                     tag: FourCC,
                     flags: u32,
                     obje: FourCC,
                     phys: mandrake_tag::object::ObjectPhysics,
                     trail: Option<FourCC>,
                     turn_rate: u16| {
        let mut raw = vec![0u8; 256];
        for off in [0x10, 0x14, 0x3c, 0x40, 0x5c, 0x60, 0x7c, 0x80, 0x90] {
            raw[off..off + 4].fill(0xff);
        }
        raw[0x00..0x04].copy_from_slice(&flags.to_be_bytes());
        raw[0x04..0x08].copy_from_slice(&coll.0);
        raw[0x08..0x0a].copy_from_slice(&0i16.to_be_bytes());
        raw[0x0a..0x0c].copy_from_slice(&(-1i16).to_be_bytes());
        raw[0x0c..0x0e].copy_from_slice(&(-1i16).to_be_bytes());
        if let Some(tr) = trail {
            raw[0x14..0x18].copy_from_slice(&tr.0);
            raw[0x18..0x1a].copy_from_slice(&0i16.to_be_bytes());
            raw[0x1a..0x1c].copy_from_slice(&2i16.to_be_bytes());
            raw[0x54..0x56].copy_from_slice(&(-1i16).to_be_bytes());
        }
        raw[0x1c..0x20].copy_from_slice(&obje.0);
        raw[0x20..0x22].copy_from_slice(&0x0100i16.to_be_bytes());
        raw[0x24..0x26].copy_from_slice(&12i16.to_be_bytes());
        raw[0x30..0x32].copy_from_slice(&0x0100i16.to_be_bytes());
        raw[0x50..0x52].copy_from_slice(&30i16.to_be_bytes());
        raw[0x5a..0x5c].copy_from_slice(&turn_rate.to_be_bytes());
        raw[0x68..0x6a].copy_from_slice(&(-1i16).to_be_bytes());
        let def = mandrake_tag::ProjectileDefinition::from_bytes(tag, &raw).unwrap();
        let flight = FlightDefinition::new(&def, phys, bounds);
        w.catalog.insert_projectile(tag, def);
        w.catalog
            .flights
            .insert(tag, std::sync::Arc::new(flight.clone()));
        flight
    };

    let child_tag = FourCC::new(*b"chld");
    let homing_tag = FourCC::new(*b"home");
    let trail_tag = FourCC::new(*b"trai");
    let light_tag = FourCC::new(*b"lght");
    let solid_tag = FourCC::new(*b"sold");

    let _child_flight = make_proj(
        &mut w,
        child_tag,
        0,
        obje_non_solid,
        phys_non_solid,
        None,
        0,
    );
    let homing_flight = make_proj(
        &mut w,
        homing_tag,
        2,
        obje_non_solid,
        phys_non_solid,
        None,
        0x0400,
    );
    let trail_flight = make_proj(
        &mut w,
        trail_tag,
        0,
        obje_non_solid,
        phys_non_solid,
        Some(child_tag),
        0,
    );
    let light_flight = make_proj(
        &mut w,
        light_tag,
        0x0100_0000,
        obje_non_solid,
        phys_non_solid,
        None,
        0,
    );
    let solid_flight = make_proj(&mut w, solid_tag, 0x100, obje_solid, phys_solid, None, 0);

    sim.set_engine_world(w);
    sim.combat.flight.terrain = Some(FlightTerrain::flat(64, 64, 0));

    let spawn_delayed = |sim: &mut Simulation,
                         id: u32,
                         rec: i32,
                         obj_idx: i32,
                         def: &FlightDefinition,
                         pos: [i32; 3],
                         vel: [i16; 3],
                         is_solid: bool|
     -> Box<FlightProjectile> {
        let desc = LaunchDescriptor {
            flags: 0,
            position: pos,
            velocity: vel,
            facing: 0,
            elevation: 0,
            owner_object: -1,
        };
        let mut p = FlightProjectile::launch(id, def, 0, None, &desc, 0, &mut |_| 0).unwrap();
        p.index = rec;
        p.engine = true;
        p.countdown = 1;
        p.cell_link = sim.engine.next_cell_link();
        let mut shape = crate::engine_rng::EngineObject::new(obj_idx, coll);
        shape.kind = kind::PROJECTILE;
        shape.sequence = 0;
        shape.scale = 0x100;
        shape.no_shape = true;
        if is_solid {
            shape.flags |= 0x400;
        }
        p.shape = Some(shape);
        sim.engine.free_objects.remove(&obj_idx);
        Box::new(p)
    };

    let mut p_homing = spawn_delayed(
        &mut sim,
        1,
        0,
        500,
        &homing_flight,
        [9_500, 10_000, 120],
        [0, 64, 0],
        false,
    );
    p_homing.target_monster = 0;
    p_homing.homing_speed = 64;

    let mut p_trail = spawn_delayed(
        &mut sim,
        2,
        1,
        501,
        &trail_flight,
        [9_800, 10_000, 120],
        [32, 0, 0],
        false,
    );
    p_trail.trail_counter = 1;
    p_trail.trail_threshold = u16::MAX;

    let mut p_light = spawn_delayed(
        &mut sim,
        3,
        2,
        502,
        &light_flight,
        [10_100, 10_000, 120],
        [16, 0, 0],
        false,
    );
    p_light.lightning = Some((0, 0));

    let p_solid = spawn_delayed(
        &mut sim,
        4,
        3,
        503,
        &solid_flight,
        [10_400, 10_000, 120],
        [16, 0, 0],
        true,
    );

    sim.combat.next_projectile_id = 5;
    sim.combat.flight.flights.push(p_homing);
    sim.combat.flight.flights.push(p_trail);
    sim.combat.flight.flights.push(p_light);
    sim.combat.flight.flights.push(p_solid);

    sim.update_projectile_flight(7);
    assert!(sim.engine_stop.is_none(), "{:?}", sim.engine_stop);

    let steered = sim
        .combat
        .flight
        .flights
        .iter()
        .find(|p| p.id == 1)
        .expect("homing projectile remains in flight");
    assert_eq!(steered.countdown, 0);
    assert_ne!(
        steered.object.vx, 0,
        "homing steered toward target monster on tick 7"
    );

    assert!(
        sim.combat
            .flight
            .flights
            .iter()
            .any(|p| p.definition == child_tag),
        "immediate trail projectile spawned child on activation tick"
    );

    let activated_solid = sim
        .combat
        .flight
        .flights
        .iter()
        .find(|p| p.id == 4)
        .expect("solid projectile remains in flight");
    assert!(!activated_solid.shape.as_ref().unwrap().no_shape);
    assert!(
        sim.collision_objects().iter().any(|o| o.object == 503),
        "activated solid projectile is visible in collision objects"
    );
}
