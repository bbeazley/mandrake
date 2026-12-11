//! Group map actions: `grou` (group), `spup` (split up group) and `guar` (guard group).
//!
//! Myth II 1.8.5 keeps these TFL procs in its registry (see `REGISTERED_MAP_ACTION_PROCS`), and
//! Project Magma's TFL ports (e.g. "Myth: The Fallen Lords Deluxe") use them on Crow's Bridge,
//! A Long Awaited Party and The Great Devoid. This is a port of `mandrake-tfl-sim`'s
//! `group_actions.rs` onto the Myth II map action model: the same parameters, the same order of
//! triggers and the same random draw, with Myth II's parameter types (points are type 13 here,
//! 12 in TFL).

use super::*;

const GROUP_SUBJECTS_MAX: usize = 30;
const SPLIT_CHILDREN_MAX: usize = 30;

impl MapActions {
    fn first_integer(&self, i: usize, name: &[u8; 4]) -> Option<i32> {
        self.find(i, 0, name, Some(TYPE_INTEGER))
            .and_then(|p| p.values.first().copied())
    }

    fn action_list_param(&self, i: usize, flags: u32, name: &[u8; 4]) -> Option<Vec<i32>> {
        self.find(i, flags, name, Some(TYPE_ACTIONS))
            .map(|p| p.values[..p.count.max(0) as usize].to_vec())
    }

    fn first_point(&self, i: usize, name: &[u8; 4]) -> Option<(i32, i32)> {
        self.find(i, 0, name, Some(TYPE_POINT))
            .filter(|p| p.values.len() >= 2)
            .map(|p| (p.values[0], p.values[1]))
    }

    /// The action `owgr` names: the group a `guar` or `spup` works for.
    fn owner_group(&self, i: usize) -> Option<usize> {
        self.find(i, 0, b"owgr", Some(TYPE_ACTIONS))
            .and_then(|p| p.values.first().copied())
            .and_then(|id| self.index_of(id))
    }

    fn group_subject_indexes(&self, ids: &[i32], ctx: &MapActionContext) -> Vec<usize> {
        ids.iter()
            .filter_map(|&id| ctx.world.monster_index_by_identifier(id as u16))
            .collect()
    }

    /// A new, empty map action in a free slot (or at the end), as TFL's `new_map_action`.
    fn new_group_map_action(&mut self) -> usize {
        let identifier = if self.counter == 0 {
            0x8000
        } else {
            self.counter
        };
        self.counter = match identifier.wrapping_add(1) {
            0 => 0x8000,
            n => n,
        };
        let record = MapAction {
            identifier,
            kind: 0,
            tag: u32::MAX,
            flags: 0,
            delay: 0,
            delay_range: 0,
            time: 0,
            parameters: Vec::new(),
        };
        match self.actions.iter().position(|a| a.identifier == 0) {
            Some(slot) => {
                self.forget_structures(slot);
                self.actions[slot] = record;
                slot
            }
            None => {
                self.actions.push(record);
                self.actions.len() - 1
            }
        }
    }

    fn delete_group_map_action(&mut self, k: usize) {
        if let Some(a) = self.actions.get_mut(k) {
            a.identifier = 0;
            a.flags = 0;
            a.parameters.clear();
        }
        self.forget_structures(k);
    }

    /// `grou`: start the group's state actions (`stat`), each told its owner through `owgr`,
    /// until one of them changes the group's state (`subs` leaves 0).
    pub(super) fn group_action(
        &mut self,
        i: usize,
        ctx: &mut MapActionContext,
    ) -> Result<u32, Unmodelled> {
        self.set_param(i, b"subs", TYPE_INTEGER, vec![0]);
        let Some(stat) = self.action_list_param(i, 0, b"stat") else {
            return Ok(0);
        };
        let owner = i32::from(self.actions[i].identifier);
        for id in stat {
            if self.first_integer(i, b"subs") != Some(0) {
                continue;
            }
            if let Some(j) = self.index_of(id) {
                self.set_param(j, b"owgr", TYPE_ACTIONS, vec![owner]);
                self.trigger(j, ctx)?;
            }
        }
        Ok(0)
    }

    fn set_group_action_state(&mut self, group: usize, states: &[i32]) {
        if self.actions[group].tag != tag(b"grou") {
            return;
        }
        for &id in states {
            if let Some(j) = self.index_of(id) {
                self.set_param(j, b"subs", TYPE_INTEGER, vec![-1]);
            }
        }
        self.set_param(group, b"stat", TYPE_ACTIONS, states.to_vec());
        self.set_param(group, b"subs", TYPE_INTEGER, vec![-1]);
    }

