use std::fmt::Write as _;
use std::path::Path;

use mandrake_net::game_kind::GameKind;
use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_sim::Simulation;
use mandrake_sim::engine_move::distance2d;
use mandrake_sim::engine_rng::EngineWorld;
use toml_edit::{DocumentMut, Item, Value};

use crate::commands::{
    FORMATION_LONG_LINE, FORMATION_LOOSE_LINE, FORMATION_SHORT_LINE, FORMATION_STAGGERED_LINE,
};
use crate::myth2::{Myth2EngineWorldView, Myth2WorldView};
use crate::roles::{RoleCache, UnitRole};
use crate::strategy::{
    GAME_TYPE_ASSASSIN, GAME_TYPE_BODY_COUNT, GAME_TYPE_FLAG_RALLY, GAME_TYPE_HUNTING,
    GAME_TYPE_LAST_MAN_ON_THE_HILL, GAME_TYPE_SCAVENGER_HUNT, GAME_TYPE_STEAL_THE_BACON,
    LMOTH_ENDGAME_TICKS, LookaheadOutcome, SquadGroup, SquadTask, WorldSnapshot,
};
use crate::terrain::{InfluenceGrid, MediaDepth, TerrainGrid};
use crate::world::BotWorldView;

pub const POLICY_Q8_ONE: i32 = 256;
pub const POLICY_FEATURES: usize = 20;
pub const POLICY_HIDDEN: usize = 24;
pub const POLICY_MACRO_ACTIONS: usize = 6;
pub const POLICY_FORMATIONS: usize = 4;
pub const POLICY_TARGET_FEATURES: usize = 8;
pub const POLICY_TASK_FEATURES: usize = 14;
pub const POLICY_TASK_HIDDEN: usize = 12;
pub const MASKED_LOGIT: i32 = i32::MIN / 4;

const RELU_CLAMP_Q8: i32 = 2_048;

pub const DEFAULT_TASK_W1: [[i16; POLICY_TASK_FEATURES]; POLICY_TASK_HIDDEN] = [
    [84, 149, 114, 1, -22, -5, 8, 4, -16, -8, 12, 37, 9, 29],
    [101, -6, -197, -13, 1, -6, 10, 13, -12, -15, 4, -6, -10, -8],
    [10, -4, -10, 181, -11, -5, 50, -1, 9, 0, -3, 7, -33, 34],
    [21, -5, -31, -175, -2, 10, -9, -6, -4, 17, -2, -16, -28, -4],
    [19, -18, -12, -18, -5, 170, 0, 27, 47, -5, -4, -4, -26, 11],
    [
        -10, 39, 33, 61, 51, -130, -60, 15, 14, 29, -24, -28, 40, -26,
    ],
    [-10, 38, 33, 58, 19, 8, 148, 13, 9, 30, -24, -26, 39, -27],
    [-1, -3, 6, 1, -13, -47, 54, 110, 117, -12, 12, 26, -33, 19],
    [8, 12, -2, 2, 1, 0, -9, -16, -108, -204, 8, 6, -2, -16],
    [4, -6, -3, -43, -16, -3, 56, -9, 93, 161, 20, 28, -27, 21],
    [-10, 40, 34, 58, 19, 52, -54, 14, 15, 28, 153, 165, -8, -27],
    [1, -6, 10, -54, -15, -27, 60, -7, 7, -22, 22, -41, 153, 76],
];

pub const DEFAULT_TASK_B1: [i32; POLICY_TASK_HIDDEN] = [
    -68_711, 1_161, -6_655, -13_752, -377, -4_019, 1_760, -14_754, -20_326, -9_034, 6_638, 9_417,
];

pub const DEFAULT_TASK_W2: [i16; POLICY_TASK_HIDDEN] =
    [75, -32, 92, -84, 48, -92, -92, 70, -64, 92, -92, 92];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MacroAction {
    DirectAdvance = 0,
    FlankMove = 1,
    HoldOrCrestPerch = 2,
    RetreatOrDisengage = 3,
    ContestObjective = 4,
    StageNearObjective = 5,
}

