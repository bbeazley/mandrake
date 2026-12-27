use std::path::PathBuf;
use std::time::Instant;

use anyhow::bail;
use mandrake_common::FourCC;

use super::bench::{
    BenchConfig, BenchSummary, execute_jobs_parallel, execute_policy_jobs_parallel, mix_pair_seed,
    run_mirrored_benchmark, run_mirrored_policy_benchmark,
};
use super::env::ArenaEnvironment;
use super::runner::ArenaMatchSpec;
use crate::params::{BotDifficulty, BotParams, TUNABLE_I32_PARAMS};
use crate::policy::{
    POLICY_FORMATIONS, POLICY_HIDDEN, POLICY_MACRO_ACTIONS, POLICY_TARGET_FEATURES,
    POLICY_TASK_HIDDEN, TacticalPolicyNet,
};

#[derive(Debug, Clone)]
pub struct TrainConfig {
    pub maps: Vec<FourCC>,
    pub modes: Vec<i16>,
    pub generations: usize,
    pub population: usize,
    pub eval_pairs_per_candidate: usize,
    pub validation_pairs: usize,
    pub max_ticks: u32,
    pub seed: u64,
    pub threads: usize,
    pub initial: BotParams,
    pub checkpoint_path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct TrainGenerationReport {
    pub generation: usize,
    pub best_gen_fitness: f64,
    pub mean_gen_fitness: f64,
    pub promoted: bool,
    pub validation_elo_vs_initial: Option<f64>,
    pub elapsed_secs: f64,
}

#[derive(Debug, Clone)]
pub struct TrainOutcome {
    pub best_params: BotParams,
    pub history: Vec<TrainGenerationReport>,
    pub final_vs_initial: BenchSummary,
}

struct TrainerRng(u64);

impl TrainerRng {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x853c_49e6_748f_ea9b
        } else {
            seed
        })
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn next_f64_open(&mut self) -> f64 {
        let bits = (self.next_u64() >> 11) | 1;
        (bits as f64) * (1.0 / ((1u64 << 53) as f64))
    }

    fn next_standard_normal(&mut self) -> f64 {
        let u1 = self.next_f64_open();
        let u2 = self.next_f64_open();
        (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
    }
}

