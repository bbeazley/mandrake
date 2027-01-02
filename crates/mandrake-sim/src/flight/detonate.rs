use super::*;

#[derive(Clone, Copy)]
pub(super) struct DetonationTargets {
    pub hit: bool,
    pub hit_unit: Option<u32>,
    pub hit_other: Option<(u8, i32)>,
}

#[derive(Clone, Copy)]
pub(super) struct DetonateImpactCtx<'a> {
    pub proj: DetonateProjectile,
    pub damage: &'a mandrake_tag::projectile::DamageDefinition,
    pub keep: bool,
    pub tick: u32,
    pub mana: (i16, f32),
}

#[derive(Clone, Copy)]
pub(super) struct EngineHitRecord<'a> {
    pub v: usize,
    pub unit: u32,
    pub hp_before: i32,
    pub owner: u32,
    pub definition: FourCC,
    pub damage: &'a mandrake_tag::projectile::DamageDefinition,
    pub info: &'a crate::engine_damage::DamageInfo,
    pub record: Option<i32>,
}

impl Simulation {
    pub(super) fn resolve_detonation_hit(
        &self,
        list: &CollisionList,
        hit: Option<crate::projectiles::DetonationHit>,
    ) -> (bool, Option<u32>, Option<(u8, i32)>) {
        match hit {
            None => (false, None, None),
            Some(crate::projectiles::DetonationHit::Collision(i)) => {
                let o = &list.sorted[i];
                let other = o.unit.is_none().then_some((o.kind, o.object));
                (true, o.unit, other)
            }
            Some(crate::projectiles::DetonationHit::Object(index)) => {
                let idx = i32::from(index);
                if let Some(m) = self
                    .engine
                    .monster_index_by_object(idx)
                    .filter(|&i| self.engine.monsters[i].identifier != 0)
                    .or_else(|| {
                        self.engine
                            .monsters
                            .iter()
                            .position(|m| m.identifier != 0 && m.object.index == idx)
                    })
                    .map(|i| &self.engine.monsters[i])
                {
                    (true, m.unit_key(), None)
                } else if let Some(s) = self
                    .engine
                    .scenery
                    .iter()
                    .find(|s| !s.deleted && s.object.index == idx)
                {
                    (true, None, Some((s.object.kind, idx)))
                } else if let Some(o) = self
                    .combat
                    .flight
                    .flights
                    .iter()
                    .find_map(|q| q.shape.as_ref().filter(|o| o.index == idx))
                    .or_else(|| {
                        self.combat
                            .flight
                            .dormant
                            .iter()
                            .find_map(|d| (d.object.index == idx).then_some(&d.object))
                    })
                    .or_else(|| {
                        self.engine
                            .projectiles
                            .iter()
                            .find_map(|pr| (pr.object.index == idx).then_some(&pr.object))
                    })
                {
                    (true, None, Some((o.kind, idx)))
                } else {
                    (false, None, None)
                }
            }
        }
    }

    pub(crate) fn detonate_record(
        &mut self,
        p: &mut crate::projectiles::FlightProjectile,
        keep: bool,
        hit: bool,
        hit_unit: Option<u32>,
        tick: u32,
    ) -> Result<bool, Unmodelled> {
        self.detonate_record_hit(p, keep, hit, hit_unit, None, tick)
    }

    pub(crate) fn detonate_record_at(
        &mut self,
        p: &mut crate::projectiles::FlightProjectile,
        point: [i32; 3],
        scale: i32,
        tick: u32,
    ) -> Result<bool, Unmodelled> {
        self.combat.flight.detonate_at = Some((point, scale));
        let r = self.detonate_record_hit(p, false, false, None, None, tick);
        self.combat.flight.detonate_at = None;
        r
    }

    pub(super) fn release_owner_monster(&mut self, p: &crate::projectiles::FlightProjectile) {
        self.engine.release_owner_monster(p.owner_monster);
    }

