use super::{EngineRng, WorldHooks, hit::class_1_flees_flag_8};
use crate::engine_damage::DamageInfo;
use crate::engine_move::{EngineMover, MoveMode};
use crate::engine_rng::EngineWorld;
use mandrake_tag::projectile::DamageDefinition;

fn hit_world() -> (EngineWorld, EngineMover) {
    let mut w = crate::collide::tests::world((10_000, 10_000), (20_000, 20_000));
    w.formation_globals.gameplay_version = 0x726;
    w.movers = vec![None, None];
    w.monsters[0].object.max_vitality = 0x100;
    w.monsters[0].object.vitality = 0x100;
    let mut mv = crate::collide::tests::mover((10_000, 10_000), (0, 0));
    mv.mode = MoveMode::Idle;
    w.monsters[0].mode = 1;
    (w, mv)
}

fn with_hooks<R>(
    w: &mut EngineWorld,
    f: impl FnOnce(&mut WorldHooks<'_, '_>) -> R,
) -> (R, mandrake_math::BungieRng) {
    let (mut rng, mut sites) = (mandrake_math::BungieRng::new(5), Default::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };
    let mut actions = None;
    let mut h = WorldHooks {
        world: w,
        actions: &mut actions,
        rng: &mut r,
        monster: 0,
        time: 0,
        host: &mut crate::engine_attack::NoHost,
    };
    let out = f(&mut h);
    (out, rng)
}

fn damage(damage_type: i16) -> DamageDefinition {
    DamageDefinition {
        damage_type,
        flags: 0,
        damage_lower_bound: 0x40,
        damage_delta: 0,
        radius_lower_bound: 0,
        radius_delta: 0,
        word_0c: 0,
        word_0e: 0,
    }
}

fn info(amount: i16) -> DamageInfo {
    let mut i = DamageInfo::new(crate::statistics::UnitRef(-1), 1, 10_001);
    i.amount = amount;
    i.group = Some(mandrake_common::FourCC::new(*b"grup"));
    i
}

#[test]
fn damage_type_2_stuns_for_the_amount() {
    let (mut w, mut mv) = hit_world();
    let mut i = info(0x80);
    let (r, rng) = with_hooks(&mut w, |h| {
        h.accelerate_monster(Some(&mut mv), &damage(2), &mut i)
    });
    r.unwrap();
    assert_eq!(rng.state, mandrake_math::BungieRng::new(5).state);
    assert_eq!((w.monsters[0].mode, mv.mode), (12, MoveMode::Stunned));
    assert_eq!(w.monsters[0].anim_state, 0xff);
    assert_eq!(mv.pose_timer, (0x80 * 30) >> 8);
    assert_eq!((i.flags & 1, i.group), (1, None));
    assert_eq!(w.monsters[0].object.vitality, 0x100, "no damage_object");
    assert_eq!(w.combat(0).attacker, 1);

    let mut i = info(0x100);
    with_hooks(&mut w, |h| {
        h.accelerate_monster(Some(&mut mv), &damage(2), &mut i)
    })
    .0
    .unwrap();
    assert_eq!(mv.pose_timer, (0x80 * 30) >> 8);
    assert_eq!(i.flags, 0);

    let (mut w, mut mv) = hit_world();
    w.monsters[0].mode = 8;
    w.monsters[0].anim_state = 0xff;
    w.monsters[0].flags = 0x9002 | 0x19;
    w.monsters[0].flags_8 = 0x4_0000;
    let mut i = info(0x100);
    with_hooks(&mut w, |h| {
        h.accelerate_monster(Some(&mut mv), &damage(2), &mut i)
    })
    .0
    .unwrap();
    assert_eq!(w.monsters[0].flags_8 & 0x4_0000, 0);
    assert_eq!(w.monsters[0].mode, 12);
    assert_eq!(mv.pose_timer, 30);
}

