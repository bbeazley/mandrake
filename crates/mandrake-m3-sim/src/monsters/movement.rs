use super::*;

pub(super) fn mesh_slope_angle(
    mesh: &mandrake_tag::mesh::MeshTag,
    x: i32,
    y: i32,
    mode: crate::physics::MeshHeightMode,
    angle: u16,
    radius: i16,
) -> i16 {
    let r = i32::from(radius);
    let idx = (angle.wrapping_add(0x20) >> 6) as usize;
    let t = trig_tables();
    let dx = (i32::from(t.cosine[idx]) * r) >> 14;
    let dy = (i32::from(t.sine[idx]) * r) >> 14;
    let max_x = (i32::from(mesh.cell_width) - 2) * 0x200;
    let max_y = (i32::from(mesh.cell_height) - 2) * 0x200;
    let px = x + dx;
    let py = y + dy;
    if px > 0x200 && px < max_x && py > 0x200 && py < max_y {
        let qx = x - dx;
        let qy = y - dy;
        if qx > 0x200 && qx < max_x && qy > 0x200 && qy < max_y {
            let h1 = crate::physics::get_mesh_height(mesh, px, py, mode) as i16;
            let h2 = crate::physics::get_mesh_height(mesh, qx, qy, mode) as i16;
            return arctangent(r * 2, i32::from(h1) - i32::from(h2)) as i16;
        }
    }
    0
}

pub(crate) fn align_object_to_mesh(
    mesh: &mandrake_tag::mesh::MeshTag,
    obj: &mut M3Object,
    mode: crate::physics::MeshHeightMode,
) {
    obj.pitch = mesh_slope_angle(mesh, obj.x, obj.y, mode, obj.facing, obj.col_radius);
    obj.roll = mesh_slope_angle(
        mesh,
        obj.x,
        obj.y,
        mode,
        obj.facing.wrapping_add(0x4000),
        obj.col_radius,
    );
}

pub(crate) fn build_cell_impassability_flags(
    mesh: &mandrake_tag::MeshTag,
    imp: u16,
    px: i32,
    py: i32,
) -> u8 {
    if imp == 0 {
        return 0;
    }
    const TABLE: [[(i32, i32, u8); 8]; 2] = [
        [
            (0, 0, 0),
            (0, 0, 1),
            (0, 0, 0),
            (0, 0, 0),
            (0, -1, 3),
            (-1, 0, 3),
            (0, 1, 2),
            (1, 0, 2),
        ],
        [
            (0, 0, 2),
            (0, 0, 3),
            (0, 0, 0),
            (0, 0, 0),
            (0, -1, 0),
            (-1, 0, 1),
            (0, 1, 1),
            (1, 0, 0),
        ],
    ];
    let w = i32::from(mesh.cell_width);
    let h = i32::from(mesh.cell_height);
    if w <= 0 || h <= 0 {
        return 0;
    }
    let raw_cx = px >> 9;
    let raw_cy = py >> 9;
    let cx = raw_cx.clamp(1, (w - 2).max(1));
    let cy = raw_cy.clamp(1, (h - 2).max(1));
    let par = ((raw_cx ^ raw_cy) & 1) as usize;
    let mut bits = 0u8;
    for k in [0usize, 1, 4, 5, 6, 7] {
        let (dx, dy, tri) = TABLE[par][k];
        let c = mesh_cell(mesh, cx + dx, cy + dy);
        let t = if (tri & 1) != 0 {
            c.flags & 0xf
        } else {
            (c.flags >> 4) & 0xf
        };
        if (imp & (1u16 << t)) != 0 {
            bits |= 1u8 << k;
        }
    }
    bits
}

