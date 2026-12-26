use super::*;

impl Simulation {
    pub(super) fn scenery_group(
        &mut self,
        tick: u32,
        i: usize,
        group: Option<FourCC>,
        magnitude: i32,
        point: [i32; 3],
    ) -> Result<Option<FourCC>, Unmodelled> {
        let Some(group) = group else {
            return Ok(None);
        };
        let src = self.scenery_snapshot(i).ok_or_else(|| {
            Unmodelled::new(
                draw_site::SCENERY_GROUP_NO_SHAPE,
                "a scenery's group without its shape",
            )
        })?;
        let desc = crate::projectile_groups::GroupDescriptor {
            flags: 0,
            group,
            shading_object: src.index,
            object: src.index,
            owner: -1,
            point,
            magnitude,
            velocity: [0; 3],
        };
        let mut w = crate::projectile_groups::SimSpawn {
            sim: self,
            tick,
            source: Some(src),
            reserved: None,
            source_record: None,
            engine: true,
            updating_object: None,
        };
        crate::projectile_groups::new_projectile_group(&mut w, &desc)?;
        Ok(Some(group))
    }

    pub(super) fn scenery_model_frame(
        &mut self,
        i: usize,
        destroyed: bool,
    ) -> Result<(), Unmodelled> {
        self.engine.scenery_model_frame_engine(i, destroyed)?;
        self.sync_scenery_changes();
        Ok(())
    }

    pub(super) fn scenery_model_effect(
        &mut self,
        i: usize,
        def: &SceneryDamage,
    ) -> Result<(), Unmodelled> {
        let mut rng = crate::engine_rng::EngineRng {
            rng: &mut self.rng,
            sites: &mut self.engine_sites,
        };
        self.engine.scenery_model_effect_engine(&mut rng, i, def)
    }

    pub(super) fn start_cell_model_animation(&mut self, i: usize) -> Result<(), Unmodelled> {
        self.engine.start_cell_model_animation_engine(i)
    }

    pub(super) fn scenery_snapshot(
        &self,
        i: usize,
    ) -> Option<crate::projectile_groups::ObjectSnapshot> {
        self.engine.scenery_snapshot_engine(i)
    }

    pub(super) fn scan_objects(
        &self,
        source: Option<ExplosionSource>,
        scope: ScanScope,
    ) -> Vec<ScanObject> {
        let mut out = Vec::new();
        self.scan_objects_into(source, scope, &mut out);
        out
    }

    pub(super) fn scan_objects_into(
        &self,
        source: Option<ExplosionSource>,
        scope: ScanScope,
        out: &mut Vec<ScanObject>,
    ) {
        self.scan_objects_in(source, scope, out);
        #[cfg(feature = "identity-checks")]
        {
            let mut expected = Vec::new();
            self.scan_objects_in(source, ScanScope::All, &mut expected);
            expected.retain(|o| scope.keeps(o.object, o.position));
            assert_eq!(out.as_slice(), expected.as_slice());
        }
    }