#[test]
fn the_stun_ends_by_the_shading_slot() {
    for (slot, mode, state) in [(1u8, 13u8, 0x16u8), (2, 14, 0x18), (0, 1, 0x1a)] {
        let (mut w, mut mv) = hit_world();
        let mut i = info(0x100);
        with_hooks(&mut w, |h| {
            h.accelerate_monster(Some(&mut mv), &damage(2), &mut i)
                .unwrap();
            h.stunned_handler(&mut mv).unwrap();
        });
        assert_eq!(w.monsters[0].mode, 12);
        w.monsters[0].object.shading_slot = slot;
        mv.pose_timer = -1;
        with_hooks(&mut w, |h| h.stunned_handler(&mut mv).unwrap());
        assert_eq!(w.monsters[0].mode, mode, "slot {slot}");
        if slot != 0 {
            assert_eq!(w.monsters[0].anim_state, state, "slot {slot}");
        }
    }
}

#[test]
fn damage_type_6_needs_the_modifier() {
    let (mut w, mut mv) = hit_world();
    let mut i = info(0x80);
    with_hooks(&mut w, |h| {
        h.accelerate_monster(Some(&mut mv), &damage(6), &mut i)
    })
    .0
    .unwrap();
    assert_eq!(w.monsters[0].mode, 1);
    assert_eq!(i.flags, 0);

    w.monster_definitions[0].object_modifiers[6] = 0x100;
    with_hooks(&mut w, |h| {
        h.accelerate_monster(Some(&mut mv), &damage(6), &mut i)
    })
    .0
    .unwrap();
    assert_eq!((w.monsters[0].mode, w.monsters[0].anim_state), (13, 0x15));
    assert_eq!((i.flags & 1, i.group), (1, None));
    assert_eq!(w.monsters[0].object.vitality, 0x100, "no damage_object");

    let mut i = info(0x80);
    with_hooks(&mut w, |h| {
        h.accelerate_monster(Some(&mut mv), &damage(6), &mut i)
    })
    .0
    .unwrap();
    assert_eq!(i.flags, 0);
}

#[test]
fn the_hit_modifiers_pass_over_artifacts_of_flag_4() {
    let (mut w, _) = hit_world();
    w.monster_definitions[0].object_modifiers[6] = 7;
    let arti = |flags: u32, monster: [u8; 4]| {
        let mut raw = vec![0u8; 0x60];
        raw[0..4].copy_from_slice(&flags.to_be_bytes());
        raw[4..8].copy_from_slice(&monster);
        raw[0x34 + 12..0x34 + 14].copy_from_slice(&9i16.to_be_bytes());
        (mandrake_common::FourCC::new(*b"arti"), raw)
    };
    let own = w.monster_definitions[0].tag.0;
    w.combat_mut(0).special = 0;
    for (flags, monster, want) in [
        (0u32, [0xff; 4], 9),
        (4, *b"othr", 7),
        (0x14, [0xff; 4], 7),
        (0x14, own, 7),
        (0x14, *b"othr", 9),
        (0x1_0000, [0xff; 4], 7),
    ] {
        w.catalog.artifacts = vec![arti(flags, monster)];
        assert_eq!(
            w.hit_effect_modifiers(0).unwrap()[6],
            want,
            "flags {flags:#x}"
        );
    }
}

#[test]
fn a_monster_is_made_again_by_its_marker_or_the_option() {
    let (mut w, _) = hit_world();
    assert!(!w.made_again(0, 0x80));
    assert!(w.made_again(0, 0x20));
    assert!(w.made_again(0, 0xa0));
    w.monsters[0].flags_8 = 0x1000;
    assert!(w.made_again(0, 0x20));
    w.formation_globals.gameplay_version = 0x69f;
    assert!(!w.made_again(0, 0x20));
    w.game_options = 0x10_0000;
    assert!(!w.made_again(0, 0));
    w.monsters[0].flags_8 = 0;
    assert!(w.made_again(0, 0));
}

#[test]
fn kill_monster_has_no_inventory_to_drop() {
    let (mut w, _) = hit_world();
    w.monster_definitions[0].inventory = Some(mandrake_common::FourCC::new(*b"invt"));
    with_hooks(&mut w, |h| h.kill_monster()).0.unwrap();
    assert_eq!(w.monsters[0].identifier, 0);
}

#[test]
fn the_mode_13_body_is_tested_on_the_top_byte_of_plus_8() {
    assert!(super::kill_body_in_mode_13(0, 13));
    assert!(super::kill_body_in_mode_13(0x200, 13));
    assert!(!super::kill_body_in_mode_13(0x200_0000, 13));
    assert!(!super::kill_body_in_mode_13(0, 4));
}

