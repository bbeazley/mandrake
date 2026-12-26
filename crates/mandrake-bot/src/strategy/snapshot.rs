use std::collections::{BTreeMap, BTreeSet};

use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_sim::Simulation;
use mandrake_sim::engine_move::distance2d;

use super::{
    CLUSTER_MERGE_RADIUS_WU, EnemyCluster, EngagementTrade, GAME_TYPE_ASSASSIN, GAME_TYPE_HUNTING,
};
use crate::myth2::Myth2WorldView;
use crate::params::BotParams;
use crate::plan::FFA_CLASH_PAIR_DIST_WU;
use crate::roles::{RoleCache, UnitRole};
use crate::terrain::TerrainGrid;
use crate::world::BotWorldView;

pub struct WorldSnapshot {
    pub army_center: (i32, i32),
    pub our_value: i32,
    pub our_ranged_value: i32,
    pub our_max_range_wu: i32,
    pub enemy_ranged_value: i32,
    pub enemy_max_range_wu: i32,
    pub enemy_ranged_units: Vec<((i32, i32), i32)>,
    pub enemy_aoe_positions: Vec<(i32, i32)>,
    pub friendly_vanguard: Vec<usize>,
    pub friendly_ranged: Vec<usize>,
    pub friendly_artillery: Vec<usize>,
    pub friendly_healers: Vec<usize>,
    pub friendly_detonators: Vec<usize>,
    pub friendly_vips: Vec<usize>,
    pub enemy_vips: Vec<(usize, (i32, i32))>,
    pub friendly_points: Vec<((i32, i32), i32)>,
    pub enemy_points: Vec<((i32, i32), i32)>,
    pub prey_points: Vec<((i32, i32), i32)>,
    pub enemy_by_team: BTreeMap<i16, i32>,
    pub human_enemy_teams: BTreeSet<i16>,
    pub enemy_clusters: Vec<EnemyCluster>,
    pub prey_clusters: Vec<EnemyCluster>,
}

impl WorldSnapshot {
    pub fn populate_human_enemy_teams<W: BotWorldView + ?Sized>(
        &mut self,
        world: &W,
        bot_net_ids: &[u8],
    ) {
        self.human_enemy_teams.clear();
        for &team in self.enemy_by_team.keys() {
            if world.team_has_human_player(team, bot_net_ids) {
                self.human_enemy_teams.insert(team);
            }
        }
    }
}

pub fn build_world_snapshot(
    sim: &Simulation,
    roles: &mut RoleCache,
    bot_player_index: i16,
    bot_team: i16,
) -> WorldSnapshot {
    build_world_snapshot_view(&Myth2WorldView::new(sim), roles, bot_player_index, bot_team)
}

