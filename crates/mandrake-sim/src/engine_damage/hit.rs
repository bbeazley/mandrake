use super::*;

pub(super) struct MonsterHitFinish<'a> {
    pub v: usize,
    pub unit_before: u32,
    pub hp_before: i32,
    pub seq_before: u64,
    pub owner: u32,
    pub definition: FourCC,
    pub damage: &'a DamageDefinition,
    pub info: &'a DamageInfo,
}

pub(super) struct HitEngageReaction<'a> {
    pub engage: bool,
    pub flee: bool,
    pub flags: u32,
    pub damage: &'a DamageDefinition,
    pub ai: HitAi,
}

#[derive(Clone, Copy)]
pub(super) struct HitAi {
    pub(super) class: i16,
    pub(super) engage_distance: i16,
    pub(super) vision: i16,
    pub(super) byte_198: u8,
}

#[derive(Clone, Copy)]
pub(super) struct HitMonsterDef {
    pub(super) flags: u32,
    pub(super) group_1a0: Option<FourCC>,
    pub(super) group_1e4: Option<FourCC>,
    pub(super) group_1e8: Option<FourCC>,
    pub(super) group_3c: Option<FourCC>,
    pub(super) w6c: i16,
    pub(super) w19e: i16,
    pub(super) w44: i16,
    pub(super) w46: u16,
    pub(super) w218: i16,
    pub(super) w21a: i16,
    pub(super) w1ba: i16,
    pub(super) w19c: i16,
    pub(super) ai: HitAi,
}

impl HitMonsterDef {
    pub(super) fn of(def: &crate::engine_rng::MonsterDefinition) -> Self {
        let raw = &def.ai.raw;
        Self {
            flags: def.flags,
            group_1a0: group_at(raw, 0x1a0),
            group_1e4: group_at(raw, 0x1e4),
            group_1e8: group_at(raw, 0x1e8),
            group_3c: group_at(raw, 0x3c),
            w6c: def.ai.word(0x6c),
            w19e: def.ai.word(0x19e),
            w44: def.ai.word(0x44),
            w46: def.ai.word(0x46) as u16,
            w218: def.ai.word(0x218),
            w21a: def.ai.word(0x21a),
            w1ba: def.ai.word(0x1ba),
            w19c: def.ai.word(0x19c),
            ai: HitAi {
                class: def.ai.class,
                engage_distance: def.ai.engage_distance,
                vision: def.ai.vision,
                byte_198: def.ai.byte_198,
            },
        }
    }
}

pub(super) fn knockback_impulse(damage_type: u16, dealt: i32, magnitude: i16, factor: u16) -> i32 {
    let dealt_f = dealt as f32;
    let mag_i = i32::from(magnitude);
    let factor_d = (f64::from(factor) * 0.75) / 65535.0;
    let scaled = if damage_type.wrapping_sub(4) <= 1 {
        let mult = if magnitude > 5 { 6.0f32 } else { mag_i as f32 };
        f64::from(dealt_f * mult)
    } else {
        let mag_f = (mag_i as f32) * 0.015_625f32;
        let base = if 1.0f32 > mag_f {
            mag_f * dealt_f
        } else {
            dealt_f
        };
        f64::from(base)
    };
    (((scaled * factor_d) * 0.003_906_25) * 65536.0) as i32
}

pub(super) fn missile_drops_target(f4: u32, f8: u32) -> u32 {
    if f4 & 8 != 0 && f8 & 0x20 != 0 && f4 & 4 == 0 {
        if f4 & 0x10 != 0 { f4 & !8 } else { f4 & !9 }
    } else {
        f4
    }
}

pub(super) fn class_1_flees_flag_8(dist: i32, vision: i32, options: u32, damage_type: u16) -> bool {
    dist > vision
        && (options
            & (mandrake_common::game_options::TFL | mandrake_common::game_options::ANTI_CLUMP)
            == 0
            || damage_type & 0xfff7 != 0)
}

