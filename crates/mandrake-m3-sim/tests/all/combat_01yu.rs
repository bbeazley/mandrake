use std::path::PathBuf;

use mandrake_m3_sim::combat::{damage_monster, hit_ratio, roll_damage};
use mandrake_m3_sim::data::{
    DAMAGE_FLAG_NO_FLINCH, DAMAGE_TYPE_HEALING_M3, DamageDef, PROJ_FLAG_DETONATES_AT_CREATION,
};
use mandrake_m3_sim::monsters::{
    ACTION_ACTION_17, ACTION_DYING, ACTION_MOVING, ACTION_STANDING, MONS_FLAG_CHASING,
    MONS_FLAG_HAS_TARGET, MONS_FLAG_INACTIVE, distance_2d,
};
use mandrake_m3_sim::physics::{MeshHeightMode, get_mesh_height};
use mandrake_m3_sim::{M3Rng, M3Sim, m3_dir, m3_films_dir};

fn require_01yu() -> Option<(PathBuf, Vec<u8>)> {
    let dir = m3_dir();
    let film_path = m3_films_dir().join("01yu_yursgrad");
    if !dir.join("tags/small.tag").is_file() || !film_path.is_file() {
        eprintln!(
            "Notice: Myth III data or film 01yu_yursgrad not found ({}, {}), skipping",
            dir.display(),
            film_path.display()
        );
        return None;
    }
    let bytes = std::fs::read(&film_path).expect("read 01yu_yursgrad");
    Some((dir, bytes))
}

fn find_unit_with_attack_kind(sim: &M3Sim, team: i16, want_melee: bool) -> Option<usize> {
    sim.monsters.iter().position(|m| {
        if !m.alive || (m.flags & MONS_FLAG_INACTIVE) != 0 || m.team != team {
            return false;
        }
        let Some(def) = sim.data.monster_defs.get(&m.monster_tag) else {
            return false;
        };
        if def.is_ambient() {
            return false;
        }
        def.attacks.iter().any(|atk| {
            let Some(ptag) = atk.projectile else {
                return false;
            };
            let Some(pdef) = sim.data.proj_defs.get(&ptag) else {
                return false;
            };
            if !pdef.damage().deals_damage() || pdef.damage().damage_min <= 0 {
                return false;
            }
            let is_melee = (pdef.tag.flags & PROJ_FLAG_DETONATES_AT_CREATION) != 0;
            is_melee == want_melee
        })
    })
}

fn find_enemy_unit(sim: &M3Sim, attacker_team: i16) -> Option<usize> {
    sim.monsters.iter().position(|m| {
        if !m.alive || (m.flags & MONS_FLAG_INACTIVE) != 0 || m.team == attacker_team || m.team == 2
        {
            return false;
        }
        let obj = &sim.objects[m.object_index];
        obj.vitality > 0
            && sim
                .data
                .monster_defs
                .get(&m.monster_tag)
                .is_some_and(|d| !d.is_ambient())
    })
}

fn isolate_monsters(sim: &mut M3Sim, keep: &[usize]) {
    sim.data.film.tick_commands.clear();
    for (i, m) in sim.monsters.iter_mut().enumerate() {
        if keep.contains(&i) {
            m.flags &= !(mandrake_m3_sim::monsters::MONS_FLAG_MAP_ACTION_MOVE
                | MONS_FLAG_CHASING
                | MONS_FLAG_HAS_TARGET);
            m.waypoint_count = 0;
            m.waypoints.clear();
            m.target = None;
            m.attack_target_pos = None;
        } else {
            m.flags |= MONS_FLAG_INACTIVE;
            sim.objects[m.object_index].flags |= mandrake_m3_sim::physics::OBJ_FLAG_INACTIVE;
        }
    }
}

fn place_monster_at(sim: &mut M3Sim, mi: usize, x: i32, y: i32) {
    let oi = sim.monsters[mi].object_index;
    let gz = get_mesh_height(&sim.data.mesh.mesh, x, y, MeshHeightMode::Physical);
    sim.objects[oi].x = x;
    sim.objects[oi].y = y;
    sim.objects[oi].z = gz;
    sim.objects[oi].height_above_mesh = 0;
    sim.monsters[mi].dest_x = x;
    sim.monsters[mi].dest_y = y;
    sim.monsters[mi].path_dest_x = x;
    sim.monsters[mi].path_dest_y = y;
}

