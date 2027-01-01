use super::*;

pub(crate) fn kill_body_in_mode_13(flags_8: u32, mode: u8) -> bool {
    flags_8 & 0x200_0000 == 0 && mode == 13
}

pub(crate) fn kill_descriptor_mode_flags(flags_8: u32, mode: u8) -> u32 {
    if kill_body_in_mode_13(flags_8, mode) {
        0x14
    } else if mode == 11 {
        0x10
    } else {
        0
    }
}

pub(super) fn mons_flags(raw: &[u8]) -> u32 {
    raw.get(..4)
        .map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

impl EngineWorld {
    pub(super) fn carried_charges(&self, carried: i32) -> i16 {
        self.projectiles
            .iter()
            .find(|p| p.object.index == carried)
            .map_or(-1, |p| p.object.charges)
    }

    pub(super) fn delete_held_object(&mut self, object: i32) -> Result<(), Unmodelled> {
        let Some(at) = self
            .projectiles
            .iter()
            .position(|p| p.object.index == object)
        else {
            return Err(Unmodelled::new(
                draw_site::DELETE_HELD_NOT_AT_REST,
                format!("delete_object: object {object} isn't at rest"),
            ));
        };
        let deleted = self.projectiles.remove(at);
        self.free_objects.insert(deleted.object.index);
        Ok(())
    }

    pub(super) fn held_projectile(&self, object: i32) -> Option<FourCC> {
        self.projectiles
            .iter()
            .find(|p| p.object.index == object && p.object.kind == 4)
            .map(|p| p.definition)
    }
}

pub(super) fn drop_ammunition(
    w: &mut dyn ProjectileWorld,
    mons_flags: u32,
    projectile: Option<FourCC>,
    count: i16,
    desc: &GroupDescriptor,
    flags: u32,
) -> Result<bool, Unmodelled> {
    let Some(projectile) = projectile else {
        return Ok(false);
    };
    if mons_flags & 0x4_0000 != 0 {
        let class = w.catalog().projectiles.get(&projectile).map(|p| p.class());
        if desc.flags & 0x20 == 0 || !matches!(class, Some(8 | 9)) {
            return Ok(false);
        }
    }
    for _ in 0..count {
        let record = ammunition_group_part(w, desc, projectile)?;
        if flags & 1 == 0 {
            continue;
        }
        let Some(record) = record else {
            continue;
        };
        let definition = w.projectile_mut(record).map(|p| p.definition);
        let artifact = definition
            .and_then(|d| w.catalog().projectiles.get(&d))
            .is_some_and(|d| crate::engine_rng::tag_ref(&d.raw, 0x78).is_some());
        if artifact {
            let Some(shape) = w.projectile_mut(record).and_then(|p| p.shape.as_mut()) else {
                return Err(Unmodelled::new(
                    draw_site::DROP_AMMUNITION_NO_OBJECT,
                    format!("drop_ammunition: record {record} has no object"),
                ));
            };
            shape.charges = 1;
        }
    }
    Ok(true)
}

pub fn ammunition_group_part(
    w: &mut dyn ProjectileWorld,
    desc: &GroupDescriptor,
    projectile: FourCC,
) -> Result<Option<i32>, Unmodelled> {
    let Some((def_flags, def_class)) = w
        .catalog()
        .projectiles
        .get(&projectile)
        .map(|d| (d.flags, d.class()))
    else {
        return Err(Unmodelled::new(
            draw_site::AMMUNITION_PART_NOT_LOADED,
            format!("proj {projectile} not loaded"),
        ));
    };
    let src = w.object(desc.object).ok_or_else(|| {
        Unmodelled::new(
            draw_site::AMMUNITION_PART_SOURCE,
            format!("group source object {} not modelled", desc.object),
        )
    })?;
    let height = 0x80 + ((i32::from(w.rng().draw(draw_site::AMMUNITION_PART_HEIGHT)) * 0x80) >> 16);
    let mut n = ProjectileDescriptor {
        definition: projectile,
        flags: 0,
        position: src.position,
        velocity: src.velocity,
        facing: src.facing,
        elevation: src.elevation,
        word_1c: 0x100,
        owner_monster: -1,
        parent: -1,
        owner_object: -1,
        target: -1,
        target_point: [0; 3],
    };
    if desc.flags & 2 != 0 {
        n.position = desc.point;
    } else {
        let r = i32::from(src.radius);
        let (x, y) = if r > 0 {
            let y = src.position[1]
                + ((i32::from(w.rng().draw(draw_site::AMMUNITION_PART_Y)) * 2 * r) >> 16)
                - r;
            let x = src.position[0]
                + ((i32::from(w.rng().draw(draw_site::AMMUNITION_PART_X)) * 2 * r) >> 16)
                - r;
            (x, y)
        } else {
            (src.position[0] - r, src.position[1] - r)
        };
        let f = i32::from(height as i16);
        let h = i32::from((i32::from(src.top) - i32::from(src.bottom)) as i16);
        let z = ((f * h) >> 8) + src.position[2] + 2 * i32::from(src.bottom);
        n.position = [x, y, z];
    }
    n.velocity = if desc.flags & 1 != 0 {
        desc.velocity
    } else {
        line_segment_to_vector(n.position, desc.point, desc.magnitude)
    };
    if desc.flags & 4 != 0 {
        if def_flags & 0x2100 == 0 {
            let global = FourCC::new(crate::projectile_groups::INTERNAL_PROJECTILE_FLAG_4);
            if !w.catalog().projectiles.contains_key(&global) {
                return Err(Unmodelled::new(
                    draw_site::AMMUNITION_GLOBAL_NOT_LOADED,
                    format!("group flag 4: the global projectile {global} not loaded"),
                ));
            }
            n.definition = global;
        }
        n.flags |= 6;
    }
    if desc.flags & 8 != 0 {
        n.flags |= 8;
    }
    if desc.flags & 0x10 != 0 {
        n.flags |= 2;
    }
    if desc.flags & 0x20 != 0 && matches!(def_class, 8 | 9) {
        n.flags |= 1;
    }
    n.owner_object = desc.shading_object;
    match src.kind {
        3 => n.parent = src.owner,
        2 => n.owner_monster = src.owner,
        _ => {}
    }
    if w.game_options_high()
        & mandrake_common::game_options::high(mandrake_common::game_options::TFL)
        == 0
        && desc.owner != -1
    {
        n.owner_monster = desc.owner;
    }
    let record = new_projectile(w, &n)?;
    if let Some(i) = record
        && desc.flags & 0x80 != 0
    {
        let c =
            ((i32::from(w.rng().draw(draw_site::AMMUNITION_PART_COUNTDOWN)) * 0x1e) >> 16) as i16;
        if let Some(p) = w.projectile_mut(i) {
            p.countdown = c;
            if let Some(s) = p.shape.as_mut() {
                s.no_shape = true;
            }
        }
    }
    Ok(record)
}

#[derive(Debug, Clone, Copy)]
pub struct MonsterDeathDrop<'a> {
    pub tick: u32,
    pub victim: u32,
    pub code: u8,
    pub damage: &'a DamageDefinition,
    pub amount: i32,
    pub point: [i32; 3],
    pub record: Option<i32>,
}

