use super::*;

#[test]
fn the_65th_explosion_evicts_the_record_furthest_through_its_radius() {
    let r = [(10, 20), (30, 40), (15, 20), (5, 0)];
    assert_eq!(eviction_choice(r.into_iter()), Some(1));
    assert_eq!(eviction_choice([(0, 0)].into_iter()), Some(0));
    assert_eq!(eviction_choice(std::iter::empty()), None);
}

#[test]
fn a_velocity_scaled_hit_multiplies_the_scale_by_the_speed() {
    assert_eq!(velocity_scale([3, 4, 0], 0x100), 5);
    assert_eq!(velocity_scale([0, 0, 0], 0x100), 0);
    assert_eq!(velocity_scale([300, 400, 0], 0x80), 250);
}

#[test]
fn area_scale_uses_three_quarters_of_the_distance() {
    assert_eq!(area_scale(0, 512), 0x100);
    assert_eq!(area_scale(400, 512), 0x100 - 150);
}

#[test]
fn the_scan_ends_its_columns_before_the_end_cell_and_includes_the_end_row() {
    let (x, y) = scan_cells([1000, 1000, 0], 100, (64, 64));
    assert_eq!((x, y), ((1, 3), (1, 3)));
    let (x, y) = scan_cells([1000, 1000, 0], 100, (2, 2));
    assert_eq!((x, y), ((1, 1), (1, 1)));
    let (x, _) = scan_cells([100, 1000, 0], 200, (64, 64));
    assert_eq!(x.0, 0);
}

#[test]
fn full_victim_slots_only_give_way_to_flag_0x400000() {
    let v = |index| Victim {
        object: VictimObject::Dormant(index),
        index,
        identifier: 0,
        kind: 4,
        distance: 1,
    };
    let mut slots: Vec<Victim> = (0..0x58).map(v).collect();
    let flags = |w: &Victim| if w.index < 2 { 0x40_0000 } else { 0 };
    let mut next = 0;
    push_victim(&mut slots, &mut next, v(100), 0, flags);
    assert!(slots.iter().all(|s| s.index != 100), "no flag: left out");
    push_victim(&mut slots, &mut next, v(101), 0x40_0000, flags);
    assert_eq!(slots[2].index, 101);
    assert_eq!(next, 2);
    assert_eq!(slots.len(), 0x58);
}

#[test]
fn scenery_damage_is_resisted_up_to_the_threshold() {
    let mut def = SceneryDamage {
        flags: 0,
        destroyed_sequence: -1,
        damaged_group: None,
        destroyed_group: None,
        object_flags: 0,
        modifiers: [0x100; 9],
        threshold: 0x7fff,
        largest_scale: 0x100,
        model_permutation: 0,
    };
    let damage = DamageDefinition {
        damage_type: 0,
        flags: 0,
        damage_lower_bound: 0,
        damage_delta: 0,
        radius_lower_bound: 0,
        radius_delta: 0,
        word_0c: 0,
        word_0e: 0,
    };
    let mut no_draw = || -> u16 { panic!("type 0 does not draw") };
    let r = damage_scenery_object(&def, &damage, 801, 256, 256, &mut no_draw);
    assert!(r.resisted && !r.destroyed);
    assert_eq!(r.vitality, 256);
    def.threshold = 0;
    let r = damage_scenery_object(&def, &damage, 100, 256, 256, &mut no_draw);
    assert!(!r.resisted && !r.destroyed);
    assert_eq!(r.vitality, 156);
    let r = damage_scenery_object(&def, &damage, 459, 256, 256, &mut no_draw);
    assert!(r.destroyed);
    assert_eq!(r.vitality, 0);
}

#[test]
fn scale_and_distance() {
    assert_eq!(explosion_scale(0, 1152), 0x100);
    assert_eq!(explosion_scale(100, 0), 0x100);
    assert_eq!(explosion_scale(1152, 1152), 0x100 - 192);
    assert_eq!(explosion_scale(0x7fff, 1152), 0);
    assert_eq!(distance3d([0, 0, 0], [3, 4, 0]), 5);
    assert_eq!(distance3d([0, 0, 0], [0x8000, 0, 0]), 0x7fff);
}