    pub fn detonate_record_hit(
        &mut self,
        p: &mut crate::projectiles::FlightProjectile,
        keep: bool,
        hit: bool,
        hit_unit: Option<u32>,
        hit_other: Option<(u8, i32)>,
        tick: u32,
    ) -> Result<bool, Unmodelled> {
        let died_start = {
            let w = &mut self.engine;
            w.reserved_records.push(p.index);
            w.died_monsters_during_reserved.len()
        };
        let held = crate::explosions::ExplosionSource::of(p);
        if let Some(s) = held {
            self.combat.flight.detonating_records.push(s);
        }
        let r = self.detonate_record_reserved(
            p,
            keep,
            DetonationTargets {
                hit,
                hit_unit,
                hit_other,
            },
            tick,
            died_start,
        );
        if held.is_some() {
            self.combat.flight.detonating_records.pop();
        }
        {
            let w = &mut self.engine;
            w.sync_detached_projectile(p, died_start);
            w.reserved_records.pop();
            if w.reserved_records.is_empty() && w.updating_record_depth == 0 {
                w.died_monsters_during_reserved.clear();
            }
        }
        r
    }

    pub(super) fn detonate_record_reserved(
        &mut self,
        p: &mut crate::projectiles::FlightProjectile,
        keep: bool,
        targets: DetonationTargets,
        tick: u32,
        died_start: usize,
    ) -> Result<bool, Unmodelled> {
        let DetonationTargets {
            hit,
            mut hit_unit,
            hit_other,
        } = targets;
        let at = self.combat.flight.detonate_at.take();
        let Some(proj) = self
            .engine
            .catalog
            .projectiles
            .get(&p.definition)
            .map(DetonateProjectile::of)
        else {
            return Err(Unmodelled::new(
                draw_site::DETONATE_PROJECTILE_MISSING,
                format!("proj {} not loaded", p.definition),
            ));
        };
        if p.record_flags & 2 != 0 && proj.flags & 0xa000 == 0 {
            return Ok(true);
        }
        let mut rng = crate::engine_rng::EngineRng {
            rng: &mut self.rng,
            sites: &mut self.engine_sites,
        };
        if crate::explosions::frequency_corrected_engine(
            &mut rng,
            FREQUENCY_DRAW_SITE,
            proj.impact_frequency,
            0x6b8,
        ) {
            self.replace_record(p, tick)?;
            return Ok(false);
        }
        p.record_flags |= 1;
        if p.record_flags & 2 == 0 && p.object.above_ground <= 0x5ff && proj.stain_sequence != -1 {
            let collection = proj.collection.unwrap_or(FourCC::new([0xff; 4]));
            self.stain_mesh(
                tick,
                collection,
                proj.stain_sequence,
                [p.object.x, p.object.y, p.object.z],
            );
        }
        let point = [p.object.x, p.object.y, p.object.z];
        let damage = proj.damage;
        let impact = if p.record_flags & 2 == 0 && damage.deals_damage() {
            let mana = self.take_detonation_mana(p, proj);
            let single_target = damage.flags & 0x1002 == 0;
            let other = hit_other.filter(|_| single_target && hit_unit.is_none());
            if let Some((kind::SCENERY, index)) = other {
                return self.detonate_on_scenery(
                    p,
                    DetonateImpactCtx {
                        proj,
                        damage: &damage,
                        keep,
                        tick,
                        mana,
                    },
                    index,
                );
            }
            if let Some((kind::PROJECTILE | 4 | crate::flags::OBJECT_KIND_FLAG, index)) = other {
                let flight = &self.combat.flight;
                let victim = (flight.flights.iter())
                    .find(|q| q.shape.as_ref().is_some_and(|o| o.index == index))
                    .map(|q| crate::explosions::VictimObject::Flight(q.id))
                    .or_else(|| {
                        (flight.dormant.iter())
                            .any(|d| d.object.index == index)
                            .then_some(crate::explosions::VictimObject::Dormant(index))
                    })
                    .or_else(|| {
                        (self.engine.projectiles.iter())
                            .any(|pr| pr.object.index == index)
                            .then_some(crate::explosions::VictimObject::Marker(index))
                    })
                    .or_else(|| {
                        (self.engine.scenery.iter())
                            .position(|s| !s.deleted && s.object.index == index)
                            .map(crate::explosions::VictimObject::Scenery)
                    });
                if let Some(victim) = victim {
                    return self.detonate_on_object(
                        p,
                        DetonateImpactCtx {
                            proj,
                            damage: &damage,
                            keep,
                            tick,
                            mana,
                        },
                        index,
                        victim,
                    );
                }
                if flight
                    .detonating_records
                    .iter()
                    .any(|s| s.index == index && s.flags & 0x200 == 0)
                    && damage.damage_delta > 0
                {
                    self.engine_sites.add(draw_site::DAMAGE_AMOUNT, 1);
                    crate::engine_rng::log_draw(draw_site::DAMAGE_AMOUNT, self.rng.state);
                    self.rng.next_u16();
                }
                return self.detonate_on_object_group(p, proj, -1, None, keep, tick);
            }
            if let Some((kind, _)) = other {
                if kind != kind::MONSTER && damage.damage_delta > 0 {
                    self.engine_sites.add(draw_site::DAMAGE_AMOUNT, 1);
                    crate::engine_rng::log_draw(draw_site::DAMAGE_AMOUNT, self.rng.state);
                    self.rng.next_u16();
                }
                None
            } else if hit && hit_unit.is_none() && single_target {
                None
            } else if single_target
                && (self.engine_attack_launch || p.engine)
                && let Some(u) = hit_unit
                && (self.engine.monster_index_by_identifier(u as u16).is_some())
            {
                let renames_before = self.engine.renamed_monsters.len();
                let r = self.engine_cause_damage(tick, p, proj, &damage, u, mana)?;
                {
                    let w = &self.engine;
                    hit_unit = Some(w.renamed_unit_since(renames_before, u));
                }
                r
            } else {
                self.combat.flight.detonating = Some(crate::explosions::ExplosionInfo {
                    unit: p.record_0a,
                    attacker: p.owner_monster,
                    attacker_id: usize::try_from(p.owner_monster)
                        .ok()
                        .and_then(|a| self.engine.monsters.get(a))
                        .map_or(0, |m| m.identifier),
                    velocity: [p.object.vx, p.object.vy, p.object.vz],
                    flags: if proj.flags & 0x400_0000 != 0 { 2 } else { 0 },
                    mana: mana.0,
                    factor_bits: mana.1.to_bits(),
                    source: crate::explosions::ExplosionSource::of(p),
                });
                let r =
                    self.cause_damage(tick, p.definition, &damage, p.owner, hit_unit, Some(point));
                self.combat.flight.detonating = None;
                r
            }
        } else {
            None
        };
        self.engine.sync_detached_projectile(p, died_start);
        let victim = impact.and(hit_unit);
        let group = match impact {
            Some(g) => g,
            None => proj.detonation_group,
        };
        let detonated = CombatEvent::ProjectileDetonated {
            tick,
            projectile_id: p.id,
            definition: p.definition,
            owner: p.owner,
            hit_unit,
            position: self.world_units_to_sim(point),
            group,
        };
        if let Some(group) = group {
            let record_src = crate::projectile_groups::record_object(p).ok_or_else(|| {
                Unmodelled::new(
                    draw_site::DETONATION_GROUP_NO_OBJECT,
                    "detonation group without an object",
                )
            })?;
            let src = match victim {
                Some(u) => {
                    crate::projectile_groups::SimSpawn::unit_object(self, u).ok_or_else(|| {
                        Unmodelled::new(
                            draw_site::IMPACT_GROUP_VICTIM,
                            "impact group victim object",
                        )
                    })?
                }
                None => record_src,
            };
            let scale = at.map_or(0, |a| a.1);
            let (flags, magnitude) = if p.record_flags & 2 != 0 {
                (if p.record_flags & 4 != 0 { 0x14 } else { 0x10 }, scale)
            } else {
                (
                    if p.record_flags & 4 != 0 { 4 } else { 0 },
                    i32::from(proj.group_scale.max(scale as i16)),
                )
            };
            let point = at.map_or(
                [
                    src.position[0],
                    src.position[1],
                    src.position[2] + ((i32::from(src.bottom) + i32::from(src.top)) >> 1),
                ],
                |a| a.0,
            );
            let desc = crate::projectile_groups::GroupDescriptor {
                flags,
                group,
                shading_object: src.index,
                object: record_src.index,
                owner: p.owner_monster,
                point,
                magnitude,
                velocity: [0; 3],
            };
            let mut w = crate::projectile_groups::SimSpawn::of_record(self, p, tick);
            crate::projectile_groups::new_projectile_group(&mut w, &desc)?;
        }
        self.combat.events.push(detonated);
        if proj.flags & 0x1000_0000 != 0 {
            self.projectile_starts_fire(p)?;
        }
        if proj.flags & 0x800_0000 != 0 {
            self.release_owner_monster(p);
        }
        if keep {
            p.record_flags &= !1;
        } else if let Some(s) = p.shape.as_ref() {
            self.engine.free_objects.insert(s.index);
        }
        Ok(keep)
    }

