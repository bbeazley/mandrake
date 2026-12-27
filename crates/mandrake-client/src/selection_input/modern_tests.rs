use super::tests::World;
use super::*;

fn modern_machine(rules: SelectionRules) -> SelectionMachine {
    let mut m = SelectionMachine::with_rules(rules);
    m.modern_mouse_controls = true;
    m
}

#[test]
fn modern_left_click_selects_and_deselects_never_moves() {
    for rules in [SelectionRules::MYTH2, SelectionRules::TFL] {
        let mut m = modern_machine(rules);
        let mut b = ActionBuilder::default();
        let mut sel = Vec::new();
        let mut w = World {
            target: Some(PressTarget::Unit(MonsterPick::own(10, false))),
            ..Default::default()
        };

        let down = b.poll(PollState {
            cursor: (50, 50),
            left: true,
            ..Default::default()
        });
        assert_eq!(m.update(&down, &mut w, &mut sel), Outcome::SelectOnly(10));
        assert_eq!(sel, vec![10]);
        assert_eq!(m.state(), State::BandArmed);

        let up = b.poll(PollState {
            cursor: (50, 50),
            ..Default::default()
        });
        assert_eq!(
            m.update(&up, &mut w, &mut sel),
            Outcome::Released(State::BandArmed)
        );
        assert_eq!(sel, vec![10]);

        // Left click empty ground deselects and never moves.
        w.target = Some(PressTarget::Ground { point: (200, 300) });
        let down = b.poll(PollState {
            cursor: (100, 100),
            left: true,
            ..Default::default()
        });
        assert_eq!(m.update(&down, &mut w, &mut sel), Outcome::None);
        assert!(sel.is_empty());
        let up = b.poll(PollState {
            cursor: (100, 100),
            ..Default::default()
        });
        assert_eq!(
            m.update(&up, &mut w, &mut sel),
            Outcome::Released(State::BandArmed)
        );
        assert!(sel.is_empty());
    }
}

#[test]
fn modern_left_drag_always_bands_even_from_selected_unit() {
    for rules in [SelectionRules::MYTH2, SelectionRules::TFL] {
        let mut m = modern_machine(rules);
        m.alternate_unit_selection = true;
        let mut b = ActionBuilder::default();
        let mut sel = vec![10, 11];
        let mut w = World {
            target: Some(PressTarget::Unit(MonsterPick::own(10, true))),
            units: vec![(20, 60, 60), (21, 70, 70)],
            ..Default::default()
        };

        let down = b.poll(PollState {
            cursor: (50, 50),
            left: true,
            ..Default::default()
        });
        assert_eq!(m.update(&down, &mut w, &mut sel), Outcome::None);
        assert_eq!(m.state(), State::BandArmed);

        let drag = b.poll(PollState {
            cursor: (80, 80),
            left: true,
            ..Default::default()
        });
        assert_eq!(m.update(&drag, &mut w, &mut sel), Outcome::None);
        assert_eq!(m.state(), State::Band);
        assert_eq!(sel, vec![20, 21]);

        let up = b.poll(PollState {
            cursor: (80, 80),
            ..Default::default()
        });
        assert_eq!(
            m.update(&up, &mut w, &mut sel),
            Outcome::Released(State::Band)
        );
        assert_eq!(sel, vec![20, 21]);
    }
}

#[test]
fn modern_left_click_selected_unit_narrows_on_release() {
    for rules in [SelectionRules::MYTH2, SelectionRules::TFL] {
        let mut m = modern_machine(rules);
        let mut b = ActionBuilder::default();
        let mut sel = vec![10, 11, 12];
        let mut w = World {
            target: Some(PressTarget::Unit(MonsterPick::own(11, true))),
            ..Default::default()
        };

        let down = b.poll(PollState {
            cursor: (50, 50),
            left: true,
            ..Default::default()
        });
        assert_eq!(m.update(&down, &mut w, &mut sel), Outcome::None);
        assert_eq!(sel, vec![10, 11, 12]);

        let up = b.poll(PollState {
            cursor: (50, 50),
            ..Default::default()
        });
        assert_eq!(m.update(&up, &mut w, &mut sel), Outcome::SelectOnly(11));
        assert_eq!(sel, vec![11]);
    }
}

