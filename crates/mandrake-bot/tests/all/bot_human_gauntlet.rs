use std::collections::BTreeSet;

use mandrake_bot::{
    BODY_COUNT_STALEMATE_TICKS, BODY_COUNT_TRAILING_STALEMATE_TICKS, BotBrain, BotCommandEncoder,
    BotDifficulty, BotPlayerInfo, BotRng, BotWorldView, CellTerrainSample, FORMATION_LONG_LINE,
    FORMATION_LOOSE_LINE, FORMATION_SHORT_LINE, GAME_TYPE_BODY_COUNT,
    GAME_TYPE_LAST_MAN_ON_THE_HILL, GENERAL_SPECIAL, GameDoctrine, GamePhase, GamePlan,
    HealerAction, MONSTER_FLAG_INVISIBLE, MediaDepth, Myth2WorldView, ObjectiveFlagView,
    PROJECTILE_FLAG_MEDIA_EXTINGUISHED, ProjectileFlightView, RATE_WINDOW_TICKS, RoleCache,
    SquadSlot, SquadTaskKind, TARGET_FLAG_SPECIAL, TerrainGrid, UnitProfile, UnitRole,
    UnitTradeRowView, UnitTradingView, UnitView, encode_general, encode_target,
    is_1v1_underdog_all_in, is_valid_dedicated_myth2_command, plan_unit_trade_with_doctrine,
    update_game_plan, verify_trade_invariants,
};
use mandrake_common::FourCC;
use mandrake_rec::{CommandPacket, CommandPayload, CommandType, WORLD_UNITS_PER_CELL};
use mandrake_sim::engine_move::{EngineMover, MoveMode, MovementDefinition, distance2d};
use mandrake_sim::engine_rng::{
    EngineMonster, EngineObject, EngineWorld, MonsterDefinition, MonsterFormation,
};
use mandrake_sim::passability::MeshCells;
use mandrake_sim::players::{Player, Team};
use mandrake_sim::projectiles::{FlightDefinition, FlightTerrain};
use mandrake_sim::statistics::{Statistics, UnitCosts, UnitRow, UnitStatistics};
use mandrake_sim::{Simulation, UnitEntity};
use mandrake_tag::object::{ObjectDefinition, ObjectPhysics};
use mandrake_tag::projectile::{
    DAMAGE_FLAG_AREA, PROJECTILE_DEFINITION_SIZE, PROJECTILE_FLAG_DETONATES_AT_CREATION,
    PROJECTILE_FLAG_DETONATES_WITHOUT_TARGET, ProjectileDefinition,
};
use mandrake_tag::{SequenceHeader, SequenceWorldBounds};

const COLL_TAG: FourCC = FourCC::new(*b"cgnt");
const OBJE_TAG: FourCC = FourCC::new(*b"ognt");

struct GauntletDefs {
    warrior: usize,
    archer: usize,
    bomber: usize,
    wight: usize,
}

fn gauntlet_sequence(ticks: i16) -> SequenceHeader {
    SequenceHeader {
        number_of_views: 1,
        frames_per_view: 3,
        ticks_per_frame: ticks,
        key_frame: 1,
        world_bounds: SequenceWorldBounds {
            half_width: 96,
            bottom: -16,
            top: 280,
        },
        ..SequenceHeader::default()
    }
}

fn gauntlet_obje(vitality: i16) -> ObjectDefinition {
    let mut raw = vec![0u8; 64];
    raw[0x08..0x0a].copy_from_slice(&vitality.to_be_bytes());
    raw[0x0c..0x0e].copy_from_slice(&0x0100u16.to_be_bytes());
    for off in (0x10..0x22).step_by(2) {
        raw[off..off + 2].copy_from_slice(&0x0100i16.to_be_bytes());
    }
    ObjectDefinition::from_bytes(OBJE_TAG, &raw).expect("valid synthetic obje")
}

fn gauntlet_mover(pos: (i32, i32), speed: i16) -> EngineMover {
    let def = MovementDefinition {
        tag: COLL_TAG,
        per_tick: false,
        speed,
        turn_rate: 0x0600,
        terrain_speed: [0xff; 16],
        impassable: (1 << 14) | (1 << 15) | (1 << 3),
        flags: 0,
        slide_without_nudge: false,
        walk_half_width: 84,
        walking_sequence: 0,
        turning_sequence: -1,
        walk_ticks_per_frame: 2,
        turn_ticks_per_frame: 1,
        field_198_clear: true,
        run_sequence: -1,
        run_bonus: 0,
        field_198_bit4: false,
        field_198_bit8: false,
        pathfinding_radius: 64,
        field_82: 1,
        field_1b5: 0,
        class: 1,
    };
    let mut mv = EngineMover::new(def, pos.0, pos.1, 0);
    mv.set_object_scale(0x0100);
    mv.mode = MoveMode::Idle;
    mv
}

#[allow(clippy::too_many_arguments)]
fn register_combat_proj(
    world: &mut EngineWorld,
    tag: FourCC,
    proj_flags: u32,
    dmg_type: i16,
    dmg_flags: u16,
    dmg_base: i16,
    radius_base: i16,
    speed: i16,
) {
    let mut raw = vec![0u8; PROJECTILE_DEFINITION_SIZE];
    raw[0..4].copy_from_slice(&proj_flags.to_be_bytes());
    raw[0x04..0x08].copy_from_slice(&COLL_TAG.0);
    raw[0x08..0x0a].copy_from_slice(&0i16.to_be_bytes());
    raw[0x0a..0x0c].copy_from_slice(&(-1i16).to_be_bytes());
    raw[0x0c..0x0e].copy_from_slice(&(-1i16).to_be_bytes());
    for off in [0x10, 0x14, 0x34, 0x3c, 0x40, 0x5c, 0x60, 0x78, 0x7c, 0x80] {
        raw[off..off + 4].fill(0xff);
    }
    raw[0x1c..0x20].copy_from_slice(&OBJE_TAG.0);
    raw[0x20..0x22].copy_from_slice(&speed.to_be_bytes());
    raw[0x2c..0x2e].copy_from_slice(&0xffffu16.to_be_bytes());
    raw[0x50..0x52].copy_from_slice(&90i16.to_be_bytes());
    raw[0x68..0x6a].copy_from_slice(&dmg_type.to_be_bytes());
    raw[0x6a..0x6c].copy_from_slice(&dmg_flags.to_be_bytes());
    raw[0x6c..0x6e].copy_from_slice(&dmg_base.to_be_bytes());
    raw[0x70..0x72].copy_from_slice(&radius_base.to_be_bytes());
    raw[0x76..0x78].copy_from_slice(&0x0100i16.to_be_bytes());

    let proj_def = ProjectileDefinition::from_bytes(tag, &raw).expect("valid synthetic proj");
    let physics = ObjectPhysics {
        damage_modifiers: [0x0100; 9],
        ..ObjectPhysics::default()
    };
    let flight_def = FlightDefinition::new(&proj_def, physics, Default::default());
    world
        .catalog
        .objects
        .entry(OBJE_TAG)
        .or_insert_with(|| gauntlet_obje(400));
    world.catalog.insert_projectile(tag, proj_def);
    world
        .catalog
        .flights
        .insert(tag, std::sync::Arc::new(flight_def));
}

#[allow(clippy::too_many_arguments)]
fn add_combat_monster_def(
    world: &mut EngineWorld,
    tag: FourCC,
    def_flags: u32,
    cost: i16,
    speed: i16,
    vitality: i16,
    atk_flags: u16,
    proj: FourCC,
    min_range: i16,
    max_range: i16,
    velocity: i16,
    recovery: i16,
) -> usize {
    let mut mons = vec![0u8; 0x224];
    mons[0x00..0x04].copy_from_slice(&(0x0020_0000u32 | def_flags).to_be_bytes());
    mons[0x04..0x08].copy_from_slice(&COLL_TAG.0);
    mons[0x5c..0x6c].fill(0xff);
    for (off, val) in [
        (0x08, 0i16),
        (0x0a, 0),
        (0x0e, 2),
        (0x10, -1),
        (0x5a, 64),
        (0x6e, 12 * WORLD_UNITS_PER_CELL as i16),
        (0x70, 10 * WORLD_UNITS_PER_CELL as i16),
        (0x78, 16 * WORLD_UNITS_PER_CELL as i16),
        (0x7e, speed),
        (0x82, 1),
        (0x88, 1),
        (0x1b6, 1),
        (0x1f6, cost),
    ] {
        mons[off..off + 2].copy_from_slice(&val.to_be_bytes());
    }
    mons[0x84..0x88].copy_from_slice(&OBJE_TAG.0);
    for off in [
        0x3c, 0x18c, 0x194, 0x1a0, 0x1a4, 0x1ac, 0x1e4, 0x1e8, 0x1ec, 0x204, 0x208, 0x20c, 0x210,
        0x220,
    ] {
        mons[off..off + 4].fill(0xff);
    }

    let o = 0x8c;
    mons[o..o + 2].copy_from_slice(&atk_flags.to_be_bytes());
    mons[o + 4..o + 8].copy_from_slice(&proj.0);
    mons[o + 0x08..o + 0x0a].copy_from_slice(&min_range.to_be_bytes());
    mons[o + 0x0a..o + 0x0c].copy_from_slice(&max_range.to_be_bytes());
    mons[o + 0x0c..o + 0x0e].copy_from_slice(&1u16.to_be_bytes());
    mons[o + 0x0e..o + 0x10].copy_from_slice(&1i16.to_be_bytes());
    for j in 1..4 {
        mons[o + 0x0c + 8 * j + 2..o + 0x0c + 8 * j + 4].copy_from_slice(&(-1i16).to_be_bytes());
    }
    mons[o + 0x2c..o + 0x2e].copy_from_slice(&0i16.to_be_bytes());
    mons[o + 0x2e..o + 0x30].copy_from_slice(&velocity.to_be_bytes());
    mons[o + 0x34..o + 0x36].copy_from_slice(&recovery.to_be_bytes());

    let mut def = MonsterDefinition::from_bytes(tag, &mons).expect("valid synthetic mons");
    def.ai.headers = world
        .collections
        .get(&COLL_TAG)
        .cloned()
        .unwrap_or_default();
    def.speed = speed;
    def.field_1b6 = 1;
    def.object_vitality = vitality;
    def.object_modifiers = [0x0100; 9];
    let idx = world.monster_definitions.len();
    world.monster_definitions.push(def);
    idx
}