#[test]
fn class_1_flees_by_the_game_options_and_the_damage_type() {
    assert!(!class_1_flees_flag_8(100, 100, 0, 5));
    assert!(class_1_flees_flag_8(101, 100, 0, 0));
    assert!(!class_1_flees_flag_8(101, 100, 0x20_0000, 0));
    assert!(!class_1_flees_flag_8(101, 100, 0x40_0000, 8));
    assert!(class_1_flees_flag_8(101, 100, 0x60_0000, 5));
}

#[test]
fn losing_a_target_keeps_what_the_record_got_since_the_movers_update() {
    let mut w = crate::collide::tests::world((10_000, 10_000), (20_000, 20_000));
    w.monsters[1].mode = 8;
    w.monsters[1].flags = 0x90a8;
    w.monsters[1].flags_8 = 0x10_0100;
    w.combat_mut(1).target = 0;
    let stale = crate::collide::tests::mover((20_000, 20_000), (0, 0));
    w.movers = vec![None, Some(stale)];
    let (mut rng, mut sites) = (mandrake_math::BungieRng::new(5), Default::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };
    let mut actions = None;
    let mut h = WorldHooks {
        world: &mut w,
        actions: &mut actions,
        rng: &mut r,
        monster: 0,
        time: 0,
        host: &mut crate::engine_attack::NoHost,
    };
    h.retarget_after_death(0).unwrap();
    let m = &w.monsters[1];
    assert_eq!(
        m.flags & 0x20a8,
        0xa0,
        "the target bit goes, 0x20 and 0x80 stay"
    );
    assert_eq!(m.flags_8 & 0x10_0000, 0x10_0000);
    assert_eq!(w.combat(1).target, -1);
}

fn homing_flight_record(
    id: u32,
    owner_monster: i16,
    target_monster: i16,
    target: Option<u32>,
) -> Box<crate::projectiles::FlightProjectile> {
    let mut raw = vec![0u8; 256];
    raw[0x5a..0x5c].copy_from_slice(&16u16.to_be_bytes());
    let proj = mandrake_tag::ProjectileDefinition::from_bytes(
        mandrake_common::FourCC::new(*b"maeb"),
        &raw,
    )
    .unwrap();
    let mut def = crate::projectiles::FlightDefinition::new(
        &proj,
        mandrake_tag::object::ObjectPhysics::default(),
        mandrake_tag::SequenceWorldBounds::default(),
    );
    def.flags |= 2;
    let desc = crate::projectiles::LaunchDescriptor {
        flags: 0,
        position: [10_000, 10_000, 500],
        velocity: [100, 0, 0],
        facing: 0,
        elevation: 0,
        owner_object: -1,
    };
    let mut p =
        crate::projectiles::FlightProjectile::launch(id, &def, 0, target, &desc, 0, &mut |_| 0)
            .unwrap();
    p.owner_monster = owner_monster;
    p.target_monster = target_monster;
    p.homing_speed = 100;
    p.engine = true;
    Box::new(p)
}

#[test]
fn homing_projectile_tracks_panicked_target_and_clears_on_death() {
    let mut w = crate::collide::tests::world((10_000, 20_000), (20_000, 20_000));
    w.monsters[0].identifier = 10057;
    w.monsters[1].identifier = 10058;
    w.projectile_records
        .push(homing_flight_record(1, 1, 0, Some(10057)));
    let mut mv = crate::collide::tests::mover((10_000, 20_000), (0, 0));
    let (mut rng, mut sites) = (mandrake_math::BungieRng::new(7), Default::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };
    let mut actions = None;
    let mut h = WorldHooks {
        world: &mut w,
        actions: &mut actions,
        rng: &mut r,
        monster: 0,
        time: 0,
        host: &mut crate::engine_attack::NoHost,
    };
    h.panic_monster(Some(&mut mv)).unwrap();
    let renamed_id = h.world.monsters[0].identifier;
    assert_eq!(renamed_id, i16::MIN);
    assert_eq!(h.world.projectile_records[0].target_monster, 0);
    assert_eq!(
        h.world.projectile_records[0].target,
        crate::engine_rng::unit_key(renamed_id)
    );

    h.call_monster_died_procs(3).unwrap();
    assert_eq!(h.world.projectile_records[0].target_monster, -1);
    assert_eq!(h.world.projectile_records[0].target, None);
}

