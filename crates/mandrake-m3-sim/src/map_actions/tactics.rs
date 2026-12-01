use std::collections::HashMap;

use mandrake_common::FourCC;
use mandrake_math::engine::trig_tables;

use crate::combat::are_hostile;
use crate::data::M3Data;
use crate::monsters::{MONS_FLAG_HAS_TARGET, MONS_FLAG_INACTIVE, distance_2d};
use crate::physics::{OBJ_FLAG_INACTIVE, m3_arctangent as arctangent};
use crate::rng::M3Rng;
use crate::setup::{M3Monster, M3Object};

use super::queries::point_in_polygon;
use super::*;

impl MapActionRuntime {
    pub(super) fn legion_initial(&self, idx: usize) -> Option<LegionState> {
        let indexed = |name: &[u8; 4], k: usize| -> Option<i32> {
            let mut vals = Vec::new();
            self.collect_param_values(idx, name, 0, &mut vals);
            vals.get(k).copied()
        };
        let indexed_point = |name: &[u8; 4], k: usize| -> Option<(i32, i32)> {
            let mut vals = Vec::new();
            self.collect_param_values(idx, name, 0, &mut vals);
            let base = k * 2;
            (vals.len() >= base + 2).then(|| (vals[base], vals[base + 1]))
        };

        let mut s = LegionState {
            vira: indexed(b"vira", 0).unwrap_or(0x6400),
            atra: [
                indexed(b"atra", 0).unwrap_or(0x2800),
                indexed(b"atra", 1).unwrap_or(0x3800),
            ],
            pora: indexed(b"pora", 0).unwrap_or(0x20000),
            vide: indexed(b"vide", 0).unwrap_or(0x10000),
            podt: indexed(b"podt", 0).unwrap_or(0x800),
            ..LegionState::default()
        };
        let mut line_vals = Vec::new();
        self.collect_param_values(idx, b"line", 0, &mut line_vals);
        if line_vals.len() != 4 {
            return None;
        }
        s.line = [(line_vals[0], line_vals[1]), (line_vals[2], line_vals[3])];
        if self.param_flag(idx, b"circ") {
            s.flags |= LEGION_CIRCLE;
            s.circle_radius =
                distance_2d(s.line[0].0, s.line[0].1, s.line[1].0, s.line[1].1) as i16;
        }
        let mut center = indexed_point(b"cent", 0);
        let mut facing = indexed(b"faci", 0).map(|f| f as u16);
        s.count = indexed(b"coun", 0)?;
        if s.count as u32 > 6 {
            return None;
        }
        for k in 0..s.count as usize {
            let g = &mut s.groups[k];
            let grfa = indexed(b"grfa", k).map(|f| f as u16);
            let faci = match facing {
                Some(f) => {
                    g.facing_delta = f.wrapping_sub(grfa.unwrap_or(f));
                    f
                }
                None => grfa.unwrap_or(0),
            };
            facing = Some(faci);
            g.formation = indexed(b"grfo", k).unwrap_or(1);
            match indexed_point(b"grce", k) {
                Some(p) => {
                    let c = *center.get_or_insert(p);
                    let dx = p.0.wrapping_sub(c.0);
                    let dy = p.1.wrapping_sub(c.1);
                    let (cos, sin) = legion_trig(i32::from(faci));
                    g.offset = (
                        cos.wrapping_mul(dx).wrapping_add(sin.wrapping_mul(dy)) >> 14,
                        cos.wrapping_mul(dy).wrapping_sub(sin.wrapping_mul(dx)) >> 14,
                    );
                }
                None if s.count != 1 => break,
                None => {}
            }
            g.guard = indexed(b"grgd", k).unwrap_or(-1);
            if g.guard != -1 && !(0..s.count).contains(&g.guard) {
                g.guard = -1;
            }
            let Some(id) = indexed(b"grun", k) else {
                break;
            };
            g.action = self.find_by_id(id as u16).map_or(-1, |j| j as i16);
            if g.action == -1 {
                break;
            }
        }
        Some(s)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_legi(
        &mut self,
        idx: usize,
        tick: i32,
        data: &M3Data,
        rng: &mut M3Rng,
        objects: &mut [M3Object],
        monsters: &mut [M3Monster],
        spatial_groups: &[SpatialGroup],
    ) -> u32 {
        const MAX_UNITS: usize = 0x3c;
        let first = (self.actions[idx].record.flags & FLAG_FIRST_TRIGGER) != 0;
        let stored = match &self.actions[idx].extra {
            ActionExtra::Legion(Some(s)) if !first => Some(**s),
            _ => None,
        };
        let mut s = match stored {
            Some(s) => s,
            None => match self.legion_initial(idx) {
                Some(s) => s,
                None => return 0,
            },
        };
        let count = s.count as usize;
        let mut units: Vec<usize> = Vec::new();
        let (mut strength, mut vitality) = (0i32, 0i32);
        #[allow(clippy::needless_range_loop)]
        for k in 0..count {
            let action = s.groups[k].action;
            if action < 0 {
                return 0;
            }
            let room = MAX_UNITS.saturating_sub(units.len());
            let mut subj_ids = Vec::new();
            self.collect_param_values(action as usize, b"subj", 0, &mut subj_ids);
            let mut found = self.resolve_alive_monsters(&subj_ids, monsters);
            found.truncate(room);
            let (mut sx, mut sy) = (0i32, 0i32);
            for &mi in &found {
                let m = &monsters[mi];
                let o = &objects[m.object_index];
                if let Some(def) = data.monster_defs.get(&m.monster_tag) {
                    strength = strength.wrapping_add(i32::from(def.i16_at(0x1f2)));
                }
                vitality = vitality.wrapping_add(i32::from(o.vitality));
                sx = sx.wrapping_add(o.x);
                sy = sy.wrapping_add(o.y);
            }
            let g = &mut s.groups[k];
            g.first = units.len() as i32;
            g.units = found.len() as i16;
            g.center = if found.is_empty() {
                (0, 0)
            } else {
                (sx / found.len() as i32, sy / found.len() as i32)
            };
            units.extend(found);
        }

        if (s.flags & LEGION_INITIALISED) != 0 {
            if (s.vide >> 8).wrapping_add(vitality) < s.vitality {
                s.flags |= LEGION_CASUALTIES;
                s.vitality = vitality;
            } else {
                s.flags &= !LEGION_CASUALTIES;
            }
            if units.is_empty() {
                return 4;
            }
        } else {
            s.vitality = vitality;
            if units.is_empty() {
                return 4;
            }
            s.facing = arctangent(
                s.line[0].0.wrapping_sub(s.line[1].0),
                s.line[0].1.wrapping_sub(s.line[1].1),
            );
            s.point = s.line[0];
        }
        s.strength = strength;
        let rep = units[0];
        let mut nearest: Option<SpatialSupergroup> = None;
        let mut nearest_d = 0i32;
        let mut enemy: Option<SpatialSupergroup> = None;
        let mut enemy_d = i32::MAX;
        for sg in spatial_groups {
            let Some(g) = sg.seeded else {
                continue;
            };
            let Some(&other_mi) = sg.members.first() else {
                continue;
            };
            if !are_hostile(data, monsters, rep, other_mi) || g.strength == 0 {
                continue;
            }
            let vx = g.center.0.wrapping_sub(s.point.0);
            let vy = g.center.1.wrapping_sub(s.point.1);
            let mut d = distance_2d(g.center.0, g.center.1, s.point.0, s.point.1);
            if i32::from(g.velocity.0)
                .wrapping_mul(vx)
                .wrapping_add(i32::from(g.velocity.1).wrapping_mul(vy))
                < 0
            {
                d = d.wrapping_mul(2);
            }
            if d >= s.vira {
                continue;
            }
            let by_range = d.wrapping_sub(i32::from(g.range));
            if nearest.is_none() || by_range < nearest_d {
                nearest = Some(g);
                nearest_d = by_range;
            }
            let by_radius = d.wrapping_sub(i32::from(g.radius));
            let better = match enemy {
                None => true,
                Some(e) => {
                    by_radius < enemy_d
                        || (g.strength > e.strength && by_radius.wrapping_sub(enemy_d) < s.podt)
                }
            };
            if better {
                enemy = Some(g);
                enemy_d = by_radius;
            }
        }

        let mut flags = s.flags & !LEGION_FALL_BACK;
        let (point, facing) = match (nearest, enemy) {
            (Some(n), Some(e)) => {
                if (s.flags & LEGION_CIRCLE) != 0 {
                    let a = arctangent(
                        e.center.0.wrapping_sub(s.line[0].0),
                        e.center.1.wrapping_sub(s.line[0].1),
                    );
                    let (cos, sin) = legion_trig(i32::from(a));
                    let r = i32::from(s.circle_radius);
                    (
                        (
                            (cos.wrapping_mul(r) >> 14).wrapping_add(s.line[0].0),
                            (sin.wrapping_mul(r) >> 14).wrapping_add(s.line[0].1),
                        ),
                        a,
                    )
                } else {
                    let range = i32::from(n.range);
                    let (raw, clamped) =
                        closest_point_on_line_segment(n.center, s.line[0], s.line[1]);
                    let at = if distance_2d(n.center.0, n.center.1, clamped.0, clamped.1) >= range {
                        clamped
                    } else {
                        let bx = s.line[0].0.wrapping_sub(raw.0);
                        let by = s.line[0].1.wrapping_sub(raw.1);
                        let len = crate::physics::isqrt(
                            bx.wrapping_mul(bx).wrapping_add(by.wrapping_mul(by)),
                        );
                        let rx = raw.0.wrapping_sub(n.center.0);
                        let ry = raw.1.wrapping_sub(n.center.1);
                        let out =
                            crate::physics::isqrt(range.wrapping_mul(range).wrapping_sub(
                                rx.wrapping_mul(rx).wrapping_add(ry.wrapping_mul(ry)),
                            ));
                        if len > out && len != 0 {
                            (
                                (bx.wrapping_mul(out) / len).wrapping_add(raw.0),
                                (by.wrapping_mul(out) / len).wrapping_add(raw.1),
                            )
                        } else {
                            flags |= LEGION_FALL_BACK;
                            s.line[0]
                        }
                    };
                    (
                        at,
                        arctangent(n.center.0.wrapping_sub(at.0), n.center.1.wrapping_sub(at.1)),
                    )
                }
            }
            _ => (
                s.line[1],
                arctangent(
                    s.line[1].0.wrapping_sub(s.line[0].0),
                    s.line[1].1.wrapping_sub(s.line[0].1),
                ),
            ),
        };

        let in_range = if s.state == 1 { s.atra[1] } else { s.atra[0] };
        flags &= !LEGION_IN_RANGE;
        if enemy_d < in_range {
            flags |= LEGION_IN_RANGE;
        }
        s.flags = flags;

        let fwd_dot = point
            .0
            .wrapping_sub(s.point.0)
            .wrapping_mul(s.line[1].0.wrapping_sub(s.point.0))
            .wrapping_add(
                point
                    .1
                    .wrapping_sub(s.point.1)
                    .wrapping_mul(s.line[1].1.wrapping_sub(s.point.1)),
            );
        if s.state == 0 || fwd_dot > 0 {
            s.point = point;
            s.facing = facing;
        }

        if (s.flags & LEGION_FALL_BACK) != 0 && self.param_flag(idx, b"fall") {
            for id in self.param_ids(idx, b"fall") {
                if let Some(target) = self.find_by_id(id) {
                    self.activate_action(target, tick, rng);
                }
            }
            s.flags |= LEGION_INITIALISED;
            self.actions[idx].extra = ActionExtra::Legion(Some(Box::new(s)));
            return 4;
        }

        let mut changed = false;
        if s.state == 0 {
            let stronger = enemy.is_some_and(|e| {
                (s.flags & LEGION_IN_RANGE) != 0
                    && (s.strength << 16).wrapping_div(i32::from(e.strength)) > s.pora
            });
            if (s.flags & (LEGION_CASUALTIES | LEGION_CALLED)) != 0
                || stronger
                || (s.flags & LEGION_FALL_BACK) != 0
            {
                for id in self.param_ids(idx, b"alli") {
                    if let Some(j) = self.find_by_id(id)
                        && self.actions[j].record.tag == TAG_LEGI
                        && let ActionExtra::Legion(Some(ref mut ally)) = self.actions[j].extra
                    {
                        ally.flags |= LEGION_CALLED;
                    }
                }
                for id in self.param_ids(idx, b"deat") {
                    if let Some(target) = self.find_by_id(id) {
                        self.deactivate_action(target, tick, rng);
                    }
                }
                for id in self.param_ids(idx, b"acat") {
                    if let Some(target) = self.find_by_id(id) {
                        self.activate_action(target, tick, rng);
                    }
                }
                s.state = 1;
                changed = true;
            }
        } else if s.state == 1 && (s.flags & LEGION_IN_RANGE) == 0 {
            for id in self.param_ids(idx, b"demo") {
                if let Some(target) = self.find_by_id(id) {
                    self.deactivate_action(target, tick, rng);
                }
            }
            for id in self.param_ids(idx, b"acmo") {
                if let Some(target) = self.find_by_id(id) {
                    self.activate_action(target, tick, rng);
                }
            }
            s.state = 0;
            changed = true;
        }

        let (cos, sin) = legion_trig(-i32::from(s.facing));
        for k in 0..count {
            let g = s.groups[k];
            if g.units <= 0 {
                continue;
            }
            let group_facing = s.facing.wrapping_add(g.facing_delta);
            let mut target = (
                (g.offset
                    .0
                    .wrapping_mul(cos)
                    .wrapping_add(g.offset.1.wrapping_mul(sin))
                    >> 14)
                    .wrapping_add(s.point.0),
                (g.offset
                    .1
                    .wrapping_mul(cos)
                    .wrapping_sub(g.offset.0.wrapping_mul(sin))
                    >> 14)
                    .wrapping_add(s.point.1),
            );
            let mut attack = s.state == 1;
            if attack && g.guard != -1 && (0..6).contains(&g.guard) {
                let h = s.groups[g.guard as usize];
                if h.units >= 1 {
                    target = (
                        h.center.0.wrapping_add(target.0).wrapping_sub(h.target.0),
                        h.center.1.wrapping_add(target.1).wrapping_sub(h.target.1),
                    );
                    let near = if g.mode == 1 { 0x1800 } else { 0x1000 };
                    attack = spatial_groups.iter().any(|o| {
                        o.members
                            .first()
                            .is_some_and(|&other_mi| are_hostile(data, monsters, rep, other_mi))
                            && distance_2d(o.center.0, o.center.1, target.0, target.1)
                                .wrapping_sub(i32::from(o.radius))
                                < near
                    });
                }
            }
            let keep = (s.flags & LEGION_INITIALISED) != 0
                && i32::from(group_facing.wrapping_sub(g.facing) as i16).abs() < 0x1556
                && distance_2d(target.0, target.1, g.target.0, g.target.1) <= 0x400;
            let (order_target, order_facing) = if keep {
                (g.target, g.facing)
            } else {
                (target, group_facing)
            };
            let list = &units[g.first as usize..g.first as usize + g.units as usize];
            if attack {
                self.pending_attacks.push(PendingAttack {
                    subjects: list.to_vec(),
                    options: AttackOptions {
                        flags: 0,
                        center: s.point,
                        radius: s.atra[1],
                    },
                });
            } else if !keep || g.mode == 1 || changed {
                crate::formations::execute_movement_command(
                    data,
                    objects,
                    monsters,
                    list,
                    &[order_target],
                    0x18,
                    g.formation as i16,
                    order_facing,
                    Some(idx),
                );
            }
            let g = &mut s.groups[k];
            g.target = order_target;
            g.facing = order_facing;
            g.mode = i16::from(attack);
        }
        s.flags = (s.flags & !LEGION_CALLED) | LEGION_INITIALISED;
        self.actions[idx].extra = ActionExtra::Legion(Some(Box::new(s)));
        0
    }

    pub(super) fn execute_attack_or_melee(
        &mut self,
        idx: usize,
        data: &M3Data,
        rng: &mut M3Rng,
        objects: &mut [M3Object],
        monsters: &mut [M3Monster],
    ) -> u32 {
        let mut subj_ids = Vec::new();
        self.collect_param_values(idx, b"subj", 0, &mut subj_ids);
        let mut subjects = self.resolve_alive_monsters(&subj_ids, monsters);
        if !self.param_flag(idx, b"chrm") {
            subjects.retain(|&mi| (monsters[mi].flags & MONS_FLAG_USER_CONTROLLED) == 0);
        }
        if subjects.is_empty() {
            return 4;
        }

        if self.param_flag(idx, b"_all") {
            self.pending_attacks.push(PendingAttack {
                subjects,
                options: AttackOptions::UNBOUNDED,
            });
            return 2;
        }

        if let Some(wayp_vals) = self.find_first_param_values(idx, b"wayp", Some(TYPE_POINT), 0) {
            let wp_count = wayp_vals.len() / 2;
            if wp_count == 0 {
                return 0;
            }
            let special = self.param_flag(idx, b"spec");
            let dore = self.param_flag(idx, b"dore");
            let k = (i32::from(rng.draw(SITE_ATTA_WAYP)) % (wp_count as i32)) as usize;
            let x = wayp_vals[k * 2];
            let y = wayp_vals[k * 2 + 1];
            let z = crate::physics::get_mesh_height(
                &data.mesh.mesh,
                x,
                y,
                crate::physics::MeshHeightMode::Surface,
            );
            for &si in &subjects {
                monsters[si].map_action_index = Some(idx);
                if dore && (monsters[si].flags & 0x18) != 0 {
                    continue;
                }
                if (monsters[si].flags2 & 0x8000) != 0 {
                    continue;
                }
                let cur_fl = monsters[si].flags;
                if (cur_fl & 0x11) == 0x11
                    && (monsters[si]
                        .attack_target_pos
                        .is_some_and(|p| p[0] == x && p[1] == y)
                        || (cur_fl & 0x4) != 0)
                    && ((cur_fl & 0x0080_0000) != 0) == special
                    && (cur_fl & 0x200) == 0
                {
                    continue;
                }
                let oi = monsters[si].object_index;
                objects[oi].flags &= !0x0080_0000;
                monsters[si].target = None;
                monsters[si].attack_target_pos = Some([x, y, z]);
                monsters[si].guard_pos = None;
                monsters[si].special_requested = special;
                let cleared = cur_fl & 0x7f06_bf77;
                monsters[si].flags = if special {
                    cleared | 0x0080_8037
                } else {
                    cleared | 0x8037
                };
                monsters[si].flags2 &= 0xfffc_f9ff;
                monsters[si].waypoint_count = 0;
            }
            return 2;
        }

        let mut obje_ids = Vec::new();
        self.collect_param_values(idx, b"obje", 0, &mut obje_ids);
        let mut objectives = self.resolve_alive_monsters(&obje_ids, monsters);

        let mut poly_vals = Vec::new();
        self.collect_param_values(idx, b"poly", 0, &mut poly_vals);
        if poly_vals.len() >= 4 {
            let poly: Vec<(i32, i32)> = poly_vals
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[x, y]| (x, y))
                .collect();
            let closed = self.param_flag(idx, b"clpo");
            let repo = self.param_flag(idx, b"repo");
            objectives.retain(|&ti| {
                let o = &objects[monsters[ti].object_index];
                (monsters[ti].flags2 & 0x4) == 0
                    && point_in_polygon((o.x, o.y), &poly, closed) != repo
            });
            if objectives.is_empty() {
                return 0;
            }
        }

        if objectives.is_empty() {
            return 0;
        }

        let mut cmd_flags = 0u16;
        if self.param_flag(idx, b"dore") {
            cmd_flags |= 0x10;
        }
        if self.param_flag(idx, b"near") {
            cmd_flags |= 0x08;
        } else if self.param_flag(idx, b"spec") {
            cmd_flags |= 0x02;
        }

        let mut sx = 0i64;
        let mut sy = 0i64;
        for &si in &subjects {
            let o = &objects[monsters[si].object_index];
            sx += i64::from(o.x);
            sy += i64::from(o.y);
        }
        let n = subjects.len() as i64;
        let cx = (sx / n) as i32;
        let cy = (sy / n) as i32;

        if (cmd_flags & 0x08) != 0 {
            let mut best_target: Option<(i32, usize)> = None;
            for &ti in &objectives {
                let to = &objects[monsters[ti].object_index];
                let dx = to.x.wrapping_sub(cx);
                let dy = to.y.wrapping_sub(cy);
                if dx >= 0x7800 || dy >= 0x7800 {
                    continue;
                }
                let dsq = dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy));
                if best_target.is_none_or(|(bd, _)| dsq < bd) {
                    best_target = Some((dsq, ti));
                }
            }
            if let Some((_, ti)) = best_target {
                for &si in &subjects {
                    if (cmd_flags & 0x10) != 0 && (monsters[si].flags & 0x18) != 0 {
                        continue;
                    }
                    assign_attack_target(objects, monsters, si, cmd_flags, ti);
                }
            }
            return 2;
        }

        let mut sorted_objectives: Vec<(i32, usize)> = objectives
            .iter()
            .copied()
            .map(|ti| {
                let to = &objects[monsters[ti].object_index];
                let dx = to.x.wrapping_sub(cx);
                let dy = to.y.wrapping_sub(cy);
                let neg_dsq = dx
                    .wrapping_mul(dx)
                    .wrapping_add(dy.wrapping_mul(dy))
                    .wrapping_neg();
                (neg_dsq, ti)
            })
            .collect();
        engine_heapsort(&mut sorted_objectives, |a, b| b.0.wrapping_sub(a.0));

        let mut used = vec![false; subjects.len()];
        let mut remaining = subjects.len();
        if (cmd_flags & 0x10) != 0 {
            for (i, &si) in subjects.iter().enumerate() {
                if (monsters[si].flags & 0x18) != 0 {
                    used[i] = true;
                    remaining -= 1;
                }
            }
        }

        while remaining > 0 {
            let prev_remaining = remaining;
            for &(_, ti) in &sorted_objectives {
                if remaining == 0 {
                    break;
                }
                let to = &objects[monsters[ti].object_index];
                let mut best_subj: Option<(i32, usize)> = None;
                for (i, &si) in subjects.iter().enumerate() {
                    if used[i] {
                        continue;
                    }
                    let so = &objects[monsters[si].object_index];
                    let dx = to.x.wrapping_sub(so.x);
                    let dy = to.y.wrapping_sub(so.y);
                    let dsq = dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy));
                    if best_subj.is_none_or(|(bd, _)| dsq < bd) {
                        best_subj = Some((dsq, i));
                    }
                }
                if let Some((_, idx_s)) = best_subj {
                    assign_attack_target(objects, monsters, subjects[idx_s], cmd_flags, ti);
                    used[idx_s] = true;
                    remaining -= 1;
                }
            }
            if remaining == prev_remaining {
                break;
            }
        }

        2
    }

    pub(super) fn execute_mele(
        &mut self,
        idx: usize,
        data: &M3Data,
        objects: &mut [M3Object],
        monsters: &mut [M3Monster],
        groups: &[SpatialGroup],
    ) -> u32 {
        let mut state = match self.actions[idx].extra {
            ActionExtra::Melee(Some(s)) => s,
            _ => MeleeState {
                last: 0,
                formation: self.param_first(idx, b"form").unwrap_or(0) as i16,
                dither: self.param_first(idx, b"dith").unwrap_or(0x600),
            },
        };

        let mut subj_ids = Vec::new();
        self.collect_param_values(idx, b"subj", 0, &mut subj_ids);
        let mut subjects = self.resolve_alive_monsters(&subj_ids, monsters);
        if subjects.len() > 0x190 {
            subjects.truncate(0x190);
        }
        if subjects.is_empty() {
            return 4;
        }

        let mut obje_ids = Vec::new();
        self.collect_param_values(idx, b"obje", 0, &mut obje_ids);
        let mut objectives = self.resolve_alive_monsters(&obje_ids, monsters);
        if objectives.len() > 0x190 {
            objectives.truncate(0x190);
        }

        let team = monsters[subjects[0]].team;
        let (mut sx, mut sy) = (0i64, 0i64);
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for &mi in &subjects {
            let o = &objects[monsters[mi].object_index];
            sx += i64::from(o.x);
            sy += i64::from(o.y);
            min_x = min_x.min(o.x);
            min_y = min_y.min(o.y);
            max_x = max_x.max(o.x);
            max_y = max_y.max(o.y);
        }
        let n = subjects.len() as i64;
        let cx = (sx / n) as i32;
        let cy = (sy / n) as i32;
        let raw_r = (max_x - cx).max(cx - min_x).max(cy - min_y).max(max_y - cy) as i16;
        let radius = i32::from(raw_r.max(0x200));

        let supergroups: Vec<&SpatialSupergroup> =
            groups.iter().filter_map(|g| g.seeded.as_ref()).collect();

        let mut best: Option<(usize, i32)> = None;
        for (g, sg) in supergroups.iter().enumerate() {
            if sg.team == team || sg.team == 2 || team == 2 {
                continue;
            }
            let dx = cx.wrapping_sub(sg.center.0).wrapping_abs();
            let dy = cy.wrapping_sub(sg.center.1).wrapping_abs();
            let long = if dx > dy {
                dx + (dy >> 1)
            } else {
                dy + (dx >> 1)
            };
            let d = long - i32::from(sg.radius);
            if let Some((b, best_d)) = best
                && d >= best_d
                && (state.last == 1
                    || sg.strength <= supergroups[b].strength
                    || d - state.dither >= best_d)
            {
                continue;
            }
            if !objectives.is_empty() {
                let listed = groups
                    .iter()
                    .filter(|f| f.supergroup == Some(g) && !f.members.is_empty())
                    .any(|f| f.members.iter().any(|m| objectives.contains(m)));
                if !listed {
                    continue;
                }
            }
            best = Some((g, d));
        }

        state.last = match best {
            None => -1,
            Some((_, d)) if d.wrapping_sub(radius) < 0 => {
                self.pending_attacks.push(PendingAttack {
                    subjects,
                    options: AttackOptions::UNBOUNDED,
                });
                1
            }
            Some((g, _)) => {
                let count = subjects.len().min(0x7e);
                crate::formations::execute_movement_command(
                    data,
                    objects,
                    monsters,
                    &subjects[..count],
                    &[supergroups[g].center],
                    0x8,
                    state.formation,
                    0,
                    Some(idx),
                );
                0
            }
        };

        self.actions[idx].extra = ActionExtra::Melee(Some(state));
        0
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_surr(
        &mut self,
        idx: usize,
        tick: i32,
        data: &M3Data,
        rng: &mut M3Rng,
        objects: &mut [M3Object],
        monsters: &mut [M3Monster],
        groups: &[SpatialGroup],
    ) -> u32 {
        let mut state = match self.actions[idx].extra {
            ActionExtra::Surround(Some(s)) => s,
            _ => SurroundState {
                mode: 0,
                initial_count: -1,
                loss_threshold: self.param_first(idx, b"loss").unwrap_or(-1),
                timer: self.param_first(idx, b"time").unwrap_or(-1),
            },
        };

        let mut subj_ids = Vec::new();
        self.collect_param_values(idx, b"subj", 0, &mut subj_ids);
        let mut subjects = self.resolve_alive_monsters(&subj_ids, monsters);
        if subjects.len() > 0x12c {
            subjects.truncate(0x12c);
        }
        let n = subjects.len() as i32;

        if state.initial_count == -1 {
            state.initial_count = n as i16;
        }

        let mut new_mode: Option<u16> = None;
        if state.loss_threshold != -1 && i32::from(state.initial_count) - n >= state.loss_threshold
        {
            new_mode = Some(1);
        }
        let prev_timer = state.timer;
        state.timer = state.timer.wrapping_sub(1);
        if prev_timer == 0 {
            new_mode = Some(1);
        }

        if let Some(nm) = new_mode
            && nm != state.mode
        {
            if nm == 1 {
                let mut acat_ids = Vec::new();
                self.collect_param_values(idx, b"acat", 0, &mut acat_ids);
                for id in acat_ids {
                    if let Some(target_idx) = self.find_by_id(id as u16) {
                        self.activate_action(target_idx, tick, rng);
                    }
                }
            }
            state.mode = nm;
        }

        let result = if n <= 0 {
            4
        } else {
            match state.mode {
                0 => {
                    let team = monsters[subjects[0]].team;
                    let positions: Vec<(i32, i32)> = subjects
                        .iter()
                        .map(|&mi| {
                            let o = &objects[monsters[mi].object_index];
                            (o.x, o.y)
                        })
                        .collect();
                    let trig = trig_tables();

                    for (p, &mi) in subjects.iter().enumerate() {
                        let (px, py) = positions[p];
                        let mut best_g: Option<(usize, i32)> = None;
                        for (gi, g) in groups.iter().enumerate() {
                            if g.team == team || g.team == 2 || team == 2 {
                                continue;
                            }
                            let dist = distance_2d(px, py, g.center.0, g.center.1);
                            let reach = i32::from(g.radius) + i32::from(g.orbit_offset);
                            let score = dist - reach;
                            if best_g.is_none_or(|(_, bs)| score < bs) {
                                best_g = Some((gi, score));
                            }
                        }
                        let Some((gi, _)) = best_g else {
                            continue;
                        };
                        let target_x = groups[gi].center.0;
                        let target_y = groups[gi].center.1;
                        let orbit_r =
                            i32::from(groups[gi].radius) + i32::from(groups[gi].orbit_offset);

                        let (mut rep_x, mut rep_y, mut rep_count) = (0i32, 0i32, 0i32);
                        for &(qx, qy) in &positions {
                            let dx = px.wrapping_sub(qx);
                            let dy = py.wrapping_sub(qy);
                            let d = crate::physics::isqrt(
                                dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy)),
                            );
                            if d != 0 {
                                rep_x = rep_x.wrapping_add((dx << 14).wrapping_div(d));
                                rep_y = rep_y.wrapping_add((dy << 14).wrapping_div(d));
                                rep_count += 1;
                            }
                        }
                        if rep_count == 0 {
                            continue;
                        }
                        let rep_angle = arctangent(rep_x, rep_y);
                        let to_me_angle =
                            arctangent(px.wrapping_sub(target_x), py.wrapping_sub(target_y));
                        let delta = crate::monsters::angle_delta(to_me_angle, rep_angle)
                            .clamp(-0x2aaa, 0x2aaa);
                        let dest_angle =
                            (i32::from(to_me_angle).wrapping_add(delta) & 0xffff) as u16;
                        let tidx = ((usize::from(dest_angle).wrapping_add(0x20)) & 0xffff) >> 6;
                        let dest_x = target_x.wrapping_add(
                            (i32::from(trig.cosine[tidx]).wrapping_mul(orbit_r)) >> 14,
                        );
                        let dest_y = target_y
                            .wrapping_add((i32::from(trig.sine[tidx]).wrapping_mul(orbit_r)) >> 14);
                        crate::formations::execute_movement_command(
                            data,
                            objects,
                            monsters,
                            &[mi],
                            &[(dest_x, dest_y)],
                            0,
                            0,
                            0,
                            Some(idx),
                        );
                    }
                    0
                }
                1 => {
                    if !self.param_flag(idx, b"chrm") {
                        subjects
                            .retain(|&mi| (monsters[mi].flags & MONS_FLAG_USER_CONTROLLED) == 0);
                    }
                    if !subjects.is_empty() {
                        self.pending_attacks.push(PendingAttack {
                            subjects,
                            options: AttackOptions::UNBOUNDED,
                        });
                    }
                    0
                }
                _ => 0,
            }
        };

        self.actions[idx].extra = ActionExtra::Surround(Some(state));
        result
    }
}