pub fn build_world_snapshot_view<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    bot_player_index: i16,
    bot_team: i16,
) -> WorldSnapshot {
    let mut friendly_vanguard = Vec::new();
    let mut friendly_ranged = Vec::new();
    let mut friendly_artillery = Vec::new();
    let mut friendly_healers = Vec::new();
    let mut friendly_detonators = Vec::new();
    let mut friendly_vips = Vec::new();
    let mut enemy_vips = Vec::new();
    let mut friendly_points = Vec::new();
    let mut enemy_points = Vec::new();
    let mut prey_points = Vec::new();
    let mut enemy_ranged_units = Vec::new();
    let mut enemy_aoe_positions = Vec::new();
    let mut enemy_by_team: BTreeMap<i16, i32> = BTreeMap::new();
    let mut raw_enemies: Vec<(usize, i16, (i32, i32), i32)> = Vec::new();
    let mut raw_prey: Vec<(usize, i16, (i32, i32), i32)> = Vec::new();
    let is_hunting = world.game_type() == GAME_TYPE_HUNTING;
    let is_assassin = world.game_type() == GAME_TYPE_ASSASSIN;

    let mut sum_x = 0i64;
    let mut sum_y = 0i64;
    let mut count_core = 0i64;
    let mut all_sum_x = 0i64;
    let mut all_sum_y = 0i64;
    let mut all_count = 0i64;
    let mut our_value = 0i32;
    let mut our_ranged_value = 0i32;
    let mut our_max_range_wu = 0i32;
    let mut enemy_ranged_value = 0i32;
    let mut enemy_max_range_wu = 0i32;

    let teamed = !world.team_teammates(bot_player_index, bot_team).is_empty();
    let is_captain = world.is_team_captain(bot_player_index, bot_team);

    for idx in 0..world.unit_count() {
        let Some(u) = world.unit(idx) else {
            continue;
        };
        if u.is_controllable_by(bot_player_index, bot_team, teamed, is_captain) {
            let profile = roles.unit_profile(world, idx);
            let val = u.combat_value(&profile);
            our_value = our_value.saturating_add(val);
            friendly_points.push((u.position, val));
            all_sum_x += i64::from(u.position.0);
            all_sum_y += i64::from(u.position.1);
            all_count += 1;

            if is_assassin && u.is_vip {
                friendly_vips.push(idx);
            } else {
                if profile.role != UnitRole::Detonator {
                    sum_x += i64::from(u.position.0);
                    sum_y += i64::from(u.position.1);
                    count_core += 1;
                }
                if matches!(
                    profile.role,
                    UnitRole::RangedDirect | UnitRole::ExplosiveArtillery
                ) {
                    our_ranged_value = our_ranged_value.saturating_add(val);
                    our_max_range_wu = our_max_range_wu.max(profile.max_range);
                }

                match profile.role {
                    UnitRole::MeleeVanguard => friendly_vanguard.push(idx),
                    UnitRole::RangedDirect => friendly_ranged.push(idx),
                    UnitRole::ExplosiveArtillery => friendly_artillery.push(idx),
                    UnitRole::HealerSupport => friendly_healers.push(idx),
                    UnitRole::Detonator => friendly_detonators.push(idx),
                }
            }
        } else if u.is_friendly_or_allied_present(world, bot_team) {
            let profile = roles.unit_profile(world, idx);
            let val = u.combat_value(&profile);
            friendly_points.push((u.position, val));
        } else if u.is_enemy_perceivable(world, bot_team) {
            let profile = roles.unit_profile(world, idx);
            let val = u.combat_value(&profile);
            enemy_points.push((u.position, val));
            if is_assassin && u.is_vip {
                enemy_vips.push((idx, u.position));
            }
            if matches!(
                profile.role,
                UnitRole::RangedDirect | UnitRole::ExplosiveArtillery
            ) {
                enemy_ranged_value = enemy_ranged_value.saturating_add(val);
                enemy_max_range_wu = enemy_max_range_wu.max(profile.max_range);
                enemy_ranged_units.push((u.position, profile.max_range));
            }
            if matches!(
                profile.role,
                UnitRole::ExplosiveArtillery | UnitRole::Detonator
            ) {
                enemy_aoe_positions.push(u.position);
            }
            if is_hunting && u.is_prey {
                prey_points.push((u.position, val));
                raw_prey.push((idx, u.team, u.position, val));
            } else if u.team >= 0 {
                *enemy_by_team.entry(u.team).or_insert(0) += val;
            }
            raw_enemies.push((idx, u.team, u.position, val));
        }
    }

    let army_center = if count_core > 0 {
        ((sum_x / count_core) as i32, (sum_y / count_core) as i32)
    } else if all_count > 0 {
        (
            (all_sum_x / all_count) as i32,
            (all_sum_y / all_count) as i32,
        )
    } else {
        world.map_center()
    };

    let enemy_clusters = cluster_enemies(&raw_enemies);
    let prey_clusters = cluster_enemies(&raw_prey);

    WorldSnapshot {
        army_center,
        our_value,
        our_ranged_value,
        our_max_range_wu,
        enemy_ranged_value,
        enemy_max_range_wu,
        enemy_ranged_units,
        enemy_aoe_positions,
        friendly_vanguard,
        friendly_ranged,
        friendly_artillery,
        friendly_healers,
        friendly_detonators,
        friendly_vips,
        enemy_vips,
        friendly_points,
        enemy_points,
        prey_points,
        enemy_by_team,
        human_enemy_teams: BTreeSet::new(),
        enemy_clusters,
        prey_clusters,
    }
}

