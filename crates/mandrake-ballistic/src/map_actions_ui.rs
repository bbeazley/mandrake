use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use egui::{CornerRadius, Margin, RichText, Stroke, Vec2};
use mandrake_common::{FourCC, mac_roman};
use mandrake_tag::m3::{
    M3_MARKER_TYPE_LOCAL_PROJ_GROUP, M3_MARKER_TYPE_PROJECTILE, M3EditableMesh,
};
use mandrake_tag::map_action::{MapActionParameter, MapActionRecord, MeshMapActions};
use mandrake_tag::mesh::MarkerPaletteEntry;

use crate::catalog::{TagCatalog, TagKey};
use crate::defaults::validate_fourcc_input;
use crate::map_script::{
    MAP_ACTION_FLAG_ACTIVATES_ONLY_ONCE, MAP_ACTION_FLAG_INITIALLY_ACTIVE,
    MAP_ACTION_FLAG_NO_INITIAL_DELAY, MAP_ACTION_FLAG_ONLY_INITIAL_DELAY, decompile_map_actions,
    parameter_kind_keyword,
};
use crate::mesh_edit::{MeshEditTool, palette_type_label, palette_type_tag_group};
use crate::mesh_editor::{MeshBottomDrawer, MeshEditorSession, MeshUiAction};
use crate::mesh_header_editor::render_tag_picker;
use crate::project::PluginProject;
use crate::theme::BallisticPalette;

const ACTION_KNOWN_FLAG_MASK: u32 = MAP_ACTION_FLAG_INITIALLY_ACTIVE
    | MAP_ACTION_FLAG_ACTIVATES_ONLY_ONCE
    | MAP_ACTION_FLAG_NO_INITIAL_DELAY
    | MAP_ACTION_FLAG_ONLY_INITIAL_DELAY;