#[test]
fn modern_left_double_click_floods_same_type() {
    for rules in [SelectionRules::MYTH2, SelectionRules::TFL] {
        let mut m = modern_machine(rules);
        let mut b = ActionBuilder::default();
        let mut sel = Vec::new();
        let mut w = World {
            target: Some(PressTarget::Unit(MonsterPick::own(10, false))),
            flood: vec![10, 11, 12],
            ..Default::default()
        };

        let d1 = b.poll(PollState {
            cursor: (50, 50),
            left: true,
            ..Default::default()
        });
        assert_eq!(m.update(&d1, &mut w, &mut sel), Outcome::SelectOnly(10));
        let u1 = b.poll(PollState {
            cursor: (50, 50),
            ..Default::default()
        });
        let _ = m.update(&u1, &mut w, &mut sel);

        let d2 = b.poll(PollState {
            cursor: (50, 50),
            left: true,
            ..Default::default()
        });
        assert_eq!(m.update(&d2, &mut w, &mut sel), Outcome::None);
        assert_eq!(sel, vec![10, 11, 12]);
    }
}

#[test]
fn modern_left_click_enemy_inspects_never_attacks() {
    for rules in [SelectionRules::MYTH2, SelectionRules::TFL] {
        let mut m = modern_machine(rules);
        let mut b = ActionBuilder::default();
        let mut sel = vec![10];
        let mut w = World {
            target: Some(PressTarget::Unit(MonsterPick::enemy(99))),
            ..Default::default()
        };

        let down = b.poll(PollState {
            cursor: (50, 50),
            left: true,
            ..Default::default()
        });
        assert_eq!(m.update(&down, &mut w, &mut sel), Outcome::None);
        assert!(m.looking());
        assert_eq!(sel, vec![99]);

        let up = b.poll(PollState {
            cursor: (50, 50),
            ..Default::default()
        });
        assert_eq!(m.update(&up, &mut w, &mut sel), Outcome::None);
        assert!(m.looking());
    }
}

#[test]
fn modern_left_click_look_unit_with_cursor_motion_preserves_look_selection() {
    for rules in [SelectionRules::MYTH2, SelectionRules::TFL] {
        let mut m = modern_machine(rules);
        let mut b = ActionBuilder::default();
        let mut sel = vec![10];
        let mut w = World {
            target: Some(PressTarget::Unit(MonsterPick::enemy(99))),
            ..Default::default()
        };

        let down = b.poll(PollState {
            cursor: (50, 50),
            left: true,
            ..Default::default()
        });
        assert_eq!(m.update(&down, &mut w, &mut sel), Outcome::None);
        assert_eq!(m.state(), State::Consumed);
        assert!(m.looking());
        assert_eq!(sel, vec![99]);

        let drag = b.poll(PollState {
            cursor: (58, 56),
            left: true,
            ..Default::default()
        });
        assert_eq!(m.update(&drag, &mut w, &mut sel), Outcome::None);
        assert_eq!(m.state(), State::Consumed);
        assert!(m.looking());
        assert_eq!(sel, vec![99]);

        let up = b.poll(PollState {
            cursor: (58, 56),
            ..Default::default()
        });
        assert_eq!(m.update(&up, &mut w, &mut sel), Outcome::None);
        assert_eq!(m.state(), State::Idle);
        assert!(m.looking());
        assert_eq!(sel, vec![99]);
    }
}

