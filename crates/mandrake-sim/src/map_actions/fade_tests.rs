use mandrake_math::BungieRng;

use super::meander_tests::{action, parameter, world};
use super::*;
use crate::engine_rng::{IngameFade, SiteCounts};

fn run_fade_in(
    w: &mut EngineWorld,
    parameters: Vec<MapActionParameter>,
) -> (Result<u32, Unmodelled>, bool) {
    let mut actions = MapActions {
        actions: vec![action(100, b"fade", parameters)],
        ..MapActions::default()
    };
    let mut rng = BungieRng::new(7);
    let before = rng.state;
    let mut sites = SiteCounts::default();
    let result = actions.trigger(
        0,
        &mut MapActionContext {
            world: w,
            rng: &mut EngineRng {
                rng: &mut rng,
                sites: &mut sites,
            },
            time: 0,
        },
    );
    (result, rng.state == before)
}

fn run_fade(parameters: Vec<MapActionParameter>) -> (Result<u32, Unmodelled>, bool, IngameFade) {
    let mut w = world(vec![]);
    let (result, unchanged) = run_fade_in(&mut w, parameters);
    (result, unchanged, w.ingame_fade)
}

#[test]
fn fade_with_dura_succeeds_without_draws() {
    let (result, unchanged, fade) = run_fade(vec![parameter(b"dura", TYPE_INTEGER, &[60])]);
    assert_eq!(result.unwrap(), 3);
    assert!(unchanged);
    assert_eq!(
        fade,
        IngameFade {
            duration: 60,
            ticks: 60,
            color: [0, 0, 0],
        }
    );

    let (result, unchanged, fade) = run_fade(vec![
        parameter(b"dura", TYPE_INTEGER, &[60]),
        parameter(b"colr", TYPE_INTEGER, &[0, 0x8000, 0xffff]),
        parameter(b"durs", TYPE_INTEGER, &[30]),
    ]);
    assert_eq!(result.unwrap(), 3);
    assert!(unchanged);
    assert_eq!(
        fade,
        IngameFade {
            duration: 60,
            ticks: 30,
            color: [0, 0x8000, 0xffff],
        }
    );
}

#[test]
fn fade_without_dura_returns_zero_without_draws() {
    let (result, unchanged, fade) = run_fade(vec![]);
    assert_eq!(result.unwrap(), 1);
    assert!(unchanged);
    assert_eq!(fade, IngameFade::default());

    let (result, unchanged, fade) = run_fade(vec![parameter(b"dura", TYPE_INTEGER, &[])]);
    assert_eq!(result.unwrap(), 1);
    assert!(unchanged);
    assert_eq!(fade, IngameFade::default());

    let (result, unchanged, fade) = run_fade(vec![parameter(b"dura", TYPE_FIXED, &[60])]);
    assert_eq!(result.unwrap(), 1);
    assert!(unchanged);
    assert_eq!(fade, IngameFade::default());
}

#[test]
fn fade_clamps_color_and_falls_back_to_black_when_incomplete() {
    let (result, unchanged, fade) = run_fade(vec![
        parameter(b"dura", TYPE_INTEGER, &[60]),
        parameter(b"colr", TYPE_INTEGER, &[-50, 0x12345, 0x7fff]),
    ]);
    assert_eq!(result.unwrap(), 3);
    assert!(unchanged);
    assert_eq!(fade.color, [0, 0xffff, 0x7fff]);

    let (_, _, fade_short) = run_fade(vec![
        parameter(b"dura", TYPE_INTEGER, &[60]),
        parameter(b"colr", TYPE_INTEGER, &[0xffff, 0xffff]),
    ]);
    assert_eq!(fade_short.color, [0, 0, 0]);
}

#[test]
fn fade_clamps_durs_for_positive_negative_and_zero_duration() {
    let (_, _, f) = run_fade(vec![
        parameter(b"dura", TYPE_INTEGER, &[60]),
        parameter(b"durs", TYPE_INTEGER, &[0]),
    ]);
    assert_eq!((f.duration, f.ticks), (60, 1));

    let (_, _, f) = run_fade(vec![
        parameter(b"dura", TYPE_INTEGER, &[60]),
        parameter(b"durs", TYPE_INTEGER, &[999]),
    ]);
    assert_eq!((f.duration, f.ticks), (60, 60));

    let (_, _, f) = run_fade(vec![
        parameter(b"dura", TYPE_INTEGER, &[-300]),
        parameter(b"durs", TYPE_INTEGER, &[5]),
    ]);
    assert_eq!((f.duration, f.ticks), (-300, -1));

    let (_, _, f) = run_fade(vec![
        parameter(b"dura", TYPE_INTEGER, &[-300]),
        parameter(b"durs", TYPE_INTEGER, &[-500]),
    ]);
    assert_eq!((f.duration, f.ticks), (-300, -300));

    let (_, _, f) = run_fade(vec![
        parameter(b"dura", TYPE_INTEGER, &[-300]),
        parameter(b"durs", TYPE_INTEGER, &[-150]),
    ]);
    assert_eq!((f.duration, f.ticks), (-300, -150));

    let (_, _, f) = run_fade(vec![
        parameter(b"dura", TYPE_INTEGER, &[0]),
        parameter(b"durs", TYPE_INTEGER, &[10]),
    ]);
    assert_eq!((f.duration, f.ticks), (0, 0));
    assert_eq!(f.overlay(), None);
}

