use super::*;

impl WorldHooks<'_, '_> {
    pub(crate) fn cause_damage(
        &mut self,
        mv: Option<&mut EngineMover>,
        damage: &DamageDefinition,
        info: &mut DamageInfo,
    ) -> Result<(), Unmodelled> {
        if damage.flags & 0x1002 != 0 {
            return Err(Unmodelled::new(
                draw_site::DAMAGE_AREA_POINT,
                "cause_damage on an area or with a delayed explosion",
            ));
        }
        if self.world.monsters[self.monster].object.no_shape {
            return Ok(());
        }
        info.scale = 0x100;
        self.damage_amount(damage, info);
        if damage.flags & 0x100 != 0 {
            return Ok(());
        }
        self.accelerate_monster(mv, damage, info)
    }

    pub(super) fn damage_amount(&mut self, damage: &DamageDefinition, info: &mut DamageInfo) {
        let delta = i32::from(damage.damage_delta);
        let extra = if delta > 0 {
            (u32::from(self.rng.draw(draw_site::DAMAGE_AMOUNT)) * delta as u32) >> 16
        } else {
            0
        };
        let mut ax = (extra.wrapping_add(u32::from(damage.damage_lower_bound as u16))) as i16;
        info.amount = ax;
        if ax != 0 && info.factor != 0.0 {
            let v = f32::from(ax) * info.factor;
            ax = if v.abs() < 2_147_483_648.0 {
                v as i32 as i16
            } else {
                0
            };
            info.amount = ax;
        }
        if damage.flags & 1 != 0 {
            let sum = info.velocity.iter().fold(0u32, |s, &c| {
                s.wrapping_add((i32::from(c) * i32::from(c)) as u32)
            });
            let m = i32::from(crate::projectiles::isqrt(sum) as i16);
            info.scale = ((m * i32::from(info.scale)) >> 8) as i16;
        }
        ax = ((i32::from(info.scale) * i32::from(ax)) >> 8) as i16;
        info.amount = ax;
        if damage.flags & 0x1000 == 0 {
            let d = ((i32::from(damage.word_0e) * i32::from(ax)) >> 12) as i16;
            info.magnitude = d.min(0x100);
        }
    }

    pub(super) fn with_ensured_mover<R>(
        &mut self,
        mv: Option<&mut EngineMover>,
        f: impl FnOnce(&mut Self, Option<&mut EngineMover>) -> Result<R, Unmodelled>,
    ) -> Result<R, Unmodelled> {
        if mv.is_some() {
            return f(self, mv);
        }
        let v = self.monster;
        let mut owned =
            if self.world.active_mover_monster != Some(v) && self.world.ensure_mover(v)? {
                self.world.movers.get_mut(v).and_then(Option::take)
            } else {
                None
            };
        let seq_before = self.world.monster_creation_seq(v);
        let prev_active = self.world.active_mover_monster;
        if owned.is_some() {
            self.world.active_mover_monster = Some(v);
        }
        let r = f(self, owned.as_mut());
        self.world.active_mover_monster = prev_active;
        if let Some(omv) = owned
            && self
                .world
                .monsters
                .get(v)
                .is_some_and(|m| m.identifier != 0)
            && self.world.monster_creation_seq(v) == seq_before
            && let Some(slot) = self.world.movers.get_mut(v)
        {
            *slot = Some(omv);
        }
        r
    }

    pub(crate) fn panic_monster(&mut self, mv: Option<&mut EngineMover>) -> Result<(), Unmodelled> {
        self.with_ensured_mover(mv, Self::panic_monster_inner)
    }

