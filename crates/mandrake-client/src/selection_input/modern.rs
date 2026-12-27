use super::rules::band_rect;
use super::*;

impl SelectionMachine {
    pub(super) fn dispatch_modern(
        &mut self,
        action: &InputAction,
        world: &mut dyn SelectionWorld,
        selection: &mut Vec<u32>,
    ) -> Outcome {
        let f = action.flags;
        if self.state == State::Idle {
            if f.test(LEFT_PRESSED) {
                return self.press_modern_left(action, world, selection);
            }
            if f.test(RIGHT_PRESSED) {
                return self.press_modern_right(action, world, selection);
            }
            return Outcome::None;
        }
        let still_held = if self.state == State::Consumed {
            f.test(LEFT_HELD) || f.test(RIGHT_HELD)
        } else if self.gesture_button {
            f.test(RIGHT_HELD)
        } else {
            f.test(LEFT_HELD)
        };
        if !still_held {
            return self.release(action, world, selection);
        }
        if self.state != State::Consumed {
            self.drag_modern(action, world, selection);
        }
        Outcome::None
    }

    pub(super) fn press_modern_left(
        &mut self,
        action: &InputAction,
        world: &mut dyn SelectionWorld,
        selection: &mut Vec<u32>,
    ) -> Outcome {
        let f = action.flags;
        let (shift, alt) = (f.test(SHIFT), f.test(ALT));
        let mode = self.context.selection_mode;
        self.gesture_button = false;
        self.pressed_unit = None;
        self.anchor = *action;
        self.kind = PressKind::Other;
        self.pick = PressPick::Other;

        if !selection.is_empty() && !self.look && (mode == 2 || mode == 3) {
            let special = mode == 3;
            let mut target = if mode == 2 {
                world.polygon_target(action.cursor)
            } else {
                world.press_target(action.cursor)
            };
            if let PressTarget::Unit(p) = target {
                if self.rules.tfl_press {
                    if tfl_monster_press(&p, true, true) == MonsterPress::Attack {
                        self.state = State::Consumed;
                        return Outcome::Attack { target: p.id };
                    }
                    self.state = State::Consumed;
                    return Outcome::None;
                }
                let can = world.special_against_friendlies(selection);
                let press = monster_press(
                    &p,
                    f.test(OPTION),
                    shift,
                    selection.len(),
                    &self.context,
                    !can.is_empty(),
                );
                match press {
                    MonsterPress::Attack => {
                        self.state = State::Consumed;
                        return Outcome::Attack { target: p.id };
                    }
                    MonsterPress::SpecialAttack => {
                        selection.retain(|id| can.contains(id));
                        self.state = State::Consumed;
                        return Outcome::Attack { target: p.id };
                    }
                    MonsterPress::Through => {
                        target = world.polygon_target(action.cursor);
                    }
                    MonsterPress::SpecialEmptied { .. } => {
                        selection.clear();
                        self.state = State::Consumed;
                        return Outcome::None;
                    }
                    _ => {
                        self.state = State::Consumed;
                        return Outcome::None;
                    }
                }
            }
            self.state = State::Consumed;
            return match target {
                PressTarget::Ground { point } => Outcome::AttackGround { point, special },
                PressTarget::Model { point } => Outcome::AttackModel { point, special },
                _ => Outcome::None,
            };
        }

        if self.look {
            self.select_nothing(selection);
        }

        match world.press_target(action.cursor) {
            PressTarget::Unit(p) if p.evaluation & EVAL_CONTROLLED != 0 && !p.forced => {
                let m = p.id;
                let selected = selection.contains(&m);
                if shift {
                    self.adjust(selection, m, Adjust::Toggle);
                    self.base_unit = Some(m);
                    self.kind = PressKind::OwnUnit;
                    self.state = State::Consumed;
                    return if selected {
                        Outcome::None
                    } else {
                        Outcome::Added(m)
                    };
                }
                if alt {
                    if selected {
                        self.adjust(selection, m, Adjust::Remove);
                        self.base_unit = Some(m);
                        self.state = State::Consumed;
                    } else {
                        self.state = State::BandArmed;
                    }
                    return Outcome::None;
                }
                self.base_unit = Some(m);
                self.kind = PressKind::OwnUnit;
                self.state = State::BandArmed;
                if selected {
                    self.pressed_unit = Some(m);
                    Outcome::None
                } else {
                    self.select_only(selection, m);
                    Outcome::SelectOnly(m)
                }
            }
            PressTarget::Unit(p) => {
                if !p.forced || p.ambient {
                    self.select_nothing(selection);
                    self.adjust(selection, p.id, Adjust::Toggle);
                    self.look = true;
                    self.state = State::Consumed;
                } else {
                    if !shift && !alt {
                        self.select_nothing(selection);
                    }
                    self.state = State::BandArmed;
                }
                Outcome::None
            }
            PressTarget::Ground { .. } | PressTarget::Model { .. } | PressTarget::Nothing => {
                if !shift && !alt {
                    self.select_nothing(selection);
                }
                self.state = State::BandArmed;
                Outcome::None
            }
        }
    }

