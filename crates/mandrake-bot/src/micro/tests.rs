use super::artillery::handle_friendly_fire_gate_and_artillery;
use super::detonators::handle_detonator_specials;
use super::evasion::handle_hazard_evasion;
use super::focus_fire::handle_ranged_focus_fire;
use super::scavenge::handle_scavenge_pickups;
use super::specials::{SpecialWeaponSpec, find_best_safe_special_target};
use super::*;

use crate::roles::default_melee_profile;
use crate::strategy::{GAME_TYPE_BODY_COUNT, build_world_snapshot_view};
use crate::world::{BotPlayerInfo, CellTerrainSample, ObjectiveFlagView, UnitView};
use mandrake_rec::{CommandPayload, CommandType};

struct PickupTestWorld {
    units: Vec<UnitView>,
    items: Vec<PickableItemView>,
    flights: Vec<ProjectileFlightView>,
    profiles: Vec<UnitProfile>,
    scavenged_actions: BTreeMap<usize, UnitSpecialAction>,
    combat_special_actions: BTreeMap<usize, UnitSpecialAction>,
}

impl PickupTestWorld {
    fn new(units: Vec<UnitView>, items: Vec<PickableItemView>) -> Self {
        Self {
            units,
            items,
            flights: Vec::new(),
            profiles: vec![default_melee_profile()],
            scavenged_actions: BTreeMap::new(),
            combat_special_actions: BTreeMap::new(),
        }
    }

    fn ranged_profile(max_range_cells: i32) -> UnitProfile {
        UnitProfile {
            role: UnitRole::RangedDirect,
            min_range: 0,
            max_range: max_range_cells * WORLD_UNITS_PER_CELL,
            blast_radius: 0,
            projectile_speed: 512,
            unit_weight: 300,
            base_speed: 10,
            attack_recovery_ticks: 20,
            duds_in_water: false,
            flat_trajectory_explosive: false,
            homing_explosive: false,
            self_detonation_untargeted: false,
            heal_untargeted: false,
            is_undead: false,
            can_throw_carried: false,
            primary_damage_mod_mask: 0,
        }
    }

    fn detonator_profile() -> UnitProfile {
        UnitProfile {
            role: UnitRole::Detonator,
            min_range: 0,
            max_range: WORLD_UNITS_PER_CELL,
            blast_radius: 3 * WORLD_UNITS_PER_CELL,
            projectile_speed: 256,
            unit_weight: 150,
            base_speed: 10,
            attack_recovery_ticks: 20,
            duds_in_water: false,
            flat_trajectory_explosive: false,
            homing_explosive: false,
            self_detonation_untargeted: true,
            heal_untargeted: false,
            is_undead: true,
            can_throw_carried: false,
            primary_damage_mod_mask: 0,
        }
    }

    fn artillery_profile() -> UnitProfile {
        UnitProfile {
            role: UnitRole::ExplosiveArtillery,
            min_range: 2 * WORLD_UNITS_PER_CELL,
            max_range: 10 * WORLD_UNITS_PER_CELL,
            blast_radius: 2 * WORLD_UNITS_PER_CELL,
            projectile_speed: 256,
            unit_weight: 400,
            base_speed: 10,
            attack_recovery_ticks: 30,
            duds_in_water: true,
            flat_trajectory_explosive: false,
            homing_explosive: false,
            self_detonation_untargeted: false,
            heal_untargeted: false,
            is_undead: false,
            can_throw_carried: false,
            primary_damage_mod_mask: 0,
        }
    }

    fn unit(slot: usize, id: u16, team: i16, cell: (i32, i32)) -> UnitView {
        UnitView {
            slot,
            id,
            definition: 0,
            player_index: team,
            team,
            position: (
                cell.0 * WORLD_UNITS_PER_CELL + 256,
                cell.1 * WORLD_UNITS_PER_CELL + 256,
            ),
            z: 0,
            velocity: (0, 0),
            facing: 0,
            health: 220,
            max_health: 220,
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
            auto_engage_range: 0,
            is_vip: false,
            is_prey: false,
        }
    }

    fn item(object_index: i16, object_identifier: i16, cell: (i32, i32)) -> PickableItemView {
        PickableItemView {
            object_index,
            object_identifier,
            position: (
                cell.0 * WORLD_UNITS_PER_CELL + 256,
                cell.1 * WORLD_UNITS_PER_CELL + 256,
            ),
            priority: 800,
            is_explosive: true,
            is_healing: false,
        }
    }
}

impl BotWorldView for PickupTestWorld {
    fn current_tick(&self) -> u32 {
        0
    }
    fn is_game_over(&self) -> bool {
        false
    }
    fn is_pre_game(&self) -> bool {
        false
    }
    fn game_type(&self) -> i16 {
        GAME_TYPE_BODY_COUNT
    }
    fn game_state(&self) -> i16 {
        0
    }
    fn game_timer(&self) -> i32 {
        0
    }
    fn game_time(&self) -> i32 {
        9000
    }
    fn resolve_player(&self, _net_id: u8) -> Option<BotPlayerInfo> {
        None
    }
    fn teams_are_allied(&self, a: i16, b: i16) -> bool {
        a == b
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
        self.flights.len()
    }
    fn flight(&self, index: usize) -> Option<ProjectileFlightView> {
        self.flights.get(index).copied()
    }
    fn objective_flag_count(&self) -> usize {
        0
    }
    fn objective_flag(&self, _index: usize) -> Option<ObjectiveFlagView> {
        None
    }
    fn pickable_items(&self) -> Vec<PickableItemView> {
        self.items.clone()
    }
    fn can_unit_pick_up(&self, _unit_slot: usize, _item: &PickableItemView) -> bool {
        true
    }
    fn scavenged_item_action(&self, unit_slot: usize) -> Option<UnitSpecialAction> {
        self.scavenged_actions.get(&unit_slot).copied()
    }
    fn combat_special_action(&self, unit_slot: usize) -> Option<UnitSpecialAction> {
        self.combat_special_actions.get(&unit_slot).copied()
    }
}