    pub(super) fn panic_monster_inner(
        &mut self,
        mv: Option<&mut EngineMover>,
    ) -> Result<(), Unmodelled> {
        let v = self.monster;
        let gameplay = self.world.formation_globals.gameplay_version;
        let id = self.world.monsters[v].identifier;
        self.world.rename_monster(v);
        let m = &mut self.world.monsters[v];
        m.flags_8 |= 0x4000;
        m.flags &= if gameplay > game_options::GAMEPLAY_1_7 {
            0xde3f_fff0
        } else {
            0xde7f_fff0
        };
        self.world.combat_mut(v).target = -1;
        let m = &self.world.monsters[v];
        if gameplay > game_options::GAMEPLAY_1_5
            && (m.identifier == 0 || m.flags & 0x4000_0000 != 0)
        {
            return Ok(());
        }
        self.world.combat_mut(v).pending = -1;
        if !(11..=14).contains(&self.world.monsters[v].mode) {
            let r = u32::from(self.rng.draw(draw_site::PANIC));
            let state = 3 + ((r * 3) >> 16) as i8;
            let Some(mv) = mv else {
                return Err(Unmodelled::new(
                    draw_site::PANIC_NO_MOVER,
                    format!("monster {id}: the panic's taunt without its mover"),
                ));
            };
            mv.set_mode(MoveMode::Taunting, ModeState::Value(state), self)?;
        }
        let winner = self.world.game.winner;
        let m = &mut self.world.monsters[v];
        if m.flags_8 & 0x4_0000 != 0 && winner == -1 {
            m.flags_8 &= !0x4_0000;
        }
        Ok(())
    }

    pub(super) fn killer_taunt(
        &mut self,
        a: usize,
        killer_mv: Option<&mut EngineMover>,
    ) -> Result<(), Unmodelled> {
        let gameplay = self.world.formation_globals.gameplay_version;
        let m = &self.world.monsters[a];
        if gameplay > game_options::GAMEPLAY_1_5
            && (m.identifier == 0 || m.flags & 0x4000_0000 != 0)
        {
            return Ok(());
        }
        let id = m.identifier;
        self.world.combat_mut(a).pending = -1;
        if !(11..=14).contains(&self.world.monsters[a].mode) {
            let r = u32::from(self.rng.draw(draw_site::PANIC));
            let state = 3 + ((r * 3) >> 16) as i8;
            if let Some(mv) = killer_mv {
                let mut h = self.for_monster(a);
                mv.set_mode(MoveMode::Taunting, ModeState::Value(state), &mut h)?;
            } else {
                if self.world.movers.get(a).is_none_or(Option::is_none) {
                    self.world.ensure_mover(a)?;
                }
                let seq_before = self.world.monster_creation_seq(a);
                let Some(mut mv) = self.world.movers.get_mut(a).and_then(Option::take) else {
                    return Err(Unmodelled::new(
                        draw_site::PANIC_NO_MOVER,
                        format!("monster {id}: the killer's taunt without its mover"),
                    ));
                };
                let prev_active = self.world.active_mover_monster;
                self.world.active_mover_monster = Some(a);
                let done = {
                    let mut h = self.for_monster(a);
                    mv.set_mode(MoveMode::Taunting, ModeState::Value(state), &mut h)
                };
                self.world.active_mover_monster = prev_active;
                if self
                    .world
                    .monsters
                    .get(a)
                    .is_some_and(|m| m.identifier != 0)
                    && self.world.monster_creation_seq(a) == seq_before
                {
                    self.world.movers[a] = Some(mv);
                }
                done?;
            }
        }
        let winner = self.world.game.winner;
        let m = &mut self.world.monsters[a];
        if m.flags_8 & 0x4_0000 != 0 && winner == -1 {
            m.flags_8 &= !0x4_0000;
        }
        Ok(())
    }

    pub(super) fn release_on_hold(
        &mut self,
        mv: Option<&mut EngineMover>,
    ) -> Result<(), Unmodelled> {
        let v = self.monster;
        let st = self.world.monsters[v].anim_state as i8;
        if st != -1
            && let Some(mv) = mv
        {
            self.attack(mv, i16::from(st), 2)?;
        }
        let gameplay = self.world.formation_globals.gameplay_version;
        if gameplay <= game_options::GAMEPLAY_1_3 {
            return Ok(());
        }
        let m = &mut self.world.monsters[v];
        if gameplay > game_options::GAMEPLAY_1_6 && m.flags_8 & 0x4_0000 != 0 {
            m.flags &= if gameplay < 0x69b { !0x18 } else { !0x19 };
        }
        m.flags_8 &= !0x4_0000;
        Ok(())
    }

