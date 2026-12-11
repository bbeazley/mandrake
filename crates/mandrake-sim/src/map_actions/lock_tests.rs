use super::meander_tests::{action, parameter, world};
use super::*;
use crate::engine_rng::SiteCounts;
use mandrake_math::BungieRng;

/// A key that succeeds: `miss` reports result 2.
fn key_on(identifier: u16) -> MapAction {
    action(identifier, b"miss", vec![])
}

/// A key or step that does nothing: an action with no proc.
fn inert(identifier: u16) -> MapAction {
    MapAction {
        tag: u32::MAX,
        ..action(identifier, b"none", vec![])
    }
}

/// Trigger action `i` once and return the indexes of the actions it triggered, in order.
fn run(a: &mut MapActions, i: usize) -> Vec<usize> {
    let mut w = world(vec![]);
    w.formation_globals.gameplay_version = game_options::GAMEPLAY_1_8_5;
    let (mut rng, mut sites) = (BungieRng::new(7), SiteCounts::default());
    TRIGGER_LOG.with(|l| *l.borrow_mut() = Some(Vec::new()));
    let r = a.trigger(
        i,
        &mut MapActionContext {
            world: &mut w,
            rng: &mut EngineRng {
                rng: &mut rng,
                sites: &mut sites,
            },
            time: 640,
        },
    );
    assert_eq!(r.map(|r| r & 1), Ok(1));
    let runs = TRIGGER_LOG.with(|l| l.borrow_mut().take()).unwrap();
    runs.iter()
        .filter(|t| t.depth > 0)
        .map(|t| t.action)
        .collect()
}

fn lock(extra: Vec<MapActionParameter>) -> MapAction {
    let mut parameters = vec![
        parameter(b"keys", TYPE_ACTIONS, &[201, 202]),
        parameter(b"acti", TYPE_ACTIONS, &[211, 212]),
        parameter(b"deac", TYPE_ACTIONS, &[221, 222]),
        parameter(b"___0", TYPE_ACTIONS, &[230]),
        parameter(b"___1", TYPE_ACTIONS, &[231]),
        parameter(b"___2", TYPE_ACTIONS, &[232]),
    ];
    parameters.extend(extra);
    action(100, b"lock", parameters)
}

fn setup(first_key_on: bool, extra: Vec<MapActionParameter>) -> MapActions {
    MapActions {
        actions: vec![
            lock(extra),
            if first_key_on {
                key_on(201)
            } else {
                inert(201)
            },
            inert(202),
            inert(211),
            inert(212),
            inert(221),
            inert(222),
            inert(230),
            inert(231),
            inert(232),
            key_on(240),
        ],
        ..MapActions::default()
    }
}

#[test]
fn a_key_turning_on_runs_its_activation_and_the_count_step() {
    let mut a = setup(true, vec![]);
    // Keys 201 (on) and 202, then 201's activation (211), then the "one key" step (231).
    assert_eq!(run(&mut a, 0), vec![1, 2, 3, 8]);
    // Nothing changed: only the keys run.
    assert_eq!(run(&mut a, 0), vec![1, 2]);
}

#[test]
fn a_key_turning_off_runs_its_deactivation() {
    let mut a = setup(true, vec![]);
    run(&mut a, 0);
    a.actions[1] = inert(201);
    // Keys, then 201's deactivation (221), then the "no key" step (230).
    assert_eq!(run(&mut a, 0), vec![1, 2, 5, 7]);
}

#[test]
fn an_inhibition_that_succeeds_holds_the_count_step() {
    let mut a = setup(false, vec![parameter(b"___0", TYPE_ACTIONS, &[230, 240])]);
    // The first "___0" list (230 alone) is found first: no inhibition on the first run.
    a.actions[0]
        .parameters
        .retain(|p| !(p.name.0 == *b"___0" && p.count == 1));
    // Keys, then the inhibition (240, succeeds): the step (230) does not run.
    assert_eq!(run(&mut a, 0), vec![1, 2, 10]);
    assert_eq!(run(&mut a, 0), vec![1, 2, 10]);
}

#[test]
fn a_lock_without_keys_does_nothing() {
    let mut a = MapActions {
        actions: vec![action(100, b"lock", vec![])],
        ..MapActions::default()
    };
    assert_eq!(run(&mut a, 0), Vec::<usize>::new());
}