#[test]
fn indexed_scan_and_victim_now_match_linear_reference() {
    use crate::engine_rng::{EngineObject, EngineScenery};

    let mut sim = Simulation::new(1);
    let mut w = crate::collide::tests::world((2 * 512 + 100, 3 * 512 + 100), (9_000, 9_000));
    w.mesh_cells = (16, 16);
    w.monsters[0].identifier = 42;
    w.monsters[0].object.index = 20;
    w.monsters[0].object.identifier = 200;
    w.monsters[0].cell_link = 500;

    let make_sc = |idx: i32, id: i16, pos: (i32, i32), link: u64, deleted: bool, no_shape: bool| {
        let mut o = EngineObject::new(idx, FourCC::new(*b"test"));
        o.identifier = id;
        o.kind = 1;
        o.no_shape = no_shape;
        EngineScenery {
            marker: 0,
            identifier: id,
            first_draw: 0,
            object: o,
            position: pos,
            facing: 0,
            cell_link: link,
            deleted,
            scenery_flags: 0,
            projectile: None,
        }
    };
    w.scenery = vec![
        make_sc(10, 100, (2 * 512 + 50, 3 * 512 + 50), 100, false, false),
        make_sc(11, 101, (2 * 512 + 200, 3 * 512 + 200), 200, true, false),
        make_sc(12, 102, (3 * 512 + 50, 3 * 512 + 50), 300, false, true),
        make_sc(13, 103, (8 * 512 + 50, 8 * 512 + 50), 400, false, false),
    ];
    for idx in 10..=13 {
        sim.combat.flight.scenery_damage.insert(
            idx,
            SceneryDamage {
                flags: 0,
                destroyed_sequence: -1,
                damaged_group: None,
                destroyed_group: None,
                object_flags: 0,
                modifiers: [0x100; 9],
                threshold: 0,
                largest_scale: 0x100,
                model_permutation: 0,
            },
        );
    }
    sim.set_engine_world(w);

    let mut unit = crate::entities::UnitEntity::new(
        42,
        FourCC::new(*b"warr"),
        0,
        mandrake_math::Vec3Fixed::ZERO,
        mandrake_math::Fixed16::from_i32(100),
        mandrake_math::Fixed16::ONE,
    );
    let mut mv = crate::collide::tests::mover((2 * 512 + 100, 3 * 512 + 100), (0, 0));
    mv.monster_index = Some(0);
    unit.engine = Some(mv);
    sim.units.insert(42, unit);

    let all = sim.scan_objects(None, ScanScope::All);
    for scope in [
        ScanScope::Cells {
            x: (2, 4),
            y: (3, 3),
        },
        ScanScope::Cell(2, 3),
        ScanScope::One(VictimObject::Scenery(0)),
        ScanScope::One(VictimObject::Scenery(1)),
        ScanScope::One(VictimObject::Unit(42)),
    ] {
        let expected: Vec<ScanObject> = all
            .iter()
            .copied()
            .filter(|o| scope.keeps(o.object, o.position))
            .collect();
        assert_eq!(sim.scan_objects(None, scope), expected);
    }

    for v in [
        Victim {
            object: VictimObject::Scenery(0),
            index: 10,
            identifier: 100,
            kind: 1,
            distance: 0,
        },
        Victim {
            object: VictimObject::Scenery(1),
            index: 11,
            identifier: 101,
            kind: 1,
            distance: 0,
        },
        Victim {
            object: VictimObject::Scenery(2),
            index: 12,
            identifier: 102,
            kind: 1,
            distance: 0,
        },
        Victim {
            object: VictimObject::Scenery(0),
            index: 10,
            identifier: 999,
            kind: 1,
            distance: 0,
        },
        Victim {
            object: VictimObject::Unit(42),
            index: 20,
            identifier: 200,
            kind: 2,
            distance: 0,
        },
        Victim {
            object: VictimObject::Unit(42),
            index: 20,
            identifier: 999,
            kind: 2,
            distance: 0,
        },
    ] {
        assert_eq!(sim.victim_now_fast(&v), sim.victim_now_scan(&v));
    }
}

