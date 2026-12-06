use mandrake_math::engine::trig_tables;

use crate::data::M3Data;
use crate::monsters::{ACTION_MOVING, angle_delta, distance_2d, set_monster_action};
use crate::physics::{
    MeshHeightMode, OBJ_FLAG_COLLIDABLE, OBJ_FLAG_INACTIVE, distance_3d, get_mesh_height, isqrt,
    m3_arctangent as arctangent, mesh_cell,
};
use crate::rng::M3Rng;
use crate::setup::{M3Monster, M3Object};

pub(super) fn m3_arcsine(val: i32) -> u16 {
    if !(-0x4000..=0x4000).contains(&val) {
        return 0;
    }
    let mut idx = val >> 6;
    let mut state = 0u8;
    let mut prev_diff = 0i32;
    let sin_table = &trig_tables().sine;
    while state != 3 {
        let tidx = if idx < 0 {
            (idx + 0x400) as usize
        } else {
            idx as usize
        };
        let diff = i32::from(sin_table[tidx & 0x3ff]) - val;
        if diff > 0 {
            match state {
                0 => state = 2,
                2 => idx -= 1,
                1 => {
                    if diff > -prev_diff {
                        idx -= 1;
                    }
                    state = 3;
                }
                _ => {}
            }
        } else if diff < 0 {
            match state {
                0 => state = 1,
                1 => idx += 1,
                2 => {
                    if prev_diff < -diff {
                        idx += 1;
                    }
                    state = 3;
                }
                _ => {}
            }
        } else {
            state = 3;
        }
        prev_diff = diff;
    }
    ((idx << 6) & 0xffff) as u16
}

pub(super) fn solve_ballistic_trajectory(
    data: &M3Data,
    proj_def: &crate::data::ProjectileDef,
    launch_pos: [i32; 3],
    target_pos: [i32; 3],
    attack_vel: i16,
    high_arc: bool,
) -> Option<(u16, i16)> {
    let dx = target_pos[0].wrapping_sub(launch_pos[0]);
    let dy = target_pos[1].wrapping_sub(launch_pos[1]);
    let dz = target_pos[2].wrapping_sub(launch_pos[2]);
    let dist_sq = dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy));
    let dist_2d = isqrt(dist_sq);

    let proj_vel_scale = i32::from(proj_def.i16_at(0x20));
    let vel = i32::from(((proj_vel_scale.wrapping_mul(i32::from(attack_vel))) >> 8) as i16);
    let gravity = proj_def
        .tag
        .object_tag
        .and_then(|id| data.object_defs.get(&id))
        .map_or(0, |d| i32::from(d.gravity));

    if gravity >= 0 {
        let pitch = arctangent(dist_2d, dz);
        let time = if vel != 0 {
            isqrt(dist_sq.wrapping_add(dz.wrapping_mul(dz))) / vel
        } else {
            0
        };
        return Some((pitch, time as i16));
    }

    let g2 = gravity.wrapping_mul(gravity);
    let b = -(gravity.wrapping_mul(dz).wrapping_add(vel.wrapping_mul(vel)));
    let c_term = dz
        .wrapping_mul(dz)
        .wrapping_add(dist_2d.wrapping_mul(dist_2d))
        .wrapping_mul(g2);
    let disc = b.wrapping_mul(b).wrapping_sub(c_term);
    if disc < 0 || g2 == 0 {
        return None;
    }
    let s = isqrt(disc);
    let neg_2b = (-b).wrapping_mul(2);
    let t1 = neg_2b.wrapping_sub(s.wrapping_mul(2)) / g2;
    let t2 = neg_2b.wrapping_add(s.wrapping_mul(2)) / g2;
    let t_sq = if t1 > 0 && !high_arc { t1 } else { t2 };
    if t_sq < 0 {
        return None;
    }
    let time = isqrt(t_sq);
    let pitch = if time == 0 {
        0
    } else {
        let denom = vel.wrapping_mul(time);
        if denom == 0 {
            return None;
        }
        let g_term = gravity.wrapping_mul(time).wrapping_mul(time) >> 1;
        let sin_val = dz.wrapping_sub(g_term).wrapping_shl(14) / denom;
        m3_arcsine(sin_val)
    };
    Some((pitch, time as i16))
}

