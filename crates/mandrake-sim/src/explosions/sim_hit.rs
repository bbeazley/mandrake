use super::*;

impl Simulation {
    pub(crate) fn accelerate_scenery(
        &mut self,
        tick: u32,
        i: usize,
        damage: &DamageDefinition,
        amount: i32,
        magnitude: i32,
        point: [i32; 3],
    ) -> Result<Option<FourCC>, Unmodelled> {
        if matches!(damage.damage_type, 2 | 3 | 11) {
            return Ok(None);
        }
        let w = &self.engine;
        let sc = &w.scenery[i];
        let index = sc.object.index;
        let Some(def) = self.combat.flight.scenery_damage.get(&index).cloned() else {
            return Err(Unmodelled::new(
                draw_site::ACCELERATE_SCENERY_NO_DEFINITION,
                format!("scenery object {index} without its definition"),
            ));
        };
        let (vitality, max_vitality) = (sc.object.vitality, sc.object.max_vitality);
        let hit = {
            let rng = &mut self.rng;
            let sites = &mut self.engine_sites;
            damage_scenery_object(&def, damage, amount, vitality, max_vitality, &mut || {
                sites.add(draw_site::DAMAGE_MONSTER_OBJECT_CHANCE, 1);
                crate::engine_rng::log_draw(draw_site::DAMAGE_MONSTER_OBJECT_CHANCE, rng.state);
                rng.next_u16()
            })
        };
        {
            let w = &mut self.engine;
            let o = &mut w.scenery[i].object;
            o.vitality = hit.vitality;
            o.max_vitality = hit.max_vitality;
        }
        if !hit.destroyed {
            if hit.resisted {
                return Ok(None);
            }
            if def.flags & 0x100 != 0 {
                self.scenery_model_frame(i, false)?;
            }
            return self.scenery_group(tick, i, def.damaged_group, magnitude, point);
        }
        if def.flags & 0x100 != 0 {
            self.scenery_model_frame(i, true)?;
        }
        if def.flags & 0x200 != 0 {
            self.start_cell_model_animation(i)?;
        }
        if let Some(c) = self.scenery_snapshot(i) {
            let to = [
                c.position[0],
                c.position[1],
                c.position[2] + ((i32::from(c.bottom) + i32::from(c.top)) >> 1),
            ];
            let v = crate::projectile_groups::line_segment_to_vector(point, to, magnitude);
            {
                let w = &mut self.engine;
                let o = &mut w.scenery[i].object;
                for (a, b) in o.velocity.iter_mut().zip(v) {
                    *a = a.wrapping_add(b);
                }
            }
        }
        if def.flags & 0x20 != 0 {
            self.scenery_model_effect(i, &def)?;
        }
        if def.destroyed_sequence != -1 {
            let crate::engine_rng::EngineWorld {
                scenery,
                collections,
                ..
            } = &mut self.engine;
            let o = &mut scenery[i].object;
            let headers = collections
                .get(&o.collection)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let mut rng = crate::engine_rng::EngineRng {
                rng: &mut self.rng,
                sites: &mut self.engine_sites,
            };
            crate::engine_rng::set_object_shape(
                o,
                headers,
                i32::from(def.destroyed_sequence),
                0x100,
                0xf,
                &mut rng,
            )?;
            o.flags &= !0x400;
            o.kind = 0;
            self.combat.flight.scenery.retain(|c| c.object != index);
            return self.scenery_group(tick, i, def.destroyed_group, magnitude, point);
        }
        let group = self.scenery_group(tick, i, def.destroyed_group, magnitude, point)?;
        {
            let w = &mut self.engine;
            let radius = scenery_mark_radius(w, i, def.largest_scale);
            let (x, y) = w.scenery[i].position;
            w.scenery[i].deleted = true;
            w.free_objects.insert(index);
            if def.flags & 0x80 != 0 {
                let ((x0, x1), (y0, y1)) = w.cells.unmark_scenery(x, y, radius);
                let marks: Vec<(i32, i32, i16)> = (0..w.scenery.len())
                    .filter(|&j| {
                        let sc = &w.scenery[j];
                        let (cx, cy) = (sc.position.0 >> 9, sc.position.1 >> 9);
                        !sc.deleted
                            && sc.object.kind == 1
                            && sc.scenery_flags & 0x80 != 0
                            && (x0..=x1).contains(&cx)
                            && (y0..=y1).contains(&cy)
                    })
                    .filter_map(|j| {
                        let d = self
                            .combat
                            .flight
                            .scenery_damage
                            .get(&w.scenery[j].object.index)?;
                        let r = scenery_mark_radius(w, j, d.largest_scale);
                        Some((w.scenery[j].position.0, w.scenery[j].position.1, r))
                    })
                    .collect();
                for (x, y, r) in marks {
                    w.cells.mark_scenery(x, y, r);
                }
                self.engine_terrain = Some((*w.cells).clone());
            }
        }
        self.combat.flight.scenery.retain(|c| c.object != index);
        Ok(group)
    }

