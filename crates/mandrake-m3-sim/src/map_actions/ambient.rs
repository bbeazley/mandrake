use mandrake_math::engine::trig_tables;

use crate::data::M3Data;
use crate::monsters::{
    ACTION_ACTION_16, ACTION_MOVING, MONS_FLAG_INACTIVE, distance_2d, set_monster_action,
};
use crate::physics::{OBJ_FLAG_INACTIVE, m3_arctangent as arctangent};
use crate::rng::M3Rng;
use crate::setup::{M3Monster, M3Object};

use super::queries::issue_move_to;
use super::*;

fn deer_startler(
    monster_index: usize,
    data: &M3Data,
    objects: &[M3Object],
    monsters: &[M3Monster],
) -> Option<(i32, i32)> {
    let m = &monsters[monster_index];
    let o = &objects[m.object_index];
    let cx = o.x >> 9;
    let cy = o.y >> 9;
    for (other_i, other) in monsters.iter().enumerate() {
        if other_i == monster_index
            || !other.alive
            || (other.flags & MONS_FLAG_INACTIVE) != 0
            || other.monster_tag == m.monster_tag
            || (other.flags2 & 0x4) != 0
        {
            continue;
        }
        let is_ambient = data
            .monster_defs
            .get(&other.monster_tag)
            .is_some_and(|d| d.ambient_life_tag.is_some() || d.u16_at(0x1b6) == 5);
        if is_ambient {
            continue;
        }
        let oo = &objects[other.object_index];
        let ocx = oo.x >> 9;
        let ocy = oo.y >> 9;
        if (ocx - cx).abs() <= 6 && (ocy - cy).abs() <= 6 {
            return Some((oo.x, oo.y));
        }
    }
    None
}

pub(crate) fn find_retreat_destination(
    monster_index: usize,
    threat_pos: Option<(i32, i32)>,
    data: &M3Data,
    objects: &[M3Object],
    monsters: &[M3Monster],
) -> Option<(i32, i32, u16)> {
    let m = &monsters[monster_index];
    let o = &objects[m.object_index];
    let w = i32::from(data.mesh.mesh.cell_width);
    let h = i32::from(data.mesh.mesh.cell_height);
    let min_cx = ((o.x >> 9) - 10).clamp(0, (w - 21).max(0));
    let min_cy = ((o.y >> 9) - 10).clamp(0, (h - 21).max(0));
    let max_cx = min_cx + 20;
    let max_cy = min_cy + 20;

    let my_class = data
        .monster_defs
        .get(&m.monster_tag)
        .map_or(0, |d| d.u16_at(0x1b6));
    let mut sum_x: i32 = 0;
    let mut sum_y: i32 = 0;
    let mut found = false;
    if let Some((tx, ty)) = threat_pos {
        let dx = o.x.wrapping_sub(tx);
        let dy = o.y.wrapping_sub(ty);
        let dist = crate::physics::isqrt(dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy)));
        if dist != 0 {
            sum_x = (dx << 10) / dist;
            sum_y = (dy << 10) / dist;
            found = true;
        }
    }
    for (other_i, other) in monsters.iter().enumerate() {
        if other_i == monster_index || !other.alive || (other.flags & MONS_FLAG_INACTIVE) != 0 {
            continue;
        }
        let oo = &objects[other.object_index];
        if (oo.flags & (crate::physics::OBJ_FLAG_COLLIDABLE | crate::physics::OBJ_FLAG_INACTIVE))
            != crate::physics::OBJ_FLAG_COLLIDABLE
        {
            continue;
        }
        let ocx = oo.x >> 9;
        let ocy = oo.y >> 9;
        if ocx < min_cx || ocx > max_cx || ocy < min_cy || ocy > max_cy {
            continue;
        }
        let dx = o.x - oo.x;
        let dy = o.y - oo.y;
        let dist = distance_2d(o.x, o.y, oo.x, oo.y);
        if dist == 0 {
            continue;
        }
        let other_class = data
            .monster_defs
            .get(&other.monster_tag)
            .map_or(0, |d| d.u16_at(0x1b6));
        let allied = my_class != 5
            && other_class != 5
            && (m.flags2 & 0x4000) == 0
            && (other.flags2 & 0x4000) == 0
            && other.team == m.team;
        let shift = if allied { 8 } else { 10 };
        sum_x = sum_x.wrapping_add((dx << shift) / dist);
        sum_y = sum_y.wrapping_add((dy << shift) / dist);
        found = true;
    }
    if !found {
        return None;
    }
    if sum_x == 0 && sum_y == 0 {
        sum_x = 1;
    }
    let mut angle = arctangent(sum_x, sum_y);
    if let Some((tx, ty)) = threat_pos {
        let away = arctangent(o.x.wrapping_sub(tx), o.y.wrapping_sub(ty));
        let mut diff = i32::from(angle) - i32::from(away);
        if diff >= 0x8000 {
            diff = 0x10000 - diff;
        }
        if diff <= -0x8000 {
            diff += 0x10000;
        }
        if diff < -0x2aaa {
            angle = away.wrapping_sub(0x2aaa);
        } else if diff > 0x2aaa {
            angle = away.wrapping_add(0x2aaa);
        }
    }
    let tidx = (((i32::from(angle) + 0x20) & 0xffff) >> 6) as usize;
    let t = trig_tables();
    let max_x = ((w - 1).max(0)) << 9;
    let max_y = ((h - 1).max(0)) << 9;
    let dest_x = (o.x + ((i32::from(t.cosine[tidx]) << 12) >> 14)).clamp(0, max_x);
    let dest_y = (o.y + ((i32::from(t.sine[tidx]) << 12) >> 14)).clamp(0, max_y);
    Some((dest_x, dest_y, angle))
}

