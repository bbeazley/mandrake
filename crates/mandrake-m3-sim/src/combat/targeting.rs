use mandrake_math::engine::trig_tables;

use crate::ctx::M3SimCtx;
use crate::data::{
    ATTACK_FLAG_DONT_HIT_ALLIES, ATTACK_FLAG_FIXED_PITCH, ATTACK_FLAG_INDIRECT, ATTACK_FLAG_LOBBED,
    M3Data, MonsterDef, PROJ_FLAG_DETONATES_AT_CREATION,
};
use crate::monsters::{
    ACTION_ACTION_15, ACTION_ACTION_17, ACTION_ATTACKING, ACTION_DEAD, ACTION_DYING,
    ACTION_FLINCHING, ACTION_MOVING, ACTION_STANDING, ACTION_TURNING, ACTION_TURNING_TO_ATTACK,
    ACTION_TURNING_TO_MOVE, MONS_FLAG_CHASING, MONS_FLAG_HAS_TARGET, MONS_FLAG_INACTIVE,
    MONS_FLAG_RECALC_PATH, angle_delta, distance_2d, set_monster_action,
    set_most_appropriate_monster_action,
};
use crate::physics::{OBJE_FLAG_FOLLOWS_GROUND, m3_arctangent as arctangent};
use crate::rng::M3Rng;
use crate::setup::{M3Monster, M3Object};

use super::attacks::*;
use super::ballistics::*;
use super::damage::*;
use super::*;

pub fn try_engage_target(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
) -> bool {
    try_engage_target_with_grid(data, rng, objects, monsters, mi, None)
}