    pub(super) fn conversion_player(&self, info: &DamageInfo) -> Result<Conversion, Unmodelled> {
        let w = &self.world;
        let v = self.monster;
        if info.unit.is_none() {
            return Ok(Conversion::None);
        }
        let gameplay = w.formation_globals.gameplay_version;
        let Some(row) = usize::try_from(info.unit.0)
            .ok()
            .and_then(|u| w.statistics.units.get(u))
        else {
            return Err(Unmodelled::new(
                draw_site::CONVERSION_UNIT_ROW,
                format!(
                    "monster {}: a conversion by unit row {}",
                    w.monsters[v].identifier, info.unit.0
                ),
            ));
        };
        let mut player = row.owner;
        if gameplay > game_options::GAMEPLAY_1_6 && player == -1 {
            let Ok(a) = usize::try_from(info.attacker) else {
                return Ok(Conversion::None);
            };
            player = w.monsters.get(a).map_or(-1, |m| m.owner);
        }
        if player == -1 || player == w.monsters[v].owner {
            return Ok(Conversion::None);
        }
        if gameplay <= game_options::GAMEPLAY_1_5 {
            return Ok(Conversion::Change(player));
        }
        if gameplay > game_options::GAMEPLAY_1_6
            && let Some(own) = usize::try_from(w.statistics.monster_unit(v))
                .ok()
                .and_then(|u| w.statistics.units.get(u))
            && w.statistics.find_unit(player, own.tag).is_some()
        {
            return Ok(Conversion::Change(player));
        }
        let definition = w.own_definition(v) as i16;
        if w.statistics
            .units
            .iter()
            .any(|u| u.owner == player && u.mons == definition)
        {
            Ok(Conversion::Change(player))
        } else {
            Ok(Conversion::NoRow)
        }
    }

    pub(crate) fn change_monster_owner(
        &mut self,
        mv: Option<&mut EngineMover>,
        player: i16,
        rename: bool,
    ) -> Result<(), Unmodelled> {
        self.with_ensured_mover(mv, |h, mv| h.change_monster_owner_inner(mv, player, rename))
    }

    pub(super) fn change_monster_owner_inner(
        &mut self,
        mv: Option<&mut EngineMover>,
        player: i16,
        rename: bool,
    ) -> Result<(), Unmodelled> {
        let v = self.monster;
        let id = self.world.monsters[v].identifier;
        if rename {
            self.world.rename_monster(v);
        }
        self.call_monster_died_procs(2)?;
        self.world.detach_monster(v, player)?;
        self.world.combat_mut(v).target = -1;
        let gameplay = self.world.formation_globals.gameplay_version;
        let m = &mut self.world.monsters[v];
        m.flags_8 &= 0xf7ff_7ddf;
        m.flags = (m.flags & 0xde7e_ffe0) | 0x8000;
        let mode = m.mode;
        if (11..=14).contains(&mode) && gameplay > game_options::GAMEPLAY_1_5 {
            return Ok(());
        }
        let Some(mv) = mv else {
            return Err(Unmodelled::new(
                draw_site::CHANGE_OWNER_NO_MOVER,
                format!("monster {id}: change_monster_owner without its mover"),
            ));
        };
        self.finish_action(mv)
    }

    pub(super) fn confuse(&mut self, mv: Option<&mut EngineMover>, mana: i16, dealt: i32) {
        let v = self.monster;
        let gameplay = self.world.formation_globals.gameplay_version;
        let ticks = if gameplay <= game_options::GAMEPLAY_1_3 || mana != 0 {
            ((i32::from(mana) * 0x1e) >> 8) / 5
        } else {
            dealt.wrapping_mul(0x1e) >> 8
        };
        self.world.combat_mut(v).confusion = ticks as i16;
        self.world.combat_mut(v).target = -1;
        let m = &mut self.world.monsters[v];
        m.flags_8 = (m.flags_8 & 0xf7ff_7ddf) | 0x108;
        m.flags = (m.flags & 0xde7e_ff40) | 0x8000;
        let clear = |mv: &mut EngineMover| {
            mv.waypoints.clear();
            mv.path = None;
        };
        match mv {
            Some(mv) => clear(mv),
            None => {
                if let Some(Some(mv)) = self.world.movers.get_mut(v) {
                    clear(mv);
                }
            }
        }
        let local_group = crate::combat::CONFUSION_LOCAL_GROUP;
        self.world.combat_mut(v).local_group = Some(local_group);
        let object = &self.world.monsters[v].object;
        let event = crate::CombatEvent::MonsterLocalGroup {
            tick: 0,
            monster: v as u32,
            local_group,
            object: object.index,
            identifier: object.identifier,
        };
        self.world.group_events.push(event);
    }

