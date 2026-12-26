use super::*;

impl EngineWorld {
    pub(crate) fn switch_inventory_slot(
        &mut self,
        m: usize,
        target_proj: Option<FourCC>,
        slot: i16,
        rng: &mut EngineRng,
        time: i32,
    ) -> Result<(), Unmodelled> {
        if slot == -1 {
            if self.monsters[m].anim_state != 0xff && self.monsters[m].mode == 8 {
                self.set_monster_action_holding_for_attack(m, rng, time)?;
            }
            self.combat_mut(m).carried = -1;
            if self.combat(m).special != -1 {
                self.switch_monster_artifact(m, None, rng)?;
            }
            self.combat_mut(m).byte_8d |= 8;
            return Ok(());
        }
        let Some(target_proj) = target_proj else {
            return Ok(());
        };
        let c = self.combat(m);
        let len = c.inventory.len.clamp(0, 9) as usize;
        let slots = c.inventory.slots;
        let chosen = if slot >= 0
            && (slot as usize) < len
            && self.held_definition(slots[slot as usize]) == Some(target_proj)
        {
            Some(slot as usize)
        } else {
            slots[..len]
                .iter()
                .position(|&o| self.held_definition(o) == Some(target_proj))
        };
        if self.monsters[m].anim_state != 0xff && self.monsters[m].mode == 8 {
            self.set_monster_action_holding_for_attack(m, rng, time)?;
        }
        let next_obj = chosen.map_or(-1, |k| slots[k]);
        self.combat_mut(m).carried = next_obj;
        let held_pos = if next_obj == -1 {
            None
        } else {
            self.projectiles
                .iter()
                .position(|p| p.object.index == i32::from(next_obj))
        };
        self.switch_monster_artifact(m, held_pos, rng)?;
        self.combat_mut(m).byte_8d |= 8;
        Ok(())
    }

    pub(crate) fn drop_inventory_matching(
        &mut self,
        m: usize,
        target_proj: Option<FourCC>,
        slot: i16,
        rng: &mut EngineRng,
        time: i32,
    ) -> Result<(), Unmodelled> {
        let c = self.combat(m);
        let len = c.inventory.len.clamp(0, 9) as usize;
        if len == 0 {
            return Ok(());
        }
        let slots = c.inventory.slots;
        let chosen = if slot == -1 {
            if c.carried == -1 {
                return Ok(());
            }
            slots[..len].iter().position(|&o| o == c.carried)
        } else {
            let Some(target_proj) = target_proj else {
                return Ok(());
            };
            if slot >= 0
                && (slot as usize) < len
                && self.held_definition(slots[slot as usize]) == Some(target_proj)
            {
                Some(slot as usize)
            } else {
                slots[..len]
                    .iter()
                    .position(|&o| self.held_definition(o) == Some(target_proj))
            }
        };
        if let Some(k) = chosen {
            self.drop_inventory_slot(m, k, rng, time)?;
        }
        Ok(())
    }

    pub(crate) fn drop_inventory_slot(
        &mut self,
        m: usize,
        slot: usize,
        rng: &mut EngineRng,
        time: i32,
    ) -> Result<(), Unmodelled> {
        let len = self.combat(m).inventory.len.clamp(0, 9) as usize;
        if slot >= len {
            return Ok(());
        }
        let obj_idx = self.combat(m).inventory.slots[slot];
        let Some(p_pos) = self
            .projectiles
            .iter()
            .position(|p| p.object.index == i32::from(obj_idx))
        else {
            return Ok(());
        };
        let definition = self.projectiles[p_pos].definition;
        let obj_identifier = self.projectiles[p_pos].object.identifier;
        let obj_charges = self.projectiles[p_pos].object.charges;
        let arti_flags = self.artifact_flags(definition)?.unwrap_or(0);
        if arti_flags & 0x40 != 0 {
            return Ok(());
        }
        if self.monsters[m].anim_state != 0xff && self.monsters[m].mode == 8 {
            self.set_monster_action_holding_for_attack(m, rng, time)?;
        }
        let mon = &self.monsters[m];
        let desc = crate::projectile_groups::ProjectileDescriptor {
            definition,
            flags: 0,
            position: [mon.position.0, mon.position.1, mon.object.z],
            velocity: [0; 3],
            facing: mon.facing,
            elevation: 0,
            word_1c: 0,
            owner_monster: m as i16,
            parent: -1,
            owner_object: i32::from(obj_idx),
            target: -1,
            target_point: [0; 3],
        };
        let made = crate::projectile_groups::new_projectile(
            &mut crate::projectile_groups::EngineSpawn {
                world: self,
                rng,
                source: None,
                host: None,
            },
            &desc,
        )?;
        if let Some(record_idx) = made
            && let Some(rec) = self
                .projectile_records
                .iter_mut()
                .find(|p| p.index == record_idx)
            && let Some(shape) = rec.shape.as_mut()
        {
            shape.identifier = obj_identifier;
            if arti_flags & 8 != 0 {
                shape.charges = obj_charges;
            }
        }
        let was_carried = self.combat(m).carried == obj_idx;
        if was_carried {
            self.monsters[m].object.flags |= 4;
            self.combat_mut(m).carried = -1;
            self.switch_monster_artifact(m, None, rng)?;
            self.combat_mut(m).byte_8d |= 8;
        }
        if let Some(at) = self
            .projectiles
            .iter()
            .position(|p| p.object.index == i32::from(obj_idx))
        {
            let deleted = self.projectiles.remove(at);
            self.free_objects.insert(deleted.object.index);
        }
        {
            let inv = &mut self.combat_mut(m).inventory;
            let cur_len = inv.len.clamp(0, 9) as usize;
            inv.slots[slot] = -1;
            if cur_len > 0 && slot < cur_len - 1 {
                inv.slots.copy_within(slot + 1..cur_len, slot);
                inv.slots[cur_len - 1] = -1;
            }
            inv.len = cur_len.saturating_sub(1) as i8;
        }
        self.calculate_monster_speed(m)
    }

