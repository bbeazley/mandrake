use super::*;

impl EngineWorld {
    pub(super) fn calculate_monster_speed(&mut self, m: usize) -> Result<(), Unmodelled> {
        let c = self.combat(m);
        if c.carried != -1
            && c.special != -1
            && Artifact(&self.catalog.artifacts[c.special as usize].1).flags() & 0x20 != 0
        {
            return Ok(());
        }
        if c.inventory.is_empty() {
            return Ok(());
        }
        let mut speed = self.monsters[m].speed;
        for &object in c.inventory.objects() {
            let Some(definition) = self.held_definition(object) else {
                return Err(Unmodelled::new(
                    draw_site::SPEED_INVENTORY_NOT_AT_REST,
                    format!(
                        "monster {}: inventory object {object} isn't a projectile's at rest",
                        self.monsters[m].identifier
                    ),
                ));
            };
            let Some((_, a)) = self.artifact_of(definition)? else {
                continue;
            };
            if a.flags() & 0x1000 == 0 {
                continue;
            }
            let Some(idx) = self.artifact_becomes_index(&a) else {
                continue;
            };
            if idx == -1 {
                continue;
            }
            let Some(d) = usize::try_from(idx)
                .ok()
                .and_then(|i| self.monster_definitions.get(i))
            else {
                return Err(Unmodelled::new(
                    draw_site::SPEED_ARTIFACT_WITHOUT_UNIT,
                    format!(
                        "monster {}: an inventory artifact of flags 0x1004 with out-of-range +0x30 ({idx})",
                        self.monsters[m].identifier
                    ),
                ));
            };
            speed = speed.min(d.speed);
        }
        self.monsters[m].speed = speed;
        if let Some(Some(mv)) = self.movers.get_mut(m) {
            mv.speed = speed;
        }
        Ok(())
    }

    pub(super) fn carrier_takes(&self, m: usize, proj: FourCC) -> Result<bool, Unmodelled> {
        let gameplay = self.formation_globals.gameplay_version;
        let current = &self.monster_definitions[self.monsters[m].definition];
        let own = &self.monster_definitions[self.own_definition(m)];
        let raw = &own.ai.raw;
        let d = self.projectile_raw(proj)?.unwrap_or_default();
        let class = be_i16(&current.ai.raw, 0x8a);
        if class != -1 && class == be_i16(d, 0x26) {
            return Ok(true);
        }
        let Some((_, a)) = self.artifact_of(proj)? else {
            return Ok(false);
        };
        let Some(t) = a.monster() else {
            return Ok(true);
        };
        if t == own.tag {
            return Ok(true);
        }
        if gameplay <= game_options::GAMEPLAY_1_5_1 || a.flags() & 0x100 == 0 {
            return Ok(false);
        }
        let Some(theirs) = self.monster_definitions.iter().find(|d| d.tag == t) else {
            return Err(Unmodelled::new(
                draw_site::CARRIER_MONSTER_NOT_LOADED,
                format!(
                    "monster {}: the artifact's monster {t} isn't loaded",
                    self.monsters[m].identifier
                ),
            ));
        };
        Ok(theirs.ai.raw.get(4..8) == raw.get(4..8))
    }

    pub(super) fn switch_monster_artifact(
        &mut self,
        m: usize,
        p: Option<usize>,
        rng: &mut EngineRng,
    ) -> Result<(), Unmodelled> {
        let gameplay = self.formation_globals.gameplay_version;
        let id = self.monsters[m].identifier;
        let mut special = if gameplay > game_options::GAMEPLAY_1_7_2 {
            -1
        } else {
            self.combat(m).special
        };
        self.combat_mut(m).byte_8d |= 8;
        let mut target = self.own_definition(m);
        if let Some(p) = p
            && self.projectiles[p].object.kind == 4
            && let Some((k, a)) = self.artifact_of(self.projectiles[p].definition)?
        {
            special = k;
            let charges = self.projectiles[p].object.charges;
            let flags = a.flags();
            let time = be_i16(a.0, 0x32);
            let new_charges =
                (charges == -1).then(|| a.charges(rng, draw_site::SWITCH_ARTIFACT_CHARGES));
            let becomes = match self.artifact_becomes_index(&a) {
                Some(idx) if self.carrier_becomes(m, &a)? => Some(idx),
                _ => None,
            };
            let held = &mut self.projectiles[p];
            if let Some(v) = new_charges {
                held.object.charges = v;
            }
            if held.charge_time < 1 {
                held.charge_time = time;
            }
            let mut timer = None;
            if let Some(idx) = becomes {
                let Some(d) = usize::try_from(idx)
                    .ok()
                    .filter(|&i| i < self.monster_definitions.len())
                else {
                    return Err(Unmodelled::new(
                        draw_site::SWITCH_ARTIFACT_WITHOUT_UNIT,
                        format!(
                            "monster {id}: an artifact of flag 4 with out-of-range +0x30 ({idx})"
                        ),
                    ));
                };
                target = d;
                if flags & 0x80 != 0 {
                    timer = Some(i32::from(held.charge_time) * 30);
                }
            }
            if let Some(ticks) = timer {
                self.combat_mut(m).artifact_timer = ticks;
            }
        }
        self.combat_mut(m).special = special;
        if self.monsters[m].definition != target {
            self.change_monster_definition(m, target, rng)?;
        } else {
            self.calculate_monster_speed(m)?;
            if gameplay <= 0x6ad
                && special != -1
                && self.flag_4(&Artifact(&self.catalog.artifacts[special as usize].1))
            {
                return Err(Unmodelled::new(
                    draw_site::SWITCH_ARTIFACT_OLD_GAMEPLAY,
                    format!(
                        "monster {id}: switch_monster_artifact's artifact branch at gameplay <= 0x6ad"
                    ),
                ));
            }
        }
        if self.combat(m).carried == -1 {
            self.combat_mut(m).special = -1;
        }
        Ok(())
    }