pub(super) fn solve_lobbed_trajectory(
    data: &M3Data,
    proj_def: &crate::data::ProjectileDef,
    launch_pos: [i32; 3],
    target_pos: [i32; 3],
    attack_vel: i16,
    pitch: u16,
) -> Option<(u16, i16, i16)> {
    let proj_vel_scale = i32::from(proj_def.i16_at(0x20));
    let max_vel = i32::from(((proj_vel_scale.wrapping_mul(i32::from(attack_vel))) >> 8) as i16);
    let min_vel = i32::from(((max_vel.wrapping_mul(25)) >> 8) as i16);
    let gravity = proj_def
        .tag
        .object_tag
        .and_then(|id| data.object_defs.get(&id))
        .map_or(0, |d| i32::from(d.gravity));
    if gravity == 0 {
        return None;
    }

    let dx = target_pos[0].wrapping_sub(launch_pos[0]);
    let dy = target_pos[1].wrapping_sub(launch_pos[1]);
    let dz = target_pos[2].wrapping_sub(launch_pos[2]);
    let dist_2d = isqrt(dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy)));

    let tidx = (((i32::from(pitch) + 0x20) & 0xffff) >> 6) as usize;
    let t = trig_tables();
    let cos_p = i32::from(t.cosine[tidx]);
    let sin_p = i32::from(t.sine[tidx]);
    if cos_p == 0 {
        return None;
    }
    let num = dz.wrapping_sub(dist_2d.wrapping_mul(sin_p) / cos_p);
    if num >= 0 {
        return None;
    }
    let time = isqrt(num.wrapping_mul(2) / gravity);
    let denom = cos_p.wrapping_mul(time);
    if denom == 0 {
        return None;
    }
    let req_vel = dist_2d.wrapping_shl(14) / denom;
    if req_vel > max_vel || req_vel < min_vel {
        return None;
    }
    Some((pitch, time as i16, req_vel as i16))
}

pub(super) fn preflight_area_of_effect_projectile(
    data: &M3Data,
    objects: &[M3Object],
    monsters: &[M3Monster],
    center: [i32; 3],
    my_team: i16,
    radius: i16,
    object_grid: Option<&crate::setup::ObjectCellGrid>,
) -> bool {
    let cell_r = i32::from(radius.wrapping_add(0x200) >> 9);
    let mw = i32::from(data.mesh.mesh.cell_width);
    let mh = i32::from(data.mesh.mesh.cell_height);
    if mw <= 0 || mh <= 0 {
        return true;
    }
    let cx0 = center[0] >> 9;
    let cy0 = center[1] >> 9;
    let min_cx = (cx0 - cell_r).clamp(0, mw - 1);
    let max_cx = (cx0 + cell_r).clamp(0, mw - 1);
    let min_cy = (cy0 - cell_r).clamp(0, mh - 1);
    let max_cy = (cy0 + cell_r).clamp(0, mh - 1);

    let mut ally_hp = 0i32;
    let mut enemy_hp = 0i32;
    let mut accum = |obj: &M3Object| {
        if (obj.flags & 0x200) != 0 || obj.owner_type != 2 {
            return;
        }
        let Some(omi) = obj.owner_index else {
            return;
        };
        if omi >= monsters.len() {
            return;
        }
        let other_team = monsters[omi].team;
        if my_team == other_team {
            ally_hp = ally_hp.wrapping_add(i32::from(obj.vitality));
        } else {
            enemy_hp = enemy_hp.wrapping_add(i32::from(obj.vitality));
        }
    };

    let box_cells = (max_cx - min_cx + 1)
        .max(0)
        .saturating_mul((max_cy - min_cy + 1).max(0)) as usize;
    if let Some(grid) = object_grid.filter(|g| g.is_initialized() && box_cells < objects.len()) {
        for cy in min_cy..=max_cy {
            for cx in min_cx..=max_cx {
                for oi in grid.iter_cell(cx, cy) {
                    accum(&objects[oi]);
                }
            }
        }
    } else {
        for obj in objects {
            if (obj.flags & 0x200) != 0 || obj.owner_type != 2 {
                continue;
            }
            let ocx = obj.x >> 9;
            let ocy = obj.y >> 9;
            if ocx < min_cx || ocx > max_cx || ocy < min_cy || ocy > max_cy {
                continue;
            }
            accum(obj);
        }
    }
    ally_hp.wrapping_mul(3) <= enemy_hp
}