impl crate::Simulation {
    pub fn kill_monster_ammunition(
        &mut self,
        drop: &MonsterDeathDrop<'_>,
    ) -> Result<(), Unmodelled> {
        let MonsterDeathDrop {
            tick,
            victim,
            code,
            damage,
            amount,
            point,
            record,
        } = *drop;
        let w = &self.engine;
        let Some(v) = w.monster_index_by_identifier(victim as u16) else {
            return Ok(());
        };
        let m = &w.monsters[v];
        let mode_flags = kill_descriptor_mode_flags(m.flags_8, m.mode);
        let count = i16::from(w.combat(v).ammunition as i8);
        let raw = &w.monster_definitions[w.kill_definition(v)].ai.raw;
        let mons_flags = mons_flags(raw);
        let projectile = raw
            .get(0x1ec..0x1f0)
            .filter(|b| *b != [0xff; 4])
            .map(|b| FourCC::new([b[0], b[1], b[2], b[3]]));
        if count <= 0 {
            return Ok(());
        }
        let Some(src) = SimSpawn::unit_object(self, victim) else {
            return Err(Unmodelled::new(
                draw_site::KILL_AMMUNITION_NO_OBJECT,
                format!("kill_monster: unit {victim} has no engine object"),
            ));
        };
        let mut desc = crate::combat::kill_descriptor(
            FourCC::new([0xff; 4]),
            src.index,
            code,
            damage,
            amount,
            point,
        );
        desc.flags |= mode_flags;
        if desc.magnitude <= 9 {
            desc.magnitude = 10;
        }
        let dropped = drop_ammunition(
            &mut SimSpawn {
                sim: self,
                tick,
                source: None,
                reserved: record,
                source_record: None,
                engine: true,
                updating_object: None,
            },
            mons_flags,
            projectile,
            count,
            &desc,
            0,
        )?;
        if dropped {
            self.engine.combat_mut(v).ammunition = 0;
        }
        Ok(())
    }

