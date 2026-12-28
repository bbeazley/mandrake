mod combat_emitters;
mod mode_emitters;

use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_sim::engine_move::distance2d;

use super::snapshot::{WorldSnapshot, nearest_enemy_position};
use super::{
    GAME_TYPE_ASSASSIN, GAME_TYPE_BALLS_ON_PARADE, GAME_TYPE_CAPTURE_THE_FLAG, GAME_TYPE_CAPTURES,
    GAME_TYPE_FLAG_RALLY, GAME_TYPE_HUNTING, GAME_TYPE_KING_OF_THE_HILL,
    GAME_TYPE_LAST_MAN_ON_THE_HILL, GAME_TYPE_SCAVENGER_HUNT, GAME_TYPE_STAMPEDE,
    GAME_TYPE_STEAL_THE_BACON, GAME_TYPE_TERRITORIES, LMOTH_ENDGAME_TICKS, MAX_ADVANCE_STEP_WU,
};
use crate::params::BotParams;
use crate::plan::GamePlan;
use crate::roles::{RoleCache, UnitRole};
use crate::terrain::{InfluenceGrid, TerrainGrid};
use crate::world::{BotWorldView, ObjectiveFlagView};

const KEY_NS_MASK: u16 = 0xe000;
const KEY_NS_GENERIC: u16 = 0x0000;
const KEY_NS_FLAG: u16 = 0x2000;
const KEY_NS_OBJECT: u16 = 0x4000;
const KEY_NS_CLUSTER: u16 = 0x6000;
const KEY_NS_TILE: u16 = 0x8000;

