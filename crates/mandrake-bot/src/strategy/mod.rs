use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_sim::Simulation;

use crate::myth2::Myth2WorldView;
use crate::params::BotParams;
#[cfg(test)]
use crate::plan::{BODY_COUNT_STALEMATE_TICKS, KOTH_STALEMATE_TICKS};
use crate::plan::{GameDoctrine, GamePhase, GamePlan};
use crate::policy::{
    MacroAction, TacticalPolicyNet, extract_policy_features_view, has_active_objective_flag_view,
};
use crate::rng::BotRng;
use crate::roles::RoleCache;
#[cfg(test)]
use crate::roles::UnitRole;
use crate::terrain::{InfluenceGrid, TerrainGrid};
use crate::world::BotWorldView;

pub use mandrake_common::game_types::{
    GAME_TYPE_ASSASSIN, GAME_TYPE_BALLS_ON_PARADE, GAME_TYPE_BODY_COUNT,
    GAME_TYPE_CAPTURE_THE_FLAG, GAME_TYPE_CAPTURES, GAME_TYPE_FLAG_RALLY, GAME_TYPE_HUNTING,
    GAME_TYPE_KING_OF_THE_HILL, GAME_TYPE_LAST_MAN_ON_THE_HILL, GAME_TYPE_SCAVENGER_HUNT,
    GAME_TYPE_STAMPEDE, GAME_TYPE_STEAL_THE_BACON, GAME_TYPE_TERRITORIES,
};

pub mod allocator;
mod formation_spacing;
pub mod lookahead;
mod posture_bridge;
mod snapshot;
mod squad_orders;
pub mod tasks;
#[cfg(test)]
mod tests;

pub use allocator::{
    AllocationCtx, AssignedSquadTask, DEFAULT_TASK_INERTIA_BONUS, TacticalAllocation,
    allocate_squad_tasks_view, build_allocator_squads_view, marginal_objective_utility,
    role_task_affinity,
};
pub(crate) use formation_spacing::{
    DetonatorPocketQuery, best_detonator_strike_pocket, detonator_segment_clear_of_friendlies,
};
pub use lookahead::{
    LOOKAHEAD_HORIZON_TICKS, LookaheadCtx, LookaheadOutcome, evaluate_squad_task_lookahead_view,
};
pub use posture_bridge::derive_posture_from_allocation;
pub use snapshot::{
    ENEMY_MEMORY_AOE_CAUTION_TICKS, ENEMY_MEMORY_EXPIRE_TICKS, ENEMY_MEMORY_MAX_ENTRIES,
    ENEMY_MEMORY_PRIOR_CLEAR_WU, ENEMY_MEMORY_SCOUT_CLEAR_WU, EnemyMemory, RememberedEnemy,
    WorldSnapshot, build_world_snapshot, build_world_snapshot_view, estimate_engagement_trade,
};
pub use squad_orders::{
    Myth2SquadOrderCtx, SquadOrderCtx, issue_squad_tactical_orders,
    issue_squad_tactical_orders_view,
};
pub use tasks::{
    CLUSTER_AXIS_DIRECT, CLUSTER_AXIS_FLANK, CLUSTER_AXIS_SCOUT, CLUSTER_AXIS_VIP, SquadGroup,
    SquadGroupBuildCtx, SquadSlot, SquadTask, SquadTaskKind, TaskEmitCtx, TaskKey,
    build_squad_group_from_units_view, build_squad_groups_view, compute_clock_urgency_pct,
    emit_candidate_tasks_view,
};

pub const KOTH_CAPTURE_RADIUS: i32 = 0x0800;
pub const LMOTH_CAPTURE_RADIUS: i32 = 0x0a00;
pub const STAMPEDE_CAPTURE_RADIUS: i32 = 0x0800;
pub const LMOTH_ENDGAME_TICKS: i32 = 2_250;
pub(super) const LMOTH_OPENING_STAGE_TICKS: u32 = 1_200;
pub(super) const LMOTH_HILL_WATCH_EXIT_HYSTERESIS_WU: i32 = 4 * WORLD_UNITS_PER_CELL;
pub const MOVE_HYSTERESIS_WU: i32 = 2 * WORLD_UNITS_PER_CELL;