#[test]
fn homing_projectile_clears_target_when_owner_changes_with_rename() {
    let mut w = crate::collide::tests::world((10_000, 20_000), (20_000, 20_000));
    w.monsters[0].identifier = 10172;
    w.monsters[0].mode = 11;
    w.monsters[1].identifier = 10173;
    w.formation_globals.gameplay_version = mandrake_common::game_options::GAMEPLAY_1_8_5;
    w.projectile_records
        .push(homing_flight_record(1, 1, 0, Some(10172)));
    let mut mv = crate::collide::tests::mover((10_000, 20_000), (0, 0));
    let (mut rng, mut sites) = (mandrake_math::BungieRng::new(9), Default::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };
    let mut actions = None;
    let mut h = WorldHooks {
        world: &mut w,
        actions: &mut actions,
        rng: &mut r,
        monster: 0,
        time: 0,
        host: &mut crate::engine_attack::NoHost,
    };
    h.change_monster_owner(Some(&mut mv), -1, true).unwrap();
    assert_eq!(h.world.monsters[0].identifier, i16::MIN);
    assert_eq!(h.world.projectile_records[0].target_monster, -1);
    assert_eq!(h.world.projectile_records[0].target, None);
}

#[test]
fn detached_projectile_syncs_target_across_rename_and_death() {
    let mut w = crate::collide::tests::world((10_000, 20_000), (20_000, 20_000));
    w.monsters[0].identifier = 10220;
    w.monsters[1].identifier = 10221;
    let mut detached = homing_flight_record(2, 0, 0, Some(10220));
    w.updating_record_depth = 1;
    let died_start = w.died_monsters_during_reserved.len();

    w.rename_monster(0);
    w.sync_detached_projectile(&mut detached, died_start);
    assert_eq!(detached.target_monster, 0);
    assert_eq!(detached.target, crate::engine_rng::unit_key(i16::MIN));
    assert_eq!(detached.owner_monster, 0);

    let (mut rng, mut sites) = (mandrake_math::BungieRng::new(11), Default::default());
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };
    let mut actions = None;
    let mut h = WorldHooks {
        world: &mut w,
        actions: &mut actions,
        rng: &mut r,
        monster: 0,
        time: 0,
        host: &mut crate::engine_attack::NoHost,
    };
    h.call_monster_died_procs(3).unwrap();
    w.sync_detached_projectile(&mut detached, died_start);
    assert_eq!(detached.owner_monster, -1);
    assert_eq!(detached.target_monster, -1);
    assert_eq!(detached.target, None);
}

fn set_be16(raw: &mut [u8], offset: usize, value: i16) {
    let bytes = value.to_be_bytes();
    raw[offset] = bytes[0];
    raw[offset + 1] = bytes[1];
}

fn knockback_world(w44: i16, w46: u16, kb_seq: i16) -> (EngineWorld, EngineMover) {
    let (mut w, mv) = hit_world();
    w.mesh_cells = (128, 128);
    w.monsters[1].mode = 1;
    w.monsters[0].object.max_vitality = 0x400;
    w.monsters[0].object.vitality = 0x400;
    let def = &mut w.monster_definitions[0];
    def.flags |= 0x80_0000;
    def.object_modifiers = [0x100; 9];
    def.ai.hit_sequence = 0;
    set_be16(&mut def.ai.raw, 0x14, 0);
    set_be16(&mut def.ai.raw, 0x2c, kb_seq);
    set_be16(&mut def.ai.raw, 0x44, w44);
    set_be16(&mut def.ai.raw, 0x46, w46 as i16);
    set_be16(&mut def.ai.raw, 0x19e, 0x7fff);
    (w, mv)
}

