use std::collections::HashMap;

use mandrake_common::FourCC;

use crate::data::M3Data;
use crate::monsters::{MONS_FLAG_INACTIVE, distance_2d};
use crate::physics::{OBJ_FLAG_INACTIVE, m3_arctangent as arctangent};
use crate::projectiles::M3Projectile;
use crate::rng::M3Rng;
use crate::setup::{M3Monster, M3Object};

use super::queries::issue_move_to;
use super::tactics::{SpatialGroup, SpatialSupergroup, assign_attack_target, legion_trig};
use super::*;

impl MapActionRuntime {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_lock(
        &mut self,
        idx: usize,
        tick: i32,
        data: &mut M3Data,
        rng: &mut M3Rng,
        objects: &mut Vec<M3Object>,
        monsters: &mut Vec<M3Monster>,
        projectiles: &mut Vec<M3Projectile>,
        explosions: &mut Vec<crate::combat::M3Explosion>,
        team_stats: &mut HashMap<i16, crate::combat::TeamCombatStats>,
        mesh_effects: &mut Vec<Option<crate::physics::M3MeshEffect>>,
        fire: &mut crate::fire::FireState,
        particle_clock: &mut Option<crate::setup::ParticleClockState>,
        mons_counters: &mut HashMap<FourCC, i16>,
        initializers: &mut [crate::setup::InitializerSlot],
        spatial_groups: &[SpatialGroup],
    ) -> u32 {
        let mut state = match &self.actions[idx].extra {
            ActionExtra::Lock(Some(s)) => s.clone(),
            _ => {
                let mut key_vals = Vec::new();
                self.collect_param_values_typed(idx, b"keys", TYPE_ACTIONS, 0, &mut key_vals);
                key_vals.truncate(8);
                if key_vals.is_empty() {
                    return 0;
                }
                let mut acti_vals = Vec::new();
                self.collect_param_values_typed(idx, b"acti", TYPE_ACTIONS, 0, &mut acti_vals);
                acti_vals.truncate(8);
                let mut deac_vals = Vec::new();
                self.collect_param_values_typed(idx, b"deac", TYPE_ACTIONS, 0, &mut deac_vals);
                deac_vals.truncate(8);
                if (!acti_vals.is_empty() || !deac_vals.is_empty())
                    && (acti_vals.len() != key_vals.len() || deac_vals.len() != key_vals.len())
                {
                    return 0;
                }
                let n = key_vals.len();
                LockState {
                    keys: key_vals.into_iter().map(|v| v as u16).collect(),
                    acti: acti_vals.into_iter().map(|v| v as u16).collect(),
                    deac: deac_vals.into_iter().map(|v| v as u16).collect(),
                    key_states: vec![false; n],
                    last_count: -1,
                    reqs: self.param_flag(idx, b"reqs"),
                }
            }
        };

        let prev_states = state.key_states.clone();
        let mut active_count = 0i16;
        for (k, &key_id) in state.keys.iter().enumerate() {
            state.key_states[k] = false;
            if let Some(ki) = self.find_by_id(key_id) {
                let res = self.trigger_action(
                    ki,
                    tick,
                    data,
                    rng,
                    objects,
                    monsters,
                    projectiles,
                    explosions,
                    team_stats,
                    mesh_effects,
                    fire,
                    particle_clock,
                    mons_counters,
                    initializers,
                    spatial_groups,
                );
                if (res & 2) != 0 {
                    state.key_states[k] = true;
                    active_count = active_count.wrapping_add(1);
                }
            }
        }

        for k in 0..state.keys.len() {
            if state.key_states[k] != prev_states[k] {
                let target_id = if state.key_states[k] {
                    state.acti.get(k).copied()
                } else {
                    state.deac.get(k).copied()
                };
                if let Some(tid) = target_id
                    && let Some(ti) = self.find_by_id(tid)
                {
                    let _ = self.trigger_action(
                        ti,
                        tick,
                        data,
                        rng,
                        objects,
                        monsters,
                        projectiles,
                        explosions,
                        team_stats,
                        mesh_effects,
                        fire,
                        particle_clock,
                        mons_counters,
                        initializers,
                        spatial_groups,
                    );
                }
            }
        }

        if active_count != state.last_count {
            let tag_str = format!("___{active_count}");
            if tag_str.len() == 4 {
                let mut tag_bytes = [0u8; 4];
                tag_bytes.copy_from_slice(tag_str.as_bytes());
                let vals = self
                    .find_first_param_values(idx, &tag_bytes, Some(TYPE_ACTIONS), 0)
                    .unwrap_or_default();
                let mut inhibited = false;
                if let Some(&check_id) = vals.get(1)
                    && let Some(ci) = self.find_by_id(check_id as u16)
                {
                    let check_res = self.trigger_action(
                        ci,
                        tick,
                        data,
                        rng,
                        objects,
                        monsters,
                        projectiles,
                        explosions,
                        team_stats,
                        mesh_effects,
                        fire,
                        particle_clock,
                        mons_counters,
                        initializers,
                        spatial_groups,
                    );
                    if (check_res & 2) != 0 {
                        inhibited = true;
                    }
                }
                if !inhibited
                    && let Some(&run_id) = vals.first()
                    && let Some(ri) = self.find_by_id(run_id as u16)
                {
                    let _ = self.trigger_action(
                        ri,
                        tick,
                        data,
                        rng,
                        objects,
                        monsters,
                        projectiles,
                        explosions,
                        team_stats,
                        mesh_effects,
                        fire,
                        particle_clock,
                        mons_counters,
                        initializers,
                        spatial_groups,
                    );
                    state.last_count = active_count;
                }
            }
        }

        self.actions[idx].extra = ActionExtra::Lock(Some(state));
        0
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_guar(
        &mut self,
        idx: usize,
        tick: i32,
        data: &mut M3Data,
        rng: &mut M3Rng,
        objects: &mut Vec<M3Object>,
        monsters: &mut Vec<M3Monster>,
        projectiles: &mut Vec<M3Projectile>,
        explosions: &mut Vec<crate::combat::M3Explosion>,
        team_stats: &mut HashMap<i16, crate::combat::TeamCombatStats>,
        mesh_effects: &mut Vec<Option<crate::physics::M3MeshEffect>>,
        fire: &mut crate::fire::FireState,
        particle_clock: &mut Option<crate::setup::ParticleClockState>,
        mons_counters: &mut HashMap<FourCC, i16>,
        initializers: &mut [crate::setup::InitializerSlot],
        spatial_groups: &[SpatialGroup],
    ) -> u32 {
        let Some(owgr_vals) = self.find_first_param_values(idx, b"owgr", Some(TYPE_ACTIONS), 0)
        else {
            return 0;
        };
        let Some(owner_idx) = self.find_by_id(owgr_vals[0] as u16) else {
            return 0;
        };
        let Some(poin_vals) = self.find_first_param_values(idx, b"poin", Some(TYPE_POINT), 0)
        else {
            return 0;
        };
        if poin_vals.len() < 2 {
            return 0;
        }
        let poin = (poin_vals[0], poin_vals[1]);

        let mut subj_ids = Vec::new();
        self.collect_param_values_typed(owner_idx, b"subj", TYPE_MONSTERS, 0, &mut subj_ids);
        subj_ids.truncate(0x12c);
        let listed_count = subj_ids.len();
        let active_subjects = self.resolve_alive_monsters(&subj_ids, monsters);

        let subs = self
            .find_first_param_values(idx, b"subs", Some(TYPE_INTEGER), 0)
            .and_then(|v| v.first().copied())
            .unwrap_or(-1);

        let threatened = if active_subjects.is_empty() {
            false
        } else if let Some(radi_vals) =
            self.find_first_param_values(idx, b"radi", Some(TYPE_DISTANCE), 0)
            && radi_vals.len() == 2
        {
            let r_inner = radi_vals[0];
            let r_outer = radi_vals[1];
            let team = monsters[active_subjects[0]].team;
            let mut min_edge = i32::MAX;
            for g in spatial_groups {
                if !teams_hostile(team, g.team) {
                    continue;
                }
                let edge = distance_2d(poin.0, poin.1, g.center.0, g.center.1)
                    .wrapping_sub(i32::from(g.radius));
                if edge < min_edge {
                    min_edge = edge;
                }
            }
            if min_edge >= r_outer {
                false
            } else {
                let delta = min_edge.wrapping_sub(r_inner);
                if delta < 0 {
                    true
                } else if delta >= 0x2000 {
                    false
                } else if subs == 1 {
                    true
                } else {
                    let denom = r_outer.wrapping_sub(r_inner);
                    if denom == 0 {
                        false
                    } else {
                        let thresh = 0x4000i32.wrapping_sub((delta.wrapping_shl(14)) / denom);
                        let roll = i32::from(rng.draw(SITE_GUAR_ALERT));
                        thresh > roll
                    }
                }
            }
        } else {
            false
        };

        let mut new_subs = if threatened { 1 } else { 0 };
        if new_subs == subs && new_subs != 1 {
            return 0;
        }
        if new_subs != 1
            && active_subjects.len() != listed_count
            && let Some(rese_vals) =
                self.find_first_param_values(idx, b"rese", Some(TYPE_ACTIONS), 0)
            && let Some(rese_idx) = self.find_by_id(rese_vals[0] as u16)
        {
            let _ = self.trigger_action(
                rese_idx,
                tick,
                data,
                rng,
                objects,
                monsters,
                projectiles,
                explosions,
                team_stats,
                mesh_effects,
                fire,
                particle_clock,
                mons_counters,
                initializers,
                spatial_groups,
            );
            return 0;
        }
        if active_subjects.is_empty() {
            return 0;
        }

        if let Some(acti_vals) = self.find_first_param_values(idx, b"acti", Some(TYPE_ACTIONS), 0)
            && acti_vals.len() == 2
        {
            if new_subs == 1 {
                let inhi_ids = self.param_ids(idx, b"inhi");
                if !inhi_ids.is_empty() && self.test_actions_succeeded(&inhi_ids, false) {
                    new_subs = 0;
                }
            }
            if let Some(target_idx) = self.find_by_id(acti_vals[new_subs as usize] as u16) {
                if new_subs == 0 {
                    self.actions[target_idx]
                        .record
                        .parameters
                        .retain(|p| !(&p.name.0 == b"subj" && p.kind == TYPE_MONSTERS));
                    self.actions[target_idx].record.parameters.push(
                        mandrake_tag::MapActionParameter {
                            kind: TYPE_MONSTERS,
                            count: subj_ids.len() as i16,
                            name: FourCC(*b"subj"),
                            values: subj_ids,
                        },
                    );
                    self.sync_param_buf(target_idx);
                    let _ = self.trigger_action(
                        target_idx,
                        tick,
                        data,
                        rng,
                        objects,
                        monsters,
                        projectiles,
                        explosions,
                        team_stats,
                        mesh_effects,
                        fire,
                        particle_clock,
                        mons_counters,
                        initializers,
                        spatial_groups,
                    );
                } else {
                    let radius = self
                        .find_first_param_values(target_idx, b"radi", Some(TYPE_DISTANCE), 0)
                        .and_then(|v| v.first().copied())
                        .unwrap_or(0x2000);
                    self.pending_attacks.push(PendingAttack {
                        subjects: active_subjects,
                        options: AttackOptions {
                            flags: 0,
                            center: poin,
                            radius,
                        },
                    });
                }
            }
        }

        self.actions[idx]
            .record
            .parameters
            .retain(|p| !(&p.name.0 == b"subs" && p.kind == TYPE_INTEGER));
        self.actions[idx]
            .record
            .parameters
            .push(mandrake_tag::MapActionParameter {
                kind: TYPE_INTEGER,
                count: 1,
                name: FourCC(*b"subs"),
                values: vec![new_subs],
            });
        0
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_foll(
        &mut self,
        idx: usize,
        tick: i32,
        data: &M3Data,
        rng: &mut M3Rng,
        objects: &mut [M3Object],
        monsters: &mut [M3Monster],
        groups: &[SpatialGroup],
    ) -> u32 {
        let mut st = match self.actions[idx].extra {
            ActionExtra::Follow(Some(s)) => s,
            _ => {
                let mut flags = 0u32;
                if self.param_flag(idx, b"stop") {
                    flags |= FOLLOW_STOP;
                }
                if self.param_flag(idx, b"blnk") {
                    flags |= FOLLOW_BLIND;
                }
                FollowState {
                    flags,
                    radius: self
                        .find_first_param_values(idx, b"radi", Some(TYPE_DISTANCE), 0)
                        .and_then(|v| v.first().copied())
                        .unwrap_or(0x1e00),
                    forward: self
                        .find_first_param_values(idx, b"fora", Some(TYPE_DISTANCE), 0)
                        .and_then(|v| v.first().copied())
                        .unwrap_or(0x100),
                    centre: (0, 0),
                    destination: (0, 0),
                }
            }
        };

        let mut subj_ids = Vec::new();
        self.collect_param_values_typed(idx, b"subj", TYPE_MONSTERS, 0, &mut subj_ids);
        subj_ids.truncate(0x10);
        let subjects = self.resolve_alive_monsters(&subj_ids, monsters);

        let mut obje_ids = Vec::new();
        self.collect_param_values_typed(idx, b"obje", TYPE_MONSTERS, 0, &mut obje_ids);
        obje_ids.truncate(0xc);
        if obje_ids.is_empty() {
            st.flags &= !FOLLOW_OBJECTS;
        } else {
            st.flags |= FOLLOW_OBJECTS;
        }
        let follow_objs: Vec<usize> = self
            .resolve_alive_monsters(&obje_ids, monsters)
            .into_iter()
            .filter(|&mi| monsters[mi].action != 0xd)
            .collect();

        if subjects.is_empty() {
            self.activate_param_actions(idx, b"erel", tick, rng);
            return 4;
        }
        let (centre, _) = center_and_radius(objects, monsters, &subjects);
        st.centre = centre;
        if follow_objs.is_empty() && (st.flags & FOLLOW_OBJECTS) != 0 {
            self.activate_param_actions(idx, b"edel", tick, rng);
            return 4;
        }

        let team = monsters[subjects[0]].team;
        let (cx, cy) = st.centre;
        let (mut vx, mut vy, mut strength) = (0i32, 0i32, 0i32);
        let mut best: Option<(SpatialSupergroup, i32)> = None;
        for g in groups.iter().filter_map(|g| g.seeded) {
            let (dx, dy) = (cx.wrapping_sub(g.center.0), cy.wrapping_sub(g.center.1));
            let d = crate::physics::isqrt(dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy)));
            let edge = d.wrapping_sub(i32::from(g.radius));
            if edge >= st.radius {
                continue;
            }
            if g.team != team {
                if d != 0 && (st.flags & FOLLOW_BLIND) == 0 {
                    let s = i32::from(g.strength);
                    strength = strength.wrapping_add(s);
                    vx = vx.wrapping_add(dx.wrapping_mul(s).wrapping_div(d));
                    vy = vy.wrapping_add(dy.wrapping_mul(s).wrapping_div(d));
                }
                continue;
            }
            if let Some((b, b_edge)) = best
                && edge >= b_edge
                && (g.strength <= b.strength || edge.wrapping_sub(0x400) >= b_edge)
            {
                continue;
            }
            if (dx | dy) != 0 {
                best = Some((g, edge));
            }
        }
        if strength != 0 {
            vx = vx.wrapping_shl(16).wrapping_div(strength);
            vy = vy.wrapping_shl(16).wrapping_div(strength);
        }

        let (target, standoff) = if (st.flags & FOLLOW_OBJECTS) != 0 {
            let mut nearest = i32::MAX;
            let mut target = (0, 0);
            for (k, &oi) in follow_objs.iter().enumerate() {
                let oo = &objects[monsters[oi].object_index];
                let p = (oo.x, oo.y);
                let (dx, dy) = (cx.wrapping_sub(p.0), cy.wrapping_sub(p.1));
                let d = distance_2d(cx, cy, p.0, p.1);
                if k == 0 || d < nearest {
                    target = p;
                    nearest = d;
                }
                if dx.wrapping_mul(vx).wrapping_add(dy.wrapping_mul(vy)) < 0 {
                    target = p;
                    break;
                }
            }
            (target, 0i16)
        } else {
            match best {
                Some((g, _)) => (g.center, g.radius),
                None => {
                    for &mi in &subjects {
                        if let Some((rx, ry, rf)) =
                            find_retreat_destination(mi, None, data, objects, monsters)
                        {
                            issue_move_to(objects, monsters, mi, (rx, ry), Some(rf));
                        }
                    }
                    if (st.flags & FOLLOW_LOST) == 0 {
                        self.activate_param_actions(idx, b"acab", tick, rng);
                    } else if (st.flags & FOLLOW_FAR) == 0 {
                        self.activate_param_actions(idx, b"acfa", tick, rng);
                    }
                    st.flags |= FOLLOW_FAR | FOLLOW_LOST | FOLLOW_INITIALISED;
                    self.actions[idx].extra = ActionExtra::Follow(Some(st));
                    return 0;
                }
            }
        };

        let first_pos = {
            let oo = &objects[monsters[subjects[0]].object_index];
            (oo.x, oo.y)
        };
        let reach = i32::from(standoff.wrapping_add(st.forward as i16));
        let angle = if strength == 0 {
            arctangent(cx.wrapping_sub(target.0), cy.wrapping_sub(target.1))
        } else {
            arctangent(vx, vy)
        };
        let point = polar_offset(target, angle, reach);
        let off = |p: (i32, i32)| distance_2d(point.0, point.1, p.0, p.1);
        let send = (st.flags & FOLLOW_INITIALISED) == 0
            || off(st.destination) > 0x200
            || off(first_pos) > st.forward;
        if send {
            let facing = angle.wrapping_add(0x8000);
            crate::formations::execute_movement_command(
                data,
                objects,
                monsters,
                &subjects,
                &[point],
                0x10,
                0,
                facing,
                None,
            );
            st.destination = point;
        } else if (st.flags & FOLLOW_STOP) != 0 {
            for &mi in &subjects {
                monsters[mi].flags |= 0x0040_0000;
            }
        }
        let away = distance_2d(cx, cy, st.destination.0, st.destination.1);
        if (st.flags & FOLLOW_FAR) != 0 {
            if away <= 0x600 {
                st.flags &= !FOLLOW_FAR;
            }
        } else if away > 0xa00 {
            self.activate_param_actions(idx, b"acfa", tick, rng);
            st.flags |= FOLLOW_FAR;
        }
        st.flags = (st.flags & !FOLLOW_LOST) | FOLLOW_INITIALISED;
        self.actions[idx].extra = ActionExtra::Follow(Some(st));
        0
    }