#[derive(Debug, Clone)]
pub(super) struct SpatialGroup {
    pub(super) team: i16,
    pub(super) monster_tag: FourCC,
    pub(super) center: (i32, i32),
    pub(super) radius: i16,
    pub(super) facing: u16,
    pub(super) range: i16,
    pub(super) strength: i16,
    pub(super) orbit_offset: i16,
    pub(super) supergroup: Option<usize>,
    pub(super) seeded: Option<SpatialSupergroup>,
    pub(super) members: Vec<usize>,
}

pub(super) fn engine_heapsort<T>(slice: &mut [T], mut cmp: impl FnMut(&T, &T) -> i32) {
    let mut n = slice.len();
    if n < 2 {
        return;
    }
    let mut l = (n >> 1) + 1;
    loop {
        if l > 1 {
            l -= 1;
        } else {
            slice.swap(0, n - 1);
            n -= 1;
            if n == 1 {
                return;
            }
        }
        let mut i = l;
        let mut j = i * 2;
        while j <= n {
            if j < n && cmp(&slice[j - 1], &slice[j]) < 0 {
                j += 1;
            }
            if cmp(&slice[i - 1], &slice[j - 1]) >= 0 {
                break;
            }
            slice.swap(i - 1, j - 1);
            i = j;
            j = i * 2;
        }
    }
}