fn cell_blocks_los(data: &M3Data, cx: i32, cy: i32) -> bool {
    let flags = mesh_cell(&data.mesh.mesh, cx, cy).flags;
    ((flags >> 4) & 0xf) == 0xf || (flags & 0xf) == 0xf
}

pub(super) fn obstruction_in_cells_crossed_by_segment(
    data: &M3Data,
    from: [i32; 3],
    to: [i32; 3],
) -> bool {
    let mut cx = from[0] >> 9;
    let mut cy = from[1] >> 9;
    let end_cx = to[0] >> 9;
    let end_cy = to[1] >> 9;

    if cell_blocks_los(data, cx, cy) {
        return true;
    }
    if cy == end_cy {
        let step = if end_cx > cx { 1 } else { -1 };
        while cx != end_cx {
            cx += step;
            if cell_blocks_los(data, cx, cy) {
                return true;
            }
        }
        return false;
    }
    if cx == end_cx {
        let step = if end_cy > cy { 1 } else { -1 };
        while cy != end_cy {
            cy += step;
            if cell_blocks_los(data, cx, cy) {
                return true;
            }
        }
        return false;
    }

    let dx = to[0].wrapping_sub(from[0]);
    let dy = to[1].wrapping_sub(from[1]);
    if dx.abs() > dy.abs() {
        let slope = i32::from((((i32::from(dy as i16)) << 8) / dx) as i16);
        let intercept = from[1].wrapping_sub((from[0].wrapping_mul(slope)) >> 8);
        let step = if end_cx > cx { 1 } else { -1 };
        while cx != end_cx {
            let prev_cx = cx;
            cx += step;
            let next_cy = ((((cx << 9).wrapping_mul(slope)) >> 8).wrapping_add(intercept)) >> 9;
            if cy != next_cy {
                if step > 0 {
                    if cell_blocks_los(data, prev_cx, next_cy) {
                        return true;
                    }
                } else if cell_blocks_los(data, cx, cy) {
                    return true;
                }
                cy = next_cy;
            }
            if cell_blocks_los(data, cx, cy) {
                return true;
            }
        }
    } else {
        let slope = i32::from((((i32::from(dx as i16)) << 8) / dy) as i16);
        let intercept = from[0].wrapping_sub((from[1].wrapping_mul(slope)) >> 8);
        let step = if end_cy > cy { 1 } else { -1 };
        while cy != end_cy {
            let prev_cy = cy;
            cy += step;
            let next_cx = ((((cy << 9).wrapping_mul(slope)) >> 8).wrapping_add(intercept)) >> 9;
            if cx != next_cx {
                if step > 0 {
                    if cell_blocks_los(data, next_cx, prev_cy) {
                        return true;
                    }
                } else if cell_blocks_los(data, cx, cy) {
                    return true;
                }
                cx = next_cx;
            }
            if cell_blocks_los(data, cx, cy) {
                return true;
            }
        }
    }
    false
}

