use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use anyhow::{Context, bail};
use mandrake_common::FourCC;

use super::env::ArenaEnvironment;
use super::runner::{ArenaMatchOutcome, ArenaMatchSpec, run_bot_match_with_policies};
use super::{film_extension_for_game, game_slug};
use crate::params::BotParams;
use crate::policy::TacticalPolicyNet;

#[derive(Debug, Clone)]
pub struct BenchConfig {
    pub maps: Vec<FourCC>,
    pub modes: Vec<i16>,
    pub pairs: usize,
    pub seed_base: u32,
    pub max_ticks: u32,
    pub threads: usize,
    pub candidate: BotParams,
    pub baseline: BotParams,
}

#[derive(Debug, Clone)]
pub struct BenchSummary {
    pub total_games: usize,
    pub wins: usize,
    pub losses: usize,
    pub draws: usize,
    pub stops: usize,
    pub out_of_sync: usize,
    pub win_score_pct: f64,
    pub elo_delta: f64,
    pub elo_ci95_low: f64,
    pub elo_ci95_high: f64,
    pub damage_trade_ratio: f64,
    pub candidate_ff_ratio_pct: f64,
    pub baseline_ff_ratio_pct: f64,
    pub candidate_wet_dud_pct: f64,
    pub baseline_wet_dud_pct: f64,
    pub candidate_dodge_pct: f64,
    pub baseline_dodge_pct: f64,
    pub total_ticks: u64,
    pub elapsed_secs: f64,
    pub ticks_per_sec: f64,
}

pub fn run_mirrored_benchmark(
    env: &ArenaEnvironment,
    cfg: &BenchConfig,
) -> anyhow::Result<BenchSummary> {
    let default_policy = TacticalPolicyNet::default_for(env.game_kind());
    run_mirrored_policy_benchmark_with_films(env, cfg, default_policy, default_policy, None)
}

pub fn run_mirrored_policy_benchmark(
    env: &ArenaEnvironment,
    cfg: &BenchConfig,
    candidate_policy: TacticalPolicyNet,
    baseline_policy: TacticalPolicyNet,
) -> anyhow::Result<BenchSummary> {
    run_mirrored_policy_benchmark_with_films(env, cfg, candidate_policy, baseline_policy, None)
}