pub fn estimate_engagement_trade(
    our_center: (i32, i32),
    target_pos: (i32, i32),
    target_enemy_value: i32,
    snapshot: &WorldSnapshot,
    terrain: &TerrainGrid,
    params: &BotParams,
) -> EngagementTrade {
    let army_delta = snapshot.our_value.saturating_sub(target_enemy_value);
    let base_ranged_delta = ((i64::from(snapshot.our_ranged_value - snapshot.enemy_ranged_value)
        * i64::from(params.trade_ranged_advantage_weight))
        / 100) as i32;
    let range_bonus = if snapshot.our_ranged_value > 0
        && snapshot.our_max_range_wu > snapshot.enemy_max_range_wu + WORLD_UNITS_PER_CELL
    {
        params.trade_ranged_advantage_weight
    } else {
        0
    };
    let ranged_delta = base_ranged_delta.saturating_add(range_bonus);

    let (climb_z, min_passable) = terrain.corridor_approach_penalty(our_center, target_pos);
    let uphill_penalty = ((i64::from(climb_z.max(0))
        * i64::from(params.trade_uphill_penalty_per_100z))
        / 100) as i32;
    let wet_penalty = if terrain.corridor_has_wet_crossing(our_center, target_pos)
        && (snapshot.enemy_ranged_value > 0 || !snapshot.enemy_aoe_positions.is_empty())
    {
        params.trade_wet_crossing_penalty
    } else {
        0
    };
    let choke_penalty = if !snapshot.enemy_aoe_positions.is_empty() && min_passable < 750 {
        ((750 - i32::from(min_passable)) * params.trade_choke_aoe_penalty) / 400
    } else {
        0
    };

    let net_score = army_delta
        .saturating_add(ranged_delta)
        .saturating_sub(uphill_penalty)
        .saturating_sub(wet_penalty)
        .saturating_sub(choke_penalty);

    EngagementTrade {
        army_delta,
        ranged_delta,
        uphill_penalty,
        wet_penalty,
        choke_penalty,
        net_score,
    }
}

pub(super) fn cluster_enemies(raw: &[(usize, i16, (i32, i32), i32)]) -> Vec<EnemyCluster> {
    let mut clusters: Vec<EnemyCluster> = Vec::new();
    for &(idx, team, pos, val) in raw {
        let found = clusters.iter_mut().find(|c| {
            c.team == team
                && distance2d(c.center.0 - pos.0, c.center.1 - pos.1) <= CLUSTER_MERGE_RADIUS_WU
        });
        if let Some(c) = found {
            let old_n = c.members.len() as i64;
            let new_n = old_n + 1;
            c.center = (
                ((i64::from(c.center.0) * old_n + i64::from(pos.0)) / new_n) as i32,
                ((i64::from(c.center.1) * old_n + i64::from(pos.1)) / new_n) as i32,
            );
            c.combat_value = c.combat_value.saturating_add(val);
            c.members.push(idx);
        } else {
            clusters.push(EnemyCluster {
                team,
                center: pos,
                combat_value: val,
                members: vec![idx],
            });
        }
    }
    clusters
}

pub(super) fn is_sandwiched_in_ffa(snapshot: &WorldSnapshot) -> bool {
    if snapshot.enemy_by_team.len() < 2 {
        return false;
    }
    let threat_radius = 14 * WORLD_UNITS_PER_CELL;
    let nearby: Vec<&EnemyCluster> = snapshot
        .enemy_clusters
        .iter()
        .filter(|c| {
            distance2d(
                c.center.0 - snapshot.army_center.0,
                c.center.1 - snapshot.army_center.1,
            ) <= threat_radius
        })
        .collect();
    for (i, a) in nearby.iter().enumerate() {
        let ax = i64::from(a.center.0 - snapshot.army_center.0);
        let ay = i64::from(a.center.1 - snapshot.army_center.1);
        for b in nearby.iter().skip(i + 1) {
            if a.team == b.team {
                continue;
            }
            let bx = i64::from(b.center.0 - snapshot.army_center.0);
            let by = i64::from(b.center.1 - snapshot.army_center.1);
            if ax * bx + ay * by <= 0 {
                return true;
            }
        }
    }
    false
}

pub(super) fn rivals_actively_brawling(snapshot: &WorldSnapshot) -> bool {
    for (i, a) in snapshot.enemy_clusters.iter().enumerate() {
        for b in snapshot.enemy_clusters.iter().skip(i + 1) {
            if a.team == b.team {
                continue;
            }
            if distance2d(a.center.0 - b.center.0, a.center.1 - b.center.1)
                <= FFA_CLASH_PAIR_DIST_WU
            {
                return true;
            }
        }
    }
    false
}