impl MacroAction {
    pub const ALL: [Self; POLICY_MACRO_ACTIONS] = [
        Self::DirectAdvance,
        Self::FlankMove,
        Self::HoldOrCrestPerch,
        Self::RetreatOrDisengage,
        Self::ContestObjective,
        Self::StageNearObjective,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn from_index(idx: usize) -> Option<Self> {
        match idx {
            0 => Some(Self::DirectAdvance),
            1 => Some(Self::FlankMove),
            2 => Some(Self::HoldOrCrestPerch),
            3 => Some(Self::RetreatOrDisengage),
            4 => Some(Self::ContestObjective),
            5 => Some(Self::StageNearObjective),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DirectAdvance => "direct_advance",
            Self::FlankMove => "flank_move",
            Self::HoldOrCrestPerch => "hold_or_crest_perch",
            Self::RetreatOrDisengage => "retreat_or_disengage",
            Self::ContestObjective => "contest_objective",
            Self::StageNearObjective => "stage_near_objective",
        }
    }

    pub const fn is_objective_action(self) -> bool {
        matches!(self, Self::ContestObjective | Self::StageNearObjective)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FormationChoice {
    ShortLine = 0,
    LongLine = 1,
    LooseLine = 2,
    StaggeredLine = 3,
}

impl FormationChoice {
    pub const ALL: [Self; POLICY_FORMATIONS] = [
        Self::ShortLine,
        Self::LongLine,
        Self::LooseLine,
        Self::StaggeredLine,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn from_index(idx: usize) -> Option<Self> {
        match idx {
            0 => Some(Self::ShortLine),
            1 => Some(Self::LongLine),
            2 => Some(Self::LooseLine),
            3 => Some(Self::StaggeredLine),
            _ => None,
        }
    }

    pub const fn from_formation_id(formation_id: i16) -> Option<Self> {
        match formation_id {
            FORMATION_SHORT_LINE => Some(Self::ShortLine),
            FORMATION_LONG_LINE => Some(Self::LongLine),
            FORMATION_LOOSE_LINE => Some(Self::LooseLine),
            FORMATION_STAGGERED_LINE => Some(Self::StaggeredLine),
            _ => None,
        }
    }

    pub const fn to_formation_id(self) -> i16 {
        match self {
            Self::ShortLine => FORMATION_SHORT_LINE,
            Self::LongLine => FORMATION_LONG_LINE,
            Self::LooseLine => FORMATION_LOOSE_LINE,
            Self::StaggeredLine => FORMATION_STAGGERED_LINE,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ShortLine => "short_line",
            Self::LongLine => "long_line",
            Self::LooseLine => "loose_line",
            Self::StaggeredLine => "staggered_line",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PolicyEvaluation {
    pub hidden: [i32; POLICY_HIDDEN],
    pub macro_logits: [i32; POLICY_MACRO_ACTIONS],
    pub formation_logits: [i32; POLICY_FORMATIONS],
    pub best_macro: MacroAction,
    pub best_formation: FormationChoice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TacticalPolicyNet {
    pub w1: [[i16; POLICY_FEATURES]; POLICY_HIDDEN],
    pub b1: [i32; POLICY_HIDDEN],
    pub macro_w: [[i16; POLICY_HIDDEN]; POLICY_MACRO_ACTIONS],
    pub macro_b: [i32; POLICY_MACRO_ACTIONS],
    pub form_w: [[i16; POLICY_HIDDEN]; POLICY_FORMATIONS],
    pub form_b: [i32; POLICY_FORMATIONS],
    pub target_w: [i16; POLICY_TARGET_FEATURES],
    pub task_w1: [[i16; POLICY_TASK_FEATURES]; POLICY_TASK_HIDDEN],
    pub task_b1: [i32; POLICY_TASK_HIDDEN],
    pub task_w2: [i16; POLICY_TASK_HIDDEN],
}

impl Default for TacticalPolicyNet {
    fn default() -> Self {
        Self::TRAINED_V3
    }
}

impl TacticalPolicyNet {
    pub const ZERO: Self = Self {
        w1: [[0; POLICY_FEATURES]; POLICY_HIDDEN],
        b1: [0; POLICY_HIDDEN],
        macro_w: [[0; POLICY_HIDDEN]; POLICY_MACRO_ACTIONS],
        macro_b: [0; POLICY_MACRO_ACTIONS],
        form_w: [[0; POLICY_HIDDEN]; POLICY_FORMATIONS],
        form_b: [0; POLICY_FORMATIONS],
        target_w: [0; POLICY_TARGET_FEATURES],
        task_w1: [[0; POLICY_TASK_FEATURES]; POLICY_TASK_HIDDEN],
        task_b1: [0; POLICY_TASK_HIDDEN],
        task_w2: [0; POLICY_TASK_HIDDEN],
    };

    pub const TRAINED_V3: Self = Self {
        w1: [
            [
                260, -105, 230, -1476, 1307, 171, -24, -1, 30, -57, 90, 8, -373, 687, -676, -658,
                3, -98, 204, -395,
            ],
            [
                563, -107, -465, -5, 256, 45, -32, -14, -8, 9, 18, -8, -784, -14, 16, 195, 324,
                133, -90, 155,
            ],
            [
                -19, 4, 11, -354, 417, -302, -7, -19, -57, 33, -22, -12, 247, -197, 32, -205, 154,
                70, -122, 393,
            ],
            [
                134, 172, 289, 377, -146, 28, 31, -54, -188, 24, -15, 8, -40, 392, -113, -677, -35,
                -158, 16, 298,
            ],
            [
                187, -257, -181, -191, -909, 80, 215, 15, 114, 203, -57, 68, -418, 359, 70, -533,
                -354, -276, 50, -993,
            ],
            [
                -30, -18, -102, 27, -106, -252, -22, 40, 20, -1, -25, -3, -97, 309, -8, -27, -239,
                307, -450, 48,
            ],
            [
                37, 81, -1, 201, -832, -18, -43, -53, 228, -26, -116, 58, 174, -819, 81, 232, 46,
                -196, 70, -270,
            ],
            [
                160, -25, 365, -204, -681, 81, 24, -43, -7, -39, -19, -5, 368, -966, -83, 193, -40,
                -4, 20, 28,
            ],
            [
                -6, 144, -18, 210, 365, -52, 373, 125, -58, 13, 55, -17, -49, 52, -261, -24, 38,
                -22, -38, -235,
            ],
            [
                -346, 81, 22, 195, -431, -112, 67, -145, 106, 26, 29, 17, -105, -35, -39, -260,
                -82, 420, 47, 297,
            ],
            [
                210, -161, 275, 11, -1207, 130, -89, 97, 45, -19, 203, 16, -362, 401, 202, 104,
                -462, -150, 361, -388,
            ],
            [
                -72, 32, 223, -2040, -819, 83, 87, -156, -2, -171, 25, 35, 273, -538, -540, 23,
                155, -163, -28, 205,
            ],
            [
                -9, -214, -25, 20, -752, -118, 50, -81, -7, -22, -5, 32, 159, -49, 74, -270, -145,
                634, 20, 272,
            ],
            [
                -50, -75, -253, -449, -1672, 56, 69, -10, -61, 16, -18, 38, 211, 12, 37, -398,
                -173, 162, 59, 154,
            ],
            [
                257, 79, -146, 154, 1040, 348, 24, 3, 63, 130, 72, 24, -365, -831, 471, -97, 71,
                234, -44, -346,
            ],
            [
                293, -81, -53, -345, -677, 70, -12, -11, -123, 92, 2, 28, 140, -781, -46, 780,
                -114, -11, -29, -106,
            ],
            [
                390, -45, -276, -701, -213, -349, -22, -94, -259, 97, 65, -8, -631, 116, 458, -151,
                -293, 130, 109, 380,
            ],
            [
                69, -37, -130, -133, -24, -80, 194, -42, 10, 31, -89, 70, -282, -204, -61, -196,
                -16, -825, 12, 141,
            ],
            [
                120, -79, 3, 57, 936, -286, 16, -32, -32, 67, -33, 4, 54, 656, 7, -151, -74, -153,
                -95, -84,
            ],
            [
                144, -34, 4, -37, 906, -511, 33, 21, -56, 22, -46, 8, -155, -180, -25, -217, 243,
                365, 54, -38,
            ],
            [
                -13, 31, 10, -68, -55, 436, 0, 7, -31, -17, -10, -9, -61, -33, -341, -112, 10, 19,
                27, -4093,
            ],
            [
                -183, 28, 26, 171, -205, -228, -192, 39, 34, -44, -28, -48, -9, 172, 139, 158, 45,
                295, -43, -270,
            ],
            [
                82, -17, -97, 36, 144, 159, 88, -49, 202, -46, 74, 12, -7, 183, -349, -68, 254,
                -189, -21, -1972,
            ],
            [
                40, -40, -125, 142, -85, 230, -15, -61, -59, 16, 72, -4, 145, 96, 148, 205, -259,
                254, 191, -181,
            ],
        ],
        b1: [
            -43564, -31162, -13285, 10794, 11798, 140, -93948, 20695, -12610, -14701, -7911,
            -53520, -94967, -10379, -27157, -109411, 22125, -49407, 52345, 40664, -60610, -89331,
            -48908, 5887,
        ],
        macro_w: [
            [
                57, -139, -138, 93, -21, 132, -13, 20, -132, 116, -46, -60, -177, 43, -55, 177,
                -160, 199, -202, 122, 229, -95, 47, 22,
            ],
            [
                2, -63, -31, 6, 39, 62, 52, -15, -101, 59, -76, 16, -164, 37, -129, 119, -153, 99,
                -37, 69, 171, 24, -21, 99,
            ],
            [
                90, -124, -42, -23, 149, 50, -125, -26, 56, 83, -76, 23, -140, -13, -71, 59, -99,
                -18, -101, 46, -37, 48, -11, 47,
            ],
            [
                127, -155, 10, -103, -212, 15, 35, -3, 2, 56, -133, -9, -10, -21, -112, 104, 150,
                -24, 16, 5, -1009, 30, -77, 35,
            ],
            [
                -189, 217, 158, 20, -63, -270, 46, -80, 36, -188, 92, 37, 369, -152, 260, -537, 59,
                31, 133, -306, 129, -33, -25, -59,
            ],
            [
                -84, 105, 106, 23, 84, -127, 93, -123, 21, -184, -25, 94, 124, -5, 179, -613, -327,
                -212, 121, -184, -90, -38, -60, -177,
            ],
        ],
        macro_b: [-21520, -53838, -117, 12170, 16606, 42051],
        form_w: [
            [
                -423, -238, 61, -27, -233, -13, -2, 206, -6, 29, 508, -208, -12, 117, -151, 88,
                -174, -4, 42, -99, 184, 140, 211, -4,
            ],
            [
                -63, 500, -132, -119, 390, -89, -290, 45, -2, 41, -152, 2, 6, -143, 100, 388, -188,
                86, 28, -37, -59, -119, -45, -201,
            ],
            [
                236, -536, -152, -130, -258, 76, 8, -222, -18, -37, -158, 202, 34, -7, 87, -255,
                374, -132, 84, 12, -141, -60, -158, 17,
            ],
            [
                210, 55, 78, 163, 75, 6, 128, -173, 33, -41, -540, 60, -34, -120, 47, -584, -1453,
                -84, -114, 28, -259, 44, -68, 187,
            ],
        ],
        form_b: [2246, 36247, 23680, -64305],
        target_w: [465, 663, 53, 311, 80, 901, 0, -94],
        task_w1: DEFAULT_TASK_W1,
        task_b1: DEFAULT_TASK_B1,
        task_w2: DEFAULT_TASK_W2,
    };

    pub const TFL_TRAINED_V3: Self = Self::TRAINED_V3;
    pub const M3_TRAINED_V3: Self = Self::TRAINED_V3;

    pub const fn default_for(game: GameKind) -> Self {
        match game {
            GameKind::Myth2 => Self::TRAINED_V3,
            GameKind::Tfl => Self::TFL_TRAINED_V3,
            GameKind::Myth3 => Self::M3_TRAINED_V3,
        }
    }

    pub fn evaluate(
        &self,
        features: &[i16; POLICY_FEATURES],
        has_objective_flag: bool,
    ) -> PolicyEvaluation {
        let mut hidden = [0i32; POLICY_HIDDEN];
        for h in 0..POLICY_HIDDEN {
            let mut acc = self.b1[h];
            for j in 0..POLICY_FEATURES {
                acc = acc.saturating_add(i32::from(self.w1[h][j]) * i32::from(features[j]));
            }
            hidden[h] = (acc >> 8).clamp(0, RELU_CLAMP_Q8);
        }

        let mut macro_logits = [0i32; POLICY_MACRO_ACTIONS];
        for a in 0..POLICY_MACRO_ACTIONS {
            let mut acc = self.macro_b[a];
            for (h, &hv) in hidden.iter().enumerate() {
                acc = acc.saturating_add(i32::from(self.macro_w[a][h]) * hv);
            }
            macro_logits[a] = acc >> 8;
        }
        if !has_objective_flag {
            macro_logits[MacroAction::ContestObjective.index()] = MASKED_LOGIT;
            macro_logits[MacroAction::StageNearObjective.index()] = MASKED_LOGIT;
        }

        let mut best_macro = MacroAction::DirectAdvance;
        let mut best_macro_score = macro_logits[0];
        for action in MacroAction::ALL.into_iter().skip(1) {
            let score = macro_logits[action.index()];
            if score > best_macro_score {
                best_macro_score = score;
                best_macro = action;
            }
        }

        let mut formation_logits = [0i32; POLICY_FORMATIONS];
        for f in 0..POLICY_FORMATIONS {
            let mut acc = self.form_b[f];
            for (h, &hv) in hidden.iter().enumerate() {
                acc = acc.saturating_add(i32::from(self.form_w[f][h]) * hv);
            }
            formation_logits[f] = acc >> 8;
        }

        let mut best_formation = FormationChoice::ShortLine;
        let mut best_form_score = formation_logits[0];
        for form in FormationChoice::ALL.into_iter().skip(1) {
            let score = formation_logits[form.index()];
            if score > best_form_score {
                best_form_score = score;
                best_formation = form;
            }
        }

        PolicyEvaluation {
            hidden,
            macro_logits,
            formation_logits,
            best_macro,
            best_formation,
        }
    }

    pub fn score_target(&self, target_features: &[i16; POLICY_TARGET_FEATURES]) -> i32 {
        let mut acc = 0i32;
        for k in 0..POLICY_TARGET_FEATURES {
            acc = acc.saturating_add(i32::from(self.target_w[k]) * i32::from(target_features[k]));
        }
        acc >> 8
    }

    pub fn score_task(&self, feats: &[i16; POLICY_TASK_FEATURES]) -> i32 {
        let mut hidden = [0i32; POLICY_TASK_HIDDEN];
        for h in 0..POLICY_TASK_HIDDEN {
            let mut acc = self.task_b1[h];
            for j in 0..POLICY_TASK_FEATURES {
                acc = acc.saturating_add(i32::from(self.task_w1[h][j]) * i32::from(feats[j]));
            }
            hidden[h] = (acc >> 8).clamp(0, RELU_CLAMP_Q8);
        }
        let mut out_acc = 0i32;
        for (h, &hv) in hidden.iter().enumerate() {
            out_acc = out_acc.saturating_add(i32::from(self.task_w2[h]) * hv);
        }
        out_acc >> 8
    }

    pub fn to_toml_string(&self) -> String {
        let mut out = String::with_capacity(8_192);
        out.push_str("version = 4\n");
        write_i16_matrix_toml(&mut out, "w1", &self.w1);
        write_i32_slice_toml(&mut out, "b1", &self.b1);
        write_i16_matrix_toml(&mut out, "macro_w", &self.macro_w);
        write_i32_slice_toml(&mut out, "macro_b", &self.macro_b);
        write_i16_matrix_toml(&mut out, "form_w", &self.form_w);
        write_i32_slice_toml(&mut out, "form_b", &self.form_b);
        write_i16_slice_toml(&mut out, "target_w", &self.target_w);
        write_i16_matrix_toml(&mut out, "task_w1", &self.task_w1);
        write_i32_slice_toml(&mut out, "task_b1", &self.task_b1);
        write_i16_slice_toml(&mut out, "task_w2", &self.task_w2);
        out
    }

    pub fn from_toml_str(raw: &str) -> Result<Self, String> {
        let doc = raw
            .parse::<DocumentMut>()
            .map_err(|e| format!("invalid tactical policy TOML: {e}"))?;
        let mut net = Self::ZERO;
        let mut seen_w1 = false;
        let mut seen_b1 = false;
        let mut seen_macro_w = false;
        let mut seen_macro_b = false;
        let mut seen_form_w = false;
        let mut seen_form_b = false;
        let mut seen_target_w = false;
        let mut seen_task_w1 = false;
        let mut seen_task_b1 = false;
        let mut seen_task_w2 = false;

        for (key, item) in doc.iter() {
            match key {
                "version" => {
                    let v = parse_toml_i32(key, item)?;
                    if !matches!(v, 3 | 4) {
                        return Err(format!("unsupported policy version {v} (expected 3 or 4)"));
                    }
                }
                "w1" => {
                    net.w1 = parse_i16_matrix(key, item)?;
                    seen_w1 = true;
                }
                "b1" => {
                    net.b1 = parse_i32_array(key, item)?;
                    seen_b1 = true;
                }
                "macro_w" => {
                    net.macro_w = parse_i16_matrix(key, item)?;
                    seen_macro_w = true;
                }
                "macro_b" => {
                    net.macro_b = parse_i32_array(key, item)?;
                    seen_macro_b = true;
                }
                "form_w" => {
                    net.form_w = parse_i16_matrix(key, item)?;
                    seen_form_w = true;
                }
                "form_b" => {
                    net.form_b = parse_i32_array(key, item)?;
                    seen_form_b = true;
                }
                "target_w" => {
                    net.target_w = parse_i16_array(key, item)?;
                    seen_target_w = true;
                }
                "task_w1" => {
                    net.task_w1 = parse_i16_matrix(key, item)?;
                    seen_task_w1 = true;
                }
                "task_b1" => {
                    net.task_b1 = parse_i32_array(key, item)?;
                    seen_task_b1 = true;
                }
                "task_w2" => {
                    net.task_w2 = parse_i16_array(key, item)?;
                    seen_task_w2 = true;
                }
                _ => return Err(format!("unknown tactical policy key {key:?}")),
            }
        }

        if !(seen_w1
            && seen_b1
            && seen_macro_w
            && seen_macro_b
            && seen_form_w
            && seen_form_b
            && seen_target_w)
        {
            return Err(String::from(
                "incomplete tactical policy TOML (missing one or more weight tables)",
            ));
        }

        match (seen_task_w1, seen_task_b1, seen_task_w2) {
            (true, true, true) => {}
            (false, false, false) => {
                net.task_w1 = DEFAULT_TASK_W1;
                net.task_b1 = DEFAULT_TASK_B1;
                net.task_w2 = DEFAULT_TASK_W2;
            }
            _ => {
                return Err(String::from(
                    "incomplete tactical policy TOML (partial task_* weight tables)",
                ));
            }
        }

        Ok(net)
    }

    pub fn load_toml(path: &Path) -> Result<Self, String> {
        let text = crate::read_bounded_toml_file(path)?;
        Self::from_toml_str(&text)
    }

    pub fn save_toml(&self, path: &Path) -> Result<(), String> {
        std::fs::write(path, self.to_toml_string())
            .map_err(|e| format!("failed writing {}: {e}", path.display()))
    }

    pub fn to_rust_const(&self, const_name: &str) -> String {
        let mut out = String::with_capacity(8_192);
        let _ = writeln!(out, "    pub const {const_name}: Self = Self {{");
        write_i16_matrix_rust(&mut out, "w1", &self.w1);
        write_i32_slice_rust(&mut out, "b1", &self.b1);
        write_i16_matrix_rust(&mut out, "macro_w", &self.macro_w);
        write_i32_slice_rust(&mut out, "macro_b", &self.macro_b);
        write_i16_matrix_rust(&mut out, "form_w", &self.form_w);
        write_i32_slice_rust(&mut out, "form_b", &self.form_b);
        write_i16_slice_rust(&mut out, "target_w", &self.target_w);
        write_i16_matrix_rust(&mut out, "task_w1", &self.task_w1);
        write_i32_slice_rust(&mut out, "task_b1", &self.task_b1);
        write_i16_slice_rust(&mut out, "task_w2", &self.task_w2);
        out.push_str("    };");
        out
    }
}

pub fn effective_game_type(sim: &Simulation) -> i16 {
    Myth2WorldView::new(sim).game_type()
}

pub fn select_primary_objective_flag_view<W: BotWorldView + ?Sized>(
    world: &W,
    bot_team: i16,
    army_center: (i32, i32),
) -> Option<((i32, i32), i16)> {
    let game_type = world.game_type();
    if matches!(
        game_type,
        GAME_TYPE_BODY_COUNT | GAME_TYPE_HUNTING | GAME_TYPE_ASSASSIN
    ) {
        return None;
    }
    let is_rally = matches!(game_type, GAME_TYPE_SCAVENGER_HUNT | GAME_TYPE_FLAG_RALLY);
    let mut best: Option<(i64, (i32, i32), i16)> = None;
    for idx in 0..world.objective_flag_count() {
        let Some(flag) = world.objective_flag(idx) else {
            continue;
        };
        if is_rally && flag.touched_by_team(bot_team) {
            continue;
        }
        let d = distance2d(
            flag.position.0 - army_center.0,
            flag.position.1 - army_center.1,
        );
        let held_bonus = if flag.holder_team == bot_team {
            1_500i64
        } else {
            0
        };
        let score = held_bonus - i64::from(d);
        if best.is_none_or(|(b, _, _)| score > b) {
            best = Some((score, flag.position, flag.holder_team));
        }
    }
    best.map(|(_, pos, holder)| (pos, holder))
}

pub fn select_primary_objective_flag(
    sim: &Simulation,
    bot_team: i16,
    army_center: (i32, i32),
) -> Option<((i32, i32), i16)> {
    select_primary_objective_flag_view(&Myth2WorldView::new(sim), bot_team, army_center)
}

pub fn has_active_objective_flag_view<W: BotWorldView + ?Sized>(
    world: &W,
    bot_team: i16,
    army_center: (i32, i32),
) -> bool {
    select_primary_objective_flag_view(world, bot_team, army_center).is_some()
}

pub fn has_active_objective_flag(sim: &Simulation, bot_team: i16, army_center: (i32, i32)) -> bool {
    has_active_objective_flag_view(&Myth2WorldView::new(sim), bot_team, army_center)
}

pub fn is_lmoth_endgame_override_view<W: BotWorldView + ?Sized>(
    world: &W,
    bot_team: i16,
    army_center: (i32, i32),
) -> bool {
    if world.game_type() != GAME_TYPE_LAST_MAN_ON_THE_HILL {
        return false;
    }
    if select_primary_objective_flag_view(world, bot_team, army_center).is_none() {
        return false;
    }
    match world.game_state() {
        2 => world.game_timer() <= LMOTH_ENDGAME_TICKS,
        1 | 3 | 4 => true,
        _ => false,
    }
}

pub fn is_lmoth_endgame_override(sim: &Simulation, bot_team: i16, army_center: (i32, i32)) -> bool {
    is_lmoth_endgame_override_view(&Myth2WorldView::new(sim), bot_team, army_center)
}

pub fn extract_policy_features(
    sim: &Simulation,
    bot_team: i16,
    snapshot: &WorldSnapshot,
    terrain: &TerrainGrid,
    influence: &InfluenceGrid,
    roles: &mut RoleCache,
) -> [i16; POLICY_FEATURES] {
    extract_policy_features_view(
        &Myth2WorldView::new(sim),
        bot_team,
        snapshot,
        terrain,
        influence,
        roles,
    )
}

pub fn extract_policy_features_view<W: BotWorldView + ?Sized>(
    world: &W,
    bot_team: i16,
    snapshot: &WorldSnapshot,
    terrain: &TerrainGrid,
    influence: &InfluenceGrid,
    roles: &mut RoleCache,
) -> [i16; POLICY_FEATURES] {
    let army_center = snapshot.army_center;
    let our = snapshot.our_value;
    let total_enemy: i32 = snapshot.enemy_by_team.values().copied().sum();

    let f0_global_ratio = ratio_q8(our, total_enemy);

    let local_rad = 14 * WORLD_UNITS_PER_CELL;
    let mut our_local: i32 = snapshot
        .friendly_points
        .iter()
        .filter(|&&(p, _)| distance2d(p.0 - army_center.0, p.1 - army_center.1) <= local_rad)
        .map(|&(_, v)| v)
        .sum();
    let mut enemy_local: i32 = snapshot
        .enemy_points
        .iter()
        .filter(|&&(p, _)| distance2d(p.0 - army_center.0, p.1 - army_center.1) <= local_rad)
        .map(|&(_, v)| v)
        .sum();
    if our_local == 0 && enemy_local == 0 {
        let tile_idx = terrain.tile_index_at_world(army_center.0, army_center.1);
        our_local = influence
            .friendly_presence
            .get(tile_idx)
            .copied()
            .unwrap_or(0);
        enemy_local = influence.enemy_threat.get(tile_idx).copied().unwrap_or(0);
    }
    let f1_local_ratio = ratio_q8(our_local, enemy_local);

    let f2_ranged_ratio = ratio_q8(snapshot.our_ranged_value, snapshot.enemy_ranged_value);

    let mut enemy_art_14c = 0i32;
    let mut enemy_det_12c = 0i32;
    let det_rad = 12 * WORLD_UNITS_PER_CELL;
    for idx in 0..world.unit_count() {
        let Some(u) = world.unit(idx) else {
            continue;
        };
        if !u.is_enemy_perceivable(world, bot_team) {
            continue;
        }
        let d = distance2d(u.position.0 - army_center.0, u.position.1 - army_center.1);
        if d > local_rad {
            continue;
        }
        let profile = roles.unit_profile(world, idx);
        match profile.role {
            UnitRole::ExplosiveArtillery => {
                enemy_art_14c = enemy_art_14c.saturating_add(u.combat_value(&profile));
            }
            UnitRole::Detonator if d <= det_rad => {
                enemy_det_12c = enemy_det_12c.saturating_add(u.combat_value(&profile));
            }
            _ => {}
        }
    }
    let f3_enemy_art = ((enemy_art_14c * POLICY_Q8_ONE) / 1_200).clamp(0, POLICY_Q8_ONE) as i16;
    let f4_enemy_det = ((enemy_det_12c * POLICY_Q8_ONE) / 900).clamp(0, POLICY_Q8_ONE) as i16;

    let max_dist_wu = 32 * WORLD_UNITS_PER_CELL;
    let nearest_cluster = snapshot
        .enemy_clusters
        .iter()
        .map(|c| {
            (
                distance2d(c.center.0 - army_center.0, c.center.1 - army_center.1),
                c.center,
            )
        })
        .min_by_key(|&(d, _)| d);
    let (nearest_dist_wu, threat_pos_opt) = match nearest_cluster {
        Some((d, pos)) => (d, Some(pos)),
        None => {
            let fallback = snapshot
                .enemy_points
                .iter()
                .map(|&(p, _)| (distance2d(p.0 - army_center.0, p.1 - army_center.1), p))
                .min_by_key(|&(d, _)| d);
            match fallback {
                Some((d, pos)) => (d, Some(pos)),
                None => (max_dist_wu, None),
            }
        }
    };
    let f5_nearest_dist = distance_to_signed_q8(nearest_dist_wu, max_dist_wu);

    let fallback_center = world.map_center();
    let threat_pos = threat_pos_opt.unwrap_or(fallback_center);
    let our_tile = terrain.tile_at_world(army_center.0, army_center.1);
    let threat_tile = terrain.tile_at_world(threat_pos.0, threat_pos.1);
    let has_heights = world.has_terrain_heights();
    let our_z = if !has_heights {
        our_tile.mean_z
    } else {
        world.sample_ground_z(army_center)
    };
    let threat_z = if threat_pos_opt.is_none() {
        our_z
    } else if !has_heights {
        threat_tile.mean_z
    } else {
        world.sample_ground_z(threat_pos)
    };
    let f6_elev_delta =
        (((our_z - threat_z) * POLICY_Q8_ONE) / 768).clamp(-POLICY_Q8_ONE, POLICY_Q8_ONE) as i16;

    let mut best_dry_z = our_tile.mean_z;
    let search_8c = 8 * WORLD_UNITS_PER_CELL;
    let (gw, gh) = terrain.grid_dimensions();
    let tx0 = (our_tile.tile_x - 3).max(0) as usize;
    let tx1 = ((our_tile.tile_x + 3).max(0) as usize).min(gw.saturating_sub(1));
    let ty0 = (our_tile.tile_y - 3).max(0) as usize;
    let ty1 = ((our_tile.tile_y + 3).max(0) as usize).min(gh.saturating_sub(1));
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            if let Some(tile) = terrain.tile(tx, ty)
                && tile.is_walkable()
                && tile.media == MediaDepth::Dry
                && distance2d(tile.center.0 - army_center.0, tile.center.1 - army_center.1)
                    <= search_8c
            {
                best_dry_z = best_dry_z.max(tile.mean_z);
            }
        }
    }
    let f7_high_ground_opp = (((best_dry_z - our_tile.mean_z).max(0) * POLICY_Q8_ONE)
        / WORLD_UNITS_PER_CELL)
        .clamp(0, POLICY_Q8_ONE) as i16;

    let (_, min_passable) = terrain.corridor_approach_penalty(army_center, threat_pos);
    let f8_corridor_width = (((i32::from(min_passable).clamp(0, 1_000) * 512) / 1_000)
        - POLICY_Q8_ONE)
        .clamp(-POLICY_Q8_ONE, POLICY_Q8_ONE) as i16;

    let f9_our_media = media_to_q8(our_tile.media);
    let f10_threat_media = if threat_pos_opt.is_some() {
        media_to_q8(threat_tile.media)
    } else {
        -POLICY_Q8_ONE as i16
    };

    let f11_los = if threat_pos_opt.is_none()
        || world.has_clear_ballistic_los(army_center, our_z, threat_pos, threat_z, false)
    {
        POLICY_Q8_ONE as i16
    } else {
        -POLICY_Q8_ONE as i16
    };

    let total_friendly = snapshot.friendly_vanguard.len()
        + snapshot.friendly_ranged.len()
        + snapshot.friendly_artillery.len()
        + snapshot.friendly_healers.len()
        + snapshot.friendly_detonators.len()
        + snapshot.friendly_vips.len();
    let (f12_melee_frac, f13_ranged_frac, f14_wounded_frac) = if total_friendly > 0 {
        let denom = total_friendly as i32;
        let melee = ((snapshot.friendly_vanguard.len() as i32 * POLICY_Q8_ONE) / denom)
            .clamp(0, POLICY_Q8_ONE) as i16;
        let ranged = (((snapshot.friendly_ranged.len() + snapshot.friendly_artillery.len()) as i32
            * POLICY_Q8_ONE)
            / denom)
            .clamp(0, POLICY_Q8_ONE) as i16;
        let wounded_count = snapshot
            .friendly_vanguard
            .iter()
            .chain(snapshot.friendly_ranged.iter())
            .chain(snapshot.friendly_artillery.iter())
            .chain(snapshot.friendly_healers.iter())
            .chain(snapshot.friendly_detonators.iter())
            .chain(snapshot.friendly_vips.iter())
            .filter(|&&idx| world.unit(idx).is_some_and(|u| u.hp_percent() < 60))
            .count() as i32;
        let wounded = ((wounded_count * POLICY_Q8_ONE) / denom).clamp(0, POLICY_Q8_ONE) as i16;
        (melee, ranged, wounded)
    } else {
        (0, 0, 0)
    };

    let f15_enemy_teams: i16 = match snapshot.enemy_by_team.len() {
        0 | 1 => 0,
        2 => 128,
        _ => 256,
    };

    let primary_flag = select_primary_objective_flag_view(world, bot_team, army_center);
    let (f16_has_obj, f17_obj_dist, f18_obj_owner) = match primary_flag {
        Some((flag_pos, holder_team)) => {
            let d = distance2d(flag_pos.0 - army_center.0, flag_pos.1 - army_center.1);
            let owner_q8 = if holder_team == bot_team
                || (holder_team >= 0 && world.teams_are_allied(bot_team, holder_team))
            {
                POLICY_Q8_ONE as i16
            } else if holder_team >= 0 {
                -POLICY_Q8_ONE as i16
            } else {
                0
            };
            (
                POLICY_Q8_ONE as i16,
                distance_to_signed_q8(d, max_dist_wu),
                owner_q8,
            )
        }
        None => (-POLICY_Q8_ONE as i16, 0, 0),
    };

    let f19_urgency = compute_endgame_urgency_q8(world);

    [
        f0_global_ratio,
        f1_local_ratio,
        f2_ranged_ratio,
        f3_enemy_art,
        f4_enemy_det,
        f5_nearest_dist,
        f6_elev_delta,
        f7_high_ground_opp,
        f8_corridor_width,
        f9_our_media,
        f10_threat_media,
        f11_los,
        f12_melee_frac,
        f13_ranged_frac,
        f14_wounded_frac,
        f15_enemy_teams,
        f16_has_obj,
        f17_obj_dist,
        f18_obj_owner,
        f19_urgency,
    ]
}

pub fn extract_target_features(
    world: &EngineWorld,
    roles: &mut RoleCache,
    shooter_center: (i32, i32),
    shooter_z: i32,
    max_range_wu: i32,
    high_arc: bool,
    enemy_idx: usize,
) -> [i16; POLICY_TARGET_FEATURES] {
    extract_target_features_view(
        &Myth2EngineWorldView::new(world),
        roles,
        shooter_center,
        shooter_z,
        max_range_wu,
        high_arc,
        enemy_idx,
    )
}

pub fn extract_target_features_view<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    shooter_center: (i32, i32),
    shooter_z: i32,
    max_range_wu: i32,
    high_arc: bool,
    enemy_idx: usize,
) -> [i16; POLICY_TARGET_FEATURES] {
    let Some(enemy) = world.unit(enemy_idx) else {
        return [0; POLICY_TARGET_FEATURES];
    };
    let profile = roles.unit_profile(world, enemy_idx);
    let is_detonator = if profile.role == UnitRole::Detonator {
        POLICY_Q8_ONE as i16
    } else {
        0
    };
    let is_artillery = if profile.role == UnitRole::ExplosiveArtillery {
        POLICY_Q8_ONE as i16
    } else {
        0
    };
    let is_healer = if profile.role == UnitRole::HealerSupport {
        POLICY_Q8_ONE as i16
    } else {
        0
    };
    let is_ranged = if profile.role == UnitRole::RangedDirect {
        POLICY_Q8_ONE as i16
    } else {
        0
    };
    let missing_hp_norm = (((100 - enemy.hp_percent()).clamp(0, 100) * POLICY_Q8_ONE) / 100) as i16;

    let eff_range = max_range_wu.max(2 * WORLD_UNITS_PER_CELL);
    let dist = distance2d(
        enemy.position.0 - shooter_center.0,
        enemy.position.1 - shooter_center.1,
    );
    let in_immediate_range = if dist <= eff_range {
        (128 + ((i64::from(eff_range - dist) * 128) / i64::from(eff_range)))
            .clamp(128, i64::from(POLICY_Q8_ONE)) as i16
    } else {
        let slack = 4 * WORLD_UNITS_PER_CELL;
        (((i64::from((eff_range + slack - dist).max(0)) * 96) / i64::from(slack)).clamp(0, 96))
            as i16
    };

    let enemy_z = enemy.z.max(world.sample_ground_z(enemy.position));
    let has_clear_los = if world.has_clear_ballistic_los(
        shooter_center,
        shooter_z,
        enemy.position,
        enemy_z,
        high_arc,
    ) {
        POLICY_Q8_ONE as i16
    } else {
        0
    };

    let on_dry_ground = if !world.is_point_wet_for_explosives(enemy.position) {
        POLICY_Q8_ONE as i16
    } else {
        0
    };

    [
        is_detonator,
        is_artillery,
        is_healer,
        is_ranged,
        missing_hp_norm,
        in_immediate_range,
        has_clear_los,
        on_dry_ground,
    ]
}

#[derive(Debug, Clone, Copy)]
pub struct TaskFeatureCtx<'a> {
    pub squad: &'a SquadGroup,
    pub task: &'a SquadTask,
    pub lookahead: &'a LookaheadOutcome,
    pub allocated_value: i32,
    pub role_affinity: i32,
    pub has_task_continuity: bool,
}

pub fn extract_task_features_view(ctx: &TaskFeatureCtx<'_>) -> [i16; POLICY_TASK_FEATURES] {
    let is_objective_q8 = if ctx.task.kind.is_objective() {
        POLICY_Q8_ONE as i16
    } else {
        -(POLICY_Q8_ONE as i16)
    };
    let objective_urgency_q8 = scale_unsigned_q8(ctx.task.base_urgency, 1_000);

    let sat = ctx.task.saturation_value.max(1);
    let effective_alloc = if ctx.squad.role == UnitRole::HealerSupport {
        0
    } else {
        ctx.allocated_value.clamp(0, sat)
    };
    let marginal_unfilled_need_q8 = scale_unsigned_q8(sat - effective_alloc, sat);
    let role_task_affinity_q8 = scale_signed_q8(ctx.role_affinity, 400);
    let travel_eta_q8 = scale_unsigned_q8(ctx.lookahead.travel_ticks, 360);
    let lookahead_net_trade_q8 = scale_signed_q8(ctx.lookahead.net_trade_score, 600);
    let unreturned_poke_q8 = scale_unsigned_q8(ctx.lookahead.unreturned_poke_penalty, 600);
    let elev_advantage_q8 = scale_signed_q8(ctx.lookahead.projected_elev_delta, 768);
    let clear_los_q8 = if ctx.lookahead.has_clear_los {
        POLICY_Q8_ONE as i16
    } else {
        -(POLICY_Q8_ONE as i16)
    };

    let dud_pct = ctx.squad.duds_in_water_pct.clamp(0, 100);
    let dry_explosive_q8 = if dud_pct == 0 {
        0
    } else if ctx.lookahead.target_is_wet_for_explosives || ctx.lookahead.wet_dud_penalty > 0 {
        -scale_unsigned_q8(dud_pct, 100)
    } else {
        scale_unsigned_q8(dud_pct, 100)
    };

    let aoe_choke_hazard_q8 = scale_unsigned_q8(ctx.lookahead.aoe_and_choke_penalty, 600);
    let ffa_crossfire_q8 = scale_unsigned_q8(ctx.lookahead.ffa_crossfire_penalty, 600);
    let third_party_or_human_opp_q8 = scale_unsigned_q8(ctx.lookahead.third_party_bonus, 320);
    let task_continuity_q8 = if ctx.has_task_continuity {
        POLICY_Q8_ONE as i16
    } else {
        0
    };

    [
        is_objective_q8,
        objective_urgency_q8,
        marginal_unfilled_need_q8,
        role_task_affinity_q8,
        travel_eta_q8,
        lookahead_net_trade_q8,
        unreturned_poke_q8,
        elev_advantage_q8,
        clear_los_q8,
        dry_explosive_q8,
        aoe_choke_hazard_q8,
        ffa_crossfire_q8,
        third_party_or_human_opp_q8,
        task_continuity_q8,
    ]
}

fn scale_signed_q8(val: i32, full_scale: i32) -> i16 {
    let denom = i64::from(full_scale.max(1));
    let q = (i64::from(val) * i64::from(POLICY_Q8_ONE)) / denom;
    q.clamp(-i64::from(POLICY_Q8_ONE), i64::from(POLICY_Q8_ONE)) as i16
}

fn scale_unsigned_q8(val: i32, full_scale: i32) -> i16 {
    let denom = i64::from(full_scale.max(1));
    let q = (i64::from(val.max(0)) * i64::from(POLICY_Q8_ONE)) / denom;
    q.clamp(0, i64::from(POLICY_Q8_ONE)) as i16
}

fn ratio_q8(a: i32, b: i32) -> i16 {
    let denom = a.saturating_add(b);
    if denom <= 0 {
        return 0;
    }
    (((i64::from(a) - i64::from(b)) * i64::from(POLICY_Q8_ONE)) / i64::from(denom.max(1)))
        .clamp(-i64::from(POLICY_Q8_ONE), i64::from(POLICY_Q8_ONE)) as i16
}

fn distance_to_signed_q8(dist_wu: i32, max_wu: i32) -> i16 {
    let clamped = dist_wu.clamp(0, max_wu);
    (((i64::from(clamped) * 512) / i64::from(max_wu.max(1))) - i64::from(POLICY_Q8_ONE))
        .clamp(-i64::from(POLICY_Q8_ONE), i64::from(POLICY_Q8_ONE)) as i16
}

const fn media_to_q8(media: MediaDepth) -> i16 {
    match media {
        MediaDepth::Dry => -256,
        MediaDepth::Shallow => 0,
        MediaDepth::Deep => 256,
    }
}

fn compute_endgame_urgency_q8<W: BotWorldView + ?Sized>(world: &W) -> i16 {
    let game_type = world.game_type();
    match world.game_state() {
        3 | 4 => POLICY_Q8_ONE as i16,
        1 => {
            if matches!(
                game_type,
                GAME_TYPE_LAST_MAN_ON_THE_HILL | GAME_TYPE_STEAL_THE_BACON
            ) {
                POLICY_Q8_ONE as i16
            } else {
                0
            }
        }
        2 => {
            let timer = world.game_timer().max(0);
            let game_time = world.game_time();
            if matches!(
                game_type,
                GAME_TYPE_LAST_MAN_ON_THE_HILL | GAME_TYPE_STEAL_THE_BACON
            ) {
                if timer <= LMOTH_ENDGAME_TICKS {
                    POLICY_Q8_ONE as i16
                } else if timer <= 3 * LMOTH_ENDGAME_TICKS {
                    let span = (2 * LMOTH_ENDGAME_TICKS).max(1);
                    let rem = 3 * LMOTH_ENDGAME_TICKS - timer;
                    (64 + ((rem * 192) / span)).clamp(64, POLICY_Q8_ONE) as i16
                } else {
                    let total = game_time.max(timer).max(1);
                    (((total - timer).max(0) * 64) / total).clamp(0, 64) as i16
                }
            } else {
                let ramp_window = 3_600;
                if timer <= ramp_window {
                    (64 + (((ramp_window - timer) * 192) / ramp_window)).clamp(64, POLICY_Q8_ONE)
                        as i16
                } else {
                    let total = game_time.max(timer).max(1);
                    (((total - timer).max(0) * 64) / total).clamp(0, 64) as i16
                }
            }
        }
        _ => 0,
    }
}

fn write_i16_matrix_toml<const R: usize, const C: usize>(
    out: &mut String,
    name: &str,
    mat: &[[i16; C]; R],
) {
    let _ = writeln!(out, "{name} = [");
    for row in mat {
        out.push_str("  [");
        for (idx, val) in row.iter().enumerate() {
            if idx > 0 {
                out.push_str(", ");
            }
            let _ = write!(out, "{val}");
        }
        out.push_str("],\n");
    }
    out.push_str("]\n");
}

fn write_i16_slice_toml(out: &mut String, name: &str, vals: &[i16]) {
    let _ = write!(out, "{name} = [");
    for (idx, val) in vals.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "{val}");
    }
    out.push_str("]\n");
}

fn write_i32_slice_toml(out: &mut String, name: &str, vals: &[i32]) {
    let _ = write!(out, "{name} = [");
    for (idx, val) in vals.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "{val}");
    }
    out.push_str("]\n");
}

