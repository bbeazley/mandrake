use super::rules::band_rect;
use super::*;

impl SelectionMachine {
    pub(super) fn press(
        &mut self,
        action: &InputAction,
        world: &mut dyn SelectionWorld,
        selection: &mut Vec<u32>,
    ) -> Outcome {
        let f = action.flags;
        let (shift, alt, control) = (f.test(SHIFT), f.test(ALT), f.test(CONTROL));
        if self.look {
            self.select_nothing(selection);
        }
        self.pressed_unit = None;
        let mode = self.context.selection_mode;
        let target = if mode == 2 {
            world.polygon_target(action.cursor)
        } else {
            world.press_target(action.cursor)
        };
        let target = if let PressTarget::Unit(p) = target {
            let can = if mode == 3 {
                world.special_against_friendlies(selection)
            } else {
                Vec::new()
            };
            let press = monster_press(
                &p,
                f.test(OPTION),
                shift,
                selection.len(),
                &self.context,
                !can.is_empty(),
            );
            match press {
                MonsterPress::SpecialAttack => selection.retain(|id| can.contains(id)),
                MonsterPress::SpecialEmptied { .. } => selection.clear(),
                _ => {}
            }
            let near_own = p.near_miss
                && !shift
                && !alt
                && matches!(
                    press,
                    MonsterPress::Own | MonsterPress::SpecialEmptied { own: true }
                );
            if near_own {
                self.pressed_unit = Some(p.id);
            }
            if press == MonsterPress::Through || near_own {
                (world.polygon_target(action.cursor), press)
            } else {
                (PressTarget::Unit(p), press)
            }
        } else {
            (target, MonsterPress::Nothing)
        };
        let (target, press) = target;
        let second = !matches!(target, PressTarget::Unit(_));
        if second
            && matches!(mode, -1 | 9)
            && !selection.is_empty()
            && !self.look
            && let Some((index, identifier)) = world.pick_up_target(action.cursor, selection)
        {
            self.pick = PressPick::Other;
            self.state = State::Consumed;
            self.anchor = *action;
            self.kind = PressKind::Other;
            return Outcome::PickUp {
                index,
                identifier,
                units: selection.clone(),
            };
        }
        self.pick = match target {
            PressTarget::Unit(p) => PressPick::Unit(p.id),
            PressTarget::Ground { point } => PressPick::Ground(point),
            PressTarget::Model { .. } | PressTarget::Nothing => PressPick::Other,
        };
        let mut outcome = Outcome::None;
        let mut kind = PressKind::Other;
        let next = match target {
            PressTarget::Unit(p) => match press {
                MonsterPress::Attack | MonsterPress::SpecialAttack => {
                    if self.context.selection_mode != 3 {
                        self.attack = Some((selection.clone(), p.id));
                        kind = PressKind::AttackTarget;
                    }
                    outcome = Outcome::Attack { target: p.id };
                    Some(State::Consumed)
                }
                MonsterPress::Look | MonsterPress::SpecialEmptied { own: false } => {
                    self.select_nothing(selection);
                    self.adjust(selection, p.id, Adjust::Toggle);
                    self.look = true;
                    Some(State::Consumed)
                }
                MonsterPress::Nothing | MonsterPress::Through => None,
                MonsterPress::Own | MonsterPress::SpecialEmptied { own: true } => {
                    let (next, own) = self.own_unit_press(&p, shift, alt, selection);
                    if next.is_some() {
                        kind = PressKind::OwnUnit;
                    }
                    outcome = own;
                    next
                }
            },
            PressTarget::Ground { .. } | PressTarget::Model { .. } => {
                let model = matches!(target, PressTarget::Model { .. });
                if mode != 2 && (shift || alt) {
                    Some(if control && !model {
                        State::Consumed
                    } else {
                        State::BandArmed
                    })
                } else if selection.is_empty() {
                    Some(State::BandArmed)
                } else if mode == 2 || mode == 3 {
                    let special = mode == 3;
                    outcome = match target {
                        PressTarget::Model { point } => Outcome::AttackModel { point, special },
                        PressTarget::Ground { point } => Outcome::AttackGround { point, special },
                        _ => unreachable!(),
                    };
                    Some(State::Consumed)
                } else {
                    self.rest_ticks = -1;
                    Some(State::ClickPending)
                }
            }
            PressTarget::Nothing => Some(State::Consumed),
        };
        if let Some(next) = next {
            self.state = next;
            self.anchor = *action;
            self.kind = kind;
        }
        outcome
    }

