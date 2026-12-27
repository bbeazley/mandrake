use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_sim::engine_move::distance2d;

use super::snapshot::{WorldSnapshot, is_healthy_unengaged_human_cluster};
use super::tasks::{SquadGroup, SquadTask, SquadTaskKind};
use super::{
    EnemyCluster, GAME_TYPE_HUNTING, GAME_TYPE_KING_OF_THE_HILL, GAME_TYPE_LAST_MAN_ON_THE_HILL,
};
use crate::params::BotParams;
use crate::plan::{
    FFA_CLASH_PAIR_DIST_WU, FFA_CLASH_VALUE_LOSS_MIN, GamePlan, we_hold_any_objective_flag,
};
use crate::roles::{MELEE_RANGE_THRESHOLD_WU, NORMAL_DAMAGE_MODIFIER, RoleCache, UnitRole};
use crate::terrain::{InfluenceGrid, MediaDepth, TILE_WORLD_UNITS, TerrainGrid};
use crate::world::BotWorldView;

pub const LOOKAHEAD_HORIZON_TICKS: i32 = 120;

const MELEE_ENGAGE_RADIUS_WU: i32 = 3 * WORLD_UNITS_PER_CELL;

pub struct LookaheadCtx<'a, W: BotWorldView + ?Sized> {
    pub world: &'a W,
    pub tick: u32,
    pub bot_team: i16,
    pub params: &'a BotParams,
    pub snapshot: &'a WorldSnapshot,
    pub terrain: &'a TerrainGrid,
    pub influence: &'a InfluenceGrid,
    pub roles: &'a mut RoleCache,
    pub game_plan: Option<&'a GamePlan>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LookaheadOutcome {
    pub travel_ticks: i32,
    pub projected_pos: (i32, i32),
    pub projected_elev_delta: i32,
    pub has_clear_los: bool,
    pub target_is_wet_for_explosives: bool,
    pub expected_damage_dealt: i32,
    pub expected_damage_taken: i32,
    pub unreturned_poke_penalty: i32,
    pub aoe_and_choke_penalty: i32,
    pub wet_dud_penalty: i32,
    pub ffa_crossfire_penalty: i32,
    pub third_party_bonus: i32,
    pub ffa_exposure_penalty: i32,
    pub net_trade_score: i32,
}

struct OutgoingEval {
    damage_dealt: i32,
    has_clear_los: bool,
    elev_delta: i32,
    target_wet: bool,
    wet_dud_penalty: i32,
}

struct IncomingEval {
    total_damage_taken: i32,
    ranged_damage_taken: i32,
}

pub fn evaluate_squad_task_lookahead_view<W: BotWorldView + ?Sized>(
    ctx: &mut LookaheadCtx<'_, W>,
    squad: &SquadGroup,
    task: &SquadTask,
) -> LookaheadOutcome {
    let (travel_ticks, projected_pos, climb_z, min_passable) =
        compute_travel_and_projection(ctx.terrain, squad, task.goal_pos);

    let proj_z = sample_elevation(ctx.world, ctx.terrain, projected_pos);
    let outgoing = evaluate_outgoing_damage(ctx, squad, task, travel_ticks, projected_pos, proj_z);
    let incoming = evaluate_incoming_damage(ctx, squad, travel_ticks, projected_pos, proj_z);

    let unreturned_poke_penalty = compute_unreturned_poke_penalty(
        ctx,
        squad,
        task,
        (travel_ticks, projected_pos),
        (outgoing.damage_dealt, incoming.ranged_damage_taken),
    );
    let aoe_and_choke_penalty =
        compute_aoe_and_choke_penalty(ctx, squad, task, projected_pos, climb_z, min_passable);
    let (ffa_crossfire_penalty, third_party_bonus) =
        compute_ffa_crossfire_and_opportunity(ctx, task, projected_pos);
    let ffa_exposure_penalty = ffa_crossfire_penalty.saturating_sub(third_party_bonus);

    let net_trade_score = outgoing
        .damage_dealt
        .saturating_sub(incoming.total_damage_taken)
        .saturating_sub(unreturned_poke_penalty)
        .saturating_sub(aoe_and_choke_penalty)
        .saturating_sub(ffa_exposure_penalty)
        .saturating_sub(outgoing.wet_dud_penalty);

    LookaheadOutcome {
        travel_ticks,
        projected_pos,
        projected_elev_delta: outgoing.elev_delta,
        has_clear_los: outgoing.has_clear_los,
        target_is_wet_for_explosives: outgoing.target_wet,
        expected_damage_dealt: outgoing.damage_dealt,
        expected_damage_taken: incoming.total_damage_taken,
        unreturned_poke_penalty,
        aoe_and_choke_penalty,
        wet_dud_penalty: outgoing.wet_dud_penalty,
        ffa_crossfire_penalty,
        third_party_bonus,
        ffa_exposure_penalty,
        net_trade_score,
    }
}

