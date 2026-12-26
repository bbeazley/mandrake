use crate::media::CoreRef;
use mandrake_common::FourCC;
use mandrake_sim::map_actions::LocalGroupAction;
use mandrake_sim::projectile_groups::ProjectileCatalog;
use mandrake_sim::{CombatEvent, Simulation};
use mandrake_tag::ProjectileDefinition;
use mandrake_tag::mesh::{MarkerEntry, MarkerPaletteEntry};
use mandrake_tag::sequence_header::sequence_headers;
use mandrake_view::view_region::ViewRegion;

use super::definition::{FIRE_GROUPS, LocalDefinition, LocalSequence, Rules};
use super::physics::Motion;
use super::system::{
    Ambient, AmbientSource, AmbientWorld, CELL_MEDIA, GroupState, LocalMarker, LocalProjectiles,
    LocalWorld, NewGroup, ObjectRef, TargetCylinder, point_in_cell,
};

struct MonsterAmbientGroupSpec {
    monster: u32,
    local_group: FourCC,
    object: i32,
    identifier: i16,
    point: [i32; 3],
    facing: u16,
    collection: FourCC,
    permutation: i16,
}

pub type TagPayload<'a> = dyn Fn(&[u8; 4], FourCC) -> Option<Vec<u8>> + 'a;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalSpriteSource {
    pub reference: FourCC,
    pub collection: FourCC,
    pub sequence: u8,
    pub stain_sequence: i16,
    pub core: CoreRef,
}

impl LocalProjectiles {
    #[cfg(all(test, feature = "slow-tests"))]
    pub fn for_catalog(
        catalog: &ProjectileCatalog,
        tag: &TagPayload<'_>,
        seed: u32,
    ) -> (Self, Vec<LocalSpriteSource>) {
        Self::for_map(catalog, &[], tag, seed)
    }

    pub fn for_map(
        catalog: &ProjectileCatalog,
        ambient: &[FourCC],
        tag: &TagPayload<'_>,
        seed: u32,
    ) -> (Self, Vec<LocalSpriteSource>) {
        let mut local = Self::new(seed);
        let mut sources = Vec::new();
        let mut projs: Vec<_> = catalog.projectiles.values().collect();
        projs.sort_by_key(|p| p.tag_id.as_u32());
        for p in projs {
            if let Some(id) = projectile_local_group(p) {
                local.of_projectile.insert(p.tag_id, id);
            }
        }
        let mut ids: Vec<FourCC> = local
            .of_projectile
            .values()
            .copied()
            .chain(catalog.groups.values().filter_map(|g| g.local_group))
            .chain(catalog.monster_local_groups.iter().copied())
            .chain(std::iter::once(mandrake_sim::combat::CONFUSION_LOCAL_GROUP))
            .chain(ambient.iter().copied())
            .collect();
        ids.sort_unstable_by_key(|i| i.as_u32());
        ids.dedup();
        for id in ids {
            let Some(data) = tag(b"lpgr", id) else {
                tracing::debug!("[local projectiles] '{id}': not loaded");
                continue;
            };
            let Some(definition) = LocalDefinition::parse(id, &data, |ph| tag(b"phys", ph)) else {
                tracing::debug!(
                    "[local projectiles] '{id}': its phys is missing or of a type above 4"
                );
                continue;
            };
            let reference = definition.collection_reference;
            let core = tag(b"core", reference);
            let collection = core
                .as_ref()
                .and_then(|c| Some(FourCC::new(c.get(0..4)?.try_into().ok()?)))
                .filter(|c| !matches!(u32::from_be_bytes(c.0), 0 | 0xffff_ffff))
                .unwrap_or(reference);
            local.collections.insert(reference, collection);
            let core_ref = core
                .as_deref()
                .map_or_else(Default::default, CoreRef::from_core_bytes);
            let permutations = core
                .as_ref()
                .and_then(|c| Some(i16::from_be_bytes(c.get(4..6)?.try_into().ok()?)))
                .unwrap_or(1);
            let Some(data) = tag(b".256", collection) else {
                continue;
            };
            let Some(h) = sequence_headers(&data)
                .ok()
                .and_then(|q| q.get(usize::from(definition.sequence)).copied())
            else {
                continue;
            };
            let sounds = crate::map_sound::sequence_sound_tags(&data)
                .and_then(|q| q.get(usize::from(definition.sequence)).copied())
                .map_or([false; 3], |t| t.map(|s| s.is_some()));
            local.add_definition(
                definition,
                LocalSequence {
                    frames: h.frames_per_view,
                    ticks_per_frame: h.ticks_per_frame,
                    key_frame: h.key_frame,
                    loop_frame: h.effective_loop_frame(),
                    stored_view: h.flags & 4 != 0,
                    views: h.number_of_views,
                    permutations,
                    sounds,
                },
            );
            sources.push(LocalSpriteSource {
                reference,
                collection,
                sequence: definition.sequence,
                stain_sequence: definition.stain_sequence,
                core: core_ref,
            });
        }
        (local, sources)
    }