    pub(crate) fn accelerate_monster(
        &mut self,
        mv: Option<&mut EngineMover>,
        damage: &DamageDefinition,
        info: &mut DamageInfo,
    ) -> Result<(), Unmodelled> {
        self.with_ensured_mover(mv, |h, mv| h.accelerate_monster_inner(mv, damage, info))
    }

    pub(super) fn accelerate_monster_inner(
        &mut self,
        mut mv: Option<&mut EngineMover>,
        damage: &DamageDefinition,
        info: &mut DamageInfo,
    ) -> Result<(), Unmodelled> {
        let v = self.monster;
        let id = self.world.monsters[v].identifier;
        let def =
            HitMonsterDef::of(&self.world.monster_definitions[self.world.monsters[v].definition]);
        self.world.combat_mut(v).attacker = info.attacker;
        let t = damage.damage_type as u16;
        let mut s14 = false;
        let mut s48 = None;
        match t {
            5 | 7 => {
                s14 = true;
                s48 = def.group_1a0;
            }
            2 => {
                let m = &self.world.monsters[v];
                if m.mode == 12 {
                    return Ok(());
                }
                if m.mode == 8 {
                    self.release_on_hold(mv.as_deref_mut())?;
                }
                let Some(mv) = mv.as_deref_mut() else {
                    return Err(Unmodelled::new(
                        draw_site::DAMAGE_TYPE_2_NO_MOVER,
                        format!("monster {id}: damage type 2 without its mover"),
                    ));
                };
                mv.set_mode(MoveMode::Stunned, ModeState::Value(-1), self)?;
                mv.pose_timer = ((i32::from(info.amount) * 0x1e) >> 8) as i16;
                info.flags |= 1;
                info.group = None;
                return Ok(());
            }
            3 => {
                if info.amount < 0 {
                    let att = info.attacker;
                    if att < 0
                        || self.world.monsters.get(att as usize).is_none_or(|a| {
                            a.identifier != info.attacker_id
                                || a.team != self.world.monsters[v].team
                        })
                    {
                        return Ok(());
                    }
                }
                let gameplay = self.world.formation_globals.gameplay_version;
                if gameplay == 0x69f && def.flags & 0x2_0000 != 0 {
                    return Ok(());
                }
                if self.world.monsters[v].mode == 8 {
                    self.release_on_hold(mv.as_deref_mut())?;
                }
                let Some(mv) = mv.as_deref_mut() else {
                    return Err(Unmodelled::new(
                        draw_site::DAMAGE_TYPE_3_NO_MOVER,
                        format!("monster {id}: damage type 3 without its mover"),
                    ));
                };
                mv.set_mode(MoveMode::Held, ModeState::Value(-1), self)?;
                let held_unit =
                    if let Some(att) = (info.attacker >= 0).then_some(info.attacker as usize) {
                        self.world.statistics.monster_unit(att)
                    } else {
                        -1
                    };
                self.world.combat_mut(v).held_unit = held_unit;
                info.flags |= 1;
                info.group = None;
                return Ok(());
            }
            6 => {
                if self.world.monsters[v].mode == 13 || self.world.hit_effect_modifiers(v)?[6] == 0
                {
                    return Ok(());
                }
                let Some(mv) = mv.as_deref_mut() else {
                    return Err(Unmodelled::new(
                        draw_site::DAMAGE_TYPE_6_NO_MOVER,
                        format!("monster {id}: damage type 6 without its mover"),
                    ));
                };
                mv.set_mode(
                    MoveMode::LowVitality,
                    ModeState::Value(LOW_VITALITY_FALLING as i8),
                    self,
                )?;
                info.flags |= 1;
                info.group = None;
                return Ok(());
            }
            _ => {}
        }
        let m = &self.world.monsters[v];
        let max = i32::from(m.object.max_vitality as i16);
        let mut amount = i32::from(info.amount);
        let ratio = crate::combat::hit_ratio(amount, max);
        let mut mode = m.mode;
        if mode == 9 && m.flags & 8 != 0 && self.world.combat(v).target == info.attacker {
            s48 = def.group_1e4;
            if damage.flags & 0x40 == 0 {
                info.flags |= 1;
                info.group = s48;
                return Ok(());
            }
            amount >>= 1;
            s14 = true;
        }
        let s28 = self.world.game_type == 12 && m.flags_8 & 0x2000 != 0;
        if m.flags_8 & 4 != 0 {
            let m = &mut self.world.monsters[v];
            m.object.flags &= 0xcfdf_ffff;
            m.flags_8 &= 0xffff_ffe3;
        }
        let m = &self.world.monsters[v];
        if self.world.formation_globals.gameplay_version <= game_options::GAMEPLAY_1_3
            || m.flags_8 & 0x200_0000 == 0
        {
            if mode == 13 {
                amount = amount.wrapping_mul(2);
                s14 = true;
                s48 = Some(FourCC::new(GROUP_LOW_VITALITY_HIT))
                    .filter(|g| self.world.catalog.groups.contains_key(g));
            } else if def.flags & 0x100 != 0 && (m.object.vitality as i16) < ((max as i16) >> 2) {
                let Some(mv) = mv.as_deref_mut() else {
                    return Err(Unmodelled::new(
                        draw_site::MODE_13_NO_MOVER,
                        format!("monster {id}: mode 13 without its mover"),
                    ));
                };
                mv.set_mode(
                    MoveMode::LowVitality,
                    ModeState::Value(LOW_VITALITY_FALLING as i8),
                    self,
                )?;
                mode = 13;
            }
        }
        let m = &self.world.monsters[v];
        if self.world.game_options & mandrake_common::game_options::COOPERATIVE != 0
            && m.owner != -1
            && m.flags & 0x1000_0000 == 0
        {
            let human = self
                .world
                .players
                .players
                .get(m.owner as usize)
                .is_none_or(|p| p.field_09 == 0);
            if human {
                match self.world.difficulty {
                    0 => amount >>= 1,
                    1 => amount = (amount * 3) / 4,
                    _ => {}
                }
            }
        }
        if amount > 0 && m.flags_8 & 0x80_0000 != 0 {
            amount = 0;
        }
        let chance = def.w6c as u16;
        let r = self
            .world
            .damage_monster_object(v, damage, amount, chance, self.rng)?;
        let lethal = r.lethal;
        let f58 = r.flags;
        let raw_dealt = r.dealt;
        let mut dealt = r.dealt;
        if !lethal {
            if f58 & 1 != 0 && !(11..=14).contains(&mode) {
                let Some(mv) = mv.as_deref_mut() else {
                    return Err(Unmodelled::new(
                        draw_site::MODE_14_NO_MOVER,
                        format!("monster {id}: mode 14 without its mover"),
                    ));
                };
                mv.set_mode(MoveMode::Paralyzed, ModeState::Value(0x17), self)?;
                mode = 14;
            }
            if f58 & 2 != 0 {
                s14 = true;
                s48 = def.group_1e8;
            } else if dealt == 0 {
                s48 = None;
            }
            if !info.unit.is_none() && f58 & 0x10 != 0 {
                match self.conversion_player(info)? {
                    Conversion::Change(player) => {
                        self.change_monster_owner(mv.as_deref_mut(), player, true)?;
                        s14 = false;
                    }
                    Conversion::NoRow => {
                        if self.world.formation_globals.gameplay_version
                            <= game_options::GAMEPLAY_1_6
                        {
                            s14 = false;
                        }
                    }
                    Conversion::None => {}
                }
            }
            if f58 & 4 != 0 && self.world.monsters[v].flags_8 & 0x100 == 0 {
                self.confuse(mv.as_deref_mut(), info.mana, dealt);
            }
        }
        let mut s18 = false;
        if (ratio >= def.w19e as u16 || f58 & 8 != 0)
            && !(12..=14).contains(&mode)
            && (dealt != 0 || f58 & 2 != 0)
        {
            if mode == 11 {
                s18 = (self.world.monsters[v].flags & 0x0400_0000 == 0)
                    && (damage.flags & 0x4000 == 0);
            } else {
                s18 = damage.flags & 0x4000 == 0;
            }
        }
        let mut knockback = def.flags & 0x80_0000 != 0
            && (def.w44 as u16 <= ratio || f58 & 8 != 0)
            && !(12..=14).contains(&mode)
            && (f58 & 2 != 0 || dealt != 0)
            && (t & 0xfffa == 0 || t == 8)
            && !(mode == 11 && self.world.monsters[v].flags & 0x400_0000 != 0)
            && damage.flags & 0x4000 == 0;
        let m = &self.world.monsters[v];
        if m.flags_8 & 0x4000 == 0 {
            let w218 = def.w218 as u16;
            let w21a = def.w21a as u16;
            let max = i32::from(m.object.max_vitality as i16);
            let low = w21a != 0
                && max != 0
                && (i32::from(m.object.vitality as i16) << 16) / max < i32::from(w21a);
            if (w218 != 0 && ratio > w218) || low {
                self.panic_monster(mv.as_deref_mut())?;
                mode = self.world.monsters[v].mode;
            }
        }
        if (s18 || knockback) && mode == 8 {
            let st = self.world.monsters[v].anim_state as i8;
            if st != -1 {
                let atk = self.world.attack_definition(v, i16::from(st))?;
                let flags = atk.map_or(0, |a| a.flags);
                if flags & 0x100 != 0 || damage.flags & 0x4 != 0 {
                    s18 = false;
                    knockback = false;
                } else {
                    let Some(mv) = mv.as_deref_mut() else {
                        return Err(Unmodelled::new(
                            draw_site::HIT_RELEASE_NO_MOVER,
                            format!("monster {id}: the release on a hit without its mover"),
                        ));
                    };
                    self.attack(mv, i16::from(st), 2)?;
                    let m = &mut self.world.monsters[v];
                    if m.flags_8 & 0x4_0000 != 0 {
                        m.flags &= !0x19;
                    }
                    m.flags_8 &= !0x4_0000;
                }
            }
        }
        let m = &self.world.monsters[v];
        let a = usize::try_from(info.attacker).ok().filter(|&a| {
            (lethal || m.flags_8 & 0x4100 == 0)
                && self
                    .world
                    .monsters
                    .get(a)
                    .is_some_and(|x| x.identifier != 0 && x.identifier == info.attacker_id)
        });
        if let Some(a) = a {
            if !s28 && self.world.monsters[a].team == m.team {
                let attacker_speaks = self.rng.draw(draw_site::HIT_SPEAKER) & 1 != 0;
                let (speaker, kind) = if attacker_speaks {
                    (a, if lethal { 14 } else { 7 })
                } else {
                    (v, 8)
                };
                if dealt >= 0 && (attacker_speaks || self.world.monsters[v].mode != 13) {
                    let mover = mv.as_deref().map(|m| (m.x, m.y));
                    self.world.monster_voice_in_hit(speaker, v, mover, kind);
                }
            } else if lethal {
                if def.flags & 0x8_0000 == 0
                    && self.world.monsters[a].flags_8 & 0x4000 != 0
                    && self.rng.draw(draw_site::HIT_VOICE_CHANCE) & 3 != 0
                {
                    self.killer_taunt(a, if a == v { mv.as_deref_mut() } else { None })?;
                }
                if def.flags & 0x8_0000 == 0 {
                    let kind = if def.flags & 0x400 != 0 { 15 } else { 13 };
                    let mover = mv.as_deref().map(|m| (m.x, m.y));
                    self.world.monster_voice_in_hit(a, v, mover, kind);
                }
                let xp = i32::from(def.w1ba).abs();
                let c = self.world.combat_mut(a);
                c.experience = (i32::from(c.experience) + xp).min(0xff) as u8;
                c.byte_8d |= 2;
            } else {
                let r8 = s18 || knockback || mode != 8;
                let gameplay = self.world.formation_globals.gameplay_version;
                if gameplay <= game_options::GAMEPLAY_1_6 {
                    return Err(Unmodelled::new(
                        draw_site::HIT_REACTION_OLD_GAMEPLAY,
                        format!("monster {id}: the hit reaction of gameplay {gameplay:#x}"),
                    ));
                }
                if damage.flags & 8 != 0 {
                    self.damage_flag_8_reaction(v, a, r8, damage, def.ai)?;
                } else {
                    self.hit_engagement(v, a, r8, damage, def.ai)?;
                }
            }
        }
        if dealt < 0 {
            dealt = 0;
        }
        self.world
            .hit_statistics(info.unit, info.attacker, v, dealt, lethal);
        if lethal {
            let mut code = if (def.w19c as u16) < ratio {
                0x27
            } else {
                0x26
            };
            let explosive = match t {
                9 => {
                    if def.group_3c.is_some() {
                        code = 0x29;
                    }
                    false
                }
                10 => {
                    code = 0x26;
                    false
                }
                0 | 1 | 8 => true,
                _ => false,
            };
            if (explosive || mode == 13) && self.world.monsters[v].flags_8 & 0x200_0000 == 0 {
                code = 0x27;
            }
            info.killed = Some(code);
            if s14 {
                info.flags |= 1;
                info.group = None;
            }
            return Ok(());
        }
        if knockback {
            let impulse = knockback_impulse(t, raw_dealt, info.magnitude, def.w46);
            if impulse == 0 {
                let Some(mv) = mv else {
                    return Err(Unmodelled::new(
                        draw_site::MODE_15_NO_MOVER,
                        format!("monster {id}: mode 15 without its mover"),
                    ));
                };
                mv.set_mode(MoveMode::Flinching, ModeState::Value(0), self)?;
            } else {
                let Some(mv) = mv else {
                    return Err(Unmodelled::new(
                        draw_site::KNOCKBACK,
                        format!("monster {id}: mode 16 without its mover"),
                    ));
                };
                let prev_mode = self.world.monsters[v].mode;
                let (vx, vy) = (mv.x, mv.y);
                let mut src_x = info.point[0];
                let mut src_y = info.point[1];
                if let Some(att) = usize::try_from(info.attacker).ok().filter(|&a| {
                    self.world
                        .monsters
                        .get(a)
                        .is_some_and(|x| x.identifier != 0 && x.identifier == info.attacker_id)
                }) {
                    let radius = {
                        let o = &self.world.monsters[v].object;
                        o.bounds(self.world.headers(o.collection))
                            .map_or(0, |b| i32::from(b.0))
                    };
                    let same_point = vx == src_x && vy == src_y;
                    let close = same_point
                        || (src_x.wrapping_sub(vx).wrapping_abs() <= radius.wrapping_mul(2)
                            && src_y.wrapping_sub(vy).wrapping_abs() <= radius.wrapping_mul(2));
                    if close {
                        let (ax, ay) = if att == v {
                            (vx, vy)
                        } else {
                            self.world.monsters[att].position
                        };
                        src_x = ax;
                        src_y = ay;
                        let angle = crate::engine_move::arctangent(
                            ax.wrapping_sub(vx),
                            ay.wrapping_sub(vy),
                        );
                        let facing = mv.facing;
                        if u32::from(angle)
                            .wrapping_sub(u32::from(facing))
                            .wrapping_add(0x3fff)
                            <= 0x7ffe
                        {
                            mv.facing = angle;
                            self.world.monsters[v].facing = angle;
                        }
                    }
                }
                mv.set_mode(MoveMode::Knockback, ModeState::Zero, self)?;
                let dx = vx.wrapping_sub(src_x);
                let dy = vy.wrapping_sub(src_y);
                mv.knockback_angle = crate::engine_move::arctangent(dx, dy);
                let (mesh_w, mesh_h) = self.world.mesh_cells;
                let dest_x = if src_x > vx {
                    src_x.wrapping_sub(vx).max(0)
                } else if src_x < vx {
                    vx.wrapping_add(dx).min(i32::from(mesh_w as i16))
                } else {
                    vx
                };
                let dest_y = if src_y > vy {
                    src_y.wrapping_sub(vy).max(0)
                } else if src_y < vy {
                    vy.wrapping_add(dy).min(i32::from(mesh_h as i16))
                } else {
                    vy
                };
                let keep_existing = prev_mode == 16 && {
                    let cur = i32::from(mv.knockback_speed) + i32::from(mv.knockback_speed / 4);
                    let limit = i32::from(0x6e0000i32.wrapping_div(impulse) as i16);
                    cur >= limit
                };
                if !keep_existing {
                    self.world.monsters[v].flags &= !0x4_0000;
                    mv.target = (dest_x, dest_y);
                    mv.knockback_timer = (impulse.wrapping_mul(10) / 65536) as i16;
                    mv.knockback_speed = (impulse.wrapping_mul(0x6e) / 65536) as i16;
                }
            }
        } else if s18 {
            let Some(mv) = mv else {
                return Err(Unmodelled::new(
                    draw_site::MODE_15_NO_MOVER,
                    format!("monster {id}: mode 15 without its mover"),
                ));
            };
            mv.set_mode(MoveMode::Flinching, ModeState::Value(0), self)?;
        }
        if s14 {
            info.flags |= 1;
            info.group = s48;
        }
        Ok(())
    }
}
