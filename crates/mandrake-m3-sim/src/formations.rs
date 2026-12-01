use mandrake_math::engine::trig_tables;

use crate::data::M3Data;
use crate::monsters::{
    MONS_FLAG_FACE_GOAL, MONS_FLAG_INACTIVE, MONS_FLAG_MAP_ACTION_MOVE, MONS_FLAG_RECALC_PATH,
};
use crate::physics::m3_arctangent as arctangent;
use crate::setup::{M3Monster, M3Object};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormationDefinition {
    pub fields: [i16; 20],
}

impl FormationDefinition {
    pub const STATIC_DEFAULT: Self = Self {
        fields: [
            0x0004, 0x0280, 0x0008, 0x0280, 0x0004, 0x0400, 0x0004, 0x0400, 0x0280, 0x0300, 0x0180,
            0x0600, 0x0300, 0x4000, 0x5555, 0x0100, 0x0200, 0x0200, 0x0300, 0x0000,
        ],
    };

    fn at(&self, offset: usize) -> i32 {
        i32::from(self.fields[offset / 2])
    }
}

const TWO_PI: f32 = f32::from_bits(0x40c9_0fdb);

pub type Slot = ((i32, i32), u16);

fn cos_sin(angle: i32) -> (i32, i32) {
    let t = trig_tables();
    let i = (((angle as u32).wrapping_add(0x20) & 0xffff) >> 6) as usize;
    (i32::from(t.cosine[i]), i32::from(t.sine[i]))
}

fn isqrt_u32(v: u32) -> i32 {
    crate::physics::isqrt(v as i32)
}

pub fn rotate_point_around_origin(p: (i32, i32), origin: (i32, i32), angle: u16) -> (i32, i32) {
    let dx = p.0.wrapping_sub(origin.0);
    let dy = p.1.wrapping_sub(origin.1);
    let (c, s) = cos_sin(i32::from(angle));
    let rx = ((dy.wrapping_mul(s).wrapping_add(dx.wrapping_mul(c))) >> 14).wrapping_add(origin.0);
    let ry = ((dy.wrapping_mul(c).wrapping_sub(dx.wrapping_mul(s))) >> 14).wrapping_add(origin.1);
    (rx, ry)
}

pub fn build_formation(
    def: &FormationDefinition,
    formation: i16,
    point: (i32, i32),
    facing: u16,
    count: i32,
) -> Vec<Slot> {
    if count <= 0 {
        return Vec::new();
    }
    if count == 1 {
        return vec![(point, facing)];
    }
    let f = i32::from(facing);
    let mut out = Vec::with_capacity(count as usize);
    match formation {
        0 | 10 | 11 | 13 => rows(def.at(0x00), def.at(0x02), point, f, count, &mut out),
        1 => rows(def.at(0x04), def.at(0x06), point, f, count, &mut out),
        2 => rows(def.at(0x08), def.at(0x0a), point, f, count, &mut out),
        3 => staggered(def, point, f, count, &mut out),
        4 => {
            let mut side = isqrt_u32(count as u32);
            if side.wrapping_mul(side) < count {
                side += 1;
            }
            rows(side, def.at(0x10), point, f, count, &mut out);
        }
        5 => scattered(def, point, f, count, &mut out),
        6 => arc(def, def.at(0x1a), point, f, count, &mut out),
        7 => arc(def, def.at(0x1c), point, f, count, &mut out),
        8 => wedge(def, point, f, count, &mut out),
        9 => circle(def, point, f, count, &mut out),
        _ => rows(def.at(0x00), def.at(0x02), point, f, count, &mut out),
    }
    out
}

fn rows(width: i32, spacing: i32, p: (i32, i32), facing: i32, count: i32, out: &mut Vec<Slot>) {
    if width <= 0 {
        return;
    }
    let (c, s) = cos_sin(facing);
    let (mut row_x, mut row_y) = (0i32, 0i32);
    let mut left = count;
    while left > 0 {
        let n = width.min(left);
        let lat0 = -((n - 1).wrapping_mul(spacing) / 2);
        for j in 0..n.max(0) {
            let lat = lat0.wrapping_add(j.wrapping_mul(spacing));
            let x = (row_x.wrapping_sub(s.wrapping_mul(lat)) >> 14).wrapping_add(p.0);
            let y = (c.wrapping_mul(lat).wrapping_add(row_y) >> 14).wrapping_add(p.1);
            out.push(((x, y), facing as u16));
        }
        left -= width;
        row_x = row_x.wrapping_add(c.wrapping_mul(-spacing));
        row_y = row_y.wrapping_add(s.wrapping_mul(-spacing));
    }
}

