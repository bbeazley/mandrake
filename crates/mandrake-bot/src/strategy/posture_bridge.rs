use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_sim::engine_move::distance2d;

use super::allocator::{
    AllocationCtx, AssignedSquadTask, TacticalAllocation, friendly_held_movable_ball_positions,
    is_team_allied,
};
use super::lookahead::LookaheadOutcome;
use super::snapshot::{WorldSnapshot, nearest_enemy_position};
use super::tasks::{
    CLUSTER_AXIS_FLANK, CLUSTER_AXIS_SCOUT, CLUSTER_AXIS_VIP, SquadSlot, SquadTask, SquadTaskKind,
    TaskKey, point_in_goal_zone,
};
use super::{
    GAME_TYPE_LAST_MAN_ON_THE_HILL, GameModeKind, KOTH_CAPTURE_RADIUS, LMOTH_CAPTURE_RADIUS,
    LMOTH_ENDGAME_TICKS, MAX_ADVANCE_STEP_WU, STAMPEDE_CAPTURE_RADIUS, StrategicPosture,
};
use crate::params::BotParams;
use crate::policy::is_lmoth_endgame_override_view;
use crate::roles::{RoleCache, UnitRole};
use crate::world::{BotWorldView, ObjectiveFlagView};

pub fn derive_posture_from_allocation<W: BotWorldView + ?Sized>(
    ctx: &AllocationCtx<'_, W>,
    mode: GameModeKind,
    allocation: &TacticalAllocation,
) -> StrategicPosture {
    let primary_threat = nearest_enemy_position(ctx.snapshot, ctx.snapshot.army_center)
        .unwrap_or_else(|| ctx.world.map_center());
    let Some(primary) = allocation.primary_task else {
        return StrategicPosture::Advance {
            target_pos: primary_threat,
        };
    };

    match mode {
        GameModeKind::BodyCount => derive_combat_posture(ctx, allocation, primary),
        GameModeKind::KingOfTheHill => {
            derive_hill_posture(ctx, allocation, primary, primary_threat, false)
        }
        GameModeKind::LastManOnTheHill => {
            derive_hill_posture(ctx, allocation, primary, primary_threat, true)
        }
        GameModeKind::Territories => {
            derive_territories_posture(ctx, allocation, primary, primary_threat)
        }
        GameModeKind::ScavengerHunt | GameModeKind::FlagRally => {
            derive_rally_posture(ctx, allocation, primary)
        }
        GameModeKind::Stampede => derive_stampede_posture(ctx, allocation, primary),
        GameModeKind::Hunting => derive_hunting_posture(ctx, allocation, primary),
        GameModeKind::Assassin => derive_assassin_posture(ctx, allocation, primary, primary_threat),
        GameModeKind::StealTheBacon => {
            derive_steal_the_bacon_posture(ctx, allocation, primary, primary_threat)
        }
        GameModeKind::Captures => derive_captures_posture(ctx, allocation, primary, primary_threat),
        GameModeKind::CaptureTheFlag => {
            derive_ctf_posture(ctx, allocation, primary, primary_threat)
        }
        GameModeKind::BallsOnParade => derive_balls_on_parade_posture(ctx, allocation, primary),
    }
}