impl EngineWorld {
    pub(crate) fn take_detonation_mana(
        &mut self,
        owner_monster: i16,
        raw_damage_flags: u16,
        proj_flags: u32,
    ) -> (i16, f32) {
        if raw_damage_flags & 0x400 == 0 {
            return (0, 0.0);
        }
        let Some(a) = usize::try_from(owner_monster)
            .ok()
            .filter(|&a| a < self.monsters.len())
        else {
            return (0, 0.0);
        };
        let mana = self.combat(a).mana;
        let max = self.monster_definitions[self.monsters[a].definition]
            .ai
            .word(0x214);
        let factor = if mana != 0 && proj_flags & 0x40_0000 != 0 {
            f32::from(mana) / f32::from(max)
        } else {
            0.0
        };
        self.combat_mut(a).mana = 0;
        (mana, factor)
    }

    pub(crate) fn release_owner_monster(&mut self, owner_monster: i16) {
        let Ok(i) = usize::try_from(owner_monster) else {
            return;
        };
        if i >= self.monsters.len() {
            return;
        }
        let gameplay = self.formation_globals.gameplay_version;
        let m = &mut self.monsters[i];
        m.flags &= 0xbdff_ffff;
        m.object.no_shape = false;
        if gameplay > 0x6ad {
            let z = self.monster_location_height(i, self.monsters[i].position);
            self.monsters[i].object.z = z;
        }
    }

    pub(crate) fn engine_cause_single_damage(
        &mut self,
        rng: &mut EngineRng,
        v: usize,
        definition: FourCC,
        owner: u32,
        damage: &DamageDefinition,
        mut info: DamageInfo,
    ) -> Result<Option<Option<FourCC>>, Unmodelled> {
        if v >= self.monsters.len()
            || self.monsters[v].identifier == 0
            || self.monsters[v].object.no_shape
        {
            return Ok(None);
        }
        let hp_before = self.monsters[v].object.vitality;
        let unit_before = self.monsters[v].unit_key().unwrap_or(0);
        let seq_before = self.monster_creation_seq(v);
        if self.movers.get(v).is_none_or(Option::is_none) {
            self.ensure_mover(v)?;
        }
        let mut mv = self.movers.get_mut(v).and_then(Option::take);
        let prev_active = self.active_mover_monster;
        if mv.is_some() {
            self.active_mover_monster = Some(v);
        }
        let mut actions = self.map_actions.take();
        let time = self.current_time;
        let r = {
            let mut host = crate::engine_attack::NoHost;
            let mut hooks = WorldHooks {
                world: self,
                actions: &mut actions,
                rng,
                monster: v,
                time,
                host: &mut host,
            };
            hooks.cause_damage(mv.as_mut(), damage, &mut info)
        };
        self.active_mover_monster = prev_active;
        if r.is_ok() {
            let r_kill = self.finish_engine_monster_hit(
                rng,
                &mut actions,
                time,
                MonsterHitFinish {
                    v,
                    unit_before,
                    hp_before,
                    seq_before,
                    owner,
                    definition,
                    damage,
                    info: &info,
                },
                mv,
            );
            self.restore_map_actions(actions);
            r_kill?;
            return Ok((info.flags & 1 != 0).then_some(info.group));
        }
        if self.monsters.get(v).is_some_and(|m| m.identifier != 0)
            && self.monster_creation_seq(v) == seq_before
            && let Some(slot) = self.movers.get_mut(v)
        {
            *slot = mv;
        }
        self.restore_map_actions(actions);
        r.map(|()| None)
    }

