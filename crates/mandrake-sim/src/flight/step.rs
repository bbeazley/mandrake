use super::*;

impl Simulation {
    pub(super) fn rebound_event(
        &self,
        p: &FlightProjectile,
        sound: Option<FourCC>,
        tick: u32,
    ) -> CombatEvent {
        CombatEvent::ProjectileRebounded {
            tick,
            projectile_id: p.id,
            definition: p.definition,
            sound,
            position: self.world_units_to_sim([p.object.x, p.object.y, p.object.z]),
            world: [p.object.x, p.object.y, p.object.z],
            request_flags: u16::from(p.shape.as_ref().is_none_or(|o| o.flags & 0x80 == 0)),
            object: p.shape.as_ref().map_or(-1, |o| o.index),
            identifier: p.shape.as_ref().map_or(0, |o| o.identifier),
            velocity: [p.object.vx, p.object.vy, p.object.vz],
        }
    }

    pub fn update_projectile_flight(&mut self, tick: u32) {
        let mut terrain = match self.combat.flight.terrain.take() {
            Some(t) => (t, true),
            None => match self.combat.flight.ground.take() {
                Some(g) => (g, false),
                None => return,
            },
        };
        self.take_cells_change(Some(&mut terrain.0));
        let idle = self.combat.flight.flights.is_empty() && (self.engine.fade_records.is_empty());
        let mut list = std::mem::take(&mut self.collision_cache);
        list.pending = !idle;
        let no_headers: std::sync::Arc<[SequenceHeader]> = std::sync::Arc::from([]);
        let mut last = -1;
        let mut at_of = std::mem::take(&mut list.at_of);
        at_of.clear();
        let mut shift = 0usize;
        let solid = |o: &crate::engine_rng::EngineObject| !o.no_shape && o.flags & 0x600 == 0x400;
        let mut any_solid = {
            let f = &self.combat.flight;
            (f.flights.iter()).any(|p| p.shape.as_ref().is_some_and(solid))
                || f.dormant.iter().any(|d| solid(&d.object))
        };
        if !idle && any_solid {
            self.sync_solid_objects();
        }
        loop {
            let flights = &self.combat.flight.flights;
            let adjacent = usize::try_from(last + 1)
                .ok()
                .and_then(|i| at_of.get(i))
                .and_then(|&k| {
                    let k = k as usize;
                    (k.saturating_sub(shift)..=k)
                        .rev()
                        .find(|&k| flights.get(k).is_some_and(|p| p.index == last + 1))
                })
                .map(|k| (k, last + 1));
            let next = adjacent.or_else(|| {
                at_of.clear();
                shift = 0;
                let mut next: Option<(usize, i32)> = None;
                for (k, p) in flights.iter().enumerate() {
                    if let Ok(i) = usize::try_from(p.index) {
                        if i >= at_of.len() {
                            at_of.resize(i + 1, u32::MAX);
                        }
                        debug_assert_eq!(at_of[i], u32::MAX, "two records with index {i}");
                        at_of[i] = k as u32;
                    }
                    if p.index > last && next.is_none_or(|(_, n)| p.index < n) {
                        next = Some((k, p.index));
                    }
                }
                next
            });
            let fade = adjacent
                .is_none()
                .then(|| {
                    self.engine
                        .fade_records
                        .iter()
                        .map(|r| r.index)
                        .filter(|&r| r > last)
                        .min()
                })
                .flatten()
                .filter(|&r| next.is_none_or(|(_, n)| r < n));
            if let Some(r) = fade {
                last = r;
                if self.engine_stop.is_none() {
                    #[cfg(test)]
                    if list.force_refresh_each_record {
                        list.pending = true;
                        self.refresh_collision_objects_with(&mut list, any_solid);
                    }
                    let solid_copies = self.engine.solid_copies().count();
                    match self.update_fade_turn(r, tick) {
                        Ok(changed) => {
                            if !any_solid && changed {
                                let f = &self.combat.flight;
                                any_solid = (f.flights.iter())
                                    .any(|q| q.shape.as_ref().is_some_and(solid))
                                    || f.dormant.iter().any(|d| solid(&d.object));
                            }
                            let solid_now = Some(self.engine.solid_copies().count());
                            if changed || solid_now != Some(solid_copies) {
                                list.pending = true;
                                if any_solid {
                                    self.sync_solid_objects();
                                }
                            }
                        }
                        Err(e) => {
                            self.engine_stop.get_or_insert(e);
                        }
                    }
                }
                continue;
            }
            let Some((at, _)) = next else {
                break;
            };
            let p_ref = &self.combat.flight.flights[at];
            last = p_ref.index;
            let was_solid = p_ref.shape.as_ref().is_some_and(solid);
            any_solid |= was_solid;
            if p_ref.engine && self.engine_stop.is_some() {
                continue;
            }
            if was_solid {
                list.pending = true;
            }
            #[cfg(test)]
            if list.force_refresh_each_record {
                list.pending = true;
            }
            let def_tag = p_ref.definition;
            let has_def =
                flight_definition(&self.engine, &self.combat.definitions, def_tag).is_some();
            if !has_def {
                let p = self.combat.flight.flights.remove(at);
                if let Some(s) = p.shape.as_ref() {
                    self.engine.free_objects.insert(s.index);
                }
                if was_solid {
                    self.sync_solid_objects();
                }
                shift += 1;
                continue;
            }
            let will_activate_solid = p_ref.countdown == 1
                && p_ref
                    .shape
                    .as_ref()
                    .is_some_and(|o| o.flags & 0x600 == 0x400);
            let can_fast_path = !was_solid && !will_activate_solid && {
                let def =
                    flight_definition(&self.engine, &self.combat.definitions, def_tag).unwrap();
                let reads = p_ref.update_reads_objects(def);
                if reads && std::mem::take(&mut list.pending) {
                    self.refresh_collision_objects_with(&mut list, any_solid);
                }
                let p_ref = &self.combat.flight.flights[at];
                let def =
                    flight_definition(&self.engine, &self.combat.definitions, def_tag).unwrap();
                if p_ref.countdown > 1 {
                    true
                } else {
                    let at_rest =
                        p_ref.object.shape_flags & crate::projectiles::OBJECT_AT_REST != 0;
                    let may_trail = def.trail
                        && p_ref.object.shape_flags & 0x80 == 0
                        && def.proj.as_ref().is_some_and(|pr| {
                            p_ref.trail_count < pr.word(0x1a) && p_ref.trail_counter > pr.word(0x18)
                        });
                    let may_homing = tick & 7 == 7
                        && !at_rest
                        && def.flags & 2 != 0
                        && (p_ref.target_monster != -1 || p_ref.target.is_some());
                    let may_media = !at_rest
                        && (p_ref.object.shape_flags & 0x40 != 0
                            || terrain.0.move_may_touch_media(
                                p_ref.object.x,
                                p_ref.object.y,
                                p_ref.object.vx,
                                p_ref.object.vy,
                            ));
                    let may_stain_pending = def.stain_sequence != -1 && list.pending;
                    p_ref.lightning.is_none()
                        && !may_trail
                        && !may_homing
                        && !may_media
                        && !may_stain_pending
                }
            };
            if can_fast_path {
                let p_ref = &self.combat.flight.flights[at];
                let cell = (p_ref.object.x >> 9, p_ref.object.y >> 9);
                let before = [p_ref.object.x, p_ref.object.y, p_ref.object.z];
                let velocity_before = [p_ref.object.vx, p_ref.object.vy, p_ref.object.vz];
                let def =
                    flight_definition(&self.engine, &self.combat.definitions, def_tag).unwrap();
                let headers: &[SequenceHeader] = p_ref
                    .shape
                    .as_ref()
                    .and_then(|s| self.engine.collections.get(&s.collection))
                    .map_or(&[], Vec::as_slice);
                let objects = if !list.pending {
                    crate::projectiles::CollisionObjects::with_cells(&list.sorted, &list.cells)
                } else {
                    crate::projectiles::CollisionObjects::NONE
                };
                let step = {
                    let p = &mut self.combat.flight.flights[at];
                    let mut fast = FastSimUpdate {
                        rng: &mut self.rng,
                        engine_sites: &mut self.engine_sites,
                        stains: &mut self.combat.flight.stains,
                        events: &mut self.combat.events,
                        game_options_high: self.game_options_high,
                        tick,
                    };
                    p.update(def, headers, &terrain.0, objects, tick, &mut fast)
                };
                let became_solid = !was_solid
                    && self.combat.flight.flights[at]
                        .shape
                        .as_ref()
                        .is_some_and(solid);
                any_solid |= became_solid;
                if let Some(o) = self.combat.flight.flights[at].shape.as_mut()
                    && let Some(sounds) = o.anim_sounds.take()
                {
                    self.combat
                        .sequence_sounds
                        .push(crate::combat::SequenceSound {
                            tick,
                            object: o.index,
                            identifier: o.identifier,
                            collection: o.collection,
                            sounds,
                            world: before,
                            request_flags: u16::from(o.flags & 0x80 == 0),
                            velocity: velocity_before,
                        });
                }
                let need_relink = {
                    let p = &mut self.combat.flight.flights[at];
                    cell != (p.object.x >> 9, p.object.y >> 9) || std::mem::take(&mut p.relinked)
                };
                if need_relink {
                    let link = self.engine.next_cell_link();
                    self.combat.flight.flights[at].cell_link = link;
                }
                match step {
                    Ok(FlightStep::Flying) => {
                        if became_solid {
                            list.pending = true;
                            self.sync_solid_objects();
                        }
                        continue;
                    }
                    Ok(FlightStep::Rebounded { sound }) => {
                        let ev = self.rebound_event(&self.combat.flight.flights[at], sound, tick);
                        self.combat.events.push(ev);
                        if became_solid {
                            list.pending = true;
                            self.sync_solid_objects();
                        }
                        continue;
                    }
                    other => {
                        let records_before = self.combat.flight.flights.len();
                        let mut p = self.combat.flight.flights.remove(at);
                        let refresh = matches!(
                            other,
                            Ok(FlightStep::Detonated { .. } | FlightStep::Replaced { .. })
                        );
                        let mut slept_solid = false;
                        match other {
                            Ok(FlightStep::Dormant { sound }) => {
                                if sound.is_some() {
                                    self.combat.events.push(self.rebound_event(&p, sound, tick));
                                }
                                let flags = Some(&self.engine.flag_data);
                                if let Some(d) = sleep_projectile(&mut p, flags) {
                                    slept_solid = solid(&d.object);
                                    self.combat.flight.dormant.push(d);
                                }
                            }
                            Ok(FlightStep::Replaced { sound }) => {
                                if sound.is_some() {
                                    self.combat.events.push(self.rebound_event(&p, sound, tick));
                                }
                                if let Err(e) = self.replace_record(&p, tick) {
                                    if p.engine {
                                        self.engine_stop.get_or_insert(e);
                                    } else {
                                        self.combat.flight.reports.push((tick, e));
                                    }
                                }
                            }
                            Ok(FlightStep::Detonated { keep, hit }) => {
                                let (hit_any, hit_unit, hit_other) =
                                    self.resolve_detonation_hit(&list, hit);
                                match self.detonate_record_hit(
                                    &mut p, keep, hit_any, hit_unit, hit_other, tick,
                                ) {
                                    Ok(true) => self.combat.flight.flights.insert(at, p),
                                    Ok(false) => {}
                                    Err(e) => {
                                        if p.engine {
                                            self.engine_stop.get_or_insert(e);
                                        } else {
                                            self.combat.flight.reports.push((tick, e));
                                        }
                                        self.combat.flight.flights.insert(at, p);
                                    }
                                }
                            }
                            Err(e) if p.engine => {
                                self.engine_stop.get_or_insert(e);
                                self.combat.flight.flights.insert(at, p);
                            }
                            Err(e) => {
                                if let Some(s) = p.shape.as_ref() {
                                    self.engine.free_objects.insert(s.index);
                                }
                                self.combat.flight.reports.push((tick, e));
                            }
                            Ok(FlightStep::Flying | FlightStep::Rebounded { .. }) => unreachable!(),
                        }
                        any_solid |= slept_solid;
                        if !any_solid && refresh {
                            let f = &self.combat.flight;
                            any_solid = (f.flights.iter())
                                .any(|q| q.shape.as_ref().is_some_and(solid))
                                || f.dormant.iter().any(|d| solid(&d.object));
                        }
                        if refresh || became_solid || slept_solid {
                            list.pending = true;
                            if any_solid {
                                self.sync_solid_objects();
                            }
                        }
                        self.take_cells_change(Some(&mut terrain.0));
                        shift += records_before.saturating_sub(self.combat.flight.flights.len());
                        continue;
                    }
                }
            }
            let records_before = self.combat.flight.flights.len();
            let mut p = self.combat.flight.flights.remove(at);
            let def = flight_definition(&self.engine, &self.combat.definitions, p.definition)
                .cloned()
                .unwrap();
            let headers = p
                .shape
                .as_ref()
                .and_then(|s| {
                    let c = s.collection;
                    if let Some(h) = self.sequence_headers_cache.get(&c) {
                        return Some(std::sync::Arc::clone(h));
                    }
                    let h: std::sync::Arc<[SequenceHeader]> =
                        std::sync::Arc::from(self.engine.collections.get(&c)?.as_slice());
                    self.sequence_headers_cache
                        .insert(c, std::sync::Arc::clone(&h));
                    Some(h)
                })
                .unwrap_or_else(|| std::sync::Arc::clone(&no_headers));
            let cell = (p.object.x >> 9, p.object.y >> 9);
            let before = [p.object.x, p.object.y, p.object.z];
            let velocity_before = [p.object.vx, p.object.vy, p.object.vz];
            let reads = p.update_reads_objects(&def);
            if reads && std::mem::take(&mut list.pending) {
                self.refresh_collision_objects_with(&mut list, any_solid);
            }
            let (objects, pending) = if reads || !list.pending {
                (
                    crate::projectiles::CollisionObjects::with_cells(&list.sorted, &list.cells),
                    None,
                )
            } else {
                (crate::projectiles::CollisionObjects::NONE, Some(&mut list))
            };
            let died_start = {
                let w = &mut self.engine;
                w.updating_record_depth += 1;
                w.died_monsters_during_reserved.len()
            };
            let mut sim_update = SimUpdate {
                sim: self,
                tick,
                pending,
                any_solid,
                mutated_world: false,
            };
            let step = p.update(&def, &headers, &terrain.0, objects, tick, &mut sim_update);
            let mutated_world = sim_update.mutated_world;
            {
                let w = &mut self.engine;
                w.sync_detached_projectile(&mut p, died_start);
                w.updating_record_depth -= 1;
                if w.reserved_records.is_empty() && w.updating_record_depth == 0 {
                    w.died_monsters_during_reserved.clear();
                }
            }
            let refresh = matches!(
                step,
                Ok(FlightStep::Detonated { .. } | FlightStep::Replaced { .. })
            );
            let became_solid = !was_solid && p.shape.as_ref().is_some_and(solid);
            any_solid |= became_solid;
            if let Some(o) = p.shape.as_mut()
                && let Some(sounds) = o.anim_sounds.take()
            {
                self.combat
                    .sequence_sounds
                    .push(crate::combat::SequenceSound {
                        tick,
                        object: o.index,
                        identifier: o.identifier,
                        collection: o.collection,
                        sounds,
                        world: before,
                        request_flags: u16::from(o.flags & 0x80 == 0),
                        velocity: velocity_before,
                    });
            }
            if cell != (p.object.x >> 9, p.object.y >> 9) || std::mem::take(&mut p.relinked) {
                p.cell_link = self.engine.next_cell_link();
            }
            let mut slept_solid = false;
            match step {
                Ok(FlightStep::Flying) => self.combat.flight.flights.insert(at, p),
                Ok(FlightStep::Rebounded { sound }) => {
                    self.combat.events.push(self.rebound_event(&p, sound, tick));
                    self.combat.flight.flights.insert(at, p);
                }
                Ok(FlightStep::Dormant { sound }) => {
                    if sound.is_some() {
                        self.combat.events.push(self.rebound_event(&p, sound, tick));
                    }
                    let flags = Some(&self.engine.flag_data);
                    if let Some(d) = sleep_projectile(&mut p, flags) {
                        slept_solid = solid(&d.object);
                        self.combat.flight.dormant.push(d);
                    }
                }
                Ok(FlightStep::Replaced { sound }) => {
                    if sound.is_some() {
                        self.combat.events.push(self.rebound_event(&p, sound, tick));
                    }
                    if let Err(e) = self.replace_record(&p, tick) {
                        if p.engine {
                            self.engine_stop.get_or_insert(e);
                        } else {
                            self.combat.flight.reports.push((tick, e));
                        }
                    }
                }
                Ok(FlightStep::Detonated { keep, hit }) => {
                    let (hit_any, hit_unit, hit_other) = self.resolve_detonation_hit(&list, hit);
                    match self.detonate_record_hit(&mut p, keep, hit_any, hit_unit, hit_other, tick)
                    {
                        Ok(true) => self.combat.flight.flights.insert(at, p),
                        Ok(false) => {}
                        Err(e) => {
                            if p.engine {
                                self.engine_stop.get_or_insert(e);
                            } else {
                                self.combat.flight.reports.push((tick, e));
                            }
                            self.combat.flight.flights.insert(at, p);
                        }
                    }
                }
                Err(e) if p.engine => {
                    self.engine_stop.get_or_insert(e);
                    self.combat.flight.flights.insert(at, p);
                }
                Err(e) => {
                    if let Some(s) = p.shape.as_ref() {
                        self.engine.free_objects.insert(s.index);
                    }
                    self.combat.flight.reports.push((tick, e));
                }
            }
            any_solid |= slept_solid;
            if !any_solid && (refresh || mutated_world) {
                let f = &self.combat.flight;
                any_solid = (f.flights.iter()).any(|q| q.shape.as_ref().is_some_and(solid))
                    || f.dormant.iter().any(|d| solid(&d.object));
            }
            if was_solid || became_solid || slept_solid || refresh || mutated_world {
                list.pending = true;
                if any_solid {
                    self.sync_solid_objects();
                }
            }
            self.take_cells_change(Some(&mut terrain.0));
            shift += records_before.saturating_sub(self.combat.flight.flights.len());
        }
        list.at_of = at_of;
        self.collision_cache = list;
        if terrain.1 {
            self.combat.flight.terrain = Some(terrain.0);
        } else {
            self.combat.flight.ground = Some(terrain.0);
        }
    }

