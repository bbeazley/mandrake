use super::*;

impl EngineWorld {
    pub fn carried_launched(
        &mut self,
        m: usize,
        record: Option<i32>,
        rng: &mut EngineRng,
    ) -> Result<(), Unmodelled> {
        let need_hold = self.carried_launched_prepare(m, record)?;
        if need_hold {
            self.set_monster_holding_mode(m, rng, 0)?;
        }
        self.carried_launched_finish(m, rng)
    }

    pub(crate) fn carried_launched_prepare(
        &mut self,
        m: usize,
        record: Option<i32>,
    ) -> Result<bool, Unmodelled> {
        let id = self.monsters[m].identifier;
        let gameplay = self.formation_globals.gameplay_version;
        let carried = i32::from(self.combat(m).carried);
        let at = if carried != -1 {
            let Some(at) = self
                .projectiles
                .iter()
                .position(|p| p.object.index == carried)
            else {
                return Err(Unmodelled::new(
                    draw_site::CARRIED_LAUNCHED_NOT_AT_REST,
                    format!("monster {id}: the carried object isn't a projectile's at rest"),
                ));
            };
            if let Some(index) = record {
                let identifier = self.projectiles[at].object.identifier;
                let Some(definition) = self
                    .projectile_records
                    .iter()
                    .find(|p| p.index == index)
                    .map(|p| p.definition)
                else {
                    return Err(Unmodelled::new(
                        draw_site::CARRIED_LAUNCHED_NO_RECORD,
                        format!("monster {id}: new_projectile's record {index} isn't there"),
                    ));
                };
                let charges = self
                    .artifact_of(definition)?
                    .is_some_and(|(_, a)| a.flags() & 8 != 0)
                    .then_some(self.projectiles[at].object.charges);
                let new = self
                    .projectile_records
                    .iter_mut()
                    .find(|p| p.index == index)
                    .expect("found above");
                if let Some(shape) = new.shape.as_mut() {
                    shape.identifier = identifier;
                    if let Some(charges) = charges {
                        shape.charges = charges;
                    }
                }
            }
            Some(at)
        } else {
            None
        };
        let n = self.combat(m).inventory.len;
        if n != 0 {
            self.inventory_launched_prepare(m, carried)?;
        } else if let Some(at) = at {
            let deleted = self.projectiles.remove(at);
            self.free_objects.insert(deleted.object.index);
            let c = self.combat_mut(m);
            c.carried = -1;
            c.special = -1;
        }
        let c = self.combat(m);
        let need_hold = self.monsters[m].mode == 8
            && ((c.inventory.len != 0 && c.carried != -1)
                || (gameplay > game_options::GAMEPLAY_1_8_3
                    && c.carried == -1
                    && self.own_definition(m) != self.monsters[m].definition));
        Ok(need_hold)
    }

