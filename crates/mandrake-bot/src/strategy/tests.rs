use super::*;
use crate::roles::{UnitProfile, default_melee_profile};
use crate::world::{
    BotPlayerInfo, CellTerrainSample, ObjectiveFlagView, ProjectileFlightView, UnitView,
};

struct LmothTestWorld {
    game_type: i16,
    game_timer: i32,
    units: Vec<UnitView>,
    flags: Vec<ObjectiveFlagView>,
}

impl LmothTestWorld {
    fn new(game_timer: i32, hill_pos: (i32, i32), holder_team: i16) -> Self {
        Self {
            game_type: GAME_TYPE_LAST_MAN_ON_THE_HILL,
            game_timer,
            units: Vec::new(),
            flags: vec![ObjectiveFlagView {
                position: hill_pos,
                holder_team,
                original_team: -1,
                is_movable_ball: false,
                object_index: -1,
                object_identifier: 0,
                touched_mask: 0,
            }],
        }
    }

    fn body_count(game_timer: i32) -> Self {
        Self {
            game_type: GAME_TYPE_BODY_COUNT,
            game_timer,
            units: Vec::new(),
            flags: Vec::new(),
        }
    }

    fn koth(game_timer: i32, hill_pos: (i32, i32), holder_team: i16) -> Self {
        Self {
            game_type: GAME_TYPE_KING_OF_THE_HILL,
            ..Self::new(game_timer, hill_pos, holder_team)
        }
    }

    fn add_unit(&mut self, team: i16, cell_pos: (i32, i32), health: i32) {
        let slot = self.units.len();
        let pos = (
            cell_pos.0 * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
            cell_pos.1 * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
        );
        self.units.push(UnitView {
            slot,
            id: (slot + 1) as u16,
            definition: 0,
            player_index: team,
            team,
            position: pos,
            z: 0,
            velocity: (0, 0),
            facing: 0,
            health,
            max_health: 400,
            alive: true,
            controllable: team == 0,
            invisible: false,
            perceivable_by_enemy: true,
            submerged: false,
            in_melee_swing: false,
            has_target_order: false,
            target_slot: None,
            has_attack_location_order: false,
            attack_location: (0, 0),
            skip_ranged_squad_move: false,
            auto_engage_range: 0,
            is_vip: false,
            is_prey: false,
        });
    }
}

impl BotWorldView for LmothTestWorld {
    fn current_tick(&self) -> u32 {
        100
    }

    fn is_game_over(&self) -> bool {
        false
    }

    fn is_pre_game(&self) -> bool {
        false
    }

    fn game_type(&self) -> i16 {
        self.game_type
    }

    fn game_state(&self) -> i16 {
        2
    }

    fn game_timer(&self) -> i32 {
        self.game_timer
    }

    fn game_time(&self) -> i32 {
        self.game_timer
    }

    fn resolve_player(&self, net_id: u8) -> Option<BotPlayerInfo> {
        let team = i16::from(net_id.checked_sub(1)?);
        Some(BotPlayerInfo {
            player_index: team,
            team,
        })
    }

    fn teams_are_allied(&self, team_a: i16, team_b: i16) -> bool {
        team_a == team_b
    }

    fn map_cells(&self) -> (i32, i32) {
        (48, 48)
    }

    fn has_terrain_cells(&self) -> bool {
        false
    }

    fn has_terrain_heights(&self) -> bool {
        false
    }

    fn sample_cell_terrain(&self, _cx: i32, _cy: i32) -> CellTerrainSample {
        CellTerrainSample::default()
    }

    fn sample_ground_z(&self, _pos: (i32, i32)) -> i32 {
        0
    }

    fn is_point_wet_for_explosives(&self, _pos: (i32, i32)) -> bool {
        false
    }

    fn definition_count(&self) -> usize {
        1
    }

    fn classify_definition(&self, _def_idx: usize) -> UnitProfile {
        UnitProfile {
            role: UnitRole::MeleeVanguard,
            ..default_melee_profile()
        }
    }

    fn unit_count(&self) -> usize {
        self.units.len()
    }

    fn unit(&self, slot: usize) -> Option<UnitView> {
        self.units.get(slot).copied()
    }