#[test]
fn negative_fade_in_starts_solid_and_clears_over_duration() {
    let (_, _, mut black_hold) = run_fade(vec![parameter(b"dura", TYPE_INTEGER, &[-1])]);
    assert_eq!(black_hold.overlay(), Some(([0.0, 0.0, 0.0], 1.0)));
    for _ in 0..100 {
        black_hold.update();
    }
    assert_eq!(black_hold.ticks, -1);
    assert_eq!(black_hold.overlay(), Some(([0.0, 0.0, 0.0], 1.0)));

    let (_, _, mut fade_in) = run_fade(vec![parameter(b"dura", TYPE_INTEGER, &[-300])]);
    assert_eq!(fade_in.overlay(), Some(([0.0, 0.0, 0.0], 1.0)));

    for _ in 0..150 {
        fade_in.update();
    }
    assert_eq!(fade_in.ticks, -150);
    let (color, alpha) = fade_in.overlay().unwrap();
    assert_eq!(color, [0.0, 0.0, 0.0]);
    assert!((alpha - 128.0 / 255.0).abs() < 1e-6);

    for _ in 0..150 {
        fade_in.update();
    }
    assert_eq!(fade_in.ticks, -1);
    assert_eq!(fade_in.overlay(), None);
}

#[test]
fn positive_fade_out_darkens_or_tints_then_clears_at_zero() {
    let (_, _, mut fade_white) = run_fade(vec![
        parameter(b"dura", TYPE_INTEGER, &[301]),
        parameter(b"colr", TYPE_INTEGER, &[0xffff, 0xffff, 0xffff]),
    ]);
    assert_eq!(fade_white.overlay(), None);

    for _ in 0..151 {
        fade_white.update();
    }
    assert_eq!(fade_white.ticks, 150);
    let (color, alpha) = fade_white.overlay().unwrap();
    assert_eq!(color, [1.0, 1.0, 1.0]);
    assert!((alpha - 128.0 / 255.0).abs() < 1e-6);

    for _ in 0..149 {
        fade_white.update();
    }
    assert_eq!(fade_white.ticks, 1);
    assert_eq!(fade_white.overlay(), Some(([1.0, 1.0, 1.0], 1.0)));

    fade_white.update();
    assert_eq!(fade_white.ticks, 0);
    assert_eq!(fade_white.overlay(), None);
}

#[test]
fn fade_respects_local_plyr_and_team_filtering() {
    let mut w = world(vec![]);
    w.local_player = 2;
    let (result, unchanged) = run_fade_in(
        &mut w,
        vec![
            parameter(b"dura", TYPE_INTEGER, &[-1]),
            parameter(b"plyr", TYPE_INTEGER, &[0]),
        ],
    );
    assert_eq!(result.unwrap(), 1);
    assert!(unchanged);
    assert_eq!(w.ingame_fade, IngameFade::default());

    let (result, unchanged) = run_fade_in(
        &mut w,
        vec![
            parameter(b"dura", TYPE_INTEGER, &[-1]),
            parameter(b"plyr", TYPE_INTEGER, &[2]),
        ],
    );
    assert_eq!(result.unwrap(), 1);
    assert!(unchanged);
    assert_eq!(w.ingame_fade.duration, -1);
    assert_eq!(w.ingame_fade.ticks, -1);

    let mut w_team = world(vec![]);
    w_team.local_player = 0;
    w_team.players.players = vec![crate::players::Player {
        flags: 0,
        field_09: 0,
        team: 1,
        field_0b: 0,
        id: 0,
    }];
    let (result, unchanged) = run_fade_in(
        &mut w_team,
        vec![
            parameter(b"dura", TYPE_INTEGER, &[-1]),
            parameter(b"team", TYPE_INTEGER, &[0]),
        ],
    );
    assert_eq!(result.unwrap(), 1);
    assert!(unchanged);
    assert_eq!(w_team.ingame_fade, IngameFade::default());

    let (result, unchanged) = run_fade_in(
        &mut w_team,
        vec![
            parameter(b"dura", TYPE_INTEGER, &[-1]),
            parameter(b"team", TYPE_INTEGER, &[1]),
        ],
    );
    assert_eq!(result.unwrap(), 1);
    assert!(unchanged);
    assert_eq!(w_team.ingame_fade.duration, -1);
    assert_eq!(w_team.ingame_fade.ticks, -1);
}