fn sample_elevation<W: BotWorldView + ?Sized>(
    world: &W,
    terrain: &TerrainGrid,
    pos: (i32, i32),
) -> i32 {
    if world.has_terrain_heights() {
        world.sample_ground_z(pos)
    } else {
        terrain.tile_at_world(pos.0, pos.1).mean_z
    }
}

fn is_pos_wet_for_explosives<W: BotWorldView + ?Sized>(
    world: &W,
    terrain: &TerrainGrid,
    pos: (i32, i32),
) -> bool {
    world.is_point_wet_for_explosives(pos)
        || (world.has_terrain_cells()
            && terrain.tile_at_world(pos.0, pos.1).media != MediaDepth::Dry)
}

fn compute_travel_and_projection(
    terrain: &TerrainGrid,
    squad: &SquadGroup,
    goal_pos: (i32, i32),
) -> (i32, (i32, i32), i32, u16) {
    let dx = goal_pos.0 - squad.center.0;
    let dy = goal_pos.1 - squad.center.1;
    let dist = distance2d(dx, dy);
    let (climb_z, min_passable) = terrain.corridor_approach_penalty(squad.center, goal_pos);
    if dist == 0 {
        return (0, goal_pos, climb_z, min_passable);
    }

    let steps = (dist / (TILE_WORLD_UNITS / 2)).clamp(1, 16);
    let mut shallow_samples = 0i32;
    let mut deep_samples = 0i32;
    for i in 0..=steps {
        let sx = squad.center.0 + ((i64::from(dx) * i64::from(i)) / i64::from(steps)) as i32;
        let sy = squad.center.1 + ((i64::from(dy) * i64::from(i)) / i64::from(steps)) as i32;
        match terrain.tile_at_world(sx, sy).media {
            MediaDepth::Dry => {}
            MediaDepth::Shallow => shallow_samples += 1,
            MediaDepth::Deep => deep_samples += 1,
        }
    }
    let sample_count = steps + 1;

    let pass_pen = if min_passable < 900 {
        ((900 - i32::from(min_passable)) * 420) / 900
    } else {
        0
    };
    let slope_pen = if climb_z > 0 {
        ((climb_z * 240) / dist.max(WORLD_UNITS_PER_CELL)).clamp(0, 340)
    } else {
        0
    };
    let media_pen = ((shallow_samples * 250 + deep_samples * 650) / sample_count).clamp(0, 650);

    let eff_permille = (1_000 - pass_pen - slope_pen - media_pen).clamp(200, 1_000);
    let base_speed = squad.mean_speed.max(8);
    let eff_speed = ((base_speed * eff_permille) / 1_000).max(2);
    let eff_dist = if min_passable < 450 {
        (dist * 140) / 100
    } else {
        dist
    };
    let travel_ticks = (eff_dist + eff_speed - 1) / eff_speed;

    let projected_pos = if travel_ticks <= LOOKAHEAD_HORIZON_TICKS {
        goal_pos
    } else {
        (
            squad.center.0
                + ((i64::from(dx) * i64::from(LOOKAHEAD_HORIZON_TICKS)) / i64::from(travel_ticks))
                    as i32,
            squad.center.1
                + ((i64::from(dy) * i64::from(LOOKAHEAD_HORIZON_TICKS)) / i64::from(travel_ticks))
                    as i32,
        )
    };

    (travel_ticks, projected_pos, climb_z, min_passable)
}

