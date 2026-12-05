mod ambient;
mod behaviors;
mod control;
mod lifecycle;
mod params;
use params::serialize_params_le;
mod queries;
mod tactics;
#[cfg(test)]
mod tests;
mod world;

pub(crate) use ambient::find_retreat_destination;
use ambient::{execute_chic, execute_deer, execute_soar};
use tactics::{SpatialGroup, assign_melee_targets, build_spatial_groups};

use std::collections::{HashMap, HashSet};

use mandrake_common::FourCC;
use mandrake_tag::MapActionRecord;

use crate::data::M3Data;
use crate::monsters::MONS_FLAG_INACTIVE;
use crate::projectiles::M3Projectile;
use crate::rng::M3Rng;
use crate::setup::{M3Monster, M3Object};
use crate::snapshot::{
    M3CameraAction, M3CameraHint, M3FadeState, M3GameOutcome, M3NarrationEvent, M3SoundEvent,
};

pub const SITE_MA_RESET_DELAY: u32 = 40;
pub const SITE_DEER_FLEE_TIMER: u32 = 41;
pub const SITE_DEER_ANGLE: u32 = 42;
pub const SITE_DEER_DIST: u32 = 43;
pub const SITE_DEER_TIMER: u32 = 44;
pub const SITE_SOAR_X_CELL: u32 = 45;
pub const SITE_SOAR_X_SUB: u32 = 46;
pub const SITE_SOAR_Y_CELL: u32 = 47;
pub const SITE_SOAR_Y_SUB: u32 = 48;
pub const SITE_SOAR_TIMER: u32 = 49;
pub const SITE_PLAT_STATE: u32 = 51;
pub const SITE_MEAN_INIT_TIMER: u32 = 52;
pub const SITE_MEAN_WAYPOINT: u32 = 53;
pub const SITE_MEAN_DX: u32 = 54;
pub const SITE_MEAN_DY: u32 = 55;
pub const SITE_MEAN_TIMER: u32 = 56;
pub const SITE_PLMO_ANGLE: u32 = 57;
pub const SITE_PLMO_DIST: u32 = 58;
pub const SITE_PLMO_GUARD: u32 = 59;
pub const SITE_CHIC_FLEE_DIST: u32 = 90;
pub const SITE_CHIC_ANGLE: u32 = 91;
pub const SITE_CHIC_DIST: u32 = 92;
pub const SITE_CHIC_TIMER: u32 = 93;
pub const SITE_ACLI_CHANCE: u32 = 94;
pub const SITE_ACLI_RAND: u32 = 95;
pub const SITE_ACLI_DECH: u32 = 96;
pub const SITE_CTRL_HEIG: u32 = 97;
pub const SITE_CTRL_HEFR: u32 = 98;
pub const SITE_CTRL_VISI: u32 = 109;
pub const SITE_CTRL_INVI: u32 = 110;
pub const SITE_TUNI_CLOS_BAND: u32 = 99;
pub const SITE_ATTA_WAYP: u32 = 101;
pub const SITE_GEOM_RAND: u32 = 102;
pub const SITE_SUIC_DELAY: u32 = 103;
pub const SITE_WAND_ANGLE: u32 = 104;
pub const SITE_WAND_DIST: u32 = 105;
pub const SITE_GUAR_ALERT: u32 = 106;
pub const SITE_ASSA_DELAY: u32 = 107;
pub const SITE_OBCO_RERA: u32 = 108;

const TAG_ACLI: u32 = u32::from_be_bytes(*b"acli");
const TAG_ASSA: u32 = u32::from_be_bytes(*b"assa");
const TAG_ATTA: u32 = u32::from_be_bytes(*b"atta");
const TAG_CHIC: u32 = u32::from_be_bytes(*b"chic");
const TAG_CTRL: u32 = u32::from_be_bytes(*b"ctrl");
const TAG_DEER: u32 = u32::from_be_bytes(*b"deer");
const TAG_ENDG: u32 = u32::from_be_bytes(*b"endg");
const TAG_FADE: u32 = u32::from_be_bytes(*b"fade");
const TAG_FOLL: u32 = u32::from_be_bytes(*b"foll");
const TAG_GENE: u32 = u32::from_be_bytes(*b"gene");
const TAG_GEOM: u32 = u32::from_be_bytes(*b"geom");
const TAG_GIRL: u32 = u32::from_be_bytes(*b"girl");
const TAG_GUAR: u32 = u32::from_be_bytes(*b"guar");
const TAG_LEGI: u32 = u32::from_be_bytes(*b"legi");
const TAG_LOCK: u32 = u32::from_be_bytes(*b"lock");
const TAG_LOOK: u32 = u32::from_be_bytes(*b"look");