    pub(crate) fn update_fade_turn(&mut self, r: i32, tick: u32) -> Result<bool, Unmodelled> {
        let w = &mut self.engine;
        let Some(at) = w.fade_records.iter().position(|f| f.index == r) else {
            return Ok(false);
        };
        let gameplay = w.formation_globals.gameplay_version;
        let mut changed = false;
        if w.fade_records[at].countdown != 0 {
            let f = &mut w.fade_records[at];
            f.countdown -= 1;
            if f.countdown != 0 {
                return Ok(false);
            }
            if gameplay <= game_options::GAMEPLAY_1_7_1 {
                return Err(Unmodelled::new(
                    draw_site::FADE_COUNTDOWN_OLD_GAMEPLAY,
                    format!("the end of a fade record's countdown at gameplay {gameplay:#x}"),
                ));
            }
            if let Some(group) = f.group {
                let o = &f.object;
                let headers = w.collections.get(&o.collection).map_or(&[][..], |v| v);
                let (radius, bottom, top) = o.bounds(headers).unwrap_or((0, 0, 0));
                let source = crate::projectile_groups::ObjectSnapshot {
                    index: o.index,
                    position: [f.position.0, f.position.1, o.z],
                    velocity: o.velocity,
                    facing: f.facing,
                    elevation: 0,
                    radius,
                    bottom,
                    top,
                    kind: o.kind,
                    owner: o.owner,
                    collection: o.collection,
                    sequence: o.sequence,
                    frame: o.frame,
                    view: o.view,
                    shading: o.permutation,
                    shading_slot: o.shading_slot,
                    core: o.core,
                    colour_row: o.colour_row,
                };
                let desc = crate::projectile_groups::GroupDescriptor {
                    flags: 0,
                    group,
                    shading_object: o.index,
                    object: o.index,
                    owner: f.monster.map_or(-1, |m| m as i16),
                    point: [f.position.0, f.position.1, 0],
                    magnitude: 0,
                    velocity: [0; 3],
                };
                let mut spawn = crate::projectile_groups::SimSpawn {
                    sim: self,
                    tick,
                    source: Some(source),
                    reserved: None,
                    source_record: None,
                    engine: true,
                    updating_object: None,
                };
                crate::projectile_groups::new_projectile_group(&mut spawn, &desc)?;
                changed = true;
            }
            let w = &mut self.engine;
            if let Some(f) = w.fade_records.iter_mut().find(|f| f.index == r) {
                f.object.no_shape = false;
            }
        }
        let place = self.fade_object_place(r);
        let w = &mut self.engine;
        if let Some(f) = w.fade_records.iter_mut().find(|f| f.index == r) {
            f.object.anim_sounds = None;
        }
        let ended = w.update_fade_record(r);
        let object = match &ended {
            Some(f) => Some(&f.object),
            None => w
                .fade_records
                .iter()
                .find(|f| f.index == r)
                .map(|f| &f.object),
        };
        if let (Some(o), Some(world)) = (object, place)
            && let Some(sounds) = o.anim_sounds
        {
            self.combat
                .sequence_sounds
                .push(crate::combat::SequenceSound {
                    tick,
                    object: o.index,
                    identifier: o.identifier,
                    collection: o.collection,
                    sounds,
                    world,
                    request_flags: u16::from(o.flags & 0x80 == 0),
                    velocity: o.velocity,
                });
        }
        let w = &mut self.engine;
        if let Some(ended) = ended
            && let Some(i) = ended.monster
        {
            let m = &mut w.monsters[i];
            m.flags &= 0xbdff_ffff;
            m.object.no_shape = false;
            if gameplay > 0x6ad {
                let z = w.monster_location_height(i, w.monsters[i].position);
                w.monsters[i].object.z = z;
            }
            changed = true;
        }
        Ok(changed)
    }