#[test]
fn object_hit_engine_velocity_scaled_without_info_returns_unmodelled() {
    let mut w = crate::engine_rng::EngineWorld::default();
    let mut r = mandrake_math::BungieRng::new(7);
    let mut sites = crate::engine_rng::SiteCounts::default();
    let mut rng = crate::engine_rng::EngineRng {
        rng: &mut r,
        sites: &mut sites,
    };
    let hit = ObjectHit {
        definition: FourCC::new(*b"test"),
        damage: DamageDefinition {
            damage_type: 1,
            flags: 1,
            damage_lower_bound: 10,
            damage_delta: 0,
            radius_lower_bound: 0,
            radius_delta: 0,
            word_0c: 0,
            word_0e: 0,
        },
        owner: 0,
        point: [0; 3],
        info: None,
        scale: 0x100,
        site: draw_site::DAMAGE_AMOUNT,
    };
    let err = w
        .object_hit_engine(&mut rng, EngineVictim::Monster(0, 1), &hit)
        .unwrap_err();
    assert_eq!(err.site, draw_site::EXPLOSION_VELOCITY_SCALE);
}

#[test]
fn accelerate_projectile_engine_pushes_and_wakes_when_flag_1000_clear() {
    let mut w = crate::engine_rng::EngineWorld::default();
    w.mesh_cells = (16, 16);
    w.cells = crate::passability::MeshCells {
        width: 16,
        height: 16,
        flags: vec![0u16; 16 * 16],
        models: vec![-1i16; 16 * 16],
    }
    .into();
    w.heights = vec![(0, -0x1000); 16 * 16].into();
    w.formation_globals.gameplay_version = 0x73c;
    let coll = FourCC::new(*b"coll");
    let obje_tag = FourCC::new(*b"obje");
    let proj_tag = FourCC::new(*b"wprj");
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
    let mut obje_raw = vec![0u8; 64];
    obje_raw[0x08..0x0a].copy_from_slice(&1000i16.to_be_bytes());
    obje_raw[0x0c..0x0e].copy_from_slice(&0x0100u16.to_be_bytes());
    for off in (0x10..0x22).step_by(2) {
        obje_raw[off..off + 2].copy_from_slice(&0x0100i16.to_be_bytes());
    }
    w.catalog.objects.insert(
        obje_tag,
        mandrake_tag::object::ObjectDefinition::from_bytes(obje_tag, &obje_raw).unwrap(),
    );
    let mut proj_raw = vec![0u8; 256];
    proj_raw[0x04..0x08].copy_from_slice(&coll.0);
    proj_raw[0x0a..0x0c].copy_from_slice(&(-1i16).to_be_bytes());
    proj_raw[0x0c..0x0e].copy_from_slice(&(-1i16).to_be_bytes());
    for off in [0x10, 0x14, 0x3c, 0x40, 0x5c, 0x60, 0x7c, 0x80, 0x90] {
        proj_raw[off..off + 4].fill(0xff);
    }
    proj_raw[0x1c..0x20].copy_from_slice(&obje_tag.0);
    proj_raw[0x20..0x22].copy_from_slice(&0x0100i16.to_be_bytes());
    proj_raw[0x50..0x52].copy_from_slice(&30i16.to_be_bytes());
    proj_raw[0x68..0x6a].copy_from_slice(&(-1i16).to_be_bytes());
    let def =
        mandrake_tag::projectile::ProjectileDefinition::from_bytes(proj_tag, &proj_raw).unwrap();
    let flight = crate::projectiles::FlightDefinition::new(
        &def,
        mandrake_tag::object::ObjectPhysics::default(),
        mandrake_tag::SequenceWorldBounds::default(),
    );
    w.catalog.insert_projectile(proj_tag, def);
    w.catalog
        .flights
        .insert(proj_tag, std::sync::Arc::new(flight));

    let mut dorm_obj = crate::engine_rng::EngineObject::new(201, coll);
    dorm_obj.identifier = 201;
    dorm_obj.kind = 4;
    dorm_obj.flags = 0x110;
    dorm_obj.vitality = 1000;
    dorm_obj.max_vitality = 1000;
    w.dormant_objects.push(crate::flight::DormantObject {
        definition: proj_tag,
        object: dorm_obj,
        position: [2200, 2048, 0],
        facing: 0,
        record_36: 0,
        flags_3d: 0,
        elevation: 0,
        cell_link: 20,
    });

    let mut r = mandrake_math::BungieRng::new(11);
    let mut sites = crate::engine_rng::SiteCounts::default();
    let mut rng = crate::engine_rng::EngineRng {
        rng: &mut r,
        sites: &mut sites,
    };
    let hit = ObjectHit {
        definition: FourCC::new(*b"boom"),
        damage: DamageDefinition {
            damage_type: 0,
            flags: 0,
            damage_lower_bound: 100,
            damage_delta: 0,
            radius_lower_bound: 0x0600,
            radius_delta: 0,
            word_0c: 0,
            word_0e: 0x0400,
        },
        owner: 0,
        point: [2048, 2048, 0],
        info: None,
        scale: 0x100,
        site: draw_site::DAMAGE_AMOUNT,
    };
    w.object_hit_engine(&mut rng, EngineVictim::Dormant(201), &hit)
        .expect("non-0x1000 object_hit_engine wakes and pushes dormant projectile");
    assert!(w.dormant_objects.is_empty());
    assert_eq!(w.projectile_records.len(), 1);
    let woken = &w.projectile_records[0];
    assert!(woken.object.vx != 0 || woken.object.vy != 0 || woken.object.vz != 0);
    assert_eq!(woken.object.shape_flags & 0x110, 0);
}

