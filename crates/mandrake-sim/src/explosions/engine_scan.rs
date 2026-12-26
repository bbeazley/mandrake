use super::*;

impl crate::engine_rng::EngineWorld {
    pub(crate) fn cause_damage_engine(
        &mut self,
        rng: &mut crate::engine_rng::EngineRng,
        req: &EngineDamageRequest<'_>,
    ) -> Result<Option<Option<FourCC>>, Unmodelled> {
        let EngineDamageRequest {
            definition,
            damage,
            owner,
            point,
            target_monster,
            scale,
            info,
        } = *req;
        if damage.flags & mandrake_tag::projectile::DAMAGE_FLAG_AREA != 0 {
            return self.cause_area_damage_engine(rng, definition, *damage, owner, point, info);
        }
        if damage.flags & mandrake_tag::projectile::DAMAGE_FLAG_DELAYED_EXPLOSION != 0 {
            self.cause_delayed_explosion_engine(rng, definition, *damage, owner, point, info)?;
            return Ok(None);
        }
        let Ok(v) = usize::try_from(target_monster) else {
            return Ok(None);
        };
        let mut h =
            crate::engine_damage::DamageInfo::new(info.unit, info.attacker, info.attacker_id);
        h.point = point;
        h.velocity = info.velocity;
        h.scale = scale;
        h.flags = info.flags;
        h.mana = info.mana;
        h.factor = f32::from_bits(info.factor_bits);
        self.engine_cause_single_damage(rng, v, definition, owner, damage, h)
    }

    pub(super) fn scan_objects_engine(
        &self,
        cell_filter: impl Fn(i32, i32) -> bool,
        one: Option<EngineVictim>,
    ) -> Vec<EngineScanObject> {
        let mut out = Vec::new();
        self.scan_objects_engine_into(cell_filter, one, &mut out);
        out
    }