const MONS_FLAG_NO_CELEBRATE: u32 = 0x0200_0000;
const MONS_FLAG_USER_CONTROLLED: u32 = 0x0800_0000;
const MONS_FLAG_UNCONTROLLABLE: u32 = 0x1000_0000;

const TYPE_STRING: i16 = 1;
const TYPE_MONSTERS: i16 = 2;
const TYPE_ACTIONS: i16 = 3;
const TYPE_INTEGER: i16 = 5;
const TYPE_DISTANCE: i16 = 6;
const TYPE_TAG_NAME: i16 = 7;
const TYPE_FIXED: i16 = 8;
const TYPE_POINT: i16 = 13;
const TYPE_OBJECTS: i16 = 15;
const TYPE_SCENERY_OBJECT: i16 = 21;
const TYPE_SCENERY_TAG: i16 = 22;
const TAG_MEAN: u32 = u32::from_be_bytes(*b"mean");
const TAG_MECE: u32 = u32::from_be_bytes(*b"mece");
const TAG_MELE: u32 = u32::from_be_bytes(*b"mele");
const TAG_MOMA: u32 = u32::from_be_bytes(*b"moma");
const TAG_MOVE: u32 = u32::from_be_bytes(*b"move");
const TAG_MUNG: u32 = u32::from_be_bytes(*b"mung");
const TAG_OBAC: u32 = u32::from_be_bytes(*b"obac");
const TAG_OBCO: u32 = u32::from_be_bytes(*b"obco");
const TAG_OBMO: u32 = u32::from_be_bytes(*b"obmo");
const TAG_PART: u32 = u32::from_be_bytes(*b"part");
const TAG_PLAT: u32 = u32::from_be_bytes(*b"plat");
const TAG_PLMO: u32 = u32::from_be_bytes(*b"plmo");
const TAG_SKAN: u32 = u32::from_be_bytes(*b"skan");
const TAG_SNIF: u32 = u32::from_be_bytes(*b"snif");
const TAG_SOAR: u32 = u32::from_be_bytes(*b"soar");
const TAG_SOUN: u32 = u32::from_be_bytes(*b"soun");
const TAG_SPWN: u32 = u32::from_be_bytes(*b"spwn");
const TAG_SUIC: u32 = u32::from_be_bytes(*b"suic");
const TAG_SURR: u32 = u32::from_be_bytes(*b"surr");
const TAG_SWSC: u32 = u32::from_be_bytes(*b"swsc");
const TAG_TUNI: u32 = u32::from_be_bytes(*b"tuni");
const TAG_WAND: u32 = u32::from_be_bytes(*b"wand");

const SUICIDE_INITIALISED: u32 = 1;
const SUICIDE_DUMB: u32 = 2;

const FLAG_INITIALLY_ACTIVE: u32 = 0x1;
const FLAG_ACTIVATE_ONCE: u32 = 0x2;
const FLAG_TRIGGER_IMMEDIATELY: u32 = 0x4;
const FLAG_RETRIGGER_IMMEDIATELY: u32 = 0x8;
const FLAG_ACTIVE: u32 = 0x10;
const FLAG_SUCCEEDED: u32 = 0x20;
const FLAG_EVER_ACTIVATED: u32 = 0x40;
const FLAG_FIRST_TRIGGER: u32 = 0x80;

const LEGION_INITIALISED: u32 = 1;
const LEGION_FALL_BACK: u32 = 2;
const LEGION_IN_RANGE: u32 = 4;
const LEGION_CASUALTIES: u32 = 0x10;
const LEGION_CALLED: u32 = 0x20;
const LEGION_CIRCLE: u32 = 0x40;

