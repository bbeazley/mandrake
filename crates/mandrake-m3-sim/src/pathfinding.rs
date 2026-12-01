use std::cmp::Reverse;
use std::collections::BinaryHeap;

use mandrake_math::engine::trig_tables;
use mandrake_tag::mesh::MeshTag;

use crate::data::M3Data;
use crate::monsters::{ACTION_MOVING, ACTION_STANDING, ACTION_TURNING, distance_2d};
use crate::physics::{OBJ_FLAG_COLLIDABLE, OBJ_FLAG_INACTIVE, isqrt, m3_arctangent as arctangent};
use crate::setup::{M3Monster, M3Object};

const DIRECTIONS: [(i32, i32); 8] = [
    (1, 1),
    (1, -1),
    (-1, -1),
    (-1, 1),
    (0, 1),
    (1, 0),
    (0, -1),
    (-1, 0),
];

const NODE_LIMIT: u32 = 0x3ff;
const CORNER_LIMIT: i16 = 0x16;
const SEARCH_NONE: u16 = u16::MAX;
const MAX_LEG_DIST: i32 = 0x2000;

#[derive(Debug, Clone, Copy)]
struct SearchNode {
    next: u16,
    parent: u16,
    cost: i16,
    total: i16,
    x: u8,
    y: u8,
    direction: i8,
}

#[derive(Debug, Clone, Copy)]
pub struct PathResult {
    pub flags: u16,
    pub point: (i32, i32),
}

#[derive(Debug, Default)]
pub struct PathScratch {
    nodes: Vec<SearchNode>,
    heap: BinaryHeap<(Reverse<i16>, u16)>,
    dirs: Vec<i8>,
}

fn clamp_world(v: i32, size: i32) -> i32 {
    if v < 0 {
        0
    } else if v >= (size << 9) {
        (size << 9) - 1
    } else {
        v
    }
}

fn cell_flags_clamped(mesh: &MeshTag, x: i32, y: i32) -> u16 {
    let w = i32::from(mesh.cell_width);
    let h = i32::from(mesh.cell_height);
    if w <= 0 || h <= 0 || mesh.cells.is_empty() {
        return 0;
    }
    let cx = if (x as u32) < (w as u32) {
        x
    } else if x >= w {
        w - 1
    } else {
        0
    };
    let cy = if (y as u32) < (h as u32) {
        y
    } else if y >= h {
        h - 1
    } else {
        0
    };
    mesh.cells
        .get((cy as usize) * (w as usize) + (cx as usize))
        .map_or(0, |c| c.flags)
}

fn flags_at(mesh: &MeshTag, x: i32, y: i32) -> u16 {
    let w = i32::from(mesh.cell_width);
    if x < 0 || y < 0 || w <= 0 {
        return 0;
    }
    mesh.cells
        .get((y as usize) * (w as usize) + (x as usize))
        .map_or(0, |c| c.flags)
}

fn closed(mask: u16, flags: u16) -> bool {
    let m = u32::from(mask);
    (m & ((1 << ((flags >> 4) & 0xf)) | (1 << (flags & 0xf)))) != 0
}

fn blocked(mesh: &MeshTag, mask: u16, x: i32, y: i32) -> bool {
    let f = cell_flags_clamped(mesh, x, y);
    let m = u32::from(mask);
    (((m >> ((f >> 4) & 0xf)) | (m >> (f & 0xf))) & 1) != 0
}

fn estimate(dx: i32, dy: i32) -> u32 {
    let a = dx.unsigned_abs() << 4;
    let b = dy.unsigned_abs() << 4;
    if a > b { a + (b >> 1) } else { b + (a >> 1) }
}

fn blocked_with_fire(
    mesh: &MeshTag,
    mask: u16,
    cx: i32,
    cy: i32,
    fire: Option<&crate::fire::FireState>,
    fire_blocks: bool,
) -> bool {
    if blocked(mesh, mask, cx, cy) {
        return true;
    }
    fire_blocks && fire.is_some_and(|f| f.is_actively_burning(cx, cy))
}