fn evaluate_outgoing_damage<W: BotWorldView + ?Sized>(
    ctx: &mut LookaheadCtx<'_, W>,
    squad: &SquadGroup,
    task: &SquadTask,
    travel_ticks: i32,
    projected_pos: (i32, i32),
    proj_z: i32,
) -> OutgoingEval {
    let ref_z = sample_elevation(ctx.world, ctx.terrain, task.facing_pos);
    let facing_wet = is_pos_wet_for_explosives(ctx.world, ctx.terrain, task.facing_pos);

    if squad.combat_value <= 0 || squad.unit_count == 0 {
        return OutgoingEval {
            damage_dealt: 0,
            has_clear_los: true,
            elev_delta: proj_z - ref_z,
            target_wet: facing_wet,
            wet_dud_penalty: 0,
        };
    }

    let is_ranged_squad = squad.max_range_wu > MELEE_RANGE_THRESHOLD_WU;
    if task.kind == SquadTaskKind::RetreatSafe && !is_ranged_squad {
        return OutgoingEval {
            damage_dealt: 0,
            has_clear_los: true,
            elev_delta: proj_z - ref_z,
            target_wet: facing_wet,
            wet_dud_penalty: 0,
        };
    }

    let strict_target_team = matches!(
        task.kind,
        SquadTaskKind::AttackCluster | SquadTaskKind::PerchOverwatch
    )
    .then_some(task.target_team)
    .flatten();

    let rep_attacker = squad.unit_indices.first().copied();
    let mut best_target_damage = 0i32;
    let mut reachable_enemy_pool = 0i32;
    let mut any_in_range = false;
    let mut any_clear_los = false;
    let mut best_elev_delta = proj_z - ref_z;
    let mut saw_wet_in_range = false;
    let mut saw_dry_valid_target = false;

    for idx in 0..ctx.world.unit_count() {
        let Some(enemy) = ctx.world.unit(idx) else {
            continue;
        };
        if !enemy.is_enemy_perceivable(ctx.world, ctx.bot_team) {
            continue;
        }
        if let Some(req_team) = strict_target_team
            && enemy.team != req_team
        {
            continue;
        }
        let e_prof = ctx.roles.unit_profile(ctx.world, idx);
        let e_val = enemy.combat_value(&e_prof);
        let ez = enemy
            .z
            .max(sample_elevation(ctx.world, ctx.terrain, enemy.position));
        let dz = proj_z - ez;

        let eff_max_range = if is_ranged_squad {
            (squad.max_range_wu + (dz / 2).clamp(-WORLD_UNITS_PER_CELL, 2 * WORLD_UNITS_PER_CELL))
                .max(MELEE_RANGE_THRESHOLD_WU)
        } else if squad.role == UnitRole::Detonator {
            squad.blast_radius_wu.max(3 * WORLD_UNITS_PER_CELL) + WORLD_UNITS_PER_CELL
        } else {
            MELEE_ENGAGE_RADIUS_WU
        };

        let d_proj = distance2d(
            enemy.position.0 - projected_pos.0,
            enemy.position.1 - projected_pos.1,
        );
        if d_proj > eff_max_range || (is_ranged_squad && d_proj < squad.min_range_wu) {
            continue;
        }
        any_in_range = true;

        if is_ranged_squad
            && ctx.params.enable_ballistic_los
            && !ctx.world.has_clear_ballistic_los(
                projected_pos,
                proj_z,
                enemy.position,
                ez,
                squad.high_arc,
            )
        {
            continue;
        }
        any_clear_los = true;

        let enemy_wet = is_pos_wet_for_explosives(ctx.world, ctx.terrain, enemy.position);
        if enemy_wet {
            saw_wet_in_range = true;
        }
        if ctx.params.enable_wet_dud_gate && enemy_wet && squad.duds_in_water_pct >= 100 {
            continue;
        }
        if !enemy_wet {
            saw_dry_valid_target = true;
        }

        let d_now = distance2d(
            enemy.position.0 - squad.center.0,
            enemy.position.1 - squad.center.1,
        );
        let active_ticks = if d_now <= eff_max_range {
            (LOOKAHEAD_HORIZON_TICKS - (travel_ticks.min(LOOKAHEAD_HORIZON_TICKS) / 2))
                .clamp(60, LOOKAHEAD_HORIZON_TICKS)
        } else {
            (LOOKAHEAD_HORIZON_TICKS - travel_ticks.min(90)).clamp(30, LOOKAHEAD_HORIZON_TICKS)
        };

        let recovery = squad.attack_recovery_ticks.clamp(12, 90);
        let volleys_x100 = ((active_ticks * 100) / recovery).clamp(50, 800);
        let per_volley_pct = match squad.role {
            UnitRole::MeleeVanguard => 7,
            UnitRole::RangedDirect => 9,
            UnitRole::ExplosiveArtillery => {
                let extra_splash = count_extra_enemies_in_blast(
                    ctx.snapshot,
                    enemy.position,
                    squad.blast_radius_wu.max(2 * WORLD_UNITS_PER_CELL),
                );
                (14 + extra_splash.min(4) as i32 * 6).min(38)
            }
            UnitRole::Detonator => 75,
            UnitRole::HealerSupport => 3,
        };

        let elev_mult_pct = 100 + ((dz * 25) / WORLD_UNITS_PER_CELL).clamp(-25, 35);
        let dmg_mod_pct = rep_attacker.map_or(100, |att_slot| {
            let raw_mod = i32::from(ctx.world.attack_damage_modifier(att_slot, idx));
            ((raw_mod * 100) / i32::from(NORMAL_DAMAGE_MODIFIER)).clamp(25, 200)
        });
        let dry_explosive_pct = if ctx.params.enable_wet_dud_gate && enemy_wet {
            (100 - squad.duds_in_water_pct).clamp(0, 100)
        } else {
            100
        };

        let raw_dmg = if squad.role == UnitRole::Detonator {
            let blast_rad = squad.blast_radius_wu.max(3 * WORLD_UNITS_PER_CELL);
            let splash_val: i32 = ctx
                .snapshot
                .enemy_points
                .iter()
                .filter(|&&(ep, _)| {
                    distance2d(ep.0 - enemy.position.0, ep.1 - enemy.position.1) <= blast_rad
                })
                .map(|&(_, v)| v)
                .sum();
            ((i64::from(splash_val) * i64::from(per_volley_pct)) / 100) as i32
        } else {
            let num = i64::from(squad.combat_value)
                * i64::from(volleys_x100)
                * i64::from(per_volley_pct)
                * i64::from(elev_mult_pct)
                * i64::from(dmg_mod_pct)
                * i64::from(dry_explosive_pct);
            (num / 10_000_000_000) as i32
        };

        let focus_bonus = if task.target_team == Some(enemy.team)
            || distance2d(
                enemy.position.0 - task.facing_pos.0,
                enemy.position.1 - task.facing_pos.1,
            ) <= 6 * WORLD_UNITS_PER_CELL
        {
            (raw_dmg * 108) / 100
        } else {
            raw_dmg
        };

        reachable_enemy_pool = reachable_enemy_pool.saturating_add(e_val);
        if focus_bonus > best_target_damage {
            best_target_damage = focus_bonus;
            best_elev_delta = dz;
        }
    }

    let has_clear_los = if any_in_range {
        any_clear_los
    } else if is_ranged_squad && ctx.params.enable_ballistic_los {
        ctx.world.has_clear_ballistic_los(
            projected_pos,
            proj_z,
            task.facing_pos,
            ref_z,
            squad.high_arc,
        )
    } else {
        true
    };

    let target_wet = if saw_dry_valid_target {
        false
    } else if any_in_range {
        saw_wet_in_range
    } else {
        facing_wet
    };
    let applies_wet_waste = ctx.params.enable_wet_dud_gate
        && squad.duds_in_water_pct > 0
        && !saw_dry_valid_target
        && (saw_wet_in_range
            || (matches!(
                task.kind,
                SquadTaskKind::AttackCluster | SquadTaskKind::PerchOverwatch
            ) && facing_wet));
    let wet_dud_penalty = if applies_wet_waste {
        ((ctx.params.wet_dud_penalty.max(0) * squad.duds_in_water_pct) / 1_000).max(150)
    } else {
        0
    };

    let damage_dealt = best_target_damage.min(reachable_enemy_pool);

    OutgoingEval {
        damage_dealt,
        has_clear_los,
        elev_delta: best_elev_delta,
        target_wet,
        wet_dud_penalty,
    }
}