    pub fn kill_monster_body_13(&mut self, drop: &MonsterDeathDrop<'_>) -> Result<(), Unmodelled> {
        let MonsterDeathDrop {
            tick,
            victim,
            code,
            damage,
            amount,
            point,
            record,
        } = *drop;
        let w = &self.engine;
        let Some(v) = w.monster_index_by_identifier(victim as u16) else {
            return Ok(());
        };
        let m = &w.monsters[v];
        let group = FourCC::new(GROUP_LOW_VITALITY_BODY);
        if !kill_body_in_mode_13(m.flags_8, m.mode) || !w.catalog.groups.contains_key(&group) {
            return Ok(());
        }
        let Some(src) = SimSpawn::unit_object(self, victim) else {
            return Err(Unmodelled::new(
                draw_site::KILL_BODY_NO_OBJECT,
                format!("kill_monster: unit {victim} has no engine object"),
            ));
        };
        let mut desc =
            crate::combat::kill_descriptor(group, src.index, code, damage, amount, point);
        desc.flags |= 0x14;
        let mut w = SimSpawn {
            sim: self,
            tick,
            source: None,
            reserved: record,
            source_record: None,
            engine: true,
            updating_object: None,
        };
        crate::projectile_groups::new_projectile_group(&mut w, &desc).map(|_| ())
    }

    pub fn kill_monster_carried(&mut self, drop: &MonsterDeathDrop<'_>) -> Result<(), Unmodelled> {
        let MonsterDeathDrop {
            tick,
            victim,
            code,
            damage,
            amount,
            point,
            record,
        } = *drop;
        let w = &self.engine;
        let Some(v) = w.monster_index_by_identifier(victim as u16) else {
            return Ok(());
        };
        let m = &w.monsters[v];
        let c = w.combat(v);
        let mode_flags = kill_descriptor_mode_flags(m.flags_8, m.mode);
        if c.carried == -1 && c.inventory.len <= 0 {
            return Ok(());
        }
        let Some(src) = SimSpawn::unit_object(self, victim) else {
            return Err(Unmodelled::new(
                draw_site::KILL_CARRIED_NO_OBJECT,
                format!("kill_monster: unit {victim} has no engine object"),
            ));
        };
        let mut desc = crate::combat::kill_descriptor(
            FourCC::new([0xff; 4]),
            src.index,
            code,
            damage,
            amount,
            point,
        );
        desc.flags |= mode_flags;
        if desc.magnitude <= 9 {
            desc.magnitude = 10;
        }
        for k in 0..9 {
            let w = &self.engine;
            let c = w.combat(v);
            if i32::from(c.inventory.len) <= k as i32 {
                break;
            }
            let object = c.inventory.slots[k];
            if object == c.carried || object == -1 {
                continue;
            }
            if self.held_object_drops(tick, (v, victim), i32::from(object), &desc, record)? {
                self.engine.combat_mut(v).inventory.slots[k] = -1;
            }
        }
        let w = &self.engine;
        let carried = i32::from(w.combat(v).carried);
        if carried != -1 && self.held_object_drops(tick, (v, victim), carried, &desc, record)? {
            self.engine.combat_mut(v).carried = -1;
        }
        Ok(())
    }

    pub(super) fn held_object_drops(
        &mut self,
        tick: u32,
        (v, victim): (usize, u32),
        carried: i32,
        desc: &GroupDescriptor,
        record: Option<i32>,
    ) -> Result<bool, Unmodelled> {
        let w = &self.engine;
        let m = &w.monsters[v];
        let Some(projectile) = w.held_projectile(carried) else {
            return Err(Unmodelled::new(
                draw_site::HELD_OBJECT_NOT_AT_REST,
                format!(
                    "held_object_drops: {victim} holds object {carried}, not a projectile at rest"
                ),
            ));
        };
        let mons_flags = mons_flags(&w.monster_definitions[m.definition].ai.raw);
        let charges = w.carried_charges(carried);
        let artifact = w.artifact_flags(projectile)?;
        let recharge = w.artifact_recharge(projectile)?;
        let gameplay = w.formation_globals.gameplay_version;
        let mut desc = *desc;
        if let Some(flags) = artifact {
            let recharges = gameplay > game_options::GAMEPLAY_1_7_2 && flags & 0x6_0000 == 0x6_0000;
            if recharges {
                let mut w = SimSpawn {
                    sim: self,
                    tick,
                    source: None,
                    reserved: record,
                    source_record: None,
                    engine: true,
                    updating_object: None,
                };
                drop_ammunition(&mut w, mons_flags, recharge, charges, &desc, 1)?;
            }
            if recharges || flags & 0x400 != 0 {
                let w = &mut self.engine;
                w.delete_held_object(carried)?;
                return Ok(true);
            }
        }
        desc.shading_object = carried;
        let new = ammunition_group_part(
            &mut SimSpawn {
                sim: self,
                tick,
                source: None,
                reserved: record,
                source_record: None,
                engine: true,
                updating_object: None,
            },
            &desc,
            projectile,
        )?;
        let Some(new) = new else {
            return Ok(false);
        };
        self.replace_carried_object(carried, new)?;
        let definition = self
            .combat
            .flight
            .flights
            .iter()
            .find(|p| p.index == new)
            .map(|p| p.definition);
        let keeps = match definition {
            Some(d) => self.engine.artifact_flags(d)?.is_some_and(|f| f & 8 != 0),
            None => false,
        };

        if keeps
            && let Some(shape) = self
                .combat
                .flight
                .flights
                .iter_mut()
                .find(|p| p.index == new)
                .and_then(|p| p.shape.as_mut())
        {
            shape.charges = charges;
        }
        Ok(false)
    }

