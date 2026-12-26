use super::*;

#[derive(Clone, Default)]
pub struct ObjectHistoryMap {
    pub(super) at: Vec<u32>,
    pub(super) entries: Vec<(i32, ObjectHistory)>,
    pub(super) order: Vec<(i32, u32)>,
    pub(super) first_monster: crate::entities::UnitIdMap<usize>,
}

impl ObjectHistoryMap {
    const DENSE: usize = 1 << 16;

    pub(super) fn dense(index: i32) -> Option<usize> {
        usize::try_from(index).ok().filter(|&i| i < Self::DENSE)
    }

    pub(super) fn position(&self, index: i32) -> Option<usize> {
        match Self::dense(index) {
            Some(i) => match self.at.get(i) {
                None | Some(0) => None,
                Some(&k) => Some(k as usize - 1),
            },
            None => self.entries.iter().position(|e| e.0 == index),
        }
    }

    pub fn get(&self, index: &i32) -> Option<&ObjectHistory> {
        self.position(*index).map(|k| &self.entries[k].1)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn remove(&mut self, index: &i32) -> Option<ObjectHistory> {
        let k = self.position(*index)?;
        if let Some(i) = Self::dense(*index) {
            self.at[i] = 0;
        }
        let gone = self.entries.swap_remove(k);
        if let Some(moved) = self.entries.get(k)
            && let Some(i) = Self::dense(moved.0)
        {
            self.at[i] = k as u32 + 1;
        }
        Some(gone.1)
    }

    pub fn clear(&mut self) {
        for e in &self.entries {
            if let Some(i) = Self::dense(e.0) {
                self.at[i] = 0;
            }
        }
        self.entries.clear();
    }

    pub(super) fn put(&mut self, index: i32, replace: bool, h: ObjectHistory) {
        let found = match Self::dense(index) {
            Some(i) => {
                if i >= self.at.len() {
                    self.at.resize((i + 1).next_power_of_two(), 0);
                }
                match self.at[i] {
                    0 => {
                        self.at[i] = self.entries.len() as u32 + 1;
                        None
                    }
                    k => Some(k as usize - 1),
                }
            }
            None => self.entries.iter().position(|e| e.0 == index),
        };
        match found {
            Some(k) if replace => self.entries[k].1 = h,
            Some(_) => {}
            None => self.entries.push((index, h)),
        }
    }

    pub(super) fn sorted(&self) -> Vec<(i32, &ObjectHistory)> {
        let mut v: Vec<(i32, &ObjectHistory)> = self.entries.iter().map(|e| (e.0, &e.1)).collect();
        v.sort_unstable_by_key(|e| e.0);
        v
    }
}

impl std::fmt::Debug for ObjectHistoryMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map().entries(self.sorted()).finish()
    }
}

impl PartialEq for ObjectHistoryMap {
    fn eq(&self, other: &Self) -> bool {
        self.sorted() == other.sorted()
    }
}