#[test]
fn knockback_impulse_scales_by_type_and_zero_falls_back_to_flinching() {
    assert_eq!(super::knockback_impulse(0, 0x100, 0x40, 0xffff), 0xc000);
    assert_eq!(super::knockback_impulse(0, 0x100, 0x20, 0xffff), 0x6000);
    assert_eq!(super::knockback_impulse(0, 0x100, 0x80, 0xffff), 0xc000);
    assert_eq!(super::knockback_impulse(4, 0x100, 3, 0xffff), 0x2_4000);
    assert_eq!(super::knockback_impulse(5, 0x100, 9, 0xffff), 0x4_8000);
    assert_eq!(super::knockback_impulse(0, 0x100, 0x40, 0), 0);

    let (mut w, mut mv) = knockback_world(0, 0, -1);
    let mut dmg = damage(0);
    dmg.flags = 0;
    let mut i = info(0x100);
    i.magnitude = 0x40;
    i.point = [9_000, 10_000, 0];
    with_hooks(&mut w, |h| {
        h.accelerate_monster(Some(&mut mv), &dmg, &mut i)
    })
    .0
    .unwrap();
    assert_eq!((w.monsters[0].mode, mv.mode), (15, MoveMode::Flinching));
}

#[test]
fn knockback_enters_mode_16_steps_and_finishes_on_timer_and_collision() {
    let (mut w, mut mv) = knockback_world(0, 0xffff, 0);
    w.monsters[0].flags |= 0x4_4000;
    let dmg = damage(4);
    let mut i = info(0x200);
    i.magnitude = 6;
    i.point = [9_000, 10_000, 0];
    with_hooks(&mut w, |h| {
        h.accelerate_monster(Some(&mut mv), &dmg, &mut i)
    })
    .0
    .unwrap();
    assert_eq!((w.monsters[0].mode, mv.mode), (16, MoveMode::Knockback));
    assert_eq!(w.monsters[0].flags & 0x4_0000, 0);
    assert_eq!(mv.knockback_angle, 0);
    assert!(mv.knockback_timer > 0);
    assert!(mv.knockback_speed > 0);
    assert_eq!(mv.target, (128, 10_000));

    let speed_before = mv.knockback_speed;
    let timer_before = mv.knockback_timer;
    let x_before = mv.x;
    let (mut rng, mut sites) = (mandrake_math::BungieRng::new(7), Default::default());
    w.movers[0] = Some(mv);
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };
    w.update_monsters(&mut r, None, 1, &mut crate::engine_attack::NoHost)
        .unwrap();
    let mut mv = w.movers[0].take().unwrap();
    assert_eq!(mv.mode, MoveMode::Knockback);
    assert!(mv.x > x_before);
    assert_eq!(mv.knockback_speed, speed_before - 1);
    assert_eq!(mv.knockback_timer, timer_before - 1);

    let saved_speed = mv.knockback_speed;
    let saved_timer = mv.knockback_timer;
    let mut weak = info(0x20);
    weak.magnitude = 1;
    weak.point = [mv.x - 500, mv.y, 0];
    with_hooks(&mut w, |h| {
        h.accelerate_monster(Some(&mut mv), &dmg, &mut weak)
    })
    .0
    .unwrap();
    assert_eq!(mv.knockback_speed, saved_speed);
    assert_eq!(mv.knockback_timer, saved_timer);

    mv.knockback_timer = 0;
    w.movers[0] = Some(mv);
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };
    w.update_monsters(&mut r, None, 2, &mut crate::engine_attack::NoHost)
        .unwrap();
    let mv = w.movers[0].take().unwrap();
    assert_ne!(mv.mode, MoveMode::Knockback);
    assert_eq!(mv.knockback_speed, 0);
    assert_eq!(mv.knockback_timer, -1);
    assert_ne!(w.monsters[0].flags & crate::engine_move::NEW_LEG, 0);

    let (mut w, mut mv) = knockback_world(0, 0xffff, -1);
    w.monsters[0].flags |= 0x4000;
    let mut cells = crate::passability::MeshCells {
        width: 64,
        height: 64,
        flags: vec![0u16; 64 * 64],
        models: vec![-1i16; 64 * 64],
    };
    let wall_cell = ((mv.y >> 9) * 64 + ((mv.x >> 9) + 1)) as usize;
    cells.flags[wall_cell] = 0x11;
    w.cells = cells.clone().into();
    mv.passability.impassable = 1 << 1;
    w.monsters[0].impassable = 1 << 1;
    mv.x = ((mv.x >> 9) << 9) + 500;
    w.monsters[0].position = (mv.x, mv.y);
    mv.mode = MoveMode::Knockback;
    w.monsters[0].mode = 16;
    mv.knockback_angle = 0;
    mv.knockback_timer = 5;
    mv.knockback_speed = 64;
    w.movers[0] = Some(mv);
    let mut r = EngineRng {
        rng: &mut rng,
        sites: &mut sites,
    };
    w.update_monsters(&mut r, Some(&cells), 3, &mut crate::engine_attack::NoHost)
        .unwrap();
    let mv = w.movers[0].take().unwrap();
    assert_eq!((w.monsters[0].mode, mv.mode), (15, MoveMode::Flinching));
    assert_eq!(mv.knockback_speed, 0);
    assert_eq!(mv.knockback_timer, 4);
    assert_ne!(w.monsters[0].flags & crate::engine_move::NEW_LEG, 0);
}