pub(super) fn assign_attack_target(
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    cmd_flags: u16,
    target_mi: usize,
) {
    if (monsters[mi].flags2 & 0x8000) != 0 {
        return;
    }
    if (cmd_flags & 0x4) != 0
        && (monsters[mi].flags & MONS_FLAG_HAS_TARGET) != 0
        && (monsters[mi].flags & 0x2000_0000) != 0
    {
        return;
    }
    let oi = monsters[mi].object_index;
    objects[oi].flags &= !0x0080_0000;
    let mut fl = monsters[mi].flags & 0x7f07_bf6f;
    monsters[mi].flags2 &= 0xfffc_f9ff;
    if (fl & MONS_FLAG_HAS_TARGET) == 0 || monsters[mi].target != Some(target_mi) {
        fl = (fl | 0x8020) & 0xdffe_feff;
    }
    fl |= 0x0f;
    if (cmd_flags & 0x1) != 0 {
        fl |= 0x0020_0000;
    }
    if (cmd_flags & 0x2) != 0 {
        fl |= 0x0080_0000;
    } else {
        fl &= !0x0080_0000;
    }
    monsters[mi].flags = fl;
    monsters[mi].special_requested = (cmd_flags & 0x2) != 0;
    monsters[mi].target = Some(target_mi);
    monsters[mi].attack_target_pos = None;
    monsters[mi].waypoint_count = 0;
}