pub(super) const CLUSTER_MERGE_RADIUS_WU: i32 = 8 * WORLD_UNITS_PER_CELL;
pub(super) const MAX_ADVANCE_STEP_WU: i32 = 16 * WORLD_UNITS_PER_CELL;
pub(super) const FLANK_THREAT_WEIGHT: i32 = 16;
pub(super) const CARRIER_THREAT_WEIGHT: i32 = 20;
pub(super) const DETONATOR_THREAT_WEIGHT: i32 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameModeKind {
    BodyCount,
    StealTheBacon,
    KingOfTheHill,
    LastManOnTheHill,
    Territories,
    Captures,
    ScavengerHunt,
    FlagRally,
    CaptureTheFlag,
    BallsOnParade,
    Stampede,
    Assassin,
    Hunting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrategicPosture {
    Advance {
        target_pos: (i32, i32),
    },
    FlankAttack {
        center_goal: (i32, i32),
        flank_goal: (i32, i32),
        scout_goal: Option<(i32, i32)>,
        threat_pos: (i32, i32),
    },
    PokeAndScreen {
        perch_pos: (i32, i32),
        screen_pos: (i32, i32),
        threat_pos: (i32, i32),
    },
    HoldHighGround {
        anchor_pos: (i32, i32),
        threat_pos: (i32, i32),
    },
    ControlHill {
        hill_pos: (i32, i32),
        capture_radius: i32,
        threat_pos: (i32, i32),
    },
    StageOutsideHill {
        hill_pos: (i32, i32),
        stage_pos: (i32, i32),
        capture_radius: i32,
    },
    CommitHill {
        hill_pos: (i32, i32),
        capture_radius: i32,
        threat_pos: (i32, i32),
    },
    ControlTerritories {
        primary_flag: (i32, i32),
        secondary_flag: Option<(i32, i32)>,
        capture_radius: i32,
        defending_majority: bool,
        threat_pos: (i32, i32),
    },
    RallyFlags {
        primary_flag: (i32, i32),
        secondary_flag: Option<(i32, i32)>,
        screen_pos: (i32, i32),
        threat_pos: (i32, i32),
    },
    EscortStampede {
        goal_flag: (i32, i32),
        escort_pos: (i32, i32),
        capture_radius: i32,
        threat_pos: (i32, i32),
    },
    HuntPrey {
        prey_pos: (i32, i32),
        threat_pos: (i32, i32),
    },
    StealTheBacon {
        ball_pos: (i32, i32),
        ball_object: Option<(i16, i16)>,
        holder_team: i16,
        we_hold: bool,
        escort_pos: (i32, i32),
        keep_away_pos: (i32, i32),
        endgame: bool,
        threat_pos: (i32, i32),
    },
    CaptureBalls {
        goal_center: (i32, i32),
        pickup_ball_pos: Option<(i32, i32)>,
        pickup_ball_object: Option<(i16, i16)>,
        carried_ball_pos: Option<(i32, i32)>,
        defend_pos: (i32, i32),
        threat_pos: (i32, i32),
    },
    AssassinHunt {
        enemy_vip_pos: (i32, i32),
        vip_safe_pos: (i32, i32),
        threat_pos: (i32, i32),
    },
    CaptureTheFlag {
        home_flag: Option<(i32, i32)>,
        attack_flag: Option<(i32, i32)>,
        home_under_threat: bool,
        defense_pos: (i32, i32),
        threat_pos: (i32, i32),
    },
    BallsOnParade {
        home_center: (i32, i32),
        home_recovery_pos: Option<(i32, i32)>,
        home_recovery_object: Option<(i16, i16)>,
        carried_home_ball_pos: Option<(i32, i32)>,
        raid_ball_pos: Option<(i32, i32)>,
        raid_ball_object: Option<(i16, i16)>,
        carried_enemy_ball_pos: Option<(i32, i32)>,
        carry_away_pos: (i32, i32),
        home_under_threat: bool,
        defense_pos: (i32, i32),
        threat_pos: (i32, i32),
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngagementTrade {
    pub army_delta: i32,
    pub ranged_delta: i32,
    pub uphill_penalty: i32,
    pub wet_penalty: i32,
    pub choke_penalty: i32,
    pub net_score: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnemyCluster {
    pub team: i16,
    pub center: (i32, i32),
    pub combat_value: i32,
    pub members: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrategicPlan {
    pub mode: GameModeKind,
    pub posture: StrategicPosture,
    pub allocation: Option<TacticalAllocation>,
    pub our_value: i32,
    pub total_enemy_value: i32,
    pub active_enemy_teams: usize,
    pub learned_macro: Option<MacroAction>,
    pub recommended_formation: Option<i16>,
    pub doctrine: Option<GameDoctrine>,
    pub phase: Option<GamePhase>,
    pub updated_tick: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SquadOrderMemory {
    pub last_task_key: Option<TaskKey>,
    pub task_entered_tick: u32,
    pub last_goal: Option<(i32, i32)>,
    pub last_facing: u16,
    pub last_formation: Option<i16>,
    pub last_tick: u32,
    pub unit_count: usize,
    pub progress_anchor: Option<(i32, i32)>,
    pub progress_tick: u32,
    pub stuck_count: u8,
}

#[derive(Debug, Clone, Default)]
pub struct SquadMemoryState {
    pub vanguard: SquadOrderMemory,
    pub vanguard_flank: SquadOrderMemory,
    pub vanguard_scout: SquadOrderMemory,
    pub vanguard_regroup: SquadOrderMemory,
    pub ranged: SquadOrderMemory,
    pub ranged_attack: SquadOrderMemory,
    pub artillery: SquadOrderMemory,
    pub artillery_attack: SquadOrderMemory,
    pub healer: SquadOrderMemory,
    pub detonator: SquadOrderMemory,
    pub vip: SquadOrderMemory,
}

impl SquadMemoryState {
    pub fn slot(&self, slot: SquadSlot) -> &SquadOrderMemory {
        match slot {
            SquadSlot::VanguardCenter => &self.vanguard,
            SquadSlot::VanguardFlank => &self.vanguard_flank,
            SquadSlot::VanguardScout => &self.vanguard_scout,
            SquadSlot::RangedMain => &self.ranged,
            SquadSlot::RangedSecondary => &self.ranged_attack,
            SquadSlot::ArtilleryMain => &self.artillery,
            SquadSlot::ArtillerySecondary => &self.artillery_attack,
            SquadSlot::HealerSupport => &self.healer,
            SquadSlot::DetonatorStrike => &self.detonator,
            SquadSlot::VipSelf => &self.vip,
        }
    }

    pub fn slot_mut(&mut self, slot: SquadSlot) -> &mut SquadOrderMemory {
        match slot {
            SquadSlot::VanguardCenter => &mut self.vanguard,
            SquadSlot::VanguardFlank => &mut self.vanguard_flank,
            SquadSlot::VanguardScout => &mut self.vanguard_scout,
            SquadSlot::RangedMain => &mut self.ranged,
            SquadSlot::RangedSecondary => &mut self.ranged_attack,
            SquadSlot::ArtilleryMain => &mut self.artillery,
            SquadSlot::ArtillerySecondary => &mut self.artillery_attack,
            SquadSlot::HealerSupport => &mut self.healer,
            SquadSlot::DetonatorStrike => &mut self.detonator,
            SquadSlot::VipSelf => &mut self.vip,
        }
    }

    pub fn record_allocation(&mut self, allocation: &TacticalAllocation, tick: u32) {
        for assigned in &allocation.assignments {
            let mem = self.slot_mut(assigned.slot);
            if mem.last_task_key != Some(assigned.task.key) {
                mem.last_task_key = Some(assigned.task.key);
                mem.task_entered_tick = tick;
            }
        }
    }
}

pub struct StrategyEvalCtx<'a, W: BotWorldView + ?Sized> {
    pub world: &'a W,
    pub tick: u32,
    pub bot_team: i16,
    pub params: &'a BotParams,
    pub snapshot: &'a WorldSnapshot,
    pub terrain: &'a TerrainGrid,
    pub influence: &'a InfluenceGrid,
    pub roles: &'a mut RoleCache,
    pub policy: &'a TacticalPolicyNet,
    pub game_plan: Option<&'a GamePlan>,
    pub squad_memory: Option<&'a SquadMemoryState>,
    pub rng: &'a mut BotRng,
}

pub struct Myth2StrategyEvalCtx<'a> {
    pub sim: &'a Simulation,
    pub tick: u32,
    pub bot_team: i16,
    pub params: &'a BotParams,
    pub snapshot: &'a WorldSnapshot,
    pub terrain: &'a TerrainGrid,
    pub influence: &'a InfluenceGrid,
    pub rng: &'a mut BotRng,
}

pub fn evaluate_strategic_plan(ctx: &mut Myth2StrategyEvalCtx<'_>) -> StrategicPlan {
    let mut roles = RoleCache::default();
    evaluate_strategic_plan_with_policy(ctx, &mut roles, &TacticalPolicyNet::TRAINED_V3)
}

pub fn evaluate_strategic_plan_with_policy(
    ctx: &mut Myth2StrategyEvalCtx<'_>,
    roles: &mut RoleCache,
    policy: &TacticalPolicyNet,
) -> StrategicPlan {
    let view = Myth2WorldView::new(ctx.sim);
    let mut view_ctx = StrategyEvalCtx {
        world: &view,
        tick: ctx.tick,
        bot_team: ctx.bot_team,
        params: ctx.params,
        snapshot: ctx.snapshot,
        terrain: ctx.terrain,
        influence: ctx.influence,
        roles,
        policy,
        game_plan: None,
        squad_memory: None,
        rng: ctx.rng,
    };
    evaluate_strategic_plan_view(&mut view_ctx)
}

pub fn evaluate_strategic_plan_view<W: BotWorldView + ?Sized>(
    ctx: &mut StrategyEvalCtx<'_, W>,
) -> StrategicPlan {
    evaluate_strategic_plan_view_with_plan(ctx)
}

pub fn evaluate_strategic_plan_view_with_plan<W: BotWorldView + ?Sized>(
    ctx: &mut StrategyEvalCtx<'_, W>,
) -> StrategicPlan {
    let raw_game_type = ctx.world.game_type();
    let mode = match raw_game_type {
        GAME_TYPE_STEAL_THE_BACON => GameModeKind::StealTheBacon,
        GAME_TYPE_KING_OF_THE_HILL => GameModeKind::KingOfTheHill,
        GAME_TYPE_LAST_MAN_ON_THE_HILL => GameModeKind::LastManOnTheHill,
        GAME_TYPE_TERRITORIES => GameModeKind::Territories,
        GAME_TYPE_CAPTURES => GameModeKind::Captures,
        GAME_TYPE_SCAVENGER_HUNT => GameModeKind::ScavengerHunt,
        GAME_TYPE_FLAG_RALLY => GameModeKind::FlagRally,
        GAME_TYPE_CAPTURE_THE_FLAG => GameModeKind::CaptureTheFlag,
        GAME_TYPE_BALLS_ON_PARADE => GameModeKind::BallsOnParade,
        GAME_TYPE_STAMPEDE => GameModeKind::Stampede,
        GAME_TYPE_ASSASSIN => GameModeKind::Assassin,
        GAME_TYPE_HUNTING => GameModeKind::Hunting,
        _ => GameModeKind::BodyCount,
    };

    let policy_eval = if ctx.params.use_learned_policy && ctx.params.policy_weight_pct > 0 {
        let feats = extract_policy_features_view(
            ctx.world,
            ctx.bot_team,
            ctx.snapshot,
            ctx.terrain,
            ctx.influence,
            ctx.roles,
        );
        let has_obj =
            !matches!(
                mode,
                GameModeKind::BodyCount | GameModeKind::Hunting | GameModeKind::Assassin
            ) && has_active_objective_flag_view(ctx.world, ctx.bot_team, ctx.snapshot.army_center);
        Some(ctx.policy.evaluate(&feats, has_obj))
    } else {
        None
    };

    let total_enemy_value: i32 = ctx.snapshot.enemy_by_team.values().copied().sum();
    let active_enemy_teams = ctx.snapshot.enemy_by_team.len();

    let candidates = emit_candidate_tasks_view(&TaskEmitCtx {
        world: ctx.world,
        tick: ctx.tick,
        bot_team: ctx.bot_team,
        params: ctx.params,
        snapshot: ctx.snapshot,
        terrain: ctx.terrain,
        influence: ctx.influence,
        game_plan: ctx.game_plan,
    });

    let mut alloc_ctx = AllocationCtx {
        world: ctx.world,
        tick: ctx.tick,
        bot_team: ctx.bot_team,
        params: ctx.params,
        snapshot: ctx.snapshot,
        terrain: ctx.terrain,
        influence: ctx.influence,
        roles: ctx.roles,
        policy: Some(ctx.policy),
        policy_eval: policy_eval.as_ref(),
        game_plan: ctx.game_plan,
        squad_memory: ctx.squad_memory,
    };
    let squads = build_allocator_squads_view(&mut alloc_ctx, &candidates);
    let allocation = allocate_squad_tasks_view(&mut alloc_ctx, &squads, &candidates);
    let posture = derive_posture_from_allocation(&alloc_ctx, mode, &allocation);

    StrategicPlan {
        mode,
        posture,
        allocation: Some(allocation),
        our_value: ctx.snapshot.our_value,
        total_enemy_value,
        active_enemy_teams,
        learned_macro: policy_eval.map(|e| e.best_macro),
        recommended_formation: policy_eval.map(|e| e.best_formation.to_formation_id()),
        doctrine: ctx.game_plan.map(|gp| gp.doctrine),
        phase: ctx.game_plan.map(|gp| gp.phase),
        updated_tick: ctx.tick,
    }
}