    pub(super) fn scan_objects_in(
        &self,
        source: Option<ExplosionSource>,
        scope: ScanScope,
        out: &mut Vec<ScanObject>,
    ) {
        let held = &self.combat.flight.detonating_records;
        let mut seen: [u32; 8] = [0; 8];
        let mut seen_len = 0usize;
        let mut seen_overflow: Vec<u32> = Vec::new();
        let flights = &self.combat.flight.flights;
        let held = held
            .iter()
            .filter(|s| flights.iter().all(|p| p.id != s.id))
            .copied();
        for s in source.into_iter().chain(held) {
            if !scope.keeps(VictimObject::Flight(s.id), s.position) {
                continue;
            }
            let already = seen[..seen_len].contains(&s.id) || seen_overflow.contains(&s.id);
            if already {
                continue;
            }
            if seen_len < seen.len() {
                seen[seen_len] = s.id;
                seen_len += 1;
            } else {
                seen_overflow.push(s.id);
            }
            let catalog = &self.engine.catalog;
            let undamaged = catalog
                .projectiles
                .get(&s.definition)
                .and_then(|p| catalog.objects.get(&p.object?))
                .is_some_and(|o| o.flags & 0x40 != 0);
            out.push(ScanObject {
                object: VictimObject::Flight(s.id),
                index: s.index,
                identifier: s.identifier,
                kind: 3,
                position: s.position,
                flags: s.flags,
                undamaged,
                link: s.link,
            });
        }
        let one = match scope {
            ScanScope::One(o) => Some(o),
            _ => None,
        };
        let push_unit = |out: &mut Vec<ScanObject>,
                         id: u32,
                         x: i32,
                         y: i32,
                         m: &crate::engine_rng::EngineMonster| {
            out.push(ScanObject {
                object: VictimObject::Unit(id),
                index: m.object.index,
                identifier: m.object.identifier,
                kind: 2,
                position: [x, y, m.object.z],
                flags: m.object.flags | if m.object.no_shape { 0x200 } else { 0 },
                undamaged: false,
                link: m.cell_link,
            });
        };
        match one {
            Some(VictimObject::Unit(id)) => {
                if let Some(u) = self.units.get(&id) {
                    let (x, y) = match u.engine.as_ref() {
                        Some(m) => (m.x, m.y),
                        None => self.world_to_command_point(u.position),
                    };
                    if let Some(m) = self
                        .engine
                        .monsters
                        .iter()
                        .find(|m| m.unit_key() == Some(id))
                    {
                        push_unit(out, id, x, y, m);
                    }
                }
            }
            Some(_) => {}
            None => {
                let mut matched_units: [(u32, i32, i32); 8] = [(0, 0, 0); 8];
                let mut matched_len = 0usize;
                let mut matched_overflow: Vec<(u32, i32, i32)> = Vec::new();
                for (&id, u) in &self.units {
                    let (x, y) = match u.engine.as_ref() {
                        Some(m) => (m.x, m.y),
                        None => self.world_to_command_point(u.position),
                    };
                    if !scope.cell(x, y) {
                        continue;
                    }
                    if matched_len < matched_units.len() {
                        matched_units[matched_len] = (id, x, y);
                        matched_len += 1;
                    } else {
                        matched_overflow.push((id, x, y));
                    }
                }
                if matched_len > 0 {
                    if matched_overflow.is_empty() {
                        matched_units[..matched_len].sort_unstable_by_key(|&(id, _, _)| id);
                        if matched_len <= 4 {
                            for &(id, x, y) in &matched_units[..matched_len] {
                                if let Some(m) = self
                                    .engine
                                    .monsters
                                    .iter()
                                    .find(|m| m.unit_key() == Some(id))
                                {
                                    push_unit(out, id, x, y, m);
                                }
                            }
                        } else {
                            thread_local! {
                                static FIRST_MONSTER: std::cell::RefCell<crate::entities::UnitIdMap<usize>> =
                                    std::cell::RefCell::new(Default::default());
                            }
                            FIRST_MONSTER.with(|cell| {
                                let mut fallback;
                                let mut borrowed = cell.try_borrow_mut().ok();
                                let first = match borrowed.as_mut() {
                                    Some(m) => &mut **m,
                                    None => {
                                        fallback = Default::default();
                                        &mut fallback
                                    }
                                };
                                first.clear();
                                for (i, m) in self.engine.monsters.iter().enumerate() {
                                    if let Some(key) = m.unit_key() {
                                        first.entry(key).or_insert(i);
                                    }
                                }
                                for &(id, x, y) in &matched_units[..matched_len] {
                                    if let Some(&i) = first.get(&id) {
                                        push_unit(out, id, x, y, &self.engine.monsters[i]);
                                    }
                                }
                            });
                        }
                    } else {
                        matched_overflow.extend_from_slice(&matched_units[..matched_len]);
                        matched_overflow.sort_unstable_by_key(|&(id, _, _)| id);
                        thread_local! {
                            static FIRST_MONSTER: std::cell::RefCell<crate::entities::UnitIdMap<usize>> =
                                std::cell::RefCell::new(Default::default());
                        }
                        FIRST_MONSTER.with(|cell| {
                            let mut fallback;
                            let mut borrowed = cell.try_borrow_mut().ok();
                            let first = match borrowed.as_mut() {
                                Some(m) => &mut **m,
                                None => {
                                    fallback = Default::default();
                                    &mut fallback
                                }
                            };
                            first.clear();
                            for (i, m) in self.engine.monsters.iter().enumerate() {
                                if let Some(key) = m.unit_key() {
                                    first.entry(key).or_insert(i);
                                }
                            }
                            for &(id, x, y) in &matched_overflow {
                                if let Some(&i) = first.get(&id) {
                                    push_unit(out, id, x, y, &self.engine.monsters[i]);
                                }
                            }
                        });
                    }
                }
            }
        }
        let w = &self.engine;
        let push_scenery =
            |out: &mut Vec<ScanObject>, i: usize, sc: &crate::engine_rng::EngineScenery| {
                let o = &sc.object;
                if sc.deleted || !matches!(o.kind, 1 | 4 | crate::flags::OBJECT_KIND_FLAG) {
                    return;
                }
                let Some(d) = self.combat.flight.scenery_damage.get(&o.index) else {
                    return;
                };
                out.push(ScanObject {
                    object: VictimObject::Scenery(i),
                    index: o.index,
                    identifier: o.identifier,
                    kind: o.kind,
                    position: [sc.position.0, sc.position.1, o.z],
                    flags: o.flags | if o.no_shape { 0x200 } else { 0 },
                    undamaged: d.object_flags & 0x40 != 0,
                    link: sc.cell_link,
                });
            };
        match scope {
            ScanScope::One(VictimObject::Scenery(i)) => {
                if let Some(sc) = w.scenery.get(i) {
                    push_scenery(out, i, sc);
                }
            }
            ScanScope::One(_) => {}
            ScanScope::Cell(cx, cy) => {
                let sc_index = w.scenery_index.of(&w.scenery);
                let cell_items = sc_index.cell(cx, cy);
                if !cell_items.is_empty() {
                    thread_local! {
                        static SC_SCRATCH: std::cell::RefCell<Vec<u32>> =
                            const { std::cell::RefCell::new(Vec::new()) };
                    }
                    SC_SCRATCH.with(|cell| {
                        let mut fallback;
                        let mut borrowed = cell.try_borrow_mut().ok();
                        let idxs = match borrowed.as_mut() {
                            Some(v) => &mut **v,
                            None => {
                                fallback = Vec::new();
                                &mut fallback
                            }
                        };
                        idxs.clear();
                        idxs.extend_from_slice(cell_items);
                        idxs.sort_unstable();
                        for &idx in idxs.iter() {
                            let i = idx as usize;
                            push_scenery(out, i, &w.scenery[i]);
                        }
                    });
                }
            }
            ScanScope::Cells {
                x: (x0, x1),
                y: (y0, y1),
            } => {
                let sc_index = w.scenery_index.of(&w.scenery);
                thread_local! {
                    static SC_BOX_SCRATCH: std::cell::RefCell<Vec<u32>> =
                        const { std::cell::RefCell::new(Vec::new()) };
                }
                SC_BOX_SCRATCH.with(|cell| {
                    let mut fallback;
                    let mut borrowed = cell.try_borrow_mut().ok();
                    let idxs = match borrowed.as_mut() {
                        Some(v) => &mut **v,
                        None => {
                            fallback = Vec::new();
                            &mut fallback
                        }
                    };
                    idxs.clear();
                    for cy in y0..=y1 {
                        for cx in x0..x1 {
                            idxs.extend_from_slice(sc_index.cell(cx, cy));
                        }
                    }
                    idxs.sort_unstable();
                    for &idx in idxs.iter() {
                        let i = idx as usize;
                        push_scenery(out, i, &w.scenery[i]);
                    }
                });
            }
            ScanScope::All => {
                for (i, sc) in w.scenery.iter().enumerate() {
                    push_scenery(out, i, sc);
                }
            }
        }
        let undamaged = |definition: FourCC| {
            w.catalog
                .projectiles
                .get(&definition)
                .and_then(|p| p.object)
                .and_then(|o| w.catalog.objects.get(&o))
                .is_some_and(|o| o.flags & 0x40 != 0)
        };
        let of_kind = |k: fn(VictimObject) -> bool| one.is_none_or(k);
        let flights: &[Box<crate::projectiles::FlightProjectile>] =
            if of_kind(|o| matches!(o, VictimObject::Flight(_))) {
                &self.combat.flight.flights
            } else {
                &[]
            };
        for p in flights {
            let Some(o) = p.shape.as_ref() else {
                continue;
            };
            if !scope.keeps(VictimObject::Flight(p.id), [p.object.x, p.object.y, 0]) {
                continue;
            }
            out.push(ScanObject {
                object: VictimObject::Flight(p.id),
                index: o.index,
                identifier: o.identifier,
                kind: 3,
                position: [p.object.x, p.object.y, p.object.z],
                flags: o.flags | if o.no_shape { 0x200 } else { 0 },
                undamaged: undamaged(p.definition),
                link: p.cell_link,
            });
        }
        let dormant = if of_kind(|o| matches!(o, VictimObject::Dormant(_))) {
            &self.combat.flight.dormant[..]
        } else {
            &[]
        };
        for d in dormant {
            let o = &d.object;
            if !scope.keeps(VictimObject::Dormant(o.index), d.position) {
                continue;
            }
            out.push(ScanObject {
                object: VictimObject::Dormant(o.index),
                index: o.index,
                identifier: o.identifier,
                kind: o.kind,
                position: d.position,
                flags: o.flags | if o.no_shape { 0x200 } else { 0 },
                undamaged: undamaged(d.definition),
                link: d.cell_link,
            });
        }
        let markers = if of_kind(|o| matches!(o, VictimObject::Marker(_))) {
            &w.projectiles[..]
        } else {
            &[]
        };
        for p in markers.iter().filter(|p| p.object.kind == 4) {
            let o = &p.object;
            if !scope.keeps(
                VictimObject::Marker(o.index),
                [p.position.0, p.position.1, 0],
            ) {
                continue;
            }
            out.push(ScanObject {
                object: VictimObject::Marker(o.index),
                index: o.index,
                identifier: o.identifier,
                kind: 4,
                position: [p.position.0, p.position.1, o.z],
                flags: o.flags | if o.no_shape { 0x200 } else { 0 },
                undamaged: undamaged(p.definition),
                link: p.cell_link,
            });
        }
    }

