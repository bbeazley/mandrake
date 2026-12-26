use super::*;

impl Simulation {
    pub fn attach_projectile_flight(&mut self, mesh: &MeshTag) {
        let mut terrain = FlightTerrain::from_mesh(mesh);
        {
            let w = &self.engine;
            terrain = terrain
                .with_media(w.media.clone())
                .with_models(crate::models::ModelGrid::new(&w.cells, &w.models))
                .with_cell_flags(&w.cells.flags)
                .with_heights(&w.heights)
                .with_ceiling(w.flight_ceiling());
        }
        self.combat.flight.scenery = self.scenery_cylinders(mesh);
        self.combat.flight.terrain = Some(terrain);
    }

    pub(crate) fn scenery_cylinders(&self, mesh: &MeshTag) -> Vec<CollisionObject> {
        let world = &self.engine;
        let mut scenery: Vec<(u64, CollisionObject)> = Vec::new();
        for sc in &world.scenery {
            let o = &sc.object;
            if sc.deleted || o.no_shape || o.sequence == 0xff || o.flags & 0x400 == 0 {
                continue;
            }
            let Some(h) = world
                .collections
                .get(&o.collection)
                .and_then(|h| mandrake_tag::get_sequence(h, i32::from(o.sequence)))
            else {
                continue;
            };
            let Some(m) = mesh.markers.get(sc.marker) else {
                continue;
            };
            let (radius, bottom, top) = CollisionObject::scaled(h.world_bounds, o.scale);
            scenery.push((
                sc.cell_link,
                CollisionObject {
                    object: o.index,
                    unit: None,
                    monster_index: None,
                    kind: kind::SCENERY,
                    x: m.x,
                    y: m.y,
                    z: m.z,
                    radius,
                    bottom,
                    top,
                    flag_2000: o.flags & 0x2000 != 0,
                },
            ));
        }
        scenery.sort_by_key(|&(link, _)| std::cmp::Reverse(link));
        scenery.into_iter().map(|(_, c)| c).collect()
    }

    pub(crate) fn scenery_damage_table(
        &self,
        mesh: &MeshTag,
        tags: &dyn crate::engine_rng::TagSource,
    ) -> std::collections::BTreeMap<i32, crate::explosions::SceneryDamage> {
        let mut out = std::collections::BTreeMap::new();
        let world = &self.engine;
        for sc in &world.scenery {
            let palette = mesh.markers.get(sc.marker).and_then(|m| {
                let n = usize::try_from(m.palette_index).ok()?;
                mesh.palettes
                    .iter()
                    .filter(|p| p.marker_type == m.marker_type)
                    .nth(n)
            });
            let Some(scen) = palette.and_then(|p| tags.tag(*b"scen", p.tag_id)) else {
                continue;
            };
            let Some(tag) = scen.get(8..12).and_then(|w| <[u8; 4]>::try_from(w).ok()) else {
                continue;
            };
            let Some(obje) = tags.tag(*b"obje", FourCC::new(tag)) else {
                continue;
            };
            if let Some(d) = crate::explosions::SceneryDamage::from_tags(&scen, &obje) {
                out.insert(sc.object.index, d);
            }
        }
        out
    }

    pub fn attach_projectile_terrain(&mut self, terrain: FlightTerrain) {
        self.combat.flight.terrain = Some(terrain);
    }

    pub fn scenery_collision_objects(&self) -> Vec<CollisionObject> {
        self.combat.flight.scenery.clone()
    }

    pub fn unit_collision_object(
        &self,
        id: u32,
        object: i32,
        pos: [i32; 3],
    ) -> Option<CollisionObject> {
        let (radius, bottom, top) = self.unit_cylinder(id)?;
        Some(CollisionObject {
            object,
            unit: Some(id),
            monster_index: self
                .engine
                .monster_index_by_identifier(id as u16)
                .map(|i| i as i16),
            kind: kind::MONSTER,
            x: pos[0],
            y: pos[1],
            z: pos[2],
            radius,
            bottom,
            top,
            flag_2000: false,
        })
    }

    pub(crate) fn unit_cylinder(&self, id: u32) -> Option<(i16, i16, i16)> {
        if let Some(i) = u16::try_from(id)
            .ok()
            .and_then(|ident| self.engine.monster_index_by_identifier(ident))
            && let Some(m) = self.engine.monsters.get(i)
            && let Some(headers) = self.engine.collections.get(&m.object.collection)
            && let Some(bounds) = m.object.bounds(headers)
        {
            return Some(bounds);
        }
        let u = self.units.get(&id)?;
        let bounds: SequenceWorldBounds =
            *self.combat.definitions.monster_bounds.get(&u.archetype)?;
        let scale = u.engine_object.map_or(0x100, |o| i32::from(o.scale));
        Some(CollisionObject::scaled(bounds, scale))
    }