fn chic_startler(
    monster_index: usize,
    data: &M3Data,
    objects: &[M3Object],
    monsters: &[M3Monster],
) -> Option<(i32, i32)> {
    let m = &monsters[monster_index];
    let o = &objects[m.object_index];
    let w = i32::from(data.mesh.mesh.cell_width);
    let h = i32::from(data.mesh.mesh.cell_height);
    let cx = o.x >> 9;
    let cy = o.y >> 9;
    let min_x = (cx - 3).clamp(0, w - 1);
    let max_x = (cx + 3).clamp(0, w - 1);
    let min_y = (cy - 3).clamp(0, h - 1);
    let max_y = (cy + 3).clamp(0, h - 1);
    let mut best = None;
    for (other_i, other) in monsters.iter().enumerate() {
        if other_i == monster_index
            || !other.alive
            || other.monster_tag == m.monster_tag
            || (other.flags2 & 0x4) != 0
        {
            continue;
        }
        let oo = &objects[other.object_index];
        if (oo.flags & (OBJ_FLAG_INACTIVE | 0x200)) != 0 {
            continue;
        }
        let ocx = oo.x >> 9;
        let ocy = oo.y >> 9;
        if ocx < min_x || ocx > max_x || ocy < min_y || ocy > max_y {
            continue;
        }
        let dist = distance_2d(o.x, o.y, oo.x, oo.y);
        let key = (dist, ocy, ocx, std::cmp::Reverse(oo.cell_order));
        if best.is_none_or(|(bk, _)| key < bk) {
            best = Some((key, (oo.x, oo.y)));
        }
    }
    best.map(|(_, pos)| pos)
}

pub(super) fn execute_chic(
    act: &mut RuntimeAction,
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
) -> u32 {
    let ActionExtra::Chic(state) = &mut act.extra else {
        return 0;
    };
    let mi = state.monster_index;
    if !monsters[mi].alive
        || monsters[mi].identifier != state.identifier
        || (monsters[mi].flags & MONS_FLAG_INACTIVE) != 0
        || (objects[monsters[mi].object_index].flags & OBJ_FLAG_INACTIVE) != 0
        || monsters[mi].action == ACTION_ACTION_16
    {
        return 0;
    }

    let mut moved = false;
    let mut dest = (0i32, 0i32);
    if let Some((ox, oy)) = chic_startler(mi, data, objects, monsters) {
        let obj_idx = monsters[mi].object_index;
        let angle = arctangent(
            objects[obj_idx].x.wrapping_sub(ox),
            objects[obj_idx].y.wrapping_sub(oy),
        );
        let dist = 0x600 + rng.draw_scaled(SITE_CHIC_FLEE_DIST, 3 * 1024);
        let tidx = (((i32::from(angle) + 0x20) & 0xffff) >> 6) as usize;
        let t = trig_tables();
        let dest_x = state.home_x + ((i32::from(t.cosine[tidx]) * dist) >> 14);
        let dest_y = state.home_y + ((i32::from(t.sine[tidx]) * dist) >> 14);
        issue_move_to(objects, monsters, mi, (dest_x, dest_y), None);
        dest = (dest_x, dest_y);
        moved = true;
    }

    if state.timer > 0 {
        state.timer -= 30;
        if !moved {
            return 0;
        }
    } else {
        let max_x = ((i32::from(data.mesh.mesh.cell_width) << 9) - 1).max(0);
        let max_y = ((i32::from(data.mesh.mesh.cell_height) << 9) - 1).max(0);
        let angle = rng.draw(SITE_CHIC_ANGLE);
        let dist = rng.draw_scaled(SITE_CHIC_DIST, 5 * 512);
        let tidx = (((i32::from(angle) + 0x20) & 0xffff) >> 6) as usize;
        let t = trig_tables();
        let dest_x = (state.home_x + ((i32::from(t.cosine[tidx]) * dist) >> 14)).clamp(0, max_x);
        let dest_y = (state.home_y + ((i32::from(t.sine[tidx]) * dist) >> 14)).clamp(0, max_y);
        issue_move_to(objects, monsters, mi, (dest_x, dest_y), None);
        dest = (dest_x, dest_y);
    }

    let obj_idx = monsters[mi].object_index;
    let speed = i32::from(monsters[mi].movement_speed).max(1);
    let travel = distance_2d(objects[obj_idx].x, objects[obj_idx].y, dest.0, dest.1) / speed;
    let extra = rng.draw_scaled(SITE_CHIC_TIMER, 150);
    state.timer = travel + extra - 60;
    0
}