fn derive_combat_posture<W: BotWorldView + ?Sized>(
    ctx: &AllocationCtx<'_, W>,
    allocation: &TacticalAllocation,
    primary: SquadTask,
) -> StrategicPosture {
    let center_atk = allocation.assignments.iter().find(|a| {
        a.slot == SquadSlot::VanguardCenter && a.task.kind == SquadTaskKind::AttackCluster
    });
    let flank_atk = allocation.assignments.iter().find(|a| {
        a.slot == SquadSlot::VanguardFlank
            && a.task.kind == SquadTaskKind::AttackCluster
            && a.task.key.cluster_sub_axis() == Some(CLUSTER_AXIS_FLANK)
    });
    if let (Some(c), Some(f)) = (center_atk, flank_atk) {
        let center_goal = ctx.terrain.choose_vanguard_anchor(
            ctx.snapshot.army_center,
            c.task.goal_pos,
            MAX_ADVANCE_STEP_WU,
            ctx.influence,
        );
        let scout_goal = allocation
            .assignments
            .iter()
            .find(|a| {
                a.slot == SquadSlot::VanguardScout
                    && a.task.kind == SquadTaskKind::AttackCluster
                    && a.task.key.cluster_sub_axis() == Some(CLUSTER_AXIS_SCOUT)
            })
            .map(|a| a.task.goal_pos);
        return StrategicPosture::FlankAttack {
            center_goal,
            flank_goal: f.task.goal_pos,
            scout_goal,
            threat_pos: c.task.facing_pos,
        };
    }

    let perch_asg = allocation
        .assignments
        .iter()
        .find(|a| a.task.kind == SquadTaskKind::PerchOverwatch);
    let screen_asg = allocation
        .assignments
        .iter()
        .find(|a| a.task.kind == SquadTaskKind::ScreenBetween);
    if let Some(p) = perch_asg
        && (screen_asg.is_some()
            || (ctx.snapshot.friendly_vanguard.is_empty()
                && primary.kind == SquadTaskKind::PerchOverwatch))
    {
        let screen_pos = screen_asg.map_or(p.task.goal_pos, |s| s.task.goal_pos);
        return StrategicPosture::PokeAndScreen {
            perch_pos: p.task.goal_pos,
            screen_pos,
            threat_pos: p.task.facing_pos,
        };
    }

    match primary.kind {
        SquadTaskKind::StageHighGround | SquadTaskKind::RetreatSafe => {
            StrategicPosture::HoldHighGround {
                anchor_pos: primary.goal_pos,
                threat_pos: primary.facing_pos,
            }
        }
        _ => StrategicPosture::Advance {
            target_pos: primary.goal_pos,
        },
    }
}

fn derive_hill_posture<W: BotWorldView + ?Sized>(
    ctx: &AllocationCtx<'_, W>,
    allocation: &TacticalAllocation,
    primary: SquadTask,
    primary_threat: (i32, i32),
    is_lmoth: bool,
) -> StrategicPosture {
    let radius = if is_lmoth {
        LMOTH_CAPTURE_RADIUS
    } else {
        KOTH_CAPTURE_RADIUS
    };
    let hill_opt = allocation
        .candidates
        .iter()
        .find(|t| t.kind == SquadTaskKind::HoldZone)
        .map(|t| t.goal_pos);
    let Some(hill_pos) = hill_opt else {
        return derive_combat_posture(ctx, allocation, primary);
    };

    let lmoth_endgame = is_lmoth
        && (ctx.world.game_type() == GAME_TYPE_LAST_MAN_ON_THE_HILL
            && (is_lmoth_endgame_override_view(ctx.world, ctx.bot_team, ctx.snapshot.army_center)
                || match ctx.world.game_state() {
                    2 => ctx.world.game_timer() <= LMOTH_ENDGAME_TICKS,
                    1 | 3 | 4 => true,
                    _ => false,
                }));

    if lmoth_endgame {
        let threat_pos = nearest_enemy_position(ctx.snapshot, hill_pos).unwrap_or(primary_threat);
        return StrategicPosture::CommitHill {
            hill_pos,
            capture_radius: radius,
            threat_pos,
        };
    }

    match primary.kind {
        SquadTaskKind::HoldZone => StrategicPosture::ControlHill {
            hill_pos: primary.goal_pos,
            capture_radius: radius,
            threat_pos: primary.facing_pos,
        },
        SquadTaskKind::StageHighGround | SquadTaskKind::RetreatSafe => {
            StrategicPosture::StageOutsideHill {
                hill_pos,
                stage_pos: primary.goal_pos,
                capture_radius: radius,
            }
        }
        _ => derive_combat_posture(ctx, allocation, primary),
    }
}

