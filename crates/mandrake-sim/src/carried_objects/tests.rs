use super::*;
use crate::engine_rng::{EngineObject, EngineProjectile, SiteCounts};
use mandrake_math::BungieRng;

fn make_arti(
    flags: u32,
    max_charges: i16,
    recharge_slots: [Option<FourCC>; 4],
    atk_flags_3c: u16,
) -> Vec<u8> {
    let mut raw = vec![0u8; 0xa8];
    raw[0..4].copy_from_slice(&flags.to_be_bytes());
    raw[4..8].copy_from_slice(&[0xff; 4]);
    raw[0x08..0x0a].copy_from_slice(&max_charges.to_be_bytes());
    raw[0x0a..0x0c].copy_from_slice(&max_charges.to_be_bytes());
    for (i, slot) in recharge_slots.into_iter().enumerate() {
        let off = 0x1c + i * 4;
        let bytes = slot.map_or([0xff; 4], |t| t.0);
        raw[off..off + 4].copy_from_slice(&bytes);
    }
    raw[0x90..0x92].copy_from_slice(&atk_flags_3c.to_be_bytes());
    raw
}

fn register_projectile(w: &mut EngineWorld, proj: FourCC, arti: Option<FourCC>) {
    let mut raw = vec![0u8; 0x100];
    let obje_tag = FourCC(*b"obj0");
    raw[0x04..0x08].copy_from_slice(b"coll");
    raw[0x08..0x0a].copy_from_slice(&(-1i16).to_be_bytes());
    raw[0x1c..0x20].copy_from_slice(&obje_tag.0);
    if let Some(a) = arti {
        raw[0x78..0x7c].copy_from_slice(&a.0);
    } else {
        raw[0x78..0x7c].copy_from_slice(&[0xff; 4]);
    }
    let def =
        mandrake_tag::projectile::ProjectileDefinition::from_bytes(proj, &raw).expect("proj def");
    let obje = mandrake_tag::object::ObjectDefinition::from_bytes(obje_tag, &[0u8; 0x80])
        .expect("obje def");
    let flight =
        crate::projectiles::FlightDefinition::new(&def, Default::default(), Default::default());
    w.catalog.objects.entry(obje_tag).or_insert(obje);
    w.catalog.insert_projectile(proj, def);
    w.catalog.flights.insert(proj, std::sync::Arc::new(flight));
}

fn add_held_object(w: &mut EngineWorld, obj_idx: i32, proj: FourCC, charges: i16) {
    let mut obj = EngineObject::new(obj_idx, FourCC(*b"coll"));
    obj.kind = 4;
    obj.identifier = (obj_idx + 100) as i16;
    obj.charges = charges;
    w.projectiles.push(EngineProjectile {
        marker: 0,
        identifier: obj.identifier,
        definition: proj,
        first_draw: 0,
        object: obj,
        position: (0, 0),
        elevation: 0,
        facing: 0,
        charge_time: 0,
        cell_link: 0,
    });
}

fn setup_inventory_world() -> EngineWorld {
    let mut w = crate::collide::tests::world((10_000, 10_000), (20_000, 20_000));
    w.formation_globals.gameplay_version = 0x73c;
    w.players.players.push(crate::players::Player {
        flags: 0,
        field_09: 0,
        team: 0,
        field_0b: 0,
        id: 0,
    });
    w.players.teams.push(crate::players::Team {
        flags: 0,
        players: 1,
        player: 0,
    });
    w.monsters[0].owner = 0;
    w.monsters[0].team = 0;
    w.monster_definitions[0].flags |= MONS_HAS_INVENTORY;
    w.movers.resize_with(w.monsters.len(), || None);
    w.movers[0] = Some(crate::collide::tests::mover((10_000, 10_000), (0, 0)));
    w.combat_mut(0).inventory_size = 9;
    w
}

#[test]
fn inventory_command_switches_to_slot_and_none_and_exits_mode_8() {
    let mut w = setup_inventory_world();
    let p_a = FourCC(*b"prja");
    let p_b = FourCC(*b"prjb");
    let a_a = FourCC(*b"arta");
    let a_b = FourCC(*b"artb");
    w.catalog
        .artifacts
        .push((a_a, make_arti(0x0001, 5, [None; 4], 0)));
    w.catalog
        .artifacts
        .push((a_b, make_arti(0x0001, 3, [None; 4], 0)));
    register_projectile(&mut w, p_a, Some(a_a));
    register_projectile(&mut w, p_b, Some(a_b));
    add_held_object(&mut w, 50, p_a, 5);
    add_held_object(&mut w, 51, p_b, 3);
    let c = w.combat_mut(0);
    c.inventory.push(50);
    c.inventory.push(51);
    c.carried = 50;
    c.special = 0;
    w.monsters[0].mode = 8;
    w.monsters[0].anim_state = 0xbb;

    let id = w.monsters[0].identifier as u16;
    let idx_b = w.projectile_definition_index(p_b);
    let (mut rng, mut sites) = (BungieRng::new(1), SiteCounts::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };

    w.execute_inventory_command(&[id], idx_b, 1, 0, &mut r, 0)
        .unwrap();
    assert_eq!(w.combat(0).carried, 51);
    assert_eq!(w.combat(0).special, 1);
    assert_eq!(w.monsters[0].mode, 6);
    assert_ne!(w.combat(0).byte_8d & 8, 0);

    w.combat_mut(0).byte_8d = 0;
    w.execute_inventory_command(&[id], -1, -1, 0, &mut r, 0)
        .unwrap();
    assert_eq!(w.combat(0).carried, -1);
    assert_eq!(w.combat(0).special, -1);
    assert_ne!(w.combat(0).byte_8d & 8, 0);

    w.execute_inventory_command(&[id], idx_b, 0, 0, &mut r, 0)
        .unwrap();
    assert_eq!(w.combat(0).carried, 51);
    assert_eq!(w.combat(0).special, 1);
}