    pub(crate) fn engine_hit_monster(
        &mut self,
        rng: &mut EngineRng,
        v: usize,
        definition: FourCC,
        owner: u32,
        damage: &DamageDefinition,
        mut info: DamageInfo,
    ) -> Result<Option<Option<FourCC>>, Unmodelled> {
        if v >= self.monsters.len() || self.monsters[v].identifier == 0 {
            return Ok(None);
        }
        let hp_before = self.monsters[v].object.vitality;
        let unit_before = self.monsters[v].unit_key().unwrap_or(0);
        let seq_before = self.monster_creation_seq(v);
        if self.movers.get(v).is_none_or(Option::is_none) {
            self.ensure_mover(v)?;
        }
        let mut mv = self.movers.get_mut(v).and_then(Option::take);
        let prev_active = self.active_mover_monster;
        if mv.is_some() {
            self.active_mover_monster = Some(v);
        }
        let mut actions = self.map_actions.take();
        let time = self.current_time;
        let r = {
            let mut host = crate::engine_attack::NoHost;
            let mut hooks = WorldHooks {
                world: self,
                actions: &mut actions,
                rng,
                monster: v,
                time,
                host: &mut host,
            };
            hooks.accelerate_monster(mv.as_mut(), damage, &mut info)
        };
        self.active_mover_monster = prev_active;
        if r.is_ok() {
            let r_kill = self.finish_engine_monster_hit(
                rng,
                &mut actions,
                time,
                MonsterHitFinish {
                    v,
                    unit_before,
                    hp_before,
                    seq_before,
                    owner,
                    definition,
                    damage,
                    info: &info,
                },
                mv,
            );
            self.restore_map_actions(actions);
            r_kill?;
            return Ok((info.flags & 1 != 0).then_some(info.group));
        }
        if self.monsters.get(v).is_some_and(|m| m.identifier != 0)
            && self.monster_creation_seq(v) == seq_before
            && let Some(slot) = self.movers.get_mut(v)
        {
            *slot = mv;
        }
        self.restore_map_actions(actions);
        r.map(|()| None)
    }

    pub(super) fn finish_engine_monster_hit(
        &mut self,
        rng: &mut EngineRng,
        actions: &mut Option<crate::map_actions::MapActions>,
        time: i32,
        hit: MonsterHitFinish<'_>,
        mv: Option<EngineMover>,
    ) -> Result<(), Unmodelled> {
        let MonsterHitFinish {
            v,
            unit_before,
            hp_before,
            seq_before,
            owner,
            definition,
            damage,
            info,
        } = hit;
        let unit = self.monsters[v].unit_key().unwrap_or(unit_before);
        let hp_after = self.monsters[v].object.vitality;
        let flinch = self.monsters[v].mode == 15;
        if info.killed.is_none()
            && self.monsters.get(v).is_some_and(|m| m.identifier != 0)
            && self.monster_creation_seq(v) == seq_before
            && let Some(slot) = self.movers.get_mut(v)
        {
            *slot = mv;
        }
        self.group_events.push(crate::CombatEvent::UnitDamaged {
            tick: 0,
            unit_id: unit,
            attacker: owner,
            definition,
            damage_type: damage.damage_type,
            amount: hp_before - hp_after,
            hp_before,
            hp_after,
            lethal: info.killed.is_some(),
        });
        if let Some(code) = info.killed {
            if actions.is_some() {
                self.restore_map_actions(actions.take());
            }
            let mut host = crate::engine_attack::NoHost;
            let mut hooks = WorldHooks {
                world: self,
                actions,
                rng,
                monster: v,
                time,
                host: &mut host,
            };
            hooks.kill_monster_with_damage(code, damage, i32::from(info.amount), info.point)?;
            self.group_events.push(crate::CombatEvent::UnitKilled {
                tick: 0,
                unit_id: unit,
                killer: owner,
                animation_code: code,
            });
        } else if flinch {
            self.group_events.push(crate::CombatEvent::HitReaction {
                tick: 0,
                unit_id: unit,
            });
        }
        Ok(())
    }

