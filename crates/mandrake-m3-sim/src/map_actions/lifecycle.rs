use super::*;

impl MapActionRuntime {
    pub fn reset_action(&mut self, idx: usize, tick: i32, initial: bool, rng: &mut M3Rng) {
        let Some(act) = self.actions.get_mut(idx) else {
            return;
        };
        if initial {
            if act.record.flags & FLAG_TRIGGER_IMMEDIATELY != 0 {
                act.record.time = tick;
                return;
            }
        } else if act.record.flags & FLAG_RETRIGGER_IMMEDIATELY != 0 {
            act.record.time = tick;
            return;
        }
        let extra = if act.record.delay_range > 0 {
            rng.draw_scaled(SITE_MA_RESET_DELAY, act.record.delay_range)
        } else {
            0
        };
        act.record.time = tick + extra + act.record.delay;
    }

    pub fn activate_action(&mut self, idx: usize, tick: i32, rng: &mut M3Rng) {
        self.activate_action_depth(idx, tick, rng, 0);
    }

    pub(super) fn activate_action_depth(
        &mut self,
        idx: usize,
        tick: i32,
        rng: &mut M3Rng,
        depth: usize,
    ) {
        const MAX_ACTION_RECURSION_DEPTH: usize = 64;
        if depth >= MAX_ACTION_RECURSION_DEPTH {
            return;
        }
        let Some(act) = self.actions.get(idx) else {
            return;
        };
        if (act.record.flags & FLAG_ACTIVE) != 0 {
            return;
        }
        if (act.record.flags & FLAG_ACTIVATE_ONCE) != 0
            && (act.record.flags & FLAG_EVER_ACTIVATED) != 0
        {
            return;
        }
        let params: Vec<([u8; 4], Vec<i32>)> = act
            .record
            .parameters
            .iter()
            .filter(|p| &p.name.0 == b"acoa" || &p.name.0 == b"deoa")
            .map(|p| (p.name.0, p.values.clone()))
            .collect();
        for (name, vals) in params {
            for v in vals {
                if let Some(target) = self.find_by_id(v as u16) {
                    if &name == b"acoa" {
                        self.activate_action_depth(target, tick, rng, depth + 1);
                    } else {
                        self.deactivate_action_depth(target, tick, rng, depth + 1);
                    }
                }
            }
        }
        self.actions[idx].record.flags |= FLAG_ACTIVATED_MASK;
        self.reset_action(idx, tick, true, rng);
    }

    pub fn deactivate_action(&mut self, idx: usize, tick: i32, rng: &mut M3Rng) {
        self.deactivate_action_depth(idx, tick, rng, 0);
    }

    pub(super) fn deactivate_action_depth(
        &mut self,
        idx: usize,
        tick: i32,
        rng: &mut M3Rng,
        depth: usize,
    ) {
        const MAX_ACTION_RECURSION_DEPTH: usize = 64;
        if depth >= MAX_ACTION_RECURSION_DEPTH {
            return;
        }
        let Some(act) = self.actions.get(idx) else {
            return;
        };
        if (act.record.flags & FLAG_ACTIVE) == 0 {
            return;
        }
        let params: Vec<([u8; 4], Vec<i32>)> = act
            .record
            .parameters
            .iter()
            .filter(|p| &p.name.0 == b"acod" || &p.name.0 == b"deod")
            .map(|p| (p.name.0, p.values.clone()))
            .collect();
        for (name, vals) in params {
            for v in vals {
                if let Some(target) = self.find_by_id(v as u16) {
                    if &name == b"acod" {
                        self.activate_action_depth(target, tick, rng, depth + 1);
                    } else {
                        self.deactivate_action_depth(target, tick, rng, depth + 1);
                    }
                }
            }
        }
        self.actions[idx].record.flags &= !FLAG_ACTIVE;
    }

    pub(crate) fn set_action_success(&mut self, idx: usize, tick: i32, rng: &mut M3Rng) {
        self.set_action_success_depth(idx, tick, rng, 0);
    }