#[test]
fn inventory_drop_command_spawns_droppable_and_rejects_flag_40() {
    let mut w = setup_inventory_world();
    let p_drop = FourCC(*b"drop");
    let p_keep = FourCC(*b"keep");
    let a_drop = FourCC(*b"adrm");
    let a_keep = FourCC(*b"akep");
    w.catalog
        .artifacts
        .push((a_drop, make_arti(0x0009, 4, [None; 4], 0)));
    w.catalog
        .artifacts
        .push((a_keep, make_arti(0x0041, 4, [None; 4], 0)));
    register_projectile(&mut w, p_drop, Some(a_drop));
    register_projectile(&mut w, p_keep, Some(a_keep));
    add_held_object(&mut w, 60, p_drop, 4);
    add_held_object(&mut w, 61, p_keep, 4);
    let c = w.combat_mut(0);
    c.inventory.push(60);
    c.inventory.push(61);
    c.carried = 60;
    c.special = 0;

    let id = w.monsters[0].identifier as u16;
    let idx_keep = w.projectile_definition_index(p_keep);
    let idx_drop = w.projectile_definition_index(p_drop);
    let (mut rng, mut sites) = (BungieRng::new(2), SiteCounts::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };

    w.execute_inventory_drop_command(&[id], idx_keep, 1, 0, &mut r, 0)
        .unwrap();
    assert_eq!(w.combat(0).inventory.objects(), &[60, 61]);
    assert!(w.projectile_records.is_empty());

    w.execute_inventory_drop_command(&[id], idx_drop, 0, 0, &mut r, 0)
        .unwrap();
    assert_eq!(w.combat(0).inventory.objects(), &[61]);
    assert_eq!(w.combat(0).carried, -1);
    assert_eq!(w.combat(0).special, -1);
    assert_eq!(w.projectile_records.len(), 1);
    let shape = w.projectile_records[0].shape.as_ref().unwrap();
    assert_eq!(shape.identifier, 160);
    assert_eq!(shape.charges, 4);
}

#[test]
fn carried_launched_in_mode_8_with_inventory_transitions_to_holding() {
    let mut w = setup_inventory_world();
    let p_a = FourCC(*b"prja");
    let p_b = FourCC(*b"prjb");
    let a_a = FourCC(*b"arta");
    let a_b = FourCC(*b"artb");
    w.catalog
        .artifacts
        .push((a_a, make_arti(0x0003, 1, [None; 4], 0)));
    w.catalog
        .artifacts
        .push((a_b, make_arti(0x0003, 2, [None; 4], 0)));
    register_projectile(&mut w, p_a, Some(a_a));
    register_projectile(&mut w, p_b, Some(a_b));
    add_held_object(&mut w, 70, p_a, 0);
    add_held_object(&mut w, 71, p_b, 2);
    let c = w.combat_mut(0);
    c.inventory.push(70);
    c.inventory.push(71);
    c.carried = 70;
    c.special = 0;
    w.monsters[0].mode = 8;
    w.monsters[0].anim_state = 0xbb;

    let (mut rng, mut sites) = (BungieRng::new(3), SiteCounts::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };
    w.carried_launched(0, None, &mut r).unwrap();
    assert_eq!(w.monsters[0].mode, 6);
    assert_eq!(w.combat(0).carried, 71);
    assert_eq!(w.combat(0).special, 1);
    assert_eq!(w.combat(0).inventory.objects(), &[71]);
    assert_eq!(w.monsters[0].anim_state, 0);
}

#[test]
fn recharge_target_checks_all_four_slots() {
    let mut w = setup_inventory_world();
    let r0 = FourCC(*b"rch0");
    let r1 = FourCC(*b"rch1");
    let r2 = FourCC(*b"rch2");
    let r3 = FourCC(*b"rch3");
    let other = FourCC(*b"othr");
    let p_book = FourCC(*b"book");
    let a_book = FourCC(*b"abok");
    w.catalog.artifacts.push((
        a_book,
        make_arti(0x0002_0001, 5, [Some(r0), Some(r1), Some(r2), Some(r3)], 0),
    ));
    register_projectile(&mut w, p_book, Some(a_book));
    add_held_object(&mut w, 80, p_book, 2);
    let c = w.combat_mut(0);
    c.inventory.push(80);
    c.carried = 80;
    c.special = 0;

    for tag in [r0, r1, r2, r3] {
        assert_eq!(w.recharge_target(0, tag).unwrap(), Some(80), "{tag}");
    }
    assert_eq!(w.recharge_target(0, other).unwrap(), None);
}