fn count_extra_enemies_in_blast(
    snapshot: &WorldSnapshot,
    center: (i32, i32),
    blast_radius_wu: i32,
) -> usize {
    snapshot
        .enemy_points
        .iter()
        .filter(|&&(ep, _)| distance2d(ep.0 - center.0, ep.1 - center.1) <= blast_radius_wu)
        .count()
        .saturating_sub(1)
}

fn evaluate_incoming_damage<W: BotWorldView + ?Sized>(
    ctx: &mut LookaheadCtx<'_, W>,
    squad: &SquadGroup,
    travel_ticks: i32,
    projected_pos: (i32, i32),
    proj_z: i32,
) -> IncomingEval {
    if squad.combat_value <= 0 || squad.unit_count == 0 {
        return IncomingEval {
            total_damage_taken: 0,
            ranged_damage_taken: 0,
        };
    }

    let proj_is_wet = is_pos_wet_for_explosives(ctx.world, ctx.terrain, projected_pos);
    let rep_defender = squad.unit_indices.first().copied();
    let mut melee_incoming = 0i32;
    let mut ranged_incoming = 0i32;

    for idx in 0..ctx.world.unit_count() {
        let Some(enemy) = ctx.world.unit(idx) else {
            continue;
        };
        if !enemy.is_enemy_perceivable(ctx.world, ctx.bot_team) {
            continue;
        }
        if ctx.world.game_type() == GAME_TYPE_HUNTING && enemy.is_prey {
            continue;
        }
        let e_prof = ctx.roles.unit_profile(ctx.world, idx);
        let e_val = enemy.combat_value(&e_prof);
        let ez = enemy
            .z
            .max(sample_elevation(ctx.world, ctx.terrain, enemy.position));
        let e_dz = ez - proj_z;
        let d_proj = distance2d(
            enemy.position.0 - projected_pos.0,
            enemy.position.1 - projected_pos.1,
        );
        let d_now = distance2d(
            enemy.position.0 - squad.center.0,
            enemy.position.1 - squad.center.1,
        );

        let e_is_ranged = e_prof.max_range > MELEE_RANGE_THRESHOLD_WU;
        if e_is_ranged {
            let e_eff_range = (e_prof.max_range
                + (e_dz / 2).clamp(-WORLD_UNITS_PER_CELL, 2 * WORLD_UNITS_PER_CELL))
            .max(MELEE_RANGE_THRESHOLD_WU);
            if d_proj > e_eff_range || d_proj < e_prof.min_range {
                continue;
            }
            let e_high_arc =
                e_prof.role == UnitRole::ExplosiveArtillery && !e_prof.flat_trajectory_explosive;
            if ctx.params.enable_ballistic_los
                && !ctx.world.has_clear_ballistic_los(
                    enemy.position,
                    ez,
                    projected_pos,
                    proj_z,
                    e_high_arc,
                )
            {
                continue;
            }
            if ctx.params.enable_wet_dud_gate && e_prof.duds_in_water && proj_is_wet {
                continue;
            }

            let active_ticks = if d_now <= e_eff_range {
                LOOKAHEAD_HORIZON_TICKS
            } else {
                (LOOKAHEAD_HORIZON_TICKS - (travel_ticks.min(90) / 2))
                    .clamp(35, LOOKAHEAD_HORIZON_TICKS)
            };
            let recovery = if e_prof.attack_recovery_ticks > 0 {
                e_prof.attack_recovery_ticks.clamp(12, 90)
            } else if e_prof.role == UnitRole::ExplosiveArtillery {
                45
            } else {
                30
            };
            let volleys_x100 = ((active_ticks * 100) / recovery).clamp(50, 600);
            let per_volley_pct = if e_prof.role == UnitRole::ExplosiveArtillery {
                let clump_mult = squad.unit_count.clamp(1, 5) as i32;
                11 + clump_mult * 4
            } else {
                9
            };
            let elev_mult_pct = 100 + ((e_dz * 25) / WORLD_UNITS_PER_CELL).clamp(-25, 35);
            let dmg_mod_pct = rep_defender.map_or(100, |def_slot| {
                let raw_mod = i32::from(ctx.world.attack_damage_modifier(idx, def_slot));
                ((raw_mod * 100) / i32::from(NORMAL_DAMAGE_MODIFIER)).clamp(25, 200)
            });
            let num = i64::from(e_val)
                * i64::from(volleys_x100)
                * i64::from(per_volley_pct)
                * i64::from(elev_mult_pct)
                * i64::from(dmg_mod_pct);
            ranged_incoming = ranged_incoming.saturating_add((num / 100_000_000) as i32);
        } else {
            let e_speed = e_prof.base_speed.max(12);
            let close_reach = MELEE_ENGAGE_RADIUS_WU + (e_speed * (LOOKAHEAD_HORIZON_TICKS / 2));
            if d_proj > close_reach {
                continue;
            }
            let close_ticks = ((d_proj - MELEE_ENGAGE_RADIUS_WU).max(0) / e_speed)
                .clamp(0, LOOKAHEAD_HORIZON_TICKS);
            let active_ticks = (LOOKAHEAD_HORIZON_TICKS - travel_ticks.min(60).max(close_ticks))
                .clamp(20, LOOKAHEAD_HORIZON_TICKS);

            if e_prof.role == UnitRole::Detonator {
                let clump_mult = squad.unit_count.clamp(1, 5) as i32;
                let burst = ((e_val * (35 + clump_mult * 15)) / 100).max(80);
                melee_incoming = melee_incoming.saturating_add(burst);
            } else {
                let recovery = if e_prof.attack_recovery_ticks > 0 {
                    e_prof.attack_recovery_ticks.clamp(12, 90)
                } else {
                    15
                };
                let swings_x100 = ((active_ticks * 100) / recovery).clamp(50, 800);
                let elev_mult_pct = 100 + ((e_dz * 20) / WORLD_UNITS_PER_CELL).clamp(-20, 25);
                let dmg_mod_pct = rep_defender.map_or(100, |def_slot| {
                    let raw_mod = i32::from(ctx.world.attack_damage_modifier(idx, def_slot));
                    ((raw_mod * 100) / i32::from(NORMAL_DAMAGE_MODIFIER)).clamp(25, 200)
                });
                let num = i64::from(e_val)
                    * i64::from(swings_x100)
                    * 7
                    * i64::from(elev_mult_pct)
                    * i64::from(dmg_mod_pct);
                melee_incoming = melee_incoming.saturating_add((num / 100_000_000) as i32);
            }
        }
    }

    let max_cap = ((squad.combat_value * 125) / 100).max(100);
    let total_damage_taken = melee_incoming.saturating_add(ranged_incoming).min(max_cap);
    let ranged_damage_taken = ranged_incoming.min(total_damage_taken);

    IncomingEval {
        total_damage_taken,
        ranged_damage_taken,
    }
}