    pub(super) fn take_detonation_mana(
        &mut self,
        p: &crate::projectiles::FlightProjectile,
        proj: DetonateProjectile,
    ) -> (i16, f32) {
        self.engine
            .take_detonation_mana(p.owner_monster, proj.raw_damage_flags, proj.flags)
    }

    pub(super) fn detonate_on_scenery(
        &mut self,
        p: &mut crate::projectiles::FlightProjectile,
        ctx: DetonateImpactCtx<'_>,
        index: i32,
    ) -> Result<bool, Unmodelled> {
        let DetonateImpactCtx {
            proj,
            damage,
            keep,
            tick,
            mana,
        } = ctx;
        let point = [p.object.x, p.object.y, p.object.z];
        let Some(i) = self
            .engine
            .scenery
            .iter()
            .position(|s| !s.deleted && s.object.index == index)
        else {
            return self.detonate_on_object_group(p, proj, index, None, keep, tick);
        };
        let mut amount = i32::from(damage.damage_lower_bound as u16);
        if damage.damage_delta > 0 {
            self.engine_sites.add(draw_site::DAMAGE_AMOUNT, 1);
            crate::engine_rng::log_draw(draw_site::DAMAGE_AMOUNT, self.rng.state);
            amount += ((u32::from(self.rng.next_u16()) * damage.damage_delta as u32) >> 16) as i32;
        }
        let v = [p.object.vx, p.object.vy, p.object.vz];
        let scale = if damage.flags & 1 != 0 {
            crate::explosions::velocity_scale(v, 0x100)
        } else {
            0x100
        };
        let amount = i32::from(((i32::from(amount as i16) * i32::from(scale)) >> 8) as i16);
        let magnitude = if damage.flags & 0x1000 != 0 {
            0
        } else {
            i32::from(((i32::from(damage.word_0e) * amount) >> 12) as i16).min(0x100)
        };
        let info = Some(crate::explosions::ExplosionInfo {
            unit: p.record_0a,
            attacker: p.owner_monster,
            attacker_id: usize::try_from(p.owner_monster)
                .ok()
                .and_then(|a| self.engine.monsters.get(a))
                .map_or(0, |m| m.identifier),
            velocity: [p.object.vx, p.object.vy, p.object.vz],
            flags: if proj.flags & 0x400_0000 != 0 { 2 } else { 0 },
            mana: mana.0,
            factor_bits: mana.1.to_bits(),
            source: crate::explosions::ExplosionSource::of(p),
        });
        let started = self.scenery_object_hit(
            tick,
            i,
            &crate::explosions::ProjectileImpulse {
                damage,
                info,
                amount,
                magnitude,
                point,
            },
        )?;
        self.detonate_on_object_group(p, proj, index, started, keep, tick)
    }