#[test]
fn special_launched_honors_flag_200000_above_1_8_3() {
    let mut w = setup_inventory_world();
    let p_heal = FourCC(*b"book");
    let a_heal = FourCC(*b"m&sh");
    w.catalog
        .artifacts
        .push((a_heal, make_arti(0x0020_000b, 1, [None; 4], 0)));
    register_projectile(&mut w, p_heal, Some(a_heal));
    add_held_object(&mut w, 90, p_heal, 1);
    let c = w.combat_mut(0);
    c.carried = 90;
    c.special = 0;
    w.monsters[0].anim_state = 0x1a;

    w.formation_globals.gameplay_version = game_options::GAMEPLAY_1_8_3;
    assert!(!w.special_launched(0, 0xbb).unwrap());
    assert_eq!(w.projectiles[0].object.charges, 1);

    w.formation_globals.gameplay_version = 0x73c;
    assert!(w.special_launched(0, 0xbb).unwrap());
    assert_eq!(w.projectiles[0].object.charges, 0);
    assert_ne!(w.combat(0).byte_8d & 8, 0);
}

#[test]
fn command_flags_resolves_artifact_attack_in_mode_8() {
    let mut w = setup_inventory_world();
    let p_book = FourCC(*b"book");
    let a_book = FourCC(*b"abok");
    w.catalog
        .artifacts
        .push((a_book, make_arti(0x0001, 5, [None; 4], 0x0004)));
    register_projectile(&mut w, p_book, Some(a_book));
    add_held_object(&mut w, 95, p_book, 5);
    let c = w.combat_mut(0);
    c.carried = 95;
    c.special = 0;
    w.monsters[0].mode = 8;
    w.monsters[0].anim_state = 0xbb;

    w.command_flags(&[0], false, false, false).unwrap();
    assert_eq!(w.monsters[0].mode, 6);
}

#[test]
fn timed_definition_artifact_counts_down_and_expires_to_own_definition() {
    let mut w = setup_inventory_world();
    w.formation_globals.gameplay_version = game_options::GAMEPLAY_1_8_5;
    let own_def = w.monster_definitions[0].clone();
    let mut alt_def = own_def.clone();
    alt_def.tag = FourCC(*b"altm");
    w.monster_definitions.push(alt_def);

    let p_morph = FourCC(*b"mrph");
    let a_morph = FourCC(*b"amrp");
    let mut raw = make_arti(0x0084, 1, [None; 4], 0);
    raw[0x32..0x34].copy_from_slice(&2i16.to_be_bytes());
    raw[0x98..0x9c].copy_from_slice(b"altm");
    w.catalog.artifacts.push((a_morph, raw));
    register_projectile(&mut w, p_morph, Some(a_morph));
    add_held_object(&mut w, 100, p_morph, 1);

    let c = w.combat_mut(0);
    c.inventory.push(100);
    c.carried = 100;
    let (mut rng, mut sites) = (BungieRng::new(7), SiteCounts::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };

    w.switch_monster_artifact(0, Some(0), &mut r).unwrap();
    assert_eq!(w.monsters[0].definition, 1);
    assert_eq!(w.combat(0).artifact_timer, 60);
    assert_eq!(w.projectiles[0].charge_time, 2);

    w.combat_mut(0).byte_8d = 0;
    w.tick_artifact_timer(0, true, &mut r).unwrap();
    assert_eq!(w.combat(0).artifact_timer, 59);
    assert_eq!(w.projectiles[0].charge_time, 1);
    assert_ne!(w.combat(0).byte_8d & 8, 0);

    w.combat_mut(0).artifact_timer = 15;
    w.tick_artifact_timer(0, false, &mut r).unwrap();
    assert_eq!(w.combat(0).artifact_timer, 15);
    assert_eq!(w.projectiles[0].charge_time, 1);

    w.combat_mut(0).artifact_timer = 1;
    w.tick_artifact_timer(0, true, &mut r).unwrap();
    assert_eq!(w.combat(0).inventory.len, 0);
    assert_eq!(w.combat(0).carried, 100);
    assert_eq!(w.combat(0).artifact_timer, 30);

    w.combat_mut(0).artifact_timer = 1;
    w.tick_artifact_timer(0, true, &mut r).unwrap();
    assert_eq!(w.combat(0).carried, -1);
    assert_eq!(w.combat(0).special, -1);
    assert_eq!(w.monsters[0].definition, 0);
    assert!(w.projectiles.is_empty());
}