fn line_is_open(
    mesh: &MeshTag,
    mask: u16,
    from: (i32, i32),
    to: (i32, i32),
    fire: Option<&crate::fire::FireState>,
    fire_blocks: bool,
) -> bool {
    let dx = to.0.wrapping_sub(from.0);
    let dy = to.1.wrapping_sub(from.1);
    let longest = dx.unsigned_abs().max(dy.unsigned_abs());
    let pieces: i16 = if longest <= 0x7800 {
        1
    } else {
        (longest / 0x7800 + 1).min(i16::MAX as u32) as i16
    };
    if pieces <= 0 {
        return true;
    }
    let n = i32::from(pieces);
    let mut k: i32 = 0;
    loop {
        let t0 = i32::from(((k << 8) / n) as i16);
        let p0 = (
            (dx.wrapping_mul(t0) >> 8) + from.0,
            (dy.wrapping_mul(t0) >> 8) + from.1,
        );
        let t1 = i32::from(((i32::from((k + 1) as u16) << 8) / n) as i16);
        let p1 = (
            (dx.wrapping_mul(t1) >> 8) + from.0,
            (dy.wrapping_mul(t1) >> 8) + from.1,
        );
        let (c0x, c0y) = (p0.0 >> 9, p0.1 >> 9);
        let (c1x, c1y) = (p1.0 >> 9, p1.1 >> 9);
        let (s0x, s0y) = (i32::from(c0x as i16), i32::from(c0y as i16));
        if blocked_with_fire(mesh, mask, s0x, s0y, fire, fire_blocks) {
            return false;
        }
        if c0y as i16 == c1y as i16 {
            if c0x as i16 != c1x as i16 {
                let step = if (c0x as i16) < (c1x as i16) { 1 } else { -1 };
                let mut x = step + c0x;
                loop {
                    if blocked_with_fire(mesh, mask, i32::from(x as i16), s0y, fire, fire_blocks) {
                        return false;
                    }
                    if c1x as i16 == x as i16 {
                        break;
                    }
                    x += step;
                }
            }
        } else if c0x as i16 == c1x as i16 {
            let step = if (c0y as i16) < (c1y as i16) { 1 } else { -1 };
            let mut y = step + c0y;
            loop {
                if blocked_with_fire(mesh, mask, s0x, i32::from(y as i16), fire, fire_blocks) {
                    return false;
                }
                if c1y as i16 == y as i16 {
                    break;
                }
                y += step;
            }
        } else {
            let ddx = p1.0.wrapping_sub(p0.0);
            let ddy = p1.1.wrapping_sub(p0.1);
            if ddx.unsigned_abs() > ddy.unsigned_abs() {
                let step: i32 = if (c0x as i16) >= (c1x as i16) { -1 } else { 1 };
                let slope = if ddx != 0 {
                    i32::from((i32::from(ddy as i16) << 8).wrapping_div(ddx) as i16)
                } else {
                    0
                };
                let intercept = p0.1.wrapping_sub(p0.0.wrapping_mul(slope) >> 8);
                let (mut cx, mut cy) = (s0x, s0y);
                loop {
                    let nx = i32::from((cx + step) as i16);
                    let ny = ((((nx << 9).wrapping_mul(slope)) >> 8).wrapping_add(intercept)) >> 9;
                    if ny as i16 != cy as i16 {
                        if step == 1 {
                            cy = i32::from(ny as i16);
                            if blocked_with_fire(mesh, mask, cx, cy, fire, fire_blocks) {
                                return false;
                            }
                        } else {
                            if blocked_with_fire(mesh, mask, nx, cy, fire, fire_blocks) {
                                return false;
                            }
                            cy = i32::from(ny as i16);
                        }
                    }
                    if blocked_with_fire(mesh, mask, nx, cy, fire, fire_blocks) {
                        return false;
                    }
                    cx = nx;
                    if c1x as i16 == cx as i16 {
                        break;
                    }
                    cy = i32::from(ny as i16);
                }
            } else {
                let step: i32 = if (c0y as i16) >= (c1y as i16) { -1 } else { 1 };
                let slope = if ddy != 0 {
                    i32::from((i32::from(ddx as i16) << 8).wrapping_div(ddy) as i16)
                } else {
                    0
                };
                let intercept = p0.0.wrapping_sub(p0.1.wrapping_mul(slope) >> 8);
                let (mut cx, mut cy) = (s0x, s0y);
                loop {
                    let ny = i32::from((cy + step) as i16);
                    let nx = ((((ny << 9).wrapping_mul(slope)) >> 8).wrapping_add(intercept)) >> 9;
                    if nx as i16 != cx as i16 {
                        if step == 1 {
                            cx = i32::from(nx as i16);
                            if blocked_with_fire(mesh, mask, cx, cy, fire, fire_blocks) {
                                return false;
                            }
                        } else {
                            if blocked_with_fire(mesh, mask, cx, ny, fire, fire_blocks) {
                                return false;
                            }
                            cx = i32::from(nx as i16);
                        }
                    }
                    if blocked_with_fire(mesh, mask, cx, ny, fire, fire_blocks) {
                        return false;
                    }
                    cy = ny;
                    if c1y as i16 == cy as i16 {
                        break;
                    }
                    cx = i32::from(nx as i16);
                }
            }
        }
        k += 1;
        if pieces <= k as i16 {
            return true;
        }
    }
}

pub fn new_path(
    mesh: &MeshTag,
    impassable: u16,
    start_raw: (i32, i32),
    goal_raw: (i32, i32),
) -> Option<PathResult> {
    new_path_with_fire(mesh, impassable, start_raw, goal_raw, None, 0)
}