    pub(super) fn inventory_launched_prepare(
        &mut self,
        m: usize,
        old: i32,
    ) -> Result<(), Unmodelled> {
        let id = self.monsters[m].identifier;
        let gameplay = self.formation_globals.gameplay_version;
        let n = self.combat(m).inventory.len;
        if gameplay > game_options::GAMEPLAY_1_3 && n > 0 {
            let c = self.combat(m);
            let carried = c.carried;
            let slots = c.inventory.slots;
            let len = (n as usize).min(9);
            if let Some(k) = slots[..len].iter().position(|&o| o == carried) {
                if carried == -1 {
                    return Err(Unmodelled::new(
                        draw_site::INVENTORY_LAUNCHED_EMPTY_SLOT,
                        format!(
                            "monster {id}: an empty inventory slot taken as the carried object"
                        ),
                    ));
                }
                let mut next = k;
                if gameplay > game_options::GAMEPLAY_1_5 {
                    let definition = |o: i16| {
                        self.projectiles
                            .iter()
                            .find(|p| p.object.index == i32::from(o))
                            .map(|p| p.definition)
                    };
                    let Some(own) = definition(carried) else {
                        return Err(Unmodelled::new(
                            draw_site::INVENTORY_LAUNCHED_CARRIED_NOT_AT_REST,
                            format!(
                                "monster {id}: the carried object isn't a projectile's at rest"
                            ),
                        ));
                    };
                    for (j, &o) in slots[..len].iter().enumerate() {
                        if j == k {
                            continue;
                        }
                        let Some(d) = definition(o) else {
                            return Err(Unmodelled::new(
                                draw_site::INVENTORY_LAUNCHED_OBJECT_NOT_AT_REST,
                                format!(
                                    "monster {id}: inventory object {o} isn't a projectile's at rest"
                                ),
                            ));
                        };
                        if d == own {
                            next = if j > k { j - 1 } else { j };
                            break;
                        }
                    }
                }
                let c = self.combat_mut(m);
                let inv = &mut c.inventory;
                if len - 1 > k {
                    inv.slots.copy_within(k + 1..len, k);
                } else {
                    inv.slots[k] = -1;
                }
                inv.len -= 1;
                let left = i32::from(inv.len);
                if left <= next as i32 {
                    next = (left - 1).max(0) as usize;
                }
                if left == 0 {
                    self.delete_launched(m, old)?;
                    let c = self.combat_mut(m);
                    if i32::from(c.carried) == old {
                        c.carried = -1;
                        c.special = -1;
                    }
                } else {
                    if gameplay > game_options::GAMEPLAY_1_8_3 {
                        self.delete_launched(m, old)?;
                    }
                    let c = self.combat_mut(m);
                    c.carried = c.inventory.slots[next];
                }
            }
        }
        Ok(())
    }

    pub(crate) fn carried_launched_finish(
        &mut self,
        m: usize,
        rng: &mut EngineRng,
    ) -> Result<(), Unmodelled> {
        let id = self.monsters[m].identifier;
        let gameplay = self.formation_globals.gameplay_version;
        if gameplay > game_options::GAMEPLAY_1_3 {
            let carried = i32::from(self.combat(m).carried);
            let p = if carried == -1 {
                None
            } else {
                let Some(p) = self
                    .projectiles
                    .iter()
                    .position(|p| p.object.index == carried)
                else {
                    return Err(Unmodelled::new(
                        draw_site::INVENTORY_LAUNCHED_NOT_AT_REST,
                        format!("monster {id}: the carried object isn't a projectile's at rest"),
                    ));
                };
                Some(p)
            };
            self.switch_monster_artifact(m, p, rng)?;
        }
        self.combat_mut(m).byte_8d |= 8;
        if self.monsters[m].anim_state == 0xbb {
            self.monsters[m].anim_state = 0xff;
        }
        Ok(())
    }

    pub(super) fn delete_launched(&mut self, m: usize, old: i32) -> Result<(), Unmodelled> {
        let Some(at) = self.projectiles.iter().position(|p| p.object.index == old) else {
            return Err(Unmodelled::new(
                draw_site::DELETE_LAUNCHED_NOT_AT_REST,
                format!(
                    "monster {}: the launched object {old} isn't a projectile's at rest",
                    self.monsters[m].identifier
                ),
            ));
        };
        let deleted = self.projectiles.remove(at);
        self.free_objects.insert(deleted.object.index);
        Ok(())
    }

    pub(crate) fn unit_control_switch(
        &mut self,
        m: usize,
        tag: i32,
        rng: &mut EngineRng,
    ) -> Result<(), Unmodelled> {
        let c = self.combat(m);
        if c.inventory.len == 0 {
            return Ok(());
        }
        if tag == 0x6e75_6c6c {
            self.combat_mut(m).carried = -1;
            return self.switch_monster_artifact(m, None, rng);
        }
        let tag = FourCC::new(tag.to_be_bytes());
        let objects = c.inventory.objects().to_vec();
        for object in objects {
            let Some(p) = self
                .projectiles
                .iter()
                .position(|p| p.object.index == i32::from(object))
            else {
                return Err(Unmodelled::new(
                    draw_site::SWITCH_CARRIED_OBJECT_NOT_PROJECTILE,
                    format!(
                        "unit_control 'swit': monster {}: inventory object {object} isn't a \
                         projectile's at rest",
                        self.monsters[m].identifier
                    ),
                ));
            };
            if self.projectiles[p].object.kind == 4 && self.projectiles[p].definition == tag {
                self.combat_mut(m).carried = object;
                return self.switch_monster_artifact(m, Some(p), rng);
            }
        }
        Ok(())
    }