#[test]
fn unit_roll_damage_and_hit_ratio() {
    let mut rng = M3Rng::new(0x1234_5678);
    let fixed = DamageDef {
        damage_type: 5,
        flags: 0,
        damage_min: 40,
        damage_delta: 0,
        ..Default::default()
    };
    assert_eq!(roll_damage(&fixed, &mut rng), 40);

    let ranged = DamageDef {
        damage_type: 5,
        flags: 0,
        damage_min: 20,
        damage_delta: 30,
        ..Default::default()
    };
    for _ in 0..32 {
        let dmg = roll_damage(&ranged, &mut rng);
        assert!((20..50).contains(&dmg), "rolled {dmg} outside [20, 50)");
    }

    assert_eq!(hit_ratio(0, 100), 0);
    assert_eq!(hit_ratio(50, 100), 0x8000);
    assert_eq!(hit_ratio(150, 100), 0xffff);
    assert_eq!(hit_ratio(10, 0), 0);
}

#[test]
fn combat_01yu_melee_kills_enemy_and_updates_stats() {
    let Some((dir, bytes)) = require_01yu() else {
        return;
    };
    let mut sim = M3Sim::new(&dir, &bytes).expect("set up 01yu");

    let warrior = find_unit_with_attack_kind(&sim, 0, true).expect("team 0 melee unit in 01yu");
    let enemy = find_enemy_unit(&sim, 0).expect("enemy unit in 01yu");
    isolate_monsters(&mut sim, &[warrior, enemy]);

    let wx = sim.objects[sim.monsters[warrior].object_index].x;
    let wy = sim.objects[sim.monsters[warrior].object_index].y;
    place_monster_at(&mut sim, enemy, wx + 0x100, wy);

    let enemy_obj = sim.monsters[enemy].object_index;
    sim.objects[enemy_obj].vitality = sim.objects[enemy_obj].vitality.clamp(1, 0x80);
    let warrior_id = sim.monsters[warrior].identifier;
    let enemy_id = sim.monsters[enemy].identifier;
    let enemy_team = sim.monsters[enemy].team;

    sim.issue_attack(&[warrior_id], &[enemy_id]);

    for _ in 0..480 {
        if !sim.monsters[enemy].alive {
            break;
        }
        sim.step().expect("step sim");
    }

    assert!(
        !sim.monsters[enemy].alive,
        "warrior melee should kill enemy within 480 ticks (enemy hp={})",
        sim.objects[enemy_obj].vitality
    );
    assert!(sim.monsters[warrior].kills >= 1);
    assert!(sim.monsters[warrior].damage_dealt > 0);
    assert!(sim.monsters[enemy].damage_taken > 0);

    let t0 = sim.team_stats.get(&0).copied().unwrap_or_default();
    let te = sim.team_stats.get(&enemy_team).copied().unwrap_or_default();
    assert!(t0.kills >= 1);
    assert!(t0.damage_dealt > 0);
    assert!(te.casualties >= 1);
    assert!(te.damage_taken > 0);
}

#[test]
fn combat_01yu_ranged_archer_fires_projectile_and_damages_enemy() {
    let Some((dir, bytes)) = require_01yu() else {
        return;
    };
    let mut sim = M3Sim::new(&dir, &bytes).expect("set up 01yu");

    let archer = find_unit_with_attack_kind(&sim, 0, false).expect("team 0 ranged unit in 01yu");
    let enemy = find_enemy_unit(&sim, 0).expect("enemy unit in 01yu");
    isolate_monsters(&mut sim, &[archer, enemy]);

    let ax = sim.objects[sim.monsters[archer].object_index].x;
    let ay = sim.objects[sim.monsters[archer].object_index].y;
    place_monster_at(&mut sim, enemy, ax + 0x900, ay);

    let enemy_obj = sim.monsters[enemy].object_index;
    let hp_before = sim.objects[enemy_obj].vitality;
    assert!(hp_before > 0);

    let archer_id = sim.monsters[archer].identifier;
    let enemy_id = sim.monsters[enemy].identifier;
    sim.issue_attack(&[archer_id], &[enemy_id]);

    let mut saw_projectile = false;
    for _ in 0..240 {
        sim.step().expect("step sim");
        if sim
            .projectiles
            .iter()
            .any(|p| p.owner_monster == Some(archer))
        {
            saw_projectile = true;
        }
        if sim.objects[enemy_obj].vitality < hp_before || !sim.monsters[enemy].alive {
            break;
        }
    }

    assert!(saw_projectile, "archer should spawn a ranged projectile");
    assert!(
        sim.objects[enemy_obj].vitality < hp_before || !sim.monsters[enemy].alive,
        "ranged projectile should hit and damage enemy (hp_before={hp_before}, hp_after={})",
        sim.objects[enemy_obj].vitality
    );
    assert!(sim.monsters[archer].damage_dealt > 0);
}