#[test]
fn projectile_definition_indices_follow_load_order_and_ignore_live_spawn_despawn() {
    let mut w = setup_inventory_world();
    let p_z = FourCC(*b"prjz");
    let p_a = FourCC(*b"prja");
    let p_m = FourCC(*b"prjm");
    let p_live = FourCC(*b"live");
    let p_dyn = FourCC(*b"dyn0");

    register_projectile(&mut w, p_z, None);
    register_projectile(&mut w, p_a, None);
    register_projectile(&mut w, p_m, None);

    assert_eq!(w.projectile_definition_index(p_z), 0);
    assert_eq!(w.projectile_definition_index(p_a), 1);
    assert_eq!(w.projectile_definition_index(p_m), 2);
    assert_eq!(w.projectile_definition_by_index(0), Some(p_z));
    assert_eq!(w.projectile_definition_by_index(1), Some(p_a));
    assert_eq!(w.projectile_definition_by_index(2), Some(p_m));

    add_held_object(&mut w, 120, p_live, 1);
    assert_eq!(w.projectile_definition_index(p_z), 0);
    assert_eq!(w.projectile_definition_index(p_a), 1);
    assert_eq!(w.projectile_definition_index(p_m), 2);
    assert_eq!(w.projectile_definition_index(p_live), -1);

    w.projectiles.clear();
    assert_eq!(w.projectile_definition_index(p_z), 0);
    assert_eq!(w.projectile_definition_index(p_a), 1);
    assert_eq!(w.projectile_definition_index(p_m), 2);

    let dyn_idx = w.register_projectile_definition(p_dyn);
    assert_eq!(dyn_idx, 3);
    assert_eq!(w.projectile_definition_by_index(3), Some(p_dyn));
    assert_eq!(w.projectile_definition_index(p_z), 0);
    assert_eq!(w.projectile_definition_index(p_a), 1);
    assert_eq!(w.projectile_definition_index(p_m), 2);
}

#[test]
fn chained_unit_override_morph_preserves_original_collection_core_and_permutation() {
    let mut w = setup_inventory_world();
    w.formation_globals.gameplay_version = game_options::GAMEPLAY_1_8_5;

    let orig_coll = FourCC(*b"orig");
    let orig_core = FourCC(*b"cor0");
    let coll_a = FourCC(*b"cola");
    let core_a = FourCC(*b"cora");
    let unit_a = FourCC(*b"unia");
    let coll_b = FourCC(*b"colb");
    let core_b = FourCC(*b"corb");
    let unit_b = FourCC(*b"unib");

    let seqs = w.collections[&w.monsters[0].object.collection].clone();
    w.collections.insert(orig_coll, seqs.clone());
    w.collections.insert(coll_a, seqs.clone());
    w.collections.insert(coll_b, seqs);

    w.monsters[0].object.collection = orig_coll;
    w.monsters[0].object.core = Some(orig_core);
    w.monsters[0].object.permutation = 3;

    let base_def = w.monster_definitions[0].clone();
    let mut def_a = base_def.clone();
    def_a.tag = FourCC(*b"mnsa");
    def_a.ai.raw[4..8].copy_from_slice(&coll_a.0);
    let mut def_b = base_def.clone();
    def_b.tag = FourCC(*b"mnsb");
    def_b.ai.raw[4..8].copy_from_slice(&coll_b.0);
    w.monster_definitions.push(def_a);
    w.monster_definitions.push(def_b);

    w.artifact_units.insert(
        unit_a,
        crate::engine_rng::ArtifactUnitInfo {
            mons: FourCC(*b"mnsa"),
            core: core_a,
            collection: coll_a,
        },
    );
    w.artifact_units.insert(
        unit_b,
        crate::engine_rng::ArtifactUnitInfo {
            mons: FourCC(*b"mnsb"),
            core: core_b,
            collection: coll_b,
        },
    );
    w.unit_rows.insert(
        (u32::from_be_bytes(unit_a.0), 0),
        crate::engine_rng::UnitRow {
            owner: 0,
            custom_core: false,
        },
    );
    w.unit_rows.insert(
        (u32::from_be_bytes(unit_b.0), 0),
        crate::engine_rng::UnitRow {
            owner: 0,
            custom_core: false,
        },
    );

    let mut arti_a = make_arti(0x0008_0084, 1, [None; 4], 0);
    arti_a[0x98..0x9c].copy_from_slice(&unit_a.0);
    let mut arti_b = make_arti(0x0008_0084, 1, [None; 4], 0);
    arti_b[0x98..0x9c].copy_from_slice(&unit_b.0);
    w.catalog.artifacts.push((FourCC(*b"arta"), arti_a));
    w.catalog.artifacts.push((FourCC(*b"artb"), arti_b));

    let (mut rng, mut sites) = (BungieRng::new(11), SiteCounts::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };

    w.combat_mut(0).special = 0;
    w.change_monster_definition(0, 1, &mut r).unwrap();
    assert_eq!(w.monsters[0].object.collection, coll_a);
    assert_eq!(w.monsters[0].object.core, Some(core_a));
    assert_eq!(w.monsters[0].object.permutation, 0);

    w.combat_mut(0).special = 1;
    w.change_monster_definition(0, 2, &mut r).unwrap();
    assert_eq!(w.monsters[0].object.collection, coll_b);
    assert_eq!(w.monsters[0].object.core, Some(core_b));
    assert_eq!(w.monsters[0].object.permutation, 0);
    let saved = w.morphed_units.get(&0).expect("morphed state");
    assert_eq!(saved.original_collection, orig_coll);
    assert_eq!(saved.original_core, Some(orig_core));
    assert_eq!(saved.original_permutation, 3);

    w.combat_mut(0).special = -1;
    w.change_monster_definition(0, 0, &mut r).unwrap();
    assert_eq!(w.monsters[0].object.collection, orig_coll);
    assert_eq!(w.monsters[0].object.core, Some(orig_core));
    assert_eq!(w.monsters[0].object.permutation, 3);
    assert!(!w.morphed_units.contains_key(&0));
}