    pub(super) fn press_modern_right(
        &mut self,
        action: &InputAction,
        world: &mut dyn SelectionWorld,
        selection: &mut Vec<u32>,
    ) -> Outcome {
        let f = action.flags;
        let shift = f.test(SHIFT);
        let mode = self.context.selection_mode;
        self.gesture_button = true;
        self.pressed_unit = None;
        self.anchor = *action;
        self.kind = PressKind::Other;
        self.pick = PressPick::Other;

        if selection.is_empty() || self.look {
            self.state = State::Consumed;
            return Outcome::None;
        }

        let mut target = if mode == 2 {
            world.polygon_target(action.cursor)
        } else {
            world.press_target(action.cursor)
        };

        if let PressTarget::Unit(p) = target {
            let attacked = if self.rules.tfl_press {
                tfl_monster_press(&p, true, mode == 3) == MonsterPress::Attack
            } else {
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
                    MonsterPress::Attack => true,
                    MonsterPress::SpecialAttack => {
                        selection.retain(|id| can.contains(id));
                        true
                    }
                    _ => false,
                }
            };
            if attacked {
                if mode != 3 {
                    self.attack = Some((selection.clone(), p.id));
                    self.kind = PressKind::AttackTarget;
                }
                self.state = State::Consumed;
                return Outcome::Attack { target: p.id };
            }
            target = world.polygon_target(action.cursor);
        }

        let pickup_mode = if self.rules.tfl_press {
            mode == -1
        } else {
            matches!(mode, -1 | 9)
        };
        if pickup_mode
            && let Some((index, identifier)) = world.pick_up_target(action.cursor, selection)
        {
            self.state = State::Consumed;
            return Outcome::PickUp {
                index,
                identifier,
                units: selection.clone(),
            };
        }

        if mode == 2 || mode == 3 {
            let special = mode == 3;
            self.state = State::Consumed;
            return match target {
                PressTarget::Ground { point } => Outcome::AttackGround { point, special },
                PressTarget::Model { point } => Outcome::AttackModel { point, special },
                _ => Outcome::None,
            };
        }

        let ground_point = match target {
            PressTarget::Ground { point } => Some(point),
            PressTarget::Model { .. } | PressTarget::Nothing | PressTarget::Unit(_) => {
                world.gesture_point(action.cursor)
            }
        };
        if let Some(point) = ground_point {
            self.pick = PressPick::Ground(point);
            self.rest_ticks = -1;
            self.state = State::ClickPending;
        } else {
            self.state = State::Consumed;
        }
        Outcome::None
    }

    pub(super) fn drag_modern(
        &mut self,
        action: &InputAction,
        world: &mut dyn SelectionWorld,
        selection: &mut Vec<u32>,
    ) {
        match self.state {
            State::ClickPending => {
                if self.gesture_button
                    && chebyshev(action.cursor, self.anchor.cursor) >= GESTURE_DRAG_TARGET
                {
                    self.state = State::Gesture;
                }
            }
            State::BandArmed => {
                if chebyshev(action.cursor, self.anchor.cursor) >= DRAG_GROUND {
                    let f = action.flags;
                    if self.look || (!f.test(SHIFT) && !f.test(ALT)) {
                        self.select_nothing(selection);
                    }
                    self.saved_selection = selection.clone();
                    self.state = State::Band;
                }
            }
            State::Gesture | State::Band | State::Idle | State::Consumed => {}
        }
        if self.state == State::Band {
            if self.rules.tfl_drag {
                self.bounds = band_rect(self.anchor.cursor, action.cursor);
                self.select_nothing(selection);
                for id in self.saved_selection.clone() {
                    self.adjust(selection, id, Adjust::Toggle);
                }
                for id in world.band_units(self.bounds) {
                    self.adjust(selection, id, Adjust::Add);
                }
            } else {
                self.band_step(action, world, selection);
            }
        }
    }
}