    pub(crate) fn scenery_object_hit(
        &mut self,
        tick: u32,
        i: usize,
        impulse: &ProjectileImpulse<'_>,
    ) -> Result<Option<Option<FourCC>>, Unmodelled> {
        let object = VictimObject::Scenery(i);
        let kind = self.engine.scenery[i].object.kind;
        match kind {
            1 => Ok(self
                .accelerate_scenery(
                    tick,
                    i,
                    impulse.damage,
                    impulse.amount,
                    impulse.magnitude,
                    impulse.point,
                )?
                .map(Some)),
            4 => {
                self.accelerate_projectile(tick, object, impulse)?;
                Ok(None)
            }
            crate::flags::OBJECT_KIND_FLAG => {
                let flying = {
                    let flag_kind = self
                        .engine
                        .flag_data
                        .flag(self.engine.scenery[i].object.owner)
                        .map_or(0, |f| f.kind);
                    if flag_kind == 1 {
                        self.engine.scenery[i].object.kind = 4;
                    }
                    flag_kind == 1
                };
                if flying {
                    self.accelerate_projectile(tick, object, impulse)?;
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    pub(crate) fn accelerate_projectile_object(
        &mut self,
        tick: u32,
        object: VictimObject,
        impulse: &ProjectileImpulse<'_>,
    ) -> Result<(), Unmodelled> {
        if let VictimObject::Dormant(index) = object {
            let flight = &mut self.combat.flight;
            if let Some(d) = (flight.dormant.iter_mut()).find(|d| {
                d.object.index == index && d.object.kind == crate::flags::OBJECT_KIND_FLAG
            }) {
                let flag_kind = self
                    .engine
                    .flag_data
                    .flag(d.object.owner)
                    .map_or(0, |f| f.kind);
                if flag_kind != 1 {
                    return Ok(());
                }
                d.object.kind = 4;
            }
        }
        self.accelerate_projectile(tick, object, impulse)
    }

    pub(crate) fn monster_bumped_ball(
        &mut self,
        monster: usize,
        object: i16,
        magnitude: i16,
    ) -> Result<(), Unmodelled> {
        let tick = self.current_tick;
        let index = i32::from(object);
        let victim = if let Some(i) =
            (self.engine.scenery.iter()).position(|s| s.object.index == index && !s.deleted)
        {
            self.engine.scenery[i].object.kind = 4;
            VictimObject::Scenery(i)
        } else if let Some(d) =
            (self.combat.flight.dormant.iter_mut()).find(|d| d.object.index == index)
        {
            d.object.kind = 4;
            VictimObject::Dormant(index)
        } else {
            return Err(Unmodelled::new(
                draw_site::COLLIDE_FLYING_FLAG,
                format!("a bumped ball's object {object} is neither scenery nor at rest"),
            ));
        };
        let m = &self.engine.monsters[monster];
        let point = [m.position.0, m.position.1, m.object.z];
        let damage = DamageDefinition {
            damage_type: 4,
            flags: 0,
            damage_lower_bound: 0,
            damage_delta: 0,
            radius_lower_bound: 0,
            radius_delta: 0,
            word_0c: 0,
            word_0e: 0,
        };
        self.accelerate_projectile(
            tick,
            victim,
            &ProjectileImpulse {
                damage: &damage,
                info: None,
                amount: 0,
                magnitude: i32::from(magnitude),
                point,
            },
        )
    }

    pub(crate) fn object_hit(
        &mut self,
        tick: u32,
        object: VictimObject,
        hit: &ObjectHit,
    ) -> Result<Option<Option<FourCC>>, Unmodelled> {
        let damage = hit.damage;
        let mut amount = i32::from(damage.damage_lower_bound as u16);
        if damage.damage_delta > 0 {
            self.engine_sites.add(hit.site, 1);
            crate::engine_rng::log_draw(hit.site, self.rng.state);
            amount += ((u32::from(self.rng.next_u16()) * damage.damage_delta as u32) >> 16) as i32;
        }
        let mut amount = i32::from(amount as i16);
        if let Some(f) = hit.info.map(|i| f32::from_bits(i.factor_bits))
            && amount != 0
            && f != 0.0
            && (self.engine.formation_globals.gameplay_version > game_options::GAMEPLAY_1_3)
        {
            let v = amount as f32 * f;
            amount = if v.abs() < 2_147_483_648.0 {
                i32::from(v as i32 as i16)
            } else {
                0
            };
        }
        let mut scale = hit.scale;
        if damage.flags & 1 != 0 {
            let Some(info) = hit.info else {
                self.combat.flight.reports.push((
                    tick,
                    Unmodelled::new(
                        draw_site::EXPLOSION_VELOCITY_SCALE,
                        "explosion scaled by the velocity, no info",
                    ),
                ));
                return Ok(None);
            };
            scale = velocity_scale(info.velocity, scale);
        }
        let amount = i32::from(((amount * i32::from(scale)) >> 8) as i16);
        let magnitude = if damage.flags & 0x1000 != 0 {
            0
        } else {
            i32::from(((i32::from(damage.word_0e) * amount) >> 12) as i16).min(0x100)
        };
        let (definition, owner, point, info) = (hit.definition, hit.owner, hit.point, hit.info);
        let impulse = ProjectileImpulse {
            damage: &damage,
            info,
            amount,
            magnitude,
            point,
        };
        match object {
            VictimObject::Scenery(i) => self.scenery_object_hit(tick, i, &impulse),
            VictimObject::Flight(_) | VictimObject::Dormant(_) | VictimObject::Marker(_) => {
                self.accelerate_projectile_object(tick, object, &impulse)?;
                Ok(None)
            }
            VictimObject::Unit(unit) => {
                if damage.flags & 0x100 != 0 {
                    return Ok(None);
                }
                if let Some(info) = info
                    && (self
                        .engine
                        .monster_index_by_identifier(unit as u16)
                        .is_some())
                {
                    let mut h = crate::engine_damage::DamageInfo::new(
                        info.unit,
                        info.attacker,
                        info.attacker_id,
                    );
                    h.point = point;
                    h.velocity = info.velocity;
                    h.flags = info.flags;
                    h.mana = info.mana;
                    h.factor = f32::from_bits(info.factor_bits);
                    h.scale = scale;
                    h.amount = amount as i16;
                    h.magnitude = magnitude as i16;
                    return self.engine_explosion_hit(tick, unit, owner, definition, &damage, h);
                }
                self.accelerate_monster(
                    tick,
                    &MonsterImpulse {
                        victim: unit,
                        attacker: owner,
                        definition,
                        damage: &damage,
                        amount,
                        point,
                    },
                );
                Ok(None)
            }
        }
    }

    pub(super) fn projectile_obje(
        &self,
        definition: FourCC,
    ) -> Result<mandrake_tag::object::ObjectPhysics, Unmodelled> {
        (self.engine.catalog.flights.get(&definition))
            .map(|f| f.physics)
            .ok_or_else(|| {
                Unmodelled::new(
                    draw_site::PROJECTILE_OBJECT_MISSING,
                    format!("proj {definition} (or its obje) not loaded"),
                )
            })
    }

    pub(super) fn damage_projectile_object(
        &mut self,
        object: VictimObject,
        damage: &DamageDefinition,
        amount: i32,
        source: Option<ExplosionSource>,
    ) -> Result<bool, Unmodelled> {
        let (modifiers, threshold, vitality, max_vitality) = match object {
            VictimObject::Flight(id) if source.is_some_and(|s| s.id == id) => {
                let s = source.expect("tested");
                let d = self.projectile_obje(s.definition)?;
                (
                    d.damage_modifiers,
                    d.damage_threshold,
                    s.vitality,
                    s.max_vitality,
                )
            }
            VictimObject::Flight(id) => {
                let p = self.combat.flight.flights.iter().find(|p| p.id == id);
                let Some(p) = p.filter(|p| p.shape.is_some()) else {
                    return Ok(false);
                };
                let s = p
                    .shape
                    .as_ref()
                    .map_or((0, 0), |s| (s.vitality, s.max_vitality));
                let d = self.projectile_obje(p.definition)?;
                (d.damage_modifiers, d.damage_threshold, s.0, s.1)
            }
            VictimObject::Dormant(i) => {
                let Some(p) = self
                    .combat
                    .flight
                    .dormant
                    .iter()
                    .find(|d| d.object.index == i)
                else {
                    return Ok(false);
                };
                let d = self.projectile_obje(p.definition)?;
                (
                    d.damage_modifiers,
                    d.damage_threshold,
                    p.object.vitality,
                    p.object.max_vitality,
                )
            }
            VictimObject::Marker(i) => {
                let Some(p) = self.engine.projectiles.iter().find(|p| p.object.index == i) else {
                    return Ok(false);
                };
                let (v, m) = (p.object.vitality, p.object.max_vitality);
                let d = self.projectile_obje(p.definition)?;
                (d.damage_modifiers, d.damage_threshold, v, m)
            }
            VictimObject::Scenery(i) => {
                let o = &self.engine.scenery[i].object;
                let (index, vitality, max_vitality) = (o.index, o.vitality, o.max_vitality);
                let Some(d) = self.combat.flight.scenery_damage.get(&index) else {
                    return Err(Unmodelled::new(
                        draw_site::PROJECTILE_OBJECT_MISSING,
                        "scenery without its definition",
                    ));
                };
                (d.modifiers, d.threshold, vitality, max_vitality)
            }
            VictimObject::Unit(_) => return Ok(false),
        };
        let r = {
            let rng = &mut self.rng;
            let sites = &mut self.engine_sites;
            damage_plain_object(
                modifiers,
                threshold,
                damage,
                amount,
                vitality,
                max_vitality,
                &mut || {
                    sites.add(draw_site::DAMAGE_MONSTER_OBJECT_CHANCE, 1);
                    crate::engine_rng::log_draw(draw_site::DAMAGE_MONSTER_OBJECT_CHANCE, rng.state);
                    rng.next_u16()
                },
            )
        };
        match object {
            VictimObject::Flight(id) => {
                if let Some(s) = self
                    .combat
                    .flight
                    .flights
                    .iter_mut()
                    .find(|p| p.id == id)
                    .and_then(|p| p.shape.as_mut())
                {
                    s.vitality = r.vitality;
                    s.max_vitality = r.max_vitality;
                }
                let definition = match source {
                    Some(s) if s.id == id => Some(s.definition),
                    _ => self
                        .combat
                        .flight
                        .flights
                        .iter()
                        .find(|p| p.id == id)
                        .map(|p| p.definition),
                };
                let indestructible = definition
                    .and_then(|d| self.engine.catalog.flights.get(&d))
                    .is_some_and(|f| f.flags & 0x2_0000 != 0);
                if indestructible {
                    if let Some(p) = self.combat.flight.flights.iter_mut().find(|p| p.id == id) {
                        p.target_monster = -1;
                        p.target = None;
                    }
                    return Ok(false);
                }
            }
            VictimObject::Dormant(i) => {
                if let Some(d) = self
                    .combat
                    .flight
                    .dormant
                    .iter_mut()
                    .find(|d| d.object.index == i)
                {
                    d.object.vitality = r.vitality;
                    d.object.max_vitality = r.max_vitality;
                }
            }
            VictimObject::Marker(i) => {
                if let Some(p) = self
                    .engine
                    .projectiles
                    .iter_mut()
                    .find(|p| p.object.index == i)
                {
                    p.object.vitality = r.vitality;
                    p.object.max_vitality = r.max_vitality;
                }
            }
            VictimObject::Scenery(i) => {
                let w = &mut self.engine;
                w.scenery[i].object.vitality = r.vitality;
                w.scenery[i].object.max_vitality = r.max_vitality;
            }
            VictimObject::Unit(_) => {}
        }
        Ok(r.destroyed)
    }

    pub fn wake_object(
        &mut self,
        tick: u32,
        object: VictimObject,
        unit: crate::statistics::UnitRef,
    ) -> Result<Option<i32>, Unmodelled> {
        let w = &self.engine;
        let (definition, old, position, facing, elevation, record_36, flags_3d) = match object {
            VictimObject::Dormant(i) => {
                let Some(d) = self
                    .combat
                    .flight
                    .dormant
                    .iter()
                    .find(|d| d.object.index == i)
                else {
                    return Ok(None);
                };
                (
                    d.definition,
                    d.object.clone(),
                    d.position,
                    d.facing,
                    d.elevation,
                    d.record_36,
                    d.flags_3d,
                )
            }
            VictimObject::Scenery(i) => {
                let sc = &w.scenery[i];
                let Some(definition) = sc.projectile else {
                    return Err(Unmodelled::new(
                        draw_site::WAKE_SCENERY_NO_PROJECTILE,
                        "scenery of kind 4 without its proj",
                    ));
                };
                (
                    definition,
                    sc.object.clone(),
                    [sc.position.0, sc.position.1, sc.object.z],
                    sc.facing,
                    0,
                    0,
                    0,
                )
            }
            VictimObject::Marker(i) => {
                let Some(p) = w.projectiles.iter().find(|p| p.object.index == i) else {
                    return Ok(None);
                };
                (
                    p.definition,
                    p.object.clone(),
                    [p.position.0, p.position.1, p.object.z],
                    p.facing,
                    p.elevation,
                    -1,
                    0,
                )
            }
            _ => return Ok(None),
        };
        let desc = crate::projectile_groups::ProjectileDescriptor {
            definition,
            flags: if old.shading_slot == 1 { 6 } else { 0 },
            position,
            velocity: old.velocity,
            facing,
            elevation,
            word_1c: 0x100,
            owner_monster: -1,
            parent: -1,
            owner_object: old.index,
            target: -1,
            target_point: [0; 3],
        };
        let source = crate::projectile_groups::ObjectSnapshot {
            index: old.index,
            position,
            velocity: old.velocity,
            facing,
            elevation,
            radius: 0,
            bottom: 0,
            top: 0,
            kind: 4,
            owner: old.owner,
            collection: old.collection,
            sequence: old.sequence,
            frame: old.frame,
            view: old.view,
            shading: old.permutation,
            shading_slot: old.shading_slot,
            core: old.core,
            colour_row: old.colour_row,
        };
        let made = crate::projectile_groups::new_projectile(
            &mut crate::projectile_groups::SimSpawn {
                sim: self,
                tick,
                source: Some(source),
                reserved: None,
                source_record: None,
                engine: true,
                updating_object: None,
            },
            &desc,
        )?;
        let Some(record) = made else {
            return Ok(None);
        };
        match object {
            VictimObject::Dormant(i) => self.combat.flight.dormant.retain(|d| d.object.index != i),
            VictimObject::Marker(i) => {
                let w = &mut self.engine;
                w.projectiles.retain(|p| p.object.index != i);
            }
            VictimObject::Scenery(i) => {
                {
                    let w = &mut self.engine;
                    w.scenery[i].deleted = true;
                }
                self.combat.flight.scenery.retain(|c| c.object != old.index);
            }
            _ => {}
        }
        let link = self.engine.next_cell_link();
        if self.combat.flight.area_scans > 0 {
            self.combat.flight.relinked.push((old.index, link));
        }
        let mut freed = None;
        if let Some(p) = self
            .combat
            .flight
            .flights
            .iter_mut()
            .find(|p| p.index == record)
        {
            p.record_0a = unit;
            p.record_36 = record_36;
            p.record_flags |= u16::from(flags_3d & 0xe0);
            p.woken = true;
            p.cell_link = link;
            if let Some(s) = p.shape.as_mut() {
                s.flags |= old.flags & 0x410_0400;
                freed = Some(s.index);
                s.index = old.index;
                s.identifier = old.identifier;
            }
        }
        if let Some(f) = freed {
            self.engine.free_objects.insert(f);
        }
        Ok(Some(record))
    }

    pub(super) fn detonate_by_damage(
        &mut self,
        tick: u32,
        record: i32,
        point: [i32; 3],
        scale: i32,
    ) -> Result<(), Unmodelled> {
        let flights = &mut self.combat.flight.flights;
        let Some(at) = flights.iter().position(|p| p.index == record) else {
            return Ok(());
        };
        let mut q = flights.remove(at);
        match self.detonate_record_at(&mut q, point, scale, tick) {
            r @ (Ok(true) | Err(_)) => {
                let at = at.min(self.combat.flight.flights.len());
                self.combat.flight.flights.insert(at, q);
                r.map(|_| ())
            }
            Ok(false) => Ok(()),
        }
    }

    pub(crate) fn accelerate_projectile(
        &mut self,
        tick: u32,
        object: VictimObject,
        impulse: &ProjectileImpulse<'_>,
    ) -> Result<(), Unmodelled> {
        let ProjectileImpulse {
            damage,
            info,
            amount,
            magnitude,
            point,
        } = *impulse;
        if damage.damage_type == 3 {
            return Ok(());
        }
        let unit = info.map_or(crate::statistics::UnitRef::NONE, |n| n.unit);
        let source = info.and_then(|n| n.source);
        let record_of = |sim: &mut Self| -> Result<Option<i32>, Unmodelled> {
            match object {
                VictimObject::Flight(id) => Ok(sim
                    .combat
                    .flight
                    .flights
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| p.index)),
                _ => sim.wake_object(tick, object, unit),
            }
        };
        let flagged = |sim: &Self, r: i32| {
            sim.combat
                .flight
                .flights
                .iter()
                .find(|p| p.index == r)
                .is_none_or(|p| p.record_flags & 1 != 0)
        };
        if damage.flags & 0x1000 != 0 {
            if !self.damage_projectile_object(object, damage, amount, source)? {
                return Ok(());
            }
            let Some(r) = record_of(self)? else {
                return Ok(());
            };
            if flagged(self, r) {
                return Ok(());
            }
            return self.detonate_by_damage(tick, r, point, 0);
        }
        if magnitude == 0 {
            return Ok(());
        }
        let Some(r) = record_of(self)? else {
            return Ok(());
        };
        if flagged(self, r) {
            return Ok(());
        }
        let Some(p) = self.combat.flight.flights.iter().find(|p| p.index == r) else {
            return Ok(());
        };
        let (id, definition) = (p.id, p.definition);
        let obje = self.projectile_obje(definition)?;
        if obje.flags & 0x80 == 0
            && let Some(p) = self.combat.flight.flights.iter_mut().find(|p| p.index == r)
        {
            let from = [p.object.x, p.object.y, p.object.z];
            let v = crate::projectile_groups::line_segment_to_vector(
                from,
                [point[0], point[1], point[2] - 0x80],
                magnitude,
            );
            p.object.vx = p.object.vx.wrapping_add(v[0]);
            p.object.vy = p.object.vy.wrapping_add(v[1]);
            p.object.vz = p.object.vz.wrapping_add(v[2]);
            if p.object.shape_flags & crate::projectiles::OBJECT_AT_REST != 0 && p.object.vz < 0 {
                p.object.vz = p.object.vz.wrapping_neg();
            }
            p.object.shape_flags &= !0x110;
            if let Some(s) = p.shape.as_mut() {
                s.flags &= !0x110;
            }
        }
        let destroyed =
            self.damage_projectile_object(VictimObject::Flight(id), damage, amount, None)?;
        let shatter = self.engine.catalog.projectiles.get(&definition).map(|d| {
            (
                d.raw.get(0xdf) == Some(&1),
                d.word(0x64),
                d.word(0x66) as u16,
            )
        });
        let shatters = !destroyed
            && shatter.is_some_and(|(flag, limit, _)| flag && magnitude > i32::from(limit))
            && {
                let threshold = shatter.map_or(0, |(_, _, t)| t);
                self.engine_sites
                    .add(crate::projectiles::FREQUENCY_DRAW_SITE, 1);
                crate::engine_rng::log_draw(
                    crate::projectiles::FREQUENCY_DRAW_SITE,
                    self.rng.state,
                );
                crate::combat::frequency_corrected(&mut self.rng, threshold, 0x6b8)
            };
        if destroyed || shatters {
            return self.detonate_by_damage(tick, r, point, magnitude);
        }
        Ok(())
    }

    pub(crate) fn accelerate_monster(&mut self, tick: u32, impulse: &MonsterImpulse<'_>) {
        let MonsterImpulse {
            victim,
            attacker,
            definition,
            damage,
            amount,
            point,
        } = *impulse;
        if damage_object_draws(damage.damage_type) {
            self.engine_sites
                .add(draw_site::DAMAGE_MONSTER_OBJECT_CHANCE, 1);
            crate::engine_rng::log_draw(draw_site::DAMAGE_MONSTER_OBJECT_CHANCE, self.rng.state);
            self.rng.next_u16();
        }
        let (threshold, has_29) = self
            .units
            .get(&victim)
            .and_then(|u| self.combat.definitions.monsters.get(&u.archetype))
            .map_or((0xffff, false), |m| {
                (
                    m.unit.kill_ratio_threshold,
                    m.unit.death_groups[2].is_some(),
                )
            });
        let Some(unit) = self.units.get_mut(&victim) else {
            return;
        };
        let max_hp = unit.max_health.to_i32();
        let result = damage_object(unit.health.to_i32(), max_hp, amount);
        unit.health = Fixed16::from_i32(result.hp_after);
        self.combat.events.push(CombatEvent::UnitDamaged {
            tick,
            unit_id: victim,
            attacker,
            definition,
            damage_type: damage.damage_type,
            amount,
            hp_before: result.hp_before,
            hp_after: result.hp_after,
            lethal: result.lethal,
        });
        if result.lethal {
            let code = kill_code(damage.damage_type, amount, max_hp, threshold, false, has_29);
            self.combat.events.push(CombatEvent::UnitKilled {
                tick,
                unit_id: victim,
                killer: attacker,
                animation_code: code,
            });
            self.kill_monster_group(tick, victim, code, damage, amount, Some(point));
            self.units.remove(&victim);
        } else {
            self.combat.events.push(CombatEvent::HitReaction {
                tick,
                unit_id: victim,
            });
        }
    }
}