    pub(super) fn carrier_becomes(&self, m: usize, a: &Artifact<'_>) -> Result<bool, Unmodelled> {
        let flags = a.flags();
        let Some(t) = a.monster().filter(|_| flags & 0x10 != 0) else {
            return Ok(true);
        };
        let own = &self.monster_definitions[self.own_definition(m)];
        if t == own.tag {
            return Ok(true);
        }
        if flags & 0x100 == 0 {
            return Ok(false);
        }
        let Some(theirs) = self.monster_definitions.iter().find(|d| d.tag == t) else {
            return Err(Unmodelled::new(
                draw_site::CARRIER_BECOMES_NOT_LOADED,
                format!(
                    "monster {}: the artifact's monster {t} isn't loaded",
                    self.monsters[m].identifier
                ),
            ));
        };
        Ok(theirs.ai.raw.get(4..8) == own.ai.raw.get(4..8))
    }

    pub(super) fn change_monster_definition(
        &mut self,
        m: usize,
        d: usize,
        rng: &mut EngineRng,
    ) -> Result<(), Unmodelled> {
        let gameplay = self.formation_globals.gameplay_version;
        let id = self.monsters[m].identifier;
        let stop = |site: u32, why: &str| {
            Err(Unmodelled::new(
                site,
                format!("monster {id}: a definition change {why}"),
            ))
        };
        if gameplay <= 0x6ad {
            return stop(
                draw_site::CHANGE_DEFINITION_OLD_GAMEPLAY,
                "at gameplay <= 0x6ad",
            );
        }
        let target_collection = tag_ref(&self.monster_definitions[d].ai.raw, 4);
        let restore_unit =
            gameplay > game_options::GAMEPLAY_1_7_2 && self.monsters[m].flags_8 & 0x1000_0000 != 0;
        let special = self.combat(m).special;
        let new_unit = if gameplay > game_options::GAMEPLAY_1_7_2 && special != -1 {
            let a = Artifact(&self.catalog.artifacts[special as usize].1);
            if a.flags() & 0x8_0000 != 0 {
                a.becomes().and_then(|unit_tag| {
                    let info = *self.artifact_units.get(&unit_tag)?;
                    self.unit_rows
                        .contains_key(&(u32::from_be_bytes(unit_tag.0), self.monsters[m].owner))
                        .then_some((unit_tag, info))
                })
            } else {
                None
            }
        } else {
            None
        };
        let effective_collection = if let Some((_, info)) = new_unit {
            target_collection.unwrap_or(info.collection)
        } else if restore_unit {
            target_collection.unwrap_or_else(|| {
                self.morphed_units
                    .get(&m)
                    .map_or(self.monsters[m].object.collection, |p| {
                        p.original_collection
                    })
            })
        } else {
            self.monsters[m].object.collection
        };
        self.apply_pending_orders()?;
        let existing = self.movers.get_mut(m).and_then(Option::take);
        let has_mover = existing.is_some();
        let mode = self.monsters[m].mode;
        let skip_set_mode = (11..=14).contains(&mode) && gameplay > game_options::GAMEPLAY_1_5_1;
        if !has_mover && mode != 1 && !skip_set_mode {
            return stop(
                draw_site::CHANGE_DEFINITION_NO_MOVER,
                &format!("of a monster without its movement model in mode {mode}"),
            );
        }
        let new_tag = self.monster_definitions[d].tag;
        let movement = match self.movement_of_collection(d, effective_collection) {
            Ok(v) => v,
            Err(e) => {
                if let Some(mv) = existing {
                    self.movers[m] = Some(mv);
                }
                return stop(
                    draw_site::CHANGE_DEFINITION_COLLECTION,
                    &format!("to {new_tag}: {e}"),
                );
            }
        };
        let mut mv = match existing {
            Some(mv) => mv,
            None => {
                let (x, y) = self.monsters[m].position;
                crate::engine_move::EngineMover::new(
                    movement.clone(),
                    x,
                    y,
                    self.monsters[m].facing,
                )
            }
        };
        let new = &self.monster_definitions[d];
        let (speed, mana_max, mons_flags, field_199) =
            (new.speed, new.ai.word(0x214), new.flags, new.field_199);
        let own = self.own_definition(m);
        self.monsters[m].definition = d;
        self.refresh_def_impassable();
        self.combat_mut(m).own_definition = (own != d).then_some(own);
        self.monsters[m].speed = speed;
        mv.speed = speed;
        let c = self.combat_mut(m);
        c.mana = c.mana.min(mana_max);
        let restored_prev = if restore_unit {
            let prev = self.morphed_units.remove(&m);
            if let Some(ref prev) = prev {
                let o = &mut self.monsters[m].object;
                o.core = prev.original_core;
                o.collection = target_collection.unwrap_or(prev.original_collection);
                o.permutation = prev.original_permutation;
            } else if let Some(coll) = target_collection {
                self.monsters[m].object.collection = coll;
            }
            self.monsters[m].flags_8 &= !0x1000_0000;
            self.combat_mut(m).byte_8d |= 0x20;
            prev
        } else {
            None
        };
        if let Some((unit_tag, info)) = new_unit {
            let prev =
                if let Some(existing) = restored_prev.or_else(|| self.morphed_units.remove(&m)) {
                    crate::engine_rng::MorphedUnitState {
                        unit: unit_tag,
                        original_core: existing.original_core,
                        original_collection: existing.original_collection,
                        original_permutation: existing.original_permutation,
                    }
                } else {
                    crate::engine_rng::MorphedUnitState {
                        unit: unit_tag,
                        original_core: self.monsters[m].object.core,
                        original_collection: self.monsters[m].object.collection,
                        original_permutation: self.monsters[m].object.permutation,
                    }
                };
            let o = &mut self.monsters[m].object;
            o.core = Some(info.core);
            o.collection = target_collection.unwrap_or(info.collection);
            o.permutation = 0;
            self.monsters[m].flags_8 |= 0x1000_0000;
            self.combat_mut(m).byte_8d |= 0x20;
            self.morphed_units.insert(m, prev);
        }
        let o = &mut self.monsters[m].object;
        o.flags &= !0x1800;
        if mons_flags & 4 != 0 {
            o.flags |= 0x1800;
        }
        if gameplay > game_options::GAMEPLAY_1_7_1 && field_199 & 0x10 != 0 {
            o.flags |= 0x1000;
        }
        self.turn_off_monster_local_group(m);
        self.start_monster_ambient_local_group(m);
        crate::engine_move::set_movement(&mut mv, movement);
        let own_mover = if has_mover {
            self.movers[m] = Some(mv);
            None
        } else {
            Some(mv)
        };
        self.calculate_monster_speed(m)?;
        let mode = self.monsters[m].mode;
        if (11..=14).contains(&mode) && gameplay > game_options::GAMEPLAY_1_5_1 {
            return Ok(());
        }
        let Some(move_mode) = crate::engine_move::MoveMode::from_byte(mode) else {
            return stop(
                draw_site::CHANGE_DEFINITION_MODE,
                &format!("in mode {mode}"),
            );
        };
        let mut mv = match own_mover {
            Some(mv) => mv,
            None => {
                let Some(mv) = self.movers[m].take() else {
                    return stop(
                        draw_site::CHANGE_DEFINITION_NO_MOVER,
                        "of a monster without its movement model",
                    );
                };
                mv
            }
        };
        let mut actions = self.map_actions.take();
        let mut host = crate::engine_attack::NoHost;
        let r = {
            let mut hooks = crate::engine_rng::WorldHooks {
                world: self,
                actions: &mut actions,
                rng,
                monster: m,
                time: 0,
                host: &mut host,
            };
            mv.set_mode(move_mode, crate::engine_move::ModeState::Zero, &mut hooks)
        };
        self.restore_map_actions(actions);
        if has_mover {
            self.movers[m] = Some(mv);
        }
        r
    }