    pub(super) fn press_tfl(
        &mut self,
        action: &InputAction,
        world: &mut dyn SelectionWorld,
        selection: &mut Vec<u32>,
    ) -> Outcome {
        let f = action.flags;
        let (shift, alt) = (f.test(SHIFT), f.test(ALT));
        self.pressed_unit = None;
        self.anchor = *action;
        self.kind = PressKind::Other;
        let mode = self.context.selection_mode;
        let target = if mode == 2 {
            world.polygon_target(action.cursor)
        } else {
            world.press_target(action.cursor)
        };
        let commandable = !selection.is_empty() && !self.look;
        if !matches!(target, PressTarget::Unit(_))
            && mode == -1
            && commandable
            && let Some((index, identifier)) = world.pick_up_target(action.cursor, selection)
        {
            self.pick = PressPick::Other;
            self.state = State::Consumed;
            return Outcome::PickUp {
                index,
                identifier,
                units: selection.clone(),
            };
        }
        self.pick = match target {
            PressTarget::Unit(p) => PressPick::Unit(p.id),
            PressTarget::Ground { point } => PressPick::Ground(point),
            PressTarget::Model { .. } | PressTarget::Nothing => PressPick::Other,
        };
        let attack_mode = mode == 2 || mode == 3;
        let special = mode == 3;
        let (next, outcome) = match target {
            PressTarget::Unit(p) => match tfl_monster_press(&p, commandable, special) {
                MonsterPress::Attack => {
                    if !special {
                        self.attack = Some((selection.clone(), p.id));
                        self.kind = PressKind::AttackTarget;
                    }
                    (State::Consumed, Outcome::Attack { target: p.id })
                }
                MonsterPress::Look => {
                    self.select_nothing(selection);
                    self.adjust(selection, p.id, Adjust::Toggle);
                    self.look = true;
                    (State::Consumed, Outcome::None)
                }
                _ => {
                    let (next, own) = self.own_unit_press(&p, shift, false, selection);
                    self.kind = PressKind::OwnUnit;
                    (next.unwrap_or(State::Consumed), own)
                }
            },
            PressTarget::Ground { point } if !shift && commandable && attack_mode => {
                (State::Consumed, Outcome::AttackGround { point, special })
            }
            PressTarget::Model { point } if !shift && !alt && commandable && attack_mode => {
                (State::Consumed, Outcome::AttackModel { point, special })
            }
            PressTarget::Ground { .. } if !shift && commandable => {
                (State::ClickPending, Outcome::None)
            }
            PressTarget::Nothing if mode == 2 => {
                self.select_nothing(selection);
                (State::Consumed, Outcome::None)
            }
            _ => (State::BandArmed, Outcome::None),
        };
        self.state = next;
        outcome
    }

    pub(super) fn drag_tfl(
        &mut self,
        action: &InputAction,
        world: &mut dyn SelectionWorld,
        selection: &mut Vec<u32>,
    ) {
        let pending = self.state == State::ClickPending;
        if (pending || self.state == State::Gesture) && !self.gesture_button {
            let dx = f64::from(i32::from(action.cursor.0) - i32::from(self.anchor.cursor.0));
            let dy = f64::from(i32::from(action.cursor.1) - i32::from(self.anchor.cursor.1));
            if action.time - self.anchor.time > SLOW_PRESS_TICKS
                || (dx * dx + dy * dy).sqrt() as i32 > self.rules.far_drag
            {
                self.state = if matches!(self.pick, PressPick::Unit(_)) {
                    State::Consumed
                } else {
                    State::BandArmed
                };
            }
        }
        if matches!(self.state, State::ClickPending | State::BandArmed)
            && chebyshev(action.cursor, self.anchor.cursor) >= DRAG_GROUND
        {
            if self.state == State::ClickPending {
                self.state = State::Gesture;
            } else if self.alternate_unit_selection {
                self.saved_selection = selection.clone();
                if !selection.is_empty() && !action.flags.test(SHIFT) && !action.flags.test(ALT) {
                    self.state = State::Gesture;
                } else {
                    self.state = State::Band;
                }
            } else {
                if !action.flags.test(SHIFT) {
                    self.select_nothing(selection);
                }
                self.saved_selection = selection.clone();
                self.state = State::Band;
            }
        }
        if self.state == State::Band {
            self.bounds = band_rect(self.anchor.cursor, action.cursor);
            self.select_nothing(selection);
            for id in self.saved_selection.clone() {
                self.adjust(selection, id, Adjust::Toggle);
            }
            for id in world.band_units(self.bounds) {
                self.adjust(selection, id, Adjust::Add);
            }
        }
    }

    pub(super) fn own_unit_press(
        &mut self,
        p: &MonsterPick,
        shift: bool,
        alt: bool,
        selection: &mut Vec<u32>,
    ) -> (Option<State>, Outcome) {
        let m = p.id;
        let selected = selection.contains(&m);
        if shift {
            self.adjust(selection, m, Adjust::Toggle);
            self.base_unit = Some(m);
            let outcome = if selected {
                Outcome::None
            } else {
                Outcome::Added(m)
            };
            return (Some(State::Consumed), outcome);
        }
        if alt {
            if selected {
                self.adjust(selection, m, Adjust::Remove);
                self.base_unit = Some(m);
                return (Some(State::Consumed), Outcome::None);
            }
            return (None, Outcome::None);
        }
        self.rest_ticks = -1;
        self.base_unit = Some(m);
        if selected {
            self.pressed_unit = Some(m);
            (Some(State::ClickPending), Outcome::None)
        } else {
            self.select_only(selection, m);
            (Some(State::ClickPending), Outcome::SelectOnly(m))
        }
    }