#[test]
fn scan_objects_in_orders_zero_link_units_by_id_independently_of_insertion_order() {
    let build = |ids: &[u32]| -> Vec<VictimObject> {
        let mut sim = Simulation::new(1);
        let mut w = crate::collide::tests::world((1024, 1024), (1024, 1024));
        let template = w.monsters[0].clone();
        w.monsters.clear();
        for (slot, &id) in ids.iter().enumerate() {
            let mut m = template.clone();
            m.identifier = id as i16;
            m.object.index = 100 + slot as i32;
            m.object.identifier = id as i16;
            m.cell_link = 0;
            w.monsters.push(m);
        }
        sim.set_engine_world(w);
        for &id in ids {
            let mut u = crate::UnitEntity::new(
                id,
                FourCC::new(*b"warr"),
                0,
                mandrake_math::Vec3Fixed::ZERO,
                Fixed16::from_i32(100),
                Fixed16::from_i32(100),
            );
            let mut mv = crate::collide::tests::mover((1024, 1024), (0, 0));
            mv.x = 1024;
            mv.y = 1024;
            u.engine = Some(mv);
            sim.units.insert(id, u);
        }
        sim.scan_objects(None, ScanScope::Cell(2, 2))
            .into_iter()
            .map(|o| o.object)
            .collect()
    };

    let forward = [11u32, 23, 37, 41, 53, 67, 79, 83, 97, 101];
    let mut reverse = forward;
    reverse.reverse();
    let expected: Vec<VictimObject> = forward.into_iter().map(VictimObject::Unit).collect();
    assert_eq!(build(&forward), expected);
    assert_eq!(build(&reverse), expected);
    assert_eq!(
        build(&[41, 11, 83, 23]),
        vec![
            VictimObject::Unit(11),
            VictimObject::Unit(23),
            VictimObject::Unit(41),
            VictimObject::Unit(83),
        ]
    );
}