    pub fn start_for_event(&mut self, event: &CombatEvent) {
        match event {
            CombatEvent::ProjectileCreated {
                definition,
                object,
                identifier,
                point,
                facing,
                ..
            } => {
                if let Some(&id) = self.of_projectile.get(definition) {
                    self.new_group(&NewGroup {
                        definition: id,
                        point: *point,
                        central: Some(ObjectRef {
                            index: *object,
                            identifier: *identifier,
                        }),
                        target: None,
                        opacity: 0xffff,
                        facing: *facing,
                    });
                }
            }
            CombatEvent::MonsterLocalGroup {
                monster,
                local_group,
                object,
                identifier,
                ..
            } => {
                let group = self.new_group(&NewGroup {
                    definition: *local_group,
                    point: [0; 3],
                    central: Some(ObjectRef {
                        index: *object,
                        identifier: *identifier,
                    }),
                    target: None,
                    opacity: 0xffff,
                    facing: 0,
                });
                match group {
                    Some(g) => self.monster_groups.insert(*monster, g),
                    None => self.monster_groups.remove(monster),
                };
            }
            CombatEvent::MonsterLocalGroupOff { monster, .. } => {
                if let Some(index) = self.monster_groups.remove(monster) {
                    self.turn_off_group(index);
                }
            }
            CombatEvent::MonsterAmbientLocalGroup {
                monster,
                local_group,
                object,
                identifier,
                point,
                facing,
                collection,
                permutation,
                ..
            } => {
                self.start_monster_ambient_group(MonsterAmbientGroupSpec {
                    monster: *monster,
                    local_group: *local_group,
                    object: *object,
                    identifier: *identifier,
                    point: *point,
                    facing: *facing,
                    collection: *collection,
                    permutation: *permutation,
                });
            }
            CombatEvent::MonsterAmbientLocalGroupOff { monster, .. } => {
                if let Some(index) = self.monster_ambient_groups.remove(monster) {
                    self.turn_off_group(index);
                }
            }
            CombatEvent::ProjectileGroupLocal {
                local_group,
                point,
                facing,
                object_point,
                cylinder,
                ..
            } => {
                self.new_group(&NewGroup {
                    definition: *local_group,
                    point: *point,
                    central: None,
                    target: Some(TargetCylinder {
                        point: *object_point,
                        radius: cylinder[0],
                        bottom: cylinder[1],
                        top: cylinder[2],
                    }),
                    opacity: 0xffff,
                    facing: *facing,
                });
            }
            _ => {}
        }
    }

    fn start_monster_ambient_group(&mut self, spec: MonsterAmbientGroupSpec) {
        let MonsterAmbientGroupSpec {
            monster,
            local_group,
            object,
            identifier,
            point,
            facing,
            collection,
            permutation,
        } = spec;
        let central = ObjectRef {
            index: object,
            identifier,
        };
        if let Some(&existing) = self.monster_ambient_groups.get(&monster)
            && let Some(g) = self.groups.get(existing).and_then(|g| g.as_ref())
            && g.definition.tag == local_group
            && g.central == Some(central)
            && g.state != GroupState::Ending
        {
            return;
        }
        if let Some(old) = self.monster_ambient_groups.remove(&monster) {
            self.turn_off_group(old);
        }
        let group = self.new_group_with_appearance(
            &NewGroup {
                definition: local_group,
                point,
                central: Some(central),
                target: None,
                opacity: 0xffff,
                facing,
            },
            Some((collection, permutation)),
        );
        if let Some(g) = group {
            self.monster_ambient_groups.insert(monster, g);
        }
    }

