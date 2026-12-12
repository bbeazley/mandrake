use std::sync::Arc;

use mandrake_math::BungieRng;
use mandrake_tag::model_hit::HitGeometry;

use super::meander_tests::{action, monster, parameter, world};
use super::*;
use crate::engine_rng::{EngineMonster, SiteCounts};
use crate::models::{ModelShape, WorldModel};

fn model(identifier: i16, x: i32, y: i32) -> WorldModel {
    let g = HitGeometry {
        origin: [0, 0, 0],
        vertices: Vec::new(),
        surfaces: Vec::new(),
        bounds: [[0, 0, 0], [0, 0, 0]],
    };
    WorldModel::new(
        identifier,
        [x, y, 0],
        0,
        0,
        2,
        Arc::new(g),
        ModelShape {
            cells: Vec::new(),
            origin: (0, 0, 0),
            bounds: [(0, 0, 0), (0, 0, 0)],
            ground_vertices: Vec::new(),
            permutation_count: 8,
        },
        false,
        -1,
    )
}

fn knot_world(monsters: Vec<EngineMonster>) -> EngineWorld {
    let mut w = world(monsters);
    w.models = vec![model(70, 0x1000, 0x1000), model(71, 0x2000, 0x1000)];
    w
}

struct Run {
    actions: MapActions,
    rng: BungieRng,
    sites: SiteCounts,
}

impl Run {
    fn new(actions: Vec<MapAction>) -> Self {
        Self {
            actions: MapActions {
                actions,
                ..MapActions::default()
            },
            rng: BungieRng::new(7),
            sites: SiteCounts::default(),
        }
    }

    fn trigger(&mut self, i: usize, w: &mut EngineWorld, time: i32) -> u32 {
        self.actions
            .trigger(
                i,
                &mut MapActionContext {
                    world: w,
                    rng: &mut EngineRng {
                        rng: &mut self.rng,
                        sites: &mut self.sites,
                    },
                    time,
                },
            )
            .unwrap()
    }
}

fn knot(extra: Vec<MapActionParameter>) -> MapAction {
    let mut p = vec![
        parameter(b"mode", TYPE_MODEL, &[70, 71]),
        parameter(b"dura", TYPE_FIXED, &[0x1_0000]),
        parameter(b"wave", TYPE_ACTIONS, &[2, 3]),
        parameter(b"acow", TYPE_ACTIONS, &[4, -1]),
    ];
    p.extend(extra);
    action(1, b"knot", p)
}

#[test]
fn knot_centre_is_the_mean_or_the_box_of_the_points() {
    let pts = [(0, 0), (10, 0), (2, 6)];
    assert_eq!(knot::centre_of_points(&pts, false), ((4, 2), 6));
    assert_eq!(knot::centre_of_points(&pts, true), ((5, 3), 5));
    assert_eq!(knot::centre_of_points(&[], false), ((-1, -1), 0));
}

#[test]
fn knot_without_duration_or_models_ends_at_once() {
    let mut w = knot_world(Vec::new());
    let mut run = Run::new(vec![action(
        1,
        b"knot",
        vec![
            parameter(b"mode", TYPE_MODEL, &[70]),
            parameter(b"wave", TYPE_ACTIONS, &[2]),
        ],
    )]);
    assert_eq!(run.trigger(0, &mut w, 0), 5);
    let mut run = Run::new(vec![knot(Vec::new()), action(2, b"acli", Vec::new())]);
    w.models.clear();
    assert_eq!(run.trigger(0, &mut w, 0), 5);
}

#[test]
fn knot_waits_for_a_clear_centre_then_brings_the_waves_in() {
    // Centre (0x1800, 0x1000), radius 0x800 from the two models.
    let mut w = knot_world(vec![monster(0, 10, (0x1800, 0x1100))]);
    let mut run = Run::new(vec![
        knot(Vec::new()),
        action(2, b"acli", Vec::new()),
        action(3, b"acli", Vec::new()),
        action(4, b"acli", Vec::new()),
    ]);
    assert_eq!(run.trigger(0, &mut w, 0), 1);
    assert_eq!(run.actions.knot_glo[&0].state(), 0);

    w.monsters[0].position = (0x2900, 0x1000);
    assert_eq!(run.trigger(0, &mut w, 10), 1);
    assert_eq!(run.actions.knot_glo[&0].state(), 1);
    // `dura` 1.0 is 30 ticks.
    run.trigger(0, &mut w, 40);
    assert_eq!(run.actions.knot_glo[&0].state(), 1);
    assert_eq!(run.actions.actions[3].flags & FLAG_ACTIVE, 0);
    run.trigger(0, &mut w, 41);
    assert_eq!(run.actions.knot_glo[&0].state(), 0);
    assert_ne!(run.actions.actions[3].flags & FLAG_ACTIVE, 0);

    run.trigger(0, &mut w, 42);
    assert_eq!(run.actions.knot_glo[&0].state(), 1);
    run.trigger(0, &mut w, 80);
    assert_eq!(run.actions.knot_glo[&0].state(), 0);
    assert_eq!(run.trigger(0, &mut w, 81), 7, "no wave left: done");
    assert_eq!(
        run.rng.state,
        BungieRng::new(7).state,
        "a knot draws nothing"
    );
}

#[test]
fn knot_hidden_monsters_do_not_block_it() {
    let mut w = knot_world(vec![monster(0, 10, (0x1800, 0x1000))]);
    w.monsters[0].object.no_shape = true;
    let mut run = Run::new(vec![knot(Vec::new()), action(2, b"acli", Vec::new())]);
    run.trigger(0, &mut w, 0);
    assert_eq!(run.actions.knot_glo[&0].state(), 1);
}

#[test]
fn knot_radius_and_centre_parameters_replace_the_models() {
    let mut w = knot_world(vec![monster(0, 10, (0x1800, 0x1000))]);
    let mut run = Run::new(vec![
        knot(vec![
            parameter(b"radi", TYPE_DISTANCE, &[0x100]),
            parameter(b"cent", TYPE_POINT, &[0x4000, 0x4000]),
        ]),
        action(2, b"acli", Vec::new()),
    ]);
    run.trigger(0, &mut w, 0);
    assert_eq!(run.actions.knot_glo[&0].state(), 1);
}

#[test]
fn knot_leaves_out_a_mode_that_is_not_a_model() {
    // Only model 70 exists: the centre and radius come from it alone.
    let mut w = knot_world(vec![monster(0, 10, (0x1800, 0x1000))]);
    w.models.truncate(1);
    let mut run = Run::new(vec![
        knot(vec![parameter(b"radi", TYPE_DISTANCE, &[0x400])]),
        action(2, b"acli", Vec::new()),
    ]);
    run.trigger(0, &mut w, 0);
    assert_eq!(
        run.actions.knot_glo[&0].state(),
        1,
        "(0x1800, 0x1000) is 0x800 from model 70"
    );
    w.monsters[0].position = (0x1100, 0x1000);
    let mut run = Run::new(vec![
        knot(vec![parameter(b"radi", TYPE_DISTANCE, &[0x400])]),
        action(2, b"acli", Vec::new()),
    ]);
    run.trigger(0, &mut w, 0);
    assert_eq!(run.actions.knot_glo[&0].state(), 0);
}