fn staggered(
    def: &FormationDefinition,
    p: (i32, i32),
    facing: i32,
    count: i32,
    out: &mut Vec<Slot>,
) {
    let width = def.at(0x0c);
    if width <= 0 {
        return;
    }
    let (c, s) = cos_sin(facing);
    let spacing = def.at(0x0e);
    let half = spacing / 2;
    let mut row = 0i32;
    let mut left = count;
    while left > 0 {
        let capacity = if row & 1 != 0 { width + 1 } else { width };
        let n = capacity.min(left);
        let mut lat = (-half).wrapping_mul(n - 1);
        if row & 1 != 0 && n & 1 == 0 {
            lat = lat.wrapping_sub(half);
        }
        let back = row.wrapping_mul(spacing);
        let (bx, by) = (back.wrapping_mul(c), back.wrapping_mul(s));
        for _ in 0..n.max(0) {
            let x = (bx.wrapping_sub(s.wrapping_mul(lat)) >> 14).wrapping_add(p.0);
            let y = (c.wrapping_mul(lat).wrapping_add(by) >> 14).wrapping_add(p.1);
            out.push(((x, y), facing as u16));
            lat = lat.wrapping_add(spacing);
        }
        left -= capacity;
        row -= 1;
    }
}

fn scattered(
    def: &FormationDefinition,
    p: (i32, i32),
    facing: i32,
    count: i32,
    out: &mut Vec<Slot>,
) {
    let d = def.at(0x12);
    let mut seed = (p.0 ^ p.1) as u32;
    let size = (isqrt_u32(count as u32) + 2).wrapping_mul(d);
    let min2 = d.wrapping_mul(d);
    let half = size >> 1;
    let (x0, y0) = (p.0.wrapping_sub(half), p.1.wrapping_sub(half));
    let step = |s: &mut u32| {
        *s = s.wrapping_mul(0x19660d).wrapping_add(0x3c6ef35f);
        *s
    };
    for i in 0..count {
        let mut attempt = 1i32;
        let point = loop {
            if i == 0 {
                break p;
            }
            let (x, y) = if size > 0 {
                let x = ((step(&mut seed) % size as u32) as i32).wrapping_add(x0);
                let y = ((step(&mut seed) % size as u32) as i32).wrapping_add(y0);
                (x, y)
            } else {
                let x = (step(&mut seed) as i32).wrapping_add(p.0);
                let y = (step(&mut seed) as i32).wrapping_add(p.1);
                (x, y)
            };
            let close = out.iter().any(|&((ox, oy), _)| {
                let (dx, dy) = (x.wrapping_sub(ox), y.wrapping_sub(oy));
                min2 > dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy))
            });
            if close && (attempt as i16) <= 0xb {
                attempt += 1;
                continue;
            }
            break (x, y);
        };
        out.push((point, facing as u16));
    }
}

fn arc(
    def: &FormationDefinition,
    arc_val: i32,
    p: (i32, i32),
    facing: i32,
    count: i32,
    out: &mut Vec<Slot>,
) {
    if count <= 1 || arc_val == 0 {
        return;
    }
    let a = i32::from(def.fields[0x16 / 2]);
    let b = i32::from(def.fields[0x18 / 2]);
    let last = count - 1;
    let span = b.wrapping_mul(last).wrapping_shl(16) as f32;
    let radius = ((span / (arc_val as f32 * TWO_PI)) as i32).max(a);
    if radius == 0 {
        return;
    }
    let total = (span / (TWO_PI * radius as f32)) as i32;
    let (c, s) = cos_sin(facing);
    let cx = (((i64::from(c) * i64::from(radius)) >> 14) as i32).wrapping_add(p.0);
    let cy = (((i64::from(s) * i64::from(radius)) >> 14) as i32).wrapping_add(p.1);
    let start = facing.wrapping_sub(total >> 1);
    let mut acc = 0i32;
    for _ in 0..count {
        let angle = (acc / last).wrapping_add(start);
        acc = acc.wrapping_add(total);
        let (ac, as_) = cos_sin(angle);
        let x = cx.wrapping_sub(((i64::from(ac) * i64::from(radius)) >> 14) as i32);
        let y = cy.wrapping_sub(((i64::from(as_) * i64::from(radius)) >> 14) as i32);
        out.push(((x, y), angle as u16));
    }
}

