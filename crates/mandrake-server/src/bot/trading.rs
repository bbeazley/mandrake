use crate::bot::params::BotDifficulty;
use crate::bot::rng::BotRng;
use crate::bot::roles::{RoleCache, UnitRole};
use crate::bot::strategy::{
    GAME_TYPE_ASSASSIN, GAME_TYPE_BODY_COUNT, GAME_TYPE_KING_OF_THE_HILL,
    GAME_TYPE_LAST_MAN_ON_THE_HILL, GAME_TYPE_TERRITORIES,
};
use crate::bot::world::{BotWorldView, UnitTradingView};

const ROLE_COUNT: usize = 5;

fn role_index(role: UnitRole) -> usize {
    match role {
        UnitRole::MeleeVanguard => 0,
        UnitRole::RangedDirect => 1,
        UnitRole::ExplosiveArtillery => 2,
        UnitRole::Detonator => 3,
        UnitRole::HealerSupport => 4,
    }
}

fn base_role_shares(game_type: i16) -> [i64; ROLE_COUNT] {
    match game_type {
        GAME_TYPE_BODY_COUNT
        | GAME_TYPE_KING_OF_THE_HILL
        | GAME_TYPE_LAST_MAN_ON_THE_HILL
        | GAME_TYPE_TERRITORIES
        | GAME_TYPE_ASSASSIN => [340, 220, 240, 70, 130],
        _ => [400, 260, 180, 60, 100],
    }
}

#[derive(Debug, Clone, Copy)]
struct EvaluatedRow {
    role_idx: usize,
    cost: i64,
    min_count: i16,
    max_count: i16,
    tradable: bool,
    efficiency: i64,
    tie_break: u32,
}

pub fn plan_unit_trade<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    view: &UnitTradingView,
    difficulty: BotDifficulty,
    rng: &mut BotRng,
) -> Option<Vec<i16>> {
    if view.already_applied || view.rows.is_empty() || difficulty == BotDifficulty::Easy {
        return None;
    }

    let has_tradable = view
        .rows
        .iter()
        .any(|r| r.tradable && r.min_count < r.max_count);
    if !has_tradable {
        return None;
    }

    let jitter_span = match difficulty {
        BotDifficulty::Easy => return None,
        BotDifficulty::Normal => 8,
        BotDifficulty::Hard => 4,
    };

    let mut initial_spent = 0i64;
    let mut evaluated = Vec::with_capacity(view.rows.len());
    let mut role_present = [false; ROLE_COUNT];

    for row in &view.rows {
        let cost = i64::from(row.cost.max(0));
        initial_spent = initial_spent.saturating_add(i64::from(row.initial_count.max(0)) * cost);
        let profile = roles.definition_profile_for(world, row.monster_def_index);
        let r_idx = role_index(profile.role);
        let can_trade = row.tradable && row.min_count < row.max_count;
        if row.max_count > 0 && (can_trade || row.initial_count > 0) {
            role_present[r_idx] = true;
        }
        let jitter = i64::from(rng.next_range(-jitter_span, jitter_span));
        let base_val = i64::from(profile.unit_weight.max(100));
        let adjusted_val = ((base_val * (100 + jitter)) / 100).max(1);
        let efficiency = if cost > 0 {
            (adjusted_val * 100) / cost
        } else {
            adjusted_val * 100
        };
        evaluated.push(EvaluatedRow {
            role_idx: r_idx,
            cost,
            min_count: row.min_count,
            max_count: row.max_count,
            tradable: can_trade,
            efficiency,
            tie_break: rng.next_u32(),
        });
    }

    let total_budget = initial_spent.saturating_add(i64::from(view.available_points.max(0)));

    let mut counts = Vec::with_capacity(view.rows.len());
    let mut spent = 0i64;
    let mut role_spend = [0i64; ROLE_COUNT];

    for (row, eval) in view.rows.iter().zip(&evaluated) {
        let start = if eval.tradable {
            if eval.cost == 0 {
                eval.max_count
            } else {
                eval.min_count
            }
        } else {
            row.initial_count
        };
        if start < row.min_count || start > row.max_count {
            return None;
        }
        let row_spend = i64::from(start.max(0)) * eval.cost;
        spent = spent.saturating_add(row_spend);
        role_spend[eval.role_idx] = role_spend[eval.role_idx].saturating_add(row_spend);
        counts.push(start);
    }

    if spent > total_budget {
        return None;
    }

    let base_shares = base_role_shares(world.game_type());
    let present_sum: i64 = (0..ROLE_COUNT)
        .filter(|&r| role_present[r])
        .map(|r| base_shares[r])
        .sum();
    let mut target_spend = [0i64; ROLE_COUNT];
    if present_sum > 0 {
        for r in 0..ROLE_COUNT {
            if role_present[r] {
                let share = (base_shares[r] * 1000) / present_sum;
                target_spend[r] = (total_budget * share) / 1000;
            }
        }
    }

    let missing_role_bonus = match difficulty {
        BotDifficulty::Hard => 220i64,
        BotDifficulty::Normal | BotDifficulty::Easy => 190i64,
    };

    let mut remaining = total_budget - spent;
    let max_iterations: usize = evaluated
        .iter()
        .filter(|e| e.tradable)
        .map(|e| usize::try_from((e.max_count - e.min_count).max(0)).unwrap_or(0))
        .sum();

    for _ in 0..max_iterations {
        let mut best_idx: Option<usize> = None;
        let mut best_score = i64::MIN;
        let mut best_tie = 0u32;

        for (i, eval) in evaluated.iter().enumerate() {
            if !eval.tradable || counts[i] >= eval.max_count || eval.cost > remaining {
                continue;
            }
            let r = eval.role_idx;
            let cur_r = role_spend[r];
            let tgt_r = target_spend[r];
            let mult = if cur_r == 0 && tgt_r > 0 {
                missing_role_bonus
            } else if cur_r < tgt_r {
                let deficit_pct = ((tgt_r - cur_r) * 100) / tgt_r.max(1);
                100 + (deficit_pct * 80) / 100
            } else if r == 3 || r == 4 {
                25
            } else {
                let excess_pct = ((cur_r - tgt_r) * 100) / tgt_r.max(1);
                (100 - (excess_pct * 45) / 100).max(35)
            };

            let mut score = (eval.efficiency * mult) / 100;
            if counts[i] == 0 && eval.cost > 0 {
                score = (score * 108) / 100;
            }

            let better = match best_idx {
                None => true,
                Some(_) => score > best_score || (score == best_score && eval.tie_break > best_tie),
            };
            if better {
                best_idx = Some(i);
                best_score = score;
                best_tie = eval.tie_break;
            }
        }

        let Some(chosen) = best_idx else {
            break;
        };
        counts[chosen] = counts[chosen].saturating_add(1);
        let cost = evaluated[chosen].cost;
        remaining -= cost;
        role_spend[evaluated[chosen].role_idx] += cost;
    }

    if !verify_trade_invariants(view, &counts, total_budget) {
        return None;
    }
    let changed = counts
        .iter()
        .zip(&view.rows)
        .any(|(&c, r)| c != r.initial_count);
    changed.then_some(counts)
}