fn derive_territories_posture<W: BotWorldView + ?Sized>(
    ctx: &AllocationCtx<'_, W>,
    allocation: &TacticalAllocation,
    primary: SquadTask,
    primary_threat: (i32, i32),
) -> StrategicPosture {
    let mut held_flags = Vec::new();
    let mut unheld_flags = Vec::new();
    for idx in 0..ctx.world.objective_flag_count() {
        let Some(flag) = ctx.world.objective_flag(idx) else {
            continue;
        };
        if is_team_allied(ctx.world, ctx.bot_team, flag.holder_team) {
            held_flags.push(flag.position);
        } else {
            unheld_flags.push(flag.position);
        }
    }
    let total = held_flags.len() + unheld_flags.len();
    if total == 0 {
        return derive_combat_posture(ctx, allocation, primary);
    }

    let majority = total / 2 + 1;
    let defending_majority = held_flags.len() >= majority || unheld_flags.is_empty();
    let (primary_flag, secondary_flag) = if defending_majority {
        held_flags.sort_by_key(|&pos| {
            nearest_enemy_position(ctx.snapshot, pos).map_or_else(
                || {
                    distance2d(
                        pos.0 - ctx.snapshot.army_center.0,
                        pos.1 - ctx.snapshot.army_center.1,
                    )
                },
                |ep| distance2d(pos.0 - ep.0, pos.1 - ep.1),
            )
        });
        let p = held_flags[0];
        let s = (held_flags.len() >= 2 && ctx.snapshot.friendly_vanguard.len() >= 4)
            .then(|| held_flags[1]);
        (p, s)
    } else {
        unheld_flags.sort_by_key(|&pos| {
            distance2d(
                pos.0 - ctx.snapshot.army_center.0,
                pos.1 - ctx.snapshot.army_center.1,
            )
        });
        let p = unheld_flags[0];
        let s = (unheld_flags.len() >= 2 && ctx.snapshot.friendly_vanguard.len() >= 4)
            .then(|| unheld_flags[1]);
        (p, s)
    };
    let threat_pos = nearest_enemy_position(ctx.snapshot, primary_flag).unwrap_or(primary_threat);

    StrategicPosture::ControlTerritories {
        primary_flag,
        secondary_flag,
        capture_radius: LMOTH_CAPTURE_RADIUS,
        defending_majority,
        threat_pos,
    }
}

fn derive_rally_posture<W: BotWorldView + ?Sized>(
    ctx: &AllocationCtx<'_, W>,
    allocation: &TacticalAllocation,
    primary: SquadTask,
) -> StrategicPosture {
    let fetch_flags: Vec<&SquadTask> = allocation
        .candidates
        .iter()
        .filter(|t| t.kind == SquadTaskKind::FetchObject)
        .collect();
    let Some(&first) = fetch_flags.first() else {
        return derive_combat_posture(ctx, allocation, primary);
    };
    let secondary_flag = fetch_flags.get(1).map(|t| t.goal_pos);
    let screen_pos = allocation
        .candidates
        .iter()
        .find(|t| t.kind == SquadTaskKind::HoldZone)
        .or_else(|| {
            allocation
                .candidates
                .iter()
                .find(|t| t.kind == SquadTaskKind::ScreenBetween)
        })
        .map_or(first.goal_pos, |t| t.goal_pos);

    StrategicPosture::RallyFlags {
        primary_flag: first.goal_pos,
        secondary_flag,
        screen_pos,
        threat_pos: first.facing_pos,
    }
}

fn derive_stampede_posture<W: BotWorldView + ?Sized>(
    ctx: &AllocationCtx<'_, W>,
    allocation: &TacticalAllocation,
    primary: SquadTask,
) -> StrategicPosture {
    let Some(escort) = allocation
        .candidates
        .iter()
        .find(|t| t.kind == SquadTaskKind::EscortTarget)
    else {
        return derive_combat_posture(ctx, allocation, primary);
    };
    let screen_pos = allocation
        .candidates
        .iter()
        .find(|t| t.kind == SquadTaskKind::ScreenBetween)
        .map_or(escort.goal_pos, |t| t.goal_pos);

    StrategicPosture::EscortStampede {
        goal_flag: escort.goal_pos,
        escort_pos: screen_pos,
        capture_radius: STAMPEDE_CAPTURE_RADIUS,
        threat_pos: escort.facing_pos,
    }
}

fn derive_hunting_posture<W: BotWorldView + ?Sized>(
    ctx: &AllocationCtx<'_, W>,
    allocation: &TacticalAllocation,
    primary: SquadTask,
) -> StrategicPosture {
    let prey_task = allocation
        .assignments
        .iter()
        .map(|a| a.task)
        .find(|t| t.kind == SquadTaskKind::AttackCluster && t.target_team.is_none())
        .or_else(|| {
            allocation
                .candidates
                .iter()
                .copied()
                .find(|t| t.kind == SquadTaskKind::AttackCluster && t.target_team.is_none())
        });
    let Some(prey) = prey_task else {
        return derive_combat_posture(ctx, allocation, primary);
    };
    let close_hunter = ctx
        .snapshot
        .enemy_clusters
        .iter()
        .filter(|c| c.team >= 0)
        .filter_map(|c| {
            let d = distance2d(
                c.center.0 - ctx.snapshot.army_center.0,
                c.center.1 - ctx.snapshot.army_center.1,
            );
            (d <= 6 * WORLD_UNITS_PER_CELL).then_some((d, c.center))
        })
        .min_by_key(|&(d, _)| d)
        .map(|(_, pos)| pos);

    StrategicPosture::HuntPrey {
        prey_pos: prey.goal_pos,
        threat_pos: close_hunter.unwrap_or(prey.goal_pos),
    }
}

