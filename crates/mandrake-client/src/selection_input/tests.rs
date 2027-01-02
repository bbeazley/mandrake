use super::*;

#[derive(Default)]
pub(super) struct World {
    pub(super) polygon: Option<PressTarget>,
    pub(super) target: Option<PressTarget>,
    pub(super) units: Vec<(u32, i32, i32)>,
    pub(super) band_queries: usize,
    pub(super) gesture: Option<(i32, i32)>,
    pub(super) gesture_cursor: Option<(i16, i16)>,
    pub(super) location: Option<(i32, i32)>,
    pub(super) flood: Vec<u32>,
    pub(super) controlled: bool,
    pub(super) hidden: Vec<u32>,
    pub(super) objects: Vec<(i16, i16, Vec<u32>)>,
}

impl SelectionWorld for World {
    fn pick_up_target(&mut self, _: (i16, i16), selection: &[u32]) -> Option<(i16, i16)> {
        self.objects
            .iter()
            .find(|(_, _, can)| selection.iter().all(|u| can.contains(u)))
            .map(|&(index, identifier, _)| (index, identifier))
    }

    fn press_target(&mut self, _: (i16, i16)) -> PressTarget {
        self.target.unwrap_or(PressTarget::Ground { point: (0, 0) })
    }

    fn polygon_target(&mut self, cursor: (i16, i16)) -> PressTarget {
        self.polygon.unwrap_or_else(|| {
            self.gesture_point(cursor)
                .map_or(PressTarget::Nothing, |point| PressTarget::Ground { point })
        })
    }

    fn gesture_point(&mut self, cursor: (i16, i16)) -> Option<(i32, i32)> {
        self.gesture_cursor = Some(cursor);
        self.gesture
    }

    fn unit_location(&mut self, _: u32) -> Option<(i32, i32)> {
        self.location
    }

    fn same_type_flood(&mut self, base: u32) -> Vec<u32> {
        if self.flood.is_empty() {
            vec![base]
        } else {
            self.flood.clone()
        }
    }

    fn all_controlled(&mut self, _: &[u32]) -> bool {
        self.controlled
    }

    fn monster_visible(&mut self, id: u32) -> bool {
        !self.hidden.contains(&id)
    }

