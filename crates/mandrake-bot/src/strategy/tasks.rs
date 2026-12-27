use std::collections::BTreeMap;

use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_sim::engine_move::distance2d;

use super::body_count::compute_screen_position;
use super::formation_spacing::{
    melee_under_ranged_threat, offset_relative_to_axis, safe_ranged_standoff_wu,
};
use super::snapshot::{
    WorldSnapshot, is_healthy_unengaged_human_cluster, is_sandwiched_in_ffa,
    nearest_enemy_position, rivals_actively_brawling,
};
use super::{
    EnemyCluster, GAME_TYPE_ASSASSIN, GAME_TYPE_BALLS_ON_PARADE, GAME_TYPE_BODY_COUNT,
    GAME_TYPE_CAPTURE_THE_FLAG, GAME_TYPE_CAPTURES, GAME_TYPE_FLAG_RALLY, GAME_TYPE_HUNTING,
    GAME_TYPE_KING_OF_THE_HILL, GAME_TYPE_LAST_MAN_ON_THE_HILL, GAME_TYPE_SCAVENGER_HUNT,
    GAME_TYPE_STAMPEDE, GAME_TYPE_STEAL_THE_BACON, GAME_TYPE_TERRITORIES, KOTH_CAPTURE_RADIUS,
    LMOTH_CAPTURE_RADIUS, LMOTH_ENDGAME_TICKS, MAX_ADVANCE_STEP_WU, STAMPEDE_CAPTURE_RADIUS,
};
use crate::params::BotParams;
use crate::plan::{
    BODY_COUNT_STALEMATE_TICKS, FFA_CLASH_PAIR_DIST_WU, FFA_CLASH_VALUE_LOSS_MIN, GameDoctrine,
    GamePhase, GamePlan, KOTH_APPROACH_RADIUS_WU, KOTH_STALEMATE_TICKS,
};
use crate::policy::is_lmoth_endgame_override_view;
use crate::roles::{MELEE_RANGE_THRESHOLD_WU, RoleCache, UnitRole};
use crate::terrain::{InfluenceGrid, MediaDepth, TerrainGrid};
use crate::world::{BotWorldView, ObjectiveFlagView};

const KEY_NS_GENERIC: u16 = 0x0000;
const KEY_NS_FLAG: u16 = 0x2000;
const KEY_NS_OBJECT: u16 = 0x4000;
const KEY_NS_CLUSTER: u16 = 0x6000;
const KEY_NS_TILE: u16 = 0x8000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SquadTaskKind {
    HoldZone,
    StageHighGround,
    AttackCluster,
    PerchOverwatch,
    ScreenBetween,
    EscortTarget,
    FetchObject,
    RetreatSafe,
    RoamExplore,
}