    pub(super) fn in_scan(
        o: &ScanObject,
        damage: &DamageDefinition,
        mask: u32,
        owner: u32,
    ) -> bool {
        if o.flags & 0x10_0000 != 0 && damage.damage_type == 9 {
            return false;
        }
        if o.flags & 0x8200 != 0 || mask & (1 << o.kind) == 0 {
            return false;
        }
        !(damage.flags & 0x2000 != 0 && o.object == VictimObject::Unit(owner))
    }

    pub(super) fn mesh_cells(&self) -> (i32, i32) {
        self.engine.mesh_cells
    }

    pub(crate) fn cause_area_damage(
        &mut self,
        tick: u32,
        definition: FourCC,
        damage: DamageDefinition,
        owner: u32,
        point: [i32; 3],
    ) -> Result<Option<Option<FourCC>>, Unmodelled> {
        let info = self.combat.flight.detonating.take();
        let source = info.and_then(|n| n.source);
        let mut r = i32::from(damage.radius_lower_bound as u16);
        if damage.radius_delta > 0 {
            self.engine_sites.add(draw_site::AREA_DAMAGE_RADIUS, 1);
            crate::engine_rng::log_draw(draw_site::AREA_DAMAGE_RADIUS, self.rng.state);
            r += ((u32::from(self.rng.next_u16()) * damage.radius_delta as u32) >> 16) as i32;
        }
        let r = i32::from(r as i16);
        let radius = r.clamp(0, 0x1000);
        let mask = if damage.damage_type == 10 { 4 } else { 0x5e };
        let ((x0, x1), (y0, y1)) = scan_cells(point, r, self.mesh_cells());
        let mut started = None;
        if x1 <= x0 {
            return Ok(None);
        }
        self.combat.flight.area_scans += 1;
        let mut objects = AreaObjects::new((x0, x1), (y0, y1));
        let scan = AreaScanCtx {
            definition,
            damage: &damage,
            owner,
            point,
            info,
            radius,
            mask,
        };
        let r = (|| {
            for y in y0..=y1 {
                for x in x0..x1 {
                    self.area_scan_cell(tick, (x, y), source, &scan, &mut started, &mut objects)?;
                }
            }
            Ok(started)
        })();
        self.combat.flight.area_scans -= 1;
        if self.combat.flight.area_scans == 0 {
            self.combat.flight.relinked.clear();
        }
        r
    }