pub fn run_mirrored_policy_benchmark_with_films(
    env: &ArenaEnvironment,
    cfg: &BenchConfig,
    candidate_policy: TacticalPolicyNet,
    baseline_policy: TacticalPolicyNet,
    films_dir: Option<&Path>,
) -> anyhow::Result<BenchSummary> {
    let mut active_combos: Vec<(FourCC, i16)> = Vec::new();
    for &map in &cfg.maps {
        for &mode in &cfg.modes {
            if env.map_supports_mode(map, mode, 2) {
                active_combos.push((map, mode));
            }
        }
    }
    if active_combos.is_empty() {
        bail!(
            "none of the requested (map, mode) combinations {:?} x {:?} support >= 2 teams",
            cfg.maps,
            cfg.modes
        );
    }

    if let Some(dir) = films_dir {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("creating films directory {}", dir.display()))?;
    }
    let record_film = films_dir.is_some();

    let pairs = cfg.pairs.max(1);
    let mut jobs: Vec<(usize, bool, ArenaMatchSpec, [TacticalPolicyNet; 2])> =
        Vec::with_capacity(pairs * 2);
    for pair_idx in 0..pairs {
        let (map, game_type) = active_combos[pair_idx % active_combos.len()];
        let seed = mix_pair_seed(cfg.seed_base, pair_idx as u32);
        jobs.push((
            pair_idx,
            false,
            ArenaMatchSpec {
                map,
                game_type,
                seed,
                max_ticks: cfg.max_ticks,
                sides: vec![cfg.candidate, cfg.baseline],
                record_film,
            },
            [candidate_policy, baseline_policy],
        ));
        jobs.push((
            pair_idx,
            true,
            ArenaMatchSpec {
                map,
                game_type,
                seed,
                max_ticks: cfg.max_ticks,
                sides: vec![cfg.baseline, cfg.candidate],
                record_film,
            },
            [baseline_policy, candidate_policy],
        ));
    }

    let started = Instant::now();
    let results = execute_policy_jobs_parallel(env, &jobs, cfg.threads)?;
    let elapsed_secs = started.elapsed().as_secs_f64().max(1e-6);

    if let Some(dir) = films_dir {
        let slug = game_slug(env.game_kind());
        let ext = film_extension_for_game(env.game_kind());
        for ((pair_idx, swapped, spec, _), outcome) in jobs.iter().zip(results.iter()) {
            if let Some(bytes) = &outcome.film_bytes {
                let map_tag: String = spec
                    .map
                    .0
                    .iter()
                    .map(|&b| {
                        let ch = b as char;
                        if ch.is_ascii_alphanumeric() { ch } else { '_' }
                    })
                    .collect();
                let filename = format!(
                    "{slug}-{map_tag}-m{}-p{pair_idx:03}-s{}.{ext}",
                    spec.game_type,
                    usize::from(*swapped)
                );
                let out_path = dir.join(filename);
                std::fs::write(&out_path, bytes)
                    .with_context(|| format!("writing film {}", out_path.display()))?;
            }
        }
    }

    let mut wins = 0usize;
    let mut losses = 0usize;
    let mut draws = 0usize;
    let mut stops = 0usize;
    let mut out_of_sync = 0usize;
    let mut total_ticks = 0u64;

    let mut cand_dmg = 0i64;
    let mut base_dmg = 0i64;
    let mut cand_ff = 0i64;
    let mut base_ff = 0i64;
    let mut cand_media_throws = 0u64;
    let mut cand_wet_duds = 0u64;
    let mut base_media_throws = 0u64;
    let mut base_wet_duds = 0u64;
    let mut cand_threats = 0u64;
    let mut cand_dodges = 0u64;
    let mut base_threats = 0u64;
    let mut base_dodges = 0u64;

    let mut pair_scores = vec![0.0f64; pairs];

    for ((pair_idx, swapped, _, _), outcome) in jobs.iter().zip(results.iter()) {
        total_ticks += u64::from(outcome.end_tick);
        out_of_sync += outcome.out_of_sync;
        if outcome.stopped.is_some() {
            stops += 1;
        }
        let (cand_side, base_side) = if *swapped { (1usize, 0usize) } else { (0, 1) };
        match outcome.winner_side {
            Some(w) if w == cand_side => {
                wins += 1;
                pair_scores[*pair_idx] += 0.5;
            }
            Some(w) if w == base_side => {
                losses += 1;
            }
            _ => {
                draws += 1;
                pair_scores[*pair_idx] += 0.25;
            }
        }

        let cs = &outcome.sides[cand_side];
        let bs = &outcome.sides[base_side];
        cand_dmg += i64::from(cs.enemy_damage_dealt.max(0));
        base_dmg += i64::from(bs.enemy_damage_dealt.max(0));
        cand_ff += i64::from(cs.own_friendly_fire_damage.max(0));
        base_ff += i64::from(bs.own_friendly_fire_damage.max(0));
        cand_media_throws += u64::from(cs.media_sensitive_throws);
        cand_wet_duds += u64::from(cs.wet_dud_throws);
        base_media_throws += u64::from(bs.media_sensitive_throws);
        base_wet_duds += u64::from(bs.wet_dud_throws);
        cand_threats += u64::from(cs.incoming_projectile_threats);
        cand_dodges += u64::from(cs.dodged_projectiles);
        base_threats += u64::from(bs.incoming_projectile_threats);
        base_dodges += u64::from(bs.dodged_projectiles);
    }

    let total_games = jobs.len();
    let mean_p = (wins as f64 + 0.5 * draws as f64) / (total_games.max(1) as f64);
    let se_p = if pairs > 1 {
        let var: f64 = pair_scores
            .iter()
            .map(|&s| (s - mean_p) * (s - mean_p))
            .sum::<f64>()
            / ((pairs - 1) as f64);
        (var / (pairs as f64)).sqrt()
    } else {
        0.25
    };
    let elo_delta = score_to_elo(mean_p, total_games);
    let elo_ci95_low = score_to_elo(mean_p - 1.96 * se_p, total_games);
    let elo_ci95_high = score_to_elo(mean_p + 1.96 * se_p, total_games);

    let damage_trade_ratio = if base_dmg > 0 {
        (cand_dmg as f64) / (base_dmg as f64)
    } else if cand_dmg > 0 {
        2.0
    } else {
        1.0
    };
    let pct = |num: u64, den: u64| -> f64 {
        if den > 0 {
            100.0 * (num as f64) / (den as f64)
        } else {
            0.0
        }
    };

    Ok(BenchSummary {
        total_games,
        wins,
        losses,
        draws,
        stops,
        out_of_sync,
        win_score_pct: 100.0 * mean_p,
        elo_delta,
        elo_ci95_low,
        elo_ci95_high,
        damage_trade_ratio,
        candidate_ff_ratio_pct: pct(cand_ff as u64, (cand_dmg + cand_ff).max(0) as u64),
        baseline_ff_ratio_pct: pct(base_ff as u64, (base_dmg + base_ff).max(0) as u64),
        candidate_wet_dud_pct: pct(cand_wet_duds, cand_media_throws),
        baseline_wet_dud_pct: pct(base_wet_duds, base_media_throws),
        candidate_dodge_pct: pct(cand_dodges, cand_threats),
        baseline_dodge_pct: pct(base_dodges, base_threats),
        total_ticks,
        elapsed_secs,
        ticks_per_sec: (total_ticks as f64) / elapsed_secs,
    })
}