pub fn new_path_with_fire(
    mesh: &MeshTag,
    impassable: u16,
    start_raw: (i32, i32),
    goal_raw: (i32, i32),
    fire: Option<&crate::fire::FireState>,
    fire_vuln: i16,
) -> Option<PathResult> {
    let mut scratch = PathScratch::default();
    new_path_with_fire_and_scratch(
        mesh,
        impassable,
        start_raw,
        goal_raw,
        fire,
        fire_vuln,
        &mut scratch,
    )
}

pub(crate) fn new_path_with_fire_and_scratch(
    mesh: &MeshTag,
    impassable: u16,
    start_raw: (i32, i32),
    goal_raw: (i32, i32),
    fire: Option<&crate::fire::FireState>,
    fire_vuln: i16,
    scratch: &mut PathScratch,
) -> Option<PathResult> {
    let w = i32::from(mesh.cell_width);
    let h = i32::from(mesh.cell_height);
    if w <= 0 || h <= 0 || mesh.cells.len() < (w as usize).saturating_mul(h as usize) {
        return Some(PathResult {
            flags: 0,
            point: goal_raw,
        });
    }
    let start = (clamp_world(start_raw.0, w), clamp_world(start_raw.1, h));
    let goal = (clamp_world(goal_raw.0, w), clamp_world(goal_raw.1, h));
    let start_cell = (start.0 >> 9, start.1 >> 9);
    let goal_cell = (goal.0 >> 9, goal.1 >> 9);
    if start_cell == goal_cell {
        return Some(PathResult {
            flags: 0,
            point: goal,
        });
    }

    let origin = |s: i32, size: i32| -> i32 {
        if s > 0x3f {
            let a = (s - 0x40) as u32;
            let b = size.wrapping_sub(0x80) as u32;
            (if a <= b { a } else { b }) as i32
        } else {
            0
        }
    };
    let (ox, oy) = (origin(start_cell.0, w), origin(start_cell.1, h));
    let mut visited = [0u32; 128 * 4];
    let nodes = &mut scratch.nodes;
    let heap = &mut scratch.heap;
    nodes.clear();
    heap.clear();
    if nodes.capacity() < NODE_LIMIT as usize + 1 {
        nodes.reserve(NODE_LIMIT as usize + 1 - nodes.capacity());
    }
    if heap.capacity() < NODE_LIMIT as usize + 1 {
        heap.reserve(NODE_LIMIT as usize + 1 - heap.capacity());
    }
    let h0 = estimate(start_cell.0 - goal_cell.0, start_cell.1 - goal_cell.1);
    nodes.push(SearchNode {
        next: SEARCH_NONE,
        parent: SEARCH_NONE,
        x: (start_cell.0 - ox) as u8,
        y: (start_cell.1 - oy) as u8,
        direction: -1,
        cost: 0,
        total: h0 as i16,
    });

    let mut count: u32 = 1;
    let mut walk = false;
    let mut head: u16 = SEARCH_NONE;
    let mut cur = 0usize;
    let mut req_flags: u16 = 0;

    let end = loop {
        let n = nodes[cur];
        let (lx, ly) = (i32::from(n.x), i32::from(n.y));
        let (cx, cy) = (ox + lx, oy + ly);
        let f = flags_at(mesh, cx, cy);
        let hi_open = (u32::from(impassable) & (1 << ((f >> 4) & 0xf))) == 0;
        let lo_open = (u32::from(impassable) & (1 << (f & 0xf))) == 0;
        let dirs: u32 = if ((cy ^ cx) & 1) != 0 {
            match (lo_open, hi_open) {
                (true, true) => 0xff,
                (true, false) => 0x3b,
                (false, true) => 0xce,
                (false, false) => 0x0a,
            }
        } else {
            match (lo_open, hi_open) {
                (true, true) => 0xff,
                (true, false) => 0x67,
                (false, true) => 0x9d,
                (false, false) => 0x05,
            }
        };

        let mut hit_end: Option<usize> = None;
        for (dir, &(dx, dy)) in DIRECTIONS.iter().enumerate() {
            if (dirs >> dir) & 1 == 0 {
                continue;
            }
            let nlx = lx + dx;
            let nx = nlx + ox;
            if (w as u32) <= (nx as u32) {
                continue;
            }
            let nly = ly + dy;
            let ny = nly + oy;
            if (h as u32) <= (ny as u32) {
                continue;
            }
            if ((nlx | nly) as u32) > 0x7f {
                if closed(impassable, flags_at(mesh, nx, ny)) {
                    continue;
                }
                req_flags |= 1;
                hit_end = Some(cur);
                break;
            }
            let bit = (nly * 128 + nlx) as usize;
            if ((visited[bit >> 5] >> (bit & 31)) & 1) != 0 {
                continue;
            }
            let nf = flags_at(mesh, nx, ny);
            if closed(impassable, nf) {
                continue;
            }
            visited[bit >> 5] |= 1 << (bit & 31);
            let mut step: i32 = if n.direction <= 3 { 0x16 } else { 0x10 };
            if fire.is_some_and(|f| f.is_actively_burning(nx, ny)) {
                step += (i32::from(fire_vuln) * 5 * step) >> 8;
            }
            let est = estimate(nx - goal_cell.0, ny - goal_cell.1) as i32;
            if count > NODE_LIMIT {
                continue;
            }
            count += 1;
            let cost = step + i32::from(n.cost);
            let total = est.wrapping_add(cost);
            let k = nodes.len();
            nodes.push(SearchNode {
                next: SEARCH_NONE,
                parent: cur as u16,
                x: nlx as u8,
                y: nly as u8,
                direction: dir as i8,
                cost: cost as i16,
                total: total as i16,
            });
            if (nx, ny) == goal_cell {
                hit_end = Some(k);
                break;
            }
            match i16::try_from(total) {
                Ok(t) if !walk => heap.push((Reverse(t), k as u16)),
                _ => {
                    if !walk {
                        walk = true;
                        for (_, a) in std::mem::take(heap).into_sorted_vec() {
                            nodes[a as usize].next = head;
                            head = a;
                        }
                    }
                    let mut prev = SEARCH_NONE;
                    let mut at = head;
                    while at != SEARCH_NONE {
                        if total <= i32::from(nodes[at as usize].total) {
                            break;
                        }
                        prev = at;
                        at = nodes[at as usize].next;
                    }
                    nodes[k].next = at;
                    if prev == SEARCH_NONE {
                        head = k as u16;
                    } else {
                        nodes[prev as usize].next = k as u16;
                    }
                }
            }
        }
        if let Some(found) = hit_end {
            break found;
        }
        let next = if walk {
            let n = head;
            if n != SEARCH_NONE {
                head = nodes[n as usize].next;
                Some(n as usize)
            } else {
                None
            }
        } else {
            heap.pop().map(|(_, n)| n as usize)
        };
        match next {
            Some(next) => cur = next,
            None => {
                let mut best = 0usize;
                let mut best_est = i32::from(nodes[0].total) - i32::from(nodes[0].cost);
                for (i, node) in nodes.iter().enumerate().skip(1) {
                    let est = i32::from(node.total) - i32::from(node.cost);
                    if est < best_est {
                        best = i;
                        best_est = est;
                    }
                }
                if best == 0 {
                    return None;
                }
                req_flags |= 1;
                break best;
            }
        }
    };

    let dirs = &mut scratch.dirs;
    dirs.clear();
    let mut n = end;
    while nodes[n].parent != SEARCH_NONE {
        dirs.push(nodes[n].direction);
        n = nodes[n].parent as usize;
    }

    let mut corners = [(0i32, 0i32); CORNER_LIMIT as usize + 1];
    let mut ccount: i16 = 0;
    let (mut x, mut y) = (start_cell.0 as i16, start_cell.1 as i16);
    let mut prev: i8 = -1;
    for &d in dirs.iter().rev() {
        let (dx, dy) = DIRECTIONS[d as usize];
        x = x.wrapping_add(dx as i16);
        y = y.wrapping_add(dy as i16);
        if prev != -1 && d == prev {
            ccount -= 1;
        } else {
            prev = d;
        }
        if ccount <= CORNER_LIMIT {
            corners[ccount as usize] = ((i32::from(x) << 9) + 0x100, (i32::from(y) << 9) + 0x100);
            ccount += 1;
        }
    }

    if ccount <= 0 {
        return Some(PathResult {
            flags: req_flags,
            point: goal,
        });
    }

    let mut first_out: Option<(i32, i32)> = None;
    let mut last_out: Option<(i32, i32)> = None;
    let mut i: i16 = 1;
    loop {
        if ccount == i && (req_flags & 1) != 0 {
            let pt = corners[(ccount - 1) as usize];
            if first_out.is_none() {
                first_out = Some(pt);
            }
            last_out = Some(pt);
        } else {
            let origin_pt = last_out.unwrap_or(start);
            let target = if ccount == i {
                goal
            } else {
                corners[i as usize]
            };
            if !line_is_open(mesh, impassable, origin_pt, target, fire, fire_vuln != 0) {
                let pt = corners[(i - 1) as usize];
                if first_out.is_none() {
                    first_out = Some(pt);
                }
                last_out = Some(pt);
            }
        }
        i += 1;
        if ccount < i {
            break;
        }
    }

    let point = first_out.unwrap_or(goal);
    Some(PathResult {
        flags: req_flags,
        point,
    })
}