impl SquadTaskKind {
    pub const ALL: [Self; 9] = [
        Self::HoldZone,
        Self::StageHighGround,
        Self::AttackCluster,
        Self::PerchOverwatch,
        Self::ScreenBetween,
        Self::EscortTarget,
        Self::FetchObject,
        Self::RetreatSafe,
        Self::RoamExplore,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HoldZone => "hold_zone",
            Self::StageHighGround => "stage_high_ground",
            Self::AttackCluster => "attack_cluster",
            Self::PerchOverwatch => "perch_overwatch",
            Self::ScreenBetween => "screen_between",
            Self::EscortTarget => "escort_target",
            Self::FetchObject => "fetch_object",
            Self::RetreatSafe => "retreat_safe",
            Self::RoamExplore => "roam_explore",
        }
    }

    pub const fn is_objective(self) -> bool {
        matches!(
            self,
            Self::HoldZone | Self::StageHighGround | Self::EscortTarget | Self::FetchObject
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TaskKey {
    pub kind: SquadTaskKind,
    pub target_id: u16,
}

impl TaskKey {
    pub const fn new(kind: SquadTaskKind, target_id: u16) -> Self {
        Self {
            kind,
            target_id: KEY_NS_GENERIC | (target_id & 0x1fff),
        }
    }

    pub const fn for_flag(kind: SquadTaskKind, flag_index: usize) -> Self {
        Self {
            kind,
            target_id: KEY_NS_FLAG | ((flag_index as u16) & 0x1fff),
        }
    }

    pub const fn for_object(
        kind: SquadTaskKind,
        object_identifier: i16,
        fallback_flag_index: usize,
    ) -> Self {
        if object_identifier != 0 {
            Self {
                kind,
                target_id: KEY_NS_OBJECT | ((object_identifier as u16) & 0x1fff),
            }
        } else {
            Self::for_flag(kind, fallback_flag_index)
        }
    }

    pub fn for_cluster(kind: SquadTaskKind, team: i16, cluster_ord: u8, sub_axis: u8) -> Self {
        let team_bucket = (team.clamp(-1, 30) + 1) as u16;
        let ord_bucket = u16::from(cluster_ord & 0x07);
        let axis_bucket = u16::from(sub_axis & 0x07);
        Self {
            kind,
            target_id: KEY_NS_CLUSTER | (team_bucket << 6) | (ord_bucket << 3) | axis_bucket,
        }
    }

    pub fn for_tile(kind: SquadTaskKind, terrain: &TerrainGrid, pos: (i32, i32)) -> Self {
        let idx = terrain.tile_index_at_world(pos.0, pos.1);
        Self {
            kind,
            target_id: KEY_NS_TILE | ((idx as u16) & 0x7fff),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SquadSlot {
    VanguardCenter,
    VanguardFlank,
    VanguardScout,
    RangedMain,
    RangedSecondary,
    ArtilleryMain,
    ArtillerySecondary,
    HealerSupport,
    DetonatorStrike,
    VipSelf,
}

impl SquadSlot {
    pub const ALL: [Self; 10] = [
        Self::VanguardCenter,
        Self::VanguardFlank,
        Self::VanguardScout,
        Self::RangedMain,
        Self::RangedSecondary,
        Self::ArtilleryMain,
        Self::ArtillerySecondary,
        Self::HealerSupport,
        Self::DetonatorStrike,
        Self::VipSelf,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::VanguardCenter => "vanguard_center",
            Self::VanguardFlank => "vanguard_flank",
            Self::VanguardScout => "vanguard_scout",
            Self::RangedMain => "ranged_main",
            Self::RangedSecondary => "ranged_secondary",
            Self::ArtilleryMain => "artillery_main",
            Self::ArtillerySecondary => "artillery_secondary",
            Self::HealerSupport => "healer_support",
            Self::DetonatorStrike => "detonator_strike",
            Self::VipSelf => "vip_self",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SquadGroup {
    pub slot: SquadSlot,
    pub role: UnitRole,
    pub unit_indices: Vec<usize>,
    pub unit_ids: Vec<u16>,
    pub center: (i32, i32),
    pub combat_value: i32,
    pub mean_speed: i32,
    pub min_range_wu: i32,
    pub max_range_wu: i32,
    pub blast_radius_wu: i32,
    pub attack_recovery_ticks: i32,
    pub duds_in_water_pct: i32,
    pub duds_in_water: bool,
    pub high_arc: bool,
    pub unit_count: usize,
}

pub struct SquadGroupBuildCtx<'a, W: BotWorldView + ?Sized> {
    pub world: &'a W,
    pub roles: &'a mut RoleCache,
    pub snapshot: &'a WorldSnapshot,
    pub params: &'a BotParams,
    pub split_support_groups: bool,
    pub exclude_active_melee_swings: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SquadTask {
    pub key: TaskKey,
    pub kind: SquadTaskKind,
    pub goal_pos: (i32, i32),
    pub facing_pos: (i32, i32),
    pub zone_radius_wu: i32,
    pub pickup_object: Option<(i16, i16)>,
    pub base_urgency: i32,
    pub saturation_value: i32,
    pub min_assignees: u8,
    pub max_assignees: u8,
    pub tight_ring: bool,
    pub forbid_kiting_exit: bool,
    pub target_team: Option<i16>,
}

pub struct TaskEmitCtx<'a, W: BotWorldView + ?Sized> {
    pub world: &'a W,
    pub tick: u32,
    pub bot_team: i16,
    pub params: &'a BotParams,
    pub snapshot: &'a WorldSnapshot,
    pub terrain: &'a TerrainGrid,
    pub influence: &'a InfluenceGrid,
    pub game_plan: Option<&'a GamePlan>,
}

fn default_recovery_for_role(role: UnitRole) -> i32 {
    match role {
        UnitRole::MeleeVanguard | UnitRole::Detonator => 15,
        UnitRole::RangedDirect | UnitRole::HealerSupport => 30,
        UnitRole::ExplosiveArtillery => 45,
    }
}

fn default_role_for_slot(slot: SquadSlot) -> UnitRole {
    match slot {
        SquadSlot::VanguardCenter
        | SquadSlot::VanguardFlank
        | SquadSlot::VanguardScout
        | SquadSlot::VipSelf => UnitRole::MeleeVanguard,
        SquadSlot::RangedMain | SquadSlot::RangedSecondary => UnitRole::RangedDirect,
        SquadSlot::ArtilleryMain | SquadSlot::ArtillerySecondary => UnitRole::ExplosiveArtillery,
        SquadSlot::HealerSupport => UnitRole::HealerSupport,
        SquadSlot::DetonatorStrike => UnitRole::Detonator,
    }
}

pub fn build_squad_group_from_units_view<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    slot: SquadSlot,
    indices: &[usize],
) -> Option<SquadGroup> {
    let mut unit_indices = Vec::with_capacity(indices.len());
    let mut unit_ids = Vec::with_capacity(indices.len());
    let mut sum_x = 0i64;
    let mut sum_y = 0i64;
    let mut combat_value = 0i32;
    let mut weighted_speed = 0i64;
    let mut weighted_recovery = 0i64;
    let mut min_range_wu = i32::MAX;
    let mut max_range_wu = 0i32;
    let mut blast_radius_wu = 0i32;
    let mut dud_val = 0i64;
    let mut high_arc_val = 0i64;
    let mut role_values = [0i32; 5];

    for &idx in indices {
        let Some(u) = world.unit(idx) else {
            continue;
        };
        if !u.alive || u.id == 0 {
            continue;
        }
        let profile = roles.unit_profile(world, idx);
        let val = u.combat_value(&profile).max(1);
        unit_indices.push(idx);
        unit_ids.push(u.id);
        sum_x += i64::from(u.position.0);
        sum_y += i64::from(u.position.1);
        combat_value = combat_value.saturating_add(val);
        let speed = if profile.base_speed > 0 {
            profile.base_speed
        } else {
            12
        };
        let recovery = if profile.attack_recovery_ticks > 0 {
            profile.attack_recovery_ticks
        } else {
            default_recovery_for_role(profile.role)
        };
        weighted_speed += i64::from(speed) * i64::from(val);
        weighted_recovery += i64::from(recovery) * i64::from(val);
        min_range_wu = min_range_wu.min(profile.min_range.max(0));
        max_range_wu = max_range_wu.max(profile.max_range.max(WORLD_UNITS_PER_CELL));
        blast_radius_wu = blast_radius_wu.max(profile.blast_radius.max(0));
        if profile.duds_in_water {
            dud_val += i64::from(val);
        }
        if profile.role == UnitRole::ExplosiveArtillery && !profile.flat_trajectory_explosive {
            high_arc_val += i64::from(val);
        }
        let role_idx = match profile.role {
            UnitRole::MeleeVanguard => 0,
            UnitRole::RangedDirect => 1,
            UnitRole::ExplosiveArtillery => 2,
            UnitRole::Detonator => 3,
            UnitRole::HealerSupport => 4,
        };
        role_values[role_idx] = role_values[role_idx].saturating_add(val);
    }

    let unit_count = unit_indices.len();
    if unit_count == 0 {
        return None;
    }

    let roles_order = [
        UnitRole::MeleeVanguard,
        UnitRole::RangedDirect,
        UnitRole::ExplosiveArtillery,
        UnitRole::Detonator,
        UnitRole::HealerSupport,
    ];
    let fallback_role = default_role_for_slot(slot);
    let mut best_role = fallback_role;
    let mut best_role_val = -1i32;
    for (r, &rv) in roles_order.iter().zip(role_values.iter()) {
        if rv > best_role_val || (rv == best_role_val && *r == fallback_role) {
            best_role_val = rv;
            best_role = *r;
        }
    }

    let total_val = i64::from(combat_value.max(1));
    let mean_speed = ((weighted_speed / total_val) as i32).max(8);
    let attack_recovery_ticks = ((weighted_recovery / total_val) as i32).clamp(10, 120);
    let duds_in_water_pct = (((dud_val * 100) + (total_val / 2)) / total_val).clamp(0, 100) as i32;

    Some(SquadGroup {
        slot,
        role: best_role,
        unit_indices,
        unit_ids,
        center: (
            (sum_x / unit_count as i64) as i32,
            (sum_y / unit_count as i64) as i32,
        ),
        combat_value,
        mean_speed,
        min_range_wu: if min_range_wu == i32::MAX {
            0
        } else {
            min_range_wu
        },
        max_range_wu: max_range_wu.max(WORLD_UNITS_PER_CELL),
        blast_radius_wu,
        attack_recovery_ticks,
        duds_in_water_pct,
        duds_in_water: duds_in_water_pct >= 50,
        high_arc: high_arc_val * 2 > total_val,
        unit_count,
    })
}

pub fn build_squad_groups_view<W: BotWorldView + ?Sized>(
    ctx: &mut SquadGroupBuildCtx<'_, W>,
) -> Vec<SquadGroup> {
    let mut groups = Vec::with_capacity(10);

    let mut vanguard: Vec<usize> = ctx
        .snapshot
        .friendly_vanguard
        .iter()
        .copied()
        .filter(|&idx| {
            ctx.world.unit(idx).is_some_and(|u| {
                u.alive && u.id != 0 && (!ctx.exclude_active_melee_swings || !u.in_melee_swing)
            })
        })
        .collect();

    let min_flank = ctx.params.flank_min_vanguard.max(3) as usize;
    if ctx.params.enable_flanking && vanguard.len() >= min_flank {
        let want_scout = ctx.params.enable_scout_decoy
            && vanguard.len() >= (min_flank + 1).max(4)
            && !ctx.snapshot.enemy_aoe_positions.is_empty();
        let mut scout_idx = None;
        if want_scout {
            let best_pos = vanguard
                .iter()
                .enumerate()
                .max_by_key(|&(_, &idx)| {
                    let p = ctx.roles.unit_profile(ctx.world, idx);
                    let id = ctx.world.unit(idx).map_or(0, |u| u.id);
                    (p.base_speed, -p.unit_weight, -i32::from(id as i16))
                })
                .map(|(pos, _)| pos);
            if let Some(pos) = best_pos {
                scout_idx = Some(vanguard.remove(pos));
            }
        }

        vanguard.sort_by_key(|&idx| {
            ctx.world
                .unit(idx)
                .map_or((0, 0), |u| (u.position.0 + u.position.1, u.id))
        });
        let flank_pct = ctx.params.flank_wing_pct.clamp(20, 50) as usize;
        let flank_count = ((vanguard.len() * flank_pct) / 100)
            .max(1)
            .min(vanguard.len().saturating_sub(1));
        let center_count = vanguard.len() - flank_count;

        if let Some(g) = build_squad_group_from_units_view(
            ctx.world,
            ctx.roles,
            SquadSlot::VanguardCenter,
            &vanguard[..center_count],
        ) {
            groups.push(g);
        }
        if let Some(g) = build_squad_group_from_units_view(
            ctx.world,
            ctx.roles,
            SquadSlot::VanguardFlank,
            &vanguard[center_count..],
        ) {
            groups.push(g);
        }
        if let Some(s_idx) = scout_idx
            && let Some(g) = build_squad_group_from_units_view(
                ctx.world,
                ctx.roles,
                SquadSlot::VanguardScout,
                &[s_idx],
            )
        {
            groups.push(g);
        }
    } else if let Some(g) = build_squad_group_from_units_view(
        ctx.world,
        ctx.roles,
        SquadSlot::VanguardCenter,
        &vanguard,
    ) {
        groups.push(g);
    }

    push_split_role_groups(
        ctx.world,
        ctx.roles,
        &ctx.snapshot.friendly_ranged,
        ctx.split_support_groups,
        SquadSlot::RangedMain,
        SquadSlot::RangedSecondary,
        &mut groups,
    );
    push_split_role_groups(
        ctx.world,
        ctx.roles,
        &ctx.snapshot.friendly_artillery,
        ctx.split_support_groups,
        SquadSlot::ArtilleryMain,
        SquadSlot::ArtillerySecondary,
        &mut groups,
    );

    if let Some(g) = build_squad_group_from_units_view(
        ctx.world,
        ctx.roles,
        SquadSlot::HealerSupport,
        &ctx.snapshot.friendly_healers,
    ) {
        groups.push(g);
    }
    if let Some(g) = build_squad_group_from_units_view(
        ctx.world,
        ctx.roles,
        SquadSlot::DetonatorStrike,
        &ctx.snapshot.friendly_detonators,
    ) {
        groups.push(g);
    }
    if let Some(g) = build_squad_group_from_units_view(
        ctx.world,
        ctx.roles,
        SquadSlot::VipSelf,
        &ctx.snapshot.friendly_vips,
    ) {
        groups.push(g);
    }

    groups
}

fn push_split_role_groups<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    raw_indices: &[usize],
    allow_split: bool,
    main_slot: SquadSlot,
    secondary_slot: SquadSlot,
    out: &mut Vec<SquadGroup>,
) {
    let mut alive: Vec<usize> = raw_indices
        .iter()
        .copied()
        .filter(|&idx| world.unit(idx).is_some_and(|u| u.alive && u.id != 0))
        .collect();
    if alive.is_empty() {
        return;
    }
    alive.sort_by_key(|&idx| {
        world
            .unit(idx)
            .map_or((0, 0), |u| (u.position.0 + u.position.1, u.id))
    });
    if allow_split && alive.len() >= 2 {
        let main_count = (alive.len() * 2).div_ceil(3).min(alive.len() - 1).max(1);
        if let Some(g) =
            build_squad_group_from_units_view(world, roles, main_slot, &alive[..main_count])
        {
            out.push(g);
        }
        if let Some(g) =
            build_squad_group_from_units_view(world, roles, secondary_slot, &alive[main_count..])
        {
            out.push(g);
        }
    } else if let Some(g) = build_squad_group_from_units_view(world, roles, main_slot, &alive) {
        out.push(g);
    }
}

pub fn compute_clock_urgency_pct<W: BotWorldView + ?Sized>(world: &W) -> i32 {
    let game_type = world.game_type();
    let sudden_death_mode = matches!(
        game_type,
        GAME_TYPE_LAST_MAN_ON_THE_HILL | GAME_TYPE_STEAL_THE_BACON
    );
    match world.game_state() {
        3 | 4 => 100,
        1 => {
            if sudden_death_mode {
                100
            } else {
                15
            }
        }
        2 => {
            let timer = world.game_timer().max(0);
            let total = world.game_time().max(timer).max(1);
            if sudden_death_mode {
                if timer <= LMOTH_ENDGAME_TICKS {
                    100
                } else if timer <= 3 * LMOTH_ENDGAME_TICKS {
                    let span = (2 * LMOTH_ENDGAME_TICKS).max(1);
                    let rem = 3 * LMOTH_ENDGAME_TICKS - timer;
                    (30 + ((rem * 69) / span)).clamp(30, 99)
                } else {
                    (((total - timer).max(0) * 30) / total).clamp(0, 30)
                }
            } else {
                let ramp_window = 3_600;
                if timer <= ramp_window {
                    (35 + (((ramp_window - timer) * 65) / ramp_window)).clamp(35, 100)
                } else {
                    (10 + (((total - timer).max(0) * 25) / total)).clamp(10, 35)
                }
            }
        }
        _ => 0,
    }
}

pub fn emit_candidate_tasks_view<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
) -> Vec<SquadTask> {
    let mut tasks = Vec::with_capacity(16);
    let clock_pct = compute_clock_urgency_pct(ctx.world);
    let primary_threat = nearest_enemy_position(ctx.snapshot, ctx.snapshot.army_center)
        .unwrap_or_else(|| ctx.world.map_center());

    match ctx.world.game_type() {
        GAME_TYPE_STEAL_THE_BACON => {
            emit_steal_the_bacon_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_LAST_MAN_ON_THE_HILL => {
            emit_lmoth_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_SCAVENGER_HUNT | GAME_TYPE_FLAG_RALLY => {
            emit_rally_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_CAPTURE_THE_FLAG => {
            emit_ctf_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_BALLS_ON_PARADE => {
            emit_balls_on_parade_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_TERRITORIES => {
            emit_territories_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_CAPTURES => {
            emit_captures_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_KING_OF_THE_HILL => {
            emit_koth_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_STAMPEDE => {
            emit_stampede_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_ASSASSIN => {
            emit_assassin_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_HUNTING => {
            emit_hunting_tasks(ctx, clock_pct, &mut tasks);
        }
        _ => {}
    }

    emit_combat_and_terrain_tasks(ctx, clock_pct, primary_threat, &mut tasks);

    if tasks.is_empty()
        || (ctx.snapshot.enemy_clusters.is_empty()
            && ctx.snapshot.prey_clusters.is_empty()
            && ctx.snapshot.enemy_vips.is_empty()
            && !tasks.iter().any(|t| t.kind.is_objective()))
    {
        emit_roam_explore_tasks(ctx, &mut tasks);
    }

    tasks
}

fn push_or_upgrade_task(tasks: &mut Vec<SquadTask>, candidate: SquadTask) {
    let clamped = SquadTask {
        base_urgency: candidate.base_urgency.clamp(0, 1_000),
        saturation_value: candidate.saturation_value.max(100),
        max_assignees: candidate.max_assignees.max(candidate.min_assignees).max(1),
        ..candidate
    };
    if let Some(existing) = tasks.iter_mut().find(|t| t.key == clamped.key) {
        if clamped.base_urgency > existing.base_urgency {
            *existing = clamped;
        }
    } else {
        tasks.push(clamped);
    }
}

fn is_team_ours_or_allied<W: BotWorldView + ?Sized>(world: &W, bot_team: i16, team: i16) -> bool {
    team == bot_team || (team >= 0 && world.teams_are_allied(bot_team, team))
}

fn flag_pickup_object(flag: &ObjectiveFlagView) -> Option<(i16, i16)> {
    (flag.object_index >= 0 && flag.object_identifier != 0)
        .then_some((flag.object_index, flag.object_identifier))
}

fn point_in_goal_zone(pos: (i32, i32), zone: [i32; 4]) -> bool {
    let min_x = zone[0].min(zone[2]);
    let max_x = zone[0].max(zone[2]);
    let min_y = zone[1].min(zone[3]);
    let max_y = zone[1].max(zone[3]);
    pos.0 >= min_x && pos.0 <= max_x && pos.1 >= min_y && pos.1 <= max_y
}

fn goal_zone_center(zone: [i32; 4]) -> (i32, i32) {
    (
        ((i64::from(zone[0]) + i64::from(zone[2])) / 2) as i32,
        ((i64::from(zone[1]) + i64::from(zone[3])) / 2) as i32,
    )
}

fn clamp_to_map_bounds<W: BotWorldView + ?Sized>(world: &W, pos: (i32, i32)) -> (i32, i32) {
    let (cw, ch) = world.map_cells();
    let min_wu = WORLD_UNITS_PER_CELL;
    let max_x = ((cw.max(4) - 1) * WORLD_UNITS_PER_CELL).max(min_wu);
    let max_y = ((ch.max(4) - 1) * WORLD_UNITS_PER_CELL).max(min_wu);
    (pos.0.clamp(min_wu, max_x), pos.1.clamp(min_wu, max_y))
}

fn choose_hill_staging_pos<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    hill_pos: (i32, i32),
    capture_radius: i32,
) -> (i32, i32) {
    let max_weapon_range = ctx
        .snapshot
        .our_max_range_wu
        .max(ctx.snapshot.enemy_max_range_wu);
    let extra_range = max_weapon_range
        .saturating_sub(10 * WORLD_UNITS_PER_CELL)
        .max(0);
    let base_min = capture_radius + 2 * WORLD_UNITS_PER_CELL;
    let base_max = capture_radius + 7 * WORLD_UNITS_PER_CELL;
    let (map_w, map_h) = ctx.world.map_cells();
    let margin = 3 * WORLD_UNITS_PER_CELL;
    let max_x_dist = hill_pos.0.max(map_w * WORLD_UNITS_PER_CELL - hill_pos.0) - margin;
    let max_y_dist = hill_pos.1.max(map_h * WORLD_UNITS_PER_CELL - hill_pos.1) - margin;
    let map_reach = max_x_dist.max(max_y_dist).max(base_max);
    let min_standoff = (base_min + extra_range)
        .min(map_reach.saturating_sub(4 * WORLD_UNITS_PER_CELL))
        .max(base_min);
    let max_standoff = (min_standoff + 5 * WORLD_UNITS_PER_CELL)
        .min(map_reach)
        .max(min_standoff + 2 * WORLD_UNITS_PER_CELL);
    ctx.terrain.choose_high_ground_staging(
        ctx.snapshot.army_center,
        hill_pos,
        min_standoff,
        max_standoff,
        ctx.influence,
    )
}

fn count_rival_teams_near(
    snapshot: &WorldSnapshot,
    center: (i32, i32),
    radius_wu: i32,
) -> (usize, i32) {
    let mut teams = Vec::new();
    let mut total_val = 0i32;
    for cluster in &snapshot.enemy_clusters {
        if distance2d(cluster.center.0 - center.0, cluster.center.1 - center.1) <= radius_wu {
            total_val = total_val.saturating_add(cluster.combat_value);
            if cluster.team >= 0 && !teams.contains(&cluster.team) {
                teams.push(cluster.team);
            }
        }
    }
    (teams.len(), total_val)
}

fn lead_toward_threat(
    anchor: (i32, i32),
    threat: (i32, i32),
    max_lead_wu: i32,
    terrain: &TerrainGrid,
    influence: &InfluenceGrid,
) -> (i32, i32) {
    let dx = threat.0 - anchor.0;
    let dy = threat.1 - anchor.1;
    let d = distance2d(dx, dy);
    if d <= WORLD_UNITS_PER_CELL {
        return anchor;
    }
    let lead = max_lead_wu.min(d / 2);
    let raw = (
        anchor.0 + ((i64::from(dx) * i64::from(lead)) / i64::from(d)) as i32,
        anchor.1 + ((i64::from(dy) * i64::from(lead)) / i64::from(d)) as i32,
    );
    terrain.choose_vanguard_anchor(anchor, raw, MAX_ADVANCE_STEP_WU, influence)
}

fn emit_steal_the_bacon_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let strongest_enemy = ctx
        .snapshot
        .enemy_by_team
        .values()
        .copied()
        .max()
        .unwrap_or(0);
    let active_enemy_teams = ctx.snapshot.enemy_by_team.len();
    let has_movable = (0..ctx.world.objective_flag_count())
        .filter_map(|i| ctx.world.objective_flag(i))
        .any(|f| f.is_movable_ball);

    for idx in 0..ctx.world.objective_flag_count() {
        let Some(flag) = ctx.world.objective_flag(idx) else {
            continue;
        };
        if has_movable && !flag.is_movable_ball {
            continue;
        }
        let ball_pos = flag.position;
        let threat_pos = nearest_enemy_position(ctx.snapshot, ball_pos).unwrap_or(primary_threat);
        let we_hold = is_team_ours_or_allied(ctx.world, ctx.bot_team, flag.holder_team);
        let endgame = clock_pct >= 100;

        if we_hold {
            let keep_away = if !ctx.snapshot.enemy_points.is_empty() {
                let raw = clamp_to_map_bounds(
                    ctx.world,
                    offset_relative_to_axis(ball_pos, threat_pos, 6 * WORLD_UNITS_PER_CELL, 0),
                );
                let tile = ctx.terrain.tile_at_world(raw.0, raw.1);
                if tile.is_walkable() && tile.media != MediaDepth::Deep {
                    raw
                } else {
                    ctx.terrain.choose_high_ground_staging(
                        ball_pos,
                        threat_pos,
                        6 * WORLD_UNITS_PER_CELL,
                        14 * WORLD_UNITS_PER_CELL,
                        ctx.influence,
                    )
                }
            } else {
                ball_pos
            };
            let escort_pos = if ctx.snapshot.enemy_points.is_empty() {
                ball_pos
            } else {
                lead_toward_threat(
                    ball_pos,
                    threat_pos,
                    3 * WORLD_UNITS_PER_CELL,
                    ctx.terrain,
                    ctx.influence,
                )
            };

            push_or_upgrade_task(
                tasks,
                SquadTask {
                    key: TaskKey::for_object(
                        SquadTaskKind::EscortTarget,
                        flag.object_identifier,
                        idx,
                    ),
                    kind: SquadTaskKind::EscortTarget,
                    goal_pos: escort_pos,
                    facing_pos: threat_pos,
                    zone_radius_wu: 4 * WORLD_UNITS_PER_CELL,
                    pickup_object: None,
                    base_urgency: 820 + (clock_pct * 180) / 100,
                    saturation_value: (our_val * 70) / 100,
                    min_assignees: 1,
                    max_assignees: 6,
                    tight_ring: false,
                    forbid_kiting_exit: endgame,
                    target_team: None,
                },
            );
            push_or_upgrade_task(
                tasks,
                SquadTask {
                    key: TaskKey::for_object(SquadTaskKind::HoldZone, flag.object_identifier, idx),
                    kind: SquadTaskKind::HoldZone,
                    goal_pos: keep_away,
                    facing_pos: threat_pos,
                    zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
                    pickup_object: None,
                    base_urgency: 720 + (clock_pct * 200) / 100,
                    saturation_value: (our_val * 45) / 100,
                    min_assignees: 0,
                    max_assignees: 4,
                    tight_ring: false,
                    forbid_kiting_exit: false,
                    target_team: None,
                },
            );
        } else {
            let is_loose = flag.holder_team < 0;
            let outnumbered_ffa = active_enemy_teams >= 2
                && !endgame
                && i64::from(ctx.snapshot.our_value) * 100
                    < i64::from(strongest_enemy) * i64::from(ctx.params.ffa_hold_value_ratio_pct);
            let mut urgency = if is_loose {
                780 + (clock_pct * 220) / 100
            } else {
                640 + (clock_pct * 360) / 100
            };
            if !is_loose && outnumbered_ffa && clock_pct < 70 {
                urgency -= 180;
                let stage_pos = choose_hill_staging_pos(ctx, ball_pos, LMOTH_CAPTURE_RADIUS);
                push_or_upgrade_task(
                    tasks,
                    SquadTask {
                        key: TaskKey::for_object(
                            SquadTaskKind::StageHighGround,
                            flag.object_identifier,
                            idx,
                        ),
                        kind: SquadTaskKind::StageHighGround,
                        goal_pos: stage_pos,
                        facing_pos: ball_pos,
                        zone_radius_wu: 4 * WORLD_UNITS_PER_CELL,
                        pickup_object: None,
                        base_urgency: 650 - (clock_pct * 3),
                        saturation_value: our_val,
                        min_assignees: 0,
                        max_assignees: 6,
                        tight_ring: false,
                        forbid_kiting_exit: false,
                        target_team: None,
                    },
                );
            }

            push_or_upgrade_task(
                tasks,
                SquadTask {
                    key: TaskKey::for_object(
                        SquadTaskKind::FetchObject,
                        flag.object_identifier,
                        idx,
                    ),
                    kind: SquadTaskKind::FetchObject,
                    goal_pos: ball_pos,
                    facing_pos: threat_pos,
                    zone_radius_wu: 2 * WORLD_UNITS_PER_CELL,
                    pickup_object: if is_loose {
                        flag_pickup_object(&flag)
                    } else {
                        None
                    },
                    base_urgency: urgency,
                    saturation_value: if endgame {
                        our_val
                    } else {
                        (our_val * 80) / 100
                    },
                    min_assignees: 1,
                    max_assignees: 8,
                    tight_ring: is_loose,
                    forbid_kiting_exit: endgame,
                    target_team: (!is_loose).then_some(flag.holder_team),
                },
            );
        }
    }
}

fn emit_lmoth_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let strongest_enemy = ctx
        .snapshot
        .enemy_by_team
        .values()
        .copied()
        .max()
        .unwrap_or(0);
    let active_enemy_teams = ctx.snapshot.enemy_by_team.len();
    let endgame = clock_pct >= 100
        || is_lmoth_endgame_override_view(ctx.world, ctx.bot_team, ctx.snapshot.army_center);

    for idx in 0..ctx.world.objective_flag_count() {
        let Some(flag) = ctx.world.objective_flag(idx) else {
            continue;
        };
        let hill_pos = flag.position;
        let we_hold = is_team_ours_or_allied(ctx.world, ctx.bot_team, flag.holder_team);
        let threat_pos = nearest_enemy_position(ctx.snapshot, hill_pos).unwrap_or(primary_threat);
        let (contested_rivals, enemy_val_on_hill) = count_rival_teams_near(
            ctx.snapshot,
            hill_pos,
            LMOTH_CAPTURE_RADIUS + 5 * WORLD_UNITS_PER_CELL,
        );

        let hold_urgency = if endgame {
            1_000
        } else if we_hold {
            780 + (clock_pct * 200) / 100
        } else {
            let mut u = 400 + (clock_pct * 540) / 100;
            if active_enemy_teams >= 2 && contested_rivals >= 2 {
                u -= ((100 - clock_pct) * 260) / 100;
            } else if contested_rivals == 0 {
                u += 180;
            } else if contested_rivals == 1
                && i64::from(enemy_val_on_hill) * 100
                    <= i64::from(ctx.snapshot.our_value)
                        * i64::from(ctx.params.lmoth_early_push_ratio_pct)
            {
                u += 160;
            }
            u
        };

        push_or_upgrade_task(
            tasks,
            SquadTask {
                key: TaskKey::for_flag(SquadTaskKind::HoldZone, idx),
                kind: SquadTaskKind::HoldZone,
                goal_pos: hill_pos,
                facing_pos: threat_pos,
                zone_radius_wu: LMOTH_CAPTURE_RADIUS,
                pickup_object: None,
                base_urgency: hold_urgency,
                saturation_value: if endgame {
                    our_val
                } else {
                    (our_val * 75) / 100
                },
                min_assignees: 1,
                max_assignees: 8,
                tight_ring: true,
                forbid_kiting_exit: endgame || we_hold,
                target_team: (flag.holder_team >= 0 && !we_hold).then_some(flag.holder_team),
            },
        );

        if !endgame {
            let stage_pos = choose_hill_staging_pos(ctx, hill_pos, LMOTH_CAPTURE_RADIUS);
            let mut stage_urgency = 340 + ((100 - clock_pct) * 160) / 100;
            if active_enemy_teams >= 2 && contested_rivals >= 2 {
                stage_urgency += 260;
            }
            if active_enemy_teams >= 2 && ctx.snapshot.our_value < strongest_enemy {
                stage_urgency += 110;
            }
            if active_enemy_teams <= 1 && !we_hold {
                stage_urgency -= 220;
            }
            push_or_upgrade_task(
                tasks,
                SquadTask {
                    key: TaskKey::for_flag(SquadTaskKind::StageHighGround, idx),
                    kind: SquadTaskKind::StageHighGround,
                    goal_pos: stage_pos,
                    facing_pos: hill_pos,
                    zone_radius_wu: 4 * WORLD_UNITS_PER_CELL,
                    pickup_object: None,
                    base_urgency: stage_urgency,
                    saturation_value: our_val,
                    min_assignees: 0,
                    max_assignees: 6,
                    tight_ring: false,
                    forbid_kiting_exit: false,
                    target_team: None,
                },
            );
        }
    }
}

fn emit_koth_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let strongest_enemy = ctx
        .snapshot
        .enemy_by_team
        .values()
        .copied()
        .max()
        .unwrap_or(0);
    let total_enemy_val: i32 = ctx.snapshot.enemy_by_team.values().copied().sum();
    let active_enemy_teams = ctx.snapshot.enemy_by_team.len();

    let hold_deficit_bonus = ctx.game_plan.map_or(0, |gp| {
        let deficit = gp
            .koth_enemy_hold_ticks
            .saturating_sub(gp.koth_our_hold_ticks)
            .min(900) as i32;
        (deficit * 140) / 900
    });
    let uncontested_ticks = ctx
        .game_plan
        .and_then(|gp| gp.koth_uncontested_since_tick)
        .map_or(0, |since| ctx.tick.saturating_sub(since));
    let behind_or_tied = ctx
        .game_plan
        .is_some_and(|gp| gp.koth_our_hold_ticks <= gp.koth_enemy_hold_ticks);

    for idx in 0..ctx.world.objective_flag_count() {
        let Some(flag) = ctx.world.objective_flag(idx) else {
            continue;
        };
        let hill_pos = flag.position;
        let we_hold = is_team_ours_or_allied(ctx.world, ctx.bot_team, flag.holder_team);
        let threat_pos = nearest_enemy_position(ctx.snapshot, hill_pos).unwrap_or(primary_threat);
        let enemy_far = distance2d(threat_pos.0 - hill_pos.0, threat_pos.1 - hill_pos.1)
            > KOTH_APPROACH_RADIUS_WU;
        let uncontested_stale = we_hold
            && active_enemy_teams == 1
            && enemy_far
            && uncontested_ticks > KOTH_STALEMATE_TICKS
            && (behind_or_tied || ctx.snapshot.our_value >= total_enemy_val);

        let (contested_rivals, _) = count_rival_teams_near(
            ctx.snapshot,
            hill_pos,
            KOTH_CAPTURE_RADIUS + 4 * WORLD_UNITS_PER_CELL,
        );

        let mut hold_urgency = 700 + hold_deficit_bonus + (clock_pct * 220) / 100;
        if uncontested_stale {
            hold_urgency = 480;
        } else if !we_hold && active_enemy_teams >= 2 && contested_rivals >= 2 {
            hold_urgency -= 180;
        }

        push_or_upgrade_task(
            tasks,
            SquadTask {
                key: TaskKey::for_flag(SquadTaskKind::HoldZone, idx),
                kind: SquadTaskKind::HoldZone,
                goal_pos: hill_pos,
                facing_pos: threat_pos,
                zone_radius_wu: KOTH_CAPTURE_RADIUS,
                pickup_object: None,
                base_urgency: hold_urgency,
                saturation_value: if uncontested_stale {
                    (our_val * 30) / 100
                } else {
                    (our_val * 75) / 100
                },
                min_assignees: 1,
                max_assignees: 8,
                tight_ring: true,
                forbid_kiting_exit: we_hold && clock_pct >= 85,
                target_team: (flag.holder_team >= 0 && !we_hold).then_some(flag.holder_team),
            },
        );

        if !we_hold && active_enemy_teams >= 2 && contested_rivals >= 2 {
            let stage_pos = choose_hill_staging_pos(ctx, hill_pos, KOTH_CAPTURE_RADIUS);
            let outnumbered = i64::from(ctx.snapshot.our_value) * 100
                < i64::from(strongest_enemy) * i64::from(ctx.params.ffa_hold_value_ratio_pct);
            let stage_urgency = if outnumbered || active_enemy_teams >= 3 {
                690
            } else {
                560
            };
            push_or_upgrade_task(
                tasks,
                SquadTask {
                    key: TaskKey::for_flag(SquadTaskKind::StageHighGround, idx),
                    kind: SquadTaskKind::StageHighGround,
                    goal_pos: stage_pos,
                    facing_pos: hill_pos,
                    zone_radius_wu: 4 * WORLD_UNITS_PER_CELL,
                    pickup_object: None,
                    base_urgency: stage_urgency,
                    saturation_value: our_val,
                    min_assignees: 0,
                    max_assignees: 6,
                    tight_ring: false,
                    forbid_kiting_exit: false,
                    target_team: None,
                },
            );
        }
    }
}

fn emit_rally_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let mut untouched: Vec<(usize, ObjectiveFlagView, i32)> = Vec::new();
    for idx in 0..ctx.world.objective_flag_count() {
        let Some(flag) = ctx.world.objective_flag(idx) else {
            continue;
        };
        if !flag.touched_by_team(ctx.bot_team) {
            let d = distance2d(
                flag.position.0 - ctx.snapshot.army_center.0,
                flag.position.1 - ctx.snapshot.army_center.1,
            );
            untouched.push((idx, flag, d));
        }
    }
    untouched.sort_by_key(|&(idx, _, d)| (d, idx));

    for (rank, &(idx, flag, _)) in untouched.iter().take(4).enumerate() {
        let threat_pos =
            nearest_enemy_position(ctx.snapshot, flag.position).unwrap_or(primary_threat);
        let urgency = 820 - (rank as i32 * 65) + (clock_pct * 160) / 100;
        push_or_upgrade_task(
            tasks,
            SquadTask {
                key: TaskKey::for_flag(SquadTaskKind::FetchObject, idx),
                kind: SquadTaskKind::FetchObject,
                goal_pos: flag.position,
                facing_pos: threat_pos,
                zone_radius_wu: 2 * WORLD_UNITS_PER_CELL,
                pickup_object: flag_pickup_object(&flag),
                base_urgency: urgency,
                saturation_value: if rank == 0 {
                    (our_val * 55) / 100
                } else {
                    (our_val * 35) / 100
                },
                min_assignees: 1,
                max_assignees: 4,
                tight_ring: true,
                forbid_kiting_exit: false,
                target_team: None,
            },
        );

        if rank == 0 && !ctx.snapshot.enemy_points.is_empty() {
            let mid = (
                (flag.position.0 + threat_pos.0) / 2,
                (flag.position.1 + threat_pos.1) / 2,
            );
            let screen_pos = ctx.terrain.choose_vanguard_anchor(
                ctx.snapshot.army_center,
                mid,
                MAX_ADVANCE_STEP_WU,
                ctx.influence,
            );
            push_or_upgrade_task(
                tasks,
                SquadTask {
                    key: TaskKey::for_flag(SquadTaskKind::ScreenBetween, idx),
                    kind: SquadTaskKind::ScreenBetween,
                    goal_pos: screen_pos,
                    facing_pos: threat_pos,
                    zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
                    pickup_object: None,
                    base_urgency: 680,
                    saturation_value: (our_val * 45) / 100,
                    min_assignees: 0,
                    max_assignees: 4,
                    tight_ring: false,
                    forbid_kiting_exit: false,
                    target_team: None,
                },
            );
        }
    }
}

fn emit_ctf_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let max_weapon_range = ctx
        .snapshot
        .our_max_range_wu
        .max(ctx.snapshot.enemy_max_range_wu);
    let threat_radius_wu =
        (18 * WORLD_UNITS_PER_CELL).max(max_weapon_range.saturating_add(4 * WORLD_UNITS_PER_CELL));
    let contest_bound_wu = (24 * WORLD_UNITS_PER_CELL).max(threat_radius_wu);

    for idx in 0..ctx.world.objective_flag_count() {
        let Some(flag) = ctx.world.objective_flag(idx) else {
            continue;
        };
        let orig_ours = is_team_ours_or_allied(ctx.world, ctx.bot_team, flag.original_team);
        let held_ours = is_team_ours_or_allied(ctx.world, ctx.bot_team, flag.holder_team);
        let is_home = orig_ours || (flag.original_team < 0 && held_ours);
        let threat_pos =
            nearest_enemy_position(ctx.snapshot, flag.position).unwrap_or(primary_threat);

        if is_home {
            let enemy_holds_home = flag.holder_team >= 0 && !held_ours;
            let nearest_enemy_home = ctx
                .snapshot
                .enemy_points
                .iter()
                .map(|&(ep, _)| distance2d(ep.0 - flag.position.0, ep.1 - flag.position.1))
                .min();
            let nearest_friendly_home = ctx
                .snapshot
                .friendly_points
                .iter()
                .map(|&(fp, _)| distance2d(fp.0 - flag.position.0, fp.1 - flag.position.1))
                .min()
                .unwrap_or(i32::MAX);
            let under_threat = enemy_holds_home
                || nearest_enemy_home.is_some_and(|d| d <= threat_radius_wu)
                || nearest_enemy_home
                    .is_some_and(|d| d <= contest_bound_wu && d < nearest_friendly_home);
            let defense_pos = lead_toward_threat(
                flag.position,
                threat_pos,
                2 * WORLD_UNITS_PER_CELL,
                ctx.terrain,
                ctx.influence,
            );
            let (urgency, sat_pct) = if enemy_holds_home {
                (960, 70)
            } else if under_threat {
                (860 + (clock_pct * 100) / 100, 55)
            } else {
                (680, 35)
            };
            push_or_upgrade_task(
                tasks,
                SquadTask {
                    key: TaskKey::for_flag(SquadTaskKind::HoldZone, idx),
                    kind: SquadTaskKind::HoldZone,
                    goal_pos: defense_pos,
                    facing_pos: threat_pos,
                    zone_radius_wu: LMOTH_CAPTURE_RADIUS,
                    pickup_object: None,
                    base_urgency: urgency,
                    saturation_value: (our_val * sat_pct) / 100,
                    min_assignees: 1,
                    max_assignees: 5,
                    tight_ring: !enemy_holds_home,
                    forbid_kiting_exit: under_threat,
                    target_team: enemy_holds_home.then_some(flag.holder_team),
                },
            );
        } else if !held_ours {
            push_or_upgrade_task(
                tasks,
                SquadTask {
                    key: TaskKey::for_flag(SquadTaskKind::FetchObject, idx),
                    kind: SquadTaskKind::FetchObject,
                    goal_pos: flag.position,
                    facing_pos: threat_pos,
                    zone_radius_wu: 2 * WORLD_UNITS_PER_CELL,
                    pickup_object: flag_pickup_object(&flag),
                    base_urgency: 790 + (clock_pct * 190) / 100,
                    saturation_value: (our_val * 65) / 100,
                    min_assignees: 1,
                    max_assignees: 6,
                    tight_ring: true,
                    forbid_kiting_exit: false,
                    target_team: (flag.holder_team >= 0).then_some(flag.holder_team),
                },
            );
        }
    }
}

fn emit_balls_on_parade_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let our_goal_zone = ctx.world.goal_zone_for_team(ctx.bot_team);
    let mut balls: Vec<(usize, ObjectiveFlagView)> = Vec::new();
    for idx in 0..ctx.world.objective_flag_count() {
        if let Some(f) = ctx.world.objective_flag(idx)
            && f.is_movable_ball
        {
            balls.push((idx, f));
        }
    }
    if balls.is_empty() {
        for idx in 0..ctx.world.objective_flag_count() {
            if let Some(f) = ctx.world.objective_flag(idx) {
                balls.push((idx, f));
            }
        }
    }
    if balls.is_empty() {
        return;
    }

    let any_orig_team = balls.iter().any(|(_, b)| b.original_team >= 0);
    let mut first_our_pos = None;
    let mut any_displaced = false;

    for &(idx, ball) in &balls {
        let is_ours = if any_orig_team {
            is_team_ours_or_allied(ctx.world, ctx.bot_team, ball.original_team)
        } else {
            our_goal_zone.is_some_and(|z| point_in_goal_zone(ball.position, z))
                || is_team_ours_or_allied(ctx.world, ctx.bot_team, ball.holder_team)
        };
        if is_ours && first_our_pos.is_none() {
            first_our_pos = Some(ball.position);
        }
        let home_center = our_goal_zone.map_or_else(
            || first_our_pos.unwrap_or(ctx.snapshot.army_center),
            goal_zone_center,
        );
        let threat_pos =
            nearest_enemy_position(ctx.snapshot, ball.position).unwrap_or(primary_threat);
        let held_by_us = is_team_ours_or_allied(ctx.world, ctx.bot_team, ball.holder_team);
        let enemy_held = ball.holder_team >= 0 && !held_by_us;
        let friendly_adjacent = ctx.snapshot.friendly_points.iter().any(|&(fp, _)| {
            distance2d(fp.0 - ball.position.0, fp.1 - ball.position.1) <= 2 * WORLD_UNITS_PER_CELL
        });

        if is_ours {
            let in_home = our_goal_zone.map_or_else(
                || {
                    distance2d(
                        ball.position.0 - home_center.0,
                        ball.position.1 - home_center.1,
                    ) <= 3 * WORLD_UNITS_PER_CELL
                        && !enemy_held
                },
                |z| point_in_goal_zone(ball.position, z),
            );
            if in_home {
                continue;
            }
            any_displaced = true;
            if held_by_us && friendly_adjacent {
                push_or_upgrade_task(
                    tasks,
                    SquadTask {
                        key: TaskKey::for_object(
                            SquadTaskKind::EscortTarget,
                            ball.object_identifier,
                            idx,
                        ),
                        kind: SquadTaskKind::EscortTarget,
                        goal_pos: home_center,
                        facing_pos: threat_pos,
                        zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
                        pickup_object: None,
                        base_urgency: 930,
                        saturation_value: (our_val * 55) / 100,
                        min_assignees: 1,
                        max_assignees: 4,
                        tight_ring: false,
                        forbid_kiting_exit: false,
                        target_team: None,
                    },
                );
            } else {
                push_or_upgrade_task(
                    tasks,
                    SquadTask {
                        key: TaskKey::for_object(
                            SquadTaskKind::FetchObject,
                            ball.object_identifier,
                            idx,
                        ),
                        kind: SquadTaskKind::FetchObject,
                        goal_pos: ball.position,
                        facing_pos: threat_pos,
                        zone_radius_wu: 2 * WORLD_UNITS_PER_CELL,
                        pickup_object: (!enemy_held).then(|| flag_pickup_object(&ball)).flatten(),
                        base_urgency: 910,
                        saturation_value: (our_val * 60) / 100,
                        min_assignees: 1,
                        max_assignees: 5,
                        tight_ring: !enemy_held,
                        forbid_kiting_exit: false,
                        target_team: enemy_held.then_some(ball.holder_team),
                    },
                );
            }
        } else {
            if our_goal_zone.is_some_and(|z| point_in_goal_zone(ball.position, z)) {
                continue;
            }
            if held_by_us && friendly_adjacent {
                push_or_upgrade_task(
                    tasks,
                    SquadTask {
                        key: TaskKey::for_object(
                            SquadTaskKind::EscortTarget,
                            ball.object_identifier,
                            idx,
                        ),
                        kind: SquadTaskKind::EscortTarget,
                        goal_pos: home_center,
                        facing_pos: threat_pos,
                        zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
                        pickup_object: None,
                        base_urgency: 890,
                        saturation_value: (our_val * 55) / 100,
                        min_assignees: 1,
                        max_assignees: 4,
                        tight_ring: false,
                        forbid_kiting_exit: false,
                        target_team: None,
                    },
                );
            } else {
                push_or_upgrade_task(
                    tasks,
                    SquadTask {
                        key: TaskKey::for_object(
                            SquadTaskKind::FetchObject,
                            ball.object_identifier,
                            idx,
                        ),
                        kind: SquadTaskKind::FetchObject,
                        goal_pos: ball.position,
                        facing_pos: threat_pos,
                        zone_radius_wu: 2 * WORLD_UNITS_PER_CELL,
                        pickup_object: (!enemy_held).then(|| flag_pickup_object(&ball)).flatten(),
                        base_urgency: 770 + (clock_pct * 190) / 100,
                        saturation_value: (our_val * 60) / 100,
                        min_assignees: 1,
                        max_assignees: 5,
                        tight_ring: !enemy_held,
                        forbid_kiting_exit: false,
                        target_team: enemy_held.then_some(ball.holder_team),
                    },
                );
            }
        }
    }

    let home_center = our_goal_zone.map_or_else(
        || first_our_pos.unwrap_or(ctx.snapshot.army_center),
        goal_zone_center,
    );
    let enemy_near_home = ctx.snapshot.enemy_points.iter().any(|&(ep, _)| {
        distance2d(ep.0 - home_center.0, ep.1 - home_center.1) <= 12 * WORLD_UNITS_PER_CELL
    });
    let home_threat = nearest_enemy_position(ctx.snapshot, home_center).unwrap_or(primary_threat);
    let under_threat = enemy_near_home || any_displaced;
    let defense_pos = lead_toward_threat(
        home_center,
        home_threat,
        3 * WORLD_UNITS_PER_CELL,
        ctx.terrain,
        ctx.influence,
    );
    push_or_upgrade_task(
        tasks,
        SquadTask {
            key: TaskKey::new(SquadTaskKind::HoldZone, 0),
            kind: SquadTaskKind::HoldZone,
            goal_pos: defense_pos,
            facing_pos: home_threat,
            zone_radius_wu: 4 * WORLD_UNITS_PER_CELL,
            pickup_object: None,
            base_urgency: if under_threat { 870 } else { 660 },
            saturation_value: if under_threat {
                (our_val * 55) / 100
            } else {
                (our_val * 35) / 100
            },
            min_assignees: 1,
            max_assignees: 4,
            tight_ring: false,
            forbid_kiting_exit: under_threat,
            target_team: None,
        },
    );
}

fn emit_territories_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let mut flags: Vec<(usize, ObjectiveFlagView, bool)> = Vec::new();
    let mut held_count = 0usize;
    for idx in 0..ctx.world.objective_flag_count() {
        let Some(flag) = ctx.world.objective_flag(idx) else {
            continue;
        };
        let we_hold = is_team_ours_or_allied(ctx.world, ctx.bot_team, flag.holder_team);
        if we_hold {
            held_count += 1;
        }
        flags.push((idx, flag, we_hold));
    }
    if flags.is_empty() {
        return;
    }

    let majority = flags.len() / 2 + 1;
    let have_majority = held_count >= majority;
    let deficit_bonus = if have_majority {
        0
    } else {
        ((majority - held_count) as i32 * 85).min(240)
    };

    flags.sort_by_key(|&(idx, flag, _)| {
        (
            distance2d(
                flag.position.0 - ctx.snapshot.army_center.0,
                flag.position.1 - ctx.snapshot.army_center.1,
            ),
            idx,
        )
    });

    for (rank, &(idx, flag, we_hold)) in flags.iter().enumerate() {
        let threat_pos =
            nearest_enemy_position(ctx.snapshot, flag.position).unwrap_or(primary_threat);
        let enemy_dist = ctx
            .snapshot
            .enemy_points
            .iter()
            .map(|&(ep, _)| distance2d(ep.0 - flag.position.0, ep.1 - flag.position.1))
            .min()
            .unwrap_or(i32::MAX);
        let threatened = enemy_dist <= 14 * WORLD_UNITS_PER_CELL;

        let (urgency, sat_pct) = if !we_hold {
            let base = if have_majority {
                520
            } else {
                750 + deficit_bonus
            };
            (
                base + (clock_pct * 150) / 100 - (rank.min(4) as i32 * 35),
                50,
            )
        } else if threatened {
            (
                780 + if have_majority { 70 } else { 0 } + (clock_pct * 140) / 100,
                50,
            )
        } else {
            (if have_majority { 560 } else { 360 }, 30)
        };

        push_or_upgrade_task(
            tasks,
            SquadTask {
                key: TaskKey::for_flag(SquadTaskKind::HoldZone, idx),
                kind: SquadTaskKind::HoldZone,
                goal_pos: flag.position,
                facing_pos: threat_pos,
                zone_radius_wu: LMOTH_CAPTURE_RADIUS,
                pickup_object: None,
                base_urgency: urgency,
                saturation_value: (our_val * sat_pct) / 100,
                min_assignees: 0,
                max_assignees: 5,
                tight_ring: true,
                forbid_kiting_exit: we_hold && threatened,
                target_team: (flag.holder_team >= 0 && !we_hold).then_some(flag.holder_team),
            },
        );
    }
}

fn emit_captures_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let our_goal_zone = ctx.world.goal_zone_for_team(ctx.bot_team);
    let goal_center = our_goal_zone.map_or_else(
        || {
            ctx.terrain.choose_high_ground_staging(
                ctx.snapshot.army_center,
                primary_threat,
                5 * WORLD_UNITS_PER_CELL,
                10 * WORLD_UNITS_PER_CELL,
                ctx.influence,
            )
        },
        goal_zone_center,
    );

    let mut balls: Vec<(usize, ObjectiveFlagView)> = Vec::new();
    for idx in 0..ctx.world.objective_flag_count() {
        if let Some(f) = ctx.world.objective_flag(idx)
            && f.is_movable_ball
        {
            balls.push((idx, f));
        }
    }
    if balls.is_empty() {
        for idx in 0..ctx.world.objective_flag_count() {
            if let Some(f) = ctx.world.objective_flag(idx) {
                balls.push((idx, f));
            }
        }
    }
    if balls.is_empty() {
        return;
    }

    let mut enemy_carrier_near_goal = false;
    for &(idx, ball) in &balls {
        if our_goal_zone.is_some_and(|z| point_in_goal_zone(ball.position, z)) {
            continue;
        }
        let held_by_us = is_team_ours_or_allied(ctx.world, ctx.bot_team, ball.holder_team);
        let enemy_held = ball.holder_team >= 0 && !held_by_us;
        if enemy_held
            && distance2d(
                ball.position.0 - goal_center.0,
                ball.position.1 - goal_center.1,
            ) <= 14 * WORLD_UNITS_PER_CELL
        {
            enemy_carrier_near_goal = true;
        }
        let friendly_adjacent = ctx.snapshot.friendly_points.iter().any(|&(fp, _)| {
            distance2d(fp.0 - ball.position.0, fp.1 - ball.position.1) <= 2 * WORLD_UNITS_PER_CELL
        });
        let threat_pos =
            nearest_enemy_position(ctx.snapshot, ball.position).unwrap_or(primary_threat);

        if held_by_us && friendly_adjacent {
            push_or_upgrade_task(
                tasks,
                SquadTask {
                    key: TaskKey::for_object(
                        SquadTaskKind::EscortTarget,
                        ball.object_identifier,
                        idx,
                    ),
                    kind: SquadTaskKind::EscortTarget,
                    goal_pos: goal_center,
                    facing_pos: threat_pos,
                    zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
                    pickup_object: None,
                    base_urgency: 890 + (clock_pct * 110) / 100,
                    saturation_value: (our_val * 55) / 100,
                    min_assignees: 1,
                    max_assignees: 4,
                    tight_ring: false,
                    forbid_kiting_exit: false,
                    target_team: None,
                },
            );
        } else {
            let is_loose = ball.holder_team < 0;
            push_or_upgrade_task(
                tasks,
                SquadTask {
                    key: TaskKey::for_object(
                        SquadTaskKind::FetchObject,
                        ball.object_identifier,
                        idx,
                    ),
                    kind: SquadTaskKind::FetchObject,
                    goal_pos: ball.position,
                    facing_pos: threat_pos,
                    zone_radius_wu: 2 * WORLD_UNITS_PER_CELL,
                    pickup_object: (!enemy_held).then(|| flag_pickup_object(&ball)).flatten(),
                    base_urgency: (if is_loose { 810 } else { 750 }) + (clock_pct * 180) / 100,
                    saturation_value: (our_val * 55) / 100,
                    min_assignees: 1,
                    max_assignees: 5,
                    tight_ring: is_loose,
                    forbid_kiting_exit: false,
                    target_team: enemy_held.then_some(ball.holder_team),
                },
            );
        }
    }

    let goal_threat = nearest_enemy_position(ctx.snapshot, goal_center).unwrap_or(primary_threat);
    let defend_pos = lead_toward_threat(
        goal_center,
        goal_threat,
        3 * WORLD_UNITS_PER_CELL,
        ctx.terrain,
        ctx.influence,
    );
    push_or_upgrade_task(
        tasks,
        SquadTask {
            key: TaskKey::new(SquadTaskKind::HoldZone, 0),
            kind: SquadTaskKind::HoldZone,
            goal_pos: defend_pos,
            facing_pos: goal_threat,
            zone_radius_wu: 4 * WORLD_UNITS_PER_CELL,
            pickup_object: None,
            base_urgency: if enemy_carrier_near_goal { 850 } else { 580 },
            saturation_value: (our_val * 35) / 100,
            min_assignees: 0,
            max_assignees: 4,
            tight_ring: false,
            forbid_kiting_exit: enemy_carrier_near_goal,
            target_team: None,
        },
    );
}

fn emit_stampede_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let mut scoring_flags: Vec<(usize, ObjectiveFlagView)> = Vec::new();
    let mut all_flags: Vec<(usize, ObjectiveFlagView)> = Vec::new();
    for idx in 0..ctx.world.objective_flag_count() {
        let Some(flag) = ctx.world.objective_flag(idx) else {
            continue;
        };
        all_flags.push((idx, flag));
        if flag.holder_team == -1
            || is_team_ours_or_allied(ctx.world, ctx.bot_team, flag.holder_team)
        {
            scoring_flags.push((idx, flag));
        }
    }
    let candidates = if scoring_flags.is_empty() {
        all_flags
    } else {
        scoring_flags
    };
    if candidates.is_empty() {
        return;
    }

    let mut runner_sum_x = 0i64;
    let mut runner_sum_y = 0i64;
    let mut runner_count = 0i64;
    for &idx in &ctx.snapshot.friendly_vanguard {
        if let Some(u) = ctx.world.unit(idx)
            && u.is_vip
        {
            runner_sum_x += i64::from(u.position.0);
            runner_sum_y += i64::from(u.position.1);
            runner_count += 1;
        }
    }
    let origin = if runner_count > 0 {
        (
            (runner_sum_x / runner_count) as i32,
            (runner_sum_y / runner_count) as i32,
        )
    } else {
        ctx.snapshot.army_center
    };

    let &(best_idx, best_flag) = candidates
        .iter()
        .min_by_key(|&&(idx, f)| {
            (
                distance2d(f.position.0 - origin.0, f.position.1 - origin.1),
                idx,
            )
        })
        .expect("non-empty stampede flags");

    let mut nearest_enemy_runner: Option<(i32, i16, (i32, i32))> = None;
    for slot in 0..ctx.world.unit_count() {
        let Some(u) = ctx.world.unit(slot) else {
            continue;
        };
        if u.is_vip && u.is_enemy_perceivable(ctx.world, ctx.bot_team) {
            let d = distance2d(
                u.position.0 - best_flag.position.0,
                u.position.1 - best_flag.position.1,
            );
            if nearest_enemy_runner.is_none_or(|(bd, _, _)| d < bd) {
                nearest_enemy_runner = Some((d, u.team, u.position));
            }
        }
    }

    let threat_pos = nearest_enemy_runner
        .map(|(_, _, pos)| pos)
        .or_else(|| nearest_enemy_position(ctx.snapshot, best_flag.position))
        .unwrap_or(primary_threat);

    push_or_upgrade_task(
        tasks,
        SquadTask {
            key: TaskKey::for_flag(SquadTaskKind::EscortTarget, best_idx),
            kind: SquadTaskKind::EscortTarget,
            goal_pos: best_flag.position,
            facing_pos: threat_pos,
            zone_radius_wu: STAMPEDE_CAPTURE_RADIUS,
            pickup_object: None,
            base_urgency: 850 + (clock_pct * 150) / 100,
            saturation_value: (our_val * 70) / 100,
            min_assignees: 1,
            max_assignees: 6,
            tight_ring: true,
            forbid_kiting_exit: false,
            target_team: None,
        },
    );

    if !ctx.snapshot.enemy_points.is_empty() {
        let screen_pos = lead_toward_threat(
            best_flag.position,
            threat_pos,
            2 * WORLD_UNITS_PER_CELL,
            ctx.terrain,
            ctx.influence,
        );
        push_or_upgrade_task(
            tasks,
            SquadTask {
                key: TaskKey::for_flag(SquadTaskKind::ScreenBetween, best_idx),
                kind: SquadTaskKind::ScreenBetween,
                goal_pos: screen_pos,
                facing_pos: threat_pos,
                zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
                pickup_object: None,
                base_urgency: 730,
                saturation_value: (our_val * 40) / 100,
                min_assignees: 0,
                max_assignees: 4,
                tight_ring: false,
                forbid_kiting_exit: false,
                target_team: nearest_enemy_runner.and_then(|(_, t, _)| (t >= 0).then_some(t)),
            },
        );
    }
}

fn emit_assassin_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);

    if let Some(&vip_slot) = ctx.snapshot.friendly_vips.first()
        && let Some(vip) = ctx.world.unit(vip_slot)
    {
        let vip_threat =
            nearest_enemy_position(ctx.snapshot, vip.position).unwrap_or(primary_threat);
        let threat_dist = distance2d(vip_threat.0 - vip.position.0, vip_threat.1 - vip.position.1);
        let raw_safe = clamp_to_map_bounds(
            ctx.world,
            offset_relative_to_axis(
                ctx.snapshot.army_center,
                vip_threat,
                6 * WORLD_UNITS_PER_CELL,
                0,
            ),
        );
        let safe_tile = ctx.terrain.tile_at_world(raw_safe.0, raw_safe.1);
        let vip_safe_pos = if safe_tile.is_walkable() && safe_tile.media != MediaDepth::Deep {
            raw_safe
        } else {
            ctx.terrain.choose_high_ground_staging(
                ctx.snapshot.army_center,
                vip_threat,
                6 * WORLD_UNITS_PER_CELL,
                12 * WORLD_UNITS_PER_CELL,
                ctx.influence,
            )
        };

        push_or_upgrade_task(
            tasks,
            SquadTask {
                key: TaskKey::new(SquadTaskKind::RetreatSafe, 0x0f00),
                kind: SquadTaskKind::RetreatSafe,
                goal_pos: vip_safe_pos,
                facing_pos: vip_threat,
                zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
                pickup_object: None,
                base_urgency: if threat_dist <= 16 * WORLD_UNITS_PER_CELL {
                    940
                } else {
                    780
                },
                saturation_value: 300,
                min_assignees: 0,
                max_assignees: 2,
                tight_ring: false,
                forbid_kiting_exit: false,
                target_team: None,
            },
        );

        if !ctx.snapshot.enemy_points.is_empty() {
            let screen_pos = compute_screen_position(vip_safe_pos, vip_threat, ctx.terrain);
            push_or_upgrade_task(
                tasks,
                SquadTask {
                    key: TaskKey::new(SquadTaskKind::ScreenBetween, 0x0f01),
                    kind: SquadTaskKind::ScreenBetween,
                    goal_pos: screen_pos,
                    facing_pos: vip_threat,
                    zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
                    pickup_object: None,
                    base_urgency: if threat_dist <= 14 * WORLD_UNITS_PER_CELL {
                        840
                    } else {
                        630
                    },
                    saturation_value: (our_val * 35) / 100,
                    min_assignees: 0,
                    max_assignees: 3,
                    tight_ring: false,
                    forbid_kiting_exit: false,
                    target_team: None,
                },
            );
        }
    }

    for (ord, &(vip_slot, vip_pos)) in ctx.snapshot.enemy_vips.iter().take(3).enumerate() {
        let vip_team = ctx.world.unit(vip_slot).map_or(-1, |u| u.team);
        push_or_upgrade_task(
            tasks,
            SquadTask {
                key: TaskKey::for_cluster(SquadTaskKind::AttackCluster, vip_team, ord as u8, 2),
                kind: SquadTaskKind::AttackCluster,
                goal_pos: vip_pos,
                facing_pos: vip_pos,
                zone_radius_wu: 2 * WORLD_UNITS_PER_CELL,
                pickup_object: None,
                base_urgency: 890 - (ord as i32 * 40) + (clock_pct * 110) / 100,
                saturation_value: our_val.max(600),
                min_assignees: 1,
                max_assignees: 8,
                tight_ring: false,
                forbid_kiting_exit: false,
                target_team: (vip_team >= 0).then_some(vip_team),
            },
        );
    }
}

fn emit_hunting_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let mut ranked_prey: Vec<(usize, &EnemyCluster, i64)> = ctx
        .snapshot
        .prey_clusters
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let dist = distance2d(
                c.center.0 - ctx.snapshot.army_center.0,
                c.center.1 - ctx.snapshot.army_center.1,
            );
            let score = i64::from(c.members.len() as i32) * 1_200 + i64::from(c.combat_value)
                - i64::from(dist) / 2;
            (i, c, score)
        })
        .collect();
    ranked_prey.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));

    for (rank, &(_, prey, _)) in ranked_prey.iter().take(3).enumerate() {
        let urgency = 830 - (rank as i32 * 65)
            + (prey.members.len().min(6) as i32 * 15)
            + (clock_pct * 90) / 100;
        push_or_upgrade_task(
            tasks,
            SquadTask {
                key: TaskKey::for_cluster(SquadTaskKind::AttackCluster, prey.team, rank as u8, 0),
                kind: SquadTaskKind::AttackCluster,
                goal_pos: prey.center,
                facing_pos: prey.center,
                zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
                pickup_object: None,
                base_urgency: urgency,
                saturation_value: (prey.combat_value * 2).max((our_val * 55) / 100).max(250),
                min_assignees: 1,
                max_assignees: 6,
                tight_ring: false,
                forbid_kiting_exit: false,
                target_team: (prey.team >= 0).then_some(prey.team),
            },
        );
    }
}