    pub fn delete_monster_carried_object_unit_control(
        &mut self,
        m: usize,
        k: usize,
    ) -> Result<(), Unmodelled> {
        let id = self.monsters[m].identifier;
        let c = self.combat(m);
        if c.carried != -1 && c.inventory.len > 0 {
            let len = (c.inventory.len as usize).min(9);
            let carried = c.carried;
            if let Some(k) = c.inventory.slots[..len].iter().position(|&o| o == carried) {
                let inv = &mut self.combat_mut(m).inventory;
                if len - 1 > k {
                    inv.slots.copy_within(k + 1..len, k);
                } else {
                    inv.slots[k] = -1;
                }
                inv.len -= 1;
            }
        }
        let c = self.combat(m);
        if c.carried != -1 {
            if c.special != -1 && self.formation_globals.gameplay_version <= 0x6ad {
                return Err(Unmodelled::new(
                    draw_site::REMOVE_CARRIED_OLD_GAMEPLAY,
                    format!(
                        "monster {id}: remo's switch_monster_artifact({k}) at gameplay <= 0x6ad"
                    ),
                ));
            }
            let carried = i32::from(c.carried);
            let Some(at) = self
                .projectiles
                .iter()
                .position(|p| p.object.index == carried)
            else {
                return Err(Unmodelled::new(
                    draw_site::REMOVE_CARRIED_NOT_AT_REST,
                    format!("monster {id}: the carried object isn't a projectile's at rest"),
                ));
            };
            let deleted = self.projectiles.remove(at);
            self.free_objects.insert(deleted.object.index);
            self.combat_mut(m).carried = -1;
            if self.combat(m).special != -1 {
                self.calculate_monster_speed(m)?;
            }
        }
        let c = self.combat_mut(m);
        c.byte_8d |= 8;
        c.special = -1;
        if self.monsters[m].anim_state == 0xbb {
            self.monsters[m].anim_state = 0xff;
        }
        Ok(())
    }