    pub(super) fn execute_assa(
        &mut self,
        idx: usize,
        rng: &mut M3Rng,
        objects: &mut [M3Object],
        monsters: &mut [M3Monster],
        groups: &[SpatialGroup],
    ) -> u32 {
        const GROUP_REACH: i32 = 0xc00;

        let mut st = match &self.actions[idx].extra {
            ActionExtra::Assassin(Some(s)) => s.clone(),
            _ => {
                let radius = self
                    .find_first_param_values(idx, b"radi", Some(TYPE_DISTANCE), 0)
                    .and_then(|v| v.first().copied())
                    .unwrap_or(0x3200);
                let fedu = self
                    .find_first_param_values(idx, b"fedu", Some(TYPE_INTEGER), 0)
                    .and_then(|v| v.first().copied())
                    .unwrap_or(0x14);
                let dela = self
                    .find_first_param_values(idx, b"dela", Some(TYPE_INTEGER), 0)
                    .and_then(|v| v.first().copied())
                    .unwrap_or(0);
                let mut subj_ids = Vec::new();
                self.collect_param_values_typed(idx, b"subj", TYPE_MONSTERS, 0, &mut subj_ids);
                subj_ids.truncate(0xa);
                let mut entries = Vec::with_capacity(subj_ids.len());
                for id in subj_ids {
                    let delay = if dela != 0 {
                        i32::from(rng.draw(SITE_ASSA_DELAY)).wrapping_rem(dela) as i16
                    } else {
                        0
                    };
                    entries.push(AssassinEntry {
                        monster: None,
                        identifier: id as i16,
                        delay,
                    });
                }
                AssassinState {
                    flags: 0,
                    radius,
                    fedu,
                    entries,
                }
            }
        };

        let mut team: i16 = -1;
        let mut k = 0;
        while k < st.entries.len() {
            let e = st.entries[k];
            if e.delay != 0 {
                k += 1;
                continue;
            }
            let mut monster = e.monster;
            if monster.is_none()
                && let Some(mi) = monsters
                    .iter()
                    .position(|m| m.alive && m.identifier == e.identifier)
            {
                monsters[mi].flags &= !MONS_FLAG_INACTIVE;
                let oi = monsters[mi].object_index;
                if oi < objects.len() {
                    objects[oi].flags &= !OBJ_FLAG_INACTIVE;
                }
                monster = Some(mi);
                st.entries[k].monster = monster;
            }
            if let Some(mi) = monster
                && mi < monsters.len()
                && monsters[mi].alive
                && monsters[mi].identifier != 0
                && monsters[mi].identifier == e.identifier
            {
                team = monsters[mi].team;
                k += 1;
                continue;
            }
            st.entries.remove(k);
        }
        if st.entries.is_empty() {
            return 4;
        }

        let supergroups: Vec<(SpatialSupergroup, usize)> = groups
            .iter()
            .filter_map(|g| g.seeded.and_then(|sg| g.members.first().map(|&m| (sg, m))))
            .collect();

        for e in &mut st.entries {
            if e.delay != 0 {
                e.delay = e.delay.wrapping_sub(1);
                continue;
            }
            let Some(mi) = e.monster else {
                continue;
            };
            let oo = &objects[monsters[mi].object_index];
            let p = (oo.x, oo.y);

            let mut single: Option<(SpatialSupergroup, usize, i32)> = None;
            let mut group: Option<(SpatialSupergroup, i32)> = None;
            for &(sg, first_member) in &supergroups {
                if !teams_hostile(team, sg.team) {
                    continue;
                }
                let d = distance_2d(p.0, p.1, sg.center.0, sg.center.1)
                    .wrapping_sub(i32::from(sg.radius));
                if sg.members <= 1 {
                    if single.is_none_or(|(_, _, bd)| d < bd) {
                        single = Some((sg, first_member, d));
                    }
                } else if group.is_none_or(|(_, bd)| d < bd) {
                    group = Some((sg, d));
                }
            }

            let walk_round = match (group, single) {
                (Some((_, gd)), _) if gd >= GROUP_REACH => false,
                (Some(_), None) => true,
                (Some((g, gd)), Some((s, _, sd))) => {
                    gd < sd
                        && g.center
                            .0
                            .wrapping_sub(p.0)
                            .wrapping_mul(s.center.0.wrapping_sub(p.0))
                            .wrapping_add(
                                g.center
                                    .1
                                    .wrapping_sub(p.1)
                                    .wrapping_mul(s.center.1.wrapping_sub(p.1)),
                            )
                            > 0
                }
                (None, _) => false,
            };

            if walk_round {
                let (g, _) = group.unwrap();
                let c = g.center;
                let r = i32::from(g.radius).wrapping_add(GROUP_REACH);
                let dest = if r == 0 {
                    c
                } else {
                    let div = r.wrapping_mul(0x648) >> 8;
                    if div == 0 {
                        c
                    } else {
                        let mut off = 0x400_0000i32.wrapping_div(div);
                        if (mi & 1) != 0 {
                            off = off.wrapping_neg();
                        }
                        let a = i32::from(arctangent(p.0.wrapping_sub(c.0), p.1.wrapping_sub(c.1)));
                        let (cos, sin) = legion_trig(off.wrapping_add(a));
                        (
                            c.0.wrapping_add(cos.wrapping_mul(r) >> 14),
                            c.1.wrapping_add(sin.wrapping_mul(r) >> 14),
                        )
                    }
                };
                issue_move_to(objects, monsters, mi, dest, None);
            } else if let Some((_, first_member, _)) = single {
                assign_attack_target(objects, monsters, mi, 0, first_member);
            } else if let Some((g, _)) = group {
                issue_move_to(objects, monsters, mi, g.center, None);
            }
        }

        st.flags |= ASSASSIN_INITIALISED;
        self.actions[idx].extra = ActionExtra::Assassin(Some(st));
        0
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_girl(
        &mut self,
        idx: usize,
        tick: i32,
        data: &M3Data,
        rng: &mut M3Rng,
        objects: &mut [M3Object],
        monsters: &mut [M3Monster],
        groups: &[SpatialGroup],
    ) -> u32 {
        let mut st = match &self.actions[idx].extra {
            ActionExtra::Harass(Some(s)) => s.clone(),
            _ => {
                let radius = self
                    .find_first_param_values(idx, b"radi", Some(TYPE_DISTANCE), 0)
                    .and_then(|v| v.first().copied())
                    .unwrap_or(0x5000);
                let pick_radius = self
                    .find_first_param_values(idx, b"prra", Some(TYPE_DISTANCE), 0)
                    .and_then(|v| v.first().copied())
                    .unwrap_or(0x5000);
                let mut flags = 0u32;
                let waypoint = match self.find_first_param_values(idx, b"wayp", Some(TYPE_POINT), 0)
                {
                    Some(v) if v.len() >= 2 => {
                        flags |= HARASS_WAYPOINT;
                        (v[0], v[1])
                    }
                    _ => (0, 0),
                };
                let mut subj_ids = Vec::new();
                self.collect_param_values_typed(idx, b"subj", TYPE_MONSTERS, 0, &mut subj_ids);
                subj_ids.truncate(0x40);
                let subjects = self.resolve_alive_monsters(&subj_ids, monsters);
                let entries: Vec<HarassEntry> = subjects
                    .into_iter()
                    .map(|mi| HarassEntry {
                        monster: mi,
                        identifier: monsters[mi].identifier,
                        vitality: 0,
                        state: HARASS_IDLE,
                        object: -1,
                    })
                    .collect();
                let team = entries.first().map_or(-1, |e| monsters[e.monster].team);
                HarassState {
                    flags,
                    radius,
                    pick_radius,
                    team,
                    waypoint,
                    entries,
                }
            }
        };

        let mut k = st.entries.len();
        while k > 0 {
            k -= 1;
            let e = st.entries[k];
            if e.identifier != 0
                && e.monster < monsters.len()
                && monsters[e.monster].alive
                && monsters[e.monster].identifier == e.identifier
            {
                continue;
            }
            st.entries.remove(k);
            self.activate_param_actions(idx, b"casu", tick, rng);
        }
        if st.entries.is_empty() {
            return 4;
        }
        st.team = monsters[st.entries[0].monster].team;

        let has_waypoint = (st.flags & HARASS_WAYPOINT) != 0;
        let mut claimed_objects: Vec<i16> = st.entries.iter().map(|e| e.object).collect();

        for e in &mut st.entries {
            if !(0..=6).contains(&e.state) {
                continue;
            }
            let mi = e.monster;
            let team = monsters[mi].team;
            let oo = &objects[monsters[mi].object_index];
            let p = (oo.x, oo.y);
            let vitality = oo.vitality;
            let max_vitality = oo.max_vitality;

            let mut best_enemy: Option<&SpatialGroup> = None;
            let mut best_d = i32::MAX;
            for g in groups {
                if !teams_hostile(team, g.team) {
                    continue;
                }
                let d = distance_2d(p.0, p.1, g.center.0, g.center.1);
                if d < st.radius.min(best_d) {
                    best_enemy = Some(g);
                    best_d = d;
                }
            }

            if let Some(g) = best_enemy {
                let reach = i32::from(g.radius).wrapping_add(i32::from(g.range));
                let enemy_class = data
                    .monster_defs
                    .get(&g.monster_tag)
                    .map_or(0, |d| d.monster_class());
                let d = best_d;
                let near = d.wrapping_sub(reach).wrapping_sub(0x400) < 0;
                let (gcos, gsin) = legion_trig(i32::from(g.facing));
                let in_front =
                    p.0.wrapping_sub(g.center.0)
                        .wrapping_mul(gcos)
                        .wrapping_add(gsin.wrapping_mul(p.1.wrapping_sub(g.center.1)))
                        >= 0;

                let side_step = |mi: usize, p: (i32, i32), g: &SpatialGroup| -> ((i32, i32), u16) {
                    let a = arctangent(p.0.wrapping_sub(g.center.0), p.1.wrapping_sub(g.center.1));
                    let a = if (mi & 1) != 0 {
                        a.wrapping_add(0x800)
                    } else {
                        a.wrapping_sub(0x800)
                    };
                    (
                        polar_offset(g.center, a, i32::from(g.radius)),
                        a.wrapping_add(0x8000),
                    )
                };

                let flank = |p: (i32, i32), g: &SpatialGroup| -> ((i32, i32), u16) {
                    let r = reach.wrapping_add(0x400).max(0xc00);
                    let b = arctangent(p.0.wrapping_sub(g.center.0), p.1.wrapping_sub(g.center.1));
                    let (angle, facing) = if b.wrapping_sub(g.facing) < 0x4000 {
                        (
                            g.facing.wrapping_add(0x4000),
                            g.facing.wrapping_add(0xc000).wrapping_add(0x8000),
                        )
                    } else {
                        (
                            g.facing.wrapping_add(0x3000),
                            g.facing.wrapping_add(0xb000).wrapping_add(0x8000),
                        )
                    };
                    (polar_offset(g.center, angle, r), facing)
                };

                let queue_attack = |rt_attacks: &mut Vec<PendingAttack>| {
                    rt_attacks.push(PendingAttack {
                        subjects: vec![mi],
                        options: AttackOptions {
                            flags: 0,
                            center: g.center,
                            radius: i32::from(g.radius),
                        },
                    });
                };

                match e.state {
                    HARASS_IDLE | HARASS_FETCHING | HARASS_RETURNING | HARASS_ENGAGED => {
                        let stay = e.state == HARASS_ENGAGED;
                        if near {
                            if !in_front {
                                if enemy_class == 1 {
                                    queue_attack(&mut self.pending_attacks);
                                    e.state = HARASS_ATTACKING;
                                } else {
                                    let (pt, fac) = side_step(mi, p, g);
                                    issue_move_to(objects, monsters, mi, pt, Some(fac));
                                    e.state = HARASS_DODGING;
                                }
                            } else {
                                let (pt, fac) = flank(p, g);
                                issue_move_to(objects, monsters, mi, pt, Some(fac));
                                e.state = HARASS_ENGAGED;
                            }
                        } else if reach <= d && d < st.radius {
                            queue_attack(&mut self.pending_attacks);
                            e.state = HARASS_ENGAGED;
                        } else {
                            let (pt, fac) = side_step(mi, p, g);
                            issue_move_to(objects, monsters, mi, pt, Some(fac));
                            if !stay {
                                e.state = HARASS_DODGING;
                            }
                        }
                    }
                    HARASS_ATTACKING => {
                        if monsters[mi].carried_object.is_some() || enemy_class == 1 {
                            queue_attack(&mut self.pending_attacks);
                            e.state = HARASS_ATTACKING;
                        } else {
                            let (pt, fac) = side_step(mi, p, g);
                            issue_move_to(objects, monsters, mi, pt, Some(fac));
                            e.state = HARASS_DODGING;
                        }
                    }
                    HARASS_FINISHING => {
                        queue_attack(&mut self.pending_attacks);
                        e.state = HARASS_FINISHING;
                    }
                    HARASS_DODGING => {
                        if near {
                            if e.vitality < vitality && d < 0x400 && vitality < max_vitality / 2 {
                                queue_attack(&mut self.pending_attacks);
                                e.state = HARASS_FINISHING;
                            }
                        } else if d < reach || st.radius <= d {
                            let (pt, fac) = side_step(mi, p, g);
                            issue_move_to(objects, monsters, mi, pt, Some(fac));
                            e.state = HARASS_DODGING;
                        } else {
                            queue_attack(&mut self.pending_attacks);
                            e.state = HARASS_ENGAGED;
                        }
                    }
                    _ => {}
                }
            } else {
                let d_wayp = distance_2d(p.0, p.1, st.waypoint.0, st.waypoint.1);
                let carrying = monsters[mi].carried_object.is_some();
                match e.state {
                    HARASS_IDLE => {
                        let fetched = harass_find_fetch_object(
                            data,
                            objects,
                            monsters,
                            Some(&self.datum_ids),
                            mi,
                            st.radius,
                            st.pick_radius,
                            &claimed_objects,
                        );
                        if let Some(target_obj) = fetched {
                            crate::monsters::set_monster_pick_up_object_index(
                                data, objects, monsters, mi, target_obj,
                            );
                            claimed_objects.push(target_obj as i16);
                            e.object = target_obj as i16;
                            e.state = HARASS_FETCHING;
                        } else if has_waypoint && d_wayp > 0xa00 {
                            issue_move_to(objects, monsters, mi, st.waypoint, Some(0x8000));
                            e.state = HARASS_RETURNING;
                        }
                    }
                    HARASS_FETCHING => {
                        if !carrying {
                            let target_obj = usize::try_from(e.object).ok();
                            let still_there = target_obj.is_some_and(|oidx| {
                                objects.get(oidx).is_some_and(|o| {
                                    (o.flags & OBJ_FLAG_INACTIVE) == 0
                                        && (o.flags & 0x200) == 0
                                        && o.owner_type == 4
                                })
                            });
                            if still_there && let Some(oidx) = target_obj {
                                crate::monsters::set_monster_pick_up_object_index(
                                    data, objects, monsters, mi, oidx,
                                );
                            } else {
                                e.state = HARASS_IDLE;
                            }
                        } else if !has_waypoint {
                            e.object = -1;
                            e.state = HARASS_IDLE;
                        } else if d_wayp > 0x9ff {
                            issue_move_to(objects, monsters, mi, st.waypoint, Some(0x8000));
                            e.state = HARASS_RETURNING;
                        } else {
                            e.state = HARASS_IDLE;
                        }
                    }
                    HARASS_RETURNING => {
                        if d_wayp < 0xa00 {
                            e.state = HARASS_IDLE;
                        } else {
                            issue_move_to(objects, monsters, mi, st.waypoint, Some(0x8000));
                        }
                    }
                    _ => {
                        e.state = HARASS_IDLE;
                    }
                }
            }
        }

        for e in &mut st.entries {
            e.vitality = objects[monsters[e.monster].object_index].vitality;
        }
        st.flags |= HARASS_INITIALISED;
        self.actions[idx].extra = ActionExtra::Harass(Some(st));
        0
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn harass_find_fetch_object(
    data: &M3Data,
    objects: &[M3Object],
    monsters: &[M3Monster],
    datum_ids: Option<&crate::setup::DatumIds>,
    mi: usize,
    radius: i32,
    pick_radius: i32,
    claimed: &[i16],
) -> Option<usize> {
    if monsters[mi].carried_object.is_some() || radius <= 0 {
        return None;
    }
    let mons_def = data.monster_defs.get(&monsters[mi].monster_tag)?;
    let carry_class = mons_def.i16_at(0x8a);
    if carry_class == -1 {
        return None;
    }
    let mo = &objects[monsters[mi].object_index];
    let (px, py) = (mo.x, mo.y);
    let r2 = radius.wrapping_mul(radius);
    let mut best: Option<(usize, i32, i16)> = None;

    let mut consider = |oidx: usize, obj: &M3Object| {
        if (obj.flags & OBJ_FLAG_INACTIVE) != 0 || (obj.flags & 0x200) != 0 || obj.owner_type != 4 {
            return;
        }
        let dx = obj.x.wrapping_sub(px);
        let dy = obj.y.wrapping_sub(py);
        if dx.wrapping_abs().max(dy.wrapping_abs()) >= radius
            || dy.wrapping_mul(dy).wrapping_add(dx.wrapping_mul(dx)) >= r2
        {
            return;
        }
        let Some(proj_tag) = obj.dormant_proj_tag else {
            return;
        };
        let Some(proj_def) = data.proj_defs.get(&proj_tag) else {
            return;
        };
        if proj_def.i16_at(0x26) != carry_class {
            return;
        }
        if claimed.iter().any(|&c| i32::from(c) == oidx as i32) {
            return;
        }
        let d = distance_2d(px, py, obj.x, obj.y);
        if d >= pick_radius {
            return;
        }
        let pclass = proj_def.i16_at(0x32);
        let take = match best {
            None => true,
            Some((best_oidx, bd, bclass)) => match pclass {
                6 => match bclass {
                    6 => d < bd || (d == bd && oidx < best_oidx),
                    8 => false,
                    _ => true,
                },
                8 => bclass != 8 || d < bd || (d == bd && oidx < best_oidx),
                _ => bclass != 6 && bclass != 8 && (d < bd || (d == bd && oidx < best_oidx)),
            },
        };
        if take {
            best = Some((oidx, d, pclass));
        }
    };

    if let Some(dids) = datum_ids.filter(|d| d.object_grid.is_initialized()) {
        let mw = i32::from(data.mesh.mesh.cell_width);
        let mh = i32::from(data.mesh.mesh.cell_height);
        let lo_x = px.saturating_sub(radius);
        let hi_x = px.saturating_add(radius);
        let lo_y = py.saturating_sub(radius);
        let hi_y = py.saturating_add(radius);
        let min_cx = (lo_x >> 9).max(0);
        let max_cx = (hi_x >> 9).min(mw - 1);
        let min_cy = (lo_y >> 9).max(0);
        let max_cy = (hi_y >> 9).min(mh - 1);
        let box_cells = (max_cx - min_cx + 1)
            .max(0)
            .saturating_mul((max_cy - min_cy + 1).max(0)) as usize;
        if dids.dormant_proj_indices.len() <= box_cells {
            for &oidx in &dids.dormant_proj_indices {
                consider(oidx, &objects[oidx]);
            }
        } else {
            for cy in min_cy..=max_cy {
                for cx in min_cx..=max_cx {
                    for oidx in dids.object_grid.iter_cell(cx, cy) {
                        consider(oidx, &objects[oidx]);
                    }
                }
            }
            if lo_x < 0 || lo_y < 0 || (hi_x >> 9) >= mw || (hi_y >> 9) >= mh {
                for &oidx in dids.object_grid.oob_objects() {
                    consider(oidx, &objects[oidx]);
                }
            }
        }
    } else {
        for (oidx, obj) in objects.iter().enumerate() {
            consider(oidx, obj);
        }
    }
    best.map(|(oidx, _, _)| oidx)
}

pub(super) fn teams_hostile(a: i16, b: i16) -> bool {
    a != 2 && b != 2 && a != b
}

pub(super) fn polar_offset(c: (i32, i32), angle: u16, r: i32) -> (i32, i32) {
    let (cos, sin) = legion_trig(i32::from(angle));
    (
        (cos.wrapping_mul(r) >> 14).wrapping_add(c.0),
        (sin.wrapping_mul(r) >> 14).wrapping_add(c.1),
    )
}

pub(super) fn center_and_radius(
    objects: &[M3Object],
    monsters: &[M3Monster],
    subjects: &[usize],
) -> ((i32, i32), i32) {
    let count = subjects.len() as i32;
    let (mut sx, mut sy) = (0i32, 0i32);
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for &mi in subjects {
        let oo = &objects[monsters[mi].object_index];
        sx = sx.wrapping_add(oo.x);
        sy = sy.wrapping_add(oo.y);
        min_x = min_x.min(oo.x);
        min_y = min_y.min(oo.y);
        max_x = max_x.max(oo.x);
        max_y = max_y.max(oo.y);
    }
    let cx = sx / count;
    let cy = sy / count;
    let radius = max_x
        .wrapping_sub(cx)
        .max(cx.wrapping_sub(min_x))
        .max(cy.wrapping_sub(min_y))
        .max(max_y.wrapping_sub(cy));
    ((cx, cy), radius)
}
