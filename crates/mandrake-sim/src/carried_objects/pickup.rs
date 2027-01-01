use super::*;

impl EngineWorld {
    pub fn give_object_to_monster(
        &mut self,
        m: usize,
        identifier: i16,
        rng: &mut EngineRng,
    ) -> Result<u32, Unmodelled> {
        let Some(object) = self
            .filter_objects()
            .into_iter()
            .find(|o| o.identifier != 0 && o.identifier == identifier)
        else {
            return Ok(0);
        };
        self.give_object_at(m, object.index as i16, identifier, rng)
    }

    pub(super) fn object_to_pick_up(
        &self,
        m: usize,
        index: i16,
        identifier: i16,
    ) -> Result<Option<PickUp>, Unmodelled> {
        self.object_to_pick_up_in(
            m,
            (index, identifier),
            &self.projectile_records,
            &self.dormant_objects,
        )
    }

    pub(super) fn object_to_pick_up_in(
        &self,
        m: usize,
        (index, identifier): (i16, i16),
        records: &[Box<crate::projectiles::FlightProjectile>],
        dormant: &[crate::flight::DormantObject],
    ) -> Result<Option<PickUp>, Unmodelled> {
        let id = self.monsters[m].identifier;
        let index = i32::from(index);
        let is =
            |o: &crate::engine_rng::EngineObject| o.index == index && o.identifier == identifier;
        let found = self
            .projectiles
            .iter()
            .find(|p| is(&p.object))
            .map(|p| (Some(p.definition), &p.object))
            .or_else(|| {
                dormant
                    .iter()
                    .find(|d| is(&d.object))
                    .map(|d| (Some(d.definition), &d.object))
            })
            .or_else(|| {
                records.iter().find_map(|p| {
                    p.shape
                        .as_ref()
                        .filter(|o| is(o))
                        .map(|o| (Some(p.definition), o))
                })
            })
            .or_else(|| {
                self.scenery
                    .iter()
                    .find(|s| !s.deleted && is(&s.object))
                    .map(|s| (s.projectile, &s.object))
            });
        let Some((projectile, o)) = found else {
            return Ok(None);
        };
        if o.no_shape {
            return Ok(None);
        }
        let slot = o.shading_slot;
        if o.flags & 0x10_0000 != 0 {
            return Ok(Some(PickUp {
                projectile,
                slot,
                forced: true,
            }));
        }
        if o.kind != 3 && o.kind != 4 {
            return Ok(None);
        }
        if projectile.is_none() {
            return Err(Unmodelled::new(
                draw_site::PICK_UP_NO_LIST,
                format!("monster {id}: picking up object {index} of no list"),
            ));
        }
        Ok(Some(PickUp {
            projectile,
            slot,
            forced: false,
        }))
    }

    pub(super) fn could_pick_up_found(&self, m: usize, found: &PickUp) -> Result<u32, Unmodelled> {
        match (found.forced, found.projectile) {
            (true, _) => Ok(3),
            (false, Some(projectile)) => self.could_pick_up(m, projectile, found.slot),
            (false, None) => unreachable!("object_to_pick_up stops first"),
        }
    }

    pub fn monster_could_pick_up_object(
        &self,
        m: usize,
        index: i16,
        identifier: i16,
    ) -> Result<u32, Unmodelled> {
        match self.object_to_pick_up(m, index, identifier)? {
            Some(found) => self.could_pick_up_found(m, &found),
            None => Ok(0),
        }
    }

    pub fn monster_could_pick_up_object_in(
        &self,
        m: usize,
        (index, identifier): (i16, i16),
        records: &[Box<crate::projectiles::FlightProjectile>],
        dormant: &[crate::flight::DormantObject],
    ) -> Result<u32, Unmodelled> {
        match self.object_to_pick_up_in(m, (index, identifier), records, dormant)? {
            Some(found) => self.could_pick_up_found(m, &found),
            None => Ok(0),
        }
    }

    pub(crate) fn pick_up_point(&self, index: i16, identifier: i16) -> Option<(i32, i32)> {
        self.filter_objects()
            .into_iter()
            .find(|o| o.index == i32::from(index) && o.identifier == identifier)
            .map(|o| o.point)
    }