    pub fn start_monster_ambient_groups(&mut self, world: &mandrake_sim::engine_rng::EngineWorld) {
        for (&m, &local_group) in &world.ambient_local_groups {
            let Some(mon) = world.monsters.get(m) else {
                continue;
            };
            if mon.identifier == 0 || mon.flags & 0x4000_0000 != 0 {
                continue;
            }
            self.start_monster_ambient_group(MonsterAmbientGroupSpec {
                monster: m as u32,
                local_group,
                object: mon.object.index,
                identifier: mon.object.identifier,
                point: [mon.position.0, mon.position.1, mon.object.z],
                facing: mon.facing,
                collection: mon.object.collection,
                permutation: mon.object.permutation,
            });
        }
    }

    pub(super) fn start_ambient_group(
        &mut self,
        source: AmbientSource,
        size: [i32; 2],
    ) -> Option<Ambient> {
        let group = self.new_group(&NewGroup {
            definition: source.group,
            point: [size[0] >> 1, size[1] >> 1, 0],
            central: None,
            target: None,
            opacity: 0xffff,
            facing: 0,
        })?;
        if let Some(g) = self.groups[group].as_mut() {
            g.wanted = -1;
        }
        Some(Ambient {
            group,
            tries: source.tries,
            period: source.period,
            timer: -1,
        })
    }

    fn start_fire(&mut self, size: [i32; 2]) {
        let [smoke, flame] = FIRE_GROUPS;
        let mut start = |definition| {
            let group = self.new_group(&NewGroup {
                definition,
                point: [size[0] >> 1, size[1] >> 1, 0],
                central: None,
                target: None,
                opacity: 0xffff,
                facing: 0,
            })?;
            if let Some(g) = self.groups[group].as_mut() {
                g.mirrored = true;
                g.stains = definition == flame;
            }
            Some(group)
        };
        let smoke_groups = [(); 3].map(|()| start(smoke));
        let flame_groups = [(); 5].map(|()| start(flame));
        self.smoke_groups = smoke_groups;
        self.flame_groups = flame_groups;
    }

    pub fn start_ambient(
        &mut self,
        media_effect: Option<(AmbientSource, u16)>,
        fire: bool,
        splashes: Option<AmbientSource>,
        size: [i32; 2],
    ) {
        self.media_effect =
            media_effect.and_then(|(s, chance)| Some((self.start_ambient_group(s, size)?, chance)));
        if fire {
            self.start_fire(size);
        }
        self.splashes = splashes.and_then(|s| self.start_ambient_group(s, size));
    }

    pub fn start_markers(&mut self, palettes: &[MarkerPaletteEntry], markers: &[MarkerEntry]) {
        let palette: Vec<FourCC> = palettes
            .iter()
            .filter(|p| p.marker_type == MarkerPaletteEntry::TYPE_WAYPOINT)
            .map(|p| p.tag_id)
            .collect();
        for m in markers
            .iter()
            .filter(|m| m.marker_type == MarkerPaletteEntry::TYPE_WAYPOINT)
        {
            let Some(&definition) = usize::try_from(m.palette_index)
                .ok()
                .and_then(|i| palette.get(i))
            else {
                continue;
            };
            self.markers.push(LocalMarker {
                identifier: m.marker_id,
                definition,
                point: [m.x, m.y, m.z],
                facing: i16::from_be_bytes([m.type_data[0], m.type_data[1]]) as u16,
                group: None,
            });
            if m.flags & 1 == 0 {
                self.start_marker(self.markers.len() - 1);
            }
        }
    }