pub(crate) fn try_engage_target_with_grid(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    mut datum_ids: Option<&mut crate::setup::DatumIds>,
) -> bool {
    if !matches!(monsters[mi].action, ACTION_MOVING | ACTION_TURNING_TO_MOVE)
        || (monsters[mi].flags & (MONS_FLAG_CHASING | MONS_FLAG_HAS_TARGET)) == 0
        || monsters[mi].timer_b2 > 0
        || (monsters[mi].flags & 0x8_0000) != 0
    {
        return false;
    }
    monsters[mi].flags &= !0x1_0000;
    if (monsters[mi].flags & 0x2_0000) != 0 {
        monsters[mi].flags2 = (monsters[mi].flags2 | 0x20) & !0x8000;
        return false;
    }
    let Some((tpos, target_col_r, target_mi)) = target_position(objects, monsters, mi, false, 0)
    else {
        if monsters[mi].target.is_some() {
            monsters[mi].target = None;
            monsters[mi].flags &= !(MONS_FLAG_HAS_TARGET | MONS_FLAG_CHASING);
        }
        return false;
    };

    let obj_idx = monsters[mi].object_index;
    let Some(mons_def) = data.monster_defs.get(&monsters[mi].monster_tag) else {
        return false;
    };
    let my_col_r = i32::from(objects[obj_idx].col_radius);
    let dist = distance_2d(objects[obj_idx].x, objects[obj_idx].y, tpos[0], tpos[1]);
    let target_ground_z = target_mi
        .filter(|&ti| ti < monsters.len())
        .map_or(tpos[2], |ti| {
            let to = &objects[monsters[ti].object_index];
            to.z - i32::from(to.min_z)
        });
    let dz = objects[obj_idx].z - target_ground_z;

    monsters[mi].timer_b2 = 15;

    let retreat_speed = Some(
        target_mi
            .filter(|&ti| ti < monsters.len())
            .map_or(monsters[mi].movement_speed as u16, |ti| {
                monsters[ti].movement_speed as u16
            }),
    );

    let target_monster = target_mi
        .filter(|&ti| ti < monsters.len())
        .map(|ti| &monsters[ti]);
    if let Some(atk_idx) = choose_attack_with_dz_and_retreat(
        data,
        mons_def,
        &monsters[mi],
        target_monster,
        dist,
        dz,
        my_col_r,
        target_col_r,
        retreat_speed,
        datum_ids.as_deref(),
    ) {
        let atk = mons_def.attacks[atk_idx];
        let proj_tag = if (atk.flags & 0x20) != 0 {
            if let Some(tag) = monsters[mi]
                .carried_object
                .and_then(|coi| objects.get(coi))
                .and_then(|o| o.dormant_proj_tag)
            {
                if let Some(d) = datum_ids.as_deref_mut() {
                    d.set_carried_attack_projectile(monsters[mi].monster_tag, atk_idx, tag);
                }
                Some(tag)
            } else {
                crate::setup::effective_attack_projectile_opt(
                    datum_ids.as_deref(),
                    monsters[mi].monster_tag,
                    atk_idx,
                    &atk,
                )
            }
        } else {
            atk.projectile
        };
        let picked_anim = if objects[obj_idx].is_skeletal {
            let r = u32::from(rng.draw(crate::projectiles::SITE_SKAN_ANIM));
            objects[obj_idx]
                .skmd_tag
                .and_then(|id| data.skmd_defs.get(&id))
                .and_then(|s| s.skan_tag)
                .and_then(|id| data.skan_defs.get(&id))
                .and_then(|sk| sk.states.get(usize::from(atk.skan_state)))
                .and_then(|st| {
                    if st.anims.is_empty() {
                        None
                    } else {
                        Some(st.anims[(r as usize) % st.anims.len()].anim_index)
                    }
                })
        } else {
            None
        };
        let rolled_vel = if atk.velocity_delta > 0 {
            atk.velocity.wrapping_add(
                rng.draw_scaled(SITE_ATTACK_VEL, i32::from(atk.velocity_delta)) as i16,
            )
        } else {
            atk.velocity
        };
        monsters[mi].attack_vel = rolled_vel;

        let mut can_attack = true;
        let mut saved_pitch = 0u16;
        let mut saved_flight_time = 0i16;
        let lead_ticks = attack_lead_ticks(monsters, mi, &atk);
        let aim_pos = target_position(objects, monsters, mi, (atk.flags & 0x4) != 0, lead_ticks)
            .map_or(tpos, |(p, _, _)| p);
        let self_or_omni = (atk.flags & 0x40) != 0
            || ((monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0 && target_mi == Some(mi))
            || proj_tag.is_none();
        if !self_or_omni
            && let Some(proj_tag) = proj_tag
            && let Some(proj_def) = data.proj_defs.get(&proj_tag)
        {
            if (proj_def.tag.flags & PROJ_FLAG_DETONATES_AT_CREATION) != 0 {
                let self_target = (atk.flags & 0x40) != 0 || target_mi == Some(mi);
                if !self_target {
                    let melee_dist = distance_2d(
                        objects[obj_idx].x,
                        objects[obj_idx].y,
                        aim_pos[0],
                        aim_pos[1],
                    );
                    let mut reachable = melee_dist <= i32::from(atk.max_range);
                    if reachable
                        && (objects[obj_idx].flags & 0x80) != 0
                        && (monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0
                        && let Some(tmi) = target_mi
                        && tmi < monsters.len()
                        && (objects[monsters[tmi].object_index].flags & 0x1000) != 0
                    {
                        reachable = false;
                    }
                    if !reachable {
                        monsters[mi].flags |= 0x1_0000;
                        if (atk.flags & 0x2) == 0 || (monsters[mi].flags & 0x20_0000) != 0 {
                            can_attack = false;
                        }
                    }
                }
            } else {
                let obj_def_flags = proj_def
                    .tag
                    .object_tag
                    .and_then(|id| data.object_defs.get(&id))
                    .map_or(0, |d| d.flags);
                let follows_ground = (obj_def_flags & OBJE_FLAG_FOLLOWS_GROUND) != 0;
                let dx_aim = aim_pos[0].wrapping_sub(objects[obj_idx].x);
                let dy_aim = aim_pos[1].wrapping_sub(objects[obj_idx].y);
                let aim_yaw = if dx_aim != 0 || dy_aim != 0 {
                    arctangent(dx_aim, dy_aim)
                } else {
                    objects[obj_idx].facing
                };
                let launch_pos = get_object_projectile_launch_position(
                    data,
                    &objects[obj_idx],
                    picked_anim,
                    aim_yaw,
                );

                let (reachable, pitch, flight_time) = if follows_ground {
                    let d = distance_2d(
                        objects[obj_idx].x,
                        objects[obj_idx].y,
                        aim_pos[0],
                        aim_pos[1],
                    );
                    let vel = i32::from(atk.velocity).max(1);
                    (true, 0u16, (d / vel) as i16)
                } else {
                    let aim_dist = distance_2d(
                        objects[obj_idx].x,
                        objects[obj_idx].y,
                        aim_pos[0],
                        aim_pos[1],
                    );
                    let dz_obj = aim_pos[2].wrapping_sub(objects[obj_idx].z);
                    let bypass_fixed_pitch = (atk.flags & ATTACK_FLAG_LOBBED) != 0
                        && dz_obj < -0x300
                        && aim_dist < 0x800;
                    let high_arc = (atk.flags & ATTACK_FLAG_INDIRECT) != 0;
                    let sol = if (atk.flags & ATTACK_FLAG_FIXED_PITCH) != 0 && !bypass_fixed_pitch {
                        let p = ((arctangent(-dz_obj, aim_dist) as i16) >> 1) as u16;
                        solve_lobbed_trajectory(data, proj_def, launch_pos, aim_pos, rolled_vel, p)
                            .map(|(p, t, v)| {
                                monsters[mi].attack_vel = v;
                                (p, t)
                            })
                    } else {
                        solve_ballistic_trajectory(
                            data, proj_def, launch_pos, aim_pos, rolled_vel, high_arc,
                        )
                    };
                    match sol {
                        Some((p, t)) => (true, p, t),
                        None => {
                            monsters[mi].flags |= 0x1_0000;
                            let force =
                                (atk.flags & 0x2) != 0 && (monsters[mi].flags & 0x20_0000) == 0;
                            (force, 0u16, 0i16)
                        }
                    }
                };
                saved_pitch = pitch;
                saved_flight_time = flight_time;

                if !reachable {
                    can_attack = false;
                } else if !follows_ground
                    && (proj_def.tag.flags & 0x0100_0000) == 0
                    && check_for_ground_obstruction(data, launch_pos, aim_pos, pitch)
                {
                    monsters[mi].flags |= 0x1_0000;
                    can_attack = false;
                } else {
                    let aim_angle = arctangent(
                        aim_pos[0].wrapping_sub(launch_pos[0]),
                        aim_pos[1].wrapping_sub(launch_pos[1]),
                    );
                    let tidx = (((i32::from(aim_angle) + 0x20) & 0xffff) >> 6) as usize;
                    let t = trig_tables();
                    let back_x = (i32::from(t.cosine[tidx]) * my_col_r) >> 14;
                    let back_y = (i32::from(t.sine[tidx]) * my_col_r) >> 14;
                    let ray_a = [
                        launch_pos[0].wrapping_sub(back_x),
                        launch_pos[1].wrapping_sub(back_y),
                        launch_pos[2],
                    ];
                    let max_check_dist = if (monsters[mi].flags & 0x10) != 0 {
                        0x300
                    } else {
                        0x800
                    };
                    let is_friendly_only = (atk.flags & 0x4000) != 0;
                    let wider_radius = (proj_def.tag.flags & 0x2) != 0;

                    if let Some(blocker_oi) = find_blocking_object(
                        data,
                        objects,
                        obj_idx,
                        ray_a,
                        aim_pos,
                        max_check_dist,
                        pitch,
                        !follows_ground,
                        is_friendly_only,
                        wider_radius,
                        datum_ids.as_deref().map(|d| &d.object_grid),
                    ) {
                        if objects[blocker_oi].owner_type == 2 {
                            if let Some(bmi) = objects[blocker_oi].owner_index
                                && bmi < monsters.len()
                                && are_allies(data, monsters, mi, bmi)
                            {
                                if monsters[bmi].action != ACTION_MOVING {
                                    try_evasive_maneuvers(
                                        data, rng, objects, monsters, mi, blocker_oi,
                                    );
                                }
                                can_attack = false;
                            }
                        } else {
                            try_evasive_maneuvers(data, rng, objects, monsters, mi, blocker_oi);
                            can_attack = false;
                        }
                    }
                    if can_attack
                        && (monsters[mi].flags & 0x10) == 0
                        && (monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0
                        && (monsters[mi].flags & 0x4) == 0
                        && let Some(tmi) = target_mi
                    {
                        let tgt_obj_idx = monsters[tmi].object_index;
                        if let Some(rev_blocker) = find_blocking_object(
                            data,
                            objects,
                            tgt_obj_idx,
                            aim_pos,
                            launch_pos,
                            0x800,
                            pitch,
                            false,
                            false,
                            wider_radius,
                            datum_ids.as_deref().map(|d| &d.object_grid),
                        ) {
                            let blocks = if objects[rev_blocker].owner_type == 2 {
                                objects[rev_blocker].owner_index.is_some_and(|bmi| {
                                    bmi < monsters.len() && are_allies(data, monsters, mi, bmi)
                                })
                            } else {
                                true
                            };
                            if blocks {
                                monsters[mi].flags &= !0x4;
                                can_attack = false;
                            }
                        }
                    }
                    if can_attack
                        && (monsters[mi].flags & 0x10) == 0
                        && (monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0
                        && (atk.flags & ATTACK_FLAG_DONT_HIT_ALLIES) != 0
                    {
                        let aoe_radius = proj_def.i16_at(0x70).wrapping_add(proj_def.i16_at(0x72));
                        if !preflight_area_of_effect_projectile(
                            data,
                            objects,
                            monsters,
                            aim_pos,
                            monsters[mi].team,
                            aoe_radius,
                            datum_ids.as_deref().map(|d| &d.object_grid),
                        ) && (monsters[mi].flags & 0x4) == 0
                        {
                            can_attack = false;
                        }
                    }
                }
            }
        }

        if can_attack {
            let desired = if self_or_omni {
                objects[obj_idx].facing
            } else {
                let dx = aim_pos[0] - objects[obj_idx].x;
                let dy = aim_pos[1] - objects[obj_idx].y;
                if dx != 0 || dy != 0 {
                    arctangent(dx, dy)
                } else {
                    objects[obj_idx].facing
                }
            };
            monsters[mi].desired_facing = desired;
            monsters[mi].attack_flight_time = saved_flight_time;
            monsters[mi].attack_pitch = saved_pitch;
            monsters[mi].attack_index = atk_idx as i8;
            monsters[mi].flags &= !0x0010_a000;
            monsters[mi].flags2 = (monsters[mi].flags2 & !0x20) | 0x8000;
            set_monster_action(
                data,
                rng,
                objects,
                monsters,
                mi,
                ACTION_TURNING_TO_ATTACK,
                atk_idx as u8,
            );
            let _ = rng.draw(SITE_ATTACK_RECOVERY);
            monsters[mi].timer_b2 = 15;
            return true;
        }
    }

    monsters[mi].flags &= !0x2000_0000;
    if monsters[mi].action == ACTION_TURNING_TO_MOVE {
        monsters[mi].flags =
            (monsters[mi].flags | MONS_FLAG_RECALC_PATH) & !crate::monsters::MONS_FLAG_AT_DEST;
    }
    monsters[mi].flags2 = (monsters[mi].flags2 | 0x20) & !0x8000;

    false
}

pub fn find_nearby_ally_target(
    data: &M3Data,
    objects: &[M3Object],
    monsters: &[M3Monster],
    mi: usize,
) -> Option<usize> {
    const BOX_CELLS: i32 = 4;
    if !monsters[mi].alive
        || (monsters[mi].flags & (MONS_FLAG_INACTIVE | crate::monsters::MONS_FLAG_MAP_ACTION_MOVE))
            != 0
        || (monsters[mi].flags2 & 0x4100) != 0
    {
        return None;
    }
    let mons_def = data.monster_defs.get(&monsters[mi].monster_tag)?;
    if mons_def.is_ambient()
        || (4..=6).contains(&mons_def.monster_class())
        || !has_any_attack(mons_def)
    {
        return None;
    }
    let my_obj = &objects[monsters[mi].object_index];
    let my_team = monsters[mi].team;
    let my_tag = monsters[mi].monster_tag;
    let angle = my_obj.facing;
    let a = angle.wrapping_add(0x2000);
    let quad = a >> 14;
    let frac = 0x4000i32 + 2 * i32::from(a & 0x3fff);
    let (fx, fy) = match quad {
        0 => (0x4000, 0x10000 - frac),
        1 => (frac, 0x4000),
        2 => (0xc000, frac),
        _ => (0x10000 - frac, 0xc000),
    };
    let mw = i32::from(data.mesh.mesh.cell_width);
    let mh = i32::from(data.mesh.mesh.cell_height);
    let start_x = ((my_obj.x >> 9) - ((fx * BOX_CELLS) >> 16)).clamp(0, (mw - BOX_CELLS).max(0));
    let start_y = ((my_obj.y >> 9) - ((fy * BOX_CELLS) >> 16)).clamp(0, (mh - BOX_CELLS).max(0));
    let mut best: Option<(i32, usize)> = None;
    for ally_i in 0..monsters.len() {
        if ally_i == mi {
            continue;
        }
        let ally = &monsters[ally_i];
        if !ally.alive
            || (ally.flags & (MONS_FLAG_INACTIVE | 0x0008_0004)) != 0
            || (ally.flags & MONS_FLAG_HAS_TARGET) == 0
            || (ally.flags2 & 0x4000) != 0
            || ally.team != my_team
            || ally.monster_tag != my_tag
        {
            continue;
        }
        let Some(enemy_idx) = ally.target else {
            continue;
        };
        if !are_hostile(data, monsters, mi, enemy_idx) {
            continue;
        }
        let ao = &objects[ally.object_index];
        if (ao.flags & crate::physics::OBJ_FLAG_INACTIVE) != 0 || (ao.flags & 0x200) != 0 {
            continue;
        }
        let acx = ao.x >> 9;
        let acy = ao.y >> 9;
        if acx < start_x
            || acx >= start_x + BOX_CELLS
            || acy < start_y
            || acy >= start_y + BOX_CELLS
        {
            continue;
        }
        let eo = &objects[monsters[enemy_idx].object_index];
        let dist = distance_2d(my_obj.x, my_obj.y, eo.x, eo.y);
        if best.is_none_or(|(bd, _)| dist < bd) {
            best = Some((dist, enemy_idx));
        }
    }
    best.map(|(_, idx)| idx)
}

pub(crate) fn set_monster_target(
    data: &M3Data,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    enemy_idx: usize,
    arg_flags: u32,
) -> bool {
    if (monsters[mi].flags2 & 0x100) != 0 {
        return false;
    }
    if are_allies(data, monsters, mi, enemy_idx) {
        return false;
    }
    let flags = monsters[mi].flags;
    if (flags & crate::monsters::MONS_FLAG_MAP_ACTION_MOVE) != 0 && (arg_flags & 0x1) == 0 {
        return false;
    }
    let Some(my_def) = data.monster_defs.get(&monsters[mi].monster_tag) else {
        return false;
    };
    let my_class = my_def.monster_class();
    let has_target = (flags & MONS_FLAG_HAS_TARGET) != 0;
    if has_target {
        let old_target = monsters[mi].target;
        let ranged_soft_switch =
            my_class == 1 && (monsters[mi].flags2 & 0x20) != 0 && (flags & 0x4) == 0;
        let same_type_soft_switch = my_class != 1
            && (monsters[mi].flags2 & 0x20) != 0
            && (arg_flags & 0x4) != 0
            && old_target
                .is_some_and(|ot| monsters[ot].monster_tag == monsters[enemy_idx].monster_tag);
        if !ranged_soft_switch && !same_type_soft_switch {
            let mut allow = false;
            let locked = (flags & 0x2000_0000) != 0
                || ((flags & 0x4) != 0
                    && (arg_flags & 0x1) == 0
                    && old_target.is_some_and(|ot| {
                        monsters[ot].monster_tag != monsters[enemy_idx].monster_tag
                    }));
            if !locked
                && monsters[enemy_idx].target == Some(mi)
                && old_target.is_some_and(|ot| monsters[ot].target != Some(mi))
            {
                if (arg_flags & 0x4) == 0 {
                    if let Some(ot) = old_target {
                        let mo = &objects[monsters[mi].object_index];
                        let oo = &objects[monsters[ot].object_index];
                        let no = &objects[monsters[enemy_idx].object_index];
                        let dist_old = distance_2d(mo.x, mo.y, oo.x, oo.y);
                        let dist_new = distance_2d(mo.x, mo.y, no.x, no.y);
                        allow = dist_new < dist_old - 0x800;
                    }
                } else if (my_def.flags & 0x200) == 0 {
                    allow = true;
                } else if let Some(ot) = old_target {
                    let mo = &objects[monsters[mi].object_index];
                    let oo = &objects[monsters[ot].object_index];
                    let no = &objects[monsters[enemy_idx].object_index];
                    let ang_old =
                        angle_delta(mo.facing, arctangent(oo.x - mo.x, oo.y - mo.y)).abs();
                    let ang_new =
                        angle_delta(mo.facing, arctangent(no.x - mo.x, no.y - mo.y)).abs();
                    allow = ang_new < ang_old - 0x1000;
                }
            }
            if !allow {
                return old_target == Some(enemy_idx);
            }
        }
    }

    if has_target && monsters[mi].target == Some(enemy_idx) {
        return true;
    }

    let had_real_target = has_target && (monsters[mi].flags2 & 0x20) == 0;
    let enemy_class = data
        .monster_defs
        .get(&monsters[enemy_idx].monster_tag)
        .map_or(0, MonsterDef::monster_class);
    let retreat = match my_class {
        4..=6 => true,
        0 | 3 => enemy_class == 2,
        2 => !has_target || (flags & 0x0008_0000) != 0,
        1 => false,
        _ => !has_any_attack(my_def),
    };
    let oidx = monsters[mi].object_index;
    objects[oidx].flags &= !0x0080_0000;
    monsters[mi].target = Some(enemy_idx);
    let mut fl = (monsters[mi].flags & 0xde2e_fe7f) | 0x0000_8029;
    if retreat {
        fl |= 0x0008_0000;
    } else {
        fl &= !0x0008_0000;
    }
    monsters[mi].flags = fl;
    monsters[mi].flags2 &= 0xffff_7fdf;

    if !had_real_target && (arg_flags & 0x2) != 0 && !retreat {
        alert_adjacent_allies(data, objects, monsters, mi, enemy_idx);
    }
    true
}

pub(crate) fn alert_adjacent_allies(
    data: &M3Data,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    enemy_idx: usize,
) {
    let Some(my_def) = data.monster_defs.get(&monsters[mi].monster_tag) else {
        return;
    };
    let my_class = my_def.monster_class();
    if my_class == 5 {
        return;
    }
    let alert_radius = i32::from(my_def.i16_at(0x6e));
    let box_w = ((alert_radius >> 9) * 2) + 1;
    if box_w <= 0 {
        return;
    }
    let my_x = objects[monsters[mi].object_index].x;
    let my_y = objects[monsters[mi].object_index].y;
    let my_team = monsters[mi].team;
    let mw = i32::from(data.mesh.mesh.cell_width);
    let mh = i32::from(data.mesh.mesh.cell_height);
    let start_x = ((my_x - alert_radius) >> 9).clamp(0, (mw - box_w).max(0));
    let start_y = ((my_y - alert_radius) >> 9).clamp(0, (mh - box_w).max(0));

    for other_i in 0..monsters.len() {
        if other_i == mi {
            continue;
        }
        let other = &monsters[other_i];
        if !other.alive
            || (other.flags & (MONS_FLAG_INACTIVE | 0x0040_0000)) != 0
            || other.team != my_team
        {
            continue;
        }
        let oidx = other.object_index;
        let oo = &objects[oidx];
        if (oo.flags & crate::physics::OBJ_FLAG_INACTIVE) != 0 || (oo.flags & 0x200) != 0 {
            continue;
        }
        let ocx = oo.x >> 9;
        let ocy = oo.y >> 9;
        if ocx < start_x || ocx >= start_x + box_w || ocy < start_y || ocy >= start_y + box_w {
            continue;
        }
        let Some(other_def) = data.monster_defs.get(&other.monster_tag) else {
            continue;
        };
        let other_class = other_def.monster_class();
        if other_class != my_class || other_class == 5 {
            continue;
        }
        set_monster_target(data, objects, monsters, other_i, enemy_idx, 0);
    }
}

pub fn find_nearest_target(
    data: &M3Data,
    objects: &[M3Object],
    monsters: &[M3Monster],
    mi: usize,
    exclude: Option<usize>,
) -> Option<usize> {
    find_nearest_target_mode(data, objects, monsters, mi, exclude, false)
}

pub fn find_nearest_target_around_excluded(
    data: &M3Data,
    objects: &[M3Object],
    monsters: &[M3Monster],
    mi: usize,
    exclude: usize,
) -> Option<usize> {
    find_nearest_target_mode(data, objects, monsters, mi, Some(exclude), true)
}

fn find_nearest_target_mode(
    data: &M3Data,
    objects: &[M3Object],
    monsters: &[M3Monster],
    mi: usize,
    exclude: Option<usize>,
    around_excluded: bool,
) -> Option<usize> {
    if (monsters[mi].flags2 & 0x100) != 0 {
        return None;
    }
    let my_def = data.monster_defs.get(&monsters[mi].monster_tag)?;
    let has_target = (monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0 || exclude.is_some();
    let mut prev_target = if has_target {
        exclude.or(monsters[mi].target)
    } else {
        None
    };
    let mut box_w = if around_excluded {
        0xc
    } else if has_target {
        (0x2800 >> 9) + 1
    } else {
        (i32::from(my_def.i16_at(0x78)) >> 9) + 1
    };
    let mut directional = !around_excluded;
    if (monsters[mi].flags2 & 0x4000) != 0 {
        box_w = 0x14;
        directional = false;
    }
    if my_def.monster_class() == 1
        && (monsters[mi].flags & 0x4) == 0
        && (monsters[mi].flags2 & 0x20) != 0
    {
        prev_target = None;
    }
    if box_w <= 0 {
        return None;
    }
    let my_obj = &objects[monsters[mi].object_index];
    let origin_obj = if around_excluded
        && let Some(ex) = exclude
        && ex < monsters.len()
    {
        &objects[monsters[ex].object_index]
    } else {
        my_obj
    };
    let prev_target = prev_target.filter(|&pt| pt < monsters.len());
    let (fx, fy) = if directional {
        let angle = if let Some(pt) = prev_target {
            let po = &objects[monsters[pt].object_index];
            arctangent(po.x - my_obj.x, po.y - my_obj.y)
        } else {
            my_obj.facing
        };
        let a = angle.wrapping_add(0x2000);
        let quad = a >> 14;
        let frac = 0x4000i32 + 2 * i32::from(a & 0x3fff);
        match quad {
            0 => (0x4000, 0x10000 - frac),
            1 => (frac, 0x4000),
            2 => (0xc000, frac),
            _ => (0x10000 - frac, 0xc000),
        }
    } else {
        (0x8000, 0x8000)
    };
    let mw = i32::from(data.mesh.mesh.cell_width);
    let mh = i32::from(data.mesh.mesh.cell_height);
    let start_x = ((origin_obj.x >> 9) - ((fx * box_w) >> 16)).clamp(0, (mw - box_w).max(0));
    let start_y = ((origin_obj.y >> 9) - ((fy * box_w) >> 16)).clamp(0, (mh - box_w).max(0));
    let danger_r = i32::from(my_def.i16_at(0x70));
    let my_unit_tag = monsters[mi].unit_tag;
    struct BestTarget {
        score: i32,
        dist: i32,
        order: (i32, i32, std::cmp::Reverse<u32>),
        idx: usize,
    }
    let mut best: Option<BestTarget> = None;
    for (raw_ci, raw_cand) in monsters.iter().enumerate() {
        if !raw_cand.alive {
            continue;
        }
        let raw_co = &objects[raw_cand.object_index];
        if (raw_co.flags & (crate::physics::OBJ_FLAG_INACTIVE | 0x200)) != 0
            || ((my_obj.flags ^ raw_co.flags) & 0x80) != 0
        {
            continue;
        }
        let ccx = raw_co.x >> 9;
        let ccy = raw_co.y >> 9;
        if ccx < start_x || ccx >= start_x + box_w || ccy < start_y || ccy >= start_y + box_w {
            continue;
        }
        let ci = if !are_allies(data, monsters, mi, raw_ci) {
            raw_ci
        } else {
            if (raw_cand.flags & 0x0008_0004) != 0
                || (raw_cand.flags & MONS_FLAG_HAS_TARGET) == 0
                || raw_cand.unit_tag != my_unit_tag
            {
                continue;
            }
            let Some(ally_tgt) = raw_cand.target else {
                continue;
            };
            if ally_tgt >= monsters.len() {
                continue;
            }
            ally_tgt
        };
        if ci == mi || exclude == Some(ci) {
            continue;
        }
        if (monsters[ci].flags2 & 0x10) != 0 {
            continue;
        }
        let co = &objects[monsters[ci].object_index];
        let dist = distance_2d(origin_obj.x, origin_obj.y, co.x, co.y);
        let mut score = 0i32;
        if let Some(pt) = prev_target {
            if monsters[pt].monster_tag == monsters[ci].monster_tag {
                score = 1;
            }
            if dist < danger_r {
                score += 1;
            }
            if score > 0 && monsters[ci].target == Some(mi) {
                score += 1;
            }
        } else {
            if dist < danger_r {
                score += 1;
            }
            if monsters[ci].target == Some(mi) {
                score += 1;
            }
        }
        let order = (ccy, ccx, std::cmp::Reverse(raw_co.cell_order));
        if best.as_ref().is_none_or(|b| {
            score > b.score
                || (score == b.score && (dist < b.dist || (dist == b.dist && order < b.order)))
        }) {
            best = Some(BestTarget {
                score,
                dist,
                order,
                idx: ci,
            });
        }
    }
    best.map(|b| b.idx)
}

pub fn update_auto_targeting(
    tick: u32,
    data: &M3Data,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
) {
    let count = monsters.len();
    let mut mi = (tick & 0x3f) as usize;
    while mi < count {
        let can_scan = monsters[mi].alive
            && (monsters[mi].flags & MONS_FLAG_INACTIVE) == 0
            && !matches!(
                monsters[mi].action,
                crate::monsters::ACTION_CELEBRATING
                    | crate::monsters::ACTION_TAUNTING
                    | ACTION_TURNING_TO_ATTACK
            )
            && (monsters[mi].flags & 0x01d0_0006) == 0
            && (monsters[mi].flags2 & 0x8) == 0;

        if can_scan {
            if let Some(enemy_idx) = find_nearest_target(data, objects, monsters, mi, None) {
                set_monster_target(data, objects, monsters, mi, enemy_idx, 0xa);
            } else if (monsters[mi].flags & MONS_FLAG_HAS_TARGET) == 0
                && let Some([gx, gy]) = monsters[mi].guard_pos
                && monsters[mi].action == ACTION_STANDING
            {
                let my_obj = &objects[monsters[mi].object_index];
                if distance_2d(my_obj.x, my_obj.y, gx, gy) > 0x200 {
                    monsters[mi].waypoints = vec![[gx, gy]];
                    monsters[mi].waypoint_count = 1;
                    monsters[mi].waypoint_index = 0;
                    monsters[mi].flags |= MONS_FLAG_RECALC_PATH;
                }
            }
        }
        mi += 0x40;
    }
}

pub(crate) fn update_monster_combat_tick_ctx(ctx: &mut M3SimCtx<'_>, mi: usize) -> bool {
    if ctx.monsters[mi].attack_cooldown > 0 {
        ctx.monsters[mi].attack_cooldown -= 1;
    }

    match ctx.monsters[mi].action {
        ACTION_ATTACKING => {
            step_monster_attacking_ctx(ctx, mi);
            true
        }
        ACTION_FLINCHING => {
            step_monster_flinching(ctx.data, ctx.rng, ctx.objects, ctx.monsters, mi);
            true
        }
        ACTION_DYING => {
            step_monster_being_healed(ctx, mi);
            true
        }
        ACTION_DEAD => {
            if ctx.monsters[mi].timer_b2 < 0 {
                set_most_appropriate_monster_action(
                    ctx.data,
                    ctx.rng,
                    ctx.objects,
                    ctx.monsters,
                    mi,
                );
            }
            true
        }
        ACTION_ACTION_15 => {
            if ctx.monsters[mi].sub_action == 0x1b && ctx.monsters[mi].timer_b2 < 0 {
                ctx.monsters[mi].sub_action = 0x1c;
            }
            true
        }
        ACTION_ACTION_17 => {
            let obj_idx = ctx.monsters[mi].object_index;
            if (ctx.objects[obj_idx].flags & 0x4) != 0 {
                set_most_appropriate_monster_action(
                    ctx.data,
                    ctx.rng,
                    ctx.objects,
                    ctx.monsters,
                    mi,
                );
            }
            true
        }
        ACTION_TURNING_TO_ATTACK => {
            step_monster_turning_to_attack(ctx.data, ctx.rng, ctx.objects, ctx.monsters, mi);
            true
        }
        ACTION_STANDING | ACTION_MOVING | ACTION_TURNING | ACTION_TURNING_TO_MOVE => {
            if matches!(
                ctx.monsters[mi].action,
                ACTION_MOVING | ACTION_TURNING | ACTION_TURNING_TO_MOVE
            ) {
                crate::monsters::drop_invalid_moving_target(
                    ctx.data,
                    ctx.rng,
                    ctx.objects,
                    ctx.monsters,
                    mi,
                );
            }
            if (ctx.monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0
                || ctx.monsters[mi].attack_target_pos.is_some()
            {
                try_engage_target_with_grid(
                    ctx.data,
                    ctx.rng,
                    ctx.objects,
                    ctx.monsters,
                    mi,
                    ctx.datum_ids.as_deref_mut(),
                )
            } else if ctx.monsters[mi].special_requested {
                if (ctx.monsters[mi].flags & 0x0080_0000) != 0
                    && let Some(mons_def) = ctx.data.monster_defs.get(&ctx.monsters[mi].monster_tag)
                {
                    let obj_idx = ctx.monsters[mi].object_index;
                    let my_r = i32::from(ctx.objects[obj_idx].col_radius);
                    if let Some(atk_idx) = choose_attack_with_dz_and_retreat(
                        ctx.data,
                        mons_def,
                        &ctx.monsters[mi],
                        None,
                        0,
                        0,
                        my_r,
                        0,
                        None,
                        ctx.datum_ids.as_deref(),
                    ) {
                        start_monster_attack_with_datum_ids(
                            ctx.data,
                            ctx.rng,
                            ctx.objects,
                            ctx.monsters,
                            mi,
                            atk_idx,
                            ctx.datum_ids.as_deref(),
                        );
                        return true;
                    }
                }
                ctx.monsters[mi].special_requested = false;
                false
            } else {
                false
            }
        }
        _ => false,
    }
}
