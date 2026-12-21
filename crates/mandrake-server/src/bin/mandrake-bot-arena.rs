use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow, bail};
use mandrake_common::FourCC;
use mandrake_server::bot::arena::{
    ArenaEnvironment, BenchConfig, TrainConfig, run_mirrored_benchmark, run_nes_training,
};
use mandrake_server::bot::params::{BotDifficulty, BotParams};
use mandrake_server::config::{Config, ResolvedConfig};

fn main() -> anyhow::Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help") {
        print_usage();
        return Ok(());
    }

    let subcmd = args.remove(0);
    match subcmd.as_str() {
        "bench" => cmd_bench(&args),
        "train" => cmd_train(&args),
        other => bail!("unknown subcommand {other:?} (expected 'bench' or 'train')"),
    }
}

fn print_usage() {
    println!(
        "Usage:\n\
         \x20 mandrake-bot-arena bench [options]\n\
         \x20   --data-dir <PATH>        Myth II folder (defaults to MYTH2_DATA_DIR / auto-detect)\n\
         \x20   --myth3-dir <PATH>       Optional Myth III folder for M3-in-M2 maps\n\
         \x20   --maps <LIST>            Comma-separated 4CC mesh IDs (default: 85gi,10ph,50gu)\n\
         \x20   --modes <LIST>           Comma-separated game types (default: 0,2,9)\n\
         \x20   --pairs <N>              Mirrored-seed pairs (default: 30 -> 60 matches)\n\
         \x20   --max-ticks <T>          Match time limit in ticks (default: 5400)\n\
         \x20   --seed <U32>             Base seed (default: 20261221)\n\
         \x20   --threads <N>            Worker threads (0 = available_parallelism)\n\
         \x20   --candidate <TIER|TOML>  easy | normal | hard | path/to/params.toml (default: hard)\n\
         \x20   --baseline <TIER|TOML>   easy | normal | hard | path/to/params.toml (default: normal)\n\n\
         \x20 mandrake-bot-arena train [options]\n\
         \x20   --data-dir <PATH>        Myth II folder\n\
         \x20   --myth3-dir <PATH>       Optional Myth III folder\n\
         \x20   --maps <LIST>            Comma-separated 4CC mesh IDs (default: 85gi,10ph,50gu)\n\
         \x20   --modes <LIST>           Comma-separated game types (default: 0,2,9)\n\
         \x20   --generations <N>        NES generations (default: 8)\n\
         \x20   --population <N>         Antithetic candidates per generation (default: 8)\n\
         \x20   --eval-pairs <N>         Mirrored pairs per candidate (default: 6)\n\
         \x20   --val-pairs <N>          Validation mirrored pairs for promotion (default: 15)\n\
         \x20   --max-ticks <T>          Match time limit in ticks (default: 4500)\n\
         \x20   --seed <U64>             Trainer RNG seed (default: 20261221)\n\
         \x20   --threads <N>            Worker threads (0 = available_parallelism)\n\
         \x20   --init <TIER|TOML>       Starting parameters (default: hard)\n\
         \x20   --out <PATH.toml>        Output TOML path for best evolved parameters"
    );
}

