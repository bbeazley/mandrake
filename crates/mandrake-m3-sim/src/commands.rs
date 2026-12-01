use mandrake_common::Stop;
use mandrake_math::engine::trig_tables;
use mandrake_rec::command::CommandPacket;
use mandrake_rec::m3::{M3Command, decode_m3_command};

use crate::M3Sim;
use crate::formations::set_monster_waypoints;
use crate::monsters::{
    ACTION_ACTION_16, MONS_FLAG_HAS_TARGET, MONS_FLAG_INACTIVE, MONS_FLAG_STOP,
    MONS_FLAG_UNCONTROLLABLE, MONS_FLAG_USER_CONTROLLED, distance_2d, make_monster_celebrate,
    make_monster_taunt, set_monster_activate_object_index, set_monster_pick_up_object_index,
};
use crate::physics::{OBJ_FLAG_INACTIVE, m3_arctangent as arctangent};

pub const SITE_SYNC_MISMATCH: u32 = 100;

pub const GENERAL_ACTION_STOP: u16 = 0;
pub const GENERAL_ACTION_SCATTER: u16 = 1;
pub const GENERAL_ACTION_RETREAT: u16 = 2;
pub const GENERAL_ACTION_SPECIAL: u16 = 3;
pub const GENERAL_ACTION_GUARD: u16 = 4;
pub const GENERAL_ACTION_TAUNT: u16 = 5;
pub const GENERAL_ACTION_CELEBRATE: u16 = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum M3PlayerCommand {
    Move {
        unit_ids: Vec<i16>,
        waypoints: Vec<(i32, i32)>,
        formation: i16,
        facing: Option<u16>,
    },
    Attack {
        unit_ids: Vec<i16>,
        target_ids: Vec<i16>,
    },
    AttackLocation {
        unit_ids: Vec<i16>,
        target: [i32; 3],
        special: bool,
    },
    Stop {
        unit_ids: Vec<i16>,
    },
    Scatter {
        unit_ids: Vec<i16>,
    },
    Guard {
        unit_ids: Vec<i16>,
    },
    Formation {
        unit_ids: Vec<i16>,
        formation: i16,
    },
    Retreat {
        unit_ids: Vec<i16>,
    },
    Special {
        unit_ids: Vec<i16>,
        target_id: Option<i16>,
        target_pos: Option<[i32; 3]>,
    },
}

impl M3Sim {
    pub fn push_player_command(&mut self, cmd: M3PlayerCommand) {
        self.pending_player_commands.push(cmd);
    }

    pub fn push_command(&mut self, cmd: M3PlayerCommand) {
        self.push_player_command(cmd);
    }

    pub(crate) fn execute_player_command(&mut self, cmd: M3PlayerCommand) {
        match cmd {
            M3PlayerCommand::Move {
                unit_ids,
                waypoints,
                formation,
                facing,
            } => self.issue_move(&unit_ids, &waypoints, formation, facing),
            M3PlayerCommand::Attack {
                unit_ids,
                target_ids,
            } => self.issue_attack(&unit_ids, &target_ids),
            M3PlayerCommand::AttackLocation {
                unit_ids,
                target,
                special,
            } => self.issue_attack_location(&unit_ids, target, special),
            M3PlayerCommand::Stop { unit_ids } => self.issue_stop(&unit_ids),
            M3PlayerCommand::Scatter { unit_ids } => self.issue_scatter(&unit_ids),
            M3PlayerCommand::Guard { unit_ids } => self.issue_guard(&unit_ids),
            M3PlayerCommand::Formation {
                unit_ids,
                formation,
            } => self.issue_formation(&unit_ids, formation),
            M3PlayerCommand::Retreat { unit_ids } => self.issue_retreat(&unit_ids),
            M3PlayerCommand::Special {
                unit_ids,
                target_id,
                target_pos,
            } => self.issue_special(&unit_ids, target_id, target_pos),
        }
    }

    pub(crate) fn execute_tick_commands(&mut self) -> Result<(), Stop> {
        let queued = std::mem::take(&mut self.pending_player_commands);
        for cmd in queued {
            self.execute_player_command(cmd);
        }
        let tick = self.tick;
        let mut idx = self.next_command_block;
        while idx < self.data.film.tick_commands.len() {
            let tc_tick = self.data.film.tick_commands[idx].tick;
            if tc_tick > tick {
                break;
            }
            if tc_tick == tick {
                let cmds = std::mem::take(&mut self.data.film.tick_commands[idx].commands);
                let mut res = Ok(());
                for cmd in &cmds {
                    if let Err(e) = self.execute_command(cmd) {
                        res = Err(e);
                        break;
                    }
                }
                self.data.film.tick_commands[idx].commands = cmds;
                res?;
            }
            idx += 1;
        }
        self.next_command_block = idx;
        Ok(())
    }

    pub fn execute_command(&mut self, cmd: &CommandPacket) -> Result<(), Stop> {
        let Some(decoded) = decode_m3_command(cmd) else {
            return Ok(());
        };
        self.execute_decoded_command(cmd.player_index, decoded)
    }