    pub(super) fn drag(
        &mut self,
        action: &InputAction,
        world: &mut dyn SelectionWorld,
        selection: &mut Vec<u32>,
    ) {
        // A lasso is a band wherever it started (on a unit, or as an order's drag): the player
        // drew round what they want.
        if self.lasso.is_some()
            && !self.gesture_button
            && matches!(
                self.state,
                State::ClickPending | State::Gesture | State::BandArmed
            )
        {
            let f = action.flags;
            if !f.test(SHIFT) && !f.test(ALT) {
                selection.clear();
            }
            self.saved_selection = selection.clone();
            self.pressed_unit = None;
            self.state = State::Band;
        }
        let pending = self.state == State::ClickPending;
        let threshold = match self.state {
            State::ClickPending | State::Gesture
                if self.gesture_button || matches!(self.pick, PressPick::Unit(_)) =>
            {
                pending.then_some(GESTURE_DRAG_TARGET)
            }
            State::ClickPending | State::Gesture => {
                let from_press = euclid(action.cursor, self.anchor.cursor);
                let speed = euclid(action.cursor, self.previous.cursor);
                if speed > MOVING_SPEED {
                    self.rest_ticks = 0;
                } else if self.rest_ticks != -1 {
                    self.rest_ticks += action.elapsed;
                }
                if action.time - self.anchor.time > SLOW_PRESS_TICKS
                    || from_press > FAR_DRAG
                    || self.rest_ticks > REST_TICKS
                {
                    self.state = State::BandArmed;
                    Some(DRAG_GROUND)
                } else {
                    pending.then_some(DRAG_GROUND)
                }
            }
            State::BandArmed => Some(DRAG_GROUND),
            State::Band => None,
            State::Idle | State::Consumed => return,
        };
        if let Some(t) = threshold
            && chebyshev(action.cursor, self.anchor.cursor) >= t
        {
            match self.state {
                State::ClickPending => self.state = State::Gesture,
                State::BandArmed => {
                    let f = action.flags;
                    if self.alternate_unit_selection {
                        self.saved_selection = selection.clone();
                        if !selection.is_empty() && !f.test(SHIFT) && !f.test(ALT) {
                            self.state = State::Gesture;
                        } else {
                            self.state = State::Band;
                        }
                    } else {
                        if !f.test(SHIFT) && !f.test(ALT) {
                            selection.clear();
                        }
                        self.saved_selection = selection.clone();
                        self.state = State::Band;
                    }
                }
                _ => {}
            }
        }
        if self.state == State::Band {
            self.band_step(action, world, selection);
        }
    }

    pub(super) fn band_step(
        &mut self,
        action: &InputAction,
        world: &mut dyn SelectionWorld,
        selection: &mut Vec<u32>,
    ) {
        let subtract = self.anchor.flags.test(ALT);
        let picked = if let Some(lasso) = self.lasso.as_deref() {
            self.bounds = crate::touch_input::polygon_bounds(lasso);
            world.lasso_units(lasso)
        } else {
            self.bounds = band_rect(self.anchor.cursor, action.cursor);
            world.band_units(self.bounds)
        };
        let mut wanted = self.saved_selection.clone();
        let cap = self.rules.selection_cap;
        for id in picked {
            if wanted.len() >= cap {
                break;
            }
            band_list_add(&mut wanted, id, subtract, cap);
        }
        let removed: Vec<u32> = selection
            .iter()
            .copied()
            .filter(|id| !wanted.contains(id))
            .collect();
        let added: Vec<u32> = wanted
            .iter()
            .copied()
            .filter(|id| !selection.contains(id))
            .collect();
        for id in added {
            if selection.len() >= cap {
                break;
            }
            selection.push(id);
        }
        selection.retain(|id| !removed.contains(id));
    }
}

pub fn flood_selection_capped(
    selection: &mut Vec<u32>,
    list: &[u32],
    base: u32,
    keep: bool,
    cap: usize,
) {
    let all_selected = list.iter().all(|id| selection.contains(id));
    if !keep {
        selection.clear();
    }
    let toggle = |selection: &mut Vec<u32>, id: u32| {
        if let Some(i) = selection.iter().position(|&x| x == id) {
            selection.remove(i);
        } else if selection.len() < cap {
            selection.push(id);
        }
    };
    if all_selected {
        toggle(selection, base);
        return;
    }
    for &id in list {
        if !selection.contains(&id) {
            toggle(selection, id);
        }
    }
}

fn band_list_add(list: &mut Vec<u32>, id: u32, subtract: bool, cap: usize) {
    match (list.iter().position(|&x| x == id), subtract) {
        (Some(i), true) => {
            list.remove(i);
        }
        (None, false) if list.len() < cap => list.push(id),
        _ => {}
    }
}
