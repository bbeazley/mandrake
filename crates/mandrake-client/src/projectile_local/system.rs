use std::collections::BTreeMap;

use mandrake_common::{FourCC, LocalRandom};
use mandrake_math::engine::{arctangent, trig_tables};
use mandrake_sim::combat::SequenceSound;
use mandrake_sim::engine_move::signed_angular_difference;
use mandrake_sim::engine_rng::AnimSounds;
use mandrake_sim::fire::MirrorGroup;
use mandrake_sim::flight::Stain;
use mandrake_sim::projectiles::isqrt;
use mandrake_view::view_region::ViewRegion;

use super::definition::*;
use super::physics::{
    Motion, move_converge, move_orbit, move_pull, move_wave, range16, range32, ring_point,
    short_speed, start_converge, start_drift, start_orbit, start_wave, trig_index,
};

const MAX_GROUPS: usize = 0x180;
const MAX_PROJECTILES: usize = 0x800;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GroupState {
    Starting,
    On,
    Ending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectRef {
    pub index: i32,
    pub identifier: i16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetCylinder {
    pub point: [i32; 3],
    pub radius: i16,
    pub bottom: i16,
    pub top: i16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewGroup {
    pub definition: FourCC,
    pub point: [i32; 3],
    pub central: Option<ObjectRef>,
    pub target: Option<TargetCylinder>,
    pub opacity: u16,
    pub facing: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Group {
    pub(super) definition: LocalDefinition,
    pub(super) sequence: LocalSequence,
    pub(super) center: [i32; 3],
    pub(super) central: Option<ObjectRef>,
    pub(super) target: Option<TargetCylinder>,
    pub(super) state: GroupState,
    pub(super) timer: i16,
    pub(super) wanted: i16,
    pub(super) count: i16,
    pub(super) on_duration: i32,
    pub(super) start_period: i16,
    pub(super) end_period: i16,
    pub(super) opacity: u16,
    pub(super) facing: u16,
    pub(super) visible: bool,
    pub(super) scale_x: i16,
    pub(super) scale_y: i16,
    pub(super) drawn_opacity: u16,
    pub(super) mirrored: bool,
    pub(super) stains: bool,
    pub(super) identifier: Option<i16>,
    pub(super) bounds: [i32; 4],
    pub(super) inherited_permutation: Option<i16>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Projectile {
    pub(super) group: usize,
    pub(super) velocity: [i32; 3],
    pub(super) period: i32,
    pub(super) clock: i32,
    pub(super) rising: i32,
    pub(super) relative: [i32; 3],
    pub(super) world: Option<[i32; 3]>,
    pub(super) facing: u16,
    pub(super) scale: i16,
    pub(super) frame: i16,
    pub(super) tick: i16,
    pub(super) ticks_per_frame: i16,
    pub(super) permutation: i16,
    pub(super) age: i32,
    pub(super) lifetime: i32,
    pub(super) serial: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalSurface {
    pub collection_reference: FourCC,
    pub sequence: u8,
    pub frame: i16,
    pub view: i16,
    pub world: [i32; 3],
    pub above_ground: i32,
    pub facing: u16,
    pub transparency: u16,
    pub scale_x: i16,
    pub scale_y: i16,
    pub velocity: [i16; 3],
    pub permutation: i16,
    pub media_surface: bool,
    pub reflection: Option<i16>,
}

pub struct SurfaceView<'a> {
    pub eye: [i32; 3],
    pub height: &'a dyn Fn(i32, i32) -> i32,
    pub media_height: &'a dyn Fn(i32, i32) -> i32,
    pub region: Option<&'a ViewRegion>,
    pub media_transparency: u16,
    pub reflective: &'a dyn Fn(i32, i32) -> bool,
    pub mirrors: &'a [Option<MirrorGroup>],
}

pub(crate) fn in_cell_region(region: &ViewRegion, col: i32, row: i32) -> bool {
    if row < region.first_row || row > region.last_row {
        return false;
    }
    region
        .spans
        .get((row - region.first_row) as usize)
        .is_some_and(|&(first, last)| col >= i32::from(first) && col <= i32::from(last))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AmbientSource {
    pub group: FourCC,
    pub tries: i16,
    pub period: i16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Ambient {
    pub(super) group: usize,
    pub(super) tries: i16,
    pub(super) period: i16,
    pub(super) timer: i32,
}

pub struct AmbientWorld<'a> {
    pub region: &'a ViewRegion,
    pub cell: &'a dyn Fn(i32, i32) -> (u16, i16),
    pub splash_intensity: &'a dyn Fn(i32, i32) -> u16,
}

pub(super) const CELL_MEDIA: u16 = 0x1800;

pub(super) fn point_in_cell(random: &mut LocalRandom, col: i32, row: i32, height: i16) -> [i32; 3] {
    let x = (i32::from(random.next_u16()) >> 7) + (col << 9);
    let y = (i32::from(random.next_u16()) >> 7) + (row << 9);
    [x, y, i32::from(height)]
}

pub struct LocalWorld<'a> {
    pub size: [i32; 2],
    pub height: &'a dyn Fn(i32, i32) -> i32,
    pub wind: Option<[i32; 3]>,
    pub object: &'a dyn Fn(ObjectRef) -> Option<[i32; 3]>,
    pub cell_bits: &'a dyn Fn(ObjectRef, [i32; 3]) -> Option<u32>,
    pub tfl_cell: Option<&'a dyn Fn(i32, i32) -> (u8, bool)>,
    pub tfl_drawn: Option<&'a dyn Fn([i32; 3]) -> bool>,
}

const TFL_CELL_WATER: u8 = 0x10;
const TFL_CELL_SHORE: u8 = 0x08;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LocalMarker {
    pub(super) identifier: i16,
    pub(super) definition: FourCC,
    pub(super) point: [i32; 3],
    pub(super) facing: u16,
    pub(super) group: Option<usize>,
}

const SOUNDS_KEPT: usize = 64;

#[derive(Clone, Debug)]
pub struct LocalProjectiles {
    pub(super) definitions: BTreeMap<FourCC, (LocalDefinition, LocalSequence)>,
    pub(super) of_projectile: BTreeMap<FourCC, FourCC>,
    pub(super) groups: Vec<Option<Group>>,
    pub(super) projectiles: Vec<Option<Projectile>>,
    pub(super) first_free_projectile: usize,
    pub(super) history: Vec<Option<Projectile>>,
    pub(super) random: LocalRandom,
    pub(super) media_effect: Option<(Ambient, u16)>,
    pub(super) splashes: Option<Ambient>,
    pub(super) smoke_groups: [Option<usize>; 3],
    pub(super) flame_groups: [Option<usize>; 5],
    pub(super) mirror_stains: Vec<Option<(MirrorGroup, i16)>>,
    pub(super) stains: Vec<Stain>,
    pub(super) collections: BTreeMap<FourCC, FourCC>,
    pub(super) markers: Vec<LocalMarker>,
    pub(super) group_actions_run: u64,
    pub(super) tick: u32,
    pub(super) sounds: Vec<SequenceSound>,
    pub(super) monster_groups: BTreeMap<u32, usize>,
    pub(super) monster_ambient_groups: BTreeMap<u32, usize>,
    pub(super) rules: Rules,
    pub(super) serial: u32,
    pub(super) view_cells: Option<[i32; 4]>,
    pub(super) generation: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MirrorSurfaceTraits {
    pub has_mirrors: bool,
    pub varies_with_fraction: bool,
    pub depends_on_eye: bool,
    pub uses_region: bool,
}

impl LocalProjectiles {
    pub fn new(seed: u32) -> Self {
        Self {
            definitions: BTreeMap::new(),
            of_projectile: BTreeMap::new(),
            groups: Vec::new(),
            projectiles: Vec::new(),
            first_free_projectile: 0,
            history: Vec::new(),
            random: LocalRandom::new(seed),
            media_effect: None,
            splashes: None,
            smoke_groups: [None; 3],
            flame_groups: [None; 5],
            mirror_stains: Vec::new(),
            stains: Vec::new(),
            collections: BTreeMap::new(),
            markers: Vec::new(),
            group_actions_run: 0,
            tick: 0,
            sounds: Vec::new(),
            monster_groups: BTreeMap::new(),
            monster_ambient_groups: BTreeMap::new(),
            rules: Rules::Myth2,
            serial: 0,
            view_cells: None,
            generation: 0,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn with_rules(seed: u32, rules: Rules) -> Self {
        Self {
            rules,
            ..Self::new(seed)
        }
    }

    pub fn random_mut(&mut self) -> &mut LocalRandom {
        &mut self.random
    }

    pub fn counts(&self) -> (usize, usize) {
        (
            self.projectiles.iter().flatten().count(),
            self.groups.iter().flatten().count(),
        )
    }

    pub fn add_definition(&mut self, definition: LocalDefinition, sequence: LocalSequence) {
        self.definitions
            .insert(definition.tag, (definition, sequence));
    }

    pub fn has_definition(&self, tag: FourCC) -> bool {
        self.definitions.contains_key(&tag)
    }

    #[cfg(test)]
    pub(super) fn active(&self) -> usize {
        self.projectiles.iter().flatten().count()
    }

    #[cfg(test)]
    pub fn group_states(&self) -> Vec<(i16, i16, u8, i16)> {
        self.groups
            .iter()
            .flatten()
            .map(|g| (g.wanted, g.count, g.state as u8, g.timer))
            .collect()
    }

    pub fn new_group(&mut self, new: &NewGroup) -> Option<usize> {
        self.new_group_with_appearance(new, None)
    }

    pub(super) fn new_group_with_appearance(
        &mut self,
        new: &NewGroup,
        object_appearance: Option<(FourCC, i16)>,
    ) -> Option<usize> {
        self.generation = self.generation.wrapping_add(1);
        let &(definition, sequence) = self.definitions.get(&new.definition)?;
        let inherited_permutation = if definition.flags & FLAG_INHERIT_COLOR_TABLE != 0 {
            let lpgr_collection = self
                .collections
                .get(&definition.collection_reference)
                .copied()
                .unwrap_or(definition.collection_reference);
            object_appearance.and_then(|(obj_collection, obj_perm)| {
                (obj_collection == lpgr_collection).then_some(obj_perm)
            })
        } else {
            None
        };
        let index = match self.groups.iter().position(Option::is_none) {
            Some(i) => i,
            None if self.groups.len() < MAX_GROUPS => {
                self.groups.push(None);
                self.groups.len() - 1
            }
            None => return None,
        };
        let r = &mut self.random;
        let wanted = range16(r, definition.count);
        let mut start_period = 0;
        if definition.flags & FLAG_START_PERIOD != 0 {
            start_period = range16(r, definition.start_period);
        }
        let mut on_duration = 0;
        if definition.flags & FLAG_ON_DURATION != 0 {
            on_duration = range32(r, definition.on_duration);
        }
        let mut end_period = 0;
        if definition.flags & FLAG_END_PERIOD != 0 {
            end_period = range16(r, definition.end_period);
        }
        let mut center = new.point;
        center[2] = center[2].wrapping_add(i32::from(definition.height));
        self.groups[index] = Some(Group {
            definition,
            sequence,
            center,
            central: new.central,
            target: new.target,
            state: GroupState::Starting,
            timer: 0,
            wanted,
            count: 0,
            on_duration,
            start_period,
            end_period,
            opacity: new.opacity,
            facing: new.facing,
            visible: false,
            scale_x: -1,
            scale_y: -1,
            drawn_opacity: 0xffff,
            mirrored: false,
            stains: false,
            identifier: None,
            bounds: [center[0], center[1], center[0], center[1]],
            inherited_permutation,
        });
        if definition.flags & FLAG_START_PERIOD == 0 && self.rules == Rules::Myth2 {
            self.spawn(index, wanted);
        }
        Some(index)
    }

    fn spawn(&mut self, index: usize, target: i16) {
        self.spawn_into(index, target, None);
    }

    fn spawn_into(&mut self, index: usize, target: i16, mut bucket: Option<&mut Vec<usize>>) {
        let Some(g) = self.groups[index] else {
            return;
        };
        let missing = i32::from(target) - i32::from(g.count);
        if missing <= 0 {
            return;
        }
        let d = &g.definition;
        let tfl = self.rules == Rules::Tfl;
        for made in 0..missing {
            let r = &mut self.random;
            let motion = match d.physics {
                None => {
                    let speed = range32(r, d.outward);
                    let angle = if d.flags & FLAG_EVEN_ANGLES != 0 {
                        ((made << 16) / missing) as u16
                    } else {
                        r.next_u16()
                    };
                    let [x, y] = ring_point(angle, speed);
                    Motion::at_rest([x, y, 0], 0)
                }
                Some(p) => {
                    if tfl && d.outward.1 > 0 {
                        r.next_u16();
                    }
                    match p {
                        LocalPhysics::Drift(p) => start_drift(r, &g, &p),
                        LocalPhysics::Converge(p) => start_converge(r, d, &p, tfl),
                        LocalPhysics::Orbit(p) => {
                            let even = (d.flags & FLAG_EVEN_ANGLES != 0 && !tfl)
                                .then(|| ((made << 16) / missing) as u16);
                            start_orbit(r, d.outward, &p, even)
                        }
                        LocalPhysics::Wave(p) => start_wave(r, d.outward, &p),
                        LocalPhysics::Pull(_) => {
                            let speed = range32(r, d.outward);
                            let [x, y] = ring_point(r.next_u16(), speed);
                            Motion::at_rest([x, y, 0], arctangent(0, 0))
                        }
                    }
                }
            };
            if let Some(at) = self.new_projectile(index, motion)
                && let Some(b) = bucket.as_deref_mut()
            {
                b.push(at);
            }
        }
    }

    pub(super) fn new_projectile(&mut self, group: usize, motion: Motion) -> Option<usize> {
        let start = self.first_free_projectile.min(self.projectiles.len());
        let at = match self.projectiles[start..].iter().position(Option::is_none) {
            Some(rel) => {
                let idx = start + rel;
                self.first_free_projectile = idx + 1;
                idx
            }
            None if self.projectiles.len() < MAX_PROJECTILES => {
                let idx = self.projectiles.len();
                self.projectiles.push(None);
                self.history.push(None);
                self.first_free_projectile = idx + 1;
                idx
            }
            None => {
                self.first_free_projectile = self.projectiles.len();
                return None;
            }
        };
        let g = self.groups[group].as_mut()?;
        let (d, s, stains) = (g.definition, g.sequence, g.stains);
        let r = &mut self.random;
        let speed = range16(r, d.speed);
        let ticks_per_frame = ((i32::from(s.ticks_per_frame) * i32::from(speed)) >> 8).max(1);
        let (mut frame, mut tick) = (0, 0);
        if d.flags & FLAG_FIRST_FRAME == 0 {
            if s.frames >= 1 {
                frame = ((i32::from(s.frames) * i32::from(r.next_u16())) >> 16) as i16;
            }
            if s.ticks_per_frame > 0 {
                tick = ((i32::from(s.ticks_per_frame) * i32::from(r.next_u16())) >> 16) as i16;
            }
        }
        let scale = range16(r, d.scale);
        let permutation = match g.inherited_permutation {
            Some(p) => p,
            None => match self.rules {
                Rules::Myth2 => (i32::from(r.next_u16()) % i32::from(s.permutations.max(1))) as i16,
                Rules::Tfl => 0,
            },
        };
        let (mut age, mut lifetime) = (0, 0);
        if d.flags & FLAG_LIFETIME != 0 {
            age = 0;
            lifetime = match self.rules {
                Rules::Tfl if d.lifetime.1 != 0 => d
                    .lifetime
                    .0
                    .wrapping_add(((u32::from(r.next_u16()) * d.lifetime.1 as u32) >> 16) as i32),
                _ => range32(r, d.lifetime),
            };
        }
        let serial = self.serial;
        self.serial = self.serial.wrapping_add(1);
        g.count += 1;
        self.history[at] = None;
        self.projectiles[at] = Some(Projectile {
            group,
            velocity: motion.velocity,
            period: motion.period,
            clock: motion.clock,
            rising: 0,
            relative: motion.relative,
            world: None,
            facing: motion.facing,
            scale,
            frame,
            tick,
            ticks_per_frame: ticks_per_frame as i16,
            permutation,
            age,
            lifetime,
            serial,
        });
        if stains {
            self.stain_at_mirrors(group, &d, motion.relative);
        }
        Some(at)
    }

    fn stain_at_mirrors(&mut self, group: usize, d: &LocalDefinition, relative: [i32; 3]) {
        if d.stain_sequence == -1 {
            return;
        }
        let Some(&collection) = self.collections.get(&d.collection_reference) else {
            return;
        };
        for at in 0..self.mirror_stains.len() {
            let Some((mirror, left)) = self.mirror_stains[at] else {
                continue;
            };
            if left <= 0 || self.mirror_group(&mirror) != Some(group) {
                continue;
            }
            let random = self.random.next_u16();
            self.stains.push(Stain {
                collection,
                sequence: d.stain_sequence,
                point: [
                    mirror.point[0].wrapping_add(relative[0]),
                    mirror.point[1].wrapping_add(relative[1]),
                    0,
                ],
                random,
            });
            self.mirror_stains[at] = Some((mirror, left - 1));
        }
    }

    pub fn take_stains(&mut self) -> Vec<Stain> {
        std::mem::take(&mut self.stains)
    }

    pub(super) fn follow_mirrors(&mut self, mirrors: &[Option<MirrorGroup>]) {
        let same = |a: &MirrorGroup, b: &MirrorGroup| {
            (a.flame, a.slot, a.point) == (b.flame, b.slot, b.point)
        };
        self.mirror_stains.resize(mirrors.len(), None);
        for (kept, mirror) in self.mirror_stains.iter_mut().zip(mirrors) {
            *kept = mirror.map(|m| {
                let left = kept
                    .filter(|(k, _)| same(k, &m))
                    .map_or(7, |(_, left)| left);
                (m, left)
            });
        }
    }

    fn delete_projectile(&mut self, at: usize) {
        let Some(p) = self.projectiles[at].take() else {
            return;
        };
        self.history[at] = None;
        self.first_free_projectile = self.first_free_projectile.min(at);
        let Some(g) = self.groups[p.group].as_mut() else {
            return;
        };
        g.count -= 1;
        let flags = g.definition.flags;
        if flags & FLAG_ONE_SHOT != 0 {
            g.wanted -= 1;
        }
        if flags & 0x10081 == 0x10001
            && g.count == 0
            && g.wanted == 0
            && g.state != GroupState::Ending
        {
            g.state = GroupState::Ending;
            g.timer = 0;
        }
    }

    pub(super) fn delete_group(&mut self, index: usize) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(id) = self.groups[index].and_then(|g| g.identifier)
            && let Some(m) = self.markers.iter_mut().find(|m| m.identifier == id)
        {
            m.group = None;
        }
        self.monster_groups.retain(|_, g| *g != index);
        self.monster_ambient_groups.retain(|_, g| *g != index);
        if self.media_effect.is_some_and(|(a, _)| a.group == index) {
            self.media_effect = None;
        }
        if self.splashes.is_some_and(|a| a.group == index) {
            self.splashes = None;
        }
        for slot in &mut self.smoke_groups {
            if *slot == Some(index) {
                *slot = None;
            }
        }
        for slot in &mut self.flame_groups {
            if *slot == Some(index) {
                *slot = None;
            }
        }
        for at in 0..self.projectiles.len() {
            if self.projectiles[at].is_some_and(|p| p.group == index) {
                self.projectiles[at] = None;
                self.history[at] = None;
                self.first_free_projectile = self.first_free_projectile.min(at);
            }
        }
        self.groups[index] = None;
    }

    fn move_group_slots(&mut self, index: usize, point: [i32; 3], slots: &[usize]) {
        let Some(g) = self.groups[index].as_mut() else {
            return;
        };
        let mut to = point;
        to[2] = to[2].wrapping_add(i32::from(g.definition.height));
        let delta = [0, 1, 2].map(|i| g.center[i].wrapping_sub(to[i]));
        g.center = to;
        if g.definition.flags & FLAG_FOLLOW != 0 {
            return;
        }
        for &at in slots {
            if let Some(p) = self.projectiles[at].as_mut() {
                for (r, d) in p.relative.iter_mut().zip(delta) {
                    *r = r.wrapping_add(d);
                }
            }
        }
    }

    fn group_clock(&mut self, index: usize, ticks: i32) -> Option<(i16, bool)> {
        let g = self.groups[index].as_mut()?;
        let d = g.definition;
        let flags = d.flags;
        let mut count = g.wanted;
        let opacity_in = u32::from(g.opacity);
        g.scale_x = -1;
        g.scale_y = -1;
        let lerp = |a: i16, b: i16, t: i32| -> i16 {
            a.wrapping_add(((i32::from(b.wrapping_sub(a)) * t) >> 16) as i16)
        };
        let mut factor: u32 = 0xffff;
        match g.state {
            GroupState::On => {
                if flags & FLAG_ON_DURATION != 0 {
                    g.on_duration -= ticks;
                    if g.on_duration < 0 {
                        g.state = GroupState::Ending;
                        g.timer = 0;
                    }
                }
            }
            GroupState::Starting => {
                g.timer = g.timer.wrapping_add(ticks as i16);
                if flags & FLAG_START_PERIOD == 0 || g.start_period <= g.timer {
                    g.state = GroupState::On;
                    g.timer = 0;
                    g.drawn_opacity = ((opacity_in * 0xffff) >> 16) as u16;
                    return Some((count, false));
                }
                let t = (i32::from(g.timer as u16) << 16) / i32::from(g.start_period);
                if flags & FLAG_START_OPACITY != 0 {
                    factor = 0xffff - (!(t as u32) & 0xffff);
                }
                if flags & FLAG_START_COUNT != 0 {
                    count = ((i32::from(count) * t) >> 16) as i16;
                }
                if flags & FLAG_START_SCALE_X != 0 {
                    g.scale_x = lerp(d.start_scale[0].0, d.start_scale[0].1, t);
                }
                if flags & FLAG_START_SCALE_Y != 0 {
                    g.scale_y = lerp(d.start_scale[1].0, d.start_scale[1].1, t);
                }
            }
            GroupState::Ending => {
                g.timer = g.timer.wrapping_add(ticks as i16);
                let t = if flags & FLAG_END_PERIOD == 0 {
                    None
                } else if flags & FLAG_END_WHEN_EMPTY == 0 {
                    if g.end_period == 0 {
                        Some(0)
                    } else if g.end_period <= g.timer {
                        None
                    } else {
                        Some((i32::from(g.timer as u16) << 16) / i32::from(g.end_period))
                    }
                } else if g.end_period != 0 {
                    if g.count == 0 || g.end_period <= g.timer {
                        None
                    } else {
                        Some((i32::from(g.timer as u16) << 16) / i32::from(g.end_period))
                    }
                } else if g.count == 0 {
                    None
                } else {
                    Some(0)
                };
                let Some(t) = t else {
                    self.delete_group(index);
                    return Some((count, true));
                };
                if flags & FLAG_END_OPACITY != 0 {
                    factor = !(t as u32) & 0xffff;
                }
                if flags & FLAG_END_NONE != 0 {
                    count = 0;
                } else if flags & FLAG_END_COUNT != 0 {
                    count = ((i32::from(count) * t) >> 16) as i16;
                }
                if flags & FLAG_END_SCALE_X != 0 {
                    g.scale_x = lerp(d.end_scale[0].0, d.end_scale[0].1, t);
                }
                if flags & FLAG_END_SCALE_Y != 0 {
                    g.scale_y = lerp(d.end_scale[1].0, d.end_scale[1].1, t);
                }
            }
        }
        g.drawn_opacity = ((opacity_in * factor) >> 16) as u16;
        Some((count, false))
    }

    pub fn update(&mut self, ticks: i32, world: &LocalWorld<'_>) {
        self.generation = self.generation.wrapping_add(1);
        let ticks = ticks.clamp(0, 6);
        let mut by_group: Vec<Vec<usize>> = vec![Vec::new(); self.groups.len()];
        for (at, p) in self.projectiles.iter().enumerate() {
            if let Some(p) = p
                && let Some(bucket) = by_group.get_mut(p.group)
            {
                bucket.push(at);
            }
        }
        for index in 0..self.groups.len() {
            let Some(g) = self.groups[index] else {
                continue;
            };
            let bucket = &mut by_group[index];
            let mut unseen = false;
            if let Some(central) = g.central {
                match (world.object)(central) {
                    Some(point) => {
                        self.move_group_slots(index, point, bucket);
                        if let Some(bits) = (world.cell_bits)(central, point) {
                            let g = self.groups[index].as_mut().expect("group");
                            g.opacity = match bits {
                                b if b & 1 == 0 => 0,
                                b if b & 2 == 0 => 0x8000,
                                _ => 0xffff,
                            };
                            unseen = bits & 1 == 0;
                            if unseen && g.definition.flags & FLAG_UPDATE_UNSEEN == 0 {
                                g.visible = false;
                                g.scale_x = -1;
                                g.scale_y = -1;
                                g.drawn_opacity = 0;
                                let center = g.center;
                                for &at in bucket.iter() {
                                    if let Some(p) = self.projectiles[at].as_mut() {
                                        p.world = Some(
                                            [0, 1, 2]
                                                .map(|i| center[i].wrapping_add(p.relative[i])),
                                        );
                                    }
                                }
                                continue;
                            }
                        }
                    }
                    None => {
                        let g = self.groups[index].as_mut().expect("group");
                        if g.state != GroupState::Ending {
                            g.state = GroupState::Ending;
                            g.timer = 0;
                        }
                    }
                }
            }
            let meets = self.meets_view(&g);
            if !meets && g.definition.flags & FLAG_UPDATE_UNSEEN == 0 {
                if let Some(g) = self.groups[index].as_mut() {
                    g.visible = false;
                }
                continue;
            }
            let Some((target, deleted)) = self.group_clock(index, ticks) else {
                continue;
            };
            if deleted {
                continue;
            }
            if self.rules == Rules::Tfl
                && let Some(g) = self.groups[index].as_mut()
            {
                g.bounds = [g.center[0], g.center[1], g.center[0], g.center[1]];
            }
            let (runs, step) = if g.definition.flags & FLAG_TICK_BY_TICK != 0 {
                (ticks, 1)
            } else {
                (1, ticks)
            };
            let mut ordered_for_tfl = false;
            for _ in 0..runs {
                let before = bucket.len();
                self.spawn_into(index, target, Some(bucket));
                let spawned = bucket.len() > before;
                if self.rules == Rules::Tfl {
                    if !ordered_for_tfl || spawned {
                        bucket.sort_unstable_by_key(|&at| {
                            std::cmp::Reverse(self.projectiles[at].map_or(0, |p| p.serial))
                        });
                        ordered_for_tfl = true;
                    }
                } else if spawned {
                    bucket.sort_unstable();
                }
                for &at in bucket.iter() {
                    self.update_projectile(at, step, world);
                }
                bucket.retain(|&at| self.projectiles[at].is_some());
            }
            let Some(g) = self.groups[index].as_mut() else {
                continue;
            };
            g.visible = !g.mirrored && !unseen && meets;
            let (center, visible) = (g.center, g.visible);
            for &at in bucket.iter() {
                if let Some(p) = self.projectiles[at].as_mut() {
                    p.world = Some([0, 1, 2].map(|i| center[i].wrapping_add(p.relative[i])));
                }
            }
            if visible {
                self.tfl_draws(index, bucket, world);
            }
        }
    }

    fn tfl_draws(&mut self, index: usize, slots: &[usize], world: &LocalWorld<'_>) {
        let (Some(drawn), Some(cell)) = (world.tfl_drawn, world.tfl_cell) else {
            return;
        };
        let Some(g) = self.groups[index].as_ref() else {
            return;
        };
        let flags = g.definition.flags;
        let media = flags & FLAG_MEDIA_SURFACE != 0;
        for &at in slots {
            let Some(w) = self.projectiles[at].and_then(|p| p.world) else {
                continue;
            };
            let z = if media { 0 } else { w[2] };
            let above = if media || flags & FLAG_BELOW_GROUND != 0 {
                0
            } else {
                z - i32::from((world.height)(w[0], w[1]) as i16)
            };
            if above < 0 {
                continue;
            }
            if !media && drawn([w[0], w[1], z]) {
                self.random.next_u16();
            }
            if flags & (FLAG_REFLECTED | FLAG_MEDIA_SURFACE) != 0
                && cell(w[0], w[1]).0 & 0x38 != 0
                && drawn([w[0], w[1], if z > 0 { -z } else { z }])
            {
                self.random.next_u16();
            }
        }
    }

    fn meets_view(&self, g: &Group) -> bool {
        let (Rules::Tfl, Some([c0, c1, r0, r1])) = (self.rules, self.view_cells) else {
            return true;
        };
        let b = g.bounds;
        (b[2] >> 10).min(c1) >= (b[0] >> 10).max(c0) && (b[3] >> 10).min(r1) >= (b[1] >> 10).max(r0)
    }

    pub fn set_view_cells(&mut self, cells: Option<[i32; 4]>) {
        self.view_cells = cells;
    }

    fn grow_bounds(&mut self, group: usize, [x, y]: [i32; 2]) {
        if self.rules != Rules::Tfl {
            return;
        }
        if let Some(g) = self.groups[group].as_mut() {
            let b = &mut g.bounds;
            *b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        }
    }

    fn update_projectile(&mut self, at: usize, ticks: i32, world: &LocalWorld<'_>) {
        let Some(mut p) = self.projectiles[at] else {
            return;
        };
        let Some(g) = self.groups[p.group] else {
            return;
        };
        let d = g.definition;
        let (check_ground, on_map, point) = if let Some(ph) = d.physics {
            match ph {
                LocalPhysics::Orbit(ph) => move_orbit(&mut p, &ph, ticks, self.rules == Rules::Tfl),
                LocalPhysics::Wave(ph) => move_wave(&mut p, &ph, ticks),
                LocalPhysics::Converge(ph) => move_converge(&mut p, &ph, ticks),
                LocalPhysics::Pull(ph) => {
                    let height = |x: i32, y: i32| match world.tfl_cell {
                        Some(cell) => {
                            let (bits, pixel) = cell(x, y);
                            if bits & TFL_CELL_WATER != 0 || (bits & TFL_CELL_SHORE != 0 && pixel) {
                                0
                            } else {
                                (world.height)(x, y)
                            }
                        }
                        None => (world.height)(x, y),
                    };
                    move_pull(&mut p, &ph, ticks, g.center, &height)
                }
                LocalPhysics::Drift(ph) => {
                    let r = &mut self.random;
                    let jitter = |r: &mut LocalRandom, a: i32| {
                        range32(r, (a.wrapping_neg() >> 8, a.wrapping_mul(2) >> 8))
                            .wrapping_mul(0x100)
                    };
                    let (dx, dy, dz) = (
                        jitter(r, ph.jitter[0]),
                        jitter(r, ph.jitter[1]),
                        jitter(r, ph.jitter[2]),
                    );
                    let mut ax = ph.acceleration[0].wrapping_add(dx);
                    let mut ay = ph.acceleration[1].wrapping_add(dy);
                    let az = ph.acceleration[2].wrapping_add(dz);
                    if ph.flags & 2 != 0 {
                        let (x, y) = (i32::from((ax >> 8) as i16), i32::from((ay >> 8) as i16));
                        let m = short_speed(isqrt((x * x + y * y) as u32));
                        let i = trig_index(arctangent(x, y).wrapping_add(g.facing));
                        let trig = trig_tables();
                        ax = (i32::from(trig.cosine[i]).wrapping_mul(m) >> 14) << 8;
                        ay = (i32::from(trig.sine[i]).wrapping_mul(m) >> 14) << 8;
                    }
                    p.velocity[2] = p.velocity[2].wrapping_add(az.wrapping_mul(ticks));
                    p.velocity[0] = p.velocity[0].wrapping_add(ax.wrapping_mul(ticks));
                    p.velocity[1] = p.velocity[1].wrapping_add(ay.wrapping_mul(ticks));
                    p.facing = arctangent(p.velocity[0] >> 16, p.velocity[1] >> 16);
                    let wind = world.wind.filter(|_| d.flags & FLAG_WIND != 0);
                    for i in 0..3 {
                        let v = p.velocity[i].wrapping_add(wind.map_or(0, |w| w[i]));
                        p.relative[i] = (v.wrapping_mul(ticks) >> 16).wrapping_add(p.relative[i]);
                    }
                }
            }
            let point = [0, 1, 2].map(|i| p.relative[i].wrapping_add(g.center[i]));
            let on_map = point[0] >= 0
                && point[0] < world.size[0]
                && point[1] >= 0
                && point[1] < world.size[1];
            self.grow_bounds(
                p.group,
                [0, 1].map(|i| point[i].clamp(0, world.size[i] - 1)),
            );
            (true, on_map, point)
        } else {
            self.grow_bounds(
                p.group,
                [0, 1].map(|i| p.relative[i].wrapping_add(g.center[i])),
            );
            (false, true, [0; 3])
        };
        let mut delete = !on_map;
        if d.flags & (FLAG_LIFETIME | FLAG_DELETE_ON_WRAP) != 0 {
            p.age += ticks;
            if on_map && d.flags & FLAG_LIFETIME != 0 && p.lifetime < p.age {
                delete = true;
            }
        }
        if check_ground && on_map && !delete && d.flags & FLAG_GROUND != 0 {
            let ground = (world.height)(point[0], point[1]);
            let on_media = world.tfl_cell.is_some_and(|cell| {
                let (bits, pixel) = cell(point[0], point[1]);
                bits & (TFL_CELL_WATER | TFL_CELL_SHORE) != 0 && pixel
            });
            if point[2] < ground || (on_media && point[2] < 0) {
                delete = true;
            }
        }
        if !delete && d.flags & FLAG_NO_ANIMATION == 0 {
            delete =
                self.animate_and_sound(&mut p, &g, ticks) && d.flags & FLAG_DELETE_ON_WRAP != 0;
        }
        self.projectiles[at] = Some(p);
        if delete {
            self.delete_projectile(at);
        }
    }

    fn animate_and_sound(&mut self, p: &mut Projectile, g: &Group, ticks: i32) -> bool {
        let mut wrapped = false;
        for _ in 0..ticks {
            let tick = animate(p, &g.sequence);
            wrapped |= tick.wrapped;
            let sounds = AnimSounds {
                sequence: g.definition.sequence,
                first: tick.first && !tick.wrapped && !tick.key && g.sequence.sounds[0],
                key: tick.key && g.sequence.sounds[1],
                last: tick.wrapped && !tick.key && g.sequence.sounds[2],
            };
            if (sounds.first || sounds.key || sounds.last) && self.sounds.len() < SOUNDS_KEPT {
                let collection = g.definition.collection_reference;
                self.sounds.push(SequenceSound {
                    tick: self.tick,
                    object: -1,
                    identifier: -1,
                    collection: self
                        .collections
                        .get(&collection)
                        .copied()
                        .unwrap_or(collection),
                    sounds,
                    world: p.world.unwrap_or([0; 3]),
                    request_flags: 0,
                    velocity: [0; 3],
                });
            }
        }
        wrapped
    }

    pub fn take_sounds(&mut self) -> Vec<SequenceSound> {
        std::mem::take(&mut self.sounds)
    }

    pub fn record_history(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        for (h, p) in self.history.iter_mut().zip(&self.projectiles) {
            *h = p.filter(|p| p.world.is_some());
        }
    }

    #[cfg(test)]
    pub fn surfaces(&self, fraction: i32, scene: &SurfaceView<'_>) -> Vec<LocalSurface> {
        let mut out = Vec::new();
        self.surfaces_into(fraction, scene, &mut out);
        out
    }

    pub fn surfaces_into(
        &self,
        fraction: i32,
        scene: &SurfaceView<'_>,
        out: &mut Vec<LocalSurface>,
    ) {
        out.clear();
        self.non_mirror_surfaces_into(fraction, scene, out);
        self.mirror_surfaces(fraction, scene, out);
    }

    pub fn non_mirror_surfaces_into(
        &self,
        fraction: i32,
        scene: &SurfaceView<'_>,
        out: &mut Vec<LocalSurface>,
    ) {
        for (live, history) in self.projectiles.iter().zip(&self.history) {
            let Some(live) = live else { continue };
            let Some(live_world) = live.world else {
                continue;
            };
            let Some(g) = self.groups[live.group].as_ref() else {
                continue;
            };
            if !g.visible {
                continue;
            }
            if g.definition.flags & FLAG_MEDIA_SURFACE != 0
                && !match self.rules {
                    Rules::Myth2 => scene
                        .region
                        .is_some_and(|r| in_cell_region(r, live_world[0] >> 9, live_world[1] >> 9)),
                    Rules::Tfl => (scene.reflective)(live_world[0], live_world[1]),
                }
            {
                continue;
            }
            let (drawn, mut world) = interpolated(live, history.as_ref(), live_world, fraction);
            if g.definition.flags & FLAG_MEDIA_SURFACE != 0 {
                world[2] = (scene.media_height)(world[0], world[1]);
            }
            let draw = SurfaceDraw {
                group: g,
                live,
                drawn: &drawn,
                world,
                opacity: g.drawn_opacity,
                scale: (g.scale_x, g.scale_y),
            };
            out.extend(surface(draw, scene, false));
            if reflected_at(self.rules, g, live_world, scene) {
                out.extend(surface(draw, scene, true));
            }
        }
    }

    pub fn mirror_surface_traits(&self, mirrors: &[Option<MirrorGroup>]) -> MirrorSurfaceTraits {
        let mut traits = MirrorSurfaceTraits::default();
        if !mirrors.iter().any(Option::is_some) {
            return traits;
        }
        traits.has_mirrors = true;
        for group_idx in self
            .smoke_groups
            .iter()
            .chain(self.flame_groups.iter())
            .flatten()
        {
            if let Some(g) = self.groups[*group_idx].as_ref() {
                if !g.sequence.stored_view && g.sequence.views > 1 {
                    traits.depends_on_eye = true;
                }
                if g.definition.flags & FLAG_REFLECTED != 0 {
                    traits.uses_region = true;
                }
            }
        }
        for (at, p) in self.projectiles.iter().enumerate() {
            let Some(live) = p else {
                continue;
            };
            let is_mirror_template = self.smoke_groups.contains(&Some(live.group))
                || self.flame_groups.contains(&Some(live.group));
            if !is_mirror_template {
                continue;
            }
            if let Some(h) = self.history[at].as_ref()
                && h.world.is_some()
            {
                if h.scale != live.scale {
                    traits.varies_with_fraction = true;
                    break;
                }
                if traits.depends_on_eye && h.facing != live.facing {
                    traits.varies_with_fraction = true;
                    break;
                }
            }
        }
        traits
    }

    pub fn mirror_surfaces_into(
        &self,
        fraction: i32,
        scene: &SurfaceView<'_>,
        out: &mut Vec<LocalSurface>,
    ) {
        self.mirror_surfaces(fraction, scene, out);
    }

    fn mirror_surfaces(&self, fraction: i32, scene: &SurfaceView<'_>, out: &mut Vec<LocalSurface>) {
        if !scene.mirrors.iter().any(Option::is_some) {
            return;
        }
        let mut smoke_slots: [Vec<(usize, Projectile)>; 3] = Default::default();
        let mut flame_slots: [Vec<(usize, Projectile)>; 5] = Default::default();
        for (at, p) in self.projectiles.iter().enumerate() {
            let Some(live) = p else {
                continue;
            };
            let Some(live_world) = live.world else {
                continue;
            };
            if let Some(s) = self
                .smoke_groups
                .iter()
                .position(|&g| g == Some(live.group))
            {
                let (drawn, _) =
                    interpolated(live, self.history[at].as_ref(), live_world, fraction);
                smoke_slots[s].push((at, drawn));
            } else if let Some(s) = self
                .flame_groups
                .iter()
                .position(|&g| g == Some(live.group))
            {
                let (drawn, _) =
                    interpolated(live, self.history[at].as_ref(), live_world, fraction);
                flame_slots[s].push((at, drawn));
            }
        }
        for mirror in scene.mirrors.iter().flatten() {
            let Some(index) = self.mirror_group(mirror) else {
                continue;
            };
            let Some(g) = self.groups[index].as_ref() else {
                continue;
            };
            if g.definition.flags & FLAG_MEDIA_SURFACE != 0 {
                continue;
            }
            let slot = usize::from(mirror.slot);
            let slots = if mirror.flame {
                &flame_slots[slot]
            } else {
                &smoke_slots[slot]
            };
            for &(at, drawn) in slots {
                let Some(live) = self.projectiles[at].as_ref() else {
                    continue;
                };
                let world = [0, 1, 2].map(|i| mirror.point[i].wrapping_add(live.relative[i]));
                let draw = SurfaceDraw {
                    group: g,
                    live,
                    drawn: &drawn,
                    world,
                    opacity: mirror.strength as u16,
                    scale: (-1, -1),
                };
                if let Some(s) = surface(draw, scene, false) {
                    out.push(s);
                }
                if reflected_at(self.rules, g, world, scene)
                    && let Some(s) = surface(draw, scene, true)
                {
                    out.push(s);
                }
            }
        }
    }

    fn mirror_group(&self, mirror: &MirrorGroup) -> Option<usize> {
        let slot = usize::from(mirror.slot);
        if mirror.flame {
            *self.flame_groups.get(slot)?
        } else {
            *self.smoke_groups.get(slot)?
        }
    }
}

fn reflected_at(rules: Rules, g: &Group, at: [i32; 3], scene: &SurfaceView<'_>) -> bool {
    let (col, row) = (at[0] >> 9, at[1] >> 9);
    g.definition.flags & FLAG_REFLECTED != 0
        && g.definition.flags & FLAG_MEDIA_SURFACE == 0
        && (rules == Rules::Tfl || scene.region.is_some_and(|r| in_cell_region(r, col, row)))
        && (scene.reflective)(at[0], at[1])
}

fn interpolated(
    live: &Projectile,
    history: Option<&Projectile>,
    live_world: [i32; 3],
    fraction: i32,
) -> (Projectile, [i32; 3]) {
    let mut drawn = *live;
    let mut world = live_world;
    if let Some(h) = history.filter(|_| fraction <= 0xffff)
        && let Some(from) = h.world
    {
        world = [0, 1, 2].map(|i| {
            from[i] + ((i64::from(live_world[i] - from[i]) * i64::from(fraction)) >> 16) as i32
        });
        let turn = signed_angular_difference(h.facing, live.facing);
        drawn.facing = h.facing.wrapping_add(((turn * fraction) >> 16) as u16);
        drawn.scale = h
            .scale
            .wrapping_add(((i32::from(live.scale - h.scale) * fraction) >> 16) as i16);
        if fraction <= 0x7fff {
            drawn.frame = h.frame;
            drawn.tick = h.tick;
            drawn.ticks_per_frame = h.ticks_per_frame;
            drawn.age = h.age;
            drawn.permutation = h.permutation;
        }
    }
    (drawn, world)
}

#[derive(Clone, Copy)]
struct SurfaceDraw<'a> {
    group: &'a Group,
    live: &'a Projectile,
    drawn: &'a Projectile,
    world: [i32; 3],
    opacity: u16,
    scale: (i16, i16),
}

fn surface(
    draw: SurfaceDraw<'_>,
    scene: &SurfaceView<'_>,
    reflection: bool,
) -> Option<LocalSurface> {
    let SurfaceDraw {
        group: g,
        live,
        drawn,
        world,
        opacity,
        scale: (scale_x, scale_y),
    } = draw;
    let flags = g.definition.flags;
    let media_surface = flags & FLAG_MEDIA_SURFACE != 0;
    let above_ground = if media_surface || flags & FLAG_BELOW_GROUND != 0 {
        0
    } else {
        world[2] - (scene.height)(world[0], world[1])
    };
    if above_ground < 0 {
        return None;
    }
    let eye = scene.eye;
    let s = &g.sequence;
    let view = if s.stored_view || s.views <= 1 {
        0
    } else {
        let a = arctangent(eye[0] - world[0], eye[1] - world[1]);
        let u = u32::from(a.wrapping_sub(drawn.facing));
        let v = ((u * s.views as u32 + 0x8000) >> 16) as i16;
        if v == s.views { 0 } else { v }
    };
    let opacity = u32::from(opacity);
    let elapsed = i32::from(live.frame) * i32::from(live.ticks_per_frame) + i32::from(live.tick);
    let total = i32::from(s.frames) * i32::from(live.ticks_per_frame);
    let ratio = |n: i32, of: i32| ((n << 16) / of) as u32 & 0xffff;
    let full = (opacity * 0xffff) >> 16;
    let alpha = match g.definition.transfer {
        1 if live.age < live.lifetime => (ratio(live.age, live.lifetime) * opacity) >> 16,
        2 if elapsed < total => (ratio(elapsed, total) * opacity) >> 16,
        3 if live.age < live.lifetime => {
            ((!ratio(live.age, live.lifetime) & 0xffff) * opacity) >> 16
        }
        3 => 0,
        4 if elapsed < total => ((!ratio(elapsed, total) & 0xffff) * opacity) >> 16,
        4 => 0,
        _ => full,
    };
    let alpha = if media_surface || reflection {
        (alpha * u32::from(!scene.media_transparency)) >> 16
    } else {
        alpha
    };
    let scale = |v: i16| if v == -1 { drawn.scale } else { v };
    Some(LocalSurface {
        collection_reference: g.definition.collection_reference,
        sequence: g.definition.sequence,
        frame: drawn.frame,
        view,
        world,
        above_ground,
        facing: drawn.facing,
        transparency: !(alpha as u16),
        scale_x: scale(scale_x),
        scale_y: scale(scale_y),
        velocity: drawn.velocity.map(|v| (v >> 16) as i16),
        permutation: drawn.permutation,
        media_surface,
        reflection: reflection.then(|| (scene.media_height)(world[0], world[1]) as i16),
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct FrameTick {
    first: bool,
    key: bool,
    wrapped: bool,
}

fn animate(p: &mut Projectile, s: &LocalSequence) -> FrameTick {
    let mut out = FrameTick::default();
    let period = p.ticks_per_frame;
    if period == 0 {
        return out;
    }
    let advance = if p.frame == 0 && p.tick == 0 {
        out.first = true;
        p.tick = 1;
        period == 1
    } else if p.tick < period {
        p.tick += 1;
        p.tick >= period
    } else {
        p.tick = 1;
        period == 1
    };
    if advance {
        p.frame += 1;
        if p.frame >= s.frames {
            p.frame = s.loop_frame;
            out.wrapped = true;
        }
        out.key = p.frame == s.key_frame;
    }
    out
}