    pub fn collision_objects(&self) -> Vec<CollisionObject> {
        let mut list = CollisionList::default();
        self.refresh_collision_objects(&mut list);
        list.sorted
    }

    pub(crate) fn refresh_collision_objects(&self, list: &mut CollisionList) {
        self.refresh_collision_objects_with(list, true);
    }

    pub(super) fn refresh_collision_objects_with(
        &self,
        list: &mut CollisionList,
        scan_solid_flights: bool,
    ) {
        #[cfg(test)]
        {
            list.refresh_calls += 1;
            if list.force_refresh_each_record {
                let mut fresh = CollisionList::default();
                self.refresh_collision_objects_with(&mut fresh, scan_solid_flights);
                list.sorted = fresh.sorted;
                list.cells.reset();
                list.valid = true;
                return;
            }
        }
        let scenery = &self.combat.flight.scenery;
        let mut scenery_same = list.scenery_sorted_valid && *scenery == list.cached_scenery;
        if !scenery_same {
            list.cached_scenery.clear();
            list.cached_scenery.extend_from_slice(scenery);
            list.cached_scenery_objects.rebuild(scenery);
        }
        let mut ids = std::mem::take(&mut list.ids);
        list.tables.living_units(
            self.units
                .iter()
                .filter(|(_, u)| u.is_alive())
                .map(|(id, u)| {
                    let xy = match u.engine.as_ref() {
                        Some(m) => (m.x, m.y),
                        None => self.world_to_command_point(u.position),
                    };
                    (*id, xy)
                }),
            &mut ids,
        );
        let mut shadowed = false;
        {
            let w = &self.engine;
            list.tables.begin();
            list.tables.scenery_links(w);
            list.tables
                .index_monsters(&w.monsters, &list.cached_scenery_objects, &mut shadowed);
            for r in w.solid_copies() {
                list.tables.set_link_checked(
                    r.object.index,
                    r.cell_link,
                    &list.cached_scenery_objects,
                    &mut shadowed,
                );
            }
        }
        let mut dyn_out = std::mem::take(&mut list.spare);
        dyn_out.clear();
        {
            let tables = &list.tables;
            let mut last_collection: Option<(FourCC, Option<&Vec<SequenceHeader>>)> = None;
            dyn_out.extend(ids.iter().filter_map(|&(id, (x, y))| {
                let slot = tables.monster_slot(id);
                let engine = slot.map(|i| (&self.engine, &self.engine.monsters[i]));
                if engine.is_some_and(|(_, m)| m.object.no_shape || m.object.flags & 0x400 == 0) {
                    return None;
                }
                let engine_cylinder = engine.and_then(|(w, m)| {
                    let c = m.object.collection;
                    let headers = match last_collection {
                        Some((k, h)) if k == c => h,
                        _ => {
                            let h = w.collections.get(&c);
                            last_collection = Some((c, h));
                            h
                        }
                    }?;
                    m.object.bounds(headers).map(|c| (c, m.object.z))
                });
                let ((radius, bottom, top), z) = match engine_cylinder {
                    Some(c) => c,
                    None => (self.unit_cylinder(id)?, self.ground(x, y)),
                };
                let object = engine.map_or(id as i32, |(_, m)| m.object.index);
                let flag_2000 = engine.is_some_and(|(_, m)| m.object.flags & 0x2000 != 0);
                Some(CollisionObject {
                    object,
                    unit: Some(id),
                    monster_index: slot.map(|i| i as i16),
                    kind: kind::MONSTER,
                    x,
                    y,
                    z,
                    radius,
                    bottom,
                    top,
                    flag_2000,
                })
            }));
        }
        list.ids = ids;
        let mut dyn_keys = std::mem::take(&mut list.spare_keys);
        dyn_keys.clear();
        {
            let w = &self.engine;
            dyn_out.extend(w.solid_copies().filter_map(|r| {
                let o = &r.object;
                let (radius, bottom, top) = o.bounds(w.collections.get(&o.collection)?)?;
                Some(CollisionObject {
                    object: o.index,
                    unit: None,
                    monster_index: None,
                    kind: o.kind,
                    x: r.position.0,
                    y: r.position.1,
                    z: o.z,
                    radius,
                    bottom,
                    top,
                    flag_2000: o.flags & 0x2000 != 0,
                })
            }));
            let solid =
                |o: &crate::engine_rng::EngineObject| !o.no_shape && o.flags & 0x600 == 0x400;
            if scan_solid_flights {
                for p in self.combat.flight.flights.iter() {
                    let Some(o) = p.shape.as_ref().filter(|o| solid(o)) else {
                        continue;
                    };
                    let Some((radius, bottom, top)) =
                        w.collections.get(&o.collection).and_then(|h| o.bounds(h))
                    else {
                        continue;
                    };
                    list.tables.set_link_checked(
                        o.index,
                        p.cell_link,
                        &list.cached_scenery_objects,
                        &mut shadowed,
                    );
                    dyn_out.push(CollisionObject {
                        object: o.index,
                        unit: None,
                        monster_index: None,
                        kind: kind::PROJECTILE,
                        x: p.object.x,
                        y: p.object.y,
                        z: p.object.z,
                        radius,
                        bottom,
                        top,
                        flag_2000: o.flags & 0x2000 != 0,
                    });
                }
                for d in self
                    .combat
                    .flight
                    .dormant
                    .iter()
                    .filter(|d| solid(&d.object))
                {
                    let o = &d.object;
                    let Some((radius, bottom, top)) =
                        w.collections.get(&o.collection).and_then(|h| o.bounds(h))
                    else {
                        continue;
                    };
                    list.tables.set_link_checked(
                        o.index,
                        d.cell_link,
                        &list.cached_scenery_objects,
                        &mut shadowed,
                    );
                    dyn_out.push(CollisionObject {
                        object: o.index,
                        unit: None,
                        monster_index: None,
                        kind: o.kind,
                        x: d.position[0],
                        y: d.position[1],
                        z: d.position[2],
                        radius,
                        bottom,
                        top,
                        flag_2000: o.flags & 0x2000 != 0,
                    });
                }
            }
            for pr in w.projectiles.iter().filter(|pr| solid(&pr.object)) {
                let o = &pr.object;
                let Some((radius, bottom, top)) =
                    w.collections.get(&o.collection).and_then(|h| o.bounds(h))
                else {
                    continue;
                };
                list.tables.set_link_checked(
                    o.index,
                    pr.cell_link,
                    &list.cached_scenery_objects,
                    &mut shadowed,
                );
                dyn_out.push(CollisionObject {
                    object: o.index,
                    unit: None,
                    monster_index: None,
                    kind: o.kind,
                    x: pr.position.0,
                    y: pr.position.1,
                    z: o.z,
                    radius,
                    bottom,
                    top,
                    flag_2000: o.flags & 0x2000 != 0,
                });
            }
            let tables = &list.tables;
            dyn_keys.extend(dyn_out.iter().map(|o| tables.link(o.object)));
        }
        scenery_same &= list.cached_scenery_gen == list.tables.scenery.generation
            && !shadowed
            && !list.cached_scenery_shadowed;
        if list.valid && scenery_same && dyn_out == list.dyn_unsorted && dyn_keys == list.dyn_keys {
            list.spare = dyn_out;
            list.spare_keys = dyn_keys;
            return;
        }
        if !scenery_same {
            let tables = &list.tables;
            list.cached_scenery_keys.clear();
            list.cached_scenery_keys
                .extend(list.cached_scenery.iter().map(|o| tables.link(o.object)));
            list.scenery_sorted.clear();
            list.scenery_sorted.extend(
                list.cached_scenery_keys
                    .iter()
                    .enumerate()
                    .map(|(i, &k)| (std::cmp::Reverse(k), i as u32)),
            );
            list.scenery_sorted.sort_unstable();
            list.cached_scenery_gen = list.tables.scenery.generation;
            list.cached_scenery_shadowed = shadowed;
            list.scenery_sorted_valid = true;
        }
        #[cfg(feature = "identity-checks")]
        {
            let tables = &list.tables;
            assert!(
                list.cached_scenery_keys
                    .iter()
                    .copied()
                    .eq(list.cached_scenery.iter().map(|o| tables.link(o.object)))
            );
        }
        list.dyn_keyed.clear();
        list.dyn_keyed.extend(
            dyn_keys
                .iter()
                .enumerate()
                .map(|(j, &k)| (std::cmp::Reverse(k), j as u32)),
        );
        list.dyn_keyed.sort_unstable();

        list.sorted.clear();
        list.sorted
            .reserve(list.cached_scenery.len() + dyn_out.len());
        let a = &list.scenery_sorted;
        let b = &list.dyn_keyed;
        let sc = &list.cached_scenery;
        let (mut ia, mut ib) = (0usize, 0usize);
        while ia < a.len() && ib < b.len() {
            if a[ia].0 <= b[ib].0 {
                list.sorted.push(sc[a[ia].1 as usize]);
                ia += 1;
            } else {
                list.sorted.push(dyn_out[b[ib].1 as usize]);
                ib += 1;
            }
        }
        for &(_, i) in &a[ia..] {
            list.sorted.push(sc[i as usize]);
        }
        for &(_, j) in &b[ib..] {
            list.sorted.push(dyn_out[j as usize]);
        }

        list.cells.reset();
        list.spare = std::mem::replace(&mut list.dyn_unsorted, dyn_out);
        list.spare_keys = std::mem::replace(&mut list.dyn_keys, dyn_keys);
        list.valid = true;
    }
}