fn build_gauntlet_sim(cell_w: i32, cell_h: i32, game_type: i16) -> (Simulation, GauntletDefs) {
    let mut sim = Simulation::new(0x55aa_33cc);
    sim.command_lead = 1;
    let mut w = EngineWorld::default();
    w.mode = 1;
    w.game_type = game_type;
    w.local_player = 0;
    w.formation_globals.gameplay_version = 0x73c;
    w.mesh_cells = (cell_w, cell_h);
    let n = (cell_w * cell_h) as usize;
    w.cells = MeshCells {
        width: cell_w,
        height: cell_h,
        flags: vec![0x0066; n],
        models: vec![-1; n],
    }
    .into();
    w.heights = vec![(0, -0x1000); n].into();
    w.collections.insert(
        COLL_TAG,
        vec![
            gauntlet_sequence(2),
            gauntlet_sequence(2),
            gauntlet_sequence(4),
        ],
    );

    w.players.players.push(Player {
        flags: 0x41,
        field_09: 1,
        team: -1,
        field_0b: -1,
        id: 0,
    });
    for &(net_id, team) in &[(1u8, 0i8), (2u8, 1i8)] {
        let p_idx = w.players.players.len() as i16;
        w.players.players.push(Player {
            flags: 0x01,
            field_09: 0,
            team,
            field_0b: team,
            id: i32::from(net_id),
        });
        w.players.teams.push(Team {
            flags: 0,
            players: 1,
            player: p_idx,
        });
    }
    w.players.occupied_teams = 2;

    let sword_proj = FourCC::new(*b"gswd");
    let arrow_proj = FourCC::new(*b"garw");
    let bomb_proj = FourCC::new(*b"gbmb");
    let wight_proj = FourCC::new(*b"gwgt");

    register_combat_proj(
        &mut w,
        sword_proj,
        PROJECTILE_FLAG_DETONATES_AT_CREATION,
        1,
        0,
        75,
        0,
        0,
    );
    register_combat_proj(&mut w, arrow_proj, 0, 5, 0, 65, 0, 340);
    register_combat_proj(
        &mut w,
        bomb_proj,
        0,
        4,
        DAMAGE_FLAG_AREA,
        180,
        2 * WORLD_UNITS_PER_CELL as i16,
        260,
    );
    register_combat_proj(
        &mut w,
        wight_proj,
        PROJECTILE_FLAG_DETONATES_WITHOUT_TARGET | PROJECTILE_FLAG_DETONATES_AT_CREATION,
        4,
        DAMAGE_FLAG_AREA,
        360,
        3 * WORLD_UNITS_PER_CELL as i16,
        0,
    );

    let warrior = add_combat_monster_def(
        &mut w,
        FourCC::new(*b"gwrr"),
        0,
        2,
        32,
        400,
        0,
        sword_proj,
        0,
        (WORLD_UNITS_PER_CELL + 192) as i16,
        0,
        15,
    );
    let archer = add_combat_monster_def(
        &mut w,
        FourCC::new(*b"garc"),
        0,
        3,
        30,
        260,
        0,
        arrow_proj,
        2 * WORLD_UNITS_PER_CELL as i16,
        12 * WORLD_UNITS_PER_CELL as i16,
        340,
        28,
    );
    let bomber = add_combat_monster_def(
        &mut w,
        FourCC::new(*b"gbom"),
        0,
        4,
        26,
        240,
        0,
        bomb_proj,
        2 * WORLD_UNITS_PER_CELL as i16,
        9 * WORLD_UNITS_PER_CELL as i16,
        260,
        40,
    );
    let wight = add_combat_monster_def(
        &mut w,
        FourCC::new(*b"gwgh"),
        0x0000_0400,
        2,
        30,
        220,
        0x00c0,
        wight_proj,
        0,
        WORLD_UNITS_PER_CELL as i16,
        0,
        10,
    );

    w.statistics = Statistics::new_map(&w.players, &[]);
    w.game.state = 1;
    w.game.timer = 9_000;
    w.game.game_time = 9_000;
    let cells_copy = (*w.cells).clone();
    sim.game_type = Some(game_type);
    sim.set_engine_world(w);
    sim.engine_terrain = Some(cells_copy);
    sim.combat.flight.terrain = Some(FlightTerrain::flat(cell_w, cell_h, 0));

    (
        sim,
        GauntletDefs {
            warrior,
            archer,
            bomber,
            wight,
        },
    )
}

fn spawn_combat_unit(
    sim: &mut Simulation,
    def_idx: usize,
    owner_player_idx: i16,
    team: i16,
    pos_wu: (i32, i32),
    hp: i16,
    max_hp: i16,
) -> (usize, u16) {
    let idx = sim.engine.monsters.len();
    let identifier = (10_000 + idx) as i16;
    let speed = sim.engine.monster_definitions[def_idx].speed.max(12);
    let mut object = EngineObject::new(1_000 + idx as i32, COLL_TAG);
    object.identifier = identifier;
    object.sequence = 0;
    object.ticks_per_frame = 2;
    object.scale = 0x0100;
    object.flags = 0x0440_0410;
    object.kind = 2;
    object.owner = owner_player_idx;
    object.vitality = i32::from(hp);
    object.max_vitality = i32::from(max_hp);

    sim.engine.monsters.push(EngineMonster {
        index: idx,
        identifier,
        first_draw: 0,
        definition: def_idx,
        object,
        mode: 6,
        anim_state: 0,
        speed,
        position: pos_wu,
        flags: 0x9002,
        flags_8: 0,
        neighbours: 0,
        impassable: (1 << 14) | (1 << 15) | (1 << 3),
        ambient: None,
        unmodelled: None,
        mirrored: false,
        team,
        owner: owner_player_idx,
        facing: if team == 0 { 0 } else { 0x8000 },
        formation: MonsterFormation::default(),
        cell_link: idx as u64 + 1,
        flying_height: 0,
    });
    sim.engine.combat_mut(idx).inventory_size = 9;
    sim.engine
        .movers
        .resize_with(sim.engine.monsters.len(), || None);

    let uid = u32::from(identifier as u16);
    let world_pos = sim.command_point_to_world(pos_wu.0, pos_wu.1);
    let mut entity = UnitEntity::new(
        uid,
        sim.engine.monster_definitions[def_idx].tag,
        team.max(0) as u8,
        world_pos,
        UnitEntity::DEFAULT_SPEED,
        UnitEntity::DEFAULT_SPEED,
    );
    entity.engine = Some(gauntlet_mover(pos_wu, speed));
    sim.units.insert(uid, entity);
    let spawned = vec![sim.engine.monsters[idx].clone()];
    sim.apply_engine_unit_objects(&spawned);

    let def = &sim.engine.monster_definitions[def_idx];
    let tag_u32 = u32::from_be_bytes(def.tag.0);
    if let Some(row_idx) = sim.engine.statistics.find_unit(owner_player_idx, tag_u32) {
        sim.engine
            .statistics
            .adjust_unit_statistics(row_idx as i16, 1, i32::from(hp));
    } else {
        sim.engine.statistics.units.push(UnitRow {
            tag: tag_u32,
            owner: owner_player_idx,
            custom: true,
            mons: 0,
            mons_tag: tag_u32,
            costs: Some(UnitCosts {
                cost: def.ai.word(0x1f6),
                class: def.field_1b6,
                max_hit_points: max_hp,
                flags: def.flags,
            }),
            totals: UnitStatistics {
                total: 1,
                total_hit_points: i32::from(hp),
                alive: 1,
                hit_points_and_damage: i32::from(hp),
                ..UnitStatistics::default()
            },
            deleted: false,
        });
    }

    (idx, identifier as u16)
}

fn cell_pos(cx: i32, cy: i32) -> (i32, i32) {
    (
        cx * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
        cy * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
    )
}

fn set_elevated_rect(sim: &mut Simulation, x0: i32, x1: i32, y0: i32, y1: i32, z: i16) {
    let (cw, ch) = sim.engine.mesh_cells;
    for cy in y0.max(0)..y1.min(ch) {
        for cx in x0.max(0)..x1.min(cw) {
            sim.engine.heights[(cy * cw + cx) as usize].0 = z;
        }
    }
}

