use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

use mandrake_common::FourCC;
use mandrake_m3_sim::{
    DEATH_EXPLODE, DEATH_VAPORIZE, M3AttachedSkmdSnapshot, M3BloodMark, M3DeathVisualEvent,
    M3ExplosionVisualEvent, M3GroundStain, M3ProjectileSnapshot, M3SimSnapshot,
};
use mandrake_tag::TagArchive;
#[cfg(test)]
use mandrake_tag::m3::SkmdPart;
use mandrake_tag::m3::{M3MeshTag, M3ProjectileTag, SkanTag, SkmdTag};
use mandrake_tag::media::MediaDefinition;
use mandrake_tag::mesh::MeshTag;
use mandrake_tag::projectile::ProjectileGroupDefinition;
use mandrake_view::m3::{
    ActiveRagdollItem, CorpseId, DeathImpulseParams, DetachedProp, PreparedSkmdPart,
    RAGDOLL_FIXED_DT, RAGDOLL_MAX_FRAME_DT, REANIMATION_BLEND_DURATION, RagdollConfig,
    RagdollInstance, RagdollRig, RagdollTerrainQuery, SkanPoseBlend, SleepingCorpseGrid,
    TerrainSample, WATER_SPLASH_MIN_SPEED, WaterEntryEvent, blend_bones_zup_into, bone_yup_to_zup,
    build_ragdoll_bone_remap, m3_model_matrix_ypr, ragdoll_visual_hash, ragdoll_visual_unit_f32,
    remap_bones_zup_into, skan_animation_frame_count, step_active_ragdolls_fixed,
};

use crate::clock::Instant;

use super::effects::lpgr_world_to_fixed;
use super::map::tag_data;
use super::skmd::{
    M3_INTERP_TELEPORT_FIXED, ProjectileTransform, interpolate_monster_transform,
    interpolate_projectile_transform, interpolate_skan_pose, m3_fixed_to_world,
};

pub(super) type RagdollKey = (usize, u32);
type Mat4Cols = [[f32; 4]; 4];

#[derive(Default)]
struct RagdollKeyHasher(u64);

impl Hasher for RagdollKeyHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ u64::from(b)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.0 = (self.0.rotate_left(5) ^ (i as u64)).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(i)).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

type FastKeyMap<K, V> = HashMap<K, V, BuildHasherDefault<RagdollKeyHasher>>;

const MAX_PENDING_DEATH_AGE_TICKS: u32 = 4;
const MAX_SIM_DT_PER_FRAME: f32 = RAGDOLL_MAX_FRAME_DT * 4.0;
const MAX_FIXED_STEPS_PER_FRAME: usize = 12;
pub(super) const MAX_VISUAL_PROPS: usize = 256;
pub(super) const EXPLOSION_GIB_GUARANTEED_RADIUS_FRACTION: f32 = 0.35;
pub(super) const EXPLOSION_GIB_CHANCE_RADIUS_FRACTION: f32 = 0.55;
pub(super) const EXPLOSION_GIB_MID_RING_CHANCE: f32 = 0.35;
const EXPLOSION_SAME_DEATH_GRACE_TICKS: u32 = 4;
pub(super) const EXPLOSION_GIB_MIN_STRENGTH: i32 = 256;
const MAX_GIBS_PER_CORPSE: usize = 10;
const SPLASH_DEDUPE_FRAMES: u64 = 4;
const SPLASH_DEDUPE_RADIUS_SQ: f32 = 0.36;
const SIM_GIB_REST_VEL_SUM: i32 = 6;
const SIM_GIB_REST_HEIGHT_MARGIN: f32 = 0.35;
const SIM_GIB_ANGULAR_DAMP_RATE: f32 = 10.0;
const SIM_TICK_SECONDS: f32 = 1.0 / 30.0;
const MESH_HEIGHT_VOID_WORLD: f32 =
    mandrake_m3_sim::physics::MESH_HEIGHT_VOID as f32 * (1.0 / 512.0);

pub(super) struct M3TerrainQuery<'a> {
    mesh: &'a MeshTag,
    half_w: f32,
    half_d: f32,
}

impl<'a> M3TerrainQuery<'a> {
    pub(super) fn new(mesh: &'a MeshTag) -> Self {
        Self {
            mesh,
            half_w: f32::from(mesh.cell_width) * 0.5,
            half_d: f32::from(mesh.cell_height) * 0.5,
        }
    }

    fn sample_height_and_water(&self, x: f32, z: f32) -> (f32, Option<f32>) {
        let w = self.mesh.cell_width as usize;
        let h = self.mesh.cell_height as usize;
        if w == 0 || h == 0 || self.mesh.cells.is_empty() {
            return (0.0, None);
        }
        let col = (self.half_w - x).clamp(0.0, (w - 1) as f32);
        let row = (z + self.half_d).clamp(0.0, (h - 1) as f32);
        let x0 = (col.floor() as usize).min(w - 1);
        let y0 = (row.floor() as usize).min(h - 1);
        let x1 = (x0 + 1).min(w - 1);
        let y1 = (y0 + 1).min(h - 1);
        let tx = col - x0 as f32;
        let ty = row - y0 as f32;

        let cells = &self.mesh.cells;
        let c00 = &cells[y0 * w + x0];
        if (c00.flags & 0x4000) != 0 {
            return (MESH_HEIGHT_VOID_WORLD, None);
        }
        let h00 = f32::from(c00.physical_height) * (1.0 / 512.0);
        let h10 = f32::from(cells[y0 * w + x1].physical_height) * (1.0 / 512.0);
        let h11 = f32::from(cells[y1 * w + x1].physical_height) * (1.0 / 512.0);
        let h01 = f32::from(cells[y1 * w + x0].physical_height) * (1.0 / 512.0);

        let ground_y = if ((x0 ^ y0) & 1) == 0 {
            if tx >= ty {
                h00 + tx * (h10 - h00) + ty * (h11 - h10)
            } else {
                h00 + tx * (h11 - h01) + ty * (h01 - h00)
            }
        } else if tx + ty <= 1.0 {
            h00 + tx * (h10 - h00) + ty * (h01 - h00)
        } else {
            h11 + (1.0 - tx) * (h01 - h11) + (1.0 - ty) * (h10 - h11)
        };

        let water_y = ((c00.flags & 0x4000) == 0
            && (c00.flags & 0x1800) != 0
            && c00.media_height > c00.physical_height)
            .then_some(f32::from(c00.media_height) * (1.0 / 512.0));

        (ground_y, water_y)
    }
}

impl RagdollTerrainQuery for M3TerrainQuery<'_> {
    fn sample(&self, x: f32, z: f32) -> TerrainSample {
        let w = self.mesh.cell_width as usize;
        let h = self.mesh.cell_height as usize;
        if w == 0 || h == 0 || self.mesh.cells.is_empty() {
            return TerrainSample {
                ground_y: 0.0,
                ground_normal: [0.0, 1.0, 0.0],
                water_y: None,
            };
        }
        let col = (self.half_w - x).clamp(0.0, (w - 1) as f32);
        let row = (z + self.half_d).clamp(0.0, (h - 1) as f32);
        let x0 = (col.floor() as usize).min(w - 1);
        let y0 = (row.floor() as usize).min(h - 1);
        let x1 = (x0 + 1).min(w - 1);
        let y1 = (y0 + 1).min(h - 1);
        let tx = col - x0 as f32;
        let ty = row - y0 as f32;

        let cells = &self.mesh.cells;
        let c00 = &cells[y0 * w + x0];
        if (c00.flags & 0x4000) != 0 {
            return TerrainSample {
                ground_y: MESH_HEIGHT_VOID_WORLD,
                ground_normal: [0.0, 1.0, 0.0],
                water_y: None,
            };
        }
        let h00 = f32::from(c00.physical_height) * (1.0 / 512.0);
        let h10 = f32::from(cells[y0 * w + x1].physical_height) * (1.0 / 512.0);
        let h11 = f32::from(cells[y1 * w + x1].physical_height) * (1.0 / 512.0);
        let h01 = f32::from(cells[y1 * w + x0].physical_height) * (1.0 / 512.0);

        let (ground_y, dh_dcol, dh_drow) = if ((x0 ^ y0) & 1) == 0 {
            if tx >= ty {
                let dcol = h10 - h00;
                let drow = h11 - h10;
                (h00 + tx * dcol + ty * drow, dcol, drow)
            } else {
                let dcol = h11 - h01;
                let drow = h01 - h00;
                (h00 + tx * dcol + ty * drow, dcol, drow)
            }
        } else if tx + ty <= 1.0 {
            let dcol = h10 - h00;
            let drow = h01 - h00;
            (h00 + tx * dcol + ty * drow, dcol, drow)
        } else {
            let dcol = h11 - h01;
            let drow = h11 - h10;
            (
                h11 + (1.0 - tx) * (-dcol) + (1.0 - ty) * (-drow),
                dcol,
                drow,
            )
        };

        let nx = dh_dcol;
        let nz = -dh_drow;
        let inv_len = 1.0 / (nx * nx + 1.0 + nz * nz).sqrt();
        let ground_normal = [nx * inv_len, inv_len, nz * inv_len];

        let water_y = ((c00.flags & 0x4000) == 0
            && (c00.flags & 0x1800) != 0
            && c00.media_height > c00.physical_height)
            .then_some(f32::from(c00.media_height) * (1.0 / 512.0));

        TerrainSample {
            ground_y,
            ground_normal,
            water_y,
        }
    }
}

struct CachedRagdollPart {
    prepared: PreparedSkmdPart,
    skan_bone_map: Vec<Option<usize>>,
    rig: Option<RagdollRig>,
    weight: u32,
}

struct CachedRagdollSkmd {
    skan: Option<SkanTag>,
    parts: Vec<CachedRagdollPart>,
}

