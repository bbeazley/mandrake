use crate::controls::{ControlAction, Controls, MythKey, TFL_PRESETS};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TflKey {
    pub device: u8,
    pub code: u8,
    pub action: u8,
    pub flags: u16,
}

const fn k(code: u8, action: u8, flags: u16) -> TflKey {
    TflKey {
        device: 1,
        code,
        action,
        flags,
    }
}

const fn mouse(code: u8, action: u8) -> TflKey {
    TflKey {
        device: 2,
        code,
        action,
        flags: 0,
    }
}

pub const SHOWN: u16 = 0x80;
pub const WITH_VALUE: u16 = 0x20;

pub const RIGHT_HANDED: [TflKey; 46] = [
    mouse(3, 34),
    mouse(4, 37),
    k(70, 40, 0),
    k(69, 41, 0),
    k(68, 42, 0),
    k(57, 43, 0),
    k(32, 2, SHOWN),
    k(46, 3, SHOWN),
    k(58, 6, SHOWN),
    k(59, 7, SHOWN),
    k(45, 4, SHOWN),
    k(47, 5, SHOWN),
    k(31, 0, SHOWN),
    k(33, 1, SHOWN),
    k(60, 8, SHOWN),
    k(61, 9, SHOWN),
    k(16, 10, SHOWN),
    k(48, 11, SHOWN),
    k(71, 12, SHOWN),
    k(56, 13, SHOWN),
    k(29, 14, SHOWN),
    k(70, 15, SHOWN),
    k(50, 16, SHOWN),
    k(62, 17, SHOWN),
    k(34, 18, SHOWN),
    k(68, 19, SHOWN),
    k(35, 20, SHOWN),
    k(63, 21, SHOWN),
    k(36, 22, SHOWN),
    k(43, 23, SHOWN),
    k(49, 24, SHOWN),
    k(30, 30, SHOWN),
    k(0, 31, SHOWN),
    k(28, 32, 0),
    k(27, 33, 0),
    k(17, 25, WITH_VALUE),
    k(18, 25, WITH_VALUE | 1),
    k(19, 25, WITH_VALUE | 2),
    k(20, 25, WITH_VALUE | 3),
    k(21, 25, WITH_VALUE | 4),
    k(22, 25, WITH_VALUE | 5),
    k(23, 25, WITH_VALUE | 6),
    k(24, 25, WITH_VALUE | 7),
    k(25, 25, WITH_VALUE | 8),
    k(26, 25, WITH_VALUE | 9),
    k(86, 48, SHOWN),
];

pub fn left_handed() -> [TflKey; 46] {
    let mut set = RIGHT_HANDED;
    for (n, code) in [94, 91, 87, 89, 90, 92, 93, 95, 97, 96]
        .into_iter()
        .enumerate()
    {
        set[6 + n].code = code;
    }
    set[33].flags = SHOWN;
    set[34].flags = SHOWN;
    set
}

pub fn action(id: u8) -> Option<ControlAction> {
    use ControlAction as A;
    Some(match id {
        0 => A::OrbitLeft,
        1 => A::OrbitRight,
        2 => A::MoveForward,
        3 => A::MoveBackward,
        4 => A::TurnLeft,
        5 => A::TurnRight,
        6 => A::MoveLeft,
        7 => A::MoveRight,
        8 => A::ZoomIn,
        9 => A::ZoomOut,
        10 => A::ClearSelection,
        11 => A::RotatePreset,
        12 => A::StopUnits,
        13 => A::SelectAll,
        14 => A::ClearPreset,
        15 => A::RecallSetPreset,
        16 => A::CenterSelection,
        17 => A::ScatterUnits,
        18 => A::RetreatUnits,
        19 => A::AttackGround,
        20 => A::SpecialAbility,
        21 => A::RenameUnits,
        22 => A::ChatMessage,
        23 => A::DetachUnits,
        24 => A::GuardUnits,
        30 => A::OverheadMap,
        31 => A::PauseGame,
        48 => A::OrbitZoomModifier,
        _ => return None,
    })
}

pub fn shown_actions() -> Vec<ControlAction> {
    let mut out: Vec<ControlAction> = Vec::new();
    for key in RIGHT_HANDED
        .iter()
        .filter(|k| k.device == 1 && k.flags & SHOWN != 0)
    {
        if let Some(a) = action(key.action).filter(|a| !out.contains(a)) {
            out.push(a);
        }
    }
    out
}

const NOT_IN_TFL: [ControlAction; 5] = [
    ControlAction::Taunt,
    ControlAction::RotateUnitsRight,
    ControlAction::RotateUnitsLeft,
    ControlAction::Inventory,
    ControlAction::FormBreakAlliance,
];

const FIXED_KEYS: &str = "toggle_fps_display = [\"Forward Delete\"]\n";

pub const PRESET_OPTIONS: &str = "[options]\nright_click = \"attack_ground\"\n";

pub fn bindings_toml(set: &[TflKey]) -> String {
    let mut out = String::from("[bindings]\n");
    let mut seen: Vec<ControlAction> = Vec::new();
    for key in set.iter().filter(|k| k.device == 1) {
        let actions: Vec<ControlAction> = if key.action == 25 {
            vec![ControlAction::PRESET_SELECTIONS[(key.flags & 0xf) as usize % 10]]
        } else {
            action(key.action).into_iter().collect()
        };
        for a in actions {
            if seen.contains(&a) {
                continue;
            }
            seen.push(a);
            let keys: Vec<String> = set
                .iter()
                .filter(|o| {
                    o.device == 1
                        && if key.action == 25 {
                            o.action == 25 && o.flags & 0xf == key.flags & 0xf
                        } else {
                            o.action == key.action
                        }
                })
                .map(|o| format!("{:?}", MythKey(o.code).name()))
                .collect();
            out += &format!("{} = [{}]\n", a.config_name(), keys.join(", "));
        }
    }
    for a in NOT_IN_TFL {
        out += &format!("{} = []\n", a.config_name());
    }
    out += FIXED_KEYS;
    out
}

pub fn tfl_defaults() -> Controls {
    Controls::preset(TFL_PRESETS[0]).unwrap_or_else(Controls::defaults)
}