fn derive_assassin_posture<W: BotWorldView + ?Sized>(
    ctx: &AllocationCtx<'_, W>,
    allocation: &TacticalAllocation,
    primary: SquadTask,
    primary_threat: (i32, i32),
) -> StrategicPosture {
    let enemy_vip_pos = allocation
        .candidates
        .iter()
        .find(|t| {
            t.kind == SquadTaskKind::AttackCluster
                && t.key.cluster_sub_axis() == Some(CLUSTER_AXIS_VIP)
        })
        .map(|t| t.goal_pos)
        .unwrap_or(primary.goal_pos);
    let vip_safe_task = allocation
        .assignments
        .iter()
        .find(|a| a.slot == SquadSlot::VipSelf)
        .map(|a| a.task)
        .or_else(|| {
            allocation
                .candidates
                .iter()
                .copied()
                .find(|t| t.key == TaskKey::new(SquadTaskKind::RetreatSafe, 0x0f00))
        });
    let (vip_safe_pos, threat_pos) = vip_safe_task
        .map_or((ctx.snapshot.army_center, primary_threat), |t| {
            (t.goal_pos, t.facing_pos)
        });

    StrategicPosture::AssassinHunt {
        enemy_vip_pos,
        vip_safe_pos,
        threat_pos,
    }
}

fn derive_steal_the_bacon_posture<W: BotWorldView + ?Sized>(
    ctx: &AllocationCtx<'_, W>,
    allocation: &TacticalAllocation,
    primary: SquadTask,
    primary_threat: (i32, i32),
) -> StrategicPosture {
    let mut best_ball: Option<(i64, ObjectiveFlagView)> = None;
    for idx in 0..ctx.world.objective_flag_count() {
        let Some(flag) = ctx.world.objective_flag(idx) else {
            continue;
        };
        let ball_bonus = if flag.is_movable_ball { 100_000i64 } else { 0 };
        let held_bonus = if flag.holder_team == ctx.bot_team {
            2_000i64
        } else {
            0
        };
        let dist = distance2d(
            flag.position.0 - ctx.snapshot.army_center.0,
            flag.position.1 - ctx.snapshot.army_center.1,
        );
        let score = ball_bonus + held_bonus - i64::from(dist);
        if best_ball.is_none_or(|(b, _)| score > b) {
            best_ball = Some((score, flag));
        }
    }
    let Some((_, ball)) = best_ball else {
        return derive_combat_posture(ctx, allocation, primary);
    };

    let ball_pos = ball.position;
    let ball_object = (ball.object_index >= 0 && ball.object_identifier != 0)
        .then_some((ball.object_index, ball.object_identifier));
    let we_hold = is_team_allied(ctx.world, ctx.bot_team, ball.holder_team);
    let endgame = match ctx.world.game_state() {
        2 => ctx.world.game_timer() <= LMOTH_ENDGAME_TICKS,
        1 | 3 | 4 => true,
        _ => false,
    };
    let threat_pos = nearest_enemy_position(ctx.snapshot, ball_pos).unwrap_or(primary_threat);

    let keep_away_pos = if we_hold {
        allocation
            .candidates
            .iter()
            .find(|t| t.kind == SquadTaskKind::HoldZone)
            .map_or(ball_pos, |t| t.goal_pos)
    } else {
        ball_pos
    };
    let escort_pos = if we_hold {
        allocation
            .candidates
            .iter()
            .find(|t| t.kind == SquadTaskKind::EscortTarget)
            .map_or(ball_pos, |t| t.goal_pos)
    } else if ball.holder_team < 0 {
        allocation
            .candidates
            .iter()
            .find(|t| t.kind == SquadTaskKind::ScreenBetween)
            .map_or(ball_pos, |t| t.goal_pos)
    } else if primary.kind == SquadTaskKind::StageHighGround && !endgame {
        primary.goal_pos
    } else {
        ball_pos
    };

    StrategicPosture::StealTheBacon {
        ball_pos,
        ball_object,
        holder_team: ball.holder_team,
        we_hold,
        escort_pos,
        keep_away_pos,
        endgame,
        threat_pos,
    }
}

