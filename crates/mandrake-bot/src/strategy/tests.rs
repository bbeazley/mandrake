use super::*;
use crate::micro::MicroMemoryState;
use crate::roles::{UnitProfile, default_melee_profile};
use crate::terrain::MediaDepth;
use crate::world::{
    BotCommandEncoder, BotPlayerInfo, CellTerrainSample, ObjectiveFlagView, ProjectileFlightView,
    UnitView,
};
use mandrake_rec::CommandPacket;

#[derive(Clone)]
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
        squad_memory: None,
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
            squad_memory: None,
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
    eval_with_plan_and_memory(world, tick, params, game_plan, None).posture
}

fn eval_with_plan_and_memory(
    world: &LmothTestWorld,
    tick: u32,
    params: &BotParams,
    game_plan: &GamePlan,
    squad_memory: Option<&SquadMemoryState>,
) -> StrategicPlan {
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
        squad_memory,
        rng: &mut rng,
    })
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
    let mut mem = SquadMemoryState::default();

    let t0 = LMOTH_OPENING_STAGE_TICKS + 60;
    let initial_plan = eval_with_plan_and_memory(&world, t0, &BotParams::HARD, &gp, Some(&mem));
    assert!(
        matches!(
            initial_plan.posture,
            StrategicPosture::StageOutsideHill { .. }
        ),
        "expected initial StageOutsideHill with 2 rivals inside watch radius, got {:?}",
        initial_plan.posture
    );
    mem.record_allocation(initial_plan.allocation.as_ref().unwrap(), t0);
    assert_eq!(
        mem.vanguard.last_task_key.map(|k| k.kind),
        Some(SquadTaskKind::StageHighGround)
    );

    world.units[3].position = (
        36 * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
        24 * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
    );
    let border_plan =
        eval_with_plan_and_memory(&world, t0 + 360, &BotParams::HARD, &gp, Some(&mem));
    assert!(
        matches!(
            border_plan.posture,
            StrategicPosture::StageOutsideHill { .. }
        ),
        "wider exit hysteresis + universal task inertia must keep bot staged instead of yo-yoing, got {:?}",
        border_plan.posture
    );

    world.units[2].position = (44 * WORLD_UNITS_PER_CELL, 8 * WORLD_UNITS_PER_CELL);
    world.units[3].position = (44 * WORLD_UNITS_PER_CELL, 40 * WORLD_UNITS_PER_CELL);
    let after_clear =
        eval_with_plan_and_memory(&world, t0 + 420, &BotParams::HARD, &gp, Some(&mem)).posture;
    assert!(
        matches!(after_clear, StrategicPosture::ControlHill { .. }),
        "expected clean transition to ControlHill once rivals clear hill, got {after_clear:?}"
    );

    let mut endgame_world = LmothTestWorld::new(LMOTH_ENDGAME_TICKS - 100, hill_center(), -1);
    endgame_world.add_unit(0, (4, 24), 400);
    endgame_world.add_unit(1, (24, 24), 400);
    endgame_world.add_unit(2, (25, 24), 400);
    let endgame_posture =
        eval_with_plan_and_memory(&endgame_world, t0 + 60, &BotParams::HARD, &gp, Some(&mem))
            .posture;
    assert!(
        matches!(endgame_posture, StrategicPosture::CommitHill { .. }),
        "endgame must immediately override staging task inertia, got {endgame_posture:?}"
    );

    let mut held_world = LmothTestWorld::new(LMOTH_ENDGAME_TICKS * 2 + 4_000, hill_center(), 0);
    held_world.add_unit(0, (24, 24), 400);
    held_world.add_unit(1, (44, 8), 400);
    held_world.add_unit(2, (44, 40), 400);
    let held_posture =
        eval_with_plan_and_memory(&held_world, t0 + 60, &BotParams::HARD, &gp, Some(&mem)).posture;
    assert!(
        matches!(held_posture, StrategicPosture::ControlHill { .. }),
        "holding the hill must immediately override staging task inertia, got {held_posture:?}"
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
        squad_memory: None,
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
        squad_memory: None,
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
    let mut mem = SquadMemoryState::default();
    mem.vanguard.last_task_key = Some(TaskKey::for_cluster(
        SquadTaskKind::AttackCluster,
        1,
        0,
        CLUSTER_AXIS_DIRECT,
    ));
    mem.vanguard.task_entered_tick = 300;
    mem.vanguard_flank.last_task_key = Some(TaskKey::for_cluster(
        SquadTaskKind::AttackCluster,
        1,
        0,
        CLUSTER_AXIS_FLANK,
    ));
    mem.vanguard_flank.task_entered_tick = 300;

    let during_hold =
        eval_with_plan_and_memory(&world, 420, &BotParams::HARD, &gp, Some(&mem)).posture;
    assert!(
        matches!(
            during_hold,
            StrategicPosture::FlankAttack { .. } | StrategicPosture::Advance { .. }
        ),
        "committed FlankAttack task inertia must not bounce back to PokeAndScreen, got {during_hold:?}"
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
    let mut mem = SquadMemoryState::default();

    let t0 = LMOTH_OPENING_STAGE_TICKS + 60;
    let staged_plan = eval_with_plan_and_memory(&world, t0, &BotParams::HARD, &gp, Some(&mem));
    match staged_plan.posture {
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
    mem.record_allocation(staged_plan.allocation.as_ref().unwrap(), t0);

    world.add_unit_with_def(1, (27, 48), 400, long_rifle);
    let poke_plan = eval_with_plan_and_memory(&world, t0 + 60, &BotParams::HARD, &gp, Some(&mem));
    assert!(
        matches!(
            poke_plan.posture,
            StrategicPosture::PokeAndScreen { .. } | StrategicPosture::Advance { .. }
        ),
        "closing enemy within 10 cells should transition to active combat, got {:?}",
        poke_plan.posture
    );
    mem.record_allocation(poke_plan.allocation.as_ref().unwrap(), t0 + 60);
    let engaged_key = mem.ranged.last_task_key;
    assert!(engaged_key.is_some());

    world.units[4].position = (
        30 * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
        48 * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
    );
    let stay_plan = eval_with_plan_and_memory(&world, t0 + 120, &BotParams::HARD, &gp, Some(&mem));
    assert_eq!(
        stay_plan
            .allocation
            .as_ref()
            .and_then(|a| a.assignments.first().map(|s| s.task.key)),
        engaged_key,
        "enemy backing off slightly to ~11.5 cells must retain task via universal inertia instead of oscillating"
    );

    world.units.pop();
    let back_to_stage =
        eval_with_plan_and_memory(&world, t0 + 300, &BotParams::HARD, &gp, Some(&mem)).posture;
    assert!(
        matches!(back_to_stage, StrategicPosture::StageOutsideHill { .. }),
        "once closing threat withdraws to the distant hill brawl, should return to StageOutsideHill, got {back_to_stage:?}"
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
        allocation: None,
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
            squad_memory: None,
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

#[derive(Clone, Copy)]
struct TerrainBox {
    min_cell: (i32, i32),
    max_cell: (i32, i32),
    ground_z: i32,
    walkable_halves: u8,
    media: MediaDepth,
}

struct V4TestWorld {
    tick: u32,
    game_type: i16,
    game_state: i16,
    game_timer: i32,
    game_time: i32,
    map_cells: (i32, i32),
    has_cells: bool,
    has_heights: bool,
    units: Vec<UnitView>,
    flags: Vec<ObjectiveFlagView>,
    goal_zones: Vec<(i16, [i32; 4])>,
    profiles: Vec<UnitProfile>,
    terrain_boxes: Vec<TerrainBox>,
    human_teams: Vec<i16>,
}

impl V4TestWorld {
    fn new(game_type: i16) -> Self {
        Self {
            tick: 300,
            game_type,
            game_state: 2,
            game_timer: 12_000,
            game_time: 18_000,
            map_cells: (48, 48),
            has_cells: false,
            has_heights: false,
            units: Vec::new(),
            flags: Vec::new(),
            goal_zones: Vec::new(),
            profiles: vec![default_melee_profile()],
            terrain_boxes: Vec::new(),
            human_teams: Vec::new(),
        }
    }

    fn cell_center(cx: i32, cy: i32) -> (i32, i32) {
        (
            cx * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
            cy * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
        )
    }

    fn add_profile(&mut self, profile: UnitProfile) -> usize {
        let idx = self.profiles.len();
        self.profiles.push(profile);
        idx
    }

    fn add_unit_ext(
        &mut self,
        team: i16,
        cell_pos: (i32, i32),
        def: usize,
        health: i32,
        is_vip: bool,
        is_prey: bool,
    ) -> usize {
        let slot = self.units.len();
        let pos = Self::cell_center(cell_pos.0, cell_pos.1);
        let z = self.sample_ground_z(pos);
        self.units.push(UnitView {
            slot,
            id: (slot + 1) as u16,
            definition: def,
            player_index: team.max(0),
            team,
            position: pos,
            z,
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
            auto_engage_range: 2 * WORLD_UNITS_PER_CELL,
            is_vip,
            is_prey,
        });
        slot
    }

    fn add_unit(&mut self, team: i16, cell_pos: (i32, i32), def: usize) -> usize {
        self.add_unit_ext(team, cell_pos, def, 400, false, false)
    }

    fn add_flag(&mut self, cell_pos: (i32, i32), holder_team: i16, original_team: i16) {
        self.flags.push(ObjectiveFlagView {
            position: Self::cell_center(cell_pos.0, cell_pos.1),
            holder_team,
            original_team,
            is_movable_ball: false,
            object_index: -1,
            object_identifier: 0,
            touched_mask: 0,
        });
    }

    fn add_ball(
        &mut self,
        cell_pos: (i32, i32),
        holder_team: i16,
        original_team: i16,
        obj_id: i16,
    ) {
        self.flags.push(ObjectiveFlagView {
            position: Self::cell_center(cell_pos.0, cell_pos.1),
            holder_team,
            original_team,
            is_movable_ball: true,
            object_index: obj_id,
            object_identifier: obj_id,
            touched_mask: 0,
        });
    }

    fn cell_box_at(&self, cx: i32, cy: i32) -> Option<TerrainBox> {
        self.terrain_boxes.iter().rev().copied().find(|b| {
            cx >= b.min_cell.0 && cx <= b.max_cell.0 && cy >= b.min_cell.1 && cy <= b.max_cell.1
        })
    }
}

impl BotWorldView for V4TestWorld {
    fn current_tick(&self) -> u32 {
        self.tick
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
        self.game_state
    }

    fn game_timer(&self) -> i32 {
        self.game_timer
    }

    fn game_time(&self) -> i32 {
        self.game_time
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
        team_a >= 0 && team_a == team_b
    }

    fn map_cells(&self) -> (i32, i32) {
        self.map_cells
    }

    fn has_terrain_cells(&self) -> bool {
        self.has_cells
    }

    fn has_terrain_heights(&self) -> bool {
        self.has_heights
    }

    fn sample_cell_terrain(&self, cx: i32, cy: i32) -> CellTerrainSample {
        if let Some(b) = self.cell_box_at(cx, cy) {
            CellTerrainSample {
                ground_z: b.ground_z,
                walkable_halves: b.walkable_halves,
                media: b.media,
                killed: false,
            }
        } else {
            CellTerrainSample::default()
        }
    }

    fn sample_ground_z(&self, pos: (i32, i32)) -> i32 {
        let cx = pos.0.div_euclid(WORLD_UNITS_PER_CELL);
        let cy = pos.1.div_euclid(WORLD_UNITS_PER_CELL);
        self.cell_box_at(cx, cy).map_or(0, |b| b.ground_z)
    }

    fn is_point_wet_for_explosives(&self, pos: (i32, i32)) -> bool {
        let cx = pos.0.div_euclid(WORLD_UNITS_PER_CELL);
        let cy = pos.1.div_euclid(WORLD_UNITS_PER_CELL);
        self.cell_box_at(cx, cy)
            .is_some_and(|b| b.media != MediaDepth::Dry)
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

    fn goal_zone_for_team(&self, team: i16) -> Option<[i32; 4]> {
        self.goal_zones
            .iter()
            .find_map(|&(t, z)| (t == team).then_some(z))
    }
}

fn dwarf_artillery_profile(range_cells: i32, duds_in_water: bool) -> UnitProfile {
    UnitProfile {
        role: UnitRole::ExplosiveArtillery,
        min_range: 2 * WORLD_UNITS_PER_CELL,
        max_range: range_cells * WORLD_UNITS_PER_CELL,
        blast_radius: 2 * WORLD_UNITS_PER_CELL + 256,
        unit_weight: 300,
        base_speed: 14,
        attack_recovery_ticks: 45,
        duds_in_water,
        flat_trajectory_explosive: false,
        ..default_melee_profile()
    }
}

fn emit_for_world(
    world: &V4TestWorld,
    params: &BotParams,
    game_plan: Option<&GamePlan>,
) -> Vec<SquadTask> {
    let mut roles = RoleCache::default();
    let terrain = TerrainGrid::from_world_view(world);
    let mut snapshot = build_world_snapshot_view(world, &mut roles, 0, 0);
    snapshot.populate_human_enemy_teams(world, &[1]);
    let influence = terrain.build_influence(&snapshot.friendly_points, &snapshot.enemy_points);
    emit_candidate_tasks_view(&TaskEmitCtx {
        world,
        tick: world.tick,
        bot_team: 0,
        params,
        snapshot: &snapshot,
        terrain: &terrain,
        influence: &influence,
        game_plan,
    })
}

#[test]
fn candidate_task_emission_covers_all_thirteen_modes_with_unique_valid_keys() {
    let all_modes = [
        GAME_TYPE_BODY_COUNT,
        GAME_TYPE_STEAL_THE_BACON,
        GAME_TYPE_LAST_MAN_ON_THE_HILL,
        GAME_TYPE_SCAVENGER_HUNT,
        GAME_TYPE_FLAG_RALLY,
        GAME_TYPE_CAPTURE_THE_FLAG,
        GAME_TYPE_BALLS_ON_PARADE,
        GAME_TYPE_TERRITORIES,
        GAME_TYPE_CAPTURES,
        GAME_TYPE_KING_OF_THE_HILL,
        GAME_TYPE_STAMPEDE,
        GAME_TYPE_ASSASSIN,
        GAME_TYPE_HUNTING,
    ];

    for game_type in all_modes {
        let mut world = V4TestWorld::new(game_type);
        let archer = world.add_profile(ranged_profile(14));
        for i in 0..4 {
            world.add_unit(0, (10 + i, 24), 0);
        }
        world.add_unit(0, (9, 23), archer);
        world.add_unit(0, (9, 25), archer);
        world.add_unit(1, (34, 24), 0);
        world.add_unit(1, (35, 24), archer);

        match game_type {
            GAME_TYPE_BODY_COUNT => {}
            GAME_TYPE_STEAL_THE_BACON => {
                world.add_ball((24, 24), -1, -1, 41);
            }
            GAME_TYPE_LAST_MAN_ON_THE_HILL | GAME_TYPE_KING_OF_THE_HILL => {
                world.add_flag((24, 24), -1, -1);
            }
            GAME_TYPE_SCAVENGER_HUNT | GAME_TYPE_FLAG_RALLY => {
                world.add_flag((20, 24), -1, -1);
                world.flags[0].touched_mask = 1;
                world.add_flag((28, 24), -1, -1);
            }
            GAME_TYPE_CAPTURE_THE_FLAG => {
                world.add_flag((8, 24), 0, 0);
                world.add_flag((40, 24), 1, 1);
            }
            GAME_TYPE_BALLS_ON_PARADE => {
                world.goal_zones.push((
                    0,
                    [
                        6 * WORLD_UNITS_PER_CELL,
                        22 * WORLD_UNITS_PER_CELL,
                        10 * WORLD_UNITS_PER_CELL,
                        26 * WORLD_UNITS_PER_CELL,
                    ],
                ));
                world.add_ball((18, 24), -1, 0, 51);
                world.add_ball((38, 24), -1, 1, 52);
            }
            GAME_TYPE_TERRITORIES => {
                world.add_flag((16, 24), 0, -1);
                world.add_flag((24, 24), -1, -1);
                world.add_flag((32, 24), 1, -1);
            }
            GAME_TYPE_CAPTURES => {
                world.goal_zones.push((
                    0,
                    [
                        6 * WORLD_UNITS_PER_CELL,
                        22 * WORLD_UNITS_PER_CELL,
                        10 * WORLD_UNITS_PER_CELL,
                        26 * WORLD_UNITS_PER_CELL,
                    ],
                ));
                world.add_ball((24, 20), -1, -1, 61);
                world.add_ball((10, 24), 0, -1, 62);
                world.units[0].position = world.flags[1].position;
            }
            GAME_TYPE_STAMPEDE => {
                world.units[0].is_vip = true;
                world.add_flag((30, 24), -1, -1);
            }
            GAME_TYPE_ASSASSIN => {
                world.add_unit_ext(0, (8, 24), 0, 400, true, false);
                world.add_unit_ext(1, (36, 24), 0, 400, true, false);
            }
            GAME_TYPE_HUNTING => {
                world.add_unit_ext(-1, (22, 18), 0, 250, false, true);
                world.add_unit_ext(-1, (23, 18), 0, 250, false, true);
            }
            _ => unreachable!(),
        }

        let tasks = emit_for_world(&world, &BotParams::HARD, None);
        assert!(
            !tasks.is_empty(),
            "mode {game_type} must emit non-empty candidate tasks"
        );
        let mut seen_keys = std::collections::BTreeSet::new();
        for task in &tasks {
            assert!(
                (0..=1_000).contains(&task.base_urgency),
                "mode {game_type} urgency out of bounds: {task:?}"
            );
            assert!(
                task.saturation_value > 0,
                "mode {game_type} saturation_value must be positive: {task:?}"
            );
            assert!(
                seen_keys.insert(task.key),
                "mode {game_type} emitted duplicate TaskKey {:?}",
                task.key
            );
        }

        match game_type {
            GAME_TYPE_BODY_COUNT => {
                assert!(tasks.iter().any(|t| t.kind == SquadTaskKind::AttackCluster));
                assert!(
                    tasks
                        .iter()
                        .any(|t| t.kind == SquadTaskKind::PerchOverwatch)
                );
                assert!(tasks.iter().any(|t| t.kind == SquadTaskKind::ScreenBetween));
            }
            GAME_TYPE_STEAL_THE_BACON => {
                assert!(tasks.iter().any(|t| {
                    t.kind == SquadTaskKind::FetchObject && t.pickup_object == Some((41, 41))
                }));
            }
            GAME_TYPE_LAST_MAN_ON_THE_HILL => {
                assert!(tasks.iter().any(|t| t.kind == SquadTaskKind::HoldZone));
                assert!(
                    tasks
                        .iter()
                        .any(|t| t.kind == SquadTaskKind::StageHighGround)
                );
            }
            GAME_TYPE_SCAVENGER_HUNT | GAME_TYPE_FLAG_RALLY => {
                let untouched_pos = world.flags[1].position;
                assert!(tasks.iter().any(|t| {
                    t.kind == SquadTaskKind::FetchObject && t.goal_pos == untouched_pos
                }));
                assert!(!tasks.iter().any(|t| {
                    t.kind == SquadTaskKind::FetchObject && t.goal_pos == world.flags[0].position
                }));
            }
            GAME_TYPE_CAPTURE_THE_FLAG => {
                assert!(tasks.iter().any(|t| t.kind == SquadTaskKind::HoldZone));
                assert!(tasks.iter().any(|t| t.kind == SquadTaskKind::FetchObject));
            }
            GAME_TYPE_BALLS_ON_PARADE => {
                assert!(tasks.iter().any(|t| t.kind == SquadTaskKind::HoldZone));
                assert!(
                    tasks
                        .iter()
                        .filter(|t| t.kind == SquadTaskKind::FetchObject)
                        .count()
                        >= 2
                );
            }
            GAME_TYPE_TERRITORIES => {
                assert_eq!(
                    tasks
                        .iter()
                        .filter(|t| t.kind == SquadTaskKind::HoldZone)
                        .count(),
                    3
                );
            }
            GAME_TYPE_CAPTURES => {
                assert!(tasks.iter().any(|t| t.kind == SquadTaskKind::HoldZone));
                assert!(tasks.iter().any(|t| t.kind == SquadTaskKind::FetchObject));
                assert!(tasks.iter().any(|t| t.kind == SquadTaskKind::EscortTarget));
            }
            GAME_TYPE_KING_OF_THE_HILL => {
                assert!(tasks.iter().any(|t| t.kind == SquadTaskKind::HoldZone));
            }
            GAME_TYPE_STAMPEDE => {
                assert!(tasks.iter().any(|t| t.kind == SquadTaskKind::EscortTarget));
                assert!(tasks.iter().any(|t| t.kind == SquadTaskKind::ScreenBetween));
            }
            GAME_TYPE_ASSASSIN => {
                assert!(tasks.iter().any(|t| t.kind == SquadTaskKind::RetreatSafe));
                assert!(tasks.iter().any(|t| t.kind == SquadTaskKind::ScreenBetween));
                assert!(tasks.iter().any(|t| {
                    t.kind == SquadTaskKind::AttackCluster
                        && t.goal_pos == V4TestWorld::cell_center(36, 24)
                }));
            }
            GAME_TYPE_HUNTING => {
                assert!(tasks.iter().any(|t| {
                    t.kind == SquadTaskKind::AttackCluster && t.target_team.is_none()
                }));
            }
            _ => unreachable!(),
        }
    }

    let mut dark_world = V4TestWorld::new(GAME_TYPE_BODY_COUNT);
    dark_world.add_unit(0, (24, 24), 0);
    let roam_tasks = emit_for_world(&dark_world, &BotParams::NORMAL, None);
    assert!(
        roam_tasks
            .iter()
            .all(|t| t.kind == SquadTaskKind::RoamExplore),
        "empty-enemy Body Count must emit deterministic RoamExplore fallback, got {roam_tasks:?}"
    );
}

#[test]
fn clock_urgency_ramps_monotonically_and_task_keys_stay_stable_under_motion() {
    let mut lmoth = V4TestWorld::new(GAME_TYPE_LAST_MAN_ON_THE_HILL);
    lmoth.game_time = 18_000;
    lmoth.add_flag((24, 24), -1, -1);
    lmoth.add_unit(0, (10, 24), 0);
    lmoth.add_unit(1, (24, 24), 0);
    lmoth.add_unit(2, (25, 24), 0);

    let timers = [18_000, 12_000, 6_750, 4_500, 2_250, 500, 0];
    let mut prev_clock = -1;
    let mut prev_hold_urgency = -1;
    for timer in timers {
        lmoth.game_timer = timer;
        let pct = compute_clock_urgency_pct(&lmoth);
        assert!(
            pct >= prev_clock && (0..=100).contains(&pct),
            "clock urgency must be non-decreasing across countdown: prev={prev_clock}, cur={pct} at timer={timer}"
        );
        prev_clock = pct;

        let tasks = emit_for_world(&lmoth, &BotParams::NORMAL, None);
        let hold = tasks
            .iter()
            .find(|t| t.kind == SquadTaskKind::HoldZone)
            .expect("LMOTH HoldZone task");
        assert!(
            hold.base_urgency >= prev_hold_urgency,
            "LMOTH HoldZone urgency must ramp monotonically: prev={prev_hold_urgency}, cur={} at timer={timer}",
            hold.base_urgency
        );
        prev_hold_urgency = hold.base_urgency;
    }
    assert_eq!(prev_clock, 100);
    assert_eq!(prev_hold_urgency, 1_000);

    let mut stb = V4TestWorld::new(GAME_TYPE_STEAL_THE_BACON);
    stb.add_unit(0, (8, 24), 0);
    let enemy_slot = stb.add_unit(1, (20, 20), 0);
    stb.add_ball((26, 22), -1, -1, 99);

    let tasks_t0 = emit_for_world(&stb, &BotParams::HARD, None);
    let fetch_t0 = tasks_t0
        .iter()
        .find(|t| t.kind == SquadTaskKind::FetchObject)
        .expect("bacon FetchObject")
        .key;
    let atk_t0 = tasks_t0
        .iter()
        .find(|t| {
            t.kind == SquadTaskKind::AttackCluster && t.goal_pos == stb.units[enemy_slot].position
        })
        .expect("direct AttackCluster")
        .key;

    stb.tick = 320;
    stb.flags[0].position = V4TestWorld::cell_center(31, 27);
    stb.units[enemy_slot].position = V4TestWorld::cell_center(25, 23);
    let tasks_t1 = emit_for_world(&stb, &BotParams::HARD, None);
    let fetch_t1 = tasks_t1
        .iter()
        .find(|t| t.kind == SquadTaskKind::FetchObject)
        .expect("moved bacon FetchObject")
        .key;
    let atk_t1 = tasks_t1
        .iter()
        .find(|t| {
            t.kind == SquadTaskKind::AttackCluster && t.goal_pos == stb.units[enemy_slot].position
        })
        .expect("moved direct AttackCluster")
        .key;

    assert_eq!(
        fetch_t0, fetch_t1,
        "movable ball TaskKey must remain stable as ball moves"
    );
    assert_eq!(
        atk_t0, atk_t1,
        "enemy cluster TaskKey must remain stable across tile boundaries"
    );
}

#[test]
fn build_squad_groups_partitions_vanguard_wings_support_splits_and_special_roles() {
    let mut world = V4TestWorld::new(GAME_TYPE_CAPTURE_THE_FLAG);
    let archer = world.add_profile(ranged_profile(15));
    let dwarf = world.add_profile(dwarf_artillery_profile(10, true));
    let healer = world.add_profile(UnitProfile {
        role: UnitRole::HealerSupport,
        unit_weight: 350,
        ..default_melee_profile()
    });
    let det = world.add_profile(UnitProfile {
        role: UnitRole::Detonator,
        blast_radius: 3 * WORLD_UNITS_PER_CELL,
        ..default_melee_profile()
    });

    for i in 0..5 {
        world.add_unit(0, (10 + i, 20), 0);
    }
    for i in 0..3 {
        world.add_unit(0, (8 + i, 22), archer);
    }
    world.add_unit(0, (7, 23), dwarf);
    world.add_unit(0, (8, 23), dwarf);
    world.add_unit(0, (7, 24), healer);
    world.add_unit(0, (12, 18), det);
    world.add_unit(1, (32, 20), dwarf);

    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let groups = build_squad_groups_view(&mut SquadGroupBuildCtx {
        world: &world,
        roles: &mut roles,
        snapshot: &snapshot,
        params: &BotParams::HARD,
        split_support_groups: true,
        exclude_active_melee_swings: true,
    });

    let has_slot = |slot: SquadSlot| groups.iter().any(|g| g.slot == slot);
    assert!(has_slot(SquadSlot::VanguardCenter));
    assert!(has_slot(SquadSlot::VanguardFlank));
    assert!(has_slot(SquadSlot::VanguardScout));
    assert!(has_slot(SquadSlot::RangedMain));
    assert!(has_slot(SquadSlot::RangedSecondary));
    assert!(has_slot(SquadSlot::ArtilleryMain));
    assert!(has_slot(SquadSlot::ArtillerySecondary));
    assert!(has_slot(SquadSlot::HealerSupport));
    assert!(has_slot(SquadSlot::DetonatorStrike));

    let art = groups
        .iter()
        .find(|g| g.slot == SquadSlot::ArtilleryMain)
        .unwrap();
    assert!(art.duds_in_water);
    assert_eq!(art.duds_in_water_pct, 100);
    assert!(art.high_arc);
}

#[test]
fn lookahead_prefers_elevated_clear_ballistic_los_over_ridge_blocked_perch() {
    let mut world = V4TestWorld::new(GAME_TYPE_BODY_COUNT);
    world.has_cells = true;
    world.has_heights = true;
    world.terrain_boxes.push(TerrainBox {
        min_cell: (17, 20),
        max_cell: (19, 28),
        ground_z: 700,
        walkable_halves: 2,
        media: MediaDepth::Dry,
    });
    world.terrain_boxes.push(TerrainBox {
        min_cell: (22, 11),
        max_cell: (26, 15),
        ground_z: 600,
        walkable_halves: 2,
        media: MediaDepth::Dry,
    });

    let mut fast_archer = ranged_profile(14);
    fast_archer.base_speed = 32;
    let archer = world.add_profile(fast_archer);
    let a0 = world.add_unit(0, (14, 14), archer);
    let a1 = world.add_unit(0, (15, 14), archer);
    world.add_unit(1, (24, 24), 0);
    world.add_unit(1, (25, 24), 0);

    let mut roles = RoleCache::default();
    let terrain = TerrainGrid::from_world_view(&world);
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let influence = terrain.build_influence(&snapshot.friendly_points, &snapshot.enemy_points);
    let squad =
        build_squad_group_from_units_view(&world, &mut roles, SquadSlot::RangedMain, &[a0, a1])
            .expect("archer squad");

    let enemy_pos = V4TestWorld::cell_center(24, 24);
    let blocked_low_task = SquadTask {
        key: TaskKey::new(SquadTaskKind::PerchOverwatch, 1),
        kind: SquadTaskKind::PerchOverwatch,
        goal_pos: V4TestWorld::cell_center(13, 24),
        facing_pos: enemy_pos,
        zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
        pickup_object: None,
        base_urgency: 650,
        saturation_value: 600,
        min_assignees: 0,
        max_assignees: 2,
        tight_ring: false,
        forbid_kiting_exit: false,
        target_team: Some(1),
    };
    let elevated_clear_task = SquadTask {
        key: TaskKey::new(SquadTaskKind::PerchOverwatch, 2),
        kind: SquadTaskKind::PerchOverwatch,
        goal_pos: V4TestWorld::cell_center(24, 13),
        facing_pos: enemy_pos,
        zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
        pickup_object: None,
        base_urgency: 650,
        saturation_value: 600,
        min_assignees: 0,
        max_assignees: 2,
        tight_ring: false,
        forbid_kiting_exit: false,
        target_team: Some(1),
    };

    let mut ctx = LookaheadCtx {
        world: &world,
        tick: world.tick,
        bot_team: 0,
        params: &BotParams::HARD,
        snapshot: &snapshot,
        terrain: &terrain,
        influence: &influence,
        roles: &mut roles,
        game_plan: None,
    };
    let blocked_out = evaluate_squad_task_lookahead_view(&mut ctx, &squad, &blocked_low_task);
    let clear_out = evaluate_squad_task_lookahead_view(&mut ctx, &squad, &elevated_clear_task);

    assert!(!blocked_out.has_clear_los);
    assert_eq!(blocked_out.expected_damage_dealt, 0);
    assert!(clear_out.has_clear_los);
    assert!(clear_out.projected_elev_delta >= 500);
    assert!(clear_out.expected_damage_dealt > 0);
    assert!(clear_out.net_trade_score > blocked_out.net_trade_score + 150);
}

#[test]
fn lookahead_zeros_explosive_damage_and_penalizes_wet_duds_while_allowing_bows() {
    let mut world = V4TestWorld::new(GAME_TYPE_BODY_COUNT);
    world.has_cells = true;
    world.terrain_boxes.push(TerrainBox {
        min_cell: (20, 22),
        max_cell: (24, 26),
        ground_z: -20,
        walkable_halves: 2,
        media: MediaDepth::Shallow,
    });

    let dwarf_def = world.add_profile(dwarf_artillery_profile(11, true));
    let bow_def = world.add_profile(ranged_profile(12));
    let d0 = world.add_unit(0, (14, 24), dwarf_def);
    let b0 = world.add_unit(0, (14, 25), bow_def);
    world.add_unit(1, (22, 24), 0);
    world.add_unit(2, (14, 16), 0);

    let mut roles = RoleCache::default();
    let terrain = TerrainGrid::from_world_view(&world);
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let influence = terrain.build_influence(&snapshot.friendly_points, &snapshot.enemy_points);

    let dwarf_squad =
        build_squad_group_from_units_view(&world, &mut roles, SquadSlot::ArtilleryMain, &[d0])
            .unwrap();
    let bow_squad =
        build_squad_group_from_units_view(&world, &mut roles, SquadSlot::RangedMain, &[b0])
            .unwrap();

    let wet_target_pos = V4TestWorld::cell_center(22, 24);
    let dry_target_pos = V4TestWorld::cell_center(14, 16);
    let attack_wet = SquadTask {
        key: TaskKey::for_cluster(SquadTaskKind::PerchOverwatch, 1, 0, 0),
        kind: SquadTaskKind::PerchOverwatch,
        goal_pos: dwarf_squad.center,
        facing_pos: wet_target_pos,
        zone_radius_wu: 2 * WORLD_UNITS_PER_CELL,
        pickup_object: None,
        base_urgency: 700,
        saturation_value: 400,
        min_assignees: 0,
        max_assignees: 2,
        tight_ring: false,
        forbid_kiting_exit: false,
        target_team: Some(1),
    };

    let mut wet_only_world = V4TestWorld::new(GAME_TYPE_BODY_COUNT);
    wet_only_world.has_cells = true;
    wet_only_world.terrain_boxes = world.terrain_boxes.clone();
    let wd = wet_only_world.add_profile(dwarf_artillery_profile(11, true));
    let wb = wet_only_world.add_profile(ranged_profile(12));
    let wd_slot = wet_only_world.add_unit(0, (14, 24), wd);
    let wb_slot = wet_only_world.add_unit(0, (14, 25), wb);
    wet_only_world.add_unit(1, (22, 24), 0);

    let mut wet_roles = RoleCache::default();
    let wet_terrain = TerrainGrid::from_world_view(&wet_only_world);
    let wet_snap = build_world_snapshot_view(&wet_only_world, &mut wet_roles, 0, 0);
    let wet_inf = wet_terrain.build_influence(&wet_snap.friendly_points, &wet_snap.enemy_points);
    let wet_dwarf = build_squad_group_from_units_view(
        &wet_only_world,
        &mut wet_roles,
        SquadSlot::ArtilleryMain,
        &[wd_slot],
    )
    .unwrap();
    let wet_bow = build_squad_group_from_units_view(
        &wet_only_world,
        &mut wet_roles,
        SquadSlot::RangedMain,
        &[wb_slot],
    )
    .unwrap();

    let mut wet_ctx = LookaheadCtx {
        world: &wet_only_world,
        tick: 300,
        bot_team: 0,
        params: &BotParams::NORMAL,
        snapshot: &wet_snap,
        terrain: &wet_terrain,
        influence: &wet_inf,
        roles: &mut wet_roles,
        game_plan: None,
    };
    let dwarf_wet_out = evaluate_squad_task_lookahead_view(&mut wet_ctx, &wet_dwarf, &attack_wet);
    let bow_wet_out = evaluate_squad_task_lookahead_view(&mut wet_ctx, &wet_bow, &attack_wet);

    assert!(dwarf_wet_out.target_is_wet_for_explosives);
    assert_eq!(dwarf_wet_out.expected_damage_dealt, 0);
    assert!(dwarf_wet_out.wet_dud_penalty > 0);
    assert!(dwarf_wet_out.net_trade_score < 0);
    assert!(
        bow_wet_out.expected_damage_dealt > 0,
        "non-dud bow squad must still deal positive damage to targets in shallow water"
    );

    let attack_dry = SquadTask {
        facing_pos: dry_target_pos,
        target_team: Some(2),
        ..attack_wet
    };
    let mut mixed_ctx = LookaheadCtx {
        world: &world,
        tick: 300,
        bot_team: 0,
        params: &BotParams::NORMAL,
        snapshot: &snapshot,
        terrain: &terrain,
        influence: &influence,
        roles: &mut roles,
        game_plan: None,
    };
    let dwarf_dry_out =
        evaluate_squad_task_lookahead_view(&mut mixed_ctx, &dwarf_squad, &attack_dry);
    let _ = bow_squad;
    assert!(dwarf_dry_out.expected_damage_dealt > 0);
    assert!(dwarf_dry_out.net_trade_score > dwarf_wet_out.net_trade_score + 200);
}

#[test]
fn lookahead_penalizes_unreturned_bow_poke_on_held_hill_and_prefers_counter_or_retreat() {
    let mut world = V4TestWorld::new(GAME_TYPE_KING_OF_THE_HILL);
    let hill_pos = V4TestWorld::cell_center(24, 24);
    world.add_flag((24, 24), 0, -1);
    let bow = world.add_profile(ranged_profile(16));
    let w0 = world.add_unit(0, (24, 24), 0);
    let w1 = world.add_unit(0, (24, 25), 0);
    world.add_unit(1, (36, 24), bow);
    world.add_unit(1, (36, 25), bow);

    let mut roles = RoleCache::default();
    let terrain = TerrainGrid::from_world_view(&world);
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let influence = terrain.build_influence(&snapshot.friendly_points, &snapshot.enemy_points);
    let vanguard =
        build_squad_group_from_units_view(&world, &mut roles, SquadSlot::VanguardCenter, &[w0, w1])
            .unwrap();

    let archer_pos = V4TestWorld::cell_center(36, 24);
    let hold_hill = SquadTask {
        key: TaskKey::for_flag(SquadTaskKind::HoldZone, 0),
        kind: SquadTaskKind::HoldZone,
        goal_pos: hill_pos,
        facing_pos: archer_pos,
        zone_radius_wu: KOTH_CAPTURE_RADIUS,
        pickup_object: None,
        base_urgency: 780,
        saturation_value: 400,
        min_assignees: 1,
        max_assignees: 4,
        tight_ring: true,
        forbid_kiting_exit: false,
        target_team: None,
    };
    let counter_attack = SquadTask {
        key: TaskKey::for_cluster(SquadTaskKind::AttackCluster, 1, 0, 0),
        kind: SquadTaskKind::AttackCluster,
        goal_pos: archer_pos,
        facing_pos: archer_pos,
        zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
        pickup_object: None,
        base_urgency: 680,
        saturation_value: 400,
        min_assignees: 0,
        max_assignees: 4,
        tight_ring: false,
        forbid_kiting_exit: false,
        target_team: Some(1),
    };
    let retreat_safe = SquadTask {
        key: TaskKey::new(SquadTaskKind::RetreatSafe, 0),
        kind: SquadTaskKind::RetreatSafe,
        goal_pos: V4TestWorld::cell_center(17, 24),
        facing_pos: archer_pos,
        zone_radius_wu: 4 * WORLD_UNITS_PER_CELL,
        pickup_object: None,
        base_urgency: 700,
        saturation_value: 400,
        min_assignees: 0,
        max_assignees: 4,
        tight_ring: false,
        forbid_kiting_exit: false,
        target_team: None,
    };

    let mut base_ctx = LookaheadCtx {
        world: &world,
        tick: 300,
        bot_team: 0,
        params: &BotParams::NORMAL,
        snapshot: &snapshot,
        terrain: &terrain,
        influence: &influence,
        roles: &mut roles,
        game_plan: None,
    };
    let hold_base = evaluate_squad_task_lookahead_view(&mut base_ctx, &vanguard, &hold_hill);
    let counter_out = evaluate_squad_task_lookahead_view(&mut base_ctx, &vanguard, &counter_attack);
    let retreat_out = evaluate_squad_task_lookahead_view(&mut base_ctx, &vanguard, &retreat_safe);

    assert_eq!(hold_base.expected_damage_dealt, 0);
    assert!(hold_base.expected_damage_taken > 0);
    assert!(hold_base.unreturned_poke_penalty > 200);
    assert_eq!(counter_out.unreturned_poke_penalty, 0);
    assert!(counter_out.net_trade_score > hold_base.net_trade_score);
    assert!(retreat_out.net_trade_score > hold_base.net_trade_score);

    let mut gp = GamePlan::new(GameDoctrine::HighGroundAnchor, 0, 480);
    gp.last_unreturned_loss_tick = Some(260);
    let mut bled_ctx = LookaheadCtx {
        world: &world,
        tick: 300,
        bot_team: 0,
        params: &BotParams::NORMAL,
        snapshot: &snapshot,
        terrain: &terrain,
        influence: &influence,
        roles: &mut roles,
        game_plan: Some(&gp),
    };
    let hold_bled = evaluate_squad_task_lookahead_view(&mut bled_ctx, &vanguard, &hold_hill);
    assert!(
        hold_bled.unreturned_poke_penalty > hold_base.unreturned_poke_penalty + 200,
        "recent unreturned loss must reinforce unreturned_poke_penalty"
    );
}

#[test]
fn lookahead_penalizes_narrow_choke_near_aoe_and_scores_ffa_sandwich_vs_healthy_human() {
    let mut choke_world = V4TestWorld::new(GAME_TYPE_BODY_COUNT);
    choke_world.has_cells = true;
    choke_world.terrain_boxes.push(TerrainBox {
        min_cell: (16, 20),
        max_cell: (23, 27),
        ground_z: 0,
        walkable_halves: 1,
        media: MediaDepth::Dry,
    });
    let dwarf = choke_world.add_profile(dwarf_artillery_profile(12, true));
    let mut f_slots = Vec::new();
    for i in 0..4 {
        f_slots.push(choke_world.add_unit(0, (12, 23 + i), 0));
    }
    choke_world.add_unit(1, (26, 24), dwarf);

    let mut roles = RoleCache::default();
    let terrain = TerrainGrid::from_world_view(&choke_world);
    let snapshot = build_world_snapshot_view(&choke_world, &mut roles, 0, 0);
    let influence = terrain.build_influence(&snapshot.friendly_points, &snapshot.enemy_points);
    let squad = build_squad_group_from_units_view(
        &choke_world,
        &mut roles,
        SquadSlot::VanguardCenter,
        &f_slots,
    )
    .unwrap();

    let dwarf_pos = V4TestWorld::cell_center(26, 24);
    let narrow_tight_task = SquadTask {
        key: TaskKey::new(SquadTaskKind::HoldZone, 1),
        kind: SquadTaskKind::HoldZone,
        goal_pos: V4TestWorld::cell_center(22, 24),
        facing_pos: dwarf_pos,
        zone_radius_wu: 2 * WORLD_UNITS_PER_CELL,
        pickup_object: None,
        base_urgency: 700,
        saturation_value: 800,
        min_assignees: 1,
        max_assignees: 4,
        tight_ring: true,
        forbid_kiting_exit: false,
        target_team: Some(1),
    };
    let open_flank_task = SquadTask {
        key: TaskKey::new(SquadTaskKind::AttackCluster, 2),
        kind: SquadTaskKind::AttackCluster,
        goal_pos: V4TestWorld::cell_center(20, 14),
        facing_pos: dwarf_pos,
        zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
        pickup_object: None,
        base_urgency: 700,
        saturation_value: 800,
        min_assignees: 0,
        max_assignees: 4,
        tight_ring: false,
        forbid_kiting_exit: false,
        target_team: Some(1),
    };

    let mut choke_ctx = LookaheadCtx {
        world: &choke_world,
        tick: 300,
        bot_team: 0,
        params: &BotParams::HARD,
        snapshot: &snapshot,
        terrain: &terrain,
        influence: &influence,
        roles: &mut roles,
        game_plan: None,
    };
    let narrow_out = evaluate_squad_task_lookahead_view(&mut choke_ctx, &squad, &narrow_tight_task);
    let open_out = evaluate_squad_task_lookahead_view(&mut choke_ctx, &squad, &open_flank_task);
    assert!(narrow_out.aoe_and_choke_penalty > 400);
    assert_eq!(open_out.aoe_and_choke_penalty, 0);
    assert!(open_out.net_trade_score > narrow_out.net_trade_score);

    let mut ffa_world = V4TestWorld::new(GAME_TYPE_BODY_COUNT);
    ffa_world.human_teams = vec![2];
    let mut fast_melee = default_melee_profile();
    fast_melee.base_speed = 40;
    let fast_def = ffa_world.add_profile(fast_melee);
    let m0 = ffa_world.add_unit(0, (24, 16), fast_def);
    let m1 = ffa_world.add_unit(0, (25, 16), fast_def);
    ffa_world.add_unit(1, (18, 24), 0);
    ffa_world.add_unit(1, (18, 25), 0);
    ffa_world.add_unit(2, (30, 24), 0);
    ffa_world.add_unit(2, (30, 25), 0);

    let mut ffa_roles = RoleCache::default();
    let ffa_terrain = TerrainGrid::from_world_view(&ffa_world);
    let mut ffa_snap = build_world_snapshot_view(&ffa_world, &mut ffa_roles, 0, 0);
    ffa_snap.populate_human_enemy_teams(&ffa_world, &[1]);
    let ffa_inf = ffa_terrain.build_influence(&ffa_snap.friendly_points, &ffa_snap.enemy_points);
    let ffa_squad = build_squad_group_from_units_view(
        &ffa_world,
        &mut ffa_roles,
        SquadSlot::VanguardCenter,
        &[m0, m1],
    )
    .unwrap();

    let sandwich_task = SquadTask {
        key: TaskKey::new(SquadTaskKind::HoldZone, 10),
        kind: SquadTaskKind::HoldZone,
        goal_pos: V4TestWorld::cell_center(24, 24),
        facing_pos: V4TestWorld::cell_center(30, 24),
        zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
        pickup_object: None,
        base_urgency: 600,
        saturation_value: 400,
        min_assignees: 0,
        max_assignees: 4,
        tight_ring: false,
        forbid_kiting_exit: false,
        target_team: None,
    };
    let attack_bot_outside = SquadTask {
        key: TaskKey::for_cluster(SquadTaskKind::AttackCluster, 1, 0, 0),
        kind: SquadTaskKind::AttackCluster,
        goal_pos: V4TestWorld::cell_center(17, 16),
        facing_pos: V4TestWorld::cell_center(18, 24),
        zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
        pickup_object: None,
        base_urgency: 700,
        saturation_value: 400,
        min_assignees: 0,
        max_assignees: 4,
        tight_ring: false,
        forbid_kiting_exit: false,
        target_team: Some(1),
    };
    let attack_human_outside = SquadTask {
        key: TaskKey::for_cluster(SquadTaskKind::AttackCluster, 2, 0, 0),
        kind: SquadTaskKind::AttackCluster,
        goal_pos: V4TestWorld::cell_center(31, 16),
        facing_pos: V4TestWorld::cell_center(30, 24),
        zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
        pickup_object: None,
        base_urgency: 700,
        saturation_value: 400,
        min_assignees: 0,
        max_assignees: 4,
        tight_ring: false,
        forbid_kiting_exit: false,
        target_team: Some(2),
    };

    let mut hard_ffa_ctx = LookaheadCtx {
        world: &ffa_world,
        tick: 300,
        bot_team: 0,
        params: &BotParams::HARD,
        snapshot: &ffa_snap,
        terrain: &ffa_terrain,
        influence: &ffa_inf,
        roles: &mut ffa_roles,
        game_plan: None,
    };
    let sandwich_out =
        evaluate_squad_task_lookahead_view(&mut hard_ffa_ctx, &ffa_squad, &sandwich_task);
    let bot_out =
        evaluate_squad_task_lookahead_view(&mut hard_ffa_ctx, &ffa_squad, &attack_bot_outside);
    let human_out =
        evaluate_squad_task_lookahead_view(&mut hard_ffa_ctx, &ffa_squad, &attack_human_outside);

    assert!(
        sandwich_out.ffa_crossfire_penalty > 150,
        "walking directly between opposing FFA teams must incur crossfire penalty, got {sandwich_out:?}"
    );
    assert_eq!(bot_out.third_party_bonus, 0);
    assert!(
        human_out.third_party_bonus > 0,
        "healthy unengaged human FFA leader must grant third_party_bonus on Hard"
    );
    assert!(human_out.net_trade_score > bot_out.net_trade_score);

    let mut easy_ffa_ctx = LookaheadCtx {
        world: &ffa_world,
        tick: 300,
        bot_team: 0,
        params: &BotParams::EASY,
        snapshot: &ffa_snap,
        terrain: &ffa_terrain,
        influence: &ffa_inf,
        roles: &mut ffa_roles,
        game_plan: None,
    };
    let easy_human_out =
        evaluate_squad_task_lookahead_view(&mut easy_ffa_ctx, &ffa_squad, &attack_human_outside);
    assert_eq!(
        easy_human_out.third_party_bonus, 0,
        "Easy difficulty (human_target_bias_pct=0) must remain neutral toward humans"
    );
}

#[test]
fn marginal_utility_allocator_splits_squads_emergently_and_honors_role_affinity() {
    assert_eq!(marginal_objective_utility(800, 600, 0), 800);
    let half_sat = marginal_objective_utility(800, 600, 300);
    assert!(
        (420..500).contains(&half_sat),
        "50% saturated objective must scale smoothly, got {half_sat}"
    );
    let full_sat = marginal_objective_utility(800, 600, 600);
    assert!(
        (80..=120).contains(&full_sat),
        "100% saturated objective must drop to overflow floor, got {full_sat}"
    );

    let hold_home = SquadTask::new(
        TaskKey::for_flag(SquadTaskKind::HoldZone, 0),
        V4TestWorld::cell_center(10, 24),
        V4TestWorld::cell_center(36, 24),
        LMOTH_CAPTURE_RADIUS,
        840,
        380,
    )
    .with_assignees(1, 3)
    .with_ring(true, false);
    let fetch_enemy = SquadTask::new(
        TaskKey::for_flag(SquadTaskKind::FetchObject, 1),
        V4TestWorld::cell_center(36, 24),
        V4TestWorld::cell_center(36, 24),
        2 * WORLD_UNITS_PER_CELL,
        790,
        800,
    )
    .with_assignees(1, 4)
    .with_ring(true, false);
    let perch = SquadTask::new(
        TaskKey::new(SquadTaskKind::PerchOverwatch, 1),
        V4TestWorld::cell_center(16, 24),
        V4TestWorld::cell_center(36, 24),
        3 * WORLD_UNITS_PER_CELL,
        730,
        500,
    );
    let vip_retreat = SquadTask::new(
        TaskKey::new(SquadTaskKind::RetreatSafe, 0x0f00),
        V4TestWorld::cell_center(6, 24),
        V4TestWorld::cell_center(36, 24),
        3 * WORLD_UNITS_PER_CELL,
        820,
        300,
    )
    .with_assignees(0, 1);
    let flank_atk = SquadTask::new(
        TaskKey::for_cluster(SquadTaskKind::AttackCluster, 1, 0, CLUSTER_AXIS_FLANK),
        V4TestWorld::cell_center(34, 28),
        V4TestWorld::cell_center(36, 24),
        3 * WORLD_UNITS_PER_CELL,
        720,
        400,
    );

    assert!(
        role_task_affinity(UnitRole::MeleeVanguard, SquadSlot::VipSelf, &vip_retreat)
            > role_task_affinity(UnitRole::MeleeVanguard, SquadSlot::VipSelf, &fetch_enemy) + 1_500
    );
    assert!(
        role_task_affinity(UnitRole::RangedDirect, SquadSlot::RangedMain, &perch)
            > role_task_affinity(UnitRole::RangedDirect, SquadSlot::RangedMain, &hold_home)
    );
    assert!(
        role_task_affinity(UnitRole::Detonator, SquadSlot::DetonatorStrike, &flank_atk)
            > role_task_affinity(UnitRole::Detonator, SquadSlot::DetonatorStrike, &hold_home)
    );

    let mut world = V4TestWorld::new(GAME_TYPE_CAPTURE_THE_FLAG);
    let melee = world.add_profile(default_melee_profile());
    let bow = world.add_profile(ranged_profile(12));
    let v0 = world.add_unit(0, (12, 24), melee);
    let v1 = world.add_unit(0, (13, 24), melee);
    let v2 = world.add_unit(0, (10, 24), melee);
    let r0 = world.add_unit(0, (14, 24), bow);
    world.add_unit(1, (38, 24), melee);

    let mut roles = RoleCache::default();
    let terrain = TerrainGrid::from_world_view(&world);
    let snap = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let inf = terrain.build_influence(&snap.friendly_points, &snap.enemy_points);

    let sq_center =
        build_squad_group_from_units_view(&world, &mut roles, SquadSlot::VanguardCenter, &[v0, v1])
            .unwrap();
    let sq_guard =
        build_squad_group_from_units_view(&world, &mut roles, SquadSlot::VanguardFlank, &[v2])
            .unwrap();
    let sq_bow =
        build_squad_group_from_units_view(&world, &mut roles, SquadSlot::RangedMain, &[r0])
            .unwrap();

    let candidates = [hold_home, fetch_enemy, perch];
    let mut alloc_ctx = AllocationCtx {
        world: &world,
        tick: 120,
        bot_team: 0,
        params: &BotParams::HARD,
        snapshot: &snap,
        terrain: &terrain,
        influence: &inf,
        roles: &mut roles,
        policy: None,
        policy_eval: None,
        game_plan: None,
        squad_memory: None,
    };
    let alloc =
        allocate_squad_tasks_view(&mut alloc_ctx, &[sq_center, sq_guard, sq_bow], &candidates);
    assert_eq!(alloc.assignments.len(), 3);

    let center_task = alloc
        .assignments
        .iter()
        .find(|a| a.slot == SquadSlot::VanguardCenter)
        .unwrap()
        .task;
    let guard_task = alloc
        .assignments
        .iter()
        .find(|a| a.slot == SquadSlot::VanguardFlank)
        .unwrap()
        .task;
    let bow_task = alloc
        .assignments
        .iter()
        .find(|a| a.slot == SquadSlot::RangedMain)
        .unwrap()
        .task;

    assert_ne!(
        center_task.key, guard_task.key,
        "saturating HoldZone must emergently split second vanguard group onto FetchObject"
    );
    assert!(
        [center_task.kind, guard_task.kind].contains(&SquadTaskKind::HoldZone)
            && [center_task.kind, guard_task.kind].contains(&SquadTaskKind::FetchObject)
    );
    assert_eq!(bow_task.kind, SquadTaskKind::PerchOverwatch);
}

#[test]
fn universal_task_continuity_inertia_holds_against_minor_noise_and_yields_to_endgame_urgency() {
    let mut world = V4TestWorld::new(GAME_TYPE_TERRITORIES);
    let melee = world.add_profile(default_melee_profile());
    let u0 = world.add_unit(0, (24, 24), melee);
    let u1 = world.add_unit(0, (24, 25), melee);
    world.add_unit(1, (44, 24), melee);

    let mut roles = RoleCache::default();
    let terrain = TerrainGrid::from_world_view(&world);
    let snap = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let inf = terrain.build_influence(&snap.friendly_points, &snap.enemy_points);
    let squad =
        build_squad_group_from_units_view(&world, &mut roles, SquadSlot::VanguardCenter, &[u0, u1])
            .unwrap();

    let zone_a = SquadTask::new(
        TaskKey::for_flag(SquadTaskKind::HoldZone, 0),
        V4TestWorld::cell_center(20, 24),
        V4TestWorld::cell_center(44, 24),
        LMOTH_CAPTURE_RADIUS,
        760,
        800,
    );
    let zone_b_slightly_higher = SquadTask::new(
        TaskKey::for_flag(SquadTaskKind::HoldZone, 1),
        V4TestWorld::cell_center(28, 24),
        V4TestWorld::cell_center(44, 24),
        LMOTH_CAPTURE_RADIUS,
        830,
        800,
    );

    let mut mem = SquadMemoryState::default();
    let mut ctx0 = AllocationCtx {
        world: &world,
        tick: 100,
        bot_team: 0,
        params: &BotParams::NORMAL,
        snapshot: &snap,
        terrain: &terrain,
        influence: &inf,
        roles: &mut roles,
        policy: None,
        policy_eval: None,
        game_plan: None,
        squad_memory: Some(&mem),
    };
    let init_alloc = allocate_squad_tasks_view(&mut ctx0, std::slice::from_ref(&squad), &[zone_a]);
    mem.record_allocation(&init_alloc, 100);
    assert_eq!(mem.vanguard.last_task_key, Some(zone_a.key));
    assert_eq!(mem.vanguard.task_entered_tick, 100);

    let mut ctx1 = AllocationCtx {
        world: &world,
        tick: 130,
        bot_team: 0,
        params: &BotParams::NORMAL,
        snapshot: &snap,
        terrain: &terrain,
        influence: &inf,
        roles: &mut roles,
        policy: None,
        policy_eval: None,
        game_plan: None,
        squad_memory: Some(&mem),
    };
    let held_alloc = allocate_squad_tasks_view(
        &mut ctx1,
        std::slice::from_ref(&squad),
        &[zone_a, zone_b_slightly_higher],
    );
    assert_eq!(
        held_alloc.assignments[0].task.key, zone_a.key,
        "+180 universal inertia must hold zone_a against a 70-point fluctuation"
    );

    let zone_b_endgame = SquadTask::new(
        TaskKey::for_flag(SquadTaskKind::HoldZone, 1),
        V4TestWorld::cell_center(28, 24),
        V4TestWorld::cell_center(44, 24),
        LMOTH_CAPTURE_RADIUS,
        1_000,
        800,
    )
    .with_ring(true, true);
    let mut ctx2 = AllocationCtx {
        world: &world,
        tick: 160,
        bot_team: 0,
        params: &BotParams::NORMAL,
        snapshot: &snap,
        terrain: &terrain,
        influence: &inf,
        roles: &mut roles,
        policy: None,
        policy_eval: None,
        game_plan: None,
        squad_memory: Some(&mem),
    };
    let endgame_alloc = allocate_squad_tasks_view(
        &mut ctx2,
        std::slice::from_ref(&squad),
        &[zone_a, zone_b_endgame],
    );
    assert_eq!(
        endgame_alloc.assignments[0].task.key, zone_b_endgame.key,
        "endgame must-hold urgency must override universal task inertia"
    );
}

#[test]
fn squad_stuck_recovery_triggers_and_emits_rerouted_movement() {
    struct CapturingEncoder {
        moves: std::cell::RefCell<Vec<Vec<(i32, i32)>>>,
    }

    impl BotCommandEncoder for CapturingEncoder {
        fn encode_movement(
            &self,
            bot_net_id: u8,
            _unit_ids: &[u16],
            waypoints: &[(i32, i32)],
            _formation: Option<i16>,
            _facing: Option<u16>,
        ) -> Option<CommandPacket> {
            self.moves.borrow_mut().push(waypoints.to_vec());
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
        fn encode_pick_up(
            &self,
            _bot_net_id: u8,
            _object_index: i16,
            _object_id: i16,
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

    let mut world = V4TestWorld::new(GAME_TYPE_BODY_COUNT);
    world.add_unit(0, (12, 24), 0);
    world.add_unit(0, (13, 24), 0);
    world.add_unit(1, (44, 24), 0);

    let mut roles = RoleCache::default();
    let terrain = TerrainGrid::from_world_view(&world);
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let influence = terrain.build_influence(&snapshot.friendly_points, &snapshot.enemy_points);
    let plan = StrategicPlan {
        mode: GameModeKind::BodyCount,
        posture: StrategicPosture::Advance {
            target_pos: V4TestWorld::cell_center(44, 24),
        },
        allocation: None,
        our_value: 200,
        total_enemy_value: 100,
        active_enemy_teams: 1,
        learned_macro: None,
        recommended_formation: None,
        doctrine: None,
        phase: None,
        updated_tick: 100,
    };

    let encoder = CapturingEncoder {
        moves: std::cell::RefCell::new(Vec::new()),
    };
    let mut memory = SquadMemoryState::default();
    let micro_memory = MicroMemoryState::default();

    let first = issue_squad_tactical_orders_view(
        &mut SquadOrderCtx {
            world: &world,
            encoder: &encoder,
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
    assert_eq!(first.len(), 1);
    assert_eq!(memory.vanguard.stuck_count, 0);

    // Squad fails to move over 120 ticks while still > 4 cells from goal.
    let recovered = issue_squad_tactical_orders_view(
        &mut SquadOrderCtx {
            world: &world,
            encoder: &encoder,
            tick: 100 + formation_spacing::SQUAD_STUCK_PROGRESS_WINDOW_TICKS,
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
        recovered.len(),
        1,
        "stuck squad must emit a rerouted recovery movement command"
    );
    assert_eq!(memory.vanguard.stuck_count, 1);

    let moves = encoder.moves.borrow();
    assert_eq!(moves.len(), 2);
    let recovery_wps = &moves[1];
    assert!(
        recovery_wps.len() >= 2,
        "recovery move must include a lateral detour waypoint, got {recovery_wps:?}"
    );
    let start_y = snapshot.army_center.1;
    assert!(
        (recovery_wps[0].1 - start_y).abs() >= 2 * WORLD_UNITS_PER_CELL,
        "first recovery waypoint must be laterally offset from blocked line: {recovery_wps:?}"
    );
}

#[test]
fn lmoth_staged_bot_breaks_passivity_on_approaching_harasser_and_unreturned_loss() {
    let mut world = LmothTestWorld::new(LMOTH_ENDGAME_TICKS * 2 + 4_000, hill_center(), -1);
    let bow = world.add_profile(ranged_profile(16));
    world.add_unit(0, (6, 24), 400);
    world.add_unit_with_def(0, (5, 24), 400, bow);
    world.add_unit(1, (24, 24), 400);
    world.add_unit(2, (25, 24), 400);

    let mut gp = GamePlan::new(GameDoctrine::PatientThirdParty, 0, 480);
    gp.active_play_start_tick = Some(0);
    gp.phase = GamePhase::SkirmishAndTrade;
    let mut mem = SquadMemoryState::default();

    let t0 = LMOTH_OPENING_STAGE_TICKS + 60;
    let staged_plan = eval_with_plan_and_memory(&world, t0, &BotParams::HARD, &gp, Some(&mem));
    assert!(
        matches!(
            staged_plan.posture,
            StrategicPosture::StageOutsideHill { .. }
        ),
        "expected initial StageOutsideHill while 2 rivals brawl on hill, got {:?}",
        staged_plan.posture
    );
    mem.record_allocation(staged_plan.allocation.as_ref().unwrap(), t0);

    let mut harass_world = world.clone();
    harass_world.add_unit_with_def(1, (19, 24), 400, bow);
    let harass_plan =
        eval_with_plan_and_memory(&harass_world, t0 + 60, &BotParams::HARD, &gp, Some(&mem));
    assert!(
        !matches!(
            harass_plan.posture,
            StrategicPosture::StageOutsideHill { .. }
        ),
        "approaching ranged harasser within skirmish range must break StageOutsideHill inertia, got {:?}",
        harass_plan.posture
    );

    let mut loss_world = world.clone();
    loss_world.add_unit_with_def(1, (21, 24), 400, bow);
    let mut loss_gp = gp.clone();
    loss_gp.last_unreturned_loss_tick = Some(t0 + 30);
    let loss_plan =
        eval_with_plan_and_memory(&loss_world, t0 + 60, &BotParams::HARD, &loss_gp, Some(&mem));
    assert!(
        !matches!(loss_plan.posture, StrategicPosture::StageOutsideHill { .. }),
        "recent unreturned loss must break passive StageOutsideHill lock-in, got {:?}",
        loss_plan.posture
    );
}

#[test]
fn lmoth_contests_uncontested_hill_holder_and_commits_with_advantage_before_endgame() {
    use crate::plan::{LMOTH_ENEMY_HOLD_CONTEST_TICKS, update_game_plan};

    let mut world = LmothTestWorld::new(LMOTH_ENDGAME_TICKS * 2 + 4_000, hill_center(), 1);
    world.add_unit(0, (6, 24), 400);
    world.add_unit(0, (7, 24), 400);
    world.add_unit(1, (24, 24), 400);
    world.add_unit(1, (25, 24), 400);
    world.add_unit(2, (42, 8), 400);
    world.add_unit(2, (43, 8), 400);
    world.add_unit(3, (42, 40), 400);
    world.add_unit(3, (43, 40), 400);

    let mut gp = GamePlan::new(GameDoctrine::PatientThirdParty, 0, 480);
    gp.active_play_start_tick = Some(0);
    gp.phase = GamePhase::SkirmishAndTrade;
    gp.phase_entered_tick = 0;
    gp.koth_enemy_hold_ticks = LMOTH_ENEMY_HOLD_CONTEST_TICKS;

    let t0 = LMOTH_OPENING_STAGE_TICKS + 60;
    let long_hold_posture = eval_with_game_plan(&world, t0, &BotParams::HARD, &gp);
    assert!(
        matches!(
            long_hold_posture,
            StrategicPosture::ControlHill {
                capture_radius: LMOTH_CAPTURE_RADIUS,
                ..
            }
        ),
        "enemy holding LMOTH hill uncontested for 20s+ must trigger ControlHill instead of passive staging, got {long_hold_posture:?}"
    );

    let mut roles = RoleCache::default();
    let terrain = TerrainGrid::from_world_view(&world);
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let influence = terrain.build_influence(&snapshot.friendly_points, &snapshot.enemy_points);
    let mut tracked_gp = GamePlan::new(GameDoctrine::PatientThirdParty, 0, 480);
    tracked_gp.active_play_start_tick = Some(0);
    tracked_gp.phase = GamePhase::SkirmishAndTrade;
    tracked_gp.phase_entered_tick = 0;
    tracked_gp.last_update_tick = Some(t0);
    let _ = update_game_plan(
        &mut tracked_gp,
        &world,
        t0 + LMOTH_ENEMY_HOLD_CONTEST_TICKS,
        0,
        &snapshot,
        &terrain,
        &influence,
    );
    assert!(
        tracked_gp.koth_enemy_hold_ticks >= LMOTH_ENEMY_HOLD_CONTEST_TICKS,
        "LMOTH plan must track enemy hill hold duration"
    );
    assert!(
        matches!(tracked_gp.phase, GamePhase::DecisiveCommit { .. }),
        "LMOTH plan must transition to DecisiveCommit after long uncontested enemy hill hold, got {:?}",
        tracked_gp.phase
    );

    let mut adv_world = world.clone();
    adv_world.add_unit(0, (8, 24), 400);
    let mut fresh_gp = GamePlan::new(GameDoctrine::PatientThirdParty, 0, 480);
    fresh_gp.active_play_start_tick = Some(0);
    fresh_gp.phase = GamePhase::SkirmishAndTrade;
    let adv_posture = eval_with_game_plan(&adv_world, t0, &BotParams::HARD, &fresh_gp);
    assert!(
        matches!(
            adv_posture,
            StrategicPosture::ControlHill {
                capture_radius: LMOTH_CAPTURE_RADIUS,
                ..
            }
        ),
        "LMOTH bot with clear strength advantage over single hill-holder must contest before endgame, got {adv_posture:?}"
    );
}

#[test]
fn body_count_1v1_overwhelming_lead_closes_out_instead_of_holding_or_poking() {
    use crate::plan::{is_1v1_overwhelming_closeout, update_game_plan};

    let build_world = |with_ranged: bool| {
        let mut world = LmothTestWorld::body_count(900);
        let bow = world.add_profile(UnitProfile {
            role: UnitRole::RangedDirect,
            max_range: 14 * WORLD_UNITS_PER_CELL,
            base_speed: 30,
            unit_weight: 220,
            ..default_melee_profile()
        });
        for i in 0..8 {
            world.add_unit(0, (10 + (i % 4), 10 + (i / 4)), 400);
        }
        for i in 0..3 {
            if with_ranged {
                world.add_unit_with_def(0, (9 + i, 9), 300, bow);
            } else {
                world.add_unit(0, (9 + i, 9), 400);
            }
        }
        world.add_unit(1, (38, 38), 60);
        world
    };

    for with_ranged in [false, true] {
        let world = build_world(with_ranged);
        let mut roles = RoleCache::default();
        let terrain = TerrainGrid::from_world_view(&world);
        let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
        let influence = terrain.build_influence(&snapshot.friendly_points, &snapshot.enemy_points);
        assert!(
            is_1v1_overwhelming_closeout(&world, 0, &snapshot),
            "11 units vs 1 damaged enemy in Body Count must trigger overwhelming closeout (with_ranged={with_ranged})"
        );

        for doctrine in [
            GameDoctrine::PatientThirdParty,
            GameDoctrine::HighGroundAnchor,
            GameDoctrine::WideFlankPincer,
        ] {
            let mut gp = GamePlan::new(doctrine, 0, 480);
            gp.active_play_start_tick = Some(0);
            gp.phase = GamePhase::DecisiveCommit {
                target_team: Some(1),
            };
            gp.phase_entered_tick = 0;
            let _ = update_game_plan(&mut gp, &world, 14_405, 0, &snapshot, &terrain, &influence);
            assert_eq!(
                gp.phase,
                GamePhase::DecisiveCommit {
                    target_team: Some(1)
                },
                "overwhelming 1v1 Body Count lead must stay in DecisiveCommit rather than ProtectLead (doctrine={doctrine:?}, with_ranged={with_ranged})"
            );

            let plan = eval_with_plan_and_memory(&world, 14_405, &BotParams::HARD, &gp, None);
            assert!(
                matches!(plan.posture, StrategicPosture::Advance { .. }),
                "overwhelming 1v1 Body Count closeout must emit Advance, not HoldHighGround/PokeAndScreen (doctrine={doctrine:?}, with_ranged={with_ranged}, got {:?})",
                plan.posture
            );
            assert_eq!(
                plan.allocation
                    .as_ref()
                    .and_then(|a| a.primary_task)
                    .map(|t| t.kind),
                Some(SquadTaskKind::AttackCluster),
                "overwhelming 1v1 Body Count closeout primary task must be AttackCluster (doctrine={doctrine:?}, with_ranged={with_ranged})"
            );
        }
    }
}

#[test]
fn koth_1v1_unheld_or_behind_stalemate_commits_decisively() {
    use crate::plan::update_game_plan;

    let mut world = LmothTestWorld::koth(6_000, hill_center(), -1);
    world.add_unit(0, (10, 10), 400);
    world.add_unit(0, (11, 10), 400);
    world.add_unit(1, (38, 38), 400);
    world.add_unit(1, (39, 38), 400);

    let mut roles = RoleCache::default();
    let terrain = TerrainGrid::from_world_view(&world);
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let influence = terrain.build_influence(&snapshot.friendly_points, &snapshot.enemy_points);

    let mut gp = GamePlan::new(GameDoctrine::PatientThirdParty, 0, 480);
    gp.active_play_start_tick = Some(0);
    gp.last_combat_tick = Some(0);
    gp.phase = GamePhase::SkirmishAndTrade;
    gp.phase_entered_tick = 0;

    let _ = update_game_plan(
        &mut gp,
        &world,
        KOTH_STALEMATE_TICKS + 60,
        0,
        &snapshot,
        &terrain,
        &influence,
    );
    assert!(
        matches!(gp.phase, GamePhase::DecisiveCommit { .. }),
        "1v1 KOTH with unheld hill after stalemate window must commit decisively, got {:?}",
        gp.phase
    );
}

#[test]
fn flag_rally_defends_touched_flag_when_needy_enemy_approaches_final_flag() {
    let mut world = V4TestWorld::new(GAME_TYPE_FLAG_RALLY);
    let archer = world.add_profile(ranged_profile(14));
    for i in 0..5 {
        world.add_unit(0, (16 + i, 24), 0);
    }
    world.add_unit(0, (15, 23), archer);
    world.add_unit(0, (15, 25), archer);

    for i in 0..4 {
        world.add_unit(1, (28 + i, 24), 0);
    }

    world.add_flag((20, 24), -1, -1);
    world.flags[0].touched_mask = 1 << 0;
    world.add_flag((36, 12), -1, -1);
    world.flags[1].touched_mask = 1 << 1;
    world.add_flag((36, 36), -1, -1);
    world.flags[2].touched_mask = 1 << 1;

    let tasks = emit_for_world(&world, &BotParams::HARD, None);
    let def_task = tasks
        .iter()
        .find(|t| t.kind == SquadTaskKind::HoldZone && t.goal_pos == world.flags[0].position)
        .expect("must emit HoldZone defense on touched flag that enemy needs to win");
    assert!(
        def_task.base_urgency >= 940,
        "critical final-flag defense urgency should be >= 940, got {}",
        def_task.base_urgency
    );
    assert!(
        def_task.forbid_kiting_exit,
        "critical final-flag defense must forbid kiting exit"
    );
    assert!(
        def_task.saturation_value >= 800,
        "critical final-flag defense should have high army saturation, got {}",
        def_task.saturation_value
    );

    let mut roles = RoleCache::default();
    let terrain = TerrainGrid::from_world_view(&world);
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let influence = terrain.build_influence(&snapshot.friendly_points, &snapshot.enemy_points);
    let mut alloc_ctx = AllocationCtx {
        world: &world,
        tick: 120,
        bot_team: 0,
        params: &BotParams::HARD,
        snapshot: &snapshot,
        terrain: &terrain,
        influence: &influence,
        roles: &mut roles,
        policy: None,
        policy_eval: None,
        game_plan: None,
        squad_memory: None,
    };
    let squads = build_allocator_squads_view(&mut alloc_ctx, &tasks);
    let alloc = allocate_squad_tasks_view(&mut alloc_ctx, &squads, &tasks);
    assert!(
        alloc.assignments.iter().any(|a| {
            a.role == UnitRole::MeleeVanguard
                && a.task.kind == SquadTaskKind::HoldZone
                && a.task.goal_pos == world.flags[0].position
        }),
        "vanguard must be assigned to defend enemy's final needed flag, got {:?}",
        alloc
            .assignments
            .iter()
            .map(|a| (a.slot, a.task.kind, a.task.goal_pos))
            .collect::<Vec<_>>()
    );

    let mut far_world = V4TestWorld::new(GAME_TYPE_FLAG_RALLY);
    for i in 0..4 {
        far_world.add_unit(0, (8 + i, 8), 0);
    }
    for i in 0..4 {
        far_world.add_unit(1, (38 + i, 38), 0);
    }
    far_world.add_flag((40, 40), -1, -1);
    far_world.flags[0].touched_mask = 1 << 0;
    far_world.add_flag((12, 8), -1, -1);
    far_world.flags[1].touched_mask = 1 << 1;
    far_world.add_flag((24, 12), -1, -1);
    far_world.flags[2].touched_mask = 1 << 1;
    far_world.add_flag((24, 24), -1, -1);
    far_world.flags[3].touched_mask = 0;
    far_world.add_flag((28, 30), -1, -1);
    far_world.flags[4].touched_mask = 0;

    let far_tasks = emit_for_world(&far_world, &BotParams::HARD, None);
    assert!(
        !far_tasks.iter().any(|t| {
            t.kind == SquadTaskKind::HoldZone && t.goal_pos == far_world.flags[0].position
        }),
        "must not pull army across the map to defend a faraway non-critical flag when behind"
    );
}

#[test]
fn flag_rally_pushes_contested_untouched_flag_with_army_saturation() {
    let mut world = V4TestWorld::new(GAME_TYPE_FLAG_RALLY);
    let archer = world.add_profile(ranged_profile(14));
    for i in 0..5 {
        world.add_unit(0, (12 + i, 24), 0);
    }
    world.add_unit(0, (11, 23), archer);
    world.add_unit(0, (11, 25), archer);

    for i in 0..4 {
        world.add_unit(1, (24 + i, 24), 0);
    }

    world.add_flag((24, 24), -1, -1);
    world.flags[0].object_index = 42;
    world.flags[0].object_identifier = 777;
    world.add_flag((38, 12), -1, -1);
    world.add_flag((38, 36), -1, -1);
    world.add_flag((40, 24), -1, -1);

    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let tasks = emit_for_world(&world, &BotParams::HARD, None);
    let contested_fetch = tasks
        .iter()
        .find(|t| t.kind == SquadTaskKind::FetchObject && t.goal_pos == world.flags[0].position)
        .expect("must emit FetchObject for contested untouched flag");
    assert_eq!(
        contested_fetch.pickup_object, None,
        "stationary Flag Rally flag must not emit PickUp even when object_index/id are set"
    );
    assert!(
        contested_fetch.saturation_value >= (snapshot.our_value * 60) / 100,
        "contested untouched flag must have real combat saturation (>= 60% of {}), got {}",
        snapshot.our_value,
        contested_fetch.saturation_value
    );
    assert!(
        contested_fetch.max_assignees >= 5,
        "contested untouched flag must allow full army assignment, got {}",
        contested_fetch.max_assignees
    );
    assert!(
        contested_fetch.base_urgency >= 900,
        "contested untouched flag must have high urgency, got {}",
        contested_fetch.base_urgency
    );
}

#[test]
fn flag_rally_tags_multiple_uncontested_flags_above_random_combat() {
    let mut world = V4TestWorld::new(GAME_TYPE_FLAG_RALLY);
    let archer = world.add_profile(ranged_profile(14));
    for i in 0..6 {
        world.add_unit(0, (10 + i, 24), 0);
    }
    world.add_unit(0, (9, 23), archer);
    world.add_unit(0, (9, 25), archer);

    for i in 0..4 {
        world.add_unit(1, (40 + i, 24), 0);
    }

    world.add_flag((16, 16), -1, -1);
    world.add_flag((16, 32), -1, -1);
    world.add_flag((24, 24), -1, -1);
    world.add_flag((32, 16), -1, -1);

    let tasks = emit_for_world(&world, &BotParams::HARD, None);
    let mut fetches: Vec<&SquadTask> = tasks
        .iter()
        .filter(|t| t.kind == SquadTaskKind::FetchObject)
        .collect();
    fetches.sort_by_key(|t| std::cmp::Reverse(t.base_urgency));
    assert_eq!(fetches.len(), 4, "must emit FetchObject for all 4 flags");

    let max_screen_or_combat = tasks
        .iter()
        .filter(|t| {
            matches!(
                t.kind,
                SquadTaskKind::ScreenBetween | SquadTaskKind::AttackCluster
            )
        })
        .map(|t| t.base_urgency)
        .max()
        .unwrap_or(0);
    assert!(
        fetches[1].base_urgency > max_screen_or_combat
            && fetches[2].base_urgency > max_screen_or_combat,
        "secondary/tertiary uncontested flags ({}, {}) must stay above screen/combat ({max_screen_or_combat})",
        fetches[1].base_urgency,
        fetches[2].base_urgency
    );

    let mut roles = RoleCache::default();
    let terrain = TerrainGrid::from_world_view(&world);
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let influence = terrain.build_influence(&snapshot.friendly_points, &snapshot.enemy_points);
    let mut alloc_ctx = AllocationCtx {
        world: &world,
        tick: 60,
        bot_team: 0,
        params: &BotParams::HARD,
        snapshot: &snapshot,
        terrain: &terrain,
        influence: &influence,
        roles: &mut roles,
        policy: None,
        policy_eval: None,
        game_plan: None,
        squad_memory: None,
    };
    let squads = build_allocator_squads_view(&mut alloc_ctx, &tasks);
    let alloc = allocate_squad_tasks_view(&mut alloc_ctx, &squads, &tasks);
    let distinct_fetch_goals: std::collections::BTreeSet<(i32, i32)> = alloc
        .assignments
        .iter()
        .filter(|a| a.task.kind == SquadTaskKind::FetchObject)
        .map(|a| a.task.goal_pos)
        .collect();
    assert!(
        distinct_fetch_goals.len() >= 2,
        "multiple squads should split to tag uncontested flags in parallel, got {:?}",
        distinct_fetch_goals
    );
}