    pub(crate) fn kill_monster_born_dead(
        &mut self,
        v: usize,
        marker: Option<&mandrake_tag::MarkerEntry>,
        r: &mut EngineRng,
    ) -> Result<(), Unmodelled> {
        let m = &self.monsters[v];
        let def = &self.monster_definitions[self.kill_definition(v)];
        let at = |o: usize| -> Option<FourCC> {
            let b: [u8; 4] = def.ai.raw.get(o..o + 4)?.try_into().ok()?;
            (b != [0xff; 4]).then_some(FourCC::new(b))
        };
        let group = crate::combat::death_group([at(0x1a4), at(0x194), at(0x3c)], 0x27);
        let projectile = at(0x1ec);
        let mons_flags = def.flags;
        let object = m.object.index;
        let mut desc = GroupDescriptor {
            flags: kill_descriptor_mode_flags(m.flags_8, m.mode),
            group: group.unwrap_or(FourCC::new([0xff; 4])),
            shading_object: object,
            object,
            owner: -1,
            point: [m.position.0, m.position.1, m.object.z],
            magnitude: 0x28,
            velocity: [0; 3],
        };
        let body_13 = kill_body_in_mode_13(m.flags_8, m.mode);
        let count = i16::from(self.combat(v).ammunition as i8);
        let carried = self.combat(v).carried;
        let mut w = crate::projectile_groups::EngineSpawn {
            world: self,
            rng: r,
            source: None,
            host: None,
        };
        if group.is_some() {
            crate::projectile_groups::new_projectile_group(&mut w, &desc)?;
        }
        let insd = FourCC::new(GROUP_LOW_VITALITY_BODY);
        if body_13 && w.world.catalog.groups.contains_key(&insd) {
            crate::projectile_groups::new_projectile_group(
                &mut w,
                &GroupDescriptor {
                    group: insd,
                    ..desc
                },
            )?;
        }
        desc.magnitude = desc.magnitude.max(10);
        if drop_ammunition(&mut w, mons_flags, projectile, count, &desc, 0)? {
            self.combat_mut(v).ammunition = 0;
        }
        let mut hooks = WorldHooks {
            world: self,
            actions: &mut None,
            rng: r,
            monster: v,
            time: 0,
            host: &mut crate::engine_attack::NoHost,
        };
        hooks.kill_inventory(&desc)?;
        if carried != -1 {
            hooks.kill_carried_object(&desc)?;
        }
        hooks.delete_or_make_again(marker.cloned())
    }

    pub(crate) fn update_fade_record(
        &mut self,
        index: i32,
    ) -> Option<crate::engine_rng::FadeRecord> {
        let at = self.fade_records.iter().position(|r| r.index == index)?;
        let collection = self.fade_records[at].object.collection;
        let headers = self
            .collections
            .get(&collection)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let object = &mut self.fade_records[at].object;
        crate::engine_rng::animate_object(object, headers);
        if object.anim_flags & 8 != 0 {
            let r = self.fade_records.remove(at);
            self.free_objects.insert(r.object.index);
            return Some(r);
        }
        None
    }

    pub(crate) fn duplicate_flags(&self, i: usize) -> u32 {
        let m = &self.monsters[i];
        (m.object.flags | if m.mirrored { 0x2_0000 } else { 0 }) & 0x3ffe_ffff
    }

    pub(crate) fn monster_marker(&self, i: usize) -> Option<mandrake_tag::MarkerEntry> {
        let id = self.monsters[i].identifier;
        let mut m = self
            .marker_creation
            .as_ref()?
            .mesh
            .markers
            .iter()
            .find(|m| m.marker_type == 3 && m.marker_id == id)?
            .clone();
        if let Some(p) = self.marker_places.get(&id) {
            (m.x, m.y, m.z, m.yaw, m.pitch) = (p.x, p.y, p.z, p.yaw, p.pitch);
        }
        Some(m)
    }

    pub(crate) fn made_again(&self, i: usize, marker_flags: u32) -> bool {
        let own = self.monsters[i].flags_8 & 0x1000 != 0;
        if marker_flags & 0x20 != 0 {
            return !own || self.formation_globals.gameplay_version > 0x69f;
        }
        self.game_options & mandrake_common::game_options::DEATHMATCH != 0 && !own
    }

    pub(crate) fn delete_parasite(&mut self, i: usize) {
        if let Some(at) = self.fade_records.iter().position(|r| r.host == i) {
            let r = self.fade_records.remove(at);
            self.free_objects.insert(r.object.index);
        }
    }