    pub(super) fn movement_of(
        &self,
        m: usize,
        d: usize,
    ) -> Result<crate::engine_move::MovementDefinition, String> {
        self.movement_of_collection(d, self.monsters[m].object.collection)
    }

    pub(super) fn movement_of_collection(
        &self,
        d: usize,
        collection: FourCC,
    ) -> Result<crate::engine_move::MovementDefinition, String> {
        let new = &self.monster_definitions[d];
        let headers = self.collections.get(&collection).map_or(&[][..], |v| v);
        crate::engine_move::MovementDefinition::from_tags(
            new.tag,
            &new.ai.raw,
            headers,
            self.formation_globals.gameplay_version,
        )
    }

    pub fn changed_movement(
        &self,
        m: usize,
        mover: &mut crate::engine_move::EngineMover,
    ) -> Result<(), Unmodelled> {
        let d = self.monsters[m].definition;
        if self.monster_definitions[d].tag == mover.definition.tag {
            return Ok(());
        }
        let movement = self.movement_of(m, d).map_err(|e| {
            Unmodelled::new(
                draw_site::CHANGE_DEFINITION_COLLECTION,
                format!(
                    "monster {}: a definition change to {}: {e}",
                    self.monsters[m].identifier, self.monster_definitions[d].tag
                ),
            )
        })?;
        crate::engine_move::set_movement(mover, movement);
        Ok(())
    }
}