    pub(super) fn replace_carried_object(
        &mut self,
        carried: i32,
        record: i32,
    ) -> Result<(), Unmodelled> {
        let w = &mut self.engine;
        let Some(at) = w.projectiles.iter().position(|p| p.object.index == carried) else {
            return Err(Unmodelled::new(
                draw_site::REPLACE_CARRIED_NOT_AT_REST,
                format!("replace_object: object {carried} isn't at rest"),
            ));
        };
        let new = self
            .combat
            .flight
            .flights
            .iter_mut()
            .find(|p| p.index == record);
        let Some(shape) = new.and_then(|p| p.shape.as_mut()) else {
            return Err(Unmodelled::new(
                draw_site::REPLACE_CARRIED_NOT_AT_REST,
                format!("replace_object: record {record} has no object"),
            ));
        };
        let old = w.projectiles.remove(at);
        w.free_objects.insert(shape.index);
        shape.index = carried;
        shape.identifier = old.object.identifier;
        Ok(())
    }
}

impl WorldHooks<'_, '_> {
    pub(crate) fn kill_monster_without_damage(
        &mut self,
        code: u8,
        point: [i32; 3],
        magnitude: i32,
    ) -> Result<(), Unmodelled> {
        let v = self.monster;
        let m = &self.world.monsters[v];
        let mode_flags = kill_descriptor_mode_flags(m.flags_8, m.mode);
        let desc = GroupDescriptor {
            flags: mode_flags,
            group: FourCC::new([0xff; 4]),
            shading_object: m.object.index,
            object: m.object.index,
            owner: -1,
            point,
            magnitude,
            velocity: [0; 3],
        };
        self.kill_monster_with_descriptor(code, desc)
    }

    pub(crate) fn kill_monster_with_damage(
        &mut self,
        code: u8,
        damage: &DamageDefinition,
        amount: i32,
        point: [i32; 3],
    ) -> Result<(), Unmodelled> {
        let v = self.monster;
        let m = &self.world.monsters[v];
        let mode_flags = kill_descriptor_mode_flags(m.flags_8, m.mode);
        let mut desc = crate::combat::kill_descriptor(
            FourCC::new([0xff; 4]),
            m.object.index,
            code,
            damage,
            amount,
            point,
        );
        desc.flags |= mode_flags;
        self.kill_monster_with_descriptor(code, desc)
    }

    pub(super) fn kill_monster_with_descriptor(
        &mut self,
        code: u8,
        mut desc: GroupDescriptor,
    ) -> Result<(), Unmodelled> {
        let v = self.monster;
        let m = &self.world.monsters[v];
        let raw = &self.world.monster_definitions[self.world.kill_definition(v)]
            .ai
            .raw;
        let groups = [
            group_at(raw, 0x1a4),
            group_at(raw, 0x194),
            group_at(raw, 0x3c),
        ];
        let body = kill_body_in_mode_13(m.flags_8, m.mode);
        let mons_flags = mons_flags(raw);
        let projectile = group_at(raw, 0x1ec);
        if m.mode == 14 {
            self.world.monsters[v].object.shading_slot = 0;
        }
        let m = &self.world.monsters[v];
        let source = crate::projectile_groups::EngineSpawn::monster_object(
            self.world, v, m.position, m.facing,
        );
        let mut spawn = crate::projectile_groups::EngineSpawn {
            world: &mut *self.world,
            rng: &mut *self.rng,
            source: Some(source),
            host: None,
        };
        if let Some(group) = crate::combat::death_group(groups, code) {
            desc.group = group;
            crate::projectile_groups::new_projectile_group(&mut spawn, &desc)?;
        }
        let insd = FourCC::new(GROUP_LOW_VITALITY_BODY);
        if body && spawn.world.catalog.groups.contains_key(&insd) {
            desc.group = insd;
            crate::projectile_groups::new_projectile_group(&mut spawn, &desc)?;
        }
        desc.group = FourCC::new([0xff; 4]);
        desc.magnitude = desc.magnitude.max(10);
        let count = i16::from(spawn.world.combat(v).ammunition as i8);
        if drop_ammunition(&mut spawn, mons_flags, projectile, count, &desc, 0)? {
            spawn.world.combat_mut(v).ammunition = 0;
        }
        self.kill_inventory(&desc)?;
        self.kill_carried_object(&desc)?;
        self.kill_monster()
    }