pub fn clip_leg_distance(start: (i32, i32), target: (i32, i32)) -> (i32, i32) {
    let dx = i64::from(target.0) - i64::from(start.0);
    let dy = i64::from(target.1) - i64::from(start.1);
    let d2 = i128::from(dx) * i128::from(dx) + i128::from(dy) * i128::from(dy);
    if d2 <= i128::from(MAX_LEG_DIST) * i128::from(MAX_LEG_DIST) {
        return target;
    }
    let dist = if d2 <= i128::from(i32::MAX) {
        i64::from(isqrt(d2 as i32).max(1))
    } else {
        (d2 as f64).sqrt().max(1.0) as i64
    };
    let nx = start
        .0
        .wrapping_add(((i128::from(dx) * i128::from(MAX_LEG_DIST)) / i128::from(dist)) as i32);
    let ny = start
        .1
        .wrapping_add(((i128::from(dy) * i128::from(MAX_LEG_DIST)) / i128::from(dist)) as i32);
    (nx, ny)
}

fn arcsine(s: i32) -> u16 {
    if (s.wrapping_add(0x4000) as u32) > 0x8000 {
        return 0;
    }
    let t = trig_tables();
    let sin = |i: i32| i32::from(t.sine[i.rem_euclid(1024) as usize]);
    let mut i = s >> 6;
    let d0 = sin(i) - s;
    if d0 == 0 {
        return ((i << 6) & 0xffff) as u16;
    }
    if d0 > 0 {
        let mut d = d0;
        loop {
            let j = i - 1;
            let dj = sin(j) - s;
            if dj < 0 {
                let r = if -dj > d { i } else { j };
                return ((r << 6) & 0xffff) as u16;
            }
            if dj == 0 {
                return ((j << 6) & 0xffff) as u16;
            }
            i = j;
            d = dj;
        }
    }
    let mut prev = d0;
    loop {
        i += 1;
        let d = sin(i) - s;
        if d < 0 {
            prev = d;
            continue;
        }
        if d == 0 {
            return ((i << 6) & 0xffff) as u16;
        }
        let r = if -prev < d { i - 1 } else { i };
        return ((r << 6) & 0xffff) as u16;
    }
}

