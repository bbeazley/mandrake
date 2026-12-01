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
use crate::snapshot::{M3CameraHint, M3FadeState, M3GameOutcome, M3NarrationEvent, M3SoundEvent};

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
    pub narration_events: Vec<M3NarrationEvent>,
    pub active_subtitle: Option<String>,
    pub active_fade: Option<M3FadeState>,
    pub last_camera_hint: Option<M3CameraHint>,
    tuni_most_subjects: HashMap<usize, i16>,
    tuni_initial_count: HashMap<usize, i16>,
    tuni_vitality_at_start: HashMap<usize, i32>,
    scenery_by_marker_id: HashMap<i16, usize>,
    spawned_monster_markers: HashSet<i16>,
    sniffer: Option<SnifferState>,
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
            narration_events: Vec::new(),
            active_subtitle: None,
            active_fade: None,
            last_camera_hint: None,
            tuni_most_subjects: HashMap::new(),
            tuni_initial_count: HashMap::new(),
            tuni_vitality_at_start: HashMap::new(),
            scenery_by_marker_id,
            spawned_monster_markers,
            sniffer: None,
            trigger_stack: Vec::new(),
            pending_attacks: Vec::new(),
            datum_ids: crate::setup::DatumIds::default(),
        }
    }

    fn find_by_id(&self, id: u16) -> Option<usize> {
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
                if self.param_flag(idx, b"mult") {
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
    use crate::monsters::{ACTION_STANDING, MONS_FLAG_STOP};
    use crate::physics::OBJ_FLAG_INACTIVE;
    use crate::snapshot::M3GameOutcomeKind;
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
            narration_events: Vec::new(),
            active_subtitle: None,
            active_fade: None,
            last_camera_hint: None,
            tuni_most_subjects: HashMap::new(),
            tuni_initial_count: HashMap::new(),
            tuni_vitality_at_start: HashMap::new(),
            scenery_by_marker_id: HashMap::new(),
            spawned_monster_markers: HashSet::new(),
            sniffer: None,
            trigger_stack: Vec::new(),
            pending_attacks: Vec::new(),
            datum_ids: crate::setup::DatumIds::default(),
        }
    }

    fn make_obj(x: i32, y: i32, vitality: i16, max_vitality: i16) -> M3Object {
        M3Object {
            object_tag: None,
            skmd_tag: None,
            is_skeletal: false,
            x,
            y,
            z: 0,
            vx: 0,
            vy: 0,
            vz: 0,
            height_above_mesh: 0,
            facing: 0,
            pitch: 0,
            roll: 0,
            scale: 0x100,
            radius: 0x100,
            vitality,
            max_vitality,
            col_radius: 0x100,
            min_z: 0,
            max_z: 0x100,
            hover_height: 0,
            fade_counter: -1,
            owner_object: None,
            attached_object: None,
            identifier: 0,
            owner_type: 2,
            owner_index: Some(0),
            dormant_proj_tag: None,
            active_proj_tag: None,
            scenery_tag: None,
            scenery_impassable: false,
            animating_scenery: false,
            sway: false,
            skmd_part: 0,
            attached_skmd_parts: crate::setup::AttachedSkmdParts::new(),
            attached_skmds: Vec::new(),
            txst_perm: 0,
            flags: 0,
            activation_flags: 0,
            current_state: -1,
            current_anim: None,
            current_frame: -1,
            prev_anim: None,
            prev_frame: -1,
            anim_speed: 0x10000,
            anim_accum: 0,
            blend_weight: 0.0,
            blend_duration: 0.1,
            anim_just_changed: false,
            anim_finished: false,
            anim_origin: [x, y, 0],
            anim_prev_facing: 0,
            cell_order: 0,
            generation: 1,
            artifact_charges: -1,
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
    fn geom_ctrl_tuni_move_and_atta_wayp() {
        let dir = crate::m3_dir();
        if !dir.join("tags/small.tag").is_file() {
            return;
        }
        let data = M3Data::load_solo(
            &mandrake_tag::m3::open_m3_tags(&dir).expect("open tags"),
            FourCC(*b"01yu"),
            2,
            1,
        )
        .expect("load 01yu");
        let mut objects = vec![make_obj(500, 500, 100, 100), make_obj(5000, 5000, 100, 100)];
        let mut monsters = vec![make_monster(10, 0, 0), make_monster(20, 1, 1)];
        let mut projectiles = Vec::new();
        let mut rng = M3Rng::with_recording(0x9999, true);

        let mut rt = make_runtime(vec![
            make_action(
                1,
                TAG_GEOM,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10, 20]),
                    param(
                        b"poly",
                        TYPE_POINT,
                        vec![0, 0, 0, 1000, 1000, 1000, 1000, 0],
                    ),
                    param(b"clpo", 0, vec![]),
                    param(b"resu", TYPE_ACTIONS, vec![2]),
                    param(b"insi", TYPE_TAG_NAME, vec![i32::from_be_bytes(*b"subj")]),
                    param(b"outs", TYPE_TAG_NAME, vec![i32::from_be_bytes(*b"obje")]),
                    param(b"inlo", TYPE_TAG_NAME, vec![i32::from_be_bytes(*b"wayp")]),
                ],
            ),
            make_action(2, TAG_FADE, 0, vec![]),
            make_action(
                3,
                TAG_CTRL,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10]),
                    param(b"user", 0, vec![1]),
                    param(b"dnat", 0, vec![1]),
                    param(b"cnba", 0, vec![1]),
                    param(b"igno", 0, vec![1]),
                    param(b"ammo", TYPE_INTEGER, vec![12]),
                    param(b"expe", TYPE_INTEGER, vec![4]),
                    param(b"majk", 0, vec![1]),
                    param(b"head", TYPE_FIXED, vec![-(20 << 8)]),
                ],
            ),
            make_action(
                4,
                TAG_TUNI,
                FLAG_FIRST_TRIGGER,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10]),
                    param(b"devi", TYPE_FIXED, vec![0x1000]),
                    param(b"ammo", TYPE_INTEGER, vec![10]),
                ],
            ),
            make_action(
                7,
                TAG_TUNI,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10]),
                    param(b"user", 0, vec![]),
                ],
            ),
            make_action(
                5,
                TAG_ATTA,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![20]),
                    param(b"wayp", TYPE_POINT, vec![1200, 1400, 1600, 1800]),
                    param(b"spec", 0, vec![]),
                ],
            ),
            make_action(
                6,
                TAG_MOVE,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![20]),
                    param(b"wayp", TYPE_POINT, vec![100, 100, 4900, 4900]),
                    param(b"clos", 0, vec![]),
                    param(b"obfa", TYPE_MONSTERS, vec![10]),
                    param(b"cycl", 0, vec![]),
                ],
            ),
        ]);

        assert_eq!(
            rt.execute_geom(0, &data, &mut rng, &objects, &monsters, &projectiles),
            2
        );
        let mut insi_subj = Vec::new();
        rt.collect_param_values_typed(1, b"subj", TYPE_MONSTERS, 0, &mut insi_subj);
        assert_eq!(insi_subj, vec![10]);
        let mut outs_obje = Vec::new();
        rt.collect_param_values_typed(1, b"obje", TYPE_MONSTERS, 0, &mut outs_obje);
        assert_eq!(outs_obje, vec![20]);
        let mut inlo_wayp = Vec::new();
        rt.collect_param_values_typed(1, b"wayp", TYPE_POINT, 0, &mut inlo_wayp);
        assert_eq!(inlo_wayp, vec![500, 500]);

        let mut counters = HashMap::new();
        assert_eq!(
            rt.execute_ctrl(
                2,
                &data,
                &mut rng,
                &mut objects,
                &mut monsters,
                &mut projectiles,
                &mut counters,
                &mut [],
            ),
            3
        );
        assert_ne!(monsters[0].flags & MONS_FLAG_USER_CONTROLLED, 0);
        assert_ne!(monsters[0].flags & MONS_FLAG_UNCONTROLLABLE, 0);
        assert!(!monsters[0].controllable);
        assert_eq!(monsters[0].flags2 & 0x1c, 0x1c);
        assert_eq!(monsters[0].ammo_remaining, 12);
        assert_eq!(monsters[0].experience, 4);
        assert_eq!(objects[0].vitality, 80);

        assert_eq!(rt.execute_tuni(3, &data, &mut rng, &objects, &monsters), 0);
        rt.actions[3].record.flags &= !FLAG_FIRST_TRIGGER;
        objects[0].vitality = 50;
        assert_eq!(rt.execute_tuni(3, &data, &mut rng, &objects, &monsters), 0);
        objects[0].vitality = 95;
        assert_eq!(rt.execute_tuni(3, &data, &mut rng, &objects, &monsters), 2);
        assert_eq!(rt.execute_tuni(4, &data, &mut rng, &objects, &monsters), 2);

        assert_eq!(
            rt.execute_attack_or_melee(5, &data, &mut rng, &mut objects, &mut monsters),
            2
        );
        assert!(monsters[1].attack_target_pos.is_some());
        assert!(monsters[1].special_requested);
        assert!(rng.log.iter().any(|d| d.site == SITE_ATTA_WAYP));

        assert_eq!(rt.execute_move(6, &data, &mut objects, &mut monsters), 0);
        assert_eq!(monsters[1].waypoints, vec![[4900, 4900]]);
    }

    #[test]
    fn batch2_mece_moma_skan_swsc_spwn_and_suic() {
        let dir = crate::m3_dir();
        if !dir.join("tags/small.tag").is_file() {
            return;
        }
        let mut data = M3Data::load_solo(
            &mandrake_tag::m3::open_m3_tags(&dir).expect("open tags"),
            FourCC(*b"01yu"),
            2,
            1,
        )
        .expect("load 01yu");
        let mut rng = M3Rng::with_recording(0x5678, true);
        let mut mons_counters = HashMap::new();
        let mut projectiles = Vec::new();

        let cell_idx = 2 * usize::from(data.mesh.mesh.cell_width) + 2;
        let orig_phys = data.mesh.mesh.cells[cell_idx].physical_height;
        let mut rt = make_runtime(vec![
            make_action(
                1,
                TAG_MECE,
                0,
                vec![
                    param(b"pnts", TYPE_POINT, vec![(2 << 9) + 100, (2 << 9) + 100]),
                    param(b"kill", 0, vec![1]),
                    param(b"teco", TYPE_INTEGER, vec![5]),
                    param(b"phhe", TYPE_DISTANCE, vec![0x100]),
                    param(b"mehe", TYPE_DISTANCE, vec![0x40]),
                ],
            ),
            make_action(
                2,
                TAG_MOMA,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10]),
                    param(b"dest", TYPE_POINT, vec![3000, 4000]),
                ],
            ),
            make_action(
                3,
                TAG_MOMA,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10]),
                    param(b"targ", TYPE_MONSTERS, vec![20]),
                ],
            ),
            make_action(
                4,
                TAG_SUIC,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10]),
                    param(b"dumb", 0, vec![]),
                    param(b"deth", TYPE_INTEGER, vec![1]),
                    param(b"casu", TYPE_ACTIONS, vec![5]),
                ],
            ),
            make_action(5, TAG_FADE, 0, vec![]),
        ]);

        assert_eq!(rt.execute_mece(0, &mut data, &mut [], &mut []), 2);
        let cell = &data.mesh.mesh.cells[cell_idx];
        assert_ne!(cell.flags & 0x4000, 0);
        assert_eq!(cell.flags & 0x00ff, 0x55);
        assert_eq!(cell.physical_height, orig_phys.wrapping_add(0x100));

        let mut objects = vec![make_obj(500, 500, 100, 100), make_obj(600, 600, 80, 100)];
        let mut monsters = vec![make_monster(10, 0, 0), make_monster(20, 1, 1)];
        monsters[1].experience = 7;

        let groups = build_spatial_groups(&data, &objects, &monsters);
        assert_eq!(
            rt.execute_moma(1, &mut data, &mut objects, &mut monsters, &groups),
            2
        );
        assert_eq!((objects[0].x, objects[0].y), (3000, 4000));

        let groups = build_spatial_groups(&data, &objects, &monsters);
        assert_eq!(
            rt.execute_moma(2, &mut data, &mut objects, &mut monsters, &groups),
            2
        );
        assert_eq!((objects[0].x, objects[0].y), (600, 600));
        assert_eq!(monsters[0].experience, 7);
        assert_eq!(monsters[1].experience, 0);

        let groups = build_spatial_groups(&data, &objects, &monsters);
        assert_eq!(
            rt.execute_suic(
                3,
                8,
                &data,
                &mut rng,
                &mut objects,
                &mut monsters,
                &mut projectiles,
                &mut mons_counters,
                &groups,
            ),
            0
        );
        assert_ne!(monsters[0].flags & (MONS_FLAG_STOP | 0x0080_0000), 0);
        assert!(monsters[0].special_requested);

        monsters[0].alive = false;
        let groups = build_spatial_groups(&data, &objects, &monsters);
        assert_eq!(
            rt.execute_suic(
                3,
                16,
                &data,
                &mut rng,
                &mut objects,
                &mut monsters,
                &mut projectiles,
                &mut mons_counters,
                &groups,
            ),
            4
        );
        assert_ne!(rt.actions[4].record.flags & FLAG_ACTIVE, 0);

        if let Some((&scen_tag, _)) = data.scenery_defs.iter().next() {
            let mut scen_objs = vec![make_obj(1000, 1000, 10, 10)];
            scen_objs[0].owner_type = 1;
            scen_objs[0].cell_order = 42;
            let mut swsc_rt = make_runtime(vec![make_action(
                10,
                TAG_SWSC,
                0,
                vec![
                    param(
                        b"scen",
                        TYPE_SCENERY_TAG,
                        vec![i32::from_be_bytes(scen_tag.0)],
                    ),
                    param(b"sobj", TYPE_SCENERY_OBJECT, vec![77]),
                ],
            )]);
            swsc_rt.scenery_by_marker_id.insert(77, 0);
            assert_eq!(
                swsc_rt.execute_swsc(0, &mut data, &mut rng, &mut scen_objs),
                2
            );
            assert_eq!(scen_objs[0].cell_order, 42);
            assert_eq!(scen_objs[0].generation, 2);
        }

        if let Some((&skmd_tag, skmd)) = data.skmd_defs.iter().find(|(_, s)| {
            s.skan_tag
                .and_then(|k| data.skan_defs.get(&k))
                .is_some_and(|a| !a.states.is_empty())
        }) {
            let skan_id = skmd.skan_tag.unwrap();
            let state_name = data.skan_defs[&skan_id].states[0].name.clone();
            let mut name_vals: Vec<i32> = state_name.bytes().map(i32::from).collect();
            name_vals.push(0);
            let mut sk_objs = vec![make_obj(100, 100, 10, 10)];
            sk_objs[0].is_skeletal = true;
            sk_objs[0].skmd_tag = Some(skmd_tag);
            sk_objs[0].owner_type = 1;
            let mut sk_rt = make_runtime(vec![
                make_action(
                    20,
                    TAG_SKAN,
                    0,
                    vec![
                        param(b"sobj", TYPE_SCENERY_OBJECT, vec![55]),
                        param(b"play", TYPE_STRING, name_vals.clone()),
                        param(b"rate", TYPE_FIXED, vec![0x8000]),
                    ],
                ),
                make_action(
                    21,
                    TAG_SKAN,
                    0,
                    vec![
                        param(b"sobj", TYPE_SCENERY_OBJECT, vec![55]),
                        param(b"tply", 0, vec![]),
                        param(b"stop", 0, vec![]),
                    ],
                ),
            ]);
            sk_rt.scenery_by_marker_id.insert(55, 0);
            assert_eq!(sk_rt.execute_skan(0, &data, &mut rng, &mut sk_objs, &[]), 2);
            assert_eq!(sk_objs[0].anim_speed, 0x8000);
            assert_eq!(sk_rt.execute_skan(1, &data, &mut rng, &mut sk_objs, &[]), 2);
            assert_eq!(sk_objs[0].current_state, -1);
        }

        if let Some(unit_marker) = data.mesh.mesh.markers.iter().find(|m| m.marker_type == 3) {
            let mid = unit_marker.marker_id;
            let mut spwn_objs = Vec::new();
            let mut spwn_mons = Vec::new();
            let mut spwn_rt = make_runtime(vec![
                make_action(
                    30,
                    TAG_SPWN,
                    0,
                    vec![
                        param(b"subj", TYPE_MONSTERS, vec![i32::from(mid)]),
                        param(b"resu", TYPE_ACTIONS, vec![31]),
                        param(b"maxs", TYPE_INTEGER, vec![1]),
                    ],
                ),
                make_action(31, TAG_FADE, 0, vec![]),
            ]);
            assert_eq!(
                spwn_rt.execute_spwn(
                    0,
                    &data,
                    &mut rng,
                    &mut spwn_objs,
                    &mut spwn_mons,
                    &mut projectiles,
                    &mut mons_counters,
                ),
                2
            );
            assert_eq!(spwn_mons.len(), 1);
            assert_eq!(spwn_mons[0].identifier, mid);
            let mut resu_vals = Vec::new();
            spwn_rt.collect_param_values_typed(1, b"subj", TYPE_MONSTERS, 0, &mut resu_vals);
            assert_eq!(resu_vals, vec![i32::from(mid)]);
        }
    }

    #[test]
    fn batch3_remaining_map_actions() {
        let dir = crate::m3_dir();
        if !dir.join("tags/small.tag").is_file() {
            return;
        }
        let mut data = M3Data::load_solo(
            &mandrake_tag::m3::open_m3_tags(&dir).expect("open tags"),
            FourCC(*b"01yu"),
            2,
            1,
        )
        .expect("load 01yu");
        let valid_mons_tag = if data.monster_defs.contains_key(&FourCC(*b"bers")) {
            FourCC(*b"bers")
        } else {
            *data
                .monster_defs
                .iter()
                .find(|(_, d)| d.ambient_life_tag.is_none())
                .map(|(k, _)| k)
                .expect("combat monster def")
        };
        let mut rng = M3Rng::with_recording(0x4242_1337, true);
        let mut projectiles = Vec::new();
        let mut particle_clock = None;
        let mut mons_counters = HashMap::new();

        let mut objects = vec![
            make_obj(1000, 1000, 100, 100),
            make_obj(1200, 1000, 100, 100),
            make_obj(1050, 1000, 100, 100),
            make_obj(5000, 5000, 100, 100),
        ];
        objects[2].owner_type = 1;
        objects[3].owner_type = 4;
        objects[3].dormant_proj_tag = Some(FourCC(*b"dw02"));
        objects[3].flags |= OBJ_FLAG_INACTIVE;

        let mut monsters = vec![make_monster(10, 0, 0), make_monster(20, 1, 1)];
        monsters[0].monster_tag = valid_mons_tag;
        monsters[1].monster_tag = valid_mons_tag;

        let mut rt = make_runtime(vec![
            make_action(
                1,
                TAG_WAND,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10]),
                    param(b"cent", TYPE_POINT, vec![2000, 2000]),
                    param(b"radi", TYPE_DISTANCE, vec![0x800]),
                ],
            ),
            make_action(
                2,
                TAG_LOOK,
                0,
                vec![param(b"subj", TYPE_MONSTERS, vec![10])],
            ),
            make_action(
                3,
                TAG_MUNG,
                0,
                vec![
                    param(b"prep", TYPE_ACTIONS, vec![4]),
                    param(b"wayp", TYPE_POINT, vec![3333, 4444]),
                    param(b"aact", TYPE_ACTIONS, vec![4]),
                ],
            ),
            make_action(4, TAG_FADE, 0, vec![param(b"wayp", TYPE_POINT, vec![1, 2])]),
            make_action(
                5,
                TAG_OBAC,
                0,
                vec![
                    param(b"sobj", TYPE_SCENERY_OBJECT, vec![99]),
                    param(b"teac", 0, vec![]),
                ],
            ),
            make_action(
                6,
                TAG_OBAC,
                0,
                vec![
                    param(b"sobj", TYPE_SCENERY_OBJECT, vec![99]),
                    param(b"acac", 0, vec![]),
                ],
            ),
            make_action(
                7,
                TAG_OBCO,
                0,
                vec![
                    param(b"type", TYPE_TAG_NAME, vec![i32::from_be_bytes(*b"dw02")]),
                    param(b"real", 0, vec![]),
                ],
            ),
            make_action(
                8,
                TAG_SNIF,
                0,
                vec![
                    param(b"case", TYPE_INTEGER, vec![105]),
                    param(b"nclr", 0, vec![]),
                ],
            ),
            make_action(
                9,
                TAG_LOCK,
                0,
                vec![
                    param(b"keys", TYPE_ACTIONS, vec![6]),
                    param(b"acti", TYPE_ACTIONS, vec![10]),
                    param(b"deac", TYPE_ACTIONS, vec![11]),
                    param(b"___1", TYPE_ACTIONS, vec![12]),
                ],
            ),
            make_action(10, TAG_FADE, 0, vec![]),
            make_action(11, TAG_FADE, 0, vec![]),
            make_action(12, TAG_FADE, 0, vec![]),
            make_action(
                13,
                TAG_GUAR,
                0,
                vec![
                    param(b"owgr", TYPE_ACTIONS, vec![1]),
                    param(b"poin", TYPE_POINT, vec![1000, 1000]),
                    param(b"radi", TYPE_DISTANCE, vec![0x400, 0x1000]),
                    param(b"acti", TYPE_ACTIONS, vec![14, 15]),
                ],
            ),
            make_action(14, TAG_FADE, 0, vec![]),
            make_action(15, TAG_FADE, 0, vec![]),
            make_action(
                16,
                TAG_FOLL,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10]),
                    param(b"obje", TYPE_MONSTERS, vec![20]),
                    param(b"fora", TYPE_DISTANCE, vec![0x200]),
                ],
            ),
            make_action(
                17,
                TAG_ASSA,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10]),
                    param(b"radi", TYPE_DISTANCE, vec![0x3200]),
                    param(b"fedu", TYPE_INTEGER, vec![20]),
                ],
            ),
            make_action(
                18,
                TAG_GIRL,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10]),
                    param(b"radi", TYPE_DISTANCE, vec![0x5000]),
                    param(b"wayp", TYPE_POINT, vec![4000, 4000]),
                ],
            ),
        ]);
        rt.scenery_by_marker_id.insert(99, 2);

        assert_eq!(rt.execute_wand(0, &mut rng, &mut objects, &mut monsters), 2);
        assert_eq!(monsters[0].waypoints.len(), 1);

        let groups = build_spatial_groups(&data, &objects, &monsters);
        assert_eq!(rt.execute_look(1, &objects, &monsters, &groups), 2);

        assert_eq!(rt.execute_mung(2, 10, &mut rng), 0);
        let mut wayp = Vec::new();
        rt.collect_param_values_typed(3, b"wayp", TYPE_POINT, 0, &mut wayp);
        assert_eq!(wayp, vec![3333, 4444]);
        assert_ne!(rt.actions[3].record.flags & FLAG_ACTIVE, 0);

        assert_eq!(rt.execute_obac(4, &mut objects, &monsters), 0);
        assert_eq!(rt.execute_obac(5, &mut objects, &monsters), 2);
        assert_eq!(rt.execute_obac(4, &mut objects, &monsters), 2);

        assert_eq!(rt.execute_obco(6, &mut rng, &mut objects), 2);
        assert_eq!(objects[3].flags & OBJ_FLAG_INACTIVE, 0);

        assert_eq!(rt.execute_snif(7, 50), 0);
        assert_eq!(rt.sniffer.map(|s| (s.case, s.flags)), Some((105, 8)));

        let mut explosions = Vec::new();
        let mut team_stats = HashMap::new();
        let mut mesh_effects = Vec::new();
        let mut fire = crate::fire::FireState::new(&data, &mut rng);
        let groups = build_spatial_groups(&data, &objects, &monsters);
        assert_eq!(
            rt.execute_lock(
                8,
                60,
                &mut data,
                &mut rng,
                &mut objects,
                &mut monsters,
                &mut projectiles,
                &mut explosions,
                &mut team_stats,
                &mut mesh_effects,
                &mut fire,
                &mut particle_clock,
                &mut mons_counters,
                &mut [],
                &groups,
            ),
            0
        );
        assert!(matches!(
            &rt.actions[8].extra,
            ActionExtra::Lock(Some(l)) if l.last_count == 1
        ));

        let groups = build_spatial_groups(&data, &objects, &monsters);
        assert_eq!(
            rt.execute_guar(
                12,
                70,
                &mut data,
                &mut rng,
                &mut objects,
                &mut monsters,
                &mut projectiles,
                &mut explosions,
                &mut team_stats,
                &mut mesh_effects,
                &mut fire,
                &mut particle_clock,
                &mut mons_counters,
                &mut [],
                &groups,
            ),
            0
        );
        assert!(!rt.pending_attacks.is_empty());
        rt.pending_attacks.clear();

        let groups = build_spatial_groups(&data, &objects, &monsters);
        assert_eq!(
            rt.execute_foll(
                15,
                80,
                &data,
                &mut rng,
                &mut objects,
                &mut monsters,
                &groups
            ),
            0
        );
        assert!(matches!(rt.actions[15].extra, ActionExtra::Follow(Some(_))));

        let groups = build_spatial_groups(&data, &objects, &monsters);
        assert_eq!(
            rt.execute_assa(16, &mut rng, &mut objects, &mut monsters, &groups),
            0
        );
        assert_eq!(monsters[0].target, Some(1));

        let groups = build_spatial_groups(&data, &objects, &monsters);
        assert_eq!(
            rt.execute_girl(
                17,
                90,
                &data,
                &mut rng,
                &mut objects,
                &mut monsters,
                &groups
            ),
            0
        );
        assert!(matches!(rt.actions[17].extra, ActionExtra::Harass(Some(_))));
    }

    #[test]
    fn p0_map_action_parity_fixes() {
        let dir = crate::m3_dir();
        if !dir.join("tags/small.tag").is_file() {
            return;
        }
        let data = M3Data::load_solo(
            &mandrake_tag::m3::open_m3_tags(&dir).expect("open tags"),
            FourCC(*b"01yu"),
            2,
            0x1234_5678,
        )
        .expect("load 01yu");
        let mut rng = M3Rng::with_recording(0x1234_5678, true);
        let mut objects = vec![
            make_obj(1000, 1000, 100, 100),
            make_obj(1100, 1000, 100, 100),
            make_obj(1050, 1000, 100, 100),
        ];
        objects[2].owner_type = 3;
        let mut monsters = vec![make_monster(10, 0, 0), make_monster(11, 1, 1)];
        monsters[0].flags |= 0x8;
        monsters[0].carried_object = Some(2);
        let mut projectiles = Vec::new();
        let mut mons_counters = HashMap::new();

        let mut rt = make_runtime(vec![
            make_action(1, TAG_FADE, FLAG_SUCCEEDED, vec![param(b"dore", 0, vec![])]),
            make_action(2, TAG_FADE, 0, vec![]),
            make_action(
                3,
                TAG_ACLI,
                0,
                vec![
                    param(b"acti", TYPE_ACTIONS, vec![4]),
                    param(b"acch", TYPE_FIXED, vec![0xff00]),
                ],
            ),
            make_action(4, TAG_FADE, 0, vec![]),
            make_action(
                5,
                TAG_TUNI,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10]),
                    param(b"___>", TYPE_INTEGER, vec![5]),
                    param(b"user", 0, vec![]),
                    param(b"clos", TYPE_DISTANCE, vec![0, 500]),
                ],
            ),
            make_action(
                6,
                TAG_ATTA,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10]),
                    param(b"link", TYPE_ACTIONS, vec![1]),
                    param(b"wayp", TYPE_POINT, vec![2000, 2000]),
                ],
            ),
            make_action(
                7,
                TAG_CTRL,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10]),
                    param(b"remo", 0, vec![]),
                ],
            ),
            make_action(
                8,
                TAG_CTRL,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10]),
                    param(b"dele", 0, vec![]),
                ],
            ),
        ]);

        assert!(rt.test_actions_succeeded(&[1, 2], true));
        assert!(!rt.test_actions_succeeded(&[1, 2], false));
        assert!(rt.test_actions_succeeded(&[1, 999], false));

        assert!(rt.param_flag(4, b"user"));
        assert!(rt.param_flag(5, b"dore"));

        assert_eq!(rt.execute_acli(2, 10, &mut rng), 2);
        assert_ne!(rt.actions[3].record.flags & FLAG_ACTIVE, 0);

        let draws_before = rng.log.len();
        let _ = rt.execute_tuni(4, &data, &mut rng, &objects, &monsters);
        assert_eq!(rng.log.len(), draws_before + 1);

        assert_eq!(
            rt.execute_attack_or_melee(5, &data, &mut rng, &mut objects, &mut monsters),
            2
        );
        assert!(monsters[0].attack_target_pos.is_none());

        assert_eq!(
            rt.execute_ctrl(
                6,
                &data,
                &mut rng,
                &mut objects,
                &mut monsters,
                &mut projectiles,
                &mut mons_counters,
                &mut [],
            ),
            3
        );
        assert!(monsters[0].carried_object.is_none());
        assert_eq!(objects[2].owner_type, 0);
        assert_ne!(objects[2].flags & OBJ_FLAG_INACTIVE, 0);

        assert_eq!(
            rt.execute_ctrl(
                7,
                &data,
                &mut rng,
                &mut objects,
                &mut monsters,
                &mut projectiles,
                &mut mons_counters,
                &mut [],
            ),
            3
        );
        assert_eq!(monsters[0].identifier, 0);
        assert_eq!(objects[0].owner_type, 0);
        assert_ne!(objects[0].flags & OBJ_FLAG_INACTIVE, 0);
    }

    #[test]
    fn p1_map_action_parity_fixes() {
        let tags = mandrake_tag::m3::open_m3_tags(&crate::data::m3_dir()).expect("open M3 tags");
        let data = M3Data::load_solo(&tags, FourCC(*b"01yu"), 2, 0).expect("load 01yu");
        let mut rng = M3Rng::new(0x1348_0001);
        let mut projectiles = Vec::new();
        let mut mons_counters = HashMap::new();

        let mut objects = vec![
            make_obj(500, 500, 100, 100),
            make_obj(600, 500, 100, 100),
            make_obj(5000, 5000, 100, 100),
        ];
        objects[0].flags |= 0x1_0000;
        let mut monsters = vec![
            make_monster(10, 0, 0),
            make_monster(20, 1, 1),
            make_monster(30, 2, 1),
        ];
        monsters[0].waypoints = vec![[1000, 1000]];
        monsters[0].waypoint_count = 1;
        monsters[1].flags2 |= 0x4;
        monsters[2].flags |= MONS_FLAG_INACTIVE;
        objects[2].flags |= OBJ_FLAG_INACTIVE;

        let mut rt = make_runtime(vec![
            make_action(
                1,
                TAG_TUNI,
                FLAG_FIRST_TRIGGER,
                vec![
                    param(b"team", TYPE_INTEGER, vec![0]),
                    param(b"sele", 0, vec![]),
                    param(b"fwan", TYPE_POINT, vec![1100, 1000]),
                    param(b"tec=", TYPE_INTEGER, vec![1]),
                    param(b"diff", TYPE_INTEGER, vec![2]),
                    param(b"igin", 0, vec![]),
                    param(b"clos", TYPE_DISTANCE, vec![300, 400]),
                ],
            ),
            make_action(
                2,
                TAG_TUNI,
                FLAG_FIRST_TRIGGER,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10, 20]),
                    param(b"chng", TYPE_INTEGER, vec![-1]),
                ],
            ),
            make_action(
                3,
                TAG_ATTA,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10]),
                    param(b"obje", TYPE_MONSTERS, vec![20, 30]),
                    param(
                        b"poly",
                        TYPE_POINT,
                        vec![0, 0, 0, 1000, 1000, 1000, 1000, 0],
                    ),
                    param(b"clpo", 0, vec![]),
                    param(b"repo", 0, vec![]),
                ],
            ),
            make_action(
                4,
                TAG_CTRL,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![30]),
                    param(b"moso", 0, vec![]),
                    param(b"lesu", TYPE_INTEGER, vec![3]),
                ],
            ),
            make_action(
                5,
                TAG_ENDG,
                0,
                vec![
                    param(b"ligh", 0, vec![]),
                    param(b"team", TYPE_INTEGER, vec![1]),
                    param(b"noce", 0, vec![]),
                ],
            ),
            make_action(
                6,
                TAG_TUNI,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10, 20]),
                    param(b"tec>", TYPE_INTEGER, vec![1]),
                    param(b"tec<", TYPE_INTEGER, vec![3]),
                ],
            ),
        ]);

        assert_eq!(rt.execute_tuni(0, &data, &mut rng, &objects, &monsters), 0);
        monsters[1].flags2 &= !0x4;
        assert_eq!(rt.execute_tuni(0, &data, &mut rng, &objects, &monsters), 2);
        objects[0].flags &= !0x1_0000;
        assert_eq!(rt.execute_tuni(0, &data, &mut rng, &objects, &monsters), 2);
        rt.actions[0]
            .record
            .parameters
            .retain(|p| &p.name.0 != b"clos");
        assert_eq!(rt.execute_tuni(0, &data, &mut rng, &objects, &monsters), 0);

        assert_eq!(rt.execute_tuni(1, &data, &mut rng, &objects, &monsters), 0);
        rt.actions[1].record.flags &= !FLAG_FIRST_TRIGGER;
        assert_eq!(rt.execute_tuni(1, &data, &mut rng, &objects, &monsters), 0);
        monsters[1].alive = false;
        assert_eq!(rt.execute_tuni(1, &data, &mut rng, &objects, &monsters), 2);
        monsters[1].alive = true;

        assert_eq!(rt.execute_tuni(5, &data, &mut rng, &objects, &monsters), 2);

        assert_eq!(
            rt.execute_ctrl(
                3,
                &data,
                &mut rng,
                &mut objects,
                &mut monsters,
                &mut projectiles,
                &mut mons_counters,
                &mut [],
            ),
            3
        );
        assert_eq!(monsters[2].flags & MONS_FLAG_INACTIVE, 0);
        assert_eq!(monsters[2].levels_survived, 3);

        assert_eq!(
            rt.execute_attack_or_melee(2, &data, &mut rng, &mut objects, &mut monsters),
            2
        );
        assert_eq!(monsters[0].target, Some(2));

        assert_eq!(rt.execute_endg(4, 100, &mut monsters), 2);
        assert_eq!(
            rt.game_outcome.as_ref().map(|o| o.kind),
            Some(M3GameOutcomeKind::Defeat)
        );
        assert_eq!(monsters[0].flags & MONS_FLAG_NO_CELEBRATE, 0);
        assert_ne!(monsters[1].flags & MONS_FLAG_NO_CELEBRATE, 0);
    }

    #[test]
    fn alive_resolution_plmo_and_waypoint_preservation() {
        let tags = mandrake_tag::m3::open_m3_tags(&crate::data::m3_dir()).expect("open M3 tags");
        let data = M3Data::load_solo(&tags, FourCC(*b"01yu"), 2, 0).expect("load 01yu");
        let mut rng = M3Rng::new(7);
        let mut objects = vec![
            make_obj(2000, 2000, 100, 100),
            make_obj(2200, 2000, 100, 100),
            make_obj(2400, 2000, 100, 100),
        ];
        let monster_tag = *data.monster_defs.keys().next().expect("01yu monster def");
        let mut monsters = vec![
            make_monster(10, 0, 0),
            make_monster(20, 1, 1),
            make_monster(30, 2, 0),
        ];
        for m in &mut monsters {
            m.monster_tag = monster_tag;
            m.flags |= MONS_FLAG_INACTIVE;
        }

        let tag_squa = u32::from_be_bytes(*b"squa");
        let mut rt = make_runtime(vec![
            make_action(
                1,
                TAG_GENE,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10]),
                    param(b"type", TYPE_INTEGER, vec![4]),
                ],
            ),
            make_action(
                2,
                TAG_MOVE,
                FLAG_FIRST_TRIGGER,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10]),
                    param(b"wayp", TYPE_POINT, vec![4000, 4000]),
                ],
            ),
            make_action(
                3,
                TAG_PLAT,
                0,
                vec![
                    param(b"cent", TYPE_POINT, vec![2000, 2000]),
                    param(b"faci", TYPE_INTEGER, vec![0x4000]),
                    param(b"#squ", TYPE_ACTIONS, vec![4, 5]),
                ],
            ),
            make_action(
                4,
                tag_squa,
                0,
                vec![
                    param(b"subj", TYPE_MONSTERS, vec![10]),
                    param(b"cent", TYPE_POINT, vec![2512, 2000]),
                    param(b"faci", TYPE_INTEGER, vec![0]),
                ],
            ),
            make_action(
                5,
                tag_squa,
                0,
                vec![param(b"subj", TYPE_MONSTERS, vec![999])],
            ),
            make_action(
                6,
                TAG_PLMO,
                0,
                vec![
                    param(b"plat", TYPE_ACTIONS, vec![3]),
                    param(b"wayp", TYPE_POINT, vec![6000, 6000]),
                ],
            ),
        ]);

        assert_eq!(
            rt.execute_gene(0, &data, &mut rng, &mut objects, &mut monsters),
            2
        );
        assert_eq!(monsters[0].guard_pos, Some([2000, 2000]));

        assert_eq!(rt.execute_move(1, &data, &mut objects, &mut monsters), 0);
        assert_eq!(monsters[0].waypoint_count, 1);
        assert_eq!(monsters[0].waypoints, vec![[4000, 4000]]);

        rt.trigger_stack = vec![2, 5];
        let groups = build_spatial_groups(&data, &objects, &monsters);
        assert_eq!(
            rt.execute_plmo(5, 10, &data, &mut rng, &mut objects, &mut monsters, &groups),
            0
        );
        assert_ne!(rt.actions[4].record.flags & FLAG_SUCCEEDED, 0);
        assert_eq!(monsters[0].goal_facing, 0);
        assert_eq!(monsters[0].waypoints.first(), Some(&[6000, 5488]));

        monsters[0].attack_target_pos = Some([1234, 5678, 0]);
        monsters[0].special_requested = true;
        crate::formations::set_monster_waypoints(
            &mut objects,
            &mut monsters,
            0,
            &[[7000, 7000]],
            0x4,
            0,
        );
        assert_eq!(monsters[0].attack_target_pos, Some([1234, 5678, 0]));
        assert!(monsters[0].special_requested);

        crate::formations::set_monster_waypoints(
            &mut objects,
            &mut monsters,
            0,
            &[[8000, 8000]],
            0x0,
            0,
        );
        assert_eq!(monsters[0].attack_target_pos, None);
        assert!(!monsters[0].special_requested);
    }

    #[test]
    fn acli_only_reads_param_buf_at_target_index_and_spwn_allows_dead_respawn() {
        let dir = crate::m3_dir();
        if !dir.join("tags/small.tag").is_file() {
            return;
        }
        let data = M3Data::load_solo(
            &mandrake_tag::m3::open_m3_tags(&dir).expect("open tags"),
            FourCC(*b"01yu"),
            2,
            0x1234_5678,
        )
        .expect("load 01yu");
        let mut rng = M3Rng::new(0x1234_5678);
        let mut objects = vec![make_obj(1000, 1000, 100, 100)];
        let mut monsters = vec![make_monster(10, 0, 0)];
        monsters[0].alive = false;
        let mut projectiles = Vec::new();
        let mut mons_counters = HashMap::new();

        let mut rt = make_runtime(vec![
            make_action(1, TAG_FADE, 0, vec![]),
            make_action(
                2,
                TAG_ACLI,
                0,
                vec![
                    param(b"only", 0, vec![]),
                    param(b"acti", TYPE_ACTIONS, vec![6]),
                    param(b"acch", TYPE_FIXED, vec![0]),
                ],
            ),
            make_action(3, TAG_FADE, 0, vec![]),
            make_action(
                4,
                TAG_SPWN,
                0,
                vec![param(b"subj", TYPE_MONSTERS, vec![10])],
            ),
            make_action(5, TAG_FADE, 0, vec![]),
            make_action(6, TAG_FADE, 0, vec![]),
        ]);

        rt.set_glo_param(0, 12);
        assert_eq!(rt.execute_acli(1, 10, &mut rng), 2);
        assert_ne!(rt.actions[5].record.flags & FLAG_ACTIVE, 0);

        rt.spawned_monster_markers.insert(10);
        assert_eq!(
            rt.execute_spwn(
                3,
                &data,
                &mut rng,
                &mut objects,
                &mut monsters,
                &mut projectiles,
                &mut mons_counters,
            ),
            2
        );
        assert_eq!(
            rt.actions[3]
                .record
                .parameters
                .iter()
                .find(|p| &p.name.0 == b"resu")
                .map(|p| p.values.as_slice()),
            Some(&[10][..])
        );
    }

    #[test]
    fn geom_type_and_objects_match_owner_type_and_identifier() {
        let dir = crate::m3_dir();
        if !dir.join("tags/small.tag").is_file() {
            return;
        }
        let data = M3Data::load_solo(
            &mandrake_tag::m3::open_m3_tags(&dir).expect("open tags"),
            FourCC(*b"01yu"),
            2,
            0x1234_5678,
        )
        .expect("load 01yu");
        let mut rng = M3Rng::new(0x1234_5678);
        let target_tag = FourCC(*b"arow");

        let make_proj = |object_index: usize, alive: bool| M3Projectile {
            def_tag: target_tag,
            object_index,
            flags: 0,
            vx: 0,
            vy: 0,
            vz: 0,
            contrail_ticks: 0,
            contrail_count: 0,
            contrail_fraction: 0,
            lifespan: 0,
            delay: 0,
            weather_dud_fraction: 0,
            last_stain_pos: [0, 0],
            alive,
            owner_monster: None,
            visual_owner: None,
            owner_team: 0,
            target_monster: None,
            target_pos: None,
            guided_speed: 0,
            min_target_dist: 0,
            lightning: None,
            orphaned_lightning: Vec::new(),
        };

        let mut o_dormant = make_obj(500, 500, 100, 100);
        o_dormant.identifier = 500;
        o_dormant.owner_type = 4;
        o_dormant.dormant_proj_tag = Some(target_tag);

        let mut o_alive_proj = make_obj(500, 500, 100, 100);
        o_alive_proj.identifier = 501;
        o_alive_proj.owner_type = 3;
        o_alive_proj.owner_index = Some(0);

        let mut o_dead_proj = make_obj(500, 500, 100, 100);
        o_dead_proj.identifier = 502;
        o_dead_proj.owner_type = 3;
        o_dead_proj.owner_index = Some(1);

        let mut o_other_owner = make_obj(500, 500, 100, 100);
        o_other_owner.identifier = 503;
        o_other_owner.owner_type = 1;
        o_other_owner.dormant_proj_tag = Some(target_tag);

        let mut o_zero_id = make_obj(500, 500, 100, 100);
        o_zero_id.identifier = 0;
        o_zero_id.owner_type = 4;
        o_zero_id.dormant_proj_tag = Some(target_tag);

        let mut o_inactive = make_obj(500, 500, 100, 100);
        o_inactive.identifier = 504;
        o_inactive.owner_type = 4;
        o_inactive.dormant_proj_tag = Some(target_tag);
        o_inactive.flags |= OBJ_FLAG_INACTIVE;

        let objects = vec![
            o_dormant,
            o_alive_proj,
            o_dead_proj,
            o_other_owner,
            o_zero_id,
            o_inactive,
        ];
        let monsters = Vec::new();
        let projectiles = vec![make_proj(1, true), make_proj(2, false)];

        let mut rt = make_runtime(vec![
            make_action(
                1,
                TAG_GEOM,
                0,
                vec![
                    param(
                        b"type",
                        TYPE_TAG_NAME,
                        vec![i32::from_be_bytes(target_tag.0)],
                    ),
                    param(
                        b"poly",
                        TYPE_POINT,
                        vec![0, 0, 0, 1000, 1000, 1000, 1000, 0],
                    ),
                    param(b"clpo", 0, vec![]),
                    param(b"resu", TYPE_ACTIONS, vec![2]),
                    param(b"insi", TYPE_TAG_NAME, vec![i32::from_be_bytes(*b"obje")]),
                ],
            ),
            make_action(2, TAG_FADE, 0, vec![]),
            make_action(
                3,
                TAG_GEOM,
                0,
                vec![
                    param(b"obje", TYPE_OBJECTS, vec![501, 504, 0]),
                    param(
                        b"poly",
                        TYPE_POINT,
                        vec![0, 0, 0, 1000, 1000, 1000, 1000, 0],
                    ),
                    param(b"clpo", 0, vec![]),
                    param(b"resu", TYPE_ACTIONS, vec![4]),
                    param(b"insi", TYPE_TAG_NAME, vec![i32::from_be_bytes(*b"obje")]),
                ],
            ),
            make_action(4, TAG_FADE, 0, vec![]),
        ]);

        assert_eq!(
            rt.execute_geom(0, &data, &mut rng, &objects, &monsters, &projectiles),
            2
        );
        let mut by_type = Vec::new();
        rt.collect_param_values_typed(1, b"obje", TYPE_OBJECTS, 0, &mut by_type);
        assert_eq!(by_type, vec![500, 501]);

        assert_eq!(
            rt.execute_geom(2, &data, &mut rng, &objects, &monsters, &projectiles),
            2
        );
        let mut by_obje = Vec::new();
        rt.collect_param_values_typed(3, b"obje", TYPE_OBJECTS, 0, &mut by_obje);
        assert_eq!(by_obje, vec![501]);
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
}