#[test]
fn modern_right_click_moves_shift_waypoints_and_drag_sets_facing() {
    for rules in [SelectionRules::MYTH2, SelectionRules::TFL] {
        let mut m = modern_machine(rules);
        let mut b = ActionBuilder::default();
        let mut sel = vec![10];
        let mut w = World {
            target: Some(PressTarget::Ground {
                point: (1000, 2000),
            }),
            gesture: Some((1500, 2000)),
            ..Default::default()
        };

        // Simple right click -> Move without facing.
        let down = b.poll(PollState {
            cursor: (50, 50),
            right: true,
            ..Default::default()
        });
        assert_eq!(m.update(&down, &mut w, &mut sel), Outcome::None);
        assert_eq!(m.state(), State::ClickPending);
        let up = b.poll(PollState {
            cursor: (50, 50),
            ..Default::default()
        });
        assert_eq!(
            m.update(&up, &mut w, &mut sel),
            Outcome::Move {
                point: (1000, 2000),
                facing: None,
                add_waypoint: false,
            }
        );

        // Shift + right click -> Move with add_waypoint = true.
        let down = b.poll(PollState {
            cursor: (50, 50),
            right: true,
            shift: true,
            ..Default::default()
        });
        assert_eq!(m.update(&down, &mut w, &mut sel), Outcome::None);
        let up = b.poll(PollState {
            cursor: (50, 50),
            shift: true,
            ..Default::default()
        });
        assert_eq!(
            m.update(&up, &mut w, &mut sel),
            Outcome::Move {
                point: (1000, 2000),
                facing: None,
                add_waypoint: true,
            }
        );

        // Right drag held past SLOW_PRESS_TICKS -> Gesture (never bands) and emits facing.
        let down = b.poll(PollState {
            cursor: (50, 50),
            right: true,
            ..Default::default()
        });
        assert_eq!(m.update(&down, &mut w, &mut sel), Outcome::None);
        for _ in 0..=SLOW_PRESS_TICKS + 2 {
            let hold = b.poll(PollState {
                cursor: (70, 50),
                right: true,
                ..Default::default()
            });
            assert_eq!(m.update(&hold, &mut w, &mut sel), Outcome::None);
            assert_eq!(m.state(), State::Gesture);
        }
        let up = b.poll(PollState {
            cursor: (70, 50),
            ..Default::default()
        });
        assert!(matches!(
            m.update(&up, &mut w, &mut sel),
            Outcome::Move {
                point: (1000, 2000),
                facing: Some(_),
                add_waypoint: false,
            }
        ));
    }
}

#[test]
fn modern_right_click_enemy_attacks_and_double_right_click_focus_fires() {
    for rules in [SelectionRules::MYTH2, SelectionRules::TFL] {
        let mut m = modern_machine(rules);
        let mut b = ActionBuilder::default();
        let mut sel = vec![10, 11];
        let mut w = World {
            target: Some(PressTarget::Unit(MonsterPick::enemy(99))),
            ..Default::default()
        };

        let d1 = b.poll(PollState {
            cursor: (50, 50),
            right: true,
            ..Default::default()
        });
        assert_eq!(
            m.update(&d1, &mut w, &mut sel),
            Outcome::Attack { target: 99 }
        );
        let u1 = b.poll(PollState {
            cursor: (50, 50),
            ..Default::default()
        });
        assert_eq!(m.update(&u1, &mut w, &mut sel), Outcome::None);

        let d2 = b.poll(PollState {
            cursor: (50, 50),
            right: true,
            ..Default::default()
        });
        assert_eq!(
            m.update(&d2, &mut w, &mut sel),
            Outcome::AttackAgain {
                attackers: vec![10, 11],
                target: 99,
                shift: false,
            }
        );
    }
}

#[test]
fn modern_right_click_own_unit_falls_back_to_move_without_changing_selection() {
    for rules in [SelectionRules::MYTH2, SelectionRules::TFL] {
        let mut m = modern_machine(rules);
        let mut b = ActionBuilder::default();
        let mut sel = vec![10, 11];
        let mut w = World {
            target: Some(PressTarget::Unit(MonsterPick::own(12, false))),
            polygon: Some(PressTarget::Ground { point: (500, 600) }),
            ..Default::default()
        };

        let down = b.poll(PollState {
            cursor: (50, 50),
            right: true,
            ..Default::default()
        });
        assert_eq!(m.update(&down, &mut w, &mut sel), Outcome::None);
        assert_eq!(sel, vec![10, 11]);
        let up = b.poll(PollState {
            cursor: (50, 50),
            ..Default::default()
        });
        assert_eq!(
            m.update(&up, &mut w, &mut sel),
            Outcome::Move {
                point: (500, 600),
                facing: None,
                add_waypoint: false,
            }
        );
        assert_eq!(sel, vec![10, 11]);
    }
}