fn write_i16_matrix_rust<const R: usize, const C: usize>(
    out: &mut String,
    name: &str,
    mat: &[[i16; C]; R],
) {
    let _ = writeln!(out, "        {name}: [");
    for row in mat {
        out.push_str("            [");
        for (idx, val) in row.iter().enumerate() {
            if idx > 0 {
                out.push_str(", ");
            }
            let _ = write!(out, "{val}");
        }
        out.push_str("],\n");
    }
    out.push_str("        ],\n");
}

fn write_i16_slice_rust(out: &mut String, name: &str, vals: &[i16]) {
    let _ = write!(out, "        {name}: [");
    for (idx, val) in vals.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "{val}");
    }
    out.push_str("],\n");
}

fn write_i32_slice_rust(out: &mut String, name: &str, vals: &[i32]) {
    let _ = write!(out, "        {name}: [");
    for (idx, val) in vals.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "{val}");
    }
    out.push_str("],\n");
}

fn parse_toml_i32(key: &str, item: &Item) -> Result<i32, String> {
    let Some(Value::Integer(int)) = item.as_value() else {
        return Err(format!("expected integer for {key:?}"));
    };
    i32::try_from(*int.value()).map_err(|_| format!("integer out of i32 range for {key:?}"))
}

fn parse_value_i16(key: &str, val: &Value) -> Result<i16, String> {
    let Value::Integer(int) = val else {
        return Err(format!("expected i16 integer inside {key:?}"));
    };
    i16::try_from(*int.value()).map_err(|_| format!("integer out of i16 range inside {key:?}"))
}