pub fn verify_trade_invariants(view: &UnitTradingView, counts: &[i16], total_budget: i64) -> bool {
    if counts.len() != view.rows.len() {
        return false;
    }
    let mut spent = 0i64;
    for (&count, row) in counts.iter().zip(&view.rows) {
        if !row.tradable {
            if count != row.initial_count {
                return false;
            }
        } else if count < row.min_count || count > row.max_count {
            return false;
        }
        spent = spent.saturating_add(i64::from(count.max(0)) * i64::from(row.cost.max(0)));
    }
    spent <= total_budget
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::roles::{UnitProfile, default_melee_profile};
    use crate::bot::strategy::{GAME_TYPE_BODY_COUNT, GAME_TYPE_CAPTURE_THE_FLAG};
    use crate::bot::world::{
        BotPlayerInfo, CellTerrainSample, ObjectiveFlagView, ProjectileFlightView,
        UnitTradeRowView, UnitView,
    };

    struct TradeTestWorld {
        game_type: i16,
        profiles: Vec<UnitProfile>,
    }

    impl BotWorldView for TradeTestWorld {
        fn current_tick(&self) -> u32 {
            0
        }
        fn is_game_over(&self) -> bool {
            false
        }
        fn is_pre_game(&self) -> bool {
            true
        }
        fn game_type(&self) -> i16 {
            self.game_type
        }
        fn game_state(&self) -> i16 {
            0
        }
        fn game_timer(&self) -> i32 {
            600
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
            self.profiles
                .get(def_idx)
                .copied()
                .unwrap_or_else(default_melee_profile)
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
    }

    fn profile(role: UnitRole, weight: i32) -> UnitProfile {
        UnitProfile {
            role,
            unit_weight: weight,
            ..default_melee_profile()
        }
    }

    #[test]
    fn trades_excess_melee_for_missing_artillery_and_healers() {
        let world = TradeTestWorld {
            game_type: GAME_TYPE_BODY_COUNT,
            profiles: vec![
                profile(UnitRole::MeleeVanguard, 200),
                profile(UnitRole::ExplosiveArtillery, 500),
                profile(UnitRole::HealerSupport, 380),
                profile(UnitRole::RangedDirect, 240),
            ],
        };
        let view = UnitTradingView {
            available_points: 0,
            already_applied: false,
            rows: vec![
                UnitTradeRowView {
                    monster_def_index: 0,
                    cost: 2,
                    initial_count: 15,
                    min_count: 2,
                    max_count: 18,
                    tradable: true,
                },
                UnitTradeRowView {
                    monster_def_index: 1,
                    cost: 5,
                    initial_count: 0,
                    min_count: 0,
                    max_count: 4,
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
                UnitTradeRowView {
                    monster_def_index: 3,
                    cost: 2,
                    initial_count: 0,
                    min_count: 0,
                    max_count: 8,
                    tradable: true,
                },
            ],
        };

        let mut roles = RoleCache::default();
        let mut rng = BotRng::new(42, 1);
        let counts = plan_unit_trade(&world, &mut roles, &view, BotDifficulty::Hard, &mut rng)
            .expect("hard bot should trade excess melee for missing roles");
        assert!(counts[0] < 15, "should sell some melee");
        assert!(counts[1] >= 1, "should buy artillery");
        assert!(counts[2] >= 1, "should buy healer");
        assert!(counts[3] >= 1, "should buy ranged");
        assert!(verify_trade_invariants(&view, &counts, 30));
    }

    #[test]
    fn easy_difficulty_and_already_applied_skip_trades() {
        let world = TradeTestWorld {
            game_type: GAME_TYPE_BODY_COUNT,
            profiles: vec![
                profile(UnitRole::MeleeVanguard, 200),
                profile(UnitRole::ExplosiveArtillery, 500),
            ],
        };
        let mut view = UnitTradingView {
            available_points: 10,
            already_applied: false,
            rows: vec![
                UnitTradeRowView {
                    monster_def_index: 0,
                    cost: 2,
                    initial_count: 5,
                    min_count: 0,
                    max_count: 10,
                    tradable: true,
                },
                UnitTradeRowView {
                    monster_def_index: 1,
                    cost: 5,
                    initial_count: 0,
                    min_count: 0,
                    max_count: 4,
                    tradable: true,
                },
            ],
        };
        let mut roles = RoleCache::default();
        let mut rng = BotRng::new(7, 1);
        assert!(
            plan_unit_trade(&world, &mut roles, &view, BotDifficulty::Easy, &mut rng).is_none()
        );
        view.already_applied = true;
        assert!(
            plan_unit_trade(&world, &mut roles, &view, BotDifficulty::Hard, &mut rng).is_none()
        );
    }

    #[test]
    fn fuzz_budget_and_bounds_invariants_across_varied_trade_tables() {
        let all_roles = [
            UnitRole::MeleeVanguard,
            UnitRole::RangedDirect,
            UnitRole::ExplosiveArtillery,
            UnitRole::Detonator,
            UnitRole::HealerSupport,
        ];
        let mut fuzz_rng = BotRng::new(0x5eed_cafe, 9);
        for case in 0..120 {
            let n_rows = fuzz_rng.next_range(1, 8) as usize;
            let mut profiles = Vec::with_capacity(n_rows);
            let mut rows = Vec::with_capacity(n_rows);
            let mut initial_spent = 0i64;
            for i in 0..n_rows {
                let role = all_roles[fuzz_rng.next_range(0, 4) as usize];
                let weight = fuzz_rng.next_range(120, 600);
                profiles.push(profile(role, weight));
                let cost = fuzz_rng.next_range(0, 8);
                let min_c = fuzz_rng.next_range(0, 3) as i16;
                let max_c = min_c + fuzz_rng.next_range(0, 10) as i16;
                let init_c = fuzz_rng.next_range(i32::from(min_c), i32::from(max_c)) as i16;
                let tradable = min_c < max_c && fuzz_rng.next_range(0, 4) > 0;
                initial_spent += i64::from(init_c) * i64::from(cost);
                rows.push(UnitTradeRowView {
                    monster_def_index: i,
                    cost,
                    initial_count: init_c,
                    min_count: min_c,
                    max_count: max_c,
                    tradable,
                });
            }
            let available_points = fuzz_rng.next_range(0, 12);
            let total_budget = initial_spent + i64::from(available_points);
            let view = UnitTradingView {
                available_points,
                rows,
                already_applied: false,
            };
            let world = TradeTestWorld {
                game_type: if case % 2 == 0 {
                    GAME_TYPE_BODY_COUNT
                } else {
                    GAME_TYPE_CAPTURE_THE_FLAG
                },
                profiles,
            };
            let diff = if case % 3 == 0 {
                BotDifficulty::Hard
            } else {
                BotDifficulty::Normal
            };
            let mut roles = RoleCache::default();
            let mut bot_rng = BotRng::new(case as u32 + 1, 2);
            if let Some(counts) = plan_unit_trade(&world, &mut roles, &view, diff, &mut bot_rng) {
                assert!(
                    verify_trade_invariants(&view, &counts, total_budget),
                    "invariants violated on case {case}"
                );
                assert!(
                    counts
                        .iter()
                        .zip(&view.rows)
                        .any(|(&c, r)| c != r.initial_count),
                    "returned counts must differ from initial on case {case}"
                );
            }
        }
    }
}
