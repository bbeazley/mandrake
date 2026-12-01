mod attacks;
mod ballistics;
mod damage;
mod targeting;

pub use attacks::*;
pub use damage::*;
pub use targeting::*;

use mandrake_common::FourCC;

use crate::data::{M3Data, MonsterDef};
use crate::monsters::MONS_FLAG_INACTIVE;
use crate::setup::{M3Monster, M3Object};

pub const SITE_DAMAGE_ROLL: u32 = 70;
pub const SITE_DAMAGE_RADIUS: u32 = 71;
pub const SITE_ATTACK_MISS: u32 = 72;
pub const SITE_ATTACK_VEL: u32 = 73;
pub const SITE_ATTACK_ERROR: u32 = 74;
pub const SITE_ATTACK_RECOVERY: u32 = 75;
pub const SITE_DAMAGE_DODGE: u32 = 77;
pub const SITE_DAMAGE_SOUND: u32 = 78;
pub const SITE_ATTACK_BLOCK: u32 = 79;
pub const SITE_BERSERK_KILL_TAUNT: u32 = 112;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TeamCombatStats {
    pub kills: u32,
    pub casualties: u32,
    pub damage_dealt: u32,
    pub damage_taken: u32,
}

fn team_has_monster_palette(data: &M3Data, team: i16, monster_tag: FourCC) -> bool {
    data.mesh.mesh.palettes.iter().any(|pal| {
        if pal.marker_type != 3 {
            return false;
        }
        let pal_team = if (pal.flags & 0x10) != 0 {
            0
        } else {
            pal.team_index()
        };
        pal_team == team
            && data
                .unit_defs
                .get(&pal.tag_id)
                .is_some_and(|u| u.monster_tag == monster_tag)
    })
}

pub fn are_hostile(data: &M3Data, monsters: &[M3Monster], mi: usize, other_mi: usize) -> bool {
    if mi == other_mi {
        return false;
    }
    let a = &monsters[mi];
    let b = &monsters[other_mi];
    if !a.alive
        || !b.alive
        || (a.flags & MONS_FLAG_INACTIVE) != 0
        || (b.flags & MONS_FLAG_INACTIVE) != 0
    {
        return false;
    }
    let a_ambient = data
        .monster_defs
        .get(&a.monster_tag)
        .is_some_and(MonsterDef::is_ambient);
    let b_ambient = data
        .monster_defs
        .get(&b.monster_tag)
        .is_some_and(MonsterDef::is_ambient);
    if a_ambient || b_ambient {
        return false;
    }
    if (a.flags2 & 0x4000) != 0 || (b.flags2 & 0x4000) != 0 {
        return true;
    }
    a.team != b.team
}

pub fn are_allies(data: &M3Data, monsters: &[M3Monster], mi: usize, other_mi: usize) -> bool {
    let a = &monsters[mi];
    let b = &monsters[other_mi];
    let a_ambient = data
        .monster_defs
        .get(&a.monster_tag)
        .is_some_and(|d| d.monster_class() == 5);
    let b_ambient = data
        .monster_defs
        .get(&b.monster_tag)
        .is_some_and(|d| d.monster_class() == 5);
    if a_ambient || b_ambient {
        return false;
    }
    if (a.flags2 & 0x4000) != 0 || (b.flags2 & 0x4000) != 0 {
        return false;
    }
    a.team == b.team
}