    fn flight_count(&self) -> usize {
        0
    }

    fn flight(&self, _index: usize) -> Option<ProjectileFlightView> {
        None
    }

    fn objective_flag_count(&self) -> usize {
        self.flags.len()
    }

    fn objective_flag(&self, index: usize) -> Option<ObjectiveFlagView> {
        self.flags.get(index).copied()
    }
}

fn eval_lmoth(world: &LmothTestWorld, params: &BotParams) -> StrategicPosture {
    let mut roles = RoleCache::default();
    let terrain = TerrainGrid::from_world_view(world);
    let snapshot = build_world_snapshot_view(world, &mut roles, 0, 0);
    let influence = terrain.build_influence(&snapshot.friendly_points, &snapshot.enemy_points);
    let mut rng = BotRng::new(42, 1);
    let plan = evaluate_strategic_plan_view(&mut StrategyEvalCtx {
        world,
        tick: 100,
        bot_team: 0,
        params,
        snapshot: &snapshot,
        terrain: &terrain,
        influence: &influence,
        roles: &mut roles,
        policy: &TacticalPolicyNet::TRAINED_V3,
        game_plan: None,
        rng: &mut rng,
    });
    plan.posture
}

fn hill_center() -> (i32, i32) {
    (24 * WORLD_UNITS_PER_CELL, 24 * WORLD_UNITS_PER_CELL)
}

#[test]
fn lmoth_multi_team_two_rivals_on_hill_stages_outside() {
    let mut world = LmothTestWorld::new(LMOTH_ENDGAME_TICKS + 4_000, hill_center(), -1);
    world.add_unit(0, (8, 24), 400);
    world.add_unit(0, (9, 24), 400);
    world.add_unit(1, (24, 24), 400);
    world.add_unit(1, (24, 25), 400);
    world.add_unit(2, (25, 24), 400);
    world.add_unit(2, (25, 25), 400);

    let posture = eval_lmoth(&world, &BotParams::NORMAL);
    assert!(
        matches!(
            posture,
            StrategicPosture::StageOutsideHill {
                capture_radius: LMOTH_CAPTURE_RADIUS,
                ..
            }
        ),
        "expected StageOutsideHill when 2+ rivals brawl on hill, got {posture:?}"
    );
}

#[test]
fn lmoth_multi_team_holding_hill_defends_with_control_hill() {
    let mut world = LmothTestWorld::new(LMOTH_ENDGAME_TICKS + 4_000, hill_center(), 0);
    world.add_unit(0, (24, 24), 400);
    world.add_unit(1, (23, 24), 400);
    world.add_unit(2, (25, 24), 400);

    let posture = eval_lmoth(&world, &BotParams::NORMAL);
    assert!(
        matches!(
            posture,
            StrategicPosture::ControlHill {
                capture_radius: LMOTH_CAPTURE_RADIUS,
                ..
            }
        ),
        "expected ControlHill when we already hold the hill, got {posture:?}"
    );
}

#[test]
fn lmoth_multi_team_zero_rivals_on_hill_never_stalls_outside() {
    let mut world = LmothTestWorld::new(LMOTH_ENDGAME_TICKS + 1_000, hill_center(), -1);
    world.add_unit(0, (8, 24), 400);
    world.add_unit(0, (9, 24), 400);
    world.add_unit(1, (40, 8), 400);
    world.add_unit(1, (41, 8), 400);
    world.add_unit(2, (40, 40), 400);
    world.add_unit(2, (41, 40), 400);

    for use_policy in [true, false] {
        let mut params = BotParams::NORMAL;
        params.use_learned_policy = use_policy;
        let posture = eval_lmoth(&world, &params);
        assert!(
            matches!(
                posture,
                StrategicPosture::ControlHill { .. }
                    | StrategicPosture::Advance { .. }
                    | StrategicPosture::FlankAttack { .. }
                    | StrategicPosture::PokeAndScreen { .. }
            ),
            "expected active posture with 0 rivals on hill (use_policy={use_policy}), got {posture:?}"
        );
    }
}

