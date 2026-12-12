use mandrake_math::BungieRng;

use super::meander_tests::{action, monster, parameter, world};
use super::*;
use crate::engine_rng::SiteCounts;

fn trigger(actions: &mut MapActions, w: &mut EngineWorld, rng: &mut BungieRng) -> u32 {
    let mut sites = SiteCounts::default();
    actions
        .trigger(
            0,
            &mut MapActionContext {
                world: w,
                rng: &mut EngineRng {
                    rng,
                    sites: &mut sites,
                },
                time: 0,
            },
        )
        .unwrap()
}

fn invi_actions(subjects: &[i32]) -> MapActions {
    MapActions {
        actions: vec![
            action(
                1,
                b"invi",
                vec![
                    parameter(b"invi", TYPE_MONSTERS, &[10]),
                    parameter(b"subj", TYPE_MONSTERS, subjects),
                    parameter(b"wayp", TYPE_POINT, &[0x1000, 0x1000]),
                    parameter(b"visi", TYPE_ACTIONS, &[2]),
                    parameter(b"casu", TYPE_ACTIONS, &[3]),
                ],
            ),
            action(2, b"acli", Vec::new()),
            action(3, b"acli", Vec::new()),
        ],
        ..MapActions::default()
    }
}

#[test]
fn invi_without_its_target_does_nothing() {
    let mut w = world(vec![monster(0, 11, (0, 0))]);
    let mut a = invi_actions(&[11]);
    let mut rng = BungieRng::new(3);
    assert_eq!(trigger(&mut a, &mut w, &mut rng), 1);
    assert_eq!(rng.state, BungieRng::new(3).state);
    assert!(a.invisible_glo.is_empty());
}

#[test]
fn invi_ends_once_the_target_is_visible_again() {
    let mut w = world(vec![
        monster(0, 10, (0, 0)),
        monster(1, 11, (0x4000, 0)),
        monster(2, 12, (0x4000, 0x400)),
    ]);
    let mut a = invi_actions(&[11, 12]);
    let mut rng = BungieRng::new(3);
    assert_eq!(trigger(&mut a, &mut w, &mut rng), 5);
    let mut expected = BungieRng::new(3);
    expected.next_u16();
    expected.next_u16();
    assert_eq!(rng.state, expected.state, "one timer draw per subject");
    assert_ne!(a.actions[1].flags & FLAG_ACTIVE, 0, "visi");
    assert_eq!(a.actions[2].flags & FLAG_ACTIVE, 0);
}

#[test]
fn invi_activates_casu_when_a_subject_is_gone() {
    let mut w = world(vec![monster(0, 10, (0, 0)), monster(1, 11, (0x4000, 0))]);
    w.monsters[0].flags_8 |= 0x1c;
    let mut a = invi_actions(&[11]);
    let mut rng = BungieRng::new(3);
    a.invisible_glo
        .insert(0, a.invisible_initial_for_test(&mut w, &mut rng));
    w.monsters[1].identifier = 0;
    assert_eq!(trigger(&mut a, &mut w, &mut rng), 5);
    assert_ne!(a.actions[2].flags & FLAG_ACTIVE, 0, "casu");
    assert_eq!(a.actions[1].flags & FLAG_ACTIVE, 0);
}