#[test]
fn clone_for_checkpoint_skips_immutable_tables_and_shares_cells_cow() {
    let mut w = setup_inventory_world();
    register_projectile(&mut w, FourCC(*b"prja"), None);
    w.key_points.insert(FourCC(*b"col0"), vec![vec![[1, 2, 3]]]);

    let cp = w.clone_for_checkpoint();
    assert!(cp.catalog.projectiles.is_empty());
    assert!(cp.collections.is_empty());
    assert!(cp.key_points.is_empty());
    assert!(w.cells.ptr_eq(&cp.cells));
    assert!(w.heights.ptr_eq(&cp.heights));

    w.cells.flags[0] ^= 0x100;
    assert!(!w.cells.ptr_eq(&cp.cells));
    assert_ne!(w.cells.flags[0], cp.cells.flags[0]);
    assert!(w.heights.ptr_eq(&cp.heights));

    w.heights[0].0 = w.heights[0].0.wrapping_add(17);
    assert!(!w.heights.ptr_eq(&cp.heights));
    assert_ne!(w.heights[0].0, cp.heights[0].0);
}

fn push_alt_monster_definition(w: &mut EngineWorld, tag: FourCC, speed: i16) -> usize {
    let mut alt_def = w.monster_definitions[0].clone();
    alt_def.tag = tag;
    alt_def.speed = speed;
    alt_def.ai.raw[0x56..0x58].copy_from_slice(&speed.to_be_bytes());
    let idx = w.monster_definitions.len();
    w.monster_definitions.push(alt_def);
    idx
}

#[test]
fn change_definition_succeeds_on_recycled_slot_without_mover_in_mode_1() {
    let mut w = setup_inventory_world();
    w.formation_globals.gameplay_version = game_options::GAMEPLAY_1_8_5;
    let alt_idx = push_alt_monster_definition(&mut w, FourCC(*b"altm"), 25);
    w.monsters[0].mode = 1;
    w.movers[0] = None;
    assert!(!w.movers.is_empty());

    let (mut rng, mut sites) = (BungieRng::new(13), SiteCounts::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };
    w.change_monster_definition(0, alt_idx, &mut r).unwrap();
    assert_eq!(w.monsters[0].definition, alt_idx);
    assert_eq!(w.monsters[0].speed, 25);
    assert!(w.movers[0].is_none());
}

#[test]
fn change_definition_succeeds_without_mover_in_modes_11_to_14_above_1_5_1() {
    let (mut rng, mut sites) = (BungieRng::new(14), SiteCounts::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };
    for mode in 11..=14u8 {
        let mut w = setup_inventory_world();
        w.formation_globals.gameplay_version = game_options::GAMEPLAY_1_8_5;
        let alt_idx = push_alt_monster_definition(&mut w, FourCC(*b"altm"), 25);
        w.monsters[0].mode = mode;
        w.movers[0] = None;

        w.change_monster_definition(0, alt_idx, &mut r).unwrap();
        assert_eq!(w.monsters[0].definition, alt_idx, "mode {mode}");
        assert!(w.movers[0].is_none(), "mode {mode}");
    }
}

#[test]
fn change_definition_rejects_missing_mover_in_active_mode() {
    let mut w = setup_inventory_world();
    w.formation_globals.gameplay_version = game_options::GAMEPLAY_1_8_5;
    let alt_idx = push_alt_monster_definition(&mut w, FourCC(*b"altm"), 25);
    w.monsters[0].mode = 4;
    w.movers[0] = None;

    let (mut rng, mut sites) = (BungieRng::new(15), SiteCounts::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };
    let err = w.change_monster_definition(0, alt_idx, &mut r).unwrap_err();
    assert_eq!(err.site, draw_site::CHANGE_DEFINITION_NO_MOVER);
}

#[test]
fn change_definition_restores_mover_on_collection_error() {
    let mut w = setup_inventory_world();
    w.formation_globals.gameplay_version = game_options::GAMEPLAY_1_8_5;
    let alt_idx = push_alt_monster_definition(&mut w, FourCC(*b"altm"), 25);
    w.monsters[0].object.collection = FourCC(*b"miss");
    assert!(w.movers[0].is_some());

    let (mut rng, mut sites) = (BungieRng::new(16), SiteCounts::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };
    let err = w.change_monster_definition(0, alt_idx, &mut r).unwrap_err();
    assert_eq!(err.site, draw_site::CHANGE_DEFINITION_COLLECTION);
    assert!(w.movers[0].is_some());
}