    pub(super) fn detonate_on_object(
        &mut self,
        p: &mut crate::projectiles::FlightProjectile,
        ctx: DetonateImpactCtx<'_>,
        hit_object: i32,
        victim: crate::explosions::VictimObject,
    ) -> Result<bool, Unmodelled> {
        let DetonateImpactCtx {
            proj,
            damage,
            keep,
            tick,
            mana,
        } = ctx;
        let point = [p.object.x, p.object.y, p.object.z];
        let info = Some(crate::explosions::ExplosionInfo {
            unit: p.record_0a,
            attacker: p.owner_monster,
            attacker_id: usize::try_from(p.owner_monster)
                .ok()
                .and_then(|a| self.engine.monsters.get(a))
                .map_or(0, |m| m.identifier),
            velocity: [p.object.vx, p.object.vy, p.object.vz],
            flags: if proj.flags & 0x400_0000 != 0 { 2 } else { 0 },
            mana: mana.0,
            factor_bits: mana.1.to_bits(),
            source: crate::explosions::ExplosionSource::of(p),
        });
        let hit = crate::explosions::ObjectHit {
            definition: p.definition,
            damage: *damage,
            owner: p.owner,
            point,
            info,
            scale: 0x100,
            site: draw_site::DAMAGE_AMOUNT,
        };
        let started = self.object_hit(tick, victim, &hit)?;
        self.detonate_on_object_group(p, proj, hit_object, started, keep, tick)
    }