#[test]
fn knockback_respects_uninterruptible_attack_flags() {
    let (mut w, mut mv) = knockback_world(0, 0xffff, 0);
    set_be16(&mut w.monster_definitions[0].ai.raw, 0x88, 1);
    w.monster_definitions[0]
        .ai
        .attacks
        .push(crate::attack_ai::AttackDefinition {
            flags: 0x100,
            miss_fraction: 0,
            projectile: None,
            minimum_range: 0,
            maximum_range: 0,
            sequences: [(1, 0); 4],
            repetitions: 1,
            velocity: 0,
            velocity_delta: 0,
            error: 0,
            error_experience: 0,
            recovery: 0,
            recovery_experience: 0,
            flags_3c: 0,
            mana: 0,
        });
    w.monsters[0].mode = 8;
    w.monsters[0].anim_state = 0;
    mv.mode = MoveMode::Attacking;
    let dmg = damage(4);
    let mut i = info(0x200);
    i.magnitude = 6;
    i.point = [9_000, 10_000, 0];
    with_hooks(&mut w, |h| {
        h.accelerate_monster(Some(&mut mv), &dmg, &mut i)
    })
    .0
    .unwrap();
    assert_eq!((w.monsters[0].mode, mv.mode), (8, MoveMode::Attacking));
}

#[test]
fn held_death_drops_inventory_and_carried_without_stopping() {
    let (mut w, mut mv) = hit_world();
    w.monsters[0].mode = 11;
    mv.mode = MoveMode::Held;
    w.monsters[0].object.vitality = -1;
    mv.pose_timer = -1;
    w.monster_definitions[0].held_vitality_multiplier = 0;

    let proj_tag = mandrake_common::FourCC::new(*b"artp");
    let art_tag = mandrake_common::FourCC::new(*b"arti");
    let mut art_bytes = vec![0u8; 0x9c];
    art_bytes[0..4].copy_from_slice(&0x400u32.to_be_bytes());
    art_bytes[0x18..0x1c].copy_from_slice(&proj_tag.0);
    w.catalog.artifacts.push((art_tag, art_bytes));
    let mut proj_raw = vec![0u8; 256];
    proj_raw[0x78..0x7c].copy_from_slice(&art_tag.0);
    w.catalog.insert_projectile(
        proj_tag,
        mandrake_tag::ProjectileDefinition::from_bytes(proj_tag, &proj_raw).unwrap(),
    );

    let mut inv_obj =
        crate::engine_rng::EngineObject::new(501, mandrake_common::FourCC::new(*b"col0"));
    inv_obj.kind = 4;
    inv_obj.identifier = 501;
    w.projectiles.push(crate::engine_rng::EngineProjectile {
        marker: 0,
        identifier: 501,
        definition: proj_tag,
        first_draw: 0,
        object: inv_obj,
        position: (10_000, 10_000),
        charge_time: 0,
        facing: 0,
        elevation: 0,
        cell_link: 1,
    });
    let mut carried_obj =
        crate::engine_rng::EngineObject::new(502, mandrake_common::FourCC::new(*b"col0"));
    carried_obj.kind = 4;
    carried_obj.identifier = 502;
    w.projectiles.push(crate::engine_rng::EngineProjectile {
        marker: 1,
        identifier: 502,
        definition: proj_tag,
        first_draw: 0,
        object: carried_obj,
        position: (10_000, 10_000),
        charge_time: 0,
        facing: 0,
        elevation: 0,
        cell_link: 2,
    });

    let c = w.combat_mut(0);
    c.inventory.len = 2;
    c.inventory.slots[0] = 501;
    c.inventory.slots[1] = 502;
    c.carried = 502;

    with_hooks(&mut w, |h| h.held_handler(&mut mv)).0.unwrap();
    assert_eq!(w.monsters[0].identifier, 0);
    assert!(w.projectiles.is_empty());
}