    pub(super) fn area_scan_cell(
        &mut self,
        tick: u32,
        (x, y): (i32, i32),
        source: Option<crate::explosions::ExplosionSource>,
        scan: &AreaScanCtx<'_>,
        started: &mut Option<Option<FourCC>>,
        objects: &mut AreaObjects,
    ) -> Result<(), Unmodelled> {
        let AreaScanCtx {
            definition,
            damage,
            owner,
            point,
            info,
            radius,
            mask,
        } = *scan;
        let damage = *damage;
        let read = |sim: &Self, objects: &mut AreaObjects, below: u64| -> Vec<ScanObject> {
            let slice = objects.cell(sim, source, x, y);
            let cell: Vec<ScanObject> = if below == u64::MAX {
                slice.to_vec()
            } else {
                slice.iter().filter(|o| o.link < below).copied().collect()
            };
            #[cfg(feature = "identity-checks")]
            {
                let mut expected: Vec<ScanObject> = sim
                    .scan_objects(source, ScanScope::Cell(x, y))
                    .into_iter()
                    .filter(|o| {
                        o.position[0] >> 9 == x && o.position[1] >> 9 == y && o.link < below
                    })
                    .collect();
                expected.sort_by_key(|o| std::cmp::Reverse(o.link));
                assert_eq!(cell, expected);
            }
            cell
        };
        let first_slice = objects.cell(self, source, x, y);
        if first_slice.is_empty() {
            return Ok(());
        }
        let mut cell = read(self, objects, u64::MAX);
        let mut at = 0;
        while at < cell.len() {
            let o = cell[at];
            at += 1;
            let now = self
                .scan_objects(source, ScanScope::One(o.object))
                .into_iter()
                .find(|n| n.object == o.object);
            let Some(o) = now else {
                continue;
            };
            if !Self::in_scan(&o, &damage, mask, owner) {
                continue;
            }
            let d = distance3d(point, o.position);
            if d >= radius {
                continue;
            }
            if let VictimObject::Unit(id) = o.object
                && self.units.get(&id).is_some_and(|u| !u.is_alive())
            {
                return Err(Unmodelled::new(
                    draw_site::DAMAGE_AMOUNT,
                    format!("area damage on monster {id} while it is being killed"),
                ));
            }
            let hit = ObjectHit {
                definition,
                damage,
                owner,
                point,
                info,
                scale: area_scale(d, radius),
                site: draw_site::DAMAGE_AMOUNT,
            };
            objects.invalidate();
            if let Some(g) = self.object_hit(tick, o.object, &hit)? {
                *started = Some(g);
            }
            let relinked = &mut self.combat.flight.relinked;
            if let Some(k) = relinked.iter().rposition(|(i, _)| *i == o.index) {
                let (_, link) = relinked.remove(k);
                cell = read(self, objects, link);
                at = 0;
            }
        }
        Ok(())
    }