    pub(super) fn kill_inventory(&mut self, desc: &GroupDescriptor) -> Result<(), Unmodelled> {
        let v = self.monster;
        for k in 0..9 {
            let c = self.world.combat(v);
            if i32::from(c.inventory.len) <= k as i32 {
                break;
            }
            let object = c.inventory.slots[k];
            if object == c.carried || object == -1 {
                continue;
            }
            if self.held_object_drops(desc, i32::from(object))? {
                self.world.combat_mut(v).inventory.slots[k] = -1;
            }
        }
        Ok(())
    }

    pub(super) fn kill_carried_object(&mut self, desc: &GroupDescriptor) -> Result<(), Unmodelled> {
        let v = self.monster;
        let carried = i32::from(self.world.combat(v).carried);
        if carried != -1 && self.held_object_drops(desc, carried)? {
            self.world.combat_mut(v).carried = -1;
        }
        Ok(())
    }

    pub(super) fn held_object_drops(
        &mut self,
        desc: &GroupDescriptor,
        object: i32,
    ) -> Result<bool, Unmodelled> {
        let v = self.monster;
        let w = &mut *self.world;
        let id = w.monsters[v].identifier;
        let carried = object;
        let Some(projectile) = w.held_projectile(carried) else {
            return Err(Unmodelled::new(
                draw_site::HELD_OBJECT_NOT_AT_REST,
                format!("held_object_drops: {id} holds object {carried}, not a projectile at rest"),
            ));
        };
        let mons_flags = mons_flags(&w.monster_definitions[w.monsters[v].definition].ai.raw);
        let charges = w.carried_charges(carried);
        if let Some(flags) = w.artifact_flags(projectile)? {
            let gameplay = w.formation_globals.gameplay_version;
            let recharges = gameplay > game_options::GAMEPLAY_1_7_2 && flags & 0x6_0000 == 0x6_0000;
            if recharges {
                let recharge = w.artifact_recharge(projectile)?;
                let m = &w.monsters[v];
                let source = crate::projectile_groups::EngineSpawn::monster_object(
                    w, v, m.position, m.facing,
                );
                let mut spawn = crate::projectile_groups::EngineSpawn {
                    world: &mut *w,
                    rng: &mut *self.rng,
                    source: Some(source),
                    host: None,
                };
                drop_ammunition(&mut spawn, mons_flags, recharge, charges, desc, 1)?;
            }
            if recharges || flags & 0x400 != 0 {
                w.delete_held_object(carried)?;
                return Ok(true);
            }
        }
        let mut desc = *desc;
        desc.shading_object = carried;
        let m = &w.monsters[v];
        let source =
            crate::projectile_groups::EngineSpawn::monster_object(w, v, m.position, m.facing);
        let new = ammunition_group_part(
            &mut crate::projectile_groups::EngineSpawn {
                world: &mut *w,
                rng: &mut *self.rng,
                source: Some(source),
                host: None,
            },
            &desc,
            projectile,
        )?;
        let Some(new) = new else {
            return Ok(false);
        };
        let definition = w
            .projectile_records
            .iter()
            .find(|p| p.index == new)
            .map(|p| p.definition);
        let keeps = match definition {
            Some(d) => w.artifact_flags(d)?.is_some_and(|f| f & 8 != 0),
            None => false,
        };
        let Some(at) = w.projectiles.iter().position(|p| p.object.index == carried) else {
            return Err(Unmodelled::new(
                draw_site::REPLACE_CARRIED_NOT_AT_REST,
                format!("replace_object: object {carried} isn't at rest"),
            ));
        };
        let Some(shape) = w
            .projectile_records
            .iter_mut()
            .find(|p| p.index == new)
            .and_then(|p| p.shape.as_mut())
        else {
            return Err(Unmodelled::new(
                draw_site::REPLACE_CARRIED_NOT_AT_REST,
                format!("replace_object: record {new} has no object"),
            ));
        };
        let old = w.projectiles.remove(at);
        w.free_objects.insert(shape.index);
        shape.index = carried;
        shape.identifier = old.object.identifier;
        if keeps {
            shape.charges = charges;
        }
        Ok(false)
    }