    pub(super) fn hit_object_point(&self, index: i32) -> Option<[i32; 3]> {
        if let Some(s) = self
            .engine
            .scenery
            .iter()
            .find(|s| !s.deleted && s.object.index == index)
        {
            let headers = self.engine.headers(s.object.collection);
            let (_, bottom, top) = s.object.bounds(headers).unwrap_or((0, 0, 0));
            return Some([
                s.position.0,
                s.position.1,
                s.object.z + ((i32::from(bottom) + i32::from(top)) >> 1),
            ]);
        }
        if let Some(q) = self
            .combat
            .flight
            .flights
            .iter()
            .find(|q| q.shape.as_ref().is_some_and(|o| o.index == index))
        {
            return Some([
                q.object.x,
                q.object.y,
                q.object.z + ((i32::from(q.object.bottom) + i32::from(q.object.top)) >> 1),
            ]);
        }
        if let Some(d) = self
            .combat
            .flight
            .dormant
            .iter()
            .find(|d| d.object.index == index)
        {
            let headers = self.engine.headers(d.object.collection);
            let (_, bottom, top) = d.object.bounds(headers).unwrap_or((0, 0, 0));
            return Some([
                d.position[0],
                d.position[1],
                d.position[2] + ((i32::from(bottom) + i32::from(top)) >> 1),
            ]);
        }
        if let Some(pr) = self
            .engine
            .projectiles
            .iter()
            .find(|pr| pr.object.index == index)
        {
            let headers = self.engine.headers(pr.object.collection);
            let (_, bottom, top) = pr.object.bounds(headers).unwrap_or((0, 0, 0));
            return Some([
                pr.position.0,
                pr.position.1,
                pr.object.z + ((i32::from(bottom) + i32::from(top)) >> 1),
            ]);
        }
        None
    }

    pub(super) fn detonate_on_object_group(
        &mut self,
        p: &mut crate::projectiles::FlightProjectile,
        proj: DetonateProjectile,
        hit_object: i32,
        started: Option<Option<FourCC>>,
        keep: bool,
        tick: u32,
    ) -> Result<bool, Unmodelled> {
        let point = [p.object.x, p.object.y, p.object.z];
        let group = match started {
            Some(g) => g,
            None => proj.detonation_group,
        };
        if let Some(group) = group {
            let record_src = crate::projectile_groups::record_object(p).ok_or_else(|| {
                Unmodelled::new(
                    draw_site::DETONATION_GROUP_NO_OBJECT,
                    "detonation group without an object",
                )
            })?;
            let (flags, magnitude) = (
                if p.record_flags & 4 != 0 { 4 } else { 0 },
                i32::from(proj.group_scale.max(0)),
            );
            let (shading_object, group_point) = if hit_object != -1 && started.is_some() {
                match self.hit_object_point(hit_object) {
                    Some(pt) => (hit_object, pt),
                    None => (0, [0, 0, 0]),
                }
            } else {
                (
                    record_src.index,
                    [
                        record_src.position[0],
                        record_src.position[1],
                        record_src.position[2]
                            + ((i32::from(record_src.bottom) + i32::from(record_src.top)) >> 1),
                    ],
                )
            };
            let desc = crate::projectile_groups::GroupDescriptor {
                flags,
                group,
                shading_object,
                object: record_src.index,
                owner: p.owner_monster,
                point: group_point,
                magnitude,
                velocity: [0; 3],
            };
            let mut w = crate::projectile_groups::SimSpawn::of_record(self, p, tick);
            crate::projectile_groups::new_projectile_group(&mut w, &desc)?;
        }
        self.combat.events.push(CombatEvent::ProjectileDetonated {
            tick,
            projectile_id: p.id,
            definition: p.definition,
            owner: p.owner,
            hit_unit: None,
            position: self.world_units_to_sim(point),
            group,
        });
        if proj.flags & 0x1000_0000 != 0 {
            self.projectile_starts_fire(p)?;
        }
        if proj.flags & 0x800_0000 != 0 {
            self.release_owner_monster(p);
        }
        if keep {
            p.record_flags &= !1;
        } else if let Some(s) = p.shape.as_ref() {
            self.engine.free_objects.insert(s.index);
        }
        Ok(keep)
    }