    pub(super) fn set_action_success_depth(
        &mut self,
        idx: usize,
        tick: i32,
        rng: &mut M3Rng,
        depth: usize,
    ) {
        const MAX_ACTION_RECURSION_DEPTH: usize = 64;
        if depth >= MAX_ACTION_RECURSION_DEPTH || idx >= self.actions.len() {
            return;
        }
        self.actions[idx].record.flags |= FLAG_SUCCEEDED;
        let params: Vec<([u8; 4], Vec<i32>)> = self.actions[idx]
            .record
            .parameters
            .iter()
            .filter(|p| &p.name.0 == b"acos" || &p.name.0 == b"deos")
            .map(|p| (p.name.0, p.values.clone()))
            .collect();
        for (name, vals) in params {
            for v in vals {
                if let Some(target) = self.find_by_id(v as u16) {
                    if &name == b"acos" {
                        self.activate_action_depth(target, tick, rng, depth + 1);
                    } else {
                        self.deactivate_action_depth(target, tick, rng, depth + 1);
                    }
                }
            }
        }
        if self.actions[idx].record.kind == 2 {
            self.deactivate_action_depth(idx, tick, rng, depth + 1);
        }
    }

    pub(super) fn set_action_failure(&mut self, idx: usize, tick: i32, rng: &mut M3Rng) {
        self.set_action_failure_depth(idx, tick, rng, 0);
    }

    pub(super) fn set_action_failure_depth(
        &mut self,
        idx: usize,
        tick: i32,
        rng: &mut M3Rng,
        depth: usize,
    ) {
        const MAX_ACTION_RECURSION_DEPTH: usize = 64;
        if depth >= MAX_ACTION_RECURSION_DEPTH || idx >= self.actions.len() {
            return;
        }
        self.actions[idx].record.flags &= !FLAG_SUCCEEDED;
        let params: Vec<([u8; 4], Vec<i32>)> = self.actions[idx]
            .record
            .parameters
            .iter()
            .filter(|p| &p.name.0 == b"acof" || &p.name.0 == b"deof")
            .map(|p| (p.name.0, p.values.clone()))
            .collect();
        for (name, vals) in params {
            for v in vals {
                if let Some(target) = self.find_by_id(v as u16) {
                    if &name == b"acof" {
                        self.activate_action_depth(target, tick, rng, depth + 1);
                    } else {
                        self.deactivate_action_depth(target, tick, rng, depth + 1);
                    }
                }
            }
        }
    }

    pub fn set_action_error(&mut self, idx: usize, tick: i32, rng: &mut M3Rng) {
        self.set_action_error_depth(idx, tick, rng, 0);
    }

    pub(super) fn set_action_error_depth(
        &mut self,
        idx: usize,
        tick: i32,
        rng: &mut M3Rng,
        depth: usize,
    ) {
        const MAX_ACTION_RECURSION_DEPTH: usize = 64;
        if depth >= MAX_ACTION_RECURSION_DEPTH {
            return;
        }
        let Some(act) = self.actions.get(idx) else {
            return;
        };
        let params: Vec<([u8; 4], Vec<i32>)> = act
            .record
            .parameters
            .iter()
            .filter(|p| &p.name.0 == b"acer" || &p.name.0 == b"deer")
            .map(|p| (p.name.0, p.values.clone()))
            .collect();
        for (name, vals) in params {
            for v in vals {
                if let Some(target) = self.find_by_id(v as u16) {
                    if &name == b"acer" {
                        self.activate_action_depth(target, tick, rng, depth + 1);
                    } else {
                        self.deactivate_action_depth(target, tick, rng, depth + 1);
                    }
                }
            }
        }
    }