    pub(crate) fn new_fade_record_index(&self) -> i32 {
        let mut index = 0;
        while self.projectile_records.iter().any(|p| p.index == index)
            || self.fade_records.iter().any(|r| r.index == index)
            || self.reserved_records.contains(&index)
        {
            index += 1;
        }
        index
    }
}

impl WorldHooks<'_, '_> {
    pub(crate) fn internal_group(
        &mut self,
        mv: &mut EngineMover,
        tag: [u8; 4],
    ) -> Result<(), Unmodelled> {
        let group = FourCC::new(tag);
        if !self.world.catalog.groups.contains_key(&group) {
            return Ok(());
        }
        let i = self.monster;
        let source = crate::projectile_groups::EngineSpawn::monster_object(
            self.world,
            i,
            (mv.x, mv.y),
            mv.facing,
        );
        let desc = GroupDescriptor {
            flags: 0,
            group,
            shading_object: source.index,
            object: source.index,
            owner: i as i16,
            point: source.position,
            magnitude: 0,
            velocity: [0; 3],
        };
        let mut w = crate::projectile_groups::EngineSpawn {
            world: &mut *self.world,
            rng: &mut *self.rng,
            source: Some(source),
            host: Some(crate::projectile_groups::StageHost {
                host: &mut *self.host,
                actions: &mut *self.actions,
                time: self.time,
                launcher: (i, mv),
            }),
        };
        crate::projectile_groups::new_projectile_group(&mut w, &desc)
    }

    pub(crate) fn fade_parasite(&mut self, shading: u8, ticks: u8) -> Result<(), Unmodelled> {
        let i = self.monster;
        let gameplay = self.world.formation_globals.gameplay_version;
        if gameplay <= 0x6b5 {
            return Err(Unmodelled::new(
                draw_site::FADE_PARASITE_OLD_GAMEPLAY,
                format!("fade_object of gameplay {gameplay:#x}"),
            ));
        }
        self.world.delete_parasite(i);
        let (index, identifier) = self.world.new_object_datum();
        if self.world.monsters[i].object.no_shape {
            self.world.free_objects.insert(index);
        } else {
            let record = self.world.new_fade_record_index();
            let mut object = self.world.monsters[i].object.clone();
            object.colour_row = self.world.monster_colour_row(i);
            object.index = index;
            object.identifier = identifier;
            object.flags = self.world.duplicate_flags(i) | 0x20_0000;
            object.sub_kind = 1;
            object.sub_count = 0;
            object.sub_limit = ticks;
            object.kind = 5;
            object.owner = record as i16;
            self.world.fade_records.push(crate::engine_rng::FadeRecord {
                index: record,
                host: i,
                object,
                position: self.world.monsters[i].position,
                facing: self.world.monsters[i].facing,
                cell_link: 0,
                countdown: 0,
                group: None,
                monster: None,
            });
        }
        self.world.combat_mut(i).byte_8d |= 0x20;
        self.world.monsters[i].object.shading_slot = shading;
        Ok(())
    }

    pub(crate) fn low_vitality_handler(&mut self, mv: &mut EngineMover) -> Result<(), Unmodelled> {
        let i = self.monster;
        if self.world.monsters[i].anim_state != LOW_VITALITY_FALLING {
            return Ok(());
        }
        self.internal_group(mv, GROUP_LOW_VITALITY_TICK)?;
        if mv.pose_timer < 0 {
            self.world.monsters[i].anim_state = LOW_VITALITY_DOWN;
        }
        Ok(())
    }

    pub(crate) fn stunned_handler(&mut self, mv: &mut EngineMover) -> Result<(), Unmodelled> {
        let i = self.monster;
        self.internal_group(mv, GROUP_STUNNED)?;
        if mv.pose_timer >= 0 {
            return Ok(());
        }
        let slot = if self.world.formation_globals.gameplay_version > game_options::GAMEPLAY_1_5_1 {
            self.world.monsters[i].object.shading_slot
        } else {
            0
        };
        match slot {
            1 => mv.set_mode(
                MoveMode::LowVitality,
                ModeState::Value(LOW_VITALITY_DOWN as i8),
                self,
            ),
            2 => mv.set_mode(
                MoveMode::Paralyzed,
                ModeState::Value(PARALYSIS_HELD as i8),
                self,
            ),
            _ => self.finish_action(mv),
        }
    }