    pub(super) fn engine_cause_damage(
        &mut self,
        tick: u32,
        p: &crate::projectiles::FlightProjectile,
        proj: DetonateProjectile,
        damage: &mandrake_tag::projectile::DamageDefinition,
        unit: u32,
        mana: (i16, f32),
    ) -> Result<Option<Option<FourCC>>, Unmodelled> {
        let Some((time, mut actions)) = self.engine_hit.take().or_else(|| {
            let w = &mut self.engine;
            Some((tick as i32, w.map_actions.take()))
        }) else {
            return Err(Unmodelled::new(
                draw_site::CAUSE_DAMAGE_NO_ENGINE_MODEL,
                "no engine model",
            ));
        };
        let in_stage = self.engine_attack_launch;
        let r = self.engine_cause_damage_in_stage(
            (tick, time),
            &mut actions,
            p,
            (proj, damage),
            (unit, mana),
        );
        if in_stage {
            if let Some(a) = actions.as_mut() {
                a.drain_pending_deletions(&mut self.engine.pending_deleted_map_actions);
            }
            self.engine_hit = Some((time, actions));
        } else {
            self.engine.restore_map_actions(actions);
        }
        r
    }

    pub(super) fn engine_cause_damage_in_stage(
        &mut self,
        (tick, time): (u32, i32),
        actions: &mut Option<crate::map_actions::MapActions>,
        p: &crate::projectiles::FlightProjectile,
        (proj, damage): (
            DetonateProjectile,
            &mandrake_tag::projectile::DamageDefinition,
        ),
        (unit, mana): (u32, (i16, f32)),
    ) -> Result<Option<Option<FourCC>>, Unmodelled> {
        let world = &self.engine;
        let Some(v) = world.monster_index_by_identifier(unit as u16) else {
            return Err(Unmodelled::new(
                draw_site::CAUSE_DAMAGE_NO_ENGINE_MODEL,
                format!("unit {unit} is no engine monster"),
            ));
        };
        let attacker_id = usize::try_from(p.owner_monster)
            .ok()
            .and_then(|a| world.monsters.get(a))
            .map_or(0, |m| m.identifier);
        let mut info =
            crate::engine_damage::DamageInfo::new(p.record_0a, p.owner_monster, attacker_id);
        info.point = [p.object.x, p.object.y, p.object.z];
        info.velocity = [p.object.vx, p.object.vy, p.object.vz];
        info.scale = p.record_0e;
        (info.mana, info.factor) = mana;
        if proj.flags & 0x400_0000 != 0 {
            info.flags = 2;
        }
        let hp_before = world.monsters[v].object.vitality;
        self.in_engine_stage(time, actions, v, |h, mv| {
            h.cause_damage(mv, damage, &mut info)
        })?;
        self.record_engine_hit_result(
            (tick, time),
            actions,
            EngineHitRecord {
                v,
                unit,
                hp_before,
                owner: p.owner,
                definition: p.definition,
                damage,
                info: &info,
                record: Some(p.index),
            },
        )?;
        Ok((info.flags & 1 != 0).then_some(info.group))
    }