fn compute_unreturned_poke_penalty<W: BotWorldView + ?Sized>(
    ctx: &LookaheadCtx<'_, W>,
    squad: &SquadGroup,
    task: &SquadTask,
    projection: (i32, (i32, i32)),
    ranged_trade: (i32, i32),
) -> i32 {
    let (travel_ticks, projected_pos) = projection;
    let (damage_dealt, ranged_damage_taken) = ranged_trade;
    if ranged_damage_taken <= 0 || damage_dealt > ranged_damage_taken / 4 {
        return 0;
    }

    let nearest_ranged_now = ctx
        .snapshot
        .enemy_ranged_units
        .iter()
        .map(|&(p, _)| distance2d(p.0 - squad.center.0, p.1 - squad.center.1))
        .min();
    let nearest_ranged_proj = ctx
        .snapshot
        .enemy_ranged_units
        .iter()
        .map(|&(p, _)| distance2d(p.0 - projected_pos.0, p.1 - projected_pos.1))
        .min();
    let actively_closing_on_ranged = matches!(
        task.kind,
        SquadTaskKind::AttackCluster | SquadTaskKind::FetchObject
    ) && nearest_ranged_now
        .zip(nearest_ranged_proj)
        .is_some_and(|(d_now, d_proj)| d_proj + 2 * WORLD_UNITS_PER_CELL < d_now);
    if actively_closing_on_ranged {
        return 0;
    }

    let stationary_or_holding = travel_ticks <= LOOKAHEAD_HORIZON_TICKS
        || matches!(
            task.kind,
            SquadTaskKind::HoldZone
                | SquadTaskKind::StageHighGround
                | SquadTaskKind::PerchOverwatch
                | SquadTaskKind::ScreenBetween
        );
    if !stationary_or_holding {
        return 0;
    }

    if task.kind == SquadTaskKind::HoldZone
        && ctx.snapshot.enemy_by_team.len() <= 1
        && matches!(
            ctx.world.game_type(),
            GAME_TYPE_LAST_MAN_ON_THE_HILL | GAME_TYPE_KING_OF_THE_HILL
        )
        && we_hold_any_objective_flag(ctx.world, ctx.bot_team)
    {
        let strongest_enemy = ctx
            .snapshot
            .enemy_by_team
            .values()
            .copied()
            .max()
            .unwrap_or(0);
        if ctx.snapshot.our_value < strongest_enemy {
            return 0;
        }
    }

    let bleed_pct = ((ranged_damage_taken * 100) / squad.combat_value.max(1)).clamp(0, 125);
    let mut penalty = 240 + ((ranged_damage_taken * 3) / 2).max(bleed_pct * 8);
    let recent_unreturned = ctx
        .game_plan
        .is_some_and(|gp| gp.took_recent_unreturned_loss(ctx.tick, ctx.snapshot.our_value));
    let staying_near_current = distance2d(
        projected_pos.0 - squad.center.0,
        projected_pos.1 - squad.center.1,
    ) <= 6 * WORLD_UNITS_PER_CELL;
    if recent_unreturned && staying_near_current {
        penalty += 280;
    }
    penalty
}