    pub fn activate_initial(&mut self, tick: i32, rng: &mut M3Rng) {
        for i in 0..self.actions.len() {
            if self.actions[i].record.identifier != 0
                && (self.actions[i].record.flags & FLAG_INITIALLY_ACTIVE) != 0
            {
                self.activate_action(i, tick, rng);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn trigger_action(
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
        if self.trigger_stack.len() >= 4 || self.trigger_stack.contains(&idx) {
            return 0;
        }
        self.trigger_stack.push(idx);

        let mut can_run = true;
        let mut inhibited = false;
        let mut missing_prereq = false;
        let check_params: Vec<([u8; 4], Vec<u16>)> = self.actions[idx]
            .record
            .parameters
            .iter()
            .filter(|p| &p.name.0 == b"inhi" || &p.name.0 == b"prer")
            .map(|p| (p.name.0, p.values.iter().map(|&v| v as u16).collect()))
            .collect();
        for (name, ids) in &check_params {
            if !can_run {
                break;
            }
            if name == b"inhi" {
                if self.test_actions_succeeded(ids, true) {
                    can_run = false;
                    inhibited = true;
                }
            } else if name == b"prer" && !self.test_actions_succeeded(ids, true) {
                can_run = false;
                missing_prereq = true;
            }
        }

        if !can_run {
            let block_params: Vec<([u8; 4], Vec<u16>)> = self.actions[idx]
                .record
                .parameters
                .iter()
                .filter(|p| &p.name.0 == b"acin" || &p.name.0 == b"acmp")
                .map(|p| (p.name.0, p.values.iter().map(|&v| v as u16).collect()))
                .collect();
            for (name, ids) in block_params {
                if (&name == b"acin" && inhibited) || (&name == b"acmp" && missing_prereq) {
                    for id in ids {
                        if let Some(target) = self.find_by_id(id) {
                            self.activate_action(target, tick, rng);
                        }
                    }
                }
            }
            self.trigger_stack.pop();
            return 0;
        }

        let trig_params: Vec<([u8; 4], Vec<u16>)> = self.actions[idx]
            .record
            .parameters
            .iter()
            .filter(|p| &p.name.0 == b"acoe" || &p.name.0 == b"acot" || &p.name.0 == b"trsi")
            .map(|p| (p.name.0, p.values.iter().map(|&v| v as u16).collect()))
            .collect();
        for (name, ids) in trig_params {
            for id in ids {
                if let Some(target) = self.find_by_id(id) {
                    if &name == b"trsi" {
                        let _ = self.trigger_action(
                            target,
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
                        self.activate_action(target, tick, rng);
                    }
                }
            }
        }

        let res = self.execute_action(
            idx,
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
        self.trigger_stack.pop();
        res | 1
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_action(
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
        let tag = self.actions[idx].record.tag;
        let result = match tag {
            TAG_ACLI => self.execute_acli(idx, tick, rng),
            TAG_ASSA => self.execute_assa(idx, rng, objects, monsters, spatial_groups),
            TAG_ATTA => self.execute_attack_or_melee(idx, data, rng, objects, monsters),
            TAG_MECE => self.execute_mece(idx, data, objects, monsters),
            TAG_MELE => self.execute_mele(idx, data, objects, monsters, spatial_groups),
            TAG_MOMA => self.execute_moma(idx, data, objects, monsters, spatial_groups),
            TAG_MUNG => self.execute_mung(idx, tick, rng),
            TAG_CTRL => self.execute_ctrl_with_combat(
                idx,
                tick as u32,
                data,
                rng,
                objects,
                monsters,
                projectiles,
                Some(explosions),
                Some(team_stats),
                Some(mesh_effects),
                Some(fire),
                mons_counters,
                initializers,
            ),
            TAG_CHIC => execute_chic(&mut self.actions[idx], data, rng, objects, monsters),
            TAG_DEER => execute_deer(&mut self.actions[idx], data, rng, objects, monsters),
            TAG_ENDG => self.execute_endg(idx, tick, monsters),
            TAG_FADE => self.execute_fade(idx, tick),
            TAG_FOLL => self.execute_foll(idx, tick, data, rng, objects, monsters, spatial_groups),
            TAG_GENE => self.execute_gene(idx, data, rng, objects, monsters),
            TAG_GEOM => self.execute_geom(idx, data, rng, objects, monsters, projectiles),
            TAG_GIRL => self.execute_girl(idx, tick, data, rng, objects, monsters, spatial_groups),
            TAG_GUAR => self.execute_guar(
                idx,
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
            ),
            TAG_LEGI => self.execute_legi(idx, tick, data, rng, objects, monsters, spatial_groups),
            TAG_LOCK => self.execute_lock(
                idx,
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
            ),
            TAG_LOOK => self.execute_look(idx, objects, monsters, spatial_groups),
            TAG_OBAC => self.execute_obac(idx, objects, monsters),
            TAG_OBCO => self.execute_obco(idx, rng, objects),
            TAG_SKAN => self.execute_skan(idx, data, rng, objects, monsters),
            TAG_SNIF => self.execute_snif(idx, tick),
            TAG_SOAR => execute_soar(&mut self.actions[idx], data, rng, objects, monsters),
            TAG_SOUN => self.execute_soun(idx, tick, data, objects, monsters),
            TAG_SPWN => self.execute_spwn(
                idx,
                data,
                rng,
                objects,
                monsters,
                projectiles,
                mons_counters,
            ),
            TAG_SUIC => self.execute_suic(
                idx,
                tick,
                data,
                rng,
                objects,
                monsters,
                projectiles,
                mons_counters,
                spatial_groups,
            ),
            TAG_SURR => self.execute_surr(idx, tick, data, rng, objects, monsters, spatial_groups),
            TAG_SWSC => self.execute_swsc(idx, data, rng, objects),
            TAG_TUNI => self.execute_tuni(idx, data, rng, objects, monsters),
            TAG_WAND => self.execute_wand(idx, rng, objects, monsters),
            TAG_MEAN => self.execute_mean(idx, tick, data, rng, objects, monsters),
            TAG_MOVE => self.execute_move(idx, data, objects, monsters),
            TAG_OBMO => self.execute_obmo(idx, tick),
            TAG_PART => {
                let mut touched = false;
                if self.param_flag(idx, b"swit") {
                    if let (Some(def), Some(clock)) =
                        (data.particle_clock_def, particle_clock.as_mut())
                    {
                        clock.start_transition(def, rng);
                    }
                    touched = true;
                }
                if let Some(mult_fixed) = self.param_first(idx, b"mult") {
                    let mult = (mult_fixed >> 8) as i16;
                    self.particle_density_mult = mult;
                    data.particle_density_mult = mult;
                    touched = true;
                } else if self.param_flag(idx, b"mult") {
                    touched = true;
                }
                if touched { 2 } else { 0 }
            }
            TAG_PLAT => self.execute_plat(
                idx,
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
            ),
            TAG_PLMO => self.execute_plmo(idx, tick, data, rng, objects, monsters, spatial_groups),
            _ => 0,
        };
        self.actions[idx].record.flags &= !0xa0;
        result
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        tick: u32,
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
    ) {
        if tick != 0 && (tick & 7) != 3 {
            return;
        }
        if !self.initialized {
            self.activate_initial(tick as i32, rng);
            self.initialized = true;
        }
        self.monster_id_cache.clear();
        for (mi, m) in monsters.iter().enumerate() {
            if m.alive && m.identifier != 0 {
                self.monster_id_cache.entry(m.identifier).or_insert(mi);
            }
        }
        let needs_spatial_groups = !self.pending_attacks.is_empty()
            || self.actions.iter().any(|a| {
                a.record.identifier != 0
                    && (a.record.flags & FLAG_ACTIVE) != 0
                    && (tick as i32) >= a.record.time
                    && !matches!(
                        a.record.tag,
                        TAG_SOUN | TAG_FADE | TAG_SNIF | TAG_OBMO | TAG_ENDG | TAG_PART
                    )
            });
        let mut spatial_groups = if needs_spatial_groups {
            Some(build_spatial_groups(data, objects, monsters))
        } else {
            None
        };

        let n = self.actions.len();
        for idx in 0..n {
            if self.actions[idx].record.identifier == 0 {
                continue;
            }
            if self.actions[idx].record.flags & FLAG_ACTIVE == 0 {
                continue;
            }
            if (tick as i32) < self.actions[idx].record.time {
                continue;
            }

            let tag = self.actions[idx].record.tag;
            let sg_slice: &[SpatialGroup] = if matches!(
                tag,
                TAG_ASSA
                    | TAG_MELE
                    | TAG_MOMA
                    | TAG_FOLL
                    | TAG_GIRL
                    | TAG_GUAR
                    | TAG_LEGI
                    | TAG_LOCK
                    | TAG_LOOK
                    | TAG_SUIC
                    | TAG_SURR
                    | TAG_PLAT
                    | TAG_PLMO
            ) {
                spatial_groups
                    .get_or_insert_with(|| build_spatial_groups(data, objects, monsters))
                    .as_slice()
            } else {
                &[]
            };

            let result = self.trigger_action(
                idx,
                tick as i32,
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
                sg_slice,
            );

            if (result & 1) != 0 {
                if (result & 2) != 0 {
                    self.set_action_success(idx, tick as i32, rng);
                } else {
                    self.set_action_failure(idx, tick as i32, rng);
                }
            }

            let deactivate = match self.actions[idx].record.kind {
                0 => true,
                1 => (result & 1) != 0,
                2 => (result & 3) == 3,
                3 => false,
                4 => (result & 1) != 0 && (result & 2) == 0,
                _ => true,
            };
            if (result & 4) != 0 || deactivate {
                self.deactivate_action(idx, tick as i32, rng);
            } else {
                self.reset_action(idx, tick as i32, false, rng);
            }
        }

        if !self.pending_attacks.is_empty() {
            let batches = std::mem::take(&mut self.pending_attacks);
            let sg =
                spatial_groups.get_or_insert_with(|| build_spatial_groups(data, objects, monsters));
            assign_melee_targets(data, objects, monsters, &batches, sg);
        }
    }
}