fn emit_combat_and_terrain_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    clock_pct: i32,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    let our_val = ctx.snapshot.our_value.max(300);
    let active_enemy_teams = ctx.snapshot.enemy_by_team.len();
    let strongest_enemy = ctx
        .snapshot
        .enemy_by_team
        .values()
        .copied()
        .max()
        .unwrap_or(0);
    let has_obj_tasks = tasks.iter().any(|t| t.kind.is_objective());
    let base_combat_urgency = if has_obj_tasks { 560 } else { 730 };

    let preferred_team = ctx.game_plan.and_then(|gp| match gp.phase {
        GamePhase::DecisiveCommit { target_team } => target_team,
        _ => None,
    });
    let combat_stale = ctx
        .game_plan
        .is_some_and(|gp| gp.is_combat_stale(ctx.tick, BODY_COUNT_STALEMATE_TICKS));

    let mut by_team_ord: BTreeMap<i16, Vec<&EnemyCluster>> = BTreeMap::new();
    for c in &ctx.snapshot.enemy_clusters {
        if ctx.world.game_type() == GAME_TYPE_HUNTING && c.team < 0 {
            continue;
        }
        by_team_ord.entry(c.team).or_default().push(c);
    }
    for list in by_team_ord.values_mut() {
        list.sort_by(|a, b| {
            b.combat_value
                .cmp(&a.combat_value)
                .then_with(|| a.members.first().cmp(&b.members.first()))
        });
    }

    let mut scored_clusters: Vec<(&EnemyCluster, u8, i32, bool)> = Vec::new();
    for (&team, list) in &by_team_ord {
        for (ord, &cluster) in list.iter().enumerate().take(8) {
            let dist = distance2d(
                cluster.center.0 - ctx.snapshot.army_center.0,
                cluster.center.1 - ctx.snapshot.army_center.1,
            );
            let other_support: i32 = ctx
                .snapshot
                .enemy_clusters
                .iter()
                .filter(|other| other.team != team && other.team >= 0)
                .filter(|other| {
                    distance2d(
                        other.center.0 - cluster.center.0,
                        other.center.1 - cluster.center.1,
                    ) < FFA_CLASH_PAIR_DIST_WU
                })
                .map(|other| other.combat_value)
                .sum();
            let healthy_human = active_enemy_teams >= 2
                && is_healthy_unengaged_human_cluster(
                    ctx.snapshot,
                    cluster,
                    strongest_enemy,
                    other_support,
                );
            let recent_loss = ctx.game_plan.map_or(0, |gp| {
                let prev = gp.prev_enemy_by_team.get(&team).copied().unwrap_or(0);
                let cur = ctx.snapshot.enemy_by_team.get(&team).copied().unwrap_or(0);
                prev.saturating_sub(cur)
            });

            let mut u = base_combat_urgency - (dist / (3 * WORLD_UNITS_PER_CELL)).min(140);
            if preferred_team == Some(team) {
                u += 130;
            }
            if healthy_human && ctx.params.human_target_bias_pct > 0 {
                u += ctx.params.human_target_bias_pct.clamp(0, 50) * 4;
            }
            if other_support > 0 && recent_loss >= FFA_CLASH_VALUE_LOSS_MIN {
                u += 120;
            }
            if combat_stale {
                u += 100;
            }
            scored_clusters.push((cluster, ord as u8, u, healthy_human));
        }
    }
    scored_clusters.sort_by_key(|a| std::cmp::Reverse(a.2));

    let can_emit_flank = ctx.params.enable_flanking
        && (ctx.snapshot.friendly_vanguard.len() >= ctx.params.flank_min_vanguard.max(3) as usize
            || !ctx.snapshot.friendly_detonators.is_empty()
            || !ctx.snapshot.enemy_aoe_positions.is_empty());

    for &(cluster, ord, direct_urgency, _) in scored_clusters.iter().take(4) {
        let sat = ((cluster.combat_value * 130) / 100)
            .max((our_val * 60) / 100)
            .max(300);
        push_or_upgrade_task(
            tasks,
            SquadTask {
                key: TaskKey::for_cluster(SquadTaskKind::AttackCluster, cluster.team, ord, 0),
                kind: SquadTaskKind::AttackCluster,
                goal_pos: cluster.center,
                facing_pos: cluster.center,
                zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
                pickup_object: None,
                base_urgency: direct_urgency,
                saturation_value: sat,
                min_assignees: 0,
                max_assignees: 8,
                tight_ring: false,
                forbid_kiting_exit: false,
                target_team: (cluster.team >= 0).then_some(cluster.team),
            },
        );

        if can_emit_flank {
            let flank_goal = compute_flank_axis_goal(ctx, cluster.center);
            let flank_bonus = if !ctx.snapshot.enemy_aoe_positions.is_empty()
                || ctx
                    .game_plan
                    .is_some_and(|gp| gp.doctrine == GameDoctrine::WideFlankPincer)
            {
                35
            } else {
                -25
            };
            push_or_upgrade_task(
                tasks,
                SquadTask {
                    key: TaskKey::for_cluster(SquadTaskKind::AttackCluster, cluster.team, ord, 1),
                    kind: SquadTaskKind::AttackCluster,
                    goal_pos: flank_goal,
                    facing_pos: cluster.center,
                    zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
                    pickup_object: None,
                    base_urgency: direct_urgency + flank_bonus,
                    saturation_value: ((our_val * 45) / 100).max(250),
                    min_assignees: 0,
                    max_assignees: 4,
                    tight_ring: false,
                    forbid_kiting_exit: false,
                    target_team: (cluster.team >= 0).then_some(cluster.team),
                },
            );
        }
    }

    let watch_target_opt = scored_clusters
        .first()
        .map(|&(c, ord, _, _)| (c.center, Some((c.team, ord))))
        .or_else(|| (!ctx.snapshot.enemy_points.is_empty()).then_some((primary_threat, None)));

    let mut chosen_perch = None;
    if ctx.snapshot.our_max_range_wu > MELEE_RANGE_THRESHOLD_WU
        && let Some((watch_pos, cluster_tag)) = watch_target_opt
        && let Some((perch_pos, elev_gain)) = choose_overwatch_perch(ctx, watch_pos)
    {
        chosen_perch = Some((perch_pos, watch_pos, cluster_tag));
        let key = match cluster_tag {
            Some((team, ord)) => TaskKey::for_cluster(SquadTaskKind::PerchOverwatch, team, ord, 0),
            None => TaskKey::for_tile(SquadTaskKind::PerchOverwatch, ctx.terrain, perch_pos),
        };
        let elev_bonus = ((elev_gain.max(0) * 120) / WORLD_UNITS_PER_CELL).clamp(0, 180);
        let poke_bonus = if ctx.params.enable_poke_and_screen {
            60
        } else {
            0
        };
        push_or_upgrade_task(
            tasks,
            SquadTask {
                key,
                kind: SquadTaskKind::PerchOverwatch,
                goal_pos: perch_pos,
                facing_pos: watch_pos,
                zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
                pickup_object: None,
                base_urgency: 630 + elev_bonus + poke_bonus,
                saturation_value: ctx.snapshot.our_ranged_value.max(300),
                min_assignees: 0,
                max_assignees: 4,
                tight_ring: false,
                forbid_kiting_exit: false,
                target_team: cluster_tag.and_then(|(t, _)| (t >= 0).then_some(t)),
            },
        );
    }

    if !ctx.snapshot.friendly_vanguard.is_empty()
        && (ctx.snapshot.our_ranged_value > 0 || !ctx.snapshot.friendly_healers.is_empty())
        && let Some((watch_pos, cluster_tag)) = watch_target_opt
    {
        let anchor = chosen_perch.map_or(ctx.snapshot.army_center, |(p, _, _)| p);
        let screen_pos = compute_screen_position(anchor, watch_pos, ctx.terrain);
        let key = match cluster_tag {
            Some((team, ord)) => TaskKey::for_cluster(SquadTaskKind::ScreenBetween, team, ord, 0),
            None => TaskKey::for_tile(SquadTaskKind::ScreenBetween, ctx.terrain, screen_pos),
        };
        push_or_upgrade_task(
            tasks,
            SquadTask {
                key,
                kind: SquadTaskKind::ScreenBetween,
                goal_pos: screen_pos,
                facing_pos: watch_pos,
                zone_radius_wu: 3 * WORLD_UNITS_PER_CELL,
                pickup_object: None,
                base_urgency: if ctx.params.enable_poke_and_screen {
                    670
                } else {
                    590
                },
                saturation_value: our_val
                    .saturating_sub(ctx.snapshot.our_ranged_value)
                    .max(250),
                min_assignees: 0,
                max_assignees: 4,
                tight_ring: false,
                forbid_kiting_exit: false,
                target_team: cluster_tag.and_then(|(t, _)| (t >= 0).then_some(t)),
            },
        );
    }

    if ctx.world.game_type() == GAME_TYPE_BODY_COUNT && !ctx.snapshot.enemy_points.is_empty() {
        let anchor = match ctx.game_plan.map(|gp| gp.phase) {
            Some(GamePhase::ClaimPosition { anchor }) => anchor,
            _ => ctx.terrain.choose_high_ground_staging(
                ctx.snapshot.army_center,
                primary_threat,
                7 * WORLD_UNITS_PER_CELL,
                16 * WORLD_UNITS_PER_CELL,
                ctx.influence,
            ),
        };
        let mut stage_u = 480;
        if active_enemy_teams >= 2 && rivals_actively_brawling(ctx.snapshot) && !combat_stale {
            stage_u += 240;
        }
        if ctx.snapshot.our_value < strongest_enemy && !combat_stale {
            stage_u += 130;
        }
        if ctx
            .game_plan
            .is_some_and(|gp| matches!(gp.phase, GamePhase::ProtectLead))
        {
            stage_u += 220;
        }
        if combat_stale {
            stage_u -= 220;
        }
        push_or_upgrade_task(
            tasks,
            SquadTask {
                key: TaskKey::new(SquadTaskKind::StageHighGround, 0),
                kind: SquadTaskKind::StageHighGround,
                goal_pos: anchor,
                facing_pos: primary_threat,
                zone_radius_wu: 4 * WORLD_UNITS_PER_CELL,
                pickup_object: None,
                base_urgency: stage_u + (clock_pct / 4),
                saturation_value: our_val,
                min_assignees: 0,
                max_assignees: 6,
                tight_ring: false,
                forbid_kiting_exit: false,
                target_team: None,
            },
        );
    }

    emit_retreat_safe_task(ctx, primary_threat, tasks);
}

