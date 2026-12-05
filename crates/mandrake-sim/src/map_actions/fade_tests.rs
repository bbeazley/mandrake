use mandrake_math::BungieRng;

use super::meander_tests::{action, parameter, world};
use super::*;
use crate::engine_rng::SiteCounts;

fn run_fade(parameters: Vec<MapActionParameter>) -> (Result<u32, Unmodelled>, bool) {
    let mut actions = MapActions {
        actions: vec![action(100, b"fade", parameters)],
        ..MapActions::default()
    };
    let mut w = world(vec![]);
    let mut rng = BungieRng::new(7);
    let before = rng.state;
    let mut sites = SiteCounts::default();
    let result = actions.trigger(
        0,
        &mut MapActionContext {
            world: &mut w,
            rng: &mut EngineRng {
                rng: &mut rng,
                sites: &mut sites,
            },
            time: 0,
        },
    );
    (result, rng.state == before)
}

#[test]
fn fade_with_dura_succeeds_without_draws() {
    let (result, unchanged) = run_fade(vec![parameter(b"dura", TYPE_INTEGER, &[60])]);
    assert_eq!(result.unwrap(), 3);
    assert!(unchanged);

    let (result, unchanged) = run_fade(vec![
        parameter(b"dura", TYPE_INTEGER, &[60]),
        parameter(b"colr", TYPE_INTEGER, &[0, 0x8000, 0xffff]),
        parameter(b"durs", TYPE_INTEGER, &[30]),
    ]);
    assert_eq!(result.unwrap(), 3);
    assert!(unchanged);
}

#[test]
fn fade_without_dura_returns_zero_without_draws() {
    let (result, unchanged) = run_fade(vec![]);
    assert_eq!(result.unwrap(), 1);
    assert!(unchanged);

    let (result, unchanged) = run_fade(vec![parameter(b"dura", TYPE_INTEGER, &[])]);
    assert_eq!(result.unwrap(), 1);
    assert!(unchanged);

    let (result, unchanged) = run_fade(vec![parameter(b"dura", TYPE_FIXED, &[60])]);
    assert_eq!(result.unwrap(), 1);
    assert!(unchanged);
}

#[test]
fn fade_respects_local_plyr_and_team_filtering() {
    let (result, unchanged) = run_fade(vec![
        parameter(b"dura", TYPE_INTEGER, &[60]),
        parameter(b"plyr", TYPE_INTEGER, &[0]),
    ]);
    assert_eq!(result.unwrap(), 1);
    assert!(unchanged);

    let (result, unchanged) = run_fade(vec![
        parameter(b"dura", TYPE_INTEGER, &[60]),
        parameter(b"team", TYPE_INTEGER, &[0]),
    ]);
    assert_eq!(result.unwrap(), 1);
    assert!(unchanged);
}