fn derive_captures_posture<W: BotWorldView + ?Sized>(
    ctx: &AllocationCtx<'_, W>,
    allocation: &TacticalAllocation,
    primary: SquadTask,
    _primary_threat: (i32, i32),
) -> StrategicPosture {
    let Some(hold) = allocation
        .candidates
        .iter()
        .find(|t| t.kind == SquadTaskKind::HoldZone)
    else {
        return derive_combat_posture(ctx, allocation, primary);
    };

    let goal_center = ctx
        .world
        .goal_zone_for_team(ctx.bot_team)
        .map_or(hold.goal_pos, |z| {
            (
                ((i64::from(z[0]) + i64::from(z[2])) / 2) as i32,
                ((i64::from(z[1]) + i64::from(z[3])) / 2) as i32,
            )
        });
    let best_fetch = allocation
        .candidates
        .iter()
        .filter(|t| t.kind == SquadTaskKind::FetchObject)
        .max_by_key(|t| (t.pickup_object.is_some(), t.base_urgency));
    let carried_ball_pos = friendly_held_movable_ball_positions(ctx.world, ctx.bot_team)
        .into_iter()
        .find(|&bp| {
            ctx.world
                .goal_zone_for_team(ctx.bot_team)
                .is_none_or(|z| !point_in_goal_zone(bp, z))
        });

    StrategicPosture::CaptureBalls {
        goal_center,
        pickup_ball_pos: best_fetch.map(|t| t.goal_pos),
        pickup_ball_object: best_fetch.and_then(|t| t.pickup_object),
        carried_ball_pos,
        defend_pos: hold.goal_pos,
        threat_pos: hold.facing_pos,
    }
}

fn derive_ctf_posture<W: BotWorldView + ?Sized>(
    ctx: &AllocationCtx<'_, W>,
    allocation: &TacticalAllocation,
    primary: SquadTask,
    primary_threat: (i32, i32),
) -> StrategicPosture {
    let mut home_flag = None;
    for idx in 0..ctx.world.objective_flag_count() {
        let Some(flag) = ctx.world.objective_flag(idx) else {
            continue;
        };
        let orig_ours = is_team_allied(ctx.world, ctx.bot_team, flag.original_team);
        let held_ours = is_team_allied(ctx.world, ctx.bot_team, flag.holder_team);
        if orig_ours || (flag.original_team < 0 && held_ours) {
            home_flag = Some(flag.position);
            break;
        }
    }
    let hold_task = allocation
        .candidates
        .iter()
        .find(|t| t.kind == SquadTaskKind::HoldZone);
    let attack_task = allocation
        .assignments
        .iter()
        .filter(|a| a.task.kind == SquadTaskKind::FetchObject)
        .max_by_key(|a| a.utility_score)
        .map(|a| a.task)
        .or_else(|| {
            allocation
                .candidates
                .iter()
                .filter(|t| t.kind == SquadTaskKind::FetchObject)
                .max_by_key(|t| {
                    let dist = distance2d(
                        t.goal_pos.0 - ctx.snapshot.army_center.0,
                        t.goal_pos.1 - ctx.snapshot.army_center.1,
                    );
                    t.base_urgency * 32 - dist
                })
                .copied()
        });
    if home_flag.is_none() && hold_task.is_none() && attack_task.is_none() {
        return derive_combat_posture(ctx, allocation, primary);
    }

    let home_under_threat = hold_task.is_some_and(|t| t.forbid_kiting_exit);
    let defense_pos = hold_task.map_or_else(
        || attack_task.map_or(primary_threat, |t| t.goal_pos),
        |t| t.goal_pos,
    );
    let threat_pos = if home_under_threat {
        hold_task.map_or(primary_threat, |t| t.facing_pos)
    } else {
        attack_task
            .or(hold_task.copied())
            .map_or(primary_threat, |t| t.facing_pos)
    };

    StrategicPosture::CaptureTheFlag {
        home_flag,
        attack_flag: attack_task.map(|t| t.goal_pos),
        home_under_threat,
        defense_pos,
        threat_pos,
    }
}