impl BotCommandEncoder for PickupTestWorld {
    fn encode_movement(
        &self,
        bot_net_id: u8,
        unit_ids: &[u16],
        waypoints: &[(i32, i32)],
        formation: Option<i16>,
        facing: Option<u16>,
    ) -> Option<CommandPacket> {
        let mut flags = 0u16;
        let form = if let Some(f) = formation {
            flags |= 0x0008;
            f
        } else {
            0
        };
        let face = if let Some(f) = facing {
            flags |= 0x0010;
            f as i16
        } else {
            0
        };
        let mut raw = Vec::new();
        raw.extend_from_slice(&flags.to_be_bytes());
        raw.extend_from_slice(&form.to_be_bytes());
        raw.extend_from_slice(&face.to_be_bytes());
        raw.extend_from_slice(&0u16.to_be_bytes());
        raw.extend_from_slice(&(unit_ids.len() as u16).to_be_bytes());
        for &uid in unit_ids {
            raw.extend_from_slice(&uid.to_be_bytes());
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
        let mut raw = Vec::new();
        raw.extend_from_slice(&flags.to_be_bytes());
        raw.extend_from_slice(&(attacker_ids.len() as u16).to_be_bytes());
        for &uid in attacker_ids {
            raw.extend_from_slice(&uid.to_be_bytes());
        }
        raw.extend_from_slice(&(target_ids.len() as u16).to_be_bytes());
        for &tid in target_ids {
            raw.extend_from_slice(&tid.to_be_bytes());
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
        let mut raw = Vec::new();
        raw.extend_from_slice(&u16::from(special).to_be_bytes());
        raw.extend_from_slice(&0u16.to_be_bytes());
        raw.extend_from_slice(&point.0.to_be_bytes());
        raw.extend_from_slice(&point.1.to_be_bytes());
        raw.extend_from_slice(&0i32.to_be_bytes());
        raw.extend_from_slice(&(unit_ids.len() as u16).to_be_bytes());
        for &uid in unit_ids {
            raw.extend_from_slice(&uid.to_be_bytes());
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
        let mut raw = Vec::new();
        raw.extend_from_slice(&0u16.to_be_bytes());
        raw.extend_from_slice(&action.to_be_bytes());
        raw.extend_from_slice(&(unit_ids.len() as u16).to_be_bytes());
        for &uid in unit_ids {
            raw.extend_from_slice(&uid.to_be_bytes());
        }
        Some(CommandPacket::parse(
            0,
            bot_net_id,
            CommandType::General.to_u8(),
            &raw,
        ))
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
    fn encode_pick_up(
        &self,
        bot_net_id: u8,
        object_index: i16,
        object_identifier: i16,
        unit_ids: &[u16],
    ) -> Option<CommandPacket> {
        let mut raw = Vec::with_capacity(10 + 2 * unit_ids.len());
        raw.extend_from_slice(&0u16.to_be_bytes());
        raw.extend_from_slice(&0u16.to_be_bytes());
        raw.extend_from_slice(&object_index.to_be_bytes());
        raw.extend_from_slice(&object_identifier.to_be_bytes());
        raw.extend_from_slice(&(unit_ids.len() as u16).to_be_bytes());
        for &uid in unit_ids {
            raw.extend_from_slice(&uid.to_be_bytes());
        }
        Some(CommandPacket::parse(
            0,
            bot_net_id,
            CommandType::PickUp.to_u8(),
            &raw,
        ))
    }
}

#[test]
fn unit_does_not_retry_same_persistent_ground_item_after_reservation_expires() {
    let world = PickupTestWorld::new(
        vec![
            PickupTestWorld::unit(0, 101, 0, (18, 20)),
            PickupTestWorld::unit(1, 201, 1, (40, 20)),
        ],
        vec![PickupTestWorld::item(55, 321, (20, 20))],
    );
    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let mut memory = MicroMemoryState::default();
    let focus = world.units[0].position;

    let first = {
        let terrain = TerrainGrid::from_world_view(&world);
        let mut rng = BotRng::new(1, 1);
        handle_scavenge_pickups(
            &mut MicroTickCtx {
                world: &world,
                encoder: &world,
                tick: 0,
                bot_net_id: 1,
                bot_team: 0,
                params: &BotParams::HARD,
                policy: &TacticalPolicyNet::TRAINED_V3,
                focus_pos: focus,
                terrain: &terrain,
                roles: &mut roles,
                snapshot: &snapshot,
                strategic_plan: None,
                rng: &mut rng,
                memory: &mut memory,
            },
            4,
        )
    };
    assert_eq!(first.len(), 1);
    assert!(matches!(
        first[0].payload,
        CommandPayload::PickUp(ref p)
            if p.object_index == 55 && p.object_identifier == 321 && p.unit_ids == vec![101]
    ));

    for tick in [
        PICKUP_MOVE_PROTECT_TICKS,
        PICKUP_ITEM_RESERVATION_TICKS,
        PICKUP_UNIT_COOLDOWN_TICKS,
        600,
        1200,
    ] {
        let retry = {
            let terrain = TerrainGrid::from_world_view(&world);
            let mut rng = BotRng::new(1, 1);
            handle_scavenge_pickups(
                &mut MicroTickCtx {
                    world: &world,
                    encoder: &world,
                    tick,
                    bot_net_id: 1,
                    bot_team: 0,
                    params: &BotParams::HARD,
                    policy: &TacticalPolicyNet::TRAINED_V3,
                    focus_pos: focus,
                    terrain: &terrain,
                    roles: &mut roles,
                    snapshot: &snapshot,
                    strategic_plan: None,
                    rng: &mut rng,
                    memory: &mut memory,
                },
                4,
            )
        };
        assert!(
            retry.is_empty(),
            "unit 101 must not retry persistent item (55, 321) at tick {tick}: {retry:?}"
        );
    }
}

#[test]
fn multiple_units_stop_after_attempt_cap_on_persistent_ground_items() {
    let world = PickupTestWorld::new(
        vec![
            PickupTestWorld::unit(0, 101, 0, (18, 20)),
            PickupTestWorld::unit(1, 102, 0, (19, 20)),
            PickupTestWorld::unit(2, 103, 0, (17, 20)),
            PickupTestWorld::unit(3, 201, 1, (42, 20)),
        ],
        vec![
            PickupTestWorld::item(55, 321, (21, 20)),
            PickupTestWorld::item(56, 322, (21, 21)),
            PickupTestWorld::item(57, 323, (21, 19)),
        ],
    );
    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let mut memory = MicroMemoryState::default();
    let focus = world.units[0].position;

    let mut total_orders_per_item: BTreeMap<(i16, i16), usize> = BTreeMap::new();
    let mut seen_unit_item_pairs: BTreeSet<(u16, (i16, i16))> = BTreeSet::new();

    for tick in (0..=2400).step_by(30) {
        let cmds = {
            let terrain = TerrainGrid::from_world_view(&world);
            let mut rng = BotRng::new(1, 1);
            handle_scavenge_pickups(
                &mut MicroTickCtx {
                    world: &world,
                    encoder: &world,
                    tick,
                    bot_net_id: 1,
                    bot_team: 0,
                    params: &BotParams::HARD,
                    policy: &TacticalPolicyNet::TRAINED_V3,
                    focus_pos: focus,
                    terrain: &terrain,
                    roles: &mut roles,
                    snapshot: &snapshot,
                    strategic_plan: None,
                    rng: &mut rng,
                    memory: &mut memory,
                },
                4,
            )
        };
        for pkt in cmds {
            let CommandPayload::PickUp(pu) = pkt.payload else {
                panic!("expected PickUp packet, got {pkt:?}");
            };
            let key = (pu.object_index, pu.object_identifier);
            let uid = pu.unit_ids[0];
            assert!(
                seen_unit_item_pairs.insert((uid, key)),
                "unit {uid} was ordered to pick up {key:?} more than once (tick {tick})"
            );
            *total_orders_per_item.entry(key).or_default() += 1;
        }
    }

    assert_eq!(total_orders_per_item.len(), 3);
    for (key, count) in total_orders_per_item {
        assert_eq!(
            count,
            usize::from(MAX_PICKUP_ATTEMPTS_PER_ITEM),
            "persistent item {key:?} must stop at MAX_PICKUP_ATTEMPTS_PER_ITEM"
        );
    }
}

#[test]
fn unit_with_enemy_in_close_combat_range_skips_scavenging() {
    let world = PickupTestWorld::new(
        vec![
            PickupTestWorld::unit(0, 101, 0, (18, 20)),
            PickupTestWorld::unit(1, 201, 1, (22, 20)),
        ],
        vec![PickupTestWorld::item(55, 321, (16, 20))],
    );
    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let mut memory = MicroMemoryState::default();
    let focus = world.units[0].position;

    let cmds = {
        let terrain = TerrainGrid::from_world_view(&world);
        let mut rng = BotRng::new(1, 1);
        handle_scavenge_pickups(
            &mut MicroTickCtx {
                world: &world,
                encoder: &world,
                tick: 0,
                bot_net_id: 1,
                bot_team: 0,
                params: &BotParams::HARD,
                policy: &TacticalPolicyNet::TRAINED_V3,
                focus_pos: focus,
                terrain: &terrain,
                roles: &mut roles,
                snapshot: &snapshot,
                strategic_plan: None,
                rng: &mut rng,
                memory: &mut memory,
            },
            4,
        )
    };
    assert!(
        cmds.is_empty(),
        "unit with perceivable enemy within close combat range must not scavenge: {cmds:?}"
    );
}

fn incoming_explosive_flight() -> ProjectileFlightView {
    ProjectileFlightView {
        tracking_key: 77,
        position: (16 * WORLD_UNITS_PER_CELL, 20 * WORLD_UNITS_PER_CELL + 256),
        z: 240,
        velocity: (220, 0, -20),
        gravity: -2,
        countdown: 16,
        at_rest: false,
        explosive_blast_radius: Some(2 * WORLD_UNITS_PER_CELL),
        is_high_damage_linear: false,
        media_extinguished: false,
        owner_team: Some(1),
        target_slot: None,
    }
}

#[test]
fn three_or_more_units_threatened_by_explosive_flight_emit_scatter() {
    let world = PickupTestWorld {
        units: vec![
            PickupTestWorld::unit(0, 101, 0, (20, 20)),
            PickupTestWorld::unit(1, 102, 0, (20, 21)),
            PickupTestWorld::unit(2, 103, 0, (21, 20)),
            PickupTestWorld::unit(3, 201, 1, (40, 20)),
        ],
        items: Vec::new(),
        flights: vec![incoming_explosive_flight()],
        profiles: vec![default_melee_profile()],
        scavenged_actions: BTreeMap::new(),
        combat_special_actions: BTreeMap::new(),
    };
    let terrain = TerrainGrid::from_world_view(&world);
    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let mut memory = MicroMemoryState::default();
    let mut rng = BotRng::new(7, 1);
    let params = BotParams {
        juke_chance_pct: 100,
        ..BotParams::HARD
    };
    let focus = world.units[0].position;

    memory.sync_active_flights_view(&world, 10);
    let cmds = handle_hazard_evasion(
        &mut MicroTickCtx {
            world: &world,
            encoder: &world,
            tick: 20,
            bot_net_id: 1,
            bot_team: 0,
            params: &params,
            policy: &TacticalPolicyNet::TRAINED_V3,
            focus_pos: focus,
            terrain: &terrain,
            roles: &mut roles,
            snapshot: &snapshot,
            strategic_plan: None,
            rng: &mut rng,
            memory: &mut memory,
        },
        4,
    );
    assert_eq!(cmds.len(), 1);
    assert!(
        matches!(
            cmds[0].payload,
            CommandPayload::General(ref g)
                if g.action == GENERAL_SCATTER && g.unit_ids == vec![101, 102, 103]
        ),
        "3+ units threatened by explosive flight must scatter instead of clumping: {cmds:?}"
    );
}

#[test]
fn two_units_threatened_by_moving_flight_juke_with_loose_line() {
    let world = PickupTestWorld {
        units: vec![
            PickupTestWorld::unit(0, 101, 0, (20, 20)),
            PickupTestWorld::unit(1, 102, 0, (20, 21)),
            PickupTestWorld::unit(2, 201, 1, (40, 20)),
        ],
        items: Vec::new(),
        flights: vec![incoming_explosive_flight()],
        profiles: vec![default_melee_profile()],
        scavenged_actions: BTreeMap::new(),
        combat_special_actions: BTreeMap::new(),
    };
    let terrain = TerrainGrid::from_world_view(&world);
    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let mut memory = MicroMemoryState::default();
    let mut rng = BotRng::new(9, 1);
    let params = BotParams {
        juke_chance_pct: 100,
        ..BotParams::HARD
    };
    let focus = world.units[0].position;

    memory.sync_active_flights_view(&world, 10);
    let cmds = handle_hazard_evasion(
        &mut MicroTickCtx {
            world: &world,
            encoder: &world,
            tick: 20,
            bot_net_id: 1,
            bot_team: 0,
            params: &params,
            policy: &TacticalPolicyNet::TRAINED_V3,
            focus_pos: focus,
            terrain: &terrain,
            roles: &mut roles,
            snapshot: &snapshot,
            strategic_plan: None,
            rng: &mut rng,
            memory: &mut memory,
        },
        4,
    );
    assert_eq!(cmds.len(), 1);
    assert!(
        matches!(
            cmds[0].payload,
            CommandPayload::Movement(ref m)
                if m.formation == FORMATION_LOOSE_LINE && m.unit_ids == vec![101, 102]
        ),
        "2 units threatened by moving flight must juke in FORMATION_LOOSE_LINE: {cmds:?}"
    );
}

#[test]
fn artillery_emits_attack_location_to_lead_fast_moving_enemy() {
    let mut art = PickupTestWorld::unit(0, 101, 0, (12, 20));
    art.definition = 1;
    let mut enemy = PickupTestWorld::unit(1, 201, 1, (18, 20));
    enemy.velocity = (0, 60);

    let expected_impact =
        projected_impact_point_view(art.position, enemy.position, enemy.velocity, 256);
    assert!(
        distance2d(
            expected_impact.0 - enemy.position.0,
            expected_impact.1 - enemy.position.1,
        ) >= WORLD_UNITS_PER_CELL
    );

    let world = PickupTestWorld {
        units: vec![art, enemy],
        items: Vec::new(),
        flights: Vec::new(),
        profiles: vec![
            default_melee_profile(),
            PickupTestWorld::artillery_profile(),
        ],
        scavenged_actions: BTreeMap::new(),
        combat_special_actions: BTreeMap::new(),
    };
    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let mut memory = MicroMemoryState::default();

    let cmds = {
        let terrain = TerrainGrid::from_world_view(&world);
        let mut rng = BotRng::new(1, 1);
        handle_friendly_fire_gate_and_artillery(
            &mut MicroTickCtx {
                world: &world,
                encoder: &world,
                tick: 10,
                bot_net_id: 1,
                bot_team: 0,
                params: &BotParams::HARD,
                policy: &TacticalPolicyNet::TRAINED_V3,
                focus_pos: (0, 0),
                terrain: &terrain,
                roles: &mut roles,
                snapshot: &snapshot,
                strategic_plan: None,
                rng: &mut rng,
                memory: &mut memory,
            },
            4,
        )
    };
    assert_eq!(cmds.len(), 1);
    assert!(
        matches!(
            cmds[0].payload,
            CommandPayload::AttackLocation(ref a)
                if a.unit_ids == vec![101]
                    && a.target_x == expected_impact.0
                    && a.target_y == expected_impact.1
        ),
        "artillery must emit AttackLocation to lead fast-moving enemy: {cmds:?}"
    );

    let during_cooldown = {
        let terrain = TerrainGrid::from_world_view(&world);
        let mut rng = BotRng::new(1, 1);
        handle_friendly_fire_gate_and_artillery(
            &mut MicroTickCtx {
                world: &world,
                encoder: &world,
                tick: 15,
                bot_net_id: 1,
                bot_team: 0,
                params: &BotParams::HARD,
                policy: &TacticalPolicyNet::TRAINED_V3,
                focus_pos: (0, 0),
                terrain: &terrain,
                roles: &mut roles,
                snapshot: &snapshot,
                strategic_plan: None,
                rng: &mut rng,
                memory: &mut memory,
            },
            4,
        )
    };
    assert!(
        during_cooldown.is_empty(),
        "artillery must respect ATKLOC cooldown and not spam or clobber with TGT: {during_cooldown:?}"
    );
}

#[test]
fn artillery_emits_attack_location_to_edge_blast_behind_melee_clash() {
    let mut art = PickupTestWorld::unit(0, 101, 0, (12, 20));
    art.definition = 1;
    art.has_target_order = true;
    art.target_slot = Some(2);

    let mut ally = PickupTestWorld::unit(1, 102, 0, (17, 20));
    ally.position = (17 * WORLD_UNITS_PER_CELL, 20 * WORLD_UNITS_PER_CELL + 256);

    let enemy = PickupTestWorld::unit(2, 201, 1, (19, 20));

    let world = PickupTestWorld {
        units: vec![art, ally, enemy],
        items: Vec::new(),
        flights: Vec::new(),
        profiles: vec![
            default_melee_profile(),
            PickupTestWorld::artillery_profile(),
        ],
        scavenged_actions: BTreeMap::new(),
        combat_special_actions: BTreeMap::new(),
    };
    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let mut memory = MicroMemoryState::default();

    let best_direct = find_best_safe_artillery_target_view(
        &world,
        &mut roles,
        0,
        0,
        &PickupTestWorld::artillery_profile(),
        &BotParams::HARD,
        &TacticalPolicyNet::TRAINED_V3,
    );
    assert!(
        best_direct.is_none(),
        "direct target must be blocked by nearby friendly unit"
    );

    let cmds = {
        let terrain = TerrainGrid::from_world_view(&world);
        let mut rng = BotRng::new(1, 1);
        handle_friendly_fire_gate_and_artillery(
            &mut MicroTickCtx {
                world: &world,
                encoder: &world,
                tick: 10,
                bot_net_id: 1,
                bot_team: 0,
                params: &BotParams::HARD,
                policy: &TacticalPolicyNet::TRAINED_V3,
                focus_pos: (0, 0),
                terrain: &terrain,
                roles: &mut roles,
                snapshot: &snapshot,
                strategic_plan: None,
                rng: &mut rng,
                memory: &mut memory,
            },
            4,
        )
    };
    assert_eq!(cmds.len(), 1);
    assert!(
        matches!(
            cmds[0].payload,
            CommandPayload::AttackLocation(ref a)
                if a.unit_ids == vec![101] && a.target_x > enemy.position.0
        ),
        "artillery must edge-blast behind melee clash via AttackLocation instead of stopping: {cmds:?}"
    );
}

#[test]
fn unit_carrying_scavenged_special_skips_non_healing_pickups_and_spatial_cooldown_blocks_loop() {
    let mut world = PickupTestWorld::new(
        vec![
            PickupTestWorld::unit(0, 101, 0, (18, 20)),
            PickupTestWorld::unit(1, 201, 1, (44, 20)),
        ],
        vec![PickupTestWorld::item(55, 321, (20, 20))],
    );
    world.scavenged_actions.insert(
        0,
        UnitSpecialAction::ReadyTargeted {
            min_range_wu: 0,
            range_wu: 8 * WORLD_UNITS_PER_CELL,
            blast_radius_wu: 2 * WORLD_UNITS_PER_CELL,
            projectile_speed: 256,
            media_extinguished: false,
            high_arc: true,
            attack_location_only: false,
            use_special_flag: true,
        },
    );
    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let mut memory = MicroMemoryState::default();
    let focus = world.units[0].position;

    let skipped = {
        let terrain = TerrainGrid::from_world_view(&world);
        let mut rng = BotRng::new(1, 1);
        handle_scavenge_pickups(
            &mut MicroTickCtx {
                world: &world,
                encoder: &world,
                tick: 0,
                bot_net_id: 1,
                bot_team: 0,
                params: &BotParams::HARD,
                policy: &TacticalPolicyNet::TRAINED_V3,
                focus_pos: focus,
                terrain: &terrain,
                roles: &mut roles,
                snapshot: &snapshot,
                strategic_plan: None,
                rng: &mut rng,
                memory: &mut memory,
            },
            4,
        )
    };
    assert!(
        skipped.is_empty(),
        "unit already carrying a usable scavenged combat special must skip non-healing pickups"
    );

    world.units[0].health = 100;
    world.items = vec![PickableItemView {
        object_index: 56,
        object_identifier: 322,
        position: (
            20 * WORLD_UNITS_PER_CELL + 256,
            20 * WORLD_UNITS_PER_CELL + 256,
        ),
        priority: 950,
        is_explosive: false,
        is_healing: true,
    }];
    let heal_cmds = {
        let terrain = TerrainGrid::from_world_view(&world);
        let mut rng = BotRng::new(1, 1);
        handle_scavenge_pickups(
            &mut MicroTickCtx {
                world: &world,
                encoder: &world,
                tick: 10,
                bot_net_id: 1,
                bot_team: 0,
                params: &BotParams::HARD,
                policy: &TacticalPolicyNet::TRAINED_V3,
                focus_pos: focus,
                terrain: &terrain,
                roles: &mut roles,
                snapshot: &snapshot,
                strategic_plan: None,
                rng: &mut rng,
                memory: &mut memory,
            },
            4,
        )
    };
    assert_eq!(
        heal_cmds.len(),
        1,
        "wounded unit carrying a combat special must still pick up urgent healing items"
    );

    world.scavenged_actions.clear();
    world.units[0].health = 220;
    world.items = vec![PickupTestWorld::item(60, 400, (20, 20))];
    let mut memory2 = MicroMemoryState::default();
    let first = {
        let terrain = TerrainGrid::from_world_view(&world);
        let mut rng = BotRng::new(1, 1);
        handle_scavenge_pickups(
            &mut MicroTickCtx {
                world: &world,
                encoder: &world,
                tick: 0,
                bot_net_id: 1,
                bot_team: 0,
                params: &BotParams::HARD,
                policy: &TacticalPolicyNet::TRAINED_V3,
                focus_pos: focus,
                terrain: &terrain,
                roles: &mut roles,
                snapshot: &snapshot,
                strategic_plan: None,
                rng: &mut rng,
                memory: &mut memory2,
            },
            4,
        )
    };
    assert_eq!(first.len(), 1);

    world.items = vec![PickupTestWorld::item(61, 401, (21, 20))];
    let dropped_swap = {
        let terrain = TerrainGrid::from_world_view(&world);
        let mut rng = BotRng::new(1, 1);
        handle_scavenge_pickups(
            &mut MicroTickCtx {
                world: &world,
                encoder: &world,
                tick: PICKUP_UNIT_COOLDOWN_TICKS,
                bot_net_id: 1,
                bot_team: 0,
                params: &BotParams::HARD,
                policy: &TacticalPolicyNet::TRAINED_V3,
                focus_pos: focus,
                terrain: &terrain,
                roles: &mut roles,
                snapshot: &snapshot,
                strategic_plan: None,
                rng: &mut rng,
                memory: &mut memory2,
            },
            4,
        )
    };
    assert!(
        dropped_swap.is_empty(),
        "spatial cooldown must prevent weapon-swap pickup loop within 4 cells: {dropped_swap:?}"
    );
}

#[test]
fn scavenged_and_combat_specials_never_emit_duplicate_target_spec_on_same_tick() {
    let mut u0 = PickupTestWorld::unit(0, 101, 0, (18, 20));
    u0.definition = 1;
    let e0 = PickupTestWorld::unit(1, 201, 1, (24, 20));
    let e1 = PickupTestWorld::unit(2, 202, 1, (24, 21));
    let mut world = PickupTestWorld::new(vec![u0, e0, e1], Vec::new());
    world.profiles = vec![default_melee_profile(), PickupTestWorld::ranged_profile(12)];
    let action = UnitSpecialAction::ReadyTargeted {
        min_range_wu: 2 * WORLD_UNITS_PER_CELL,
        range_wu: 10 * WORLD_UNITS_PER_CELL,
        blast_radius_wu: 2 * WORLD_UNITS_PER_CELL,
        projectile_speed: 256,
        media_extinguished: false,
        high_arc: true,
        attack_location_only: false,
        use_special_flag: true,
    };
    world.scavenged_actions.insert(0, action);
    world.combat_special_actions.insert(0, action);

    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let terrain = TerrainGrid::from_world_view(&world);
    let mut rng = BotRng::new(1, 1);
    let mut memory = MicroMemoryState::default();

    let cmds = issue_micro_orders_view(
        &mut MicroTickCtx {
            world: &world,
            encoder: &world,
            tick: 100,
            bot_net_id: 1,
            bot_team: 0,
            params: &BotParams::HARD,
            policy: &TacticalPolicyNet::TRAINED_V3,
            focus_pos: (0, 0),
            terrain: &terrain,
            roles: &mut roles,
            snapshot: &snapshot,
            strategic_plan: None,
            rng: &mut rng,
            memory: &mut memory,
        },
        4,
    );
    let target_spec_count = cmds
        .iter()
        .filter(|pkt| {
            matches!(
                pkt.payload,
                CommandPayload::Target(ref t) if (t.flags & TARGET_FLAG_SPECIAL) != 0
            )
        })
        .count();
    assert_eq!(
        target_spec_count, 1,
        "must emit exactly one TargetSpec on the same tick, got: {cmds:?}"
    );
    assert!(
        memory.is_unit_micro_moving(101, 100),
        "unit given TargetSpec on tick 100 must be protected from conflicting same-tick Move"
    );
}

#[test]
fn special_target_guards_self_blast_and_flat_trajectory_corridor() {
    let shooter = PickupTestWorld::unit(0, 101, 0, (20, 20));
    let close_enemy = PickupTestWorld::unit(1, 201, 1, (21, 20));
    let world_self = PickupTestWorld::new(vec![shooter, close_enemy], Vec::new());
    let mut roles = RoleCache::default();
    let self_hit = find_best_safe_special_target(
        &world_self,
        &mut roles,
        0,
        0,
        &SpecialWeaponSpec {
            min_range_wu: 0,
            range_wu: 10 * WORLD_UNITS_PER_CELL,
            blast_radius_wu: 2 * WORLD_UNITS_PER_CELL,
            projectile_speed: 256,
            media_extinguished: false,
            high_arc: true,
            require_high_value_or_cluster: false,
            min_value_threshold: 0,
            prefer_ranged_artillery: false,
            preferred_target_id: None,
        },
        &BotParams::HARD,
    );
    assert!(
        self_hit.is_none(),
        "explosive special must not target within self-blast clearance"
    );

    let ally_in_front = PickupTestWorld::unit(1, 102, 0, (21, 20));
    let far_enemy = PickupTestWorld::unit(2, 201, 1, (28, 20));
    let world_corridor = PickupTestWorld::new(vec![shooter, ally_in_front, far_enemy], Vec::new());
    let flat_hit = find_best_safe_special_target(
        &world_corridor,
        &mut roles,
        0,
        0,
        &SpecialWeaponSpec {
            min_range_wu: 0,
            range_wu: 10 * WORLD_UNITS_PER_CELL,
            blast_radius_wu: 2 * WORLD_UNITS_PER_CELL,
            projectile_speed: 256,
            media_extinguished: false,
            high_arc: false,
            require_high_value_or_cluster: false,
            min_value_threshold: 0,
            prefer_ranged_artillery: false,
            preferred_target_id: None,
        },
        &BotParams::HARD,
    );
    assert!(
        flat_hit.is_none(),
        "flat-trajectory explosive special must not fire through a friendly in front"
    );
}

#[test]
fn ranged_focus_fire_blocks_back_rank_shooting_through_front_teammate() {
    let mut back = PickupTestWorld::unit(0, 101, 0, (20, 20));
    back.definition = 1;
    let mut front = PickupTestWorld::unit(1, 102, 0, (20, 20));
    front.definition = 1;
    front.position.0 += 200;
    let enemy = PickupTestWorld::unit(2, 201, 1, (28, 20));

    let mut world = PickupTestWorld::new(vec![back, front, enemy], Vec::new());
    world.profiles = vec![default_melee_profile(), PickupTestWorld::ranged_profile(12)];
    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let mut memory = MicroMemoryState::default();

    let cmds = {
        let terrain = TerrainGrid::from_world_view(&world);
        let mut rng = BotRng::new(1, 1);
        handle_ranged_focus_fire(
            &mut MicroTickCtx {
                world: &world,
                encoder: &world,
                tick: 60,
                bot_net_id: 1,
                bot_team: 0,
                params: &BotParams::HARD,
                policy: &TacticalPolicyNet::TRAINED_V3,
                focus_pos: front.position,
                terrain: &terrain,
                roles: &mut roles,
                snapshot: &snapshot,
                strategic_plan: None,
                rng: &mut rng,
                memory: &mut memory,
            },
            4,
        )
    };
    assert_eq!(cmds.len(), 1);
    assert!(
        matches!(
            cmds[0].payload,
            CommandPayload::Target(ref t) if t.unit_ids == vec![102]
        ),
        "only front-rank unit 102 should fire when back-rank unit 101 is blocked: {cmds:?}"
    );
}

#[test]
fn explosive_evasion_never_walks_closer_to_bouncing_grenade() {
    let unit = PickupTestWorld::unit(0, 101, 0, (20, 20));
    let enemy = PickupTestWorld::unit(1, 201, 1, (30, 30));
    let mut world = PickupTestWorld::new(vec![unit, enemy], Vec::new());
    let impact_pos = (unit.position.0 - 544, unit.position.1 + 2017);
    world.flights.push(ProjectileFlightView {
        tracking_key: 77,
        position: impact_pos,
        z: 100,
        velocity: (8, -4, 10),
        gravity: -2,
        countdown: 0,
        at_rest: false,
        explosive_blast_radius: Some(1639),
        is_high_damage_linear: false,
        media_extinguished: false,
        owner_team: Some(0),
        target_slot: None,
    });

    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let terrain = TerrainGrid::from_world_view(&world);
    let mut rng = BotRng::new(7, 1);
    let mut memory = MicroMemoryState::default();
    memory.sync_active_flights_view(&world, 0);

    let cmds = handle_hazard_evasion(
        &mut MicroTickCtx {
            world: &world,
            encoder: &world,
            tick: 20,
            bot_net_id: 1,
            bot_team: 0,
            params: &BotParams::HARD,
            policy: &TacticalPolicyNet::TRAINED_V3,
            focus_pos: unit.position,
            terrain: &terrain,
            roles: &mut roles,
            snapshot: &snapshot,
            strategic_plan: None,
            rng: &mut rng,
            memory: &mut memory,
        },
        4,
    );
    assert_eq!(cmds.len(), 1);
    let CommandPayload::Movement(ref mv) = cmds[0].payload else {
        panic!("expected Movement packet, got {cmds:?}");
    };
    let dest = mv.waypoints[0];
    let cur_dist = distance2d(
        unit.position.0 - impact_pos.0,
        unit.position.1 - impact_pos.1,
    );
    let dest_dist = distance2d(dest.x - impact_pos.0, dest.y - impact_pos.1);
    assert!(
        dest_dist > cur_dist,
        "evasion must move farther from explosive ({dest_dist} <= {cur_dist}): dest={dest:?}"
    );
}

#[test]
fn ranged_focus_fire_respects_max_range_and_control_hill_advance() {
    let mut shooter = PickupTestWorld::unit(0, 101, 0, (10, 10));
    shooter.definition = 1;
    let enemy_far = PickupTestWorld::unit(1, 201, 1, (34, 10));
    let mut world = PickupTestWorld::new(vec![shooter, enemy_far], Vec::new());
    world.profiles = vec![default_melee_profile(), PickupTestWorld::ranged_profile(25)];
    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let mut memory = MicroMemoryState::default();

    let hill_plan = StrategicPlan {
        mode: crate::strategy::GameModeKind::KingOfTheHill,
        posture: StrategicPosture::ControlHill {
            hill_pos: (25 * WORLD_UNITS_PER_CELL, 40 * WORLD_UNITS_PER_CELL),
            capture_radius: KOTH_CAPTURE_RADIUS,
            threat_pos: enemy_far.position,
        },
        allocation: None,
        our_value: 300,
        total_enemy_value: 300,
        active_enemy_teams: 1,
        learned_macro: None,
        recommended_formation: None,
        doctrine: None,
        phase: None,
        updated_tick: 0,
    };

    let suppressed = {
        let terrain = TerrainGrid::from_world_view(&world);
        let mut rng = BotRng::new(1, 1);
        handle_ranged_focus_fire(
            &mut MicroTickCtx {
                world: &world,
                encoder: &world,
                tick: 60,
                bot_net_id: 1,
                bot_team: 0,
                params: &BotParams::HARD,
                policy: &TacticalPolicyNet::TRAINED_V3,
                focus_pos: shooter.position,
                terrain: &terrain,
                roles: &mut roles,
                snapshot: &snapshot,
                strategic_plan: Some(&hill_plan),
                rng: &mut rng,
                memory: &mut memory,
            },
            4,
        )
    };
    assert!(
        suppressed.is_empty(),
        "distant target must not override ControlHill advance: {suppressed:?}"
    );

    world.units[1] = PickupTestWorld::unit(1, 201, 1, (20, 10));
    let snapshot_close = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let engaged = {
        let terrain = TerrainGrid::from_world_view(&world);
        let mut rng = BotRng::new(1, 1);
        handle_ranged_focus_fire(
            &mut MicroTickCtx {
                world: &world,
                encoder: &world,
                tick: 120,
                bot_net_id: 1,
                bot_team: 0,
                params: &BotParams::HARD,
                policy: &TacticalPolicyNet::TRAINED_V3,
                focus_pos: shooter.position,
                terrain: &terrain,
                roles: &mut roles,
                snapshot: &snapshot_close,
                strategic_plan: Some(&hill_plan),
                rng: &mut rng,
                memory: &mut memory,
            },
            4,
        )
    };
    assert_eq!(
        engaged.len(),
        1,
        "enemy within comfortable weapon range must still be engaged during ControlHill"
    );

    world.profiles[1] = PickupTestWorld::ranged_profile(8);
    let mut roles_short = RoleCache::default();
    let snapshot_short = build_world_snapshot_view(&world, &mut roles_short, 0, 0);
    let mut memory_short = MicroMemoryState::default();
    let out_of_range = {
        let terrain = TerrainGrid::from_world_view(&world);
        let mut rng = BotRng::new(1, 1);
        handle_ranged_focus_fire(
            &mut MicroTickCtx {
                world: &world,
                encoder: &world,
                tick: 180,
                bot_net_id: 1,
                bot_team: 0,
                params: &BotParams::HARD,
                policy: &TacticalPolicyNet::TRAINED_V3,
                focus_pos: shooter.position,
                terrain: &terrain,
                roles: &mut roles_short,
                snapshot: &snapshot_short,
                strategic_plan: None,
                rng: &mut rng,
                memory: &mut memory_short,
            },
            4,
        )
    };
    assert!(
        out_of_range.is_empty(),
        "target beyond unit max_range must not trigger ranged focus fire: {out_of_range:?}"
    );
}

#[test]
fn detonator_proactively_separates_and_avoids_command_spam_while_moving() {
    let mut det = PickupTestWorld::unit(0, 10, 0, (16, 16));
    det.definition = 1;
    let f1 = PickupTestWorld::unit(1, 11, 0, (15, 16));
    let f2 = PickupTestWorld::unit(2, 12, 0, (16, 15));
    let f3 = PickupTestWorld::unit(3, 13, 0, (15, 15));
    let far_enemy = PickupTestWorld::unit(4, 20, 1, (48, 48));

    let mut world = PickupTestWorld::new(vec![det, f1, f2, f3, far_enemy], Vec::new());
    world.profiles = vec![
        default_melee_profile(),
        PickupTestWorld::detonator_profile(),
    ];

    let terrain = TerrainGrid::from_world_view(&world);
    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let mut memory = MicroMemoryState::default();

    let cmds = {
        let mut rng = BotRng::new(1, 1);
        handle_detonator_specials(
            &mut MicroTickCtx {
                world: &world,
                encoder: &world,
                tick: 100,
                bot_net_id: 1,
                bot_team: 0,
                params: &BotParams::NORMAL,
                policy: &TacticalPolicyNet::TRAINED_V3,
                focus_pos: (0, 0),
                terrain: &terrain,
                roles: &mut roles,
                snapshot: &snapshot,
                strategic_plan: None,
                rng: &mut rng,
                memory: &mut memory,
            },
            4,
        )
    };
    assert_eq!(
        cmds.len(),
        1,
        "detonator inside friendly stack must proactively separate even when enemies are far"
    );
    assert!(
        memory.is_unit_micro_moving(10, 100 + DETONATOR_SAFETY_COOLDOWN_TICKS + 5),
        "safety move protection must outlast cooldown so strategy cannot drag detonator back"
    );

    let CommandPayload::Movement(first_move) = &cmds[0].payload else {
        panic!("expected movement command, got {:?}", cmds[0].payload);
    };
    let dest = (first_move.waypoints[0].x, first_move.waypoints[0].y);
    let dx = dest.0 - world.units[0].position.0;
    let dy = dest.1 - world.units[0].position.1;
    let step_dist = distance2d(dx, dy).max(1);
    world.units[0].position = (
        world.units[0].position.0 + (dx * WORLD_UNITS_PER_CELL) / step_dist,
        world.units[0].position.1 + (dy * WORLD_UNITS_PER_CELL) / step_dist,
    );

    let snapshot_moving = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let follow_up = {
        let mut rng = BotRng::new(1, 1);
        handle_detonator_specials(
            &mut MicroTickCtx {
                world: &world,
                encoder: &world,
                tick: 100 + DETONATOR_SAFETY_COOLDOWN_TICKS + 2,
                bot_net_id: 1,
                bot_team: 0,
                params: &BotParams::NORMAL,
                policy: &TacticalPolicyNet::TRAINED_V3,
                focus_pos: (0, 0),
                terrain: &terrain,
                roles: &mut roles,
                snapshot: &snapshot_moving,
                strategic_plan: None,
                rng: &mut rng,
                memory: &mut memory,
            },
            4,
        )
    };
    assert!(
        follow_up.is_empty(),
        "detonator actively walking toward a clear escape point must not spam redundant move orders: {follow_up:?}"
    );
}

#[test]
fn stuck_detonator_rotates_away_from_blocked_escape_direction() {
    let mut det = PickupTestWorld::unit(0, 10, 0, (16, 16));
    det.definition = 1;
    let f1 = PickupTestWorld::unit(1, 11, 0, (15, 16));
    let f2 = PickupTestWorld::unit(2, 12, 0, (15, 15));
    let f3 = PickupTestWorld::unit(3, 13, 0, (16, 15));
    let enemy = PickupTestWorld::unit(4, 20, 1, (26, 26));

    let mut world = PickupTestWorld::new(vec![det, f1, f2, f3, enemy], Vec::new());
    world.profiles = vec![
        default_melee_profile(),
        PickupTestWorld::detonator_profile(),
    ];

    let terrain = TerrainGrid::from_world_view(&world);
    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let mut memory = MicroMemoryState::default();

    let first = {
        let mut rng = BotRng::new(1, 1);
        handle_detonator_specials(
            &mut MicroTickCtx {
                world: &world,
                encoder: &world,
                tick: 200,
                bot_net_id: 1,
                bot_team: 0,
                params: &BotParams::NORMAL,
                policy: &TacticalPolicyNet::TRAINED_V3,
                focus_pos: (0, 0),
                terrain: &terrain,
                roles: &mut roles,
                snapshot: &snapshot,
                strategic_plan: None,
                rng: &mut rng,
                memory: &mut memory,
            },
            4,
        )
    };
    assert_eq!(first.len(), 1);
    let CommandPayload::Movement(first_move) = &first[0].payload else {
        panic!("expected movement command");
    };
    let first_dest = (first_move.waypoints[0].x, first_move.waypoints[0].y);

    // Detonator fails to move (body-blocked/pinned) after cooldown expires.
    let second = {
        let mut rng = BotRng::new(1, 1);
        handle_detonator_specials(
            &mut MicroTickCtx {
                world: &world,
                encoder: &world,
                tick: 200 + DETONATOR_SAFETY_COOLDOWN_TICKS + 2,
                bot_net_id: 1,
                bot_team: 0,
                params: &BotParams::NORMAL,
                policy: &TacticalPolicyNet::TRAINED_V3,
                focus_pos: (0, 0),
                terrain: &terrain,
                roles: &mut roles,
                snapshot: &snapshot,
                strategic_plan: None,
                rng: &mut rng,
                memory: &mut memory,
            },
            4,
        )
    };
    assert_eq!(
        second.len(),
        1,
        "stuck detonator must re-issue escape order"
    );
    let CommandPayload::Movement(second_move) = &second[0].payload else {
        panic!("expected movement command");
    };
    let second_dest = (second_move.waypoints[0].x, second_move.waypoints[0].y);

    assert_ne!(
        first_dest, second_dest,
        "stuck detonator must rotate away from the previously blocked destination"
    );
}

#[test]
fn wounded_friendly_detonator_causes_nearby_friendlies_to_evade() {
    let mut wounded_wight = PickupTestWorld::unit(0, 10, 0, (16, 16));
    wounded_wight.definition = 1;
    wounded_wight.health = 180;
    wounded_wight.max_health = 384;
    let f1 = PickupTestWorld::unit(1, 11, 0, (17, 16));
    let f2 = PickupTestWorld::unit(2, 12, 0, (16, 17));
    let enemy = PickupTestWorld::unit(3, 20, 1, (32, 32));

    let mut world = PickupTestWorld::new(vec![wounded_wight, f1, f2, enemy], Vec::new());
    world.profiles = vec![
        default_melee_profile(),
        PickupTestWorld::detonator_profile(),
    ];

    let terrain = TerrainGrid::from_world_view(&world);
    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let mut rng = BotRng::new(7, 1);
    let mut memory = MicroMemoryState::default();

    let cmds = handle_hazard_evasion(
        &mut MicroTickCtx {
            world: &world,
            encoder: &world,
            tick: 300,
            bot_net_id: 1,
            bot_team: 0,
            params: &BotParams::NORMAL,
            policy: &TacticalPolicyNet::TRAINED_V3,
            focus_pos: world.units[0].position,
            terrain: &terrain,
            roles: &mut roles,
            snapshot: &snapshot,
            strategic_plan: None,
            rng: &mut rng,
            memory: &mut memory,
        },
        4,
    );
    assert!(
        !cmds.is_empty(),
        "friendly units beside a wounded friendly detonator must evade its blast zone"
    );
    let unit_ids = match &cmds[0].payload {
        CommandPayload::Movement(mv) => &mv.unit_ids,
        CommandPayload::General(cmd) => &cmd.unit_ids,
        other => panic!("expected movement or scatter evasion command, got {other:?}"),
    };
    assert!(unit_ids.contains(&11) && unit_ids.contains(&12));
    assert!(!unit_ids.contains(&10));
}

#[test]
fn friendly_fire_score_penalizes_friendly_detonator_in_blast_radius() {
    let mut friendly_wight = PickupTestWorld::unit(0, 10, 0, (16, 16));
    friendly_wight.definition = 1;
    let enemy_warrior = PickupTestWorld::unit(1, 20, 1, (17, 16));

    let mut world = PickupTestWorld::new(vec![friendly_wight, enemy_warrior], Vec::new());
    world.profiles = vec![
        default_melee_profile(),
        PickupTestWorld::detonator_profile(),
    ];
    let mut roles = RoleCache::default();

    let score = friendly_fire_score_with_weights_view(
        &world,
        &mut roles,
        0,
        world.units[1].position,
        2 * WORLD_UNITS_PER_CELL,
        WORLD_UNITS_PER_CELL,
        150,
    );
    assert!(
        score < 0,
        "artillery blast splashing a friendly detonator must score negative to prevent chain wipes, got {score}"
    );
}

#[test]
fn auto_engage_unsafe_artillery_is_stopped_when_no_safe_or_edge_target_exists() {
    let mut art = PickupTestWorld::unit(0, 101, 0, (12, 20));
    art.definition = 1;
    art.auto_engage_range = 10 * WORLD_UNITS_PER_CELL;

    let enemy = PickupTestWorld::unit(1, 201, 1, (18, 20));
    let f1 = PickupTestWorld::unit(2, 102, 0, (17, 20));
    let f2 = PickupTestWorld::unit(3, 103, 0, (19, 20));
    let f3 = PickupTestWorld::unit(4, 104, 0, (18, 19));
    let f4 = PickupTestWorld::unit(5, 105, 0, (18, 21));

    let world = PickupTestWorld {
        units: vec![art, enemy, f1, f2, f3, f4],
        items: Vec::new(),
        flights: Vec::new(),
        profiles: vec![
            default_melee_profile(),
            PickupTestWorld::artillery_profile(),
        ],
        scavenged_actions: BTreeMap::new(),
        combat_special_actions: BTreeMap::new(),
    };
    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let terrain = TerrainGrid::from_world_view(&world);
    let mut memory = MicroMemoryState::default();

    let run_at = |tick: u32, roles: &mut RoleCache, memory: &mut MicroMemoryState| {
        let mut rng = BotRng::new(1, 1);
        handle_friendly_fire_gate_and_artillery(
            &mut MicroTickCtx {
                world: &world,
                encoder: &world,
                tick,
                bot_net_id: 1,
                bot_team: 0,
                params: &BotParams::HARD,
                policy: &TacticalPolicyNet::TRAINED_V3,
                focus_pos: (0, 0),
                terrain: &terrain,
                roles,
                snapshot: &snapshot,
                strategic_plan: None,
                rng: &mut rng,
                memory,
            },
            4,
        )
    };

    let first = run_at(100, &mut roles, &mut memory);
    assert_eq!(first.len(), 1);
    assert!(
        matches!(
            first[0].payload,
            CommandPayload::Movement(ref m)
                if m.unit_ids == vec![101]
                    && m.waypoints
                        .first()
                        .is_some_and(|wp| wp.x <= 9 * WORLD_UNITS_PER_CELL + 256)
        ),
        "idle artillery inside unsafe auto-engage range must step back 3..5 cells instead of spamming GENERAL_STOP: {first:?}"
    );
    assert!(
        memory.is_unit_micro_moving(101, 100),
        "fallback move must mark artillery micro-moving"
    );

    let during_move = run_at(120, &mut roles, &mut memory);
    assert!(
        during_move.is_empty(),
        "must not emit GENERAL_STOP or duplicate move while fallback move is protected: {during_move:?}"
    );

    let during_reposition_cd = run_at(150, &mut roles, &mut memory);
    assert!(
        during_reposition_cd.is_empty(),
        "completely idle artillery on reposition cooldown must emit zero GENERAL_STOP orders: {during_reposition_cd:?}"
    );

    let after_reposition_cd = run_at(160, &mut roles, &mut memory);
    assert_eq!(after_reposition_cd.len(), 1);
    assert!(
        matches!(
            after_reposition_cd[0].payload,
            CommandPayload::Movement(ref m) if m.unit_ids == vec![101]
        ),
        "artillery still inside unsafe auto-engage range steps back again once reposition cooldown expires: {after_reposition_cd:?}"
    );
}

#[test]
fn velocity_projected_friendly_splash_rejects_artillery_shot_into_charging_ally() {
    let mut art = PickupTestWorld::unit(0, 101, 0, (10, 20));
    art.definition = 1;
    let mut charging_ally = PickupTestWorld::unit(1, 102, 0, (15, 20));
    charging_ally.velocity = (128, 0);
    let enemy = PickupTestWorld::unit(2, 201, 1, (20, 20));

    let world = PickupTestWorld {
        units: vec![art, charging_ally, enemy],
        items: Vec::new(),
        flights: Vec::new(),
        profiles: vec![
            default_melee_profile(),
            PickupTestWorld::artillery_profile(),
        ],
        scavenged_actions: BTreeMap::new(),
        combat_special_actions: BTreeMap::new(),
    };
    let mut roles = RoleCache::default();
    let profile = PickupTestWorld::artillery_profile();

    let static_score = friendly_fire_score_with_weights_view(
        &world,
        &mut roles,
        0,
        enemy.position,
        profile.blast_radius,
        BotParams::HARD.ff_margin_wu,
        BotParams::HARD.ff_ally_weight_pct,
    );
    assert!(
        static_score > 0,
        "charging ally starts outside static blast radius, got {static_score}"
    );

    let projected_score = friendly_fire_score_projected_view(
        &world,
        &mut roles,
        0,
        art.position,
        enemy.position,
        profile.projectile_speed,
        profile.blast_radius,
        BotParams::HARD.ff_margin_wu,
        BotParams::HARD.ff_ally_weight_pct,
    );
    assert!(
        projected_score <= 0,
        "velocity-projected FF score must reject shot where charging ally enters blast zone on impact, got {projected_score}"
    );

    let target = find_best_safe_artillery_target_view(
        &world,
        &mut roles,
        0,
        0,
        &profile,
        &BotParams::HARD,
        &TacticalPolicyNet::TRAINED_V3,
    );
    assert!(
        target.is_none(),
        "artillery target search must reject enemy when friendly melee is charging into impact zone: {target:?}"
    );
}

#[test]
fn kiting_forbid_kiting_exit_in_allocation_keeps_ranged_unit_inside_objective_ring() {
    use super::kiting::handle_ranged_kiting;
    use crate::rng::BotRng;
    use crate::strategy::{
        AssignedSquadTask, GameModeKind, LookaheadOutcome, SquadSlot, SquadTask, SquadTaskKind,
        TacticalAllocation, TaskKey,
    };

    let ring_center = (
        20 * WORLD_UNITS_PER_CELL + 256,
        20 * WORLD_UNITS_PER_CELL + 256,
    );
    let ring_radius = 2 * WORLD_UNITS_PER_CELL;

    let mut archer = PickupTestWorld::unit(0, 101, 0, (19, 20));
    archer.definition = 1;
    let enemy = PickupTestWorld::unit(1, 201, 1, (21, 20));

    let world = PickupTestWorld {
        units: vec![archer, enemy],
        items: Vec::new(),
        flights: Vec::new(),
        profiles: vec![default_melee_profile(), PickupTestWorld::ranged_profile(10)],
        scavenged_actions: BTreeMap::new(),
        combat_special_actions: BTreeMap::new(),
    };
    let terrain = TerrainGrid::from_world_view(&world);
    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);

    let make_plan = |forbid_exit: bool| -> StrategicPlan {
        let task = SquadTask::new(
            TaskKey::for_flag(SquadTaskKind::HoldZone, 0),
            ring_center,
            enemy.position,
            ring_radius,
            950,
            400,
        )
        .with_ring(true, forbid_exit);
        let lookahead = LookaheadOutcome {
            travel_ticks: 0,
            projected_pos: ring_center,
            projected_elev_delta: 0,
            has_clear_los: true,
            target_is_wet_for_explosives: false,
            expected_damage_dealt: 0,
            expected_damage_taken: 0,
            unreturned_poke_penalty: 0,
            aoe_and_choke_penalty: 0,
            wet_dud_penalty: 0,
            ffa_crossfire_penalty: 0,
            third_party_bonus: 0,
            ffa_exposure_penalty: 0,
            net_trade_score: 0,
        };
        let alloc = TacticalAllocation {
            candidates: vec![task],
            assignments: vec![AssignedSquadTask {
                slot: SquadSlot::RangedMain,
                role: UnitRole::RangedDirect,
                unit_indices: vec![0],
                task,
                lookahead,
                utility_score: 950,
            }],
            primary_task: Some(task),
        };
        StrategicPlan {
            mode: GameModeKind::BodyCount,
            posture: StrategicPosture::Advance {
                target_pos: enemy.position,
            },
            allocation: Some(alloc),
            our_value: 300,
            total_enemy_value: 300,
            active_enemy_teams: 1,
            learned_macro: None,
            recommended_formation: None,
            doctrine: None,
            phase: None,
            updated_tick: 0,
        }
    };

    let unlocked_plan = make_plan(false);
    let mut mem_unlocked = MicroMemoryState::default();
    let mut rng_a = BotRng::new(77, 1);
    let unlocked_orders = handle_ranged_kiting(
        &mut MicroTickCtx {
            world: &world,
            encoder: &world,
            tick: 60,
            bot_net_id: 1,
            bot_team: 0,
            params: &BotParams::HARD,
            focus_pos: archer.position,
            terrain: &terrain,
            roles: &mut roles,
            policy: &TacticalPolicyNet::TRAINED_V3,
            snapshot: &snapshot,
            strategic_plan: Some(&unlocked_plan),
            memory: &mut mem_unlocked,
            rng: &mut rng_a,
        },
        4,
    );
    assert!(
        unlocked_orders.iter().any(|p| match &p.payload {
            CommandPayload::Movement(m) => m.waypoints.first().is_some_and(|wp| {
                distance2d(wp.x - ring_center.0, wp.y - ring_center.1) > ring_radius
            }),
            _ => false,
        }),
        "without forbid_kiting_exit, archer near ring edge should kite outside ring: {unlocked_orders:?}"
    );

    let locked_plan = make_plan(true);
    let mut mem_locked = MicroMemoryState::default();
    let mut rng_b = BotRng::new(77, 1);
    let locked_orders = handle_ranged_kiting(
        &mut MicroTickCtx {
            world: &world,
            encoder: &world,
            tick: 60,
            bot_net_id: 1,
            bot_team: 0,
            params: &BotParams::HARD,
            focus_pos: archer.position,
            terrain: &terrain,
            roles: &mut roles,
            policy: &TacticalPolicyNet::TRAINED_V3,
            snapshot: &snapshot,
            strategic_plan: Some(&locked_plan),
            memory: &mut mem_locked,
            rng: &mut rng_b,
        },
        4,
    );
    let exited_ring = locked_orders.iter().any(|p| match &p.payload {
        CommandPayload::Movement(m) => m
            .waypoints
            .first()
            .is_some_and(|wp| distance2d(wp.x - ring_center.0, wp.y - ring_center.1) > ring_radius),
        _ => false,
    });
    assert!(
        !exited_ring,
        "forbid_kiting_exit on allocated SquadTask must prevent kiting outside capture ring even with generic posture: {locked_orders:?}"
    );
}

#[test]
fn special_target_rejects_moving_ally_entering_blast_during_flight() {
    let shooter = PickupTestWorld::unit(0, 101, 0, (10, 20));
    let mut charging_ally = PickupTestWorld::unit(1, 102, 0, (15, 20));
    charging_ally.velocity = (96, 0);
    let enemy = PickupTestWorld::unit(2, 201, 1, (20, 20));

    let world = PickupTestWorld::new(vec![shooter, charging_ally, enemy], Vec::new());
    let mut roles = RoleCache::default();
    let spec = SpecialWeaponSpec {
        min_range_wu: 2 * WORLD_UNITS_PER_CELL,
        range_wu: 12 * WORLD_UNITS_PER_CELL,
        blast_radius_wu: 2 * WORLD_UNITS_PER_CELL,
        projectile_speed: 256,
        media_extinguished: false,
        high_arc: true,
        require_high_value_or_cluster: false,
        min_value_threshold: 0,
        prefer_ranged_artillery: false,
        preferred_target_id: None,
    };

    let target = find_best_safe_special_target(&world, &mut roles, 0, 0, &spec, &BotParams::HARD);
    assert!(
        target.is_none(),
        "explosive special target search must reject shot when charging ally enters blast during flight: {target:?}"
    );
}

#[test]
fn artillery_segment_prediction_avoids_fast_crossing_ally() {
    let mut art = PickupTestWorld::unit(0, 101, 0, (10, 20));
    art.definition = 1;
    let mut crossing_ally = PickupTestWorld::unit(1, 102, 0, (16, 16));
    crossing_ally.velocity = (96, 96);
    let enemy = PickupTestWorld::unit(2, 201, 1, (20, 20));

    let world = PickupTestWorld {
        units: vec![art, crossing_ally, enemy],
        items: Vec::new(),
        flights: Vec::new(),
        profiles: vec![
            default_melee_profile(),
            PickupTestWorld::artillery_profile(),
        ],
        scavenged_actions: BTreeMap::new(),
        combat_special_actions: BTreeMap::new(),
    };
    let mut roles = RoleCache::default();
    let profile = PickupTestWorld::artillery_profile();

    let score = friendly_fire_score_projected_view(
        &world,
        &mut roles,
        0,
        art.position,
        enemy.position,
        profile.projectile_speed,
        profile.blast_radius,
        BotParams::HARD.ff_margin_wu,
        BotParams::HARD.ff_ally_weight_pct,
    );
    assert!(
        score <= 0,
        "ally crossing through blast zone during flight must score non-positive, got {score}"
    );
}

#[test]
fn easy_difficulty_artillery_withholds_near_friendly_and_blocks_self_blast() {
    const {
        assert!(BotParams::EASY.ff_ally_weight_pct >= 200);
        assert!(BotParams::EASY.ff_margin_wu >= 768);
    }

    let mut close_art_profile = PickupTestWorld::artillery_profile();
    close_art_profile.min_range = 0;

    let mut art = PickupTestWorld::unit(0, 101, 0, (12, 20));
    art.definition = 1;
    art.has_target_order = true;
    art.target_slot = Some(1);
    let close_enemy = PickupTestWorld::unit(1, 201, 1, (13, 20));

    let world = PickupTestWorld {
        units: vec![art, close_enemy],
        items: Vec::new(),
        flights: Vec::new(),
        profiles: vec![default_melee_profile(), close_art_profile],
        scavenged_actions: BTreeMap::new(),
        combat_special_actions: BTreeMap::new(),
    };
    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let terrain = TerrainGrid::from_world_view(&world);
    let mut memory = MicroMemoryState::default();
    let mut rng = BotRng::new(1, 1);

    let safe_target = find_best_safe_artillery_target_view(
        &world,
        &mut roles,
        0,
        0,
        &close_art_profile,
        &BotParams::EASY,
        &TacticalPolicyNet::TRAINED_V3,
    );
    assert!(
        safe_target.is_none(),
        "artillery with min_range=0 must reject self-blast target: {safe_target:?}"
    );

    let cmds = handle_friendly_fire_gate_and_artillery(
        &mut MicroTickCtx {
            world: &world,
            encoder: &world,
            tick: 100,
            bot_net_id: 1,
            bot_team: 0,
            params: &BotParams::EASY,
            policy: &TacticalPolicyNet::TRAINED_V3,
            focus_pos: art.position,
            terrain: &terrain,
            roles: &mut roles,
            snapshot: &snapshot,
            strategic_plan: None,
            rng: &mut rng,
            memory: &mut memory,
        },
        4,
    );
    assert_eq!(cmds.len(), 1);
    assert!(
        matches!(cmds[0].payload, CommandPayload::General(ref g) if g.unit_ids == vec![101]),
        "easy artillery actively aiming inside self-blast radius must be stopped: {cmds:?}"
    );
}

#[test]
fn small_squad_core_blast_and_wounded_friendly_are_gated() {
    let mut art = PickupTestWorld::unit(0, 101, 0, (10, 20));
    art.definition = 1;
    let mut wounded_ally = PickupTestWorld::unit(1, 102, 0, (18, 20));
    wounded_ally.health = 40;
    wounded_ally.max_health = 220;
    let enemy1 = PickupTestWorld::unit(2, 201, 1, (19, 20));
    let enemy2 = PickupTestWorld::unit(3, 202, 1, (19, 21));

    let world = PickupTestWorld {
        units: vec![art, wounded_ally, enemy1, enemy2],
        items: Vec::new(),
        flights: Vec::new(),
        profiles: vec![
            default_melee_profile(),
            PickupTestWorld::artillery_profile(),
        ],
        scavenged_actions: BTreeMap::new(),
        combat_special_actions: BTreeMap::new(),
    };
    let mut roles = RoleCache::default();
    let profile = PickupTestWorld::artillery_profile();

    let score = friendly_fire_score_projected_view(
        &world,
        &mut roles,
        0,
        art.position,
        enemy1.position,
        profile.projectile_speed,
        profile.blast_radius,
        BotParams::HARD.ff_margin_wu,
        BotParams::HARD.ff_ally_weight_pct,
    );
    assert!(
        score <= 0,
        "small-squad explosive shot with wounded ally in core blast must be gated, got {score}"
    );
}

#[test]
fn detonator_withholds_pop_when_friendly_charging_into_blast() {
    let mut det = PickupTestWorld::unit(0, 101, 0, (20, 20));
    det.definition = 1;
    let mut charging_ally = PickupTestWorld::unit(1, 102, 0, (16, 20));
    charging_ally.velocity = (128, 0);
    let enemy1 = PickupTestWorld::unit(2, 201, 1, (21, 20));
    let enemy2 = PickupTestWorld::unit(3, 202, 1, (20, 21));

    let world = PickupTestWorld {
        units: vec![det, charging_ally, enemy1, enemy2],
        items: Vec::new(),
        flights: Vec::new(),
        profiles: vec![
            default_melee_profile(),
            PickupTestWorld::detonator_profile(),
        ],
        scavenged_actions: BTreeMap::new(),
        combat_special_actions: BTreeMap::new(),
    };
    let mut roles = RoleCache::default();
    let snapshot = build_world_snapshot_view(&world, &mut roles, 0, 0);
    let terrain = TerrainGrid::from_world_view(&world);
    let mut memory = MicroMemoryState::default();
    let mut rng = BotRng::new(1, 1);

    let cmds = handle_detonator_specials(
        &mut MicroTickCtx {
            world: &world,
            encoder: &world,
            tick: 100,
            bot_net_id: 1,
            bot_team: 0,
            params: &BotParams::HARD,
            policy: &TacticalPolicyNet::TRAINED_V3,
            focus_pos: det.position,
            terrain: &terrain,
            roles: &mut roles,
            snapshot: &snapshot,
            strategic_plan: None,
            rng: &mut rng,
            memory: &mut memory,
        },
        4,
    );
    let popped = cmds.iter().any(|pkt| {
        matches!(
            pkt.payload,
            CommandPayload::General(ref g) if g.unit_ids.contains(&101)
        )
    });
    assert!(
        !popped,
        "detonator must withhold pop when a friendly is charging into its blast radius: {cmds:?}"
    );
}