pub(super) fn execute_deer(
    act: &mut RuntimeAction,
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
) -> u32 {
    let ActionExtra::Deer(state) = &mut act.extra else {
        return 0;
    };
    let mi = state.monster_index;
    if !monsters[mi].alive
        || monsters[mi].identifier != state.identifier
        || (monsters[mi].flags & MONS_FLAG_INACTIVE) != 0
        || (objects[monsters[mi].object_index].flags & OBJ_FLAG_INACTIVE) != 0
        || monsters[mi].action == ACTION_ACTION_16
    {
        return 0;
    }

    let max_x = ((i32::from(data.mesh.mesh.cell_width) << 9) - 1).max(0);
    let max_y = ((i32::from(data.mesh.mesh.cell_height) << 9) - 1).max(0);

    if deer_startler(mi, data, objects, monsters).is_some() {
        if let Some((dest_x, dest_y, angle)) =
            find_retreat_destination(mi, None, data, objects, monsters)
        {
            issue_move_to(objects, monsters, mi, (dest_x, dest_y), Some(angle));
        }
        let extra = rng.draw_scaled(SITE_DEER_FLEE_TIMER, 60);
        state.timer = 0x96 + extra;
        set_monster_action(data, rng, objects, monsters, mi, ACTION_MOVING, 0x15);
        state.flags |= 1;
    }

    if state.timer > 0 {
        state.timer -= 30;
        return 0;
    }

    let angle = rng.draw(SITE_DEER_ANGLE);
    let dist = 0x200 + rng.draw_scaled(SITE_DEER_DIST, 5 * 512);
    if state.flags & 1 != 0 {
        let o = &objects[monsters[mi].object_index];
        state.home_x = o.x;
        state.home_y = o.y;
        state.flags &= !1;
    }
    let tidx = (((i32::from(angle) + 0x20) & 0xffff) >> 6) as usize;
    let t = trig_tables();
    let dest_x = (state.home_x + ((i32::from(t.cosine[tidx]) * dist) >> 14)).clamp(0, max_x);
    let dest_y = (state.home_y + ((i32::from(t.sine[tidx]) * dist) >> 14)).clamp(0, max_y);
    let obj_idx = monsters[mi].object_index;
    let ox = objects[obj_idx].x;
    let oy = objects[obj_idx].y;
    issue_move_to(objects, monsters, mi, (dest_x, dest_y), None);
    set_monster_action(data, rng, objects, monsters, mi, ACTION_MOVING, 0x14);

    let speed = i32::from(monsters[mi].movement_speed).max(1);
    let travel = distance_2d(ox, oy, dest_x, dest_y) / speed;
    let extra_timer = rng.draw_scaled(SITE_DEER_TIMER, 600);
    state.timer = travel + 0x21c + extra_timer;
    0
}