#[test]
fn lmoth_one_v_one_before_endgame_never_stages_outside() {
    let mut off_hill = LmothTestWorld::new(LMOTH_ENDGAME_TICKS + 4_000, hill_center(), -1);
    off_hill.add_unit(0, (8, 24), 400);
    off_hill.add_unit(1, (40, 24), 400);
    off_hill.add_unit(1, (41, 24), 400);
    let posture_off = eval_lmoth(&off_hill, &BotParams::NORMAL);
    assert!(
        matches!(
            posture_off,
            StrategicPosture::ControlHill {
                capture_radius: LMOTH_CAPTURE_RADIUS,
                ..
            }
        ),
        "expected ControlHill in 1v1 when enemy is off-hill, got {posture_off:?}"
    );

    let mut stronger_on_hill = LmothTestWorld::new(LMOTH_ENDGAME_TICKS + 4_000, hill_center(), 1);
    stronger_on_hill.add_unit(0, (8, 24), 400);
    stronger_on_hill.add_unit(1, (24, 24), 400);
    stronger_on_hill.add_unit(1, (25, 24), 400);
    stronger_on_hill.add_unit(1, (24, 25), 400);
    for use_policy in [true, false] {
        let mut params = BotParams::NORMAL;
        params.use_learned_policy = use_policy;
        let posture_strong = eval_lmoth(&stronger_on_hill, &params);
        assert!(
            !matches!(posture_strong, StrategicPosture::StageOutsideHill { .. }),
            "1v1 LMOTH must not stall in StageOutsideHill (use_policy={use_policy}), got {posture_strong:?}"
        );
    }
}

#[test]
fn lmoth_endgame_commits_hill() {
    let mut world = LmothTestWorld::new(LMOTH_ENDGAME_TICKS - 100, hill_center(), -1);
    world.add_unit(0, (8, 24), 400);
    world.add_unit(1, (24, 24), 400);
    world.add_unit(2, (25, 24), 400);

    let posture = eval_lmoth(&world, &BotParams::NORMAL);
    assert!(
        matches!(
            posture,
            StrategicPosture::CommitHill {
                capture_radius: LMOTH_CAPTURE_RADIUS,
                ..
            }
        ),
        "expected CommitHill in LMOTH endgame, got {posture:?}"
    );
}