fn cmd_bench(args: &[String]) -> anyhow::Result<()> {
    let mut data_dir: Option<PathBuf> = None;
    let mut myth3_dir: Option<PathBuf> = None;
    let mut maps_raw = String::from("85gi,10ph,50gu");
    let mut modes_raw = String::from("0,2,9");
    let mut pairs = 30usize;
    let mut max_ticks = 5_400u32;
    let mut seed_base = 20_261_221u32;
    let mut threads = 0usize;
    let mut candidate_spec = String::from("hard");
    let mut baseline_spec = String::from("normal");

    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        if matches!(flag, "-h" | "--help") {
            print_usage();
            return Ok(());
        }
        let val = args
            .get(i + 1)
            .with_context(|| format!("missing value for {flag}"))?;
        match flag {
            "--data-dir" => data_dir = Some(PathBuf::from(val)),
            "--myth3-dir" => myth3_dir = Some(PathBuf::from(val)),
            "--maps" => maps_raw = val.clone(),
            "--modes" => modes_raw = val.clone(),
            "--pairs" => pairs = val.parse().context("invalid --pairs")?,
            "--max-ticks" => max_ticks = val.parse().context("invalid --max-ticks")?,
            "--seed" => seed_base = val.parse().context("invalid --seed")?,
            "--threads" => threads = val.parse().context("invalid --threads")?,
            "--candidate" => candidate_spec = val.clone(),
            "--baseline" => baseline_spec = val.clone(),
            other => bail!("unknown bench option {other:?}"),
        }
        i += 2;
    }

    let resolved_dir = resolve_myth2_dir(data_dir)?;
    let maps = parse_maps(&maps_raw)?;
    let modes = parse_modes(&modes_raw)?;
    let candidate = parse_params_spec(&candidate_spec)?;
    let baseline = parse_params_spec(&baseline_spec)?;

    let env = ArenaEnvironment::load(&resolved_dir, myth3_dir.as_deref(), &maps)?;
    println!(
        "Running mirrored benchmark: {} ({candidate_spec}) vs {} ({baseline_spec}) | {} pairs ({} games) | maps={} | modes={modes:?} | max_ticks={max_ticks}",
        describe_tier(&candidate),
        describe_tier(&baseline),
        pairs,
        pairs * 2,
        maps_raw,
    );

    let summary = run_mirrored_benchmark(
        &env,
        &BenchConfig {
            maps,
            modes,
            pairs,
            seed_base,
            max_ticks,
            threads,
            candidate,
            baseline,
        },
    )?;

    print_bench_summary(&candidate_spec, &baseline_spec, &summary);
    if summary.stops > 0 || summary.out_of_sync > 0 {
        bail!(
            "benchmark encountered simulation stops ({}) or OOS ({})",
            summary.stops,
            summary.out_of_sync
        );
    }
    Ok(())
}

fn cmd_train(args: &[String]) -> anyhow::Result<()> {
    let mut data_dir: Option<PathBuf> = None;
    let mut myth3_dir: Option<PathBuf> = None;
    let mut maps_raw = String::from("85gi,10ph,50gu");
    let mut modes_raw = String::from("0,2,9");
    let mut generations = 8usize;
    let mut population = 8usize;
    let mut eval_pairs = 6usize;
    let mut val_pairs = 15usize;
    let mut max_ticks = 4_500u32;
    let mut seed = 20_261_221u64;
    let mut threads = 0usize;
    let mut init_spec = String::from("hard");
    let mut out_path: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        if matches!(flag, "-h" | "--help") {
            print_usage();
            return Ok(());
        }
        let val = args
            .get(i + 1)
            .with_context(|| format!("missing value for {flag}"))?;
        match flag {
            "--data-dir" => data_dir = Some(PathBuf::from(val)),
            "--myth3-dir" => myth3_dir = Some(PathBuf::from(val)),
            "--maps" => maps_raw = val.clone(),
            "--modes" => modes_raw = val.clone(),
            "--generations" => generations = val.parse().context("invalid --generations")?,
            "--population" => population = val.parse().context("invalid --population")?,
            "--eval-pairs" => eval_pairs = val.parse().context("invalid --eval-pairs")?,
            "--val-pairs" => val_pairs = val.parse().context("invalid --val-pairs")?,
            "--max-ticks" => max_ticks = val.parse().context("invalid --max-ticks")?,
            "--seed" => seed = val.parse().context("invalid --seed")?,
            "--threads" => threads = val.parse().context("invalid --threads")?,
            "--init" => init_spec = val.clone(),
            "--out" => out_path = Some(PathBuf::from(val)),
            other => bail!("unknown train option {other:?}"),
        }
        i += 2;
    }

    let resolved_dir = resolve_myth2_dir(data_dir)?;
    let maps = parse_maps(&maps_raw)?;
    let modes = parse_modes(&modes_raw)?;
    let initial = parse_params_spec(&init_spec)?.clamped_for_hard_training();
    let env = ArenaEnvironment::load(&resolved_dir, myth3_dir.as_deref(), &maps)?;

    println!(
        "Starting NES training: generations={generations} population={population} eval_pairs={eval_pairs} val_pairs={val_pairs} maps={maps_raw} modes={modes:?} max_ticks={max_ticks}"
    );

    let outcome = run_nes_training(
        &env,
        &TrainConfig {
            maps,
            modes,
            generations,
            population,
            eval_pairs_per_candidate: eval_pairs,
            validation_pairs: val_pairs,
            max_ticks,
            seed,
            threads,
            initial,
            checkpoint_path: out_path.clone(),
        },
    )?;

    for rep in &outcome.history {
        println!(
            "  gen {:2}: best_fit={:7.1} mean_fit={:7.1} promoted={} val_elo={} ({:.1}s)",
            rep.generation,
            rep.best_gen_fitness,
            rep.mean_gen_fitness,
            rep.promoted,
            rep.validation_elo_vs_initial
                .map_or_else(|| String::from("-"), |e| format!("{e:+.1}")),
            rep.elapsed_secs
        );
    }

    println!("\nFinal evolved HARD vs initial HARD:");
    print_bench_summary("evolved-hard", &init_spec, &outcome.final_vs_initial);

    if let Some(path) = &out_path {
        outcome
            .best_params
            .save_toml(path)
            .map_err(|e| anyhow!("{e}"))?;
        println!("Saved evolved TOML to {}", path.display());
    }

    println!(
        "\nRust constant literal:\n{}",
        outcome.best_params.to_rust_const("HARD")
    );
    Ok(())
}