    pub fn execute_inventory_prev_command(
        &mut self,
        unit_ids: &[u16],
        player: i16,
        rng: &mut EngineRng,
        time: i32,
    ) -> Result<(), Unmodelled> {
        self.execute_inventory_cycle_command(unit_ids, false, player, rng, time)
    }

    pub fn execute_inventory_next_command(
        &mut self,
        unit_ids: &[u16],
        player: i16,
        rng: &mut EngineRng,
        time: i32,
    ) -> Result<(), Unmodelled> {
        self.execute_inventory_cycle_command(unit_ids, true, player, rng, time)
    }

    pub(super) fn execute_inventory_cycle_command(
        &mut self,
        unit_ids: &[u16],
        forward: bool,
        player: i16,
        rng: &mut EngineRng,
        time: i32,
    ) -> Result<(), Unmodelled> {
        let max = if self.formation_globals.gameplay_version > game_options::GAMEPLAY_1_3 {
            0x7e
        } else {
            0x1e
        };
        let monsters: Vec<usize> = unit_ids
            .iter()
            .take(max)
            .filter_map(|&id| self.monster_index_by_identifier(id))
            .collect();
        let filtered = self.filter_command_monsters(&monsters, -1, player);
        for m in filtered {
            self.cycle_inventory_slot(m, forward, rng, time)?;
        }
        Ok(())
    }

    pub(crate) fn cycle_inventory_slot(
        &mut self,
        m: usize,
        forward: bool,
        rng: &mut EngineRng,
        time: i32,
    ) -> Result<(), Unmodelled> {
        let len = self.combat(m).inventory.len.clamp(0, 9) as usize;
        if len == 0 {
            return Ok(());
        }
        if self.monsters[m].anim_state != 0xff && self.monsters[m].mode == 8 {
            self.set_monster_action_holding_for_attack(m, rng, time)?;
        }
        let len = self.combat(m).inventory.len.clamp(0, 9) as usize;
        if len == 0 {
            return Ok(());
        }
        let slots = self.combat(m).inventory.slots;
        let carried = self.combat(m).carried;
        if carried == -1 {
            let next_obj = if forward { slots[0] } else { slots[len - 1] };
            self.combat_mut(m).carried = next_obj;
            let held_pos = if next_obj == -1 {
                None
            } else {
                self.projectiles
                    .iter()
                    .position(|p| p.object.index == i32::from(next_obj))
            };
            self.switch_monster_artifact(m, held_pos, rng)?;
            self.combat_mut(m).byte_8d |= 8;
            return Ok(());
        }
        let Some(cur_slot) = slots[..len].iter().position(|&o| o == carried) else {
            return Ok(());
        };
        let mut duplicate = [false; 9];
        for i in 0..len {
            if duplicate[i] {
                continue;
            }
            let Some(def_i) = self.held_definition(slots[i]) else {
                continue;
            };
            for j in (i + 1)..len {
                if self.held_definition(slots[j]) == Some(def_i) {
                    duplicate[j] = true;
                }
            }
        }
        let next_slot = if forward {
            ((cur_slot + 1)..len).find(|&k| !duplicate[k])
        } else {
            (0..cur_slot).rev().find(|&k| !duplicate[k])
        };
        if let Some(k) = next_slot {
            let next_obj = slots[k];
            self.combat_mut(m).carried = next_obj;
            let held_pos = if next_obj == -1 {
                None
            } else {
                self.projectiles
                    .iter()
                    .position(|p| p.object.index == i32::from(next_obj))
            };
            self.switch_monster_artifact(m, held_pos, rng)?;
            self.combat_mut(m).byte_8d |= 8;
        } else {
            self.combat_mut(m).carried = -1;
            if self.combat(m).special != -1 {
                self.switch_monster_artifact(m, None, rng)?;
            }
            self.combat_mut(m).byte_8d |= 8;
        }
        Ok(())
    }
}