pub(super) fn assign_melee_targets(
    data: &M3Data,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    batches: &[PendingAttack],
    groups: &[SpatialGroup],
) {
    let mut assigned_strength = vec![0i16; groups.len()];
    let mut group_ratio = vec![0i32; groups.len()];
    let mut group_attackers: Vec<Vec<usize>> = vec![Vec::new(); groups.len()];

    for batch in batches.iter().rev() {
        let opts = batch.options;
        for &si in &batch.subjects {
            let subj_def = data.monster_defs.get(&monsters[si].monster_tag);
            if subj_def.is_some_and(|sd| sd.monster_class() == 0)
                && (monsters[si].flags & 0x101) == 0x101
            {
                continue;
            }
            let my_team = monsters[si].team;
            let so = &objects[monsters[si].object_index];
            let mut best_group: Option<(i32, usize)> = None;
            for (gi, fg) in groups.iter().enumerate() {
                if fg.members.is_empty() || fg.team == my_team || fg.team == 2 || my_team == 2 {
                    continue;
                }
                if (opts.flags & 1) == 0 {
                    let center_dist =
                        distance_2d(opts.center.0, opts.center.1, fg.center.0, fg.center.1)
                            - i32::from(fg.radius);
                    if center_dist > opts.radius {
                        continue;
                    }
                }
                let dist = distance_2d(so.x, so.y, fg.center.0, fg.center.1) - i32::from(fg.radius);
                let dist_score = (0x2800 - dist).max(0);
                let ratio_score = (0x18000i32.wrapping_sub(group_ratio[gi])) >> 4;
                let score = dist_score.wrapping_add(ratio_score);
                if best_group.is_none_or(|(bs, _)| score > bs) {
                    best_group = Some((score, gi));
                }
            }
            if let Some((_, gi)) = best_group {
                let add_str = subj_def.map_or(0, |sd| sd.u16_at(0x1f2) as i16);
                assigned_strength[gi] = assigned_strength[gi].wrapping_add(add_str);
                let gstr = i32::from(groups[gi].strength);
                group_ratio[gi] = if gstr != 0 {
                    (i32::from(assigned_strength[gi]) << 16) / gstr
                } else {
                    i32::MAX
                };
                group_attackers[gi].push(si);
            }
        }
    }

    for (gi, attackers) in group_attackers.iter().enumerate() {
        if attackers.is_empty() {
            continue;
        }
        let candidates = &groups[gi].members;
        for &si in attackers {
            let so = &objects[monsters[si].object_index];
            let subj_def = data.monster_defs.get(&monsters[si].monster_tag);
            let mut best_target: Option<(i32, usize)> = None;
            for &ti in candidates {
                if !monsters[ti].alive || monsters[ti].identifier == 0 {
                    continue;
                }
                let to = &objects[monsters[ti].object_index];
                let dist = distance_2d(so.x, so.y, to.x, to.y);
                let cand_def = data.monster_defs.get(&monsters[ti].monster_tag);
                let match_bonus = match (subj_def, cand_def) {
                    (Some(sd), Some(cd)) => {
                        let flag_bonus = if (sd.flags & 0x40) != 0 && (cd.flags & 0x80) != 0 {
                            0x400
                        } else {
                            0
                        };
                        let cost_diff = i32::from(sd.i16_at(0x7e)) - i32::from(cd.i16_at(0x7e));
                        flag_bonus + (cost_diff << 7)
                    }
                    _ => 0,
                };
                let score = match_bonus + (0x2800 - dist).max(0);
                if best_target.is_none_or(|(bs, _)| score > bs) {
                    best_target = Some((score, ti));
                }
            }
            if let Some((_, ti)) = best_target {
                assign_attack_target(objects, monsters, si, 0x4, ti);
            }
        }
    }
}

