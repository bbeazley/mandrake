use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_sim::engine_move::distance2d;
use mandrake_sim::engine_rng::{EngineMonster, EngineWorld};

use super::{DEFAULT_FF_MARGIN_WU, FRIENDLY_DETONATOR_FF_MIN_VALUE};
use crate::myth2::{Myth2EngineWorldView, estimate_monster_velocity};
use crate::roles::{RoleCache, UnitRole};
use crate::world::BotWorldView;

pub fn projected_impact_point_view(
    shooter_pos: (i32, i32),
    target_pos: (i32, i32),
    target_vel: (i32, i32),
    projectile_speed: i32,
) -> (i32, i32) {
    let dist = distance2d(target_pos.0 - shooter_pos.0, target_pos.1 - shooter_pos.1);
    let speed = projectile_speed.max(128);
    let tof = (dist / speed).clamp(0, 45);
    (
        target_pos
            .0
            .saturating_add(target_vel.0.saturating_mul(tof)),
        target_pos
            .1
            .saturating_add(target_vel.1.saturating_mul(tof)),
    )
}

pub fn projected_impact_point(
    shooter_pos: (i32, i32),
    target_monster: &EngineMonster,
    projectile_speed: i32,
) -> (i32, i32) {
    projected_impact_point_view(
        shooter_pos,
        target_monster.position,
        estimate_monster_velocity(target_monster),
        projectile_speed,
    )
}

pub fn friendly_fire_score(
    world: &EngineWorld,
    roles: &mut RoleCache,
    bot_team: i16,
    impact_pos: (i32, i32),
    blast_radius: i32,
) -> i32 {
    friendly_fire_score_with_weights(
        world,
        roles,
        bot_team,
        impact_pos,
        blast_radius,
        DEFAULT_FF_MARGIN_WU,
        200,
    )
}

pub fn friendly_fire_score_with_weights(
    world: &EngineWorld,
    roles: &mut RoleCache,
    bot_team: i16,
    impact_pos: (i32, i32),
    blast_radius: i32,
    margin_wu: i32,
    ally_weight_pct: i32,
) -> i32 {
    friendly_fire_score_with_weights_view(
        &Myth2EngineWorldView::new(world),
        roles,
        bot_team,
        impact_pos,
        blast_radius,
        margin_wu,
        ally_weight_pct,
    )
}

pub fn friendly_fire_score_view<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    bot_team: i16,
    impact_pos: (i32, i32),
    blast_radius: i32,
) -> i32 {
    friendly_fire_score_with_weights_view(
        world,
        roles,
        bot_team,
        impact_pos,
        blast_radius,
        DEFAULT_FF_MARGIN_WU,
        200,
    )
}

pub fn friendly_fire_score_with_weights_view<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    bot_team: i16,
    impact_pos: (i32, i32),
    blast_radius: i32,
    margin_wu: i32,
    ally_weight_pct: i32,
) -> i32 {
    friendly_fire_score_core_view(
        world,
        roles,
        bot_team,
        impact_pos,
        0,
        blast_radius,
        margin_wu,
        ally_weight_pct,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn friendly_fire_score_projected_view<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    bot_team: i16,
    shooter_pos: (i32, i32),
    impact_pos: (i32, i32),
    projectile_speed: i32,
    blast_radius: i32,
    margin_wu: i32,
    ally_weight_pct: i32,
) -> i32 {
    let dist = distance2d(impact_pos.0 - shooter_pos.0, impact_pos.1 - shooter_pos.1);
    let speed = projectile_speed.max(128);
    let tof_ticks = (dist / speed).clamp(0, 45);
    friendly_fire_score_core_view(
        world,
        roles,
        bot_team,
        impact_pos,
        tof_ticks,
        blast_radius,
        margin_wu,
        ally_weight_pct,
    )
}

#[allow(clippy::too_many_arguments)]
fn friendly_fire_score_core_view<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    bot_team: i16,
    impact_pos: (i32, i32),
    tof_ticks: i32,
    blast_radius: i32,
    margin_wu: i32,
    ally_weight_pct: i32,
) -> i32 {
    let enemy_radius = blast_radius.max(WORLD_UNITS_PER_CELL);
    let ally_radius = enemy_radius + margin_wu.max(256);
    let mut enemy_value = 0i32;
    let mut friendly_value = 0i32;

    for idx in 0..world.unit_count() {
        let Some(u) = world.unit(idx) else {
            continue;
        };
        let d_now = distance2d(u.position.0 - impact_pos.0, u.position.1 - impact_pos.1);
        if u.is_enemy_perceivable(world, bot_team) {
            let d_enemy = if tof_ticks > 0 && u.velocity != (0, 0) {
                let proj_pos = (
                    u.position
                        .0
                        .saturating_add(u.velocity.0.saturating_mul(tof_ticks)),
                    u.position
                        .1
                        .saturating_add(u.velocity.1.saturating_mul(tof_ticks)),
                );
                d_now.min(distance2d(
                    proj_pos.0 - impact_pos.0,
                    proj_pos.1 - impact_pos.1,
                ))
            } else {
                d_now
            };
            if d_enemy <= enemy_radius {
                let profile = roles.unit_profile(world, idx);
                enemy_value = enemy_value.saturating_add(u.combat_value(&profile));
            }
        } else if u.is_friendly_or_allied_present(world, bot_team) {
            let d_ally = if tof_ticks > 0 && u.velocity != (0, 0) {
                let proj_pos = (
                    u.position
                        .0
                        .saturating_add(u.velocity.0.saturating_mul(tof_ticks)),
                    u.position
                        .1
                        .saturating_add(u.velocity.1.saturating_mul(tof_ticks)),
                );
                d_now.min(distance2d(
                    proj_pos.0 - impact_pos.0,
                    proj_pos.1 - impact_pos.1,
                ))
            } else {
                d_now
            };
            if d_ally <= ally_radius {
                let profile = roles.unit_profile(world, idx);
                let unit_val = if profile.role == UnitRole::Detonator {
                    u.combat_value(&profile)
                        .saturating_mul(4)
                        .max(FRIENDLY_DETONATOR_FF_MIN_VALUE)
                } else {
                    u.combat_value(&profile)
                };
                friendly_value = friendly_value.saturating_add(unit_val);
            }
        }
    }

    let ally_penalty = ((i64::from(friendly_value) * i64::from(ally_weight_pct.max(100))) / 100)
        .clamp(0, i64::from(i32::MAX)) as i32;
    enemy_value.saturating_sub(ally_penalty)
}
