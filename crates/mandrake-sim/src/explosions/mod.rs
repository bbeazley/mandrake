use mandrake_common::FourCC;
use mandrake_common::game_options;
use mandrake_math::Fixed16;
use mandrake_tag::DamageDefinition;

use crate::Simulation;
use crate::combat::{CombatEvent, damage_object, damage_object_draws, kill_code};
use crate::draw_site;
use crate::engine_rng::Unmodelled;

pub fn distance3d(a: [i32; 3], b: [i32; 3]) -> i32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    if d.iter().any(|&c| !(-0x7fff..=0x7ffe).contains(&c)) {
        return 0x7fff;
    }
    let s = d
        .iter()
        .fold(0u32, |s, &c| s.wrapping_add(c.wrapping_mul(c) as u32));
    crate::projectiles::isqrt(s)
}

pub fn explosion_scale(d: i16, radius: i16) -> i16 {
    if radius == 0 {
        return 0x100;
    }
    let three_quarters = i32::from(d.wrapping_sub(d >> 2));
    let v = 0x100 - ((three_quarters << 8) / i32::from(radius));
    (v as i16).max(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VictimObject {
    Unit(u32),
    Scenery(usize),
    Flight(u32),
    Dormant(i32),
    Marker(i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Victim {
    pub object: VictimObject,
    pub index: i32,
    pub identifier: i16,
    pub kind: u8,
    pub distance: i16,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ScanObject {
    pub(super) object: VictimObject,
    pub(super) index: i32,
    pub(super) identifier: i16,
    pub(super) kind: u8,
    pub(super) position: [i32; 3],
    pub(super) flags: u32,
    pub(super) undamaged: bool,
    pub(super) link: u64,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum ScanScope {
    #[cfg_attr(not(any(feature = "identity-checks", test)), expect(dead_code))]
    All,
    Cells {
        x: (i32, i32),
        y: (i32, i32),
    },
    #[cfg_attr(not(any(feature = "identity-checks", test)), expect(dead_code))]
    Cell(i32, i32),
    One(VictimObject),
}

impl ScanScope {
    pub(super) fn kind(self, object: VictimObject) -> bool {
        match self {
            Self::One(o) => o == object,
            _ => true,
        }
    }

    pub(super) fn cell(self, x: i32, y: i32) -> bool {
        let (x, y) = (x >> 9, y >> 9);
        match self {
            Self::Cells {
                x: (x0, x1),
                y: (y0, y1),
            } => (x0..x1).contains(&x) && (y0..=y1).contains(&y),
            Self::Cell(cx, cy) => x == cx && y == cy,
            Self::One(_) | Self::All => true,
        }
    }

    pub(super) fn keeps(self, object: VictimObject, position: [i32; 3]) -> bool {
        self.kind(object) && self.cell(position[0], position[1])
    }
}

pub(super) trait ScanEntry {
    fn position(&self) -> [i32; 3];
    fn link(&self) -> u64;
    fn index(&self) -> i32;
    fn identifier(&self) -> i16;
    fn kind(&self) -> u8;
    fn flags(&self) -> u32;
    fn undamaged(&self) -> bool;
    fn victim_object(&self) -> VictimObject;
}

impl ScanEntry for ScanObject {
    fn position(&self) -> [i32; 3] {
        self.position
    }
    fn link(&self) -> u64 {
        self.link
    }
    fn index(&self) -> i32 {
        self.index
    }
    fn identifier(&self) -> i16 {
        self.identifier
    }
    fn kind(&self) -> u8 {
        self.kind
    }
    fn flags(&self) -> u32 {
        self.flags
    }
    fn undamaged(&self) -> bool {
        self.undamaged
    }
    fn victim_object(&self) -> VictimObject {
        self.object
    }
}

impl ScanEntry for EngineScanObject {
    fn position(&self) -> [i32; 3] {
        self.position
    }
    fn link(&self) -> u64 {
        self.link
    }
    fn index(&self) -> i32 {
        self.index
    }
    fn identifier(&self) -> i16 {
        self.identifier
    }
    fn kind(&self) -> u8 {
        self.kind
    }
    fn flags(&self) -> u32 {
        self.flags
    }
    fn undamaged(&self) -> bool {
        self.undamaged
    }
    fn victim_object(&self) -> VictimObject {
        self.victim_object
    }
}

pub(super) struct AreaGrid<T> {
    pub(super) x: (i32, i32),
    pub(super) y: (i32, i32),
    pub(super) built: bool,
    pub(super) items: Vec<T>,
    pub(super) offsets: Vec<u32>,
}

impl<T: ScanEntry> AreaGrid<T> {
    pub(super) fn new(x: (i32, i32), y: (i32, i32)) -> Self {
        Self {
            x,
            y,
            built: false,
            items: Vec::new(),
            offsets: Vec::new(),
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.built = false;
    }

    pub(super) fn cell(
        &mut self,
        x: i32,
        y: i32,
        populate: impl FnOnce((i32, i32), (i32, i32), &mut Vec<T>),
    ) -> &[T] {
        let ((x0, x1), (y0, y1)) = (self.x, self.y);
        let width = (x1 - x0) as usize;
        let at = |cx: i32, cy: i32| (cy - y0) as usize * width + (cx - x0) as usize;
        if !self.built {
            let cell_count = width * (y1 - y0 + 1) as usize;
            self.items.clear();
            populate((x0, x1), (y0, y1), &mut self.items);
            self.items.sort_by_key(|o| {
                let pos = o.position();
                (at(pos[0] >> 9, pos[1] >> 9), std::cmp::Reverse(o.link()))
            });
            self.offsets.clear();
            self.offsets.resize(cell_count + 1, 0);
            for o in &self.items {
                let pos = o.position();
                self.offsets[at(pos[0] >> 9, pos[1] >> 9) + 1] += 1;
            }
            for k in 0..cell_count {
                self.offsets[k + 1] += self.offsets[k];
            }
            self.built = true;
        }
        let k = at(x, y);
        &self.items[self.offsets[k] as usize..self.offsets[k + 1] as usize]
    }
}

pub(crate) fn frequency_corrected_engine(
    rng: &mut crate::engine_rng::EngineRng,
    site: u32,
    threshold: u16,
    version_cut: u32,
) -> bool {
    rng.sites.add(site, 1);
    crate::engine_rng::log_draw(site, rng.rng.state);
    crate::combat::frequency_corrected(rng.rng, threshold, version_cut)
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ComputedHit {
    pub(super) scale: i16,
    pub(super) amount: i32,
    pub(super) magnitude: i32,
}

pub(super) fn compute_object_hit(
    hit: &ObjectHit,
    gameplay_version: i32,
    rng: &mut crate::engine_rng::EngineRng,
) -> Result<ComputedHit, Unmodelled> {
    let damage = hit.damage;
    let mut amount = i32::from(damage.damage_lower_bound as u16);
    if damage.damage_delta > 0 {
        amount += ((u32::from(rng.draw(hit.site)) * damage.damage_delta as u32) >> 16) as i32;
    }
    let mut amount = i32::from(amount as i16);
    if let Some(f) = hit.info.map(|i| f32::from_bits(i.factor_bits))
        && amount != 0
        && f != 0.0
        && gameplay_version > game_options::GAMEPLAY_1_3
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
            return Err(Unmodelled::new(
                draw_site::EXPLOSION_VELOCITY_SCALE,
                "explosion scaled by the velocity, no info",
            ));
        };
        scale = velocity_scale(info.velocity, scale);
    }
    let amount = i32::from(((amount * i32::from(scale)) >> 8) as i16);
    let magnitude = if damage.flags & 0x1000 != 0 {
        0
    } else {
        i32::from(((i32::from(damage.word_0e) * amount) >> 12) as i16).min(0x100)
    };
    Ok(ComputedHit {
        scale,
        amount,
        magnitude,
    })
}

pub(super) fn explosion_damage_info(
    info: ExplosionInfo,
    point: [i32; 3],
    computed: ComputedHit,
) -> crate::engine_damage::DamageInfo {
    let mut h = crate::engine_damage::DamageInfo::new(info.unit, info.attacker, info.attacker_id);
    h.point = point;
    h.velocity = info.velocity;
    h.flags = info.flags;
    h.mana = info.mana;
    h.factor = f32::from_bits(info.factor_bits);
    h.scale = computed.scale;
    h.amount = computed.amount as i16;
    h.magnitude = computed.magnitude as i16;
    h
}

pub(super) fn roll_damage_radius(
    damage: &DamageDefinition,
    site: u32,
    rng: &mut crate::engine_rng::EngineRng,
) -> (i32, i32) {
    let mut r = i32::from(damage.radius_lower_bound as u16);
    if damage.radius_delta > 0 {
        r += ((u32::from(rng.draw(site)) * damage.radius_delta as u32) >> 16) as i32;
    }
    let r = i32::from(r as i16);
    (r, r.clamp(0, 0x1000))
}

pub(super) fn in_scan_flags(flags: u32, kind: u8, damage: &DamageDefinition, mask: u32) -> bool {
    if flags & 0x10_0000 != 0 && damage.damage_type == 9 {
        return false;
    }
    !(flags & 0x8200 != 0 || mask & (1 << kind) == 0)
}

pub(super) struct PreparedExplosion {
    pub(super) at: usize,
    pub(super) record: Explosion,
    pub(super) x: (i32, i32),
    pub(super) y: (i32, i32),
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_delayed_explosion(
    explosions: &mut Vec<Explosion>,
    rng: &mut crate::engine_rng::EngineRng,
    definition: FourCC,
    damage: DamageDefinition,
    owner: u32,
    point: [i32; 3],
    created: u32,
    info: Option<ExplosionInfo>,
    mesh_cells: (i32, i32),
) -> PreparedExplosion {
    if explosions.len() >= 0x40
        && let Some(k) = eviction_choice(explosions.iter().map(|e| (e.reach, e.radius)))
    {
        explosions.remove(k);
    }
    let slot = (0..0x40i16)
        .find(|s| explosions.iter().all(|e| e.slot != *s))
        .unwrap_or(0);
    let (r, radius) = roll_damage_radius(&damage, draw_site::DELAYED_EXPLOSION_RADIUS, rng);
    let radius = radius as i16;
    let (x, y) = scan_cells(point, r, mesh_cells);
    let at = explosions
        .iter()
        .position(|e| e.slot > slot)
        .unwrap_or(explosions.len());
    let record = Explosion {
        definition,
        damage,
        reach: 0,
        radius,
        victims: Vec::new(),
        owner,
        point,
        created,
        info,
        slot,
        updating: false,
    };
    PreparedExplosion { at, record, x, y }
}

pub(super) fn populate_delayed_victims<T: ScanEntry>(
    record: &mut Explosion,
    objects: &mut [T],
    point: [i32; 3],
    radius: i16,
    mut keep: impl FnMut(&T) -> bool,
) {
    objects.sort_by_key(|o| {
        let pos = o.position();
        (pos[1] >> 9, pos[0] >> 9, std::cmp::Reverse(o.link()))
    });
    let mut next = 0;
    for o in objects.iter() {
        if o.undamaged() || !keep(o) {
            continue;
        }
        let d = distance3d(point, o.position());
        if d < i32::from(radius) {
            push_victim(
                &mut record.victims,
                &mut next,
                Victim {
                    object: o.victim_object(),
                    index: o.index(),
                    identifier: o.identifier(),
                    kind: o.kind(),
                    distance: d as i16,
                },
                o.flags(),
                |v| {
                    objects
                        .iter()
                        .rfind(|o| o.index() == v.index)
                        .map_or(0, |o| o.flags())
                },
            );
        }
    }
}

pub(super) fn apply_scenery_impulse(
    w: &mut crate::engine_rng::EngineWorld,
    i: usize,
    magnitude: i32,
    point: [i32; 3],
) {
    if let Some(c) = w.scenery_snapshot_engine(i) {
        let to = [
            c.position[0],
            c.position[1],
            c.position[2] + ((i32::from(c.bottom) + i32::from(c.top)) >> 1),
        ];
        let v = crate::projectile_groups::line_segment_to_vector(point, to, magnitude);
        let o = &mut w.scenery[i].object;
        for (a, b) in o.velocity.iter_mut().zip(v) {
            *a = a.wrapping_add(b);
        }
    }
}

pub(super) fn set_scenery_destroyed_shape(
    w: &mut crate::engine_rng::EngineWorld,
    rng: &mut crate::engine_rng::EngineRng,
    i: usize,
    destroyed_sequence: i16,
) -> Result<(), Unmodelled> {
    let crate::engine_rng::EngineWorld {
        scenery,
        collections,
        ..
    } = w;
    let o = &mut scenery[i].object;
    let headers = collections
        .get(&o.collection)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    crate::engine_rng::set_object_shape(
        o,
        headers,
        i32::from(destroyed_sequence),
        0x100,
        0xf,
        rng,
    )?;
    o.flags &= !0x400;
    o.kind = 0;
    Ok(())
}

pub(super) fn unmark_and_remark_scenery_cells(
    w: &mut crate::engine_rng::EngineWorld,
    x: i32,
    y: i32,
    radius: i16,
    scenery_damage: &std::collections::BTreeMap<i32, SceneryDamage>,
) {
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
            let d = scenery_damage.get(&w.scenery[j].object.index)?;
            let r = scenery_mark_radius(w, j, d.largest_scale);
            Some((w.scenery[j].position.0, w.scenery[j].position.1, r))
        })
        .collect();
    for (mx, my, mr) in marks {
        w.cells.mark_scenery(mx, my, mr);
    }
}

pub(super) fn projectile_obje_from(
    catalog: &crate::projectile_groups::ProjectileCatalog,
    definition: FourCC,
) -> Result<mandrake_tag::object::ObjectPhysics, Unmodelled> {
    catalog
        .flights
        .get(&definition)
        .map(|f| f.physics)
        .ok_or_else(|| {
            Unmodelled::new(
                draw_site::PROJECTILE_OBJECT_MISSING,
                format!("proj {definition} (or its obje) not loaded"),
            )
        })
}

pub(super) fn wake_descriptor_and_source(
    definition: FourCC,
    old: &crate::engine_rng::EngineObject,
    position: [i32; 3],
    facing: u16,
    elevation: u16,
) -> (
    crate::projectile_groups::ProjectileDescriptor,
    crate::projectile_groups::ObjectSnapshot,
) {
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
    (desc, source)
}

pub(super) fn finish_woken_projectile(
    p: &mut crate::projectiles::FlightProjectile,
    old: &crate::engine_rng::EngineObject,
    unit: crate::statistics::UnitRef,
    record_36: i16,
    flags_3d: u8,
    link: u64,
) -> Option<i32> {
    p.record_0a = unit;
    p.record_36 = record_36;
    p.record_flags |= u16::from(flags_3d & 0xe0);
    p.woken = true;
    p.cell_link = link;
    if let Some(s) = p.shape.as_mut() {
        s.flags |= old.flags & 0x410_0400;
        let freed = s.index;
        s.index = old.index;
        s.identifier = old.identifier;
        Some(freed)
    } else {
        None
    }
}

pub(super) fn apply_projectile_impulse(
    p: &mut crate::projectiles::FlightProjectile,
    point: [i32; 3],
    magnitude: i32,
) {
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

pub(super) fn projectile_shatters(
    catalog: &crate::projectile_groups::ProjectileCatalog,
    definition: FourCC,
    destroyed: bool,
    magnitude: i32,
    rng: &mut crate::engine_rng::EngineRng,
) -> bool {
    if destroyed {
        return false;
    }
    let shatter = catalog.projectiles.get(&definition).map(|d| {
        (
            d.raw.get(0xdf) == Some(&1),
            d.word(0x64),
            d.word(0x66) as u16,
        )
    });
    shatter.is_some_and(|(flag, limit, _)| flag && magnitude > i32::from(limit)) && {
        let threshold = shatter.map_or(0, |(_, _, t)| t);
        frequency_corrected_engine(
            rng,
            crate::projectiles::FREQUENCY_DRAW_SITE,
            threshold,
            0x6b8,
        )
    }
}

pub fn scan_cells(point: [i32; 3], r: i32, mesh: (i32, i32)) -> ((i32, i32), (i32, i32)) {
    let x0 = (i32::from(((point[0] - r) >> 9) as i16)).max(0);
    let y0 = (i32::from(((point[1] - r) >> 9) as i16)).max(0);
    let x1 = i32::from(((point[0] + r + 0x1ff) >> 9) as i16);
    let y1 = i32::from(((point[1] + r + 0x1ff) >> 9) as i16);
    let x1 = if mesh.0 > x1 { x1 } else { mesh.0 - 1 };
    let y1 = if mesh.1 > y1 { y1 } else { mesh.1 - 1 };
    ((x0, x1), (y0, y1))
}

pub fn area_scale(d: i32, radius: i32) -> i16 {
    let three_quarters = i32::from((d - (d >> 2)) as i16);
    (0x100 - (three_quarters << 8) / radius) as i16
}

pub fn velocity_scale(velocity: [i16; 3], scale: i16) -> i16 {
    let sum = velocity.iter().fold(0u32, |s, &c| {
        s.wrapping_add((i32::from(c) * i32::from(c)) as u32)
    });
    let magnitude = i32::from(crate::projectiles::isqrt(sum) as i16);
    ((magnitude * i32::from(scale)) >> 8) as i16
}

pub fn eviction_choice(records: impl Iterator<Item = (i16, i16)>) -> Option<usize> {
    let mut best: Option<(usize, i32)> = None;
    for (k, (reach, radius)) in records.enumerate() {
        let v = if radius == 0 {
            0
        } else {
            (i32::from(reach) << 16) / i32::from(radius)
        };
        if best.is_none_or(|(_, b)| v > b) {
            best = Some((k, v));
        }
    }
    best.map(|(k, _)| k)
}

pub(crate) fn push_victim(
    victims: &mut Vec<Victim>,
    next: &mut usize,
    victim: Victim,
    flags: u32,
    flags_of: impl Fn(&Victim) -> u32,
) {
    if victims.len() < 0x58 {
        victims.push(victim);
        return;
    }
    if *next > 0x57 || flags & 0x40_0000 == 0 {
        return;
    }
    while *next < 0x58 {
        if flags_of(&victims[*next]) & 0x40_0000 == 0 {
            victims[*next] = victim;
            return;
        }
        *next += 1;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Explosion {
    pub definition: FourCC,
    pub damage: DamageDefinition,
    pub reach: i16,
    pub radius: i16,
    pub victims: Vec<Victim>,
    pub owner: u32,
    pub point: [i32; 3],
    pub created: u32,
    pub info: Option<ExplosionInfo>,
    pub slot: i16,
    pub updating: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExplosionInfo {
    pub unit: crate::statistics::UnitRef,
    pub attacker: i16,
    pub attacker_id: i16,
    pub velocity: [i16; 3],
    pub flags: u16,
    pub mana: i16,
    pub factor_bits: u32,
    pub source: Option<ExplosionSource>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExplosionSource {
    pub id: u32,
    pub index: i32,
    pub identifier: i16,
    pub definition: FourCC,
    pub position: [i32; 3],
    pub flags: u32,
    pub vitality: i32,
    pub max_vitality: i32,
    pub link: u64,
}

impl ExplosionSource {
    pub fn of(p: &crate::projectiles::FlightProjectile) -> Option<Self> {
        let o = p.shape.as_ref()?;
        Some(Self {
            id: p.id,
            index: o.index,
            identifier: o.identifier,
            definition: p.definition,
            position: [p.object.x, p.object.y, p.object.z],
            flags: o.flags | if o.no_shape { 0x200 } else { 0 },
            vitality: o.vitality,
            max_vitality: o.max_vitality,
            link: p.cell_link,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneryDamage {
    pub flags: u32,
    pub destroyed_sequence: i16,
    pub damaged_group: Option<FourCC>,
    pub destroyed_group: Option<FourCC>,
    pub object_flags: u16,
    pub modifiers: [i16; 9],
    pub threshold: i16,
    pub largest_scale: i32,
    pub model_permutation: i16,
}

impl SceneryDamage {
    pub fn from_tags(scen: &[u8], obje: &[u8]) -> Option<Self> {
        let be16 = |b: &[u8], o: usize| Some(i16::from_be_bytes([*b.get(o)?, *b.get(o + 1)?]));
        let group = |o: usize| {
            let w: [u8; 4] = scen.get(o..o + 4)?.try_into().ok()?;
            (w != [0xff; 4] && w != [0; 4]).then(|| FourCC::new(w))
        };
        let mut modifiers = [0i16; 9];
        for (k, m) in modifiers.iter_mut().enumerate() {
            *m = be16(obje, 0x10 + 2 * k)?;
        }
        Some(Self {
            flags: u32::from_be_bytes(scen.get(0..4)?.try_into().ok()?),
            destroyed_sequence: be16(scen, 0x2a)?,
            damaged_group: group(0x18),
            destroyed_group: group(0x1c),
            object_flags: be16(obje, 0)? as u16,
            modifiers,
            threshold: be16(obje, 0x30)?,
            largest_scale: i32::from(be16(obje, 0x0c)?) + i32::from(be16(obje, 0x0e)?),
            model_permutation: be16(scen, 0x34)?,
        })
    }
}

pub fn scenery_effect_permutation(offset: i16, permutation: i16, count: i16) -> i16 {
    let sum = offset.wrapping_add(permutation);
    if sum < 0 {
        0
    } else {
        (i32::from(count) - 1).min(i32::from(sum)) as i16
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SceneryHit {
    pub destroyed: bool,
    pub resisted: bool,
    pub vitality: i32,
    pub max_vitality: i32,
}

pub fn damage_scenery_object(
    def: &SceneryDamage,
    damage: &DamageDefinition,
    amount: i32,
    vitality: i32,
    max_vitality: i32,
    draw: &mut dyn FnMut() -> u16,
) -> SceneryHit {
    damage_plain_object(
        def.modifiers,
        def.threshold,
        damage,
        amount,
        vitality,
        max_vitality,
        draw,
    )
}

pub fn damage_plain_object(
    modifiers: [i16; 9],
    threshold: i16,
    damage: &DamageDefinition,
    amount: i32,
    vitality: i32,
    max_vitality: i32,
    draw: &mut dyn FnMut() -> u16,
) -> SceneryHit {
    let m = modifiers;
    let threshold = i32::from(threshold);
    let f = damage.flags;
    let t = damage.damage_type as u16;
    let scaled = |w: i16| (i32::from(w) * amount) >> 8;
    let resisted = SceneryHit {
        destroyed: false,
        resisted: true,
        vitality,
        max_vitality,
    };
    let mut no_harm = false;
    let d = match t {
        0 => Some(scaled(m[2])),
        1 | 9 => Some(scaled(m[4])),
        8 => Some(scaled(m[3])),
        10 => Some(scaled(m[7])),
        11 => None,
        _ => {
            draw();
            if amount == 0 {
                None
            } else {
                let d = scaled(m[usize::from((f >> 3) & 1)]);
                if d == 0 {
                    no_harm = true;
                    None
                } else {
                    Some(d)
                }
            }
        }
    };
    let d = match d {
        None if threshold >= 0 => return resisted,
        None => 0,
        Some(d) if d > threshold || d < 0 => d,
        Some(_) => return resisted,
    };
    if no_harm {
        return resisted;
    }
    let d = d.min(vitality);
    let mut max_vitality = max_vitality;
    if f & 0x80 != 0 {
        let max = max_vitality - d;
        max_vitality = if 0xffff - d <= 0x1fffe {
            max.clamp(0, 0x7fff)
        } else {
            0x7fff
        };
    }
    let new = vitality - d;
    let (destroyed, mut v) = if 0xffff - d <= 0x1fffe {
        if new < 0 {
            (true, 0)
        } else {
            let v = new.min(0x7fff);
            (v as i16 <= 0, v)
        }
    } else {
        (false, 0x7fff)
    };
    let max = max_vitality as i16 as i32;
    if max < v {
        v = max;
    }
    SceneryHit {
        destroyed,
        resisted: false,
        vitality: v,
        max_vitality,
    }
}

pub(super) fn scenery_mark_radius(
    w: &crate::engine_rng::EngineWorld,
    i: usize,
    largest_scale: i32,
) -> i16 {
    let o = &w.scenery[i].object;
    let half_width = w
        .collections
        .get(&o.collection)
        .and_then(|h| mandrake_tag::get_sequence(h, i32::from(o.sequence)))
        .map_or(0, |h| i32::from(h.world_bounds.half_width));
    ((largest_scale * half_width) >> 8) as i16
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ObjectHit {
    pub(crate) definition: FourCC,
    pub(crate) damage: DamageDefinition,
    pub(crate) owner: u32,
    pub(crate) point: [i32; 3],
    pub(crate) info: Option<ExplosionInfo>,
    pub(crate) scale: i16,
    pub(crate) site: u32,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ProjectileImpulse<'a> {
    pub(crate) damage: &'a DamageDefinition,
    pub(crate) info: Option<ExplosionInfo>,
    pub(crate) amount: i32,
    pub(crate) magnitude: i32,
    pub(crate) point: [i32; 3],
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct MonsterImpulse<'a> {
    pub(crate) victim: u32,
    pub(crate) attacker: u32,
    pub(crate) definition: FourCC,
    pub(crate) damage: &'a DamageDefinition,
    pub(crate) amount: i32,
    pub(crate) point: [i32; 3],
}

#[derive(Debug, Clone, Copy)]
pub(super) struct AreaScanCtx<'a> {
    pub(super) definition: FourCC,
    pub(super) damage: &'a DamageDefinition,
    pub(super) owner: u32,
    pub(super) point: [i32; 3],
    pub(super) info: Option<ExplosionInfo>,
    pub(super) radius: i32,
    pub(super) mask: u32,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct EngineAreaScanCtx<'a> {
    pub(super) definition: FourCC,
    pub(super) damage: &'a DamageDefinition,
    pub(super) owner: u32,
    pub(super) point: [i32; 3],
    pub(super) info: ExplosionInfo,
    pub(super) radius: i32,
    pub(super) mask: u32,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct EngineDamageRequest<'a> {
    pub(crate) definition: FourCC,
    pub(crate) damage: &'a DamageDefinition,
    pub(crate) owner: u32,
    pub(crate) point: [i32; 3],
    pub(crate) target_monster: i16,
    pub(crate) scale: i16,
    pub(crate) info: ExplosionInfo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EngineVictim {
    Monster(usize, u32),
    Scenery(usize),
    Flight(i32),
    Dormant(i32),
    Marker(i32),
}

#[derive(Debug, Clone, Copy)]
pub(super) struct EngineScanObject {
    pub(super) victim: EngineVictim,
    pub(super) victim_object: VictimObject,
    pub(super) index: i32,
    pub(super) identifier: i16,
    pub(super) kind: u8,
    pub(super) position: [i32; 3],
    pub(super) flags: u32,
    pub(super) undamaged: bool,
    pub(super) link: u64,
}

mod engine_hit;
mod engine_scan;
mod sim_hit;
mod sim_scan;
#[cfg(test)]
mod tests;