fn compute_flank_axis_goal<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    target_pos: (i32, i32),
) -> (i32, i32) {
    let center_goal = ctx.terrain.choose_vanguard_anchor(
        ctx.snapshot.army_center,
        target_pos,
        MAX_ADVANCE_STEP_WU,
        ctx.influence,
    );
    let dx = target_pos.0 - ctx.snapshot.army_center.0;
    let dy = target_pos.1 - ctx.snapshot.army_center.1;
    let len = distance2d(dx, dy).max(1);
    let lateral = if len <= 8 * WORLD_UNITS_PER_CELL {
        2 * WORLD_UNITS_PER_CELL + 256
    } else {
        ctx.params
            .flank_lateral_offset_wu
            .clamp(3 * WORLD_UNITS_PER_CELL, 10 * WORLD_UNITS_PER_CELL)
    };
    let perp_x = ((-i64::from(dy) * i64::from(lateral)) / i64::from(len)) as i32;
    let perp_y = ((i64::from(dx) * i64::from(lateral)) / i64::from(len)) as i32;

    let left_raw = clamp_to_map_bounds(ctx.world, (center_goal.0 + perp_x, center_goal.1 + perp_y));
    let right_raw =
        clamp_to_map_bounds(ctx.world, (center_goal.0 - perp_x, center_goal.1 - perp_y));
    let left_anchor = ctx
        .terrain
        .choose_vanguard_anchor(left_raw, left_raw, 0, ctx.influence);
    let right_anchor = ctx
        .terrain
        .choose_vanguard_anchor(right_raw, right_raw, 0, ctx.influence);

    let score_side = |pt: (i32, i32)| -> i64 {
        let tile = ctx.terrain.tile_at_world(pt.0, pt.1);
        let walk = if tile.is_walkable() { 0i64 } else { -20_000 };
        let media = match tile.media {
            MediaDepth::Dry => 800i64,
            MediaDepth::Shallow => -400,
            MediaDepth::Deep => -8_000,
        };
        walk + media + i64::from(tile.mean_z) * 4
    };
    if score_side(left_anchor) >= score_side(right_anchor) {
        left_anchor
    } else {
        right_anchor
    }
}