pub(super) fn legion_trig(a: i32) -> (i32, i32) {
    let t = mandrake_math::engine::trig_tables();
    let k = ((a + 0x20) >> 6) as usize & 0x3ff;
    (i32::from(t.cosine[k]), i32::from(t.sine[k]))
}

pub(super) fn closest_point_on_line_segment(
    p: (i32, i32),
    a: (i32, i32),
    b: (i32, i32),
) -> ((i32, i32), (i32, i32)) {
    let dx = b.0.wrapping_sub(a.0);
    let dy = b.1.wrapping_sub(a.1);
    let k = dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy)) >> 9;
    if k == 0 {
        return (b, b);
    }
    let t =
        p.0.wrapping_sub(a.0)
            .wrapping_mul(dx)
            .wrapping_add(p.1.wrapping_sub(a.1).wrapping_mul(dy))
            .wrapping_div(k);
    let raw = (
        (dx.wrapping_mul(t) >> 9).wrapping_add(a.0),
        (dy.wrapping_mul(t) >> 9).wrapping_add(a.1),
    );
    let clamped = if t < 0 {
        a
    } else if t <= 0x200 {
        raw
    } else {
        b
    };
    (raw, clamped)
}

#[derive(Debug, Clone, Copy)]
pub(super) struct SpatialSupergroup {
    pub(super) team: i16,
    pub(super) center: (i32, i32),
    pub(super) radius: i16,
    pub(super) strength: i16,
    pub(super) members: i16,
    pub(super) range: i16,
    pub(super) velocity: (i16, i16),
}