#[test]
fn modern_right_click_pickup_and_empty_selection() {
    for rules in [SelectionRules::MYTH2, SelectionRules::TFL] {
        let mut m = modern_machine(rules);
        let mut b = ActionBuilder::default();
        let mut sel = vec![10];
        let mut w = World {
            target: Some(PressTarget::Ground { point: (100, 100) }),
            objects: vec![(3, 42, vec![10])],
            ..Default::default()
        };

        let down = b.poll(PollState {
            cursor: (50, 50),
            right: true,
            ..Default::default()
        });
        assert_eq!(
            m.update(&down, &mut w, &mut sel),
            Outcome::PickUp {
                index: 3,
                identifier: 42,
                units: vec![10],
            }
        );
        let up = b.poll(PollState {
            cursor: (50, 50),
            ..Default::default()
        });
        assert_eq!(m.update(&up, &mut w, &mut sel), Outcome::None);

        // Empty selection: right click does nothing.
        sel.clear();
        let down = b.poll(PollState {
            cursor: (50, 50),
            right: true,
            ..Default::default()
        });
        assert_eq!(m.update(&down, &mut w, &mut sel), Outcome::None);
        let up = b.poll(PollState {
            cursor: (50, 50),
            ..Default::default()
        });
        assert_eq!(m.update(&up, &mut w, &mut sel), Outcome::None);
    }
}

#[test]
fn modern_right_click_mode_options_do_not_interfere() {
    for mode in [
        RightClickMode::Ignored,
        RightClickMode::AttackGround,
        RightClickMode::DeselectUnits,
    ] {
        let mut m = modern_machine(SelectionRules::MYTH2);
        m.right_click = mode;
        let mut b = ActionBuilder::default();
        let mut sel = vec![10];
        let mut w = World {
            target: Some(PressTarget::Ground { point: (300, 400) }),
            ..Default::default()
        };

        let down = b.poll(PollState {
            cursor: (50, 50),
            right: true,
            ..Default::default()
        });
        assert_eq!(
            m.attack_ground_right_press(&down, &sel, false),
            AttackGroundStep::None
        );
        assert_eq!(m.update(&down, &mut w, &mut sel), Outcome::None);
        assert_eq!(sel, vec![10]);

        let up = b.poll(PollState {
            cursor: (50, 50),
            ..Default::default()
        });
        assert_eq!(
            m.update(&up, &mut w, &mut sel),
            Outcome::Move {
                point: (300, 400),
                facing: None,
                add_waypoint: false,
            }
        );
    }
}

#[test]
fn modern_attack_ground_and_special_work_on_left_and_right_click() {
    for rules in [SelectionRules::MYTH2, SelectionRules::TFL] {
        for use_left in [true, false] {
            let mut m = modern_machine(rules);
            let mut b = ActionBuilder::default();
            let mut sel = vec![10];
            let mut w = World {
                polygon: Some(PressTarget::Ground { point: (700, 800) }),
                target: Some(PressTarget::Ground { point: (700, 800) }),
                ..Default::default()
            };

            m.context.selection_mode = 2;
            let down = b.poll(PollState {
                cursor: (50, 50),
                left: use_left,
                right: !use_left,
                ..Default::default()
            });
            assert_eq!(
                m.update(&down, &mut w, &mut sel),
                Outcome::AttackGround {
                    point: (700, 800),
                    special: false,
                }
            );
            let up = b.poll(PollState {
                cursor: (50, 50),
                ..Default::default()
            });
            let _ = m.update(&up, &mut w, &mut sel);

            m.context.selection_mode = 3;
            let down = b.poll(PollState {
                cursor: (50, 50),
                left: use_left,
                right: !use_left,
                ..Default::default()
            });
            assert_eq!(
                m.update(&down, &mut w, &mut sel),
                Outcome::AttackGround {
                    point: (700, 800),
                    special: true,
                }
            );
            let up = b.poll(PollState {
                cursor: (50, 50),
                ..Default::default()
            });
            let _ = m.update(&up, &mut w, &mut sel);
        }
    }
}
