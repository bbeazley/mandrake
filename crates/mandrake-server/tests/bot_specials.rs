use std::collections::BTreeMap;

use mandrake_common::FourCC;
use mandrake_rec::{CommandPacket, CommandPayload, CommandType, WORLD_UNITS_PER_CELL};
use mandrake_server::bot::roles::default_melee_profile;
use mandrake_server::bot::{
    BotBrain, BotCommandEncoder, BotDifficulty, BotPlayerInfo, BotWorldView, CellTerrainSample,
    GAME_TYPE_BODY_COUNT, GAME_TYPE_KING_OF_THE_HILL, GENERAL_SPECIAL, Myth2EngineWorldView,
    ObjectiveFlagView, ProjectileFlightView, TARGET_FLAG_SPECIAL, UnitProfile, UnitRole,
    UnitSpecialAction, UnitView,
};
use mandrake_sim::attack_ai::MonsterCombat;
use mandrake_sim::engine_rng::{
    EngineMonster, EngineObject, EngineProjectile, EngineWorld, MonsterDefinition, MonsterFormation,
};
use mandrake_tag::projectile::{
    DAMAGE_FLAG_AREA, PROJECTILE_DEFINITION_SIZE, ProjectileDefinition,
};

struct MockWorld {
    tick: u32,
    game_type: i16,
    units: Vec<UnitView>,
    profiles: Vec<UnitProfile>,
    flags: Vec<ObjectiveFlagView>,
    wet_all: bool,
    scavenged: BTreeMap<usize, UnitSpecialAction>,
    satchels: BTreeMap<usize, UnitSpecialAction>,
    combat_specials: BTreeMap<usize, UnitSpecialAction>,
}

impl MockWorld {
    fn new(tick: u32) -> Self {
        Self {
            tick,
            game_type: GAME_TYPE_BODY_COUNT,
            units: Vec::new(),
            profiles: vec![
                UnitProfile {
                    role: UnitRole::MeleeVanguard,
                    unit_weight: 200,
                    ..default_melee_profile()
                },
                UnitProfile {
                    role: UnitRole::ExplosiveArtillery,
                    max_range: 10 * WORLD_UNITS_PER_CELL,
                    blast_radius: 2 * WORLD_UNITS_PER_CELL,
                    unit_weight: 300,
                    duds_in_water: true,
                    ..default_melee_profile()
                },
                UnitProfile {
                    role: UnitRole::RangedDirect,
                    max_range: 12 * WORLD_UNITS_PER_CELL,
                    unit_weight: 400,
                    ..default_melee_profile()
                },
            ],
            flags: Vec::new(),
            wet_all: false,
            scavenged: BTreeMap::new(),
            satchels: BTreeMap::new(),
            combat_specials: BTreeMap::new(),
        }
    }

    fn add_unit(
        &mut self,
        id: u16,
        def: usize,
        player_index: i16,
        team: i16,
        cell: (i32, i32),
        hp: i32,
    ) -> usize {
        let slot = self.units.len();
        self.units.push(UnitView {
            slot,
            id,
            definition: def,
            player_index,
            team,
            position: (cell.0 * WORLD_UNITS_PER_CELL, cell.1 * WORLD_UNITS_PER_CELL),
            z: 0,
            velocity: (0, 0),
            facing: 0,
            health: hp,
            max_health: 200.max(hp),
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
        });
        slot
    }
}