pub(crate) fn move_monster_object(
    data: &M3Data,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    mut datum_ids: Option<&mut crate::setup::DatumIds>,
) -> u32 {
    let obj_idx = monsters[mi].object_index;
    monsters[mi].flags2 &= !0x1;
    if (objects[obj_idx].flags & 0x80_0000) != 0 {
        return 0;
    }
    let vx = i32::from(objects[obj_idx].vx);
    let vy = i32::from(objects[obj_idx].vy);
    if vx == 0 && vy == 0 {
        return 0;
    }

    let mesh = &data.mesh.mesh;
    let w = i32::from(mesh.cell_width);
    let h = i32::from(mesh.cell_height);
    let old_x = objects[obj_idx].x;
    let old_y = objects[obj_idx].y;
    let old_z = objects[obj_idx].z;
    let saved_hover = (old_z
        - crate::physics::get_mesh_height(
            mesh,
            old_x,
            old_y,
            crate::physics::MeshHeightMode::Surface,
        )) as i16;
    let mut new_x = old_x + vx;
    let mut new_y = old_y + vy;
    let mut move_flags = 0u32;

    if new_x < 0x3e0 {
        new_x = 0x3e0;
        move_flags |= MOVE_FLAG_BOUNDS;
    } else if new_x >= (w << 9) - 0x3e0 {
        new_x = (w << 9) - 0x3e1;
        move_flags |= MOVE_FLAG_BOUNDS;
    }
    if new_y < 0x3e0 {
        new_y = 0x3e0;
        move_flags |= MOVE_FLAG_BOUNDS;
    } else if new_y >= (h << 9) - 0x3e0 {
        new_y = (h << 9) - 0x3e1;
        move_flags |= MOVE_FLAG_BOUNDS;
    }

    let compute_ground_z = |x: i32, y: i32, obj: &M3Object| -> (i32, i32, bool) {
        let obj_def = obj.object_tag.and_then(|id| data.object_defs.get(&id));
        let phys =
            crate::physics::get_mesh_height(mesh, x, y, crate::physics::MeshHeightMode::Physical);
        let mut ground_z = phys;
        let mut has_media = false;
        let cell = mesh_cell(mesh, x >> 9, y >> 9);
        if (cell.flags & 0x1800) != 0 {
            let mz =
                crate::physics::get_mesh_height(mesh, x, y, crate::physics::MeshHeightMode::Media);
            if mz > ground_z {
                has_media = true;
                if (obj.flags & crate::physics::OBJ_FLAG_FLOATS) != 0 {
                    ground_z = mz;
                }
            }
        }
        let z =
            if obj_def.is_some_and(|d| (d.flags & crate::physics::OBJE_FLAG_FOLLOWS_GROUND) != 0) {
                let surf = crate::physics::get_mesh_height(
                    mesh,
                    x,
                    y,
                    crate::physics::MeshHeightMode::Surface,
                );
                if surf != crate::physics::MESH_HEIGHT_VOID {
                    surf + i32::from(saved_hover)
                } else {
                    old_z
                }
            } else {
                ground_z
            };
        (z, phys, has_media)
    };

    let (pre_z, _, _) = compute_ground_z(new_x, new_y, &objects[obj_idx]);
    let my_mons_def = data.monster_defs.get(&monsters[mi].monster_tag);
    let my_r = i32::from(objects[obj_idx].col_radius);
    let my_min_z = i32::from(objects[obj_idx].min_z);
    let my_max_z = i32::from(objects[obj_idx].max_z);
    let my_owner = objects[obj_idx].owner_object;
    let new_cx = new_x >> 9;
    let new_cy = new_y >> 9;
    let dx_cell = if (new_x & 0x1ff) < 0x100 { -1 } else { 1 };
    let dy_cell = if (new_y & 0x1ff) < 0x100 { -1 } else { 1 };

    let mut hit_x = new_x;
    let mut hit_y = new_y;
    let mut multi_hit = false;

    let use_grid = datum_ids
        .as_deref()
        .is_some_and(|d| d.object_grid.is_initialized());
    'cells: for d in 0..4 {
        let cx = new_cx + if (d & 1) != 0 { dx_cell } else { 0 };
        let cy = new_cy + if (d & 2) != 0 { dy_cell } else { 0 };
        let mut check_other = |other_idx: usize| -> bool {
            if other_idx == obj_idx || Some(other_idx) == my_owner {
                return false;
            }
            let other = &objects[other_idx];
            if (other.flags & crate::physics::OBJ_FLAG_COLLIDABLE) == 0
                || (other.flags & OBJ_FLAG_INACTIVE) != 0
            {
                return false;
            }
            let dx = new_x - other.x;
            let dy = new_y - other.y;
            let dz = other.z - pre_z;
            let mut r_sum = my_r + i32::from(other.col_radius) + 0x55;
            if other.owner_type == 1 && other.scenery_impassable {
                r_sum = 0;
            } else if other.owner_type == 2
                && let Some(other_mi) = other.owner_index
                && other_mi < monsters.len()
                && let (Some(md1), Some(md2)) = (
                    my_mons_def,
                    data.monster_defs.get(&monsters[other_mi].monster_tag),
                )
            {
                let h1 = md1.i16_at(0x82);
                let h2 = md2.i16_at(0x82);
                if (h1 > 0 && h2 == 0) || (h1 == 0 && h2 > 0) {
                    r_sum = 0;
                } else if ((md1.flags | md2.flags) & 0x40_0000) != 0
                    && md1.u16_at(0x1b6) != 5
                    && md2.u16_at(0x1b6) != 5
                    && (monsters[mi].flags2 & 0x4000) == 0
                    && (monsters[other_mi].flags2 & 0x4000) == 0
                    && monsters[other_mi].team == monsters[mi].team
                {
                    r_sum = i32::from(md1.i16_at(0x5a)) + i32::from(md2.i16_at(0x5a));
                }
            }
            if dx.abs() >= r_sum || dy.abs() >= r_sum {
                return false;
            }
            let z_lo = my_min_z - i32::from(other.max_z);
            let z_hi = my_max_z - i32::from(other.min_z);
            if dz <= z_lo || dz >= z_hi {
                return false;
            }
            let r2 = r_sum * r_sum;
            if dx * dx + dy * dy >= r2 {
                return false;
            }
            if other.owner_type == 2 {
                let ox = other.x - old_x;
                let oy = other.y - old_y;
                if ox * ox + oy * oy <= (r2 >> 6) {
                    return false;
                }
                if vx * ox + vy * oy <= 0 {
                    return false;
                }
            }
            if (move_flags & crate::physics::MOVE_FLAG_OBJECT) != 0 {
                move_flags |= crate::physics::MOVE_FLAG_MULTI_OBJECT;
                multi_hit = true;
                return true;
            }
            let angle = arctangent(dx, dy);
            let tidx = (((i32::from(angle) + 0x20) & 0xffff) >> 6) as usize;
            let t = trig_tables();
            hit_x = other.x + ((i32::from(t.cosine[tidx]) * r_sum) >> 14);
            hit_y = other.y + ((i32::from(t.sine[tidx]) * r_sum) >> 14);
            move_flags |= crate::physics::MOVE_FLAG_OBJECT | ((other_idx as u32) << 16);
            if ((other.flags | objects[obj_idx].flags) & 0x2000) != 0 {
                move_flags |= 0x40;
            }
            false
        };
        if use_grid {
            let grid = &datum_ids.as_deref().unwrap().object_grid;
            for other_idx in grid.iter_cell(cx, cy) {
                if check_other(other_idx) {
                    break 'cells;
                }
            }
            if !grid.oob_objects().is_empty() {
                for &other_idx in grid.oob_objects() {
                    if (objects[other_idx].x >> 9) == cx
                        && (objects[other_idx].y >> 9) == cy
                        && check_other(other_idx)
                    {
                        break 'cells;
                    }
                }
            }
        } else {
            let mut cell_objs: Vec<usize> = (0..objects.len())
                .filter(|&other_idx| {
                    if other_idx == obj_idx || Some(other_idx) == my_owner {
                        return false;
                    }
                    let other = &objects[other_idx];
                    (other.flags & crate::physics::OBJ_FLAG_COLLIDABLE) != 0
                        && (other.flags & OBJ_FLAG_INACTIVE) == 0
                        && (other.x >> 9) == cx
                        && (other.y >> 9) == cy
                })
                .collect();
            cell_objs.sort_unstable_by(|&a, &b| objects[b].cell_order.cmp(&objects[a].cell_order));
            for other_idx in cell_objs {
                if check_other(other_idx) {
                    break 'cells;
                }
            }
        }
    }

    if multi_hit {
        return move_flags;
    }

    let imp = my_mons_def.map_or(0, |d| d.impassable_mask());
    if imp != 0 {
        let old_cx = old_x >> 9;
        let old_cy = old_y >> 9;
        let mut new_cx = hit_x >> 9;
        let mut new_cy = hit_y >> 9;
        let cur_flags = monsters[mi].cell_impassability_flags;
        let mut parity = (new_cx ^ new_cy) & 1;

        if cur_flags != 0 {
            let blk_x = (new_cx < old_cx && (cur_flags & 0x20) != 0)
                || (new_cx > old_cx && (cur_flags & 0x80) != 0);
            let blk_y = (new_cy < old_cy && (cur_flags & 0x10) != 0)
                || (new_cy > old_cy && (cur_flags & 0x40) != 0);
            let allow_diag =
                blk_x && blk_y && (imp & (1u16 << get_mesh_terrain_type(mesh, hit_x, hit_y))) == 0;
            if !allow_diag {
                if blk_x {
                    hit_x = old_x;
                    new_cx = old_cx;
                    move_flags |= 0x10;
                    parity ^= 1;
                }
                if blk_y {
                    hit_y = old_y;
                    new_cy = old_cy;
                    move_flags |= 0x10;
                    parity ^= 1;
                }
            }
        }

        if new_cx == old_cx && new_cy == old_cy {
            if cur_flags != 0 {
                let fx = hit_x & 0x1ff;
                let fy = hit_y & 0x1ff;
                let ey = if parity != 0 { 0x1ff - fy } else { fy };
                let blocked_diag = if ey > fx {
                    (cur_flags & 0x1) != 0
                } else {
                    (cur_flags & 0x2) != 0
                };
                if blocked_diag {
                    let tri0_imp = (cur_flags & 0x1) != 0;
                    if parity == 0 {
                        let base_x = (hit_x & !0x1ff) + ey;
                        let base_y = (hit_y & !0x1ff) + ey;
                        if tri0_imp {
                            if (base_x & 0x1ff) < 0x100 {
                                hit_x = base_x + 1;
                                hit_y = base_y;
                            } else {
                                hit_x = base_x;
                                hit_y = base_y - 1;
                            }
                        } else if (base_x & 0x1ff) > 0x100 {
                            hit_x = base_x - 1;
                            hit_y = base_y;
                        } else {
                            hit_x = base_x;
                            hit_y = base_y + 1;
                        }
                    } else {
                        let base_x = (hit_x & !0x1ff) + ey;
                        let base_y = (hit_y & !0x1ff) - ey;
                        let diag_y = base_y + 0x1ff;
                        if tri0_imp {
                            if (base_x & 0x1ff) < 0x100 {
                                hit_x = base_x + 1;
                                hit_y = diag_y;
                            } else {
                                hit_x = base_x;
                                hit_y = base_y + 0x200;
                            }
                        } else if (base_x & 0x1ff) > 0x100 {
                            hit_x = base_x - 1;
                            hit_y = diag_y;
                        } else {
                            hit_x = base_x;
                            hit_y = base_y + 0x1fe;
                        }
                    }
                    move_flags |= 0x10;
                }
            }
        } else {
            let nf = build_cell_impassability_flags(mesh, imp, hit_x, hit_y);
            if (nf & 0x3) == 0x3
                || (nf & 0xf0) == 0xf0
                || (parity == 0 && ((nf & 0x91) == 0x91 || (nf & 0x62) == 0x62))
            {
                return move_flags | 0x10;
            }
        }

        let terrain = get_mesh_terrain_type(mesh, hit_x, hit_y);
        if (imp & (1u16 << terrain)) != 0 {
            return move_flags | 0x10;
        }
        if (move_flags & 0x10) != 0 && (move_flags & crate::physics::MOVE_FLAG_OBJECT) != 0 {
            return move_flags;
        }
    }

    let (new_z, phys, has_media) = compute_ground_z(hit_x, hit_y, &objects[obj_idx]);
    let mut new_obj_flags = crate::physics::OBJ_FLAG_ON_GROUND;
    let dst_cell = mesh_cell(mesh, hit_x >> 9, hit_y >> 9);
    if has_media && new_z < i32::from(dst_cell.media_height) {
        new_obj_flags = crate::physics::OBJ_FLAG_ON_GROUND | crate::physics::OBJ_FLAG_IN_MEDIA;
        if (objects[obj_idx].flags & crate::physics::OBJ_FLAG_IN_MEDIA) == 0 {
            move_flags |= crate::physics::MOVE_FLAG_ENTERED_MEDIA;
        }
        if new_z + i32::from(objects[obj_idx].max_z) < i32::from(dst_cell.media_height) {
            new_obj_flags |= crate::physics::OBJ_FLAG_SUBMERGED;
        }
    } else if (objects[obj_idx].flags & crate::physics::OBJ_FLAG_IN_MEDIA) != 0 {
        move_flags |= crate::physics::MOVE_FLAG_EXITED_MEDIA;
    }
    let cell_changed = (hit_x >> 9) != (old_x >> 9) || (hit_y >> 9) != (old_y >> 9);
    if cell_changed {
        let next_order = crate::setup::alloc_cell_order_opt(datum_ids.as_deref_mut(), objects);
        objects[obj_idx].cell_order = next_order;
        monsters[mi].cell_impassability_flags =
            build_cell_impassability_flags(mesh, imp, hit_x, hit_y);
    }
    if hit_x != old_x || hit_y != old_y || new_z != old_z {
        monsters[mi].flags2 |= 0x1;
        if my_mons_def.is_some_and(|d| (d.flags & 0x80_0000) != 0) {
            let mode = if (objects[obj_idx].flags & crate::physics::OBJ_FLAG_FLOATS) == 0 {
                crate::physics::MeshHeightMode::Physical
            } else {
                crate::physics::MeshHeightMode::Surface
            };
            align_object_to_mesh(mesh, &mut objects[obj_idx], mode);
        }
    }
    objects[obj_idx].x = hit_x;
    objects[obj_idx].y = hit_y;
    if cell_changed && let Some(d) = datum_ids {
        d.object_grid.update_object(objects, obj_idx);
    }
    objects[obj_idx].z = new_z;
    objects[obj_idx].height_above_mesh = (new_z - phys) as i16;
    objects[obj_idx].flags = (objects[obj_idx].flags & !0x1f0) | new_obj_flags;
    move_flags
}