pub const CLUSTER_AXIS_DIRECT: u8 = 0;
pub const CLUSTER_AXIS_FLANK: u8 = 1;
pub const CLUSTER_AXIS_SCOUT: u8 = 2;
pub const CLUSTER_AXIS_VIP: u8 = 3;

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

    pub const fn is_cluster(self) -> bool {
        (self.target_id & KEY_NS_MASK) == KEY_NS_CLUSTER
    }

    pub const fn cluster_sub_axis(self) -> Option<u8> {
        if self.is_cluster() {
            Some((self.target_id & 0x07) as u8)
        } else {
            None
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

impl SquadTask {
    pub const fn new(
        key: TaskKey,
        goal_pos: (i32, i32),
        facing_pos: (i32, i32),
        zone_radius_wu: i32,
        base_urgency: i32,
        saturation_value: i32,
    ) -> Self {
        Self {
            key,
            kind: key.kind,
            goal_pos,
            facing_pos,
            zone_radius_wu,
            pickup_object: None,
            base_urgency,
            saturation_value,
            min_assignees: 0,
            max_assignees: 6,
            tight_ring: false,
            forbid_kiting_exit: false,
            target_team: None,
        }
    }

    pub const fn with_assignees(mut self, min: u8, max: u8) -> Self {
        self.min_assignees = min;
        self.max_assignees = max;
        self
    }

    pub const fn with_pickup(mut self, pickup: Option<(i16, i16)>) -> Self {
        self.pickup_object = pickup;
        self
    }

    pub const fn with_ring(mut self, tight_ring: bool, forbid_kiting_exit: bool) -> Self {
        self.tight_ring = tight_ring;
        self.forbid_kiting_exit = forbid_kiting_exit;
        self
    }

    pub const fn with_target_team(mut self, target_team: Option<i16>) -> Self {
        self.target_team = target_team;
        self
    }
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
    let primary_val = ctx
        .snapshot
        .enemy_clusters
        .iter()
        .map(|c| c.combat_value)
        .max()
        .unwrap_or(0);
    let overwhelming_adv =
        i64::from(ctx.snapshot.our_value) * 100 >= i64::from(primary_val.max(1)) * 150;
    let combat_flank_worthwhile = ctx.split_support_groups
        || vanguard.len() >= 10
        || (!ctx.snapshot.enemy_aoe_positions.is_empty()
            && vanguard.len() >= min_flank.max(4)
            && overwhelming_adv);
    if ctx.params.enable_flanking && vanguard.len() >= min_flank && combat_flank_worthwhile {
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
        (SquadSlot::RangedMain, SquadSlot::RangedSecondary),
        &mut groups,
    );
    push_split_role_groups(
        ctx.world,
        ctx.roles,
        &ctx.snapshot.friendly_artillery,
        ctx.split_support_groups,
        (SquadSlot::ArtilleryMain, SquadSlot::ArtillerySecondary),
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

pub(super) fn push_split_role_groups<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    raw_indices: &[usize],
    allow_split: bool,
    slots: (SquadSlot, SquadSlot),
    out: &mut Vec<SquadGroup>,
) {
    let (main_slot, secondary_slot) = slots;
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
        let main_count = (alive.len() / 3).max(1).min(alive.len() - 1);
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
            mode_emitters::emit_steal_the_bacon_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_LAST_MAN_ON_THE_HILL => {
            mode_emitters::emit_lmoth_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_SCAVENGER_HUNT | GAME_TYPE_FLAG_RALLY => {
            mode_emitters::emit_rally_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_CAPTURE_THE_FLAG => {
            mode_emitters::emit_ctf_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_BALLS_ON_PARADE => {
            mode_emitters::emit_balls_on_parade_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_TERRITORIES => {
            mode_emitters::emit_territories_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_CAPTURES => {
            mode_emitters::emit_captures_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_KING_OF_THE_HILL => {
            mode_emitters::emit_koth_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_STAMPEDE => {
            mode_emitters::emit_stampede_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_ASSASSIN => {
            mode_emitters::emit_assassin_tasks(ctx, clock_pct, primary_threat, &mut tasks);
        }
        GAME_TYPE_HUNTING => {
            mode_emitters::emit_hunting_tasks(ctx, clock_pct, &mut tasks);
        }
        _ => {}
    }

    combat_emitters::emit_combat_and_terrain_tasks(ctx, clock_pct, primary_threat, &mut tasks);

    if ctx.world.game_type() == GAME_TYPE_KING_OF_THE_HILL
        && mode_emitters::koth_urgent_catchup_floor(ctx).is_some()
    {
        for task in &mut tasks {
            if task.kind == SquadTaskKind::StageHighGround {
                task.base_urgency = task.base_urgency.min(320);
            }
        }
    }

    if tasks.is_empty()
        || (ctx.snapshot.enemy_clusters.is_empty()
            && ctx.snapshot.prey_clusters.is_empty()
            && ctx.snapshot.enemy_vips.is_empty()
            && !tasks
                .iter()
                .any(|t| t.kind.is_objective() && t.base_urgency >= 500))
    {
        combat_emitters::emit_roam_explore_tasks(ctx, &mut tasks);
    }

    tasks
}

pub(super) fn push_or_upgrade_task(tasks: &mut Vec<SquadTask>, candidate: SquadTask) {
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

pub(super) fn is_team_ours_or_allied<W: BotWorldView + ?Sized>(
    world: &W,
    bot_team: i16,
    team: i16,
) -> bool {
    team == bot_team || (team >= 0 && world.teams_are_allied(bot_team, team))
}

pub(super) fn flag_pickup_object(flag: &ObjectiveFlagView) -> Option<(i16, i16)> {
    (flag.is_movable_ball && flag.object_index >= 0 && flag.object_identifier != 0)
        .then_some((flag.object_index, flag.object_identifier))
}

pub(super) fn point_in_goal_zone(pos: (i32, i32), zone: [i32; 4]) -> bool {
    let min_x = zone[0].min(zone[2]);
    let max_x = zone[0].max(zone[2]);
    let min_y = zone[1].min(zone[3]);
    let max_y = zone[1].max(zone[3]);
    pos.0 >= min_x && pos.0 <= max_x && pos.1 >= min_y && pos.1 <= max_y
}

pub(super) fn goal_zone_center(zone: [i32; 4]) -> (i32, i32) {
    (
        ((i64::from(zone[0]) + i64::from(zone[2])) / 2) as i32,
        ((i64::from(zone[1]) + i64::from(zone[3])) / 2) as i32,
    )
}

pub(super) fn clamp_to_map_bounds<W: BotWorldView + ?Sized>(
    world: &W,
    pos: (i32, i32),
) -> (i32, i32) {
    let (cw, ch) = world.map_cells();
    let min_wu = WORLD_UNITS_PER_CELL;
    let max_x = ((cw.max(4) - 1) * WORLD_UNITS_PER_CELL).max(min_wu);
    let max_y = ((ch.max(4) - 1) * WORLD_UNITS_PER_CELL).max(min_wu);
    (pos.0.clamp(min_wu, max_x), pos.1.clamp(min_wu, max_y))
}

pub(super) fn count_rival_teams_near(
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

pub(super) fn lead_toward_threat(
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