    pub(crate) fn fade_object_place(&self, r: i32) -> Option<[i32; 3]> {
        let w = &self.engine;
        let f = w.fade_records.iter().find(|f| f.index == r)?;
        let (x, y) = if f.host == crate::engine_rng::FadeRecord::NO_HOST {
            f.position
        } else {
            self.monster_place(f.host)?
        };
        Some([x, y, f.object.z])
    }

    pub(crate) fn monster_place(&self, i: usize) -> Option<(i32, i32)> {
        let w = &self.engine;
        let m = w.monsters.get(i)?;
        Some(match w.movers.get(i).and_then(Option::as_ref) {
            Some(v) => (v.x, v.y),
            None => m
                .unit_key()
                .and_then(|id| self.unit_world_xy(id))
                .unwrap_or(m.position),
        })
    }
}

pub(super) struct FastSimUpdate<'a> {
    pub(super) rng: &'a mut mandrake_math::BungieRng,
    pub(super) engine_sites: &'a mut crate::engine_rng::SiteCounts,
    pub(super) stains: &'a mut Vec<Stain>,
    pub(super) events: &'a mut Vec<CombatEvent>,
    pub(super) game_options_high: u16,
    pub(super) tick: u32,
}

impl crate::projectiles::UpdateWorld for FastSimUpdate<'_> {
    fn chance(&mut self, _site: u32, threshold: u16) -> bool {
        crate::engine_rng::log_draw(FREQUENCY_DRAW_SITE, self.rng.state);
        self.engine_sites.add(FREQUENCY_DRAW_SITE, 1);
        frequency_corrected(self.rng, threshold, COLLISION_CHANCE_VERSION_CUT)
    }
    fn draw(&mut self, site: u32) -> u16 {
        self.engine_sites.add(site, 1);
        crate::engine_rng::log_draw(site, self.rng.state);
        self.rng.next_u16()
    }
    fn stain(&mut self, collection: FourCC, sequence: i16, point: [i32; 3]) {
        self.engine_sites.add(draw_site::MESH_STAIN, 1);
        crate::engine_rng::log_draw(draw_site::MESH_STAIN, self.rng.state);
        let random = self.rng.next_u16();
        let stain = Stain {
            collection,
            sequence,
            point,
            random,
        };
        self.stains.push(stain);
        self.events.push(CombatEvent::StainMesh {
            tick: self.tick,
            stain,
        });
    }
    fn trail(
        &mut self,
        _p: &crate::projectiles::FlightProjectile,
        _desc: &crate::projectile_groups::ProjectileDescriptor,
    ) -> Result<(), Unmodelled> {
        unreachable!("trail guarded out of fast path")
    }
    fn game_options_high(&self) -> u16 {
        self.game_options_high
    }
    fn media_group(
        &mut self,
        _p: &crate::projectiles::FlightProjectile,
        _t: usize,
    ) -> Result<(), Unmodelled> {
        unreachable!("media_group guarded out of fast path")
    }
    fn target_monster_position(&self, _target: u32) -> Option<(i32, i32)> {
        unreachable!("homing guarded out of fast path")
    }
    fn target_monster_index_position(&self, _index: i16) -> Option<(i32, i32)> {
        unreachable!("homing guarded out of fast path")
    }
    fn lightning(&self, _link: (i16, i16)) -> Option<crate::projectiles::LightningView> {
        unreachable!("lightning guarded out of fast path")
    }
    fn lightning_ground_hit(&mut self, _index: i16) {
        unreachable!("lightning guarded out of fast path")
    }
    fn lightning_object_hit(&mut self, _index: i16, _object: i32) {
        unreachable!("lightning guarded out of fast path")
    }
}