fn derive_balls_on_parade_posture<W: BotWorldView + ?Sized>(
    ctx: &AllocationCtx<'_, W>,
    allocation: &TacticalAllocation,
    primary: SquadTask,
) -> StrategicPosture {
    let Some(hold) = allocation
        .candidates
        .iter()
        .find(|t| t.kind == SquadTaskKind::HoldZone)
    else {
        return derive_combat_posture(ctx, allocation, primary);
    };

    let home_center = ctx
        .world
        .goal_zone_for_team(ctx.bot_team)
        .map_or(hold.goal_pos, |z| {
            (
                ((i64::from(z[0]) + i64::from(z[2])) / 2) as i32,
                ((i64::from(z[1]) + i64::from(z[3])) / 2) as i32,
            )
        });

    let our_goal_zone = ctx.world.goal_zone_for_team(ctx.bot_team);
    let mut our_ball_keys = Vec::new();
    let any_orig = (0..ctx.world.objective_flag_count())
        .filter_map(|i| ctx.world.objective_flag(i))
        .any(|b| b.original_team >= 0);
    for idx in 0..ctx.world.objective_flag_count() {
        let Some(b) = ctx.world.objective_flag(idx) else {
            continue;
        };
        let is_ours = if any_orig {
            is_team_allied(ctx.world, ctx.bot_team, b.original_team)
        } else {
            our_goal_zone.is_some_and(|z| point_in_goal_zone(b.position, z))
                || is_team_allied(ctx.world, ctx.bot_team, b.holder_team)
        };
        if is_ours {
            our_ball_keys.push((b.object_identifier, idx));
        }
    }
    let is_home_ball_key = |key: TaskKey| -> bool {
        our_ball_keys
            .iter()
            .any(|&(oid, idx)| TaskKey::for_object(key.kind, oid, idx) == key)
    };

    let mut home_recovery_pos = None;
    let mut home_recovery_object = None;
    let mut carried_home_ball_pos = None;
    let mut raid_ball_pos = None;
    let mut raid_ball_object = None;
    let mut carried_enemy_ball_pos = None;

    let mut fetches: Vec<&SquadTask> = allocation
        .candidates
        .iter()
        .filter(|t| t.kind == SquadTaskKind::FetchObject)
        .collect();
    fetches.sort_by_key(|t| std::cmp::Reverse(t.base_urgency));

    for &f in &fetches {
        if is_home_ball_key(f.key) {
            if home_recovery_pos.is_none() {
                home_recovery_pos = Some(f.goal_pos);
                home_recovery_object = f.pickup_object;
            }
        } else if raid_ball_pos.is_none() {
            raid_ball_pos = Some(f.goal_pos);
            raid_ball_object = f.pickup_object;
        }
    }
    for e in allocation
        .candidates
        .iter()
        .filter(|t| t.kind == SquadTaskKind::EscortTarget)
    {
        if is_home_ball_key(e.key) {
            if carried_home_ball_pos.is_none() {
                carried_home_ball_pos = Some(e.goal_pos);
            }
        } else if carried_enemy_ball_pos.is_none() {
            carried_enemy_ball_pos = Some(e.goal_pos);
        }
    }

    StrategicPosture::BallsOnParade {
        home_center,
        home_recovery_pos,
        home_recovery_object,
        carried_home_ball_pos,
        raid_ball_pos,
        raid_ball_object,
        carried_enemy_ball_pos,
        carry_away_pos: home_center,
        home_under_threat: hold.forbid_kiting_exit,
        defense_pos: hold.goal_pos,
        threat_pos: hold.facing_pos,
    }
}