pub(super) fn rivals_closer_to_each_other_than_us(snapshot: &WorldSnapshot) -> bool {
    let mut best_rival_pair: Option<i32> = None;
    for (i, a) in snapshot.enemy_clusters.iter().enumerate() {
        for b in snapshot.enemy_clusters.iter().skip(i + 1) {
            if a.team == b.team {
                continue;
            }
            let d = distance2d(a.center.0 - b.center.0, a.center.1 - b.center.1);
            best_rival_pair = Some(best_rival_pair.map_or(d, |prev| prev.min(d)));
        }
    }
    let Some(rival_dist) = best_rival_pair else {
        return false;
    };
    let our_nearest = snapshot
        .enemy_clusters
        .iter()
        .map(|c| {
            distance2d(
                c.center.0 - snapshot.army_center.0,
                c.center.1 - snapshot.army_center.1,
            )
        })
        .min()
        .unwrap_or(i32::MAX);
    rival_dist <= our_nearest + 4 * WORLD_UNITS_PER_CELL
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SelectedEnemyCluster {
    pub center: (i32, i32),
    pub combat_value: i32,
    pub healthy_unengaged_human: bool,
}

pub(super) fn is_healthy_unengaged_human_cluster(
    snapshot: &WorldSnapshot,
    cluster: &EnemyCluster,
    strongest_enemy: i32,
    other_enemy_support: i32,
) -> bool {
    if strongest_enemy <= 0
        || other_enemy_support != 0
        || !snapshot.human_enemy_teams.contains(&cluster.team)
    {
        return false;
    }
    let team_val = snapshot
        .enemy_by_team
        .get(&cluster.team)
        .copied()
        .unwrap_or(cluster.combat_value);
    i64::from(team_val) * 100 >= i64::from(strongest_enemy) * 85
}

pub(super) fn select_target_enemy_cluster_detail(
    snapshot: &WorldSnapshot,
    params: &BotParams,
    preferred_team: Option<i16>,
) -> Option<SelectedEnemyCluster> {
    let has_preferred =
        preferred_team.is_some_and(|team| snapshot.enemy_clusters.iter().any(|c| c.team == team));
    let dist_w = i64::from(params.cluster_distance_weight.max(1));
    let ffa_multi_enemy = snapshot.enemy_by_team.len() >= 2;
    let strongest_enemy = if ffa_multi_enemy {
        snapshot.enemy_by_team.values().copied().max().unwrap_or(0)
    } else {
        0
    };
    let apply_human_bias = ffa_multi_enemy && params.human_target_bias_pct > 0;
    let human_bias = i64::from(params.human_target_bias_pct.clamp(0, 50));
    let mut best: Option<(i64, SelectedEnemyCluster)> = None;
    for c in &snapshot.enemy_clusters {
        if has_preferred && Some(c.team) != preferred_team {
            continue;
        }
        let dist = distance2d(
            c.center.0 - snapshot.army_center.0,
            c.center.1 - snapshot.army_center.1,
        );
        let other_enemy_support: i32 = snapshot
            .enemy_clusters
            .iter()
            .filter(|other| other.center != c.center)
            .filter(|other| {
                distance2d(other.center.0 - c.center.0, other.center.1 - c.center.1)
                    < 10 * WORLD_UNITS_PER_CELL
            })
            .map(|other| other.combat_value)
            .sum();
        let healthy_unengaged_human = ffa_multi_enemy
            && is_healthy_unengaged_human_cluster(
                snapshot,
                c,
                strongest_enemy,
                other_enemy_support,
            );
        let mut cost = (i64::from(dist) * dist_w) / 2
            + i64::from(c.combat_value) * 3
            + i64::from(other_enemy_support) * 2;
        if apply_human_bias && healthy_unengaged_human {
            cost = (cost * (100 - human_bias)) / 100;
        }
        let score = -cost;
        if best.is_none_or(|(b, _)| score > b) {
            best = Some((
                score,
                SelectedEnemyCluster {
                    center: c.center,
                    combat_value: c.combat_value,
                    healthy_unengaged_human,
                },
            ));
        }
    }
    best.map(|(_, selected)| selected)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn select_target_enemy_cluster_for_team(
    snapshot: &WorldSnapshot,
    params: &BotParams,
    preferred_team: Option<i16>,
) -> ((i32, i32), i32) {
    select_target_enemy_cluster_detail(snapshot, params, preferred_team)
        .map_or((snapshot.army_center, 0), |t| (t.center, t.combat_value))
}

pub(super) fn nearest_enemy_position(
    snapshot: &WorldSnapshot,
    from: (i32, i32),
) -> Option<(i32, i32)> {
    snapshot
        .enemy_points
        .iter()
        .min_by_key(|&&(pos, _)| distance2d(pos.0 - from.0, pos.1 - from.1))
        .map(|&(pos, _)| pos)
}

pub(super) fn friendly_unit_count(snapshot: &WorldSnapshot) -> usize {
    snapshot.friendly_vanguard.len()
        + snapshot.friendly_ranged.len()
        + snapshot.friendly_artillery.len()
        + snapshot.friendly_healers.len()
        + snapshot.friendly_detonators.len()
}