impl CachedRagdollSkmd {
    fn pick_part_index(&self, sequence_index: i16, seed: usize) -> usize {
        if self.parts.len() <= 1 {
            return 0;
        }
        if sequence_index >= 0 && (sequence_index as usize) < self.parts.len() {
            return sequence_index as usize;
        }
        let total: u32 = self.parts.iter().map(|p| p.weight).sum();
        if total == 0 {
            return seed % self.parts.len();
        }
        let mut target = (seed.wrapping_mul(2_654_435_761) as u32) % total;
        for (i, part) in self.parts.iter().enumerate() {
            if target < part.weight {
                return i;
            }
            target -= part.weight;
        }
        0
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum RagdollResolve {
    Unmanaged,
    Hidden,
    Pose {
        matrix_override: Option<Mat4Cols>,
        suppress_attachments: bool,
    },
}

#[derive(Clone, Copy, Debug)]
pub(super) struct VisualPropRenderItem {
    pub(super) id: u64,
    pub(super) skmd_id: FourCC,
    pub(super) req_part: i16,
    pub(super) unit_tag: Option<FourCC>,
    pub(super) world_matrix: Mat4Cols,
    pub(super) world_pos: [f32; 3],
    pub(super) contrail_lpgr: Option<FourCC>,
    pub(super) is_active: bool,
    pub(super) seed: usize,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct PendingVisualLpgr {
    pub(super) world_pos: [f32; 3],
    pub(super) facing: u16,
    pub(super) lpgr_tag: FourCC,
    pub(super) unit_tag: Option<FourCC>,
    pub(super) seed: u32,
}

#[derive(Clone, Debug)]
struct CachedGibPart {
    skmd_tag: FourCC,
    count_min: u8,
    count_delta: u8,
    speed_min: f32,
    speed_delta: f32,
    contrail_lpgr: Option<FourCC>,
    blood_mark: Option<[u8; 4]>,
    stain_txst: Option<FourCC>,
}

#[derive(Clone, Debug)]
struct CachedGibProfile {
    proj_tags: Vec<FourCC>,
    burst_lpgrs: Vec<FourCC>,
    blood_marks: Vec<[u8; 4]>,
    stain_txsts: Vec<FourCC>,
    parts: Vec<CachedGibPart>,
}

#[derive(Clone, Copy, Debug)]
struct RecentGibDeath {
    tick: u32,
    object_index: usize,
    monster_index: usize,
    monster_tag: FourCC,
    impact_origin: [i32; 3],
    impact_speed: i32,
    from_behind: bool,
    is_explode: bool,
    unit_pos_world: Option<[f32; 3]>,
    unit_facing_dir_world: [f32; 3],
}

struct VisualPropSpawn {
    skmd_id: FourCC,
    req_part: i16,
    unit_tag: Option<FourCC>,
    prop: DetachedProp,
    contrail_lpgr: Option<FourCC>,
    blood_mark: Option<[u8; 4]>,
    stain_txst: Option<FourCC>,
}

struct VisualPropEntry {
    id: u64,
    spawn_order: u64,
    skmd_id: FourCC,
    req_part: i16,
    unit_tag: Option<FourCC>,
    prop: DetachedProp,
    contrail_lpgr: Option<FourCC>,
    blood_mark: Option<[u8; 4]>,
    stain_txst: Option<FourCC>,
    impact_stained: bool,
}

#[derive(Clone, Copy)]
struct SettledSimGib {
    x: i32,
    y: i32,
    z: i32,
    facing: u16,
    scale_bits: u32,
    pos: [f32; 3],
    matrix: Mat4Cols,
}

impl SettledSimGib {
    #[inline]
    fn matches(&self, cur_p: &M3ProjectileSnapshot, scale_bits: u32) -> bool {
        self.x == cur_p.x
            && self.y == cur_p.y
            && self.z == cur_p.z
            && self.facing == cur_p.facing
            && self.scale_bits == scale_bits
    }
}

struct SimGibTrack {
    prev_world_y: f32,
    was_submerged: bool,
    smoothed_yaw: f32,
    smoothed_pitch: f32,
    smoothed_roll: f32,
    resting_time: f32,
    tumbler: Option<DetachedProp>,
    settled: Option<SettledSimGib>,
    last_seen_frame: u64,
}

enum RagdollPhase {
    Simulating {
        instance: Box<RagdollInstance>,
    },
    Reanimating {
        start_bones_zup: Vec<Mat4Cols>,
        elapsed: f32,
    },
    VisuallyGibbed,
}

struct RagdollEntry {
    corpse_id: CorpseId,
    object_index: usize,
    skelmodel_id: u64,
    monster_index: Option<usize>,
    monster_tag: FourCC,
    unit_tag: Option<FourCC>,
    skmd_id: FourCC,
    primary_part_idx: usize,
    death_tick: u32,
    spawn_model_matrix: Mat4Cols,
    phase: RagdollPhase,
    last_seen_frame: u64,
    remaps: HashMap<(FourCC, usize), Vec<Option<usize>>>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct RagdollStepStats {
    pub(super) step_ms: f64,
    pub(super) active_count: usize,
    pub(super) sleeping_count: usize,
    #[cfg(test)]
    pub(super) reanimating_count: usize,
    #[cfg(test)]
    pub(super) visually_gibbed_count: usize,
}

pub(super) struct M3RagdollManager {
    config: RagdollConfig,
    corpse_grid: SleepingCorpseGrid,
    entries: FastKeyMap<RagdollKey, RagdollEntry>,
    skelmodel_to_key: HashMap<u64, RagdollKey>,
    monster_to_key: HashMap<usize, RagdollKey>,
    pending_deaths: Vec<M3DeathVisualEvent>,
    recent_gib_deaths: Vec<RecentGibDeath>,
    seen_sim_projectiles: HashSet<RagdollKey>,
    pending_explosions: Vec<M3ExplosionVisualEvent>,
    visual_props: Vec<VisualPropEntry>,
    next_visual_prop_id: u64,
    next_visual_seed: u32,
    rig_cache: HashMap<FourCC, Option<CachedRagdollSkmd>>,
    gib_profile_cache: HashMap<FourCC, Option<CachedGibProfile>>,
    water_splash_lpgrs: Option<Vec<FourCC>>,
    pending_lpgrs: Vec<PendingVisualLpgr>,
    pending_blood_marks: Vec<M3BloodMark>,
    pending_ground_stains: Vec<M3GroundStain>,
    sim_gib_tracks: FastKeyMap<RagdollKey, SimGibTrack>,
    recent_splashes: Vec<([f32; 2], u64)>,
    next_corpse_id: CorpseId,
    accumulator: f32,
    last_frame_dt: f32,
    frame_counter: u64,
    last_sim_tick: Option<u32>,
    last_stats: RagdollStepStats,
    scratch_skan_world: Vec<Mat4Cols>,
    scratch_bones: Vec<Mat4Cols>,
    scratch_live_bones: Vec<Mat4Cols>,
}

impl Default for M3RagdollManager {
    fn default() -> Self {
        Self::new()
    }
}

impl M3RagdollManager {
    pub(super) fn new() -> Self {
        Self::with_config(RagdollConfig::default())
    }

    pub(super) fn with_config(config: RagdollConfig) -> Self {
        Self {
            config,
            corpse_grid: SleepingCorpseGrid::default(),
            entries: FastKeyMap::default(),
            skelmodel_to_key: HashMap::new(),
            monster_to_key: HashMap::new(),
            pending_deaths: Vec::new(),
            recent_gib_deaths: Vec::new(),
            seen_sim_projectiles: HashSet::new(),
            pending_explosions: Vec::new(),
            visual_props: Vec::new(),
            next_visual_prop_id: 1,
            next_visual_seed: 1,
            rig_cache: HashMap::new(),
            gib_profile_cache: HashMap::new(),
            water_splash_lpgrs: None,
            pending_lpgrs: Vec::new(),
            pending_blood_marks: Vec::new(),
            pending_ground_stains: Vec::new(),
            sim_gib_tracks: FastKeyMap::default(),
            recent_splashes: Vec::new(),
            next_corpse_id: 1,
            accumulator: 0.0,
            last_frame_dt: RAGDOLL_FIXED_DT,
            frame_counter: 0,
            last_sim_tick: None,
            last_stats: RagdollStepStats {
                step_ms: 0.0,
                active_count: 0,
                sleeping_count: 0,
                #[cfg(test)]
                reanimating_count: 0,
                #[cfg(test)]
                visually_gibbed_count: 0,
            },
            scratch_skan_world: Vec::new(),
            scratch_bones: Vec::new(),
            scratch_live_bones: Vec::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.corpse_grid.clear();
        self.entries.clear();
        self.skelmodel_to_key.clear();
        self.monster_to_key.clear();
        self.pending_deaths.clear();
        self.recent_gib_deaths.clear();
        self.seen_sim_projectiles.clear();
        self.pending_explosions.clear();
        self.visual_props.clear();
        self.water_splash_lpgrs = None;
        self.pending_lpgrs.clear();
        self.pending_blood_marks.clear();
        self.pending_ground_stains.clear();
        self.sim_gib_tracks.clear();
        self.recent_splashes.clear();
        self.accumulator = 0.0;
        self.last_sim_tick = None;
        self.last_stats = RagdollStepStats {
            step_ms: 0.0,
            active_count: 0,
            sleeping_count: 0,
            #[cfg(test)]
            reanimating_count: 0,
            #[cfg(test)]
            visually_gibbed_count: 0,
        };
    }

    pub(super) fn last_stats(&self) -> RagdollStepStats {
        self.last_stats
    }

    pub(super) fn has_pending_or_active(&self) -> bool {
        !self.pending_deaths.is_empty()
            || !self.recent_gib_deaths.is_empty()
            || !self.pending_explosions.is_empty()
            || self.visual_props.iter().any(|vp| !vp.prop.is_sleeping())
            || self
                .sim_gib_tracks
                .values()
                .any(|t| t.tumbler.as_ref().is_some_and(|p| !p.is_sleeping()))
            || self.entries.values().any(|e| match &e.phase {
                RagdollPhase::Simulating { instance } => !instance.is_sleeping(),
                RagdollPhase::Reanimating { .. } => true,
                RagdollPhase::VisuallyGibbed => false,
            })
    }

    pub(super) fn visual_props(&self) -> impl Iterator<Item = VisualPropRenderItem> + '_ {
        self.visual_props.iter().map(|vp| VisualPropRenderItem {
            id: vp.id,
            skmd_id: vp.skmd_id,
            req_part: vp.req_part,
            unit_tag: vp.unit_tag,
            world_matrix: vp.prop.world_matrix(),
            world_pos: vp.prop.pos,
            contrail_lpgr: vp.contrail_lpgr,
            is_active: !vp.prop.is_sleeping(),
            seed: vp.id as usize,
        })
    }

    pub(super) fn drain_pending_lpgrs(&mut self) -> Vec<PendingVisualLpgr> {
        std::mem::take(&mut self.pending_lpgrs)
    }

    pub(super) fn drain_pending_blood_marks(&mut self) -> Vec<M3BloodMark> {
        std::mem::take(&mut self.pending_blood_marks)
    }

    pub(super) fn drain_pending_ground_stains(&mut self) -> Vec<M3GroundStain> {
        std::mem::take(&mut self.pending_ground_stains)
    }

    #[cfg(test)]
    pub(super) fn entry_count(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(super) fn sleeping_grid_len(&self) -> usize {
        self.corpse_grid.len()
    }

    #[cfg(test)]
    pub(super) fn visual_prop_count(&self) -> usize {
        self.visual_props.len()
    }

    pub(super) fn push_death_events(&mut self, events: &[M3DeathVisualEvent]) {
        for &ev in events {
            if ev.death_kind == DEATH_VAPORIZE {
                continue;
            }
            if ev.is_gibbed {
                let already = self
                    .recent_gib_deaths
                    .iter()
                    .any(|g| g.tick == ev.tick && g.object_index == ev.object_index);
                if !already {
                    self.recent_gib_deaths.push(RecentGibDeath {
                        tick: ev.tick,
                        object_index: ev.object_index,
                        monster_index: ev.monster_index,
                        monster_tag: ev.monster_tag,
                        impact_origin: ev.impact_origin,
                        impact_speed: ev.impact_speed,
                        from_behind: ev.from_behind,
                        is_explode: ev.death_kind == DEATH_EXPLODE,
                        unit_pos_world: None,
                        unit_facing_dir_world: [1.0, 0.0, 0.0],
                    });
                }
                continue;
            }
            let already_pending = self.pending_deaths.iter().any(|p| {
                p.tick == ev.tick
                    && p.object_index == ev.object_index
                    && p.object_generation == ev.object_generation
            });
            if !already_pending {
                self.pending_deaths.push(ev);
            }
        }
    }

    pub(super) fn push_explosion_events(&mut self, events: &[M3ExplosionVisualEvent]) {
        for &ev in events {
            if ev.max_radius <= 0 || ev.strength <= 0 {
                continue;
            }
            if matches!(ev.damage_type, 2 | 3 | 6 | 10 | 11 | 12) {
                continue;
            }
            self.pending_explosions.push(ev);
        }
    }

    fn alloc_corpse_id(&mut self) -> CorpseId {
        let id = self.next_corpse_id;
        self.next_corpse_id = self.next_corpse_id.wrapping_add(1).max(1);
        id
    }

    fn alloc_visual_prop_id(&mut self) -> u64 {
        let id = self.next_visual_prop_id;
        self.next_visual_prop_id = self.next_visual_prop_id.wrapping_add(1).max(1);
        id
    }

    fn push_visual_prop(&mut self, spec: VisualPropSpawn) {
        while self.visual_props.len() >= MAX_VISUAL_PROPS {
            let evict_idx = self
                .visual_props
                .iter()
                .enumerate()
                .filter(|(_, vp)| vp.prop.is_sleeping())
                .min_by_key(|(_, vp)| vp.spawn_order)
                .map(|(idx, _)| idx)
                .or_else(|| {
                    self.visual_props
                        .iter()
                        .enumerate()
                        .min_by_key(|(_, vp)| vp.spawn_order)
                        .map(|(idx, _)| idx)
                });
            if let Some(idx) = evict_idx {
                self.visual_props.swap_remove(idx);
            } else {
                break;
            }
        }
        let id = self.alloc_visual_prop_id();
        self.visual_props.push(VisualPropEntry {
            id,
            spawn_order: id,
            skmd_id: spec.skmd_id,
            req_part: spec.req_part,
            unit_tag: spec.unit_tag,
            prop: spec.prop,
            contrail_lpgr: spec.contrail_lpgr,
            blood_mark: spec.blood_mark,
            stain_txst: spec.stain_txst,
            impact_stained: false,
        });
    }

    #[cfg(test)]
    pub(super) fn insert_test_gib_profile(
        &mut self,
        monster_tag: FourCC,
        gib_skmd: FourCC,
        burst_lpgr: Option<FourCC>,
        blood_mark: Option<[u8; 4]>,
        stain_txst: Option<FourCC>,
    ) {
        self.gib_profile_cache.insert(
            monster_tag,
            Some(CachedGibProfile {
                proj_tags: vec![gib_skmd],
                burst_lpgrs: burst_lpgr.into_iter().collect(),
                blood_marks: blood_mark.into_iter().collect(),
                stain_txsts: stain_txst.into_iter().collect(),
                parts: vec![CachedGibPart {
                    skmd_tag: gib_skmd,
                    count_min: 3,
                    count_delta: 0,
                    speed_min: 4.5,
                    speed_delta: 2.0,
                    contrail_lpgr: None,
                    blood_mark,
                    stain_txst,
                }],
            }),
        );
    }

    #[cfg(test)]
    pub(super) fn set_test_water_splash_lpgr(&mut self, lpgr_tag: FourCC) {
        self.water_splash_lpgrs = Some(vec![lpgr_tag]);
    }

    fn ensure_gib_profile(&mut self, archive: &TagArchive, monster_tag: FourCC) {
        if self.gib_profile_cache.contains_key(&monster_tag) {
            return;
        }
        let profile = parse_monster_gib_profile(archive, monster_tag);
        self.gib_profile_cache.insert(monster_tag, profile);
    }

    fn ensure_water_splash_lpgrs(&mut self, archive: &TagArchive, m3_mesh: &M3MeshTag) {
        if self.water_splash_lpgrs.is_some() {
            return;
        }
        let mut lpgrs = Vec::new();
        if let Some(media_id) = m3_mesh.media_tag
            && let Some(raw) = tag_data(archive, b"medi", media_id)
            && let Ok(medi) = MediaDefinition::from_bytes(media_id, &raw)
        {
            for pg_id in medi.projectile_groups.iter().take(6).flatten().copied() {
                if let Some(lpgr_id) = resolve_prgr_splash_lpgr(archive, pg_id)
                    && !lpgrs.contains(&lpgr_id)
                {
                    lpgrs.push(lpgr_id);
                }
            }
        }
        if lpgrs.is_empty()
            && let Some(weather_id) = m3_mesh.weather_tag
            && let Some(part_raw) = tag_data(archive, b"part", weather_id)
            && let Some(def) = crate::particles::ParticleDefinition::parse_m3(&part_raw)
            && let Some(splash_id) = def.splash_group
        {
            lpgrs.push(splash_id);
        }
        self.water_splash_lpgrs = Some(lpgrs);
    }

    fn emit_water_splash(
        &mut self,
        archive: &TagArchive,
        m3_mesh: &M3MeshTag,
        ev: WaterEntryEvent,
    ) {
        self.ensure_water_splash_lpgrs(archive, m3_mesh);
        let lpgr_tag = {
            let Some(tags) = self.water_splash_lpgrs.as_ref() else {
                return;
            };
            if tags.is_empty() {
                return;
            }
            let idx = if ev.downward_speed > 5.0 && tags.len() > 2 {
                2
            } else if ev.downward_speed > 2.5 && tags.len() > 1 {
                1
            } else {
                0
            };
            tags[idx]
        };

        let frame = self.frame_counter;
        self.recent_splashes
            .retain(|&(_, f)| frame.saturating_sub(f) <= SPLASH_DEDUPE_FRAMES);
        let duplicate = self.recent_splashes.iter().any(|&(p, _)| {
            let dx = p[0] - ev.pos_world[0];
            let dz = p[1] - ev.pos_world[2];
            dx * dx + dz * dz <= SPLASH_DEDUPE_RADIUS_SQ
        });
        if duplicate {
            return;
        }
        self.recent_splashes
            .push(([ev.pos_world[0], ev.pos_world[2]], frame));
        let seed = self.next_visual_seed;
        self.next_visual_seed = self.next_visual_seed.wrapping_add(1);
        self.pending_lpgrs.push(PendingVisualLpgr {
            world_pos: ev.pos_world,
            facing: (seed as u16).wrapping_mul(257),
            lpgr_tag,
            unit_tag: None,
            seed,
        });
    }

    #[cfg(test)]
    pub(super) fn insert_test_skmd(
        &mut self,
        skmd_id: FourCC,
        parts: &[SkmdPart],
        skan: Option<SkanTag>,
    ) {
        let cached_parts = parts
            .iter()
            .filter_map(|part| {
                let prepared = PreparedSkmdPart::from_part(part)?;
                let skan_bone_map = skan
                    .as_ref()
                    .map(|s| prepared.build_skan_bone_map(s))
                    .unwrap_or_default();
                let rig = RagdollRig::from_part(part);
                Some(CachedRagdollPart {
                    prepared,
                    skan_bone_map,
                    rig,
                    weight: part.permutation_weight(),
                })
            })
            .collect::<Vec<_>>();
        self.rig_cache.insert(
            skmd_id,
            (!cached_parts.is_empty()).then_some(CachedRagdollSkmd {
                skan,
                parts: cached_parts,
            }),
        );
    }

    fn ensure_cached_skmd(&mut self, archive: &TagArchive, skmd_id: FourCC) {
        if self.rig_cache.contains_key(&skmd_id) {
            return;
        }
        let loaded = tag_data(archive, b"skmd", skmd_id)
            .and_then(|raw| SkmdTag::from_bytes(&raw).ok())
            .and_then(|skmd| {
                let skan = skmd
                    .skan_tag
                    .and_then(|id| tag_data(archive, b"skan", id))
                    .and_then(|d| SkanTag::from_bytes(&d).ok());
                let mut parts = Vec::with_capacity(skmd.parts.len());
                for part in &skmd.parts {
                    let Some(prepared) = PreparedSkmdPart::from_part(part) else {
                        continue;
                    };
                    let skan_bone_map = skan
                        .as_ref()
                        .map(|s| prepared.build_skan_bone_map(s))
                        .unwrap_or_default();
                    let rig = RagdollRig::from_part(part);
                    parts.push(CachedRagdollPart {
                        prepared,
                        skan_bone_map,
                        rig,
                        weight: part.permutation_weight(),
                    });
                }
                (!parts.is_empty()).then_some(CachedRagdollSkmd { skan, parts })
            });
        self.rig_cache.insert(skmd_id, loaded);
    }

    fn evaluate_part_pose_into(
        cached: &CachedRagdollSkmd,
        part_idx: usize,
        pose: Option<SkanPoseBlend>,
        scratch_skan_world: &mut Vec<Mat4Cols>,
        out_bones: &mut Vec<Mat4Cols>,
    ) {
        let Some(part) = cached.parts.get(part_idx) else {
            out_bones.clear();
            return;
        };
        let pose_blend = pose.unwrap_or_else(|| SkanPoseBlend::integer(0, 0, true));
        part.prepared.evaluate_bones_zup_blended_into(
            cached.skan.as_ref(),
            Some(&part.skan_bone_map),
            pose_blend,
            scratch_skan_world,
            out_bones,
        );
    }

    fn remove_entry_and_wake(&mut self, key: RagdollKey) {
        let Some(entry) = self.entries.remove(&key) else {
            return;
        };
        if entry.skelmodel_id != 0 && self.skelmodel_to_key.get(&entry.skelmodel_id) == Some(&key) {
            self.skelmodel_to_key.remove(&entry.skelmodel_id);
        }
        if let Some(mi) = entry.monster_index
            && self.monster_to_key.get(&mi) == Some(&key)
        {
            self.monster_to_key.remove(&mi);
        }
        let woken = self.corpse_grid.remove(entry.corpse_id);
        self.wake_corpse_ids(woken);
    }

    fn wake_corpse_ids(&mut self, mut queue: Vec<CorpseId>) {
        let mut seen = HashSet::new();
        while let Some(cid) = queue.pop() {
            if !seen.insert(cid) {
                continue;
            }
            for entry in self.entries.values_mut() {
                if entry.corpse_id == cid {
                    if let RagdollPhase::Simulating { instance } = &mut entry.phase
                        && instance.is_sleeping()
                    {
                        let more = instance.wake(&mut self.corpse_grid, cid);
                        queue.extend(more);
                    }
                    break;
                }
            }
        }
    }

    fn take_pending_by_skelmodel(&mut self, skelmodel_id: u64) -> Option<M3DeathVisualEvent> {
        if skelmodel_id == 0 {
            return None;
        }
        let pos = self
            .pending_deaths
            .iter()
            .position(|ev| ev.skelmodel_id == skelmodel_id)?;
        Some(self.pending_deaths.swap_remove(pos))
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_entry(
        &mut self,
        archive: &TagArchive,
        mesh: &MeshTag,
        key: RagdollKey,
        skmd_id: FourCC,
        req_part: i16,
        part_seed: usize,
        pose: Option<SkanPoseBlend>,
        world_pos: [f32; 3],
        yaw: f32,
        pitch: f32,
        roll: f32,
        scale: f32,
        unit_tag: Option<FourCC>,
        attached_skmds: &[M3AttachedSkmdSnapshot],
        ev: M3DeathVisualEvent,
    ) {
        self.ensure_cached_skmd(archive, skmd_id);
        let Some(cached) = self.rig_cache.get(&skmd_id).and_then(Option::as_ref) else {
            return;
        };
        let part_idx = cached.pick_part_index(req_part, part_seed);
        let Some(rig) = cached.parts.get(part_idx).and_then(|p| p.rig.as_ref()) else {
            return;
        };
        let parent_part_scale = rig.part_scale;

        Self::evaluate_part_pose_into(
            cached,
            part_idx,
            pose,
            &mut self.scratch_skan_world,
            &mut self.scratch_bones,
        );
        let model_matrix = m3_model_matrix_ypr(world_pos, yaw, pitch, roll, scale);
        let impact_origin_world = Some(m3_fixed_to_world(
            mesh,
            ev.impact_origin[0],
            ev.impact_origin[1],
            ev.impact_origin[2],
        ));
        let impulse = DeathImpulseParams {
            unit_pos_world: world_pos,
            unit_facing_dir_world: [-yaw.cos(), 0.0, yaw.sin()],
            impact_origin_world,
            impact_speed: ev.impact_speed as f32,
            from_behind: ev.from_behind,
            is_explode: ev.death_kind == DEATH_EXPLODE,
            object_index: ev.object_index as u32,
            death_tick: ev.tick,
        };
        let instance = RagdollInstance::spawn(rig, &self.scratch_bones, model_matrix, &impulse);

        struct DetachedAttachmentSpec {
            skmd_id: FourCC,
            req_part: i16,
            pos: [f32; 3],
            vel: [f32; 3],
            rot: [f32; 4],
        }
        let mut detached_specs: Vec<DetachedAttachmentSpec> = Vec::new();
        if !attached_skmds.is_empty() {
            for att in attached_skmds {
                let bone_idx = usize::from(att.bone_slot);
                if let Some((pos, rot)) = instance.bone_world_transform(rig, bone_idx) {
                    let vel = instance.bone_velocity_world(rig, bone_idx);
                    detached_specs.push(DetachedAttachmentSpec {
                        skmd_id: att.skmd_tag,
                        req_part: att.skmd_part as i16,
                        pos,
                        vel,
                        rot,
                    });
                }
            }
        } else {
            for att in &rig.attachments {
                if let Some(child_skmd) = att.skmd_tag
                    && let Some((pos, rot)) = instance.bone_world_transform(rig, att.bone_index)
                {
                    let vel = instance.bone_velocity_world(rig, att.bone_index);
                    detached_specs.push(DetachedAttachmentSpec {
                        skmd_id: child_skmd,
                        req_part: -1,
                        pos,
                        vel,
                        rot,
                    });
                }
            }
        }

        for (att_idx, spec) in detached_specs.into_iter().enumerate() {
            let child_skmd = spec.skmd_id;
            let child_req_part = spec.req_part;
            let b_pos = spec.pos;
            let b_vel = spec.vel;
            let b_rot = spec.rot;
            self.ensure_cached_skmd(archive, child_skmd);
            let child_part_scale = self
                .rig_cache
                .get(&child_skmd)
                .and_then(Option::as_ref)
                .and_then(|c| {
                    let pi = c.pick_part_index(child_req_part, part_seed.wrapping_add(att_idx));
                    c.parts.get(pi).map(|p| p.prepared.part_scale())
                })
                .unwrap_or(parent_part_scale);
            let rel_scale = if child_part_scale > 1e-6 {
                parent_part_scale / child_part_scale
            } else {
                parent_part_scale
            };
            let prop_scale = scale * rel_scale;
            let prop = DetachedProp::spawn_from_attachment(
                b_pos,
                b_vel,
                b_rot,
                prop_scale,
                ev.object_index as u32,
                ev.tick,
                att_idx as u32,
            );
            self.push_visual_prop(VisualPropSpawn {
                skmd_id: child_skmd,
                req_part: child_req_part,
                unit_tag,
                prop,
                contrail_lpgr: None,
                blood_mark: None,
                stain_txst: None,
            });
        }

        if self.entries.contains_key(&key) {
            self.remove_entry_and_wake(key);
        }
        let corpse_id = self.alloc_corpse_id();
        self.entries.insert(
            key,
            RagdollEntry {
                corpse_id,
                object_index: ev.object_index,
                skelmodel_id: ev.skelmodel_id,
                monster_index: None,
                monster_tag: ev.monster_tag,
                unit_tag,
                skmd_id,
                primary_part_idx: part_idx,
                death_tick: ev.tick,
                spawn_model_matrix: model_matrix,
                phase: RagdollPhase::Simulating {
                    instance: Box::new(instance),
                },
                last_seen_frame: self.frame_counter,
                remaps: HashMap::new(),
            },
        );
        if ev.skelmodel_id != 0 {
            self.skelmodel_to_key.insert(ev.skelmodel_id, key);
        }
    }

    fn process_pending_explosions(
        &mut self,
        archive: &TagArchive,
        mesh: &MeshTag,
        current_tick: u32,
    ) {
        if self.pending_explosions.is_empty() {
            return;
        }
        let mut ready = Vec::new();
        let mut later = Vec::new();
        for ev in self.pending_explosions.drain(..) {
            if ev.tick <= current_tick {
                ready.push(ev);
            } else {
                later.push(ev);
            }
        }
        self.pending_explosions = later;

        let mut all_woken: Vec<CorpseId> = Vec::new();
        for ev in ready {
            let origin_world = m3_fixed_to_world(mesh, ev.origin[0], ev.origin[1], ev.origin[2]);
            let max_radius_world = (ev.max_radius as f32 / 512.0).max(0.0);
            if max_radius_world <= 1e-3 {
                continue;
            }
            let kb =
                ((i32::from(ev.velocity_scale.max(256)) * ev.strength) >> 12).clamp(32, 256) as f32;
            let blast_strength = (kb / 256.0) * 14.0;
            let can_gib = ev.strength >= EXPLOSION_GIB_MIN_STRENGTH;
            let guaranteed_gib_radius = max_radius_world * EXPLOSION_GIB_GUARANTEED_RADIUS_FRACTION;
            let chance_gib_radius = max_radius_world * EXPLOSION_GIB_CHANCE_RADIUS_FRACTION;

            for vp in &mut self.visual_props {
                vp.prop.apply_blast_impulse(
                    origin_world,
                    max_radius_world,
                    blast_strength * 1.15,
                    ev.tick,
                    vp.id as u32,
                );
            }
            for (&(obj_idx, _), track) in &mut self.sim_gib_tracks {
                if let Some(tumbler) = track.tumbler.as_mut() {
                    tumbler.apply_blast_impulse(
                        origin_world,
                        max_radius_world,
                        blast_strength * 1.15,
                        ev.tick,
                        obj_idx as u32,
                    );
                }
            }

            struct BlastCandidate {
                key: RagdollKey,
                monster_tag: FourCC,
                unit_tag: Option<FourCC>,
                object_index: usize,
                death_tick: u32,
                root_world: [f32; 3],
                dist: f32,
            }
            let candidate_keys: Vec<BlastCandidate> = self
                .entries
                .iter()
                .filter_map(|(&key, entry)| {
                    let RagdollPhase::Simulating { instance } = &entry.phase else {
                        return None;
                    };
                    let root_world = instance.root_pos_world();
                    let dx = root_world[0] - origin_world[0];
                    let dy = root_world[1] - origin_world[1];
                    let dz = root_world[2] - origin_world[2];
                    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
                    (dist < max_radius_world).then_some(BlastCandidate {
                        key,
                        monster_tag: entry.monster_tag,
                        unit_tag: entry.unit_tag,
                        object_index: entry.object_index,
                        death_tick: entry.death_tick,
                        root_world,
                        dist,
                    })
                })
                .collect();

            for candidate in candidate_keys {
                let BlastCandidate {
                    key,
                    monster_tag,
                    unit_tag,
                    object_index: obj_idx,
                    death_tick,
                    root_world,
                    dist,
                } = candidate;
                // Skip visual gibbing and double-impulsing on the same blast that just killed the unit
                // so intact DEATH_EXPLODE ragdolls stay whole and fly through the air.
                if ev.tick <= death_tick.saturating_add(EXPLOSION_SAME_DEATH_GRACE_TICKS) {
                    continue;
                }
                let should_gib = can_gib
                    && (dist < guaranteed_gib_radius
                        || (dist < chance_gib_radius
                            && ragdoll_visual_unit_f32(
                                obj_idx as u64,
                                u64::from(ev.tick),
                                0x61b0_c0de,
                            ) < EXPLOSION_GIB_MID_RING_CHANCE));
                let mut gibbed = false;
                if should_gib {
                    self.ensure_gib_profile(archive, monster_tag);
                    if let Some(profile) = self
                        .gib_profile_cache
                        .get(&monster_tag)
                        .and_then(Option::as_ref)
                        .cloned()
                    {
                        if let Some(entry) = self.entries.get_mut(&key) {
                            let woken = self.corpse_grid.remove(entry.corpse_id);
                            all_woken.extend(woken);
                            entry.phase = RagdollPhase::VisuallyGibbed;
                        }
                        self.spawn_visual_gib_burst(
                            mesh,
                            origin_world,
                            root_world,
                            max_radius_world,
                            blast_strength,
                            obj_idx,
                            ev.tick,
                            unit_tag,
                            &profile,
                        );
                        gibbed = true;
                    }
                }
                if !gibbed
                    && let Some(entry) = self.entries.get_mut(&key)
                    && let RagdollPhase::Simulating { instance } = &mut entry.phase
                    && let Some(woken) = instance.apply_blast_impulse(
                        origin_world,
                        max_radius_world,
                        blast_strength,
                        ev.tick,
                        obj_idx as u32,
                        &mut self.corpse_grid,
                        entry.corpse_id,
                    )
                {
                    all_woken.extend(woken);
                }
            }
        }
        if !all_woken.is_empty() {
            self.wake_corpse_ids(all_woken);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_visual_gib_burst(
        &mut self,
        mesh: &MeshTag,
        origin_world: [f32; 3],
        corpse_world: [f32; 3],
        max_radius_world: f32,
        blast_strength: f32,
        object_index: usize,
        explosion_tick: u32,
        unit_tag: Option<FourCC>,
        profile: &CachedGibProfile,
    ) {
        let obj_u64 = object_index as u64;
        let tick_u64 = u64::from(explosion_tick);

        let radial = [
            corpse_world[0] - origin_world[0],
            (corpse_world[1] - origin_world[1]).max(0.0),
            corpse_world[2] - origin_world[2],
        ];
        let radial_len =
            (radial[0] * radial[0] + radial[1] * radial[1] + radial[2] * radial[2]).sqrt();
        let radial_dir = if radial_len > 1e-4 {
            [
                radial[0] / radial_len,
                radial[1] / radial_len,
                radial[2] / radial_len,
            ]
        } else {
            [0.0, 1.0, 0.0]
        };
        let falloff = (1.0 - radial_len / max_radius_world.max(0.1)).clamp(0.35, 1.0);

        let mut spawned_gibs = 0usize;
        let mut salt = 1u64;
        for part in &profile.parts {
            if spawned_gibs >= MAX_GIBS_PER_CORPSE {
                break;
            }
            let extra = if part.count_delta > 0 {
                (ragdoll_visual_hash(obj_u64, tick_u64, salt) % (u64::from(part.count_delta) + 1))
                    as usize
            } else {
                0
            };
            salt += 1;
            let count =
                (usize::from(part.count_min) + extra).min(MAX_GIBS_PER_CORPSE - spawned_gibs);
            for _ in 0..count {
                let u_ang = ragdoll_visual_unit_f32(obj_u64, tick_u64, salt);
                let u_spd = ragdoll_visual_unit_f32(obj_u64, tick_u64, salt + 1);
                let u_up = ragdoll_visual_unit_f32(obj_u64, tick_u64, salt + 2);
                let u_off = ragdoll_visual_unit_f32(obj_u64, tick_u64, salt + 3);
                salt += 4;

                let theta = u_ang * std::f32::consts::TAU;
                let spread = 0.50 + 0.50 * u_off;
                let dir_x = radial_dir[0] * 0.60 + theta.cos() * spread;
                let dir_z = radial_dir[2] * 0.60 + theta.sin() * spread;
                let horiz_len = (dir_x * dir_x + dir_z * dir_z).sqrt().max(1e-4);
                let base_speed = (part.speed_min * 0.70 + part.speed_delta * 0.60 * u_spd)
                    .max(blast_strength * 0.42 * falloff)
                    .max(2.6);
                let speed = base_speed.clamp(2.6, 7.6);
                let pos = [
                    corpse_world[0] + theta.cos() * 0.20 * u_off,
                    corpse_world[1] + 0.25 + 0.35 * u_up,
                    corpse_world[2] + theta.sin() * 0.20 * u_off,
                ];
                let vel = [
                    (dir_x / horiz_len) * speed,
                    (0.50 + 0.45 * u_up) * speed.min(6.2),
                    (dir_z / horiz_len) * speed,
                ];
                let spin =
                    |s: u64| (ragdoll_visual_unit_f32(obj_u64, tick_u64, s) * 2.0 - 1.0) * 14.0;
                let rot_yaw = theta;
                let rot = [0.0, (rot_yaw * 0.5).sin(), 0.0, (rot_yaw * 0.5).cos()];
                let ang_vel = [spin(salt), spin(salt + 1), spin(salt + 2)];
                salt += 3;

                let prop = DetachedProp::spawn(pos, vel, rot, ang_vel, 0.08, 1.0);
                self.push_visual_prop(VisualPropSpawn {
                    skmd_id: part.skmd_tag,
                    req_part: -1,
                    unit_tag,
                    prop,
                    contrail_lpgr: part.contrail_lpgr,
                    blood_mark: part.blood_mark,
                    stain_txst: part.stain_txst,
                });
                spawned_gibs += 1;
            }
        }

        for (li, &lpgr_tag) in profile.burst_lpgrs.iter().enumerate() {
            let h = ragdoll_visual_hash(obj_u64, tick_u64, 0x1000 + li as u64);
            self.pending_lpgrs.push(PendingVisualLpgr {
                world_pos: [corpse_world[0], corpse_world[1] + 0.25, corpse_world[2]],
                facing: (h & 0xffff) as u16,
                lpgr_tag,
                unit_tag,
                seed: (h >> 32) as u32,
            });
        }

        let center_fixed = lpgr_world_to_fixed(mesh, corpse_world);
        if !profile.blood_marks.is_empty() {
            for i in 0..3usize {
                let mark = profile.blood_marks[i % profile.blood_marks.len()];
                let ox = ((ragdoll_visual_unit_f32(obj_u64, tick_u64, 0x2000 + i as u64 * 2) * 2.0
                    - 1.0)
                    * 280.0) as i32;
                let oy = ((ragdoll_visual_unit_f32(obj_u64, tick_u64, 0x2001 + i as u64 * 2) * 2.0
                    - 1.0)
                    * 280.0) as i32;
                self.pending_blood_marks.push(M3BloodMark {
                    tick: explosion_tick,
                    x: center_fixed[0].saturating_add(ox),
                    y: center_fixed[1].saturating_add(oy),
                    r: mark[0],
                    g: mark[1],
                    b: mark[2],
                    intensity: mark[3],
                });
            }
        }
        for (si, &txst_tag) in profile.stain_txsts.iter().take(2).enumerate() {
            let ox = ((ragdoll_visual_unit_f32(obj_u64, tick_u64, 0x3000 + si as u64 * 2) * 2.0
                - 1.0)
                * 220.0) as i32;
            let oy = ((ragdoll_visual_unit_f32(obj_u64, tick_u64, 0x3001 + si as u64 * 2) * 2.0
                - 1.0)
                * 220.0) as i32;
            self.pending_ground_stains.push(M3GroundStain {
                tick: explosion_tick,
                x: center_fixed[0].saturating_add(ox),
                y: center_fixed[1].saturating_add(oy),
                txst_tag,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn sync_and_step(
        &mut self,
        archive: &TagArchive,
        m3_mesh: &M3MeshTag,
        snapshot: &M3SimSnapshot,
        prev_snapshot: Option<&M3SimSnapshot>,
        alpha: f32,
        sim_dt: f32,
    ) {
        let mesh = &m3_mesh.mesh;
        if self.last_sim_tick.is_some_and(|prev| snapshot.tick < prev) {
            self.clear();
        }
        self.last_sim_tick = Some(snapshot.tick);
        self.frame_counter = self.frame_counter.wrapping_add(1);
        let frame = self.frame_counter;
        let interp_prev = if alpha < 0.9999 { prev_snapshot } else { None };

        let proj_keys: HashSet<RagdollKey> = snapshot
            .projectiles
            .iter()
            .map(|p| (p.object_index, p.object_generation))
            .collect();

        for (proj_idx, p) in snapshot.projectiles.iter().enumerate() {
            let key: RagdollKey = (p.object_index, p.object_generation);
            if let Some(entry) = self.entries.get_mut(&key) {
                entry.last_seen_frame = frame;
                continue;
            }
            if p.skelmodel_id != 0
                && let Some(&old_key) = self.skelmodel_to_key.get(&p.skelmodel_id)
                && old_key != key
                && !proj_keys.contains(&old_key)
                && let Some(mut entry) = self.entries.remove(&old_key)
            {
                // Myth III corpse projectiles rotate object slots across dud-respawn cycles
                // while keeping the inherited skelmodel_id constant.
                entry.last_seen_frame = frame;
                self.skelmodel_to_key.insert(p.skelmodel_id, key);
                if let Some(mi) = entry.monster_index {
                    self.monster_to_key.insert(mi, key);
                }
                self.entries.insert(key, entry);
                continue;
            }
            if p.skelmodel_id != 0
                && let Some(skmd_id) = p.skmd_tag
                && let Some(ev) = self.take_pending_by_skelmodel(p.skelmodel_id)
            {
                let prev_p = interp_prev.and_then(|ps| {
                    ps.projectiles.iter().find(|pp| {
                        pp.object_index == p.object_index
                            && pp.object_generation == p.object_generation
                            && pp.proj_tag == p.proj_tag
                    })
                });
                let xform = interpolate_projectile_transform(mesh, prev_p, p, alpha);
                let scale = if p.scale > 0 {
                    f32::from(p.scale) / 256.0
                } else {
                    1.0
                };
                let seed = if p.skelmodel_id != 0 {
                    p.skelmodel_id as usize
                } else {
                    proj_idx
                };
                let pose = self.build_proj_pose(archive, skmd_id, prev_p, p, alpha);
                self.spawn_entry(
                    archive,
                    mesh,
                    key,
                    skmd_id,
                    p.skmd_part as i16,
                    seed,
                    pose,
                    xform.pos,
                    xform.yaw,
                    xform.pitch,
                    xform.roll,
                    scale,
                    p.unit_tag,
                    &p.attached_skmds,
                    ev,
                );
            }
        }

        for m in &snapshot.monsters {
            if !m.alive {
                continue;
            }
            let existing_key = self
                .monster_to_key
                .get(&m.monster_index)
                .copied()
                .or_else(|| {
                    (m.skelmodel_id != 0)
                        .then(|| self.skelmodel_to_key.get(&m.skelmodel_id).copied())
                        .flatten()
                });

            if let Some(key) = existing_key {
                let is_gibbed = matches!(
                    self.entries.get(&key).map(|e| &e.phase),
                    Some(RagdollPhase::VisuallyGibbed)
                );
                if is_gibbed {
                    self.remove_entry_and_wake(key);
                    continue;
                }
                let prev_m = interp_prev.and_then(|ps| {
                    ps.monsters.get(m.monster_index).filter(|pm| {
                        pm.monster_id == m.monster_id && pm.object_index == m.object_index
                    })
                });
                let (world_pos, yaw) = interpolate_monster_transform(mesh, prev_m, m, alpha);
                let scale = if m.scale > 0 {
                    f32::from(m.scale) / 256.0
                } else {
                    1.0
                };
                let live_matrix = m3_model_matrix_ypr(world_pos, yaw, 0.0, 0.0, scale);
                let mut woken_neighbors = Vec::new();
                if let Some(entry) = self.entries.get_mut(&key) {
                    entry.last_seen_frame = frame;
                    entry.monster_index = Some(m.monster_index);
                    self.monster_to_key.insert(m.monster_index, key);
                    if let RagdollPhase::Simulating { instance } = &entry.phase {
                        let start_bones = self
                            .rig_cache
                            .get(&entry.skmd_id)
                            .and_then(Option::as_ref)
                            .and_then(|c| c.parts.get(entry.primary_part_idx))
                            .and_then(|p| p.rig.as_ref())
                            .map(|rig| rebase_ragdoll_bones_to_matrix(instance, rig, live_matrix))
                            .unwrap_or_else(|| instance.cached_bones_zup().to_vec());
                        woken_neighbors = self.corpse_grid.remove(entry.corpse_id);
                        entry.spawn_model_matrix = live_matrix;
                        entry.phase = RagdollPhase::Reanimating {
                            start_bones_zup: start_bones,
                            elapsed: 0.0,
                        };
                    }
                }
                if !woken_neighbors.is_empty() {
                    self.wake_corpse_ids(woken_neighbors);
                }
            }
        }

        self.pending_deaths
            .retain(|ev| snapshot.tick.saturating_sub(ev.tick) <= MAX_PENDING_DEATH_AGE_TICKS);

        self.launch_sim_gib_tumblers(archive, mesh, snapshot, prev_snapshot, frame);
        self.recent_gib_deaths
            .retain(|ev| snapshot.tick.saturating_sub(ev.tick) <= 2);
        self.seen_sim_projectiles = proj_keys.clone();

        let stale_keys: Vec<RagdollKey> = self
            .entries
            .iter()
            .filter_map(|(&k, e)| (e.last_seen_frame != frame).then_some(k))
            .collect();
        for key in stale_keys {
            self.remove_entry_and_wake(key);
        }

        self.sim_gib_tracks.retain(|k, _| proj_keys.contains(k));

        self.process_pending_explosions(archive, mesh, snapshot.tick);

        if !sim_dt.is_finite() || sim_dt <= 0.0 {
            self.last_frame_dt = 0.0;
            self.update_stats(0.0);
            return;
        }

        let dt = sim_dt.clamp(0.0, MAX_SIM_DT_PER_FRAME);
        self.last_frame_dt = dt;
        let step_start = Instant::now();

        let mut finished_reanims = Vec::new();
        for (&key, entry) in self.entries.iter_mut() {
            if let RagdollPhase::Reanimating { elapsed, .. } = &mut entry.phase {
                *elapsed += dt;
                if *elapsed >= REANIMATION_BLEND_DURATION {
                    finished_reanims.push(key);
                }
            }
        }
        for key in finished_reanims {
            self.remove_entry_and_wake(key);
        }

        let any_active_ragdoll = self.entries.values().any(|e| {
            matches!(&e.phase, RagdollPhase::Simulating { instance } if !instance.is_sleeping())
        });
        let any_active_prop = self.visual_props.iter().any(|vp| !vp.prop.is_sleeping());
        let any_active_sim_gib = self
            .sim_gib_tracks
            .values()
            .any(|t| t.tumbler.as_ref().is_some_and(|p| !p.is_sleeping()));
        if !any_active_ragdoll && !any_active_prop && !any_active_sim_gib {
            self.accumulator = 0.0;
            self.update_stats(0.0);
            return;
        }

        self.accumulator += dt;
        let mut steps = 0usize;
        let mut water_entries: Vec<WaterEntryEvent> = Vec::new();
        let mut landing_blood: Vec<M3BloodMark> = Vec::new();
        let mut landing_stains: Vec<M3GroundStain> = Vec::new();
        if self.accumulator >= RAGDOLL_FIXED_DT {
            let anim_targets = if any_active_ragdoll {
                self.collect_active_anim_targets(archive, snapshot, interp_prev, alpha)
            } else {
                HashMap::new()
            };
            let terrain = M3TerrainQuery::new(mesh);
            let rig_cache = &self.rig_cache;
            let config = &self.config;
            let corpse_grid = &mut self.corpse_grid;
            let visual_props = &mut self.visual_props;
            let sim_gib_tracks = &mut self.sim_gib_tracks;

            let mut active_keys: Vec<RagdollKey> = self
                .entries
                .iter()
                .filter_map(|(&k, e)| {
                    matches!(&e.phase, RagdollPhase::Simulating { instance } if !instance.is_sleeping())
                        .then_some(k)
                })
                .collect();
            active_keys.sort_unstable();

            let mut extracted: Vec<(RagdollKey, RagdollEntry)> =
                Vec::with_capacity(active_keys.len());
            for &k in &active_keys {
                if let Some(entry) = self.entries.remove(&k) {
                    extracted.push((k, entry));
                }
            }

            while self.accumulator >= RAGDOLL_FIXED_DT && steps < MAX_FIXED_STEPS_PER_FRAME {
                self.accumulator -= RAGDOLL_FIXED_DT;
                steps += 1;

                let mut items: Vec<ActiveRagdollItem<'_>> = Vec::with_capacity(extracted.len());
                for (k, entry) in extracted.iter_mut() {
                    let RagdollPhase::Simulating { instance } = &mut entry.phase else {
                        continue;
                    };
                    if instance.is_sleeping() {
                        continue;
                    }
                    let Some(rig) = rig_cache
                        .get(&entry.skmd_id)
                        .and_then(Option::as_ref)
                        .and_then(|c| c.parts.get(entry.primary_part_idx))
                        .and_then(|p| p.rig.as_ref())
                    else {
                        continue;
                    };
                    let anim_target = anim_targets.get(k).map(Vec::as_slice);
                    items.push(ActiveRagdollItem {
                        corpse_id: entry.corpse_id,
                        rig,
                        instance,
                        anim_target_bones_zup: anim_target,
                    });
                }
                if !items.is_empty() {
                    step_active_ragdolls_fixed(&mut items, &terrain, corpse_grid, config);
                    for item in &mut items {
                        water_entries.extend(item.instance.drain_water_entries());
                    }
                }
                for vp in visual_props.iter_mut() {
                    if vp.prop.is_sleeping() {
                        continue;
                    }
                    if let Some(w_ev) = vp.prop.step_fixed(&terrain, config) {
                        water_entries.push(w_ev);
                    }
                    if !vp.impact_stained && vp.prop.touched_ground() {
                        vp.impact_stained = true;
                        let fixed = lpgr_world_to_fixed(mesh, vp.prop.pos);
                        if let Some(mark) = vp.blood_mark {
                            landing_blood.push(M3BloodMark {
                                tick: snapshot.tick,
                                x: fixed[0],
                                y: fixed[1],
                                r: mark[0],
                                g: mark[1],
                                b: mark[2],
                                intensity: mark[3],
                            });
                        }
                        if let Some(txst_tag) = vp.stain_txst {
                            landing_stains.push(M3GroundStain {
                                tick: snapshot.tick,
                                x: fixed[0],
                                y: fixed[1],
                                txst_tag,
                            });
                        }
                    }
                }
                for track in sim_gib_tracks.values_mut() {
                    if let Some(tumbler) = track.tumbler.as_mut()
                        && !tumbler.is_sleeping()
                        && let Some(w_ev) = tumbler.step_fixed(&terrain, config)
                    {
                        water_entries.push(w_ev);
                    }
                }
            }
            for (k, entry) in extracted {
                self.entries.insert(k, entry);
            }
            if steps >= MAX_FIXED_STEPS_PER_FRAME {
                self.accumulator = self.accumulator.min(RAGDOLL_FIXED_DT);
            }
        }

        self.pending_blood_marks.extend(landing_blood);
        self.pending_ground_stains.extend(landing_stains);
        for w_ev in water_entries {
            self.emit_water_splash(archive, m3_mesh, w_ev);
        }

        let elapsed_ms = if steps > 0 {
            step_start.elapsed().as_secs_f64() * 1000.0
        } else {
            0.0
        };
        self.update_stats(elapsed_ms);
    }

    fn launch_sim_gib_tumblers(
        &mut self,
        archive: &TagArchive,
        mesh: &MeshTag,
        snapshot: &M3SimSnapshot,
        prev_snapshot: Option<&M3SimSnapshot>,
        frame: u64,
    ) {
        if self.recent_gib_deaths.is_empty() {
            return;
        }
        for gd in &mut self.recent_gib_deaths {
            if gd.unit_pos_world.is_none() {
                let monster_match = snapshot
                    .monsters
                    .get(gd.monster_index)
                    .filter(|m| m.object_index == gd.object_index || !m.alive)
                    .or_else(|| prev_snapshot.and_then(|ps| ps.monsters.get(gd.monster_index)));
                if let Some(m) = monster_match {
                    let yaw = (f32::from(m.facing) / 65536.0) * std::f32::consts::TAU;
                    gd.unit_pos_world = Some(m3_fixed_to_world(mesh, m.x, m.y, m.z));
                    gd.unit_facing_dir_world = [-yaw.cos(), 0.0, yaw.sin()];
                }
            }
        }

        let monster_tags: Vec<FourCC> = self
            .recent_gib_deaths
            .iter()
            .map(|g| g.monster_tag)
            .collect();
        for mt in monster_tags {
            self.ensure_gib_profile(archive, mt);
        }

        let terrain = M3TerrainQuery::new(mesh);
        for p in &snapshot.projectiles {
            if p.skmd_tag.is_none() {
                continue;
            }
            let key: RagdollKey = (p.object_index, p.object_generation);
            if self.entries.contains_key(&key)
                || self.seen_sim_projectiles.contains(&key)
                || self.sim_gib_tracks.contains_key(&key)
            {
                continue;
            }
            let pos = m3_fixed_to_world(mesh, p.x, p.y, p.z);
            let matched = self.recent_gib_deaths.iter().find(|gd| {
                if snapshot.tick.saturating_sub(gd.tick) > 2 {
                    return false;
                }
                let is_monster_gib = self
                    .gib_profile_cache
                    .get(&gd.monster_tag)
                    .and_then(Option::as_ref)
                    .is_some_and(|prof| prof.proj_tags.contains(&p.proj_tag));
                if !is_monster_gib {
                    return false;
                }
                let center = gd.unit_pos_world.unwrap_or_else(|| {
                    m3_fixed_to_world(
                        mesh,
                        gd.impact_origin[0],
                        gd.impact_origin[1],
                        gd.impact_origin[2],
                    )
                });
                let dx = pos[0] - center[0];
                let dz = pos[2] - center[2];
                dx * dx + dz * dz <= 2.56
            });
            let Some(&gd) = matched else {
                continue;
            };

            let impact_world = m3_fixed_to_world(
                mesh,
                gd.impact_origin[0],
                gd.impact_origin[1],
                gd.impact_origin[2],
            );
            let center_world = gd.unit_pos_world.unwrap_or(pos);
            let knock_raw = [
                center_world[0] - impact_world[0],
                0.0,
                center_world[2] - impact_world[2],
            ];
            let knock_len = (knock_raw[0] * knock_raw[0] + knock_raw[2] * knock_raw[2]).sqrt();
            let knock_dir = if knock_len > 1e-4 {
                [knock_raw[0] / knock_len, 0.0, knock_raw[2] / knock_len]
            } else if gd.from_behind {
                gd.unit_facing_dir_world
            } else {
                [
                    -gd.unit_facing_dir_world[0],
                    0.0,
                    -gd.unit_facing_dir_world[2],
                ]
            };

            let obj_u64 = gd.object_index as u64;
            let tick_u64 = u64::from(gd.tick);
            let salt = (p.object_index as u64).wrapping_mul(17) ^ u64::from(p.object_generation);
            let u_ang = ragdoll_visual_unit_f32(obj_u64, tick_u64, salt ^ 0x101);
            let u_spd = ragdoll_visual_unit_f32(obj_u64, tick_u64, salt ^ 0x202);
            let u_up = ragdoll_visual_unit_f32(obj_u64, tick_u64, salt ^ 0x303);
            let theta = u_ang * std::f32::consts::TAU;

            let raw_imp = (gd.impact_speed.clamp(0, 256) as f32) / 256.0;
            let dir_speed = if gd.is_explode {
                (raw_imp * 6.5).max(2.8)
            } else {
                (raw_imp * 5.2).max(2.2)
            };
            let radial_speed = if gd.is_explode {
                1.8 + 2.2 * u_spd
            } else {
                1.4 + 1.8 * u_spd
            };

            let sim_vx = -f32::from(p.vx) / 512.0 / SIM_TICK_SECONDS;
            let sim_vy = f32::from(p.vz) / 512.0 / SIM_TICK_SECONDS;
            let sim_vz = f32::from(p.vy) / 512.0 / SIM_TICK_SECONDS;

            let vel = [
                sim_vx * 0.35 + knock_dir[0] * dir_speed + theta.cos() * radial_speed,
                sim_vy.clamp(0.0, 4.5) * 0.4
                    + (2.0 + 2.0 * u_up + if gd.is_explode { 0.8 } else { 0.0 }),
                sim_vz * 0.35 + knock_dir[2] * dir_speed + theta.sin() * radial_speed,
            ];
            let spin =
                |s: u64| (ragdoll_visual_unit_f32(obj_u64, tick_u64, salt ^ s) * 2.0 - 1.0) * 14.0;
            let ang_vel = [spin(0x404), spin(0x505), spin(0x606)];
            let yaw = (f32::from(p.facing) / 65536.0) * std::f32::consts::TAU;
            let rot = [0.0, (yaw * 0.5).sin(), 0.0, (yaw * 0.5).cos()];
            let scale = if p.scale > 0 {
                f32::from(p.scale) / 256.0
            } else {
                1.0
            };
            let sample = terrain.sample(pos[0], pos[2]);
            let spawn_pos = [pos[0], pos[1].max(sample.ground_y + 0.14), pos[2]];
            let tumbler = DetachedProp::spawn(spawn_pos, vel, rot, ang_vel, 0.08, scale);
            self.sim_gib_tracks.insert(
                key,
                SimGibTrack {
                    prev_world_y: spawn_pos[1],
                    was_submerged: sample
                        .water_y
                        .is_some_and(|wy| wy > sample.ground_y && spawn_pos[1] <= wy),
                    smoothed_yaw: yaw,
                    smoothed_pitch: 0.0,
                    smoothed_roll: 0.0,
                    resting_time: 0.0,
                    tumbler: Some(tumbler),
                    settled: None,
                    last_seen_frame: frame,
                },
            );
        }
    }

    pub(super) fn sim_gib_tumbler_pos(&self, key: RagdollKey) -> Option<[f32; 3]> {
        if self.sim_gib_tracks.is_empty() {
            return None;
        }
        self.sim_gib_tracks
            .get(&key)
            .and_then(|t| t.tumbler.as_ref())
            .map(|p| p.pos)
    }

    #[cfg(test)]
    pub(super) fn resolve_sim_projectile_matrix(
        &mut self,
        archive: &TagArchive,
        m3_mesh: &M3MeshTag,
        prev_p: Option<&M3ProjectileSnapshot>,
        cur_p: &M3ProjectileSnapshot,
        alpha: f32,
        scale: f32,
    ) -> ([f32; 3], Mat4Cols) {
        let base = interpolate_projectile_transform(&m3_mesh.mesh, prev_p, cur_p, alpha);
        if let Some(resolved) = self
            .resolve_sim_projectile_matrix_opt(archive, m3_mesh, prev_p, cur_p, &base, alpha, scale)
        {
            return resolved;
        }
        (
            base.pos,
            m3_model_matrix_ypr(base.pos, base.yaw, base.pitch, base.roll, scale),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn resolve_sim_projectile_matrix_opt(
        &mut self,
        archive: &TagArchive,
        m3_mesh: &M3MeshTag,
        prev_p: Option<&M3ProjectileSnapshot>,
        cur_p: &M3ProjectileSnapshot,
        base: &ProjectileTransform,
        alpha: f32,
        scale: f32,
    ) -> Option<([f32; 3], Mat4Cols)> {
        let stationary = is_stationary_projectile(prev_p, cur_p);
        if stationary && self.sim_gib_tracks.is_empty() {
            return None;
        }

        let key: RagdollKey = (cur_p.object_index, cur_p.object_generation);
        if stationary {
            let track = self.sim_gib_tracks.get_mut(&key)?;
            if let Some(tumbler) = track.tumbler.as_ref() {
                return Some((tumbler.pos, scaled_tumbler_matrix(tumbler, scale)));
            }
            let scale_bits = scale.to_bits();
            if let Some(settled) = track.settled
                && settled.matches(cur_p, scale_bits)
            {
                track.last_seen_frame = self.frame_counter;
                return Some((settled.pos, settled.matrix));
            }
        } else if let Some(track) = self.sim_gib_tracks.get(&key)
            && let Some(tumbler) = track.tumbler.as_ref()
        {
            return Some((tumbler.pos, scaled_tumbler_matrix(tumbler, scale)));
        }

        let (xform, settled_clean) = self.smooth_sim_projectile_transform_with_base(
            archive, m3_mesh, prev_p, cur_p, base, alpha, stationary,
        );
        let matches_base = xform.pos == base.pos
            && xform.yaw == base.yaw
            && xform.pitch == base.pitch
            && xform.roll == base.roll;
        if settled_clean {
            if matches_base {
                self.sim_gib_tracks.remove(&key);
                return None;
            }
            let mat = m3_model_matrix_ypr(xform.pos, xform.yaw, xform.pitch, xform.roll, scale);
            if let Some(track) = self.sim_gib_tracks.get_mut(&key) {
                track.settled = Some(SettledSimGib {
                    x: cur_p.x,
                    y: cur_p.y,
                    z: cur_p.z,
                    facing: cur_p.facing,
                    scale_bits: scale.to_bits(),
                    pos: xform.pos,
                    matrix: mat,
                });
            }
            return Some((xform.pos, mat));
        }
        if matches_base {
            return None;
        }
        Some((
            xform.pos,
            m3_model_matrix_ypr(xform.pos, xform.yaw, xform.pitch, xform.roll, scale),
        ))
    }

    #[cfg(test)]
    pub(super) fn smooth_sim_projectile_transform(
        &mut self,
        archive: &TagArchive,
        m3_mesh: &M3MeshTag,
        prev_p: Option<&M3ProjectileSnapshot>,
        cur_p: &M3ProjectileSnapshot,
        alpha: f32,
    ) -> ProjectileTransform {
        let base = interpolate_projectile_transform(&m3_mesh.mesh, prev_p, cur_p, alpha);
        let stationary = is_stationary_projectile(prev_p, cur_p);
        self.smooth_sim_projectile_transform_with_base(
            archive, m3_mesh, prev_p, cur_p, &base, alpha, stationary,
        )
        .0
    }

    #[allow(clippy::too_many_arguments)]
    fn smooth_sim_projectile_transform_with_base(
        &mut self,
        archive: &TagArchive,
        m3_mesh: &M3MeshTag,
        prev_p: Option<&M3ProjectileSnapshot>,
        cur_p: &M3ProjectileSnapshot,
        base: &ProjectileTransform,
        alpha: f32,
        stationary: bool,
    ) -> (ProjectileTransform, bool) {
        let mesh = &m3_mesh.mesh;
        let a = alpha.clamp(0.0, 1.0);
        let mut pos = base.pos;

        if !stationary
            && a < 0.9999
            && let Some(pp) = prev_p
        {
            let dx = cur_p.x.saturating_sub(pp.x);
            let dy = cur_p.y.saturating_sub(pp.y);
            let dz = cur_p.z.saturating_sub(pp.z);
            if dx.abs() <= M3_INTERP_TELEPORT_FIXED
                && dy.abs() <= M3_INTERP_TELEPORT_FIXED
                && dz.abs() <= M3_INTERP_TELEPORT_FIXED
            {
                let p0 = m3_fixed_to_world(mesh, pp.x, pp.y, pp.z);
                let p1 = m3_fixed_to_world(mesh, cur_p.x, cur_p.y, cur_p.z);
                let v0 = [
                    -f32::from(pp.vx) / 512.0,
                    f32::from(pp.vz) / 512.0,
                    f32::from(pp.vy) / 512.0,
                ];
                let v1 = [
                    -f32::from(cur_p.vx) / 512.0,
                    f32::from(cur_p.vz) / 512.0,
                    f32::from(cur_p.vy) / 512.0,
                ];
                let t2 = a * a;
                let t3 = t2 * a;
                let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
                let h10 = t3 - 2.0 * t2 + a;
                let h01 = -2.0 * t3 + 3.0 * t2;
                let h11 = t3 - t2;
                for axis in 0..3 {
                    pos[axis] = h00 * p0[axis] + h10 * v0[axis] + h01 * p1[axis] + h11 * v1[axis];
                }
            }
        }

        let terrain = M3TerrainQuery::new(mesh);
        let (ground_y, water_y_opt) = terrain.sample_height_and_water(pos[0], pos[2]);
        if pos[1] < ground_y {
            pos[1] = ground_y;
        }

        let vel_sum =
            i32::from(cur_p.vx).abs() + i32::from(cur_p.vy).abs() + i32::from(cur_p.vz).abs();
        let is_resting =
            vel_sum <= SIM_GIB_REST_VEL_SUM && pos[1] <= ground_y + SIM_GIB_REST_HEIGHT_MARGIN;
        let is_submerged =
            water_y_opt.is_some_and(|water_y| water_y > ground_y && pos[1] <= water_y);

        let key: RagdollKey = (cur_p.object_index, cur_p.object_generation);
        let dt = self.last_frame_dt.max(0.0);
        let mut splash_ev: Option<WaterEntryEvent> = None;
        let mut settled_clean = false;

        let (yaw, pitch, roll) = if let Some(track) = self.sim_gib_tracks.get_mut(&key) {
            track.settled = None;
            if !track.was_submerged
                && is_submerged
                && let Some(water_y) = water_y_opt
            {
                let sim_down = -f32::from(cur_p.vz) / 512.0 / SIM_TICK_SECONDS;
                let frame_down = if dt > 1e-4 {
                    (track.prev_world_y - pos[1]) / dt
                } else {
                    0.0
                };
                let down_speed = sim_down.max(frame_down);
                if down_speed >= WATER_SPLASH_MIN_SPEED {
                    splash_ev = Some(WaterEntryEvent {
                        pos_world: [pos[0], water_y, pos[2]],
                        downward_speed: down_speed,
                    });
                }
            }
            track.was_submerged = is_submerged;
            track.prev_world_y = pos[1];
            track.last_seen_frame = self.frame_counter;

            if is_resting {
                track.resting_time += dt;
                let blend = 1.0 - (-SIM_GIB_ANGULAR_DAMP_RATE * dt).exp();
                track.smoothed_yaw =
                    lerp_angle_shortest(track.smoothed_yaw, base.yaw, blend * 0.25);
                track.smoothed_pitch = lerp_angle_shortest(track.smoothed_pitch, 0.0, blend);
                track.smoothed_roll = lerp_angle_shortest(track.smoothed_roll, 0.0, blend);
                if stationary
                    && track.smoothed_pitch.abs() < 1e-4
                    && track.smoothed_roll.abs() < 1e-4
                    && shortest_angle_diff(track.smoothed_yaw, base.yaw).abs() < 1e-4
                {
                    track.smoothed_yaw = base.yaw;
                    track.smoothed_pitch = 0.0;
                    track.smoothed_roll = 0.0;
                    settled_clean = true;
                }
            } else {
                track.resting_time = 0.0;
                track.smoothed_yaw = base.yaw;
                track.smoothed_pitch = base.pitch;
                track.smoothed_roll = base.roll;
            }
            (
                track.smoothed_yaw,
                track.smoothed_pitch,
                track.smoothed_roll,
            )
        } else {
            self.sim_gib_tracks.insert(
                key,
                SimGibTrack {
                    prev_world_y: pos[1],
                    was_submerged: is_submerged,
                    smoothed_yaw: base.yaw,
                    smoothed_pitch: base.pitch,
                    smoothed_roll: base.roll,
                    resting_time: 0.0,
                    tumbler: None,
                    settled: None,
                    last_seen_frame: self.frame_counter,
                },
            );
            (base.yaw, base.pitch, base.roll)
        };

        if let Some(w_ev) = splash_ev {
            self.emit_water_splash(archive, m3_mesh, w_ev);
        }

        (
            ProjectileTransform {
                pos,
                yaw,
                pitch,
                roll,
            },
            settled_clean,
        )
    }

    fn update_stats(&mut self, step_ms: f64) {
        let mut active_count = 0usize;
        let mut sleeping_count = 0usize;
        #[cfg(test)]
        let mut reanimating_count = 0usize;
        #[cfg(test)]
        let mut visually_gibbed_count = 0usize;
        for entry in self.entries.values() {
            match &entry.phase {
                RagdollPhase::Simulating { instance } => {
                    if instance.is_sleeping() {
                        sleeping_count += 1;
                    } else {
                        active_count += 1;
                    }
                }
                RagdollPhase::Reanimating { .. } => {
                    #[cfg(test)]
                    {
                        reanimating_count += 1;
                    }
                }
                RagdollPhase::VisuallyGibbed => {
                    #[cfg(test)]
                    {
                        visually_gibbed_count += 1;
                    }
                }
            }
        }
        self.last_stats = RagdollStepStats {
            step_ms,
            active_count,
            sleeping_count,
            #[cfg(test)]
            reanimating_count,
            #[cfg(test)]
            visually_gibbed_count,
        };
    }

    fn collect_active_anim_targets(
        &mut self,
        archive: &TagArchive,
        snapshot: &M3SimSnapshot,
        interp_prev: Option<&M3SimSnapshot>,
        alpha: f32,
    ) -> HashMap<RagdollKey, Vec<Mat4Cols>> {
        let mut targets = HashMap::new();
        let need_keys: Vec<(RagdollKey, FourCC, usize)> = self
            .entries
            .iter()
            .filter_map(|(&k, e)| match &e.phase {
                RagdollPhase::Simulating { instance }
                    if !instance.is_sleeping()
                        && instance.elapsed() < self.config.active_blend_duration =>
                {
                    Some((k, e.skmd_id, e.primary_part_idx))
                }
                _ => None,
            })
            .collect();

        for (key, skmd_id, part_idx) in need_keys {
            let pose = snapshot
                .projectiles
                .iter()
                .find(|p| (p.object_index, p.object_generation) == key)
                .and_then(|p| {
                    let prev_p = interp_prev.and_then(|ps| {
                        ps.projectiles.iter().find(|pp| {
                            pp.object_index == p.object_index
                                && pp.object_generation == p.object_generation
                                && pp.proj_tag == p.proj_tag
                        })
                    });
                    self.build_proj_pose(archive, skmd_id, prev_p, p, alpha)
                });
            let Some(pose) = pose else {
                continue;
            };
            if let Some(cached) = self.rig_cache.get(&skmd_id).and_then(Option::as_ref) {
                let mut bones = Vec::new();
                Self::evaluate_part_pose_into(
                    cached,
                    part_idx,
                    Some(pose),
                    &mut self.scratch_skan_world,
                    &mut bones,
                );
                if !bones.is_empty() {
                    targets.insert(key, bones);
                }
            }
        }
        targets
    }

    fn build_proj_pose(
        &mut self,
        archive: &TagArchive,
        skmd_id: FourCC,
        prev_p: Option<&M3ProjectileSnapshot>,
        p: &M3ProjectileSnapshot,
        alpha: f32,
    ) -> Option<SkanPoseBlend> {
        let cur_anim = p.anim_index?;
        self.ensure_cached_skmd(archive, skmd_id);
        let frame_count = self
            .rig_cache
            .get(&skmd_id)
            .and_then(Option::as_ref)
            .and_then(|c| c.skan.as_ref())
            .map_or(1, |s| skan_animation_frame_count(s, usize::from(cur_anim)));
        Some(interpolate_skan_pose(
            prev_p.and_then(|pp| pp.anim_index),
            prev_p.map_or(p.frame_index, |pp| pp.frame_index),
            prev_p.map_or(p.frame_frac, |pp| pp.frame_frac),
            prev_p.and_then(|pp| pp.prev_anim),
            prev_p.map_or(p.blend_weight, |pp| pp.blend_weight),
            cur_anim,
            p.frame_index,
            p.frame_frac,
            p.prev_anim,
            p.prev_frame,
            p.blend_weight,
            p.anim_clamped,
            frame_count,
            alpha,
        ))
    }

    pub(super) fn resolve_projectile_bones(
        &mut self,
        key: RagdollKey,
        part_skmd_id: FourCC,
        part_idx: usize,
        part_prepared: &PreparedSkmdPart,
        out_bones: &mut Vec<Mat4Cols>,
    ) -> RagdollResolve {
        self.resolve_entry_bones(key, part_skmd_id, part_idx, part_prepared, None, out_bones)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn resolve_monster_bones<F>(
        &mut self,
        monster_index: usize,
        skelmodel_id: u64,
        part_skmd_id: FourCC,
        part_idx: usize,
        part_prepared: &PreparedSkmdPart,
        eval_live_bones: F,
        out_bones: &mut Vec<Mat4Cols>,
    ) -> RagdollResolve
    where
        F: FnOnce(&mut Vec<Mat4Cols>),
    {
        let Some(key) = self
            .monster_to_key
            .get(&monster_index)
            .copied()
            .or_else(|| {
                (skelmodel_id != 0)
                    .then(|| self.skelmodel_to_key.get(&skelmodel_id).copied())
                    .flatten()
            })
        else {
            return RagdollResolve::Unmanaged;
        };
        let needs_live = matches!(
            self.entries.get(&key).map(|e| &e.phase),
            Some(RagdollPhase::Reanimating { .. })
        );
        if needs_live {
            self.scratch_live_bones.clear();
            eval_live_bones(&mut self.scratch_live_bones);
            let live = std::mem::take(&mut self.scratch_live_bones);
            let res = self.resolve_entry_bones(
                key,
                part_skmd_id,
                part_idx,
                part_prepared,
                Some(&live),
                out_bones,
            );
            self.scratch_live_bones = live;
            res
        } else {
            self.resolve_entry_bones(key, part_skmd_id, part_idx, part_prepared, None, out_bones)
        }
    }

    pub(super) fn resolve_entry_bones(
        &mut self,
        key: RagdollKey,
        part_skmd_id: FourCC,
        part_idx: usize,
        part_prepared: &PreparedSkmdPart,
        live_bones_zup: Option<&[Mat4Cols]>,
        out_bones: &mut Vec<Mat4Cols>,
    ) -> RagdollResolve {
        if self.entries.is_empty() {
            return RagdollResolve::Unmanaged;
        }
        let Some(entry) = self.entries.get_mut(&key) else {
            return RagdollResolve::Unmanaged;
        };
        let is_primary = entry.skmd_id == part_skmd_id && entry.primary_part_idx == part_idx;
        let primary_bone_names = self
            .rig_cache
            .get(&entry.skmd_id)
            .and_then(Option::as_ref)
            .and_then(|c| c.parts.get(entry.primary_part_idx))
            .and_then(|p| p.rig.as_ref())
            .map(|rig| rig.bone_names.as_slice());

        match &entry.phase {
            RagdollPhase::VisuallyGibbed => RagdollResolve::Hidden,
            RagdollPhase::Simulating { instance } => {
                let primary_bones = instance.cached_bones_zup();
                if is_primary {
                    out_bones.clear();
                    out_bones.extend_from_slice(primary_bones);
                } else {
                    let Some(names) = primary_bone_names else {
                        return RagdollResolve::Unmanaged;
                    };
                    let remap = entry
                        .remaps
                        .entry((part_skmd_id, part_idx))
                        .or_insert_with(|| build_ragdoll_bone_remap(names, part_prepared));
                    remap_bones_zup_into(primary_bones, part_prepared, remap, out_bones);
                }
                RagdollResolve::Pose {
                    matrix_override: Some(entry.spawn_model_matrix),
                    suppress_attachments: true,
                }
            }
            RagdollPhase::Reanimating {
                start_bones_zup,
                elapsed,
            } => {
                let Some(live_bones) = live_bones_zup else {
                    return RagdollResolve::Unmanaged;
                };
                let t = (*elapsed / REANIMATION_BLEND_DURATION).clamp(0.0, 1.0);
                if is_primary {
                    blend_bones_zup_into(start_bones_zup, live_bones, t, out_bones);
                } else {
                    let Some(names) = primary_bone_names else {
                        return RagdollResolve::Unmanaged;
                    };
                    let remap = entry
                        .remaps
                        .entry((part_skmd_id, part_idx))
                        .or_insert_with(|| build_ragdoll_bone_remap(names, part_prepared));
                    remap_bones_zup_into(
                        start_bones_zup,
                        part_prepared,
                        remap,
                        &mut self.scratch_bones,
                    );
                    blend_bones_zup_into(&self.scratch_bones, live_bones, t, out_bones);
                }
                RagdollResolve::Pose {
                    matrix_override: None,
                    suppress_attachments: false,
                }
            }
        }
    }
}

fn optional_fourcc_at(data: &[u8], off: usize) -> Option<FourCC> {
    let bytes: [u8; 4] = data.get(off..off + 4)?.try_into().ok()?;
    let raw = u32::from_be_bytes(bytes);
    if raw == 0 || raw == u32::MAX {
        None
    } else {
        Some(FourCC(bytes))
    }
}

fn collect_prgr_gib_profile(
    archive: &TagArchive,
    prgr_id: FourCC,
    depth: usize,
    visited_prgrs: &mut HashSet<FourCC>,
    profile: &mut CachedGibProfile,
) {
    if depth > 2 || !visited_prgrs.insert(prgr_id) {
        return;
    }
    let Some(prgr_raw) = tag_data(archive, b"prgr", prgr_id) else {
        return;
    };
    let Ok(prgr) = ProjectileGroupDefinition::from_bytes(prgr_id, &prgr_raw) else {
        return;
    };

    if let Some(lg) = prgr.local_group
        && archive.find_tag_by_id(FourCC::new(*b"lpgr"), lg).is_some()
        && !profile.burst_lpgrs.contains(&lg)
    {
        profile.burst_lpgrs.push(lg);
    }

    for part in &prgr.parts {
        for pid in [part.projectile, part.projectile_18].into_iter().flatten() {
            if !profile.proj_tags.contains(&pid) {
                profile.proj_tags.push(pid);
            }
        }
        let Some(proj_id) = part.projectile else {
            continue;
        };
        let Some(proj_raw) = tag_data(archive, b"proj", proj_id) else {
            continue;
        };
        let Ok(proj) = M3ProjectileTag::from_bytes(proj_id, &proj_raw) else {
            continue;
        };
        let blood_mark =
            if (proj.flags & 0x8000) != 0 && proj_raw.len() >= 0x96 && proj_raw[0x95] > 0 {
                Some([
                    proj_raw[0x92],
                    proj_raw[0x93],
                    proj_raw[0x94],
                    proj_raw[0x95],
                ])
            } else {
                None
            };
        if let Some(mark) = blood_mark
            && !profile.blood_marks.contains(&mark)
        {
            profile.blood_marks.push(mark);
        }
        let stain_txst = proj
            .texture_stack
            .filter(|&id| archive.find_tag_by_id(FourCC::new(*b"txst"), id).is_some());
        if let Some(tx) = stain_txst
            && !profile.stain_txsts.contains(&tx)
        {
            profile.stain_txsts.push(tx);
        }
        let contrail_lpgr = proj
            .local_proj_group
            .filter(|&id| archive.find_tag_by_id(FourCC::new(*b"lpgr"), id).is_some());
        if let Some(skmd_tag) = proj.skmd_tag {
            if archive
                .find_tag_by_id(FourCC::new(*b"skmd"), skmd_tag)
                .is_some()
            {
                let (c_min, c_delta) = part.count();
                let raw_spd = i16::from_be_bytes([proj_raw[0x20], proj_raw[0x21]]).max(0) as f32;
                let raw_spd_d = i16::from_be_bytes([proj_raw[0x22], proj_raw[0x23]]).max(0) as f32;
                profile.parts.push(CachedGibPart {
                    skmd_tag,
                    count_min: c_min.clamp(1, 6) as u8,
                    count_delta: c_delta.clamp(0, 4) as u8,
                    speed_min: (raw_spd / 512.0 * 30.0).clamp(2.5, 9.0),
                    speed_delta: (raw_spd_d / 512.0 * 30.0).clamp(0.5, 4.0),
                    contrail_lpgr,
                    blood_mark,
                    stain_txst,
                });
            }
        } else {
            if let Some(lg) = contrail_lpgr
                && !profile.burst_lpgrs.contains(&lg)
            {
                profile.burst_lpgrs.push(lg);
            }
            if let Some(det_pg) = proj.detonation_group {
                collect_prgr_gib_profile(archive, det_pg, depth + 1, visited_prgrs, profile);
            }
            if let Some(sec_pg) = proj.secondary_group {
                collect_prgr_gib_profile(archive, sec_pg, depth + 1, visited_prgrs, profile);
            }
            if let Some(sec_p) = proj.secondary_projectile
                && !profile.proj_tags.contains(&sec_p)
            {
                profile.proj_tags.push(sec_p);
            }
        }
    }
}

fn parse_monster_gib_profile(
    archive: &TagArchive,
    monster_tag: FourCC,
) -> Option<CachedGibProfile> {
    let mons_raw = tag_data(archive, b"mons", monster_tag)?;
    let prgr_id = optional_fourcc_at(&mons_raw, 0x194)?;
    let mut visited = HashSet::new();
    let mut profile = CachedGibProfile {
        proj_tags: Vec::new(),
        burst_lpgrs: Vec::new(),
        blood_marks: Vec::new(),
        stain_txsts: Vec::new(),
        parts: Vec::new(),
    };
    collect_prgr_gib_profile(archive, prgr_id, 0, &mut visited, &mut profile);
    if profile.parts.is_empty() && profile.burst_lpgrs.is_empty() && profile.blood_marks.is_empty()
    {
        return None;
    }
    Some(profile)
}

fn resolve_prgr_splash_lpgr(archive: &TagArchive, prgr_id: FourCC) -> Option<FourCC> {
    let raw = tag_data(archive, b"prgr", prgr_id)?;
    let prgr = ProjectileGroupDefinition::from_bytes(prgr_id, &raw).ok()?;
    if let Some(lg) = prgr.local_group
        && archive.find_tag_by_id(FourCC::new(*b"lpgr"), lg).is_some()
    {
        return Some(lg);
    }
    for part in &prgr.parts {
        let Some(proj_id) = part.projectile else {
            continue;
        };
        let Some(proj_raw) = tag_data(archive, b"proj", proj_id) else {
            continue;
        };
        let Ok(proj) = M3ProjectileTag::from_bytes(proj_id, &proj_raw) else {
            continue;
        };
        if let Some(lg) = proj.local_proj_group
            && archive.find_tag_by_id(FourCC::new(*b"lpgr"), lg).is_some()
        {
            return Some(lg);
        }
        if let Some(det_pg) = proj.detonation_group
            && let Some(det_raw) = tag_data(archive, b"prgr", det_pg)
            && let Ok(det) = ProjectileGroupDefinition::from_bytes(det_pg, &det_raw)
            && let Some(lg) = det.local_group
            && archive.find_tag_by_id(FourCC::new(*b"lpgr"), lg).is_some()
        {
            return Some(lg);
        }
    }
    None
}

#[inline]
fn is_stationary_projectile(
    prev_p: Option<&M3ProjectileSnapshot>,
    cur_p: &M3ProjectileSnapshot,
) -> bool {
    cur_p.vx == 0
        && cur_p.vy == 0
        && cur_p.vz == 0
        && prev_p.is_none_or(|pp| {
            pp.x == cur_p.x
                && pp.y == cur_p.y
                && pp.z == cur_p.z
                && pp.vx == 0
                && pp.vy == 0
                && pp.vz == 0
                && pp.facing == cur_p.facing
                && pp.pitch == cur_p.pitch
                && pp.roll == cur_p.roll
        })
}

fn scaled_tumbler_matrix(tumbler: &DetachedProp, scale: f32) -> Mat4Cols {
    let mut m = tumbler.world_matrix();
    if tumbler.scale > 1e-4 && (scale - tumbler.scale).abs() > 1e-4 {
        let factor = scale / tumbler.scale;
        for col in m.iter_mut().take(3) {
            for entry in col.iter_mut().take(3) {
                *entry *= factor;
            }
        }
    }
    m
}

fn shortest_angle_diff(from: f32, to: f32) -> f32 {
    let mut delta = (to - from).rem_euclid(std::f32::consts::TAU);
    if delta > std::f32::consts::PI {
        delta -= std::f32::consts::TAU;
    }
    delta
}

fn lerp_angle_shortest(from: f32, to: f32, t: f32) -> f32 {
    from + shortest_angle_diff(from, to) * t.clamp(0.0, 1.0)
}

fn rebase_ragdoll_bones_to_matrix(
    instance: &RagdollInstance,
    rig: &RagdollRig,
    target_matrix: Mat4Cols,
) -> Vec<Mat4Cols> {
    let translation = [
        target_matrix[3][0],
        target_matrix[3][1],
        target_matrix[3][2],
    ];
    let c0 = [
        target_matrix[0][0],
        target_matrix[0][1],
        target_matrix[0][2],
    ];
    let c1 = [
        target_matrix[1][0],
        target_matrix[1][1],
        target_matrix[1][2],
    ];
    let c2 = [
        target_matrix[2][0],
        target_matrix[2][1],
        target_matrix[2][2],
    ];
    let scale_raw = (c0[0] * c0[0] + c0[1] * c0[1] + c0[2] * c0[2]).sqrt();
    let inv_scale = if scale_raw.is_finite() && scale_raw > 1e-6 {
        1.0 / scale_raw
    } else {
        1.0
    };
    let u0 = [c0[0] * inv_scale, c0[1] * inv_scale, c0[2] * inv_scale];
    let u1 = [c1[0] * inv_scale, c1[1] * inv_scale, c1[2] * inv_scale];
    let u2 = [c2[0] * inv_scale, c2[1] * inv_scale, c2[2] * inv_scale];
    let q_target = quat_from_basis(u0, u1, u2);
    let q_inv = [-q_target[0], -q_target[1], -q_target[2], q_target[3]];

    let mut out = Vec::with_capacity(rig.bone_count);
    for b in 0..rig.bone_count {
        let Some((world_pos, world_rot)) = instance.bone_world_transform(rig, b) else {
            out.push([
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ]);
            continue;
        };
        let d = [
            world_pos[0] - translation[0],
            world_pos[1] - translation[1],
            world_pos[2] - translation[2],
        ];
        let local_pos = [
            (u0[0] * d[0] + u0[1] * d[1] + u0[2] * d[2]) * inv_scale,
            (u1[0] * d[0] + u1[1] * d[1] + u1[2] * d[2]) * inv_scale,
            (u2[0] * d[0] + u2[1] * d[1] + u2[2] * d[2]) * inv_scale,
        ];
        let local_rot = quat_normalize(quat_mul(q_inv, world_rot));
        out.push(bone_yup_to_zup(local_pos, local_rot, rig.part_scale));
    }
    out
}

fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

fn quat_normalize(q: [f32; 4]) -> [f32; 4] {
    let len_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if len_sq > 1e-12 {
        let inv = 1.0 / len_sq.sqrt();
        [q[0] * inv, q[1] * inv, q[2] * inv, q[3] * inv]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

fn quat_from_basis(c0: [f32; 3], c1: [f32; 3], c2: [f32; 3]) -> [f32; 4] {
    let m00 = c0[0];
    let m10 = c0[1];
    let m20 = c0[2];
    let m01 = c1[0];
    let m11 = c1[1];
    let m21 = c1[2];
    let m02 = c2[0];
    let m12 = c2[1];
    let m22 = c2[2];
    let trace = m00 + m11 + m22;
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s]
    };
    quat_normalize(q)
}

#[cfg(test)]
mod tests {

    use mandrake_m3_sim::{DEATH_EXPLODE, DEATH_NORMAL, DEATH_VAPORIZE, M3ProjectileSnapshot};
    use mandrake_tag::m3::SkmdBone;

    use super::super::test_support::{make_monster, test_map, test_snapshot};
    use super::*;

    fn synthetic_skmd_part(bone_specs: &[(&str, i16, [f32; 3])]) -> SkmdPart {
        let bone_count = bone_specs.len();
        let max_v = 3usize;
        let tri_cnt = 1usize;
        let qv_cnt = 4usize;
        let wref_cnt = max_v * 2;

        let uv_off = (SkmdPart::HEADER_SIZE + bone_count * SkmdBone::SIZE + 15) & !15;
        let lod_off = (uv_off + max_v * 8 + 15) & !15;
        let tris_off = lod_off + 0x24;
        let wpb_off = tris_off + tri_cnt * 6;
        let ec_off = wpb_off + bone_count * 2 - max_v * 2;
        let mvt_off = ec_off + max_v * 2;
        let wref_off = mvt_off + tri_cnt * 2;
        let vwc_off = wref_off + wref_cnt * 2;
        let qv_off = (vwc_off + max_v + 15) & !15;
        let total_len = qv_off + qv_cnt * 16;

        let mut raw = vec![0u8; total_len];
        let desc = SkmdPart::GROUP_TABLE_OFFSET;
        raw[desc..desc + 2].copy_from_slice(&(max_v as u16).to_be_bytes());
        raw[desc + 2..desc + 4].copy_from_slice(&(max_v as u16).to_be_bytes());
        raw[desc + 4..desc + 8].copy_from_slice(&(lod_off as u32).to_le_bytes());

        raw[lod_off..lod_off + 2].copy_from_slice(&(qv_cnt as u16).to_be_bytes());
        raw[lod_off + 4..lod_off + 6].copy_from_slice(&(tri_cnt as u16).to_be_bytes());
        raw[lod_off + 6..lod_off + 8].copy_from_slice(&(wref_cnt as u16).to_be_bytes());

        raw[tris_off..tris_off + 2].copy_from_slice(&0u16.to_be_bytes());
        raw[tris_off + 2..tris_off + 4].copy_from_slice(&1u16.to_be_bytes());
        raw[tris_off + 4..tris_off + 6].copy_from_slice(&2u16.to_be_bytes());

        // Bone 0 owns 4 quadverts (3 positions + 1 normal).
        raw[wpb_off..wpb_off + 2].copy_from_slice(&(qv_cnt as u16).to_be_bytes());

        for v in 0..max_v {
            raw[vwc_off + v] = 1;
            let base = wref_off + v * 4;
            raw[base..base + 2].copy_from_slice(&(v as u16).to_be_bytes());
            raw[base + 2..base + 4].copy_from_slice(&3u16.to_be_bytes());
        }

        let qvs = [
            [0.0f32, 0.0, 0.0, 1.0],
            [0.2, 0.0, 0.0, 1.0],
            [0.0, 0.0, 0.2, 1.0],
            [0.0, 0.0, -1.0, 0.0],
        ];
        for (i, qv) in qvs.iter().enumerate() {
            let base = qv_off + i * 16;
            for (j, &val) in qv.iter().enumerate() {
                raw[base + j * 4..base + j * 4 + 4].copy_from_slice(&val.to_be_bytes());
            }
        }

        let bones = bone_specs
            .iter()
            .map(|&(name, parent_index, bind_position)| SkmdBone {
                name: name.to_owned(),
                flags: 0,
                parent_index,
                bind_rotation: [0.0, 0.0, 0.0, 1.0],
                bind_position,
                skmd_tag: None,
                loli_tag: None,
                lpgr_tag: None,
            })
            .collect();

        SkmdPart {
            name: "test".to_owned(),
            texture_stack: None,
            flags: 0,
            quad_count: qv_cnt as u16,
            uv_count: max_v as u16,
            vertex_count: max_v as u16,
            group_count: 1,
            bone_count: bone_count as u16,
            scale: 1.0,
            bones,
            groups: Vec::new(),
            raw_data: raw,
        }
    }

    fn humanoid_part() -> SkmdPart {
        synthetic_skmd_part(&[
            ("pelvis", -1, [0.0, 0.0, 0.90]),
            ("spine", 0, [0.0, 0.0, 0.30]),
            ("head", 1, [0.0, 0.0, 0.30]),
            ("arm_l", 1, [-0.30, 0.0, 0.0]),
            ("arm_r", 1, [0.30, 0.0, 0.0]),
            ("leg_l", 0, [-0.15, 0.0, -0.45]),
            ("leg_r", 0, [0.15, 0.0, -0.45]),
        ])
    }

    fn make_corpse_proj(
        object_index: usize,
        object_generation: u32,
        skelmodel_id: u64,
        skmd_tag: FourCC,
        x: i32,
        y: i32,
        z: i32,
    ) -> M3ProjectileSnapshot {
        M3ProjectileSnapshot {
            object_index,
            object_generation,
            skelmodel_id,
            x,
            y,
            z,
            vx: 0,
            vy: 0,
            vz: 0,
            facing: 0,
            pitch: 0,
            roll: 0,
            proj_tag: FourCC(*b"corp"),
            skmd_tag: Some(skmd_tag),
            skan_tag: None,
            anim_index: None,
            frame_index: 0,
            frame_frac: 0.0,
            prev_anim: None,
            prev_frame: 0,
            blend_weight: 0.0,
            anim_clamped: true,
            skmd_part: 0,
            attached_skmd_parts: Vec::new(),
            attached_skmds: Vec::new(),
            team_index: Some(0),
            unit_tag: Some(FourCC(*b"warr")),
            spri_tag: None,
            scale: 256,
            fade_counter: -1,
        }
    }

    fn make_death_event(
        tick: u32,
        object_index: usize,
        object_generation: u32,
        monster_index: usize,
        skelmodel_id: u64,
        death_kind: u32,
        is_gibbed: bool,
    ) -> M3DeathVisualEvent {
        M3DeathVisualEvent {
            tick,
            object_index,
            object_generation,
            monster_index,
            monster_tag: FourCC(*b"warr"),
            skelmodel_id,
            death_kind,
            is_gibbed,
            impact_origin: [0, 0, 0],
            impact_speed: 64,
            from_behind: false,
        }
    }

    #[test]
    fn spawn_on_death_skips_vaporize_and_gibbed_and_settles_normal() {
        let map = test_map();
        let skmd_id = FourCC(*b"warr");
        let part = humanoid_part();
        let prepared = PreparedSkmdPart::from_part(&part).expect("prepare humanoid");
        let mut mgr = M3RagdollManager::new();
        mgr.insert_test_skmd(skmd_id, &[part], None);

        mgr.push_death_events(&[
            make_death_event(1, 1, 1, 0, 101, DEATH_VAPORIZE, false),
            make_death_event(1, 2, 1, 1, 102, DEATH_EXPLODE, true),
            make_death_event(1, 3, 1, 2, 103, DEATH_NORMAL, false),
        ]);

        let mut snap = test_snapshot(Vec::new());
        snap.tick = 1;
        snap.projectiles = vec![
            make_corpse_proj(10, 1, 101, skmd_id, 256, 256, 0),
            make_corpse_proj(11, 1, 102, skmd_id, 256, 256, 0),
            make_corpse_proj(12, 1, 103, skmd_id, 256, 256, 0),
        ];

        mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
        assert_eq!(mgr.entry_count(), 1);
        let mut bones = Vec::new();
        assert!(
            matches!(
                mgr.resolve_projectile_bones((10, 1), skmd_id, 0, &prepared, &mut bones),
                RagdollResolve::Unmanaged
            ),
            "DEATH_VAPORIZE must not spawn a ragdoll"
        );
        assert!(
            matches!(
                mgr.resolve_projectile_bones((11, 1), skmd_id, 0, &prepared, &mut bones),
                RagdollResolve::Unmanaged
            ),
            "is_gibbed death must not spawn a ragdoll"
        );
        assert!(
            matches!(
                mgr.resolve_projectile_bones((12, 1), skmd_id, 0, &prepared, &mut bones),
                RagdollResolve::Pose {
                    matrix_override: Some(_),
                    suppress_attachments: true
                }
            ),
            "DEATH_NORMAL must spawn a ragdoll"
        );

        for t in 2..=260 {
            snap.tick = t;
            mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
            if mgr.last_stats().sleeping_count == 1 {
                break;
            }
        }
        assert_eq!(mgr.last_stats().sleeping_count, 1);
        assert_eq!(mgr.last_stats().active_count, 0);
        assert_eq!(mgr.sleeping_grid_len(), 1);
        snap.tick = 261;
        mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
        assert_eq!(
            mgr.last_stats().step_ms,
            0.0,
            "sleeping ragdolls must cost 0 ms"
        );
    }

    #[test]
    fn generation_safe_keying_blocks_recycled_slot_and_migrates_dud_respawn() {
        let map = test_map();
        let skmd_id = FourCC(*b"warr");
        let part = humanoid_part();
        let prepared = PreparedSkmdPart::from_part(&part).expect("prepare humanoid");
        let mut mgr = M3RagdollManager::new();
        mgr.insert_test_skmd(skmd_id, &[part], None);

        mgr.push_death_events(&[make_death_event(1, 3, 1, 0, 500, DEATH_NORMAL, false)]);
        let mut snap = test_snapshot(Vec::new());
        snap.tick = 1;
        snap.projectiles = vec![make_corpse_proj(10, 1, 500, skmd_id, 256, 256, 0)];
        for t in 1..=260 {
            snap.tick = t;
            mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
        }
        assert_eq!(mgr.sleeping_grid_len(), 1);
        let mut settled_bones = Vec::new();
        assert!(matches!(
            mgr.resolve_projectile_bones((10, 1), skmd_id, 0, &prepared, &mut settled_bones),
            RagdollResolve::Pose {
                matrix_override: Some(_),
                ..
            }
        ));

        // Same skelmodel_id rotating into a new slot (Myth III dud respawn) keeps the ragdoll.
        snap.tick = 261;
        snap.projectiles = vec![make_corpse_proj(25, 4, 500, skmd_id, 256, 256, 0)];
        mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
        assert_eq!(mgr.entry_count(), 1);
        assert_eq!(mgr.sleeping_grid_len(), 1);
        let mut migrated_bones = Vec::new();
        assert!(matches!(
            mgr.resolve_projectile_bones((25, 4), skmd_id, 0, &prepared, &mut migrated_bones),
            RagdollResolve::Pose {
                matrix_override: Some(_),
                ..
            }
        ));
        assert_eq!(settled_bones, migrated_bones);

        // Slot 25 recycled with a new generation and different skelmodel_id must not inherit it.
        snap.tick = 262;
        snap.projectiles = vec![make_corpse_proj(25, 5, 999, skmd_id, 256, 256, 0)];
        mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
        assert_eq!(mgr.entry_count(), 0);
        assert_eq!(mgr.sleeping_grid_len(), 0);
        let mut recycled_bones = Vec::new();
        assert!(matches!(
            mgr.resolve_projectile_bones((25, 5), skmd_id, 0, &prepared, &mut recycled_bones),
            RagdollResolve::Unmanaged
        ));
    }

    #[test]
    fn pause_freezes_and_speed_scales_ragdoll_simulation() {
        let map = test_map();
        let skmd_id = FourCC(*b"warr");
        let part = humanoid_part();
        let prepared = PreparedSkmdPart::from_part(&part).expect("prepare humanoid");

        let setup = || {
            let mut mgr = M3RagdollManager::new();
            mgr.insert_test_skmd(skmd_id, std::slice::from_ref(&part), None);
            mgr.push_death_events(&[make_death_event(1, 3, 1, 0, 700, DEATH_NORMAL, false)]);
            let mut snap = test_snapshot(Vec::new());
            snap.tick = 1;
            snap.projectiles = vec![make_corpse_proj(10, 1, 700, skmd_id, 256, 256, 0)];
            mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 0.0);
            (mgr, snap)
        };

        let (mut paused_mgr, mut snap_p) = setup();
        let (mut half_mgr, mut snap_h) = setup();
        let (mut fast_mgr, mut snap_f) = setup();

        let mut initial_bones = Vec::new();
        paused_mgr.resolve_projectile_bones((10, 1), skmd_id, 0, &prepared, &mut initial_bones);

        for frame in 2..=12 {
            snap_p.tick = frame;
            snap_h.tick = frame;
            snap_f.tick = frame;
            paused_mgr.sync_and_step(&map.archive, &map.mesh, &snap_p, None, 1.0, 0.0);
            half_mgr.sync_and_step(
                &map.archive,
                &map.mesh,
                &snap_h,
                None,
                1.0,
                (1.0 / 60.0) * 0.5,
            );
            fast_mgr.sync_and_step(
                &map.archive,
                &map.mesh,
                &snap_f,
                None,
                1.0,
                (1.0 / 60.0) * 2.0,
            );
        }

        let mut paused_bones = Vec::new();
        let mut half_bones = Vec::new();
        let mut fast_bones = Vec::new();
        paused_mgr.resolve_projectile_bones((10, 1), skmd_id, 0, &prepared, &mut paused_bones);
        half_mgr.resolve_projectile_bones((10, 1), skmd_id, 0, &prepared, &mut half_bones);
        fast_mgr.resolve_projectile_bones((10, 1), skmd_id, 0, &prepared, &mut fast_bones);

        assert_eq!(
            initial_bones, paused_bones,
            "paused sim_dt = 0 must freeze ragdoll bones completely"
        );
        // Pelvis Z (height in Z-up) should drop further at 2x speed than at 0.5x speed.
        assert!(
            fast_bones[0][3][2] < half_bones[0][3][2] - 0.05,
            "2x speed should fall further than 0.5x speed (fast={}, half={})",
            fast_bones[0][3][2],
            half_bones[0][3][2]
        );
    }

    #[test]
    fn multi_part_bone_remap_shares_one_ragdoll_across_secondary_part() {
        let map = test_map();
        let skmd_id = FourCC(*b"warr");
        let primary = humanoid_part();
        let secondary = synthetic_skmd_part(&[
            ("spine", -1, [0.0, 0.0, 1.20]),
            ("head", 0, [0.0, 0.0, 0.30]),
            ("cloak_tip", 0, [0.0, -0.25, -0.10]),
        ]);
        let primary_prep = PreparedSkmdPart::from_part(&primary).expect("primary prep");
        let secondary_prep = PreparedSkmdPart::from_part(&secondary).expect("secondary prep");

        let mut mgr = M3RagdollManager::new();
        mgr.insert_test_skmd(skmd_id, &[primary, secondary], None);
        mgr.push_death_events(&[make_death_event(1, 3, 1, 0, 800, DEATH_NORMAL, false)]);

        let mut snap = test_snapshot(Vec::new());
        snap.tick = 1;
        snap.projectiles = vec![make_corpse_proj(10, 1, 800, skmd_id, 256, 256, 0)];
        for t in 1..=30 {
            snap.tick = t;
            mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
        }

        let mut primary_bones = Vec::new();
        let mut secondary_bones = Vec::new();
        assert!(matches!(
            mgr.resolve_projectile_bones((10, 1), skmd_id, 0, &primary_prep, &mut primary_bones),
            RagdollResolve::Pose {
                matrix_override: Some(_),
                ..
            }
        ));
        assert!(matches!(
            mgr.resolve_projectile_bones(
                (10, 1),
                skmd_id,
                1,
                &secondary_prep,
                &mut secondary_bones
            ),
            RagdollResolve::Pose {
                matrix_override: Some(_),
                ..
            }
        ));
        assert_eq!(secondary_bones.len(), 3);
        assert_eq!(
            secondary_bones[0], primary_bones[1],
            "secondary 'spine' must copy primary bone 1"
        );
        assert_eq!(
            secondary_bones[1], primary_bones[2],
            "secondary 'head' must copy primary bone 2"
        );
        assert!(
            secondary_bones[2].iter().flatten().all(|v| v.is_finite()),
            "unmapped secondary child bone must be computed rigidly from its remapped parent"
        );
    }

    #[test]
    fn reanimation_blends_out_over_300ms_and_wakes_overlapping_corpse() {
        let map = test_map();
        let skmd_id = FourCC(*b"warr");
        let part = humanoid_part();
        let prepared = PreparedSkmdPart::from_part(&part).expect("prepare humanoid");
        let mut mgr = M3RagdollManager::new();
        mgr.insert_test_skmd(skmd_id, &[part], None);

        let p_bottom = make_corpse_proj(10, 1, 901, skmd_id, 256, 256, 0);
        let p_top = make_corpse_proj(11, 1, 902, skmd_id, 256, 256, 640);

        mgr.push_death_events(&[make_death_event(1, 10, 1, 0, 901, DEATH_NORMAL, false)]);
        let mut snap = test_snapshot(Vec::new());
        snap.projectiles.push(p_bottom);
        snap.tick = 1;
        for t in 1..=260 {
            snap.tick = t;
            mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
        }
        assert_eq!(mgr.sleeping_grid_len(), 1);

        // Drop second corpse onto the sleeping first corpse and let it sleep on top.
        mgr.push_death_events(&[make_death_event(261, 11, 1, 1, 902, DEATH_NORMAL, false)]);
        snap.projectiles.push(p_top);
        for t in 261..=540 {
            snap.tick = t;
            mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
        }
        assert_eq!(mgr.sleeping_grid_len(), 2);
        assert_eq!(mgr.last_stats().sleeping_count, 2);

        // Reanimate the bottom monster!
        snap.projectiles.remove(0);
        let mut m_reanim = make_monster(0, 256, 256, 0, true, *b"warr");
        m_reanim.monster_index = 0;
        m_reanim.object_index = 10;
        m_reanim.skelmodel_id = 901;
        m_reanim.skmd_tag = Some(skmd_id);
        m_reanim.alive = true;
        m_reanim.active = true;
        m_reanim.action = 1;
        snap.monsters.push(m_reanim);
        snap.tick = 541;
        mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 0.15);

        assert_eq!(mgr.last_stats().reanimating_count, 1);
        assert_eq!(
            mgr.sleeping_grid_len(),
            0,
            "reanimating bottom corpse must remove its spheres and wake overlapping top corpse"
        );
        assert_eq!(mgr.last_stats().active_count, 1);

        let live_bones = prepared.bind_world().to_vec();
        let mut blended = Vec::new();
        let res = mgr.resolve_monster_bones(
            0,
            901,
            skmd_id,
            0,
            &prepared,
            |out| out.extend_from_slice(&live_bones),
            &mut blended,
        );
        assert!(
            matches!(
                res,
                RagdollResolve::Pose {
                    matrix_override: None,
                    suppress_attachments: false
                }
            ),
            "reanimation blend must keep the live monster's model matrix"
        );
        assert_eq!(blended.len(), live_bones.len());
        assert!(
            (blended[0][3][2] - live_bones[0][3][2]).abs() > 0.05,
            "at 0.15s halfway blend, pelvis should still be halfway between resting ragdoll and standing pose"
        );

        // Advance past 0.30s -> reanimation finishes and entry drops cleanly.
        snap.tick = 542;
        mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 0.16);
        assert_eq!(mgr.last_stats().reanimating_count, 0);
        let mut after = Vec::new();
        assert!(matches!(
            mgr.resolve_monster_bones(
                0,
                901,
                skmd_id,
                0,
                &prepared,
                |out| out.extend_from_slice(&live_bones),
                &mut after,
            ),
            RagdollResolve::Unmanaged
        ));
    }

    #[test]
    fn detached_gear_explosion_wake_gib_reanimation_and_fifo_cap() {
        let map = test_map();
        let skmd_id = FourCC(*b"warr");
        let sword_id = FourCC(*b"wars");
        let gib_id = FourCC(*b"wgib");
        let burst_lpgr = FourCC(*b"blod");
        let stain_txst = FourCC(*b"bstn");
        let part = humanoid_part();
        let prepared = PreparedSkmdPart::from_part(&part).expect("prepare humanoid");

        let mut mgr = M3RagdollManager::new();
        mgr.insert_test_skmd(skmd_id, std::slice::from_ref(&part), None);
        mgr.insert_test_skmd(sword_id, std::slice::from_ref(&part), None);
        mgr.insert_test_gib_profile(
            FourCC(*b"warr"),
            gib_id,
            Some(burst_lpgr),
            Some([180, 12, 12, 200]),
            Some(stain_txst),
        );

        let mut p_inner = make_corpse_proj(10, 1, 1001, skmd_id, 1024, 1024, 0);
        p_inner.attached_skmds = vec![M3AttachedSkmdSnapshot {
            bone_slot: 4,
            skmd_tag: sword_id,
            skmd_part: 0,
        }];
        let p_top = make_corpse_proj(11, 1, 1002, skmd_id, 1024, 1024, 512);
        let p_outer = make_corpse_proj(12, 1, 1003, skmd_id, 1024 + 512 * 3, 1024, 0);

        mgr.push_death_events(&[
            make_death_event(1, 10, 1, 0, 1001, DEATH_NORMAL, false),
            make_death_event(1, 12, 1, 2, 1003, DEATH_NORMAL, false),
        ]);
        let mut snap = test_snapshot(Vec::new());
        snap.projectiles = vec![p_inner, p_outer];
        snap.tick = 1;
        for t in 1..=260 {
            snap.tick = t;
            mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
        }
        assert_eq!(
            mgr.visual_prop_count(),
            1,
            "detached sword must spawn as an independent visual prop"
        );
        assert_eq!(mgr.sleeping_grid_len(), 2);

        mgr.push_death_events(&[make_death_event(261, 11, 1, 1, 1002, DEATH_NORMAL, false)]);
        snap.projectiles.insert(1, p_top);
        for t in 261..=540 {
            snap.tick = t;
            mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
        }
        assert_eq!(mgr.sleeping_grid_len(), 3);

        mgr.push_explosion_events(&[M3ExplosionVisualEvent {
            tick: 541,
            origin: [1024, 1024, 0],
            max_radius: 512 * 4,
            strength: EXPLOSION_GIB_MIN_STRENGTH - 1,
            velocity_scale: 512,
            damage_type: 0,
        }]);
        snap.tick = 541;
        mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
        assert_eq!(mgr.last_stats().visually_gibbed_count, 0);
        assert!(mgr.last_stats().active_count >= 2);

        for t in 542..=820 {
            snap.tick = t;
            mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
        }
        assert_eq!(mgr.last_stats().sleeping_count, 3);

        mgr.push_explosion_events(&[M3ExplosionVisualEvent {
            tick: 821,
            origin: [1024, 1024, 0],
            max_radius: 512 * 4,
            strength: 900,
            velocity_scale: 1024,
            damage_type: 0,
        }]);
        snap.tick = 821;
        mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);

        assert!(
            mgr.last_stats().visually_gibbed_count >= 1,
            "close-range strong blast must visually gib inner corpse(s)"
        );
        assert!(
            mgr.last_stats().active_count >= 1,
            "outer corpse in blast radius must wake and launch"
        );
        assert!(
            mgr.visual_prop_count() >= 4,
            "visual gibbing must spawn tumbling gib props alongside detached sword"
        );
        assert!(
            !mgr.drain_pending_lpgrs().is_empty(),
            "visual gibbing must emit blood burst lpgr"
        );
        assert!(
            !mgr.drain_pending_blood_marks().is_empty(),
            "visual gibbing must emit terrain blood marks"
        );
        assert!(
            !mgr.drain_pending_ground_stains().is_empty(),
            "visual gibbing must emit ground stains"
        );

        let mut bones = Vec::new();
        assert!(
            matches!(
                mgr.resolve_projectile_bones((10, 1), skmd_id, 0, &prepared, &mut bones),
                RagdollResolve::Hidden
            ),
            "visually gibbed corpse must hide its intact ragdoll mesh"
        );

        snap.projectiles.retain(|p| p.skelmodel_id != 1001);
        let mut m_reanim = make_monster(0, 1024, 1024, 0, true, *b"warr");
        m_reanim.monster_index = 0;
        m_reanim.object_index = 10;
        m_reanim.skelmodel_id = 1001;
        m_reanim.skmd_tag = Some(skmd_id);
        m_reanim.alive = true;
        m_reanim.active = true;
        m_reanim.action = 1;
        snap.monsters.push(m_reanim);
        snap.tick = 822;
        mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
        assert!(
            matches!(
                mgr.resolve_monster_bones(0, 1001, skmd_id, 0, &prepared, |_| {}, &mut bones),
                RagdollResolve::Unmanaged
            ),
            "reanimated visually gibbed monster must immediately un-hide"
        );

        for i in 0..(MAX_VISUAL_PROPS + 30) {
            let mut prop = DetachedProp::spawn(
                [0.0, 0.2, 0.0],
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
                [0.0, 0.0, 0.0],
                0.1,
                1.0,
            );
            if i < 20 {
                let terrain = M3TerrainQuery::new(&map.mesh.mesh);
                for _ in 0..60 {
                    prop.step_fixed(&terrain, &RagdollConfig::default());
                }
            }
            mgr.push_visual_prop(VisualPropSpawn {
                skmd_id: gib_id,
                req_part: -1,
                unit_tag: None,
                prop,
                contrail_lpgr: None,
                blood_mark: None,
                stain_txst: None,
            });
        }
        assert_eq!(mgr.visual_prop_count(), MAX_VISUAL_PROPS);
    }

    #[test]
    fn same_blast_intact_explode_death_stays_whole_and_flies_while_old_point_blank_corpse_gibs() {
        let map = test_map();
        let skmd_id = FourCC(*b"warr");
        let gib_id = FourCC(*b"wgib");
        let part = humanoid_part();
        let prepared = PreparedSkmdPart::from_part(&part).expect("prepare humanoid");

        let mut mgr = M3RagdollManager::new();
        mgr.insert_test_skmd(skmd_id, std::slice::from_ref(&part), None);
        mgr.insert_test_gib_profile(FourCC(*b"warr"), gib_id, None, None, None);

        let p_fresh = make_corpse_proj(20, 1, 2001, skmd_id, 1024, 1024, 0);

        mgr.push_death_events(&[make_death_event(100, 20, 1, 0, 2001, DEATH_EXPLODE, false)]);
        mgr.push_explosion_events(&[M3ExplosionVisualEvent {
            tick: 100,
            origin: [1024, 1024, 0],
            max_radius: 512 * 4,
            strength: 900,
            velocity_scale: 1024,
            damage_type: 0,
        }]);
        let mut snap = test_snapshot(Vec::new());
        snap.projectiles.push(p_fresh);
        snap.tick = 100;
        mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);

        assert_eq!(
            mgr.last_stats().visually_gibbed_count,
            0,
            "intact DEATH_EXPLODE kill must not be immediately visually gibbed by its own blast"
        );
        assert_eq!(mgr.last_stats().active_count, 1);
        let mut bones = Vec::new();
        assert!(matches!(
            mgr.resolve_projectile_bones((20, 1), skmd_id, 0, &prepared, &mut bones),
            RagdollResolve::Pose { .. }
        ));

        for t in 101..=360 {
            snap.tick = t;
            mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
        }
        assert_eq!(mgr.last_stats().sleeping_count, 1);

        let root_world = mgr
            .entries
            .values()
            .next()
            .and_then(|e| match &e.phase {
                RagdollPhase::Simulating { instance } => Some(instance.root_pos_world()),
                _ => None,
            })
            .expect("settled ragdoll");
        let half_w = f32::from(map.mesh.mesh.cell_width) * 0.5;
        let half_d = f32::from(map.mesh.mesh.cell_height) * 0.5;
        let rx = ((half_w - root_world[0]) * 512.0).round() as i32;
        let ry = ((root_world[2] + half_d) * 512.0).round() as i32;

        // Later explosion outside guaranteed gib ring (0.35..1.0) at 0.70 * R launches whole corpse.
        mgr.push_explosion_events(&[M3ExplosionVisualEvent {
            tick: 361,
            origin: [rx + (512.0 * 2.8) as i32, ry, 0],
            max_radius: 512 * 4,
            strength: 900,
            velocity_scale: 1024,
            damage_type: 0,
        }]);
        snap.tick = 361;
        mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
        assert_eq!(mgr.last_stats().visually_gibbed_count, 0);
        assert_eq!(mgr.last_stats().active_count, 1);

        // Later point-blank explosion (< 0.35 * R) visually gibs the already-dead corpse.
        let root_now = mgr
            .entries
            .values()
            .next()
            .and_then(|e| match &e.phase {
                RagdollPhase::Simulating { instance } => Some(instance.root_pos_world()),
                _ => None,
            })
            .expect("active ragdoll");
        let rx2 = ((half_w - root_now[0]) * 512.0).round() as i32;
        let ry2 = ((root_now[2] + half_d) * 512.0).round() as i32;
        mgr.push_explosion_events(&[M3ExplosionVisualEvent {
            tick: 362,
            origin: [rx2, ry2, 0],
            max_radius: 512 * 4,
            strength: 900,
            velocity_scale: 1024,
            damage_type: 0,
        }]);
        snap.tick = 362;
        mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
        assert_eq!(mgr.last_stats().visually_gibbed_count, 1);
    }

    #[test]
    fn sim_gib_death_launches_horizontally_and_damps_resting_and_splashes_water() {
        let mut map = test_map();
        for cell in &mut map.mesh.mesh.cells {
            cell.flags = 0x0800;
            cell.physical_height = 0;
            cell.media_height = 512;
        }
        let skmd_id = FourCC(*b"wgib");
        let mut mgr = M3RagdollManager::new();
        mgr.insert_test_gib_profile(FourCC(*b"thrl"), skmd_id, None, None, None);
        mgr.set_test_water_splash_lpgr(FourCC(*b"warm"));

        let mut death_ev = make_death_event(10, 50, 1, 0, 0, DEATH_NORMAL, true);
        death_ev.monster_tag = FourCC(*b"thrl");
        mgr.push_death_events(&[death_ev]);
        let mut gib_proj = make_corpse_proj(60, 1, 0, skmd_id, 1024, 1024, 768);
        gib_proj.proj_tag = skmd_id;
        let mut m = make_monster(0, 1024, 1024, 0, false, *b"thrl");
        m.object_index = 50;
        let mut snap = test_snapshot(vec![m]);
        snap.tick = 10;
        snap.projectiles = vec![gib_proj.clone()];

        mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
        let (p0, _) =
            mgr.resolve_sim_projectile_matrix(&map.archive, &map.mesh, None, &gib_proj, 1.0, 1.0);
        for t in 11..=70 {
            snap.tick = t;
            mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);
        }
        let (p1, _) =
            mgr.resolve_sim_projectile_matrix(&map.archive, &map.mesh, None, &gib_proj, 1.0, 1.0);
        let horiz_dist = ((p1[0] - p0[0]).powi(2) + (p1[2] - p0[2]).powi(2)).sqrt();
        assert!(
            horiz_dist > 0.35,
            "is_gibbed sim gib must scatter horizontally instead of dropping straight down (dist={horiz_dist:.3})"
        );
        assert!(
            !mgr.drain_pending_lpgrs().is_empty(),
            "gib crossing water surface must trigger water-entry splash lpgr"
        );

        let mut resting = make_corpse_proj(70, 1, 0, FourCC(*b"arrw"), 1024, 1024, 50);
        resting.proj_tag = FourCC(*b"arrw");
        resting.pitch = 8000;
        resting.roll = -6000;
        let x0 = mgr.smooth_sim_projectile_transform(&map.archive, &map.mesh, None, &resting, 1.0);
        mgr.last_frame_dt = 0.25;
        let x1 = mgr.smooth_sim_projectile_transform(
            &map.archive,
            &map.mesh,
            Some(&resting),
            &resting,
            1.0,
        );
        assert!(
            x1.pitch.abs() < x0.pitch.abs() * 0.5 && x1.roll.abs() < x0.roll.abs() * 0.5,
            "resting projectile pitch/roll must damp smoothly toward level (before=({}, {}), after=({}, {}))",
            x0.pitch,
            x0.roll,
            x1.pitch,
            x1.roll
        );
    }

    #[test]
    fn resolve_sim_projectile_matrix_opt_fast_paths_stationary_unmanaged() {
        let map = test_map();
        let mut mgr = M3RagdollManager::new();
        let stationary = make_corpse_proj(42, 3, 0, FourCC(*b"arrw"), 1024, 1024, 50);
        let base =
            interpolate_projectile_transform(&map.mesh.mesh, Some(&stationary), &stationary, 0.375);

        assert!(
            mgr.resolve_sim_projectile_matrix_opt(
                &map.archive,
                &map.mesh,
                Some(&stationary),
                &stationary,
                &base,
                0.375,
                1.0,
            )
            .is_none(),
            "stationary unmanaged projectile with empty tracks must take fast path"
        );
        assert!(
            mgr.sim_gib_tracks.is_empty(),
            "fast path must not insert stationary unmanaged projectile into sim_gib_tracks"
        );

        let mut other_moving = make_corpse_proj(99, 1, 0, FourCC(*b"arrw"), 2048, 2048, 512);
        other_moving.vx = 32;
        let other_base = interpolate_projectile_transform(&map.mesh.mesh, None, &other_moving, 0.5);
        mgr.resolve_sim_projectile_matrix_opt(
            &map.archive,
            &map.mesh,
            None,
            &other_moving,
            &other_base,
            0.5,
            1.0,
        );
        assert_eq!(mgr.sim_gib_tracks.len(), 1);

        assert!(
            mgr.resolve_sim_projectile_matrix_opt(
                &map.archive,
                &map.mesh,
                Some(&stationary),
                &stationary,
                &base,
                0.375,
                1.0,
            )
            .is_none(),
            "stationary untracked projectile must still take fast path when other tracks exist"
        );
        assert_eq!(
            mgr.sim_gib_tracks.len(),
            1,
            "fast path must not insert untracked stationary projectile when tracks are non-empty"
        );
    }

    #[test]
    fn resolve_sim_projectile_matrix_opt_preserves_tumblers_hermite_splash_and_settling() {
        let mut map = test_map();
        for cell in &mut map.mesh.mesh.cells {
            cell.flags = 0x0800;
            cell.physical_height = 0;
            cell.media_height = 512;
        }
        let mut mgr = M3RagdollManager::new();
        mgr.set_test_water_splash_lpgr(FourCC(*b"warm"));

        let skmd_id = FourCC(*b"wgib");
        mgr.insert_test_gib_profile(FourCC(*b"thrl"), skmd_id, None, None, None);
        let mut death_ev = make_death_event(10, 50, 1, 0, 0, DEATH_NORMAL, true);
        death_ev.monster_tag = FourCC(*b"thrl");
        mgr.push_death_events(&[death_ev]);
        let mut gib_proj = make_corpse_proj(60, 1, 0, skmd_id, 1024, 1024, 768);
        gib_proj.proj_tag = skmd_id;
        let mut m = make_monster(0, 1024, 1024, 0, false, *b"thrl");
        m.object_index = 50;
        let mut snap = test_snapshot(vec![m]);
        snap.tick = 10;
        snap.projectiles = vec![gib_proj.clone()];
        mgr.sync_and_step(&map.archive, &map.mesh, &snap, None, 1.0, 1.0 / 60.0);

        let gib_base =
            interpolate_projectile_transform(&map.mesh.mesh, Some(&gib_proj), &gib_proj, 0.5);
        let (tumbler_pos, tumbler_mat) = mgr
            .resolve_sim_projectile_matrix_opt(
                &map.archive,
                &map.mesh,
                Some(&gib_proj),
                &gib_proj,
                &gib_base,
                0.5,
                1.5,
            )
            .expect("tracked gib tumbler must never be skipped even when sim proj is stationary");
        let expected_tumbler = mgr
            .sim_gib_tracks
            .get(&(60, 1))
            .and_then(|t| t.tumbler.as_ref())
            .expect("tumbler present");
        assert_eq!(tumbler_pos, expected_tumbler.pos);
        assert_eq!(tumbler_mat, scaled_tumbler_matrix(expected_tumbler, 1.5));

        let mut p_prev = make_corpse_proj(71, 2, 0, FourCC(*b"arrw"), 1024, 1024, 900);
        p_prev.vx = 128;
        p_prev.vz = -120;
        let mut p_cur = make_corpse_proj(71, 2, 0, FourCC(*b"arrw"), 1152, 1024, 780);
        p_cur.vx = 64;
        p_cur.vz = -200;
        let base_mid = interpolate_projectile_transform(&map.mesh.mesh, Some(&p_prev), &p_cur, 0.5);
        let mut reference_mgr = M3RagdollManager::new();
        let expected_xform = reference_mgr.smooth_sim_projectile_transform(
            &map.archive,
            &map.mesh,
            Some(&p_prev),
            &p_cur,
            0.5,
        );
        let (opt_pos, opt_mat) = mgr
            .resolve_sim_projectile_matrix_opt(
                &map.archive,
                &map.mesh,
                Some(&p_prev),
                &p_cur,
                &base_mid,
                0.5,
                1.0,
            )
            .expect("moving projectile must apply Hermite smoothing");
        assert_eq!(opt_pos, expected_xform.pos);
        assert_eq!(
            opt_mat,
            m3_model_matrix_ypr(
                expected_xform.pos,
                expected_xform.yaw,
                expected_xform.pitch,
                expected_xform.roll,
                1.0,
            )
        );

        let mut p_splash = p_cur.clone();
        p_splash.z = 256;
        p_splash.vz = -256;
        let base_splash =
            interpolate_projectile_transform(&map.mesh.mesh, Some(&p_cur), &p_splash, 1.0);
        mgr.last_frame_dt = 1.0 / 30.0;
        let _ = mgr.resolve_sim_projectile_matrix_opt(
            &map.archive,
            &map.mesh,
            Some(&p_cur),
            &p_splash,
            &base_splash,
            1.0,
            1.0,
        );
        assert!(
            !mgr.drain_pending_lpgrs().is_empty(),
            "moving projectile crossing water surface must emit water-entry splash lpgr"
        );

        let mut tilted_rest = make_corpse_proj(71, 2, 0, FourCC(*b"arrw"), 1152, 1024, 16);
        tilted_rest.pitch = 6000;
        tilted_rest.roll = -4000;
        let tilted_base =
            interpolate_projectile_transform(&map.mesh.mesh, Some(&tilted_rest), &tilted_rest, 1.0);
        mgr.last_frame_dt = 0.25;
        let mut last_settled = None;
        for _ in 0..12 {
            last_settled = mgr.resolve_sim_projectile_matrix_opt(
                &map.archive,
                &map.mesh,
                Some(&tilted_rest),
                &tilted_rest,
                &tilted_base,
                1.0,
                1.0,
            );
        }
        let settled_mat = last_settled.expect("tilted resting projectile keeps leveled matrix");
        assert!(
            mgr.sim_gib_tracks
                .get(&(71, 2))
                .is_some_and(|t| t.settled.is_some()),
            "damped tilted projectile must cache settled matrix"
        );
        let cached_mat = mgr
            .resolve_sim_projectile_matrix_opt(
                &map.archive,
                &map.mesh,
                Some(&tilted_rest),
                &tilted_rest,
                &tilted_base,
                0.5,
                1.0,
            )
            .expect("settled projectile returns cached matrix");
        assert_eq!(cached_mat, settled_mat);

        let mut disturbed = tilted_rest.clone();
        disturbed.x += 64;
        disturbed.vx = 64;
        let dist_base =
            interpolate_projectile_transform(&map.mesh.mesh, Some(&tilted_rest), &disturbed, 0.5);
        let _ = mgr.resolve_sim_projectile_matrix_opt(
            &map.archive,
            &map.mesh,
            Some(&tilted_rest),
            &disturbed,
            &dist_base,
            0.5,
            1.0,
        );
        assert!(
            mgr.sim_gib_tracks
                .get(&(71, 2))
                .is_some_and(|t| t.settled.is_none()),
            "moving disturbed projectile must invalidate settled cache"
        );

        let mut flat_proj = make_corpse_proj(72, 1, 0, FourCC(*b"arrw"), 1024, 1024, 64);
        flat_proj.vx = 20;
        let flat_move_base =
            interpolate_projectile_transform(&map.mesh.mesh, None, &flat_proj, 1.0);
        mgr.resolve_sim_projectile_matrix_opt(
            &map.archive,
            &map.mesh,
            None,
            &flat_proj,
            &flat_move_base,
            1.0,
            1.0,
        );
        assert!(mgr.sim_gib_tracks.contains_key(&(72, 1)));
        flat_proj.vx = 0;
        let flat_rest_base =
            interpolate_projectile_transform(&map.mesh.mesh, Some(&flat_proj), &flat_proj, 1.0);
        let settled_flat = mgr.resolve_sim_projectile_matrix_opt(
            &map.archive,
            &map.mesh,
            Some(&flat_proj),
            &flat_proj,
            &flat_rest_base,
            1.0,
            1.0,
        );
        assert!(
            settled_flat.is_none(),
            "flat resting projectile matching base transform must return None once settled"
        );
        assert!(
            !mgr.sim_gib_tracks.contains_key(&(72, 1)),
            "flat settled projectile must be removed from sim_gib_tracks"
        );
    }
}