#[test]
fn update_monsters_artifact_timer_expiry_updates_inflight_mover_in_walking_mode() {
    let mut w = setup_inventory_world();
    w.formation_globals.gameplay_version = game_options::GAMEPLAY_1_8_5;
    w.monsters[1].identifier = 0;
    let own_tag = w.monster_definitions[0].tag;
    let own_speed = w.monster_definitions[0].speed;
    let alt_tag = FourCC(*b"altm");
    let alt_idx = push_alt_monster_definition(&mut w, alt_tag, 25);

    let p_morph = FourCC(*b"mrph");
    let a_morph = FourCC(*b"amrp");
    let mut raw = make_arti(0x0084, 1, [None; 4], 0);
    raw[0x32..0x34].copy_from_slice(&1i16.to_be_bytes());
    raw[0x98..0x9c].copy_from_slice(&alt_tag.0);
    w.catalog.artifacts.push((a_morph, raw));
    register_projectile(&mut w, p_morph, Some(a_morph));
    add_held_object(&mut w, 100, p_morph, 1);

    let c = w.combat_mut(0);
    c.carried = 100;
    let (mut rng, mut sites) = (BungieRng::new(17), SiteCounts::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };

    w.switch_monster_artifact(0, Some(0), &mut r).unwrap();
    assert_eq!(w.monsters[0].definition, alt_idx);
    assert_eq!(w.movers[0].as_ref().unwrap().definition.tag, alt_tag);
    assert_eq!(w.movers[0].as_ref().unwrap().speed, 25);

    w.monsters[0].mode = 4;
    w.monsters[0].flags = 0;
    w.combat_mut(0).artifact_timer = 1;
    let mut host = crate::engine_attack::NoHost;
    w.update_monsters(&mut r, None, 0, &mut host).unwrap();

    assert_eq!(w.monsters[0].definition, 0);
    let mv = w.movers[0].as_ref().expect("mover returned to world");
    assert_eq!(mv.definition.tag, own_tag);
    assert_eq!(mv.speed, own_speed);
}

#[test]
fn pick_up_handler_updates_inflight_mover_on_definition_change() {
    let mut w = setup_inventory_world();
    w.formation_globals.gameplay_version = game_options::GAMEPLAY_1_8_5;
    let alt_tag = FourCC(*b"altm");
    let alt_idx = push_alt_monster_definition(&mut w, alt_tag, 25);

    let p_morph = FourCC(*b"mrph");
    let a_morph = FourCC(*b"amrp");
    let mut raw = make_arti(0x2004, 1, [None; 4], 0);
    raw[0x98..0x9c].copy_from_slice(&alt_tag.0);
    w.catalog.artifacts.push((a_morph, raw));
    register_projectile(&mut w, p_morph, Some(a_morph));
    add_held_object(&mut w, 105, p_morph, -1);
    w.projectiles[0].position = (10_000, 10_000);
    w.projectiles[0].facing = 0x1234;
    w.projectiles[0].object.flags = 0;

    w.monsters[0].mode = 10;
    w.monsters[0].object.anim_flags = 2;
    w.combat_mut(0).pick_up = (105, w.projectiles[0].identifier);

    let mut mv = w.movers[0].take().unwrap();
    mv.mode = crate::engine_move::MoveMode::PickingUp;

    let (mut rng, mut sites) = (BungieRng::new(18), SiteCounts::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };
    let mut actions = None;
    let mut host = crate::engine_attack::NoHost;
    let mut hooks = crate::engine_rng::WorldHooks {
        world: &mut w,
        actions: &mut actions,
        rng: &mut r,
        monster: 0,
        time: 0,
        host: &mut host,
    };
    hooks.pick_up_handler(&mut mv).unwrap();

    assert_eq!(w.monsters[0].definition, alt_idx);
    assert_eq!(mv.definition.tag, alt_tag);
    assert_eq!(mv.speed, 25);
    assert_eq!(mv.facing, 0x1234);
    assert!(w.movers[0].is_none());
}

#[test]
fn carried_launched_finish_via_with_mover_in_world_updates_inflight_mover_in_holding_mode() {
    let mut w = setup_inventory_world();
    w.formation_globals.gameplay_version = game_options::GAMEPLAY_1_8_5;
    let own_tag = w.monster_definitions[0].tag;
    let own_speed = w.monster_definitions[0].speed;
    let alt_tag = FourCC(*b"altm");
    let alt_idx = push_alt_monster_definition(&mut w, alt_tag, 25);

    let p_morph = FourCC(*b"mrph");
    let a_morph = FourCC(*b"amrp");
    let mut raw = make_arti(0x0007, 1, [None; 4], 0);
    raw[0x98..0x9c].copy_from_slice(&alt_tag.0);
    w.catalog.artifacts.push((a_morph, raw));
    register_projectile(&mut w, p_morph, Some(a_morph));
    add_held_object(&mut w, 110, p_morph, 1);

    let c = w.combat_mut(0);
    c.inventory.push(110);
    c.carried = 110;
    let (mut rng, mut sites) = (BungieRng::new(19), SiteCounts::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };
    w.switch_monster_artifact(0, Some(0), &mut r).unwrap();
    assert_eq!(w.monsters[0].definition, alt_idx);

    w.projectiles[0].object.charges = 0;
    w.monsters[0].mode = 6;
    w.carried_launched_prepare(0, None).unwrap();

    let mut mv = w.movers[0].take().unwrap();
    mv.mode = crate::engine_move::MoveMode::Holding;

    let mut actions = None;
    let mut host = crate::engine_attack::NoHost;
    let mut hooks = crate::engine_rng::WorldHooks {
        world: &mut w,
        actions: &mut actions,
        rng: &mut r,
        monster: 0,
        time: 0,
        host: &mut host,
    };
    hooks
        .with_mover_in_world(&mut mv, |world, rng| world.carried_launched_finish(0, rng))
        .unwrap();

    assert_eq!(w.monsters[0].definition, 0);
    assert_eq!(mv.definition.tag, own_tag);
    assert_eq!(mv.speed, own_speed);
    assert!(w.movers[0].is_none());
}