    fn execute_decoded_command(
        &mut self,
        player_index: u8,
        decoded: M3Command,
    ) -> Result<(), Stop> {
        match decoded {
            M3Command::Sync(sync) => {
                if self.sync_tick == sync.snapshot_tick {
                    if self.sync_seed != sync.random_seed {
                        return Err(Stop::new(
                            SITE_SYNC_MISMATCH,
                            format!(
                                "out of sync at tick {} (snapshot tick {}): sim rng {:#010x} != film {:#010x}",
                                self.tick, sync.snapshot_tick, self.sync_seed, sync.random_seed
                            ),
                        ));
                    }
                    self.sync_checks_passed += 1;
                }
                self.last_sync_tick = Some(self.tick);
                Ok(())
            }
            M3Command::Movement(mv) => {
                let monster_indices = self.take_player_command_subjects(&mv.unit_ids);
                let points: Vec<(i32, i32)> = mv.waypoints.iter().map(|wp| (wp.x, wp.y)).collect();
                let player_def = self
                    .player_formations
                    .get(usize::from(player_index))
                    .copied();
                crate::formations::execute_movement_command_with_def(
                    &self.data,
                    &mut self.objects,
                    &mut self.monsters,
                    &monster_indices,
                    &points,
                    mv.flags,
                    mv.formation,
                    mv.facing as u16,
                    None,
                    player_def,
                );
                Ok(())
            }
            M3Command::Target(tgt) => {
                let attackers = self.take_player_command_subjects(&tgt.unit_ids);
                let targets = self.resolve_alive_units(tgt.target_ids.iter().map(|&id| id as i16));
                self.apply_target_command(&attackers, &targets, tgt.flags);
                Ok(())
            }
            M3Command::AttackLocation(loc) => {
                let attackers = self.take_player_command_subjects(&loc.unit_ids);
                self.apply_attack_location_command(
                    &attackers,
                    [loc.target_x, loc.target_y, loc.target_z],
                    u32::from(loc.flags),
                );
                Ok(())
            }
            M3Command::General(general) => {
                let units = self.take_player_command_subjects(&general.unit_ids);
                self.apply_general_command(general.action, &units);
                Ok(())
            }
            M3Command::PickUp(pu) => {
                let units = self.take_player_command_subjects(&pu.unit_ids);
                if let Some(obj_idx) =
                    self.resolve_command_object(pu.object_index, pu.object_identifier)
                {
                    for mi in units {
                        set_monster_pick_up_object_index(
                            &self.data,
                            &mut self.objects,
                            &mut self.monsters,
                            mi,
                            obj_idx,
                        );
                    }
                }
                Ok(())
            }
            M3Command::ObjectActivation(oa) => {
                let units = self.take_player_command_subjects(&oa.unit_ids);
                if let Some(obj_idx) =
                    self.resolve_command_object(oa.object_index, oa.object_identifier)
                {
                    let activate = (oa.flags & 1) != 0;
                    for mi in units {
                        set_monster_activate_object_index(
                            &mut self.objects,
                            &mut self.monsters,
                            mi,
                            obj_idx,
                            activate,
                        );
                    }
                }
                Ok(())
            }
            M3Command::Rename(_) => Ok(()),
            M3Command::Rotation(rot) => {
                let units = self.take_player_command_subjects(&rot.unit_ids);
                self.apply_rotation_command(
                    &units,
                    rot.flags,
                    rot.delta_angle,
                    rot.pivot_x,
                    rot.pivot_y,
                );
                Ok(())
            }
            M3Command::SyncFormation(fields) => {
                let pidx = usize::from(player_index);
                if pidx < self.player_formations.len() {
                    self.player_formations[pidx] =
                        crate::formations::FormationDefinition { fields };
                }
                Ok(())
            }
            M3Command::Other(_) => Ok(()),
        }
    }

    fn resolve_command_object(&self, object_index: i16, object_identifier: i16) -> Option<usize> {
        if object_index >= 0 {
            let idx = object_index as usize;
            if let Some(obj) = self.objects.get(idx)
                && (obj.flags & OBJ_FLAG_INACTIVE) == 0
                && object_identifier != 0
                && obj.identifier == object_identifier
            {
                return Some(idx);
            }
        }
        if object_identifier != 0
            && let Some(idx) = self.objects.iter().position(|o| {
                o.identifier == object_identifier && (o.flags & OBJ_FLAG_INACTIVE) == 0
            })
        {
            return Some(idx);
        }
        if object_index >= 0 {
            let idx = object_index as usize;
            if let Some(obj) = self.objects.get(idx)
                && (obj.flags & OBJ_FLAG_INACTIVE) == 0
            {
                return Some(idx);
            }
        }
        None
    }

    fn take_player_command_subjects(&mut self, unit_ids: &[u16]) -> Vec<usize> {
        let resolved = self.resolve_alive_units(unit_ids.iter().map(|&id| id as i16));
        self.filter_controllable_subjects(resolved)
    }

    fn take_player_command_subjects_i16(&mut self, unit_ids: &[i16]) -> Vec<usize> {
        let resolved = self.resolve_alive_units(unit_ids.iter().copied());
        self.filter_controllable_subjects(resolved)
    }