fn parse_value_i32(key: &str, val: &Value) -> Result<i32, String> {
    let Value::Integer(int) = val else {
        return Err(format!("expected i32 integer inside {key:?}"));
    };
    i32::try_from(*int.value()).map_err(|_| format!("integer out of i32 range inside {key:?}"))
}

fn parse_i16_array<const N: usize>(key: &str, item: &Item) -> Result<[i16; N], String> {
    let Some(Value::Array(arr)) = item.as_value() else {
        return Err(format!("expected array of length {N} for {key:?}"));
    };
    if arr.len() != N {
        return Err(format!(
            "expected length {N} for {key:?}, found {}",
            arr.len()
        ));
    }
    let mut out = [0i16; N];
    for (idx, v) in arr.iter().enumerate() {
        out[idx] = parse_value_i16(key, v)?;
    }
    Ok(out)
}

fn parse_i32_array<const N: usize>(key: &str, item: &Item) -> Result<[i32; N], String> {
    let Some(Value::Array(arr)) = item.as_value() else {
        return Err(format!("expected array of length {N} for {key:?}"));
    };
    if arr.len() != N {
        return Err(format!(
            "expected length {N} for {key:?}, found {}",
            arr.len()
        ));
    }
    let mut out = [0i32; N];
    for (idx, v) in arr.iter().enumerate() {
        out[idx] = parse_value_i32(key, v)?;
    }
    Ok(out)
}