    pub fn execute_pick_up_command(
        &mut self,
        monsters: &[usize],
        index: i16,
        identifier: i16,
        player: i16,
    ) -> Result<(), Unmodelled> {
        self.execute_pick_up(monsters, index, identifier, -1, player)
    }

    pub fn handle_pick_up_command(
        &mut self,
        source: i32,
        monsters: &[usize],
        index: i16,
        identifier: i16,
    ) -> Result<(), Unmodelled> {
        if source == -1 {
            return Err(Unmodelled::new(
                draw_site::PICK_UP_COMMAND_QUEUE,
                "handle_pick_up_command: queue_outgoing_command",
            ));
        }
        let max = if self.formation_globals.gameplay_version > game_options::GAMEPLAY_1_3 {
            0x7e
        } else {
            0x1e
        };
        let monsters: Vec<usize> = monsters.iter().take(max).copied().collect();
        let player = self.local_player;
        self.execute_pick_up(&monsters, index, identifier, source, player)
    }

    pub(super) fn execute_pick_up(
        &mut self,
        monsters: &[usize],
        index: i16,
        identifier: i16,
        source: i32,
        player: i16,
    ) -> Result<(), Unmodelled> {
        for m in self.filter_command_monsters(monsters, source, player) {
            if self.monster_could_pick_up_object(m, index, identifier)? == 0 {
                continue;
            }
            let c = self.combat_mut(m);
            c.pending = -1;
            c.pick_up = (index, identifier);
            let o = &mut self.monsters[m];
            o.object.flags &= !crate::collide::OBJECT_POSED;
            o.flags_8 &= 0xf7db_f9ff;
            o.flags = (o.flags & 0x7f07_ff62) | 0x4022;
            if let Some(Some(mv)) = self.movers.get_mut(m) {
                mv.waypoints.clear();
            }
        }
        Ok(())
    }

    pub(super) fn delete_object_at_rest(&mut self, index: i32) {
        self.projectiles.retain(|p| p.object.index != index);
        self.dormant_objects.retain(|d| d.object.index != index);
        for s in self.scenery.iter_mut() {
            if !s.deleted && s.object.index == index {
                s.deleted = true;
                self.scenery_taken.push(index);
            }
        }
        self.free_objects.insert(index);
    }

    pub(super) fn object_at_rest_mut(
        &mut self,
        index: i32,
    ) -> Option<(&mut EngineObject, &mut FourCC)> {
        if let Some(p) = self
            .projectiles
            .iter_mut()
            .find(|p| p.object.index == index)
        {
            return Some((&mut p.object, &mut p.definition));
        }
        if let Some(d) = self
            .dormant_objects
            .iter_mut()
            .find(|d| d.object.index == index)
        {
            return Some((&mut d.object, &mut d.definition));
        }
        self.scenery
            .iter_mut()
            .find(|s| !s.deleted && s.object.index == index)
            .and_then(|s| Some((&mut s.object, s.projectile.as_mut()?)))
    }