fn compute_aoe_and_choke_penalty<W: BotWorldView + ?Sized>(
    ctx: &LookaheadCtx<'_, W>,
    squad: &SquadGroup,
    task: &SquadTask,
    projected_pos: (i32, i32),
    climb_z: i32,
    min_passable: u16,
) -> i32 {
    if ctx.snapshot.enemy_aoe_positions.is_empty() {
        if climb_z > 0 && min_passable < 650 {
            let enemy_defending_goal = ctx.snapshot.enemy_points.iter().any(|&(ep, _)| {
                distance2d(ep.0 - task.goal_pos.0, ep.1 - task.goal_pos.1)
                    <= 8 * WORLD_UNITS_PER_CELL
            });
            if enemy_defending_goal {
                return ((climb_z * ctx.params.trade_uphill_penalty_per_100z) / 200).max(0);
            }
        }
        return 0;
    }

    let aoe_check_radius =
        (ctx.snapshot.enemy_max_range_wu + 4 * WORLD_UNITS_PER_CELL).max(14 * WORLD_UNITS_PER_CELL);
    let mid_pos = (
        (squad.center.0 + projected_pos.0) / 2,
        (squad.center.1 + projected_pos.1) / 2,
    );
    let mut nearby_aoe = 0usize;
    let mut all_aoe_minor_decoys = true;
    for &ep in &ctx.snapshot.enemy_aoe_positions {
        if distance2d(ep.0 - projected_pos.0, ep.1 - projected_pos.1) <= aoe_check_radius
            || distance2d(ep.0 - mid_pos.0, ep.1 - mid_pos.1) <= aoe_check_radius
        {
            nearby_aoe += 1;
            let is_decoy = ctx
                .snapshot
                .enemy_clusters
                .iter()
                .find(|c| {
                    distance2d(c.center.0 - ep.0, c.center.1 - ep.1) <= 8 * WORLD_UNITS_PER_CELL
                })
                .is_some_and(|c| {
                    let team_total = ctx
                        .snapshot
                        .enemy_by_team
                        .get(&c.team)
                        .copied()
                        .unwrap_or(c.combat_value);
                    c.members.len() <= 2
                        && i64::from(c.combat_value) * 3 < i64::from(team_total)
                        && i64::from(c.combat_value) * 4 < i64::from(ctx.snapshot.our_value)
                });
            if !is_decoy {
                all_aoe_minor_decoys = false;
            }
        }
    }
    if nearby_aoe == 0 {
        return 0;
    }

    let mut penalty = 0i32;
    let aoe_mult = nearby_aoe.min(2) as i32;

    if min_passable < 750 {
        let constriction = 750 - i32::from(min_passable);
        penalty = penalty.saturating_add(
            ((constriction * ctx.params.trade_choke_aoe_penalty) / 350).saturating_mul(aoe_mult),
        );
    }

    if climb_z > 0 {
        penalty = penalty
            .saturating_add(((climb_z * ctx.params.trade_uphill_penalty_per_100z) / 150).max(0));
    }

    if ctx
        .terrain
        .corridor_has_wet_crossing(squad.center, task.goal_pos)
    {
        penalty = penalty.saturating_add(ctx.params.trade_wet_crossing_penalty / 2);
    }

    if task.tight_ring && squad.unit_count >= 2 {
        let clump_units = squad.unit_count.min(8) as i32;
        let raw_clump_pen =
            ((ctx.params.trade_choke_aoe_penalty * clump_units) / 5).saturating_mul(aoe_mult);
        let clump_pen = if task.kind == SquadTaskKind::HoldZone
            && !task.forbid_kiting_exit
            && min_passable >= 750
            && all_aoe_minor_decoys
        {
            raw_clump_pen.min(ctx.params.trade_choke_aoe_penalty / 2)
        } else {
            raw_clump_pen
        };
        penalty = penalty.saturating_add(clump_pen);
    }

    penalty
}