    pub(crate) fn kill_monster(&mut self) -> Result<(), Unmodelled> {
        let marker = self.world.monster_marker(self.monster);
        self.delete_or_make_again(marker)
    }

    pub(crate) fn delete_or_make_again(
        &mut self,
        marker: Option<mandrake_tag::MarkerEntry>,
    ) -> Result<(), Unmodelled> {
        let v = self.monster;
        let gameplay = self.world.formation_globals.gameplay_version;
        let m = &self.world.monsters[v];
        let (flags, flags_8, id, owner, team) = (m.flags, m.flags_8, m.identifier, m.owner, m.team);
        let (position, z, facing) = (m.position, m.object.z, m.facing);
        let option = self.world.game_options & mandrake_common::game_options::DEATHMATCH != 0;
        let marker_flags = marker.as_ref().map_or(0, |mk| mk.flags);
        if marker_flags & 0xa0 == 0xa0
            && let Some(mk) = &marker
        {
            self.world.marker_places.insert(
                mk.marker_id,
                crate::engine_rng::MarkerPlace {
                    x: position.0,
                    y: position.1,
                    z,
                    yaw: facing as i16,
                    pitch: mk.pitch,
                },
            );
        }
        let again = self.world.made_again(v, marker_flags);
        self.delete_monster()?;
        if !again || gameplay <= 0x513 {
            return Ok(());
        }
        let Some(t) = usize::try_from(team)
            .ok()
            .and_then(|t| self.world.players.teams.get(t))
            .copied()
        else {
            return Err(Unmodelled::new(
                draw_site::MADE_AGAIN_NO_TEAM,
                format!("kill_monster: {id} made again, of team {team}, which isn't a team"),
            ));
        };
        if t.flags & 1 != 0 || t.players == 0 {
            return Ok(());
        }
        let Some(mk) = marker else {
            return Ok(());
        };
        if !option && mk.flags & 0x40 != 0 {
            self.world.set_marker_created(&mk, false);
            if gameplay > game_options::GAMEPLAY_1_7_2 {
                self.world.marker_owners.insert(mk.marker_id, owner);
            }
            return Ok(());
        }
        let Some(creation) = self.world.marker_creation.clone() else {
            return Err(Unmodelled::new(
                draw_site::MADE_AGAIN_NO_MARKERS,
                format!("kill_monster: {id} made again without the load's markers"),
            ));
        };
        let mut entry = mk.clone();
        entry.flags = (entry.flags & !1) | u32::from(self.world.marker_is_unplaced(&mk));
        let Some(n) = self
            .world
            .new_monster_from_marker(&creation, &entry, self.rng)?
        else {
            return Ok(());
        };
        let nm = &mut self.world.monsters[n];
        let before = nm.flags;
        nm.flags = (nm.flags & !0x1000_0000) | (flags & 0x1000_0000) | 0x40;
        nm.flags_8 = (nm.flags_8 & !2) | (flags_8 & 2);
        if gameplay > 0x73b && (before ^ nm.flags) & 0x1000_0000 != 0 {
            self.world.monster_player_control_changed(n);
        }
        self.world.detach_monster_with(n, owner, true)?;
        let identifier = self.world.monsters[n].identifier;
        let mode = if gameplay > game_options::GAMEPLAY_1_3 && mk.flags & 0x100 != 0 {
            0
        } else {
            1
        };
        self.world
            .make_monster_visible(identifier, mode, self.rng, self.time)?;
        Ok(())
    }

    pub(crate) fn kill_monster_code_28(&mut self) -> Result<(), Unmodelled> {
        let v = self.monster;
        let m = &self.world.monsters[v];
        let id = m.identifier;
        if m.mode != 13 && m.flags & 0x4000_0000 == 0 {
            self.world.monsters[v].mode = 15;
            let (obj_idx, obj_identifier) = self.world.new_object_datum();
            let r = i32::from(self.rng.draw(draw_site::KILL_CODE_28));
            let ticks = (30 + ((r * 30) >> 16)) as u8;
            if self.world.monsters[v].object.no_shape {
                self.world.free_objects.insert(obj_idx);
            } else {
                let record = self.world.new_fade_record_index();
                let mut object = self.world.monsters[v].object.clone();
                object.colour_row = self.world.monster_colour_row(v);
                object.index = obj_idx;
                object.identifier = obj_identifier;
                object.flags = self.world.duplicate_flags(v);
                object.sub_kind = 1;
                object.sub_count = 0;
                object.sub_limit = ticks;
                object.kind = 5;
                object.owner = record as i16;
                let cell_link = self.world.copy_cell_link(self.world.monsters[v].cell_link);
                self.world.fade_records.push(crate::engine_rng::FadeRecord {
                    index: record,
                    host: crate::engine_rng::FadeRecord::NO_HOST,
                    object,
                    position: self.world.monsters[v].position,
                    facing: self.world.monsters[v].facing,
                    cell_link,
                    countdown: 0,
                    group: None,
                    monster: None,
                });
            }
        }
        let marker = self.world.monster_marker(v);
        self.delete_or_make_again(marker)?;
        if let Some(u) = self
            .world
            .unit_markers
            .iter_mut()
            .find(|u| u.identifier == id)
        {
            u.created = false;
        }
        Ok(())
    }