    pub fn give_object_at(
        &mut self,
        m: usize,
        index: i16,
        identifier: i16,
        rng: &mut EngineRng,
    ) -> Result<u32, Unmodelled> {
        let gameplay = self.formation_globals.gameplay_version;
        let id = self.monsters[m].identifier;
        let Some(found) = self.object_to_pick_up(m, index, identifier)? else {
            return Ok(0);
        };
        let result = self.could_pick_up_found(m, &found)?;
        if matches!(result, 0 | 3) {
            return Ok(0);
        }
        let mut projectile = found.projectile;
        let object_index = i32::from(index);
        if let Some(at) = self
            .projectile_records
            .iter()
            .position(|p| p.shape.as_ref().is_some_and(|o| o.index == object_index))
        {
            let mut record = self.projectile_records.remove(at);
            if let Some(d) = crate::flight::sleep_projectile(&mut record, Some(&self.flag_data)) {
                self.dormant_objects.push(d);
                self.monster_index.mark_solid_dirty();
            }
        }
        if result & 8 != 0 {
            let from = projectile.expect("could_pick_up's replacement has a definition");
            let next = self
                .projectile_raw(from)?
                .and_then(|d| tag_ref(d, 0x5c))
                .expect("could_pick_up took the replacement");
            if let Some((_, definition)) = self.object_at_rest_mut(object_index) {
                *definition = next;
            }
            projectile = Some(next);
        }
        if result & 4 != 0 {
            let c = self.combat_mut(m);
            c.ammunition = c.ammunition.wrapping_add(1);
            c.byte_8d |= 0x80;
            self.delete_object_at_rest(object_index);
            return Ok(result);
        }
        if result & 0x20 != 0 {
            let projectile = projectile.expect("could_pick_up's charges have a definition");
            return self.recharge_from(m, object_index, projectile, result, rng);
        }
        self.hold_object(object_index);
        let Some(p) = self
            .projectiles
            .iter()
            .position(|p| p.object.index == object_index)
        else {
            return Err(Unmodelled::new(
                draw_site::GIVE_OBJECT_NO_LIST,
                format!("monster {id}: carrying object {object_index} of no list"),
            ));
        };
        let c = self.combat_mut(m);
        if result & 0x10 != 0 {
            c.inventory.push(index);
        }
        c.byte_8d |= 8;
        c.carried = index;
        let artifact = match projectile {
            Some(projectile) => self.artifact_of(projectile)?,
            None => None,
        };
        let new = match &artifact {
            Some((k, a)) => {
                if self.projectiles[p].object.charges == -1 {
                    let flags = a.flags();
                    let v = a.charges(rng, draw_site::GIVE_OBJECT_CHARGES);
                    self.projectiles[p].object.charges = v;
                    if flags & 0x2000 != 0 {
                        let facing = self.projectiles[p].facing;
                        self.monsters[m].facing = facing;
                        if let Some(Some(mv)) = self.movers.get_mut(m) {
                            mv.facing = facing;
                        }
                    }
                }
                Some(*k)
            }
            None => None,
        };
        self.combat_mut(m).special = new.unwrap_or(-1);
        if gameplay >= 0x515 {
            self.switch_monster_artifact(m, Some(p), rng)?;
            if gameplay > game_options::GAMEPLAY_1_7 && self.monsters[m].anim_state == 0xbb {
                self.monsters[m].anim_state = 0xff;
            }
        }
        let held = &mut self.projectiles[p].object;
        held.flags = held.flags & !OBJECT_CLEARED_WHEN_CARRIED | OBJECT_NO_SHAPE;
        held.no_shape = true;
        Ok(result)
    }

    pub(crate) fn put_away_carried_artifact(
        &mut self,
        m: usize,
        rng: &mut EngineRng,
    ) -> Result<(), Unmodelled> {
        let gameplay = self.formation_globals.gameplay_version;
        let raw = &self.monster_definitions[self.own_definition(m)].ai.raw;
        let c = self.combat(m);
        if be_i32(raw, 0) as u32 & MONS_HAS_INVENTORY == 0
            || c.inventory.len <= 0
            || c.carried == -1
        {
            return Ok(());
        }
        let keeps = raw.get(0x224).is_some_and(|b| b & 2 != 0);
        let carried = c.carried;
        let Some(definition) = self.held_definition(carried) else {
            return Err(Unmodelled::new(
                draw_site::PUT_AWAY_NOT_AT_REST,
                format!(
                    "monster {}: the carried object {carried} isn't a projectile's at rest",
                    self.monsters[m].identifier
                ),
            ));
        };
        let Some((_, a)) = self.artifact_of(definition)? else {
            return Ok(());
        };
        if a.flags() & 0x20 != 0 && (gameplay <= game_options::GAMEPLAY_1_7_2 || !keeps) {
            return Ok(());
        }
        self.combat_mut(m).carried = -1;
        self.switch_monster_artifact(m, None, rng)
    }