pub(super) fn execute_soar(
    act: &mut RuntimeAction,
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
) -> u32 {
    let ActionExtra::Soar(state) = &mut act.extra else {
        return 0;
    };
    let mi = state.monster_index;
    if !monsters[mi].alive
        || monsters[mi].identifier != state.identifier
        || (monsters[mi].flags & MONS_FLAG_INACTIVE) != 0
        || (objects[monsters[mi].object_index].flags & OBJ_FLAG_INACTIVE) != 0
        || monsters[mi].action == ACTION_ACTION_16
    {
        return 0;
    }

    if state.anim_timer <= 0 {
        state.anim_timer = 0x5a + rng.draw_scaled(SITE_SOAR_TIMER, 30);
        let next_sub = if monsters[mi].sub_action != 0x16 {
            0x16
        } else {
            0x14
        };
        set_monster_action(data, rng, objects, monsters, mi, ACTION_MOVING, next_sub);
    } else {
        state.anim_timer -= 30;
    }

    let obj_idx = monsters[mi].object_index;
    let moving_with_vel = monsters[mi].action == ACTION_MOVING
        && (objects[obj_idx].vx != 0 || objects[obj_idx].vy != 0 || objects[obj_idx].vz != 0);
    let mt = if moving_with_vel {
        state.move_timer
    } else {
        state.move_timer = 0;
        0
    };

    if mt > 0 {
        state.move_timer = mt - 30;
    } else {
        let w = i32::from(data.mesh.mesh.cell_width);
        let h = i32::from(data.mesh.mesh.cell_height);
        let cx = if w - 1 > 0 {
            rng.draw_scaled(SITE_SOAR_X_CELL, w - 1)
        } else {
            0
        };
        let sx = rng.draw_scaled(SITE_SOAR_X_SUB, 511);
        let cy = if h - 1 > 0 {
            rng.draw_scaled(SITE_SOAR_Y_CELL, h - 1)
        } else {
            0
        };
        let sy = rng.draw_scaled(SITE_SOAR_Y_SUB, 511);
        let dest_x = (cx << 9) + sx;
        let dest_y = (cy << 9) + sy;
        let ox = objects[obj_idx].x;
        let oy = objects[obj_idx].y;
        issue_move_to(objects, monsters, mi, (dest_x, dest_y), None);
        let speed = i32::from(monsters[mi].movement_speed).max(1);
        state.move_timer = distance_2d(ox, oy, dest_x, dest_y) / speed - 60;
    }
    0
}

fn meander_find_threat(
    mi: usize,
    scan_width: i32,
    data: &M3Data,
    objects: &[M3Object],
    monsters: &[M3Monster],
) -> Option<usize> {
    let m = &monsters[mi];
    let o = &objects[m.object_index];
    let w = i32::from(data.mesh.mesh.cell_width);
    let h = i32::from(data.mesh.mesh.cell_height);
    let cx = o.x >> 9;
    let cy = o.y >> 9;
    let min_cx = (cx - scan_width).clamp(0, (w - 1).max(0));
    let max_cx = (cx + scan_width).clamp(0, (w - 1).max(0));
    let min_cy = (cy - scan_width).clamp(0, (h - 1).max(0));
    let max_cy = (cy + scan_width).clamp(0, (h - 1).max(0));

    let mut best: Option<(usize, i32)> = None;
    for (other_i, other) in monsters.iter().enumerate() {
        if !other.alive || other.team == m.team || (other.flags2 & 0x4) != 0 {
            continue;
        }
        let oo = &objects[other.object_index];
        if (oo.flags & crate::physics::OBJ_FLAG_INACTIVE) != 0 {
            continue;
        }
        let ocx = oo.x >> 9;
        let ocy = oo.y >> 9;
        if ocx < min_cx || ocx > max_cx || ocy < min_cy || ocy > max_cy {
            continue;
        }
        let dist = distance_2d(o.x, o.y, oo.x, oo.y);
        if best.is_none_or(|(_, best_dist)| dist < best_dist) {
            best = Some((other_i, dist));
        }
    }
    best.map(|(idx, _)| idx)
}