#[test]
fn combat_01yu_flinch_and_healing() {
    let Some((dir, bytes)) = require_01yu() else {
        return;
    };
    let mut sim = M3Sim::new(&dir, &bytes).expect("set up 01yu");

    let unit = find_unit_with_attack_kind(&sim, 0, true).expect("team 0 unit in 01yu");
    let obj_idx = sim.monsters[unit].object_index;
    let max_hp = sim.objects[obj_idx].max_vitality;
    assert!(max_hp > 10);

    let hit = DamageDef {
        damage_type: 5,
        flags: 0,
        damage_min: max_hp / 2,
        damage_delta: 0,
        ..Default::default()
    };
    let origin = [
        sim.objects[obj_idx].x + 0x40,
        sim.objects[obj_idx].y,
        sim.objects[obj_idx].z,
    ];
    damage_monster(
        &sim.data,
        &mut sim.rng,
        &mut sim.objects,
        &mut sim.monsters,
        &mut sim.projectiles,
        &mut sim.team_stats,
        unit,
        None,
        1,
        &hit,
        i32::from(max_hp / 2),
        origin,
    );
    let damaged_hp = sim.objects[obj_idx].vitality;
    assert!(damaged_hp < max_hp);
    assert_eq!(sim.monsters[unit].action, ACTION_ACTION_17);

    let heal = DamageDef {
        damage_type: DAMAGE_TYPE_HEALING_M3,
        flags: DAMAGE_FLAG_NO_FLINCH,
        damage_min: max_hp,
        damage_delta: 0,
        ..Default::default()
    };
    damage_monster(
        &sim.data,
        &mut sim.rng,
        &mut sim.objects,
        &mut sim.monsters,
        &mut sim.projectiles,
        &mut sim.team_stats,
        unit,
        None,
        0,
        &heal,
        i32::from(max_hp),
        origin,
    );
    assert_eq!(sim.monsters[unit].action, ACTION_DYING);
    for _ in 0..80 {
        sim.step().expect("step healing");
    }
    let heal_frac = sim
        .data
        .monster_defs
        .get(&sim.monsters[unit].monster_tag)
        .map_or(0x100, |d| i32::from(d.i16_at(0x72)));
    let expected_hp = ((heal_frac * i32::from(max_hp)) >> 8) as i16;
    assert!(sim.objects[obj_idx].vitality > damaged_hp);
    assert_eq!(sim.objects[obj_idx].vitality, expected_hp);
}

#[test]
fn combat_01yu_auto_targeting_engages_nearby_enemy() {
    let Some((dir, bytes)) = require_01yu() else {
        return;
    };
    let mut sim = M3Sim::new(&dir, &bytes).expect("set up 01yu");

    let warrior = find_unit_with_attack_kind(&sim, 0, true).expect("team 0 melee unit in 01yu");
    let enemy = find_enemy_unit(&sim, 0).expect("enemy unit in 01yu");
    isolate_monsters(&mut sim, &[warrior, enemy]);

    let wx = sim.objects[sim.monsters[warrior].object_index].x;
    let wy = sim.objects[sim.monsters[warrior].object_index].y;
    place_monster_at(&mut sim, enemy, wx + 0x300, wy);
    sim.monsters[warrior].target = None;
    sim.monsters[warrior].flags &= !(MONS_FLAG_HAS_TARGET | MONS_FLAG_CHASING);

    for _ in 0..32 {
        sim.step().expect("step sim");
        if sim.monsters[warrior].target.is_some()
            && (sim.monsters[warrior].flags & MONS_FLAG_HAS_TARGET) != 0
        {
            break;
        }
    }

    assert!(
        sim.monsters[warrior].target.is_some()
            && (sim.monsters[warrior].flags & MONS_FLAG_HAS_TARGET) != 0,
        "idle warrior should auto-target nearby enemy"
    );
}