    pub fn initial_inventory(
        &mut self,
        m: usize,
        group: FourCC,
        rng: &mut EngineRng,
    ) -> Result<(), Unmodelled> {
        let gameplay = self.formation_globals.gameplay_version;
        let Some(g) = self.catalog.groups.get(&group).cloned() else {
            return Err(Unmodelled::new(
                draw_site::INITIAL_INVENTORY_GROUP_MISSING,
                format!("prgr {group} (an initial inventory) not loaded"),
            ));
        };
        for part in &g.parts {
            let (base, delta) = part.count();
            let mut n = i32::from(base);
            if delta > 0 {
                n += (i32::from(delta) * i32::from(rng.draw(draw_site::INITIAL_INVENTORY_COUNT)))
                    >> 16;
            }
            if part.projectile.is_some() {
                for _ in 0..n.max(0) {
                    let r = rng.draw(draw_site::INITIAL_INVENTORY_PART);
                    let definition = if r <= part.threshold() {
                        part.projectile
                    } else {
                        part.projectile_18
                    };
                    let Some(definition) = definition else {
                        continue;
                    };
                    if self.inventory_object(m, definition, rng)?
                        && gameplay > game_options::GAMEPLAY_1_7_2
                    {
                        self.put_away_carried_artifact(m, rng)?;
                    }
                }
            }
            if gameplay <= game_options::GAMEPLAY_1_7_2 {
                self.put_away_carried_artifact(m, rng)?;
            }
        }
        Ok(())
    }