fn choose_overwatch_perch<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    target_pos: (i32, i32),
) -> Option<((i32, i32), i32)> {
    let max_range = ctx.snapshot.our_max_range_wu;
    if max_range <= MELEE_RANGE_THRESHOLD_WU {
        return None;
    }
    let min_dist = (max_range / 2).max(4 * WORLD_UNITS_PER_CELL);
    let max_dist = max_range.max(min_dist + WORLD_UNITS_PER_CELL);
    let target_z = if ctx.world.has_terrain_heights() {
        ctx.world.sample_ground_z(target_pos)
    } else {
        ctx.terrain.tile_at_world(target_pos.0, target_pos.1).mean_z
    };
    let high_arc =
        !ctx.snapshot.friendly_artillery.is_empty() && ctx.snapshot.friendly_ranged.is_empty();
    let elev_w = i64::from(ctx.params.perch_elevation_weight.max(1));

    let mut best: Option<(i64, (i32, i32), i32)> = None;
    for (idx, tile) in ctx.terrain.tiles().iter().enumerate() {
        if !tile.is_walkable() || tile.media == MediaDepth::Deep {
            continue;
        }
        let d_target = distance2d(tile.center.0 - target_pos.0, tile.center.1 - target_pos.1);
        if d_target < min_dist || d_target > max_dist {
            continue;
        }
        let tile_z = if ctx.world.has_terrain_heights() {
            ctx.world.sample_ground_z(tile.center)
        } else {
            tile.mean_z
        };
        if ctx.params.enable_ballistic_los
            && !ctx.world.has_clear_ballistic_los(
                tile.center,
                tile_z,
                target_pos,
                target_z,
                high_arc,
            )
        {
            continue;
        }
        let dz = tile_z - target_z;
        let d_army = distance2d(
            tile.center.0 - ctx.snapshot.army_center.0,
            tile.center.1 - ctx.snapshot.army_center.1,
        );
        let dry_bonus = if tile.media == MediaDepth::Dry {
            1_400i64
        } else {
            -500
        };
        let threat = ctx.influence.enemy_threat.get(idx).copied().unwrap_or(0);
        let score =
            dry_bonus + i64::from(dz) * elev_w * 4 - i64::from(d_army) / 2 - i64::from(threat) * 2;
        if best.is_none_or(|(b, _, _)| score > b) {
            best = Some((score, tile.center, dz));
        }
    }
    best.map(|(_, pos, dz)| (pos, dz))
}

