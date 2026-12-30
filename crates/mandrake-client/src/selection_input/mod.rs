mod action;
mod classic;
mod modern;
#[cfg(test)]
mod modern_tests;
mod rules;
#[cfg(test)]
mod tests;

use mandrake_view::selection::PixelRect;

pub use action::*;
pub use classic::flood_selection_capped;
pub use rules::*;

#[derive(Clone, Debug)]
pub struct SelectionMachine {
    state: State,
    gesture_button: bool,
    anchor: InputAction,
    previous: InputAction,
    rest_ticks: i16,
    pick: PressPick,
    pressed_unit: Option<u32>,
    kind: PressKind,
    base_unit: Option<u32>,
    look: bool,
    attack: Option<(Vec<u32>, u32)>,
    saved_selection: Vec<u32>,
    bounds: PixelRect,
    lasso: Option<Vec<(i16, i16)>>,
    pub left_drag_bands: bool,
    pub alternate_unit_selection: bool,
    pub modern_mouse_controls: bool,
    pub right_click: RightClickMode,
    pub context: PressContext,
    pub presets: crate::local_input::PresetKeys,
    pub rules: SelectionRules,
    changes: SelectionChanges,
}

impl Default for SelectionMachine {
    fn default() -> Self {
        Self {
            state: State::Idle,
            gesture_button: false,
            anchor: InputAction::default(),
            previous: InputAction::default(),
            rest_ticks: -1,
            pick: PressPick::Other,
            pressed_unit: None,
            kind: PressKind::Other,
            base_unit: None,
            look: false,
            attack: None,
            saved_selection: Vec::new(),
            bounds: PixelRect::new(0, 0, 0, 0),
            lasso: None,
            left_drag_bands: false,
            alternate_unit_selection: false,
            modern_mouse_controls: false,
            right_click: RightClickMode::default(),
            context: PressContext::default(),
            presets: crate::local_input::PresetKeys::default(),
            rules: SelectionRules::MYTH2,
            changes: SelectionChanges::default(),
        }
    }
}

pub(crate) fn chebyshev(a: (i16, i16), b: (i16, i16)) -> i32 {
    let dx = (i32::from(a.0) - i32::from(b.0)).abs();
    let dy = (i32::from(a.1) - i32::from(b.1)).abs();
    dx.max(dy)
}

pub(super) fn euclid(a: (i16, i16), b: (i16, i16)) -> i32 {
    let dx = i32::from(a.0) - i32::from(b.0);
    let dy = i32::from(a.1) - i32::from(b.1);
    mandrake_math::engine::isqrt((dx * dx + dy * dy) as u32) as i32
}