    pub(super) fn scan_objects_engine_into(
        &self,
        cell_filter: impl Fn(i32, i32) -> bool,
        one: Option<EngineVictim>,
        out: &mut Vec<EngineScanObject>,
    ) {
        let undamaged_proj = |definition: FourCC| {
            self.catalog
                .projectiles
                .get(&definition)
                .and_then(|p| p.object)
                .and_then(|o| self.catalog.objects.get(&o))
                .is_some_and(|o| o.flags & 0x40 != 0)
        };
        let push_monster = |out: &mut Vec<EngineScanObject>, i: usize| {
            let Some(m) = self.monsters.get(i) else {
                return;
            };
            let Some(unit) = m.unit_key() else {
                return;
            };
            let (x, y) = self
                .movers
                .get(i)
                .and_then(|mv| mv.as_ref())
                .map_or(m.position, |mv| (mv.x, mv.y));
            if !cell_filter(x >> 9, y >> 9) {
                return;
            }
            out.push(EngineScanObject {
                victim: EngineVictim::Monster(i, unit),
                victim_object: VictimObject::Unit(unit),
                index: m.object.index,
                identifier: m.object.identifier,
                kind: 2,
                position: [x, y, m.object.z],
                flags: m.object.flags | if m.object.no_shape { 0x200 } else { 0 },
                undamaged: false,
                link: m.cell_link,
            });
        };
        let push_scenery = |out: &mut Vec<EngineScanObject>, i: usize| {
            let Some(sc) = self.scenery.get(i) else {
                return;
            };
            let o = &sc.object;
            if sc.deleted || !matches!(o.kind, 1 | 4 | crate::flags::OBJECT_KIND_FLAG) {
                return;
            }
            if !cell_filter(sc.position.0 >> 9, sc.position.1 >> 9) {
                return;
            }
            let Some(d) = self.scenery_damage.get(&o.index) else {
                return;
            };
            out.push(EngineScanObject {
                victim: EngineVictim::Scenery(i),
                victim_object: VictimObject::Scenery(i),
                index: o.index,
                identifier: o.identifier,
                kind: o.kind,
                position: [sc.position.0, sc.position.1, o.z],
                flags: o.flags | if o.no_shape { 0x200 } else { 0 },
                undamaged: d.object_flags & 0x40 != 0,
                link: sc.cell_link,
            });
        };
        match one {
            Some(EngineVictim::Monster(i, _)) => {
                push_monster(out, i);
                return;
            }
            Some(EngineVictim::Scenery(i)) => {
                push_scenery(out, i);
                return;
            }
            Some(EngineVictim::Flight(obj_idx)) => {
                if let Some(p) = self
                    .projectile_records
                    .iter()
                    .find(|p| p.shape.as_ref().is_some_and(|o| o.index == obj_idx))
                    && let Some(o) = p.shape.as_ref()
                {
                    out.push(EngineScanObject {
                        victim: EngineVictim::Flight(o.index),
                        victim_object: VictimObject::Flight(p.id),
                        index: o.index,
                        identifier: o.identifier,
                        kind: 3,
                        position: [p.object.x, p.object.y, p.object.z],
                        flags: o.flags | if o.no_shape { 0x200 } else { 0 },
                        undamaged: undamaged_proj(p.definition),
                        link: p.cell_link,
                    });
                }
                return;
            }
            Some(EngineVictim::Dormant(obj_idx)) => {
                if let Some(d) = self
                    .dormant_objects
                    .iter()
                    .find(|d| d.object.index == obj_idx)
                {
                    let o = &d.object;
                    out.push(EngineScanObject {
                        victim: EngineVictim::Dormant(o.index),
                        victim_object: VictimObject::Dormant(o.index),
                        index: o.index,
                        identifier: o.identifier,
                        kind: o.kind,
                        position: d.position,
                        flags: o.flags | if o.no_shape { 0x200 } else { 0 },
                        undamaged: undamaged_proj(d.definition),
                        link: d.cell_link,
                    });
                }
                return;
            }
            Some(EngineVictim::Marker(obj_idx)) => {
                if let Some(p) = self
                    .projectiles
                    .iter()
                    .find(|p| p.object.kind == 4 && p.object.index == obj_idx)
                {
                    let o = &p.object;
                    out.push(EngineScanObject {
                        victim: EngineVictim::Marker(o.index),
                        victim_object: VictimObject::Marker(o.index),
                        index: o.index,
                        identifier: o.identifier,
                        kind: 4,
                        position: [p.position.0, p.position.1, o.z],
                        flags: o.flags | if o.no_shape { 0x200 } else { 0 },
                        undamaged: undamaged_proj(p.definition),
                        link: p.cell_link,
                    });
                }
                return;
            }
            None => {}
        }
        for i in 0..self.monsters.len() {
            push_monster(out, i);
        }
        for i in 0..self.scenery.len() {
            push_scenery(out, i);
        }
        for p in self.projectile_records.iter() {
            let Some(o) = p.shape.as_ref() else {
                continue;
            };
            if !cell_filter(p.object.x >> 9, p.object.y >> 9) {
                continue;
            }
            out.push(EngineScanObject {
                victim: EngineVictim::Flight(o.index),
                victim_object: VictimObject::Flight(p.id),
                index: o.index,
                identifier: o.identifier,
                kind: 3,
                position: [p.object.x, p.object.y, p.object.z],
                flags: o.flags | if o.no_shape { 0x200 } else { 0 },
                undamaged: undamaged_proj(p.definition),
                link: p.cell_link,
            });
        }
        for d in &self.dormant_objects {
            let o = &d.object;
            if !cell_filter(d.position[0] >> 9, d.position[1] >> 9) {
                continue;
            }
            out.push(EngineScanObject {
                victim: EngineVictim::Dormant(o.index),
                victim_object: VictimObject::Dormant(o.index),
                index: o.index,
                identifier: o.identifier,
                kind: o.kind,
                position: d.position,
                flags: o.flags | if o.no_shape { 0x200 } else { 0 },
                undamaged: undamaged_proj(d.definition),
                link: d.cell_link,
            });
        }
        for p in self.projectiles.iter().filter(|p| p.object.kind == 4) {
            let o = &p.object;
            if !cell_filter(p.position.0 >> 9, p.position.1 >> 9) {
                continue;
            }
            out.push(EngineScanObject {
                victim: EngineVictim::Marker(o.index),
                victim_object: VictimObject::Marker(o.index),
                index: o.index,
                identifier: o.identifier,
                kind: 4,
                position: [p.position.0, p.position.1, o.z],
                flags: o.flags | if o.no_shape { 0x200 } else { 0 },
                undamaged: undamaged_proj(p.definition),
                link: p.cell_link,
            });
        }
    }