fn angular_difference(a: u16, b: u16) -> u16 {
    let d = a.wrapping_sub(b);
    if d > 0x8000 { d.wrapping_neg() } else { d }
}

fn closest_point_on_segment(p: (i32, i32), a: (i32, i32), b: (i32, i32)) -> (bool, (i32, i32)) {
    let abx = b.0.wrapping_sub(a.0);
    let aby = b.1.wrapping_sub(a.1);
    let denom = abx.wrapping_mul(abx).wrapping_add(aby.wrapping_mul(aby)) >> 9;
    if denom == 0 {
        return (false, b);
    }
    let num =
        p.0.wrapping_sub(a.0)
            .wrapping_mul(abx)
            .wrapping_add(p.1.wrapping_sub(a.1).wrapping_mul(aby));
    let t = num.wrapping_div(denom);
    if !(0..=0x200).contains(&t) {
        return (false, if t < 0 { a } else { b });
    }
    let nx = a.0.wrapping_add(abx.wrapping_mul(t) >> 9);
    let ny = a.1.wrapping_add(aby.wrapping_mul(t) >> 9);
    (true, (nx, ny))
}

#[derive(Clone, Copy)]
struct Obstacle {
    kind: i16,
    position: (i32, i32),
    radius: i16,
}

fn scan_window(w: i32, h: i32, position: (i32, i32), facing: u16) -> (i32, i32) {
    let a = u32::from(facing) + 0x2000;
    let c = 2 * (a & 0x3fff) + 0x4000;
    let (bx, by) = match (a & 0xffff) >> 14 {
        2 => (0xc, (c >> 12) as i32),
        3 => (((0x10000 - c) as i32) >> 12, 0xc),
        1 => ((c >> 12) as i32, 4),
        _ => (4, ((0x10000 - c) as i32) >> 12),
    };
    let x0 = (position.0 >> 9) - bx;
    let y0 = (position.1 >> 9) - by;
    let x = if x0 < 0 { 0 } else { (w - 0x10).min(x0) };
    let y = if y0 < 0 { 0 } else { (h - 0x10).min(y0) };
    (x, y)
}