pub fn run_nes_training(env: &ArenaEnvironment, cfg: &TrainConfig) -> anyhow::Result<TrainOutcome> {
    let dim = TUNABLE_I32_PARAMS.len();
    let initial = cfg.initial.clamped_for_hard_training();
    let mut incumbent = initial;
    let mut mu = incumbent.to_unit_vector();
    let mut sigma = vec![0.16f64; dim];
    let mut rng = TrainerRng::new(cfg.seed);

    let half_pop = (cfg.population.max(4) / 2).max(2);
    let lambda = half_pop * 2;
    let weights = build_nes_rank_weights(lambda);
    let eta_mu = 0.60f64;
    let eta_sigma = 0.18f64;

    let mut active_combos: Vec<(FourCC, i16)> = Vec::new();
    for &map in &cfg.maps {
        for &mode in &cfg.modes {
            if env.map_supports_mode(map, mode, 2) {
                active_combos.push((map, mode));
            }
        }
    }
    if active_combos.is_empty() {
        bail!("no valid (map, mode) combinations available for training");
    }

    let mut history = Vec::with_capacity(cfg.generations);

    for gen_idx in 0..cfg.generations {
        let gen_start = Instant::now();
        let mut perturbations: Vec<Vec<f64>> = Vec::with_capacity(lambda);
        let mut candidates: Vec<BotParams> = Vec::with_capacity(lambda);

        for _ in 0..half_pop {
            let eps: Vec<f64> = (0..dim).map(|_| rng.next_standard_normal()).collect();
            let pos_vec: Vec<f64> = (0..dim)
                .map(|d| (mu[d] + sigma[d] * eps[d]).clamp(0.0, 1.0))
                .collect();
            let neg_vec: Vec<f64> = (0..dim)
                .map(|d| (mu[d] - sigma[d] * eps[d]).clamp(0.0, 1.0))
                .collect();
            let neg_eps: Vec<f64> = eps.iter().map(|e| -*e).collect();

            candidates.push(BotParams::from_unit_vector(incumbent, &pos_vec));
            perturbations.push(eps);
            candidates.push(BotParams::from_unit_vector(incumbent, &neg_vec));
            perturbations.push(neg_eps);
        }

        let eval_pairs = cfg.eval_pairs_per_candidate.max(1);
        let gen_seed_base = ((rng.next_u64() >> 16) as u32).max(1);
        let mut jobs: Vec<(usize, bool, ArenaMatchSpec)> =
            Vec::with_capacity(lambda * eval_pairs * 2);

        for (cand_idx, &cand_params) in candidates.iter().enumerate() {
            for p in 0..eval_pairs {
                let (map, game_type) = active_combos[(gen_idx + p) % active_combos.len()];
                let opponent = if p % 3 == 2 {
                    BotDifficulty::Normal.params_for(env.game_kind())
                } else {
                    incumbent
                };
                let seed = mix_pair_seed(gen_seed_base, p as u32);
                jobs.push((
                    cand_idx,
                    false,
                    ArenaMatchSpec {
                        map,
                        game_type,
                        seed,
                        max_ticks: cfg.max_ticks,
                        sides: vec![cand_params, opponent],
                        record_film: false,
                    },
                ));
                jobs.push((
                    cand_idx,
                    true,
                    ArenaMatchSpec {
                        map,
                        game_type,
                        seed,
                        max_ticks: cfg.max_ticks,
                        sides: vec![opponent, cand_params],
                        record_film: false,
                    },
                ));
            }
        }

        let outcomes = execute_jobs_parallel(env, &jobs, cfg.threads)?;
        let mut fitness = vec![0.0f64; lambda];
        let games_per_cand = (eval_pairs * 2) as f64;

        for ((cand_idx, swapped, _), out) in jobs.iter().zip(outcomes.iter()) {
            let (cs, bs) = if *swapped { (1usize, 0usize) } else { (0, 1) };
            if out.stopped.is_some() || out.out_of_sync > 0 {
                fitness[*cand_idx] -= 5_000.0;
                continue;
            }
            let win_pts = match out.winner_side {
                Some(w) if w == cs => 1_000.0,
                Some(w) if w == bs => 0.0,
                _ => 500.0,
            };
            let c_stat = &out.sides[cs];
            let b_stat = &out.sides[bs];
            let dmg_diff = f64::from(c_stat.enemy_damage_dealt - b_stat.enemy_damage_dealt);
            let trade_bonus = 220.0 * (dmg_diff / (dmg_diff.abs() + 2_000.0));
            let ff_pen = if c_stat.enemy_damage_dealt + c_stat.own_friendly_fire_damage > 0 {
                350.0 * f64::from(c_stat.own_friendly_fire_damage)
                    / f64::from(c_stat.enemy_damage_dealt + c_stat.own_friendly_fire_damage)
            } else {
                0.0
            };
            let wet_pen = if c_stat.media_sensitive_throws > 0 {
                250.0 * f64::from(c_stat.wet_dud_throws) / f64::from(c_stat.media_sensitive_throws)
            } else {
                0.0
            };
            fitness[*cand_idx] += (win_pts + trade_bonus - ff_pen - wet_pen) / games_per_cand;
        }

        let mut order: Vec<usize> = (0..lambda).collect();
        order.sort_by(|&a, &b| fitness[b].total_cmp(&fitness[a]));
        let best_idx = order[0];
        let best_gen_fitness = fitness[best_idx];
        let mean_gen_fitness = fitness.iter().sum::<f64>() / (lambda as f64);

        for d in 0..dim {
            let mut grad_mu = 0.0f64;
            let mut grad_sigma = 0.0f64;
            for (rank, &idx) in order.iter().enumerate() {
                let w = weights[rank];
                let e = perturbations[idx][d];
                grad_mu += w * e;
                grad_sigma += w * (e * e - 1.0);
            }
            mu[d] = (mu[d] + eta_mu * sigma[d] * grad_mu).clamp(0.0, 1.0);
            sigma[d] = (sigma[d] * (0.5 * eta_sigma * grad_sigma).exp()).clamp(0.04, 0.35);
        }

        let challenger = candidates[best_idx];
        let mut promoted = false;
        let mut val_elo = None;

        if challenger != incumbent {
            let val_summary = run_mirrored_benchmark(
                env,
                &BenchConfig {
                    maps: cfg.maps.clone(),
                    modes: cfg.modes.clone(),
                    pairs: cfg.validation_pairs.max(2),
                    seed_base: gen_seed_base.wrapping_add(0x5151),
                    max_ticks: cfg.max_ticks,
                    threads: cfg.threads,
                    candidate: challenger,
                    baseline: incumbent,
                },
            )?;
            val_elo = Some(val_summary.elo_delta);
            if val_summary.stops == 0
                && val_summary.out_of_sync == 0
                && (val_summary.wins > val_summary.losses
                    || (val_summary.wins == val_summary.losses
                        && val_summary.damage_trade_ratio > 1.03))
            {
                incumbent = challenger;
                promoted = true;
                if let Some(path) = &cfg.checkpoint_path {
                    let _ = incumbent.save_toml(path);
                }
            }
        }

        history.push(TrainGenerationReport {
            generation: gen_idx + 1,
            best_gen_fitness,
            mean_gen_fitness,
            promoted,
            validation_elo_vs_initial: val_elo,
            elapsed_secs: gen_start.elapsed().as_secs_f64(),
        });
    }

    let final_vs_initial = run_mirrored_benchmark(
        env,
        &BenchConfig {
            maps: cfg.maps.clone(),
            modes: cfg.modes.clone(),
            pairs: cfg.validation_pairs.max(4),
            seed_base: 0x4242_7777,
            max_ticks: cfg.max_ticks,
            threads: cfg.threads,
            candidate: incumbent,
            baseline: initial,
        },
    )?;

    if let Some(path) = &cfg.checkpoint_path {
        let _ = incumbent.save_toml(path);
    }

    Ok(TrainOutcome {
        best_params: incumbent,
        history,
        final_vs_initial,
    })
}