impl BotWorldView for MockWorld {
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
        2
    }

    fn game_timer(&self) -> i32 {
        9_000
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

    fn teams_are_allied(&self, team_a: i16, team_b: i16) -> bool {
        team_a == team_b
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
        self.wet_all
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

    fn scavenged_item_action(&self, unit_slot: usize) -> Option<UnitSpecialAction> {
        self.scavenged.get(&unit_slot).copied()
    }

    fn satchel_trap_action(&self, unit_slot: usize) -> Option<UnitSpecialAction> {
        self.satchels.get(&unit_slot).copied()
    }

    fn combat_special_action(&self, unit_slot: usize) -> Option<UnitSpecialAction> {
        self.combat_specials.get(&unit_slot).copied()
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

struct MockEncoder;

impl BotCommandEncoder for MockEncoder {
    fn encode_movement(
        &self,
        bot_net_id: u8,
        unit_ids: &[u16],
        waypoints: &[(i32, i32)],
        _formation: Option<i16>,
        _facing: Option<u16>,
    ) -> Option<CommandPacket> {
        if unit_ids.is_empty() || waypoints.is_empty() {
            return None;
        }
        let mut raw = Vec::new();
        raw.extend_from_slice(&0u16.to_be_bytes());
        raw.extend_from_slice(&0i16.to_be_bytes());
        raw.extend_from_slice(&0u16.to_be_bytes());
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
        mandrake_server::bot::encode_general(bot_net_id, action, unit_ids)
    }

    fn encode_inventory(
        &self,
        bot_net_id: u8,
        projectile_definition: i16,
        slot: i16,
        unit_ids: &[u16],
    ) -> Option<CommandPacket> {
        mandrake_server::bot::encode_inventory(bot_net_id, projectile_definition, slot, unit_ids)
    }
}

#[test]
fn scavenged_item_equips_then_throws_and_respects_wet_and_friendly_fire_gates() {
    let mut world = MockWorld::new(0);
    let unit_slot = world.add_unit(10, 0, 0, 0, (10, 10), 200);
    let _enemy_slot = world.add_unit(20, 0, 1, 1, (15, 10), 200);

    world.scavenged.insert(
        unit_slot,
        UnitSpecialAction::EquipInventorySlot {
            projectile_def_index: 7,
            slot: 1,
            range_wu: 8 * WORLD_UNITS_PER_CELL,
            blast_radius_wu: 2 * WORLD_UNITS_PER_CELL,
            media_extinguished: true,
            high_arc: true,
            untargeted: false,
        },
    );

    let mut bot = BotBrain::with_difficulty(101, 1, 0, BotDifficulty::Hard);
    let orders = bot.tick_view_at(&world, &MockEncoder, 0);
    assert!(
        orders.iter().any(|p| matches!(
            &p.payload,
            CommandPayload::Inventory(inv)
                if inv.projectile_definition == 7 && inv.slot == 1 && inv.unit_ids == vec![10]
        )),
        "bot must equip scavenged offensive item when enemy is in range: {orders:?}"
    );

    world.scavenged.insert(
        unit_slot,
        UnitSpecialAction::ReadyTargeted {
            min_range_wu: 0,
            range_wu: 8 * WORLD_UNITS_PER_CELL,
            blast_radius_wu: 2 * WORLD_UNITS_PER_CELL,
            projectile_speed: 256,
            media_extinguished: true,
            high_arc: true,
            attack_location_only: false,
            use_special_flag: true,
        },
    );

    world.wet_all = true;
    let wet_orders = bot.tick_view_at(&world, &MockEncoder, 20);
    assert!(
        !wet_orders.iter().any(|p| matches!(
            &p.payload,
            CommandPayload::Target(t) if t.flags == TARGET_FLAG_SPECIAL
        )),
        "media-extinguished scavenged item must not be thrown onto wet ground: {wet_orders:?}"
    );

    world.wet_all = false;
    world.add_unit(11, 0, 0, 0, (15, 11), 200);
    let ff_orders = bot.tick_view_at(&world, &MockEncoder, 30);
    assert!(
        !ff_orders.iter().any(|p| matches!(
            &p.payload,
            CommandPayload::Target(t) if t.flags == TARGET_FLAG_SPECIAL
        )),
        "explosive scavenged item must not be thrown onto a friendly unit: {ff_orders:?}"
    );

    world.units.pop();
    let throw_orders = bot.tick_view_at(&world, &MockEncoder, 40);
    assert!(
        throw_orders.iter().any(|p| matches!(
            &p.payload,
            CommandPayload::Target(t)
                if t.flags == TARGET_FLAG_SPECIAL
                    && t.unit_ids == vec![10]
                    && t.target_ids == vec![20]
        )),
        "bot must throw ready scavenged item at safe dry enemy: {throw_orders:?}"
    );
}

#[test]
fn satchel_trap_places_on_approach_and_steps_away_and_skips_wet_or_friendly_or_easy() {
    let satchel_action = UnitSpecialAction::ReadyTargeted {
        min_range_wu: 0,
        range_wu: 2 * WORLD_UNITS_PER_CELL,
        blast_radius_wu: 2 * WORLD_UNITS_PER_CELL,
        projectile_speed: 128,
        media_extinguished: true,
        high_arc: false,
        attack_location_only: true,
        use_special_flag: true,
    };

    let mut wet_world = MockWorld::new(0);
    let dwarf = wet_world.add_unit(10, 1, 0, 0, (10, 10), 200);
    wet_world.add_unit(20, 0, 1, 1, (15, 10), 200);
    wet_world.satchels.insert(dwarf, satchel_action);
    wet_world.wet_all = true;

    let mut bot_wet = BotBrain::with_difficulty(201, 1, 0, BotDifficulty::Normal);
    let wet_orders = bot_wet.tick_view_at(&wet_world, &MockEncoder, 0);
    assert!(
        !wet_orders
            .iter()
            .any(|p| matches!(&p.payload, CommandPayload::AttackLocation(_))),
        "satchel trap must not be placed on wet ground: {wet_orders:?}"
    );

    let mut ff_world = MockWorld::new(0);
    let dwarf = ff_world.add_unit(10, 1, 0, 0, (10, 10), 200);
    ff_world.add_unit(11, 0, 0, 0, (11, 10), 200);
    ff_world.add_unit(20, 0, 1, 1, (15, 10), 200);
    ff_world.satchels.insert(dwarf, satchel_action);

    let mut bot_ff = BotBrain::with_difficulty(202, 1, 0, BotDifficulty::Normal);
    let ff_orders = bot_ff.tick_view_at(&ff_world, &MockEncoder, 0);
    assert!(
        !ff_orders
            .iter()
            .any(|p| matches!(&p.payload, CommandPayload::AttackLocation(_))),
        "satchel trap must not be placed with a friendly inside blast radius: {ff_orders:?}"
    );

    let mut easy_world = MockWorld::new(0);
    let dwarf = easy_world.add_unit(10, 1, 0, 0, (10, 10), 200);
    easy_world.add_unit(20, 0, 1, 1, (15, 10), 200);
    easy_world.satchels.insert(dwarf, satchel_action);
    let mut bot_easy = BotBrain::with_difficulty(203, 1, 0, BotDifficulty::Easy);
    let easy_orders = bot_easy.tick_view_at(&easy_world, &MockEncoder, 0);
    assert!(
        !easy_orders
            .iter()
            .any(|p| matches!(&p.payload, CommandPayload::AttackLocation(_))),
        "satchel trap placement is disabled on Easy difficulty: {easy_orders:?}"
    );

    let mut world = MockWorld::new(0);
    let dwarf = world.add_unit(10, 1, 0, 0, (10, 10), 200);
    world.add_unit(20, 0, 1, 1, (15, 10), 200);
    world.satchels.insert(dwarf, satchel_action);

    let mut bot = BotBrain::with_difficulty(204, 1, 0, BotDifficulty::Normal);
    let drop_orders = bot.tick_view_at(&world, &MockEncoder, 0);
    assert!(
        drop_orders.iter().any(|p| matches!(
            &p.payload,
            CommandPayload::AttackLocation(al) if al.flags == 1 && al.unit_ids == vec![10]
        )),
        "bot must place satchel trap with special AttackLocation when enemy approaches: {drop_orders:?}"
    );

    let mut retreat_orders = bot.tick_view_at(&world, &MockEncoder, 10);
    retreat_orders.extend(bot.tick_view_at(&world, &MockEncoder, 20));
    retreat_orders.extend(bot.tick_view_at(&world, &MockEncoder, 30));
    assert!(
        retreat_orders.iter().any(|p| matches!(
            &p.payload,
            CommandPayload::Movement(mv)
                if mv.unit_ids == vec![10]
                    && mv.waypoints.first().is_some_and(|w| w.x < 10 * WORLD_UNITS_PER_CELL)
        )),
        "unit inside its own satchel blast radius must step away on follow-up tick: {retreat_orders:?}"
    );

    let mut obj_world = MockWorld::new(0);
    obj_world.game_type = GAME_TYPE_KING_OF_THE_HILL;
    let dwarf = obj_world.add_unit(10, 1, 0, 0, (10, 10), 200);
    obj_world.add_unit(20, 0, 1, 1, (20, 10), 200);
    obj_world.flags.push(ObjectiveFlagView {
        position: (11 * WORLD_UNITS_PER_CELL, 10 * WORLD_UNITS_PER_CELL),
        holder_team: -1,
        original_team: -1,
        is_movable_ball: false,
        object_index: 1,
        object_identifier: 1,
        touched_mask: 0,
    });
    obj_world.satchels.insert(dwarf, satchel_action);
    let mut bot_obj = BotBrain::with_difficulty(205, 1, 0, BotDifficulty::Hard);
    let obj_orders = bot_obj.tick_view_at(&obj_world, &MockEncoder, 0);
    assert!(
        obj_orders.iter().any(|p| matches!(
            &p.payload,
            CommandPayload::AttackLocation(al) if al.flags == 1 && al.unit_ids == vec![10]
        )),
        "bot must place satchel trap near contested objective with enemies nearby: {obj_orders:?}"
    );
}

#[test]
fn combat_specials_fire_targeted_and_untargeted_with_value_and_ff_gates_and_cooldowns() {
    let targeted = UnitSpecialAction::ReadyTargeted {
        min_range_wu: 0,
        range_wu: 12 * WORLD_UNITS_PER_CELL,
        blast_radius_wu: 2 * WORLD_UNITS_PER_CELL,
        projectile_speed: 320,
        media_extinguished: false,
        high_arc: false,
        attack_location_only: false,
        use_special_flag: true,
    };

    let mut weak_world = MockWorld::new(0);
    let mage = weak_world.add_unit(10, 2, 0, 0, (10, 10), 200);
    weak_world.add_unit(20, 0, 1, 1, (16, 10), 40);
    weak_world.combat_specials.insert(mage, targeted);

    let mut bot_weak = BotBrain::with_difficulty(301, 1, 0, BotDifficulty::Normal);
    let weak_orders = bot_weak.tick_view_at(&weak_world, &MockEncoder, 0);
    assert!(
        !weak_orders.iter().any(|p| matches!(
            &p.payload,
            CommandPayload::Target(t) if t.flags == TARGET_FLAG_SPECIAL
        )),
        "targeted combat special must not be wasted on a single dying low-value unit: {weak_orders:?}"
    );

    let mut cluster_world = MockWorld::new(0);
    let mage = cluster_world.add_unit(10, 2, 0, 0, (10, 10), 200);
    cluster_world.add_unit(20, 0, 1, 1, (16, 10), 200);
    cluster_world.add_unit(21, 0, 1, 1, (17, 10), 200);
    cluster_world.combat_specials.insert(mage, targeted);

    let mut bot_cluster = BotBrain::with_difficulty(302, 1, 0, BotDifficulty::Hard);
    let cluster_orders = bot_cluster.tick_view_at(&cluster_world, &MockEncoder, 0);
    assert!(
        cluster_orders.iter().any(|p| matches!(
            &p.payload,
            CommandPayload::Target(t)
                if t.flags == TARGET_FLAG_SPECIAL && t.unit_ids == vec![10]
        )),
        "targeted combat special must fire at enemy cluster: {cluster_orders:?}"
    );

    let cooldown_orders = bot_cluster.tick_view_at(&cluster_world, &MockEncoder, 10);
    assert!(
        !cooldown_orders.iter().any(|p| matches!(
            &p.payload,
            CommandPayload::Target(t) if t.flags == TARGET_FLAG_SPECIAL
        )),
        "combat special must respect per-unit cooldown: {cooldown_orders:?}"
    );

    let untargeted = UnitSpecialAction::ReadyUntargeted {
        effect_radius_wu: 4 * WORLD_UNITS_PER_CELL,
        friendly_fire_hazard: true,
    };

    let mut ff_untargeted = MockWorld::new(0);
    let hero = ff_untargeted.add_unit(10, 0, 0, 0, (10, 10), 200);
    ff_untargeted.add_unit(11, 2, 0, 0, (11, 10), 200);
    ff_untargeted.add_unit(20, 0, 1, 1, (12, 10), 200);
    ff_untargeted.add_unit(21, 0, 1, 1, (12, 11), 200);
    ff_untargeted.combat_specials.insert(hero, untargeted);

    let mut bot_ff = BotBrain::with_difficulty(303, 1, 0, BotDifficulty::Hard);
    let ff_orders = bot_ff.tick_view_at(&ff_untargeted, &MockEncoder, 0);
    assert!(
        !ff_orders.iter().any(|p| matches!(
            &p.payload,
            CommandPayload::General(g) if g.action == GENERAL_SPECIAL
        )),
        "untargeted combat special with FF hazard must skip when high-value ally is in radius: {ff_orders:?}"
    );

    let mut safe_untargeted = MockWorld::new(0);
    let hero = safe_untargeted.add_unit(10, 0, 0, 0, (10, 10), 200);
    safe_untargeted.add_unit(20, 0, 1, 1, (12, 10), 200);
    safe_untargeted.add_unit(21, 0, 1, 1, (12, 11), 200);
    safe_untargeted.combat_specials.insert(hero, untargeted);

    let mut bot_safe = BotBrain::with_difficulty(304, 1, 0, BotDifficulty::Hard);
    let safe_orders = bot_safe.tick_view_at(&safe_untargeted, &MockEncoder, 0);
    assert!(
        safe_orders.iter().any(|p| matches!(
            &p.payload,
            CommandPayload::General(g) if g.action == GENERAL_SPECIAL && g.unit_ids == vec![10]
        )),
        "untargeted combat special must fire GENERAL_SPECIAL when enemies are in radius and FF is safe: {safe_orders:?}"
    );
}

fn make_myth2_damage_proj(
    tag: FourCC,
    dmg: i16,
    radius: i16,
    flags: u32,
    artifact_tag: Option<FourCC>,
) -> ProjectileDefinition {
    let mut raw = vec![0u8; PROJECTILE_DEFINITION_SIZE];
    raw[0..4].copy_from_slice(&flags.to_be_bytes());
    raw[0x04..0x08].copy_from_slice(b"coll");
    raw[0x10..0x18].fill(0xff);
    raw[0x1c..0x20].copy_from_slice(b"obje");
    raw[0x20..0x22].copy_from_slice(&256i16.to_be_bytes());
    raw[0x34..0x44].fill(0xff);
    raw[0x5c..0x64].fill(0xff);
    raw[0x68..0x6a].copy_from_slice(&1i16.to_be_bytes());
    let dmg_flags: u16 = if radius > 0 { DAMAGE_FLAG_AREA } else { 0 };
    raw[0x6a..0x6c].copy_from_slice(&dmg_flags.to_be_bytes());
    raw[0x6c..0x6e].copy_from_slice(&dmg.to_be_bytes());
    raw[0x70..0x72].copy_from_slice(&radius.to_be_bytes());
    raw[0x76..0x78].copy_from_slice(&0x0100i16.to_be_bytes());
    if let Some(arti) = artifact_tag {
        raw[0x78..0x7c].copy_from_slice(&arti.0);
    } else {
        raw[0x78..0x7c].fill(0xff);
    }
    raw[0x7c..0x84].fill(0xff);
    ProjectileDefinition::from_bytes(tag, &raw).expect("valid synthetic proj")
}

fn make_myth2_artifact_raw(atk_flags: u16, proj_tag: FourCC, max_range: i16) -> Vec<u8> {
    let mut raw = vec![0u8; 0xa0];
    raw[0..4].copy_from_slice(&1u32.to_be_bytes());
    raw[0x0a..0x0c].copy_from_slice(&1i16.to_be_bytes());
    raw[0x54..0x56].copy_from_slice(&atk_flags.to_be_bytes());
    raw[0x58..0x5c].copy_from_slice(&proj_tag.0);
    raw[0x5e..0x60].copy_from_slice(&max_range.to_be_bytes());
    raw
}

fn make_myth2_monster_def(
    tag: FourCC,
    atk_flags: u16,
    proj_tag: FourCC,
    max_range: i16,
    mana: i16,
) -> MonsterDefinition {
    let mut mons = vec![0u8; 0x224];
    mons[0x00..0x04].copy_from_slice(&0x0020_0000u32.to_be_bytes());
    mons[0x82..0x84].copy_from_slice(&1i16.to_be_bytes());
    mons[0x84..0x88].copy_from_slice(b"obje");
    mons[0x88..0x8a].copy_from_slice(&1i16.to_be_bytes());
    for off in [
        0x3c, 0x18c, 0x194, 0x1a0, 0x1a4, 0x1ac, 0x1e4, 0x1e8, 0x1ec, 0x204, 0x208, 0x20c, 0x210,
        0x220,
    ] {
        mons[off..off + 4].fill(0xff);
    }
    let o = 0x8c;
    mons[o..o + 2].copy_from_slice(&atk_flags.to_be_bytes());
    mons[o + 4..o + 8].copy_from_slice(&proj_tag.0);
    mons[o + 0x0a..o + 0x0c].copy_from_slice(&max_range.to_be_bytes());
    mons[o + 0x2e..o + 0x30].copy_from_slice(&256i16.to_be_bytes());
    mons[o + 0x3a..o + 0x3c].copy_from_slice(&mana.to_be_bytes());
    let mut def = MonsterDefinition::from_bytes(tag, &mons).expect("valid synthetic mons");
    def.object_vitality = 200;
    def.object_modifiers = [0x100; 9];
    def
}

#[test]
fn myth2_world_view_resolves_scavenged_satchel_and_combat_specials_from_tags() {
    let mut world = EngineWorld::default();

    let proj_pus = FourCC(*b"ppus");
    let arti_pus = FourCC(*b"apus");
    let proj_satchel = FourCC(*b"psat");
    let proj_fireball = FourCC(*b"pfbl");
    let proj_nova = FourCC(*b"pnov");

    world.catalog.insert_projectile(
        proj_pus,
        make_myth2_damage_proj(proj_pus, 80, 1024, 0x0001_0000, Some(arti_pus)),
    );
    world.catalog.insert_projectile(
        proj_satchel,
        make_myth2_damage_proj(proj_satchel, 150, 1536, 0x0001_0000, None),
    );
    world.catalog.insert_projectile(
        proj_fireball,
        make_myth2_damage_proj(proj_fireball, 120, 1024, 0, None),
    );
    world.catalog.insert_projectile(
        proj_nova,
        make_myth2_damage_proj(proj_nova, 90, 2048, 0, None),
    );
    world.catalog.artifacts.push((
        arti_pus,
        make_myth2_artifact_raw(0x0080, proj_pus, 6 * WORLD_UNITS_PER_CELL as i16),
    ));

    world.monster_definitions.push(make_myth2_monster_def(
        FourCC(*b"dwrf"),
        0x0090,
        proj_satchel,
        2 * WORLD_UNITS_PER_CELL as i16,
        0,
    ));
    world.monster_definitions.push(make_myth2_monster_def(
        FourCC(*b"wrlk"),
        0x0080,
        proj_fireball,
        10 * WORLD_UNITS_PER_CELL as i16,
        50,
    ));
    world.monster_definitions.push(make_myth2_monster_def(
        FourCC(*b"hero"),
        0x00c0,
        proj_nova,
        4 * WORLD_UNITS_PER_CELL as i16,
        0,
    ));

    let make_mon = |idx: usize, def_idx: usize, id: i16| -> EngineMonster {
        let mut obj = EngineObject::new(i32::from(id), FourCC(*b"coll"));
        obj.vitality = 200;
        obj.max_vitality = 200;
        EngineMonster {
            index: idx,
            identifier: id,
            first_draw: 0,
            definition: def_idx,
            object: obj,
            mode: 6,
            anim_state: 0,
            speed: 12,
            position: (0, 0),
            flags: 0x9002,
            flags_8: 0,
            neighbours: 0,
            impassable: 0,
            ambient: None,
            unmodelled: None,
            mirrored: false,
            team: 0,
            owner: 0,
            facing: 0,
            formation: MonsterFormation::default(),
            cell_link: idx as u64 + 1,
            flying_height: 0,
        }
    };

    world.monsters.push(make_mon(0, 0, 10));
    world.monsters.push(make_mon(1, 1, 11));
    world.monsters.push(make_mon(2, 2, 12));

    let mut pus_obj = EngineObject::new(50, FourCC(*b"coll"));
    pus_obj.identifier = 50;
    pus_obj.charges = 2;
    world.projectiles.push(EngineProjectile {
        marker: 0,
        identifier: 50,
        definition: proj_pus,
        first_draw: 0,
        object: pus_obj,
        position: (0, 0),
        charge_time: 0,
        facing: 0,
        elevation: 0,
        cell_link: 0,
    });

    let mut c0 = MonsterCombat {
        ammunition: 3,
        carried: -1,
        ..Default::default()
    };
    c0.inventory.len = 1;
    c0.inventory.slots[0] = 50;
    let c1 = MonsterCombat {
        mana: 60,
        ..Default::default()
    };
    let c2 = MonsterCombat::default();
    world.combat = vec![c0, c1, c2];

    let view = Myth2EngineWorldView::new(&world);
    assert!(matches!(
        view.satchel_trap_action(0),
        Some(UnitSpecialAction::ReadyTargeted {
            attack_location_only: true,
            use_special_flag: true,
            media_extinguished: true,
            ..
        })
    ));
    assert!(matches!(
        view.scavenged_item_action(0),
        Some(UnitSpecialAction::EquipInventorySlot {
            slot: 0,
            media_extinguished: true,
            untargeted: false,
            ..
        })
    ));
    assert!(matches!(
        view.combat_special_action(1),
        Some(UnitSpecialAction::ReadyTargeted {
            use_special_flag: true,
            ..
        })
    ));
    assert!(matches!(
        view.combat_special_action(2),
        Some(UnitSpecialAction::ReadyUntargeted {
            friendly_fire_hazard: true,
            ..
        })
    ));

    world.combat[0].carried = 50;
    world.combat[0].ammunition = 0;
    world.combat[1].mana = 10;
    let view2 = Myth2EngineWorldView::new(&world);
    assert!(view2.satchel_trap_action(0).is_none());
    assert!(matches!(
        view2.scavenged_item_action(0),
        Some(UnitSpecialAction::ReadyTargeted {
            use_special_flag: true,
            media_extinguished: true,
            ..
        })
    ));
    assert!(view2.combat_special_action(1).is_none());
}