    fn filter_controllable_subjects(&mut self, resolved: Vec<usize>) -> Vec<usize> {
        let mut accepted = Vec::with_capacity(resolved.len());
        for mi in resolved {
            let m = &mut self.monsters[mi];
            let mut ok = (m.flags2 & 0x4100) == 0;
            if (m.flags & MONS_FLAG_UNCONTROLLABLE) == 0 && m.action != ACTION_ACTION_16 {
                m.flags |= MONS_FLAG_USER_CONTROLLED;
            } else {
                ok = false;
            }
            m.map_action_index = None;
            if ok {
                accepted.push(mi);
            }
        }
        accepted
    }

    fn resolve_alive_units(&self, unit_ids: impl IntoIterator<Item = i16>) -> Vec<usize> {
        unit_ids
            .into_iter()
            .filter_map(|uid| {
                self.monsters.iter().position(|m| {
                    m.identifier == uid && m.alive && (m.flags & MONS_FLAG_INACTIVE) == 0
                })
            })
            .collect()
    }

    fn command_monster_to_attack(&mut self, mi: usize, cmd_flags: u16, target: Option<usize>) {
        if (self.monsters[mi].flags2 & 0x8000) != 0 {
            return;
        }
        let orig_fl = self.monsters[mi].flags;
        if (cmd_flags & 0x04) != 0
            && (orig_fl & MONS_FLAG_HAS_TARGET) != 0
            && (orig_fl & 0x2000_0000) != 0
        {
            return;
        }
        let oi = self.monsters[mi].object_index;
        self.objects[oi].flags &= !0x0080_0000;
        self.monsters[mi].flags2 &= 0xfffc_f9ff;
        if let Some(ti) = target {
            let mut fl = orig_fl & 0x7f07_bf6f;
            if (orig_fl & MONS_FLAG_HAS_TARGET) == 0 || self.monsters[mi].target != Some(ti) {
                fl = (orig_fl & 0x5f06_be6f) | 0x8020;
            }
            fl |= 0x0f;
            if (cmd_flags & 0x01) != 0 {
                fl |= 0x0020_0000;
            }
            if (cmd_flags & 0x02) != 0 {
                fl |= 0x0080_0000;
            }
            self.monsters[mi].flags = fl;
            self.monsters[mi].target = Some(ti);
            self.monsters[mi].special_requested = (cmd_flags & 0x02) != 0;
        } else {
            self.monsters[mi].flags = orig_fl & 0x7f07_bf67;
            self.monsters[mi].target = None;
            self.monsters[mi].special_requested = false;
        }
        self.monsters[mi].attack_target_pos = None;
        self.monsters[mi].guard_pos = None;
        self.monsters[mi].waypoint_count = 0;
    }