    pub(crate) fn cause_delayed_explosion(
        &mut self,
        tick: u32,
        definition: FourCC,
        damage: DamageDefinition,
        owner: u32,
        point: [i32; 3],
    ) -> Result<usize, Unmodelled> {
        if self.combat.explosions.len() >= 0x40
            && let Some(k) =
                eviction_choice(self.combat.explosions.iter().map(|e| (e.reach, e.radius)))
        {
            self.combat.explosions.remove(k);
        }
        let slot = (0..0x40i16)
            .find(|s| self.combat.explosions.iter().all(|e| e.slot != *s))
            .unwrap_or(0);
        let mut r = i32::from(damage.radius_lower_bound as u16);
        if damage.radius_delta > 0 {
            self.engine_sites
                .add(draw_site::DELAYED_EXPLOSION_RADIUS, 1);
            crate::engine_rng::log_draw(draw_site::DELAYED_EXPLOSION_RADIUS, self.rng.state);
            r += ((u32::from(self.rng.next_u16()) * damage.radius_delta as u32) >> 16) as i32;
        }
        let r = i32::from(r as i16);
        let radius = r.clamp(0, 0x1000) as i16;
        let info = self.combat.flight.detonating.take();
        let source = info.and_then(|n| n.source);
        let ((x0, x1), (y0, y1)) = scan_cells(point, r, self.mesh_cells());
        let at = self
            .combat
            .explosions
            .iter()
            .position(|e| e.slot > slot)
            .unwrap_or(self.combat.explosions.len());
        let mut record = Explosion {
            definition,
            damage,
            reach: 0,
            radius,
            victims: Vec::new(),
            owner,
            point,
            created: tick,
            info,
            slot,
            updating: false,
        };
        if x1 <= x0 {
            record.radius = 0;
            record.damage.word_0c = 0;
            self.combat.explosions.insert(at, record);
            return Ok(0);
        }
        let mut objects: Vec<ScanObject> = self.scan_objects(
            source,
            ScanScope::Cells {
                x: (x0, x1),
                y: (y0, y1),
            },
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
            if o.undamaged || !Self::in_scan(o, &damage, 0x5e, owner) {
                continue;
            }
            let d = distance3d(point, o.position);
            if d < i32::from(radius) {
                push_victim(
                    &mut record.victims,
                    &mut next,
                    Victim {
                        object: o.object,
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
        self.combat.explosions.insert(at, record);
        Ok(n)
    }

    pub(super) fn victim_now(&self, v: &Victim) -> Option<VictimObject> {
        let fast = self.victim_now_fast(v);
        #[cfg(feature = "identity-checks")]
        assert_eq!(fast, self.victim_now_scan(v));
        fast
    }

    pub(super) fn victim_now_fast(&self, v: &Victim) -> Option<VictimObject> {
        let w = &self.engine;
        let same = |o: &crate::engine_rng::EngineObject| {
            o.index == v.index && o.identifier == v.identifier
        };
        let in_use = |o: &crate::engine_rng::EngineObject, object| {
            (same(o) && !o.no_shape).then_some(object)
        };
        match v.object {
            VictimObject::Scenery(i) => {
                if let Some(sc) = w.scenery.get(i)
                    && !sc.deleted
                    && same(&sc.object)
                    && !sc.object.no_shape
                {
                    return Some(VictimObject::Scenery(i));
                }
            }
            VictimObject::Unit(unit) => {
                if let Some(u) = self.units.get(&unit)
                    && let Some(idx) = u.engine.as_ref().and_then(|mv| mv.monster_index)
                    && let Some(m) = w.monsters.get(idx)
                    && m.identifier != 0
                    && same(&m.object)
                    && m.unit_key() == Some(unit)
                {
                    return in_use(&m.object, VictimObject::Unit(unit));
                }
            }
            _ => {}
        }
        self.victim_now_scan(v)
    }

    pub(super) fn victim_now_scan(&self, v: &Victim) -> Option<VictimObject> {
        let w = &self.engine;
        let same = |o: &crate::engine_rng::EngineObject| {
            o.index == v.index && o.identifier == v.identifier
        };
        let in_use = |o: &crate::engine_rng::EngineObject, object| {
            (same(o) && !o.no_shape).then_some(object)
        };
        if let Some(m) = w
            .monsters
            .iter()
            .find(|m| m.identifier != 0 && same(&m.object))
        {
            let unit = m.unit_key()?;
            return if self.units.contains_key(&unit) {
                in_use(&m.object, VictimObject::Unit(unit))
            } else {
                None
            };
        }
        let flight = &self.combat.flight;
        let sc_index = w.scenery_index.of(&w.scenery);
        sc_index
            .of_object(v.index)
            .filter(|&i| !w.scenery[i].deleted)
            .find_map(|i| in_use(&w.scenery[i].object, VictimObject::Scenery(i)))
            .or_else(|| {
                flight
                    .flights
                    .iter()
                    .find_map(|p| in_use(p.shape.as_ref()?, VictimObject::Flight(p.id)))
            })
            .or_else(|| {
                flight
                    .dormant
                    .iter()
                    .find_map(|d| in_use(&d.object, VictimObject::Dormant(d.object.index)))
            })
            .or_else(|| {
                w.projectiles
                    .iter()
                    .find_map(|p| in_use(&p.object, VictimObject::Marker(p.object.index)))
            })
    }

    pub(crate) fn update_explosions(&mut self, tick: u32) {
        if self.combat.explosions.is_empty() {
            return;
        }
        let mut last = -1i16;
        while let Some(k) = self.combat.explosions.iter().position(|e| e.slot > last) {
            last = self.combat.explosions[k].slot;
            let speed = self.combat.explosions[k].damage.word_0c;
            let e = &mut self.combat.explosions[k];
            e.reach = e.reach.wrapping_add(speed);
            e.updating = true;
            let mut v = 0;
            let mut evicted = false;
            loop {
                let Some(e) = self
                    .combat
                    .explosions
                    .iter()
                    .find(|e| e.slot == last && e.updating)
                else {
                    evicted = true;
                    break;
                };
                let Some(&victim) = e.victims.get(v) else {
                    break;
                };
                if victim.distance >= e.reach {
                    v += 1;
                    continue;
                }
                let hit = ObjectHit {
                    definition: e.definition,
                    damage: e.damage,
                    owner: e.owner,
                    point: e.point,
                    info: e.info,
                    scale: explosion_scale(victim.distance, e.radius),
                    site: draw_site::EXPLOSION_DAMAGE,
                };
                if let Some(object) = self.victim_now(&victim)
                    && let Err(e) = self.object_hit(tick, object, &hit)
                {
                    self.engine_stop.get_or_insert(e);
                }
                if let Some(e) = self
                    .combat
                    .explosions
                    .iter_mut()
                    .find(|e| e.slot == last && e.updating)
                {
                    e.victims[v].distance = 0x7fff;
                }
                v += 1;
            }
            if evicted {
                continue;
            }
            if let Some(k) = self
                .combat
                .explosions
                .iter()
                .position(|e| e.slot == last && e.updating)
            {
                let e = &mut self.combat.explosions[k];
                e.updating = false;
                if e.radius <= e.reach {
                    self.combat.explosions.remove(k);
                }
            }
        }
    }
}
