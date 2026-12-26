use super::*;
use crate::micro::MicroMemoryState;
use crate::plan::{BODY_COUNT_POSTURE_HOLD_TICKS, LMOTH_STAGE_POKE_HOLD_TICKS};
use crate::roles::{UnitProfile, default_melee_profile};
use crate::world::{
    BotCommandEncoder, BotPlayerInfo, CellTerrainSample, ObjectiveFlagView, ProjectileFlightView,
    UnitView,
};
use mandrake_rec::CommandPacket;

struct LmothTestWorld {
    game_type: i16,
    game_timer: i32,
    map_cells: (i32, i32),
    units: Vec<UnitView>,
    flags: Vec<ObjectiveFlagView>,
    profiles: Vec<UnitProfile>,
    elevated_y_min_wu: Option<(i32, i32)>,
    human_teams: Vec<i16>,
}

impl LmothTestWorld {
    fn new(game_timer: i32, hill_pos: (i32, i32), holder_team: i16) -> Self {
        Self {
            game_type: GAME_TYPE_LAST_MAN_ON_THE_HILL,
            game_timer,
            map_cells: (48, 48),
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
            profiles: vec![UnitProfile {
                role: UnitRole::MeleeVanguard,
                ..default_melee_profile()
            }],
            elevated_y_min_wu: None,
            human_teams: Vec::new(),
        }
    }

    fn body_count(game_timer: i32) -> Self {
        Self {
            game_type: GAME_TYPE_BODY_COUNT,
            game_timer,
            map_cells: (48, 48),
            units: Vec::new(),
            flags: Vec::new(),
            profiles: vec![UnitProfile {
                role: UnitRole::MeleeVanguard,
                ..default_melee_profile()
            }],
            elevated_y_min_wu: None,
            human_teams: Vec::new(),
        }
    }

    fn koth(game_timer: i32, hill_pos: (i32, i32), holder_team: i16) -> Self {
        Self {
            game_type: GAME_TYPE_KING_OF_THE_HILL,
            ..Self::new(game_timer, hill_pos, holder_team)
        }
    }

    fn ctf(home_flag: (i32, i32), enemy_flag: (i32, i32)) -> Self {
        Self {
            game_type: GAME_TYPE_CAPTURE_THE_FLAG,
            game_timer: 12_000,
            map_cells: (64, 64),
            units: Vec::new(),
            flags: vec![
                ObjectiveFlagView {
                    position: home_flag,
                    holder_team: 0,
                    original_team: 0,
                    is_movable_ball: false,
                    object_index: -1,
                    object_identifier: 0,
                    touched_mask: 0,
                },
                ObjectiveFlagView {
                    position: enemy_flag,
                    holder_team: 1,
                    original_team: 1,
                    is_movable_ball: false,
                    object_index: -1,
                    object_identifier: 0,
                    touched_mask: 0,
                },
            ],
            profiles: vec![UnitProfile {
                role: UnitRole::MeleeVanguard,
                ..default_melee_profile()
            }],
            elevated_y_min_wu: None,
            human_teams: Vec::new(),
        }
    }

    fn add_profile(&mut self, profile: UnitProfile) -> usize {
        let idx = self.profiles.len();
        self.profiles.push(profile);
        idx
    }

    fn add_unit(&mut self, team: i16, cell_pos: (i32, i32), health: i32) {
        self.add_unit_with_def(team, cell_pos, health, 0);
    }