pub(crate) fn drop_invalid_moving_target(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
) {
    if (monsters[mi].flags & (MONS_FLAG_CHASING | MONS_FLAG_HAS_TARGET))
        != (MONS_FLAG_CHASING | MONS_FLAG_HAS_TARGET)
    {
        return;
    }
    let Some(mons_def) = data.monster_defs.get(&monsters[mi].monster_tag) else {
        return;
    };
    let drop_target = match monsters[mi].target {
        Some(ti) => {
            let target_dead = (monsters[ti].flags & MONS_FLAG_INACTIVE) != 0 || !monsters[ti].alive;
            let target_flying = data
                .monster_defs
                .get(&monsters[ti].monster_tag)
                .is_some_and(|d| (d.flags & 0x8) != 0);
            let melee_only = mons_def.u16_at(0x1b6) == 0;
            target_dead || (melee_only && target_flying)
        }
        None => true,
    };
    if drop_target {
        monsters[mi].flags &= !0x19;
        set_monster_action(data, rng, objects, monsters, mi, ACTION_STANDING, 0);
    }
}

pub fn monster_moving(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
) {
    monster_moving_with_datum_ids(data, rng, objects, monsters, mi, None);
}

pub(crate) fn monster_moving_with_datum_ids(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    datum_ids: Option<&mut crate::setup::DatumIds>,
) {
    let obj_idx = monsters[mi].object_index;
    let mons_tag = monsters[mi].monster_tag;
    let Some(mons_def) = data.monster_defs.get(&mons_tag) else {
        return;
    };

    drop_invalid_moving_target(data, rng, objects, monsters, mi);

    let action = monsters[mi].action;
    let smooth = monsters[mi].sub_action == 0x16
        || (mons_def.flags & 0x1) != 0
        || objects[obj_idx].is_skeletal;

    if action == ACTION_MOVING && monsters[mi].dist_to_dest <= 0 {
        monsters[mi].flags |= MONS_FLAG_RECALC_PATH;
    }

    let mut recalc_angle = false;
    if monsters[mi].field_0f > 0 {
        monsters[mi].field_0f -= 1;
    } else {
        recalc_angle = true;
    }

    let frame_advanced = (objects[obj_idx].flags & 0x1) != 0;
    if !frame_advanced && !smooth {
        return;
    }

    let dx = monsters[mi].dest_x - objects[obj_idx].x;
    let dy = monsters[mi].dest_y - objects[obj_idx].y;

    if recalc_angle {
        if action == ACTION_MOVING && dx != 0 && dy != 0 {
            monsters[mi].desired_facing = arctangent(dx, dy);
        }
        monsters[mi].field_0f = 15;
    }

    let delta = angle_delta(objects[obj_idx].facing, monsters[mi].desired_facing);
    if delta != 0 || action != ACTION_MOVING {
        let mut turn_rate = i32::from(mons_def.u16_at(0x7c));
        if !smooth {
            turn_rate *= 1;
        }
        let abs_delta = delta.abs();
        let new_facing = if abs_delta > turn_rate {
            let f = if delta > 0 {
                objects[obj_idx].facing.wrapping_add(turn_rate as u16)
            } else {
                objects[obj_idx].facing.wrapping_sub(turn_rate as u16)
            };
            if abs_delta > 0x4000 && mons_def.u16_at(0x10) != 0xffff {
                set_monster_action(data, rng, objects, monsters, mi, ACTION_TURNING, 0);
            }
            f
        } else {
            let f = monsters[mi].desired_facing;
            if monsters[mi].action == ACTION_TURNING {
                set_most_appropriate_monster_action(data, rng, objects, monsters, mi);
            }
            f
        };
        objects[obj_idx].facing = new_facing;
        if (mons_def.flags & 0x80_0000) != 0 {
            let mode = if (objects[obj_idx].flags & crate::physics::OBJ_FLAG_FLOATS) == 0 {
                crate::physics::MeshHeightMode::Physical
            } else {
                crate::physics::MeshHeightMode::Surface
            };
            align_object_to_mesh(&data.mesh.mesh, &mut objects[obj_idx], mode);
        }
    }

    if monsters[mi].action != ACTION_MOVING {
        return;
    }

    if (monsters[mi].flags & MONS_FLAG_AT_DEST) == 0 && monsters[mi].dist_to_dest <= 0 && delta != 0
    {
        objects[obj_idx].vx = 0;
        objects[obj_idx].vy = 0;
        objects[obj_idx].vz = 0;
        return;
    }

    let terrain = get_mesh_terrain_type(&data.mesh.mesh, objects[obj_idx].x, objects[obj_idx].y);
    let terrain_mult = i32::from(mons_def.u8_at(0x5c + terrain)) + 1;
    let mut speed_scaled = terrain_mult * i32::from(monsters[mi].movement_speed);
    if monsters[mi].sub_action == 0x15 && mons_def.u16_at(0x22) != 0xffff {
        speed_scaled *= 2;
    }
    let step_speed = speed_scaled >> 8;

    let close_enough = dx < 0x7fff
        && dx > -0x8000
        && dy < 0x7fff
        && dy > -0x8000
        && dx * dx + dy * dy < step_speed * step_speed;

    let move_flags = if close_enough {
        objects[obj_idx].vx = dx as i16;
        objects[obj_idx].vy = dy as i16;
        objects[obj_idx].vz = 0;
        let mf = move_monster_object(data, objects, monsters, mi, datum_ids);
        monsters[mi].dist_to_dest = 0;
        mf
    } else {
        let tidx = (((i32::from(objects[obj_idx].facing) + 0x20) & 0xffff) >> 6) as usize;
        let t = trig_tables();
        objects[obj_idx].vx = ((i32::from(t.cosine[tidx]) * step_speed) >> 14) as i16;
        objects[obj_idx].vy = ((i32::from(t.sine[tidx]) * step_speed) >> 14) as i16;
        objects[obj_idx].vz = 0;
        let mf = move_monster_object(data, objects, monsters, mi, datum_ids);
        monsters[mi].dist_to_dest = monsters[mi].dist_to_dest.wrapping_sub(step_speed as i16);
        mf
    };

    let mut pause_self = false;
    if (move_flags & crate::physics::MOVE_FLAG_OBJECT) != 0 {
        let other_obj_idx = (move_flags >> 16) as usize;
        let mut handled_kind = 0u32;
        if let Some(other_obj) = objects.get(other_obj_idx) {
            if other_obj.owner_type == 3 {
                handled_kind = 1;
            } else if other_obj.owner_type == 2
                && let Some(other_mi) = other_obj.owner_index
                && other_mi < monsters.len()
            {
                let my_class = mons_def.u16_at(0x1b6);
                let other_class = data
                    .monster_defs
                    .get(&monsters[other_mi].monster_tag)
                    .map_or(0, |d| d.u16_at(0x1b6));
                let allied = my_class != 5
                    && other_class != 5
                    && (monsters[mi].flags2 & 0x4000) == 0
                    && (monsters[other_mi].flags2 & 0x4000) == 0
                    && monsters[other_mi].team == monsters[mi].team;
                if allied && (monsters[mi].flags & 0x8) == 0 {
                    if monsters[other_mi].action == ACTION_MOVING
                        && (other_obj.flags & 0x80_0000) == 0
                    {
                        handled_kind = 1;
                        pause_self = true;
                    }
                } else {
                    let notice_flags = if (move_flags & crate::physics::MOVE_FLAG_MULTI_OBJECT) != 0
                    {
                        let raw_diff = objects[obj_idx]
                            .facing
                            .wrapping_sub(monsters[mi].desired_facing);
                        let abs_diff = if raw_diff >= 0x8000 {
                            0x10000 - u32::from(raw_diff)
                        } else {
                            u32::from(raw_diff)
                        };
                        if abs_diff < 0x2000 { 5u32 } else { 4u32 }
                    } else {
                        4u32
                    };
                    let has_target = (monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0;
                    let same_target = has_target && monsters[mi].target == Some(other_mi);
                    let blocked_by_flags = (monsters[mi].flags2 & 0x100) != 0
                        || allied
                        || ((monsters[mi].flags & MONS_FLAG_MAP_ACTION_MOVE) != 0
                            && (notice_flags & 1) == 0);
                    let can_switch = if !has_target {
                        true
                    } else {
                        let old_target = monsters[mi].target;
                        let same_type = old_target.is_some_and(|ti| {
                            monsters[ti].monster_tag == monsters[other_mi].monster_tag
                        });
                        let ranged_soft_switch = my_class == 1
                            && (monsters[mi].flags2 & 0x20) != 0
                            && (monsters[mi].flags & 0x4) == 0;
                        let same_type_soft_switch = my_class != 1
                            && (monsters[mi].flags2 & 0x20) != 0
                            && (notice_flags & 4) != 0
                            && same_type;
                        if ranged_soft_switch || same_type_soft_switch {
                            true
                        } else {
                            let cur_targeting_me =
                                old_target.is_some_and(|ti| monsters[ti].target == Some(mi));
                            let retaliation = (monsters[mi].flags & 0x2000_0000) == 0
                                && ((monsters[mi].flags & 0x4) == 0
                                    || (notice_flags & 1) != 0
                                    || same_type)
                                && monsters[other_mi].target == Some(mi)
                                && !cur_targeting_me;
                            if !retaliation {
                                false
                            } else if (mons_def.flags & 0x200) == 0 {
                                true
                            } else if let Some(ot) = old_target {
                                let mo = &objects[obj_idx];
                                let oo = &objects[monsters[ot].object_index];
                                let no = &objects[monsters[other_mi].object_index];
                                let ang_old =
                                    angle_delta(mo.facing, arctangent(oo.x - mo.x, oo.y - mo.y))
                                        .abs();
                                let ang_new =
                                    angle_delta(mo.facing, arctangent(no.x - mo.x, no.y - mo.y))
                                        .abs();
                                ang_new < ang_old - 0x1000
                            } else {
                                false
                            }
                        }
                    };
                    let notice_new = !blocked_by_flags && can_switch;
                    let notice = same_target || notice_new;
                    handled_kind = u32::from(notice);
                    if notice {
                        if !same_target {
                            let retreat = match my_class {
                                4..=6 => true,
                                0 | 3 => other_class == 2,
                                2 => !has_target || (monsters[mi].flags & 0x0008_0000) != 0,
                                _ => false,
                            };
                            objects[obj_idx].flags &= !0x80_0000;
                            monsters[mi].target = Some(other_mi);
                            let mut fl = (monsters[mi].flags & 0xde2e_fe7f) | 0x0000_8029;
                            if retreat {
                                fl |= 0x0008_0000;
                            } else {
                                fl &= !0x0008_0000;
                            }
                            monsters[mi].flags = fl;
                            monsters[mi].flags2 &= 0xffff_7fdf;
                        }
                        monsters[mi].sub_action = 0;
                        if my_class != 1 {
                            set_monster_action(
                                data,
                                rng,
                                objects,
                                monsters,
                                mi,
                                ACTION_TURNING_TO_MOVE,
                                0,
                            );
                        }
                    }
                }
            }
        }
        if handled_kind == 0 {
            monsters[mi].blocked_ticks = monsters[mi].blocked_ticks.wrapping_add(1);
            if monsters[mi].blocked_ticks == 30 && (monsters[mi].flags & 0x8) == 0 {
                if objects[obj_idx].is_skeletal {
                    let st = mons_def.i16_at(0x16);
                    set_object_skan_animation(data, rng, &mut objects[obj_idx], st, 0x10000);
                }
                objects[obj_idx].flags |= 0x80_0000;
                monsters[mi].timer_b2 = 30;
                monsters[mi].blocked_ticks = 0;
                pause_self = true;
            }
        }
        if pause_self && (objects[obj_idx].flags & 0x80_0000) == 0 {
            if objects[obj_idx].is_skeletal {
                let st = mons_def.i16_at(0x16);
                set_object_skan_animation(data, rng, &mut objects[obj_idx], st, 0x10000);
            }
            objects[obj_idx].flags |= 0x80_0000;
            monsters[mi].timer_b2 = 10;
        }
    } else {
        monsters[mi].blocked_ticks = 0;
    }

    if !pause_self && (objects[obj_idx].flags & 0x80_0000) != 0 && monsters[mi].timer_b2 < 0 {
        if objects[obj_idx].is_skeletal {
            let st = mons_def.i16_at(0x0e);
            set_object_skan_animation(data, rng, &mut objects[obj_idx], st, 0x10000);
        }
        objects[obj_idx].flags &= !0x80_0000;
    }

    if (move_flags & MOVE_FLAG_BOUNDS) != 0 {
        objects[obj_idx].flags |= OBJ_FLAG_INACTIVE;
        monsters[mi].flags |= MONS_FLAG_INACTIVE;
        crate::projectiles::retarget_after_kill(data, rng, objects, monsters, mi, false);
    }
}