    /// `spup`: split the owner group's subjects into new groups built from templates, the
    /// template set chosen by the subject count against the thresholds (`thre`, `setu`).
    pub(super) fn split_up_group_action(
        &mut self,
        i: usize,
        ctx: &mut MapActionContext,
    ) -> Result<u32, Unmodelled> {
        let Some(owner) = self.owner_group(i) else {
            return Ok(0);
        };
        let ids = self.combined(owner, b"subj", TYPE_MONSTERS, GROUP_SUBJECTS_MAX);
        if ids.is_empty() {
            return Ok(0);
        }
        let (Some(thre), Some(setu)) = (
            self.find(i, 2, b"thre", Some(TYPE_INTEGER)).cloned(),
            self.find(i, 0, b"setu", None).cloned(),
        ) else {
            return Ok(0);
        };
        if setu.count != thre.count + 1 {
            return Ok(0);
        }
        let mut subjects: Vec<i32> = self
            .group_subject_indexes(&ids, ctx)
            .into_iter()
            .map(|m| m as i32)
            .collect();
        let n = subjects.len() as i32;
        let mut k = 0usize;
        while k < thre.count.max(0) as usize && n > thre.values[k] {
            k += 1;
        }
        let name = (setu.values[k] as u32).to_be_bytes();
        let Some(templates) = self.action_list_param(i, 0, &name) else {
            return Ok(0);
        };
        if let Some(old) = self.action_list_param(i, 3, b"chil") {
            for id in old.into_iter().take(SPLIT_CHILDREN_MAX) {
                if let Some(j) = self.index_of(id) {
                    self.delete_group_map_action(j);
                }
            }
            let ps = &mut self.actions[i].parameters;
            if let Some(p) = ps
                .iter()
                .position(|p| p.name.0 == *b"chil" && p.kind == TYPE_ACTIONS)
            {
                ps.remove(p);
            }
        }
        let mut children: Vec<i32> = Vec::new();
        for id in templates {
            let Some(t) = self.index_of(id) else {
                continue;
            };
            let g = self.build_subgroup(t, &mut subjects, ctx)?;
            children.push(i32::from(self.actions[g].identifier));
        }
        self.set_param(i, b"chil", TYPE_ACTIONS, children.clone());
        self.set_group_action_state(owner, &children);
        Ok(0)
    }

    fn build_subgroup(
        &mut self,
        template: usize,
        subjects: &mut [i32],
        ctx: &MapActionContext,
    ) -> Result<usize, Unmodelled> {
        let g = self.new_group_map_action();
        let deci = self.first_point(template, b"deci");
        let distances: Vec<u32> = subjects
            .iter()
            .map(|&s| match (s, deci) {
                (-1, Some(_)) => 0x7fff_ffff,
                (_, None) => 0,
                (s, Some(p)) => group_distance(ctx.world.monsters[s as usize].position, p),
            })
            .collect();
        self.actions[g].tag = tag(b"grou");
        let left = subjects.iter().filter(|&&s| s != -1).count() as i32;
        let mut take = match self.find(template, 0, b"coun", Some(TYPE_INTEGER)) {
            Some(p) => p.values[0],
            None => match self.find(template, 0, b"coun", Some(TYPE_FIXED)) {
                Some(p) => p.values[0].wrapping_mul(left) >> 16,
                None => left,
            },
        };
        take = take.min(left);
        let mut members: Vec<i32> = Vec::new();
        while take > 0 {
            let mut best: Option<usize> = None;
            for (k, &s) in subjects.iter().enumerate() {
                if s != -1 && best.is_none_or(|b| distances[k] < distances[b]) {
                    best = Some(k);
                }
            }
            let Some(b) = best else {
                return Err(Unmodelled::new(
                    draw_site::BUILD_SUBGROUP_EMPTY,
                    "build_subgroup: no subject left",
                ));
            };
            let m = subjects[b] as usize;
            subjects[b] = -1;
            let id = ctx.world.monsters[m].identifier;
            if id != -1 {
                members.push(i32::from(id));
            }
            take -= 1;
        }
        self.set_param(g, b"subj", TYPE_MONSTERS, members);
        if let Some(init) = self.action_list_param(template, 0, b"init") {
            self.set_group_action_state(g, &init);
        }
        Ok(g)
    }