fn compute_ffa_crossfire_and_opportunity<W: BotWorldView + ?Sized>(
    ctx: &LookaheadCtx<'_, W>,
    task: &SquadTask,
    projected_pos: (i32, i32),
) -> (i32, i32) {
    if ctx.snapshot.enemy_by_team.len() < 2 {
        return (0, 0);
    }

    let crossfire_radius =
        (16 * WORLD_UNITS_PER_CELL).max(ctx.snapshot.enemy_max_range_wu + 2 * WORLD_UNITS_PER_CELL);
    let nearby: Vec<(&EnemyCluster, i32)> = ctx
        .snapshot
        .enemy_clusters
        .iter()
        .filter(|c| c.team >= 0)
        .filter_map(|c| {
            let d = distance2d(c.center.0 - projected_pos.0, c.center.1 - projected_pos.1);
            (d <= crossfire_radius).then_some((c, d))
        })
        .collect();

    let mut crossfire_penalty = 0i32;
    for (i, &(a, da)) in nearby.iter().enumerate() {
        let ax = i64::from(a.center.0 - projected_pos.0);
        let ay = i64::from(a.center.1 - projected_pos.1);
        for &(b, db) in nearby.iter().skip(i + 1) {
            if a.team == b.team {
                continue;
            }
            let bx = i64::from(b.center.0 - projected_pos.0);
            let by = i64::from(b.center.1 - projected_pos.1);
            let denom = i64::from(da.max(1)) * i64::from(db.max(1));
            let cos_mille = ((ax * bx + ay * by) * 1_000) / denom;
            if cos_mille < 150 {
                let angle_factor = (150 - cos_mille).clamp(0, 1_150);
                let pair_val = a.combat_value.min(800) + b.combat_value.min(800);
                let prox_pct = (((crossfire_radius - da) + (crossfire_radius - db)) * 100
                    / (2 * crossfire_radius))
                    .clamp(25, 100);
                let pair_pen = ((i64::from(pair_val) * angle_factor * i64::from(prox_pct))
                    / (1_150 * 160)) as i32;
                crossfire_penalty = crossfire_penalty.max(pair_pen);
            }
        }
    }
    crossfire_penalty = crossfire_penalty.clamp(0, 1_200);

    let mut third_party_bonus = 0i32;
    if matches!(
        task.kind,
        SquadTaskKind::AttackCluster | SquadTaskKind::PerchOverwatch | SquadTaskKind::FetchObject
    ) {
        let target_cluster = find_task_target_cluster(ctx.snapshot, task);
        if let Some(cluster) = target_cluster
            && cluster.team >= 0
        {
            let strongest_enemy = ctx
                .snapshot
                .enemy_by_team
                .values()
                .copied()
                .max()
                .unwrap_or(0);
            let cur_team_val = ctx
                .snapshot
                .enemy_by_team
                .get(&cluster.team)
                .copied()
                .unwrap_or(cluster.combat_value);
            let other_support: i32 = ctx
                .snapshot
                .enemy_clusters
                .iter()
                .filter(|other| other.team != cluster.team && other.team >= 0)
                .filter(|other| {
                    distance2d(
                        other.center.0 - cluster.center.0,
                        other.center.1 - cluster.center.1,
                    ) < FFA_CLASH_PAIR_DIST_WU
                })
                .map(|other| other.combat_value)
                .sum();

            let recent_loss = ctx.game_plan.map_or(0, |gp| {
                let prev = gp
                    .prev_enemy_by_team
                    .get(&cluster.team)
                    .copied()
                    .unwrap_or(0);
                prev.saturating_sub(cur_team_val)
            });
            if other_support > 0 && recent_loss >= FFA_CLASH_VALUE_LOSS_MIN {
                third_party_bonus =
                    third_party_bonus.saturating_add(160 + (recent_loss / 4).min(240));
            } else if strongest_enemy > 0
                && i64::from(cur_team_val) * 100 < i64::from(strongest_enemy) * 70
                && ctx.snapshot.our_value >= cur_team_val
            {
                third_party_bonus = third_party_bonus.saturating_add(90);
            }

            if ctx.params.human_target_bias_pct > 0
                && is_healthy_unengaged_human_cluster(
                    ctx.snapshot,
                    cluster,
                    strongest_enemy,
                    other_support,
                )
            {
                let bias = ctx.params.human_target_bias_pct.clamp(0, 50);
                let human_bonus = (cluster.combat_value.clamp(300, 1_200) * bias) / 100;
                third_party_bonus = third_party_bonus.saturating_add(human_bonus);
            }
        }
    }

    (crossfire_penalty, third_party_bonus)
}

fn find_task_target_cluster<'a>(
    snapshot: &'a WorldSnapshot,
    task: &SquadTask,
) -> Option<&'a EnemyCluster> {
    if let Some(team) = task.target_team {
        return snapshot
            .enemy_clusters
            .iter()
            .filter(|c| c.team == team)
            .min_by_key(|c| {
                distance2d(
                    c.center.0 - task.facing_pos.0,
                    c.center.1 - task.facing_pos.1,
                )
            });
    }
    snapshot
        .enemy_clusters
        .iter()
        .filter(|c| {
            distance2d(
                c.center.0 - task.facing_pos.0,
                c.center.1 - task.facing_pos.1,
            ) <= 6 * WORLD_UNITS_PER_CELL
        })
        .min_by_key(|c| {
            distance2d(
                c.center.0 - task.facing_pos.0,
                c.center.1 - task.facing_pos.1,
            )
        })
}