#[derive(Default)]
pub(super) struct SceneryObjectSet {
    pub(super) bits: Vec<u64>,
    pub(super) other: Vec<i32>,
}

impl SceneryObjectSet {
    pub(super) fn rebuild(&mut self, scenery: &[CollisionObject]) {
        self.bits.fill(0);
        self.other.clear();
        for o in scenery {
            match usize::try_from(o.object)
                .ok()
                .filter(|&i| i < CollisionTables::IDS)
            {
                Some(i) => {
                    let word = i / 64;
                    if word >= self.bits.len() {
                        self.bits.resize(word + 1, 0);
                    }
                    self.bits[word] |= 1u64 << (i % 64);
                }
                None => {
                    self.other.push(o.object);
                }
            }
        }
        self.other.sort_unstable();
        self.other.dedup();
    }

    pub(super) fn contains(&self, index: i32) -> bool {
        match usize::try_from(index)
            .ok()
            .filter(|&i| i < CollisionTables::IDS)
        {
            Some(i) => self
                .bits
                .get(i / 64)
                .is_some_and(|&w| (w >> (i % 64)) & 1 != 0),
            None => self.other.binary_search(&index).is_ok(),
        }
    }
}

#[derive(Default)]
pub(crate) struct CollisionList {
    pub(crate) sorted: Vec<CollisionObject>,
    pub(super) cells: crate::projectiles::ObjectCells,
    pub(super) dyn_unsorted: Vec<CollisionObject>,
    pub(super) dyn_keys: Vec<u64>,
    pub(super) spare: Vec<CollisionObject>,
    pub(super) spare_keys: Vec<u64>,
    pub(super) cached_scenery: Vec<CollisionObject>,
    pub(super) cached_scenery_keys: Vec<u64>,
    pub(super) cached_scenery_objects: SceneryObjectSet,
    pub(super) cached_scenery_gen: u64,
    pub(super) cached_scenery_shadowed: bool,
    pub(super) scenery_sorted: Vec<(std::cmp::Reverse<u64>, u32)>,
    pub(super) scenery_sorted_valid: bool,
    pub(super) dyn_keyed: Vec<(std::cmp::Reverse<u64>, u32)>,
    pub(super) at_of: Vec<u32>,
    pub(super) ids: Vec<(u32, (i32, i32))>,
    pub(super) tables: CollisionTables,
    pub(super) valid: bool,
    pub(super) pending: bool,
    #[cfg(test)]
    pub(super) force_refresh_each_record: bool,
    #[cfg(test)]
    pub(super) refresh_calls: u32,
}