#[test]
fn commands_01yu_move_stop_scatter_guard_retreat_formation_special() {
    let Some((dir, bytes)) = require_01yu() else {
        return;
    };
    let mut sim = M3Sim::new(&dir, &bytes).expect("set up 01yu");

    let unit_indices: Vec<usize> = sim
        .monsters
        .iter()
        .enumerate()
        .filter(|(_, m)| {
            m.alive
                && (m.flags & MONS_FLAG_INACTIVE) == 0
                && m.team == 0
                && sim
                    .data
                    .monster_defs
                    .get(&m.monster_tag)
                    .is_some_and(|d| !d.is_ambient())
        })
        .take(4)
        .map(|(i, _)| i)
        .collect();
    assert!(unit_indices.len() >= 2, "expected at least 2 player units");

    let unit_ids: Vec<i16> = unit_indices
        .iter()
        .map(|&i| sim.monsters[i].identifier)
        .collect();
    let u0 = unit_indices[0];
    let o0 = sim.monsters[u0].object_index;
    let start_pos = (sim.objects[o0].x, sim.objects[o0].y);

    sim.issue_move(&unit_ids, &[(start_pos.0 + 0x600, start_pos.1)], 0, None);
    for _ in 0..10 {
        sim.step().expect("step move");
    }
    assert!(
        sim.monsters[u0].action == ACTION_MOVING
            || distance_2d(
                start_pos.0,
                start_pos.1,
                sim.objects[o0].x,
                sim.objects[o0].y
            ) > 0,
        "Move should move units toward waypoint"
    );

    sim.issue_stop(&unit_ids);
    sim.step().expect("step stop");
    assert_eq!(sim.monsters[u0].action, ACTION_STANDING);
    assert_eq!(sim.monsters[u0].waypoint_count, 0);

    sim.issue_guard(&unit_ids);
    assert!(sim.monsters[u0].guard_pos.is_some());

    sim.issue_scatter(&unit_ids);
    assert!(sim.monsters[u0].guard_pos.is_none());
    assert_eq!(sim.monsters[u0].waypoint_count, 1);

    sim.issue_retreat(&unit_ids);
    assert_eq!(sim.monsters[u0].waypoint_count, 1);

    sim.issue_formation(&unit_ids, 4);
    assert_eq!(sim.monsters[u0].formation_type, 4);

    sim.issue_special(&[unit_ids[0]], None, None);
    assert!(sim.monsters[u0].special_requested);
}

#[test]
fn combat_01yu_emits_skan_projectile_death_and_voice_sounds() {
    let Some((dir, bytes)) = require_01yu() else {
        return;
    };
    let mut sim = M3Sim::new(&dir, &bytes).expect("set up 01yu");
    let mut total_events = 0usize;
    let mut unique_tags = std::collections::HashSet::new();

    for _ in 0..2600 {
        sim.step().expect("step 01yu");
        for ev in sim.drain_sound_events() {
            total_events += 1;
            unique_tags.insert(ev.sound_tag);
        }
    }

    assert!(
        total_events >= 20,
        "expected abundant combat/skan/projectile/death sound events during 01yu replay, got {total_events}"
    );
    assert!(
        unique_tags.len() >= 5,
        "expected multiple distinct sound tags in 01yu combat, got {} ({:?})",
        unique_tags.len(),
        unique_tags
    );

    let player_units: Vec<(mandrake_common::FourCC, [i32; 3])> = sim
        .monsters
        .iter()
        .filter(|m| {
            m.team == 0
                && sim
                    .data
                    .monster_defs
                    .get(&m.monster_tag)
                    .is_some_and(|d| !d.is_ambient())
        })
        .map(|m| {
            let o = &sim.objects[m.object_index];
            (m.monster_tag, [o.x, o.y, o.z])
        })
        .collect();
    assert!(!player_units.is_empty(), "expected player units in 01yu");

    let sel = mandrake_m3_sim::resolve_monster_group_sound(&sim.data, &player_units, 5);
    let mov = mandrake_m3_sim::resolve_monster_group_sound(&sim.data, &player_units, 3);
    let atk = mandrake_m3_sim::resolve_monster_group_sound(&sim.data, &player_units, 0);
    assert!(
        sel.is_some() || mov.is_some() || atk.is_some(),
        "expected at least one unit voice sound slot populated on 01yu player units"
    );
}