impl SelectionMachine {
    pub fn new(right_click: RightClickMode) -> Self {
        Self {
            right_click,
            ..Default::default()
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn looking(&self) -> bool {
        self.look
    }

    pub fn stop_looking(&mut self) {
        self.look = false;
    }

    pub fn press_pick(&self) -> PressPick {
        self.pick
    }

    pub fn with_rules(rules: SelectionRules) -> Self {
        let mut presets = crate::local_input::PresetKeys::default();
        presets.tfl_countdown = rules.tfl_countdown;
        Self {
            rules,
            presets,
            right_click: if rules.game == Game::Tfl {
                RightClickMode::AttackGround
            } else {
                RightClickMode::default()
            },
            ..Default::default()
        }
    }

    pub fn consume(&mut self) {
        self.state = State::Consumed;
    }

    pub fn double_click(&self, action: &InputAction) -> bool {
        let double = if self.modern_mouse_controls {
            match self.kind {
                PressKind::OwnUnit => action.flags.test(LEFT_DOUBLE),
                PressKind::AttackTarget => action.flags.test(RIGHT_DOUBLE),
                PressKind::Other => false,
            }
        } else {
            action.flags.test(LEFT_DOUBLE)
        };
        double
            && chebyshev(action.cursor, self.anchor.cursor) <= DOUBLE_CLICK_DISTANCE
            && self.anchor.time + DOUBLE_CLICK_TICKS >= action.time
    }

    pub fn held_units(&self) -> impl Iterator<Item = u32> + '_ {
        self.saved_selection
            .iter()
            .copied()
            .chain(self.pressed_unit)
    }

    pub fn forget_units(&mut self, keep: impl Fn(u32) -> bool) {
        self.saved_selection.retain(|&id| keep(id));
        if self.pressed_unit.is_some_and(|id| !keep(id)) {
            self.pressed_unit = None;
        }
    }

    pub fn held_gesture(&self) -> Option<((i16, i16), (i16, i16))> {
        (self.state == State::Gesture).then_some((self.anchor.cursor, self.previous.cursor))
    }

    pub fn gesture_facing(&self, world: &mut dyn SelectionWorld, end: (i16, i16)) -> u16 {
        if self.rules.screen_gesture {
            return world.gesture_facing(self.anchor.cursor, end);
        }
        let origin = match self.pick {
            PressPick::Ground(p) => Some(p),
            PressPick::Unit(id) => world.unit_location(id),
            PressPick::Other => None,
        };
        match (origin, world.gesture_point(end)) {
            (Some(o), Some(e)) => {
                mandrake_math::engine::arctangent(e.0.wrapping_sub(o.0), e.1.wrapping_sub(o.1))
            }
            _ => 0,
        }
    }

    /// A lasso (screen polygon) the band selects within in place of its rectangle, from the touch
    /// overlay; `None` for the rectangle.
    pub fn set_lasso(&mut self, lasso: Option<Vec<(i16, i16)>>) {
        self.lasso = lasso;
    }

    pub fn band_bounds(&self) -> Option<PixelRect> {
        (self.state == State::Band).then_some(self.bounds)
    }

    pub fn update(
        &mut self,
        action: &InputAction,
        world: &mut dyn SelectionWorld,
        selection: &mut Vec<u32>,
    ) -> Outcome {
        self.changes = SelectionChanges::default();
        if self.look {
            if world.all_controlled(selection) {
                self.look = false;
            } else {
                selection.retain(|&id| world.monster_visible(id));
            }
        }
        let f = action.flags;
        if !self.modern_mouse_controls
            && self.right_click == RightClickMode::Ignored
            && (f.test(RIGHT_HELD) || f.test(RIGHT_PRESSED) || f.test(RIGHT_DOUBLE))
        {
            return Outcome::Ignored;
        }
        let outcome = self.dispatch(action, world, selection);
        self.previous = *action;
        outcome
    }

    pub(super) fn select_nothing(&mut self, selection: &mut Vec<u32>) {
        selection.clear();
        self.look = false;
        self.changes.nothing = true;
    }

    pub fn adjust(&mut self, selection: &mut Vec<u32>, id: u32, mode: Adjust) {
        let at = selection.iter().position(|&x| x == id);
        match (mode, at) {
            (Adjust::Add, Some(_)) | (Adjust::Remove, None) => return,
            (_, Some(i)) => {
                selection.remove(i);
            }
            (_, None) => {
                if selection.len() < self.rules.selection_cap {
                    selection.push(id);
                }
            }
        }
        self.changes.adjusted = true;
    }

    pub fn take_changes(&mut self) -> SelectionChanges {
        std::mem::take(&mut self.changes)
    }

    pub fn clear_selection(&mut self, selection: &mut Vec<u32>) {
        self.select_nothing(selection);
        if self.state == State::Band {
            for id in self.saved_selection.clone() {
                if !selection.contains(&id) {
                    self.adjust(selection, id, Adjust::Toggle);
                }
            }
        }
        self.state = State::Consumed;
    }

    pub(super) fn dispatch(
        &mut self,
        action: &InputAction,
        world: &mut dyn SelectionWorld,
        selection: &mut Vec<u32>,
    ) -> Outcome {
        let f = action.flags;
        if f.test(CLEAR_SELECTION) {
            self.clear_selection(selection);
            return Outcome::None;
        }
        if self.double_click(action) {
            let outcome = match self.kind {
                PressKind::OwnUnit if self.rules.tfl_flood => {
                    if let Some(&base) = selection.last() {
                        let keep = f.test(ALT) || f.test(SHIFT);
                        let list = world.same_type_flood(base);
                        let all = list.iter().all(|id| selection.contains(id));
                        if !keep {
                            self.select_nothing(selection);
                        }
                        if all {
                            self.adjust(selection, base, Adjust::Toggle);
                        } else {
                            for id in list {
                                if !selection.contains(&id) {
                                    self.adjust(selection, id, Adjust::Toggle);
                                }
                            }
                        }
                    }
                    Outcome::None
                }
                PressKind::OwnUnit => {
                    if let Some(base) = self.base_unit {
                        let keep = f.test(ALT) || f.test(SHIFT);
                        let list = world.same_type_flood(base);
                        flood_selection_capped(
                            selection,
                            &list,
                            base,
                            keep,
                            self.rules.selection_cap,
                        );
                        if !keep {
                            self.look = false;
                        }
                    }
                    Outcome::None
                }
                PressKind::AttackTarget => match &self.attack {
                    Some((attackers, target)) if !attackers.is_empty() => Outcome::AttackAgain {
                        attackers: attackers.clone(),
                        target: *target,
                        shift: f.test(SHIFT),
                    },
                    _ => Outcome::None,
                },
                PressKind::Other => Outcome::None,
            };
            self.state = State::Consumed;
            self.kind = PressKind::Other;
            return outcome;
        }
        if self.modern_mouse_controls {
            return self.dispatch_modern(action, world, selection);
        }
        let idle = self.state == State::Idle;
        let left = if idle { LEFT_PRESSED } else { LEFT_HELD };
        let right = if idle { RIGHT_PRESSED } else { RIGHT_HELD };
        if f.test(RIGHT_PRESSED) && self.right_click == RightClickMode::DeselectUnits {
            self.select_nothing(selection);
        }
        if !(f.test(left) || f.test(right)) {
            return self.release(action, world, selection);
        }
        self.gesture_button = f.test(OPTION) || f.test(RIGHT_HELD);
        match self.state {
            State::Idle if self.rules.tfl_press => return self.press_tfl(action, world, selection),
            State::Idle => return self.press(action, world, selection),
            State::ClickPending => {
                if f.test(LEFT_HELD) && self.left_drag_bands {
                    self.state = State::BandArmed;
                }
                if self.rules.tfl_drag {
                    self.drag_tfl(action, world, selection);
                } else {
                    self.drag(action, world, selection);
                }
            }
            State::Gesture | State::BandArmed | State::Band if self.rules.tfl_drag => {
                self.drag_tfl(action, world, selection)
            }
            State::Gesture | State::BandArmed | State::Band => self.drag(action, world, selection),
            State::Consumed => {}
        }
        Outcome::None
    }

    pub(super) fn release(
        &mut self,
        action: &InputAction,
        world: &mut dyn SelectionWorld,
        selection: &mut Vec<u32>,
    ) -> Outcome {
        let was = self.state;
        self.state = State::Idle;
        let mut facing = None;
        match was {
            State::Gesture => {
                let end = if self.rules.screen_gesture {
                    action.cursor
                } else {
                    self.previous.cursor
                };
                facing = Some(self.gesture_facing(world, end));
            }
            State::ClickPending | State::BandArmed => {
                if let Some(m) = self.pressed_unit
                    && !self.gesture_button
                {
                    self.select_only(selection, m);
                    self.kind = PressKind::OwnUnit;
                    self.base_unit = Some(m);
                    return Outcome::SelectOnly(m);
                }
            }
            State::Band => {
                // A lasso is closed at the release: select within the whole of it.
                if self.lasso.is_some() {
                    self.band_step(action, world, selection);
                }
                return Outcome::Released(was);
            }
            State::Idle | State::Consumed => return Outcome::None,
        }
        if selection.is_empty() || self.look {
            return Outcome::Released(was);
        }
        let shift_at = if self.rules.waypoint_shift_at_release {
            action
        } else {
            &self.anchor
        };
        match self.pick {
            PressPick::Ground(point) => Outcome::Move {
                point,
                facing,
                add_waypoint: shift_at.flags.test(SHIFT),
            },
            PressPick::Unit(_) if self.rules.unit_order => Outcome::UnitOrder { facing },
            PressPick::Unit(_) => Outcome::Released(was),
            PressPick::Other => Outcome::Released(was),
        }
    }

    pub(super) fn attack_ground_entry(&self, selection: &[u32], replay: bool) -> AttackGroundStep {
        if selection.is_empty() || self.look || replay {
            AttackGroundStep::Refused
        } else {
            AttackGroundStep::Enter
        }
    }

    pub fn attack_ground_right_press(
        &self,
        action: &InputAction,
        selection: &[u32],
        replay: bool,
    ) -> AttackGroundStep {
        if self.modern_mouse_controls {
            return AttackGroundStep::None;
        }
        let f = action.flags;
        if self.right_click == RightClickMode::AttackGround
            && f.test(RIGHT_PRESSED)
            && !f.test(CLEAR_SELECTION)
        {
            self.attack_ground_entry(selection, replay)
        } else {
            AttackGroundStep::None
        }
    }

    pub fn attack_ground_countdown(&mut self, action: &InputAction) -> AttackGroundStep {
        if self
            .presets
            .attack_ground_over(action.flags.test(ATTACK_GROUND_HELD), action.elapsed)
        {
            AttackGroundStep::Exit
        } else {
            AttackGroundStep::None
        }
    }

    pub fn attack_ground_key(
        &self,
        action: &InputAction,
        selection: &[u32],
        replay: bool,
    ) -> AttackGroundStep {
        if action.flags.test(ATTACK_GROUND_PRESSED)
            && !(self.rules.attack_key_refuses_shift && action.flags.test(SHIFT))
        {
            self.attack_ground_entry(selection, replay)
        } else {
            AttackGroundStep::None
        }
    }

    pub(super) fn select_only(&mut self, selection: &mut Vec<u32>, m: u32) {
        self.select_nothing(selection);
        self.adjust(selection, m, Adjust::Toggle);
    }
}