    pub(crate) fn delete_monster(&mut self) -> Result<(), Unmodelled> {
        let v = self.monster;
        self.call_monster_died_procs(3)?;
        self.world.delete_parasite(v);
        if self.world.formation_globals.gameplay_version > game_options::GAMEPLAY_1_7_2 {
            self.world.pending_map_actions.retain(|p| p.monster != v);
        }
        if self.world.formation_globals.gameplay_version > game_options::GAMEPLAY_1_7_2
            && let Some(action) = self.world.monster_map_actions.remove(&v)
        {
            if let Some(actions) = self.actions.as_mut().or(self.world.map_actions.as_mut()) {
                actions.delete_slot(action);
            } else {
                self.world.pending_deleted_map_actions.push(action);
            }
        }
        self.world.turn_off_monster_local_group(v);
        self.world.unlink_monster_from_index(v);
        let m = &mut self.world.monsters[v];
        m.identifier = 0;
        m.object.no_shape = true;
        let object = m.object.index;
        m.object.index = -1;
        self.world.free_objects.insert(object);
        if let Some(slot) = self.world.movers.get_mut(v) {
            *slot = None;
        }
        if self.world.active_mover_monster == Some(v) {
            self.world.active_mover_monster = None;
        }
        self.world.recreated_monsters.retain(|&idx| idx != v);
        self.world.shown_monsters.retain(|&idx| idx != v);
        Ok(())
    }

    pub(crate) fn call_monster_died_procs(&mut self, flags: u32) -> Result<(), Unmodelled> {
        let v = self.monster;
        let v_i16 = v as i16;
        let id = self.world.monsters[v].identifier;
        for r in &mut self.world.projectile_records {
            if r.owner_monster == v_i16 {
                r.owner_monster = -1;
            }
            if r.target_monster == v_i16
                || (r.target_monster == -1 && r.target == crate::engine_rng::unit_key(id))
            {
                r.target_monster = -1;
                r.target = None;
            }
        }
        if !self.world.reserved_records.is_empty() || self.world.updating_record_depth > 0 {
            self.world.died_monsters_during_reserved.push(v_i16);
        }
        if self.world.formation_globals.gameplay_version > game_options::GAMEPLAY_1_7 {
            self.world.fire.monster_died(v as i16);
        }
        self.retarget_after_death(flags)
    }

    pub(super) fn retarget_after_death(&mut self, _flags: u32) -> Result<(), Unmodelled> {
        let d = self.monster as i16;
        for j in 0..self.world.monsters.len() {
            if self.world.monsters[j].identifier == 0 || j == self.monster {
                continue;
            }
            let f = self.world.monsters[j].flags;
            let c = self.world.combat_mut(j);
            if c.attacker == d {
                c.attacker = -1;
            }
            if c.pending == d {
                c.pending = -1;
            }
            let targets = f & 8 != 0 && c.target == d;
            if f & 0x4000_0000 != 0 {
                if targets {
                    c.target = -1;
                    self.world.monsters[j].flags &= if f & 0x10 != 0 { !8 } else { !9 };
                }
                continue;
            }
            if !targets {
                continue;
            }
            self.retarget(j)?;
        }
        Ok(())
    }

    pub(super) fn temp_mover(&self, j: usize) -> EngineMover {
        let m = &self.world.monsters[j];
        let def = &self.world.monster_definitions[m.definition];
        let headers = self
            .world
            .collections
            .get(&m.object.collection)
            .map_or(&[][..], Vec::as_slice);
        let movement = crate::engine_move::MovementDefinition::from_tags(
            def.tag,
            &def.ai.raw,
            headers,
            self.world.formation_globals.gameplay_version,
        )
        .unwrap_or(crate::engine_move::MovementDefinition {
            tag: def.tag,
            per_tick: false,
            speed: m.speed,
            turn_rate: 0,
            terrain_speed: [0; 16],
            impassable: m.impassable,
            flags: def.flags,
            slide_without_nudge: false,
            walk_half_width: 0,
            walking_sequence: def.walk_sequence,
            turning_sequence: def.turn_sequence,
            walk_ticks_per_frame: 1,
            turn_ticks_per_frame: 1,
            field_198_clear: true,
            run_sequence: def.sequence_22,
            run_bonus: 0,
            field_198_bit4: false,
            field_198_bit8: false,
            pathfinding_radius: 0,
            field_82: 0,
            field_1b5: def.ai.byte_1b5,
            class: def.ai.class,
        });
        let mut mv = EngineMover::new(movement, m.position.0, m.position.1, m.facing);
        mv.speed = m.speed;
        mv.monster_index = Some(j);
        mv.mode = MoveMode::from_byte(m.mode).unwrap_or(MoveMode::Idle);
        mv.animation_state = m.anim_state;
        mv.velocity = m.object.velocity;
        mv.frame_tick = m.object.tick;
        mv.ticks_per_frame = m.object.ticks_per_frame;
        mv.passability.neighbours = m.neighbours;
        mv
    }