impl ObjectHistory {
    pub(super) fn of_object(
        o: &crate::engine_rng::EngineObject,
        position: [i32; 3],
        velocity: [i16; 3],
        facing: u16,
        elevation: u16,
    ) -> Self {
        Self {
            position,
            velocity,
            facing,
            elevation,
            scale: o.scale,
            collection: o.collection,
            sequence: o.sequence,
            permutation: o.permutation,
            shading_slot: o.shading_slot,
            core: o.core,
            colour_row: o.colour_row,
            frame: o.frame,
            view: o.view,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectHistory {
    pub position: [i32; 3],
    pub velocity: [i16; 3],
    pub facing: u16,
    pub elevation: u16,
    pub scale: i32,
    pub collection: FourCC,
    pub sequence: u8,
    pub permutation: i16,
    pub shading_slot: u8,
    pub core: Option<FourCC>,
    pub colour_row: Option<(FourCC, i16)>,
    pub frame: i8,
    pub view: u8,
}

impl Simulation {
    pub fn projectiles_in_flight(&self) -> Vec<ProjectileView> {
        let mut v: Vec<ProjectileView> = self
            .combat
            .flight
            .flights
            .iter()
            .map(|p| self.record_view(p))
            .collect();
        v.sort_by_key(|p| p.record);
        v
    }

    pub fn projectile_views(&self) -> Vec<ProjectileView> {
        let mut out = self.projectiles_in_flight();
        out.extend(
            self.combat
                .flight
                .dormant
                .iter()
                .map(|d| self.dormant_view(d)),
        );
        out
    }

    pub(super) fn dormant_view(&self, d: &DormantObject) -> ProjectileView {
        let mut v = self.object_view(
            crate::views::ObjectKind::Dormant,
            &d.object,
            d.position,
            [0; 3],
            (d.facing, 0),
        );
        v.definition = d.definition;
        v
    }

    pub(super) fn fade_copy_view(&self, r: &crate::engine_rng::FadeRecord) -> ProjectileView {
        let o = &r.object;
        let mut v = self.object_view(
            crate::views::ObjectKind::Copy,
            o,
            [r.position.0, r.position.1, o.z],
            [0; 3],
            (r.facing, 0),
        );
        v.record = r.index;
        v
    }

    pub fn drawn_projectile_views(&self) -> Vec<ProjectileView> {
        self.projectile_views()
            .into_iter()
            .map(|mut v| {
                if let Some(h) = self.engine.object_history.get(&v.object) {
                    v.world = h.position;
                    v.position = self.world_units_to_sim(h.position);
                    v.velocity = h.velocity;
                    v.facing = h.facing;
                    v.elevation = h.elevation;
                    v.scale = h.scale;
                    v.collection = h.collection;
                    v.sequence = h.sequence;
                    v.permutation = h.permutation;
                    v.shading_slot = h.shading_slot;
                    v.core = h.core;
                    v.colour_row = h.colour_row;
                    v.frame = h.frame;
                    v.view = h.view;
                    let (heading, pitch) = velocity_angles(h.velocity, v.facing);
                    v.heading = heading;
                    v.pitch = pitch;
                }
                v
            })
            .collect()
    }

    pub fn fade_copy_views(&self) -> Vec<ProjectileView> {
        let w = &self.engine;
        let mut v: Vec<ProjectileView> = w
            .fade_records
            .iter()
            .filter(|r| r.host == crate::engine_rng::FadeRecord::NO_HOST)
            .map(|r| self.fade_copy_view(r))
            .collect();
        v.sort_by_key(|p| p.record);
        v
    }

    pub fn drawn_fade_copy_views(&self) -> Vec<ProjectileView> {
        let history = &self.engine.object_history;
        self.fade_copy_views()
            .into_iter()
            .map(|mut v| {
                if let Some(h) = history.get(&v.object) {
                    v.collection = h.collection;
                    v.sequence = h.sequence;
                    v.permutation = h.permutation;
                    v.shading_slot = h.shading_slot;
                    v.core = h.core;
                    v.colour_row = h.colour_row;
                    v.frame = h.frame;
                    v.view = h.view;
                }
                v
            })
            .collect()
    }

    pub(crate) fn record_object_history(&mut self) {
        let mut h = std::mem::take(&mut self.engine.object_history);
        h.clear();
        let mut order = std::mem::take(&mut h.order);
        let flight = &self.combat.flight;
        order.clear();
        order.extend(
            flight
                .flights
                .iter()
                .enumerate()
                .map(|(k, p)| (p.index, k as u32)),
        );
        order.sort_unstable();
        for &(_, k) in &order {
            let p = &flight.flights[k as usize];
            if let Some(shape) = p.shape.as_ref()
                && !shape.no_shape
                && shape.index >= 0
            {
                let o = &p.object;
                h.put(
                    shape.index,
                    true,
                    ObjectHistory::of_object(
                        shape,
                        [o.x, o.y, o.z],
                        [o.vx, o.vy, o.vz],
                        p.facing,
                        p.elevation,
                    ),
                );
            }
        }
        for d in &flight.dormant {
            let o = &d.object;
            if !o.no_shape && o.index >= 0 {
                h.put(
                    o.index,
                    true,
                    ObjectHistory::of_object(o, d.position, [0; 3], d.facing, 0),
                );
            }
        }
        {
            let w = &self.engine;
            order.clear();
            order.extend(
                w.fade_records
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.host == crate::engine_rng::FadeRecord::NO_HOST)
                    .map(|(k, r)| (r.index, k as u32)),
            );
            order.sort_unstable();
            for &(_, k) in &order {
                let r = &w.fade_records[k as usize];
                let o = &r.object;
                if !o.no_shape && o.index >= 0 {
                    h.put(
                        o.index,
                        true,
                        ObjectHistory::of_object(
                            o,
                            [r.position.0, r.position.1, o.z],
                            [0; 3],
                            r.facing,
                            0,
                        ),
                    );
                }
            }
        }
        h.order = order;
        let mut first = std::mem::take(&mut h.first_monster);
        {
            let w = &self.engine;
            first.clear();
            for (i, m) in w.monsters.iter().enumerate() {
                if let Some(key) = m.unit_key() {
                    first.entry(key).or_insert(i);
                }
            }
            for m in &w.monsters {
                let Some(id) = m.unit_key() else {
                    continue;
                };
                if m.object.no_shape {
                    continue;
                }
                let Some(u) = self.units.get(&id) else {
                    continue;
                };
                let (x, y, velocity, facing) = match u.engine.as_ref() {
                    Some(mv) => (mv.x, mv.y, mv.velocity, mv.facing),
                    None => {
                        let (cx, cy) = self.world_to_command_point(u.position);
                        (cx, cy, [0; 3], 0)
                    }
                };
                let fo = &w.monsters[first[&id]].object;
                h.put(
                    fo.index,
                    false,
                    ObjectHistory {
                        position: [x, y, fo.z],
                        velocity,
                        facing,
                        elevation: 0,
                        scale: m.object.scale,
                        collection: fo.collection,
                        sequence: fo.sequence,
                        permutation: fo.permutation,
                        shading_slot: fo.shading_slot,
                        core: fo.core,
                        colour_row: w.monster_colour_row(first[&id]),
                        frame: fo.frame,
                        view: fo.view,
                    },
                );
            }
        }
        h.first_monster = first;
        {
            let w = &mut self.engine;
            w.object_history = h;
        }
    }

    pub(super) fn object_view(
        &self,
        kind: crate::views::ObjectKind,
        o: &crate::engine_rng::EngineObject,
        world: [i32; 3],
        velocity: [i16; 3],
        (facing, elevation): (u16, u16),
    ) -> ProjectileView {
        let (heading, pitch) = velocity_angles(velocity, facing);
        ProjectileView {
            kind,
            id: 0,
            record: -1,
            object: o.index,
            definition: FourCC::new([0; 4]),
            owner: 0,
            target: None,
            world,
            position: self.world_units_to_sim(world),
            velocity,
            facing,
            elevation,
            heading,
            pitch,
            launched_tick: 0,
            collection: o.collection,
            sequence: o.sequence,
            frame: o.frame,
            view: o.view,
            scale: o.scale,
            flags: o.flags,
            hidden: o.no_shape,
            mirror_x: o.flags & 0x2_0000 != 0,
            mirror_y: o.flags & 0x4_0000 != 0,
            permutation: o.permutation,
            shading_slot: o.shading_slot,
            core: o.core,
            colour_row: o.colour_row,
            transfer: (o.sub_kind, o.sub_count, o.sub_limit),
        }
    }

    pub(super) fn record_view(&self, p: &FlightProjectile) -> ProjectileView {
        let o = &p.object;
        let empty;
        let shape = match p.shape.as_ref() {
            Some(s) => s,
            None => {
                empty = crate::engine_rng::EngineObject::new(-1, FourCC::new([0xff; 4]));
                &empty
            }
        };
        let mut v = self.object_view(
            crate::views::ObjectKind::Projectile,
            shape,
            [o.x, o.y, o.z],
            [o.vx, o.vy, o.vz],
            (p.facing, p.elevation),
        );
        v.id = p.id;
        v.record = p.index;
        v.definition = p.definition;
        v.owner = p.owner;
        v.target = if p.target_monster != -1 {
            self.engine
                .monsters
                .get(p.target_monster as usize)
                .and_then(|m| m.unit_key())
                .or(p.target)
        } else {
            p.target
        };
        v.launched_tick = p.launched_tick;
        v
    }

    pub fn world_units_to_sim(&self, p: [i32; 3]) -> Vec3Fixed {
        let mut v = self.command_point_to_world(p[0], p[1]);
        v.y = Fixed16::from_raw(p[2].wrapping_mul(65536 / mandrake_rec::WORLD_UNITS_PER_CELL));
        v
    }

    pub fn object_location(&self, index: i32, identifier: i16) -> Option<[i32; 3]> {
        let same =
            |o: &crate::engine_rng::EngineObject| o.index == index && o.identifier == identifier;
        let flight = &self.combat.flight;
        if let Some(p) = flight
            .flights
            .iter()
            .find(|p| p.shape.as_ref().is_some_and(same))
        {
            return Some([p.object.x, p.object.y, p.object.z]);
        }
        if let Some(d) = flight.dormant.iter().find(|d| same(&d.object)) {
            return Some(d.position);
        }
        let w = &self.engine;
        let at = w.monsters.iter().position(|m| same(&m.object))?;
        let m = &w.monsters[at];
        let (x, y) = match w.movers.get(at).and_then(Option::as_ref) {
            Some(v) => (v.x, v.y),
            None => self.unit_world_xy(m.unit_key()?)?,
        };
        Some([x, y, m.object.z])
    }

    pub fn object_flags(&self, index: i32, identifier: i16) -> Option<u32> {
        let same =
            |o: &crate::engine_rng::EngineObject| o.index == index && o.identifier == identifier;
        let with_shape =
            |o: &crate::engine_rng::EngineObject| o.flags | if o.no_shape { 0x200 } else { 0 };
        let flight = &self.combat.flight;
        if let Some(o) = flight
            .flights
            .iter()
            .filter_map(|p| p.shape.as_ref())
            .find(|o| same(o))
        {
            return Some(with_shape(o));
        }
        if let Some(d) = flight.dormant.iter().find(|d| same(&d.object)) {
            return Some(with_shape(&d.object));
        }
        let w = &self.engine;
        w.monsters
            .iter()
            .find(|m| same(&m.object))
            .map(|m| with_shape(&m.object))
    }

    pub fn mesh_height_at(&self, x: i32, y: i32) -> i32 {
        self.ground(x, y)
    }

    pub(crate) fn unit_world_xy(&self, id: u32) -> Option<(i32, i32)> {
        let u = self.units.get(&id)?;
        Some(match u.engine.as_ref() {
            Some(m) => (m.x, m.y),
            None => self.world_to_command_point(u.position),
        })
    }

    pub(crate) fn ground(&self, x: i32, y: i32) -> i32 {
        self.combat
            .flight
            .terrain
            .as_ref()
            .or(self.combat.flight.ground.as_ref())
            .map_or(0, |t| t.height(x, y))
    }
}