pub(super) fn ntrp_segment_endpoints(
    wayp: &[i32],
    wp_count: usize,
    loop_path: bool,
    seg: usize,
) -> ((i32, i32), (i32, i32)) {
    let i0 = seg.saturating_sub(1).min(wp_count.saturating_sub(1));
    let p0 = (wayp[i0 * 2], wayp[i0 * 2 + 1]);
    let p1 = if seg >= wp_count {
        if loop_path { (wayp[0], wayp[1]) } else { p0 }
    } else {
        (wayp[seg * 2], wayp[seg * 2 + 1])
    };
    (p0, p1)
}

pub(super) fn ntrp_segment_count(
    wayp: &[i32],
    wp_count: usize,
    loop_path: bool,
    seg: usize,
    spac: i32,
) -> i32 {
    let (p0, p1) = ntrp_segment_endpoints(wayp, wp_count, loop_path, seg);
    let dist = distance_2d(p0.0, p0.1, p1.0, p1.1);
    if dist == 0 || spac == 0 {
        1
    } else {
        dist / spac
    }
}

pub(super) fn ntrp_segment_point(
    wayp: &[i32],
    wp_count: usize,
    loop_path: bool,
    seg: usize,
    iwi: i32,
    iwc: i32,
) -> (i32, i32) {
    let denom = if iwc == 0 { 1 } else { iwc };
    let t = i32::from(((iwi << 8) / denom) as i16);
    let (p0, p1) = ntrp_segment_endpoints(wayp, wp_count, loop_path, seg);
    (
        p0.0.wrapping_add((p1.0.wrapping_sub(p0.0).wrapping_mul(t)) >> 8),
        p0.1.wrapping_add((p1.1.wrapping_sub(p0.1).wrapping_mul(t)) >> 8),
    )
}