    pub(super) fn retarget(&mut self, j: usize) -> Result<(), Unmodelled> {
        if self.world.movers.get(j).is_none_or(Option::is_none) {
            self.world.ensure_mover(j)?;
        }
        let own = match self.world.movers.get(j).and_then(Option::as_ref) {
            Some(mv) => crate::attack_ai::Own::of(mv),
            None => {
                let m = &self.world.monsters[j];
                crate::attack_ai::Own {
                    position: m.position,
                    timer: 0,
                    speed: m.speed,
                    facing: m.facing,
                    desired_facing: 0,
                }
            }
        };
        let mut t = self.world.find_target(j, 1, &own)?;
        if t == -1 {
            t = self.world.find_target(j, 2, &own)?;
        }
        let def = &self.world.monster_definitions[self.world.monsters[j].definition];
        let m = &self.world.monsters[j];
        let ordered = def.ai.byte_199 & 0x40 != 0 && m.flags & 4 != 0;
        let f = m.flags;
        let f8 = m.flags_8;
        let m = &mut self.world.monsters[j];
        m.flags_8 = f8 & 0xffdf_7fdf;
        m.flags = (if f & 0x10 != 0 {
            f & 0xdf5e_fff1
        } else {
            f & 0xdf5e_fff0
        }) | 0x8000;
        let c = self.world.combat_mut(j);
        c.target = -1;
        let p = c.pending;
        if let Ok(pi) = usize::try_from(p)
            && (f8 & 0x400_0000 != 0 || !self.world.monsters_are_allied(j, pi))
            && self.world.monsters[pi].identifier != 0
        {
            let c = self.world.combat_mut(j);
            c.pending = -1;
            c.target = p;
            self.world.drop_waypoints(j)?;
            let m = &mut self.world.monsters[j];
            m.object.flags &= !0x80_0000;
            m.flags_8 &= 0xf3db_f9ff;
            let e = m.flags & 0x5f06_be6f;
            m.flags = e | 0x802f | if f8 & 0x400_0000 != 0 { 0x80_0000 } else { 0 };
            return Ok(());
        }
        if t != -1 && self.world.engage_monster(j, t as usize, 0)? {
            if ordered {
                self.world.monsters[j].flags |= 4;
            }
            return Ok(());
        }
        let mode = self.world.monsters[j].mode;
        if mode > 16 || (1u32 << mode) & 0x1_fd00 == 0 {
            let seq_before = self.world.monster_creation_seq(j);
            let (mut mv, was_lent) = match self.world.movers.get_mut(j).and_then(Option::take) {
                Some(mv) => (mv, true),
                None => (self.temp_mover(j), false),
            };
            let prev_active = self.world.active_mover_monster;
            if was_lent {
                self.world.active_mover_monster = Some(j);
            }
            let r = {
                let mut h = self.for_monster(j);
                mv.set_mode(MoveMode::Idle, ModeState::Zero, &mut h)
            };
            self.world.active_mover_monster = prev_active;
            if was_lent {
                if self
                    .world
                    .monsters
                    .get(j)
                    .is_some_and(|m| m.identifier != 0)
                    && self.world.monster_creation_seq(j) == seq_before
                {
                    self.world.movers[j] = Some(mv);
                }
            } else if r.is_ok() {
                let m = &mut self.world.monsters[j];
                m.mode = mv.mode.byte();
                m.position = (mv.x, mv.y);
                m.speed = mv.speed;
                m.facing = mv.facing;
                m.object.velocity = mv.velocity;
                m.object.tick = mv.frame_tick;
                m.object.ticks_per_frame = mv.ticks_per_frame;
            }
            r?;
        }
        let m = &mut self.world.monsters[j];
        m.flags &= !0x1000;
        m.flags_8 &= !0x4000;
        self.world.drop_waypoint_count(j)
    }
}