#[allow(clippy::too_many_arguments)]
fn tangent_walk(
    origin: (i32, i32),
    my_radius: i16,
    my_extra_radius: i16,
    obstacles: &mut [Obstacle],
    ends: &mut [(i32, i32); 2],
    target: (i32, i32),
    side: usize,
    depth: i32,
) -> bool {
    if depth > 0x14 {
        return false;
    }
    let d_target = distance_2d(target.0, target.1, origin.0, origin.1);
    let td = (target.0 - origin.0, target.1 - origin.1);
    let mut best: Option<usize> = None;
    let mut best_angle: u16 = 0;
    let mut best_half: u16 = 0;
    let mut inside = false;
    for (k, e) in obstacles.iter().enumerate() {
        let self_r = if (e.kind & 1) != 0 {
            my_extra_radius
        } else {
            my_radius
        };
        let reach = i32::from(e.radius) + i32::from(self_r);
        let r = reach + 0x55;
        let t = if d_target != 0 {
            (r.wrapping_add(d_target) << 16).wrapping_div(d_target)
        } else {
            0
        };
        let far = (
            (td.0.wrapping_mul(t) >> 16).wrapping_add(origin.0),
            (td.1.wrapping_mul(t) >> 16).wrapping_add(origin.1),
        );
        let (on, near) = closest_point_on_segment(e.position, origin, far);
        if !on || distance_2d(e.position.0, e.position.1, near.0, near.1) >= r {
            continue;
        }
        let angle = arctangent(e.position.0 - origin.0, e.position.1 - origin.1);
        let de = distance_2d(e.position.0, e.position.1, origin.0, origin.1);
        let r2 = reach + 0xff;
        let half = if de > 0 && r2 <= de {
            arcsine((r2 << 14) / de)
        } else if de > 0 && de > reach + 0x5e {
            arcsine(((reach + 0x5f) << 14) / de)
        } else {
            best = Some(k);
            best_angle = angle;
            best_half = 0x4000;
            inside = true;
            break;
        };
        if half > best_half {
            best_half = half;
            best = Some(k);
            best_angle = angle;
        }
    }
    let Some(k) = best else {
        ends[side] = target;
        return false;
    };
    let e = obstacles[k];
    let self_r = if (e.kind & 1) != 0 {
        my_extra_radius
    } else {
        my_radius
    };
    let d = distance_2d(e.position.0, e.position.1, origin.0, origin.1);
    let reach = i32::from(e.radius) + i32::from(self_r);
    let near_r = reach + 0x55;
    let len = if near_r < d {
        let far_r = reach + 0xff;
        let r = if far_r <= d { far_r } else { near_r };
        isqrt(d.wrapping_mul(d).wrapping_sub(r.wrapping_mul(r))) + 0x100
    } else {
        i32::from(self_r) + 0x100
    };
    let t = trig_tables();
    let at = |a: u16| -> (i32, i32) {
        let i = (a.wrapping_add(0x20) >> 6) as usize;
        (
            ((i32::from(t.cosine[i]) * len) >> 14) + origin.0,
            ((i32::from(t.sine[i]) * len) >> 14) + origin.1,
        )
    };
    let p1 = at(best_angle.wrapping_sub(best_half));
    let p2 = at(best_angle.wrapping_add(best_half));
    if inside {
        obstacles[k].radius = 0;
    }
    let cross = i64::from(p2.0 - origin.0) * i64::from(target.1 - origin.1)
        - i64::from(p2.1 - origin.1) * i64::from(target.0 - origin.0);
    let next = if side == 0 {
        if cross <= 0 { p2 } else { p1 }
    } else if cross > 0 {
        p2
    } else {
        p1
    };
    tangent_walk(
        origin,
        my_radius,
        my_extra_radius,
        obstacles,
        ends,
        next,
        side,
        depth + 1,
    );
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtDestChange {
    Keep,
    Set,
    Clear,
}

pub fn adjust_destination_for_obstacles(
    data: &M3Data,
    objects: &[M3Object],
    monsters: &[M3Monster],
    mi: usize,
    raw_target: (i32, i32),
) -> ((i32, i32), AtDestChange) {
    adjust_destination_for_obstacles_with_grid(data, objects, monsters, mi, raw_target, None)
}

pub(crate) fn adjust_destination_for_obstacles_with_grid(
    data: &M3Data,
    objects: &[M3Object],
    monsters: &[M3Monster],
    mi: usize,
    raw_target: (i32, i32),
    object_grid: Option<&crate::setup::ObjectCellGrid>,
) -> ((i32, i32), AtDestChange) {
    let m = &monsters[mi];
    let me = &objects[m.object_index];
    let Some(def) = data.monster_defs.get(&m.monster_tag) else {
        return (
            clip_leg_distance((me.x, me.y), raw_target),
            AtDestChange::Keep,
        );
    };
    let mesh = &data.mesh.mesh;
    let w = i32::from(mesh.cell_width);
    let h = i32::from(mesh.cell_height);
    let origin = (me.x, me.y);
    let (wx, wy) = scan_window(w, h, origin, m.desired_facing);
    let my_r = me.col_radius;
    let my_extra_r = def.i16_at(0x5a);
    let my_fly_h = def.i16_at(0x82);
    let target_tag = if (m.flags & 0x8) != 0 {
        m.target
            .and_then(|ti| monsters.get(ti))
            .map(|t| t.monster_tag)
    } else {
        None
    };

    let mut obstacles = [Obstacle {
        kind: 0,
        position: (0, 0),
        radius: 0,
    }; 64];
    let mut obs_len = 0usize;
    let mut try_add_obstacle = |oi: usize| -> bool {
        if oi == m.object_index {
            return false;
        }
        let o = &objects[oi];
        if (o.flags & (OBJ_FLAG_COLLIDABLE | OBJ_FLAG_INACTIVE)) != OBJ_FLAG_COLLIDABLE {
            return false;
        }
        let mut radius = o.col_radius;
        let mut kind = 0i16;
        if o.owner_type == 2 {
            let Some(other_mi) = o.owner_index else {
                return false;
            };
            let other = &monsters[other_mi];
            let Some(odef) = data.monster_defs.get(&other.monster_tag) else {
                return false;
            };
            let other_fly_h = odef.i16_at(0x82);
            let mut include = true;
            if (my_fly_h > 0 && other_fly_h == 0) || (my_fly_h == 0 && other_fly_h > 0) {
                include = false;
            }
            let allied = crate::combat::are_allies(data, monsters, mi, other_mi);
            if include && ((def.flags | odef.flags) & 0x40_0000) != 0 && allied {
                radius = odef.i16_at(0x5a);
                kind |= 1;
            }
            if other.action == ACTION_MOVING
                && allied
                && (o.flags & 0x80_0000) == 0
                && angular_difference(me.facing, o.facing) < 0x4000
                && (m.movement_speed <= other.movement_speed
                    || distance_2d(origin.0, origin.1, o.x, o.y) > 0x400)
            {
                return false;
            }
            if (o.flags & 0x80_0000) != 0 {
                return false;
            }
            if (other.flags2 & 0x4) != 0 {
                return false;
            }
            if other.action == ACTION_STANDING && (other.flags & 0x20) != 0 {
                return false;
            }
            if target_tag == Some(other.monster_tag) && !allied {
                return false;
            }
            if !include {
                return false;
            }
            if matches!(other.action, ACTION_MOVING | ACTION_TURNING)
                || (other.flags & 0x20) != 0
                || (o.flags & 0x80_0000) != 0
            {
                kind |= 2;
            }
        } else if (m.flags & 0x4000) != 0
            && m.pickup_object == Some(oi)
            && o.generation == m.pickup_object_gen
        {
            return false;
        }
        if obs_len >= 64 {
            return true;
        }
        obstacles[obs_len] = Obstacle {
            kind,
            position: (o.x, o.y),
            radius,
        };
        obs_len += 1;
        false
    };

    if let Some(grid) = object_grid.filter(|g| g.is_initialized()) {
        let y_end = (wy + 16).min(h);
        let x_end = (wx + 16).min(w);
        'scan: for cy in wy.max(0)..y_end {
            for cx in wx.max(0)..x_end {
                for oi in grid.iter_cell(cx, cy) {
                    if try_add_obstacle(oi) {
                        break 'scan;
                    }
                }
            }
        }
    } else {
        let mut cand_objs: Vec<(i32, i32, u32, usize)> = Vec::new();
        for (oi, o) in objects.iter().enumerate() {
            if oi == m.object_index {
                continue;
            }
            if (o.flags & (OBJ_FLAG_COLLIDABLE | OBJ_FLAG_INACTIVE)) != OBJ_FLAG_COLLIDABLE {
                continue;
            }
            let cx = o.x >> 9;
            let cy = o.y >> 9;
            if cx < wx || cx >= wx + 16 || cy < wy || cy >= wy + 16 {
                continue;
            }
            cand_objs.push((cy, cx, o.cell_order, oi));
        }
        cand_objs.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(b.2.cmp(&a.2)));
        for (_, _, _, oi) in cand_objs {
            if try_add_obstacle(oi) {
                break;
            }
        }
    }
    let obstacles = &mut obstacles[..obs_len];

    let mut target = raw_target;
    if (m.flags & 0x8) == 0 && !obstacles.is_empty() {
        let mut pull = 9i32;
        'pull: loop {
            for e in obstacles.iter() {
                if (e.kind & 2) != 0 {
                    continue;
                }
                let self_r = if (e.kind & 1) != 0 { my_extra_r } else { my_r };
                let d = distance_2d(e.position.0, e.position.1, target.0, target.1);
                let reach = i32::from(e.radius) + i32::from(self_r) + 0x5f;
                if d < reach {
                    target = (
                        origin.0 + (raw_target.0 - origin.0).wrapping_mul(pull) / 10,
                        origin.1 + (raw_target.1 - origin.1).wrapping_mul(pull) / 10,
                    );
                    pull -= 1;
                    if pull == -1 {
                        break 'pull;
                    }
                    continue 'pull;
                }
            }
            break;
        }
    }

    let dx = origin.0.wrapping_sub(target.0);
    let dy = origin.1.wrapping_sub(target.1);
    let near = |v: i32, r: i32| (v.wrapping_add(r) as u32) <= 2 * r as u32;
    if near(dx, 0x7f) && near(dy, 0x7f) {
        return (target, AtDestChange::Clear);
    }
    if (m.flags & 0x8) != 0 && near(dx, 0x1ff) && near(dy, 0x1ff) {
        return (target, AtDestChange::Clear);
    }
    target = clip_leg_distance(origin, target);
    if obstacles.is_empty() {
        return (target, AtDestChange::Keep);
    }

    let mut ends = [(-1, -1); 2];
    let mut went = tangent_walk(origin, my_r, my_extra_r, obstacles, &mut ends, target, 0, 0);
    if went {
        went = tangent_walk(origin, my_r, my_extra_r, obstacles, &mut ends, target, 1, 0);
    }
    if ends[0].0 == -1 || ends[0].1 == -1 || ends[1].0 == -1 || ends[1].1 == -1 {
        return (target, AtDestChange::Keep);
    }
    let a = (clamp_world(ends[0].0, w), clamp_world(ends[0].1, h));
    let b = (clamp_world(ends[1].0, w), clamp_world(ends[1].1, h));
    let imp = def.impassable_mask();
    let a_open = !blocked(mesh, imp, a.0 >> 9, a.1 >> 9);
    let b_open = !blocked(mesh, imp, b.0 >> 9, b.1 >> 9);
    let take_a = if !b_open {
        if !a_open {
            return (target, AtDestChange::Set);
        }
        true
    } else if !a_open {
        false
    } else {
        let t = arctangent(target.0 - origin.0, target.1 - origin.1);
        let ta = arctangent(a.0 - origin.0, a.1 - origin.1);
        let tb = arctangent(b.0 - origin.0, b.1 - origin.1);
        angular_difference(ta, t) < angular_difference(tb, t)
    };
    let change = if went {
        AtDestChange::Set
    } else {
        AtDestChange::Clear
    };
    (if take_a { a } else { b }, change)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_mesh(w: u16, h: u16, cell_count: usize) -> MeshTag {
        MeshTag {
            mesh_id: mandrake_common::FourCC([0; 4]),
            landscape_tag: mandrake_common::FourCC([0; 4]),
            media_tag: mandrake_common::FourCC([0; 4]),
            submesh_w: w / 32,
            submesh_h: h / 32,
            cell_width: w,
            cell_height: h,
            total_cells: u32::from(w) * u32::from(h),
            mesh_offset: 0,
            mesh_size: 0,
            cells: vec![mandrake_tag::mesh::Myth2Cell::default(); cell_count],
            palette_count: 0,
            palette_offset: 0,
            marker_count: 0,
            marker_offset: 0,
            palettes: Vec::new(),
            markers: Vec::new(),
            string_list_tag: None,
            overhead_tag: None,
            pregame_story_tag: None,
            postgame_tag: None,
            next_mesh_id: None,
            landscape_shading: Default::default(),
            reverb: None,
        }
    }

    #[test]
    fn zero_and_truncated_meshes_do_not_panic() {
        let zero_mesh = empty_mesh(0, 0, 0);
        assert_eq!(cell_flags_clamped(&zero_mesh, 5, 5), 0);
        assert_eq!(flags_at(&zero_mesh, 0, 0), 0);
        assert!(new_path(&zero_mesh, 0xffff, (0, 0), (1024, 1024)).is_some());

        let trunc_mesh = empty_mesh(8, 8, 4);
        assert_eq!(cell_flags_clamped(&trunc_mesh, 7, 7), 0);
        assert_eq!(flags_at(&trunc_mesh, 7, 7), 0);
        assert!(new_path(&trunc_mesh, 0xffff, (0, 0), (4000, 4000)).is_some());
    }

    #[test]
    fn pathfinding_math_edge_cases_do_not_panic() {
        let mesh = empty_mesh(4, 4, 16);
        let _ = line_is_open(&mesh, 0, (0, 0), (i32::MIN, 0), None, false);
        let _ = clip_leg_distance((i32::MIN, i32::MIN), (i32::MAX, i32::MAX));
        let _ = closest_point_on_segment((i32::MIN, 0), (0, 0), (1, 0));

        let mut obstacles = [Obstacle {
            kind: 0,
            position: (1024, 1024),
            radius: -500,
        }];
        let mut ends = [(0, 0); 2];
        let _ = tangent_walk(
            (1024, 1024),
            0,
            0,
            &mut obstacles,
            &mut ends,
            (2048, 1024),
            0,
            0,
        );
    }
}
