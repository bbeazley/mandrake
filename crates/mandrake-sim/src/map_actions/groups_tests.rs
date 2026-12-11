use super::meander_tests::{action, monster, parameter, world};
use super::*;
use crate::engine_rng::SiteCounts;
use crate::spatial_groups::SpatialGroup;
use mandrake_math::BungieRng;

fn trigger(a: &mut MapActions, w: &mut EngineWorld, i: usize) -> Result<u32, Unmodelled> {
    w.formation_globals.gameplay_version = game_options::GAMEPLAY_1_8_5;
    let (mut rng, mut sites) = (BungieRng::new(7), SiteCounts::default());
    a.trigger(
        i,
        &mut MapActionContext {
            world: w,
            rng: &mut EngineRng {
                rng: &mut rng,
                sites: &mut sites,
            },
            time: 640,
        },
    )
}

fn first_value(a: &MapActions, i: usize, name: &[u8; 4], kind: i16) -> Option<i32> {
    a.find(i, 2, name, Some(kind))
        .and_then(|p| p.values.first().copied())
}

fn values(a: &MapActions, i: usize, name: &[u8; 4], kind: i16) -> Vec<i32> {
    a.find(i, 2, name, Some(kind))
        .map(|p| p.values.clone())
        .unwrap_or_default()
}

fn enemy_group(center: (i32, i32), radius: i16) -> SpatialGroup {
    SpatialGroup {
        team: 1,
        definition: 0,
        center,
        radius,
        facing: 0,
        strength: 1,
        range: 0,
        velocity: (0, 0),
        supergroup: None,
        seeded: None,
        members: vec![],
    }
}

/// A `grou` over monsters 7 and 8 whose state action is the `guar` 101 (idle action 102,
/// attack action 103).
fn guard_setup() -> MapActions {
    MapActions {
        actions: vec![
            action(
                100,
                b"grou",
                vec![
                    parameter(b"subj", TYPE_MONSTERS, &[7, 8]),
                    parameter(b"stat", TYPE_ACTIONS, &[101]),
                ],
            ),
            action(
                101,
                b"guar",
                vec![
                    parameter(b"poin", TYPE_POINT, &[10_000, 10_000]),
                    parameter(b"radi", TYPE_DISTANCE, &[1024, 4096]),
                    parameter(b"acti", TYPE_ACTIONS, &[102, 103]),
                ],
            ),
            MapAction {
                tag: u32::MAX,
                ..action(102, b"move", vec![])
            },
            MapAction {
                tag: u32::MAX,
                ..action(103, b"atta", vec![])
            },
        ],
        ..MapActions::default()
    }
}

#[test]
fn a_group_starts_its_guard_which_idles_with_no_enemy_near() {
    let mut a = guard_setup();
    let mut w = world(vec![
        monster(0, 7, (10_000, 10_000)),
        monster(1, 8, (10_100, 10_000)),
    ]);
    assert_eq!(trigger(&mut a, &mut w, 0).map(|r| r & 1), Ok(1));
    assert_eq!(first_value(&a, 0, b"subs", TYPE_INTEGER), Some(0));
    assert_eq!(first_value(&a, 1, b"owgr", TYPE_ACTIONS), Some(100));
    assert_eq!(first_value(&a, 1, b"subs", TYPE_INTEGER), Some(0));
    assert_eq!(values(&a, 2, b"subj", TYPE_MONSTERS), vec![7, 8]);
    assert!(w.attack_queue.requests.is_empty());
}

#[test]
fn a_guard_attacks_an_enemy_inside_its_near_radius() {
    let mut a = guard_setup();
    let mut w = world(vec![
        monster(0, 7, (10_000, 10_000)),
        monster(1, 8, (10_100, 10_000)),
    ]);
    w.spatial_groups = vec![enemy_group((10_500, 10_000), 0)];
    assert_eq!(trigger(&mut a, &mut w, 0).map(|r| r & 1), Ok(1));
    assert_eq!(first_value(&a, 1, b"subs", TYPE_INTEGER), Some(1));
    assert_eq!(w.attack_queue.requests.len(), 1);
    assert_eq!(w.attack_queue.requests[0].config.point, (10_000, 10_000));
    assert!(a.find(2, 2, b"subj", Some(TYPE_MONSTERS)).is_none());
}

#[test]
fn a_group_whose_subjects_are_gone_does_not_stop_the_game() {
    // Myth: The Fallen Lords Deluxe's Crow's Bridge: the guard groups name markers that the
    // map no longer has.
    let mut a = guard_setup();
    let mut w = world(vec![monster(0, 40, (10_000, 10_000))]);
    assert_eq!(trigger(&mut a, &mut w, 0).map(|r| r & 1), Ok(1));
    assert_eq!(first_value(&a, 1, b"subs", TYPE_INTEGER), None);
    assert!(a.find(2, 2, b"subj", Some(TYPE_MONSTERS)).is_none());
    assert!(w.attack_queue.requests.is_empty());
}

#[test]
fn split_up_builds_one_group_per_template_from_the_nearest_subjects() {
    let mut a = MapActions {
        actions: vec![
            action(
                100,
                b"grou",
                vec![
                    parameter(b"subj", TYPE_MONSTERS, &[7, 8, 9]),
                    parameter(b"stat", TYPE_ACTIONS, &[101]),
                ],
            ),
            action(
                101,
                b"spup",
                vec![
                    parameter(b"thre", TYPE_INTEGER, &[2]),
                    parameter(b"setu", 7, &[tag(b"___1") as i32, tag(b"___2") as i32]),
                    parameter(b"___1", TYPE_ACTIONS, &[102]),
                    parameter(b"___2", TYPE_ACTIONS, &[102, 103]),
                ],
            ),
            MapAction {
                tag: u32::MAX,
                ..action(
                    102,
                    b"temp",
                    vec![
                        parameter(b"coun", TYPE_INTEGER, &[1]),
                        parameter(b"deci", TYPE_POINT, &[20_000, 0]),
                    ],
                )
            },
            MapAction {
                tag: u32::MAX,
                ..action(103, b"temp", vec![parameter(b"deci", TYPE_POINT, &[0, 0])])
            },
        ],
        counter: 0x8000,
        ..MapActions::default()
    };
    let mut w = world(vec![
        monster(0, 7, (0, 0)),
        monster(1, 8, (19_000, 0)),
        monster(2, 9, (1_000, 0)),
    ]);
    assert_eq!(trigger(&mut a, &mut w, 0).map(|r| r & 1), Ok(1));
    let children = values(&a, 1, b"chil", TYPE_ACTIONS);
    assert_eq!(children, vec![0x8000, 0x8001]);
    let near = a.index_of(0x8000).unwrap();
    let rest = a.index_of(0x8001).unwrap();
    assert_eq!(a.actions[near].tag, tag(b"grou"));
    assert_eq!(values(&a, near, b"subj", TYPE_MONSTERS), vec![8]);
    assert_eq!(values(&a, rest, b"subj", TYPE_MONSTERS), vec![7, 9]);
    assert_eq!(values(&a, 0, b"stat", TYPE_ACTIONS), children);
    assert_eq!(first_value(&a, 0, b"subs", TYPE_INTEGER), Some(-1));
}