fn wedge(def: &FormationDefinition, p: (i32, i32), facing: i32, count: i32, out: &mut Vec<Slot>) {
    let (c, s) = cos_sin(facing);
    let half = count / 2;
    let odd = count & 1 != 0;
    let (m, r) = if odd {
        (half + 1, 0)
    } else {
        (half, def.at(0x1e))
    };
    let (bx, by) = p;
    let f = facing as u16;
    for k in 0..m.max(0) {
        if k == 0 && odd {
            out.push(((bx, by), f));
            continue;
        }
        let back = (-k).wrapping_mul(def.at(0x22));
        let lat = k.wrapping_mul(def.at(0x20)).wrapping_add(r);
        let cb = back.wrapping_mul(c);
        let sb = back.wrapping_mul(s);
        let p1 = (
            (cb.wrapping_sub(lat.wrapping_mul(s)) >> 14).wrapping_add(bx),
            (sb.wrapping_add(c.wrapping_mul(lat)) >> 14).wrapping_add(by),
        );
        let p2 = (
            (lat.wrapping_mul(s).wrapping_add(cb) >> 14).wrapping_add(bx),
            (sb.wrapping_sub(c.wrapping_mul(lat)) >> 14).wrapping_add(by),
        );
        out.push((p1, f));
        out.push((p2, f));
    }
}

fn circle(def: &FormationDefinition, p: (i32, i32), facing: i32, count: i32, out: &mut Vec<Slot>) {
    let r = ((def.at(0x24).wrapping_mul(count)) as f32 / TWO_PI) as i32;
    for i in 0..count {
        let angle = (i.wrapping_mul(0x10000) / count).wrapping_add(facing);
        let (c, s) = cos_sin(angle);
        let x = (c.wrapping_mul(r) >> 14).wrapping_add(p.0);
        let y = (s.wrapping_mul(r) >> 14).wrapping_add(p.1);
        out.push(((x, y), angle as u16));
    }
}

fn formation_is_line(def: &FormationDefinition, formation: i16, count: i32) -> bool {
    let n = count as i16;
    match formation {
        0 => def.fields[0] >= n,
        1 => n <= def.fields[2],
        2 => n <= def.fields[4],
        3 => n <= def.fields[6],
        6 | 7 => true,
        _ => false,
    }
}

fn heap_sort<T: Copy>(v: &mut [T], compare: impl Fn(&T, &T) -> i32) {
    let n = v.len();
    if n <= 1 {
        return;
    }
    let sift = |v: &mut [T], mut i: usize, size: usize| loop {
        let mut j = 2 * i;
        if j > size {
            break;
        }
        if size > j && compare(&v[j - 1], &v[j]) < 0 {
            j += 1;
        }
        if compare(&v[i - 1], &v[j - 1]) >= 0 {
            break;
        }
        v.swap(i - 1, j - 1);
        i = j;
    };
    for l in (1..=n / 2).rev() {
        sift(v, l, n);
    }
    let mut last = n - 1;
    loop {
        v.swap(0, last);
        if last == 1 {
            break;
        }
        sift(v, 1, last);
        last -= 1;
    }
}