    /// `guar`: the owner group holds a point (`poin`); when an enemy comes within its radii
    /// (`radi`) it attacks, otherwise it runs its idle action, or its reset (`rese`) once it has
    /// lost members.
    pub(super) fn guard_group_action(
        &mut self,
        i: usize,
        ctx: &mut MapActionContext,
    ) -> Result<u32, Unmodelled> {
        let Some(owner) = self.owner_group(i) else {
            return Ok(0);
        };
        let Some(point) = self.first_point(i, b"poin") else {
            return Ok(0);
        };
        let ids = self.combined(owner, b"subj", TYPE_MONSTERS, GROUP_SUBJECTS_MAX);
        let members = self.group_subject_indexes(&ids, ctx);
        let subs = self.first_integer(i, b"subs").unwrap_or(-1);
        let engaged = self.test_guard_radius(i, &members, point, subs == 1, ctx)?;
        let mut state = i32::from(engaged);
        if state != subs {
            if state != 1
                && members.len() != ids.len()
                && let Some(r) = self
                    .action_list_param(i, 0, b"rese")
                    .and_then(|v| v.first().copied())
                    .and_then(|id| self.index_of(id))
            {
                self.trigger(r, ctx)?;
                return Ok(0);
            }
        } else if state != 1 {
            return Ok(0);
        }
        if members.is_empty() {
            return Ok(0);
        }
        let acti = self
            .find(i, 0, b"acti", Some(TYPE_ACTIONS))
            .filter(|p| p.count == 2)
            .map(|p| [p.values[0], p.values[1]]);
        if let Some(acti) = acti {
            let mut next = self.index_of(acti[state as usize]);
            if state == 1
                && let Some(inhi) = self.action_list_param(i, 0, b"inhi")
                && inhi.iter().any(|&id| {
                    self.index_of(id)
                        .is_some_and(|j| self.actions[j].flags & FLAG_SUCCEEDED != 0)
                })
            {
                state = 0;
                next = self.index_of(acti[0]);
            }
            if let Some(n) = next {
                if state == 1 {
                    let mut config = crate::map_attacks::AttackConfig::new();
                    if let Some(radi) = self.find(n, 0, b"radi", Some(TYPE_DISTANCE))
                        && radi.count == 2
                    {
                        config.flags &= !1;
                        config.radius = radi.values[1];
                    }
                    config.point = point;
                    crate::map_attacks::attack_with_monster_indexes(ctx.world, &members, config);
                } else {
                    self.set_param(n, b"subj", TYPE_MONSTERS, ids.clone());
                    self.trigger(n, ctx)?;
                }
            }
        }
        self.set_param(i, b"subs", TYPE_INTEGER, vec![state]);
        Ok(0)
    }

    fn test_guard_radius(
        &self,
        i: usize,
        members: &[usize],
        point: (i32, i32),
        engaged: bool,
        ctx: &mut MapActionContext,
    ) -> Result<bool, Unmodelled> {
        let Some(&first) = members.first() else {
            return Ok(false);
        };
        let team = ctx.world.monsters[first].team as i8 as i16;
        let Some(radi) = self
            .find(i, 0, b"radi", Some(TYPE_DISTANCE))
            .filter(|p| p.count == 2)
        else {
            return Ok(false);
        };
        let (near, far) = (radi.values[0], radi.values[1]);
        let best = ctx
            .world
            .spatial_groups
            .iter()
            .filter(|g| g.team != team)
            .map(|g| group_distance(point, g.center) as i32 - i32::from(g.radius))
            .min()
            .unwrap_or(i32::MAX);
        if best >= far {
            return Ok(false);
        }
        let d = best - near;
        if d < 0 {
            return Ok(true);
        }
        if d >= 0x4000 {
            return Ok(false);
        }
        if engaged {
            return Ok(true);
        }
        let span = far.wrapping_sub(near);
        if span == 0 {
            return Err(Unmodelled::new(
                draw_site::GUARD_RADIUS_CHANCE,
                "guard radius check with empty span",
            ));
        }
        let chance = 0x4000 - (d << 14) / span;
        Ok(i32::from(ctx.rng.draw(draw_site::GUARD_RADIUS_CHANCE)) < chance)
    }
}

/// TFL's `distance`: the 2D distance, saturating at 0x7fff for far points.
fn group_distance(a: (i32, i32), b: (i32, i32)) -> u32 {
    let (dx, dy) = (a.0.wrapping_sub(b.0), a.1.wrapping_sub(b.1));
    if dx < 0x7fff && dx > -0x8000 && dy < 0x7fff && dy > -0x8000 {
        mandrake_math::engine::isqrt(
            (i64::from(dy) * i64::from(dy) + i64::from(dx) * i64::from(dx)) as u32,
        )
    } else {
        0x7fff
    }
}