pub(super) fn check_for_ground_obstruction(
    data: &M3Data,
    launch_pos: [i32; 3],
    target_pos: [i32; 3],
    pitch: u16,
) -> bool {
    if obstruction_in_cells_crossed_by_segment(data, launch_pos, target_pos) {
        return true;
    }
    if (data.mesh_flags & 0x0200_0000) != 0 {
        return false;
    }
    let dist_3d = distance_3d(launch_pos, target_pos);
    if dist_3d <= 0 {
        return false;
    }
    let half_pitch: u16 = if pitch <= 0x8000 {
        pitch >> 1
    } else {
        let neg = pitch.wrapping_neg();
        (((i32::from(neg)).wrapping_neg()) / 2) as u16
    };
    let max_dist = dist_3d.min(0xa00);
    let dx = target_pos[0].wrapping_sub(launch_pos[0]);
    let dy = target_pos[1].wrapping_sub(launch_pos[1]);
    let horiz = isqrt(dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy)));
    let tidx = (((i32::from(half_pitch) + 0x20) & 0xffff) >> 6) as usize;
    let t = trig_tables();
    let cos_hp = i32::from(t.cosine[tidx]);
    let sin_hp = i32::from(t.sine[tidx]);
    if cos_hp == 0 {
        return false;
    }
    let dz_scaled = horiz.wrapping_mul(sin_hp) / cos_hp;

    for i in 0..15i32 {
        let frac = ((i * 0x10000) / 15).wrapping_mul(max_dist) / dist_3d;
        let px = launch_pos[0].wrapping_add((dx.wrapping_mul(frac)) >> 16);
        let py = launch_pos[1].wrapping_add((dy.wrapping_mul(frac)) >> 16);
        let pz = launch_pos[2].wrapping_add((dz_scaled.wrapping_mul(frac)) >> 16);
        let ground = get_mesh_height(&data.mesh.mesh, px, py, MeshHeightMode::Physical);
        if ground > pz {
            return true;
        }
    }
    false
}

fn project_point_onto_segment_2d(p: [i32; 2], a: [i32; 2], b: [i32; 2]) -> Option<[i32; 2]> {
    let dx = b[0].wrapping_sub(a[0]);
    let dy = b[1].wrapping_sub(a[1]);
    let len_sq_shr9 = (dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy))) >> 9;
    if len_sq_shr9 == 0 {
        return None;
    }
    let dot = (p[0].wrapping_sub(a[0]))
        .wrapping_mul(dx)
        .wrapping_add((p[1].wrapping_sub(a[1])).wrapping_mul(dy));
    let t = dot / len_sq_shr9;
    if !(0..=0x200).contains(&t) {
        return None;
    }
    Some([
        a[0].wrapping_add((dx.wrapping_mul(t)) >> 9),
        a[1].wrapping_add((dy.wrapping_mul(t)) >> 9),
    ])
}

#[allow(clippy::too_many_arguments)]
pub(super) fn find_blocking_object(
    data: &M3Data,
    objects: &[M3Object],
    my_obj_idx: usize,
    a: [i32; 3],
    b: [i32; 3],
    max_check_dist: i32,
    pitch: u16,
    check_height: bool,
    is_friendly_only: bool,
    wider_radius: bool,
    object_grid: Option<&crate::setup::ObjectCellGrid>,
) -> Option<usize> {
    let dist = distance_3d(a, b);
    if dist <= 0 {
        return None;
    }
    let check_dist = dist.min(max_check_dist);
    let t_end = (check_dist << 16) / dist;
    let end_x = a[0].wrapping_add((b[0].wrapping_sub(a[0]).wrapping_mul(t_end)) >> 16);
    let end_y = a[1].wrapping_add((b[1].wrapping_sub(a[1]).wrapping_mul(t_end)) >> 16);

    let quarter_pitch: u16 = if check_height {
        if pitch <= 0x8000 {
            pitch >> 2
        } else {
            let neg = pitch.wrapping_neg();
            (((i32::from(neg)).wrapping_neg()) / 4) as u16
        }
    } else {
        0
    };
    let qp_idx = (((i32::from(quarter_pitch) + 0x20) & 0xffff) >> 6) as usize;
    let sin_qp = i32::from(trig_tables().sine[qp_idx]);

    let mw = i32::from(data.mesh.mesh.cell_width);
    let mh = i32::from(data.mesh.mesh.cell_height);
    let min_cx = ((a[0] >> 9).min(end_x >> 9) - 1).clamp(0, (mw - 1).max(0));
    let max_cx = ((a[0] >> 9).max(end_x >> 9) + 1).clamp(0, (mw - 1).max(0));
    let min_cy = ((a[1] >> 9).min(end_y >> 9) - 1).clamp(0, (mh - 1).max(0));
    let max_cy = ((a[1] >> 9).max(end_y >> 9) + 1).clamp(0, (mh - 1).max(0));

    let extra_r = if wider_radius { 0x200 } else { 0x100 };
    let mut best: Option<(i32, i32, i32, usize)> = None;

    let mut check_obj = |cy: i32, cx: i32, oi: usize, obj: &M3Object| {
        if oi == my_obj_idx
            || (obj.flags & OBJ_FLAG_INACTIVE) != 0
            || (obj.flags & OBJ_FLAG_COLLIDABLE) == 0
        {
            return;
        }
        let d_to_obj = distance_2d(obj.x, obj.y, a[0], a[1]);
        if d_to_obj >= check_dist {
            return;
        }
        if let Some((best_d, best_cy, best_cx, best_oi)) = best {
            if d_to_obj > best_d {
                return;
            }
            if d_to_obj == best_d && (cy != best_cy || cx != best_cx || oi >= best_oi) {
                return;
            }
        }
        let Some(proj) =
            project_point_onto_segment_2d([obj.x, obj.y], [a[0], a[1]], [end_x, end_y])
        else {
            return;
        };
        let perp_d = distance_2d(obj.x, obj.y, proj[0], proj[1]);
        if perp_d >= i32::from(obj.col_radius) + extra_r {
            return;
        }
        if check_height && !(is_friendly_only && obj.owner_type == 2) {
            let ray_z = a[2].wrapping_add((sin_qp.wrapping_mul(d_to_obj)) >> 14);
            if ray_z < obj.z + i32::from(obj.min_z) || ray_z > obj.z + i32::from(obj.max_z) {
                return;
            }
        }
        best = Some((d_to_obj, cy, cx, oi));
    };

    if let Some(grid) = object_grid.filter(|g| g.is_initialized()) {
        for cy in min_cy..=max_cy {
            for cx in min_cx..=max_cx {
                for oi in grid.iter_cell(cx, cy) {
                    check_obj(cy, cx, oi, &objects[oi]);
                }
            }
        }
    } else {
        for cy in min_cy..=max_cy {
            for cx in min_cx..=max_cx {
                for (oi, obj) in objects.iter().enumerate() {
                    if (obj.x >> 9) != cx || (obj.y >> 9) != cy {
                        continue;
                    }
                    check_obj(cy, cx, oi, obj);
                }
            }
        }
    }

    best.map(|(_, _, _, oi)| oi)
}