    pub(super) fn in_scan_engine(
        &self,
        o: &EngineScanObject,
        damage: &DamageDefinition,
        mask: u32,
        info: &ExplosionInfo,
    ) -> bool {
        if o.flags & 0x10_0000 != 0 && damage.damage_type == 9 {
            return false;
        }
        if o.flags & 0x8200 != 0 || mask & (1 << o.kind) == 0 {
            return false;
        }
        if damage.flags & 0x2000 != 0
            && let EngineVictim::Monster(mi, _) = o.victim
            && info.attacker >= 0
            && mi == info.attacker as usize
            && self
                .monsters
                .get(mi)
                .is_some_and(|m| m.identifier == info.attacker_id)
        {
            return false;
        }
        true
    }

    pub(super) fn cause_delayed_explosion_engine(
        &mut self,
        rng: &mut crate::engine_rng::EngineRng,
        definition: FourCC,
        damage: DamageDefinition,
        owner: u32,
        point: [i32; 3],
        info: ExplosionInfo,
    ) -> Result<usize, Unmodelled> {
        if self.explosions.len() >= 0x40
            && let Some(k) = eviction_choice(self.explosions.iter().map(|e| (e.reach, e.radius)))
        {
            self.explosions.remove(k);
        }
        let slot = (0..0x40i16)
            .find(|s| self.explosions.iter().all(|e| e.slot != *s))
            .unwrap_or(0);
        let mut r = i32::from(damage.radius_lower_bound as u16);
        if damage.radius_delta > 0 {
            r += ((u32::from(rng.draw(draw_site::DELAYED_EXPLOSION_RADIUS))
                * damage.radius_delta as u32)
                >> 16) as i32;
        }
        let r = i32::from(r as i16);
        let radius = r.clamp(0, 0x1000) as i16;
        let ((x0, x1), (y0, y1)) = scan_cells(point, r, self.mesh_cells);
        let at = self
            .explosions
            .iter()
            .position(|e| e.slot > slot)
            .unwrap_or(self.explosions.len());
        let mut record = Explosion {
            definition,
            damage,
            reach: 0,
            radius,
            victims: Vec::new(),
            owner,
            point,
            created: self.current_time.max(0) as u32,
            info: Some(info),
            slot,
            updating: false,
        };
        if x1 <= x0 {
            record.radius = 0;
            record.damage.word_0c = 0;
            self.explosions.insert(at, record);
            return Ok(0);
        }
        let mut objects = self.scan_objects_engine(
            |cx, cy| (x0..x1).contains(&cx) && (y0..=y1).contains(&cy),
            None,
        );
        objects.sort_by_key(|o| {
            (
                o.position[1] >> 9,
                o.position[0] >> 9,
                std::cmp::Reverse(o.link),
            )
        });
        let mut next = 0;
        for o in &objects {
            if o.undamaged || !self.in_scan_engine(o, &damage, 0x5e, &info) {
                continue;
            }
            let d = distance3d(point, o.position);
            if d < i32::from(radius) {
                push_victim(
                    &mut record.victims,
                    &mut next,
                    Victim {
                        object: o.victim_object,
                        index: o.index,
                        identifier: o.identifier,
                        kind: o.kind,
                        distance: d as i16,
                    },
                    o.flags,
                    |v| {
                        objects
                            .iter()
                            .rfind(|o| o.index == v.index)
                            .map_or(0, |o| o.flags)
                    },
                );
            }
        }
        let n = record.victims.len();
        self.explosions.insert(at, record);
        Ok(n)
    }