pub(super) struct SimUpdate<'a> {
    pub(super) sim: &'a mut Simulation,
    pub(super) tick: u32,
    pub(super) pending: Option<&'a mut CollisionList>,
    pub(super) any_solid: bool,
    pub(super) mutated_world: bool,
}

impl SimUpdate<'_> {
    /// The updating record is out of the list, but its index is still taken, also for what a
    /// projectile that detonates at its creation spawns.
    fn with_reserved_record<R>(
        &mut self,
        index: i32,
        spawn: impl FnOnce(&mut Simulation) -> R,
    ) -> R {
        self.sim.engine.reserved_records.push(index);
        let r = spawn(self.sim);
        self.sim.engine.reserved_records.pop();
        r
    }

    fn force(&mut self) {
        if let Some(list) = self.pending.take() {
            list.pending = false;
            self.sim
                .refresh_collision_objects_with(list, self.any_solid);
        }
    }
}

impl crate::projectiles::UpdateWorld for SimUpdate<'_> {
    fn chance(&mut self, _site: u32, threshold: u16) -> bool {
        crate::engine_rng::log_draw(FREQUENCY_DRAW_SITE, self.sim.rng.state);
        self.sim.engine_sites.add(FREQUENCY_DRAW_SITE, 1);
        frequency_corrected(&mut self.sim.rng, threshold, COLLISION_CHANCE_VERSION_CUT)
    }
    fn draw(&mut self, site: u32) -> u16 {
        self.sim.engine_sites.add(site, 1);
        crate::engine_rng::log_draw(site, self.sim.rng.state);
        self.sim.rng.next_u16()
    }
    fn stain(&mut self, collection: FourCC, sequence: i16, point: [i32; 3]) {
        self.force();
        self.sim.stain_mesh(self.tick, collection, sequence, point);
    }
    fn trail(
        &mut self,
        p: &crate::projectiles::FlightProjectile,
        desc: &crate::projectile_groups::ProjectileDescriptor,
    ) -> Result<(), Unmodelled> {
        self.force();
        self.mutated_world = true;
        let tick = self.tick;
        self.with_reserved_record(p.index, |sim| {
            let mut w = crate::projectile_groups::SimSpawn::of_record(sim, p, tick);
            crate::projectile_groups::new_projectile(&mut w, desc).map(|_| ())
        })
    }
    fn game_options_high(&self) -> u16 {
        self.sim.game_options_high
    }
    fn media_group(
        &mut self,
        p: &crate::projectiles::FlightProjectile,
        t: usize,
    ) -> Result<(), Unmodelled> {
        self.force();
        self.mutated_world = true;
        let tick = self.tick;
        self.with_reserved_record(p.index, |sim| {
            crate::projectile_groups::new_media_group(sim, tick, p, t)
        })
    }
    fn target_monster_position(&self, target: u32) -> Option<(i32, i32)> {
        let engine = &self.sim.engine;
        if let Some(idx) = engine.monster_index_by_identifier(target as u16) {
            return Some(engine.monsters[idx].position);
        }
        self.sim
            .units
            .get(&target)
            .map(|u| self.sim.world_to_command_point(u.position))
    }
    fn target_monster_index_position(&self, index: i16) -> Option<(i32, i32)> {
        let idx = usize::try_from(index).ok()?;
        let m = self.sim.engine.monsters.get(idx)?;
        (m.identifier != 0).then_some(m.position)
    }
    fn lightning(&self, link: (i16, i16)) -> Option<crate::projectiles::LightningView> {
        let w = &self.sim.engine;
        let r = w.lightning.get(link.0, link.1)?;
        let flags = w.catalog.lightnings.get(&r.system).map_or(0, |d| d.flags);
        Some(crate::projectiles::LightningView {
            head: r.head,
            end: r.end,
            target: r.target.0,
            target_alive: r.target.0 != -1 && w.lightning_object_alive(r.target.0, r.target.1),
            state: r.state,
            flags,
        })
    }
    fn lightning_ground_hit(&mut self, index: i16) {
        self.force();
        self.mutated_world = true;
        {
            let w = &mut self.sim.engine;
            w.lightning_ground_hit(index);
        }
    }
    fn lightning_object_hit(&mut self, index: i16, object: i32) {
        self.force();
        self.mutated_world = true;
        {
            let w = &mut self.sim.engine;
            w.lightning_object_hit(index, object as i16);
        }
    }
}