const TICKS_PER_SECOND: f32 = 30.0;
const WORLD_UNITS_SCALE: f32 = 512.0;
const FIXED_SCALE: f32 = 65536.0;
const SCRIPT_DEBOUNCE_THRESHOLD: usize = 16_384;
const SCRIPT_DEBOUNCE_DELAY: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MapActionsTab {
    #[default]
    Visual,
    ScriptText,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapActionsPointPick {
    pub action_idx: usize,
    pub param_idx: usize,
    pub elem_idx: Option<usize>,
    pub rect_corner: u8,
    pub kind: i16,
}

#[derive(Clone, Debug)]
pub struct MapActionsEditorState {
    pub tab: MapActionsTab,
    pub popped_out: bool,
    pub drawer_tall: bool,
    pub selected_action: Option<usize>,
    pub filter_query: String,
    pub action_type_filter: String,
    pub custom_param_open: bool,
    pub custom_param_kind: i16,
    pub custom_param_field: String,
    pub pending_point_pick: Option<MapActionsPointPick>,
    pub script_validate_at: Option<Instant>,
}

impl Default for MapActionsEditorState {
    fn default() -> Self {
        Self {
            tab: MapActionsTab::Visual,
            popped_out: false,
            drawer_tall: false,
            selected_action: None,
            filter_query: String::new(),
            action_type_filter: String::new(),
            custom_param_open: false,
            custom_param_kind: 5,
            custom_param_field: "para".to_owned(),
            pending_point_pick: None,
            script_validate_at: None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct KnownActionType {
    pub tag: u32,
    pub code: &'static str,
    pub label: &'static str,
}

const fn fcc_u32(b: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*b)
}

pub const KNOWN_ACTION_TYPES: &[KnownActionType] = &[
    KnownActionType {
        tag: u32::MAX,
        code: "none",
        label: "Container",
    },
    KnownActionType {
        tag: fcc_u32(b"acli"),
        code: "acli",
        label: "Action List",
    },
    KnownActionType {
        tag: fcc_u32(b"assa"),
        code: "assa",
        label: "Assassinate",
    },
    KnownActionType {
        tag: fcc_u32(b"atta"),
        code: "atta",
        label: "Attack",
    },
    KnownActionType {
        tag: fcc_u32(b"chic"),
        code: "chic",
        label: "Chicken",
    },
    KnownActionType {
        tag: fcc_u32(b"ctrl"),
        code: "ctrl",
        label: "Unit Control",
    },
    KnownActionType {
        tag: fcc_u32(b"deer"),
        code: "deer",
        label: "Deer",
    },
    KnownActionType {
        tag: fcc_u32(b"endg"),
        code: "endg",
        label: "End Game",
    },
    KnownActionType {
        tag: fcc_u32(b"fade"),
        code: "fade",
        label: "Fade",
    },
    KnownActionType {
        tag: fcc_u32(b"foll"),
        code: "foll",
        label: "Follow",
    },
    KnownActionType {
        tag: fcc_u32(b"gene"),
        code: "gene",
        label: "General Action",
    },
    KnownActionType {
        tag: fcc_u32(b"geom"),
        code: "geom",
        label: "Geometry Filter",
    },
    KnownActionType {
        tag: fcc_u32(b"girl"),
        code: "girl",
        label: "Guerrilla",
    },
    KnownActionType {
        tag: fcc_u32(b"guar"),
        code: "guar",
        label: "Guard",
    },
    KnownActionType {
        tag: fcc_u32(b"legi"),
        code: "legi",
        label: "Legion",
    },
    KnownActionType {
        tag: fcc_u32(b"lock"),
        code: "lock",
        label: "Lock",
    },
    KnownActionType {
        tag: fcc_u32(b"look"),
        code: "look",
        label: "Look",
    },
    KnownActionType {
        tag: fcc_u32(b"mean"),
        code: "mean",
        label: "Melee Attack Nearby",
    },
    KnownActionType {
        tag: fcc_u32(b"mece"),
        code: "mece",
        label: "Mesh Cell",
    },
    KnownActionType {
        tag: fcc_u32(b"mele"),
        code: "mele",
        label: "Melee",
    },
    KnownActionType {
        tag: fcc_u32(b"moma"),
        code: "moma",
        label: "Move Marker",
    },
    KnownActionType {
        tag: fcc_u32(b"move"),
        code: "move",
        label: "Move",
    },
    KnownActionType {
        tag: fcc_u32(b"mung"),
        code: "mung",
        label: "Munger",
    },
    KnownActionType {
        tag: fcc_u32(b"obac"),
        code: "obac",
        label: "Object Action",
    },
    KnownActionType {
        tag: fcc_u32(b"obco"),
        code: "obco",
        label: "Object Control",
    },
    KnownActionType {
        tag: fcc_u32(b"obmo"),
        code: "obmo",
        label: "Observer Movement",
    },
    KnownActionType {
        tag: fcc_u32(b"part"),
        code: "part",
        label: "Particle System",
    },
    KnownActionType {
        tag: fcc_u32(b"plat"),
        code: "plat",
        label: "Platoon",
    },
    KnownActionType {
        tag: fcc_u32(b"plmo"),
        code: "plmo",
        label: "Platoon Movement",
    },
    KnownActionType {
        tag: fcc_u32(b"skan"),
        code: "skan",
        label: "Skeletal Animation",
    },
    KnownActionType {
        tag: fcc_u32(b"snif"),
        code: "snif",
        label: "Sniff",
    },
    KnownActionType {
        tag: fcc_u32(b"soar"),
        code: "soar",
        label: "Soar",
    },
    KnownActionType {
        tag: fcc_u32(b"soun"),
        code: "soun",
        label: "Sound",
    },
    KnownActionType {
        tag: fcc_u32(b"spwn"),
        code: "spwn",
        label: "Spawn",
    },
    KnownActionType {
        tag: fcc_u32(b"squa"),
        code: "squa",
        label: "Squad",
    },
    KnownActionType {
        tag: fcc_u32(b"suic"),
        code: "suic",
        label: "Suicide",
    },
    KnownActionType {
        tag: fcc_u32(b"surr"),
        code: "surr",
        label: "Surround",
    },
    KnownActionType {
        tag: fcc_u32(b"swsc"),
        code: "swsc",
        label: "Switch Scenery",
    },
    KnownActionType {
        tag: fcc_u32(b"tuni"),
        code: "tuni",
        label: "Test Unit",
    },
    KnownActionType {
        tag: fcc_u32(b"wand"),
        code: "wand",
        label: "Wander",
    },
];

pub const DEACTIVATES_OPTIONS: &[(i16, &str)] = &[
    (0, "On Trigger (0)"),
    (1, "On Execution (1)"),
    (2, "On Success (2)"),
    (3, "Never (3)"),
    (4, "On Failure (4)"),
];

#[derive(Clone, Copy, Debug)]
pub struct ParamPreset {
    pub field: [u8; 4],
    pub kind: i16,
    pub label: &'static str,
}

pub const CHAINING_PARAM_PRESETS: &[ParamPreset] = &[
    ParamPreset {
        field: *b"acos",
        kind: 3,
        label: "Activate on Success",
    },
    ParamPreset {
        field: *b"acof",
        kind: 3,
        label: "Activate on Failure",
    },
    ParamPreset {
        field: *b"acot",
        kind: 3,
        label: "Activate on Trigger",
    },
    ParamPreset {
        field: *b"acoa",
        kind: 3,
        label: "Activate on Execution",
    },
    ParamPreset {
        field: *b"acod",
        kind: 3,
        label: "Activate on Deactivate",
    },
    ParamPreset {
        field: *b"acoe",
        kind: 3,
        label: "Activate on End",
    },
    ParamPreset {
        field: *b"deos",
        kind: 3,
        label: "Deactivate on Success",
    },
    ParamPreset {
        field: *b"deoa",
        kind: 3,
        label: "Deactivate on Execution",
    },
    ParamPreset {
        field: *b"deod",
        kind: 3,
        label: "Deactivate on Deactivate",
    },
    ParamPreset {
        field: *b"deof",
        kind: 3,
        label: "Deactivate on Failure",
    },
    ParamPreset {
        field: *b"inhi",
        kind: 3,
        label: "Inhibit Actions",
    },
    ParamPreset {
        field: *b"link",
        kind: 3,
        label: "Link Parameters From",
    },
    ParamPreset {
        field: *b"prer",
        kind: 3,
        label: "Prerequisite Actions",
    },
];

const MOVE_PRESETS: &[ParamPreset] = &[
    ParamPreset {
        field: *b"subj",
        kind: 2,
        label: "Subject Monsters",
    },
    ParamPreset {
        field: *b"wayp",
        kind: 13,
        label: "Waypoints",
    },
    ParamPreset {
        field: *b"dest",
        kind: 13,
        label: "Destination",
    },
    ParamPreset {
        field: *b"form",
        kind: 5,
        label: "Formation",
    },
    ParamPreset {
        field: *b"faci",
        kind: 4,
        label: "Facing Angle",
    },
    ParamPreset {
        field: *b"mora",
        kind: 6,
        label: "Movement Radius",
    },
    ParamPreset {
        field: *b"retu",
        kind: 0,
        label: "Return Flag",
    },
];

const ATTA_PRESETS: &[ParamPreset] = &[
    ParamPreset {
        field: *b"subj",
        kind: 2,
        label: "Subject Monsters",
    },
    ParamPreset {
        field: *b"targ",
        kind: 2,
        label: "Target Monsters",
    },
    ParamPreset {
        field: *b"obje",
        kind: 2,
        label: "Object Targets",
    },
    ParamPreset {
        field: *b"wayp",
        kind: 13,
        label: "Waypoints",
    },
    ParamPreset {
        field: *b"form",
        kind: 5,
        label: "Formation",
    },
    ParamPreset {
        field: *b"atgr",
        kind: 0,
        label: "Attack Ground",
    },
];

const CTRL_PRESETS: &[ParamPreset] = &[
    ParamPreset {
        field: *b"subj",
        kind: 2,
        label: "Subject Monsters",
    },
    ParamPreset {
        field: *b"visi",
        kind: 0,
        label: "Visible",
    },
    ParamPreset {
        field: *b"invi",
        kind: 0,
        label: "Invisible",
    },
    ParamPreset {
        field: *b"cont",
        kind: 0,
        label: "Controllable",
    },
    ParamPreset {
        field: *b"unco",
        kind: 0,
        label: "Uncontrollable",
    },
    ParamPreset {
        field: *b"heal",
        kind: 8,
        label: "Health Fraction",
    },
    ParamPreset {
        field: *b"team",
        kind: 5,
        label: "Team Index",
    },
    ParamPreset {
        field: *b"dest",
        kind: 13,
        label: "Teleport Point",
    },
    ParamPreset {
        field: *b"faci",
        kind: 4,
        label: "Facing Angle",
    },
    ParamPreset {
        field: *b"stne",
        kind: 0,
        label: "Stone",
    },
];

const TUNI_PRESETS: &[ParamPreset] = &[
    ParamPreset {
        field: *b"subj",
        kind: 2,
        label: "Subject Monsters",
    },
    ParamPreset {
        field: *b"coun",
        kind: 5,
        label: "Count",
    },
    ParamPreset {
        field: *b"minc",
        kind: 5,
        label: "Minimum Count",
    },
    ParamPreset {
        field: *b"maxc",
        kind: 5,
        label: "Maximum Count",
    },
    ParamPreset {
        field: *b"dead",
        kind: 0,
        label: "Dead",
    },
    ParamPreset {
        field: *b"aliv",
        kind: 0,
        label: "Alive",
    },
    ParamPreset {
        field: *b"heal",
        kind: 8,
        label: "Health Fraction",
    },
    ParamPreset {
        field: *b"cent",
        kind: 13,
        label: "Center Point",
    },
    ParamPreset {
        field: *b"radi",
        kind: 6,
        label: "Radius",
    },
];

const GEOM_PRESETS: &[ParamPreset] = &[
    ParamPreset {
        field: *b"subj",
        kind: 2,
        label: "Subject Monsters",
    },
    ParamPreset {
        field: *b"cent",
        kind: 13,
        label: "Center Point",
    },
    ParamPreset {
        field: *b"radi",
        kind: 6,
        label: "Radius",
    },
    ParamPreset {
        field: *b"poly",
        kind: 13,
        label: "Polygon Points",
    },
    ParamPreset {
        field: *b"clpo",
        kind: 0,
        label: "Closed Polygon",
    },
    ParamPreset {
        field: *b"team",
        kind: 5,
        label: "Team Index",
    },
    ParamPreset {
        field: *b"minc",
        kind: 5,
        label: "Min Count",
    },
    ParamPreset {
        field: *b"maxc",
        kind: 5,
        label: "Max Count",
    },
    ParamPreset {
        field: *b"resu",
        kind: 7,
        label: "Results Param Name",
    },
    ParamPreset {
        field: *b"inlo",
        kind: 7,
        label: "Input Location Field",
    },
];

const ACLI_PRESETS: &[ParamPreset] = &[
    ParamPreset {
        field: *b"acti",
        kind: 3,
        label: "Actions",
    },
    ParamPreset {
        field: *b"rand",
        kind: 0,
        label: "Random",
    },
    ParamPreset {
        field: *b"chan",
        kind: 8,
        label: "Chance",
    },
    ParamPreset {
        field: *b"coun",
        kind: 5,
        label: "Count",
    },
];

const SPWN_PRESETS: &[ParamPreset] = &[
    ParamPreset {
        field: *b"subj",
        kind: 2,
        label: "Template Monsters",
    },
    ParamPreset {
        field: *b"dest",
        kind: 13,
        label: "Spawn Point",
    },
    ParamPreset {
        field: *b"cent",
        kind: 13,
        label: "Center Point",
    },
    ParamPreset {
        field: *b"radi",
        kind: 6,
        label: "Radius",
    },
    ParamPreset {
        field: *b"faci",
        kind: 4,
        label: "Facing Angle",
    },
    ParamPreset {
        field: *b"coun",
        kind: 5,
        label: "Spawn Count",
    },
];

const SOUN_PRESETS: &[ParamPreset] = &[
    ParamPreset {
        field: *b"soun",
        kind: 11,
        label: "Sound Tag",
    },
    ParamPreset {
        field: *b"cent",
        kind: 13,
        label: "Position",
    },
    ParamPreset {
        field: *b"radi",
        kind: 6,
        label: "Radius",
    },
    ParamPreset {
        field: *b"volu",
        kind: 8,
        label: "Volume",
    },
    ParamPreset {
        field: *b"soso",
        kind: 17,
        label: "Sound Source Marker",
    },
];

const ENDG_PRESETS: &[ParamPreset] = &[
    ParamPreset {
        field: *b"vict",
        kind: 0,
        label: "Victory",
    },
    ParamPreset {
        field: *b"defe",
        kind: 0,
        label: "Defeat",
    },
    ParamPreset {
        field: *b"stli",
        kind: 10,
        label: "Subtitle String List",
    },
    ParamPreset {
        field: *b"soun",
        kind: 11,
        label: "Sound Tag",
    },
];

const FADE_PRESETS: &[ParamPreset] = &[
    ParamPreset {
        field: *b"fain",
        kind: 0,
        label: "Fade In",
    },
    ParamPreset {
        field: *b"faou",
        kind: 0,
        label: "Fade Out",
    },
    ParamPreset {
        field: *b"dura",
        kind: 8,
        label: "Duration",
    },
    ParamPreset {
        field: *b"colo",
        kind: 5,
        label: "Color",
    },
];

const MUNG_PRESETS: &[ParamPreset] = &[
    ParamPreset {
        field: *b"acti",
        kind: 3,
        label: "Target Actions",
    },
    ParamPreset {
        field: *b"deac",
        kind: 3,
        label: "Deactivate Actions",
    },
    ParamPreset {
        field: *b"dele",
        kind: 3,
        label: "Delete Actions",
    },
    ParamPreset {
        field: *b"repl",
        kind: 3,
        label: "Replace Actions",
    },
    ParamPreset {
        field: *b"para",
        kind: 7,
        label: "Parameter Name",
    },
    ParamPreset {
        field: *b"nopa",
        kind: 0,
        label: "No Params Flag",
    },
];

const SWSC_PRESETS: &[ParamPreset] = &[
    ParamPreset {
        field: *b"scid",
        kind: 21,
        label: "Scenery Markers",
    },
    ParamPreset {
        field: *b"scen",
        kind: 22,
        label: "Scenery Tag",
    },
];

const OBMO_PRESETS: &[ParamPreset] = &[
    ParamPreset {
        field: *b"dest",
        kind: 18,
        label: "3D Camera Destination",
    },
    ParamPreset {
        field: *b"wayp",
        kind: 13,
        label: "2D Waypoints",
    },
    ParamPreset {
        field: *b"faci",
        kind: 4,
        label: "Facing Angle",
    },
    ParamPreset {
        field: *b"dura",
        kind: 8,
        label: "Duration",
    },
    ParamPreset {
        field: *b"stli",
        kind: 10,
        label: "Subtitle String List",
    },
];

const PART_PRESETS: &[ParamPreset] = &[
    ParamPreset {
        field: *b"cent",
        kind: 13,
        label: "Center Point",
    },
    ParamPreset {
        field: *b"radi",
        kind: 6,
        label: "Radius",
    },
    ParamPreset {
        field: *b"prgr",
        kind: 9,
        label: "Projectile Group",
    },
    ParamPreset {
        field: *b"lpgr",
        kind: 19,
        label: "Local Proj Group Marker",
    },
];

const OBAC_PRESETS: &[ParamPreset] = &[
    ParamPreset {
        field: *b"obje",
        kind: 15,
        label: "Object Markers",
    },
    ParamPreset {
        field: *b"subj",
        kind: 2,
        label: "Subject Monsters",
    },
    ParamPreset {
        field: *b"dest",
        kind: 13,
        label: "Destination",
    },
    ParamPreset {
        field: *b"proj",
        kind: 12,
        label: "Projectile Tag",
    },
    ParamPreset {
        field: *b"prgr",
        kind: 9,
        label: "Projectile Group",
    },
    ParamPreset {
        field: *b"visi",
        kind: 0,
        label: "Visible",
    },
];

const SKAN_PRESETS: &[ParamPreset] = &[
    ParamPreset {
        field: *b"mode",
        kind: 16,
        label: "Model Markers",
    },
    ParamPreset {
        field: *b"moan",
        kind: 20,
        label: "Model Anim Markers",
    },
    ParamPreset {
        field: *b"loop",
        kind: 0,
        label: "Loop Flag",
    },
];

const DEFAULT_PRESETS: &[ParamPreset] = &[
    ParamPreset {
        field: *b"subj",
        kind: 2,
        label: "Subject Monsters",
    },
    ParamPreset {
        field: *b"targ",
        kind: 2,
        label: "Target Monsters",
    },
    ParamPreset {
        field: *b"cent",
        kind: 13,
        label: "Center Point",
    },
    ParamPreset {
        field: *b"radi",
        kind: 6,
        label: "Radius",
    },
    ParamPreset {
        field: *b"wayp",
        kind: 13,
        label: "Waypoints",
    },
    ParamPreset {
        field: *b"acti",
        kind: 3,
        label: "Actions",
    },
    ParamPreset {
        field: *b"rect",
        kind: 14,
        label: "World Rectangle",
    },
];

pub fn action_type_presets(tag: u32) -> &'static [ParamPreset] {
    match tag {
        t if t == fcc_u32(b"move") => MOVE_PRESETS,
        t if t == fcc_u32(b"atta") => ATTA_PRESETS,
        t if t == fcc_u32(b"ctrl") => CTRL_PRESETS,
        t if t == fcc_u32(b"tuni") => TUNI_PRESETS,
        t if t == fcc_u32(b"geom") => GEOM_PRESETS,
        t if t == fcc_u32(b"acli") => ACLI_PRESETS,
        t if t == fcc_u32(b"spwn") => SPWN_PRESETS,
        t if t == fcc_u32(b"soun") => SOUN_PRESETS,
        t if t == fcc_u32(b"endg") => ENDG_PRESETS,
        t if t == fcc_u32(b"fade") => FADE_PRESETS,
        t if t == fcc_u32(b"mung") => MUNG_PRESETS,
        t if t == fcc_u32(b"swsc") => SWSC_PRESETS,
        t if t == fcc_u32(b"obmo") => OBMO_PRESETS,
        t if t == fcc_u32(b"part") => PART_PRESETS,
        t if t == fcc_u32(b"obac") || t == fcc_u32(b"obco") => OBAC_PRESETS,
        t if t == fcc_u32(b"skan") => SKAN_PRESETS,
        _ => DEFAULT_PRESETS,
    }
}

pub fn format_action_tag_code(tag: u32) -> String {
    if tag == u32::MAX {
        return "none".to_owned();
    }
    let bytes = tag.to_be_bytes();
    if bytes.iter().all(|&b| (0x20..=0x7e).contains(&b)) {
        String::from_utf8_lossy(&bytes).into_owned()
    } else {
        format!("{tag:#010x}")
    }
}

pub fn action_type_display(tag: u32) -> String {
    if let Some(known) = KNOWN_ACTION_TYPES.iter().find(|k| k.tag == tag) {
        format!("{} — {}", known.code, known.label)
    } else {
        format!("{} (Custom)", format_action_tag_code(tag))
    }
}

pub fn deactivates_label(kind: i16) -> String {
    DEACTIVATES_OPTIONS
        .iter()
        .find(|&&(k, _)| k == kind)
        .map(|&(_, l)| l.to_owned())
        .unwrap_or_else(|| format!("Custom ({kind})"))
}

pub fn parameter_kind_label(kind: i16) -> &'static str {
    match kind {
        0 => "Flag (bool)",
        1 => "String",
        2 => "Monster Marker",
        3 => "Action Ref",
        4 => "Angle (deg)",
        5 => "Integer",
        6 => "Distance (WU)",
        7 => "Field 4CC",
        8 => "Fixed (16.16)",
        9 => "Proj Group Tag (prgr)",
        10 => "String List Tag (stli)",
        11 => "Sound Tag (soun)",
        12 => "Projectile Tag (proj)",
        13 => "Point 2D (WU)",
        14 => "Rect 2D (WU)",
        15 => "Object Marker",
        16 => "Model Marker",
        17 => "Sound Source Marker",
        18 => "Point 3D (WU)",
        19 => "LPGR Marker",
        20 => "Model Anim Marker",
        21 => "Scenery Marker",
        22 => "Scenery Tag (scen)",
        _ => "Unknown",
    }
}

pub fn parameter_tag_group(kind: i16) -> Option<FourCC> {
    match kind {
        9 => Some(FourCC(*b"prgr")),
        10 => Some(FourCC(*b"stli")),
        11 => Some(FourCC(*b"soun")),
        12 => Some(FourCC(*b"proj")),
        22 => Some(FourCC(*b"scen")),
        _ => None,
    }
}

pub fn parameter_marker_type(kind: i16) -> Option<i16> {
    match kind {
        2 => Some(MarkerPaletteEntry::TYPE_UNIT),
        15 => Some(M3_MARKER_TYPE_PROJECTILE),
        16 => Some(MarkerPaletteEntry::TYPE_MODEL),
        17 => Some(MarkerPaletteEntry::TYPE_SOUND),
        19 => Some(M3_MARKER_TYPE_LOCAL_PROJ_GROUP),
        20 => Some(MarkerPaletteEntry::TYPE_MODEL_ANIM),
        21 => Some(MarkerPaletteEntry::TYPE_SCENERY),
        _ => None,
    }
}

pub fn is_marker_param_kind(kind: i16) -> bool {
    parameter_marker_type(kind).is_some()
}

pub fn angle_raw_to_deg(raw: i32) -> f32 {
    f32::from((raw as i16) as u16) * 360.0 / 65536.0
}

pub fn angle_deg_to_raw(deg: f32) -> i32 {
    let raw = (deg.rem_euclid(360.0) / 360.0 * 65536.0).round() as i64;
    i32::from((raw as u16) as i16)
}

pub fn action_id_to_param_value(id: u16) -> i32 {
    i32::from(id as i16)
}

pub fn param_value_to_action_id(val: i32) -> u16 {
    (val as i16) as u16
}

pub fn decode_string_param(param: &MapActionParameter) -> String {
    let bytes: Vec<u8> = param.values.iter().map(|&v| v as u8).collect();
    mac_roman::decode_c(&bytes)
}

pub fn encode_string_param(param: &mut MapActionParameter, text: &str) {
    let mut bytes = mac_roman::encode(text);
    bytes.push(0);
    param.count = bytes.len().min(i16::MAX as usize) as i16;
    param.values = bytes
        .into_iter()
        .take(param.count as usize)
        .map(i32::from)
        .collect();
}

pub fn action_display_name(action: &MapActionRecord) -> String {
    action
        .parameters
        .iter()
        .find(|p| p.kind == 1 && p.name == FourCC(*b"name"))
        .map(decode_string_param)
        .unwrap_or_default()
}

pub fn set_action_name(action: &mut MapActionRecord, name: &str) {
    let existing = action
        .parameters
        .iter()
        .position(|p| p.kind == 1 && p.name == FourCC(*b"name"));
    if name.is_empty() {
        if let Some(idx) = existing {
            action.parameters.remove(idx);
        }
        return;
    }
    if let Some(idx) = existing {
        encode_string_param(&mut action.parameters[idx], name);
    } else {
        let mut p = MapActionParameter {
            kind: 1,
            count: 0,
            name: FourCC(*b"name"),
            values: Vec::new(),
        };
        encode_string_param(&mut p, name);
        action.parameters.insert(0, p);
    }
}

pub fn next_unique_action_id(actions: &MeshMapActions) -> u16 {
    let used: HashSet<u16> = actions.actions.iter().map(|a| a.identifier).collect();
    if let Some(max_id) = actions.actions.iter().map(|a| a.identifier).max()
        && let Some(candidate) = max_id.checked_add(1)
        && candidate != 0
        && !used.contains(&candidate)
    {
        return candidate;
    }
    for id in 1..=u16::MAX {
        if !used.contains(&id) {
            return id;
        }
    }
    1
}

pub fn duplicate_action_ids(actions: &MeshMapActions) -> HashSet<u16> {
    let mut counts: HashMap<u16, usize> = HashMap::new();
    for a in &actions.actions {
        *counts.entry(a.identifier).or_insert(0) += 1;
    }
    counts
        .into_iter()
        .filter_map(|(id, n)| (n > 1).then_some(id))
        .collect()
}

pub fn default_parameter(kind: i16, name: FourCC) -> MapActionParameter {
    match kind {
        0 => MapActionParameter {
            kind,
            count: 1,
            name,
            values: vec![1],
        },
        1 => {
            let mut p = MapActionParameter {
                kind,
                count: 0,
                name,
                values: Vec::new(),
            };
            encode_string_param(&mut p, "");
            p
        }
        7 => MapActionParameter {
            kind,
            count: 1,
            name,
            values: vec![u32::from_be_bytes(*b"subj") as i32],
        },
        9..=12 | 22 => MapActionParameter {
            kind,
            count: 1,
            name,
            values: vec![u32::MAX as i32],
        },
        13 => MapActionParameter {
            kind,
            count: 1,
            name,
            values: vec![0, 0],
        },
        14 => MapActionParameter {
            kind,
            count: 1,
            name,
            values: vec![0, 0, 512, 512],
        },
        18 => MapActionParameter {
            kind,
            count: 1,
            name,
            values: vec![0, 0, 0],
        },
        2 | 3 | 15..=17 | 19..=21 => MapActionParameter {
            kind,
            count: 0,
            name,
            values: Vec::new(),
        },
        4 => MapActionParameter {
            kind,
            count: 1,
            name,
            values: vec![0],
        },
        5 => MapActionParameter {
            kind,
            count: 1,
            name,
            values: vec![0],
        },
        6 => MapActionParameter {
            kind,
            count: 1,
            name,
            values: vec![512],
        },
        8 => MapActionParameter {
            kind,
            count: 1,
            name,
            values: vec![65536],
        },
        _ => MapActionParameter {
            kind,
            count: 0,
            name,
            values: Vec::new(),
        },
    }
}

pub fn add_default_element(param: &mut MapActionParameter) {
    if param.count < 0 {
        param.count = 0;
        param.values.clear();
    }
    let Some(next_count) = param.count.checked_add(1) else {
        return;
    };
    match param.kind {
        0 => param.values.push(1),
        1 => param.values.push(0),
        7 => param.values.push(u32::from_be_bytes(*b"subj") as i32),
        9..=12 | 22 => param.values.push(u32::MAX as i32),
        13 => param.values.extend_from_slice(&[0, 0]),
        14 => param.values.extend_from_slice(&[0, 0, 512, 512]),
        18 => param.values.extend_from_slice(&[0, 0, 0]),
        6 => param.values.push(512),
        8 => param.values.push(65536),
        _ => param.values.push(0),
    }
    param.count = next_count;
}

pub fn remove_element_at(param: &mut MapActionParameter, elem_idx: usize) {
    if param.count <= 0 {
        return;
    }
    let scalars = MapActionParameter::scalars_per_element(param.kind);
    let start = elem_idx.saturating_mul(scalars);
    let end = start.saturating_add(scalars);
    if end <= param.values.len() {
        param.values.drain(start..end);
        param.count = (param.values.len() / scalars.max(1)) as i16;
    }
}

pub fn make_new_action(actions: &MeshMapActions) -> MapActionRecord {
    let mut rec = MapActionRecord {
        identifier: next_unique_action_id(actions),
        kind: 0,
        tag: u32::MAX,
        flags: MAP_ACTION_FLAG_INITIALLY_ACTIVE,
        delay: 0,
        delay_range: 0,
        field_1c: 0,
        time: 0,
        param_offset: 0,
        param_size: 0,
        parameters: Vec::new(),
    };
    set_action_name(&mut rec, "New Action");
    rec
}

pub fn duplicate_action_record(
    actions: &MeshMapActions,
    source_idx: usize,
) -> Option<MapActionRecord> {
    let mut dup = actions.actions.get(source_idx)?.clone();
    dup.identifier = next_unique_action_id(actions);
    let name = action_display_name(&dup);
    if !name.is_empty() {
        set_action_name(&mut dup, &format!("{name} (Copy)"));
    }
    Some(dup)
}

pub fn resolve_marker_label(
    editable: &M3EditableMesh,
    kind: i16,
    marker_id: i16,
    project: &PluginProject,
    catalog: Option<&TagCatalog>,
) -> Option<String> {
    let preferred_type = parameter_marker_type(kind);
    let marker = editable
        .mesh
        .markers
        .iter()
        .find(|m| m.marker_id == marker_id && preferred_type.is_none_or(|ty| m.marker_type == ty))
        .or_else(|| {
            editable
                .mesh
                .markers
                .iter()
                .find(|m| m.marker_id == marker_id)
        })?;
    let ty_label = palette_type_label(marker.marker_type);
    if let Some(pal) = editable.mesh.palette_for_marker(marker) {
        let tag_label = palette_type_tag_group(pal.marker_type)
            .and_then(|grp| {
                let key = TagKey::new(grp, pal.tag_id);
                project
                    .get_tag(key)
                    .map(|t| t.header.name_as_str().into_owned())
                    .or_else(|| catalog.and_then(|c| c.get(key)).map(|e| e.name.clone()))
            })
            .unwrap_or_else(|| {
                if u32::from_be_bytes(pal.tag_id.0) == u32::MAX {
                    "observer".to_owned()
                } else {
                    pal.tag_id.to_string()
                }
            });
        Some(format!("{ty_label} · {tag_label} (T:{})", pal.team_index()))
    } else {
        Some(format!("{ty_label} (pal #{})", marker.palette_index))
    }
}

pub fn find_mesh_marker_indices_for_param(
    editable: &M3EditableMesh,
    kind: i16,
    values: &[i32],
) -> HashSet<usize> {
    let preferred_type = parameter_marker_type(kind);
    let wanted: HashSet<i16> = values.iter().map(|&v| v as i16).collect();
    if wanted.is_empty() {
        return HashSet::new();
    }
    let mut typed_matches = HashSet::new();
    let mut any_matches = HashSet::new();
    for (idx, m) in editable.mesh.markers.iter().enumerate() {
        if wanted.contains(&m.marker_id) {
            any_matches.insert(idx);
            if preferred_type.is_none_or(|ty| m.marker_type == ty) {
                typed_matches.insert(idx);
            }
        }
    }
    if !typed_matches.is_empty() {
        typed_matches
    } else {
        any_matches
    }
}

pub fn append_selected_markers_to_param(
    editable: &M3EditableMesh,
    selected_markers: &HashSet<usize>,
    param: &mut MapActionParameter,
) -> (usize, usize) {
    if param.count < 0 {
        param.count = 0;
        param.values.clear();
    }
    let mut indices: Vec<usize> = selected_markers.iter().copied().collect();
    indices.sort_unstable();
    let mut existing: HashSet<i32> = param.values.iter().copied().collect();
    let mut added = 0usize;
    let mut skipped_zero = 0usize;
    for idx in indices {
        let Some(m) = editable.mesh.markers.get(idx) else {
            continue;
        };
        if m.marker_id == 0 {
            skipped_zero += 1;
            continue;
        }
        let val = i32::from(m.marker_id);
        if existing.insert(val) {
            param.values.push(val);
            added += 1;
        }
    }
    param.count = param.values.len().min(i16::MAX as usize) as i16;
    (added, skipped_zero)
}

pub fn append_selected_marker_pos_to_param(
    editable: &M3EditableMesh,
    selected_markers: &HashSet<usize>,
    param: &mut MapActionParameter,
) -> usize {
    let mut indices: Vec<usize> = selected_markers
        .iter()
        .copied()
        .filter(|&i| i < editable.mesh.markers.len())
        .collect();
    indices.sort_unstable();
    if indices.is_empty() {
        return 0;
    }
    if param.count < 0 {
        param.count = 0;
        param.values.clear();
    }
    match param.kind {
        13 => {
            let mut added = 0;
            for idx in indices {
                let m = &editable.mesh.markers[idx];
                param.values.extend_from_slice(&[m.x, m.y]);
                added += 1;
            }
            param.count = (param.values.len() / 2).min(i16::MAX as usize) as i16;
            added
        }
        18 => {
            let mut added = 0;
            for idx in indices {
                let m = &editable.mesh.markers[idx];
                param.values.extend_from_slice(&[m.x, m.y, m.z]);
                added += 1;
            }
            param.count = (param.values.len() / 3).min(i16::MAX as usize) as i16;
            added
        }
        14 => {
            let mut min_x = i32::MAX;
            let mut min_y = i32::MAX;
            let mut max_x = i32::MIN;
            let mut max_y = i32::MIN;
            for &idx in &indices {
                let m = &editable.mesh.markers[idx];
                min_x = min_x.min(m.x);
                min_y = min_y.min(m.y);
                max_x = max_x.max(m.x);
                max_y = max_y.max(m.y);
            }
            if indices.len() == 1 {
                min_x = min_x.saturating_sub(512);
                min_y = min_y.saturating_sub(512);
                max_x = max_x.saturating_add(512);
                max_y = max_y.saturating_add(512);
            }
            param
                .values
                .extend_from_slice(&[min_x, min_y, max_x, max_y]);
            param.count = (param.values.len() / 4).min(i16::MAX as usize) as i16;
            1
        }
        _ => 0,
    }
}

fn format_fourcc_editable(fcc: FourCC) -> String {
    if fcc.0.iter().all(|&b| (0x20..=0x7e).contains(&b)) {
        String::from_utf8_lossy(&fcc.0).into_owned()
    } else {
        format!("{:#010x}", u32::from_be_bytes(fcc.0))
    }
}

impl MeshEditorSession {
    pub fn is_map_actions_open(&self) -> bool {
        self.bottom_drawer == MeshBottomDrawer::MapActions || self.map_actions_ui.popped_out
    }

    pub fn close_map_actions(&mut self) {
        if self.bottom_drawer == MeshBottomDrawer::MapActions {
            self.bottom_drawer = MeshBottomDrawer::None;
        }
        self.map_actions_ui.popped_out = false;
        self.map_actions_ui.pending_point_pick = None;
    }

    pub fn open_map_actions_docked(&mut self) {
        self.map_actions_ui.popped_out = false;
        self.bottom_drawer = MeshBottomDrawer::MapActions;
        self.ensure_selected_action_valid();
    }

    pub fn open_map_actions_popout(&mut self) {
        if self.bottom_drawer == MeshBottomDrawer::MapActions {
            self.bottom_drawer = MeshBottomDrawer::None;
        }
        self.map_actions_ui.popped_out = true;
        self.ensure_selected_action_valid();
    }

    pub fn ensure_selected_action_valid(&mut self) {
        let len = self.editable.map_actions.actions.len();
        if len == 0 {
            self.map_actions_ui.selected_action = None;
            self.map_actions_ui.pending_point_pick = None;
        } else {
            match self.map_actions_ui.selected_action {
                Some(idx) if idx < len => {}
                Some(_) => self.map_actions_ui.selected_action = Some(len - 1),
                None => self.map_actions_ui.selected_action = Some(0),
            }
        }
        if let Some(pick) = self.map_actions_ui.pending_point_pick {
            let valid = self
                .editable
                .map_actions
                .actions
                .get(pick.action_idx)
                .and_then(|a| a.parameters.get(pick.param_idx))
                .is_some_and(|p| p.kind == pick.kind);
            if !valid {
                self.map_actions_ui.pending_point_pick = None;
            }
        }
    }

    pub fn commit_map_actions_edit(
        &mut self,
        label: impl Into<String>,
        before: MeshMapActions,
        actions: &mut Vec<MeshUiAction>,
    ) -> bool {
        let label = label.into();
        let after = self.editable.map_actions.clone();
        if before == after {
            return false;
        }
        self.undo.push(crate::undo::MeshEditCommand::MapActions {
            label: label.clone(),
            before,
            after,
        });
        if !self.script_dirty {
            self.reload_script_from_mesh();
        }
        actions.push(MeshUiAction::PersistAndSync {
            scope: crate::undo::MeshSyncScope::MAP_ACTIONS,
            status: label,
        });
        true
    }

    pub fn map_actions_add_new(&mut self, actions: &mut Vec<MeshUiAction>) -> usize {
        let before = self.editable.map_actions.clone();
        let new_rec = make_new_action(&self.editable.map_actions);
        let new_id = new_rec.identifier;
        let insert_at = self
            .map_actions_ui
            .selected_action
            .map(|i| (i + 1).min(self.editable.map_actions.actions.len()))
            .unwrap_or(self.editable.map_actions.actions.len());
        self.editable.map_actions.actions.insert(insert_at, new_rec);
        self.map_actions_ui.selected_action = Some(insert_at);
        self.map_actions_ui.pending_point_pick = None;
        self.commit_map_actions_edit(format!("Add Map Action #{new_id}"), before, actions);
        insert_at
    }

    pub fn map_actions_duplicate_selected(
        &mut self,
        actions: &mut Vec<MeshUiAction>,
    ) -> Option<usize> {
        let sel = self.map_actions_ui.selected_action?;
        let before = self.editable.map_actions.clone();
        let dup = duplicate_action_record(&self.editable.map_actions, sel)?;
        let dup_id = dup.identifier;
        let insert_at = (sel + 1).min(self.editable.map_actions.actions.len());
        self.editable.map_actions.actions.insert(insert_at, dup);
        self.map_actions_ui.selected_action = Some(insert_at);
        self.map_actions_ui.pending_point_pick = None;
        self.commit_map_actions_edit(format!("Duplicate Map Action #{dup_id}"), before, actions);
        Some(insert_at)
    }

    pub fn map_actions_delete_selected(&mut self, actions: &mut Vec<MeshUiAction>) -> bool {
        let Some(sel) = self.map_actions_ui.selected_action else {
            return false;
        };
        if sel >= self.editable.map_actions.actions.len() {
            return false;
        }
        let before = self.editable.map_actions.clone();
        let removed = self.editable.map_actions.actions.remove(sel);
        let new_len = self.editable.map_actions.actions.len();
        self.map_actions_ui.selected_action = if new_len == 0 {
            None
        } else {
            Some(sel.min(new_len - 1))
        };
        self.map_actions_ui.pending_point_pick = None;
        self.commit_map_actions_edit(
            format!("Delete Map Action #{}", removed.identifier),
            before,
            actions,
        )
    }

    pub fn map_actions_move_selected(
        &mut self,
        delta: isize,
        actions: &mut Vec<MeshUiAction>,
    ) -> bool {
        let Some(sel) = self.map_actions_ui.selected_action else {
            return false;
        };
        let len = self.editable.map_actions.actions.len();
        if sel >= len || delta == 0 {
            return false;
        }
        let target = sel as isize + delta;
        if target < 0 || target >= len as isize {
            return false;
        }
        let target = target as usize;
        let before = self.editable.map_actions.clone();
        self.editable.map_actions.actions.swap(sel, target);
        self.map_actions_ui.selected_action = Some(target);
        self.map_actions_ui.pending_point_pick = None;
        self.commit_map_actions_edit("Reorder Map Actions", before, actions)
    }

    pub fn map_actions_adjust_indent(
        &mut self,
        delta: i32,
        actions: &mut Vec<MeshUiAction>,
    ) -> bool {
        let Some(sel) = self.map_actions_ui.selected_action else {
            return false;
        };
        let Some(act) = self.editable.map_actions.actions.get(sel) else {
            return false;
        };
        let next = (i32::from(act.field_1c) + delta).clamp(0, 16) as u16;
        if next == act.field_1c {
            return false;
        }
        let before = self.editable.map_actions.clone();
        self.editable.map_actions.actions[sel].field_1c = next;
        let label = if delta > 0 {
            "Indent Map Action"
        } else {
            "Outdent Map Action"
        };
        self.commit_map_actions_edit(label, before, actions)
    }

    pub fn apply_picked_map_point(
        &mut self,
        col: f32,
        row: f32,
        elev_world: f32,
        keep_picking: bool,
        actions: &mut Vec<MeshUiAction>,
    ) -> bool {
        let Some(mut pick) = self.map_actions_ui.pending_point_pick else {
            return false;
        };
        let x = (col * WORLD_UNITS_SCALE).round() as i32;
        let y = (row * WORLD_UNITS_SCALE).round() as i32;
        let z = (elev_world * WORLD_UNITS_SCALE).round() as i32;

        let before = self.editable.map_actions.clone();
        let Some(action) = self.editable.map_actions.actions.get_mut(pick.action_idx) else {
            self.map_actions_ui.pending_point_pick = None;
            return false;
        };
        let action_id = action.identifier;
        let Some(param) = action.parameters.get_mut(pick.param_idx) else {
            self.map_actions_ui.pending_point_pick = None;
            return false;
        };
        let field_str = format_fourcc_editable(param.name);

        if param.count < 0 {
            param.count = 0;
            param.values.clear();
        }

        match param.kind {
            13 => {
                if let Some(ei) = pick.elem_idx
                    && ei * 2 + 1 < param.values.len()
                {
                    param.values[ei * 2] = x;
                    param.values[ei * 2 + 1] = y;
                } else {
                    param.values.extend_from_slice(&[x, y]);
                    param.count = (param.values.len() / 2).min(i16::MAX as usize) as i16;
                }
                if keep_picking {
                    pick.elem_idx = None;
                    self.map_actions_ui.pending_point_pick = Some(pick);
                } else {
                    self.map_actions_ui.pending_point_pick = None;
                }
            }
            18 => {
                if let Some(ei) = pick.elem_idx
                    && ei * 3 + 2 < param.values.len()
                {
                    param.values[ei * 3] = x;
                    param.values[ei * 3 + 1] = y;
                    param.values[ei * 3 + 2] = z;
                } else {
                    param.values.extend_from_slice(&[x, y, z]);
                    param.count = (param.values.len() / 3).min(i16::MAX as usize) as i16;
                }
                if keep_picking {
                    pick.elem_idx = None;
                    self.map_actions_ui.pending_point_pick = Some(pick);
                } else {
                    self.map_actions_ui.pending_point_pick = None;
                }
            }
            14 => {
                if pick.rect_corner == 0 {
                    let elem_idx = if let Some(ei) = pick.elem_idx
                        && ei * 4 + 3 < param.values.len()
                    {
                        param.values[ei * 4] = x;
                        param.values[ei * 4 + 1] = y;
                        param.values[ei * 4 + 2] = x;
                        param.values[ei * 4 + 3] = y;
                        ei
                    } else {
                        let ei = param.values.len() / 4;
                        param.values.extend_from_slice(&[x, y, x, y]);
                        param.count = (param.values.len() / 4).min(i16::MAX as usize) as i16;
                        ei
                    };
                    pick.elem_idx = Some(elem_idx);
                    pick.rect_corner = 1;
                    self.map_actions_ui.pending_point_pick = Some(pick);
                } else {
                    if let Some(ei) = pick.elem_idx
                        && ei * 4 + 3 < param.values.len()
                    {
                        let x0 = param.values[ei * 4];
                        let y0 = param.values[ei * 4 + 1];
                        param.values[ei * 4] = x0.min(x);
                        param.values[ei * 4 + 1] = y0.min(y);
                        param.values[ei * 4 + 2] = x0.max(x);
                        param.values[ei * 4 + 3] = y0.max(y);
                    }
                    self.map_actions_ui.pending_point_pick = None;
                }
            }
            _ => {
                self.map_actions_ui.pending_point_pick = None;
                return false;
            }
        }

        self.commit_map_actions_edit(
            format!(
                "Picked map coordinate ({:.2}, {:.2}) for Action #{action_id} '{field_str}'",
                col, row
            ),
            before,
            actions,
        )
    }

    pub fn pending_pick_banner_text(&self) -> Option<String> {
        let pick = self.map_actions_ui.pending_point_pick?;
        let action = self.editable.map_actions.actions.get(pick.action_idx)?;
        let param = action.parameters.get(pick.param_idx)?;
        let field = format_fourcc_editable(param.name);
        let msg = match pick.kind {
            14 if pick.rect_corner == 0 => format!(
                "Pick Rect (1/2) — Click terrain for first corner of Action #{} '{field}' (Esc to cancel)",
                action.identifier
            ),
            14 => format!(
                "Pick Rect (2/2) — Click terrain for opposite corner of Action #{} '{field}' (Esc to cancel)",
                action.identifier
            ),
            18 => format!(
                "Pick 3D Point — Click terrain for Action #{} '{field}' (Shift+click to keep appending, Esc to cancel)",
                action.identifier
            ),
            _ => format!(
                "Pick 2D Point — Click terrain for Action #{} '{field}' (Shift+click to keep appending, Esc to cancel)",
                action.identifier
            ),
        };
        Some(msg)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_map_actions_editor(
        &mut self,
        ui: &mut egui::Ui,
        mesh_key: TagKey,
        project: &PluginProject,
        catalog: Option<&TagCatalog>,
        is_read_only: bool,
        in_window: bool,
        actions: &mut Vec<MeshUiAction>,
    ) {
        self.ensure_selected_action_valid();
        let palette = BallisticPalette::for_ui(ui);

        if let Some(deadline) = self.map_actions_ui.script_validate_at {
            let now = Instant::now();
            if now >= deadline {
                self.map_actions_ui.script_validate_at = None;
                self.validate_script();
            } else {
                ui.ctx().request_repaint_after(deadline - now);
            }
        }

        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Map Actions").strong());
            egui::Frame::new()
                .fill(palette.meta_badge_bg)
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin::symmetric(5, 1))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} action(s)",
                            self.editable.map_actions.actions.len()
                        ))
                        .small()
                        .color(palette.meta_badge_text),
                    );
                });
            ui.separator();

            if ui
                .selectable_label(
                    self.map_actions_ui.tab == MapActionsTab::Visual,
                    "Visual Editor",
                )
                .clicked()
            {
                self.map_actions_ui.tab = MapActionsTab::Visual;
            }
            let script_tab_label = if self.script_dirty {
                "Script Text *"
            } else {
                "Script Text"
            };
            if ui
                .selectable_label(
                    self.map_actions_ui.tab == MapActionsTab::ScriptText,
                    script_tab_label,
                )
                .clicked()
            {
                if !self.script_dirty {
                    self.script_text = decompile_map_actions(&self.editable.map_actions);
                    self.script_action_count = self.editable.map_actions.actions.len();
                    self.script_error = None;
                }
                self.map_actions_ui.tab = MapActionsTab::ScriptText;
            }
            ui.separator();

            if ui
                .add_enabled(!is_read_only, egui::Button::new("Import...").small())
                .clicked()
            {
                actions.push(MeshUiAction::ImportMapActions);
            }
            if ui.small_button("Export...").clicked() {
                actions.push(MeshUiAction::ExportMapActions);
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if in_window {
                    if ui.small_button("Dock").clicked() {
                        self.open_map_actions_docked();
                    }
                } else {
                    if ui.small_button("Close").clicked() {
                        self.close_map_actions();
                    }
                    if ui.small_button("Pop Out").clicked() {
                        self.open_map_actions_popout();
                    }
                    let size_lbl = if self.map_actions_ui.drawer_tall {
                        "Compact"
                    } else {
                        "Taller"
                    };
                    if ui.small_button(size_lbl).clicked() {
                        self.map_actions_ui.drawer_tall = !self.map_actions_ui.drawer_tall;
                    }
                }
            });
        });

        if is_read_only {
            ui.add_space(3.0);
            egui::Frame::new()
                .fill(palette.readonly_banner_bg)
                .stroke(Stroke::new(1.0, palette.readonly_banner_border))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin::symmetric(8, 3))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("Read-only mesh — browsing & export enabled.")
                                .small()
                                .strong()
                                .color(palette.readonly_banner_text),
                        );
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Copy Mesh to Active Plugin to Edit")
                                        .small()
                                        .strong()
                                        .color(palette.primary_btn_text),
                                )
                                .fill(palette.primary_btn_bg),
                            )
                            .clicked()
                        {
                            actions.push(MeshUiAction::CopyMeshToPlugin);
                        }
                    });
                });
        }

        ui.add_space(4.0);
        ui.separator();

        match self.map_actions_ui.tab {
            MapActionsTab::Visual => {
                self.render_visual_tab(ui, mesh_key, project, catalog, is_read_only, actions);
            }
            MapActionsTab::ScriptText => {
                self.render_script_tab(ui, is_read_only, actions);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_visual_tab(
        &mut self,
        ui: &mut egui::Ui,
        mesh_key: TagKey,
        project: &PluginProject,
        catalog: Option<&TagCatalog>,
        is_read_only: bool,
        actions: &mut Vec<MeshUiAction>,
    ) {
        let palette = BallisticPalette::for_ui(ui);
        let avail = ui.available_size();
        let total_w = avail.x.max(320.0);
        let total_h = avail.y.max(120.0);
        let gap = 8.0;
        let left_w = (total_w * 0.35).clamp(245.0, 340.0).min(total_w * 0.46);
        let right_w = (total_w - left_w - gap).max(160.0);

        let (container_rect, _) =
            ui.allocate_exact_size(Vec2::new(total_w, total_h), egui::Sense::hover());
        let base_clip = ui.clip_rect();
        let left_rect = egui::Rect::from_min_size(container_rect.min, Vec2::new(left_w, total_h));
        let right_rect = egui::Rect::from_min_size(
            egui::Pos2::new(left_rect.max.x + gap, container_rect.min.y),
            Vec2::new(right_w, total_h),
        );

        let dup_ids = duplicate_action_ids(&self.editable.map_actions);

        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(left_rect)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
            |ui| {
                ui.set_clip_rect(left_rect.intersect(base_clip));
                egui::Frame::new()
                    .fill(palette.panel_bg)
                    .stroke(Stroke::new(1.0, palette.panel_border))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::same(6))
                    .show(ui, |ui| {
                        let inner_w = (left_w - 14.0).max(120.0);
                        let inner_h = (total_h - 14.0).max(80.0);
                        ui.set_width(inner_w);
                        ui.set_min_size(Vec2::new(inner_w, inner_h));
                        ui.set_max_size(Vec2::new(inner_w, inner_h));

                        ui.horizontal(|ui| {
                            let filter_w = (inner_w - 42.0).max(70.0);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.map_actions_ui.filter_query)
                                    .hint_text("Filter name, ID, 4CC...")
                                    .desired_width(filter_w),
                            );
                            if ui
                                .add_enabled(
                                    !self.map_actions_ui.filter_query.is_empty(),
                                    egui::Button::new("x").small(),
                                )
                                .on_hover_text("Clear filter")
                                .clicked()
                            {
                                self.map_actions_ui.filter_query.clear();
                            }
                        });

                        let has_sel = self.map_actions_ui.selected_action.is_some();
                        let sel_idx = self.map_actions_ui.selected_action;
                        let count = self.editable.map_actions.actions.len();
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            ui.spacing_mut().button_padding = Vec2::new(4.0, 2.0);
                            if ui
                                .add_enabled(!is_read_only, egui::Button::new("+New").small())
                                .on_hover_text("Create a new map action")
                                .clicked()
                            {
                                self.map_actions_add_new(actions);
                            }
                            if ui
                                .add_enabled(
                                    !is_read_only && has_sel,
                                    egui::Button::new("Dup").small(),
                                )
                                .on_hover_text("Duplicate selected action")
                                .clicked()
                            {
                                self.map_actions_duplicate_selected(actions);
                            }
                            if ui
                                .add_enabled(
                                    !is_read_only && has_sel,
                                    egui::Button::new("Del").small(),
                                )
                                .on_hover_text("Delete selected action")
                                .clicked()
                            {
                                self.map_actions_delete_selected(actions);
                            }
                            let can_up = sel_idx.is_some_and(|i| i > 0);
                            let can_down = sel_idx.is_some_and(|i| i + 1 < count);
                            if ui
                                .add_enabled(
                                    !is_read_only && can_up,
                                    egui::Button::new("Up").small(),
                                )
                                .on_hover_text("Move action up")
                                .clicked()
                            {
                                self.map_actions_move_selected(-1, actions);
                            }
                            if ui
                                .add_enabled(
                                    !is_read_only && can_down,
                                    egui::Button::new("Dn").small(),
                                )
                                .on_hover_text("Move action down")
                                .clicked()
                            {
                                self.map_actions_move_selected(1, actions);
                            }
                            if ui
                                .add_enabled(
                                    !is_read_only && has_sel,
                                    egui::Button::new(">").small(),
                                )
                                .on_hover_text("Indent action")
                                .clicked()
                            {
                                self.map_actions_adjust_indent(1, actions);
                            }
                            if ui
                                .add_enabled(
                                    !is_read_only && has_sel,
                                    egui::Button::new("<").small(),
                                )
                                .on_hover_text("Outdent action")
                                .clicked()
                            {
                                self.map_actions_adjust_indent(-1, actions);
                            }
                        });
                        ui.separator();

                        let needle = self.map_actions_ui.filter_query.trim().to_ascii_lowercase();
                        let list_h = ui.available_height().max(40.0);
                        egui::ScrollArea::vertical()
                            .id_salt(("map_actions_list", mesh_key.id.0))
                            .max_height(list_h)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                                if self.editable.map_actions.actions.is_empty() {
                                    ui.label(
                                        RichText::new("No map actions. Click '+ New' to add one.")
                                            .small()
                                            .color(palette.muted_text),
                                    );
                                    return;
                                }
                                let mut shown = 0usize;
                                for (idx, act) in
                                    self.editable.map_actions.actions.iter().enumerate()
                                {
                                    let name = action_display_name(act);
                                    let code = format_action_tag_code(act.tag);
                                    let id_str = act.identifier.to_string();
                                    if !needle.is_empty()
                                        && !name.to_ascii_lowercase().contains(&needle)
                                        && !code.to_ascii_lowercase().contains(&needle)
                                        && !id_str.contains(&needle)
                                    {
                                        continue;
                                    }
                                    shown += 1;
                                    let selected = self.map_actions_ui.selected_action == Some(idx);
                                    let indent_px = f32::from(act.field_1c.min(10)) * 12.0;
                                    let initially_active =
                                        (act.flags & MAP_ACTION_FLAG_INITIALLY_ACTIVE) != 0;
                                    let once =
                                        (act.flags & MAP_ACTION_FLAG_ACTIVATES_ONLY_ONCE) != 0;
                                    let is_dup = dup_ids.contains(&act.identifier);

                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        if indent_px > 0.0 {
                                            ui.add_space(indent_px);
                                            ui.label(
                                                RichText::new("└")
                                                    .small()
                                                    .color(palette.muted_text),
                                            );
                                        }
                                        if initially_active {
                                            ui.label(
                                                RichText::new("●")
                                                    .small()
                                                    .color(palette.status_ok_text),
                                            )
                                            .on_hover_text("Initially Active");
                                        }
                                        if once {
                                            ui.label(
                                                RichText::new("1x")
                                                    .small()
                                                    .color(palette.secondary_text),
                                            )
                                            .on_hover_text("Activates Only Once");
                                        }
                                        if is_dup {
                                            ui.label(
                                                RichText::new("!")
                                                    .small()
                                                    .strong()
                                                    .color(palette.status_warn_text),
                                            )
                                            .on_hover_text("Duplicate Action ID");
                                        }
                                        egui::Frame::new()
                                            .fill(palette.meta_badge_bg)
                                            .corner_radius(CornerRadius::same(3))
                                            .inner_margin(Margin::symmetric(4, 0))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(&code)
                                                        .small()
                                                        .monospace()
                                                        .color(palette.meta_badge_text),
                                                );
                                            });
                                        let trimmed_name = name.trim();
                                        let label_name = if trimmed_name.is_empty() {
                                            format!("[{}] (unnamed)", act.identifier)
                                        } else {
                                            format!("[{}] {trimmed_name}", act.identifier)
                                        };
                                        if ui
                                            .selectable_label(
                                                selected,
                                                RichText::new(label_name).small(),
                                            )
                                            .clicked()
                                        {
                                            self.map_actions_ui.selected_action = Some(idx);
                                        }
                                    });
                                }
                                if shown == 0 {
                                    ui.label(
                                        RichText::new("No actions match filter.")
                                            .small()
                                            .color(palette.muted_text),
                                    );
                                }
                            });
                    });
            },
        );

        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(right_rect)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
            |ui| {
                ui.set_clip_rect(right_rect.intersect(base_clip));
                egui::Frame::new()
                    .fill(palette.panel_bg)
                    .stroke(Stroke::new(1.0, palette.panel_border))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        let inner_w = (right_w - 18.0).max(140.0);
                        let inner_h = (total_h - 18.0).max(80.0);
                        ui.set_width(inner_w);
                        ui.set_min_size(Vec2::new(inner_w, inner_h));
                        ui.set_max_size(Vec2::new(inner_w, inner_h));

                        let Some(sel_idx) = self.map_actions_ui.selected_action else {
                            ui.centered_and_justified(|ui| {
                                ui.label(
                                    RichText::new(
                                        "Select an action on the left, or click '+ New' to create one.",
                                    )
                                    .color(palette.muted_text),
                                );
                            });
                            return;
                        };
                        if sel_idx >= self.editable.map_actions.actions.len() {
                            return;
                        }

                        self.render_selected_action_inspector(
                            ui,
                            mesh_key,
                            sel_idx,
                            &dup_ids,
                            project,
                            catalog,
                            is_read_only,
                            actions,
                        );
                    });
            },
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn render_selected_action_inspector(
        &mut self,
        ui: &mut egui::Ui,
        mesh_key: TagKey,
        sel_idx: usize,
        dup_ids: &HashSet<u16>,
        project: &PluginProject,
        catalog: Option<&TagCatalog>,
        is_read_only: bool,
        actions: &mut Vec<MeshUiAction>,
    ) {
        let palette = BallisticPalette::for_ui(ui);
        let before_snapshot = self.editable.map_actions.clone();
        let mut edit_label: Option<String> = None;
        let mut jump_to_action_id: Option<u16> = None;
        let mut select_markers_in_3d: Option<(i16, Vec<i32>)> = None;

        let action_summary_list: Vec<(usize, u16, String, String)> = self
            .editable
            .map_actions
            .actions
            .iter()
            .enumerate()
            .map(|(i, a)| {
                (
                    i,
                    a.identifier,
                    action_display_name(a),
                    format_action_tag_code(a.tag),
                )
            })
            .collect();

        let scroll_h = ui.available_height().max(60.0);
        let content_w = (ui.available_width() - 14.0).max(160.0);
        egui::ScrollArea::vertical()
            .id_salt(("map_action_inspector_scroll", mesh_key.id.0))
            .max_height(scroll_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(content_w);
                ui.set_max_width(content_w);
                egui::Frame::new()
                    .fill(palette.card_bg)
                    .stroke(Stroke::new(1.0, palette.card_border))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        let card_w = (content_w - 18.0).max(140.0);
                        ui.set_width(card_w);
                        ui.set_max_width(card_w);
                        let act = &mut self.editable.map_actions.actions[sel_idx];

                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("Name:").small().strong());
                            let mut name_text = action_display_name(act);
                            let name_resp = ui.add_enabled(
                                !is_read_only,
                                egui::TextEdit::singleline(&mut name_text)
                                    .hint_text("(unnamed action)")
                                    .desired_width(180.0f32.min((card_w - 140.0).max(100.0))),
                            );
                            if name_resp.changed() {
                                set_action_name(act, &name_text);
                                edit_label = Some("Rename Map Action".to_owned());
                            }

                            ui.separator();
                            ui.label(RichText::new("ID:").small().strong());
                            if ui
                                .add_enabled(
                                    !is_read_only,
                                    egui::DragValue::new(&mut act.identifier).range(0..=u16::MAX),
                                )
                                .changed()
                            {
                                edit_label = Some("Edit Action ID".to_owned());
                            }
                            if act.identifier == 0 {
                                ui.label(
                                    RichText::new("ID 0 (free slot)")
                                        .small()
                                        .color(palette.status_warn_text),
                                );
                            } else if dup_ids.contains(&act.identifier) {
                                ui.label(
                                    RichText::new("Duplicate ID!")
                                        .small()
                                        .strong()
                                        .color(palette.status_warn_text),
                                );
                            }
                        });

                        ui.add_space(4.0);

                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("Type:").small().strong());
                            let current_type_str = action_type_display(act.tag);
                            ui.add_enabled_ui(!is_read_only, |ui| {
                                egui::ComboBox::from_id_salt((
                                    "ma_action_type_combo",
                                    mesh_key.id.0,
                                    sel_idx,
                                ))
                                .selected_text(&current_type_str)
                                .width(156.0)
                                .show_ui(ui, |ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(
                                            &mut self.map_actions_ui.action_type_filter,
                                        )
                                        .hint_text("Filter type or 4CC...")
                                        .desired_width(175.0),
                                    );
                                    let q = self
                                        .map_actions_ui
                                        .action_type_filter
                                        .trim()
                                        .to_ascii_lowercase();
                                    ui.separator();
                                    egui::ScrollArea::vertical()
                                        .max_height(220.0)
                                        .show(ui, |ui| {
                                            for item in KNOWN_ACTION_TYPES {
                                                if !q.is_empty()
                                                    && !item.code.contains(&q)
                                                    && !item.label.to_ascii_lowercase().contains(&q)
                                                {
                                                    continue;
                                                }
                                                let row = format!("{} — {}", item.code, item.label);
                                                if ui
                                                    .selectable_label(act.tag == item.tag, row)
                                                    .clicked()
                                                {
                                                    act.tag = item.tag;
                                                    edit_label =
                                                        Some("Change Action Type".to_owned());
                                                }
                                            }
                                        });
                                });

                                let mut custom_code = format_action_tag_code(act.tag);
                                let code_resp = ui
                                    .add(
                                        egui::TextEdit::singleline(&mut custom_code)
                                            .desired_width(48.0)
                                            .char_limit(4)
                                            .hint_text("4CC"),
                                    )
                                    .on_hover_text("Custom 4CC action type (or 'none')");
                                if code_resp.changed() {
                                    if custom_code.eq_ignore_ascii_case("none") {
                                        if act.tag != u32::MAX {
                                            act.tag = u32::MAX;
                                            edit_label = Some("Change Action Type".to_owned());
                                        }
                                    } else if let Ok(fcc) = validate_fourcc_input(&custom_code) {
                                        let next = u32::from_be_bytes(fcc.0);
                                        if act.tag != next {
                                            act.tag = next;
                                            edit_label = Some("Change Action Type".to_owned());
                                        }
                                    }
                                }
                            });

                            ui.separator();
                            ui.label(RichText::new("Deactivates:").small().strong());
                            ui.add_enabled_ui(!is_read_only, |ui| {
                                egui::ComboBox::from_id_salt((
                                    "ma_deactivates_combo",
                                    mesh_key.id.0,
                                    sel_idx,
                                ))
                                .selected_text(deactivates_label(act.kind))
                                .width(126.0)
                                .show_ui(ui, |ui| {
                                    for &(val, label) in DEACTIVATES_OPTIONS {
                                        if ui.selectable_label(act.kind == val, label).clicked() {
                                            act.kind = val;
                                            edit_label =
                                                Some("Change Deactivation Mode".to_owned());
                                        }
                                    }
                                });
                            });
                        });

                        ui.add_space(4.0);

                        ui.horizontal_wrapped(|ui| {
                            ui.add_enabled_ui(!is_read_only, |ui| {
                                for &(bit, label) in &[
                                    (MAP_ACTION_FLAG_INITIALLY_ACTIVE, "Initially Active"),
                                    (MAP_ACTION_FLAG_ACTIVATES_ONLY_ONCE, "Activates Only Once"),
                                    (MAP_ACTION_FLAG_NO_INITIAL_DELAY, "No Initial Delay"),
                                    (MAP_ACTION_FLAG_ONLY_INITIAL_DELAY, "Only Initial Delay"),
                                ] {
                                    let mut on = (act.flags & bit) != 0;
                                    if ui.checkbox(&mut on, label).changed() {
                                        if on {
                                            act.flags |= bit;
                                        } else {
                                            act.flags &= !bit;
                                        }
                                        edit_label = Some("Toggle Action Flag".to_owned());
                                    }
                                }
                            });
                            let extra_bits = act.flags & !ACTION_KNOWN_FLAG_MASK;
                            if extra_bits != 0 {
                                ui.label(
                                    RichText::new(format!("Extra flags: {extra_bits:#x}"))
                                        .small()
                                        .monospace()
                                        .color(palette.muted_text),
                                );
                            }
                        });

                        ui.add_space(4.0);

                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("Delay:").small().strong());
                            if ui
                                .add_enabled(
                                    !is_read_only,
                                    egui::DragValue::new(&mut act.delay).speed(1.0),
                                )
                                .changed()
                            {
                                edit_label = Some("Edit Action Delay".to_owned());
                            }
                            ui.label(
                                RichText::new(format!(
                                    "({:.2}s)",
                                    act.delay as f32 / TICKS_PER_SECOND
                                ))
                                .small()
                                .color(palette.muted_text),
                            );

                            ui.separator();
                            ui.label(RichText::new("Range:").small().strong());
                            if ui
                                .add_enabled(
                                    !is_read_only,
                                    egui::DragValue::new(&mut act.delay_range).speed(1.0),
                                )
                                .changed()
                            {
                                edit_label = Some("Edit Action Delay Range".to_owned());
                            }
                            ui.label(
                                RichText::new(format!(
                                    "({:.2}s)",
                                    act.delay_range as f32 / TICKS_PER_SECOND
                                ))
                                .small()
                                .color(palette.muted_text),
                            );

                            ui.separator();
                            ui.label(RichText::new("Trigger Time:").small().strong());
                            if ui
                                .add_enabled(
                                    !is_read_only,
                                    egui::DragValue::new(&mut act.time).speed(1.0),
                                )
                                .changed()
                            {
                                edit_label = Some("Edit Action Trigger Time".to_owned());
                            }

                            ui.separator();
                            ui.label(RichText::new("Indent:").small().strong());
                            if ui
                                .add_enabled(
                                    !is_read_only,
                                    egui::DragValue::new(&mut act.field_1c).range(0..=16),
                                )
                                .changed()
                            {
                                edit_label = Some("Edit Action Indent".to_owned());
                            }
                        });
                    });

                ui.add_space(6.0);

                let act_tag = self.editable.map_actions.actions[sel_idx].tag;
                let param_count = self.editable.map_actions.actions[sel_idx].parameters.len();
                let mut add_param_req: Option<(i16, FourCC)> = None;

                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("Parameters ({param_count})")).strong());
                    ui.add_enabled_ui(!is_read_only, |ui| {
                        ui.menu_button("+ Add Parameter", |ui| {
                            let presets = action_type_presets(act_tag);
                            ui.label(
                                RichText::new(format!(
                                    "Presets for '{}'",
                                    format_action_tag_code(act_tag)
                                ))
                                .small()
                                .strong()
                                .color(palette.secondary_text),
                            );
                            for preset in presets {
                                let kw = parameter_kind_keyword(preset.kind).unwrap_or("?");
                                let fcc = FourCC(preset.field);
                                let text = format!("'{fcc}'  ({kw}) — {}", preset.label);
                                if ui.button(text).clicked() {
                                    add_param_req = Some((preset.kind, fcc));
                                    ui.close();
                                }
                            }
                            ui.separator();
                            ui.menu_button("Chaining & Lifecycle", |ui| {
                                for preset in CHAINING_PARAM_PRESETS {
                                    let fcc = FourCC(preset.field);
                                    let text = format!("'{fcc}' — {}", preset.label);
                                    if ui.button(text).clicked() {
                                        add_param_req = Some((preset.kind, fcc));
                                        ui.close();
                                    }
                                }
                            });
                            ui.menu_button("By Type (0..=22)", |ui| {
                                egui::ScrollArea::vertical()
                                    .max_height(260.0)
                                    .show(ui, |ui| {
                                        for k in 0..=22i16 {
                                            let kw = parameter_kind_keyword(k).unwrap_or("?");
                                            let text = format!(
                                                "{k:2}: {kw} — {}",
                                                parameter_kind_label(k)
                                            );
                                            if ui.button(text).clicked() {
                                                add_param_req = Some((k, FourCC(*b"para")));
                                                ui.close();
                                            }
                                        }
                                    });
                            });
                        });

                        if ui
                            .selectable_label(self.map_actions_ui.custom_param_open, "+ Custom...")
                            .clicked()
                        {
                            self.map_actions_ui.custom_param_open =
                                !self.map_actions_ui.custom_param_open;
                        }
                    });
                });

                if !is_read_only && self.map_actions_ui.custom_param_open {
                    ui.add_space(4.0);
                    egui::Frame::new()
                        .fill(palette.card_bg)
                        .stroke(Stroke::new(1.0, palette.card_border))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Kind:").small());
                                egui::ComboBox::from_id_salt(("ma_custom_kind", mesh_key.id.0))
                                    .selected_text(format!(
                                        "{}: {}",
                                        self.map_actions_ui.custom_param_kind,
                                        parameter_kind_label(self.map_actions_ui.custom_param_kind)
                                    ))
                                    .width(185.0)
                                    .show_ui(ui, |ui| {
                                        for k in 0..=22i16 {
                                            let label = format!(
                                                "{k}: {} ({})",
                                                parameter_kind_keyword(k).unwrap_or("?"),
                                                parameter_kind_label(k)
                                            );
                                            ui.selectable_value(
                                                &mut self.map_actions_ui.custom_param_kind,
                                                k,
                                                label,
                                            );
                                        }
                                    });
                                ui.label(RichText::new("Field 4CC:").small());
                                ui.add(
                                    egui::TextEdit::singleline(
                                        &mut self.map_actions_ui.custom_param_field,
                                    )
                                    .desired_width(52.0)
                                    .char_limit(4)
                                    .hint_text("para"),
                                );
                                let valid_fcc =
                                    validate_fourcc_input(&self.map_actions_ui.custom_param_field);
                                if ui
                                    .add_enabled(
                                        valid_fcc.is_ok(),
                                        egui::Button::new("Add").small(),
                                    )
                                    .clicked()
                                    && let Ok(fcc) = valid_fcc
                                {
                                    add_param_req =
                                        Some((self.map_actions_ui.custom_param_kind, fcc));
                                    self.map_actions_ui.custom_param_open = false;
                                }
                            });
                        });
                }

                if let Some((kind, field)) = add_param_req {
                    self.editable.map_actions.actions[sel_idx]
                        .parameters
                        .push(default_parameter(kind, field));
                    edit_label = Some(format!("Add Parameter '{field}'"));
                }

                ui.add_space(4.0);

                let mut move_param: Option<(usize, isize)> = None;
                let mut delete_param: Option<usize> = None;
                let total_params = self.editable.map_actions.actions[sel_idx].parameters.len();

                if total_params == 0 {
                    ui.label(
                        RichText::new("No parameters on this action. Use '+ Add Parameter' above.")
                            .small()
                            .color(palette.muted_text),
                    );
                }

                for p_idx in 0..total_params {
                    ui.push_id(("ma_param_row", sel_idx, p_idx), |ui| {
                        egui::Frame::new()
                            .fill(palette.card_bg)
                            .stroke(Stroke::new(1.0, palette.card_border))
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(Margin::same(6))
                            .show(ui, |ui| {
                                let pcard_w = (content_w - 14.0).max(140.0);
                                ui.set_width(pcard_w);
                                ui.set_max_width(pcard_w);
                                let (p_kind, p_name, p_count) = {
                                    let p = &self.editable.map_actions.actions[sel_idx].parameters
                                        [p_idx];
                                    (p.kind, p.name, p.count)
                                };
                                let kw = parameter_kind_keyword(p_kind).unwrap_or("unknown");

                                ui.horizontal_wrapped(|ui| {
                                    egui::Frame::new()
                                        .fill(palette.meta_badge_bg)
                                        .corner_radius(CornerRadius::same(3))
                                        .inner_margin(Margin::symmetric(5, 1))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(kw)
                                                    .small()
                                                    .monospace()
                                                    .color(palette.meta_badge_text),
                                            )
                                            .on_hover_text(format!(
                                                "Kind {p_kind}: {}",
                                                parameter_kind_label(p_kind)
                                            ));
                                        });

                                    let mut field_str = format_fourcc_editable(p_name);
                                    if ui
                                        .add_enabled(
                                            !is_read_only,
                                            egui::TextEdit::singleline(&mut field_str)
                                                .desired_width(48.0)
                                                .char_limit(4),
                                        )
                                        .changed()
                                        && let Ok(fcc) = validate_fourcc_input(&field_str)
                                    {
                                        self.editable.map_actions.actions[sel_idx].parameters
                                            [p_idx]
                                            .name = fcc;
                                        edit_label = Some("Rename Parameter Field".to_owned());
                                    }

                                    if p_count < 0 {
                                        ui.label(
                                            RichText::new(format!("empty({p_count})"))
                                                .small()
                                                .color(palette.muted_text),
                                        );
                                        if ui
                                            .add_enabled(
                                                !is_read_only,
                                                egui::Button::new("Init List").small(),
                                            )
                                            .clicked()
                                        {
                                            let p = &mut self.editable.map_actions.actions[sel_idx]
                                                .parameters[p_idx];
                                            p.count = 0;
                                            p.values.clear();
                                            edit_label = Some("Initialize Parameter".to_owned());
                                        }
                                    } else {
                                        ui.label(
                                            RichText::new(format!("[{p_count}]"))
                                                .small()
                                                .color(palette.muted_text),
                                        );
                                    }

                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.spacing_mut().item_spacing.x = 3.0;
                                            if ui
                                                .add_enabled(
                                                    !is_read_only,
                                                    egui::Button::new("Del").small(),
                                                )
                                                .clicked()
                                            {
                                                delete_param = Some(p_idx);
                                            }
                                            if ui
                                                .add_enabled(
                                                    !is_read_only && p_idx + 1 < total_params,
                                                    egui::Button::new("Down").small(),
                                                )
                                                .clicked()
                                            {
                                                move_param = Some((p_idx, 1));
                                            }
                                            if ui
                                                .add_enabled(
                                                    !is_read_only && p_idx > 0,
                                                    egui::Button::new("Up").small(),
                                                )
                                                .clicked()
                                            {
                                                move_param = Some((p_idx, -1));
                                            }
                                        },
                                    );
                                });

                                ui.add_space(3.0);

                                let param_changed = self.render_parameter_values(
                                    ui,
                                    mesh_key,
                                    sel_idx,
                                    p_idx,
                                    &action_summary_list,
                                    project,
                                    catalog,
                                    is_read_only,
                                    &mut jump_to_action_id,
                                    &mut select_markers_in_3d,
                                    actions,
                                );
                                if let Some(lbl) = param_changed {
                                    edit_label = Some(lbl);
                                }
                            });
                    });
                    ui.add_space(4.0);
                }

                if let Some((idx, delta)) = move_param {
                    let target = (idx as isize + delta) as usize;
                    if target < self.editable.map_actions.actions[sel_idx].parameters.len() {
                        self.editable.map_actions.actions[sel_idx]
                            .parameters
                            .swap(idx, target);
                        edit_label = Some("Reorder Parameter".to_owned());
                    }
                }
                if let Some(idx) = delete_param
                    && idx < self.editable.map_actions.actions[sel_idx].parameters.len()
                {
                    let removed = self.editable.map_actions.actions[sel_idx]
                        .parameters
                        .remove(idx);
                    self.map_actions_ui.pending_point_pick = None;
                    edit_label = Some(format!("Delete Parameter '{}'", removed.name));
                }
            });

        if let Some(label) = edit_label {
            self.commit_map_actions_edit(label, before_snapshot, actions);
        }

        if let Some(target_id) = jump_to_action_id {
            if let Some(target_idx) = self
                .editable
                .map_actions
                .actions
                .iter()
                .position(|a| a.identifier == target_id)
            {
                self.map_actions_ui.selected_action = Some(target_idx);
                actions.push(MeshUiAction::StatusMessage(format!(
                    "Jumped to Action #{target_id}"
                )));
            } else {
                actions.push(MeshUiAction::StatusMessage(format!(
                    "Action #{target_id} not found on mesh"
                )));
            }
        }

        if let Some((kind, vals)) = select_markers_in_3d {
            let found = find_mesh_marker_indices_for_param(&self.editable, kind, &vals);
            let n = found.len();
            self.selected_markers = found;
            self.tool = MeshEditTool::BandMarkers;
            actions.push(MeshUiAction::StatusMessage(format!(
                "Selected {n} referenced marker(s) in 3D viewport"
            )));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_parameter_values(
        &mut self,
        ui: &mut egui::Ui,
        mesh_key: TagKey,
        action_idx: usize,
        param_idx: usize,
        action_summaries: &[(usize, u16, String, String)],
        project: &PluginProject,
        catalog: Option<&TagCatalog>,
        is_read_only: bool,
        jump_to_action_id: &mut Option<u16>,
        select_markers_in_3d: &mut Option<(i16, Vec<i32>)>,
        actions: &mut Vec<MeshUiAction>,
    ) -> Option<String> {
        let palette = BallisticPalette::for_ui(ui);
        let p_kind = self.editable.map_actions.actions[action_idx].parameters[param_idx].kind;
        let action_id = self.editable.map_actions.actions[action_idx].identifier;
        let mut changed_label: Option<String> = None;

        match p_kind {
            0 => {
                let param =
                    &mut self.editable.map_actions.actions[action_idx].parameters[param_idx];
                let num_vals = param.values.len();
                let mut remove_idx = None;
                ui.horizontal_wrapped(|ui| {
                    for (ei, val) in param.values.iter_mut().enumerate() {
                        let mut flag_on = *val != 0;
                        if ui
                            .add_enabled(
                                !is_read_only,
                                egui::Checkbox::new(&mut flag_on, format!("#{ei}")),
                            )
                            .changed()
                        {
                            *val = i32::from(flag_on);
                            changed_label = Some("Edit Flag Parameter".to_owned());
                        }
                        if !is_read_only && num_vals > 1 && ui.small_button("x").clicked() {
                            remove_idx = Some(ei);
                        }
                    }
                    if ui
                        .add_enabled(!is_read_only, egui::Button::new("+").small())
                        .on_hover_text("Add flag element")
                        .clicked()
                    {
                        add_default_element(param);
                        changed_label = Some("Add Flag Element".to_owned());
                    }
                });
                if let Some(ei) = remove_idx {
                    remove_element_at(param, ei);
                    changed_label = Some("Remove Flag Element".to_owned());
                }
            }
            1 => {
                let param =
                    &mut self.editable.map_actions.actions[action_idx].parameters[param_idx];
                let mut text = decode_string_param(param);
                if ui
                    .add_enabled(
                        !is_read_only,
                        egui::TextEdit::singleline(&mut text)
                            .desired_width(f32::INFINITY)
                            .hint_text("MacRoman text..."),
                    )
                    .changed()
                {
                    encode_string_param(param, &text);
                    changed_label = Some("Edit String Parameter".to_owned());
                }
            }
            2 | 15 | 16 | 17 | 19 | 20 | 21 => {
                let preferred_ty = parameter_marker_type(p_kind);
                let has_selected_markers = !self.selected_markers.is_empty();
                let mut use_selected = false;
                let mut add_marker_id: Option<i16> = None;
                let mut add_manual = false;

                let current_values = self.editable.map_actions.actions[action_idx].parameters
                    [param_idx]
                    .values
                    .clone();

                let mut available_markers: Vec<(i16, String)> = Vec::new();
                let mut seen_ids = HashSet::new();
                for m in &self.editable.mesh.markers {
                    if m.marker_id == 0 || !seen_ids.insert(m.marker_id) {
                        continue;
                    }
                    if preferred_ty.is_some_and(|ty| m.marker_type != ty) {
                        continue;
                    }
                    let desc =
                        resolve_marker_label(&self.editable, p_kind, m.marker_id, project, catalog)
                            .unwrap_or_else(|| palette_type_label(m.marker_type).to_owned());
                    available_markers.push((m.marker_id, desc));
                }
                available_markers.sort_by_key(|(id, _)| *id);

                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            !is_read_only && has_selected_markers,
                            egui::Button::new("+ Use Selected Markers").small(),
                        )
                        .clicked()
                    {
                        use_selected = true;
                    }
                    if ui
                        .add_enabled(
                            !current_values.is_empty(),
                            egui::Button::new("Select in 3D").small(),
                        )
                        .clicked()
                    {
                        *select_markers_in_3d = Some((p_kind, current_values.clone()));
                    }
                    if !is_read_only && !available_markers.is_empty() {
                        egui::ComboBox::from_id_salt((
                            "ma_add_marker",
                            mesh_key.id.0,
                            action_idx,
                            param_idx,
                        ))
                        .selected_text("+ From Mesh...")
                        .width(145.0)
                        .show_ui(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(200.0)
                                .show(ui, |ui| {
                                    for (mid, desc) in &available_markers {
                                        if ui
                                            .selectable_label(false, format!("[{mid}] {desc}"))
                                            .clicked()
                                        {
                                            add_marker_id = Some(*mid);
                                        }
                                    }
                                });
                        });
                    }
                    if ui
                        .add_enabled(!is_read_only, egui::Button::new("+ ID").small())
                        .clicked()
                    {
                        add_manual = true;
                    }
                });

                let mut remove_idx = None;
                let mut edited_vals = current_values;
                let mut val_edited = false;
                for (ei, val) in edited_vals.iter_mut().enumerate() {
                    let mut mid = *val as i16;
                    let resolved =
                        resolve_marker_label(&self.editable, p_kind, mid, project, catalog);
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!is_read_only, egui::DragValue::new(&mut mid))
                            .changed()
                        {
                            *val = i32::from(mid);
                            val_edited = true;
                        }
                        match resolved {
                            Some(info) => {
                                ui.label(RichText::new(info).small().color(palette.secondary_text));
                            }
                            None => {
                                ui.label(
                                    RichText::new("(not placed on mesh)")
                                        .small()
                                        .color(palette.muted_text),
                                );
                            }
                        }
                        if !is_read_only && ui.small_button("x").clicked() {
                            remove_idx = Some(ei);
                        }
                    });
                }

                if val_edited {
                    self.editable.map_actions.actions[action_idx].parameters[param_idx].values =
                        edited_vals;
                    changed_label = Some("Edit Marker Reference".to_owned());
                }
                if let Some(ei) = remove_idx {
                    remove_element_at(
                        &mut self.editable.map_actions.actions[action_idx].parameters[param_idx],
                        ei,
                    );
                    changed_label = Some("Remove Marker Reference".to_owned());
                }
                if let Some(mid) = add_marker_id {
                    let p =
                        &mut self.editable.map_actions.actions[action_idx].parameters[param_idx];
                    if p.count < 0 {
                        p.count = 0;
                        p.values.clear();
                    }
                    let v = i32::from(mid);
                    if !p.values.contains(&v) {
                        p.values.push(v);
                        p.count = p.values.len().min(i16::MAX as usize) as i16;
                        changed_label = Some(format!("Add Marker #{mid}"));
                    }
                }
                if add_manual {
                    add_default_element(
                        &mut self.editable.map_actions.actions[action_idx].parameters[param_idx],
                    );
                    changed_label = Some("Add Marker ID".to_owned());
                }
                if use_selected {
                    let selected_copy = self.selected_markers.clone();
                    let mut param_copy =
                        self.editable.map_actions.actions[action_idx].parameters[param_idx].clone();
                    let (added, skipped_zero) = append_selected_markers_to_param(
                        &self.editable,
                        &selected_copy,
                        &mut param_copy,
                    );
                    if added > 0 {
                        self.editable.map_actions.actions[action_idx].parameters[param_idx] =
                            param_copy;
                        changed_label = Some(format!("Added {added} selected marker(s)"));
                    } else if skipped_zero > 0 {
                        actions.push(MeshUiAction::StatusMessage(format!(
                            "Skipped {skipped_zero} selected marker(s) with marker_id 0"
                        )));
                    } else {
                        actions.push(MeshUiAction::StatusMessage(
                            "Selected marker(s) are already in this parameter".to_owned(),
                        ));
                    }
                }
            }
            3 => {
                let param =
                    &mut self.editable.map_actions.actions[action_idx].parameters[param_idx];
                let mut remove_idx = None;
                let mut add_ref: Option<u16> = None;

                if !is_read_only {
                    ui.horizontal_wrapped(|ui| {
                        let filter_id = ui.make_persistent_id((
                            "ma_action_ref_filter",
                            mesh_key.id.0,
                            action_id,
                            param_idx,
                        ));
                        let mut ref_filter = ui
                            .ctx()
                            .data_mut(|d| d.get_temp::<String>(filter_id).unwrap_or_default());
                        egui::ComboBox::from_id_salt((
                            "ma_add_action_ref",
                            mesh_key.id.0,
                            action_id,
                            param_idx,
                        ))
                        .selected_text("+ Add Action Ref...")
                        .width(190.0)
                        .show_ui(ui, |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut ref_filter)
                                    .hint_text("Filter actions...")
                                    .desired_width(175.0),
                            );
                            let q = ref_filter.trim().to_ascii_lowercase();
                            ui.separator();
                            egui::ScrollArea::vertical()
                                .max_height(200.0)
                                .show(ui, |ui| {
                                    for (_, id, name, code) in action_summaries {
                                        if !q.is_empty()
                                            && !name.to_ascii_lowercase().contains(&q)
                                            && !code.to_ascii_lowercase().contains(&q)
                                            && !id.to_string().contains(&q)
                                        {
                                            continue;
                                        }
                                        let display = if name.is_empty() {
                                            format!("[{id}] (unnamed) ('{code}')")
                                        } else {
                                            format!("[{id}] {name} ('{code}')")
                                        };
                                        if ui.selectable_label(false, display).clicked() {
                                            add_ref = Some(*id);
                                        }
                                    }
                                });
                        });
                        ui.ctx().data_mut(|d| d.insert_temp(filter_id, ref_filter));

                        if ui.small_button("+ Manual").clicked() {
                            add_default_element(param);
                            changed_label = Some("Add Action Reference".to_owned());
                        }
                    });
                }

                for (ei, val) in param.values.iter_mut().enumerate() {
                    let mut ref_id = param_value_to_action_id(*val);
                    let resolved = action_summaries
                        .iter()
                        .find(|(_, id, _, _)| *id == ref_id)
                        .map(|(_, _, name, code)| {
                            if name.is_empty() {
                                format!("(unnamed) ('{code}')")
                            } else {
                                format!("{name} ('{code}')")
                            }
                        });
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!is_read_only, egui::DragValue::new(&mut ref_id))
                            .changed()
                        {
                            *val = action_id_to_param_value(ref_id);
                            changed_label = Some("Edit Action Reference".to_owned());
                        }
                        match resolved {
                            Some(desc) => {
                                ui.label(RichText::new(desc).small().color(palette.secondary_text));
                                if ui.small_button("Jump").clicked() {
                                    *jump_to_action_id = Some(ref_id);
                                }
                            }
                            None => {
                                ui.label(
                                    RichText::new("(missing action)")
                                        .small()
                                        .color(palette.status_warn_text),
                                );
                            }
                        }
                        if !is_read_only && ui.small_button("x").clicked() {
                            remove_idx = Some(ei);
                        }
                    });
                }

                if let Some(id) = add_ref {
                    if param.count < 0 {
                        param.count = 0;
                        param.values.clear();
                    }
                    param.values.push(action_id_to_param_value(id));
                    param.count = param.values.len().min(i16::MAX as usize) as i16;
                    changed_label = Some(format!("Add Action Ref #{id}"));
                }
                if let Some(ei) = remove_idx {
                    remove_element_at(param, ei);
                    changed_label = Some("Remove Action Reference".to_owned());
                }
            }
            4 => {
                let param =
                    &mut self.editable.map_actions.actions[action_idx].parameters[param_idx];
                let mut remove_idx = None;
                ui.horizontal_wrapped(|ui| {
                    for (ei, val) in param.values.iter_mut().enumerate() {
                        let mut deg = angle_raw_to_deg(*val);
                        if ui
                            .add_enabled(
                                !is_read_only,
                                egui::DragValue::new(&mut deg)
                                    .speed(1.0)
                                    .range(-360.0..=720.0)
                                    .suffix("°"),
                            )
                            .changed()
                        {
                            *val = angle_deg_to_raw(deg);
                            changed_label = Some("Edit Angle Parameter".to_owned());
                        }
                        if !is_read_only && ui.small_button("x").clicked() {
                            remove_idx = Some(ei);
                        }
                    }
                    if ui
                        .add_enabled(!is_read_only, egui::Button::new("+").small())
                        .clicked()
                    {
                        add_default_element(param);
                        changed_label = Some("Add Angle Element".to_owned());
                    }
                });
                if let Some(ei) = remove_idx {
                    remove_element_at(param, ei);
                    changed_label = Some("Remove Angle Element".to_owned());
                }
            }
            5 => {
                let param =
                    &mut self.editable.map_actions.actions[action_idx].parameters[param_idx];
                let mut remove_idx = None;
                ui.horizontal_wrapped(|ui| {
                    for (ei, val) in param.values.iter_mut().enumerate() {
                        if ui
                            .add_enabled(!is_read_only, egui::DragValue::new(val).speed(1.0))
                            .changed()
                        {
                            changed_label = Some("Edit Integer Parameter".to_owned());
                        }
                        if !is_read_only && ui.small_button("x").clicked() {
                            remove_idx = Some(ei);
                        }
                    }
                    if ui
                        .add_enabled(!is_read_only, egui::Button::new("+").small())
                        .clicked()
                    {
                        add_default_element(param);
                        changed_label = Some("Add Integer Element".to_owned());
                    }
                });
                if let Some(ei) = remove_idx {
                    remove_element_at(param, ei);
                    changed_label = Some("Remove Integer Element".to_owned());
                }
            }
            6 => {
                let param =
                    &mut self.editable.map_actions.actions[action_idx].parameters[param_idx];
                let mut remove_idx = None;
                ui.horizontal_wrapped(|ui| {
                    for (ei, val) in param.values.iter_mut().enumerate() {
                        let mut wu = *val as f32 / WORLD_UNITS_SCALE;
                        if ui
                            .add_enabled(
                                !is_read_only,
                                egui::DragValue::new(&mut wu).speed(0.1).suffix(" wu"),
                            )
                            .changed()
                        {
                            *val = (wu * WORLD_UNITS_SCALE).round() as i32;
                            changed_label = Some("Edit Distance Parameter".to_owned());
                        }
                        if !is_read_only && ui.small_button("x").clicked() {
                            remove_idx = Some(ei);
                        }
                    }
                    if ui
                        .add_enabled(!is_read_only, egui::Button::new("+").small())
                        .clicked()
                    {
                        add_default_element(param);
                        changed_label = Some("Add Distance Element".to_owned());
                    }
                });
                if let Some(ei) = remove_idx {
                    remove_element_at(param, ei);
                    changed_label = Some("Remove Distance Element".to_owned());
                }
            }
            7 => {
                let param =
                    &mut self.editable.map_actions.actions[action_idx].parameters[param_idx];
                let mut remove_idx = None;
                ui.horizontal_wrapped(|ui| {
                    for (ei, val) in param.values.iter_mut().enumerate() {
                        let mut code = format_action_tag_code(*val as u32);
                        if ui
                            .add_enabled(
                                !is_read_only,
                                egui::TextEdit::singleline(&mut code)
                                    .desired_width(50.0)
                                    .char_limit(4),
                            )
                            .changed()
                        {
                            if code.eq_ignore_ascii_case("none") {
                                *val = u32::MAX as i32;
                                changed_label = Some("Edit Field Parameter".to_owned());
                            } else if let Ok(fcc) = validate_fourcc_input(&code) {
                                *val = u32::from_be_bytes(fcc.0) as i32;
                                changed_label = Some("Edit Field Parameter".to_owned());
                            }
                        }
                        if !is_read_only && ui.small_button("x").clicked() {
                            remove_idx = Some(ei);
                        }
                    }
                    if ui
                        .add_enabled(!is_read_only, egui::Button::new("+").small())
                        .clicked()
                    {
                        add_default_element(param);
                        changed_label = Some("Add Field Element".to_owned());
                    }
                });
                if let Some(ei) = remove_idx {
                    remove_element_at(param, ei);
                    changed_label = Some("Remove Field Element".to_owned());
                }
            }
            8 => {
                let param =
                    &mut self.editable.map_actions.actions[action_idx].parameters[param_idx];
                let mut remove_idx = None;
                ui.horizontal_wrapped(|ui| {
                    for (ei, val) in param.values.iter_mut().enumerate() {
                        let mut f = *val as f32 / FIXED_SCALE;
                        if ui
                            .add_enabled(!is_read_only, egui::DragValue::new(&mut f).speed(0.05))
                            .changed()
                        {
                            *val = (f * FIXED_SCALE).round() as i32;
                            changed_label = Some("Edit Fixed Parameter".to_owned());
                        }
                        if !is_read_only && ui.small_button("x").clicked() {
                            remove_idx = Some(ei);
                        }
                    }
                    if ui
                        .add_enabled(!is_read_only, egui::Button::new("+").small())
                        .clicked()
                    {
                        add_default_element(param);
                        changed_label = Some("Add Fixed Element".to_owned());
                    }
                });
                if let Some(ei) = remove_idx {
                    remove_element_at(param, ei);
                    changed_label = Some("Remove Fixed Element".to_owned());
                }
            }
            9..=12 | 22 => {
                let group = parameter_tag_group(p_kind).unwrap_or(FourCC(*b"proj"));
                let param =
                    &mut self.editable.map_actions.actions[action_idx].parameters[param_idx];
                let mut remove_idx = None;
                for (ei, val) in param.values.iter_mut().enumerate() {
                    let raw_u32 = *val as u32;
                    let mut opt_fcc = if raw_u32 == u32::MAX || raw_u32 == 0 {
                        None
                    } else {
                        Some(FourCC(raw_u32.to_be_bytes()))
                    };
                    let salt = format!("ma_tag_{}_{}_{}_{}", mesh_key.id, action_id, param_idx, ei);
                    ui.horizontal_wrapped(|ui| {
                        if render_tag_picker(
                            ui,
                            &salt,
                            &format!("#{ei}"),
                            &mut opt_fcc,
                            &[group],
                            project,
                            catalog,
                            is_read_only,
                        ) {
                            *val =
                                opt_fcc.map_or(u32::MAX as i32, |f| u32::from_be_bytes(f.0) as i32);
                            changed_label = Some("Edit Tag Parameter".to_owned());
                        }
                        if !is_read_only && ui.small_button("x").clicked() {
                            remove_idx = Some(ei);
                        }
                    });
                }
                if ui
                    .add_enabled(!is_read_only, egui::Button::new("+ Add Tag").small())
                    .clicked()
                {
                    add_default_element(param);
                    changed_label = Some("Add Tag Element".to_owned());
                }
                if let Some(ei) = remove_idx {
                    remove_element_at(param, ei);
                    changed_label = Some("Remove Tag Element".to_owned());
                }
            }
            13 | 14 | 18 => {
                let has_selected_markers = !self.selected_markers.is_empty();
                let picking_this = self
                    .map_actions_ui
                    .pending_point_pick
                    .is_some_and(|pk| pk.action_idx == action_idx && pk.param_idx == param_idx);
                let mut use_marker_pos = false;
                let mut add_elem = false;
                let mut remove_idx = None;

                ui.horizontal_wrapped(|ui| {
                    let pick_label = if picking_this {
                        "Cancel Pick"
                    } else if p_kind == 14 {
                        "Pick Rect on Map"
                    } else {
                        "Pick on Map"
                    };
                    if ui
                        .add_enabled(
                            !is_read_only,
                            egui::Button::selectable(picking_this, pick_label).small(),
                        )
                        .clicked()
                    {
                        if picking_this {
                            self.map_actions_ui.pending_point_pick = None;
                        } else {
                            self.map_actions_ui.pending_point_pick = Some(MapActionsPointPick {
                                action_idx,
                                param_idx,
                                elem_idx: None,
                                rect_corner: 0,
                                kind: p_kind,
                            });
                        }
                    }
                    if ui
                        .add_enabled(
                            !is_read_only && has_selected_markers,
                            egui::Button::new("+ Selected Marker Pos").small(),
                        )
                        .clicked()
                    {
                        use_marker_pos = true;
                    }
                    if ui
                        .add_enabled(!is_read_only, egui::Button::new("+ Add").small())
                        .clicked()
                    {
                        add_elem = true;
                    }
                });

                let param =
                    &mut self.editable.map_actions.actions[action_idx].parameters[param_idx];
                let scalars = MapActionParameter::scalars_per_element(p_kind);
                let n_elems = param.values.len() / scalars.max(1);
                for ei in 0..n_elems {
                    let base = ei * scalars;
                    let is_picking_elem =
                        self.map_actions_ui.pending_point_pick.is_some_and(|pk| {
                            pk.action_idx == action_idx
                                && pk.param_idx == param_idx
                                && pk.elem_idx == Some(ei)
                        });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!("#{ei}"))
                                .small()
                                .color(palette.muted_text),
                        );
                        let labels: &[&str] = match p_kind {
                            13 => &["X", "Y"],
                            18 => &["X", "Y", "Z"],
                            14 => &["X0", "Y0", "X1", "Y1"],
                            _ => &[],
                        };
                        for (c_idx, &axis_lbl) in labels.iter().enumerate() {
                            ui.label(RichText::new(axis_lbl).small());
                            let mut wu = param.values[base + c_idx] as f32 / WORLD_UNITS_SCALE;
                            if ui
                                .add_enabled(
                                    !is_read_only,
                                    egui::DragValue::new(&mut wu).speed(0.1),
                                )
                                .changed()
                            {
                                param.values[base + c_idx] =
                                    (wu * WORLD_UNITS_SCALE).round() as i32;
                                changed_label = Some("Edit World Coordinate".to_owned());
                            }
                        }
                        if !is_read_only {
                            if ui
                                .add(egui::Button::selectable(is_picking_elem, "Pick").small())
                                .on_hover_text("Click 3D terrain to set this coordinate")
                                .clicked()
                            {
                                self.map_actions_ui.pending_point_pick = if is_picking_elem {
                                    None
                                } else {
                                    Some(MapActionsPointPick {
                                        action_idx,
                                        param_idx,
                                        elem_idx: Some(ei),
                                        rect_corner: 0,
                                        kind: p_kind,
                                    })
                                };
                            }
                            if ui.small_button("x").clicked() {
                                remove_idx = Some(ei);
                            }
                        }
                    });
                }

                if let Some(ei) = remove_idx {
                    remove_element_at(param, ei);
                    self.map_actions_ui.pending_point_pick = None;
                    changed_label = Some("Remove Coordinate".to_owned());
                }
                if add_elem {
                    add_default_element(param);
                    changed_label = Some("Add Coordinate".to_owned());
                }
                if use_marker_pos {
                    let selected_copy = self.selected_markers.clone();
                    let mut param_copy =
                        self.editable.map_actions.actions[action_idx].parameters[param_idx].clone();
                    let added = append_selected_marker_pos_to_param(
                        &self.editable,
                        &selected_copy,
                        &mut param_copy,
                    );
                    if added > 0 {
                        self.editable.map_actions.actions[action_idx].parameters[param_idx] =
                            param_copy;
                        changed_label = Some(format!("Added {added} coordinate(s) from marker(s)"));
                    }
                }
            }
            _ => {
                ui.label(
                    RichText::new(format!("Unsupported parameter kind {p_kind}"))
                        .small()
                        .color(palette.status_warn_text),
                );
            }
        }

        changed_label
    }

    fn render_script_tab(
        &mut self,
        ui: &mut egui::Ui,
        is_read_only: bool,
        actions: &mut Vec<MeshUiAction>,
    ) {
        let palette = BallisticPalette::for_ui(ui);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !is_read_only && self.script_error.is_none(),
                    egui::Button::new("Apply to Mesh").small(),
                )
                .clicked()
            {
                self.map_actions_ui.script_validate_at = None;
                match self.apply_script_to_mesh() {
                    Ok(scope) => {
                        self.ensure_selected_action_valid();
                        actions.push(MeshUiAction::PersistAndSync {
                            scope,
                            status: format!(
                                "Applied {} map action(s) to mesh",
                                self.script_action_count
                            ),
                        });
                    }
                    Err(err) => {
                        actions.push(MeshUiAction::StatusMessage(format!(
                            "Script compile error: {err}"
                        )));
                    }
                }
            }
            if ui.small_button("Reload from Mesh").clicked() {
                self.map_actions_ui.script_validate_at = None;
                self.reload_script_from_mesh();
            }
            if ui.small_button("Validate").clicked() {
                self.map_actions_ui.script_validate_at = None;
                self.validate_script();
            }
            ui.separator();
            if let Some(err) = &self.script_error {
                ui.label(
                    RichText::new(format!("Error: {err}"))
                        .small()
                        .color(palette.status_error_text),
                );
            } else {
                let dirty_tag = if self.script_dirty {
                    " (unapplied edits)"
                } else {
                    ""
                };
                let color = if self.script_dirty {
                    palette.status_warn_text
                } else {
                    palette.status_ok_text
                };
                ui.label(
                    RichText::new(format!(
                        "Valid: {} action(s){dirty_tag}",
                        self.script_action_count
                    ))
                    .small()
                    .color(color),
                );
            }
        });
        ui.add_space(4.0);
        let max_h = ui.available_height().max(80.0);
        egui::ScrollArea::vertical()
            .id_salt("map_actions_script_scroll")
            .max_height(max_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let edit = egui::TextEdit::multiline(&mut self.script_text)
                    .code_editor()
                    .desired_width(f32::INFINITY)
                    .desired_rows(12);
                let resp = ui.add_enabled(!is_read_only, edit);
                if resp.changed() {
                    self.script_dirty = true;
                    if self.script_text.len() <= SCRIPT_DEBOUNCE_THRESHOLD {
                        self.map_actions_ui.script_validate_at = None;
                        self.validate_script();
                    } else {
                        self.map_actions_ui.script_validate_at =
                            Some(Instant::now() + SCRIPT_DEBOUNCE_DELAY);
                        ui.ctx().request_repaint_after(SCRIPT_DEBOUNCE_DELAY);
                    }
                } else if resp.lost_focus() && self.map_actions_ui.script_validate_at.is_some() {
                    self.map_actions_ui.script_validate_at = None;
                    self.validate_script();
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh_edit::{cmd_add_palette, cmd_place_marker, make_palette_entry};

    fn make_session_with_markers() -> MeshEditorSession {
        let mut editable = M3EditableMesh::new_flat(1, 1).expect("flat 1x1 mesh");
        let unit_pal = make_palette_entry(MarkerPaletteEntry::TYPE_UNIT, FourCC(*b"myrm"), 0, 0, 0);
        let (pal_idx, _) = cmd_add_palette(&mut editable, unit_pal);
        let _ = cmd_place_marker(&mut editable, pal_idx, 10.5, 14.25);
        let _ = cmd_place_marker(&mut editable, pal_idx, 20.0, 22.5);
        let scen_pal =
            make_palette_entry(MarkerPaletteEntry::TYPE_SCENERY, FourCC(*b"tree"), -1, 0, 0);
        let (scen_pal_idx, _) = cmd_add_palette(&mut editable, scen_pal);
        let _ = cmd_place_marker(&mut editable, scen_pal_idx, 5.0, 6.0);
        let bytes = editable.to_bytes().expect("serialize base mesh");
        MeshEditorSession::from_bytes(&bytes).expect("create session")
    }

    #[test]
    fn crud_add_duplicate_reorder_indent_delete_and_undo_redo() {
        let mut session = make_session_with_markers();
        let mut ui_actions = Vec::new();

        let idx0 = session.map_actions_add_new(&mut ui_actions);
        assert_eq!(idx0, 0);
        assert_eq!(session.editable.map_actions.actions.len(), 1);
        assert_eq!(session.editable.map_actions.actions[0].identifier, 1);
        assert_eq!(
            action_display_name(&session.editable.map_actions.actions[0]),
            "New Action"
        );
        assert!(session.script_text.contains("action 1 none"));

        let idx1 = session
            .map_actions_duplicate_selected(&mut ui_actions)
            .expect("duplicate action");
        assert_eq!(idx1, 1);
        assert_eq!(session.editable.map_actions.actions.len(), 2);
        assert_eq!(session.editable.map_actions.actions[1].identifier, 2);
        assert_eq!(
            action_display_name(&session.editable.map_actions.actions[1]),
            "New Action (Copy)"
        );

        assert!(session.map_actions_adjust_indent(1, &mut ui_actions));
        assert_eq!(session.editable.map_actions.actions[1].field_1c, 1);
        assert!(session.map_actions_adjust_indent(1, &mut ui_actions));
        assert_eq!(session.editable.map_actions.actions[1].field_1c, 2);
        assert!(session.map_actions_adjust_indent(-1, &mut ui_actions));
        assert_eq!(session.editable.map_actions.actions[1].field_1c, 1);

        assert!(session.map_actions_move_selected(-1, &mut ui_actions));
        assert_eq!(session.map_actions_ui.selected_action, Some(0));
        assert_eq!(session.editable.map_actions.actions[0].identifier, 2);
        assert_eq!(session.editable.map_actions.actions[1].identifier, 1);

        assert!(session.map_actions_delete_selected(&mut ui_actions));
        assert_eq!(session.editable.map_actions.actions.len(), 1);
        assert_eq!(session.editable.map_actions.actions[0].identifier, 1);

        session.run_undo(&mut ui_actions);
        assert_eq!(session.editable.map_actions.actions.len(), 2);
        assert_eq!(session.editable.map_actions.actions[0].identifier, 2);

        session.run_redo(&mut ui_actions);
        assert_eq!(session.editable.map_actions.actions.len(), 1);
        assert_eq!(session.editable.map_actions.actions[0].identifier, 1);
    }

    #[test]
    fn unique_id_allocation_and_duplicate_detection() {
        let mut ma = MeshMapActions::default();
        assert_eq!(next_unique_action_id(&ma), 1);

        let mut a1 = make_new_action(&ma);
        a1.identifier = u16::MAX;
        ma.actions.push(a1.clone());
        assert_eq!(next_unique_action_id(&ma), 1);

        let mut a2 = make_new_action(&ma);
        a2.identifier = 1;
        ma.actions.push(a2.clone());
        assert_eq!(next_unique_action_id(&ma), 2);

        ma.actions.push(a2);
        let dups = duplicate_action_ids(&ma);
        assert!(dups.contains(&1));
        assert!(!dups.contains(&u16::MAX));
    }

    #[test]
    fn action_name_mac_roman_sync_and_removal() {
        let mut rec = make_new_action(&MeshMapActions::default());
        set_action_name(&mut rec, "Ghøls Patrol");
        assert_eq!(action_display_name(&rec), "Ghøls Patrol");
        let name_param = rec
            .parameters
            .iter()
            .find(|p| p.kind == 1 && p.name == FourCC(*b"name"))
            .expect("name param present");
        assert_eq!(*name_param.values.last().unwrap(), 0);
        assert_eq!(name_param.count as usize, name_param.values.len());

        set_action_name(&mut rec, "");
        assert_eq!(action_display_name(&rec), "");
        assert!(
            !rec.parameters
                .iter()
                .any(|p| p.kind == 1 && p.name == FourCC(*b"name"))
        );
    }

    #[test]
    fn all_23_parameter_kinds_edit_and_mesh_bytes_roundtrip() {
        let mut session = make_session_with_markers();
        let mut ui_actions = Vec::new();
        session.map_actions_add_new(&mut ui_actions);

        let before = session.editable.map_actions.clone();
        let act = &mut session.editable.map_actions.actions[0];
        act.tag = u32::from_be_bytes(*b"ctrl");
        act.kind = 2;
        act.flags = MAP_ACTION_FLAG_INITIALLY_ACTIVE | MAP_ACTION_FLAG_ACTIVATES_ONLY_ONCE | 0x0040;
        act.delay = 90;
        act.delay_range = 15;
        act.field_1c = 3;
        act.time = 120;
        act.parameters.clear();
        set_action_name(act, "All 23 Params");

        for kind in 0..=22i16 {
            let field_bytes = [
                b'p',
                b'0',
                b'0' + ((kind / 10) as u8),
                b'0' + ((kind % 10) as u8),
            ];
            let mut param = default_parameter(kind, FourCC(field_bytes));
            match kind {
                0 => {
                    add_default_element(&mut param);
                    param.values[1] = 0;
                }
                1 => encode_string_param(&mut param, "Hello Myth III"),
                2 | 15..=17 | 19..=21 => {
                    add_default_element(&mut param);
                    param.values[0] = 10001;
                }
                3 => {
                    add_default_element(&mut param);
                    param.values[0] = action_id_to_param_value(40000);
                    assert_eq!(param_value_to_action_id(param.values[0]), 40000);
                }
                4 => {
                    param.values[0] = angle_deg_to_raw(90.0);
                    assert!((angle_raw_to_deg(param.values[0]) - 90.0).abs() < 0.02);
                }
                5 => param.values[0] = -42,
                6 => param.values[0] = (3.5 * WORLD_UNITS_SCALE).round() as i32,
                7 => param.values[0] = u32::from_be_bytes(*b"wayp") as i32,
                8 => param.values[0] = (1.25 * FIXED_SCALE).round() as i32,
                9..=12 | 22 => param.values[0] = u32::from_be_bytes(*b"test") as i32,
                13 => param.values = vec![1024, 2048],
                14 => param.values = vec![512, 1024, 2048, 4096],
                18 => param.values = vec![512, 1024, 256],
                _ => {}
            }
            act.parameters.push(param);
        }

        assert!(session.commit_map_actions_edit("Set all 23 params", before, &mut ui_actions));

        let mesh_bytes = session
            .editable
            .to_bytes()
            .expect("serialize mesh with all 23 parameter kinds");
        let reparsed =
            MeshMapActions::from_mesh_bytes(&mesh_bytes).expect("reparse map actions from mesh");
        assert_eq!(reparsed.actions.len(), 1);
        let rt = &reparsed.actions[0];
        assert_eq!(rt.identifier, 1);
        assert_eq!(rt.tag, u32::from_be_bytes(*b"ctrl"));
        assert_eq!(rt.kind, 2);
        assert_eq!(
            rt.flags,
            MAP_ACTION_FLAG_INITIALLY_ACTIVE | MAP_ACTION_FLAG_ACTIVATES_ONLY_ONCE | 0x0040
        );
        assert_eq!(
            (rt.delay, rt.delay_range, rt.field_1c, rt.time),
            (90, 15, 3, 120)
        );
        assert_eq!(rt.parameters.len(), 24);
        assert_eq!(action_display_name(rt), "All 23 Params");
        for kind in 0..=22i16 {
            assert_eq!(rt.parameters[1 + kind as usize].kind, kind);
        }
    }

    #[test]
    fn marker_linking_and_viewport_point_picking_point2d_point3d_rect2d() {
        let mut session = make_session_with_markers();
        let mut ui_actions = Vec::new();
        session.map_actions_add_new(&mut ui_actions);

        let m0_id = session.editable.mesh.markers[0].marker_id;
        let m1_id = session.editable.mesh.markers[1].marker_id;
        assert!(m0_id != 0 && m1_id != 0);

        let project = PluginProject::new_empty();
        let label = resolve_marker_label(&session.editable, 2, m0_id, &project, None)
            .expect("resolve unit marker label");
        assert!(label.contains("Units"));
        assert!(label.contains("myrm"));

        let mut monster_param = default_parameter(2, FourCC(*b"subj"));
        session.selected_markers.insert(0);
        session.selected_markers.insert(1);
        let (added, skipped) = append_selected_markers_to_param(
            &session.editable,
            &session.selected_markers,
            &mut monster_param,
        );
        assert_eq!((added, skipped), (2, 0));
        assert_eq!(
            monster_param.values,
            vec![i32::from(m0_id), i32::from(m1_id)]
        );

        let found = find_mesh_marker_indices_for_param(&session.editable, 2, &monster_param.values);
        assert_eq!(found, HashSet::from([0usize, 1usize]));

        let mut p2_param = default_parameter(13, FourCC(*b"wayp"));
        p2_param.count = 0;
        p2_param.values.clear();
        let mut p3_param = default_parameter(18, FourCC(*b"dest"));
        p3_param.count = 0;
        p3_param.values.clear();
        let mut rect_param = default_parameter(14, FourCC(*b"rect"));
        rect_param.count = 0;
        rect_param.values.clear();

        assert_eq!(
            append_selected_marker_pos_to_param(
                &session.editable,
                &session.selected_markers,
                &mut p2_param
            ),
            2
        );
        assert_eq!(p2_param.count, 2);
        assert_eq!(p2_param.values[0], session.editable.mesh.markers[0].x);
        assert_eq!(p2_param.values[1], session.editable.mesh.markers[0].y);

        assert_eq!(
            append_selected_marker_pos_to_param(
                &session.editable,
                &session.selected_markers,
                &mut rect_param
            ),
            1
        );
        assert_eq!(rect_param.count, 1);

        session.editable.map_actions.actions[0]
            .parameters
            .push(p2_param);
        session.editable.map_actions.actions[0]
            .parameters
            .push(p3_param);
        session.editable.map_actions.actions[0]
            .parameters
            .push(rect_param);

        let p2_idx = session.editable.map_actions.actions[0].parameters.len() - 3;
        let p3_idx = p2_idx + 1;
        let rect_idx = p2_idx + 2;

        session.map_actions_ui.pending_point_pick = Some(MapActionsPointPick {
            action_idx: 0,
            param_idx: p2_idx,
            elem_idx: None,
            rect_corner: 0,
            kind: 13,
        });
        assert!(session.apply_picked_map_point(12.5, 16.25, 1.5, true, &mut ui_actions));
        assert!(session.map_actions_ui.pending_point_pick.is_some());
        let p2_vals = &session.editable.map_actions.actions[0].parameters[p2_idx].values;
        assert_eq!(p2_vals[p2_vals.len() - 2..], [6400, 8320]);

        session.map_actions_ui.pending_point_pick = Some(MapActionsPointPick {
            action_idx: 0,
            param_idx: p3_idx,
            elem_idx: None,
            rect_corner: 0,
            kind: 18,
        });
        assert!(session.apply_picked_map_point(4.0, 8.0, 2.5, false, &mut ui_actions));
        assert!(session.map_actions_ui.pending_point_pick.is_none());
        assert_eq!(
            session.editable.map_actions.actions[0].parameters[p3_idx].values,
            vec![2048, 4096, 1280]
        );

        session.map_actions_ui.pending_point_pick = Some(MapActionsPointPick {
            action_idx: 0,
            param_idx: rect_idx,
            elem_idx: None,
            rect_corner: 0,
            kind: 14,
        });
        assert!(session.apply_picked_map_point(20.0, 18.0, 0.0, false, &mut ui_actions));
        assert_eq!(
            session
                .map_actions_ui
                .pending_point_pick
                .unwrap()
                .rect_corner,
            1
        );
        assert!(session.apply_picked_map_point(10.0, 24.0, 0.0, false, &mut ui_actions));
        assert!(session.map_actions_ui.pending_point_pick.is_none());
        let rvals = &session.editable.map_actions.actions[0].parameters[rect_idx].values;
        assert_eq!(&rvals[rvals.len() - 4..], &[5120, 9216, 10240, 12288]);
    }
}