fn emit_retreat_safe_task<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    primary_threat: (i32, i32),
    tasks: &mut Vec<SquadTask>,
) {
    if ctx.snapshot.enemy_points.is_empty() {
        return;
    }
    let melee_poked = melee_under_ranged_threat(ctx.snapshot, ctx.snapshot.army_center);
    let recent_unreturned = ctx
        .game_plan
        .is_some_and(|gp| gp.took_recent_unreturned_loss(ctx.tick, ctx.snapshot.our_value))
        && ctx.snapshot.enemy_max_range_wu > ctx.snapshot.our_max_range_wu;
    let sandwiched = ctx.snapshot.enemy_by_team.len() >= 2 && is_sandwiched_in_ffa(ctx.snapshot);

    if melee_poked.is_none() && !recent_unreturned && !sandwiched {
        return;
    }

    let (threat_pos, min_safe) = match melee_poked {
        Some((rpos, rdist, rrange)) => (
            rpos,
            safe_ranged_standoff_wu(rrange).max(rdist + 3 * WORLD_UNITS_PER_CELL),
        ),
        None => (
            primary_threat,
            safe_ranged_standoff_wu(ctx.snapshot.enemy_max_range_wu),
        ),
    };

    let safe_pos = ctx
        .terrain
        .choose_safe_high_ground_staging(
            ctx.snapshot.army_center,
            threat_pos,
            min_safe,
            min_safe + 8 * WORLD_UNITS_PER_CELL,
            threat_pos,
            min_safe,
            ctx.influence,
        )
        .unwrap_or_else(|| {
            let raw = clamp_to_map_bounds(
                ctx.world,
                offset_relative_to_axis(
                    ctx.snapshot.army_center,
                    threat_pos,
                    8 * WORLD_UNITS_PER_CELL,
                    0,
                ),
            );
            ctx.terrain.choose_vanguard_anchor(
                ctx.snapshot.army_center,
                raw,
                MAX_ADVANCE_STEP_WU,
                ctx.influence,
            )
        });

    let lmoth_endgame =
        is_lmoth_endgame_override_view(ctx.world, ctx.bot_team, ctx.snapshot.army_center);
    let mut urgency = if lmoth_endgame {
        220
    } else if melee_poked.is_some() && recent_unreturned {
        800
    } else if sandwiched {
        760
    } else {
        690
    };
    if !lmoth_endgame && ctx.snapshot.our_ranged_value == 0 && melee_poked.is_some() {
        urgency += 40;
    }

    push_or_upgrade_task(
        tasks,
        SquadTask {
            key: TaskKey::new(SquadTaskKind::RetreatSafe, 0),
            kind: SquadTaskKind::RetreatSafe,
            goal_pos: safe_pos,
            facing_pos: threat_pos,
            zone_radius_wu: 4 * WORLD_UNITS_PER_CELL,
            pickup_object: None,
            base_urgency: urgency,
            saturation_value: ctx.snapshot.our_value.max(300),
            min_assignees: 0,
            max_assignees: 8,
            tight_ring: false,
            forbid_kiting_exit: false,
            target_team: None,
        },
    );
}