fn build_nes_rank_weights(lambda: usize) -> Vec<f64> {
    let half = (lambda as f64) / 2.0;
    let raw: Vec<f64> = (0..lambda)
        .map(|i| ((half + 1.0).ln() - ((i + 1) as f64).ln()).max(0.0))
        .collect();
    let sum: f64 = raw.iter().sum::<f64>().max(1e-9);
    let mean = 1.0 / (lambda as f64);
    raw.into_iter().map(|w| (w / sum) - mean).collect()
}

const POLICY_HEAD_DIM: usize = POLICY_MACRO_ACTIONS * POLICY_HIDDEN
    + POLICY_MACRO_ACTIONS
    + POLICY_FORMATIONS * POLICY_HIDDEN
    + POLICY_FORMATIONS
    + POLICY_TARGET_FEATURES
    + POLICY_TASK_HIDDEN
    + POLICY_TASK_HIDDEN;

#[derive(Debug, Clone)]
pub struct RefinePolicyConfig {
    pub maps: Vec<FourCC>,
    pub modes: Vec<i16>,
    pub generations: usize,
    pub population: usize,
    pub eval_pairs_per_candidate: usize,
    pub validation_pairs: usize,
    pub max_ticks: u32,
    pub anchor_l2: f64,
    pub seed: u64,
    pub threads: usize,
    pub initial: TacticalPolicyNet,
    pub checkpoint_path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct RefineGenerationReport {
    pub generation: usize,
    pub best_gen_fitness: f64,
    pub mean_gen_fitness: f64,
    pub anchor_rms_drift: f64,
    pub promoted: bool,
    pub validation_elo_vs_incumbent: Option<f64>,
    pub elapsed_secs: f64,
}

#[derive(Debug, Clone)]
pub struct RefinePolicyOutcome {
    pub best_policy: TacticalPolicyNet,
    pub anchor_rms_drift: f64,
    pub history: Vec<RefineGenerationReport>,
    pub final_vs_initial: BenchSummary,
}

pub fn run_policy_refinement(
    env: &ArenaEnvironment,
    cfg: &RefinePolicyConfig,
) -> anyhow::Result<RefinePolicyOutcome> {
    let mut active_combos: Vec<(FourCC, i16)> = Vec::new();
    for &map in &cfg.maps {
        for &mode in &cfg.modes {
            if env.map_supports_mode(map, mode, 2) {
                active_combos.push((map, mode));
            }
        }
    }
    if active_combos.is_empty() {
        bail!("no valid (map, mode) combinations available for policy refinement");
    }

    let anchor = cfg.initial;
    let theta_0 = extract_policy_head_vector(&anchor);
    let mut incumbent = anchor;
    let mut mu = theta_0.clone();
    let mut sigma = vec![0.06f64; POLICY_HEAD_DIM];
    for s in &mut sigma[POLICY_HEAD_DIM - 2 * POLICY_TASK_HIDDEN..] {
        *s = 0.02;
    }
    let mut rng = TrainerRng::new(cfg.seed);

    let half_pop = (cfg.population.max(4) / 2).max(2);
    let lambda = half_pop * 2;
    let weights = build_nes_rank_weights(lambda);
    let eta_mu = 0.22f64;
    let eta_sigma = 0.08f64;
    let anchor_l2 = cfg.anchor_l2.max(0.0);
    let hard_params = BotDifficulty::Hard.params_for(env.game_kind());
    let normal_params = BotDifficulty::Normal.params_for(env.game_kind());
    let hard_v2 = BotParams {
        use_learned_policy: false,
        policy_weight_pct: 0,
        ..hard_params
    };

    let mut history = Vec::with_capacity(cfg.generations);

    for gen_idx in 0..cfg.generations {
        let gen_start = Instant::now();
        let mut perturbations: Vec<Vec<f64>> = Vec::with_capacity(lambda);
        let mut candidate_thetas: Vec<Vec<f64>> = Vec::with_capacity(lambda);
        let mut candidates: Vec<TacticalPolicyNet> = Vec::with_capacity(lambda);

        for _ in 0..half_pop {
            let eps: Vec<f64> = (0..POLICY_HEAD_DIM)
                .map(|_| rng.next_standard_normal())
                .collect();
            let pos_vec: Vec<f64> = (0..POLICY_HEAD_DIM)
                .map(|d| clamp_policy_head_coord(d, mu[d] + sigma[d] * eps[d], theta_0[d]))
                .collect();
            let neg_vec: Vec<f64> = (0..POLICY_HEAD_DIM)
                .map(|d| clamp_policy_head_coord(d, mu[d] - sigma[d] * eps[d], theta_0[d]))
                .collect();
            let neg_eps: Vec<f64> = eps.iter().map(|e| -*e).collect();

            candidates.push(apply_policy_head_vector(anchor, &pos_vec));
            candidate_thetas.push(pos_vec);
            perturbations.push(eps);

            candidates.push(apply_policy_head_vector(anchor, &neg_vec));
            candidate_thetas.push(neg_vec);
            perturbations.push(neg_eps);
        }

        let eval_pairs = cfg.eval_pairs_per_candidate.max(1);
        let gen_seed_base = ((rng.next_u64() >> 16) as u32).max(1);
        let mut jobs: Vec<(usize, bool, ArenaMatchSpec, [TacticalPolicyNet; 2])> =
            Vec::with_capacity(lambda * eval_pairs * 2);

        for (cand_idx, &cand_pol) in candidates.iter().enumerate() {
            for p in 0..eval_pairs {
                let (map, game_type) = active_combos[(gen_idx + p) % active_combos.len()];
                let (opp_params, opp_pol) = match p % 3 {
                    0 => (hard_params, incumbent),
                    1 => (hard_v2, TacticalPolicyNet::ZERO),
                    _ => (normal_params, anchor),
                };
                let seed = mix_pair_seed(gen_seed_base, p as u32);
                jobs.push((
                    cand_idx,
                    false,
                    ArenaMatchSpec {
                        map,
                        game_type,
                        seed,
                        max_ticks: cfg.max_ticks,
                        sides: vec![hard_params, opp_params],
                        record_film: false,
                    },
                    [cand_pol, opp_pol],
                ));
                jobs.push((
                    cand_idx,
                    true,
                    ArenaMatchSpec {
                        map,
                        game_type,
                        seed,
                        max_ticks: cfg.max_ticks,
                        sides: vec![opp_params, hard_params],
                        record_film: false,
                    },
                    [opp_pol, cand_pol],
                ));
            }
        }

        let outcomes = execute_policy_jobs_parallel(env, &jobs, cfg.threads)?;
        let mut fitness = vec![0.0f64; lambda];
        let games_per_cand = (eval_pairs * 2) as f64;

        for ((cand_idx, swapped, _, _), out) in jobs.iter().zip(outcomes.iter()) {
            let (cs, bs) = if *swapped { (1usize, 0usize) } else { (0, 1) };
            if out.stopped.is_some() || out.out_of_sync > 0 {
                fitness[*cand_idx] -= 5_000.0;
                continue;
            }
            let win_pts = match out.winner_side {
                Some(w) if w == cs => 1_000.0,
                Some(w) if w == bs => 0.0,
                _ => 500.0,
            };
            let c_stat = &out.sides[cs];
            let b_stat = &out.sides[bs];
            let dmg_diff = f64::from(c_stat.enemy_damage_dealt - b_stat.enemy_damage_dealt);
            let trade_bonus = 220.0 * (dmg_diff / (dmg_diff.abs() + 2_000.0));
            let ff_pen = if c_stat.enemy_damage_dealt + c_stat.own_friendly_fire_damage > 0 {
                350.0 * f64::from(c_stat.own_friendly_fire_damage)
                    / f64::from(c_stat.enemy_damage_dealt + c_stat.own_friendly_fire_damage)
            } else {
                0.0
            };
            let wet_pen = if c_stat.media_sensitive_throws > 0 {
                250.0 * f64::from(c_stat.wet_dud_throws) / f64::from(c_stat.media_sensitive_throws)
            } else {
                0.0
            };
            fitness[*cand_idx] += (win_pts + trade_bonus - ff_pen - wet_pen) / games_per_cand;
        }

        for cand_idx in 0..lambda {
            let msq = head_mean_sq_diff(&candidate_thetas[cand_idx], &theta_0);
            fitness[cand_idx] -= anchor_l2 * 1_600.0 * msq;
        }

        let mut order: Vec<usize> = (0..lambda).collect();
        order.sort_by(|&a, &b| fitness[b].total_cmp(&fitness[a]));
        let best_idx = order[0];
        let best_gen_fitness = fitness[best_idx];
        let mean_gen_fitness = fitness.iter().sum::<f64>() / (lambda as f64);

        let mut next_mu = mu.clone();
        for d in 0..POLICY_HEAD_DIM {
            let mut grad_mu = 0.0f64;
            let mut grad_sigma = 0.0f64;
            for (rank, &idx) in order.iter().enumerate() {
                let w = weights[rank];
                let e = perturbations[idx][d];
                grad_mu += w * e;
                grad_sigma += w * (e * e - 1.0);
            }
            let anchor_pull = anchor_l2 * (mu[d] - theta_0[d]);
            next_mu[d] = clamp_policy_head_coord(
                d,
                mu[d] + eta_mu * (sigma[d] * grad_mu - anchor_pull),
                theta_0[d],
            );
            let (s_min, s_max) = if d >= POLICY_HEAD_DIM - 2 * POLICY_TASK_HIDDEN {
                (0.01, 0.04)
            } else {
                (0.025, 0.14)
            };
            sigma[d] = (sigma[d] * (0.5 * eta_sigma * grad_sigma).exp()).clamp(s_min, s_max);
        }

        let challenger = candidates[best_idx];
        let mut promoted = false;
        let mut val_elo = None;

        if challenger != incumbent {
            let val_summary = run_mirrored_policy_benchmark(
                env,
                &BenchConfig {
                    maps: cfg.maps.clone(),
                    modes: cfg.modes.clone(),
                    pairs: cfg.validation_pairs.max(2),
                    seed_base: gen_seed_base.wrapping_add(0x6161),
                    max_ticks: cfg.max_ticks,
                    threads: cfg.threads,
                    candidate: hard_params,
                    baseline: hard_params,
                },
                challenger,
                incumbent,
            )?;
            val_elo = Some(val_summary.elo_delta);
            let min_edge = if cfg.validation_pairs >= 8 { 2 } else { 1 };
            if val_summary.stops == 0
                && val_summary.out_of_sync == 0
                && val_summary.wins >= val_summary.losses + min_edge
                && val_summary.damage_trade_ratio >= 1.01
            {
                incumbent = challenger;
                mu = extract_policy_head_vector(&incumbent);
                promoted = true;
                if let Some(path) = &cfg.checkpoint_path {
                    let _ = incumbent.save_toml(path);
                }
            } else {
                for d in 0..POLICY_HEAD_DIM {
                    mu[d] = 0.75 * mu[d] + 0.25 * next_mu[d];
                }
            }
        }

        let incumbent_theta = extract_policy_head_vector(&incumbent);
        let anchor_rms_drift = head_mean_sq_diff(&incumbent_theta, &theta_0).sqrt();

        history.push(RefineGenerationReport {
            generation: gen_idx + 1,
            best_gen_fitness,
            mean_gen_fitness,
            anchor_rms_drift,
            promoted,
            validation_elo_vs_incumbent: val_elo,
            elapsed_secs: gen_start.elapsed().as_secs_f64(),
        });
    }

    let mut final_vs_initial = run_mirrored_policy_benchmark(
        env,
        &BenchConfig {
            maps: cfg.maps.clone(),
            modes: cfg.modes.clone(),
            pairs: cfg.validation_pairs.max(4),
            seed_base: 0x5353_8888,
            max_ticks: cfg.max_ticks,
            threads: cfg.threads,
            candidate: hard_params,
            baseline: hard_params,
        },
        incumbent,
        anchor,
    )?;

    if incumbent != anchor
        && (final_vs_initial.stops > 0
            || final_vs_initial.out_of_sync > 0
            || (final_vs_initial.elo_delta < -20.0 && final_vs_initial.damage_trade_ratio < 0.99))
    {
        incumbent = anchor;
        final_vs_initial = run_mirrored_policy_benchmark(
            env,
            &BenchConfig {
                maps: cfg.maps.clone(),
                modes: cfg.modes.clone(),
                pairs: cfg.validation_pairs.max(4),
                seed_base: 0x5353_8888,
                max_ticks: cfg.max_ticks,
                threads: cfg.threads,
                candidate: hard_params,
                baseline: hard_params,
            },
            incumbent,
            anchor,
        )?;
    }

    if let Some(path) = &cfg.checkpoint_path {
        let _ = incumbent.save_toml(path);
    }

    let final_theta = extract_policy_head_vector(&incumbent);
    let anchor_rms_drift = head_mean_sq_diff(&final_theta, &theta_0).sqrt();

    Ok(RefinePolicyOutcome {
        best_policy: incumbent,
        anchor_rms_drift,
        history,
        final_vs_initial,
    })
}

fn extract_policy_head_vector(net: &TacticalPolicyNet) -> Vec<f64> {
    let mut out = Vec::with_capacity(POLICY_HEAD_DIM);
    for row in &net.macro_w {
        for &w in row {
            out.push(f64::from(w) / 256.0);
        }
    }
    for &b in &net.macro_b {
        out.push(f64::from(b) / 65_536.0);
    }
    for row in &net.form_w {
        for &w in row {
            out.push(f64::from(w) / 256.0);
        }
    }
    for &b in &net.form_b {
        out.push(f64::from(b) / 65_536.0);
    }
    for &w in &net.target_w {
        out.push(f64::from(w) / 256.0);
    }
    for &b in &net.task_b1 {
        out.push(f64::from(b) / 65_536.0);
    }
    for &w in &net.task_w2 {
        out.push(f64::from(w) / 256.0);
    }
    debug_assert_eq!(out.len(), POLICY_HEAD_DIM);
    out
}

fn apply_policy_head_vector(base: TacticalPolicyNet, vec: &[f64]) -> TacticalPolicyNet {
    let q_i16 = |x: f64| -> i16 { (x * 256.0).round().clamp(-32_000.0, 32_000.0) as i16 };
    let q_b32 = |x: f64| -> i32 { (x * 65_536.0).round().clamp(-1.0e9, 1.0e9) as i32 };

    let mut out = base;
    let mut off = 0usize;
    for row in &mut out.macro_w {
        for w in row.iter_mut() {
            *w = q_i16(vec[off]);
            off += 1;
        }
    }
    for b in &mut out.macro_b {
        *b = q_b32(vec[off]);
        off += 1;
    }
    for row in &mut out.form_w {
        for w in row.iter_mut() {
            *w = q_i16(vec[off]);
            off += 1;
        }
    }
    for b in &mut out.form_b {
        *b = q_b32(vec[off]);
        off += 1;
    }
    for w in &mut out.target_w {
        *w = q_i16(vec[off]);
        off += 1;
    }
    for b in &mut out.task_b1 {
        *b = q_b32(vec[off]);
        off += 1;
    }
    for w in &mut out.task_w2 {
        *w = q_i16(vec[off]);
        off += 1;
    }
    debug_assert_eq!(off, POLICY_HEAD_DIM);
    out
}

fn clamp_policy_head_coord(d: usize, val: f64, anchor_val: f64) -> f64 {
    let task_b1_start = POLICY_HEAD_DIM - 2 * POLICY_TASK_HIDDEN;
    let task_w2_start = POLICY_HEAD_DIM - POLICY_TASK_HIDDEN;
    if d < task_b1_start {
        val.clamp(-8.0, 8.0)
    } else if d < task_w2_start {
        val.clamp(anchor_val - 0.06, anchor_val + 0.06)
    } else if anchor_val > 0.0 {
        val.clamp(0.08, 0.36)
    } else if anchor_val < 0.0 {
        val.clamp(-0.36, -0.08)
    } else {
        val.clamp(-0.36, 0.36)
    }
}

fn head_mean_sq_diff(a: &[f64], b: &[f64]) -> f64 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let sum: f64 = a
        .iter()
        .zip(b.iter())
        .map(|(&x, &y)| {
            let d = x - y;
            d * d
        })
        .sum();
    sum / (a.len() as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_head_vector_roundtrips_task_b1_and_task_w2_while_anchoring_first_layers() {
        let base = TacticalPolicyNet::TRAINED_V3;
        let mut vec = extract_policy_head_vector(&base);
        assert_eq!(vec.len(), POLICY_HEAD_DIM);
        let exact_roundtrip = apply_policy_head_vector(base, &vec);
        assert_eq!(exact_roundtrip, base);

        let task_b1_off = POLICY_HEAD_DIM - 2 * POLICY_TASK_HIDDEN;
        let task_w2_off = POLICY_HEAD_DIM - POLICY_TASK_HIDDEN;
        vec[task_b1_off] = -0.375;
        vec[task_w2_off + 3] = 0.625;
        let updated = apply_policy_head_vector(base, &vec);
        assert_eq!(updated.w1, base.w1);
        assert_eq!(updated.b1, base.b1);
        assert_eq!(updated.task_w1, base.task_w1);
        assert_eq!(updated.task_b1[0], -24_576);
        assert_eq!(updated.task_w2[3], 160);
        assert!(head_mean_sq_diff(&vec, &extract_policy_head_vector(&base)) > 0.0);
    }
}