    fn start_marker(&mut self, at: usize) {
        let m = self.markers[at];
        let Some(group) = self.new_group(&NewGroup {
            definition: m.definition,
            point: m.point,
            central: None,
            target: None,
            opacity: 0xffff,
            facing: m.facing,
        }) else {
            return;
        };
        if let Some(g) = self.groups[group].as_mut() {
            g.identifier = Some(m.identifier);
        }
        self.markers[at].group = Some(group);
    }

    pub(super) fn run_group_action(&mut self, action: &LocalGroupAction) {
        if action.on {
            for &id in &action.groups {
                if let Some(at) = self.markers.iter().position(|m| m.identifier == id)
                    && self.markers[at].group.is_none()
                {
                    self.start_marker(at);
                }
            }
        }
        for &id in &action.groups {
            let Some(g) = self
                .groups
                .iter_mut()
                .flatten()
                .find(|g| g.identifier == Some(id))
            else {
                continue;
            };
            if let Some(opacity) = action.opacity {
                g.opacity = opacity.clamp(0, 0xffff) as u16;
            }
            if action.off && g.state != GroupState::Ending {
                g.state = GroupState::Ending;
                g.timer = 0;
            }
        }
    }

    fn turn_off_group(&mut self, index: usize) {
        if let Some(g) = self.groups.get_mut(index).and_then(Option::as_mut)
            && g.state != GroupState::Ending
        {
            g.state = GroupState::Ending;
            g.timer = 0;
        }
    }

    pub fn ambient_due(&mut self, ticks: i32) -> bool {
        let clocks = [
            self.media_effect.as_mut().map(|m| &mut m.0),
            self.splashes.as_mut(),
        ];
        let mut due = false;
        for a in clocks.into_iter().flatten() {
            a.timer -= ticks;
            due |= a.timer < 0;
        }
        due
    }

    pub fn ambient_count(&self) -> i32 {
        let media = self.media_effect.map(|m| m.0.group);
        let splash = self.splashes.map(|a| a.group);
        media
            .into_iter()
            .chain(splash)
            .filter_map(|g| self.groups[g].as_ref())
            .map(|g| i32::from(g.count))
            .sum()
    }

    pub(super) fn create_stationary(&mut self, group: usize, point: [i32; 3]) {
        let Some(g) = self.groups[group] else {
            return;
        };
        let relative = [0, 1, 2].map(|i| point[i].wrapping_sub(g.center[i]));
        let facing = match self.rules {
            Rules::Myth2 => self.random.next_u16(),
            Rules::Tfl => 0,
        };
        self.new_projectile(group, Motion::at_rest(relative, facing));
        if let Some(g) = self.groups[group].as_mut() {
            g.wanted = -1;
        }
    }

    pub fn build_ambient(&mut self, world: &AmbientWorld<'_>) {
        self.generation = self.generation.wrapping_add(1);
        if let Some((mut a, chance)) = self.media_effect.filter(|m| m.0.timer < 0) {
            self.each_media_cell(world.region, world.cell, |local, col, row, height| {
                for _ in 0..a.tries {
                    if local.random.next_u16() < chance {
                        let point = point_in_cell(&mut local.random, col, row, height);
                        local.create_stationary(a.group, point);
                    }
                }
            });
            a.timer = i32::from(a.period);
            self.media_effect = Some((a, chance));
        }
        if let Some(mut a) = self.splashes.filter(|a| a.timer < 0) {
            self.each_media_cell(world.region, world.cell, |local, col, row, height| {
                let intensity = (world.splash_intensity)((col << 9) + 0x100, (row << 9) + 0x100);
                for _ in 0..a.tries {
                    if local.random.next_u16() < intensity {
                        let point = point_in_cell(&mut local.random, col, row, height);
                        local.create_stationary(a.group, point);
                    }
                }
            });
            a.timer = i32::from(a.period);
            self.splashes = Some(a);
        }
    }