    pub(crate) fn tick_artifact_timer(
        &mut self,
        m: usize,
        count_down: bool,
        rng: &mut EngineRng,
    ) -> Result<(), Unmodelled> {
        let gameplay = self.formation_globals.gameplay_version;
        if gameplay <= game_options::GAMEPLAY_1_3 {
            return Ok(());
        }
        if count_down {
            let c = self.combat_mut(m);
            if c.artifact_timer != 0 {
                c.artifact_timer -= 1;
            }
        }
        let c = self.combat(m);
        if c.special == -1 || c.carried == -1 {
            return Ok(());
        }
        let timer = c.artifact_timer;
        if timer == 0 {
            let timed = usize::try_from(c.special)
                .ok()
                .and_then(|idx| self.catalog.artifacts.get(idx))
                .is_some_and(|(_, raw)| Artifact(raw).flags() & 0x80 != 0);
            if timed {
                self.delete_monster_carried_object_monsters(m, rng)?;
            }
        } else {
            let secs = (timer as u32 / 30) as i16;
            let carried = i32::from(c.carried);
            if let Some(held) = self
                .projectiles
                .iter_mut()
                .find(|p| p.object.index == carried)
            {
                let changed = held.charge_time != secs;
                held.charge_time = if secs == 0 {
                    i16::from(gameplay > game_options::GAMEPLAY_1_5_1)
                } else {
                    secs
                };
                if changed {
                    self.combat_mut(m).byte_8d |= 8;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn delete_monster_carried_object_monsters(
        &mut self,
        m: usize,
        rng: &mut EngineRng,
    ) -> Result<(), Unmodelled> {
        let gameplay = self.formation_globals.gameplay_version;
        let old_carried = self.combat(m).carried;
        if old_carried != -1 {
            let next_carried = {
                let c = self.combat_mut(m);
                let len = (c.inventory.len.max(0) as usize).min(9);
                if let Some(k) = c.inventory.slots[..len]
                    .iter()
                    .position(|&o| o == old_carried)
                {
                    if len - 1 > k {
                        c.inventory.slots.copy_within(k + 1..len, k);
                    } else {
                        c.inventory.slots[k] = -1;
                    }
                    c.inventory.len -= 1;
                    let left = c.inventory.len;
                    if left > 0 {
                        let next_slot = k.min((left - 1) as usize);
                        c.inventory.slots[next_slot]
                    } else if gameplay <= 0x63f {
                        -1
                    } else {
                        old_carried
                    }
                } else {
                    -1
                }
            };
            if next_carried != old_carried {
                let old = i32::from(old_carried);
                if let Some(at) = self.projectiles.iter().position(|p| p.object.index == old) {
                    let deleted = self.projectiles.remove(at);
                    self.free_objects.insert(deleted.object.index);
                }
                let c = self.combat_mut(m);
                c.carried = next_carried;
                c.special = -1;
            }
            if gameplay > game_options::GAMEPLAY_1_3 {
                let carried = self.combat(m).carried;
                let p = if carried == -1 {
                    None
                } else {
                    self.projectiles
                        .iter()
                        .position(|p| p.object.index == i32::from(carried))
                };
                self.switch_monster_artifact(m, p, rng)?;
            }
        }
        self.combat_mut(m).byte_8d |= 8;
        if self.monsters[m].anim_state == 0xbb {
            self.monsters[m].anim_state = 0xff;
        }
        Ok(())
    }

    pub(super) fn untracked_catalog_projectiles(&self) -> Vec<FourCC> {
        if self.catalog.projectiles.len() <= self.catalog.projectile_order.len() {
            return Vec::new();
        }
        let mut extra: Vec<FourCC> = self
            .catalog
            .projectiles
            .keys()
            .copied()
            .filter(|t| {
                !self.catalog.projectile_order.contains(t)
                    && !self.extra_projectile_definitions.contains(t)
            })
            .collect();
        extra.sort_unstable_by_key(|t| t.0);
        extra
    }

    pub fn projectile_definition_index(&self, tag: FourCC) -> i16 {
        if let Some(i) = self.catalog.projectile_order.iter().position(|&t| t == tag) {
            return i16::try_from(i).unwrap_or(-1);
        }
        let base_len = self.catalog.projectile_order.len();
        if let Some(j) = self
            .extra_projectile_definitions
            .iter()
            .position(|&t| t == tag)
        {
            return i16::try_from(base_len + j).unwrap_or(-1);
        }
        let extra = self.untracked_catalog_projectiles();
        extra
            .binary_search_by_key(&tag.0, |t| t.0)
            .ok()
            .and_then(|k| {
                i16::try_from(base_len + self.extra_projectile_definitions.len() + k).ok()
            })
            .unwrap_or(-1)
    }

    pub fn projectile_definition_by_index(&self, index: i16) -> Option<FourCC> {
        let i = usize::try_from(index).ok()?;
        let base_len = self.catalog.projectile_order.len();
        if i < base_len {
            return Some(self.catalog.projectile_order[i]);
        }
        let extra_len = self.extra_projectile_definitions.len();
        if i < base_len + extra_len {
            return Some(self.extra_projectile_definitions[i - base_len]);
        }
        let extra = self.untracked_catalog_projectiles();
        extra.get(i - base_len - extra_len).copied()
    }
}