#[derive(Default)]
pub(super) struct CollisionTables {
    pub(super) stamp: u32,
    pub(super) slots: Vec<(u32, u32)>,
    pub(super) links: Vec<(u32, u64)>,
    pub(super) other_links: std::collections::HashMap<i32, u64>,
    pub(super) scenery: SceneryLinks,
    pub(super) id_bits: Vec<u64>,
    pub(super) unit_xy: Vec<(i32, i32)>,
}

impl CollisionTables {
    pub(super) const IDS: usize = 1 << 16;

    pub(super) fn living_units(
        &mut self,
        living: impl Iterator<Item = (u32, (i32, i32))>,
        ids: &mut Vec<(u32, (i32, i32))>,
    ) {
        ids.clear();
        self.id_bits.resize(Self::IDS / 64, 0);
        self.unit_xy.resize(Self::IDS, (0, 0));
        let mut large = false;
        let mut words = 0;
        for (id, xy) in living {
            match self.id_bits.get_mut(id as usize / 64) {
                Some(w) => {
                    *w |= 1 << (id % 64);
                    self.unit_xy[id as usize] = xy;
                    words = words.max(id as usize / 64 + 1);
                }
                None => {
                    large = true;
                    ids.push((id, xy));
                }
            }
        }
        let first_large = ids.len();
        for (k, w) in self.id_bits[..words].iter_mut().enumerate() {
            let mut bits = std::mem::take(w);
            while bits != 0 {
                let id = k as u32 * 64 + bits.trailing_zeros();
                ids.push((id, self.unit_xy[id as usize]));
                bits &= bits - 1;
            }
        }
        if large {
            ids.rotate_left(first_large);
            ids.sort_unstable_by_key(|e| e.0);
        }
    }