pub(crate) fn decloak_monster(objects: &mut [M3Object], monsters: &mut [M3Monster], mi: usize) {
    let obj_idx = monsters[mi].object_index;
    objects[obj_idx].flags &= !0x3020_0000;
    monsters[mi].flags2 &= !0x1c;
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::attacks::{attack_allowed_for_target, eval_skeletal_bone_local};
    use super::ballistics::preflight_area_of_effect_projectile;
    use super::damage::apply_effect_modifier;
    use super::*;
    use crate::data::{
        ATTACK_FLAG_NOT_VS_GIANT, ATTACK_FLAG_ONLY_VS_GIANT, ATTACK_FLAG_USES_AMMO,
        ATTACK_FLAG3C_NOT_VS_GROUND, ATTACK_FLAG3C_ONLY_VS_GROUND, DAMAGE_TYPE_DREAM,
        DAMAGE_TYPE_EXPLOSION, DAMAGE_TYPE_HEALING, DamageDef, MonsterAttackDef,
    };
    use crate::monsters::{ACTION_STANDING, MONS_FLAG_HAS_TARGET};
    use crate::rng::M3Rng;

    #[test]
    fn effect_modifier_handles_m3_damage_types() {
        let mut rng = M3Rng::new(0x1234_5678);
        let mods = [0x100, 0x100, 0x180, 0x200, 0x80, 0x100, 0x100, 0x100, 0x100];

        let expl = DamageDef {
            damage_type: DAMAGE_TYPE_EXPLOSION,
            ..Default::default()
        };
        assert_eq!(
            apply_effect_modifier(&expl, 100, &mods, 0, 0, &mut rng),
            (150, false)
        );

        let ligh = DamageDef {
            damage_type: crate::data::DAMAGE_TYPE_LIGHTNING,
            ..Default::default()
        };
        assert_eq!(
            apply_effect_modifier(&ligh, 100, &mods, 0, 0, &mut rng),
            (200, false)
        );

        let dream = DamageDef {
            damage_type: DAMAGE_TYPE_DREAM,
            ..Default::default()
        };
        assert_eq!(
            apply_effect_modifier(&dream, 100, &mods, 0, 0, &mut rng),
            (0, true)
        );

        let dt10 = DamageDef {
            damage_type: DAMAGE_TYPE_HEALING,
            ..Default::default()
        };
        assert_eq!(
            apply_effect_modifier(&dt10, 100, &mods, 0, 0, &mut rng),
            (100, false)
        );
    }

    fn test_monster(monster_tag: FourCC, team: i16, ammo_remaining: i8) -> M3Monster {
        M3Monster {
            identifier: 1,
            unit_tag: monster_tag,
            monster_tag,
            object_index: 0,
            team,
            flags: MONS_FLAG_HAS_TARGET,
            flags2: 0,
            desired_facing: 0,
            goal_facing: 0,
            action: ACTION_STANDING,
            sub_action: 0,
            field_0f: 0,
            blocked_ticks: 0,
            dist_to_dest: 0,
            waypoint_count: 0,
            waypoint_index: 0,
            waypoints: Vec::new(),
            has_path: false,
            dest_x: 0,
            dest_y: 0,
            path_dest_x: 0,
            path_dest_y: 0,
            timer_b2: 0,
            mana: 0,
            ammo_remaining,
            movement_speed: 0,
            field_df: 0,
            confusion_timer: 0,
            idle_timer: 0,
            alive: true,
            target: None,
            formation_id: 0,
            formation_type: -1,
            formation_slot: -1,
            formation_facing: 0,
            attack_index: -1,
            attack_cooldown: 0,
            attack_vel: 0,
            attack_flight_time: 0,
            attack_pitch: 0,
            attack_target_pos: None,
            guard_pos: None,
            special_requested: false,
            kills: 0,
            damage_dealt: 0,
            damage_taken: 0,
            experience: 0,
            levels_survived: 0,
            controllable: false,
            is_winning_team: false,
            map_action_waypoint_reached: false,
            map_action_index: None,
            pickup_object: None,
            pickup_object_gen: 0,
            carried_object: None,
            carried_artifact: None,
            cell_impassability_flags: 0,
        }
    }

    #[test]
    fn attack_allowed_filters_giant_ground_and_ammo_flags() {
        let data = crate::data::M3Data::load_solo(
            &mandrake_tag::m3::open_m3_tags(&crate::data::m3_dir()).expect("open M3 tags"),
            FourCC(*b"01yu"),
            2,
            0x1234_5678,
        )
        .expect("load 01yu");
        let attacker = test_monster(FourCC(*b"trow"), 0, 1);
        let no_ammo = test_monster(FourCC(*b"trow"), 0, 0);

        let vs_giant = MonsterAttackDef {
            flags: ATTACK_FLAG_ONLY_VS_GIANT,
            projectile: Some(FourCC(*b"trpu")),
            ..Default::default()
        };
        assert!(attack_allowed_for_target(
            &data, 0, &vs_giant, &attacker, true, true, false, None
        ));
        assert!(!attack_allowed_for_target(
            &data, 0, &vs_giant, &attacker, false, true, false, None
        ));

        let not_giant = MonsterAttackDef {
            flags: ATTACK_FLAG_NOT_VS_GIANT,
            projectile: Some(FourCC(*b"trki")),
            ..Default::default()
        };
        assert!(!attack_allowed_for_target(
            &data, 0, &not_giant, &attacker, true, true, false, None
        ));
        assert!(attack_allowed_for_target(
            &data, 0, &not_giant, &attacker, false, true, false, None
        ));

        let vs_ground = MonsterAttackDef {
            flags_3c: ATTACK_FLAG3C_ONLY_VS_GROUND,
            projectile: Some(FourCC(*b"trki")),
            ..Default::default()
        };
        assert!(attack_allowed_for_target(
            &data, 0, &vs_ground, &attacker, false, true, false, None
        ));
        assert!(!attack_allowed_for_target(
            &data, 0, &vs_ground, &attacker, false, false, false, None
        ));

        let not_ground = MonsterAttackDef {
            flags_3c: ATTACK_FLAG3C_NOT_VS_GROUND,
            projectile: Some(FourCC(*b"trki")),
            ..Default::default()
        };
        assert!(!attack_allowed_for_target(
            &data,
            0,
            &not_ground,
            &attacker,
            false,
            true,
            false,
            None
        ));
        assert!(attack_allowed_for_target(
            &data,
            0,
            &not_ground,
            &attacker,
            false,
            false,
            false,
            None
        ));

        let uses_ammo = MonsterAttackDef {
            flags: ATTACK_FLAG_USES_AMMO,
            projectile: Some(FourCC(*b"arar")),
            ..Default::default()
        };
        assert!(attack_allowed_for_target(
            &data, 0, &uses_ammo, &attacker, false, true, false, None
        ));
        assert!(!attack_allowed_for_target(
            &data, 0, &uses_ammo, &no_ammo, false, true, false, None
        ));
    }

    #[test]
    fn preflight_aoe_blocks_when_ally_hp_exceeds_third_of_enemy_hp() {
        let mut data = crate::data::M3Data::load_solo(
            &mandrake_tag::m3::open_m3_tags(&crate::data::m3_dir()).expect("open M3 tags"),
            FourCC(*b"01yu"),
            2,
            0x1234_5678,
        )
        .expect("load 01yu");
        let mut rng = M3Rng::new(0x1234_5678);
        let setup = crate::setup::set_up_map(&mut data, &mut rng);
        let mut objects = setup.objects;
        let mut monsters = setup.monsters;

        let ally_mi = monsters.iter().position(|m| m.team == 0).expect("ally");
        let enemy_mi = monsters.iter().position(|m| m.team == 1).expect("enemy");
        let center = [0x4000, 0x4000, 0];
        for o in &mut objects {
            o.x = 0x100;
            o.y = 0x100;
        }
        let ally_oi = monsters[ally_mi].object_index;
        let enemy_oi = monsters[enemy_mi].object_index;
        objects[ally_oi].x = center[0];
        objects[ally_oi].y = center[1];
        objects[ally_oi].vitality = 100;
        objects[enemy_oi].x = center[0];
        objects[enemy_oi].y = center[1];
        objects[enemy_oi].vitality = 200;

        assert!(!preflight_area_of_effect_projectile(
            &data, &objects, &monsters, center, 0, 0x400
        ));

        objects[enemy_oi].vitality = 300;
        assert!(preflight_area_of_effect_projectile(
            &data, &objects, &monsters, center, 0, 0x400
        ));
        monsters[enemy_mi].team = 0;
        assert!(!preflight_area_of_effect_projectile(
            &data, &objects, &monsters, center, 0, 0x400
        ));
    }

    #[test]
    fn cyclic_skan_bone_hierarchy_terminates() {
        let mut data = crate::data::M3Data::load_solo(
            &mandrake_tag::m3::open_m3_tags(&crate::data::m3_dir()).expect("open M3 tags"),
            FourCC(*b"01yu"),
            2,
            1,
        )
        .expect("load 01yu");
        let skan_id = FourCC(*b"cycb");
        let skmd_id = FourCC(*b"cycm");
        let pose = mandrake_tag::m3::SkanBonePose {
            position: [10, 0, 0],
            rotation: [0, 0, 0, 32767],
        };
        data.skan_defs.insert(
            skan_id,
            mandrake_tag::m3::SkanTag {
                bones: vec![
                    mandrake_tag::m3::SkanBone {
                        name: "a".to_owned(),
                        parent_index: 1,
                        bind_position: [0.0; 3],
                        bind_rotation: [0.0, 0.0, 0.0, 1.0],
                    },
                    mandrake_tag::m3::SkanBone {
                        name: "b".to_owned(),
                        parent_index: 0,
                        bind_position: [0.0; 3],
                        bind_rotation: [0.0, 0.0, 0.0, 1.0],
                    },
                ],
                animations: vec![mandrake_tag::m3::SkanAnimation {
                    name: "idle".to_owned(),
                    flags: 0,
                    frame_count: 1,
                    pos_shift: 0,
                    scale: [1.0; 3],
                    frames: vec![mandrake_tag::m3::SkanFrame {
                        header_words: [0; 6],
                        bones: vec![pose, pose],
                    }],
                }],
                states: Vec::new(),
            },
        );
        data.skmd_defs.insert(
            skmd_id,
            crate::data::SkmdSummary {
                skan_tag: Some(skan_id),
                part_weights: vec![1],
                part_txst_tags: vec![None],
                part_attached_skmds: vec![Vec::new()],
                part_attached_skmd_bones: vec![Vec::new()],
                part_bone_skan_indices: vec![vec![0, 1]],
                part_bounds: vec![(512, -512, 512)],
                part_motion_scale: vec![(0, 0)],
                part_scales: vec![1.0],
                part_collision: vec![None],
            },
        );
        let mut rng = M3Rng::new(1);
        let setup = crate::setup::set_up_map(&mut data, &mut rng);
        let mut obj = setup.objects[0].clone();
        obj.skmd_tag = Some(skmd_id);
        obj.skmd_part = 0;
        obj.current_anim = Some(0);
        obj.current_frame = 0;
        assert!(eval_skeletal_bone_local(&data, &obj, 0, 0, 0).is_some());
    }

    #[test]
    fn non_expanding_explosion_expires_after_one_tick() {
        let mut data = crate::data::M3Data::load_solo(
            &mandrake_tag::m3::open_m3_tags(&crate::data::m3_dir()).expect("open M3 tags"),
            FourCC(*b"01yu"),
            2,
            1,
        )
        .expect("load 01yu");
        let mut rng = M3Rng::new(1);
        let setup = crate::setup::set_up_map(&mut data, &mut rng);
        let mut objects = setup.objects;
        let mut monsters = setup.monsters;
        let mut projectiles = Vec::new();
        let mut team_stats = HashMap::new();
        let mut explosions = vec![M3Explosion {
            alive: true,
            current_radius: 0,
            max_radius: 512,
            dmg: DamageDef {
                rate_of_expansion: 0,
                ..DamageDef::default()
            },
            origin: [0, 0, 0],
            owner_monster: None,
            owner_team: -1,
            vel_scale: None,
            water_lightning: false,
            drained_mana: 0,
            victims: Vec::new(),
        }];
        let mut ctx = crate::ctx::M3SimCtx {
            tick: 0,
            data: &data,
            rng: &mut rng,
            objects: &mut objects,
            monsters: &mut monsters,
            projectiles: &mut projectiles,
            explosions: Some(&mut explosions),
            team_stats: &mut team_stats,
            visual_events: None,
            sound: None,
            mesh_effects: None,
            datum_ids: None,
            fire: None,
            scenery_grid: None,
        };
        update_explosions_ctx(&mut ctx);
        assert!(!explosions[0].alive);
    }
}