fn emit_roam_explore_tasks<W: BotWorldView + ?Sized>(
    ctx: &TaskEmitCtx<'_, W>,
    tasks: &mut Vec<SquadTask>,
) {
    let (cw, ch) = ctx.world.map_cells();
    let w_wu = cw.max(16) * WORLD_UNITS_PER_CELL;
    let h_wu = ch.max(16) * WORLD_UNITS_PER_CELL;
    let center = ctx.world.map_center();
    let sectors = [
        center,
        (w_wu / 3, h_wu / 3),
        ((w_wu * 2) / 3, h_wu / 3),
        ((w_wu * 2) / 3, (h_wu * 2) / 3),
        (w_wu / 3, (h_wu * 2) / 3),
    ];

    let near_center = distance2d(
        center.0 - ctx.snapshot.army_center.0,
        center.1 - ctx.snapshot.army_center.1,
    ) <= 5 * WORLD_UNITS_PER_CELL;
    let phase_idx = ((ctx.bot_team.max(0) as u32)
        .wrapping_mul(3)
        .wrapping_add(ctx.tick / 360)) as usize;

    let primary_raw = if near_center {
        sectors[1 + (phase_idx % 4)]
    } else {
        sectors[phase_idx % 5]
    };
    let secondary_raw = sectors[1 + ((phase_idx + 2) % 4)];

    let primary_pos = ctx.terrain.choose_vanguard_anchor(
        ctx.snapshot.army_center,
        primary_raw,
        MAX_ADVANCE_STEP_WU,
        ctx.influence,
    );
    let secondary_pos = ctx.terrain.choose_vanguard_anchor(
        ctx.snapshot.army_center,
        secondary_raw,
        MAX_ADVANCE_STEP_WU,
        ctx.influence,
    );

    let our_val = ctx.snapshot.our_value.max(300);
    push_or_upgrade_task(
        tasks,
        SquadTask {
            key: TaskKey::for_tile(SquadTaskKind::RoamExplore, ctx.terrain, primary_pos),
            kind: SquadTaskKind::RoamExplore,
            goal_pos: primary_pos,
            facing_pos: center,
            zone_radius_wu: 4 * WORLD_UNITS_PER_CELL,
            pickup_object: None,
            base_urgency: 420,
            saturation_value: (our_val * 65) / 100,
            min_assignees: 1,
            max_assignees: 6,
            tight_ring: false,
            forbid_kiting_exit: false,
            target_team: None,
        },
    );
    if secondary_pos != primary_pos {
        push_or_upgrade_task(
            tasks,
            SquadTask {
                key: TaskKey::for_tile(SquadTaskKind::RoamExplore, ctx.terrain, secondary_pos),
                kind: SquadTaskKind::RoamExplore,
                goal_pos: secondary_pos,
                facing_pos: center,
                zone_radius_wu: 4 * WORLD_UNITS_PER_CELL,
                pickup_object: None,
                base_urgency: 330,
                saturation_value: (our_val * 45) / 100,
                min_assignees: 0,
                max_assignees: 4,
                tight_ring: false,
                forbid_kiting_exit: false,
                target_team: None,
            },
        );
    }
}