#[test]
fn with_mover_in_world_does_not_clobber_mover_when_creation_seq_changes() {
    let mut w = setup_inventory_world();
    let mut mv = w.movers[0].take().unwrap();
    mv.x = 12_345;

    let (mut rng, mut sites) = (BungieRng::new(20), SiteCounts::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };
    let mut actions = None;
    let mut host = crate::engine_attack::NoHost;
    let mut hooks = crate::engine_rng::WorldHooks {
        world: &mut w,
        actions: &mut actions,
        rng: &mut r,
        monster: 0,
        time: 0,
        host: &mut host,
    };
    hooks.with_mover_in_world(&mut mv, |world, _| {
        world.movers[0].as_mut().unwrap().x = 99_999;
        world.bump_monster_creation_seq(0);
    });

    assert_eq!(mv.x, 12_345);
    assert_eq!(w.movers[0].as_ref().unwrap().x, 99_999);
}

#[test]
fn switch_monster_artifact_flag_4_without_becomes_tag_uses_raw_index() {
    let mut w = setup_inventory_world();
    w.formation_globals.gameplay_version = game_options::GAMEPLAY_1_8_5;
    let alt_tag = FourCC(*b"altm");
    let alt_idx = push_alt_monster_definition(&mut w, alt_tag, 25);

    let p_relic = FourCC(*b"prlc");
    let a_relic = FourCC(*b"arlc");
    let mut raw = make_arti(0x05e5, 1, [None; 4], 0);
    raw[0x30..0x32].copy_from_slice(&(alt_idx as i16).to_be_bytes());
    raw[0x32..0x34].copy_from_slice(&190i16.to_be_bytes());
    raw[0x98..0x9c].copy_from_slice(&[0xff; 4]);
    w.catalog.artifacts.push((a_relic, raw));
    register_projectile(&mut w, p_relic, Some(a_relic));
    add_held_object(&mut w, 120, p_relic, 1);

    w.combat_mut(0).carried = 120;
    let (mut rng, mut sites) = (BungieRng::new(21), SiteCounts::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };

    w.switch_monster_artifact(0, Some(0), &mut r).unwrap();
    assert_eq!(w.monsters[0].definition, alt_idx);
    assert_eq!(w.combat(0).artifact_timer, 190 * 30);

    let a_oob = FourCC(*b"aoob");
    let p_oob = FourCC(*b"poob");
    let mut oob_raw = make_arti(0x05e5, 1, [None; 4], 0);
    oob_raw[0x30..0x32].copy_from_slice(&99i16.to_be_bytes());
    oob_raw[0x98..0x9c].copy_from_slice(&[0xff; 4]);
    w.catalog.artifacts.push((a_oob, oob_raw));
    register_projectile(&mut w, p_oob, Some(a_oob));
    add_held_object(&mut w, 121, p_oob, 1);
    w.combat_mut(0).carried = 121;
    let err = w
        .switch_monster_artifact(0, Some(1), &mut r)
        .expect_err("out-of-range raw +0x30 should halt");
    assert_eq!(err.site, draw_site::SWITCH_ARTIFACT_WITHOUT_UNIT);
}

#[test]
fn switch_monster_artifact_flag_4_unloaded_becomes_tag_clears_flag_4() {
    let mut w = setup_inventory_world();
    w.formation_globals.gameplay_version = game_options::GAMEPLAY_1_8_5;
    let alt_tag = FourCC(*b"altm");
    let alt_idx = push_alt_monster_definition(&mut w, alt_tag, 25);

    let p_miss = FourCC(*b"pmis");
    let a_miss = FourCC(*b"amis");
    let mut raw = make_arti(0x0084, 1, [None; 4], 0);
    raw[0x30..0x32].copy_from_slice(&(alt_idx as i16).to_be_bytes());
    raw[0x32..0x34].copy_from_slice(&10i16.to_be_bytes());
    raw[0x98..0x9c].copy_from_slice(b"miss");
    w.catalog.artifacts.push((a_miss, raw));
    register_projectile(&mut w, p_miss, Some(a_miss));
    add_held_object(&mut w, 122, p_miss, 1);
    w.combat_mut(0).carried = 122;

    let (mut rng, mut sites) = (BungieRng::new(22), SiteCounts::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };

    w.switch_monster_artifact(0, Some(0), &mut r).unwrap();
    assert_eq!(w.monsters[0].definition, 0);
    assert_eq!(w.combat(0).artifact_timer, 0);

    let p_unit_fb = FourCC(*b"pufb");
    let a_unit_fb = FourCC(*b"aufb");
    let mut fb_raw = make_arti(0x0008_0004, 1, [None; 4], 0);
    fb_raw[0x98..0x9c].copy_from_slice(&alt_tag.0);
    w.catalog.artifacts.push((a_unit_fb, fb_raw));
    register_projectile(&mut w, p_unit_fb, Some(a_unit_fb));
    add_held_object(&mut w, 123, p_unit_fb, 1);
    w.combat_mut(0).carried = 123;

    w.switch_monster_artifact(0, Some(1), &mut r).unwrap();
    assert_eq!(w.monsters[0].definition, alt_idx);
}

