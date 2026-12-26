use mandrake_common::FourCC;
use mandrake_common::game_options;
use mandrake_math::{Fixed16, Vec3Fixed};
use mandrake_tag::{MeshTag, SequenceHeader, SequenceWorldBounds};

use crate::Simulation;
use crate::combat::{CombatEvent, frequency_corrected};
use crate::draw_site;
use crate::engine_move::arctangent;
use crate::engine_rng::Unmodelled;
use crate::projectiles::{
    COLLISION_CHANCE_VERSION_CUT, CollisionObject, FREQUENCY_DRAW_SITE, FlightDefinition,
    FlightProjectile, FlightStep, FlightTerrain, kind,
};

pub(super) fn flight_definition<'a>(
    engine: &'a crate::engine_rng::EngineWorld,
    definitions: &'a crate::combat::CombatDefinitions,
    tag: FourCC,
) -> Option<&'a std::sync::Arc<FlightDefinition>> {
    engine
        .catalog
        .flights
        .get(&tag)
        .or_else(|| definitions.flights.get(&tag))
}

#[derive(Clone, Copy)]
pub(super) struct DetonateProjectile {
    pub(super) flags: u32,
    pub(super) impact_frequency: u16,
    pub(super) stain_sequence: i16,
    pub(super) collection: Option<FourCC>,
    pub(super) damage: mandrake_tag::projectile::DamageDefinition,
    pub(super) raw_damage_flags: u16,
    pub(super) detonation_group: Option<FourCC>,
    pub(super) group_scale: i16,
}