#[derive(Debug, Clone, Copy, Default)]
pub struct LegionGroup {
    pub offset: (i32, i32),
    pub facing_delta: u16,
    pub formation: i32,
    pub guard: i32,
    pub action: i16,
    pub units: i16,
    pub first: i32,
    pub center: (i32, i32),
    pub mode: i16,
    pub target: (i32, i32),
    pub facing: u16,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct LegionState {
    pub flags: u32,
    pub vira: i32,
    pub atra: [i32; 2],
    pub pora: i32,
    pub vide: i32,
    pub state: i16,
    pub vitality: i32,
    pub strength: i32,
    pub facing: u16,
    pub circle_radius: i16,
    pub podt: i32,
    pub point: (i32, i32),
    pub line: [(i32, i32); 2],
    pub count: i32,
    pub groups: [LegionGroup; 6],
}
const FLAG_ACTIVATED_MASK: u32 = 0xd0;

#[derive(Debug, Clone)]
pub struct AmbientChicState {
    pub monster_index: usize,
    pub identifier: i16,
    pub timer: i32,
    pub home_x: i32,
    pub home_y: i32,
}

#[derive(Debug, Clone)]
pub struct AmbientDeerState {
    pub monster_index: usize,
    pub identifier: i16,
    pub flags: u32,
    pub timer: i32,
    pub home_x: i32,
    pub home_y: i32,
}

#[derive(Debug, Clone)]
pub struct AmbientSoarState {
    pub monster_index: usize,
    pub identifier: i16,
    pub move_timer: i32,
    pub anim_timer: i32,
}

#[derive(Debug, Clone)]
pub struct MeanderSubject {
    pub monster_index: usize,
    pub identifier: i16,
    pub timer: i16,
}

#[derive(Debug, Clone)]
pub struct MeanderState {
    pub subjects: Vec<MeanderSubject>,
    pub waypoints: Vec<[i32; 2]>,
    pub radius: i32,
    pub threat_scan_width: i32,
}

#[derive(Debug, Clone)]
pub struct PlatoonState {
    pub current_state_id: Option<u16>,
    pub consumed_stat: bool,
    pub attack_alert: bool,
}

#[derive(Debug, Clone)]
pub struct PlatoonMoveState {
    pub wp_index: Option<usize>,
    pub interp_index: i32,
    pub interp_count: i32,
    pub substate: i32,
    pub cong_handled: bool,
    pub cong_point: Option<(i32, i32)>,
}

#[derive(Debug, Clone, Copy)]
pub struct MeleeState {
    pub last: i16,
    pub formation: i16,
    pub dither: i32,
}

#[derive(Debug, Clone, Copy)]
pub struct SurroundState {
    pub mode: u16,
    pub initial_count: i16,
    pub loss_threshold: i32,
    pub timer: i32,
}

#[derive(Debug, Clone, Copy)]
pub struct SuicideEntry {
    pub monster: Option<usize>,
    pub identifier: i16,
    pub flank: i16,
    pub timer: i16,
}

#[derive(Debug, Clone, Default)]
pub struct SuicideState {
    pub flags: u32,
    pub suin: Option<usize>,
    pub radius: i32,
    pub fedu: i32,
    pub deth: i32,
    pub mipt: i32,
    pub dith: i32,
    pub dera: i32,
    pub entries: Vec<SuicideEntry>,
}

const FOLLOW_INITIALISED: u32 = 1;
const FOLLOW_FAR: u32 = 2;
const FOLLOW_LOST: u32 = 4;
const FOLLOW_OBJECTS: u32 = 8;
const FOLLOW_STOP: u32 = 0x10;
const FOLLOW_BLIND: u32 = 0x20;

#[derive(Debug, Clone, Copy, Default)]
pub struct FollowState {
    pub flags: u32,
    pub radius: i32,
    pub forward: i32,
    pub centre: (i32, i32),
    pub destination: (i32, i32),
}

const ASSASSIN_INITIALISED: u32 = 1;

#[derive(Debug, Clone, Copy)]
pub struct AssassinEntry {
    pub monster: Option<usize>,
    pub identifier: i16,
    pub delay: i16,
}

#[derive(Debug, Clone, Default)]
pub struct AssassinState {
    pub flags: u32,
    pub radius: i32,
    pub fedu: i32,
    pub entries: Vec<AssassinEntry>,
}

const HARASS_INITIALISED: u32 = 1;
const HARASS_WAYPOINT: u32 = 2;

const HARASS_IDLE: i16 = 0;
const HARASS_FETCHING: i16 = 1;
const HARASS_RETURNING: i16 = 2;
const HARASS_ENGAGED: i16 = 3;
const HARASS_ATTACKING: i16 = 4;
const HARASS_FINISHING: i16 = 5;
const HARASS_DODGING: i16 = 6;

#[derive(Debug, Clone, Copy)]
pub struct HarassEntry {
    pub monster: usize,
    pub identifier: i16,
    pub vitality: i16,
    pub state: i16,
    pub object: i16,
}

#[derive(Debug, Clone, Default)]
pub struct HarassState {
    pub flags: u32,
    pub radius: i32,
    pub pick_radius: i32,
    pub team: i16,
    pub waypoint: (i32, i32),
    pub entries: Vec<HarassEntry>,
}

#[derive(Debug, Clone, Default)]
pub struct LockState {
    pub keys: Vec<u16>,
    pub acti: Vec<u16>,
    pub deac: Vec<u16>,
    pub key_states: Vec<bool>,
    pub last_count: i16,
    pub reqs: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct SnifferState {
    pub case: i16,
    pub flags: u32,
    pub action_id: u16,
    pub delay: i32,
    pub range: i32,
    pub deadline: i32,
}

#[derive(Debug, Clone)]
pub enum ActionExtra {
    None,
    Chic(AmbientChicState),
    Deer(AmbientDeerState),
    Soar(AmbientSoarState),
    Meander(Option<MeanderState>),
    Platoon(PlatoonState),
    PlatoonMove(PlatoonMoveState),
    Melee(Option<MeleeState>),
    Surround(Option<SurroundState>),
    Suicide(Option<SuicideState>),
    Legion(Option<Box<LegionState>>),
    Follow(Option<FollowState>),
    Assassin(Option<AssassinState>),
    Harass(Option<HarassState>),
    Lock(Option<LockState>),
    Sound(Option<i32>),
}

#[derive(Debug, Clone)]
pub struct RuntimeAction {
    pub record: MapActionRecord,
    pub extra: ActionExtra,
    pub param_offset: u32,
    pub param_size: u16,
}

#[derive(Debug, Clone, Copy)]
struct AttackOptions {
    flags: u32,
    center: (i32, i32),
    radius: i32,
}

impl AttackOptions {
    const UNBOUNDED: Self = Self {
        flags: 1,
        center: (0, 0),
        radius: 0,
    };
}

#[derive(Debug, Clone)]
struct PendingAttack {
    subjects: Vec<usize>,
    options: AttackOptions,
}

#[derive(Debug, Clone)]
pub struct MapActionRuntime {
    pub initialized: bool,
    pub difficulty: i16,
    pub actions: Vec<RuntimeAction>,
    action_by_id: HashMap<u16, usize>,
    monster_id_cache: HashMap<i16, usize>,
    param_buf: Vec<u8>,
    pub game_outcome: Option<M3GameOutcome>,
    pub sound_events: Vec<M3SoundEvent>,
    pub lpgr_spawns: Vec<(i32, i32, i32, u16, FourCC, Option<FourCC>)>,
    pub(crate) touched_mesh_cells: Vec<usize>,
    pub narration_events: Vec<M3NarrationEvent>,
    pub active_subtitle: Option<String>,
    pub active_fade: Option<M3FadeState>,
    pub particle_density_mult: i16,
    pub last_camera_hint: Option<M3CameraHint>,
    pub camera_actions: Vec<M3CameraAction>,
    pub(super) camera_action_seq: u32,
    tuni_most_subjects: HashMap<usize, i16>,
    tuni_initial_count: HashMap<usize, i16>,
    tuni_vitality_at_start: HashMap<usize, i32>,
    scenery_by_marker_id: HashMap<i16, usize>,
    spawned_monster_markers: HashSet<i16>,
    pub(crate) sniffer: Option<SnifferState>,
    pub(crate) overhead_map_visible: bool,
    trigger_stack: Vec<usize>,
    pending_attacks: Vec<PendingAttack>,
    pub datum_ids: crate::setup::DatumIds,
}

impl MapActionRuntime {
    pub fn from_data(data: &M3Data, monsters: &[M3Monster], objects: &[M3Object]) -> Self {
        let mut scenery_by_marker_id = HashMap::new();
        for (oi, o) in objects.iter().enumerate() {
            if o.scenery_tag.is_some() {
                scenery_by_marker_id.insert(o.identifier.wrapping_sub(0x20f5), oi);
            }
        }

        let mut param_buf = data.map_actions.param_buffer_le.clone();
        let mut actions: Vec<RuntimeAction> = data
            .map_actions
            .actions
            .iter()
            .cloned()
            .map(|record| {
                let param_offset = record.param_offset;
                let param_size = record.param_size;
                let extra = match record.tag {
                    TAG_MEAN => ActionExtra::Meander(None),
                    TAG_PLAT => ActionExtra::Platoon(PlatoonState {
                        current_state_id: None,
                        consumed_stat: false,
                        attack_alert: false,
                    }),
                    TAG_PLMO => ActionExtra::PlatoonMove(PlatoonMoveState {
                        wp_index: None,
                        interp_index: 0,
                        interp_count: 0,
                        substate: -1,
                        cong_handled: false,
                        cong_point: None,
                    }),
                    TAG_MELE => ActionExtra::Melee(None),
                    TAG_SUIC => ActionExtra::Suicide(None),
                    TAG_SURR => ActionExtra::Surround(None),
                    TAG_FOLL => ActionExtra::Follow(None),
                    TAG_ASSA => ActionExtra::Assassin(None),
                    TAG_GIRL => ActionExtra::Harass(None),
                    TAG_LOCK => ActionExtra::Lock(None),
                    _ => ActionExtra::None,
                };
                RuntimeAction {
                    record,
                    extra,
                    param_offset,
                    param_size,
                }
            })
            .collect();

        for (mi, m) in monsters.iter().enumerate() {
            let Some(amb) = data
                .monster_defs
                .get(&m.monster_tag)
                .and_then(|d| d.ambient_life_tag)
            else {
                continue;
            };
            let tag = u32::from_be_bytes(amb.0);
            let obj = &objects[m.object_index];
            let extra = if amb == FourCC(*b"chic") {
                ActionExtra::Chic(AmbientChicState {
                    monster_index: mi,
                    identifier: m.identifier,
                    timer: 0,
                    home_x: obj.x,
                    home_y: obj.y,
                })
            } else if amb == FourCC(*b"deer") {
                ActionExtra::Deer(AmbientDeerState {
                    monster_index: mi,
                    identifier: m.identifier,
                    flags: 0,
                    timer: -1,
                    home_x: obj.x,
                    home_y: obj.y,
                })
            } else if amb == FourCC(*b"soar") {
                ActionExtra::Soar(AmbientSoarState {
                    monster_index: mi,
                    identifier: m.identifier,
                    move_timer: -1,
                    anim_timer: -1,
                })
            } else {
                ActionExtra::None
            };
            let parameters = Vec::new();
            let serialized = serialize_params_le(&parameters);
            let param_offset = param_buf.len() as u32;
            let param_size = serialized.len() as u16;
            param_buf.extend_from_slice(&serialized);
            actions.push(RuntimeAction {
                record: MapActionRecord {
                    identifier: (actions.len() as u16).wrapping_add(1),
                    kind: 2,
                    tag,
                    flags: FLAG_INITIALLY_ACTIVE,
                    delay: 0,
                    delay_range: 0,
                    field_1c: 0,
                    time: 0,
                    param_offset,
                    param_size,
                    parameters,
                },
                extra,
                param_offset,
                param_size,
            });
        }

        let spawned_monster_markers: HashSet<i16> = monsters
            .iter()
            .filter(|m| m.alive && m.identifier != 0)
            .map(|m| m.identifier)
            .collect();

        let mut action_by_id = HashMap::with_capacity(actions.len());
        for (idx, a) in actions.iter().enumerate() {
            if a.record.identifier != 0 {
                action_by_id.entry(a.record.identifier).or_insert(idx);
            }
        }
        Self {
            initialized: false,
            difficulty: data.film.header.difficulty,
            actions,
            action_by_id,
            monster_id_cache: HashMap::new(),
            param_buf,
            game_outcome: None,
            sound_events: Vec::new(),
            lpgr_spawns: Vec::new(),
            touched_mesh_cells: Vec::new(),
            narration_events: Vec::new(),
            active_subtitle: None,
            active_fade: None,
            particle_density_mult: 0x100,
            last_camera_hint: None,
            camera_actions: Vec::new(),
            camera_action_seq: 0,
            tuni_most_subjects: HashMap::new(),
            tuni_initial_count: HashMap::new(),
            tuni_vitality_at_start: HashMap::new(),
            scenery_by_marker_id,
            spawned_monster_markers,
            sniffer: None,
            overhead_map_visible: false,
            trigger_stack: Vec::new(),
            pending_attacks: Vec::new(),
            datum_ids: crate::setup::DatumIds::default(),
        }
    }

    pub(crate) fn find_by_id(&self, id: u16) -> Option<usize> {
        if id == 0 {
            return None;
        }
        self.action_by_id.get(&id).copied()
    }
}
