mod ambient;
mod behaviors;
mod control;
mod queries;
mod tactics;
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

fn serialize_params_le(params: &[mandrake_tag::MapActionParameter]) -> Vec<u8> {
    let mut out = Vec::new();
    for p in params {
        out.extend_from_slice(&p.kind.to_le_bytes());
        out.extend_from_slice(&p.count.to_le_bytes());
        out.extend_from_slice(&u32::from_be_bytes(p.name.0).to_le_bytes());
        let width = usize::try_from(p.kind)
            .ok()
            .and_then(|k| {
                mandrake_tag::map_action::PARAMETER_TYPE_WIDTHS
                    .get(k)
                    .copied()
            })
            .unwrap_or(0);
        let data_start = out.len();
        match width {
            1 => {
                for &v in &p.values {
                    out.push(v as u8);
                }
            }
            2 => {
                for &v in &p.values {
                    out.extend_from_slice(&(v as i16).to_le_bytes());
                }
            }
            w if w >= 4 => {
                for &v in &p.values {
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
            _ => {}
        }
        while !(out.len() - data_start).is_multiple_of(4) {
            out.push(0);
        }
    }
    out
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

    fn sync_param_buf(&mut self, idx: usize) {
        let old_off = self.actions[idx].param_offset as usize;
        let old_sz = self.actions[idx].param_size as usize;
        let new_bytes = serialize_params_le(&self.actions[idx].record.parameters);
        let Ok(new_sz) = u16::try_from(new_bytes.len()) else {
            return;
        };
        if old_sz > 0 && old_off + old_sz <= self.param_buf.len() {
            self.param_buf.drain(old_off..old_off + old_sz);
            for (i, act) in self.actions.iter_mut().enumerate() {
                if i != idx && (act.param_offset as usize) > old_off {
                    act.param_offset = act.param_offset.saturating_sub(old_sz as u32);
                }
            }
        }
        let Ok(new_off) = u32::try_from(self.param_buf.len()) else {
            return;
        };
        self.param_buf.extend_from_slice(&new_bytes);
        self.actions[idx].param_offset = new_off;
        self.actions[idx].param_size = new_sz;
    }

    fn set_glo_param(&mut self, idx: usize, byte_len: usize) {
        let at_buf_end = (self.actions[idx].param_offset as usize)
            + (self.actions[idx].param_size as usize)
            == self.param_buf.len();
        let params = &mut self.actions[idx].record.parameters;
        let mut glo_count = 0usize;
        let mut matching_last = false;
        for (i, p) in params.iter().enumerate() {
            if &p.name.0 == b"#glo" && p.kind == TYPE_STRING {
                glo_count += 1;
                if i + 1 == params.len()
                    && p.count == byte_len as i16
                    && p.values.len() == byte_len
                    && p.values.iter().all(|&b| b == 0)
                {
                    matching_last = true;
                }
            }
        }
        if glo_count == 1 && matching_last && at_buf_end {
            return;
        }
        params.retain(|p| !(&p.name.0 == b"#glo" && p.kind == TYPE_STRING));
        params.push(mandrake_tag::MapActionParameter {
            kind: TYPE_STRING,
            count: byte_len as i16,
            name: FourCC(*b"#glo"),
            values: vec![0; byte_len],
        });
        self.sync_param_buf(idx);
    }

    fn find_first_param_data_offset(
        &self,
        idx: usize,
        name: &[u8; 4],
        depth: usize,
    ) -> Option<usize> {
        if depth > 8 {
            return None;
        }
        let act = self.actions.get(idx)?;
        let target_name = u32::from_be_bytes(*name);
        let mut o = act.param_offset as usize;
        let limit = o
            .saturating_add(act.param_size as usize)
            .min(self.param_buf.len());
        while o + 8 <= limit {
            let kind = i16::from_le_bytes([self.param_buf[o], self.param_buf[o + 1]]);
            let count = i16::from_le_bytes([self.param_buf[o + 2], self.param_buf[o + 3]]);
            let pname = u32::from_le_bytes([
                self.param_buf[o + 4],
                self.param_buf[o + 5],
                self.param_buf[o + 6],
                self.param_buf[o + 7],
            ]);
            let data_off = o + 8;
            if pname == target_name && count > 0 {
                return Some(data_off);
            }
            let width = usize::try_from(kind)
                .ok()
                .and_then(|k| {
                    mandrake_tag::map_action::PARAMETER_TYPE_WIDTHS
                        .get(k)
                        .copied()
                })
                .unwrap_or(0);
            let bytes = width.saturating_mul(count.max(0) as usize);
            let padded = bytes.div_ceil(4) * 4;
            o = data_off.saturating_add(padded);
        }
        for p in &act.record.parameters {
            if &p.name.0 == b"link" {
                for &v in &p.values {
                    if let Some(linked) = self.find_by_id(v as u16)
                        && let Some(off) =
                            self.find_first_param_data_offset(linked, name, depth + 1)
                    {
                        return Some(off);
                    }
                }
            }
        }
        None
    }

    fn collect_param_values(&self, idx: usize, name: &[u8; 4], depth: usize, out: &mut Vec<i32>) {
        let mut visits = 0usize;
        self.collect_param_values_inner(idx, name, depth, &mut visits, out);
    }

    fn collect_param_values_inner(
        &self,
        idx: usize,
        name: &[u8; 4],
        depth: usize,
        visits: &mut usize,
        out: &mut Vec<i32>,
    ) {
        const MAX_COLLECT_VALUES: usize = 16_384;
        const MAX_COLLECT_VISITS: usize = 1_024;
        if depth > 8 || *visits >= MAX_COLLECT_VISITS || out.len() >= MAX_COLLECT_VALUES {
            return;
        }
        *visits += 1;
        let Some(act) = self.actions.get(idx) else {
            return;
        };
        for p in &act.record.parameters {
            if &p.name.0 == name {
                let rem = MAX_COLLECT_VALUES.saturating_sub(out.len());
                if rem == 0 {
                    return;
                }
                out.extend_from_slice(&p.values[..p.values.len().min(rem)]);
            }
        }
        for p in &act.record.parameters {
            if &p.name.0 == b"link" {
                for &v in &p.values {
                    if *visits >= MAX_COLLECT_VISITS || out.len() >= MAX_COLLECT_VALUES {
                        return;
                    }
                    if let Some(linked) = self.find_by_id(v as u16) {
                        self.collect_param_values_inner(linked, name, depth + 1, visits, out);
                    }
                }
            }
        }
    }

    fn collect_param_values_typed(
        &self,
        idx: usize,
        name: &[u8; 4],
        kind: i16,
        depth: usize,
        out: &mut Vec<i32>,
    ) {
        let mut visits = 0usize;
        self.collect_param_values_typed_inner(idx, name, kind, depth, &mut visits, out);
    }

    fn collect_param_values_typed_inner(
        &self,
        idx: usize,
        name: &[u8; 4],
        kind: i16,
        depth: usize,
        visits: &mut usize,
        out: &mut Vec<i32>,
    ) {
        const MAX_COLLECT_VALUES: usize = 16_384;
        const MAX_COLLECT_VISITS: usize = 1_024;
        if depth > 8 || *visits >= MAX_COLLECT_VISITS || out.len() >= MAX_COLLECT_VALUES {
            return;
        }
        *visits += 1;
        let Some(act) = self.actions.get(idx) else {
            return;
        };
        for p in &act.record.parameters {
            if &p.name.0 == name && p.kind == kind {
                let rem = MAX_COLLECT_VALUES.saturating_sub(out.len());
                if rem == 0 {
                    return;
                }
                out.extend_from_slice(&p.values[..p.values.len().min(rem)]);
            }
        }
        for p in &act.record.parameters {
            if &p.name.0 == b"link" {
                for &v in &p.values {
                    if *visits >= MAX_COLLECT_VISITS || out.len() >= MAX_COLLECT_VALUES {
                        return;
                    }
                    if let Some(linked) = self.find_by_id(v as u16) {
                        self.collect_param_values_typed_inner(
                            linked,
                            name,
                            kind,
                            depth + 1,
                            visits,
                            out,
                        );
                    }
                }
            }
        }
    }

    fn find_first_param_values(
        &self,
        idx: usize,
        name: &[u8; 4],
        kind: Option<i16>,
        depth: usize,
    ) -> Option<Vec<i32>> {
        if depth > 8 {
            return None;
        }
        let act = self.actions.get(idx)?;
        for p in &act.record.parameters {
            if &p.name.0 == name && kind.is_none_or(|k| p.kind == k) && !p.values.is_empty() {
                return Some(p.values.clone());
            }
        }
        for p in &act.record.parameters {
            if &p.name.0 == b"link" {
                for &v in &p.values {
                    if let Some(linked) = self.find_by_id(v as u16)
                        && let Some(vals) =
                            self.find_first_param_values(linked, name, kind, depth + 1)
                    {
                        return Some(vals);
                    }
                }
            }
        }
        None
    }

    fn param_byte_flag(&self, idx: usize, name: &[u8; 4]) -> Option<bool> {
        let vals = self.find_first_param_values(idx, name, None, 0)?;
        Some((vals.first().copied().unwrap_or(0) & 0xff) != 0)
    }

    fn param_ids(&self, idx: usize, name: &[u8; 4]) -> Vec<u16> {
        let mut out = Vec::new();
        if let Some(act) = self.actions.get(idx) {
            for p in &act.record.parameters {
                if &p.name.0 == name {
                    for &v in &p.values {
                        out.push(v as u16);
                    }
                }
            }
        }
        out
    }

    fn test_actions_succeeded(&self, ids: &[u16], any: bool) -> bool {
        if any {
            ids.iter().any(|&id| {
                self.find_by_id(id)
                    .is_some_and(|i| (self.actions[i].record.flags & FLAG_SUCCEEDED) != 0)
            })
        } else {
            ids.iter().all(|&id| {
                self.find_by_id(id)
                    .is_none_or(|i| (self.actions[i].record.flags & FLAG_SUCCEEDED) != 0)
            })
        }
    }

    pub fn reset_action(&mut self, idx: usize, tick: i32, initial: bool, rng: &mut M3Rng) {
        let Some(act) = self.actions.get_mut(idx) else {
            return;
        };
        if initial {
            if act.record.flags & FLAG_TRIGGER_IMMEDIATELY != 0 {
                act.record.time = tick;
                return;
            }
        } else if act.record.flags & FLAG_RETRIGGER_IMMEDIATELY != 0 {
            act.record.time = tick;
            return;
        }
        let extra = if act.record.delay_range > 0 {
            rng.draw_scaled(SITE_MA_RESET_DELAY, act.record.delay_range)
        } else {
            0
        };
        act.record.time = tick + extra + act.record.delay;
    }

    pub fn activate_action(&mut self, idx: usize, tick: i32, rng: &mut M3Rng) {
        self.activate_action_depth(idx, tick, rng, 0);
    }

    fn activate_action_depth(&mut self, idx: usize, tick: i32, rng: &mut M3Rng, depth: usize) {
        const MAX_ACTION_RECURSION_DEPTH: usize = 64;
        if depth >= MAX_ACTION_RECURSION_DEPTH {
            return;
        }
        let Some(act) = self.actions.get(idx) else {
            return;
        };
        if (act.record.flags & FLAG_ACTIVE) != 0 {
            return;
        }
        if (act.record.flags & FLAG_ACTIVATE_ONCE) != 0
            && (act.record.flags & FLAG_EVER_ACTIVATED) != 0
        {
            return;
        }
        let params: Vec<([u8; 4], Vec<i32>)> = act
            .record
            .parameters
            .iter()
            .filter(|p| &p.name.0 == b"acoa" || &p.name.0 == b"deoa")
            .map(|p| (p.name.0, p.values.clone()))
            .collect();
        for (name, vals) in params {
            for v in vals {
                if let Some(target) = self.find_by_id(v as u16) {
                    if &name == b"acoa" {
                        self.activate_action_depth(target, tick, rng, depth + 1);
                    } else {
                        self.deactivate_action_depth(target, tick, rng, depth + 1);
                    }
                }
            }
        }
        self.actions[idx].record.flags |= FLAG_ACTIVATED_MASK;
        self.reset_action(idx, tick, true, rng);
    }

    pub fn deactivate_action(&mut self, idx: usize, tick: i32, rng: &mut M3Rng) {
        self.deactivate_action_depth(idx, tick, rng, 0);
    }

    fn deactivate_action_depth(&mut self, idx: usize, tick: i32, rng: &mut M3Rng, depth: usize) {
        const MAX_ACTION_RECURSION_DEPTH: usize = 64;
        if depth >= MAX_ACTION_RECURSION_DEPTH {
            return;
        }
        let Some(act) = self.actions.get(idx) else {
            return;
        };
        if (act.record.flags & FLAG_ACTIVE) == 0 {
            return;
        }
        let params: Vec<([u8; 4], Vec<i32>)> = act
            .record
            .parameters
            .iter()
            .filter(|p| &p.name.0 == b"acod" || &p.name.0 == b"deod")
            .map(|p| (p.name.0, p.values.clone()))
            .collect();
        for (name, vals) in params {
            for v in vals {
                if let Some(target) = self.find_by_id(v as u16) {
                    if &name == b"acod" {
                        self.activate_action_depth(target, tick, rng, depth + 1);
                    } else {
                        self.deactivate_action_depth(target, tick, rng, depth + 1);
                    }
                }
            }
        }
        self.actions[idx].record.flags &= !FLAG_ACTIVE;
    }

    pub(crate) fn set_action_success(&mut self, idx: usize, tick: i32, rng: &mut M3Rng) {
        self.set_action_success_depth(idx, tick, rng, 0);
    }

    fn set_action_success_depth(&mut self, idx: usize, tick: i32, rng: &mut M3Rng, depth: usize) {
        const MAX_ACTION_RECURSION_DEPTH: usize = 64;
        if depth >= MAX_ACTION_RECURSION_DEPTH || idx >= self.actions.len() {
            return;
        }
        self.actions[idx].record.flags |= FLAG_SUCCEEDED;
        let params: Vec<([u8; 4], Vec<i32>)> = self.actions[idx]
            .record
            .parameters
            .iter()
            .filter(|p| &p.name.0 == b"acos" || &p.name.0 == b"deos")
            .map(|p| (p.name.0, p.values.clone()))
            .collect();
        for (name, vals) in params {
            for v in vals {
                if let Some(target) = self.find_by_id(v as u16) {
                    if &name == b"acos" {
                        self.activate_action_depth(target, tick, rng, depth + 1);
                    } else {
                        self.deactivate_action_depth(target, tick, rng, depth + 1);
                    }
                }
            }
        }
        if self.actions[idx].record.kind == 2 {
            self.deactivate_action_depth(idx, tick, rng, depth + 1);
        }
    }

    fn set_action_failure(&mut self, idx: usize, tick: i32, rng: &mut M3Rng) {
        self.set_action_failure_depth(idx, tick, rng, 0);
    }

    fn set_action_failure_depth(&mut self, idx: usize, tick: i32, rng: &mut M3Rng, depth: usize) {
        const MAX_ACTION_RECURSION_DEPTH: usize = 64;
        if depth >= MAX_ACTION_RECURSION_DEPTH || idx >= self.actions.len() {
            return;
        }
        self.actions[idx].record.flags &= !FLAG_SUCCEEDED;
        let params: Vec<([u8; 4], Vec<i32>)> = self.actions[idx]
            .record
            .parameters
            .iter()
            .filter(|p| &p.name.0 == b"acof" || &p.name.0 == b"deof")
            .map(|p| (p.name.0, p.values.clone()))
            .collect();
        for (name, vals) in params {
            for v in vals {
                if let Some(target) = self.find_by_id(v as u16) {
                    if &name == b"acof" {
                        self.activate_action_depth(target, tick, rng, depth + 1);
                    } else {
                        self.deactivate_action_depth(target, tick, rng, depth + 1);
                    }
                }
            }
        }
    }

    pub fn set_action_error(&mut self, idx: usize, tick: i32, rng: &mut M3Rng) {
        self.set_action_error_depth(idx, tick, rng, 0);
    }

    fn set_action_error_depth(&mut self, idx: usize, tick: i32, rng: &mut M3Rng, depth: usize) {
        const MAX_ACTION_RECURSION_DEPTH: usize = 64;
        if depth >= MAX_ACTION_RECURSION_DEPTH {
            return;
        }
        let Some(act) = self.actions.get(idx) else {
            return;
        };
        let params: Vec<([u8; 4], Vec<i32>)> = act
            .record
            .parameters
            .iter()
            .filter(|p| &p.name.0 == b"acer" || &p.name.0 == b"deer")
            .map(|p| (p.name.0, p.values.clone()))
            .collect();
        for (name, vals) in params {
            for v in vals {
                if let Some(target) = self.find_by_id(v as u16) {
                    if &name == b"acer" {
                        self.activate_action_depth(target, tick, rng, depth + 1);
                    } else {
                        self.deactivate_action_depth(target, tick, rng, depth + 1);
                    }
                }
            }
        }
    }

    pub fn activate_initial(&mut self, tick: i32, rng: &mut M3Rng) {
        for i in 0..self.actions.len() {
            if self.actions[i].record.identifier != 0
                && (self.actions[i].record.flags & FLAG_INITIALLY_ACTIVE) != 0
            {
                self.activate_action(i, tick, rng);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn trigger_action(
        &mut self,
        idx: usize,
        tick: i32,
        data: &mut M3Data,
        rng: &mut M3Rng,
        objects: &mut Vec<M3Object>,
        monsters: &mut Vec<M3Monster>,
        projectiles: &mut Vec<M3Projectile>,
        explosions: &mut Vec<crate::combat::M3Explosion>,
        team_stats: &mut HashMap<i16, crate::combat::TeamCombatStats>,
        mesh_effects: &mut Vec<Option<crate::physics::M3MeshEffect>>,
        fire: &mut crate::fire::FireState,
        particle_clock: &mut Option<crate::setup::ParticleClockState>,
        mons_counters: &mut HashMap<FourCC, i16>,
        initializers: &mut [crate::setup::InitializerSlot],
        spatial_groups: &[SpatialGroup],
    ) -> u32 {
        if self.trigger_stack.len() >= 4 || self.trigger_stack.contains(&idx) {
            return 0;
        }
        self.trigger_stack.push(idx);

        let mut can_run = true;
        let mut inhibited = false;
        let mut missing_prereq = false;
        let check_params: Vec<([u8; 4], Vec<u16>)> = self.actions[idx]
            .record
            .parameters
            .iter()
            .filter(|p| &p.name.0 == b"inhi" || &p.name.0 == b"prer")
            .map(|p| (p.name.0, p.values.iter().map(|&v| v as u16).collect()))
            .collect();
        for (name, ids) in &check_params {
            if !can_run {
                break;
            }
            if name == b"inhi" {
                if self.test_actions_succeeded(ids, true) {
                    can_run = false;
                    inhibited = true;
                }
            } else if name == b"prer" && !self.test_actions_succeeded(ids, true) {
                can_run = false;
                missing_prereq = true;
            }
        }

        if !can_run {
            let block_params: Vec<([u8; 4], Vec<u16>)> = self.actions[idx]
                .record
                .parameters
                .iter()
                .filter(|p| &p.name.0 == b"acin" || &p.name.0 == b"acmp")
                .map(|p| (p.name.0, p.values.iter().map(|&v| v as u16).collect()))
                .collect();
            for (name, ids) in block_params {
                if (&name == b"acin" && inhibited) || (&name == b"acmp" && missing_prereq) {
                    for id in ids {
                        if let Some(target) = self.find_by_id(id) {
                            self.activate_action(target, tick, rng);
                        }
                    }
                }
            }
            self.trigger_stack.pop();
            return 0;
        }

        let trig_params: Vec<([u8; 4], Vec<u16>)> = self.actions[idx]
            .record
            .parameters
            .iter()
            .filter(|p| &p.name.0 == b"acoe" || &p.name.0 == b"acot" || &p.name.0 == b"trsi")
            .map(|p| (p.name.0, p.values.iter().map(|&v| v as u16).collect()))
            .collect();
        for (name, ids) in trig_params {
            for id in ids {
                if let Some(target) = self.find_by_id(id) {
                    if &name == b"trsi" {
                        let _ = self.trigger_action(
                            target,
                            tick,
                            data,
                            rng,
                            objects,
                            monsters,
                            projectiles,
                            explosions,
                            team_stats,
                            mesh_effects,
                            fire,
                            particle_clock,
                            mons_counters,
                            initializers,
                            spatial_groups,
                        );
                    } else {
                        self.activate_action(target, tick, rng);
                    }
                }
            }
        }

        let res = self.execute_action(
            idx,
            tick,
            data,
            rng,
            objects,
            monsters,
            projectiles,
            explosions,
            team_stats,
            mesh_effects,
            fire,
            particle_clock,
            mons_counters,
            initializers,
            spatial_groups,
        );
        self.trigger_stack.pop();
        res | 1
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_action(
        &mut self,
        idx: usize,
        tick: i32,
        data: &mut M3Data,
        rng: &mut M3Rng,
        objects: &mut Vec<M3Object>,
        monsters: &mut Vec<M3Monster>,
        projectiles: &mut Vec<M3Projectile>,
        explosions: &mut Vec<crate::combat::M3Explosion>,
        team_stats: &mut HashMap<i16, crate::combat::TeamCombatStats>,
        mesh_effects: &mut Vec<Option<crate::physics::M3MeshEffect>>,
        fire: &mut crate::fire::FireState,
        particle_clock: &mut Option<crate::setup::ParticleClockState>,
        mons_counters: &mut HashMap<FourCC, i16>,
        initializers: &mut [crate::setup::InitializerSlot],
        spatial_groups: &[SpatialGroup],
    ) -> u32 {
        let tag = self.actions[idx].record.tag;
        let result = match tag {
            TAG_ACLI => self.execute_acli(idx, tick, rng),
            TAG_ASSA => self.execute_assa(idx, rng, objects, monsters, spatial_groups),
            TAG_ATTA => self.execute_attack_or_melee(idx, data, rng, objects, monsters),
            TAG_MECE => self.execute_mece(idx, data, objects, monsters),
            TAG_MELE => self.execute_mele(idx, data, objects, monsters, spatial_groups),
            TAG_MOMA => self.execute_moma(idx, data, objects, monsters, spatial_groups),
            TAG_MUNG => self.execute_mung(idx, tick, rng),
            TAG_CTRL => self.execute_ctrl_with_combat(
                idx,
                tick as u32,
                data,
                rng,
                objects,
                monsters,
                projectiles,
                Some(explosions),
                Some(team_stats),
                Some(mesh_effects),
                Some(fire),
                mons_counters,
                initializers,
            ),
            TAG_CHIC => execute_chic(&mut self.actions[idx], data, rng, objects, monsters),
            TAG_DEER => execute_deer(&mut self.actions[idx], data, rng, objects, monsters),
            TAG_ENDG => self.execute_endg(idx, tick, monsters),
            TAG_FADE => self.execute_fade(idx, tick),
            TAG_FOLL => self.execute_foll(idx, tick, data, rng, objects, monsters, spatial_groups),
            TAG_GENE => self.execute_gene(idx, data, rng, objects, monsters),
            TAG_GEOM => self.execute_geom(idx, data, rng, objects, monsters, projectiles),
            TAG_GIRL => self.execute_girl(idx, tick, data, rng, objects, monsters, spatial_groups),
            TAG_GUAR => self.execute_guar(
                idx,
                tick,
                data,
                rng,
                objects,
                monsters,
                projectiles,
                explosions,
                team_stats,
                mesh_effects,
                fire,
                particle_clock,
                mons_counters,
                initializers,
                spatial_groups,
            ),
            TAG_LEGI => self.execute_legi(idx, tick, data, rng, objects, monsters, spatial_groups),
            TAG_LOCK => self.execute_lock(
                idx,
                tick,
                data,
                rng,
                objects,
                monsters,
                projectiles,
                explosions,
                team_stats,
                mesh_effects,
                fire,
                particle_clock,
                mons_counters,
                initializers,
                spatial_groups,
            ),
            TAG_LOOK => self.execute_look(idx, objects, monsters, spatial_groups),
            TAG_OBAC => self.execute_obac(idx, objects, monsters),
            TAG_OBCO => self.execute_obco(idx, rng, objects),
            TAG_SKAN => self.execute_skan(idx, data, rng, objects, monsters),
            TAG_SNIF => self.execute_snif(idx, tick),
            TAG_SOAR => execute_soar(&mut self.actions[idx], data, rng, objects, monsters),
            TAG_SOUN => self.execute_soun(idx, tick, data, objects, monsters),
            TAG_SPWN => self.execute_spwn(
                idx,
                data,
                rng,
                objects,
                monsters,
                projectiles,
                mons_counters,
            ),
            TAG_SUIC => self.execute_suic(
                idx,
                tick,
                data,
                rng,
                objects,
                monsters,
                projectiles,
                mons_counters,
                spatial_groups,
            ),
            TAG_SURR => self.execute_surr(idx, tick, data, rng, objects, monsters, spatial_groups),
            TAG_SWSC => self.execute_swsc(idx, data, rng, objects),
            TAG_TUNI => self.execute_tuni(idx, data, rng, objects, monsters),
            TAG_WAND => self.execute_wand(idx, rng, objects, monsters),
            TAG_MEAN => self.execute_mean(idx, tick, data, rng, objects, monsters),
            TAG_MOVE => self.execute_move(idx, data, objects, monsters),
            TAG_OBMO => self.execute_obmo(idx, tick),
            TAG_PART => {
                let mut touched = false;
                if self.param_flag(idx, b"swit") {
                    if let (Some(def), Some(clock)) =
                        (data.particle_clock_def, particle_clock.as_mut())
                    {
                        clock.start_transition(def, rng);
                    }
                    touched = true;
                }
                if let Some(mult_fixed) = self.param_first(idx, b"mult") {
                    self.particle_density_mult = (mult_fixed >> 8) as i16;
                    touched = true;
                } else if self.param_flag(idx, b"mult") {
                    touched = true;
                }
                if touched { 2 } else { 0 }
            }
            TAG_PLAT => self.execute_plat(
                idx,
                tick,
                data,
                rng,
                objects,
                monsters,
                projectiles,
                explosions,
                team_stats,
                mesh_effects,
                fire,
                particle_clock,
                mons_counters,
                initializers,
                spatial_groups,
            ),
            TAG_PLMO => self.execute_plmo(idx, tick, data, rng, objects, monsters, spatial_groups),
            _ => 0,
        };
        self.actions[idx].record.flags &= !0xa0;
        result
    }

    fn has_param(&self, idx: usize, name: &[u8; 4]) -> bool {
        self.actions
            .get(idx)
            .is_some_and(|a| a.record.parameters.iter().any(|p| &p.name.0 == name))
    }

    fn param_flag(&self, idx: usize, name: &[u8; 4]) -> bool {
        self.param_flag_rec(idx, name, 0)
    }

    fn param_flag_rec(&self, idx: usize, name: &[u8; 4], depth: usize) -> bool {
        if depth > 8 {
            return false;
        }
        let Some(act) = self.actions.get(idx) else {
            return false;
        };
        if act.record.parameters.iter().any(|p| &p.name.0 == name) {
            return true;
        }
        for p in &act.record.parameters {
            if &p.name.0 == b"link" {
                for &v in &p.values {
                    if let Some(linked) = self.find_by_id(v as u16)
                        && self.param_flag_rec(linked, name, depth + 1)
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn collect_first_param_value_inner(
        &self,
        idx: usize,
        name: &[u8; 4],
        depth: usize,
        visits: &mut usize,
    ) -> Option<i32> {
        const MAX_COLLECT_VISITS: usize = 1_024;
        if depth > 8 || *visits >= MAX_COLLECT_VISITS {
            return None;
        }
        *visits += 1;
        let act = self.actions.get(idx)?;
        for p in &act.record.parameters {
            if &p.name.0 == name
                && let Some(&first) = p.values.first()
            {
                return Some(first);
            }
        }
        for p in &act.record.parameters {
            if &p.name.0 == b"link" {
                for &v in &p.values {
                    if *visits >= MAX_COLLECT_VISITS {
                        return None;
                    }
                    if let Some(linked) = self.find_by_id(v as u16)
                        && let Some(found) =
                            self.collect_first_param_value_inner(linked, name, depth + 1, visits)
                    {
                        return Some(found);
                    }
                }
            }
        }
        None
    }

    fn param_first(&self, idx: usize, name: &[u8; 4]) -> Option<i32> {
        let mut visits = 0usize;
        self.collect_first_param_value_inner(idx, name, 0, &mut visits)
    }

    fn resolve_active_monsters(&self, marker_ids: &[i32], monsters: &[M3Monster]) -> Vec<usize> {
        let mut out = Vec::with_capacity(marker_ids.len());
        for &marker_id in marker_ids {
            let found = i16::try_from(marker_id)
                .ok()
                .and_then(|id16| self.monster_id_cache.get(&id16).copied())
                .filter(|&mi| {
                    monsters.get(mi).is_some_and(|m| {
                        i32::from(m.identifier) == marker_id
                            && m.alive
                            && (m.flags & MONS_FLAG_INACTIVE) == 0
                    })
                })
                .or_else(|| {
                    monsters.iter().position(|m| {
                        i32::from(m.identifier) == marker_id
                            && m.alive
                            && (m.flags & MONS_FLAG_INACTIVE) == 0
                    })
                });
            if let Some(mi) = found
                && !out.contains(&mi)
            {
                out.push(mi);
            }
        }
        out
    }

    fn resolve_alive_monsters(&self, marker_ids: &[i32], monsters: &[M3Monster]) -> Vec<usize> {
        let mut out = Vec::with_capacity(marker_ids.len());
        for &marker_id in marker_ids {
            let found = i16::try_from(marker_id)
                .ok()
                .and_then(|id16| self.monster_id_cache.get(&id16).copied())
                .filter(|&mi| {
                    monsters
                        .get(mi)
                        .is_some_and(|m| i32::from(m.identifier) == marker_id && m.alive)
                })
                .or_else(|| {
                    monsters
                        .iter()
                        .position(|m| i32::from(m.identifier) == marker_id && m.alive)
                });
            if let Some(mi) = found
                && !out.contains(&mi)
            {
                out.push(mi);
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        tick: u32,
        data: &mut M3Data,
        rng: &mut M3Rng,
        objects: &mut Vec<M3Object>,
        monsters: &mut Vec<M3Monster>,
        projectiles: &mut Vec<M3Projectile>,
        explosions: &mut Vec<crate::combat::M3Explosion>,
        team_stats: &mut HashMap<i16, crate::combat::TeamCombatStats>,
        mesh_effects: &mut Vec<Option<crate::physics::M3MeshEffect>>,
        fire: &mut crate::fire::FireState,
        particle_clock: &mut Option<crate::setup::ParticleClockState>,
        mons_counters: &mut HashMap<FourCC, i16>,
        initializers: &mut [crate::setup::InitializerSlot],
    ) {
        if tick != 0 && (tick & 7) != 3 {
            return;
        }
        if !self.initialized {
            self.activate_initial(tick as i32, rng);
            self.initialized = true;
        }
        self.monster_id_cache.clear();
        for (mi, m) in monsters.iter().enumerate() {
            if m.alive && m.identifier != 0 {
                self.monster_id_cache.entry(m.identifier).or_insert(mi);
            }
        }
        let needs_spatial_groups = !self.pending_attacks.is_empty()
            || self.actions.iter().any(|a| {
                a.record.identifier != 0
                    && (a.record.flags & FLAG_ACTIVE) != 0
                    && (tick as i32) >= a.record.time
                    && !matches!(
                        a.record.tag,
                        TAG_SOUN | TAG_FADE | TAG_SNIF | TAG_OBMO | TAG_ENDG | TAG_PART
                    )
            });
        let mut spatial_groups = if needs_spatial_groups {
            Some(build_spatial_groups(data, objects, monsters))
        } else {
            None
        };

        let n = self.actions.len();
        for idx in 0..n {
            if self.actions[idx].record.identifier == 0 {
                continue;
            }
            if self.actions[idx].record.flags & FLAG_ACTIVE == 0 {
                continue;
            }
            if (tick as i32) < self.actions[idx].record.time {
                continue;
            }

            let tag = self.actions[idx].record.tag;
            let sg_slice: &[SpatialGroup] = if matches!(
                tag,
                TAG_ASSA
                    | TAG_MELE
                    | TAG_MOMA
                    | TAG_FOLL
                    | TAG_GIRL
                    | TAG_GUAR
                    | TAG_LEGI
                    | TAG_LOCK
                    | TAG_LOOK
                    | TAG_SUIC
                    | TAG_SURR
                    | TAG_PLAT
                    | TAG_PLMO
            ) {
                spatial_groups
                    .get_or_insert_with(|| build_spatial_groups(data, objects, monsters))
                    .as_slice()
            } else {
                &[]
            };

            let result = self.trigger_action(
                idx,
                tick as i32,
                data,
                rng,
                objects,
                monsters,
                projectiles,
                explosions,
                team_stats,
                mesh_effects,
                fire,
                particle_clock,
                mons_counters,
                initializers,
                sg_slice,
            );

            if (result & 1) != 0 {
                if (result & 2) != 0 {
                    self.set_action_success(idx, tick as i32, rng);
                } else {
                    self.set_action_failure(idx, tick as i32, rng);
                }
            }

            let deactivate = match self.actions[idx].record.kind {
                0 => true,
                1 => (result & 1) != 0,
                2 => (result & 3) == 3,
                3 => false,
                4 => (result & 1) != 0 && (result & 2) == 0,
                _ => true,
            };
            if (result & 4) != 0 || deactivate {
                self.deactivate_action(idx, tick as i32, rng);
            } else {
                self.reset_action(idx, tick as i32, false, rng);
            }
        }

        if !self.pending_attacks.is_empty() {
            let batches = std::mem::take(&mut self.pending_attacks);
            let sg =
                spatial_groups.get_or_insert_with(|| build_spatial_groups(data, objects, monsters));
            assign_melee_targets(data, objects, monsters, &batches, sg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monsters::ACTION_STANDING;

    use mandrake_tag::MapActionParameter;

    fn param(name: &[u8; 4], kind: i16, values: Vec<i32>) -> MapActionParameter {
        let count = if kind == TYPE_POINT {
            (values.len() / 2) as i16
        } else {
            values.len() as i16
        };
        MapActionParameter {
            kind,
            count,
            name: FourCC(*name),
            values,
        }
    }

    fn make_action(
        id: u16,
        tag: u32,
        flags: u32,
        parameters: Vec<MapActionParameter>,
    ) -> RuntimeAction {
        RuntimeAction {
            record: MapActionRecord {
                identifier: id,
                kind: 0,
                tag,
                flags,
                delay: 0,
                delay_range: 0,
                field_1c: 0,
                time: 0,
                param_offset: 0,
                param_size: 0,
                parameters,
            },
            extra: ActionExtra::None,
            param_offset: 0,
            param_size: 0,
        }
    }

    fn make_runtime(mut actions: Vec<RuntimeAction>) -> MapActionRuntime {
        let mut param_buf = Vec::new();
        for act in &mut actions {
            let bytes = serialize_params_le(&act.record.parameters);
            let off = param_buf.len() as u32;
            let sz = bytes.len() as u16;
            param_buf.extend_from_slice(&bytes);
            act.param_offset = off;
            act.param_size = sz;
            act.record.param_offset = off;
            act.record.param_size = sz;
        }
        let mut action_by_id = HashMap::with_capacity(actions.len());
        for (idx, a) in actions.iter().enumerate() {
            if a.record.identifier != 0 {
                action_by_id.entry(a.record.identifier).or_insert(idx);
            }
        }
        MapActionRuntime {
            initialized: true,
            difficulty: 2,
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
            scenery_by_marker_id: HashMap::new(),
            spawned_monster_markers: HashSet::new(),
            sniffer: None,
            overhead_map_visible: false,
            trigger_stack: Vec::new(),
            pending_attacks: Vec::new(),
            datum_ids: crate::setup::DatumIds::default(),
        }
    }

    fn make_monster(id: i16, obj_idx: usize, team: i16) -> M3Monster {
        M3Monster {
            identifier: id,
            unit_tag: FourCC(*b"test"),
            monster_tag: FourCC(*b"test"),
            object_index: obj_idx,
            team,
            flags: 0,
            flags2: 0,
            desired_facing: 0,
            goal_facing: 0,
            action: ACTION_STANDING,
            sub_action: 0,
            field_0f: 0,
            blocked_ticks: 0,
            dist_to_dest: 0,
            waypoint_count: 0,
            waypoint_index: 0,
            waypoints: Vec::new(),
            has_path: false,
            dest_x: 0,
            dest_y: 0,
            path_dest_x: 0,
            path_dest_y: 0,
            timer_b2: 0,
            mana: 0,
            ammo_remaining: 5,
            movement_speed: 0x20,
            field_df: 0,
            confusion_timer: 0,
            idle_timer: 0,
            alive: true,
            target: None,
            formation_id: 0,
            formation_type: 0,
            formation_slot: 0,
            formation_facing: 0,
            attack_index: -1,
            attack_cooldown: 0,
            attack_vel: 0,
            attack_flight_time: 0,
            attack_pitch: 0,
            attack_target_pos: None,
            guard_pos: None,
            special_requested: false,
            kills: 0,
            damage_dealt: 0,
            damage_taken: 0,
            experience: 0,
            levels_survived: 0,
            unit_perm: 0x1f,
            name_index: 0,
            custom_name: String::new(),
            last_attacker: None,
            controllable: true,
            is_winning_team: false,
            map_action_waypoint_reached: false,
            map_action_index: None,
            pickup_object: None,
            pickup_object_gen: 0,
            carried_object: None,
            carried_artifact: None,
            cell_impassability_flags: 0,
        }
    }

    #[test]
    fn acli_rand_only_dech_and_error_triggers() {
        let mut rt = make_runtime(vec![
            make_action(
                1,
                TAG_ACLI,
                0,
                vec![
                    param(b"acti", TYPE_ACTIONS, vec![2, 3, 4]),
                    param(b"rand", 0, vec![]),
                ],
            ),
            make_action(2, TAG_FADE, 0, vec![]),
            make_action(3, TAG_FADE, 0, vec![]),
            make_action(4, TAG_FADE, 0, vec![]),
            make_action(
                5,
                TAG_ACLI,
                0,
                vec![
                    param(b"acti", TYPE_ACTIONS, vec![6, 7]),
                    param(b"only", 0, vec![]),
                ],
            ),
            make_action(
                6,
                TAG_FADE,
                FLAG_ACTIVATE_ONCE | FLAG_EVER_ACTIVATED,
                vec![],
            ),
            make_action(7, TAG_FADE, 0, vec![]),
            make_action(
                8,
                TAG_ACLI,
                0,
                vec![
                    param(b"deac", TYPE_ACTIONS, vec![7]),
                    param(b"dech", TYPE_FIXED, vec![0x10000]),
                ],
            ),
            make_action(
                9,
                TAG_FADE,
                0,
                vec![
                    param(b"acer", TYPE_ACTIONS, vec![2]),
                    param(b"deer", TYPE_ACTIONS, vec![3]),
                ],
            ),
        ]);
        let mut rng = M3Rng::with_recording(0x1234_5678, true);

        assert_eq!(rt.execute_acli(0, 10, &mut rng), 2);
        let active_count = (1..=3)
            .filter(|&i| (rt.actions[i].record.flags & FLAG_ACTIVE) != 0)
            .count();
        assert_eq!(active_count, 1);
        assert!(rng.log.iter().any(|d| d.site == SITE_ACLI_RAND));

        assert_eq!(rt.execute_acli(4, 10, &mut rng), 2);
        assert_eq!(rt.actions[5].record.flags & FLAG_ACTIVE, 0);
        assert_ne!(rt.actions[6].record.flags & FLAG_ACTIVE, 0);

        assert_eq!(rt.execute_acli(7, 10, &mut rng), 2);
        assert_eq!(rt.actions[6].record.flags & FLAG_ACTIVE, 0);
        assert!(rng.log.iter().any(|d| d.site == SITE_ACLI_DECH));

        rt.actions[1].record.flags &= !FLAG_ACTIVE;
        rt.actions[2].record.flags |= FLAG_ACTIVE;
        rt.set_action_error(8, 10, &mut rng);
        assert_ne!(rt.actions[1].record.flags & FLAG_ACTIVE, 0);
        assert_eq!(rt.actions[2].record.flags & FLAG_ACTIVE, 0);
    }

    #[test]
    fn endg_noce_sets_no_celebrate_on_winning_team() {
        let mut rt = make_runtime(vec![make_action(
            1,
            TAG_ENDG,
            0,
            vec![param(b"ligh", 0, vec![]), param(b"noce", 0, vec![])],
        )]);
        let mut monsters = vec![make_monster(10, 0, 0), make_monster(11, 1, 1)];
        assert_eq!(rt.execute_endg(0, 100, &mut monsters), 2);
        assert_ne!(monsters[0].flags & MONS_FLAG_NO_CELEBRATE, 0);
        assert_eq!(monsters[1].flags & MONS_FLAG_NO_CELEBRATE, 0);
    }

    #[test]
    fn cyclic_map_actions_link_and_mung_are_bounded() {
        let geac = u32::from_be_bytes(*b"geac");
        let a1 = make_action(
            1,
            geac,
            0,
            vec![
                param(b"acoa", TYPE_ACTIONS, vec![2]),
                param(b"deod", TYPE_ACTIONS, vec![2]),
            ],
        );
        let a2 = make_action(
            2,
            geac,
            0,
            vec![
                param(b"acoa", TYPE_ACTIONS, vec![1]),
                param(b"deod", TYPE_ACTIONS, vec![1]),
            ],
        );
        let mut rt = make_runtime(vec![a1, a2]);
        let mut rng = M3Rng::new(1);
        rt.activate_action(0, 0, &mut rng);
        assert_ne!(rt.actions[0].record.flags & FLAG_ACTIVE, 0);
        rt.deactivate_action(0, 0, &mut rng);
        assert_eq!(rt.actions[0].record.flags & FLAG_ACTIVE, 0);

        let big_vals: Vec<i32> = (0..5000).collect();
        let l1 = make_action(
            10,
            geac,
            0,
            vec![
                param(b"subj", TYPE_MONSTERS, big_vals.clone()),
                param(b"link", TYPE_ACTIONS, vec![11, 11, 11, 11]),
            ],
        );
        let l2 = make_action(
            11,
            geac,
            0,
            vec![
                param(b"subj", TYPE_MONSTERS, big_vals),
                param(b"link", TYPE_ACTIONS, vec![10, 10, 10, 10]),
            ],
        );
        let rt_link = make_runtime(vec![l1, l2]);
        let mut out = Vec::new();
        rt_link.collect_param_values(0, b"subj", 0, &mut out);
        assert!(out.len() <= 16_384);

        let mut rt_buf = make_runtime(vec![make_action(20, geac, 0, Vec::new())]);
        let prev_size = rt_buf.actions[0].param_size;
        rt_buf.actions[0]
            .record
            .parameters
            .push(param(b"subj", TYPE_MONSTERS, vec![1; 40_000]));
        rt_buf.sync_param_buf(0);
        assert_eq!(rt_buf.actions[0].param_size, prev_size);
    }

    #[test]
    fn obmo_parses_mode_time_drco_line_save_restore_and_shake() {
        use crate::snapshot::{M3CameraMove, M3CameraShake, M3CameraTarget};

        let mut rt = make_runtime(vec![
            make_action(
                1,
                TAG_OBMO,
                0,
                vec![
                    param(b"mode", 5, vec![1]),
                    param(b"dest", 13, vec![10_240, 20_480]),
                    param(b"faci", 4, vec![0x4000]),
                    param(b"zoom", 8, vec![0x1_0000]),
                    param(b"line", 6, vec![64]),
                    param(b"angu", 5, vec![8]),
                    param(b"zint", 8, vec![0x200]),
                    param(b"time", 8, vec![2 << 16]),
                    param(b"tfcm", 8, vec![3 << 16]),
                    param(b"drco", 0, vec![1]),
                    param(b"save", 0, vec![1]),
                ],
            ),
            make_action(
                2,
                TAG_OBMO,
                0,
                vec![param(b"mode", 5, vec![1]), param(b"rest", 0, vec![1])],
            ),
            make_action(
                3,
                TAG_OBMO,
                0,
                vec![
                    param(b"mode", 5, vec![0]),
                    param(b"shak", 0, vec![1]),
                    param(b"dura", 8, vec![4 << 16]),
                    param(b"inte", 6, vec![192]),
                ],
            ),
            make_action(
                4,
                TAG_OBMO,
                0,
                vec![param(b"mode", 5, vec![-1]), param(b"shak", 0, vec![1])],
            ),
            make_action(5, TAG_OBMO, 0, vec![param(b"mode", 5, vec![2])]),
        ]);

        assert_eq!(rt.execute_obmo(0, 10), 2);
        assert_eq!(rt.execute_obmo(1, 10), 2);
        assert_eq!(rt.execute_obmo(2, 20), 2);
        assert_eq!(rt.execute_obmo(3, 30), 2);
        assert_eq!(rt.execute_obmo(4, 40), 2);

        assert_eq!(rt.camera_actions.len(), 5);
        assert_eq!(rt.camera_actions[0].seq, 0);
        assert_eq!(rt.camera_actions[0].tick, 10);
        assert_eq!(rt.camera_actions[0].control_flags, 2);
        assert_eq!(rt.camera_actions[0].keep_control, Some(true));
        assert_eq!(
            rt.camera_actions[0].movement,
            Some(M3CameraMove {
                target: M3CameraTarget::Point {
                    dest: Some([10_240, 20_480]),
                    facing: Some(0x4000),
                    zoom: Some(0x1_0000),
                },
                save_current: true,
                linear_speed: Some(64),
                angular_speed: Some(8),
                zoom_speed: Some(0x200),
                max_time_fixed: Some(2 << 16),
                move_time_fixed: Some(3 << 16),
            })
        );
        assert_eq!(rt.camera_actions[0].shake, None);

        assert_eq!(rt.camera_actions[1].seq, 1);
        assert_eq!(rt.camera_actions[1].control_flags, 2);
        assert_eq!(rt.camera_actions[1].keep_control, Some(false));
        assert_eq!(
            rt.camera_actions[1].movement.map(|m| m.target),
            Some(M3CameraTarget::RestoreSaved)
        );

        assert_eq!(rt.camera_actions[2].seq, 2);
        assert_eq!(rt.camera_actions[2].control_flags, 1);
        assert_eq!(rt.camera_actions[2].movement, None);
        assert_eq!(
            rt.camera_actions[2].shake,
            Some(M3CameraShake {
                intensity: 192,
                duration_ticks: 120,
            })
        );

        assert_eq!(rt.camera_actions[3].seq, 3);
        assert_eq!(rt.camera_actions[3].control_flags, 0);
        assert_eq!(
            rt.camera_actions[3].shake,
            Some(M3CameraShake {
                intensity: -1,
                duration_ticks: -1,
            })
        );

        assert_eq!(rt.camera_actions[4].seq, 4);
        assert_eq!(rt.camera_actions[4].control_flags, 4);
    }
}