#[test]
fn ranged_squad_stays_screened_across_opening_to_claim_transition_on_lmoth() {
    for seed in [11u32, 23, 37, 51, 89, 104] {
        let (mut sim, defs) = build_gauntlet_sim(64, 64, GAME_TYPE_LAST_MAN_ON_THE_HILL);
        set_elevated_rect(&mut sim, 5, 14, 24, 40, 420);
        let hill_pos = cell_pos(32, 32);
        sim.engine
            .flag_data
            .new_flag(9100, None, -1, -1, 0, 0, hill_pos);

        let mut melee_ids = Vec::new();
        let mut archer_ids = Vec::new();
        for i in 0..10 {
            let (_, uid) = spawn_combat_unit(
                &mut sim,
                defs.warrior,
                1,
                0,
                cell_pos(11 + (i % 2), 29 + (i / 2)),
                400,
                400,
            );
            melee_ids.push(uid);
        }
        for i in 0..6 {
            let (_, uid) = spawn_combat_unit(
                &mut sim,
                defs.archer,
                1,
                0,
                cell_pos(8 + (i % 2), 30 + (i / 2)),
                260,
                260,
            );
            archer_ids.push(uid);
        }
        let mut enemy_slots = Vec::new();
        for i in 0..12 {
            let (slot, _) = spawn_combat_unit(
                &mut sim,
                defs.warrior,
                2,
                1,
                cell_pos(50 + (i % 2), 28 + (i / 2)),
                400,
                400,
            );
            enemy_slots.push(slot);
        }
        for i in 0..4 {
            let (slot, _) =
                spawn_combat_unit(&mut sim, defs.archer, 2, 1, cell_pos(54, 30 + i), 260, 260);
            enemy_slots.push(slot);
        }

        let mut brain = BotBrain::with_difficulty(seed, 1, 0, BotDifficulty::Hard);
        let mut last_van_goal = cell_pos(12, 32);
        for tick in (0..=1100u32).step_by(10) {
            sim.current_tick = tick;
            sim.engine.game.timer = (9_000 - tick as i32).max(1);
            if tick >= 300 && tick % 60 == 0 {
                for &slot in &enemy_slots {
                    if sim.engine.monsters[slot].position.0 > 35 * WORLD_UNITS_PER_CELL {
                        sim.engine.monsters[slot].position.0 -= WORLD_UNITS_PER_CELL;
                    }
                }
            }
            let pkts = brain.tick_at(&sim, tick);
            if let Some(plan) = brain.strategic_plan()
                && let Some(alloc) = plan.allocation.as_ref()
            {
                let van = alloc
                    .assignments
                    .iter()
                    .find(|a| a.slot == SquadSlot::VanguardCenter);
                let rng = alloc
                    .assignments
                    .iter()
                    .find(|a| a.slot == SquadSlot::RangedMain);
                if let (Some(v), Some(r)) = (van, rng) {
                    last_van_goal = v.task.goal_pos;
                    let dist = distance2d(
                        r.task.goal_pos.0 - v.task.goal_pos.0,
                        r.task.goal_pos.1 - v.task.goal_pos.1,
                    );
                    assert!(
                        dist <= 14 * WORLD_UNITS_PER_CELL,
                        "seed={seed} tick={tick} phase={:?}: RangedMain task {:?} at {:?} split {} WU (>14 cells) from VanguardCenter {:?} at {:?}",
                        plan.phase,
                        r.task.kind,
                        r.task.goal_pos,
                        dist,
                        v.task.kind,
                        v.task.goal_pos,
                    );
                    let r_threat_d = distance2d(
                        r.task.goal_pos.0 - v.task.facing_pos.0,
                        r.task.goal_pos.1 - v.task.facing_pos.1,
                    );
                    let v_threat_d = distance2d(
                        v.task.goal_pos.0 - v.task.facing_pos.0,
                        v.task.goal_pos.1 - v.task.facing_pos.1,
                    );
                    assert!(
                        r_threat_d + 3 * WORLD_UNITS_PER_CELL >= v_threat_d,
                        "seed={seed} tick={tick}: RangedMain goal {:?} placed unscreened ahead of VanguardCenter {:?} toward threat {:?}",
                        r.task.goal_pos,
                        v.task.goal_pos,
                        v.task.facing_pos,
                    );
                }
            }
            for pkt in &pkts {
                if let CommandPayload::Movement(m) = &pkt.payload {
                    if m.unit_ids.iter().all(|id| melee_ids.contains(id))
                        && let Some(wp) = m.waypoints.last()
                    {
                        last_van_goal = (wp.x, wp.y);
                    }
                    if m.unit_ids.iter().all(|id| archer_ids.contains(id))
                        && let Some(wp) = m.waypoints.last()
                    {
                        let wp_dist = distance2d(wp.x - last_van_goal.0, wp.y - last_van_goal.1);
                        assert!(
                            wp_dist <= 16 * WORLD_UNITS_PER_CELL,
                            "seed={seed} tick={tick}: RangedMain move waypoint ({}, {}) split {} WU from vanguard goal {:?}",
                            wp.x,
                            wp.y,
                            wp_dist,
                            last_van_goal,
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn detonator_flanks_around_engaged_melee_and_detonates_into_enemy_ball() {
    for &game_type in &[GAME_TYPE_BODY_COUNT, GAME_TYPE_LAST_MAN_ON_THE_HILL] {
        let (mut sim, defs) = build_gauntlet_sim(64, 64, game_type);
        if game_type == GAME_TYPE_LAST_MAN_ON_THE_HILL {
            sim.engine
                .flag_data
                .new_flag(9200, None, -1, -1, 0, 0, cell_pos(28, 32));
        }

        let mut friendly_melee_slots = Vec::new();
        for i in 0..6 {
            let (slot, _) =
                spawn_combat_unit(&mut sim, defs.warrior, 1, 0, cell_pos(26, 29 + i), 400, 400);
            friendly_melee_slots.push(slot);
        }
        let (wight_slot, wight_id) =
            spawn_combat_unit(&mut sim, defs.wight, 1, 0, cell_pos(22, 32), 220, 220);

        let mut enemy_slots = Vec::new();
        let mut enemy_ids = Vec::new();
        for i in 0..10 {
            let (slot, uid) = spawn_combat_unit(
                &mut sim,
                defs.warrior,
                2,
                1,
                cell_pos(28 + (i % 2), 29 + (i / 2)),
                400,
                400,
            );
            enemy_slots.push(slot);
            enemy_ids.push(uid);
        }
        for i in 0..4 {
            let (slot, uid) =
                spawn_combat_unit(&mut sim, defs.archer, 2, 1, cell_pos(32, 30 + i), 260, 260);
            enemy_slots.push(slot);
            enemy_ids.push(uid);
        }

        let mut brain = BotBrain::with_difficulty(404, 1, 0, BotDifficulty::Hard);
        let mut wight_special_emitted = false;
        let mut max_lateral_offset_wu = 0i32;
        let mut enemies_hit_at_pop = 0usize;
        let mut friendlies_in_core_at_pop = 0usize;
        let mut enemy_eff_at_pop = 0i32;
        let mut friendly_core_val_at_pop = 0i32;

        for tick in 0..420u32 {
            if tick == 1 {
                let hold = Myth2WorldView::new(&sim).encode_movement(
                    2,
                    &enemy_ids[..10],
                    &[cell_pos(28, 31)],
                    Some(FORMATION_SHORT_LINE),
                    Some(0x8000),
                );
                if let Some(mut p) = hold {
                    p.tick = tick + 1;
                    sim.commands_by_tick.entry(tick + 1).or_default().push(p);
                }
            }

            let w_pos = sim.engine.monsters[wight_slot].position;
            let lat = (w_pos.1 - cell_pos(26, 32).1).abs();
            max_lateral_offset_wu = max_lateral_offset_wu.max(lat);

            let pkts = brain.tick_at(&sim, tick);
            for mut pkt in pkts {
                if let CommandPayload::General(g) = &pkt.payload
                    && g.action == GENERAL_SPECIAL
                    && g.unit_ids.contains(&wight_id)
                {
                    wight_special_emitted = true;
                    let pop_pos = sim.engine.monsters[wight_slot].position;
                    let blast = 3 * WORLD_UNITS_PER_CELL;
                    let pus_radius = (blast * 3) / 4;
                    let view = Myth2WorldView::new(&sim);
                    let mut roles = mandrake_bot::RoleCache::default();
                    for &es in &enemy_slots {
                        if let Some(u) = view.unit(es)
                            && u.alive
                        {
                            let d = distance2d(u.position.0 - pop_pos.0, u.position.1 - pop_pos.1);
                            if d <= blast {
                                enemies_hit_at_pop += 1;
                                let p = roles.unit_profile(&view, es);
                                let val = u.combat_value(&p);
                                let eff = if !p.is_undead && d <= pus_radius {
                                    (val * 125) / 100
                                } else {
                                    val
                                };
                                enemy_eff_at_pop += eff;
                            }
                        }
                    }
                    for &fs in &friendly_melee_slots {
                        if let Some(u) = view.unit(fs)
                            && u.alive
                        {
                            let d = distance2d(u.position.0 - pop_pos.0, u.position.1 - pop_pos.1);
                            if d <= blast {
                                friendlies_in_core_at_pop += 1;
                                let p = roles.unit_profile(&view, fs);
                                friendly_core_val_at_pop += u.combat_value(&p);
                            }
                        }
                    }
                }
                pkt.tick = tick + 1;
                sim.commands_by_tick.entry(tick + 1).or_default().push(pkt);
            }
            sim.step_with_commands();
            assert_eq!(sim.engine_stop, None);
            if wight_special_emitted {
                break;
            }
        }

        assert!(
            max_lateral_offset_wu >= 2 * WORLD_UNITS_PER_CELL,
            "mode={game_type}: Wight starting behind engaged melee must flank laterally around friendly melee (max_lat={max_lateral_offset_wu})"
        );
        assert!(
            wight_special_emitted,
            "mode={game_type}: Wight must flank into strike pocket and emit GENERAL_SPECIAL"
        );
        assert!(
            enemies_hit_at_pop >= 3,
            "mode={game_type}: Wight detonation must catch >= 3 enemies in blast radius, got {enemies_hit_at_pop}"
        );
        assert!(
            friendlies_in_core_at_pop <= 1
                && friendlies_in_core_at_pop * 3 <= enemies_hit_at_pop
                && friendly_core_val_at_pop * 4 <= enemy_eff_at_pop,
            "mode={game_type}: Wight detonation must avoid heavy friendly melee splash (friendlies={friendlies_in_core_at_pop}, enemies={enemies_hit_at_pop}, friendly_val={friendly_core_val_at_pop}, enemy_eff={enemy_eff_at_pop})"
        );
    }
}

#[test]
fn vanguard_holds_unified_block_snaps_formation_and_gang_focuses_enemy_melee_hammer() {
    let (mut sim, defs) = build_gauntlet_sim(64, 64, GAME_TYPE_BODY_COUNT);
    let mut friendly_melee_slots = Vec::new();
    let mut friendly_melee_ids = Vec::new();
    for i in 0..10 {
        let (slot, uid) = spawn_combat_unit(
            &mut sim,
            defs.warrior,
            1,
            0,
            cell_pos(16 + (i % 2), 29 + (i / 2)),
            400,
            400,
        );
        friendly_melee_slots.push(slot);
        friendly_melee_ids.push(uid);
    }
    let mut friendly_archer_slots = Vec::new();
    for i in 0..4 {
        let (slot, _) =
            spawn_combat_unit(&mut sim, defs.archer, 1, 0, cell_pos(12, 30 + i), 260, 260);
        friendly_archer_slots.push(slot);
    }

    let mut enemy_melee_slots = Vec::new();
    let mut enemy_melee_ids = Vec::new();
    for i in 0..12 {
        let (slot, uid) = spawn_combat_unit(
            &mut sim,
            defs.warrior,
            2,
            1,
            cell_pos(28 + (i % 2), 28 + (i / 2)),
            400,
            400,
        );
        enemy_melee_slots.push(slot);
        enemy_melee_ids.push(uid);
    }
    spawn_combat_unit(&mut sim, defs.wight, 2, 1, cell_pos(38, 31), 220, 220);

    let mut brain = BotBrain::with_difficulty(777, 1, 0, BotDifficulty::Hard);
    let pkts0 = brain.tick_at(&sim, 0);
    let alloc0 = brain
        .strategic_plan()
        .and_then(|p| p.allocation.as_ref())
        .expect("initial tactical allocation");
    let van_groups: Vec<_> = alloc0
        .assignments
        .iter()
        .filter(|a| a.role == UnitRole::MeleeVanguard)
        .collect();
    assert_eq!(
        van_groups.len(),
        1,
        "10 friendly melee facing 12 concentrated enemy melee on flat ground must stay in one unified VanguardCenter block: {van_groups:?}"
    );
    assert_eq!(van_groups[0].slot, SquadSlot::VanguardCenter);
    assert_eq!(van_groups[0].unit_indices.len(), 10);

    for (k, &slot) in friendly_melee_slots.iter().enumerate() {
        sim.engine.monsters[slot].position = cell_pos(24 + (k as i32 % 2), 29 + (k as i32 / 2));
    }
    for (k, &slot) in friendly_archer_slots.iter().enumerate() {
        sim.engine.monsters[slot].position = cell_pos(19, 30 + k as i32);
    }
    let mut pkts_clash = brain.tick_at(&sim, 240);
    pkts_clash.extend(brain.tick_at(&sim, 260));
    let snapped_compact = pkts_clash.iter().any(|p| match &p.payload {
        CommandPayload::Movement(m) => {
            m.unit_ids.iter().any(|id| friendly_melee_ids.contains(id))
                && matches!(m.formation, FORMATION_SHORT_LINE | FORMATION_LONG_LINE)
                && m.formation != FORMATION_LOOSE_LINE
        }
        _ => false,
    });
    assert!(
        snapped_compact,
        "vanguard closing on 12 non-AoE enemy melee with enemy Wight 10 cells back must snap out of LOOSE_LINE into SHORT_LINE/LONG_LINE: pkts0={pkts0:?} pkts_clash={pkts_clash:?}"
    );

    for (k, &slot) in friendly_melee_slots.iter().take(4).enumerate() {
        sim.engine.monsters[slot].position = cell_pos(27, 29 + k as i32);
        sim.engine.monsters[slot].flags |= 0x0008;
        sim.engine.combat_mut(slot).target = enemy_melee_slots[k + 1] as i16;
    }
    let wounded_enemy_slot = enemy_melee_slots[0];
    let wounded_enemy_id = enemy_melee_ids[0];
    sim.engine.monsters[wounded_enemy_slot].position = cell_pos(28, 30);
    sim.engine.monsters[wounded_enemy_slot].object.vitality = 260;

    let pkts_focus = brain.tick_at(&sim, 300);
    let focus_attackers = pkts_focus.iter().find_map(|p| match &p.payload {
        CommandPayload::Target(t) if t.target_ids == vec![wounded_enemy_id] => {
            Some(t.unit_ids.clone())
        }
        _ => None,
    });
    let attackers = focus_attackers.unwrap_or_else(|| {
        panic!("engaged front-rank melee must gang-focus wounded enemy warrior: {pkts_focus:?}")
    });
    assert!(
        (2..=3).contains(&attackers.len()),
        "gang-focus must converge 2..=3 melee attackers onto wounded front-rank enemy, got {attackers:?}"
    );
    let clobbered_same_tick = pkts_focus.iter().any(|p| match &p.payload {
        CommandPayload::Movement(m) => attackers.iter().any(|uid| m.unit_ids.contains(uid)),
        _ => false,
    });
    assert!(
        !clobbered_same_tick,
        "newly issued melee Target gang-focus attackers must never be overwritten by a same-tick squad Movement order: {pkts_focus:?}"
    );
}

#[test]
fn lmoth_main_army_ignores_lone_skirmisher_decoy_and_holds_hill() {
    let (mut sim, defs) = build_gauntlet_sim(64, 64, GAME_TYPE_LAST_MAN_ON_THE_HILL);
    let hill_pos = cell_pos(32, 32);
    sim.engine
        .flag_data
        .new_flag(9300, None, -1, -1, 0, 0, hill_pos);

    for i in 0..10 {
        spawn_combat_unit(
            &mut sim,
            defs.warrior,
            1,
            0,
            cell_pos(30 + (i % 2), 30 + (i / 2)),
            400,
            400,
        );
    }
    for i in 0..4 {
        spawn_combat_unit(&mut sim, defs.archer, 1, 0, cell_pos(27, 30 + i), 260, 260);
    }
    for i in 0..10 {
        spawn_combat_unit(
            &mut sim,
            defs.warrior,
            2,
            1,
            cell_pos(48 + (i % 2), 30 + (i / 2)),
            400,
            400,
        );
    }
    for i in 0..4 {
        spawn_combat_unit(&mut sim, defs.archer, 2, 1, cell_pos(52, 30 + i), 260, 260);
    }
    spawn_combat_unit(&mut sim, defs.bomber, 2, 1, cell_pos(23, 24), 240, 240);

    let mut brain = BotBrain::with_difficulty(909, 1, 0, BotDifficulty::Hard);
    let _ = brain.tick_at(&sim, 300);
    let alloc = brain
        .strategic_plan()
        .and_then(|p| p.allocation.as_ref())
        .expect("LMOTH allocation computed");

    let van = alloc
        .assignments
        .iter()
        .find(|a| a.slot == SquadSlot::VanguardCenter)
        .expect("VanguardCenter assigned");
    let rng = alloc
        .assignments
        .iter()
        .find(|a| a.slot == SquadSlot::RangedMain)
        .expect("RangedMain assigned");

    assert_eq!(
        van.task.kind,
        SquadTaskKind::HoldZone,
        "VanguardCenter must stay on HoldZone instead of chasing a lone Dwarf decoy: {:?}",
        van.task
    );
    assert!(
        matches!(
            rng.task.kind,
            SquadTaskKind::HoldZone | SquadTaskKind::PerchOverwatch
        ) && distance2d(
            rng.task.goal_pos.0 - hill_pos.0,
            rng.task.goal_pos.1 - hill_pos.1
        ) <= 14 * WORLD_UNITS_PER_CELL,
        "RangedMain must remain tethered near the LMOTH hill instead of chasing the decoy: {:?}",
        rng.task
    );
}

#[test]
fn body_count_1v1_trailing_on_damage_breaks_passive_camp_early() {
    let (mut sim, defs) = build_gauntlet_sim(64, 64, GAME_TYPE_BODY_COUNT);
    for i in 0..6 {
        spawn_combat_unit(&mut sim, defs.warrior, 1, 0, cell_pos(12, 29 + i), 400, 400);
    }
    for i in 0..3 {
        spawn_combat_unit(&mut sim, defs.archer, 1, 0, cell_pos(10, 30 + i), 260, 260);
    }
    for i in 0..4 {
        spawn_combat_unit(&mut sim, defs.warrior, 2, 1, cell_pos(46, 30 + i), 400, 400);
    }

    let mut added_taken = false;
    for row in &mut sim.engine.statistics.units {
        if row.owner == 1 && !added_taken {
            row.totals.damage_taken = 240;
            added_taken = true;
        } else if row.owner == 2 {
            row.totals.damage_dealt = 240;
        }
    }

    sim.engine.game.timer = 2_400;
    let view = Myth2WorldView::new(&sim);
    assert_eq!(view.team_damage_score(0), Some((0, 240)));
    assert_eq!(view.team_damage_score(1), Some((240, 0)));

    let terrain = TerrainGrid::from_world_view(&view);
    let mut roles = mandrake_bot::RoleCache::default();
    let snapshot = mandrake_bot::strategy::build_world_snapshot_view(&view, &mut roles, 1, 0);
    let influence = terrain.build_influence(&snapshot.friendly_points, &snapshot.enemy_points);

    let mut gp = GamePlan::new(GameDoctrine::HighGroundAnchor, 0, 480);
    gp.active_play_start_tick = Some(0);
    gp.last_combat_tick = Some(0);
    gp.phase = GamePhase::SkirmishAndTrade;
    gp.phase_entered_tick = 0;

    update_game_plan(
        &mut gp,
        &view,
        BODY_COUNT_TRAILING_STALEMATE_TICKS + 30,
        0,
        &snapshot,
        &terrain,
        &influence,
    );
    const {
        assert!(
            BODY_COUNT_TRAILING_STALEMATE_TICKS + 30 < BODY_COUNT_STALEMATE_TICKS,
            "shortened trailing stalemate check must run well before 1200 ticks"
        );
    }
    assert!(
        matches!(gp.phase, GamePhase::DecisiveCommit { .. }),
        "1v1 Body Count bot trailing by 240 damage must break passive SkirmishAndTrade camp at {} ticks (and must not enter ProtectLead despite army-value advantage), got {:?}",
        BODY_COUNT_TRAILING_STALEMATE_TICKS + 30,
        gp.phase
    );
}

#[test]
fn full_battle_hard_bot_vs_scripted_human_hammer_controller() {
    let (mut sim, defs) = build_gauntlet_sim(64, 64, GAME_TYPE_BODY_COUNT);

    let mut bot_melee_slots = Vec::new();
    let mut bot_archer_slots = Vec::new();
    for i in 0..14 {
        let (slot, _) = spawn_combat_unit(
            &mut sim,
            defs.warrior,
            1,
            0,
            cell_pos(15 + (i % 2), 26 + (i / 2)),
            400,
            400,
        );
        bot_melee_slots.push(slot);
    }
    for i in 0..6 {
        let (slot, _) =
            spawn_combat_unit(&mut sim, defs.archer, 1, 0, cell_pos(11, 29 + i), 260, 260);
        bot_archer_slots.push(slot);
    }
    let (_, bot_wight_id) =
        spawn_combat_unit(&mut sim, defs.wight, 1, 0, cell_pos(12, 32), 220, 220);

    let mut human_melee_slots = Vec::new();
    let mut human_melee_ids = Vec::new();
    for i in 0..14 {
        let (slot, uid) = spawn_combat_unit(
            &mut sim,
            defs.warrior,
            2,
            1,
            cell_pos(47 + (i % 2), 26 + (i / 2)),
            400,
            400,
        );
        human_melee_slots.push(slot);
        human_melee_ids.push(uid);
    }
    let mut human_archer_slots = Vec::new();
    let mut human_archer_ids = Vec::new();
    for i in 0..6 {
        let (slot, uid) =
            spawn_combat_unit(&mut sim, defs.archer, 2, 1, cell_pos(52, 29 + i), 260, 260);
        human_archer_slots.push(slot);
        human_archer_ids.push(uid);
    }
    let (human_wight_slot, human_wight_id) =
        spawn_combat_unit(&mut sim, defs.wight, 2, 1, cell_pos(50, 24), 220, 220);

    let mut bot = BotBrain::with_difficulty(2026, 1, 0, BotDifficulty::Hard);
    let sim_players = sim.engine.players.players.len();
    let mut bot_cmd_ticks = Vec::new();
    let mut bot_popped_wight = false;
    let mut bot_melee_gang_focus_count = 0usize;
    let mut human_popped_wight = false;

    for tick in 0..840u32 {
        let rng_before = sim.rng.state;
        let draws_before = sim.engine_sites.total();
        let bot_pkts = bot.tick_at(&sim, tick);
        assert_eq!(sim.rng.state, rng_before);
        assert_eq!(sim.engine_sites.total(), draws_before);

        let mut tick_focus_ids = BTreeSet::new();
        for pkt in &bot_pkts {
            assert!(is_valid_dedicated_myth2_command(
                pkt.command_type.to_u8(),
                &pkt.raw_payload,
                sim_players
            ));
            match &pkt.payload {
                CommandPayload::General(g)
                    if g.action == GENERAL_SPECIAL && g.unit_ids.contains(&bot_wight_id) =>
                {
                    bot_popped_wight = true;
                }
                CommandPayload::Target(t) if t.unit_ids.len() >= 2 => {
                    let is_melee_focus = t.unit_ids.iter().all(|&uid| {
                        bot_melee_slots
                            .iter()
                            .any(|&s| sim.engine.monsters[s].identifier as u16 == uid)
                    });
                    if is_melee_focus {
                        bot_melee_gang_focus_count += 1;
                        tick_focus_ids.extend(t.unit_ids.iter().copied());
                    }
                }
                _ => {}
            }
        }
        if !tick_focus_ids.is_empty() {
            for pkt in &bot_pkts {
                if let CommandPayload::Movement(m) = &pkt.payload {
                    assert!(
                        m.unit_ids.iter().all(|id| !tick_focus_ids.contains(id)),
                        "tick={tick}: bot clobbered same-tick melee focus Target with Movement: {bot_pkts:?}"
                    );
                }
            }
        }

        let alive_bot_melee: Vec<(i32, i32)> = bot_melee_slots
            .iter()
            .filter_map(|&s| {
                let m = &sim.engine.monsters[s];
                (m.object.vitality > 0 && !matches!(m.mode, 13 | 14)).then_some(m.position)
            })
            .collect();
        let alive_bot_archers: Vec<(i32, i32)> = bot_archer_slots
            .iter()
            .filter_map(|&s| {
                let m = &sim.engine.monsters[s];
                (m.object.vitality > 0 && !matches!(m.mode, 13 | 14)).then_some(m.position)
            })
            .collect();
        if !alive_bot_melee.is_empty() && !alive_bot_archers.is_empty() {
            let mx = alive_bot_melee.iter().map(|p| i64::from(p.0)).sum::<i64>()
                / alive_bot_melee.len() as i64;
            let my = alive_bot_melee.iter().map(|p| i64::from(p.1)).sum::<i64>()
                / alive_bot_melee.len() as i64;
            let ax = alive_bot_archers
                .iter()
                .map(|p| i64::from(p.0))
                .sum::<i64>()
                / alive_bot_archers.len() as i64;
            let ay = alive_bot_archers
                .iter()
                .map(|p| i64::from(p.1))
                .sum::<i64>()
                / alive_bot_archers.len() as i64;
            let sep = distance2d((mx - ax) as i32, (my - ay) as i32);
            assert!(
                sep <= 16 * WORLD_UNITS_PER_CELL,
                "tick={tick}: bot archers split {} WU (>16 cells) from bot melee center",
                sep
            );
        }

        for mut pkt in bot_pkts {
            bot_cmd_ticks.push(tick);
            pkt.tick = tick + 1;
            sim.commands_by_tick.entry(tick + 1).or_default().push(pkt);
        }

        for human_pkt in scripted_human_hammer_orders(
            &sim,
            tick,
            &bot_melee_slots,
            &human_melee_slots,
            &human_melee_ids,
            &human_archer_slots,
            &human_archer_ids,
            (human_wight_slot, human_wight_id),
            &mut human_popped_wight,
        ) {
            let mut stamped = human_pkt;
            stamped.tick = tick + 1;
            sim.commands_by_tick
                .entry(tick + 1)
                .or_default()
                .push(stamped);
        }

        sim.step_with_commands();
        assert_eq!(sim.engine_stop, None);
        assert!(sim.out_of_sync.is_empty());
        if sim.engine.game.game_over {
            break;
        }
    }

    for start in 0..840u32 {
        let count = bot_cmd_ticks
            .iter()
            .filter(|&&t| t >= start && t < start + RATE_WINDOW_TICKS)
            .count();
        assert!(count <= 3, "Hard bot exceeded 3 cmds/sec at tick {start}");
    }

    let bot_remaining_hp: i32 = sim
        .engine
        .monsters
        .iter()
        .filter(|m| m.team == 0 && m.object.vitality > 0 && !matches!(m.mode, 13 | 14))
        .map(|m| m.object.vitality)
        .sum();
    let human_remaining_hp: i32 = sim
        .engine
        .monsters
        .iter()
        .filter(|m| m.team == 1 && m.object.vitality > 0 && !matches!(m.mode, 13 | 14))
        .map(|m| m.object.vitality)
        .sum();

    assert!(
        bot_popped_wight,
        "Hard bot must pop its Wight offensively against the Human Hammer instead of letting it die unused"
    );
    assert!(
        bot_melee_gang_focus_count >= 1,
        "Hard bot must emit multi-attacker melee Target gang-focus orders during the clash"
    );
    assert!(
        bot_remaining_hp + 600 >= human_remaining_hp,
        "Hard bot must trade competitively against scripted Human Hammer (bot_hp={bot_remaining_hp}, human_hp={human_remaining_hp})"
    );
}

#[allow(clippy::too_many_arguments)]
fn scripted_human_hammer_orders(
    sim: &Simulation,
    tick: u32,
    bot_melee_slots: &[usize],
    human_melee_slots: &[usize],
    human_melee_ids: &[u16],
    human_archer_slots: &[usize],
    human_archer_ids: &[u16],
    human_wight: (usize, u16),
    human_popped_wight: &mut bool,
) -> Vec<CommandPacket> {
    if !tick.is_multiple_of(30) {
        return Vec::new();
    }
    let view = Myth2WorldView::new(sim);
    let mut out = Vec::new();

    let alive_bot_melee: Vec<(usize, (i32, i32), i32, u16)> = bot_melee_slots
        .iter()
        .copied()
        .filter_map(|s| {
            let m = &sim.engine.monsters[s];
            (m.object.vitality > 0 && !matches!(m.mode, 13 | 14)).then_some((
                s,
                m.position,
                m.object.vitality,
                m.identifier as u16,
            ))
        })
        .collect();
    if alive_bot_melee.is_empty() {
        return out;
    }
    let bot_cx = (alive_bot_melee
        .iter()
        .map(|e| i64::from(e.1.0))
        .sum::<i64>()
        / alive_bot_melee.len() as i64) as i32;
    let bot_cy = (alive_bot_melee
        .iter()
        .map(|e| i64::from(e.1.1))
        .sum::<i64>()
        / alive_bot_melee.len() as i64) as i32;

    let alive_human_melee: Vec<(usize, u16, (i32, i32))> = human_melee_slots
        .iter()
        .copied()
        .zip(human_melee_ids.iter().copied())
        .filter_map(|(s, uid)| {
            let m = &sim.engine.monsters[s];
            (m.object.vitality > 0 && !matches!(m.mode, 13 | 14)).then_some((s, uid, m.position))
        })
        .collect();

    if !*human_popped_wight {
        let (ws, wid) = human_wight;
        let wm = &sim.engine.monsters[ws];
        if wm.object.vitality > 0 && !matches!(wm.mode, 13 | 14) {
            let near_bots = alive_bot_melee
                .iter()
                .filter(|e| {
                    distance2d(e.1.0 - wm.position.0, e.1.1 - wm.position.1)
                        <= 3 * WORLD_UNITS_PER_CELL
                })
                .count();
            let near_allies = alive_human_melee
                .iter()
                .filter(|h| {
                    distance2d(h.2.0 - wm.position.0, h.2.1 - wm.position.1)
                        <= 3 * WORLD_UNITS_PER_CELL
                })
                .count();
            if near_bots >= 3 && near_allies == 0 {
                *human_popped_wight = true;
                if let Some(pkt) = encode_general(2, GENERAL_SPECIAL, &[wid]) {
                    out.push(pkt);
                }
            } else if tick.is_multiple_of(60) {
                let flank_pt = if wm.position.0 > bot_cx + 4 * WORLD_UNITS_PER_CELL {
                    (
                        bot_cx + 3 * WORLD_UNITS_PER_CELL,
                        bot_cy - 6 * WORLD_UNITS_PER_CELL,
                    )
                } else {
                    (bot_cx, bot_cy - 2 * WORLD_UNITS_PER_CELL)
                };
                if let Some(pkt) = view.encode_movement(2, &[wid], &[flank_pt], None, None) {
                    out.push(pkt);
                }
            }
        }
    }

    if !alive_human_melee.is_empty() {
        let h_cx = (alive_human_melee
            .iter()
            .map(|h| i64::from(h.2.0))
            .sum::<i64>()
            / alive_human_melee.len() as i64) as i32;
        let engaged_target = alive_bot_melee
            .iter()
            .filter(|e| {
                alive_human_melee
                    .iter()
                    .filter(|h| {
                        distance2d(h.2.0 - e.1.0, h.2.1 - e.1.1) <= 3 * WORLD_UNITS_PER_CELL + 256
                    })
                    .count()
                    >= 2
            })
            .min_by_key(|e| (e.2, e.3));

        if let Some(&(_, tpos, _, tid)) = engaged_target {
            let mut gang: Vec<(i32, u16)> = alive_human_melee
                .iter()
                .filter_map(|&(_, uid, pos)| {
                    let d = distance2d(pos.0 - tpos.0, pos.1 - tpos.1);
                    (d <= 4 * WORLD_UNITS_PER_CELL).then_some((d, uid))
                })
                .collect();
            gang.sort_by_key(|&(d, uid)| (d, uid));
            let attackers: Vec<u16> = gang.into_iter().take(3).map(|(_, uid)| uid).collect();
            if let Some(pkt) = encode_target(&sim.engine, 2, 0, &attackers, &[tid]) {
                out.push(pkt);
            }
        } else {
            let ids: Vec<u16> = alive_human_melee.iter().map(|h| h.1).collect();
            if let Some(pkt) = view.encode_movement(
                2,
                &ids,
                &[(bot_cx, bot_cy)],
                Some(FORMATION_SHORT_LINE),
                Some(0x8000),
            ) {
                out.push(pkt);
            }
        }

        let alive_archers: Vec<u16> = human_archer_slots
            .iter()
            .copied()
            .zip(human_archer_ids.iter().copied())
            .filter_map(|(s, uid)| {
                let m = &sim.engine.monsters[s];
                (m.object.vitality > 0 && !matches!(m.mode, 13 | 14)).then_some(uid)
            })
            .collect();
        if !alive_archers.is_empty() && tick.is_multiple_of(60) {
            let screen_x = (h_cx + 5 * WORLD_UNITS_PER_CELL).min(58 * WORLD_UNITS_PER_CELL);
            if let Some(pkt) = view.encode_movement(
                2,
                &alive_archers,
                &[(screen_x, bot_cy)],
                Some(FORMATION_SHORT_LINE),
                Some(0x8000),
            ) {
                out.push(pkt);
            }
        }
    }

    out
}

#[test]
fn lone_remaining_wight_in_1v1_pops_immediately_for_etiquette_but_not_with_allies_or_ffa() {
    let has_wight_pop = |pkts: &[CommandPacket], wight_id: u16| -> bool {
        pkts.iter().any(|p| {
            matches!(
                &p.payload,
                CommandPayload::General(g)
                    if g.action == GENERAL_SPECIAL && g.unit_ids.contains(&wight_id)
            )
        })
    };

    let (mut sim_a, defs_a) = build_gauntlet_sim(64, 64, GAME_TYPE_BODY_COUNT);
    let (_, wight_a) =
        spawn_combat_unit(&mut sim_a, defs_a.wight, 1, 0, cell_pos(10, 32), 220, 220);
    spawn_combat_unit(&mut sim_a, defs_a.warrior, 2, 1, cell_pos(40, 32), 400, 400);
    let mut bot_a = BotBrain::with_difficulty(801, 1, 0, BotDifficulty::Hard);
    let pkts_a = bot_a.tick_at(&sim_a, 30);
    assert!(
        has_wight_pop(&pkts_a, wight_a),
        "lone remaining Wight against 1 enemy team 30 cells away must self-pop immediately for 1v1 etiquette, got {pkts_a:?}"
    );

    let (mut sim_clock, defs_clock) = build_gauntlet_sim(64, 64, GAME_TYPE_BODY_COUNT);
    sim_clock.engine.game.state = 2;
    sim_clock.engine.game.timer = 300;
    let (_, wight_clock) = spawn_combat_unit(
        &mut sim_clock,
        defs_clock.wight,
        1,
        0,
        cell_pos(10, 32),
        220,
        220,
    );
    spawn_combat_unit(
        &mut sim_clock,
        defs_clock.warrior,
        2,
        1,
        cell_pos(40, 32),
        400,
        400,
    );
    let mut bot_clock = BotBrain::with_difficulty(802, 1, 0, BotDifficulty::Hard);
    let pkts_clock = bot_clock.tick_at(&sim_clock, 30);
    assert!(
        !has_wight_pop(&pkts_clock, wight_clock),
        "lone Wight must not concede-pop when match clock is about to expire (<= 450 ticks)"
    );

    let (mut sim_b, defs_b) = build_gauntlet_sim(64, 64, GAME_TYPE_BODY_COUNT);
    let ally_p_idx = sim_b.engine.players.players.len() as i16;
    sim_b.engine.players.players.push(Player {
        flags: 0x01,
        field_09: 0,
        team: 0,
        field_0b: 0,
        id: 3,
    });
    sim_b.engine.players.teams[0].players += 1;
    let (_, wight_b) =
        spawn_combat_unit(&mut sim_b, defs_b.wight, 1, 0, cell_pos(10, 32), 220, 220);
    spawn_combat_unit(
        &mut sim_b,
        defs_b.warrior,
        ally_p_idx,
        0,
        cell_pos(22, 32),
        400,
        400,
    );
    spawn_combat_unit(&mut sim_b, defs_b.warrior, 2, 1, cell_pos(40, 32), 400, 400);
    let mut bot_b = BotBrain::with_difficulty(803, 1, 0, BotDifficulty::Hard);
    let pkts_b = bot_b.tick_at(&sim_b, 30);
    assert!(
        !has_wight_pop(&pkts_b, wight_b),
        "Wight must not concede-pop while an allied non-detonator unit remains alive, got {pkts_b:?}"
    );

    let (mut sim_c, defs_c) = build_gauntlet_sim(64, 64, GAME_TYPE_BODY_COUNT);
    let third_p_idx = sim_c.engine.players.players.len() as i16;
    sim_c.engine.players.players.push(Player {
        flags: 0x01,
        field_09: 0,
        team: 2,
        field_0b: 2,
        id: 3,
    });
    sim_c.engine.players.teams.push(Team {
        flags: 0,
        players: 1,
        player: third_p_idx,
    });
    sim_c.engine.players.occupied_teams = 3;
    let (_, wight_c) =
        spawn_combat_unit(&mut sim_c, defs_c.wight, 1, 0, cell_pos(10, 32), 220, 220);
    spawn_combat_unit(&mut sim_c, defs_c.warrior, 2, 1, cell_pos(40, 28), 400, 400);
    spawn_combat_unit(
        &mut sim_c,
        defs_c.warrior,
        third_p_idx,
        2,
        cell_pos(42, 36),
        400,
        400,
    );
    let mut bot_c = BotBrain::with_difficulty(804, 1, 0, BotDifficulty::Hard);
    let pkts_c = bot_c.tick_at(&sim_c, 30);
    assert!(
        !has_wight_pop(&pkts_c, wight_c),
        "lone Wight in multi-enemy FFA must not concede-pop while 2 enemy teams remain, got {pkts_c:?}"
    );
}

struct PregameWightPopWorld {
    tick: u32,
    pre_game: bool,
    planning_time: u32,
    profiles: Vec<UnitProfile>,
    units: Vec<UnitView>,
}

impl PregameWightPopWorld {
    fn new() -> Self {
        let base = mandrake_bot::roles::default_melee_profile();
        let profiles = vec![
            UnitProfile {
                role: UnitRole::MeleeVanguard,
                unit_weight: 200,
                ..base
            },
            UnitProfile {
                role: UnitRole::HealerSupport,
                unit_weight: 350,
                ..base
            },
            UnitProfile {
                role: UnitRole::Detonator,
                blast_radius: 3 * WORLD_UNITS_PER_CELL,
                unit_weight: 200,
                is_undead: true,
                ..base
            },
            UnitProfile {
                role: UnitRole::MeleeVanguard,
                unit_weight: 200,
                can_throw_carried: true,
                ..base
            },
        ];
        let mk =
            |slot: usize, id: u16, def: usize, p_idx: i16, team: i16, cell: (i32, i32)| UnitView {
                slot,
                id,
                definition: def,
                player_index: p_idx,
                team,
                position: cell_pos(cell.0, cell.1),
                z: 0,
                velocity: (0, 0),
                facing: 0,
                health: 200,
                max_health: 200,
                alive: true,
                controllable: true,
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
                is_vip: false,
                is_prey: false,
            };
        Self {
            tick: 15,
            pre_game: true,
            planning_time: 900,
            profiles,
            units: vec![
                mk(0, 10, 1, 0, 0, (6, 16)),
                mk(1, 11, 2, 0, 0, (8, 16)),
                mk(2, 12, 3, 0, 0, (7, 17)),
                mk(3, 20, 0, 1, 1, (30, 16)),
            ],
        }
    }
}

impl BotWorldView for PregameWightPopWorld {
    fn current_tick(&self) -> u32 {
        self.tick
    }
    fn planning_time(&self) -> u32 {
        self.planning_time
    }
    fn is_game_over(&self) -> bool {
        false
    }
    fn is_pre_game(&self) -> bool {
        self.pre_game
    }
    fn game_type(&self) -> i16 {
        GAME_TYPE_BODY_COUNT
    }
    fn game_state(&self) -> i16 {
        if self.pre_game { 0 } else { 2 }
    }
    fn game_timer(&self) -> i32 {
        if self.pre_game {
            self.planning_time as i32
        } else {
            9_000
        }
    }
    fn game_time(&self) -> i32 {
        9_000
    }
    fn resolve_player(&self, net_id: u8) -> Option<BotPlayerInfo> {
        match net_id {
            1 => Some(BotPlayerInfo {
                player_index: 0,
                team: 0,
            }),
            2 => Some(BotPlayerInfo {
                player_index: 1,
                team: 1,
            }),
            _ => None,
        }
    }
    fn teams_are_allied(&self, a: i16, b: i16) -> bool {
        a == b
    }
    fn map_cells(&self) -> (i32, i32) {
        (36, 36)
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
        self.profiles.len()
    }
    fn classify_definition(&self, def_idx: usize) -> UnitProfile {
        self.profiles[def_idx]
    }
    fn unit_count(&self) -> usize {
        self.units.len()
    }
    fn unit(&self, slot: usize) -> Option<UnitView> {
        self.units.get(slot).copied()
    }
    fn healer_action(&self, unit_slot: usize) -> Option<HealerAction> {
        (unit_slot == 0).then_some(HealerAction::Ready { untargeted: false })
    }
    fn flight_count(&self) -> usize {
        0
    }
    fn flight(&self, _index: usize) -> Option<ProjectileFlightView> {
        None
    }
    fn objective_flag_count(&self) -> usize {
        0
    }
    fn objective_flag(&self, _index: usize) -> Option<ObjectiveFlagView> {
        None
    }
}

struct GauntletMockEncoder;

impl BotCommandEncoder for GauntletMockEncoder {
    fn encode_movement(
        &self,
        bot_net_id: u8,
        unit_ids: &[u16],
        waypoints: &[(i32, i32)],
        formation: Option<i16>,
        facing: Option<u16>,
    ) -> Option<CommandPacket> {
        if unit_ids.is_empty() || waypoints.is_empty() {
            return None;
        }
        let mut raw = Vec::new();
        raw.extend_from_slice(&0u16.to_be_bytes());
        raw.extend_from_slice(&formation.unwrap_or(0).to_be_bytes());
        raw.extend_from_slice(&facing.unwrap_or(0).to_be_bytes());
        raw.extend_from_slice(&0u16.to_be_bytes());
        raw.extend_from_slice(&(unit_ids.len() as u16).to_be_bytes());
        for &id in unit_ids {
            raw.extend_from_slice(&id.to_be_bytes());
        }
        raw.extend_from_slice(&(waypoints.len() as u16).to_be_bytes());
        for &(x, y) in waypoints {
            raw.extend_from_slice(&x.to_be_bytes());
            raw.extend_from_slice(&y.to_be_bytes());
        }
        Some(CommandPacket::parse(
            0,
            bot_net_id,
            CommandType::Movement.to_u8(),
            &raw,
        ))
    }

    fn encode_target(
        &self,
        bot_net_id: u8,
        flags: u16,
        attacker_ids: &[u16],
        target_ids: &[u16],
    ) -> Option<CommandPacket> {
        if attacker_ids.is_empty() || target_ids.is_empty() {
            return None;
        }
        let mut raw = Vec::new();
        raw.extend_from_slice(&flags.to_be_bytes());
        raw.extend_from_slice(&(attacker_ids.len() as u16).to_be_bytes());
        for &id in attacker_ids {
            raw.extend_from_slice(&id.to_be_bytes());
        }
        raw.extend_from_slice(&(target_ids.len() as u16).to_be_bytes());
        for &id in target_ids {
            raw.extend_from_slice(&id.to_be_bytes());
        }
        Some(CommandPacket::parse(
            0,
            bot_net_id,
            CommandType::Target.to_u8(),
            &raw,
        ))
    }

    fn encode_attack_location(
        &self,
        bot_net_id: u8,
        point: (i32, i32),
        special: bool,
        unit_ids: &[u16],
    ) -> Option<CommandPacket> {
        if unit_ids.is_empty() {
            return None;
        }
        let mut raw = Vec::new();
        raw.extend_from_slice(&u16::from(special).to_be_bytes());
        raw.extend_from_slice(&0u16.to_be_bytes());
        raw.extend_from_slice(&point.0.to_be_bytes());
        raw.extend_from_slice(&point.1.to_be_bytes());
        raw.extend_from_slice(&0i32.to_be_bytes());
        raw.extend_from_slice(&(unit_ids.len() as u16).to_be_bytes());
        for &id in unit_ids {
            raw.extend_from_slice(&id.to_be_bytes());
        }
        Some(CommandPacket::parse(
            0,
            bot_net_id,
            CommandType::AttackLocation.to_u8(),
            &raw,
        ))
    }

    fn encode_general(
        &self,
        bot_net_id: u8,
        action: u16,
        unit_ids: &[u16],
    ) -> Option<CommandPacket> {
        encode_general(bot_net_id, action, unit_ids)
    }

    fn encode_inventory(
        &self,
        bot_net_id: u8,
        projectile_definition: i16,
        slot: i16,
        unit_ids: &[u16],
    ) -> Option<CommandPacket> {
        mandrake_bot::encode_inventory(bot_net_id, projectile_definition, slot, unit_ids)
    }
}

#[test]
fn wight_pop_opening_succeeds_after_thirty_second_pregame_planning_phase() {
    let mut enabled_seeds = Vec::new();
    for seed in 1u32..=100 {
        let mut world = PregameWightPopWorld::new();
        let mut brain = BotBrain::with_difficulty(seed, 1, 0, BotDifficulty::Hard);
        let pre_pkts = brain.tick_view_at(&world, &GauntletMockEncoder, 15);
        assert!(
            pre_pkts.is_empty(),
            "bot must not issue combat commands during pre-game planning: {pre_pkts:?}"
        );

        world.tick = 910;
        world.pre_game = false;
        world.planning_time = 0;
        let pkts = brain.tick_view_at(&world, &GauntletMockEncoder, 910);
        let rolled = brain.micro_memory().wight_pop_opening_enabled();
        assert!(
            rolled.is_some(),
            "seed {seed}: wight-pop must roll after 900-tick planning phase instead of aborting on 910 > 900"
        );
        if rolled == Some(true) {
            enabled_seeds.push(seed);
            let healed_wight = pkts.iter().any(|p| {
                matches!(
                    &p.payload,
                    CommandPayload::Target(t)
                        if t.flags == TARGET_FLAG_SPECIAL
                            && t.unit_ids == vec![10]
                            && t.target_ids == vec![11]
                )
            });
            assert!(
                healed_wight,
                "seed {seed}: healer must target Wight with special heal on post-planning tick 910: {pkts:?}"
            );
            assert!(brain.micro_memory().is_unit_held_for_wight_pop(11));
        }
    }
    assert!(
        (35..=65).contains(&enabled_seeds.len()),
        "expected ~50% wight-pop roll rate after 30s planning phase, got {}",
        enabled_seeds.len()
    );
}

#[test]
fn dwarf_artillery_windup_is_not_clobbered_by_squad_move_and_kites_early_onto_dry_ground() {
    use mandrake_sim::passability::CELL_MEDIA;

    let (mut sim, defs) = build_gauntlet_sim(64, 64, GAME_TYPE_BODY_COUNT);
    let dry_bomb = FourCC::new(*b"gbtl");
    register_combat_proj(
        &mut sim.engine,
        dry_bomb,
        PROJECTILE_FLAG_MEDIA_EXTINGUISHED,
        4,
        DAMAGE_FLAG_AREA,
        180,
        2 * WORLD_UNITS_PER_CELL as i16,
        260,
    );
    let dwarf_def = add_combat_monster_def(
        &mut sim.engine,
        FourCC::new(*b"gdwf"),
        0,
        4,
        12,
        240,
        0,
        dry_bomb,
        3 * WORLD_UNITS_PER_CELL as i16,
        10 * WORLD_UNITS_PER_CELL as i16,
        260,
        40,
    );

    let mut melee_ids = Vec::new();
    for i in 0..4 {
        let (_, uid) =
            spawn_combat_unit(&mut sim, defs.warrior, 1, 0, cell_pos(16, 31 + i), 400, 400);
        melee_ids.push(uid);
    }
    let (dwarf_slot, dwarf_id) =
        spawn_combat_unit(&mut sim, dwarf_def, 1, 0, cell_pos(12, 28), 240, 240);
    let (enemy_slot, enemy_id) =
        spawn_combat_unit(&mut sim, defs.warrior, 2, 1, cell_pos(20, 28), 400, 400);
    sim.engine.monsters[enemy_slot].object.velocity[0] = 45;

    let mut brain = BotBrain::with_difficulty(314, 1, 0, BotDifficulty::Hard);
    let pkts_t20 = brain.tick_at(&sim, 20);
    let dwarf_fired = pkts_t20.iter().any(|p| match &p.payload {
        CommandPayload::AttackLocation(al) => al.unit_ids.contains(&dwarf_id),
        CommandPayload::Target(t) => {
            t.unit_ids.contains(&dwarf_id) && t.target_ids.contains(&enemy_id)
        }
        _ => false,
    });
    assert!(
        dwarf_fired,
        "Dwarf at 8 cells on dry ground must emit AttackLocation or Target at tick 20: {pkts_t20:?}"
    );
    assert!(
        brain.micro_memory().is_unit_artillery_firing(dwarf_id, 20),
        "Dwarf throw windup lock must be recorded in MicroMemoryState"
    );
    let dwarf_squad_moved = pkts_t20.iter().any(|p| {
        matches!(
            &p.payload,
            CommandPayload::Movement(m) if m.unit_ids.contains(&dwarf_id)
        )
    });
    assert!(
        !dwarf_squad_moved,
        "Dwarf throw windup must not be clobbered by a same-tick squad Movement order: {pkts_t20:?}"
    );
    sim.engine.monsters[dwarf_slot].flags |= 0x0018;
    sim.engine.combat_mut(dwarf_slot).target = enemy_slot as i16;
    sim.engine.combat_mut(dwarf_slot).location = cell_pos(20, 28);
    sim.engine.monsters[enemy_slot].object.velocity[0] = 0;
    let pkts_t60 = brain.tick_at(&sim, 60);
    assert!(
        !brain.micro_memory().is_unit_artillery_firing(dwarf_id, 60),
        "36-tick artillery_fire_until lock should have expired by tick 60"
    );
    let clobbered_in_band_order = pkts_t60.iter().any(|p| {
        matches!(
            &p.payload,
            CommandPayload::Movement(m) if m.unit_ids.contains(&dwarf_id)
        )
    });
    assert!(
        !clobbered_in_band_order,
        "dry-ground Dwarf with active in-band AttackLocation must remain protected from squad Movement clobbering at tick 60: {pkts_t60:?}"
    );

    let (mut kite_sim, k_defs) = build_gauntlet_sim(64, 64, GAME_TYPE_BODY_COUNT);
    register_combat_proj(
        &mut kite_sim.engine,
        dry_bomb,
        PROJECTILE_FLAG_MEDIA_EXTINGUISHED,
        4,
        DAMAGE_FLAG_AREA,
        180,
        2 * WORLD_UNITS_PER_CELL as i16,
        260,
    );
    let k_dwarf_def = add_combat_monster_def(
        &mut kite_sim.engine,
        FourCC::new(*b"gdwf"),
        0,
        4,
        12,
        240,
        0,
        dry_bomb,
        3 * WORLD_UNITS_PER_CELL as i16,
        9 * WORLD_UNITS_PER_CELL as i16,
        260,
        40,
    );
    let cw = kite_sim.engine.mesh_cells.0;
    let mut cells_mut = (*kite_sim.engine.cells).clone();
    cells_mut.flags.fill(0x0026);
    let mut heights_mut = (*kite_sim.engine.heights).clone();
    for cy in 28..35 {
        for cx in 10..17 {
            let idx = (cy * cw + cx) as usize;
            cells_mut.flags[idx] = CELL_MEDIA | 0x0026;
            heights_mut[idx] = (-24, 16);
        }
    }
    kite_sim.engine.cells = cells_mut.clone().into();
    kite_sim.engine.heights = heights_mut.into();
    kite_sim.engine_terrain = Some(cells_mut);

    spawn_combat_unit(
        &mut kite_sim,
        k_defs.warrior,
        1,
        0,
        cell_pos(16, 38),
        400,
        400,
    );
    spawn_combat_unit(
        &mut kite_sim,
        k_defs.warrior,
        1,
        0,
        cell_pos(17, 38),
        400,
        400,
    );
    let (_, k_dwarf_id) =
        spawn_combat_unit(&mut kite_sim, k_dwarf_def, 1, 0, cell_pos(18, 32), 240, 240);
    let threat_pos = (
        23 * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL,
        32 * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2,
    );
    spawn_combat_unit(&mut kite_sim, k_defs.warrior, 2, 1, threat_pos, 400, 400);
    let _ = dwarf_slot;

    let kite_terrain = TerrainGrid::from_world_view(&Myth2WorldView::new(&kite_sim));
    let mut kite_brain = BotBrain::with_difficulty(515, 1, 0, BotDifficulty::Hard);
    let kite_pkts = kite_brain.tick_with_terrain(&kite_sim, 0, &kite_terrain);
    let dwarf_kite_wp = kite_pkts.iter().find_map(|p| match &p.payload {
        CommandPayload::Movement(m) if m.unit_ids == vec![k_dwarf_id] => {
            m.waypoints.last().copied()
        }
        _ => None,
    });
    let wp = dwarf_kite_wp.unwrap_or_else(|| {
        panic!(
            "unscreened Dwarf threatened at 5.5 cells must kite early instead of waiting until 2.5 cells: {kite_pkts:?}"
        )
    });
    let dest_tile = kite_terrain.tile_at_world(wp.x, wp.y);
    assert_eq!(
        dest_tile.media,
        MediaDepth::Dry,
        "retreating Dwarf with duds_in_water must choose dry ground rather than shallow riverbed, got {dest_tile:?}"
    );
    assert!(
        wp.y > cell_pos(18, 32).1,
        "retreating Dwarf must pull toward dry friendly melee screen (y > {}), got ({}, {})",
        cell_pos(18, 32).1,
        wp.x,
        wp.y
    );
}

#[test]
fn one_v_one_lmoth_holds_owned_hill_under_ranged_poke_and_braces_against_close_rush() {
    let (mut hold_sim, h_defs) = build_gauntlet_sim(64, 64, GAME_TYPE_LAST_MAN_ON_THE_HILL);
    set_elevated_rect(&mut hold_sim, 14, 24, 26, 38, 380);
    let hill_pos = cell_pos(32, 32);
    hold_sim
        .engine
        .flag_data
        .new_flag(9400, None, 0, -1, 0, 0, hill_pos);
    hold_sim.engine.game.state = 2;
    hold_sim.engine.game.timer = 7_200;
    hold_sim.engine.game.game_time = 9_000;

    for i in 0..4 {
        spawn_combat_unit(
            &mut hold_sim,
            h_defs.warrior,
            1,
            0,
            cell_pos(31 + (i % 2), 31 + (i / 2)),
            400,
            400,
        );
    }
    for i in 0..4 {
        spawn_combat_unit(
            &mut hold_sim,
            h_defs.archer,
            2,
            1,
            cell_pos(43, 30 + i),
            260,
            260,
        );
    }
    for i in 0..4 {
        spawn_combat_unit(
            &mut hold_sim,
            h_defs.warrior,
            2,
            1,
            cell_pos(45, 30 + i),
            400,
            400,
        );
    }

    let mut hold_brain = BotBrain::with_difficulty(611, 1, 0, BotDifficulty::Hard);
    let _ = hold_brain.tick_at(&hold_sim, 300);
    let hold_alloc = hold_brain
        .strategic_plan()
        .and_then(|p| p.allocation.as_ref())
        .expect("owned-hill LMOTH allocation");
    let hold_cand = hold_alloc
        .candidates
        .iter()
        .find(|t| t.kind == SquadTaskKind::HoldZone)
        .expect("HoldZone candidate");
    let stage_cand = hold_alloc
        .candidates
        .iter()
        .find(|t| t.kind == SquadTaskKind::StageHighGround)
        .expect("StageHighGround candidate");
    assert!(
        hold_cand.base_urgency >= 820 && hold_cand.base_urgency > stage_cand.base_urgency,
        "1v1 LMOTH bot owning the hill under ranged poke must keep HoldZone ({}) above StageHighGround ({})",
        hold_cand.base_urgency,
        stage_cand.base_urgency
    );
    assert!(
        hold_alloc
            .candidates
            .iter()
            .all(|t| t.kind != SquadTaskKind::RetreatSafe),
        "1v1 LMOTH bot owning the hill must not emit RetreatSafe off the flag: {:?}",
        hold_alloc.candidates
    );
    let hold_van = hold_alloc
        .assignments
        .iter()
        .find(|a| a.slot == SquadSlot::VanguardCenter)
        .expect("VanguardCenter assigned");
    assert_eq!(
        hold_van.task.kind,
        SquadTaskKind::HoldZone,
        "1v1 LMOTH bot owning the hill must keep VanguardCenter on HoldZone, got {:?}",
        hold_van.task
    );

    let (mut rush_sim, r_defs) = build_gauntlet_sim(64, 64, GAME_TYPE_LAST_MAN_ON_THE_HILL);
    let unheld_hill = cell_pos(38, 32);
    rush_sim
        .engine
        .flag_data
        .new_flag(9401, None, -1, -1, 0, 0, unheld_hill);
    rush_sim.engine.game.state = 2;
    rush_sim.engine.game.timer = 7_500;
    rush_sim.engine.game.game_time = 9_000;

    for i in 0..8 {
        spawn_combat_unit(
            &mut rush_sim,
            r_defs.warrior,
            1,
            0,
            cell_pos(18 + (i % 2), 30 + (i / 2)),
            400,
            400,
        );
    }
    for i in 0..4 {
        spawn_combat_unit(
            &mut rush_sim,
            r_defs.archer,
            1,
            0,
            cell_pos(14, 30 + i),
            260,
            260,
        );
    }
    for i in 0..10 {
        spawn_combat_unit(
            &mut rush_sim,
            r_defs.warrior,
            2,
            1,
            cell_pos(27 + (i % 2), 29 + (i / 2)),
            400,
            400,
        );
    }

    let mut rush_brain = BotBrain::with_difficulty(612, 1, 0, BotDifficulty::Hard);
    let _ = rush_brain.tick_at(&rush_sim, 240);
    let rush_plan = rush_brain.strategic_plan().expect("rush strategic plan");
    let rush_alloc = rush_plan.allocation.as_ref().expect("rush allocation");
    let atk_cand = rush_alloc
        .candidates
        .iter()
        .find(|t| t.kind == SquadTaskKind::AttackCluster)
        .expect("AttackCluster candidate");
    assert!(
        (890..=965).contains(&atk_cand.base_urgency),
        "close 1v1 rush AttackCluster urgency must be elevated into 890..=965 (< 990), got {}",
        atk_cand.base_urgency
    );
    assert_eq!(
        atk_cand.saturation_value, rush_plan.our_value,
        "close 1v1 rush AttackCluster saturation_value must match our_value"
    );
    let rush_van = rush_alloc
        .assignments
        .iter()
        .find(|a| a.slot == SquadSlot::VanguardCenter)
        .expect("VanguardCenter assigned against close rush");
    assert_eq!(
        rush_van.task.kind,
        SquadTaskKind::AttackCluster,
        "VanguardCenter facing a 10-cell incoming 1v1 rush must brace on AttackCluster instead of walking past to HoldZone, got {:?}",
        rush_van.task
    );
}

#[test]
fn one_v_one_underdog_commits_all_in_instead_of_safe_staging_retreat() {
    let (mut sim, defs) = build_gauntlet_sim(64, 64, GAME_TYPE_LAST_MAN_ON_THE_HILL);
    set_elevated_rect(&mut sim, 6, 14, 24, 40, 450);
    let hill_pos = cell_pos(36, 32);
    sim.engine
        .flag_data
        .new_flag(9500, None, 1, -1, 0, 0, hill_pos);
    sim.engine.game.state = 2;
    sim.engine.game.timer = 6_000;
    sim.engine.game.game_time = 9_000;

    for i in 0..3 {
        spawn_combat_unit(&mut sim, defs.warrior, 1, 0, cell_pos(22, 31 + i), 400, 400);
    }
    for i in 0..8 {
        spawn_combat_unit(
            &mut sim,
            defs.warrior,
            2,
            1,
            cell_pos(34 + (i % 2), 30 + (i / 2)),
            400,
            400,
        );
    }
    for i in 0..4 {
        spawn_combat_unit(&mut sim, defs.archer, 2, 1, cell_pos(33, 30 + i), 260, 260);
    }

    let view = Myth2WorldView::new(&sim);
    let mut roles = RoleCache::default();
    let snapshot = mandrake_bot::strategy::build_world_snapshot_view(&view, &mut roles, 1, 0);
    assert!(
        i64::from(snapshot.our_value) * 100
            <= i64::from(*snapshot.enemy_by_team.get(&1).unwrap()) * 45,
        "fixture must place bot at <= 45% of enemy value (our={}, enemy={:?})",
        snapshot.our_value,
        snapshot.enemy_by_team
    );
    assert!(is_1v1_underdog_all_in(&snapshot, false));

    let mut brain = BotBrain::with_difficulty(713, 1, 0, BotDifficulty::Hard);
    let _ = brain.tick_at(&sim, 300);
    let gp = brain.game_plan().expect("underdog game plan");
    assert!(
        matches!(gp.phase, GamePhase::DecisiveCommit { .. }),
        "1v1 underdog at <= 45% value must transition immediately to DecisiveCommit, got {:?}",
        gp.phase
    );
    let alloc = brain
        .strategic_plan()
        .and_then(|p| p.allocation.as_ref())
        .expect("underdog allocation");
    assert!(
        alloc
            .candidates
            .iter()
            .all(|t| t.kind != SquadTaskKind::RetreatSafe),
        "1v1 underdog must emit zero RetreatSafe tasks: {:?}",
        alloc.candidates
    );
    for stage in alloc
        .candidates
        .iter()
        .filter(|t| t.kind == SquadTaskKind::StageHighGround)
    {
        assert!(
            stage.base_urgency <= 220,
            "1v1 underdog StageHighGround urgency must stay suppressed (<= 220), got {}",
            stage.base_urgency
        );
    }
    let van = alloc
        .assignments
        .iter()
        .find(|a| a.slot == SquadSlot::VanguardCenter)
        .expect("underdog VanguardCenter assignment");
    assert!(
        matches!(
            van.task.kind,
            SquadTaskKind::HoldZone | SquadTaskKind::AttackCluster
        ),
        "1v1 underdog VanguardCenter must commit forward instead of retreating downhill, got {:?}",
        van.task
    );
}

#[test]
fn hard_unit_trading_upgrades_slow_fodder_into_fast_combat_units() {
    struct SyntheticTradeWorld {
        profiles: Vec<UnitProfile>,
    }
    impl BotWorldView for SyntheticTradeWorld {
        fn current_tick(&self) -> u32 {
            0
        }
        fn is_game_over(&self) -> bool {
            false
        }
        fn is_pre_game(&self) -> bool {
            true
        }
        fn game_type(&self) -> i16 {
            GAME_TYPE_BODY_COUNT
        }
        fn game_state(&self) -> i16 {
            0
        }
        fn game_timer(&self) -> i32 {
            900
        }
        fn game_time(&self) -> i32 {
            9_000
        }
        fn resolve_player(&self, _net_id: u8) -> Option<BotPlayerInfo> {
            None
        }
        fn teams_are_allied(&self, a: i16, b: i16) -> bool {
            a == b
        }
        fn map_cells(&self) -> (i32, i32) {
            (32, 32)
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
            self.profiles.len()
        }
        fn classify_definition(&self, def_idx: usize) -> UnitProfile {
            self.profiles[def_idx]
        }
        fn unit_count(&self) -> usize {
            0
        }
        fn unit(&self, _slot: usize) -> Option<UnitView> {
            None
        }
        fn flight_count(&self) -> usize {
            0
        }
        fn flight(&self, _index: usize) -> Option<ProjectileFlightView> {
            None
        }
        fn objective_flag_count(&self) -> usize {
            0
        }
        fn objective_flag(&self, _index: usize) -> Option<ObjectiveFlagView> {
            None
        }
    }

    let base = mandrake_bot::roles::default_melee_profile();
    let world = SyntheticTradeWorld {
        profiles: vec![
            UnitProfile {
                role: UnitRole::MeleeVanguard,
                unit_weight: 260,
                base_speed: 5,
                attack_recovery_ticks: 35,
                is_undead: true,
                ..base
            },
            UnitProfile {
                role: UnitRole::MeleeVanguard,
                unit_weight: 240,
                base_speed: 11,
                attack_recovery_ticks: 22,
                ..base
            },
            UnitProfile {
                role: UnitRole::RangedDirect,
                max_range: 14 * WORLD_UNITS_PER_CELL,
                unit_weight: 220,
                base_speed: 11,
                attack_recovery_ticks: 28,
                ..base
            },
            UnitProfile {
                role: UnitRole::HealerSupport,
                unit_weight: 380,
                base_speed: 11,
                ..base
            },
            UnitProfile {
                role: UnitRole::Detonator,
                blast_radius: 3 * WORLD_UNITS_PER_CELL,
                unit_weight: 180,
                base_speed: 10,
                is_undead: true,
                ..base
            },
            UnitProfile {
                role: UnitRole::MeleeVanguard,
                unit_weight: 170,
                base_speed: 16,
                attack_recovery_ticks: 20,
                can_throw_carried: true,
                ..base
            },
        ],
    };

    let view = UnitTradingView {
        available_points: 0,
        already_applied: false,
        rows: vec![
            UnitTradeRowView {
                monster_def_index: 0,
                cost: 1,
                initial_count: 14,
                min_count: 2,
                max_count: 18,
                tradable: true,
            },
            UnitTradeRowView {
                monster_def_index: 1,
                cost: 2,
                initial_count: 3,
                min_count: 0,
                max_count: 12,
                tradable: true,
            },
            UnitTradeRowView {
                monster_def_index: 2,
                cost: 2,
                initial_count: 3,
                min_count: 0,
                max_count: 10,
                tradable: true,
            },
            UnitTradeRowView {
                monster_def_index: 3,
                cost: 4,
                initial_count: 1,
                min_count: 0,
                max_count: 2,
                tradable: true,
            },
            UnitTradeRowView {
                monster_def_index: 4,
                cost: 2,
                initial_count: 0,
                min_count: 0,
                max_count: 3,
                tradable: true,
            },
            UnitTradeRowView {
                monster_def_index: 5,
                cost: 2,
                initial_count: 0,
                min_count: 0,
                max_count: 4,
                tradable: true,
            },
        ],
    };
    let total_budget = 14 + 3 * 2 + 3 * 2 + 4;

    for seed in 1u32..=20 {
        let mut roles = RoleCache::default();
        let mut rng = BotRng::new(seed, 1);
        let counts = plan_unit_trade_with_doctrine(
            &world,
            &mut roles,
            &view,
            BotDifficulty::Hard,
            Some(GameDoctrine::TempoPush),
            &mut rng,
        )
        .expect("Hard bot should upgrade slow fodder and form wight-pop trio");
        assert!(
            verify_trade_invariants(&view, &counts, total_budget),
            "seed {seed}: trade invariants violated: {counts:?}"
        );
        assert!(
            counts[0] <= 3,
            "seed {seed}: cost=1 base_speed=5 slow fodder above min_count=2 must be upgraded into fast units, got {counts:?}"
        );
        assert!(
            counts[1] + counts[2] >= 9,
            "seed {seed}: fast base_speed=11 melee/ranged counts must grow from upgraded fodder, got {counts:?}"
        );
        assert!(
            counts[3] >= 1 && counts[4] >= 1 && counts[5] >= 1,
            "seed {seed}: Hard trading must preserve >=1 Healer, >=1 undead Wight, and >=1..2 Ghol carriers, got {counts:?}"
        );
    }
}

#[test]
fn fog_of_war_enemy_memory_preserves_recent_aoe_caution_and_hunts_hidden_camper_fairly() {
    let (mut sim, defs) = build_gauntlet_sim(64, 64, GAME_TYPE_BODY_COUNT);
    set_elevated_rect(&mut sim, 8, 16, 48, 56, 360);
    set_elevated_rect(&mut sim, 48, 56, 8, 16, 360);
    sim.engine.game.state = 2;
    sim.engine.game.timer = 9_000;
    sim.engine.game.game_time = 9_000;

    let mut friendly_slots = Vec::new();
    let mut friendly_ids = Vec::new();
    for i in 0..5 {
        let (slot, uid) =
            spawn_combat_unit(&mut sim, defs.warrior, 1, 0, cell_pos(10, 10 + i), 400, 400);
        friendly_slots.push(slot);
        friendly_ids.push(uid);
    }
    let hidden_pos = cell_pos(14, 46);
    let (dwarf_slot, dwarf_id) =
        spawn_combat_unit(&mut sim, defs.bomber, 2, 1, hidden_pos, 240, 240);
    sim.engine.monsters[dwarf_slot].flags |= MONSTER_FLAG_INVISIBLE;

    let mut brain = BotBrain::with_difficulty(818, 1, 0, BotDifficulty::Hard);
    let _ = brain.tick_at(&sim, 0);
    assert!(
        brain.enemy_memory().remembered.is_empty(),
        "BotBrain must never record unperceived fog-of-war enemies before first LOS"
    );
    let prior = brain
        .enemy_memory()
        .reflected_prior
        .expect("reflected spawn prior initialized");
    let init_alloc = brain
        .strategic_plan()
        .and_then(|p| p.allocation.as_ref())
        .expect("initial roam allocation");
    let init_roam = init_alloc
        .candidates
        .iter()
        .find(|t| t.kind == SquadTaskKind::RoamExplore)
        .expect("initial RoamExplore task");
    assert_eq!(
        init_roam.base_urgency, 640,
        "Body Count fog-of-war search must raise RoamExplore urgency to 640"
    );
    assert!(
        distance2d(
            init_roam.facing_pos.0 - hidden_pos.0,
            init_roam.facing_pos.1 - hidden_pos.1
        ) > 20 * WORLD_UNITS_PER_CELL
            && distance2d(prior.0 - cell_pos(53, 51).0, prior.1 - cell_pos(53, 51).1)
                <= 8 * WORLD_UNITS_PER_CELL,
        "before first LOS, bot must hunt reflected spawn prior {:?} rather than hidden camper at {:?}",
        prior,
        hidden_pos
    );

    let ridge_pos = cell_pos(18, 22);
    sim.engine.monsters[dwarf_slot].position = ridge_pos;
    sim.engine.monsters[dwarf_slot].flags &= !MONSTER_FLAG_INVISIBLE;
    let _ = brain.tick_at(&sim, 60);
    assert_eq!(
        brain
            .enemy_memory()
            .remembered
            .get(&dwarf_id)
            .map(|r| r.pos),
        Some(ridge_pos),
        "perceived enemy Dwarf must be recorded in EnemyMemory"
    );

    sim.engine.monsters[dwarf_slot].flags |= MONSTER_FLAG_INVISIBLE;
    sim.engine.monsters[dwarf_slot].position = cell_pos(50, 12);
    let pkts_hidden = brain.tick_at(&sim, 120);
    assert_eq!(
        brain
            .enemy_memory()
            .remembered
            .get(&dwarf_id)
            .map(|r| r.pos),
        Some(ridge_pos),
        "after Dwarf ducks out of LOS and relocates unseen, EnemyMemory must keep only its last-seen ridge position"
    );
    let hunt_alloc = brain
        .strategic_plan()
        .and_then(|p| p.allocation.as_ref())
        .expect("post-LOS hunt allocation");
    let hunt_roam = hunt_alloc
        .candidates
        .iter()
        .find(|t| t.kind == SquadTaskKind::RoamExplore)
        .expect("post-LOS RoamExplore candidate");
    assert_eq!(
        hunt_roam.base_urgency, 740,
        "remembered enemy value >= 200 out of LOS must boost RoamExplore urgency to 740"
    );
    assert!(
        distance2d(
            hunt_roam.goal_pos.0 - ridge_pos.0,
            hunt_roam.goal_pos.1 - ridge_pos.1
        ) <= 6 * WORLD_UNITS_PER_CELL,
        "RoamExplore goal {:?} must chase last-seen ridge {:?}",
        hunt_roam.goal_pos,
        ridge_pos
    );

    let mut view_check_roles = RoleCache::default();
    let view = Myth2WorldView::new(&sim);
    let terrain = TerrainGrid::from_world_view(&view);
    let mut snap =
        mandrake_bot::strategy::build_world_snapshot_view(&view, &mut view_check_roles, 1, 0);
    assert!(
        snap.enemy_aoe_positions.is_empty(),
        "raw snapshot has no visible AoE while Dwarf is out of LOS"
    );
    let mut mem_clone = brain.enemy_memory().clone();
    mem_clone.update_and_enrich_snapshot(&view, &mut view_check_roles, &terrain, 0, &mut snap, 120);
    assert!(
        snap.enemy_aoe_positions.contains(&ridge_pos),
        "recent out-of-LOS Dwarf must remain in snapshot.enemy_aoe_positions for anti-AoE formation caution"
    );
    let _ = pkts_hidden;
    let _ = friendly_ids;

    sim.engine.monsters[friendly_slots[0]].position = cell_pos(15, 20);
    let _ = brain.tick_at(&sim, 180);
    assert!(
        !brain.enemy_memory().remembered.contains_key(&dwarf_id),
        "friendly unit scouting within 6.5 cells of last-seen ridge without sighting the Dwarf must clear the ghost"
    );
}