    pub fn build_tfl_ambient(
        &mut self,
        ticks: i32,
        region: &ViewRegion,
        cell: &dyn Fn(i32, i32) -> u8,
        density: &dyn Fn(i32, i32) -> u16,
    ) -> usize {
        const TRIES: usize = 4;
        const PERIOD: i32 = 3;
        let mut made = 0;
        let mut each = |local: &mut Self, group: usize, chance: &dyn Fn(i32, i32) -> u16| {
            for row in region.first_row..region.last_row {
                let Some((first, last)) = region.span(row) else {
                    continue;
                };
                for col in i32::from(first)..i32::from(last) {
                    if cell(col, row) & 0x10 == 0 {
                        continue;
                    }
                    let chance = chance(col, row);
                    for _ in 0..TRIES {
                        if local.random.next_u16() < chance {
                            let x = (i32::from(local.random.next_u16()) >> 6) + (col << 10);
                            let y = (i32::from(local.random.next_u16()) >> 6) + (row << 10);
                            local.create_stationary(group, [x, y, 0]);
                            made += 1;
                        }
                    }
                }
            }
        };
        if let Some((mut a, chance)) = self.media_effect {
            a.timer -= ticks;
            if a.timer < 0 {
                each(self, a.group, &|_, _| chance);
                a.timer = PERIOD;
            }
            self.media_effect = Some((a, chance));
        }
        if let Some(mut a) = self.splashes {
            a.timer -= ticks;
            if a.timer < 0 {
                each(self, a.group, &|col, row| {
                    density((col << 10) + 0x200, (row << 10) + 0x200)
                });
                a.timer = PERIOD;
            }
            self.splashes = Some(a);
        }
        made
    }

    pub fn run_order(&mut self, groups: &[i16], on: bool, opacity: Option<u16>, off: bool) {
        self.generation = self.generation.wrapping_add(1);
        self.run_group_action(&LocalGroupAction {
            groups: groups.to_vec(),
            on,
            off,
            opacity: opacity.map(i32::from),
        });
    }

    fn each_media_cell(
        &mut self,
        region: &ViewRegion,
        cell: &dyn Fn(i32, i32) -> (u16, i16),
        mut visit: impl FnMut(&mut Self, i32, i32, i16),
    ) {
        for row in region.first_row..region.last_row {
            let Some((first, last)) = region.span(row) else {
                continue;
            };
            for col in i32::from(first)..i32::from(last) {
                let (flags, height) = cell(col, row);
                if flags & CELL_MEDIA == CELL_MEDIA {
                    visit(self, col, row, height);
                }
            }
        }
    }

    pub fn update_from_sim(
        &mut self,
        ticks: i32,
        sim: &Simulation,
        cells: (i32, i32),
        visible: Option<&dyn Fn(i32, i32) -> u32>,
    ) {
        self.tick = sim.current_tick;
        if let Some(actions) = sim.engine.map_actions.as_ref() {
            let total = actions.local_group_actions_total;
            let kept = actions.local_group_actions.len() as u64;
            let new = total.saturating_sub(self.group_actions_run).min(kept) as usize;
            for action in &actions.local_group_actions[kept as usize - new..] {
                self.run_group_action(action);
            }
            self.group_actions_run = total;
        }
        self.follow_mirrors(&sim.engine.fire.groups);
        let height = |x: i32, y: i32| sim.mesh_height_at(x, y);
        let object = |o: ObjectRef| sim.object_location(o.index, o.identifier);
        let cell_bits = |o: ObjectRef, at: [i32; 3]| {
            let flags = sim.object_flags(o.index, o.identifier)?;
            (flags & 0x400_0000 != 0).then(|| visible.map(|v| v(at[0], at[1])))?
        };
        self.update(
            ticks,
            &LocalWorld {
                size: [cells.0 * 512, cells.1 * 512],
                height: &height,
                wind: (sim.engine.wind.as_ref()).map(|w| w.velocity),
                object: &object,
                cell_bits: &cell_bits,
                tfl_cell: None,
                tfl_drawn: None,
            },
        );
    }
}

fn projectile_local_group(p: &ProjectileDefinition) -> Option<FourCC> {
    let b: [u8; 4] = p.raw.get(0x88..0x8c)?.try_into().ok()?;
    (!matches!(u32::from_be_bytes(b), 0 | 0xffff_ffff)).then_some(FourCC::new(b))
}