#[test]
fn conversion_skips_none_unit_and_handles_missing_victim_unit_row() {
    let (mut w, mut mv) = hit_world();
    w.monster_definitions[0].object_modifiers = [0x100; 9];
    w.monsters[0].owner = 0;
    w.players.teams = vec![
        crate::players::Team {
            flags: 0,
            players: 1,
            player: 0,
        },
        crate::players::Team {
            flags: 0,
            players: 1,
            player: 1,
        },
    ];
    w.players.players = vec![
        crate::players::Player {
            flags: 0,
            field_09: 0,
            team: 0,
            field_0b: 0,
            id: 0,
        },
        crate::players::Player {
            flags: 0,
            field_09: 0,
            team: 1,
            field_0b: 0,
            id: 1,
        },
    ];

    let dmg = damage(11);
    let mut none_info = info(0x100);
    none_info.unit = crate::statistics::UnitRef::NONE;
    with_hooks(&mut w, |h| {
        h.accelerate_monster(Some(&mut mv), &dmg, &mut none_info)
    })
    .0
    .unwrap();
    assert_eq!(w.monsters[0].owner, 0);

    w.statistics.units.push(crate::statistics::UnitRow {
        tag: u32::from_be_bytes(*b"unit"),
        owner: 0,
        custom: false,
        mons: 0,
        mons_tag: u32::from_be_bytes(*b"mons"),
        costs: None,
        totals: Default::default(),
        deleted: false,
    });
    w.statistics.units.push(crate::statistics::UnitRow {
        tag: u32::from_be_bytes(*b"unit"),
        owner: 1,
        custom: false,
        mons: 0,
        mons_tag: u32::from_be_bytes(*b"mons"),
        costs: None,
        totals: Default::default(),
        deleted: false,
    });
    let mut valid_info = info(0x100);
    valid_info.unit = crate::statistics::UnitRef(1);
    w.statistics.units[1].mons = 99;
    with_hooks(&mut w, |h| {
        h.accelerate_monster(Some(&mut mv), &dmg, &mut valid_info)
    })
    .0
    .unwrap();
    assert_eq!(w.monsters[0].owner, 0);

    w.statistics.units[1].mons = 0;
    w.statistics
        .monster_created(0, 0, Default::default(), 0x100, 0);
    with_hooks(&mut w, |h| {
        h.accelerate_monster(Some(&mut mv), &dmg, &mut valid_info)
    })
    .0
    .unwrap();
    assert_eq!(w.monsters[0].owner, 1);
}

#[test]
fn killer_taunt_self_kill_uses_in_flight_mover_without_no_mover() {
    let (mut w, mut mv) = hit_world();
    w.game_type = 12;
    w.monster_definitions[0].object_modifiers = [0x100; 9];
    w.monsters[0].flags_8 |= 0x6000;
    w.monsters[0].mode = 1;
    w.monsters[0].object.vitality = 0x10;
    w.monsters[0].object.max_vitality = 0x100;
    w.movers = vec![None, None];
    w.active_mover_monster = Some(0);
    let mut i = info(0x200);
    i.attacker = 0;
    i.attacker_id = w.monsters[0].identifier;
    let dmg = damage(0);
    with_hooks(&mut w, |h| {
        h.accelerate_monster(Some(&mut mv), &dmg, &mut i)
    })
    .0
    .unwrap();
    assert!(i.killed.is_some());
    assert_eq!(mv.mode, MoveMode::Taunting);
    assert_eq!(w.monsters[0].mode, MoveMode::Taunting.byte());
}