#[test]
fn lmoth_multi_team_empty_hill_early_game_does_not_deadlock() {
    let mut equal_world = LmothTestWorld::new(LMOTH_ENDGAME_TICKS * 2 + 6_000, hill_center(), -1);
    equal_world.add_unit(0, (8, 24), 400);
    equal_world.add_unit(0, (9, 24), 400);
    equal_world.add_unit(1, (40, 8), 400);
    equal_world.add_unit(1, (41, 8), 400);
    equal_world.add_unit(2, (40, 40), 400);
    equal_world.add_unit(2, (41, 40), 400);
    equal_world.add_unit(3, (24, 42), 400);
    equal_world.add_unit(3, (25, 42), 400);

    let eval_with_plan = |world: &LmothTestWorld, doctrine: GameDoctrine, phase: GamePhase| {
        let mut roles = RoleCache::default();
        let terrain = TerrainGrid::from_world_view(world);
        let snapshot = build_world_snapshot_view(world, &mut roles, 0, 0);
        let influence = terrain.build_influence(&snapshot.friendly_points, &snapshot.enemy_points);
        let mut rng = BotRng::new(11, 1);
        let mut game_plan = GamePlan::new(doctrine, 0, 480);
        game_plan.active_play_start_tick = Some(0);
        game_plan.phase = phase;
        evaluate_strategic_plan_view_with_plan(&mut StrategyEvalCtx {
            world,
            tick: LMOTH_OPENING_STAGE_TICKS,
            bot_team: 0,
            params: &BotParams::HARD,
            snapshot: &snapshot,
            terrain: &terrain,
            influence: &influence,
            roles: &mut roles,
            policy: &TacticalPolicyNet::TRAINED_V3,
            game_plan: Some(&game_plan),
            rng: &mut rng,
        })
        .posture
    };

    for doctrine in [
        GameDoctrine::HighGroundAnchor,
        GameDoctrine::WideFlankPincer,
        GameDoctrine::TempoPush,
        GameDoctrine::PatientThirdParty,
    ] {
        let posture = eval_with_plan(&equal_world, doctrine, GamePhase::SkirmishAndTrade);
        assert!(
            matches!(
                posture,
                StrategicPosture::ControlHill {
                    capture_radius: LMOTH_CAPTURE_RADIUS,
                    ..
                }
            ),
            "equal-value {doctrine:?} should contest empty hill early, got {posture:?}"
        );
    }

    let mut outnumbered_world =
        LmothTestWorld::new(LMOTH_ENDGAME_TICKS * 2 + 6_000, hill_center(), -1);
    outnumbered_world.add_unit(0, (8, 24), 400);
    outnumbered_world.add_unit(1, (40, 8), 400);
    outnumbered_world.add_unit(1, (41, 8), 400);
    outnumbered_world.add_unit(1, (42, 8), 400);
    outnumbered_world.add_unit(2, (40, 40), 400);
    outnumbered_world.add_unit(2, (41, 40), 400);
    outnumbered_world.add_unit(3, (24, 42), 400);
    outnumbered_world.add_unit(3, (25, 42), 400);

    let decisive_posture = eval_with_plan(
        &outnumbered_world,
        GameDoctrine::WideFlankPincer,
        GamePhase::DecisiveCommit { target_team: None },
    );
    assert!(
        matches!(
            decisive_posture,
            StrategicPosture::ControlHill {
                capture_radius: LMOTH_CAPTURE_RADIUS,
                ..
            }
        ),
        "DecisiveCommit should contest empty hill even when outnumbered, got {decisive_posture:?}"
    );

    let patient_posture = eval_with_plan(
        &outnumbered_world,
        GameDoctrine::PatientThirdParty,
        GamePhase::SkirmishAndTrade,
    );
    assert!(
        matches!(
            patient_posture,
            StrategicPosture::StageOutsideHill {
                capture_radius: LMOTH_CAPTURE_RADIUS,
                ..
            }
        ),
        "outnumbered PatientThirdParty should still stage carefully, got {patient_posture:?}"
    );
}

fn eval_with_game_plan(
    world: &LmothTestWorld,
    tick: u32,
    params: &BotParams,
    game_plan: &GamePlan,
) -> StrategicPosture {
    let mut roles = RoleCache::default();
    let terrain = TerrainGrid::from_world_view(world);
    let snapshot = build_world_snapshot_view(world, &mut roles, 0, 0);
    let influence = terrain.build_influence(&snapshot.friendly_points, &snapshot.enemy_points);
    let mut rng = BotRng::new(42, 1);
    evaluate_strategic_plan_view_with_plan(&mut StrategyEvalCtx {
        world,
        tick,
        bot_team: 0,
        params,
        snapshot: &snapshot,
        terrain: &terrain,
        influence: &influence,
        roles: &mut roles,
        policy: &TacticalPolicyNet::TRAINED_V3,
        game_plan: Some(game_plan),
        rng: &mut rng,
    })
    .posture
}