    pub(super) fn inventory_object(
        &mut self,
        m: usize,
        definition: FourCC,
        rng: &mut EngineRng,
    ) -> Result<bool, Unmodelled> {
        let o = &self.monsters[m];
        let desc = crate::projectile_groups::ProjectileDescriptor {
            definition,
            flags: 0,
            position: [o.position.0, o.position.1, o.object.z],
            velocity: o.object.velocity,
            facing: o.facing,
            elevation: 0,
            word_1c: 0,
            owner_monster: -1,
            parent: -1,
            owner_object: -1,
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
        let Some(record) = made else {
            return Ok(false);
        };
        let Some((index, identifier)) = self
            .projectile_records
            .iter()
            .find(|p| p.index == record)
            .and_then(|p| p.shape.as_ref())
            .map(|o| (o.index, o.identifier))
        else {
            return Err(Unmodelled::new(
                draw_site::INITIAL_INVENTORY_NO_OBJECT,
                format!("initial inventory: record {record} of {definition} has no object"),
            ));
        };
        if self.give_object_at(m, index as i16, identifier, rng)? != 0 {
            return Ok(true);
        }
        if let Some(at) = self
            .projectile_records
            .iter()
            .position(|p| p.index == record)
        {
            self.projectile_records.remove(at);
        }
        self.delete_object_at_rest(index);
        Ok(false)
    }

    pub(super) fn hold_object(&mut self, object_index: i32) {
        if let Some(pos) = self
            .dormant_objects
            .iter()
            .position(|d| d.object.index == object_index)
        {
            let d = self.dormant_objects.remove(pos);
            self.register_projectile_definition(d.definition);
            self.projectiles.push(crate::engine_rng::EngineProjectile {
                marker: usize::MAX,
                identifier: d.object.identifier,
                definition: d.definition,
                first_draw: 0,
                object: d.object,
                position: (d.position[0], d.position[1]),
                charge_time: 0,
                facing: d.facing,
                elevation: d.elevation,
                cell_link: d.cell_link,
            });
            self.monster_index.mark_solid_dirty();
        }
        if let Some(s) = self
            .scenery
            .iter_mut()
            .find(|s| !s.deleted && s.object.index == object_index)
            && let Some(definition) = s.projectile
        {
            s.deleted = true;
            self.scenery_taken.push(object_index);
            let p = crate::engine_rng::EngineProjectile {
                marker: usize::MAX,
                identifier: s.object.identifier,
                definition,
                first_draw: 0,
                object: s.object.clone(),
                position: s.position,
                charge_time: 0,
                facing: s.facing,
                elevation: 0,
                cell_link: s.cell_link,
            };
            self.register_projectile_definition(definition);
            self.projectiles.push(p);
            self.monster_index.mark_solid_dirty();
        }
    }

    pub(super) fn recharge_from(
        &mut self,
        m: usize,
        object: i32,
        projectile: FourCC,
        result: u32,
        rng: &mut EngineRng,
    ) -> Result<u32, Unmodelled> {
        let gameplay = self.formation_globals.gameplay_version;
        let held = self
            .recharge_target(m, projectile)?
            .expect("could_pick_up verified a recharge target");
        let target = self
            .projectiles
            .iter()
            .position(|p| p.object.index == i32::from(held))
            .expect("recharge_target holds it");
        let target_definition = self.projectiles[target].definition;
        let (max, base, delta) = {
            let (_, a) = self
                .artifact_of(target_definition)?
                .expect("recharge target has an artifact definition");
            (
                i32::from(a.max_charges()),
                i32::from(be_i16(a.0, 0x0a)),
                be_i16(a.0, 0x0c),
            )
        };
        let own = self
            .object_at_rest_mut(object)
            .map_or(-1, |(o, _)| i32::from(o.charges));
        let add = if projectile != target_definition {
            1
        } else if own != -1 {
            own
        } else if delta > 0 {
            base + ((i32::from(delta) * i32::from(rng.draw(draw_site::RECHARGE_AMOUNT))) >> 16)
        } else {
            base
        };
        let total = i32::from(self.projectiles[target].object.charges) + add;
        let charges = total.min(max);
        self.projectiles[target].object.charges = charges as i16;
        let left = total - charges;
        if self.combat(m).carried != held {
            let c = self.combat_mut(m);
            c.carried = held;
            c.special = -1;
            self.switch_monster_artifact(m, Some(target), rng)?;
        }
        self.combat_mut(m).byte_8d |= 0x80;
        if left == 0 || gameplay <= 0x70d {
            self.delete_object_at_rest(object);
            return Ok(result);
        }
        if let Some((o, _)) = self.object_at_rest_mut(object) {
            o.charges = left as i16;
        }
        let c = self.combat(m);
        let raw = &self.monster_definitions[self.monsters[m].definition].ai.raw;
        if be_i32(raw, 0) as u32 & MONS_HAS_INVENTORY != 0 && c.inventory.len < c.inventory_size {
            self.hold_object(object);
            self.combat_mut(m).inventory.push(object as i16);
            if let Some(p) = self
                .projectiles
                .iter_mut()
                .find(|p| p.object.index == object)
            {
                p.object.flags = p.object.flags & !OBJECT_CLEARED_WHEN_CARRIED | OBJECT_NO_SHAPE;
                p.object.no_shape = true;
            }
        }
        Ok(result)
    }

    pub(crate) fn attack_takes_carried(&mut self, m: usize, a: i16) -> Result<FourCC, Unmodelled> {
        let id = self.monsters[m].identifier;
        let Some(projectile) = self.carried_projectile(m) else {
            return Err(Unmodelled::new(
                draw_site::ATTACK_CARRIED_NOT_AT_REST,
                format!("monster {id}: the carried object isn't a projectile's at rest"),
            ));
        };
        let definition = self.monsters[m].definition;
        if let Some(attack) = self.monster_definitions[definition].ai.attack_mut(a as i8) {
            attack.projectile = Some(projectile);
        }
        Ok(projectile)
    }

    pub(crate) fn special_launched(
        &mut self,
        m: usize,
        pre_launch_anim_state: u8,
    ) -> Result<bool, Unmodelled> {
        let c = self.combat(m);
        if c.special == -1 || c.carried == -1 {
            return Ok(false);
        }
        let special_attack = self.monsters[m].anim_state == 0xbb;
        let changed = self.own_definition(m) != self.monsters[m].definition;
        let art = Artifact(&self.catalog.artifacts[c.special as usize].1).flags();
        let charge_on_interrupt = !special_attack
            && !changed
            && pre_launch_anim_state == 0xbb
            && self.formation_globals.gameplay_version > game_options::GAMEPLAY_1_8_3
            && art & 0x20_0000 != 0;
        if !(special_attack || changed || charge_on_interrupt) {
            return Ok(false);
        }
        let carried = i32::from(c.carried);
        let Some(at) = self
            .projectiles
            .iter()
            .position(|p| p.object.index == carried)
        else {
            return Err(Unmodelled::new(
                draw_site::SPECIAL_LAUNCHED_NOT_PROJECTILE,
                format!(
                    "monster {}: the special ability's object isn't a projectile's",
                    self.monsters[m].identifier
                ),
            ));
        };
        let mut charges = self.projectiles[at].object.charges;
        if charges > 0 {
            if !charge_on_interrupt && pre_launch_anim_state != 0xbb && art & 0x4000 != 0 {
                return Ok(false);
            }
            charges -= 1;
            self.projectiles[at].object.charges = charges;
            self.combat_mut(m).byte_8d |= 8;
        }
        Ok(charges == 0 && art & 2 != 0)
    }
}
