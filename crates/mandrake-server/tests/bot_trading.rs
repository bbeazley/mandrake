use mandrake_net::game_kind::GameKind;
use mandrake_rec::{CommandPacket, CommandPayload, CommandType};
use mandrake_server::bot::{
    BotCommandEncoder, BotDifficulty, BotMatchRoster, BotPlayerInfo, BotWorldView,
    CellTerrainSample, GAME_TYPE_BODY_COUNT, ObjectiveFlagView, ProjectileFlightView, UnitProfile,
    UnitRole, UnitTradeRowView, UnitTradingView, UnitView, encode_unit_adjustment,
    is_valid_dedicated_myth2_command,
};

struct PreGameTradingWorld {
    tick: u32,
    trade_view: UnitTradingView,
    profiles: Vec<UnitProfile>,
}

impl BotWorldView for PreGameTradingWorld {
    fn current_tick(&self) -> u32 {
        self.tick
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
        600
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
                team: 0,
            }),
            _ => None,
        }
    }

    fn team_teammates(&self, bot_player_index: i16, bot_team: i16) -> Vec<i16> {
        if bot_team == 0 {
            [0i16, 1]
                .into_iter()
                .filter(|&p| p != bot_player_index)
                .collect()
        } else {
            Vec::new()
        }
    }

    fn is_team_captain(&self, bot_player_index: i16, bot_team: i16) -> bool {
        bot_team == 0 && bot_player_index == 0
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

    fn unit_trading_view(&self, bot_team: i16) -> Option<UnitTradingView> {
        (bot_team == 0).then(|| self.trade_view.clone())
    }
}

struct Myth2TestEncoder;

impl BotCommandEncoder for Myth2TestEncoder {
    fn encode_movement(
        &self,
        _bot_net_id: u8,
        _unit_ids: &[u16],
        _waypoints: &[(i32, i32)],
        _formation: Option<i16>,
        _facing: Option<u16>,
    ) -> Option<CommandPacket> {
        None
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

    fn encode_unit_adjustment(&self, bot_net_id: u8, counts: &[i16]) -> Option<CommandPacket> {
        encode_unit_adjustment(bot_net_id, counts)
    }
}

fn make_profile(role: UnitRole, weight: i32) -> UnitProfile {
    UnitProfile {
        role,
        min_range: 0,
        max_range: 512,
        blast_radius: 0,
        projectile_speed: 256,
        unit_weight: weight,
        base_speed: 12,
        attack_recovery_ticks: 15,
        duds_in_water: false,
        self_detonation_untargeted: false,
        heal_untargeted: false,
        is_undead: false,
        can_throw_carried: false,
        primary_damage_mod_mask: 0,
    }
}

fn sample_world() -> PreGameTradingWorld {
    PreGameTradingWorld {
        tick: 1,
        profiles: vec![
            make_profile(UnitRole::MeleeVanguard, 200),
            make_profile(UnitRole::ExplosiveArtillery, 500),
            make_profile(UnitRole::HealerSupport, 380),
        ],
        trade_view: UnitTradingView {
            available_points: 0,
            already_applied: false,
            rows: vec![
                UnitTradeRowView {
                    monster_def_index: 0,
                    cost: 2,
                    initial_count: 10,
                    min_count: 2,
                    max_count: 12,
                    tradable: true,
                },
                UnitTradeRowView {
                    monster_def_index: 1,
                    cost: 6,
                    initial_count: 0,
                    min_count: 0,
                    max_count: 3,
                    tradable: true,
                },
                UnitTradeRowView {
                    monster_def_index: 2,
                    cost: 4,
                    initial_count: 0,
                    min_count: 0,
                    max_count: 2,
                    tradable: true,
                },
            ],
        },
    }
}

#[test]
fn teamed_bots_only_captain_submits_pre_game_unit_trade_once() {
    let mut world = sample_world();
    let mut roster =
        BotMatchRoster::with_game_difficulty(99, &[1, 2], GameKind::Myth2, BotDifficulty::Hard);
    let cmds = roster.tick_view(&world, &Myth2TestEncoder);
    assert_eq!(cmds.len(), 1, "only the team captain should emit a trade");
    assert_eq!(cmds[0].bot_net_id, 1);
    assert_eq!(cmds[0].kind(), CommandType::UnitAdjustment.to_u8());
    assert!(is_valid_dedicated_myth2_command(
        cmds[0].kind(),
        cmds[0].wire_payload(),
        2
    ));

    let raw = cmds[0].wire_payload();
    assert_eq!(raw.len(), 4 + 3 * 2);
    assert_eq!(i16::from_be_bytes([raw[0], raw[1]]), 0);
    assert_eq!(i16::from_be_bytes([raw[2], raw[3]]), 3);
    let counts: Vec<i16> = (0..3)
        .map(|i| i16::from_be_bytes([raw[4 + 2 * i], raw[5 + 2 * i]]))
        .collect();
    assert!(counts[0] < 10, "captain should trade some melee");
    assert!(counts[1] >= 1, "captain should buy artillery");
    assert!(counts[2] >= 1, "captain should buy healer");
    assert!(matches!(
        cmds[0].packet.payload,
        CommandPayload::UnitAdjustment(_)
    ));

    world.tick = 2;
    let second = roster.tick_view(&world, &Myth2TestEncoder);
    assert!(
        second.is_empty(),
        "captain must not re-submit unit adjustment on later pre-game ticks"
    );
}

#[test]
fn easy_bot_skips_pre_game_unit_trading() {
    let world = sample_world();
    let mut roster =
        BotMatchRoster::with_game_difficulty(99, &[1], GameKind::Myth2, BotDifficulty::Easy);
    let cmds = roster.tick_view(&world, &Myth2TestEncoder);
    assert!(
        cmds.is_empty(),
        "easy difficulty bot should keep default army without trading"
    );
}