    pub(super) fn cause_area_damage_engine(
        &mut self,
        rng: &mut crate::engine_rng::EngineRng,
        definition: FourCC,
        damage: DamageDefinition,
        owner: u32,
        point: [i32; 3],
        info: ExplosionInfo,
    ) -> Result<Option<Option<FourCC>>, Unmodelled> {
        let mut r = i32::from(damage.radius_lower_bound as u16);
        if damage.radius_delta > 0 {
            r += ((u32::from(rng.draw(draw_site::AREA_DAMAGE_RADIUS)) * damage.radius_delta as u32)
                >> 16) as i32;
        }
        let r = i32::from(r as i16);
        let radius = r.clamp(0, 0x1000);
        let mask = if damage.damage_type == 10 { 4 } else { 0x5e };
        let ((x0, x1), (y0, y1)) = scan_cells(point, r, self.mesh_cells);
        if x1 <= x0 {
            return Ok(None);
        }
        self.area_scans += 1;
        let mut started = None;
        let mut objects = EngineAreaObjects::new((x0, x1), (y0, y1));
        let scan = EngineAreaScanCtx {
            definition,
            damage: &damage,
            owner,
            point,
            info,
            radius,
            mask,
        };
        let res = (|| -> Result<Option<Option<FourCC>>, Unmodelled> {
            for y in y0..=y1 {
                for x in x0..x1 {
                    self.area_scan_cell_engine(rng, (x, y), &scan, &mut started, &mut objects)?;
                }
            }
            Ok(started)
        })();
        self.area_scans -= 1;
        if self.area_scans == 0 {
            self.relinked.clear();
        }
        res
    }

    pub(super) fn area_scan_cell_engine(
        &mut self,
        rng: &mut crate::engine_rng::EngineRng,
        (x, y): (i32, i32),
        scan: &EngineAreaScanCtx<'_>,
        started: &mut Option<Option<FourCC>>,
        objects: &mut EngineAreaObjects,
    ) -> Result<(), Unmodelled> {
        let EngineAreaScanCtx {
            definition,
            damage,
            owner,
            point,
            info,
            radius,
            mask,
        } = *scan;
        let read =
            |w: &Self, objects: &mut EngineAreaObjects, below: u64| -> Vec<EngineScanObject> {
                let slice = objects.cell(w, x, y);
                if below == u64::MAX {
                    slice.to_vec()
                } else {
                    slice.iter().filter(|o| o.link < below).copied().collect()
                }
            };
        if objects.cell(self, x, y).is_empty() {
            return Ok(());
        }
        let mut cell = read(self, objects, u64::MAX);
        let mut at = 0;
        while at < cell.len() {
            let o = cell[at];
            at += 1;
            let now = self
                .scan_objects_engine(|_, _| true, Some(o.victim))
                .into_iter()
                .find(|n| n.index == o.index && n.identifier == o.identifier);
            let Some(o) = now else {
                continue;
            };
            if !self.in_scan_engine(&o, damage, mask, &info) {
                continue;
            }
            let d = distance3d(point, o.position);
            if d >= radius {
                continue;
            }
            if let EngineVictim::Monster(i, id) = o.victim
                && self.monsters.get(i).is_some_and(|m| m.object.vitality <= 0)
            {
                return Err(Unmodelled::new(
                    draw_site::DAMAGE_AMOUNT,
                    format!("area damage on monster {id} while it is being killed"),
                ));
            }
            let hit = ObjectHit {
                definition,
                damage: *damage,
                owner,
                point,
                info: Some(info),
                scale: area_scale(d, radius),
                site: draw_site::DAMAGE_AMOUNT,
            };
            objects.invalidate();
            if let Some(g) = self.object_hit_engine(rng, o.victim, &hit)? {
                *started = Some(g);
            }
            if let Some(k) = self.relinked.iter().rposition(|(i, _)| *i == o.index) {
                let (_, link) = self.relinked.remove(k);
                cell = read(self, objects, link);
                at = 0;
            }
        }
        Ok(())
    }
}