impl MapActionRuntime {
    pub(super) fn execute_mean(
        &mut self,
        idx: usize,
        tick: i32,
        data: &M3Data,
        rng: &mut M3Rng,
        objects: &mut [M3Object],
        monsters: &mut [M3Monster],
    ) -> u32 {
        let needs_init = matches!(&self.actions[idx].extra, ActionExtra::Meander(None));
        if needs_init {
            let mut subj_ids = Vec::new();
            self.collect_param_values(idx, b"subj", 0, &mut subj_ids);
            let mut subjects = Vec::new();
            for &marker_id in &subj_ids {
                if let Some(mi) = monsters
                    .iter()
                    .position(|m| i32::from(m.identifier) == marker_id && m.alive)
                {
                    let timer = (i32::from(rng.draw(SITE_MEAN_INIT_TIMER)) % 12) as i16;
                    subjects.push(MeanderSubject {
                        monster_index: mi,
                        identifier: monsters[mi].identifier,
                        timer,
                    });
                }
            }
            let mut waypoints = Vec::new();
            if let Some(wayp_vals) = self.find_first_param_values(idx, b"wayp", Some(TYPE_POINT), 0)
            {
                let chunks = wayp_vals.as_chunks::<2>().0;
                if chunks.len() <= 32 {
                    waypoints.extend_from_slice(chunks);
                }
            }
            let threat_scan_width = self.param_first(idx, b"tscw").unwrap_or(3);
            self.actions[idx].extra = ActionExtra::Meander(Some(MeanderState {
                subjects,
                waypoints,
                radius: 0xa00,
                threat_scan_width,
            }));
        }

        let mut lost_count = 0usize;
        if let ActionExtra::Meander(Some(state)) = &mut self.actions[idx].extra {
            state.subjects.retain(|s| {
                let keep = monsters
                    .get(s.monster_index)
                    .is_some_and(|m| m.alive && m.identifier == s.identifier);
                if !keep {
                    lost_count += 1;
                }
                keep
            });
        }
        if lost_count > 0 {
            let mut casu_ids = Vec::new();
            self.collect_param_values(idx, b"casu", 0, &mut casu_ids);
            for _ in 0..lost_count {
                for &id in &casu_ids {
                    if let Some(target) = self.find_by_id(id as u16) {
                        self.activate_action(target, tick, rng);
                    }
                }
            }
        }

        let avoid_threats = self.param_flag(idx, b"thre");
        let ActionExtra::Meander(Some(state)) = &mut self.actions[idx].extra else {
            return 0;
        };
        if state.subjects.is_empty() {
            return 4;
        }
        if state.waypoints.is_empty() && !avoid_threats {
            return 0;
        }

        let wp_count = state.waypoints.len();
        let rad = state.radius;
        let scan_width = state.threat_scan_width;
        for subj in &mut state.subjects {
            let mi = subj.monster_index;
            if avoid_threats
                && let Some(threat_mi) =
                    meander_find_threat(mi, scan_width, data, objects, monsters)
            {
                let o = &objects[monsters[mi].object_index];
                let to = &objects[monsters[threat_mi].object_index];
                let angle = arctangent(o.x.wrapping_sub(to.x), o.y.wrapping_sub(to.y));
                let tidx = (((i32::from(angle) + 0x20) & 0xffff) >> 6) as usize;
                let t = trig_tables();
                let dest_x = o.x.wrapping_add((i32::from(t.cosine[tidx]) << 12) >> 14);
                let dest_y = o.y.wrapping_add((i32::from(t.sine[tidx]) << 12) >> 14);
                issue_move_to(objects, monsters, mi, (dest_x, dest_y), None);
                monsters[mi].map_action_index = None;
                subj.timer = 0;
                continue;
            }
            subj.timer = subj.timer.wrapping_sub(1);
            if subj.timer >= 0 {
                continue;
            }
            if wp_count == 0 {
                continue;
            }
            let wp_idx = usize::from(rng.draw(SITE_MEAN_WAYPOINT)) % wp_count;
            let [wx, wy] = state.waypoints[wp_idx];
            let dx = (i32::from(rng.draw(SITE_MEAN_DX)) % (2 * rad)) - rad;
            let dy = (i32::from(rng.draw(SITE_MEAN_DY)) % (2 * rad)) - rad;
            let dest_x = wx + dx;
            let dest_y = wy + dy;
            let obj_idx = monsters[mi].object_index;
            let ox = objects[obj_idx].x;
            let oy = objects[obj_idx].y;
            issue_move_to(objects, monsters, mi, (dest_x, dest_y), None);
            monsters[mi].map_action_index = Some(idx);
            let dist = distance_2d(ox, oy, dest_x, dest_y);
            let denom = (i32::from(monsters[mi].movement_speed) << 5).max(1);
            let half = (((dist / denom + 2) as i16) >> 1).max(1) as i32;
            let extra = i32::from(rng.draw(SITE_MEAN_TIMER)) % half;
            subj.timer = (half + extra) as i16;
        }
        0
    }
}