fn score_to_elo(raw_p: f64, games: usize) -> f64 {
    let eps = 0.5 / ((games.max(2) as f64) + 1.0);
    let p = raw_p.clamp(eps, 1.0 - eps);
    400.0 * (p / (1.0 - p)).log10()
}

pub(super) fn execute_jobs_parallel(
    env: &ArenaEnvironment,
    jobs: &[(usize, bool, ArenaMatchSpec)],
    requested_threads: usize,
) -> anyhow::Result<Vec<ArenaMatchOutcome>> {
    let default_policy = TacticalPolicyNet::default_for(env.game_kind());
    let default_policies = [default_policy, default_policy];
    let policy_jobs: Vec<(usize, bool, ArenaMatchSpec, [TacticalPolicyNet; 2])> = jobs
        .iter()
        .map(|(a, b, spec)| (*a, *b, spec.clone(), default_policies))
        .collect();
    execute_policy_jobs_parallel(env, &policy_jobs, requested_threads)
}

pub(super) fn execute_policy_jobs_parallel(
    env: &ArenaEnvironment,
    jobs: &[(usize, bool, ArenaMatchSpec, [TacticalPolicyNet; 2])],
    requested_threads: usize,
) -> anyhow::Result<Vec<ArenaMatchOutcome>> {
    let default_threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let worker_count = if requested_threads == 0 {
        default_threads
    } else {
        requested_threads
    }
    .clamp(1, jobs.len().max(1));

    if worker_count <= 1 || jobs.len() <= 1 {
        return jobs
            .iter()
            .map(|(_, _, spec, pols)| run_bot_match_with_policies(env, spec, Some(pols)))
            .collect();
    }

    let next_idx = AtomicUsize::new(0);
    let mut slots: Vec<Option<anyhow::Result<ArenaMatchOutcome>>> =
        (0..jobs.len()).map(|_| None).collect();
    let slots_mutex = std::sync::Mutex::new(&mut slots);

    std::thread::scope(|s| {
        for _ in 0..worker_count {
            s.spawn(|| {
                loop {
                    let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                    if idx >= jobs.len() {
                        break;
                    }
                    let res = run_bot_match_with_policies(env, &jobs[idx].2, Some(&jobs[idx].3));
                    let mut guard = slots_mutex.lock().unwrap_or_else(|e| e.into_inner());
                    guard[idx] = Some(res);
                }
            });
        }
    });

    slots
        .into_iter()
        .enumerate()
        .map(|(idx, opt)| opt.with_context(|| format!("missing arena job {idx}"))?)
        .collect()
}

pub(super) fn mix_pair_seed(base: u32, index: u32) -> u32 {
    let mut z = (u64::from(base) << 32) | u64::from(index);
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    let out = ((z ^ (z >> 31)) >> 16) as u32;
    if out == 0 { 1 } else { out }
}