#[test]
fn lmoth_stage_hysteresis_prevents_border_yoyo_and_allows_urgent_bypasses() {
    let mut world = LmothTestWorld::new(LMOTH_ENDGAME_TICKS * 2 + 4_000, hill_center(), -1);
    world.add_unit(0, (4, 24), 400);
    world.add_unit(0, (5, 24), 400);
    world.add_unit(1, (24, 24), 400);
    world.add_unit(2, (33, 24), 400);

    let mut gp = GamePlan::new(GameDoctrine::WideFlankPincer, 0, 480);
    gp.active_play_start_tick = Some(0);
    gp.phase = GamePhase::DecisiveCommit { target_team: None };

    let t0 = LMOTH_OPENING_STAGE_TICKS + 60;
    let initial = eval_with_game_plan(&world, t0, &BotParams::HARD, &gp);
    assert!(
        matches!(initial, StrategicPosture::StageOutsideHill { .. }),
        "expected initial StageOutsideHill with 2 rivals inside watch radius, got {initial:?}"
    );
    gp.record_posture(initial, t0);

    world.units[3].position = (
        36 * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
        24 * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
    );
    let after_hold = eval_with_game_plan(
        &world,
        t0 + LMOTH_STAGE_HOLD_TICKS + 60,
        &BotParams::HARD,
        &gp,
    );
    assert!(
        matches!(after_hold, StrategicPosture::StageOutsideHill { .. }),
        "wider exit hysteresis radius must keep bot staged instead of yo-yoing, got {after_hold:?}"
    );

    world.units[2].position = (44 * WORLD_UNITS_PER_CELL, 8 * WORLD_UNITS_PER_CELL);
    world.units[3].position = (44 * WORLD_UNITS_PER_CELL, 40 * WORLD_UNITS_PER_CELL);
    let during_hold = eval_with_game_plan(&world, t0 + 60, &BotParams::HARD, &gp);
    assert!(
        matches!(during_hold, StrategicPosture::StageOutsideHill { .. }),
        "minimum hold window must suppress immediate flip to ControlHill, got {during_hold:?}"
    );

    let after_clear = eval_with_game_plan(
        &world,
        t0 + LMOTH_STAGE_HOLD_TICKS + 60,
        &BotParams::HARD,
        &gp,
    );
    assert!(
        matches!(after_clear, StrategicPosture::ControlHill { .. }),
        "expected clean transition to ControlHill once hold expires and rivals clear, got {after_clear:?}"
    );

    let mut endgame_world = LmothTestWorld::new(LMOTH_ENDGAME_TICKS - 100, hill_center(), -1);
    endgame_world.add_unit(0, (4, 24), 400);
    endgame_world.add_unit(1, (24, 24), 400);
    endgame_world.add_unit(2, (25, 24), 400);
    let endgame_posture = eval_with_game_plan(&endgame_world, t0 + 60, &BotParams::HARD, &gp);
    assert!(
        matches!(endgame_posture, StrategicPosture::CommitHill { .. }),
        "endgame must bypass staging hold, got {endgame_posture:?}"
    );

    let mut held_world = LmothTestWorld::new(LMOTH_ENDGAME_TICKS * 2 + 4_000, hill_center(), 0);
    held_world.add_unit(0, (24, 24), 400);
    held_world.add_unit(1, (44, 8), 400);
    held_world.add_unit(2, (44, 40), 400);
    let held_posture = eval_with_game_plan(&held_world, t0 + 60, &BotParams::HARD, &gp);
    assert!(
        matches!(held_posture, StrategicPosture::ControlHill { .. }),
        "holding the hill must bypass staging hold, got {held_posture:?}"
    );
}

#[test]
fn body_count_equal_ffa_stalemate_breaker_and_easy_skirmish_advance() {
    let mut spread_world = LmothTestWorld::body_count(10_000);
    spread_world.add_unit(0, (6, 6), 400);
    spread_world.add_unit(0, (7, 6), 400);
    spread_world.add_unit(1, (40, 6), 400);
    spread_world.add_unit(1, (41, 6), 400);
    spread_world.add_unit(2, (6, 40), 400);
    spread_world.add_unit(2, (7, 40), 400);
    spread_world.add_unit(3, (40, 40), 400);
    spread_world.add_unit(3, (41, 40), 400);

    let mut gp = GamePlan::new(GameDoctrine::PatientThirdParty, 0, 480);
    gp.active_play_start_tick = Some(0);
    gp.last_combat_tick = Some(0);
    gp.phase = GamePhase::SkirmishAndTrade;

    let spread_posture = eval_with_game_plan(&spread_world, 600, &BotParams::NORMAL, &gp);
    assert!(
        matches!(spread_posture, StrategicPosture::Advance { .. }),
        "equal-strength 4-team FFA with spread non-brawling rivals should advance, got {spread_posture:?}"
    );

    let mut brawl_world = LmothTestWorld::body_count(10_000);
    brawl_world.add_unit(0, (6, 6), 400);
    brawl_world.add_unit(0, (7, 6), 400);
    brawl_world.add_unit(1, (26, 24), 400);
    brawl_world.add_unit(1, (27, 24), 400);
    brawl_world.add_unit(2, (30, 24), 400);
    brawl_world.add_unit(2, (31, 24), 400);
    brawl_world.add_unit(3, (40, 6), 400);
    brawl_world.add_unit(3, (41, 6), 400);

    let early_brawl = eval_with_game_plan(&brawl_world, 600, &BotParams::NORMAL, &gp);
    assert!(
        matches!(early_brawl, StrategicPosture::HoldHighGround { .. }),
        "early active rival brawl should hold patiently, got {early_brawl:?}"
    );
    let stale_brawl = eval_with_game_plan(
        &brawl_world,
        BODY_COUNT_STALEMATE_TICKS + 60,
        &BotParams::NORMAL,
        &gp,
    );
    assert!(
        matches!(stale_brawl, StrategicPosture::Advance { .. }),
        "sustained combat inactivity must break HoldHighGround stalemate, got {stale_brawl:?}"
    );

    let mut easy_world = LmothTestWorld::body_count(10_000);
    easy_world.add_unit(0, (8, 24), 400);
    easy_world.add_unit(0, (9, 24), 400);
    easy_world.add_unit(1, (38, 24), 400);
    easy_world.add_unit(1, (39, 24), 400);
    let easy_posture = eval_with_game_plan(&easy_world, 600, &BotParams::EASY, &gp);
    assert!(
        matches!(easy_posture, StrategicPosture::Advance { .. }),
        "easy SkirmishAndTrade when not outnumbered should advance, got {easy_posture:?}"
    );
}