#[test]
fn held_drain_death_updates_unit_statistics() {
    let (mut w, mut mv) = hit_world();
    w.players.players = vec![
        crate::players::Player {
            flags: 0,
            field_09: 0,
            team: 0,
            field_0b: 0,
            id: 0,
        },
        crate::players::Player {
            flags: 0,
            field_09: 0,
            team: 1,
            field_0b: 1,
            id: 1,
        },
    ];
    w.monsters[0].owner = 0;
    w.monsters[0].team = 0;
    w.monsters[0].object.vitality = -1;
    w.monsters[0].object.max_vitality = 0x100;
    w.monsters[1].owner = 1;
    w.monsters[1].team = 1;
    w.monster_definitions[0].held_vitality_multiplier = 0;
    w.combat_mut(0).held_unit = 1;
    w.combat_mut(0).attacker = 1;
    mv.pose_timer = -1;

    let costs = crate::statistics::UnitCosts {
        cost: 10,
        class: 0,
        max_hit_points: 0x100,
        flags: 0,
    };
    w.statistics.units.push(crate::statistics::UnitRow {
        tag: u32::from_be_bytes(*b"unit"),
        owner: 0,
        custom: false,
        mons: 0,
        mons_tag: u32::from_be_bytes(*b"mons"),
        costs: Some(costs),
        totals: Default::default(),
        deleted: false,
    });
    w.statistics.units.push(crate::statistics::UnitRow {
        tag: u32::from_be_bytes(*b"unit"),
        owner: 1,
        custom: false,
        mons: 0,
        mons_tag: u32::from_be_bytes(*b"mons"),
        costs: Some(costs),
        totals: Default::default(),
        deleted: false,
    });
    w.statistics.monster_created(0, 0, costs, 0x100, 0);
    w.statistics.monster_created(1, 1, costs, 0x100, 0);
    assert_eq!(w.statistics.units[0].totals.total, 1);
    assert_eq!(w.statistics.units[0].totals.alive, 1);

    with_hooks(&mut w, |h| h.held_handler(&mut mv)).0.unwrap();

    assert_eq!(w.monsters[0].identifier, 0);
    assert_eq!(w.statistics.units[0].totals.alive, 0);
    assert_eq!(
        w.statistics.units[0].totals.total - w.statistics.units[0].totals.alive,
        1
    );
    assert_eq!(w.statistics.units[1].totals.kills, 1);
}

#[test]
fn a_unit_killed_while_held_bursts_from_the_middle_of_its_body() {
    use mandrake_common::FourCC;
    let (mut w, mut mv) = hit_world();
    w.monsters[0].object.vitality = -1;
    w.monsters[0].object.z = 1_000;
    mv.pose_timer = -1;
    let collection = w.monsters[0].object.collection;
    for header in w.collections.get_mut(&collection).unwrap() {
        header.world_bounds.bottom = -40;
        header.world_bounds.top = 240;
    }
    let burst = FourCC::new(*b"brst");
    let raw = vec![0u8; mandrake_tag::projectile::PROJECTILE_GROUP_DEFINITION_SIZE];
    let group = mandrake_tag::ProjectileGroupDefinition::from_bytes(burst, &raw).unwrap();
    w.catalog.groups.insert(burst, group);
    w.monster_definitions[0].held_vitality_multiplier = 0;
    w.monster_definitions[0].ai.raw[0x1a4..0x1a8].copy_from_slice(&burst.0);

    with_hooks(&mut w, |h| h.held_handler(&mut mv)).0.unwrap();
    let launched = w.launched_groups.iter().find(|(d, _)| d.group == burst);
    assert_eq!(launched.unwrap().0.point, [10_000, 10_000, 1_100]);
}

#[test]
fn fade_copy_from_dying_monster_preserves_colour_row_in_fade_copy_views() {
    use mandrake_common::FourCC;
    let (mut w, _mv) = hit_world();
    let unit_tag = FourCC::new(*b"warr");
    w.combat_mut(0).unit = (u32::from_be_bytes(unit_tag.0), 2);
    w.monsters[0].object.no_shape = false;

    with_hooks(&mut w, |h| h.kill_monster_code_28()).0.unwrap();

    let mut sim = crate::Simulation::new(1);
    sim.engine = w;
    let views = sim.fade_copy_views();
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].colour_row, Some((unit_tag, 2)));
}
