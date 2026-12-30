use mandrake_view::selection::PixelRect;

use super::action::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum State {
    Idle = 1,
    ClickPending = 2,
    Gesture = 3,
    BandArmed = 4,
    Band = 5,
    Consumed = 6,
}

pub const EVAL_CONTROLLED: u8 = 1;
pub const EVAL_ALLIED: u8 = 2;
pub const EVAL_OWNED: u8 = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MonsterPick {
    pub id: u32,
    pub evaluation: u8,
    pub forced: bool,
    pub ambient: bool,
    pub flag_80000: bool,
    pub flags_8: u32,
    pub same_team: bool,
    pub owned: bool,
    pub selected: bool,
    pub near_miss: bool,
}

impl MonsterPick {
    pub fn own(id: u32, selected: bool) -> Self {
        Self {
            id,
            evaluation: EVAL_CONTROLLED | EVAL_ALLIED | EVAL_OWNED,
            same_team: true,
            owned: true,
            selected,
            ..Default::default()
        }
    }

    pub fn enemy(id: u32) -> Self {
        Self {
            id,
            ..Default::default()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PressTarget {
    Unit(MonsterPick),
    Model { point: (i32, i32, i32) },
    Ground { point: (i32, i32) },
    Nothing,
}

pub trait SelectionWorld {
    fn press_target(&mut self, cursor: (i16, i16)) -> PressTarget;
    fn band_units(&mut self, rect: PixelRect) -> Vec<u32>;
    /// The units a lasso (a closed screen polygon) takes in; by default its bounding rectangle's.
    fn lasso_units(&mut self, lasso: &[(i16, i16)]) -> Vec<u32> {
        self.band_units(crate::touch_input::polygon_bounds(lasso))
    }
    fn polygon_target(&mut self, cursor: (i16, i16)) -> PressTarget {
        self.gesture_point(cursor)
            .map_or(PressTarget::Nothing, |point| PressTarget::Ground { point })
    }
    fn pick_up_target(&mut self, _cursor: (i16, i16), _selection: &[u32]) -> Option<(i16, i16)> {
        None
    }
    fn gesture_point(&mut self, _cursor: (i16, i16)) -> Option<(i32, i32)> {
        None
    }
    fn gesture_facing(&mut self, _from: (i16, i16), _to: (i16, i16)) -> u16 {
        0
    }
    fn unit_location(&mut self, _id: u32) -> Option<(i32, i32)> {
        None
    }
    fn same_type_flood(&mut self, base: u32) -> Vec<u32> {
        vec![base]
    }
    fn monster_visible(&mut self, _id: u32) -> bool {
        true
    }
    fn special_against_friendlies(&mut self, _selection: &[u32]) -> Vec<u32> {
        Vec::new()
    }
    fn all_controlled(&mut self, _selection: &[u32]) -> bool {
        true
    }
}

pub(super) fn band_rect(a: (i16, i16), c: (i16, i16)) -> PixelRect {
    PixelRect::new(
        i32::from(a.0.min(c.0)),
        i32::from(a.1.min(c.1)),
        i32::from(a.0.max(c.0)),
        i32::from(a.1.max(c.1)),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PressContext {
    pub game_type: i16,
    pub game_options_high: u16,
    pub selection_mode: i16,
}

impl Default for PressContext {
    fn default() -> Self {
        Self {
            game_type: 0,
            game_options_high: 0,
            selection_mode: -1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonsterPress {
    Attack,
    Look,
    Own,
    Nothing,
    SpecialAttack,
    SpecialEmptied { own: bool },
    Through,
}

pub fn monster_press(
    pick: &MonsterPick,
    option: bool,
    shift: bool,
    selection_len: usize,
    ctx: &PressContext,
    any_against_friendlies: bool,
) -> MonsterPress {
    let mut e = pick.evaluation;
    if pick.forced {
        e &= if pick.ambient { !3 } else { !1 };
    }
    let option_shift = option && shift;
    let mode_3 = ctx.selection_mode == 3;
    let mut ecx = if pick.forced || !pick.same_team {
        option_shift && (pick.forced || !pick.owned)
    } else {
        option_shift
            && !pick.owned
            && ctx.game_options_high
                & mandrake_common::game_options::high(mandrake_common::game_options::TFL)
                != 0
            && !mode_3
    };
    if pick.flags_8 & 0x4000 != 0 {
        ecx = true;
    }
    let game_type_flag = match ctx.game_type {
        0xb => pick.flags_8 & 0x800 != 0,
        0xc => pick.flags_8 & 0x2000 != 0,
        _ => false,
    };
    let r8 = (pick.forced && (game_type_flag || pick.ambient)) || pick.flag_80000 || ecx;
    if mode_3 && !r8 && (pick.evaluation & EVAL_ALLIED != 0 || pick.forced || pick.same_team) {
        if any_against_friendlies {
            return MonsterPress::SpecialAttack;
        }
        if pick.forced {
            return MonsterPress::Through;
        }
        return MonsterPress::SpecialEmptied {
            own: e & EVAL_CONTROLLED != 0,
        };
    }
    if !r8 && pick.forced && !mode_3 {
        return MonsterPress::Nothing;
    }
    if selection_len > 0 && (e & EVAL_ALLIED == 0 || r8) {
        return MonsterPress::Attack;
    }
    if e & EVAL_CONTROLLED != 0 {
        MonsterPress::Own
    } else {
        MonsterPress::Look
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RightClickMode {
    Ignored,
    #[default]
    GestureMove,
    AttackGround,
    DeselectUnits,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Game {
    #[default]
    Myth2,
    Tfl,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectionRules {
    pub game: Game,
    pub tfl_press: bool,
    pub press_drops_look: bool,
    pub far_drag: i32,
    pub tfl_drag: bool,
    pub screen_gesture: bool,
    pub waypoint_shift_at_release: bool,
    pub unit_order: bool,
    pub tfl_flood: bool,
    pub tfl_countdown: bool,
    pub attack_key_refuses_shift: bool,
    pub selection_cap: usize,
    pub selection_clears_orders: bool,
    pub modifier_flags: bool,
    pub select_all_drawn: bool,
    pub model_attack_keeps_mode: bool,
}

impl SelectionRules {
    pub const MYTH2: Self = Self {
        game: Game::Myth2,
        tfl_press: false,
        press_drops_look: true,
        far_drag: FAR_DRAG,
        tfl_drag: false,
        screen_gesture: false,
        waypoint_shift_at_release: false,
        unit_order: true,
        tfl_flood: false,
        tfl_countdown: false,
        attack_key_refuses_shift: true,
        selection_cap: SELECTION_LIMIT,
        selection_clears_orders: false,
        modifier_flags: true,
        select_all_drawn: true,
        model_attack_keeps_mode: true,
    };
    pub const TFL: Self = Self {
        game: Game::Tfl,
        tfl_press: true,
        press_drops_look: false,
        far_drag: TFL_FAR_DRAG,
        tfl_drag: true,
        screen_gesture: true,
        waypoint_shift_at_release: true,
        unit_order: false,
        tfl_flood: true,
        tfl_countdown: true,
        attack_key_refuses_shift: false,
        selection_cap: TFL_SELECTION_CAP,
        selection_clears_orders: true,
        modifier_flags: false,
        select_all_drawn: false,
        model_attack_keeps_mode: false,
    };
    pub const TFL_MYTH2: Self = Self {
        game: Game::Tfl,
        selection_cap: TFL_SELECTION_CAP,
        ..Self::MYTH2
    };
}

impl Default for SelectionRules {
    fn default() -> Self {
        Self::MYTH2
    }
}

pub const TFL_FAR_DRAG: i32 = 250;
pub const TFL_SELECTION_CAP: usize = 0x1e;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adjust {
    Add,
    Remove,
    Toggle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SelectionChanges {
    pub nothing: bool,
    pub adjusted: bool,
}

pub fn tfl_monster_press(
    pick: &MonsterPick,
    commandable: bool,
    special_mode: bool,
) -> MonsterPress {
    if commandable && (pick.evaluation & EVAL_ALLIED == 0 || special_mode) {
        MonsterPress::Attack
    } else if pick.evaluation & EVAL_CONTROLLED == 0 {
        MonsterPress::Look
    } else {
        MonsterPress::Own
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttackGroundStep {
    None,
    Refused,
    Enter,
    Exit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ignored,
    None,
    AttackGround {
        point: (i32, i32),
        special: bool,
    },
    AttackModel {
        point: (i32, i32, i32),
        special: bool,
    },
    SelectOnly(u32),
    Added(u32),
    Attack {
        target: u32,
    },
    AttackAgain {
        attackers: Vec<u32>,
        target: u32,
        shift: bool,
    },
    Move {
        point: (i32, i32),
        facing: Option<u16>,
        add_waypoint: bool,
    },
    UnitOrder {
        facing: Option<u16>,
    },
    PickUp {
        index: i16,
        identifier: i16,
        units: Vec<u32>,
    },
    Released(State),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PressKind {
    #[default]
    Other,
    AttackTarget,
    OwnUnit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PressPick {
    Ground((i32, i32)),
    Unit(u32),
    #[default]
    Other,
}