    pub(crate) fn paralysis_handler(&mut self, mv: &mut EngineMover) -> Result<(), Unmodelled> {
        let i = self.monster;
        let modifier = self.world.effect_modifiers(i)?[5];
        self.internal_group(mv, GROUP_PARALYSIS_TICK)?;
        if mv.pose_timer >= 0 {
            return Ok(());
        }
        match self.world.monsters[i].anim_state {
            PARALYSIS_ENTERING => {
                self.world.monsters[i].anim_state = PARALYSIS_HELD;
                let r = self.rng.draw(draw_site::PARALYSIS);
                mv.pose_timer = paralysis_ticks(r, modifier);
            }
            PARALYSIS_HELD => {
                self.fade_parasite(0, 0x1e)?;
                self.internal_group(mv, GROUP_PARALYSIS_EDGE)?;
                self.world.monsters[i].anim_state = PARALYSIS_LEAVING;
                mv.pose_timer = 0x1e;
            }
            PARALYSIS_LEAVING => self.finish_action(mv)?,
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn held_handler(&mut self, mv: &mut EngineMover) -> Result<(), Unmodelled> {
        let v = self.monster;
        let (held_vitality_multiplier, xp_word) = {
            let def = &self.world.monster_definitions[self.world.monsters[v].definition];
            (def.held_vitality_multiplier, def.ai.word(0x1ba))
        };
        let gameplay = self.world.formation_globals.gameplay_version;
        let held_unit = if gameplay > 0x71e {
            self.world.combat(v).held_unit
        } else {
            let att = self.world.combat(v).attacker;
            if att >= 0 {
                self.world.statistics.monster_unit(att as usize)
            } else {
                -1
            }
        };

        if held_vitality_multiplier != 0 {
            let max_v = self.world.monsters[v].object.max_vitality;
            let target_v = (i32::from(held_vitality_multiplier) * max_v) >> 8;
            let cur_v = self.world.monsters[v].object.vitality;
            if self.world.monsters[v].flags & 0x0400_0000 != 0 || cur_v >= target_v {
                self.internal_group(mv, GROUP_HELD_END)?;
                if mv.pose_timer < 0 {
                    self.finish_action(mv)?;
                    self.world.combat_mut(v).held_unit = -1;
                    if gameplay > game_options::GAMEPLAY_1_6
                        && self.world.monsters[v].object.ticks_per_frame == 0
                    {
                        let col = self.world.monsters[v].object.collection;
                        let seq = self.world.monsters[v].object.sequence as usize;
                        let tpf = self
                            .world
                            .headers(col)
                            .get(seq)
                            .map_or(1, |h| h.ticks_per_frame.max(1))
                            as i8;
                        self.world.monsters[v].object.ticks_per_frame = tpf;
                        mv.ticks_per_frame = tpf;
                    }
                }
            } else {
                let inc = target_v / 75;
                let new_v = (cur_v + inc).min(target_v);
                self.world.monsters[v].object.vitality = new_v;
                self.internal_group(mv, GROUP_HELD_END)?;
            }
        } else {
            let mut cur_v = self.world.monsters[v].object.vitality;
            if cur_v >= 0 {
                let max_v = self.world.monsters[v].object.max_vitality;
                let dec = max_v / 75;
                if self.world.game_options & mandrake_common::game_options::TFL == 0 {
                    let f8 = self.world.monsters[v].flags_8;
                    self.world.adjust_damage_statistics(
                        crate::statistics::UnitRef(held_unit),
                        v,
                        cur_v.min(dec) as i16,
                        false,
                        0,
                        f8 & 0x1000,
                        true,
                    );
                }
                cur_v -= dec;
                self.world.monsters[v].object.vitality = if cur_v < 0 { -1 } else { cur_v };
                self.internal_group(mv, GROUP_HELD_END)?;
            } else {
                self.internal_group(mv, GROUP_HELD_END)?;
                if mv.pose_timer < 0 {
                    let f8 = self.world.monsters[v].flags_8;
                    let att = self.world.combat(v).attacker;
                    let att_alive = att >= 0
                        && usize::try_from(att).ok().is_some_and(|a| {
                            a < self.world.monsters.len() && self.world.monsters[a].identifier != 0
                        });
                    let attacker_monster = usize::try_from(att)
                        .ok()
                        .filter(|_| att_alive)
                        .map(|a| &self.world.monsters[a]);
                    let victim_flags = if gameplay <= game_options::GAMEPLAY_1_5_1 {
                        u32::from(f8 & 0x800 != 0)
                    } else if self.world.game_type == 12
                        && attacker_monster.is_some_and(|a| a.flags_8 & 0x2000 != 0)
                    {
                        0
                    } else {
                        u32::from(f8 & 0x2800 != 0)
                    };
                    self.world.adjust_damage_statistics(
                        crate::statistics::UnitRef(held_unit),
                        v,
                        0,
                        true,
                        victim_flags,
                        f8 & 0x1000,
                        true,
                    );
                    if let Some(a) = usize::try_from(att)
                        .ok()
                        .filter(|_| att_alive)
                        .filter(|&a| self.world.monsters[a].team != self.world.monsters[v].team)
                    {
                        let xp = i32::from(xp_word).abs();
                        let c = self.world.combat_mut(a);
                        c.experience = (i32::from(c.experience) + xp).min(0xff) as u8;
                        c.byte_8d |= 2;
                    }
                    let (death_group, mons_flags_val, projectile) = {
                        let raw = &self.world.monster_definitions[self.world.kill_definition(v)]
                            .ai
                            .raw;
                        (
                            group_at(raw, 0x1a4).or_else(|| group_at(raw, 0x194)),
                            mons_flags(raw),
                            group_at(raw, 0x1ec),
                        )
                    };
                    let source = crate::projectile_groups::EngineSpawn::monster_object(
                        self.world,
                        v,
                        (mv.x, mv.y),
                        mv.facing,
                    );
                    let mut desc = GroupDescriptor {
                        flags: kill_descriptor_mode_flags(
                            self.world.monsters[v].flags_8,
                            self.world.monsters[v].mode,
                        ),
                        group: FourCC::new([0xff; 4]),
                        shading_object: source.index,
                        object: source.index,
                        owner: -1,
                        point: [
                            source.position[0],
                            source.position[1],
                            source.position[2]
                                + ((i32::from(source.bottom) + i32::from(source.top)) >> 1),
                        ],
                        magnitude: 0,
                        velocity: [0; 3],
                    };
                    if let Some(group) =
                        death_group.filter(|group| self.world.catalog.groups.contains_key(group))
                    {
                        desc.group = group;
                        let mut w = crate::projectile_groups::EngineSpawn {
                            world: &mut *self.world,
                            rng: &mut *self.rng,
                            source: Some(source),
                            host: Some(crate::projectile_groups::StageHost {
                                host: &mut *self.host,
                                actions: &mut *self.actions,
                                time: self.time,
                                launcher: (v, &mut *mv),
                            }),
                        };
                        crate::projectile_groups::new_projectile_group(&mut w, &desc)?;
                    }
                    desc.group = FourCC::new([0xff; 4]);
                    desc.magnitude = desc.magnitude.max(10);
                    let count = i16::from(self.world.combat(v).ammunition as i8);
                    let dropped = {
                        let mut w = crate::projectile_groups::EngineSpawn {
                            world: &mut *self.world,
                            rng: &mut *self.rng,
                            source: Some(source),
                            host: Some(crate::projectile_groups::StageHost {
                                host: &mut *self.host,
                                actions: &mut *self.actions,
                                time: self.time,
                                launcher: (v, &mut *mv),
                            }),
                        };
                        drop_ammunition(&mut w, mons_flags_val, projectile, count, &desc, 0)?
                    };
                    if dropped {
                        self.world.combat_mut(v).ammunition = 0;
                    }
                    self.world.monsters[v].position = (mv.x, mv.y);
                    self.world.monsters[v].facing = mv.facing;
                    self.kill_inventory(&desc)?;
                    self.kill_carried_object(&desc)?;
                    self.kill_monster()?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn hit_engagement(
        &mut self,
        v: usize,
        a: usize,
        mut r8: bool,
        damage: &DamageDefinition,
        ai: HitAi,
    ) -> Result<(), Unmodelled> {
        let (p, q) = (
            self.world.monsters[v].position,
            self.world.monsters[a].position,
        );
        let dist = distance2d(p.0 - q.0, p.1 - q.1);
        let r12 = match ai.class {
            0 => {
                if self.world.monsters[v].flags & 2 != 0
                    || (dist > i32::from(ai.engage_distance) && dist > i32::from(ai.vision))
                {
                    r8 = false;
                }
                false
            }
            1 => {
                let m = &mut self.world.monsters[v];
                m.flags = missile_drops_target(m.flags, m.flags_8);
                dist > i32::from(ai.vision)
            }
            _ => true,
        };
        self.hit_engage(
            v,
            a,
            HitEngageReaction {
                engage: r8,
                flee: r12,
                flags: 6,
                damage,
                ai,
            },
        )
    }

    pub(super) fn damage_flag_8_reaction(
        &mut self,
        v: usize,
        a: usize,
        mut r8: bool,
        damage: &DamageDefinition,
        ai: HitAi,
    ) -> Result<(), Unmodelled> {
        if self.world.monsters[v].flags & 0x40_0000 != 0 {
            return Ok(());
        }
        let (p, q) = (
            self.world.monsters[v].position,
            self.world.monsters[a].position,
        );
        let dist = distance2d(p.0 - q.0, p.1 - q.1);
        let mut r12 = false;
        match ai.class {
            0 => {
                if dist > i32::from(ai.engage_distance) {
                    r8 = false;
                }
                if ai.byte_198 & 0x40 != 0 {
                    let f = self.world.monsters[v].flags;
                    let mut e = f;
                    if f & 8 != 0 && self.world.monsters[v].flags_8 & 0x20 != 0 && f & 2 == 0 {
                        e = if f & 0x10 != 0 { f & !8 } else { f & !9 };
                        self.world.monsters[v].flags = e;
                    }
                    if e & 4 == 0 {
                        let own = crate::attack_ai::Own {
                            position: p,
                            timer: 0,
                            speed: 0,
                            facing: 0,
                            desired_facing: 0,
                        };
                        let t = self.world.target_distance(v, &own)?;
                        if dist.min(t) > i32::from(ai.vision) {
                            self.world.monsters[v].flags |= 0x8_0000;
                            r12 = true;
                        }
                    }
                }
            }
            1 => {
                let m = &mut self.world.monsters[v];
                m.flags = missile_drops_target(m.flags, m.flags_8);
                r12 = class_1_flees_flag_8(
                    dist,
                    i32::from(ai.vision),
                    self.world.game_options,
                    damage.damage_type as u16,
                );
            }
            2..=6 => r12 = true,
            _ => {}
        }
        self.hit_engage(
            v,
            a,
            HitEngageReaction {
                engage: r8,
                flee: r12,
                flags: 2,
                damage,
                ai,
            },
        )
    }

    pub(super) fn hit_engage(
        &mut self,
        v: usize,
        a: usize,
        reaction: HitEngageReaction<'_>,
    ) -> Result<(), Unmodelled> {
        let HitEngageReaction {
            engage: r8,
            flee: mut r12,
            flags,
            damage,
            ai,
        } = reaction;
        if !r8 {
            return Ok(());
        }
        if self.world.monsters[v].flags & 4 != 0 {
            r12 = false;
        }
        if self.world.engage_monster(v, a, flags)? {
            if ai.class == 0 && damage.flags & 8 == 0 {
                self.world.monsters[v].flags |= 0x2000_0000;
            }
            if r12 {
                self.world.monsters[v].flags |= 0x8_0000;
            }
        }
        Ok(())
    }
}