    pub(super) fn begin(&mut self) {
        self.stamp = self.stamp.wrapping_add(1);
        if self.stamp == 0 {
            self.slots.clear();
            self.links.clear();
            self.stamp = 1;
        }
        self.other_links.clear();
    }

    pub(super) fn index_monsters(
        &mut self,
        monsters: &[crate::engine_rng::EngineMonster],
        scenery_objects: &SceneryObjectSet,
        shadowed: &mut bool,
    ) {
        self.slots.resize(Self::IDS, (0, 0));
        for (i, m) in monsters.iter().enumerate() {
            if let Some(key) = m.unit_key() {
                let e = &mut self.slots[key as usize];
                if e.0 != self.stamp {
                    *e = (self.stamp, i as u32);
                }
                self.set_link_checked(m.object.index, m.cell_link, scenery_objects, shadowed);
            }
        }
    }

    pub(super) fn monster_slot(&self, id: u32) -> Option<usize> {
        self.slots
            .get(id as usize)
            .filter(|e| e.0 == self.stamp)
            .map(|e| e.1 as usize)
    }

    pub(super) fn set_link_checked(
        &mut self,
        index: i32,
        link: u64,
        scenery_objects: &SceneryObjectSet,
        shadowed: &mut bool,
    ) {
        if !*shadowed && scenery_objects.contains(index) {
            *shadowed = true;
        }
        self.set_link(index, link);
    }

    pub(super) fn set_link(&mut self, index: i32, link: u64) {
        match usize::try_from(index).ok().filter(|&i| i < Self::IDS) {
            Some(i) => {
                if i >= self.links.len() {
                    self.links.resize((i + 1).next_power_of_two(), (0, 0));
                }
                self.links[i] = (self.stamp, link);
            }
            None => {
                self.other_links.insert(index, link);
            }
        }
    }

    pub(super) fn scenery_links(&mut self, world: &crate::engine_rng::EngineWorld) {
        let scenery = &world.scenery;
        let same = match self.scenery.made_for.as_ref() {
            Some(cached) => {
                let cells = world.scenery_index.of(scenery);
                std::ptr::eq(std::sync::Arc::as_ptr(cached), &*cells)
            }
            None => false,
        };
        if !same {
            let next_gen = self.scenery.generation.wrapping_add(1).max(1);
            let cells = world.scenery_index.arc(scenery);
            self.scenery = SceneryLinks::new(scenery);
            self.scenery.made_for = Some(cells);
            self.scenery.generation = next_gen;
        }
        #[cfg(feature = "identity-checks")]
        {
            let fresh = SceneryLinks::new(scenery);
            assert!(fresh.links == self.scenery.links && fresh.others == self.scenery.others);
        }
    }

    pub(super) fn link(&self, index: i32) -> u64 {
        match usize::try_from(index).ok().filter(|&i| i < Self::IDS) {
            Some(i) => match self.links.get(i).filter(|e| e.0 == self.stamp) {
                Some(e) => e.1,
                None => self.scenery.links.get(i).copied().unwrap_or(0),
            },
            None => self
                .other_links
                .get(&index)
                .or_else(|| self.scenery.others.get(&index))
                .copied()
                .unwrap_or(0),
        }
    }
}

#[derive(Default)]
pub(super) struct SceneryLinks {
    pub(super) made_for: Option<std::sync::Arc<crate::engine_rng::SceneryCells>>,
    pub(super) generation: u64,
    pub(super) links: Vec<u64>,
    pub(super) others: std::collections::HashMap<i32, u64>,
}

impl SceneryLinks {
    pub(super) fn new(scenery: &[crate::engine_rng::EngineScenery]) -> Self {
        let mut out = Self::default();
        for s in scenery {
            match usize::try_from(s.object.index)
                .ok()
                .filter(|&i| i < CollisionTables::IDS)
            {
                Some(i) => {
                    if i >= out.links.len() {
                        out.links.resize(i + 1, 0);
                    }
                    out.links[i] = s.cell_link;
                }
                None => {
                    out.others.insert(s.object.index, s.cell_link);
                }
            }
        }
        out
    }
}