    fn band_units(&mut self, r: PixelRect) -> Vec<u32> {
        self.band_queries += 1;
        self.units
            .iter()
            .filter(|&&(_, x, y)| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
            .map(|&(id, _, _)| id)
            .collect()
    }
}

pub(super) fn poll(b: &mut ActionBuilder, cursor: (i16, i16), left: bool) -> InputAction {
    b.poll(PollState {
        cursor,
        left,
        ..Default::default()
    })
}

#[test]
fn tfl_adjust_modes_and_the_30_cap() {
    let mut m = SelectionMachine::with_rules(SelectionRules::TFL);
    let mut sel = Vec::new();
    m.adjust(&mut sel, 1, Adjust::Remove);
    assert_eq!(
        m.take_changes(),
        SelectionChanges::default(),
        "mode 1, not in"
    );
    m.adjust(&mut sel, 1, Adjust::Add);
    assert_eq!(sel, [1]);
    assert!(m.take_changes().adjusted);
    m.adjust(&mut sel, 1, Adjust::Add);
    assert!(!m.take_changes().adjusted, "mode 0, in already");
    m.adjust(&mut sel, 1, Adjust::Toggle);
    assert!(sel.is_empty() && m.take_changes().adjusted);
    for id in 0..40 {
        m.adjust(&mut sel, id, Adjust::Add);
    }
    assert_eq!(sel, (0..30).collect::<Vec<_>>());
    let _ = m.take_changes();
    m.adjust(&mut sel, 99, Adjust::Toggle);
    assert_eq!(sel.len(), 30);
    assert!(
        m.take_changes().adjusted,
        "the refused add clears the markers too"
    );
    let mut m2 = SelectionMachine::default();
    let mut sel = Vec::new();
    for id in 0..200 {
        m2.adjust(&mut sel, id, Adjust::Add);
    }
    assert_eq!(sel.len(), SELECTION_LIMIT);
}

#[test]
fn tfl_band_is_select_nothing_each_poll_and_holds_30() {
    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine::with_rules(SelectionRules::TFL);
    let mut w = World {
        units: (0..40).map(|i| (100 + i, 10 + i as i32, 10)).collect(),
        ..World::default()
    };
    let mut sel = vec![7];
    m.update(&poll(&mut b, (0, 0), false), &mut w, &mut sel);
    let mut shift = PollState {
        cursor: (0, 0),
        left: true,
        shift: true,
        ..Default::default()
    };
    m.update(&b.poll(shift), &mut w, &mut sel);
    assert_eq!(m.state(), State::BandArmed);
    shift.cursor = (5, 5);
    m.update(&b.poll(shift), &mut w, &mut sel);
    assert!(!m.take_changes().nothing);
    shift.cursor = (100, 20);
    m.update(&b.poll(shift), &mut w, &mut sel);
    assert_eq!(m.state(), State::Band);
    assert!(
        m.take_changes().nothing,
        "the band's poll is select_nothing"
    );
    assert_eq!(sel.len(), 30);
    assert_eq!(sel[0], 7);
    assert_eq!(&sel[1..], (100..129).collect::<Vec<_>>());
    let mut clear = sel.clone();
    m.clear_selection(&mut clear);
    assert!(m.take_changes().nothing);
    assert_eq!(clear, [7], "a band is undone to the selection before it");
}

#[test]
fn tfl_flood_of_a_type_all_selected_keeps_the_one() {
    let mut m = SelectionMachine::with_rules(SelectionRules::TFL);
    let mut w = World {
        target: Some(PressTarget::Unit(MonsterPick::own(3, false))),
        flood: vec![2, 3],
        ..World::default()
    };
    let mut b = ActionBuilder::default();
    let mut sel = vec![2];
    m.update(&poll(&mut b, (0, 0), false), &mut w, &mut sel);
    let added = m.update(
        &b.poll(PollState {
            left: true,
            shift: true,
            ..Default::default()
        }),
        &mut w,
        &mut sel,
    );
    assert_eq!(added, Outcome::Added(3));
    assert_eq!(sel, [2, 3]);
    m.update(&poll(&mut b, (0, 0), false), &mut w, &mut sel);
    let double = poll(&mut b, (0, 0), true);
    assert!(double.flags.test(LEFT_DOUBLE));
    let _ = m.take_changes();
    let out = m.update(&double, &mut w, &mut sel);
    assert_eq!(out, Outcome::None);
    assert_eq!(sel, [3], "the last selected, alone");
    assert!(m.take_changes().nothing);
}

use mandrake_math::engine::isqrt;

fn bitwise_reference_isqrt(n: u32) -> i32 {
    let (mut rem, mut root) = (n, 0u32);
    let mut bit = 1u32 << 30;
    while bit > rem {
        bit >>= 2;
    }
    while bit != 0 {
        if rem >= root + bit {
            rem -= root + bit;
            root = (root >> 1) + bit;
        } else {
            root >>= 1;
        }
        bit >>= 2;
    }
    if root < rem {
        root += 1;
    }
    root as i32
}

#[test]
fn isqrt_matches_the_old_copy() {
    for k in 0u64..=0x1_0000 {
        for v in [k * k, k * k + k, k * k + k + 1]
            .into_iter()
            .flat_map(|v| [v.wrapping_sub(1), v, v + 1])
        {
            if let Ok(v) = u32::try_from(v) {
                assert_eq!(isqrt(v) as i32, bitwise_reference_isqrt(v), "isqrt({v})");
            }
        }
    }
}

#[test]
#[ignore = "exhaustive, 2^32 inputs"]
fn isqrt_matches_the_old_copy_everywhere() {
    let threads = std::thread::available_parallelism().map_or(8, |n| n.get()) as u64;
    std::thread::scope(|s| {
        for t in 0..threads {
            s.spawn(move || {
                for v in (t..=u64::from(u32::MAX)).step_by(threads as usize) {
                    let v = v as u32;
                    assert_eq!(isqrt(v) as i32, bitwise_reference_isqrt(v), "isqrt({v})");
                }
            });
        }
    });
}

#[test]
fn test_isqrt_rounds_to_nearest() {
    assert_eq!(isqrt(0), 0);
    assert_eq!(isqrt(2), 1);
    assert_eq!(isqrt(3), 2);
    assert_eq!(isqrt(20), 4);
    assert_eq!(isqrt(21), 5);
    assert_eq!(isqrt(202_500), 450);
}

#[test]
fn test_action_builder_press_and_double_click() {
    let mut b = ActionBuilder::default();
    let a0 = poll(&mut b, (0, 0), false);
    assert_eq!(a0.elapsed, 0);
    let a1 = poll(&mut b, (0, 0), true);
    assert_eq!(a1.elapsed, 1);
    assert!(a1.flags.test(LEFT_HELD) && a1.flags.test(LEFT_PRESSED));
    assert!(!a1.flags.test(LEFT_DOUBLE));
    let a2 = poll(&mut b, (0, 0), true);
    assert!(a2.flags.test(LEFT_HELD) && !a2.flags.test(LEFT_PRESSED));
    poll(&mut b, (0, 0), false);
    let a4 = poll(&mut b, (0, 0), true);
    assert!(a4.flags.test(LEFT_PRESSED) && a4.flags.test(LEFT_DOUBLE));
    for _ in 0..10 {
        poll(&mut b, (0, 0), false);
    }
    let a = poll(&mut b, (0, 0), true);
    assert!(a.flags.test(LEFT_PRESSED) && !a.flags.test(LEFT_DOUBLE));
}

#[test]
fn test_ground_press_without_selection_bands_at_8_pixels() {
    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine::default();
    let mut w = World::default();
    let mut sel = Vec::new();
    m.update(&poll(&mut b, (100, 100), false), &mut w, &mut sel);
    assert_eq!(m.state(), State::Idle);
    m.update(&poll(&mut b, (100, 100), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::BandArmed);
    for x in 101..=107 {
        m.update(&poll(&mut b, (x, 103), true), &mut w, &mut sel);
        assert_eq!(m.state(), State::BandArmed, "x {x}");
        assert_eq!(m.band_bounds(), None);
    }
    m.update(&poll(&mut b, (108, 103), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::Band);
    assert_eq!(m.band_bounds(), Some(PixelRect::new(100, 100, 108, 103)));
    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine::default();
    m.update(&poll(&mut b, (50, 50), false), &mut w, &mut sel);
    m.update(&poll(&mut b, (50, 50), true), &mut w, &mut sel);
    m.update(&poll(&mut b, (45, 43), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::BandArmed);
    m.update(&poll(&mut b, (45, 42), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::Band);
    assert_eq!(m.band_bounds(), Some(PixelRect::new(45, 42, 50, 50)));
    let out = m.update(&poll(&mut b, (45, 43), false), &mut w, &mut sel);
    assert_eq!(out, Outcome::Released(State::Band));
    assert_eq!(m.state(), State::Idle);
    assert_eq!(m.band_bounds(), None);
}

#[test]
fn test_ground_press_with_selection_gesture_or_band() {
    let mut w = World::default();
    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine::default();
    let mut sel = vec![7];
    m.update(&poll(&mut b, (0, 0), false), &mut w, &mut sel);
    m.update(&poll(&mut b, (0, 0), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::ClickPending);
    for x in [3, 6] {
        m.update(&poll(&mut b, (x, 0), true), &mut w, &mut sel);
        assert_eq!(m.state(), State::ClickPending);
    }
    m.update(&poll(&mut b, (9, 0), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::Gesture);
    assert_eq!(sel, [7]);
    let out = m.update(&poll(&mut b, (9, 0), false), &mut w, &mut sel);
    assert_eq!(
        out,
        Outcome::Move {
            point: (0, 0),
            facing: Some(0),
            add_waypoint: false
        }
    );

    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine::default();
    m.update(&poll(&mut b, (0, 0), false), &mut w, &mut sel);
    m.update(&poll(&mut b, (0, 0), true), &mut w, &mut sel);
    for _ in 0..15 {
        m.update(&poll(&mut b, (0, 0), true), &mut w, &mut sel);
        assert_eq!(m.state(), State::ClickPending);
    }
    m.update(&poll(&mut b, (0, 0), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::BandArmed);
    m.update(&poll(&mut b, (0, 8), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::Band);
    assert!(sel.is_empty());

    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine::default();
    let mut sel = vec![7];
    m.update(&poll(&mut b, (0, 0), false), &mut w, &mut sel);
    m.update(&poll(&mut b, (0, 0), true), &mut w, &mut sel);
    m.update(&poll(&mut b, (5, 0), true), &mut w, &mut sel);
    m.update(&poll(&mut b, (5, 0), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::ClickPending);
    m.update(&poll(&mut b, (5, 0), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::BandArmed);
}

#[test]
fn test_ground_gesture_becomes_band_after_15_ticks() {
    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine::default();
    let mut w = World {
        units: vec![(1, 20, 5)],
        ..Default::default()
    };
    let mut sel = vec![7];
    m.update(&poll(&mut b, (0, 0), false), &mut w, &mut sel);
    m.update(&poll(&mut b, (0, 0), true), &mut w, &mut sel);
    let mut x = 0;
    for _ in 0..15 {
        x += 6;
        m.update(&poll(&mut b, (x, 10), true), &mut w, &mut sel);
    }
    assert_eq!(m.state(), State::Gesture);
    x += 6;
    m.update(&poll(&mut b, (x, 10), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::Band);
    assert_eq!(sel, [1]);
}

#[test]
fn a_press_on_an_object_picks_it_up() {
    let press = |w: &mut World, sel: &mut Vec<u32>, mode: i16| {
        let mut b = ActionBuilder::default();
        let mut m = SelectionMachine::default();
        m.context.selection_mode = mode;
        m.update(&poll(&mut b, (0, 0), false), w, sel);
        let out = m.update(&poll(&mut b, (0, 0), true), w, sel);
        (out, m.state())
    };
    let mut w = World {
        target: Some(PressTarget::Ground { point: (5, 6) }),
        objects: vec![(963, 10095, vec![1, 2]), (960, 10042, vec![1])],
        ..Default::default()
    };
    let (out, state) = press(&mut w, &mut vec![1, 2], -1);
    assert_eq!(
        out,
        Outcome::PickUp {
            index: 963,
            identifier: 10095,
            units: vec![1, 2],
        }
    );
    assert_eq!(state, State::Consumed);
    w.objects[0].2 = vec![2];
    let (out, _) = press(&mut w, &mut vec![1], 9);
    assert!(matches!(out, Outcome::PickUp { index: 960, .. }), "{out:?}");
    let (out, state) = press(&mut w, &mut vec![3], -1);
    assert_eq!((out, state), (Outcome::None, State::ClickPending));
    let (out, state) = press(&mut w, &mut vec![], -1);
    assert_eq!((out, state), (Outcome::None, State::BandArmed));
    w.objects[0].2 = vec![1];
    w.polygon = w.target;
    let (out, _) = press(&mut w, &mut vec![1], 2);
    assert!(matches!(out, Outcome::AttackGround { .. }), "{out:?}");
}

#[test]
fn test_unit_press_gestures_at_4_pixels() {
    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine::default();
    let mut w = World {
        target: Some(PressTarget::Unit(MonsterPick::own(3, false))),
        ..Default::default()
    };
    let mut sel = Vec::new();
    m.update(&poll(&mut b, (0, 0), false), &mut w, &mut sel);
    m.update(&poll(&mut b, (0, 0), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::ClickPending);
    m.update(&poll(&mut b, (3, 3), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::ClickPending);
    m.update(&poll(&mut b, (4, 0), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::Gesture);
    for _ in 0..30 {
        m.update(&poll(&mut b, (40, 40), true), &mut w, &mut sel);
    }
    assert_eq!(m.state(), State::Gesture);
    assert_eq!(m.band_bounds(), None);
    let mut b = ActionBuilder::default();
    w.target = Some(PressTarget::Model { point: (5, 6, 7) });
    let mut m = SelectionMachine::default();
    m.update(&poll(&mut b, (0, 0), false), &mut w, &mut vec![1]);
    m.update(&poll(&mut b, (0, 0), true), &mut w, &mut vec![1]);
    assert_eq!(m.state(), State::ClickPending);
    let out = m.update(&poll(&mut b, (0, 0), false), &mut w, &mut vec![1]);
    assert_eq!(out, Outcome::Released(State::ClickPending));
    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine::default();
    m.update(&poll(&mut b, (0, 0), false), &mut w, &mut vec![]);
    m.update(&poll(&mut b, (0, 0), true), &mut w, &mut vec![]);
    assert_eq!(m.state(), State::BandArmed);
    let mut b = ActionBuilder::default();
    w.target = Some(PressTarget::Unit(MonsterPick::enemy(9)));
    m.update(&poll(&mut b, (0, 0), false), &mut w, &mut sel);
    m.update(&poll(&mut b, (0, 0), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::Consumed);
    m.update(&poll(&mut b, (50, 50), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::Consumed);
}

#[test]
fn test_modifiers_on_ground_press() {
    let mut b = ActionBuilder::default();
    let mut w = World {
        units: vec![(1, 10, 10), (2, 20, 10)],
        ..Default::default()
    };
    let press = |b: &mut ActionBuilder, shift, alt, control, cursor, left| {
        b.poll(PollState {
            cursor,
            left,
            shift,
            alt,
            control,
            ..Default::default()
        })
    };
    let mut m = SelectionMachine::default();
    let mut sel = vec![5];
    m.update(
        &press(&mut b, true, false, false, (0, 0), false),
        &mut w,
        &mut sel,
    );
    m.update(
        &press(&mut b, true, false, false, (0, 0), true),
        &mut w,
        &mut sel,
    );
    assert_eq!(m.state(), State::BandArmed);
    m.update(
        &press(&mut b, true, false, false, (15, 15), true),
        &mut w,
        &mut sel,
    );
    assert_eq!(m.state(), State::Band);
    assert_eq!(sel, [5, 1]);
    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine::default();
    m.update(
        &press(&mut b, true, false, true, (0, 0), false),
        &mut w,
        &mut sel,
    );
    m.update(
        &press(&mut b, true, false, true, (0, 0), true),
        &mut w,
        &mut sel,
    );
    assert_eq!(m.state(), State::Consumed);
    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine::default();
    let mut sel = vec![1, 2, 5];
    m.update(
        &press(&mut b, false, true, false, (0, 0), false),
        &mut w,
        &mut sel,
    );
    m.update(
        &press(&mut b, false, true, false, (0, 0), true),
        &mut w,
        &mut sel,
    );
    m.update(
        &press(&mut b, false, true, false, (15, 15), true),
        &mut w,
        &mut sel,
    );
    assert_eq!(m.state(), State::Band);
    assert_eq!(sel, [2, 5]);
    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine::default();
    let mut sel = vec![1, 2, 5];
    m.update(
        &press(&mut b, false, true, false, (0, 0), false),
        &mut w,
        &mut sel,
    );
    m.update(
        &press(&mut b, false, true, false, (0, 0), true),
        &mut w,
        &mut sel,
    );
    m.update(
        &press(&mut b, false, false, false, (15, 15), true),
        &mut w,
        &mut sel,
    );
    assert!(sel.is_empty());
}

#[test]
fn test_band_repicks_every_action() {
    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine::default();
    let mut w = World {
        units: vec![(1, 10, 10), (2, 30, 10), (3, 50, 10)],
        ..Default::default()
    };
    let mut sel = Vec::new();
    m.update(&poll(&mut b, (0, 0), false), &mut w, &mut sel);
    m.update(&poll(&mut b, (0, 0), true), &mut w, &mut sel);
    m.update(&poll(&mut b, (20, 20), true), &mut w, &mut sel);
    assert_eq!(sel, [1]);
    m.update(&poll(&mut b, (60, 20), true), &mut w, &mut sel);
    assert_eq!(sel, [1, 2, 3]);
    m.update(&poll(&mut b, (40, 20), true), &mut w, &mut sel);
    assert_eq!(sel, [1, 2]);
    m.update(&poll(&mut b, (30, 20), true), &mut w, &mut sel);
    assert_eq!(sel, [1]);
    let queries = w.band_queries;
    assert_eq!(queries, 4);
    m.update(&poll(&mut b, (30, 20), false), &mut w, &mut sel);
    assert_eq!(sel, [1]);
    assert_eq!(w.band_queries, queries);
}

#[test]
fn test_clear_selection_undoes_band() {
    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine::default();
    let mut w = World {
        units: vec![(1, 10, 10)],
        ..Default::default()
    };
    let mut sel = vec![9];
    let p = |b: &mut ActionBuilder, cursor, left, shift, clear| {
        b.poll(PollState {
            cursor,
            left,
            shift,
            clear_selection: clear,
            ..Default::default()
        })
    };
    m.update(&p(&mut b, (0, 0), false, true, false), &mut w, &mut sel);
    m.update(&p(&mut b, (0, 0), true, true, false), &mut w, &mut sel);
    m.update(&p(&mut b, (20, 20), true, true, false), &mut w, &mut sel);
    assert_eq!(sel, [9, 1]);
    m.update(&p(&mut b, (20, 20), true, false, true), &mut w, &mut sel);
    assert_eq!(m.state(), State::Consumed);
    assert_eq!(sel, [9]);
}

#[test]
fn test_right_button_and_ignored_mode() {
    let mut w = World::default();
    let r = |b: &mut ActionBuilder, cursor, right| {
        b.poll(PollState {
            cursor,
            right,
            ..Default::default()
        })
    };
    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine::default();
    let mut sel = Vec::new();
    m.update(&r(&mut b, (0, 0), false), &mut w, &mut sel);
    m.update(&r(&mut b, (0, 0), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::BandArmed);
    m.update(&r(&mut b, (8, 0), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::Band);
    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine::default();
    let mut sel = vec![1];
    m.update(&r(&mut b, (0, 0), false), &mut w, &mut sel);
    m.update(&r(&mut b, (0, 0), true), &mut w, &mut sel);
    m.update(&r(&mut b, (4, 0), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::Gesture);
    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine {
        right_click: RightClickMode::Ignored,
        ..Default::default()
    };
    m.update(&r(&mut b, (0, 0), false), &mut w, &mut sel);
    let out = m.update(&r(&mut b, (0, 0), true), &mut w, &mut sel);
    assert_eq!(out, Outcome::Ignored);
    assert_eq!(m.state(), State::Idle);
}

#[test]
fn test_double_click_is_consumed() {
    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine::default();
    let mut w = World::default();
    let mut sel = Vec::new();
    m.update(&poll(&mut b, (0, 0), false), &mut w, &mut sel);
    m.update(&poll(&mut b, (0, 0), true), &mut w, &mut sel);
    m.update(&poll(&mut b, (0, 0), false), &mut w, &mut sel);
    let a = poll(&mut b, (2, 2), true);
    assert!(a.flags.test(LEFT_DOUBLE));
    m.update(&a, &mut w, &mut sel);
    assert_eq!(m.state(), State::Consumed);
    m.update(&poll(&mut b, (40, 40), true), &mut w, &mut sel);
    assert_eq!(m.band_bounds(), None);
}

#[test]
fn test_monster_press_rules() {
    let ctx = PressContext::default();
    let ally = MonsterPick {
        evaluation: EVAL_ALLIED,
        same_team: true,
        ..MonsterPick::enemy(4)
    };
    assert_eq!(
        monster_press(&ally, false, false, 3, &ctx, false),
        MonsterPress::Look
    );
    assert_eq!(
        monster_press(&ally, false, false, 0, &ctx, false),
        MonsterPress::Look
    );
    let hurt = MonsterPick {
        flags_8: 0x4000,
        ..ally
    };
    assert_eq!(
        monster_press(&hurt, false, false, 3, &ctx, false),
        MonsterPress::Attack
    );
    let flagged = MonsterPick {
        flag_80000: true,
        ..ally
    };
    assert_eq!(
        monster_press(&flagged, false, false, 3, &ctx, false),
        MonsterPress::Attack
    );
    assert_eq!(
        monster_press(&ally, true, true, 3, &ctx, false),
        MonsterPress::Look
    );
    let opt = PressContext {
        game_options_high: 0x20,
        ..ctx
    };
    assert_eq!(
        monster_press(&ally, true, true, 3, &opt, false),
        MonsterPress::Attack
    );
    let own = MonsterPick::own(5, false);
    assert_eq!(
        monster_press(&own, true, true, 3, &opt, false),
        MonsterPress::Own
    );
    let forced = MonsterPick {
        forced: true,
        ..MonsterPick::enemy(6)
    };
    assert_eq!(
        monster_press(&forced, false, false, 3, &ctx, false),
        MonsterPress::Nothing
    );
    let ambient = MonsterPick {
        ambient: true,
        ..forced
    };
    assert_eq!(
        monster_press(&ambient, false, false, 3, &ctx, false),
        MonsterPress::Attack
    );
    assert_eq!(
        monster_press(&ambient, false, false, 0, &ctx, false),
        MonsterPress::Look
    );
    let flag_ball = MonsterPick {
        flags_8: 0x800,
        ..forced
    };
    let ball_game = PressContext {
        game_type: 0xb,
        ..ctx
    };
    assert_eq!(
        monster_press(&flag_ball, false, false, 3, &ball_game, false),
        MonsterPress::Attack
    );
    let special = PressContext {
        selection_mode: 3,
        ..PressContext::default()
    };
    assert_eq!(
        monster_press(&MonsterPick::enemy(7), false, false, 3, &special, false),
        MonsterPress::Attack
    );
    assert_eq!(
        monster_press(&ally, false, false, 3, &special, true),
        MonsterPress::SpecialAttack
    );
    assert_eq!(
        monster_press(&ally, false, false, 3, &special, false),
        MonsterPress::SpecialEmptied { own: false }
    );
    let own = MonsterPick {
        evaluation: EVAL_ALLIED | EVAL_CONTROLLED,
        same_team: true,
        owned: true,
        ..MonsterPick::enemy(4)
    };
    assert_eq!(
        monster_press(&own, false, false, 3, &special, false),
        MonsterPress::SpecialEmptied { own: true }
    );
    let animal = MonsterPick {
        forced: true,
        ..MonsterPick::enemy(5)
    };
    assert_eq!(
        monster_press(&animal, false, false, 3, &special, false),
        MonsterPress::Through
    );
}

#[test]
fn a_lasso_bands_from_an_order_drag_and_selects_inside_it_at_release() {
    let mut b = ActionBuilder::default();
    let mut m = SelectionMachine::default();
    let mut w = World {
        units: vec![(1, 50, 50), (2, 300, 300)],
        ..World::default()
    };
    let mut sel = vec![9];
    m.update(&poll(&mut b, (100, 100), false), &mut w, &mut sel);
    m.update(&poll(&mut b, (100, 100), true), &mut w, &mut sel);
    m.update(&poll(&mut b, (60, 100), true), &mut w, &mut sel);
    assert_ne!(
        m.state(),
        State::Band,
        "a drag with units selected is an order's"
    );
    m.set_lasso(Some(vec![(100, 100), (20, 20), (100, 20), (100, 99)]));
    m.update(&poll(&mut b, (100, 99), true), &mut w, &mut sel);
    assert_eq!(m.state(), State::Band);
    let out = m.update(&poll(&mut b, (100, 99), false), &mut w, &mut sel);
    assert_eq!(out, Outcome::Released(State::Band));
    assert_eq!(sel, [1]);
}

#[test]
fn a_slow_finger_drag_from_the_ground_with_units_selected_is_a_gesture() {
    for finger in [false, true] {
        let mut b = ActionBuilder::default();
        let mut m = SelectionMachine {
            alternate_unit_selection: finger,
            ..SelectionMachine::default()
        };
        let mut w = World {
            units: vec![(1, 120, 100)],
            ..World::default()
        };
        let mut sel = vec![9];
        m.update(&poll(&mut b, (100, 100), false), &mut w, &mut sel);
        // Pressed and held still past the slow press, as a finger is.
        for _ in 0..=SLOW_PRESS_TICKS + 2 {
            m.update(&poll(&mut b, (100, 100), true), &mut w, &mut sel);
        }
        for x in (102..=160).step_by(2) {
            m.update(&poll(&mut b, (x, 100), true), &mut w, &mut sel);
        }
        if finger {
            assert_eq!(m.state(), State::Gesture);
            assert_eq!(sel, [9], "a gesture keeps the selection");
        } else {
            assert_eq!(m.state(), State::Band, "Myth's mouse bands a slow drag");
        }
        m.update(&poll(&mut b, (160, 100), false), &mut w, &mut sel);
    }
}