pub(super) fn synthesize_assignments_from_posture<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    params: &BotParams,
    snapshot: &WorldSnapshot,
    posture: StrategicPosture,
) -> Vec<AssignedSquadTask> {
    let mut out = Vec::new();
    let r3 = 3 * WORLD_UNITS_PER_CELL;
    let mk = |key, goal, face, rad, tight, pick| {
        SquadTask::new(key, goal, face, rad, 800, 800)
            .with_assignees(0, 8)
            .with_ring(tight, false)
            .with_pickup(pick)
    };
    let mkg = |kind, id, goal, face, rad, tight, pick| {
        mk(TaskKey::new(kind, id), goal, face, rad, tight, pick)
    };
    let push =
        |out: &mut Vec<AssignedSquadTask>, slot, role, indices: &[usize], task: SquadTask, u| {
            if indices.is_empty() {
                return;
            }
            let lookahead = LookaheadOutcome {
                travel_ticks: 0,
                projected_pos: task.goal_pos,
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
            out.push(AssignedSquadTask {
                slot,
                role,
                unit_indices: indices.to_vec(),
                task,
                lookahead,
                utility_score: u,
            });
        };

    let mut van_split = false;
    let (van_task, perch_opt) = match posture {
        StrategicPosture::Advance { target_pos } => (
            mkg(
                SquadTaskKind::AttackCluster,
                1,
                target_pos,
                target_pos,
                r3,
                false,
                None,
            ),
            None,
        ),
        StrategicPosture::FlankAttack {
            center_goal,
            flank_goal,
            scout_goal,
            threat_pos,
        } => {
            van_split = true;
            let mut ord = snapshot.friendly_vanguard.clone();
            if let Some(sg) = scout_goal
                && ord.len() >= 4
                && let Some(pos) = ord
                    .iter()
                    .enumerate()
                    .max_by_key(|&(_, &idx)| {
                        let p = roles.unit_profile(world, idx);
                        (
                            p.base_speed,
                            -p.unit_weight,
                            -i32::from(world.unit(idx).map_or(0, |u| u.id) as i16),
                        )
                    })
                    .map(|(p, _)| p)
            {
                let sk =
                    TaskKey::for_cluster(SquadTaskKind::AttackCluster, 1, 0, CLUSTER_AXIS_SCOUT);
                push(
                    &mut out,
                    SquadSlot::VanguardScout,
                    UnitRole::MeleeVanguard,
                    &[ord.remove(pos)],
                    mk(sk, sg, threat_pos, r3, false, None),
                    820,
                );
            }
            ord.sort_by_key(|&idx| world.unit(idx).map_or(0, |u| u.position.0 + u.position.1));
            let ct = mkg(
                SquadTaskKind::StageHighGround,
                1,
                center_goal,
                threat_pos,
                r3,
                false,
                None,
            );
            if ord.len() >= 2 {
                let fc = ((ord.len() * params.flank_wing_pct.clamp(20, 50) as usize) / 100)
                    .max(1)
                    .min(ord.len() - 1);
                let fk =
                    TaskKey::for_cluster(SquadTaskKind::AttackCluster, 1, 0, CLUSTER_AXIS_FLANK);
                push(
                    &mut out,
                    SquadSlot::VanguardCenter,
                    UnitRole::MeleeVanguard,
                    &ord[..ord.len() - fc],
                    ct,
                    850,
                );
                push(
                    &mut out,
                    SquadSlot::VanguardFlank,
                    UnitRole::MeleeVanguard,
                    &ord[ord.len() - fc..],
                    mk(fk, flank_goal, threat_pos, r3, false, None),
                    830,
                );
            } else {
                push(
                    &mut out,
                    SquadSlot::VanguardCenter,
                    UnitRole::MeleeVanguard,
                    &ord,
                    ct,
                    850,
                );
            }
            (ct, None)
        }
        StrategicPosture::PokeAndScreen {
            perch_pos,
            screen_pos,
            threat_pos,
        } => (
            mkg(
                SquadTaskKind::ScreenBetween,
                1,
                screen_pos,
                threat_pos,
                r3,
                false,
                None,
            ),
            Some(mkg(
                SquadTaskKind::PerchOverwatch,
                2,
                perch_pos,
                threat_pos,
                r3,
                false,
                None,
            )),
        ),
        StrategicPosture::HoldHighGround {
            anchor_pos,
            threat_pos,
        } => (
            mkg(
                SquadTaskKind::StageHighGround,
                1,
                anchor_pos,
                threat_pos,
                r3,
                false,
                None,
            ),
            None,
        ),
        StrategicPosture::ControlHill {
            hill_pos,
            capture_radius,
            threat_pos,
        }
        | StrategicPosture::ControlTerritories {
            primary_flag: hill_pos,
            capture_radius,
            threat_pos,
            ..
        } => (
            mkg(
                SquadTaskKind::HoldZone,
                1,
                hill_pos,
                threat_pos,
                capture_radius,
                true,
                None,
            ),
            None,
        ),
        StrategicPosture::CommitHill {
            hill_pos,
            capture_radius,
            threat_pos,
        } => (
            SquadTask::new(
                TaskKey::new(SquadTaskKind::HoldZone, 1),
                hill_pos,
                threat_pos,
                capture_radius,
                1_000,
                800,
            )
            .with_assignees(0, 8)
            .with_ring(true, true),
            None,
        ),
        StrategicPosture::StageOutsideHill {
            hill_pos,
            stage_pos,
            ..
        } => (
            mkg(
                SquadTaskKind::StageHighGround,
                1,
                stage_pos,
                hill_pos,
                r3,
                false,
                None,
            ),
            None,
        ),
        StrategicPosture::RallyFlags {
            primary_flag,
            threat_pos,
            ..
        } => (
            mkg(
                SquadTaskKind::FetchObject,
                1,
                primary_flag,
                threat_pos,
                r3,
                true,
                None,
            ),
            None,
        ),
        StrategicPosture::EscortStampede {
            goal_flag,
            capture_radius,
            threat_pos,
            ..
        } => (
            mkg(
                SquadTaskKind::EscortTarget,
                1,
                goal_flag,
                threat_pos,
                capture_radius,
                true,
                None,
            ),
            None,
        ),
        StrategicPosture::HuntPrey {
            prey_pos,
            threat_pos,
        } => (
            mkg(
                SquadTaskKind::AttackCluster,
                1,
                prey_pos,
                threat_pos,
                r3,
                false,
                None,
            ),
            None,
        ),
        StrategicPosture::StealTheBacon {
            ball_pos,
            ball_object,
            escort_pos,
            we_hold,
            threat_pos,
            ..
        } => {
            let (k, g, pick) = if we_hold {
                (SquadTaskKind::EscortTarget, escort_pos, None)
            } else {
                (SquadTaskKind::FetchObject, ball_pos, ball_object)
            };
            (mkg(k, 1, g, threat_pos, r3, !we_hold, pick), None)
        }
        StrategicPosture::CaptureBalls {
            defend_pos,
            pickup_ball_pos,
            pickup_ball_object,
            threat_pos,
            ..
        } => (
            mkg(
                SquadTaskKind::FetchObject,
                1,
                pickup_ball_pos.unwrap_or(defend_pos),
                threat_pos,
                r3,
                true,
                pickup_ball_object,
            ),
            None,
        ),
        StrategicPosture::AssassinHunt {
            enemy_vip_pos,
            vip_safe_pos,
            threat_pos,
        } => {
            push(
                &mut out,
                SquadSlot::VipSelf,
                UnitRole::MeleeVanguard,
                &snapshot.friendly_vips,
                mkg(
                    SquadTaskKind::RetreatSafe,
                    0x0f00,
                    vip_safe_pos,
                    threat_pos,
                    r3,
                    false,
                    None,
                ),
                950,
            );
            (
                mkg(
                    SquadTaskKind::AttackCluster,
                    1,
                    enemy_vip_pos,
                    enemy_vip_pos,
                    r3,
                    false,
                    None,
                ),
                None,
            )
        }
        StrategicPosture::CaptureTheFlag {
            defense_pos,
            attack_flag,
            home_under_threat,
            threat_pos,
            ..
        } => {
            let (k, g) = if home_under_threat {
                (SquadTaskKind::HoldZone, defense_pos)
            } else {
                (
                    SquadTaskKind::FetchObject,
                    attack_flag.unwrap_or(defense_pos),
                )
            };
            (mkg(k, 1, g, threat_pos, r3, true, None), None)
        }
        StrategicPosture::BallsOnParade {
            defense_pos,
            threat_pos,
            ..
        } => (
            mkg(
                SquadTaskKind::HoldZone,
                1,
                defense_pos,
                threat_pos,
                r3,
                true,
                None,
            ),
            None,
        ),
    };

    if !van_split {
        push(
            &mut out,
            SquadSlot::VanguardCenter,
            UnitRole::MeleeVanguard,
            &snapshot.friendly_vanguard,
            van_task,
            850,
        );
    }
    let rt = perch_opt.unwrap_or(van_task);
    push(
        &mut out,
        SquadSlot::RangedMain,
        UnitRole::RangedDirect,
        &snapshot.friendly_ranged,
        rt,
        800,
    );
    push(
        &mut out,
        SquadSlot::ArtilleryMain,
        UnitRole::ExplosiveArtillery,
        &snapshot.friendly_artillery,
        rt,
        790,
    );
    push(
        &mut out,
        SquadSlot::HealerSupport,
        UnitRole::HealerSupport,
        &snapshot.friendly_healers,
        van_task,
        770,
    );
    let dt = if van_split {
        mkg(
            SquadTaskKind::AttackCluster,
            5,
            van_task.facing_pos,
            van_task.facing_pos,
            r3,
            false,
            None,
        )
    } else {
        van_task
    };
    push(
        &mut out,
        SquadSlot::DetonatorStrike,
        UnitRole::Detonator,
        &snapshot.friendly_detonators,
        dt,
        760,
    );
    out
}
