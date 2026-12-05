use super::*;

pub(super) fn lead_target(
    data: &M3Data,
    objects: &[M3Object],
    monsters: &[M3Monster],
    mi: usize,
    ti: usize,
) -> Option<(i32, i32)> {
    let mo = &objects[monsters[mi].object_index];
    let to = &objects[monsters[ti].object_index];
    let dx = to.x - mo.x;
    let dy = to.y - mo.y;
    let mut vx = i32::from(to.vx);
    let mut vy = i32::from(to.vy);
    if dx > 0x1e00 || dy > 0x1e00 {
        vx = 0;
        vy = 0;
    } else {
        let impassable = data
            .monster_defs
            .get(&monsters[ti].monster_tag)
            .map_or(0, |d| d.impassable_mask());
        let w = i32::from(data.mesh.mesh.cell_width);
        let h = i32::from(data.mesh.mesh.cell_height);
        let tcx = to.x >> 9;
        let tcy = to.y >> 9;
        let mut blocked = 0;
        for cy in (tcy - 2).clamp(0, h - 1)..=(tcy + 2).clamp(0, h - 1) {
            for cx in (tcx - 2).clamp(0, w - 1)..=(tcx + 2).clamp(0, w - 1) {
                let flags = mesh_cell(&data.mesh.mesh, cx, cy).flags;
                let mask = (1u16 << ((flags >> 4) & 0xf)) | (1u16 << (flags & 0xf));
                if (impassable & mask) != 0 {
                    blocked += 1;
                }
            }
        }
        if blocked >= 4 {
            vx = 0;
            vy = 0;
        }
    }
    if dx.abs() >= 0x2800 || dy.abs() >= 0x2800 {
        return None;
    }
    let bx = dx >> 3;
    let by = dy >> 3;
    let spd = i32::from(monsters[mi].movement_speed);
    let a = vx * vx + vy * vy - spd * spd;
    let b = 2 * vx * bx + 2 * vy * by;
    let disc = b
        .wrapping_mul(b)
        .wrapping_sub(4i32.wrapping_mul(a).wrapping_mul(bx * bx + by * by));
    if disc < 0 || a == 0 {
        return None;
    }
    let sq = isqrt(disc);
    let denom = 2 * a;
    let t1 = (sq - b) / denom;
    let t2 = (-b - sq) / denom;
    let t = if t1 < 0 || (t2 >= 0 && t2 < t1) {
        t2
    } else {
        t1
    };
    if t <= 0 {
        return None;
    }
    let ticks = (t << 3).min(0x12c);
    let max_x = (i32::from(data.mesh.mesh.cell_width) << 9) - 1;
    let max_y = (i32::from(data.mesh.mesh.cell_height) << 9) - 1;
    Some((
        (to.x + vx * ticks).clamp(0, max_x),
        (to.y + vy * ticks).clamp(0, max_y),
    ))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_recalculated_move_path(
    tick: u32,
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    goal: (i32, i32),
    map_actions: Option<&mut crate::map_actions::MapActionRuntime>,
    fire: Option<&crate::fire::FireState>,
    path_scratch: &mut crate::pathfinding::PathScratch,
) {
    let obj_idx = monsters[mi].object_index;
    let ox = objects[obj_idx].x;
    let oy = objects[obj_idx].y;
    let impassable = data
        .monster_defs
        .get(&monsters[mi].monster_tag)
        .map_or(0, |d| d.impassable_mask());
    let fire_vuln = objects[obj_idx]
        .object_tag
        .and_then(|t| data.object_defs.get(&t))
        .map_or(0, |d| d.effect_modifiers[4]);
    let path_result = crate::pathfinding::new_path_with_fire_and_scratch(
        &data.mesh.mesh,
        impassable,
        (ox, oy),
        goal,
        fire,
        fire_vuln,
        path_scratch,
    );
    monsters[mi].has_path = path_result.is_some();
    let raw_pt = path_result.map_or((ox, oy), |pr| pr.point);
    monsters[mi].path_dest_x = raw_pt.0;
    monsters[mi].path_dest_y = raw_pt.1;
    let object_grid = map_actions.as_deref().map(|ma| &ma.datum_ids.object_grid);
    let ((px, py), at_dest) = crate::pathfinding::adjust_destination_for_obstacles_with_grid(
        data,
        objects,
        monsters,
        mi,
        raw_pt,
        object_grid,
    );
    match at_dest {
        crate::pathfinding::AtDestChange::Clear => {
            monsters[mi].flags &= !MONS_FLAG_AT_DEST;
        }
        crate::pathfinding::AtDestChange::Set => {
            monsters[mi].flags |= MONS_FLAG_AT_DEST;
        }
        crate::pathfinding::AtDestChange::Keep => {}
    }
    let dist = distance_2d(ox, oy, px, py);
    monsters[mi].flags &= !0x4_0000;
    monsters[mi].dest_x = px;
    monsters[mi].dest_y = py;
    monsters[mi].dist_to_dest = dist.min(i32::from(i16::MAX)) as i16;
    monsters[mi].desired_facing = arctangent(px - ox, py - oy);
    if dist < 0x55 && (monsters[mi].flags & MONS_FLAG_AT_DEST) == 0 {
        monster_is_at_destination_with_ma(tick, data, rng, objects, monsters, mi, map_actions);
    } else {
        let sub = if (monsters[mi].flags2 & 0x400) != 0 {
            0x15
        } else if monsters[mi].action == ACTION_MOVING {
            monsters[mi].sub_action
        } else {
            0
        };
        set_monster_action(data, rng, objects, monsters, mi, ACTION_MOVING, sub);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn recalculate_monster_path(
    tick: u32,
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    map_actions: Option<&mut crate::map_actions::MapActionRuntime>,
    fire: Option<&crate::fire::FireState>,
    path_scratch: &mut crate::pathfinding::PathScratch,
) {
    let obj_idx = monsters[mi].object_index;
    monsters[mi].flags &= !MONS_FLAG_RECALC_PATH;

    if (monsters[mi].flags & MONS_FLAG_PICKUP_GOAL) != 0 {
        if let Some(tidx) = monsters[mi].pickup_object {
            let tgen = monsters[mi].pickup_object_gen;
            if monster_could_pick_up_object(data, objects, monsters, mi, tidx, tgen) != 0 {
                let goal = (objects[tidx].x, objects[tidx].y);
                apply_recalculated_move_path(
                    tick,
                    data,
                    rng,
                    objects,
                    monsters,
                    mi,
                    goal,
                    map_actions,
                    fire,
                    path_scratch,
                );
                return;
            }
        }
        monsters[mi].flags &= !MONS_FLAG_PICKUP_GOAL;
        set_most_appropriate_monster_action(data, rng, objects, monsters, mi);
        return;
    }

    if (monsters[mi].flags2 & 0x30000) != 0 {
        let activate = (monsters[mi].flags2 & 0x10000) != 0;
        if let Some(tidx) = monsters[mi].pickup_object
            && objects.get(tidx).is_some_and(|o| {
                o.generation == monsters[mi].pickup_object_gen
                    && monster_can_activate_object(objects, tidx, activate)
            })
        {
            let goal = (objects[tidx].x, objects[tidx].y);
            apply_recalculated_move_path(
                tick,
                data,
                rng,
                objects,
                monsters,
                mi,
                goal,
                map_actions,
                fire,
                path_scratch,
            );
            return;
        }
        monsters[mi].flags2 &= !0x30000;
        set_most_appropriate_monster_action(data, rng, objects, monsters, mi);
        return;
    }

    if (monsters[mi].flags & MONS_FLAG_CHASING) != 0 {
        let ox = objects[obj_idx].x;
        let oy = objects[obj_idx].y;
        let mut goal = (ox, oy);
        let mut range_status = 0i32;
        let mut target_approaching = false;
        let b2 = i32::from(monsters[mi].timer_b2);
        let led_target = if (monsters[mi].flags & MONS_FLAG_TEMP_DEST) != 0
            && let Some(pos) = monsters[mi].attack_target_pos
        {
            Some((None, pos[0], pos[1], i32::from(pos[2] as i16)))
        } else if (monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0
            && let Some(ti) = monsters[mi].target
            && ti < monsters.len()
        {
            let to = &objects[monsters[ti].object_index];
            let (tx, ty, tz) = if b2 > 0 {
                (
                    to.x + i32::from(to.vx) * b2,
                    to.y + i32::from(to.vy) * b2,
                    (to.z - i32::from(to.min_z)) + i32::from(to.vz) * b2,
                )
            } else {
                (to.x, to.y, to.z - i32::from(to.min_z))
            };
            Some((Some(ti), tx, ty, tz))
        } else {
            None
        };
        let dist_led = led_target.map_or(0, |(_, tx, ty, _)| distance_2d(ox, oy, tx, ty));
        if dist_led < 0x800 {
            monsters[mi].flags |= 0x100;
        } else {
            monsters[mi].flags &= !0x100;
        }
        if (monsters[mi].flags & 0x8_0000) != 0 {
            let too_close = led_target.is_none_or(|(ti_opt, _, _, _)| {
                let Some(ti) = ti_opt else {
                    return true;
                };
                let min_r = data
                    .monster_defs
                    .get(&monsters[ti].monster_tag)
                    .map_or(0, |d| i32::from(d.i16_at(0x1f4)));
                dist_led < min_r
            });
            if too_close {
                range_status = i32::MIN;
            } else {
                monsters[mi].flags &= !0x10_0000;
                range_status = 0;
            }
        } else if let Some((ti_opt, tx, ty, tz)) = led_target
            && let Some(mons_def) = data.monster_defs.get(&monsters[mi].monster_tag)
        {
            let my_r = i32::from(objects[obj_idx].col_radius);
            let (tgt_monster, tgt_r, dist_unled, dz_unled) = if let Some(ti) = ti_opt {
                let to = &objects[monsters[ti].object_index];
                (
                    Some(&monsters[ti]),
                    i32::from(to.col_radius),
                    distance_2d(ox, oy, to.x, to.y),
                    objects[obj_idx].z - (to.z - i32::from(to.min_z)),
                )
            } else {
                (
                    None,
                    0,
                    distance_2d(ox, oy, tx, ty),
                    objects[obj_idx].z - tz,
                )
            };
            let dz_led = objects[obj_idx].z - tz;
            let datum_ids_ref = map_actions.as_deref().map(|ma| &ma.datum_ids);
            let atk = crate::combat::choose_attack_for_path_with_datum_ids(
                data,
                mons_def,
                &monsters[mi],
                tgt_monster,
                dist_unled,
                dz_unled,
                my_r,
                tgt_r,
                datum_ids_ref,
            );
            if let Some(atk_idx) = atk {
                let atk = &mons_def.attacks[atk_idx];
                let eff_proj = crate::setup::effective_attack_projectile_opt(
                    datum_ids_ref,
                    monsters[mi].monster_tag,
                    atk_idx,
                    atk,
                );
                let (min_r, max_r) = crate::combat::attack_effective_range_with_proj(
                    data, atk, eff_proj, my_r, tgt_r, dist_led, dz_led,
                );
                if dist_led < min_r {
                    range_status = dist_led - min_r;
                } else if dist_led < max_r
                    || dist_led - i32::from(monsters[mi].movement_speed) * b2 < min_r
                {
                    monsters[mi].dest_x = ox;
                    monsters[mi].dest_y = oy;
                    range_status = 0;
                } else {
                    range_status = dist_led - max_r;
                }
            }
        }

        if let Some((ti_opt, tx, ty, _)) = led_target {
            if let Some(ti) = ti_opt {
                let to = &objects[monsters[ti].object_index];
                goal = lead_target(data, objects, monsters, mi, ti).unwrap_or((to.x, to.y));
                if monsters[ti].action == ACTION_MOVING
                    && angle_delta(monsters[ti].desired_facing, monsters[mi].desired_facing).abs()
                        >= 0x4000
                {
                    target_approaching = true;
                }
            } else {
                goal = (tx, ty);
            }
        }

        if range_status < 0 {
            if let Some((rx, ry, _)) = crate::map_actions::find_retreat_destination(
                mi,
                Some(goal),
                data,
                objects,
                monsters,
            ) {
                goal = (rx, ry);
            }
            monsters[mi].flags |= 0x10_0000;
            apply_recalculated_move_path(
                tick,
                data,
                rng,
                objects,
                monsters,
                mi,
                goal,
                map_actions,
                fire,
                path_scratch,
            );
            return;
        }

        if goal.0 != ox || goal.1 != oy {
            monsters[mi].desired_facing = arctangent(goal.0 - ox, goal.1 - oy);
        }
        if (monsters[mi].flags & 0x8_0000) != 0 {
            monsters[mi].flags &= 0xffe7_fde6;
            set_monster_action(data, rng, objects, monsters, mi, ACTION_TURNING, 0);
            return;
        }
        monsters[mi].flags &= 0xffe7_ffff;
        if let Some(mons_def) = data.monster_defs.get(&monsters[mi].monster_tag)
            && mons_def.monster_class() == 1
        {
            let hold_to_turn = (range_status == 0
                && ((monsters[mi].flags & 0x1_0000) == 0
                    || target_approaching
                    || (monsters[mi].flags & MONS_FLAG_IMMOVABLE) != 0))
                || (monsters[mi].flags & 0x4) == 0;
            if hold_to_turn {
                monsters[mi].flags &= 0xffe7_ffdf;
                set_monster_action(data, rng, objects, monsters, mi, ACTION_TURNING_TO_MOVE, 0);
                return;
            }
        }
        if (((monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0 && monsters[mi].target.is_some())
            || ((monsters[mi].flags & MONS_FLAG_TEMP_DEST) != 0
                && monsters[mi].attack_target_pos.is_some()))
            && monsters[mi].guard_pos.is_none()
            && (monsters[mi].flags & MONS_FLAG_IMMOVABLE) == 0
        {
            apply_recalculated_move_path(
                tick,
                data,
                rng,
                objects,
                monsters,
                mi,
                goal,
                map_actions,
                fire,
                path_scratch,
            );
            return;
        }
    }

    if monsters[mi].waypoint_count > 0 {
        let wp_idx = monsters[mi].waypoint_index.max(0) as usize;
        if let Some(&[wx, wy]) = monsters[mi].waypoints.get(wp_idx) {
            apply_recalculated_move_path(
                tick,
                data,
                rng,
                objects,
                monsters,
                mi,
                (wx, wy),
                map_actions,
                fire,
                path_scratch,
            );
            return;
        }
    }

    if (monsters[mi].flags & MONS_FLAG_FACE_GOAL) != 0 {
        monsters[mi].flags &= !MONS_FLAG_FACE_GOAL;
        monsters[mi].desired_facing = monsters[mi].goal_facing;
        set_monster_action(data, rng, objects, monsters, mi, ACTION_TURNING, 0);
    }
}

pub(super) const SITE_MONS_CONFUSED: u32 = 97;

pub(super) fn monster_confused(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    datum_ids: Option<&crate::setup::DatumIds>,
) {
    let obj_idx = monsters[mi].object_index;
    if (monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0 {
        monsters[mi].flags2 &= 0xffff_7ddf;
        monsters[mi].flags = (monsters[mi].flags & 0xde7e_ffe0) | 0x8000;
        monsters[mi].special_requested = false;
        monsters[mi].target = None;
    }
    let mut do_move = true;
    if (rng.draw(SITE_MONS_CONFUSED) & 1) != 0
        && let Some(mons_def) = data.monster_defs.get(&monsters[mi].monster_tag)
    {
        for (atk_idx, atk) in mons_def.attacks.iter().enumerate() {
            if let Some(proj_tag) = crate::setup::effective_attack_projectile_opt(
                datum_ids,
                monsters[mi].monster_tag,
                atk_idx,
                atk,
            ) && data
                .proj_defs
                .get(&proj_tag)
                .is_some_and(|p| (p.tag.flags & 0x2000) != 0)
            {
                do_move = false;
                break;
            }
        }
    }
    let angle_roll = rng.draw(SITE_MONS_CONFUSED);
    let tidx = (((i32::from(angle_roll) + 0x20) & 0xffff) >> 6) as usize;
    let t = mandrake_math::engine::trig_tables();
    let x = ((i32::from(t.cosine[tidx]) << 9) >> 14) + objects[obj_idx].x;
    let y = ((i32::from(t.sine[tidx]) << 9) >> 14) + objects[obj_idx].y;
    let z = crate::physics::get_mesh_height(
        &data.mesh.mesh,
        x,
        y,
        crate::physics::MeshHeightMode::Physical,
    );
    if !do_move {
        if (monsters[mi].flags2 & 0x8000) == 0 {
            let cur_fl = monsters[mi].flags;
            objects[obj_idx].flags &= !0x0080_0000;
            monsters[mi].attack_target_pos = Some([x, y, z]);
            monsters[mi].guard_pos = None;
            monsters[mi].special_requested = false;
            monsters[mi].flags = (cur_fl & 0x7f06_bf77) | 0x8037;
            monsters[mi].flags2 &= 0xfffc_f9ff;
            monsters[mi].waypoint_count = 0;
        }
        return;
    }
    let desired_facing = rng.draw(SITE_MONS_CONFUSED);
    monsters[mi].waypoints = vec![[x, y]];
    monsters[mi].waypoint_count = 1;
    monsters[mi].waypoint_index = 0;
    monsters[mi].desired_facing = desired_facing;
    monsters[mi].flags = (monsters[mi].flags | MONS_FLAG_RECALC_PATH)
        & !(MONS_FLAG_AT_DEST | MONS_FLAG_MAP_ACTION_MOVE);
}