pub(super) fn try_evasive_maneuvers(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    blocker_obj_idx: usize,
) {
    let my_obj_idx = monsters[mi].object_index;
    let dx = objects[blocker_obj_idx]
        .x
        .wrapping_sub(objects[my_obj_idx].x);
    let dy = objects[blocker_obj_idx]
        .y
        .wrapping_sub(objects[my_obj_idx].y);
    let angle_to_blocker = arctangent(dx, dy);
    let delta = angle_delta(monsters[mi].desired_facing, angle_to_blocker);
    if delta.abs() > 0x4000 {
        return;
    }

    let step_dist = i32::from(objects[my_obj_idx].col_radius)
        + i32::from(objects[blocker_obj_idx].col_radius)
        + 0x55;
    let new_facing = if (monsters[mi].flags & 0x6_0000) != 0 {
        let offset: u16 = if (monsters[mi].flags2 & 0x40) != 0 {
            0xc000
        } else {
            0x4000
        };
        angle_to_blocker.wrapping_add(offset)
    } else if delta > 0 {
        monsters[mi].flags2 |= 0x40;
        angle_to_blocker.wrapping_add(0xc000)
    } else {
        monsters[mi].flags2 &= !0x40;
        angle_to_blocker.wrapping_add(0x4000)
    };

    monsters[mi].desired_facing = new_facing;
    monsters[mi].dist_to_dest = step_dist as i16;
    monsters[mi].flags = (monsters[mi].flags & !crate::monsters::MONS_FLAG_AT_DEST) | 0x6_0000;

    let tidx = (((i32::from(new_facing) + 0x20) & 0xffff) >> 6) as usize;
    let t = trig_tables();
    monsters[mi].dest_x = objects[my_obj_idx].x + ((i32::from(t.cosine[tidx]) * step_dist) >> 14);
    monsters[mi].dest_y = objects[my_obj_idx].y + ((i32::from(t.sine[tidx]) * step_dist) >> 14);

    let sub = if monsters[mi].action == ACTION_MOVING {
        monsters[mi].sub_action
    } else {
        0
    };
    set_monster_action(data, rng, objects, monsters, mi, ACTION_MOVING, sub);
}