fn print_bench_summary(
    cand_name: &str,
    base_name: &str,
    s: &mandrake_server::bot::arena::BenchSummary,
) {
    println!(
        "Results ({cand_name} vs {base_name}):\n\
         \x20 W / L / D:            {} / {} / {}  ({} games, score {:.1}%)\n\
         \x20 Elo delta (95% CI):   {:+.1}  [{:+.1}, {:+.1}]\n\
         \x20 Damage trade ratio:   {:.3}x\n\
         \x20 Friendly-fire ratio:  cand {:.2}% | base {:.2}%\n\
         \x20 Wet-dud throw rate:   cand {:.2}% | base {:.2}%\n\
         \x20 Projectile dodge %:   cand {:.2}% | base {:.2}%\n\
         \x20 Stops / OOS:          {} / {}\n\
         \x20 Throughput:           {} ticks in {:.2}s ({:.0} ticks/sec)",
        s.wins,
        s.losses,
        s.draws,
        s.total_games,
        s.win_score_pct,
        s.elo_delta,
        s.elo_ci95_low,
        s.elo_ci95_high,
        s.damage_trade_ratio,
        s.candidate_ff_ratio_pct,
        s.baseline_ff_ratio_pct,
        s.candidate_wet_dud_pct,
        s.baseline_wet_dud_pct,
        s.candidate_dodge_pct,
        s.baseline_dodge_pct,
        s.stops,
        s.out_of_sync,
        s.total_ticks,
        s.elapsed_secs,
        s.ticks_per_sec,
    );
}

fn resolve_myth2_dir(explicit: Option<PathBuf>) -> anyhow::Result<PathBuf> {
    if let Some(dir) = explicit {
        return Ok(dir);
    }
    if let Some(env_dir) = std::env::var_os("MYTH2_DATA_DIR")
        && !env_dir.is_empty()
    {
        return Ok(PathBuf::from(env_dir));
    }
    match Config::resolve_default()? {
        ResolvedConfig::LoadedFile { config, .. } | ResolvedConfig::AutoDiscovered(config) => {
            Ok(config.data_dir)
        }
    }
}

fn parse_maps(raw: &str) -> anyhow::Result<Vec<FourCC>> {
    let mut out = Vec::new();
    for item in raw.split(',') {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let bytes = trimmed.as_bytes();
        if bytes.len() > 4 {
            bail!("map tag {trimmed:?} must be at most 4 ASCII bytes");
        }
        let mut padded = [b' '; 4];
        padded[..bytes.len()].copy_from_slice(bytes);
        out.push(FourCC::new(padded));
    }
    if out.is_empty() {
        bail!("at least one map must be provided");
    }
    Ok(out)
}

fn parse_modes(raw: &str) -> anyhow::Result<Vec<i16>> {
    let mut out = Vec::new();
    for item in raw.split(',') {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let m: i16 = trimmed
            .parse()
            .with_context(|| format!("invalid game mode {trimmed:?}"))?;
        out.push(m);
    }
    if out.is_empty() {
        bail!("at least one game mode must be provided");
    }
    Ok(out)
}

fn parse_params_spec(spec: &str) -> anyhow::Result<BotParams> {
    if let Some(diff) = BotDifficulty::parse(spec) {
        return Ok(diff.params());
    }
    BotParams::load_toml(Path::new(spec)).map_err(|e| anyhow!("{e}"))
}

fn describe_tier(p: &BotParams) -> &'static str {
    if *p == BotParams::EASY {
        "Easy"
    } else if *p == BotParams::NORMAL {
        "Normal"
    } else if *p == BotParams::HARD {
        "Hard"
    } else {
        "Custom"
    }
}