fn parse_i16_matrix<const R: usize, const C: usize>(
    key: &str,
    item: &Item,
) -> Result<[[i16; C]; R], String> {
    let Some(Value::Array(rows)) = item.as_value() else {
        return Err(format!("expected {R}x{C} matrix for {key:?}"));
    };
    if rows.len() != R {
        return Err(format!(
            "expected {R} rows for {key:?}, found {}",
            rows.len()
        ));
    }
    let mut out = [[0i16; C]; R];
    for (r_idx, row_val) in rows.iter().enumerate() {
        let Value::Array(cols) = row_val else {
            return Err(format!("expected array row {r_idx} in {key:?}"));
        };
        if cols.len() != C {
            return Err(format!(
                "expected {C} cols in {key:?}[{r_idx}], found {}",
                cols.len()
            ));
        }
        for (c_idx, v) in cols.iter().enumerate() {
            out[r_idx][c_idx] = parse_value_i16(key, v)?;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn q8_forward_determinism_body_count_masking_and_toml_roundtrip() {
        let net = TacticalPolicyNet::TRAINED_V3;
        let encoded = net.to_toml_string();
        let decoded = TacticalPolicyNet::from_toml_str(&encoded).expect("valid policy TOML");
        assert_eq!(decoded, net);

        let mut bc_feats = [0i16; POLICY_FEATURES];
        bc_feats[0] = 160;
        bc_feats[1] = 140;
        bc_feats[8] = 200;
        bc_feats[11] = 256;
        bc_feats[12] = 220;
        bc_feats[16] = -256;

        let eval_a = net.evaluate(&bc_feats, false);
        let eval_b = decoded.evaluate(&bc_feats, false);
        assert_eq!(eval_a, eval_b);
        assert_eq!(
            eval_a.macro_logits[MacroAction::ContestObjective.index()],
            MASKED_LOGIT
        );
        assert_eq!(
            eval_a.macro_logits[MacroAction::StageNearObjective.index()],
            MASKED_LOGIT
        );
        assert!(!eval_a.best_macro.is_objective_action());

        let mut obj_feats = bc_feats;
        obj_feats[16] = 256;
        obj_feats[18] = -256;
        obj_feats[19] = 256;
        let obj_eval = net.evaluate(&obj_feats, true);
        assert_ne!(
            obj_eval.macro_logits[MacroAction::ContestObjective.index()],
            MASKED_LOGIT
        );

        let det_target = [256, 0, 0, 0, 80, 220, 256, 256];
        let melee_target = [0, 0, 0, 0, 0, 180, 256, 256];
        assert!(net.score_target(&det_target) > net.score_target(&melee_target));
    }

    #[test]
    fn pairwise_task_head_q8_determinism_feature_bounds_and_legacy_v3_toml_compat() {
        use crate::strategy::{SquadSlot, SquadTaskKind, TaskKey};

        assert_eq!(
            TacticalPolicyNet::ZERO.score_task(&[256; POLICY_TASK_FEATURES]),
            0
        );

        let squad = SquadGroup {
            slot: SquadSlot::ArtilleryMain,
            role: UnitRole::ExplosiveArtillery,
            unit_indices: vec![0, 1],
            unit_ids: vec![101, 102],
            center: (4_096, 4_096),
            combat_value: 600,
            mean_speed: 20,
            min_range_wu: 1_024,
            max_range_wu: 6_144,
            blast_radius_wu: 1_536,
            attack_recovery_ticks: 45,
            duds_in_water_pct: 100,
            duds_in_water: true,
            high_arc: true,
            unit_count: 2,
        };
        let dry_perch = SquadTask::new(
            TaskKey::new(SquadTaskKind::PerchOverwatch, 1),
            (4_608, 4_096),
            (8_192, 4_096),
            1_536,
            740,
            600,
        );
        let good_la = LookaheadOutcome {
            travel_ticks: 30,
            projected_pos: (4_608, 4_096),
            projected_elev_delta: 512,
            has_clear_los: true,
            target_is_wet_for_explosives: false,
            expected_damage_dealt: 380,
            expected_damage_taken: 40,
            unreturned_poke_penalty: 0,
            aoe_and_choke_penalty: 0,
            wet_dud_penalty: 0,
            ffa_crossfire_penalty: 0,
            third_party_bonus: 180,
            ffa_exposure_penalty: 0,
            net_trade_score: 340,
        };
        let bad_la = LookaheadOutcome {
            travel_ticks: 260,
            projected_pos: (5_120, 4_096),
            projected_elev_delta: -384,
            has_clear_los: false,
            target_is_wet_for_explosives: true,
            expected_damage_dealt: 0,
            expected_damage_taken: 280,
            unreturned_poke_penalty: 320,
            aoe_and_choke_penalty: 420,
            wet_dud_penalty: 350,
            ffa_crossfire_penalty: 380,
            third_party_bonus: 0,
            ffa_exposure_penalty: 380,
            net_trade_score: -1_370,
        };

        let good_feats = extract_task_features_view(&TaskFeatureCtx {
            squad: &squad,
            task: &dry_perch,
            lookahead: &good_la,
            allocated_value: 0,
            role_affinity: 215,
            has_task_continuity: true,
        });
        let bad_feats = extract_task_features_view(&TaskFeatureCtx {
            squad: &squad,
            task: &dry_perch,
            lookahead: &bad_la,
            allocated_value: 600,
            role_affinity: -240,
            has_task_continuity: false,
        });

        for (i, (&gf, &bf)) in good_feats.iter().zip(bad_feats.iter()).enumerate() {
            assert!(
                (-256..=256).contains(&i32::from(gf)),
                "good_feats[{i}]={gf} out of Q8 range"
            );
            assert!(
                (-256..=256).contains(&i32::from(bf)),
                "bad_feats[{i}]={bf} out of Q8 range"
            );
        }
        assert_eq!(good_feats[0], -256);
        assert_eq!(good_feats[2], 256);
        assert_eq!(bad_feats[2], 0);
        assert_eq!(good_feats[8], 256);
        assert_eq!(bad_feats[8], -256);
        assert_eq!(good_feats[9], 256);
        assert_eq!(bad_feats[9], -256);
        assert_eq!(good_feats[13], 256);
        assert_eq!(bad_feats[13], 0);

        let extreme_la = LookaheadOutcome {
            travel_ticks: i32::MAX,
            projected_pos: (0, 0),
            projected_elev_delta: i32::MIN,
            has_clear_los: false,
            target_is_wet_for_explosives: false,
            expected_damage_dealt: i32::MAX,
            expected_damage_taken: 0,
            unreturned_poke_penalty: i32::MAX,
            aoe_and_choke_penalty: i32::MAX,
            wet_dud_penalty: 0,
            ffa_crossfire_penalty: i32::MAX,
            third_party_bonus: i32::MAX,
            ffa_exposure_penalty: 0,
            net_trade_score: i32::MIN,
        };
        let extreme_feats = extract_task_features_view(&TaskFeatureCtx {
            squad: &squad,
            task: &dry_perch,
            lookahead: &extreme_la,
            allocated_value: i32::MAX,
            role_affinity: i32::MIN,
            has_task_continuity: false,
        });
        for &v in &extreme_feats {
            assert!((-256..=256).contains(&i32::from(v)));
        }

        let net = TacticalPolicyNet::TRAINED_V3;
        let s_good_1 = net.score_task(&good_feats);
        let s_good_2 = net.score_task(&good_feats);
        let s_bad = net.score_task(&bad_feats);
        assert_eq!(s_good_1, s_good_2);
        assert!(
            s_good_1 > s_bad + 80,
            "expected domain-aligned task head to prefer dry clear perch ({s_good_1}) over wet blocked choke ({s_bad})"
        );

        let mut custom = net;
        custom.task_w1[0][5] = 311;
        custom.task_b1[0] = -12_345;
        custom.task_w2[0] = 144;
        let v4_toml = custom.to_toml_string();
        assert!(v4_toml.starts_with("version = 4\n"));
        assert!(v4_toml.contains("task_w1 = ["));
        assert!(v4_toml.contains("task_b1 = ["));
        assert!(v4_toml.contains("task_w2 = ["));
        let roundtripped = TacticalPolicyNet::from_toml_str(&v4_toml).expect("parse v4 TOML");
        assert_eq!(roundtripped, custom);

        let rust_const = custom.to_rust_const("CUSTOM_NET");
        assert!(rust_const.contains("task_w1: ["));
        assert!(rust_const.contains("task_b1: ["));
        assert!(rust_const.contains("task_w2: ["));

        let mut legacy_v3_toml = String::from("version = 3\n");
        write_i16_matrix_toml(&mut legacy_v3_toml, "w1", &net.w1);
        write_i32_slice_toml(&mut legacy_v3_toml, "b1", &net.b1);
        write_i16_matrix_toml(&mut legacy_v3_toml, "macro_w", &net.macro_w);
        write_i32_slice_toml(&mut legacy_v3_toml, "macro_b", &net.macro_b);
        write_i16_matrix_toml(&mut legacy_v3_toml, "form_w", &net.form_w);
        write_i32_slice_toml(&mut legacy_v3_toml, "form_b", &net.form_b);
        write_i16_slice_toml(&mut legacy_v3_toml, "target_w", &net.target_w);

        let loaded_v3 =
            TacticalPolicyNet::from_toml_str(&legacy_v3_toml).expect("legacy v3 TOML must load");
        assert_eq!(loaded_v3.task_w1, DEFAULT_TASK_W1);
        assert_eq!(loaded_v3.task_b1, DEFAULT_TASK_B1);
        assert_eq!(loaded_v3.task_w2, DEFAULT_TASK_W2);
        assert_eq!(loaded_v3, net);

        let mut partial_toml = legacy_v3_toml;
        write_i16_slice_toml(&mut partial_toml, "task_w2", &custom.task_w2);
        assert!(
            TacticalPolicyNet::from_toml_str(&partial_toml).is_err(),
            "partial task_* weight tables must return an error"
        );
    }
}