    fn apply_target_command(&mut self, attackers: &[usize], targets: &[usize], cmd_flags: u16) {
        if attackers.is_empty() || targets.is_empty() {
            return;
        }
        let mut sx = 0i64;
        let mut sy = 0i64;
        for &mi in attackers {
            let o = &self.objects[self.monsters[mi].object_index];
            sx += i64::from(o.x);
            sy += i64::from(o.y);
        }
        let n = attackers.len() as i64;
        let cx = (sx / n) as i32;
        let cy = (sy / n) as i32;

        if (cmd_flags & 0x08) != 0 {
            let mut best_target: Option<(i32, usize)> = None;
            for &ti in targets {
                let to = &self.objects[self.monsters[ti].object_index];
                let dx = to.x.wrapping_sub(cx);
                let dy = to.y.wrapping_sub(cy);
                if dx < 0x7800 && dy < 0x7800 {
                    let dsq = dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy));
                    if best_target.is_none_or(|(bd, _)| dsq < bd) {
                        best_target = Some((dsq, ti));
                    }
                }
            }
            let chosen = best_target.map(|(_, ti)| ti);
            for &mi in attackers {
                if (cmd_flags & 0x10) == 0 || (self.monsters[mi].flags & 0x18) == 0 {
                    self.command_monster_to_attack(mi, cmd_flags, chosen);
                }
            }
            return;
        }

        let mut sorted_targets: Vec<(i32, usize)> = targets
            .iter()
            .copied()
            .map(|ti| {
                let to = &self.objects[self.monsters[ti].object_index];
                let dx = to.x.wrapping_sub(cx);
                let dy = to.y.wrapping_sub(cy);
                let dsq = dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy));
                (dsq, ti)
            })
            .collect();
        sorted_targets.sort_by_key(|&(dsq, _)| dsq);

        let mut used = vec![false; attackers.len()];
        let mut remaining = attackers.len();
        if (cmd_flags & 0x10) != 0 {
            for (i, &mi) in attackers.iter().enumerate() {
                if (self.monsters[mi].flags & 0x18) != 0 {
                    used[i] = true;
                    remaining -= 1;
                }
            }
        }

        while remaining > 0 {
            let prev_remaining = remaining;
            for &(_, ti) in &sorted_targets {
                if remaining == 0 {
                    break;
                }
                let to = &self.objects[self.monsters[ti].object_index];
                let mut best_subj: Option<(i32, usize)> = None;
                for (i, &mi) in attackers.iter().enumerate() {
                    if used[i] {
                        continue;
                    }
                    let mo = &self.objects[self.monsters[mi].object_index];
                    let dx = to.x.wrapping_sub(mo.x);
                    let dy = to.y.wrapping_sub(mo.y);
                    let dsq = dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy));
                    if best_subj.is_none_or(|(bd, _)| dsq < bd) {
                        best_subj = Some((dsq, i));
                    }
                }
                if let Some((_, idx_s)) = best_subj {
                    let mi = attackers[idx_s];
                    used[idx_s] = true;
                    remaining -= 1;
                    self.command_monster_to_attack(mi, cmd_flags, Some(ti));
                }
            }
            if remaining == prev_remaining {
                break;
            }
        }
    }

    fn apply_attack_location_command(
        &mut self,
        attackers: &[usize],
        pos: [i32; 3],
        cmd_flags: u32,
    ) {
        let special = (cmd_flags & 0x1) != 0;
        let flag2 = (cmd_flags & 0x2) != 0;
        let target_pos = [pos[0], pos[1], i32::from(pos[2] as i16)];
        for &mi in attackers {
            if (self.monsters[mi].flags2 & 0x8000) != 0 {
                continue;
            }
            let cur_fl = self.monsters[mi].flags;
            if (cur_fl & 0x11) == 0x11
                && (self.monsters[mi]
                    .attack_target_pos
                    .is_some_and(|p| p[0] == target_pos[0] && p[1] == target_pos[1])
                    || (cur_fl & 0x4) != 0)
                && ((cur_fl & 0x0080_0000) != 0) == special
                && ((cur_fl & 0x200) != 0) == flag2
            {
                continue;
            }
            let oi = self.monsters[mi].object_index;
            self.objects[oi].flags &= !0x0080_0000;
            self.monsters[mi].attack_target_pos = Some(target_pos);
            self.monsters[mi].guard_pos = None;
            self.monsters[mi].special_requested = special;
            let cleared = cur_fl & 0x7f06_bf77;
            self.monsters[mi].flags = if special {
                cleared | 0x0080_8037
            } else {
                cleared | 0x8037
            };
            if flag2 {
                self.monsters[mi].flags2 = (self.monsters[mi].flags2 & 0xfffc_fbff) | 0x200;
            } else {
                self.monsters[mi].flags2 &= 0xfffc_f9ff;
            }
            self.monsters[mi].waypoint_count = 0;
        }
    }

    fn apply_general_command(&mut self, action: u16, units: &[usize]) {
        if units.is_empty() {
            return;
        }
        match action {
            GENERAL_ACTION_STOP => {
                self.apply_stop_flags(units, true, false, false);
            }
            GENERAL_ACTION_SCATTER => {
                let n = units.len() as i64;
                let (mut sx, mut sy) = (0i64, 0i64);
                for &mi in units {
                    let o = &self.objects[self.monsters[mi].object_index];
                    sx += i64::from(o.x);
                    sy += i64::from(o.y);
                }
                let cx = (sx / n) as i32;
                let cy = (sy / n) as i32;
                let max_x = ((i32::from(self.data.mesh.mesh.cell_width) - 1) * 0x200).max(0);
                let max_y = ((i32::from(self.data.mesh.mesh.cell_height) - 1) * 0x200).max(0);
                let t = trig_tables();

                for &mi in units {
                    let o = &self.objects[self.monsters[mi].object_index];
                    let angle = arctangent(o.x.wrapping_sub(cx), o.y.wrapping_sub(cy));
                    let tidx = (((i32::from(angle) + 0x20) & 0xffff) >> 6) as usize;
                    let dest_x = (((i32::from(t.cosine[tidx]) << 11) >> 14).wrapping_add(o.x))
                        .clamp(0, max_x);
                    let dest_y =
                        (((i32::from(t.sine[tidx]) << 11) >> 14).wrapping_add(o.y)).clamp(0, max_y);
                    set_monster_waypoints(
                        &mut self.objects,
                        &mut self.monsters,
                        mi,
                        &[[dest_x, dest_y]],
                        0,
                        angle,
                    );
                }
            }
            GENERAL_ACTION_RETREAT => {
                for &mi in units {
                    if let Some((rx, ry, facing)) = crate::map_actions::find_retreat_destination(
                        mi,
                        None,
                        &self.data,
                        &self.objects,
                        &self.monsters,
                    ) {
                        set_monster_waypoints(
                            &mut self.objects,
                            &mut self.monsters,
                            mi,
                            &[[rx, ry]],
                            0,
                            facing,
                        );
                    }
                }
            }
            GENERAL_ACTION_SPECIAL => {
                self.apply_stop_flags(units, false, false, true);
                for &mi in units {
                    self.monsters[mi].special_requested = true;
                }
            }
            GENERAL_ACTION_GUARD => {
                self.apply_stop_flags(units, false, true, false);
                for &mi in units {
                    let o = &self.objects[self.monsters[mi].object_index];
                    self.monsters[mi].guard_pos = Some([o.x, o.y]);
                }
            }
            GENERAL_ACTION_TAUNT => {
                for &mi in units {
                    make_monster_taunt(
                        &self.data,
                        &mut self.rng,
                        &mut self.objects,
                        &mut self.monsters,
                        mi,
                    );
                }
            }
            GENERAL_ACTION_CELEBRATE => {
                for &mi in units {
                    make_monster_celebrate(
                        &self.data,
                        &mut self.rng,
                        &mut self.objects,
                        &mut self.monsters,
                        mi,
                    );
                }
            }
            _ => {}
        }
    }

    fn apply_stop_flags(&mut self, units: &[usize], stop_hold: bool, guard: bool, special: bool) {
        for &mi in units {
            let mut flags = self.monsters[mi].flags;
            if stop_hold {
                flags |= 0x0040_0000 | MONS_FLAG_STOP;
            } else {
                flags = (flags & !0x0040_0000) | MONS_FLAG_STOP;
            }
            let is_melee = self
                .data
                .monster_defs
                .get(&self.monsters[mi].monster_tag)
                .is_some_and(|d| d.monster_class() == 0);
            if is_melee {
                if guard {
                    flags |= 0x8000_0000;
                } else {
                    flags &= !0x8000_0000;
                }
            }
            if special {
                flags |= 0x0080_0000;
            } else {
                flags &= !0x0080_0000;
            }
            self.monsters[mi].flags = flags;
            self.monsters[mi].special_requested = special;
        }
    }

    fn apply_rotation_command(
        &mut self,
        units: &[usize],
        flags: u16,
        delta_angle: i16,
        pivot_x: i32,
        pivot_y: i32,
    ) {
        let t = trig_tables();
        let delta = delta_angle as u16;
        for &mi in units {
            let (origin_x, origin_y, new_facing) = if self.monsters[mi].waypoint_count == 0 {
                let o = &self.objects[self.monsters[mi].object_index];
                (o.x, o.y, o.facing.wrapping_add(delta))
            } else {
                let wp_idx = self.monsters[mi].waypoint_index.max(0) as usize;
                let wp = self.monsters[mi]
                    .waypoints
                    .get(wp_idx)
                    .copied()
                    .unwrap_or_else(|| {
                        let o = &self.objects[self.monsters[mi].object_index];
                        [o.x, o.y]
                    });
                (
                    wp[0],
                    wp[1],
                    self.monsters[mi].goal_facing.wrapping_add(delta),
                )
            };
            self.monsters[mi].formation_facing = new_facing;
            let dist = distance_2d(pivot_x, pivot_y, origin_x, origin_y);
            let ang = arctangent(
                origin_x.wrapping_sub(pivot_x),
                origin_y.wrapping_sub(pivot_y),
            );
            let tidx = (((i32::from(delta) + 0x20 + i32::from(ang)) & 0xffff) >> 6) as usize;
            let dest_x =
                (i32::from(t.cosine[tidx]).wrapping_mul(dist) / 0x4000).wrapping_add(pivot_x);
            let dest_y =
                (i32::from(t.sine[tidx]).wrapping_mul(dist) / 0x4000).wrapping_add(pivot_y);
            set_monster_waypoints(
                &mut self.objects,
                &mut self.monsters,
                mi,
                &[[dest_x, dest_y]],
                flags,
                new_facing,
            );
        }
    }

    pub fn issue_move(
        &mut self,
        unit_ids: &[i16],
        waypoints: &[(i32, i32)],
        formation: i16,
        facing: Option<u16>,
    ) {
        let monster_indices = self.take_player_command_subjects_i16(unit_ids);
        let mut flags = 0x8u16;
        let f = if let Some(angle) = facing {
            flags |= 0x10;
            angle
        } else {
            0
        };
        crate::formations::execute_movement_command(
            &self.data,
            &mut self.objects,
            &mut self.monsters,
            &monster_indices,
            waypoints,
            flags,
            formation,
            f,
            None,
        );
    }

    pub fn issue_formation(&mut self, unit_ids: &[i16], formation: i16) {
        let monster_indices = self.take_player_command_subjects_i16(unit_ids);
        if monster_indices.is_empty() {
            return;
        }
        let facing = self.objects[self.monsters[monster_indices[0]].object_index].facing;
        crate::formations::execute_movement_command(
            &self.data,
            &mut self.objects,
            &mut self.monsters,
            &monster_indices,
            &[],
            0x58,
            formation,
            facing,
            None,
        );
    }

    pub fn issue_attack(&mut self, unit_ids: &[i16], target_ids: &[i16]) {
        let attackers = self.take_player_command_subjects_i16(unit_ids);
        let targets = self.resolve_alive_units(target_ids.iter().copied());
        self.apply_target_command(&attackers, &targets, 0);
    }

    pub fn issue_attack_location(&mut self, unit_ids: &[i16], target: [i32; 3], special: bool) {
        let attackers = self.take_player_command_subjects_i16(unit_ids);
        self.apply_attack_location_command(&attackers, target, u32::from(special));
    }

    pub fn issue_stop(&mut self, unit_ids: &[i16]) {
        let units = self.take_player_command_subjects_i16(unit_ids);
        self.apply_general_command(GENERAL_ACTION_STOP, &units);
    }

    pub fn issue_scatter(&mut self, unit_ids: &[i16]) {
        let units = self.take_player_command_subjects_i16(unit_ids);
        self.apply_general_command(GENERAL_ACTION_SCATTER, &units);
    }

    pub fn issue_guard(&mut self, unit_ids: &[i16]) {
        let units = self.take_player_command_subjects_i16(unit_ids);
        self.apply_general_command(GENERAL_ACTION_GUARD, &units);
    }

    pub fn issue_retreat(&mut self, unit_ids: &[i16]) {
        let units = self.take_player_command_subjects_i16(unit_ids);
        self.apply_general_command(GENERAL_ACTION_RETREAT, &units);
    }

    pub fn issue_special(
        &mut self,
        unit_ids: &[i16],
        target_id: Option<i16>,
        target_pos: Option<[i32; 3]>,
    ) {
        let units = self.take_player_command_subjects_i16(unit_ids);
        if let Some(tid) = target_id {
            let targets = self.resolve_alive_units([tid]);
            self.apply_target_command(&units, &targets, 0x02);
        } else if let Some(pos) = target_pos {
            self.apply_attack_location_command(&units, pos, 1);
        } else {
            self.apply_general_command(GENERAL_ACTION_SPECIAL, &units);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandrake_common::FourCC;
    use mandrake_rec::m3::{
        M3_WIRE_GENERAL, M3_WIRE_OBJECT_ACTIVATION, M3_WIRE_PICK_UP, M3_WIRE_RENAME,
        M3_WIRE_ROTATION,
    };

    use crate::monsters::{
        ACTION_CELEBRATING, ACTION_DEAD, ACTION_DYING, ACTION_STANDING, ACTION_TAUNTING,
        MONS_FLAG_FACE_GOAL, MONS_FLAG_MAP_ACTION_MOVE, MONS_FLAG_PICKUP_GOAL,
        MONS_FLAG_RECALC_PATH,
    };

    fn load_test_sim() -> Option<M3Sim> {
        let dir = crate::m3_dir();
        if !dir.join("tags/small.tag").is_file() {
            return None;
        }
        Some(M3Sim::new_solo_from_dir(&dir, FourCC(*b"01yu"), 2, 0x1234_5678).expect("solo sim"))
    }

    fn first_controllable_monster(sim: &M3Sim) -> usize {
        sim.monsters
            .iter()
            .position(|m| {
                m.alive
                    && (m.flags & (MONS_FLAG_INACTIVE | MONS_FLAG_UNCONTROLLABLE)) == 0
                    && (m.flags2 & 0x4100) == 0
            })
            .expect("controllable monster")
    }

    #[test]
    fn rotation_wire_id_rotates_around_pivot_and_rename_is_noop() {
        let Some(mut sim) = load_test_sim() else {
            return;
        };
        let mi = first_controllable_monster(&sim);
        let uid = sim.monsters[mi].identifier as u16;
        let oi = sim.monsters[mi].object_index;
        sim.objects[oi].x = 5096;
        sim.objects[oi].y = 4096;
        sim.objects[oi].facing = 0x1000;
        sim.monsters[mi].waypoint_count = 0;
        sim.monsters[mi].waypoints.clear();
        sim.monsters[mi].action = ACTION_STANDING;

        let seed_before = sim.rng.state();

        let mut rename_raw = Vec::new();
        rename_raw.extend_from_slice(&uid.to_be_bytes());
        rename_raw.extend_from_slice(&4u16.to_be_bytes());
        rename_raw.extend_from_slice(b"Hero");
        let rename_pkt = CommandPacket::parse(1, 0, M3_WIRE_RENAME, &rename_raw);
        sim.execute_command(&rename_pkt).expect("rename noop");
        assert_eq!(sim.monsters[mi].waypoint_count, 0);
        assert_eq!(sim.rng.state(), seed_before);

        let mut rot_raw = Vec::new();
        rot_raw.extend_from_slice(&0u16.to_be_bytes());
        rot_raw.extend_from_slice(&0x4000i16.to_be_bytes());
        rot_raw.extend_from_slice(&4096i32.to_be_bytes());
        rot_raw.extend_from_slice(&4096i32.to_be_bytes());
        rot_raw.extend_from_slice(&1i16.to_be_bytes());
        rot_raw.extend_from_slice(&uid.to_be_bytes());
        let rot_pkt = CommandPacket::parse(2, 0, M3_WIRE_ROTATION, &rot_raw);
        sim.execute_command(&rot_pkt).expect("rotation");

        assert_eq!(sim.rng.state(), seed_before);
        assert_eq!(sim.monsters[mi].action, ACTION_STANDING);
        assert_eq!(sim.monsters[mi].formation_facing, 0x5000);
        assert_eq!(sim.monsters[mi].goal_facing, 0x5000);
        assert_eq!(sim.monsters[mi].waypoint_count, 1);
        assert!((sim.monsters[mi].waypoints[0][0] - 4096).abs() <= 4);
        assert!((sim.monsters[mi].waypoints[0][1] - 5096).abs() <= 4);
        assert_eq!(
            sim.monsters[mi].flags
                & (MONS_FLAG_RECALC_PATH | MONS_FLAG_FACE_GOAL | MONS_FLAG_MAP_ACTION_MOVE),
            MONS_FLAG_RECALC_PATH | MONS_FLAG_FACE_GOAL | MONS_FLAG_MAP_ACTION_MOVE
        );

        let rot_pkt2 = CommandPacket::parse(3, 0, M3_WIRE_ROTATION, &rot_raw);
        sim.execute_command(&rot_pkt2).expect("rotation from wp");
        assert_eq!(sim.monsters[mi].formation_facing, 0x9000);
        assert_eq!(sim.monsters[mi].goal_facing, 0x9000);
        assert!((sim.monsters[mi].waypoints[0][0] - 3096).abs() <= 4);
        assert!((sim.monsters[mi].waypoints[0][1] - 4096).abs() <= 4);
    }

    #[test]
    fn pick_up_and_object_activation_wire_commands_update_monster_state() {
        let Some(mut sim) = load_test_sim() else {
            return;
        };
        let mi = first_controllable_monster(&sim);
        let uid = sim.monsters[mi].identifier as u16;

        let target_oi = sim
            .objects
            .iter()
            .position(|o| o.owner_type == 1 && (o.flags & OBJ_FLAG_INACTIVE) == 0)
            .expect("scenery object");
        sim.objects[target_oi].identifier = 777;
        sim.objects[target_oi].flags |= 0x10_0000;

        let mut pickup_raw = Vec::new();
        pickup_raw.extend_from_slice(&0u16.to_be_bytes());
        pickup_raw.extend_from_slice(&0u16.to_be_bytes());
        pickup_raw.extend_from_slice(&(target_oi as i16).to_be_bytes());
        pickup_raw.extend_from_slice(&777i16.to_be_bytes());
        pickup_raw.extend_from_slice(&1i16.to_be_bytes());
        pickup_raw.extend_from_slice(&uid.to_be_bytes());
        let pickup_pkt = CommandPacket::parse(1, 0, M3_WIRE_PICK_UP, &pickup_raw);
        sim.execute_command(&pickup_pkt).expect("pick up");

        assert_ne!(sim.monsters[mi].flags & MONS_FLAG_PICKUP_GOAL, 0);
        assert_eq!(sim.monsters[mi].pickup_object, Some(target_oi));
        assert_eq!(sim.monsters[mi].waypoint_count, 0);

        sim.objects[target_oi].activation_flags = 0x08;
        let mut act_raw = Vec::new();
        act_raw.extend_from_slice(&1u16.to_be_bytes());
        act_raw.extend_from_slice(&0u16.to_be_bytes());
        act_raw.extend_from_slice(&(target_oi as i16).to_be_bytes());
        act_raw.extend_from_slice(&777i16.to_be_bytes());
        act_raw.extend_from_slice(&1i16.to_be_bytes());
        act_raw.extend_from_slice(&uid.to_be_bytes());
        let act_pkt = CommandPacket::parse(2, 0, M3_WIRE_OBJECT_ACTIVATION, &act_raw);
        sim.execute_command(&act_pkt).expect("activate");

        assert_eq!(sim.monsters[mi].flags & MONS_FLAG_PICKUP_GOAL, 0);
        assert_eq!(sim.monsters[mi].flags2 & 0x30000, 0x10000);
        assert_eq!(sim.monsters[mi].pickup_object, Some(target_oi));

        sim.objects[target_oi].activation_flags = 0x30;
        act_raw[1] = 0;
        let deact_pkt = CommandPacket::parse(3, 0, M3_WIRE_OBJECT_ACTIVATION, &act_raw);
        sim.execute_command(&deact_pkt).expect("deactivate");

        assert_eq!(sim.monsters[mi].flags2 & 0x30000, 0x20000);
        assert_eq!(sim.monsters[mi].pickup_object, Some(target_oi));
    }

    #[test]
    fn scatter_retreat_taunt_and_celebrate_match_engine_rules() {
        let Some(mut sim) = load_test_sim() else {
            return;
        };
        let mut controllable: Vec<usize> = sim
            .monsters
            .iter()
            .enumerate()
            .filter_map(|(i, m)| {
                (m.alive
                    && (m.flags & (MONS_FLAG_INACTIVE | MONS_FLAG_UNCONTROLLABLE)) == 0
                    && (m.flags2 & 0x4100) == 0)
                    .then_some(i)
            })
            .take(2)
            .collect();
        assert_eq!(controllable.len(), 2);
        let m0 = controllable.remove(0);
        let m1 = controllable.remove(0);
        let uid0 = sim.monsters[m0].identifier as u16;
        let uid1 = sim.monsters[m1].identifier as u16;

        let o0 = sim.monsters[m0].object_index;
        let o1 = sim.monsters[m1].object_index;
        sim.objects[o0].x = 100;
        sim.objects[o0].y = 100;
        sim.objects[o0].flags |= 0x0080_0000;
        sim.objects[o1].x = 500;
        sim.objects[o1].y = 100;

        let mut scatter_raw = Vec::new();
        scatter_raw.extend_from_slice(&0u16.to_be_bytes());
        scatter_raw.extend_from_slice(&GENERAL_ACTION_SCATTER.to_be_bytes());
        scatter_raw.extend_from_slice(&2i16.to_be_bytes());
        scatter_raw.extend_from_slice(&uid0.to_be_bytes());
        scatter_raw.extend_from_slice(&uid1.to_be_bytes());
        let scatter_pkt = CommandPacket::parse(1, 0, M3_WIRE_GENERAL, &scatter_raw);
        sim.execute_command(&scatter_pkt).expect("scatter");

        assert_eq!(sim.monsters[m0].waypoint_count, 1);
        assert_eq!(sim.monsters[m0].waypoints[0][0], 0);
        assert_eq!(sim.monsters[m0].waypoints[0][1], 100);
        assert_eq!(sim.objects[o0].flags & 0x0080_0000, 0);
        assert_ne!(sim.monsters[m0].flags & MONS_FLAG_FACE_GOAL, 0);

        for (i, m) in sim.monsters.iter().enumerate() {
            if i != m0 {
                let oi = m.object_index;
                sim.objects[oi].x = 60000;
                sim.objects[oi].y = 60000;
            }
        }
        sim.monsters[m0].waypoint_count = 0;
        sim.monsters[m0].waypoints.clear();
        let mut retreat_raw = Vec::new();
        retreat_raw.extend_from_slice(&0u16.to_be_bytes());
        retreat_raw.extend_from_slice(&GENERAL_ACTION_RETREAT.to_be_bytes());
        retreat_raw.extend_from_slice(&1i16.to_be_bytes());
        retreat_raw.extend_from_slice(&uid0.to_be_bytes());
        let retreat_pkt = CommandPacket::parse(2, 0, M3_WIRE_GENERAL, &retreat_raw);
        sim.execute_command(&retreat_pkt).expect("retreat noop");
        assert_eq!(sim.monsters[m0].waypoint_count, 0);

        sim.objects[o1].x = 400;
        sim.objects[o1].y = 100;
        sim.objects[o1].flags |= crate::physics::OBJ_FLAG_COLLIDABLE;
        sim.execute_command(&retreat_pkt)
            .expect("retreat with nearby");
        assert_eq!(sim.monsters[m0].waypoint_count, 1);
        assert_ne!(sim.monsters[m0].flags & MONS_FLAG_FACE_GOAL, 0);

        sim.monsters[m0].action = ACTION_STANDING;
        sim.monsters[m1].action = ACTION_DYING;
        let seed_taunt = sim.rng.state();
        let mut taunt_raw = Vec::new();
        taunt_raw.extend_from_slice(&0u16.to_be_bytes());
        taunt_raw.extend_from_slice(&GENERAL_ACTION_TAUNT.to_be_bytes());
        taunt_raw.extend_from_slice(&2i16.to_be_bytes());
        taunt_raw.extend_from_slice(&uid0.to_be_bytes());
        taunt_raw.extend_from_slice(&uid1.to_be_bytes());
        let taunt_pkt = CommandPacket::parse(3, 0, M3_WIRE_GENERAL, &taunt_raw);
        sim.execute_command(&taunt_pkt).expect("taunt");
        assert_eq!(sim.monsters[m0].action, ACTION_TAUNTING);
        assert_eq!(sim.monsters[m1].action, ACTION_DYING);
        assert_ne!(sim.rng.state(), seed_taunt);

        sim.monsters[m0].action = ACTION_STANDING;
        sim.monsters[m1].action = ACTION_DEAD;
        let seed_celeb = sim.rng.state();
        let mut celeb_raw = Vec::new();
        celeb_raw.extend_from_slice(&0u16.to_be_bytes());
        celeb_raw.extend_from_slice(&GENERAL_ACTION_CELEBRATE.to_be_bytes());
        celeb_raw.extend_from_slice(&2i16.to_be_bytes());
        celeb_raw.extend_from_slice(&uid0.to_be_bytes());
        celeb_raw.extend_from_slice(&uid1.to_be_bytes());
        let celeb_pkt = CommandPacket::parse(4, 0, M3_WIRE_GENERAL, &celeb_raw);
        sim.execute_command(&celeb_pkt).expect("celebrate");
        assert_eq!(sim.monsters[m0].action, ACTION_CELEBRATING);
        assert_eq!(sim.monsters[m1].action, ACTION_DEAD);
        assert_ne!(sim.rng.state(), seed_celeb);
    }

    #[test]
    fn live_player_commands_enforce_controllability_and_sync_formation_fallback() {
        let Some(mut sim) = load_test_sim() else {
            return;
        };
        let mi = sim
            .monsters
            .iter()
            .position(|m| m.alive && m.team == 0)
            .expect("player monster");
        let uid = sim.monsters[mi].identifier;
        sim.monsters[mi].flags |= MONS_FLAG_UNCONTROLLABLE;
        sim.monsters[mi].waypoint_count = 0;
        sim.issue_move(&[uid], &[(8192, 8192)], 0, None);
        assert_eq!(sim.monsters[mi].waypoint_count, 0);

        sim.monsters[mi].flags &= !MONS_FLAG_UNCONTROLLABLE;
        sim.player_formations[0] = crate::formations::FormationDefinition { fields: [0; 20] };
        let mi2 = sim
            .monsters
            .iter()
            .enumerate()
            .position(|(idx, m)| idx != mi && m.alive && m.team == 0)
            .expect("second player monster");
        let uid2 = sim.monsters[mi2].identifier;
        sim.monsters[mi2].flags &= !MONS_FLAG_UNCONTROLLABLE;
        let prev_def = sim.data.formation_def;
        sim.data.formation_def = crate::formations::FormationDefinition { fields: [0; 20] };
        sim.issue_move(&[uid, uid2], &[(8192, 8192)], 3, None);
        sim.data.formation_def = prev_def;
        assert!(sim.monsters[mi].waypoint_count > 0);
        assert!(sim.monsters[mi2].waypoint_count > 0);
    }
}