#[test]
fn koth_one_v_one_stalemate_breaker_advances_when_uncontested_and_ahead_or_behind() {
    let mut world = LmothTestWorld::koth(12_000, hill_center(), 0);
    world.add_unit(0, (24, 24), 400);
    world.add_unit(0, (25, 24), 400);
    world.add_unit(1, (44, 44), 400);

    let mut gp = GamePlan::new(GameDoctrine::WideFlankPincer, 0, 480);
    gp.active_play_start_tick = Some(0);
    gp.koth_uncontested_since_tick = Some(1_000);
    gp.koth_our_hold_ticks = 600;
    gp.koth_enemy_hold_ticks = 0;

    let before = eval_with_game_plan(
        &world,
        1_000 + KOTH_STALEMATE_TICKS,
        &BotParams::NORMAL,
        &gp,
    );
    assert!(
        matches!(before, StrategicPosture::ControlHill { .. }),
        "should hold hill before KotH stalemate window elapses, got {before:?}"
    );

    let after_lead = eval_with_game_plan(
        &world,
        1_000 + KOTH_STALEMATE_TICKS + 60,
        &BotParams::NORMAL,
        &gp,
    );
    assert!(
        matches!(after_lead, StrategicPosture::Advance { .. }),
        "uncontested 1v1 KotH holder with value lead should advance after stalemate window, got {after_lead:?}"
    );

    world.add_unit(1, (44, 43), 400);
    world.add_unit(1, (43, 44), 400);
    let weaker_ahead = eval_with_game_plan(
        &world,
        1_000 + KOTH_STALEMATE_TICKS + 60,
        &BotParams::NORMAL,
        &gp,
    );
    assert!(
        matches!(weaker_ahead, StrategicPosture::ControlHill { .. }),
        "weaker 1v1 KotH holder ahead on hill time should keep defending hill, got {weaker_ahead:?}"
    );

    gp.koth_enemy_hold_ticks = 1_200;
    let weaker_behind = eval_with_game_plan(
        &world,
        1_000 + KOTH_STALEMATE_TICKS + 60,
        &BotParams::NORMAL,
        &gp,
    );
    assert!(
        matches!(weaker_behind, StrategicPosture::Advance { .. }),
        "1v1 KotH holder behind on hill time should advance after stalemate window, got {weaker_behind:?}"
    );

    world.units[2].position = (28 * WORLD_UNITS_PER_CELL, 24 * WORLD_UNITS_PER_CELL);
    let enemy_near = eval_with_game_plan(
        &world,
        1_000 + KOTH_STALEMATE_TICKS + 60,
        &BotParams::NORMAL,
        &gp,
    );
    assert!(
        matches!(enemy_near, StrategicPosture::ControlHill { .. }),
        "approaching enemy must keep bot defending hill, got {enemy_near:?}"
    );
}