    fn add_unit_with_def(&mut self, team: i16, cell_pos: (i32, i32), health: i32, def: usize) {
        let slot = self.units.len();
        let pos = (
            cell_pos.0 * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
            cell_pos.1 * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
        );
        self.units.push(UnitView {
            slot,
            id: (slot + 1) as u16,
            definition: def,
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

    fn team_has_human_player(&self, team: i16, bot_net_ids: &[u8]) -> bool {
        !bot_net_ids.is_empty() && self.human_teams.contains(&team)
    }

    fn teams_are_allied(&self, team_a: i16, team_b: i16) -> bool {
        team_a == team_b
    }

    fn map_cells(&self) -> (i32, i32) {
        self.map_cells
    }

    fn has_terrain_cells(&self) -> bool {
        false
    }

    fn has_terrain_heights(&self) -> bool {
        self.elevated_y_min_wu.is_some()
    }

    fn sample_cell_terrain(&self, _cx: i32, _cy: i32) -> CellTerrainSample {
        CellTerrainSample::default()
    }

    fn sample_ground_z(&self, pos: (i32, i32)) -> i32 {
        if let Some((min_y, z)) = self.elevated_y_min_wu
            && pos.1 >= min_y
        {
            return z;
        }
        0
    }

    fn is_point_wet_for_explosives(&self, _pos: (i32, i32)) -> bool {
        false
    }

    fn definition_count(&self) -> usize {
        self.profiles.len()
    }

    fn classify_definition(&self, def_idx: usize) -> UnitProfile {
        self.profiles
            .get(def_idx)
            .copied()
            .unwrap_or_else(default_melee_profile)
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

fn ranged_profile(range_cells: i32) -> UnitProfile {
    UnitProfile {
        role: UnitRole::RangedDirect,
        max_range: range_cells * WORLD_UNITS_PER_CELL,
        min_range: 0,
        ..default_melee_profile()
    }
}

struct RecordingEncoder;

impl BotCommandEncoder for RecordingEncoder {
    fn encode_movement(
        &self,
        bot_net_id: u8,
        _unit_ids: &[u16],
        _waypoints: &[(i32, i32)],
        _formation: Option<i16>,
        _facing: Option<u16>,
    ) -> Option<CommandPacket> {
        Some(CommandPacket::parse(
            0,
            bot_net_id,
            mandrake_rec::CommandType::Movement.to_u8(),
            &[],
        ))
    }

    fn encode_target(
        &self,
        _bot_net_id: u8,
        _flags: u16,
        _attacker_ids: &[u16],
        _target_ids: &[u16],
    ) -> Option<CommandPacket> {
        None
    }

    fn encode_attack_location(
        &self,
        _bot_net_id: u8,
        _point: (i32, i32),
        _special: bool,
        _unit_ids: &[u16],
    ) -> Option<CommandPacket> {
        None
    }

    fn encode_general(
        &self,
        _bot_net_id: u8,
        _action: u16,
        _unit_ids: &[u16],
    ) -> Option<CommandPacket> {
        None
    }

    fn encode_inventory(
        &self,
        _bot_net_id: u8,
        _projectile_definition: i16,
        _slot: i16,
        _unit_ids: &[u16],
    ) -> Option<CommandPacket> {
        None
    }
}

#[test]
fn hill_holder_under_outranging_fire_counter_engages_in_lmoth_and_koth_except_endgame_or_close() {
    for is_koth in [false, true] {
        let mut world = if is_koth {
            LmothTestWorld::koth(LMOTH_ENDGAME_TICKS + 4_000, hill_center(), 0)
        } else {
            LmothTestWorld::new(LMOTH_ENDGAME_TICKS + 4_000, hill_center(), 0)
        };
        let short_ranged = world.add_profile(ranged_profile(10));
        let long_ranged = world.add_profile(ranged_profile(20));
        world.add_unit_with_def(0, (24, 24), 400, short_ranged);
        world.add_unit_with_def(0, (24, 25), 400, short_ranged);
        world.add_unit_with_def(1, (40, 24), 400, long_ranged);
        world.add_unit_with_def(1, (40, 25), 400, long_ranged);

        let gp = GamePlan::new(GameDoctrine::HighGroundAnchor, 0, 480);
        let posture = eval_with_game_plan(&world, 600, &BotParams::NORMAL, &gp);
        assert!(
            matches!(posture, StrategicPosture::Advance { .. }),
            "outranged hill holder (is_koth={is_koth}) must counter-engage, got {posture:?}"
        );

        world.units[2].position = (28 * WORLD_UNITS_PER_CELL, 24 * WORLD_UNITS_PER_CELL);
        world.units[3].position = (28 * WORLD_UNITS_PER_CELL, 25 * WORLD_UNITS_PER_CELL);
        let close_posture = eval_with_game_plan(&world, 600, &BotParams::NORMAL, &gp);
        assert!(
            matches!(close_posture, StrategicPosture::ControlHill { .. }),
            "close enemy on hill (is_koth={is_koth}) must keep ControlHill, got {close_posture:?}"
        );

        world.units[2].position = (40 * WORLD_UNITS_PER_CELL, 24 * WORLD_UNITS_PER_CELL);
        world.units[3].position = (40 * WORLD_UNITS_PER_CELL, 25 * WORLD_UNITS_PER_CELL);
        world.game_timer = LMOTH_ENDGAME_TICKS - 100;
        let endgame_posture = eval_with_game_plan(&world, 600, &BotParams::NORMAL, &gp);
        if is_koth {
            assert!(
                matches!(endgame_posture, StrategicPosture::ControlHill { .. }),
                "KotH endgame must stay on hill, got {endgame_posture:?}"
            );
        } else {
            assert!(
                matches!(endgame_posture, StrategicPosture::CommitHill { .. }),
                "LMOTH endgame must CommitHill, got {endgame_posture:?}"
            );
        }
    }
}

#[test]
fn ctf_ranged_splits_defense_and_attack_with_separate_memory_and_widened_threat() {
    let home = (10 * WORLD_UNITS_PER_CELL, 32 * WORLD_UNITS_PER_CELL);
    let enemy_flag = (54 * WORLD_UNITS_PER_CELL, 32 * WORLD_UNITS_PER_CELL);
    let mut world = LmothTestWorld::ctf(home, enemy_flag);
    let rifle = world.add_profile(ranged_profile(20));
    for i in 0..6 {
        world.add_unit_with_def(0, (12 + i, 32), 400, rifle);
    }
    world.add_unit_with_def(1, (52, 32), 400, rifle);

    let mut roles = RoleCache::default();
    let terrain = TerrainGrid::from_world_view(&world);
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let influence = terrain.build_influence(&snapshot.friendly_points, &snapshot.enemy_points);
    let mut rng = BotRng::new(7, 1);
    let plan = evaluate_strategic_plan_view(&mut StrategyEvalCtx {
        world: &world,
        tick: 120,
        bot_team: 0,
        params: &BotParams::NORMAL,
        snapshot: &snapshot,
        terrain: &terrain,
        influence: &influence,
        roles: &mut roles,
        policy: &TacticalPolicyNet::TRAINED_V3,
        game_plan: None,
        rng: &mut rng,
    });
    assert!(
        matches!(
            plan.posture,
            StrategicPosture::CaptureTheFlag {
                home_under_threat: false,
                ..
            }
        ),
        "far enemy should not trigger home_under_threat, got {:?}",
        plan.posture
    );

    let mut memory = SquadMemoryState::default();
    let micro_memory = MicroMemoryState::default();
    let orders = issue_squad_tactical_orders_view(
        &mut SquadOrderCtx {
            world: &world,
            encoder: &RecordingEncoder,
            tick: 120,
            bot_net_id: 1,
            params: &BotParams::NORMAL,
            roles: &mut roles,
            plan: &plan,
            snapshot: &snapshot,
            terrain: &terrain,
            influence: &influence,
            micro_memory: &micro_memory,
            memory: &mut memory,
        },
        4,
    );
    assert_eq!(
        orders.len(),
        2,
        "expected separate defense and attack ranged orders"
    );
    assert_eq!(memory.ranged.unit_count, 2);
    assert_eq!(memory.ranged_attack.unit_count, 4);
    assert!(memory.ranged.last_goal.is_some());
    assert!(memory.ranged_attack.last_goal.is_some());

    world.units[6].position = (32 * WORLD_UNITS_PER_CELL, 32 * WORLD_UNITS_PER_CELL);
    let snapshot_threat = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let influence_threat = terrain.build_influence(
        &snapshot_threat.friendly_points,
        &snapshot_threat.enemy_points,
    );
    let plan_threat = evaluate_strategic_plan_view(&mut StrategyEvalCtx {
        world: &world,
        tick: 180,
        bot_team: 0,
        params: &BotParams::NORMAL,
        snapshot: &snapshot_threat,
        terrain: &terrain,
        influence: &influence_threat,
        roles: &mut roles,
        policy: &TacticalPolicyNet::TRAINED_V3,
        game_plan: None,
        rng: &mut rng,
    });
    assert!(
        matches!(
            plan_threat.posture,
            StrategicPosture::CaptureTheFlag {
                home_under_threat: true,
                ..
            }
        ),
        "20-cell weapon range should widen CTF home_under_threat to 24 cells, got {:?}",
        plan_threat.posture
    );
}

#[test]
fn body_count_posture_hold_hysteresis_and_close_combat_guard_stop_thrashing() {
    let mut world = LmothTestWorld::body_count(12_000);
    world.elevated_y_min_wu = Some((20 * WORLD_UNITS_PER_CELL, 512));
    let ranged = world.add_profile(ranged_profile(12));
    for i in 0..10 {
        world.add_unit(0, (18 + (i % 5), 10), 400);
    }
    world.add_unit_with_def(0, (20, 9), 400, ranged);
    world.add_unit_with_def(0, (21, 9), 400, ranged);
    for i in 0..10 {
        world.add_unit(1, (18 + (i % 5), 22), 400);
    }

    let mut gp = GamePlan::new(GameDoctrine::WideFlankPincer, 0, 480);
    gp.active_play_start_tick = Some(0);
    gp.phase = GamePhase::DecisiveCommit {
        target_team: Some(1),
    };

    gp.record_posture(
        StrategicPosture::FlankAttack {
            center_goal: (20 * WORLD_UNITS_PER_CELL, 20 * WORLD_UNITS_PER_CELL),
            flank_goal: (26 * WORLD_UNITS_PER_CELL, 20 * WORLD_UNITS_PER_CELL),
            scout_goal: None,
            threat_pos: (20 * WORLD_UNITS_PER_CELL, 22 * WORLD_UNITS_PER_CELL),
        },
        300,
    );

    let during_hold = eval_with_game_plan(
        &world,
        300 + BODY_COUNT_POSTURE_HOLD_TICKS - 60,
        &BotParams::HARD,
        &gp,
    );
    assert!(
        matches!(
            during_hold,
            StrategicPosture::FlankAttack { .. } | StrategicPosture::Advance { .. }
        ),
        "committed FlankAttack must not bounce back to PokeAndScreen during hold window, got {during_hold:?}"
    );

    let mut close_world = LmothTestWorld::body_count(12_000);
    close_world.elevated_y_min_wu = Some((17 * WORLD_UNITS_PER_CELL, 512));
    let close_ranged = close_world.add_profile(ranged_profile(12));
    for i in 0..4 {
        close_world.add_unit(0, (20 + i, 10), 400);
    }
    close_world.add_unit_with_def(0, (20, 9), 400, close_ranged);
    for i in 0..4 {
        close_world.add_unit(1, (20 + i, 17), 400);
    }
    let mut fresh_gp = GamePlan::new(GameDoctrine::HighGroundAnchor, 0, 480);
    fresh_gp.active_play_start_tick = Some(0);
    fresh_gp.phase = GamePhase::DecisiveCommit {
        target_team: Some(1),
    };
    let close_posture = eval_with_game_plan(&close_world, 600, &BotParams::HARD, &fresh_gp);
    assert!(
        !matches!(close_posture, StrategicPosture::PokeAndScreen { .. }),
        "unfavorable_approach must not pull army out of <= 8-cell close combat, got {close_posture:?}"
    );
}

#[test]
fn lmoth_stage_poke_hysteresis_and_long_range_staging_ring_scaling() {
    let mut world = LmothTestWorld::new(LMOTH_ENDGAME_TICKS * 2 + 4_000, hill_center(), -1);
    world.map_cells = (96, 96);
    let hill = (48 * WORLD_UNITS_PER_CELL, 48 * WORLD_UNITS_PER_CELL);
    world.flags[0].position = hill;
    let long_rifle = world.add_profile(ranged_profile(22));
    world.add_unit_with_def(0, (18, 48), 400, long_rifle);
    world.add_unit_with_def(0, (19, 48), 400, long_rifle);
    world.add_unit_with_def(1, (48, 48), 400, long_rifle);
    world.add_unit_with_def(2, (49, 48), 400, long_rifle);

    let mut gp = GamePlan::new(GameDoctrine::PatientThirdParty, 0, 480);
    gp.active_play_start_tick = Some(0);
    gp.phase = GamePhase::SkirmishAndTrade;

    let t0 = LMOTH_OPENING_STAGE_TICKS + 60;
    let staged = eval_with_game_plan(&world, t0, &BotParams::HARD, &gp);
    match staged {
        StrategicPosture::StageOutsideHill { stage_pos, .. } => {
            let dist =
                mandrake_sim::engine_move::distance2d(stage_pos.0 - hill.0, stage_pos.1 - hill.1);
            assert!(
                dist >= LMOTH_CAPTURE_RADIUS + 10 * WORLD_UNITS_PER_CELL,
                "long-range weapons must push staging ring out beyond default 7-12 cell ring, got {dist}"
            );
        }
        other => panic!("expected StageOutsideHill, got {other:?}"),
    }
    gp.record_posture(staged, t0);

    world.add_unit_with_def(1, (27, 48), 400, long_rifle);
    let entered_poke = eval_with_game_plan(&world, t0 + 60, &BotParams::HARD, &gp);
    assert!(
        matches!(entered_poke, StrategicPosture::PokeAndScreen { .. }),
        "closing enemy within 10 cells should transition to PokeAndScreen, got {entered_poke:?}"
    );
    gp.record_posture(entered_poke, t0 + 60);
    assert_eq!(gp.lmoth_stage_entered_tick, Some(t0));
    assert_eq!(gp.lmoth_stage_poke_entered_tick, Some(t0 + 60));

    world.units[4].position = (
        30 * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
        48 * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
    );
    let stay_poke = eval_with_game_plan(&world, t0 + 120, &BotParams::HARD, &gp);
    assert!(
        matches!(stay_poke, StrategicPosture::PokeAndScreen { .. }),
        "enemy backing off to ~11.5 cells must keep PokeAndScreen instead of oscillating, got {stay_poke:?}"
    );

    world.units[4].position = (
        35 * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
        48 * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
    );
    let back_to_stage = eval_with_game_plan(
        &world,
        t0 + 60 + LMOTH_STAGE_POKE_HOLD_TICKS + 60,
        &BotParams::HARD,
        &gp,
    );
    assert!(
        matches!(back_to_stage, StrategicPosture::StageOutsideHill { .. }),
        "once hold expires and enemy backs beyond 13 cells, should return to StageOutsideHill, got {back_to_stage:?}"
    );
}

#[test]
fn lone_unit_stalled_far_from_goal_reissues_move_while_unit_at_goal_does_not_spam() {
    let mut world = LmothTestWorld::koth(12_000, hill_center(), -1);
    world.add_unit(0, (8, 24), 400);
    world.add_unit(1, (40, 24), 400);

    let mut roles = RoleCache::default();
    let terrain = TerrainGrid::from_world_view(&world);
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let influence = terrain.build_influence(&snapshot.friendly_points, &snapshot.enemy_points);
    let plan = StrategicPlan {
        mode: GameModeKind::KingOfTheHill,
        posture: StrategicPosture::ControlHill {
            hill_pos: hill_center(),
            capture_radius: KOTH_CAPTURE_RADIUS,
            threat_pos: world.units[1].position,
        },
        our_value: 400,
        total_enemy_value: 400,
        active_enemy_teams: 1,
        learned_macro: None,
        recommended_formation: None,
        doctrine: None,
        phase: None,
        updated_tick: 100,
    };

    let mut memory = SquadMemoryState::default();
    let micro_memory = MicroMemoryState::default();

    let initial = issue_squad_tactical_orders_view(
        &mut SquadOrderCtx {
            world: &world,
            encoder: &RecordingEncoder,
            tick: 100,
            bot_net_id: 1,
            params: &BotParams::NORMAL,
            roles: &mut roles,
            plan: &plan,
            snapshot: &snapshot,
            terrain: &terrain,
            influence: &influence,
            micro_memory: &micro_memory,
            memory: &mut memory,
        },
        4,
    );
    assert_eq!(initial.len(), 1, "initial lone-unit move must be issued");

    let before_stale = issue_squad_tactical_orders_view(
        &mut SquadOrderCtx {
            world: &world,
            encoder: &RecordingEncoder,
            tick: 160,
            bot_net_id: 1,
            params: &BotParams::NORMAL,
            roles: &mut roles,
            plan: &plan,
            snapshot: &snapshot,
            terrain: &terrain,
            influence: &influence,
            micro_memory: &micro_memory,
            memory: &mut memory,
        },
        4,
    );
    assert!(
        before_stale.is_empty(),
        "must not re-issue move before staleness window elapses"
    );

    let reissued = issue_squad_tactical_orders_view(
        &mut SquadOrderCtx {
            world: &world,
            encoder: &RecordingEncoder,
            tick: 100 + formation_spacing::STALLED_SQUAD_REISSUE_TICKS,
            bot_net_id: 1,
            params: &BotParams::NORMAL,
            roles: &mut roles,
            plan: &plan,
            snapshot: &snapshot,
            terrain: &terrain,
            influence: &influence,
            micro_memory: &micro_memory,
            memory: &mut memory,
        },
        4,
    );
    assert_eq!(
        reissued.len(),
        1,
        "lone unit stalled far from stationary goal must re-issue move after staleness window"
    );

    let goal = memory.vanguard.last_goal.expect("goal recorded");
    world.units[0].position = goal;
    let snapshot_at_goal = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let at_goal = issue_squad_tactical_orders_view(
        &mut SquadOrderCtx {
            world: &world,
            encoder: &RecordingEncoder,
            tick: 100 + formation_spacing::STALLED_SQUAD_REISSUE_TICKS * 2 + 30,
            bot_net_id: 1,
            params: &BotParams::NORMAL,
            roles: &mut roles,
            plan: &plan,
            snapshot: &snapshot_at_goal,
            terrain: &terrain,
            influence: &influence,
            micro_memory: &micro_memory,
            memory: &mut memory,
        },
        4,
    );
    assert!(
        at_goal.is_empty(),
        "lone unit already standing at goal must not be spammed after staleness window: {at_goal:?}"
    );
}

#[test]
fn ffa_human_target_bias_prefers_healthy_unengaged_human_and_respects_anti_dogpile_guards() {
    use super::snapshot::select_target_enemy_cluster_for_team;

    let build_snap = |world: &LmothTestWorld| {
        let mut roles = RoleCache::default();
        let mut snap = build_world_snapshot_view(world, &mut roles, 0, 0);
        snap.populate_human_enemy_teams(world, &[1]);
        snap
    };

    let mut world = LmothTestWorld::body_count(10_000);
    world.human_teams = vec![2];
    world.add_unit(0, (10, 24), 400);
    world.add_unit(0, (11, 24), 400);
    world.add_unit(1, (25, 24), 400);
    world.add_unit(1, (26, 24), 400);
    world.add_unit(2, (10, 42), 400);
    world.add_unit(2, (11, 42), 400);

    let snap = build_snap(&world);
    let bot_center = snap
        .enemy_clusters
        .iter()
        .find(|c| c.team == 1)
        .unwrap()
        .center;
    let human_center = snap
        .enemy_clusters
        .iter()
        .find(|c| c.team == 2)
        .unwrap()
        .center;

    let (chosen_normal, _) = select_target_enemy_cluster_for_team(&snap, &BotParams::NORMAL, None);
    assert_eq!(
        chosen_normal, human_center,
        "Normal preset (bias=20%) should prefer healthy unengaged human over slightly closer bot"
    );

    let (chosen_easy, _) = select_target_enemy_cluster_for_team(&snap, &BotParams::EASY, None);
    assert_eq!(
        chosen_easy, bot_center,
        "Easy preset (bias=0%) must stay neutral and pick closer bot"
    );

    let mut all_bot_world = LmothTestWorld::body_count(10_000);
    all_bot_world.add_unit(0, (10, 24), 400);
    all_bot_world.add_unit(0, (11, 24), 400);
    all_bot_world.add_unit(1, (25, 24), 400);
    all_bot_world.add_unit(1, (26, 24), 400);
    all_bot_world.add_unit(2, (10, 42), 400);
    all_bot_world.add_unit(2, (11, 42), 400);
    let all_bot_snap = build_snap(&all_bot_world);
    assert!(all_bot_snap.human_enemy_teams.is_empty());
    let (chosen_all_bot, _) =
        select_target_enemy_cluster_for_team(&all_bot_snap, &BotParams::HARD, None);
    assert_eq!(
        chosen_all_bot, bot_center,
        "all-bot arena must stay neutral and pick closer bot"
    );

    let mut wounded_world = LmothTestWorld::body_count(10_000);
    wounded_world.human_teams = vec![2];
    wounded_world.add_unit(0, (10, 24), 400);
    wounded_world.add_unit(0, (11, 24), 400);
    wounded_world.add_unit(1, (25, 24), 400);
    wounded_world.add_unit(1, (26, 24), 400);
    wounded_world.add_unit(2, (10, 42), 300);
    wounded_world.add_unit(2, (11, 42), 300);
    let wounded_snap = build_snap(&wounded_world);
    let wounded_bot_center = wounded_snap
        .enemy_clusters
        .iter()
        .find(|c| c.team == 1)
        .unwrap()
        .center;
    let (chosen_wounded, _) =
        select_target_enemy_cluster_for_team(&wounded_snap, &BotParams::HARD, None);
    assert_eq!(
        chosen_wounded, wounded_bot_center,
        "wounded human (<85% of strongest enemy) must not receive human-target bias"
    );

    let mut brawling_world = LmothTestWorld::body_count(10_000);
    brawling_world.human_teams = vec![2];
    brawling_world.add_unit(0, (10, 24), 400);
    brawling_world.add_unit(0, (11, 24), 400);
    brawling_world.add_unit(1, (25, 24), 400);
    brawling_world.add_unit(1, (26, 24), 400);
    brawling_world.add_unit(2, (10, 42), 400);
    brawling_world.add_unit(2, (11, 42), 400);
    brawling_world.add_unit(3, (14, 42), 400);
    let brawling_snap = build_snap(&brawling_world);
    let brawling_bot_center = brawling_snap
        .enemy_clusters
        .iter()
        .find(|c| c.team == 1)
        .unwrap()
        .center;
    let (chosen_brawling, _) =
        select_target_enemy_cluster_for_team(&brawling_snap, &BotParams::HARD, None);
    assert_eq!(
        chosen_brawling, brawling_bot_center,
        "human cluster already engaged by rival (other_enemy_support > 0) must not get bias"
    );

    let mut close_threat_world = LmothTestWorld::body_count(10_000);
    close_threat_world.human_teams = vec![2];
    close_threat_world.add_unit(0, (10, 10), 400);
    close_threat_world.add_unit(0, (11, 10), 400);
    close_threat_world.add_unit(1, (16, 10), 400);
    close_threat_world.add_unit(1, (17, 10), 400);
    close_threat_world.add_unit(2, (10, 38), 400);
    close_threat_world.add_unit(2, (11, 38), 400);
    let close_snap = build_snap(&close_threat_world);
    let close_bot_center = close_snap
        .enemy_clusters
        .iter()
        .find(|c| c.team == 1)
        .unwrap()
        .center;
    let (chosen_close, _) =
        select_target_enemy_cluster_for_team(&close_snap, &BotParams::HARD, None);
    assert_eq!(
        chosen_close, close_bot_center,
        "much closer immediate bot threat must still beat distant healthy human"
    );
}

#[test]
fn body_count_multi_ffa_patient_hold_does_not_freeze_when_healthy_unengaged_human_in_reach() {
    let mut world = LmothTestWorld::body_count(10_000);
    world.human_teams = vec![3];
    world.add_unit(0, (6, 6), 400);
    world.add_unit(0, (7, 6), 400);
    world.add_unit(1, (30, 30), 400);
    world.add_unit(1, (31, 30), 400);
    world.add_unit(2, (34, 30), 400);
    world.add_unit(2, (35, 30), 400);
    world.add_unit(3, (22, 6), 400);
    world.add_unit(3, (23, 6), 400);

    let mut gp = GamePlan::new(GameDoctrine::PatientThirdParty, 0, 480);
    gp.active_play_start_tick = Some(0);
    gp.last_combat_tick = Some(0);
    gp.phase = GamePhase::SkirmishAndTrade;

    let eval_human = |w: &LmothTestWorld, params: &BotParams| {
        let mut roles = RoleCache::default();
        let terrain = TerrainGrid::from_world_view(w);
        let mut snapshot = build_world_snapshot_view(w, &mut roles, 0, 0);
        snapshot.populate_human_enemy_teams(w, &[1]);
        let influence = terrain.build_influence(&snapshot.friendly_points, &snapshot.enemy_points);
        let mut rng = BotRng::new(42, 1);
        evaluate_strategic_plan_view_with_plan(&mut StrategyEvalCtx {
            world: w,
            tick: 600,
            bot_team: 0,
            params,
            snapshot: &snapshot,
            terrain: &terrain,
            influence: &influence,
            roles: &mut roles,
            policy: &TacticalPolicyNet::TRAINED_V3,
            game_plan: Some(&gp),
            rng: &mut rng,
        })
        .posture
    };

    let normal_posture = eval_human(&world, &BotParams::NORMAL);
    assert!(
        matches!(normal_posture, StrategicPosture::Advance { .. }),
        "comparable bot with healthy unengaged human in reach must advance instead of freezing in HoldHighGround, got {normal_posture:?}"
    );

    world.human_teams.clear();
    let all_bot_posture = eval_human(&world, &BotParams::NORMAL);
    assert!(
        matches!(all_bot_posture, StrategicPosture::HoldHighGround { .. }),
        "all-bot brawl must still trigger patient HoldHighGround, got {all_bot_posture:?}"
    );
}