#[test]
fn calculate_monster_speed_flag_1004_handles_missing_and_unloaded_becomes() {
    let mut w = setup_inventory_world();
    w.formation_globals.gameplay_version = game_options::GAMEPLAY_1_8_5;
    let orig_speed = w.monsters[0].speed;
    let slow_speed = orig_speed.saturating_sub(20).max(1);
    let alt_tag = FourCC(*b"slow");
    let alt_idx = push_alt_monster_definition(&mut w, alt_tag, slow_speed);

    let p_skip = FourCC(*b"pskp");
    let a_skip = FourCC(*b"askp");
    let mut skip_raw = make_arti(0x1004, 1, [None; 4], 0);
    skip_raw[0x30..0x32].copy_from_slice(&(-1i16).to_be_bytes());
    skip_raw[0x98..0x9c].copy_from_slice(&[0xff; 4]);
    w.catalog.artifacts.push((a_skip, skip_raw));
    register_projectile(&mut w, p_skip, Some(a_skip));
    add_held_object(&mut w, 130, p_skip, 1);

    let p_unloaded = FourCC(*b"punl");
    let a_unloaded = FourCC(*b"aunl");
    let mut unl_raw = make_arti(0x0008_1004, 1, [None; 4], 0);
    unl_raw[0x98..0x9c].copy_from_slice(b"miss");
    w.catalog.artifacts.push((a_unloaded, unl_raw));
    register_projectile(&mut w, p_unloaded, Some(a_unloaded));
    add_held_object(&mut w, 131, p_unloaded, 1);

    w.combat_mut(0).inventory.push(130);
    w.combat_mut(0).inventory.push(131);
    w.calculate_monster_speed(0).unwrap();
    assert_eq!(w.monsters[0].speed, orig_speed);

    let p_raw = FourCC(*b"praw");
    let a_raw = FourCC(*b"araw");
    let mut raw_idx = make_arti(0x1004, 1, [None; 4], 0);
    raw_idx[0x30..0x32].copy_from_slice(&(alt_idx as i16).to_be_bytes());
    raw_idx[0x98..0x9c].copy_from_slice(&[0xff; 4]);
    w.catalog.artifacts.push((a_raw, raw_idx));
    register_projectile(&mut w, p_raw, Some(a_raw));
    add_held_object(&mut w, 132, p_raw, 1);

    w.combat_mut(0).inventory.push(132);
    w.calculate_monster_speed(0).unwrap();
    assert_eq!(w.monsters[0].speed, slow_speed);
    assert_eq!(w.movers[0].as_ref().unwrap().speed, slow_speed);

    let p_oob = FourCC(*b"poob");
    let a_oob = FourCC(*b"aoob");
    let mut oob_raw = make_arti(0x1004, 1, [None; 4], 0);
    oob_raw[0x30..0x32].copy_from_slice(&99i16.to_be_bytes());
    oob_raw[0x98..0x9c].copy_from_slice(&[0xff; 4]);
    w.catalog.artifacts.push((a_oob, oob_raw));
    register_projectile(&mut w, p_oob, Some(a_oob));
    add_held_object(&mut w, 133, p_oob, 1);

    w.combat_mut(0).inventory.push(133);
    let err = w
        .calculate_monster_speed(0)
        .expect_err("out-of-range raw +0x30 should halt");
    assert_eq!(err.site, draw_site::SPEED_ARTIFACT_WITHOUT_UNIT);
}

#[test]
fn give_object_at_ignores_ball_object() {
    let mut w = setup_inventory_world();
    let mut ball = crate::engine_rng::EngineObject::new(140, FourCC::new(*b"ball"));
    ball.identifier = 19;
    ball.kind = crate::flags::OBJECT_KIND_FLAG;
    ball.flags = 0x10_0000;
    w.scenery.push(crate::engine_rng::EngineScenery {
        marker: 0,
        identifier: 19,
        first_draw: 0,
        object: ball,
        position: (0, 0),
        facing: 0,
        projectile: None,
        scenery_flags: 0,
        deleted: false,
        cell_link: 1,
    });

    assert_eq!(w.monster_could_pick_up_object(0, 140, 19).unwrap(), 3);

    let (mut rng, mut sites) = (BungieRng::new(1), SiteCounts::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };
    assert_eq!(w.give_object_at(0, 140, 19, &mut r).unwrap(), 0);
    assert_eq!(w.combat(0).carried, -1);
    assert!(w.combat(0).inventory.is_empty());
    assert!(!w.scenery[0].deleted);
}

#[test]
fn change_monster_definition_flushes_pending_orders_before_entering_idle() {
    let mut w = setup_inventory_world();
    w.formation_globals.gameplay_version = game_options::GAMEPLAY_1_8_5;
    let alt_idx = push_alt_monster_definition(&mut w, FourCC(*b"altm"), 30);
    w.monsters[0].mode = 1;
    w.pending_orders.push(crate::map_actions::MovementOrder {
        monster: 0,
        waypoints: vec![(10_000, 10_000)],
        flags: 0,
        facing: 0x1000,
        action: -2,
    });

    let (mut rng, mut sites) = (BungieRng::new(7), SiteCounts::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };
    w.change_monster_definition(0, alt_idx, &mut r).unwrap();

    assert!(w.pending_orders.is_empty());
    assert!(w.movers[0].as_ref().unwrap().waypoints.is_empty());
    assert_eq!(w.monsters[0].flags & 0x22, 0);
}