#[allow(clippy::too_many_arguments)]
pub fn execute_movement_command(
    data: &M3Data,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    monster_indices: &[usize],
    points: &[(i32, i32)],
    flags: u16,
    formation: i16,
    facing: u16,
    map_action: Option<usize>,
) {
    execute_movement_command_with_def(
        data,
        objects,
        monsters,
        monster_indices,
        points,
        flags,
        formation,
        facing,
        map_action,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn execute_movement_command_with_def(
    data: &M3Data,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    monster_indices: &[usize],
    points: &[(i32, i32)],
    flags: u16,
    formation: i16,
    facing: u16,
    map_action: Option<usize>,
    player_def: Option<FormationDefinition>,
) {
    let alive: Vec<usize> = monster_indices
        .iter()
        .copied()
        .filter(|&mi| {
            monsters.get(mi).is_some_and(|m| {
                m.alive && (map_action.is_some() || (m.flags & MONS_FLAG_INACTIVE) == 0)
            })
        })
        .collect();
    if alive.is_empty() {
        return;
    }

    let n = alive.len();
    let (mut sx, mut sy) = (0i64, 0i64);
    for &mi in &alive {
        let o = &objects[monsters[mi].object_index];
        sx += i64::from(o.x);
        sy += i64::from(o.y);
    }
    let centroid = ((sx / n as i64) as i32, (sy / n as i64) as i32);

    let mut pts = points.to_vec();
    if (flags & 0x40) != 0 {
        if pts.len() >= 16 {
            pts.truncate(15);
        }
        pts.push(centroid);
    }
    let last = pts.last().copied().unwrap_or(centroid);
    let final_facing = if (flags & 0x10) != 0 {
        facing
    } else {
        arctangent(
            last.0.wrapping_sub(centroid.0),
            last.1.wrapping_sub(centroid.1),
        )
    };

    let mut per_unit_wps: Vec<Vec<[i32; 2]>> = vec![Vec::with_capacity(pts.len()); n];
    let mut per_unit_facing = vec![final_facing; n];

    let max_x = ((i32::from(data.mesh.mesh.cell_width) << 9) - 1).max(0);
    let max_y = ((i32::from(data.mesh.mesh.cell_height) << 9) - 1).max(0);

    if (flags & 8) == 0 {
        for &p in &pts {
            for (j, &mi) in alive.iter().enumerate() {
                let o = &objects[monsters[mi].object_index];
                let x =
                    o.x.wrapping_sub(centroid.0)
                        .wrapping_add(p.0)
                        .clamp(0, max_x);
                let y =
                    o.y.wrapping_sub(centroid.1)
                        .wrapping_add(p.1)
                        .clamp(0, max_y);
                per_unit_wps[j].push([x, y]);
            }
        }
    } else {
        let def = if map_action.is_some() {
            FormationDefinition::STATIC_DEFAULT
        } else {
            player_def.unwrap_or(data.formation_def)
        };
        let k = pts.len();
        for (w, &p) in pts.iter().enumerate() {
            let f = if k <= 1 {
                final_facing
            } else if (flags & 1) == 0 {
                if w == k - 1 {
                    final_facing
                } else {
                    arctangent(
                        pts[w + 1].0.wrapping_sub(p.0),
                        pts[w + 1].1.wrapping_sub(p.1),
                    )
                }
            } else {
                let (from, to) = if w == 0 { (0, k - 1) } else { (w - 1, w) };
                arctangent(
                    pts[to].0.wrapping_sub(pts[from].0),
                    pts[to].1.wrapping_sub(pts[from].1),
                )
            };
            let slots = build_formation(&def, formation, p, f, n as i32);
            for (j, slot) in slots.iter().enumerate().take(n) {
                let x = slot.0.0.clamp(0, max_x);
                let y = slot.0.1.clamp(0, max_y);
                per_unit_wps[j].push([x, y]);
                per_unit_facing[j] = slot.1;
            }
            for wps in per_unit_wps.iter_mut().skip(slots.len()) {
                wps.push([centroid.0.clamp(0, max_x), centroid.1.clamp(0, max_y)]);
            }
        }
    }

    let mut by_slot: Vec<usize> = alive.clone();
    if (flags & 8) != 0 && n > 0 && !pts.is_empty() {
        let first_id = monsters[alive[0]].formation_id;
        let mut turn = 0i32;
        let mut keep = first_id != 0;
        if keep {
            for (k, &mi) in alive.iter().enumerate() {
                let m = &monsters[mi];
                let raw = m.formation_facing.wrapping_sub(per_unit_facing[k]);
                let diff = if raw >= 0x8000 {
                    0x10000 - i32::from(raw)
                } else {
                    i32::from(raw)
                };
                turn += diff / n as i32;
                if m.formation_id != first_id
                    || m.formation_slot < 0
                    || n as i32 <= i32::from(m.formation_slot)
                    || turn > 0x4000
                {
                    keep = false;
                    break;
                }
            }
        }
        if keep {
            for &mi in &alive {
                let slot = monsters[mi].formation_slot as usize;
                by_slot[slot] = mi;
                monsters[mi].formation_type = formation;
            }
        } else {
            let new_id = monsters
                .iter()
                .map(|m| m.formation_id)
                .max()
                .unwrap_or(0)
                .wrapping_add(1)
                .max(1);
            if n > 1 {
                let def = if map_action.is_some() {
                    FormationDefinition::STATIC_DEFAULT
                } else {
                    player_def.unwrap_or(data.formation_def)
                };
                let line = formation_is_line(&def, formation, n as i32);
                let fallback_pt = [centroid.0.clamp(0, max_x), centroid.1.clamp(0, max_y)];
                let keys: Vec<i32> = (0..n)
                    .map(|k| {
                        let [px, py] = per_unit_wps[k].first().copied().unwrap_or(fallback_pt);
                        let dx = px.wrapping_sub(centroid.0);
                        let dy = py.wrapping_sub(centroid.1);
                        let d = dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy));
                        if line { d.wrapping_neg() } else { d }
                    })
                    .collect();
                let mut order: Vec<usize> = (0..n).collect();
                heap_sort(&mut order, |&a, &b| keys[b].wrapping_sub(keys[a]));
                let mut taken = vec![false; n];
                for &slot in &order {
                    let [sx, sy] = per_unit_wps[slot].first().copied().unwrap_or(fallback_pt);
                    let mut best: Option<(i32, usize)> = None;
                    for (j, &mi) in alive.iter().enumerate() {
                        if taken[j] {
                            continue;
                        }
                        let o = &objects[monsters[mi].object_index];
                        let dx = sx.wrapping_sub(o.x);
                        let dy = sy.wrapping_sub(o.y);
                        let d = dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy));
                        if best.is_none_or(|(b, _)| b > d) {
                            best = Some((d, j));
                        }
                    }
                    if let Some((_, j)) = best {
                        taken[j] = true;
                        by_slot[slot] = alive[j];
                    }
                }
            }
            for (slot, &mi) in by_slot.iter().enumerate() {
                monsters[mi].formation_id = new_id;
                monsters[mi].formation_type = formation;
                monsters[mi].formation_slot = slot as i16;
                monsters[mi].formation_facing = per_unit_facing[slot];
            }
        }
    }

    for (slot, &mi) in by_slot.iter().enumerate() {
        monsters[mi].map_action_waypoint_reached = false;
        monsters[mi].map_action_index = map_action;
        set_monster_waypoints(
            objects,
            monsters,
            mi,
            &per_unit_wps[slot],
            flags,
            per_unit_facing[slot],
        );
    }
}