impl DetonateProjectile {
    pub(super) fn of(p: &mandrake_tag::projectile::ProjectileDefinition) -> Self {
        Self {
            flags: p.flags,
            impact_frequency: p.impact_frequency,
            stain_sequence: if p.collection.is_some() {
                p.sequences[1]
            } else {
                -1
            },
            collection: p.collection,
            damage: p.effective_damage(),
            raw_damage_flags: p.damage.flags,
            detonation_group: p.detonation_group,
            group_scale: p.group_scale(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct FlightState {
    pub replace_depth: i32,
    pub replace_overflow: bool,
    pub terrain: Option<FlightTerrain>,
    pub flights: crate::record_list::RecordList<Box<FlightProjectile>>,
    pub reports: Vec<(u32, Unmodelled)>,
    pub scenery: Vec<CollisionObject>,
    pub(crate) detonating: Option<crate::explosions::ExplosionInfo>,
    pub(crate) detonating_records: Vec<crate::explosions::ExplosionSource>,
    pub(crate) detonate_at: Option<([i32; 3], i32)>,
    pub(crate) area_scans: u32,
    pub(crate) relinked: Vec<(i32, u64)>,
    pub scenery_damage: std::collections::BTreeMap<i32, crate::explosions::SceneryDamage>,
    pub ground: Option<FlightTerrain>,
    pub dormant: Vec<DormantObject>,
    pub stains: Vec<Stain>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Stain {
    pub collection: FourCC,
    pub sequence: i16,
    pub point: [i32; 3],
    pub random: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DormantObject {
    pub definition: FourCC,
    pub object: crate::engine_rng::EngineObject,
    pub position: [i32; 3],
    pub facing: u16,
    pub record_36: i16,
    pub flags_3d: u8,
    pub elevation: u16,
    pub cell_link: u64,
}

pub(crate) fn sleep_projectile(
    p: &mut FlightProjectile,
    flags: Option<&crate::flags::FlagData>,
) -> Option<DormantObject> {
    let mut o = p.shape.take()?;
    o.kind = 4;
    if o.flags & 0x10_0000 != 0
        && let Some(flag) = flags.and_then(|f| f.flag_of_object(o.index))
    {
        o.flags |= 0x400;
        o.kind = crate::flags::OBJECT_KIND_FLAG;
        o.owner = flag;
    }
    o.flags |= 0x110;
    o.velocity = [p.object.vx, p.object.vy, p.object.vz];
    Some(DormantObject {
        definition: p.definition,
        object: o,
        position: [p.object.x, p.object.y, p.object.z],
        facing: p.facing,
        record_36: p.record_36,
        flags_3d: (p.record_flags & 0xe0) as u8,
        elevation: p.elevation,
        cell_link: p.cell_link,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProjectileView {
    pub kind: crate::views::ObjectKind,
    pub id: u32,
    pub record: i32,
    pub object: i32,
    pub definition: FourCC,
    pub owner: u32,
    pub target: Option<u32>,
    pub world: [i32; 3],
    pub position: Vec3Fixed,
    pub velocity: [i16; 3],
    pub facing: u16,
    pub elevation: u16,
    pub heading: u16,
    pub pitch: u16,
    pub launched_tick: u32,
    pub collection: FourCC,
    pub sequence: u8,
    pub frame: i8,
    pub view: u8,
    pub scale: i32,
    pub flags: u32,
    pub hidden: bool,
    pub mirror_x: bool,
    pub mirror_y: bool,
    pub permutation: i16,
    pub shading_slot: u8,
    pub core: Option<FourCC>,
    #[serde(default)]
    pub colour_row: Option<(FourCC, i16)>,
    pub transfer: (u8, u8, u8),
}

pub(super) fn velocity_angles(v: [i16; 3], facing: u16) -> (u16, u16) {
    let heading = if v[0] == 0 && v[1] == 0 {
        facing
    } else {
        arctangent(i32::from(v[0]), i32::from(v[1]))
    };
    let h = (f64::from(v[0]).powi(2) + f64::from(v[1]).powi(2)).sqrt() as i32;
    (heading, arctangent(h, i32::from(v[2])))
}

impl Simulation {
    pub(crate) fn in_engine_stage<R>(
        &mut self,
        time: i32,
        actions: &mut Option<crate::map_actions::MapActions>,
        v: usize,
        f: impl FnOnce(
            &mut crate::engine_rng::WorldHooks<'_, '_>,
            Option<&mut crate::engine_move::EngineMover>,
        ) -> Result<R, Unmodelled>,
    ) -> Result<R, Unmodelled> {
        let before_ids = self.snapshot_live_monster_ids();
        self.lend_movers();
        let mut world = std::mem::take(&mut self.engine);
        let mut rng_state = std::mem::take(&mut self.rng);
        let mut sites = std::mem::take(&mut self.engine_sites);
        world.projectile_records = std::mem::take(&mut self.combat.flight.flights);
        world.dormant_objects = std::mem::take(&mut self.combat.flight.dormant);
        world.explosions = std::mem::take(&mut self.combat.explosions);
        world.current_time = time;
        world.solid_elsewhere.clear();
        let seq_before = world.monster_creation_seq(v);
        let mut mv = world.movers.get_mut(v).and_then(Option::take);
        let r = {
            let mut rng = crate::engine_rng::EngineRng {
                rng: &mut rng_state,
                sites: &mut sites,
            };
            let mut hooks = crate::engine_rng::WorldHooks {
                world: &mut world,
                actions,
                rng: &mut rng,
                monster: v,
                time,
                host: self,
            };
            f(&mut hooks, mv.as_mut())
        };
        if world.monsters.get(v).is_some_and(|m| m.identifier != 0)
            && world.monster_creation_seq(v) == seq_before
            && let Some(slot) = world.movers.get_mut(v)
        {
            *slot = mv;
        }
        self.combat.flight.flights = std::mem::take(&mut world.projectile_records);
        self.combat.flight.dormant = std::mem::take(&mut world.dormant_objects);
        self.combat.explosions = std::mem::take(&mut world.explosions);
        self.rng = rng_state;
        self.engine_sites = sites;
        self.engine = world;
        self.sync_scenery_changes();
        self.take_cells_change(None);
        self.drain_engine_launched_groups(time as u32);
        self.sync_solid_objects();
        self.return_movers();
        self.prune_deleted_units(&before_ids);
        r
    }

    pub(crate) fn stain_mesh(
        &mut self,
        tick: u32,
        collection: FourCC,
        sequence: i16,
        point: [i32; 3],
    ) {
        self.engine_sites.add(draw_site::MESH_STAIN, 1);
        crate::engine_rng::log_draw(draw_site::MESH_STAIN, self.rng.state);
        let random = self.rng.next_u16();
        let stain = Stain {
            collection,
            sequence,
            point,
            random,
        };
        self.combat.flight.stains.push(stain);
        self.combat
            .events
            .push(CombatEvent::StainMesh { tick, stain });
    }
}

mod collision;
mod detonate;
mod history;
mod step;
#[cfg(test)]
mod tests;

pub(crate) use collision::CollisionList;
pub use history::{ObjectHistory, ObjectHistoryMap};