    pub(crate) fn engine_explosion_hit(
        &mut self,
        tick: u32,
        unit: u32,
        owner: u32,
        definition: FourCC,
        damage: &mandrake_tag::projectile::DamageDefinition,
        mut hit: crate::engine_damage::DamageInfo,
    ) -> Result<Option<Option<FourCC>>, Unmodelled> {
        let Some(v) = self.engine.monster_index_by_identifier(unit as u16) else {
            return Ok(None);
        };
        let time = tick as i32;
        let mut actions = self.engine.map_actions.take();
        let r = (|| {
            let hp_before = self.engine.monsters[v].object.vitality;
            self.in_engine_stage(time, &mut actions, v, |h, mv| {
                h.accelerate_monster(mv, damage, &mut hit)
            })?;
            self.record_engine_hit_result(
                (tick, time),
                &mut actions,
                EngineHitRecord {
                    v,
                    unit,
                    hp_before,
                    owner,
                    definition,
                    damage,
                    info: &hit,
                    record: None,
                },
            )?;
            Ok((hit.flags & 1 != 0).then_some(hit.group))
        })();
        self.engine.restore_map_actions(actions);
        r
    }

    pub(super) fn record_engine_hit_result(
        &mut self,
        (tick, time): (u32, i32),
        actions: &mut Option<crate::map_actions::MapActions>,
        hit: EngineHitRecord<'_>,
    ) -> Result<(), Unmodelled> {
        let EngineHitRecord {
            v,
            unit,
            hp_before,
            owner,
            definition,
            damage,
            info,
            record,
        } = hit;
        let unit = self.engine.monsters[v].unit_key().unwrap_or(unit);
        let hp_after = self.engine.monsters[v].object.vitality;
        let flinch = self.engine.monsters[v].mode == 15;
        if (info.killed.is_some() || hp_after > 0)
            && let Some(u) = self.units.get_mut(&unit)
        {
            u.health = Fixed16::from_i32(hp_after);
        }
        self.combat.events.push(CombatEvent::UnitDamaged {
            tick,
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
            let drop = crate::engine_damage::MonsterDeathDrop {
                tick,
                victim: unit,
                code,
                damage,
                amount: i32::from(info.amount),
                point: info.point,
                record,
            };
            self.kill_engine_monster((tick, time), actions, v, &drop)?;
            self.combat.events.push(CombatEvent::UnitKilled {
                tick,
                unit_id: unit,
                killer: owner,
                animation_code: code,
            });
            if self
                .engine
                .monster_index_by_identifier(unit as u16)
                .is_none()
            {
                self.units.remove(&unit);
            }
        } else if flinch {
            self.combat.events.push(CombatEvent::HitReaction {
                tick,
                unit_id: unit,
            });
        }
        Ok(())
    }

    pub fn kill_engine_monster(
        &mut self,
        (_tick, time): (u32, i32),
        actions: &mut Option<crate::map_actions::MapActions>,
        v: usize,
        drop: &crate::engine_damage::MonsterDeathDrop<'_>,
    ) -> Result<(), Unmodelled> {
        if self.engine.monsters[v].mode == 14 {
            self.engine.monsters[v].object.shading_slot = 0;
        }
        self.launch_death_group(
            drop.tick,
            drop.victim,
            drop.code,
            drop.damage,
            drop.amount,
            Some(drop.point),
            true,
            drop.record,
        )?;
        self.kill_monster_body_13(drop)?;
        self.kill_monster_ammunition(drop)?;
        self.kill_monster_carried(drop)?;
        self.in_engine_stage(time, actions, v, |h, _| h.kill_monster())
    }

    pub fn replace_record(
        &mut self,
        p: &crate::projectiles::FlightProjectile,
        tick: u32,
    ) -> Result<(), Unmodelled> {
        let depth = self.combat.flight.replace_depth;
        let run = depth < 0x100 && !self.combat.flight.replace_overflow;
        if depth >= 0x100 {
            self.combat.flight.replace_overflow = true;
        }
        if run {
            self.combat.flight.replace_depth = depth + 1;
            self.engine.reserved_records.push(p.index);
            let held = crate::explosions::ExplosionSource::of(p);
            if let Some(s) = held {
                self.combat.flight.detonating_records.push(s);
            }
            let r = self.replace_with(p, tick);
            if held.is_some() {
                self.combat.flight.detonating_records.pop();
            }
            self.engine.reserved_records.pop();
            if self.engine.reserved_records.is_empty() && self.engine.updating_record_depth == 0 {
                self.engine.died_monsters_during_reserved.clear();
            }
            self.combat.flight.replace_depth = depth;
            r?;
        }
        if depth == 0 {
            self.combat.flight.replace_overflow = false;
        }
        if let Some(s) = p.shape.as_ref() {
            self.engine.free_objects.insert(s.index);
        }
        Ok(())
    }

    pub(super) fn replace_with(
        &mut self,
        p: &crate::projectiles::FlightProjectile,
        tick: u32,
    ) -> Result<(), Unmodelled> {
        let Some((group_0, projectile_5c, unit_90)) = self
            .engine
            .catalog
            .projectiles
            .get(&p.definition)
            .map(|proj| {
                let next = proj
                    .raw
                    .get(0x5c..0x60)
                    .is_some_and(|b| b != [0, 0, 0, 0])
                    .then_some(proj.projectile_5c)
                    .flatten();
                let unit = proj
                    .raw
                    .get(0x90..0x94)
                    .and_then(|b| <[u8; 4]>::try_from(b).ok())
                    .filter(|b| *b != [0, 0, 0, 0] && *b != [0xff; 4]);
                (proj.groups[0], next, unit)
            })
        else {
            return Err(Unmodelled::new(
                draw_site::REPLACE_PROJECTILE_MISSING,
                format!("proj {} not loaded", p.definition),
            ));
        };
        let src = crate::projectile_groups::record_object(p);
        let pos = [p.object.x, p.object.y, p.object.z];
        let v = [p.object.vx, p.object.vy, p.object.vz];
        let object = src.map_or(-1, |s| s.index);
        if let Some(group) = group_0 {
            let speed = crate::projectiles::isqrt(v.iter().fold(0u32, |s, &c| {
                s.wrapping_add((i32::from(c) * i32::from(c)) as u32)
            }));
            let desc = crate::projectile_groups::GroupDescriptor {
                flags: 1,
                group,
                shading_object: object,
                object,
                owner: p.owner_monster,
                point: pos,
                magnitude: i32::from(speed as i16),
                velocity: v,
            };
            crate::projectile_groups::new_projectile_group(
                &mut crate::projectile_groups::SimSpawn::of_record(self, p, tick),
                &desc,
            )?;
        }
        if let Some(next) = projectile_5c {
            let target = if p.target_monster != -1 {
                p.target_monster
            } else {
                p.target
                    .and_then(|t| self.engine.monster_index_by_identifier(t as u16))
                    .map_or(-1, |i| i as i16)
            };
            let desc = crate::projectile_groups::ProjectileDescriptor {
                definition: next,
                flags: 0,
                position: pos,
                velocity: v,
                facing: p.facing,
                elevation: p.elevation,
                word_1c: 0x100,
                owner_monster: -1,
                parent: p.index as i16,
                owner_object: object,
                target,
                target_point: [0; 3],
            };
            crate::projectile_groups::new_projectile(
                &mut crate::projectile_groups::SimSpawn::of_record(self, p, tick),
                &desc,
            )?;
        }
        let gameplay = self.engine.formation_globals.gameplay_version;
        if gameplay > game_options::GAMEPLAY_1_6
            && p.record_36 != -1
            && let Some(unit) = unit_90
        {
            self.replacement_monster(unit, p, tick)?;
        }
        Ok(())
    }

    pub(super) fn replacement_monster(
        &mut self,
        unit: [u8; 4],
        p: &crate::projectiles::FlightProjectile,
        tick: u32,
    ) -> Result<(), Unmodelled> {
        self.sync_engine_positions();
        self.lend_objects();
        let w = &mut self.engine;
        let r = w.replacement_monster(
            unit,
            p,
            &mut crate::engine_rng::EngineRng {
                rng: &mut self.rng,
                sites: &mut self.engine_sites,
            },
        );

        self.return_objects();
        self.drain_engine_launched_groups(tick);
        r?;
        self.attach_shown_monsters();
        Ok(())
    }
}