pub(crate) fn set_monster_waypoints(
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    wps: &[[i32; 2]],
    flags: u16,
    goal_facing: u16,
) {
    let obj_idx = monsters[mi].object_index;
    if wps.len() == 1 {
        let o = &objects[obj_idx];
        if wps[0][0] == o.x && wps[0][1] == o.y {
            return;
        }
    }
    objects[obj_idx].flags &= !0x80_0000;
    monsters[mi].waypoints = wps.to_vec();
    monsters[mi].waypoint_count = wps.len().min(i8::MAX as usize) as i8;
    monsters[mi].waypoint_index = 0;
    monsters[mi].goal_facing = goal_facing;
    let mut f = monsters[mi].flags & 0x7f27_b17f;
    let mut f2 = monsters[mi].flags2;
    if (flags & 0x4) == 0 {
        f &= 0xffdf_ffe2;
        f2 &= !0x200;
        monsters[mi].attack_target_pos = None;
        monsters[mi].special_requested = false;
    }
    monsters[mi].guard_pos = None;
    f |= MONS_FLAG_RECALC_PATH | MONS_FLAG_FACE_GOAL | MONS_FLAG_MAP_ACTION_MOVE;
    f2 &= !0x30000;
    if (flags & 0x1) != 0 && wps.len() > 1 {
        f |= crate::monsters::MONS_FLAG_LOOP_WAYPOINTS;
        if (flags & 0x2) != 0 {
            f |= crate::monsters::MONS_FLAG_PINGPONG_WAYPOINTS;
        }
    }
    if (flags & 0x20) != 0 {
        f2 |= 0x400;
    } else {
        f2 &= !0x400;
    }
    monsters[mi].flags = f;
    monsters[mi].flags2 = f2;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arc_formation_uses_float_two_pi() {
        let def = FormationDefinition::STATIC_DEFAULT;
        let slots = build_formation(&def, 6, (4096, 4096), 0, 5);
        assert_eq!(slots.len(), 5);
        let a = i32::from(def.fields[0x16 / 2]);
        let b = i32::from(def.fields[0x18 / 2]);
        let arc_val = def.at(0x1a);
        let span = b.wrapping_mul(4).wrapping_shl(16) as f32;
        let expected_radius = ((span / (arc_val as f32 * TWO_PI)) as i32).max(a);
        let expected_total = (span / (TWO_PI * expected_radius as f32)) as i32;
        let expected_start = (0i32.wrapping_sub(expected_total >> 1)) as u16;
        assert_eq!(slots[0].1, expected_start);
        assert_eq!(slots[2].0, (4096, 4096));
    }

    #[test]
    fn malformed_sync_formation_does_not_hang_or_panic() {
        let zero = FormationDefinition { fields: [0; 20] };
        assert!(build_formation(&zero, 0, (1000, 1000), 0, 8).is_empty());
        assert!(build_formation(&zero, 3, (1000, 1000), 0, 8).is_empty());

        let neg = FormationDefinition { fields: [-4; 20] };
        assert!(build_formation(&neg, 0, (1000, 1000), 0, 8).is_empty());
        assert!(build_formation(&neg, 3, (1000, 1000), 0, 8).is_empty());
        let scattered_slots = build_formation(&neg, 5, (i32::MAX - 10, i32::MIN + 10), 0, 4);
        assert_eq!(scattered_slots.len(), 4);
    }
}