fn spatial_window(cell: i32, size: i32) -> i32 {
    let c = cell - 1;
    if c < 0 {
        0
    } else if c >= size - 2 {
        (size - 3).max(0)
    } else {
        c
    }
}

fn isqrt_distance2d_less_than(dx: i32, dy: i32, r: i32) -> bool {
    let less = r.wrapping_sub(1);
    if less as u32 > 0xffff {
        return r > 0x10000;
    }
    let d = dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy)) as u32;
    d <= r.wrapping_mul(less) as u32
}

fn spatial_members_touch(
    objects: &[M3Object],
    monsters: &[M3Monster],
    a: &SpatialGroup,
    b: &SpatialGroup,
) -> bool {
    a.members.iter().any(|&i| {
        let oa = &objects[monsters[i].object_index];
        b.members.iter().any(|&j| {
            let ob = &objects[monsters[j].object_index];
            let dx = oa.x.wrapping_sub(ob.x).wrapping_abs();
            let dy = oa.y.wrapping_sub(ob.y).wrapping_abs();
            let d = if dx > dy {
                dx.wrapping_add(dy >> 1)
            } else {
                dy.wrapping_add(dx >> 1)
            };
            d <= 0x2ff
        })
    })
}

pub(super) fn build_spatial_groups(
    data: &M3Data,
    objects: &[M3Object],
    monsters: &[M3Monster],
) -> Vec<SpatialGroup> {
    const MAX_SEARCHED: usize = 0x7e;
    const POOL_FIRST_LEVEL_MAX: i32 = 0x5ca0;
    const POOL_SIZE: i32 = 0x6000;
    const SUPERGROUP_RECORD: i32 = 0x28;
    const MAX_QUEUED: usize = 16;
    const SUPERGROUP_MARGIN: i32 = 0x800;

    let n = monsters.len();
    let mut grouped = vec![false; n];
    let mut groups = Vec::new();
    let mut pool = 0i32;
    let cw = i32::from(data.mesh.mesh.cell_width);
    let ch = i32::from(data.mesh.mesh.cell_height);

    let eligible = |i: usize| -> bool {
        let m = &monsters[i];
        if !m.alive || m.identifier == 0 || (m.flags & MONS_FLAG_INACTIVE) != 0 {
            return false;
        }
        if (m.flags2 & 0x10) != 0 {
            return false;
        }
        let o = &objects[m.object_index];
        (o.flags & OBJ_FLAG_INACTIVE) == 0 && (o.flags & 0x200) == 0
    };

    let mut by_cell: HashMap<(i32, i32), Vec<(u32, usize)>> = HashMap::new();
    for i in 0..n {
        if !eligible(i) {
            continue;
        }
        let o = &objects[monsters[i].object_index];
        by_cell
            .entry((o.x >> 9, o.y >> 9))
            .or_default()
            .push((o.cell_order, i));
    }
    for list in by_cell.values_mut() {
        list.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    }

    for i in 0..n {
        if grouped[i] || !eligible(i) {
            continue;
        }
        let m = &monsters[i];
        let Some(def) = data.monster_defs.get(&m.monster_tag) else {
            continue;
        };
        if def.u16_at(0x1b6) == 5 {
            continue;
        }
        if pool > POOL_FIRST_LEVEL_MAX {
            return groups;
        }
        grouped[i] = true;
        let mut members = vec![i];
        let mut k = 0;
        while k < members.len() && members.len() < MAX_SEARCHED {
            let mo = &objects[monsters[members[k]].object_index];
            let x0 = spatial_window(mo.x >> 9, cw);
            let y0 = spatial_window(mo.y >> 9, ch);
            for dy in 0..3 {
                for dx in 0..3 {
                    if let Some(cell_list) = by_cell.get(&(x0 + dx, y0 + dy)) {
                        for &(_, j) in cell_list {
                            if grouped[j] {
                                continue;
                            }
                            let om = &monsters[j];
                            if om.team != m.team || om.monster_tag != m.monster_tag {
                                continue;
                            }
                            grouped[j] = true;
                            members.push(j);
                        }
                    }
                }
            }
            k += 1;
        }
        pool += 0x40 + 2 * members.len() as i32;

        let count = members.len() as i32;
        let (mut sx, mut sy) = (0i32, 0i32);
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        let (mut cos_sum, mut sin_sum) = (0i32, 0i32);
        for &mi in &members {
            let oo = &objects[monsters[mi].object_index];
            min_x = min_x.min(oo.x);
            min_y = min_y.min(oo.y);
            max_x = max_x.max(oo.x);
            max_y = max_y.max(oo.y);
            sx = sx.wrapping_add(oo.x);
            sy = sy.wrapping_add(oo.y);
            let (c, s) = legion_trig(i32::from(oo.facing));
            cos_sum = cos_sum.wrapping_add(c);
            sin_sum = sin_sum.wrapping_add(s);
        }
        let (cx, cy) = (sx / count, sy / count);
        let radius = (max_x - cx).max(cx - min_x).max(cy - min_y).max(max_y - cy);
        let facing = arctangent(cos_sum, sin_sum);
        let strength = (members.len() as i16).wrapping_mul(def.i16_at(0x1f2));
        let orbit_offset = def.i16_at(0x1f4);
        groups.push(SpatialGroup {
            team: m.team,
            monster_tag: m.monster_tag,
            center: (cx, cy),
            radius: radius as i16,
            facing,
            range: orbit_offset,
            strength,
            orbit_offset,
            supergroup: None,
            seeded: None,
            members,
        });
    }

    let mut taken = vec![false; groups.len()];
    let mut records = 0usize;
    for seed in 0..groups.len() {
        if taken[seed] {
            continue;
        }
        if pool + SUPERGROUP_RECORD > POOL_SIZE {
            break;
        }
        let team = groups[seed].team;
        let tag = groups[seed].monster_tag;
        let mut rec = SpatialSupergroup {
            team,
            center: (0, 0),
            radius: 0,
            strength: 0,
            members: 0,
            range: 0,
            velocity: (0, 0),
        };
        taken[seed] = true;
        groups[seed].supergroup = Some(records);
        let mut queue = vec![seed];
        let (mut sx, mut sy) = (0i32, 0i32);
        let (mut vx_sum, mut vy_sum, mut v_count) = (0i32, 0i32, 0i32);
        let mut k = 0;
        while k < queue.len() {
            let g = queue[k];
            k += 1;
            let center = groups[g].center;
            let radius = i32::from(groups[g].radius);
            let s = i32::from(groups[g].strength);
            rec.strength = rec.strength.wrapping_add(groups[g].strength);
            sx = sx.wrapping_add(center.0.wrapping_mul(s));
            sy = sy.wrapping_add(center.1.wrapping_mul(s));
            for &mi in &groups[g].members {
                let oo = &objects[monsters[mi].object_index];
                vx_sum = vx_sum.wrapping_add(i32::from(oo.vx));
                vy_sum = vy_sum.wrapping_add(i32::from(oo.vy));
                v_count += 1;
            }
            for j in g + 1..groups.len() {
                if taken[j] || groups[j].team != team || groups[j].monster_tag == tag {
                    continue;
                }
                let near = isqrt_distance2d_less_than(
                    groups[j].center.0.wrapping_sub(center.0),
                    groups[j].center.1.wrapping_sub(center.1),
                    i32::from(groups[j].radius) + radius + SUPERGROUP_MARGIN,
                );
                if !near || !spatial_members_touch(objects, monsters, &groups[g], &groups[j]) {
                    continue;
                }
                taken[j] = true;
                groups[j].supergroup = Some(records);
                if queue.len() < MAX_QUEUED {
                    queue.push(j);
                }
            }
        }
        rec.members = v_count as i16;
        if v_count > 0 {
            rec.velocity = ((vx_sum / v_count) as i16, (vy_sum / v_count) as i16);
        }
        if rec.strength != 0 {
            let denom = i32::from(rec.strength);
            rec.center = (sx.wrapping_div(denom), sy.wrapping_div(denom));
            for &g in &queue {
                let ex = groups[g].center.0.wrapping_sub(rec.center.0);
                let ey = groups[g].center.1.wrapping_sub(rec.center.1);
                let d =
                    crate::physics::isqrt(ex.wrapping_mul(ex).wrapping_add(ey.wrapping_mul(ey)));
                let rng_r = d.wrapping_add(i32::from(groups[g].range));
                rec.range = rng_r.max(i32::from(rec.range)) as i16;
                let r = d.wrapping_add(i32::from(groups[g].radius));
                rec.radius = r.max(i32::from(rec.radius)) as i16;
            }
        }
        groups[seed].seeded = Some(rec);
        records += 1;
        pool += SUPERGROUP_RECORD;
    }

    groups
}
