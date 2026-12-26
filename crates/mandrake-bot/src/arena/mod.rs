use anyhow::{Context, bail};
use mandrake_net::game_kind::GameKind;

mod bench;
mod env;
mod runner;
mod train;

pub use bench::{
    BenchConfig, BenchSummary, run_mirrored_benchmark, run_mirrored_policy_benchmark,
    run_mirrored_policy_benchmark_with_films,
};
pub use env::ArenaEnvironment;
pub use runner::{
    ArenaMatchOutcome, ArenaMatchSpec, SideTelemetry, run_bot_match, run_bot_match_with_env,
    run_bot_match_with_policies,
};
pub use train::{
    RefineGenerationReport, RefinePolicyConfig, RefinePolicyOutcome, TrainConfig,
    TrainGenerationReport, TrainOutcome, run_nes_training, run_policy_refinement,
};

pub(super) const ARENA_BOT_NAMES: [&[u8]; 4] = [
    b"[Bot] Alpha",
    b"[Bot] Bravo",
    b"[Bot] Charlie",
    b"[Bot] Delta",
];

pub(super) const ARENA_BOT_COLORS: [[u16; 8]; 4] = [
    [0xd800, 0x2400, 0x2400, 0, 0xf000, 0xc800, 0x3000, 0],
    [0x2000, 0x5800, 0xd800, 0, 0xd800, 0xd800, 0xe800, 0],
    [0x2400, 0xa800, 0x3400, 0, 0xe000, 0xd000, 0x6000, 0],
    [0xe800, 0xb800, 0x1800, 0, 0x3800, 0x2800, 0x1800, 0],
];

pub fn parse_arena_game_kind(raw: &str) -> anyhow::Result<GameKind> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("myth2") || trimmed.eq_ignore_ascii_case("m2") {
        Ok(GameKind::Myth2)
    } else if trimmed.eq_ignore_ascii_case("tfl")
        || trimmed.eq_ignore_ascii_case("myth1")
        || trimmed.eq_ignore_ascii_case("m1")
    {
        Ok(GameKind::Tfl)
    } else if trimmed.eq_ignore_ascii_case("myth3") || trimmed.eq_ignore_ascii_case("m3") {
        Ok(GameKind::Myth3)
    } else {
        bail!("unknown --game {raw:?} (expected myth2, tfl, or myth3)")
    }
}

pub fn parse_arena_plugins(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

pub fn parse_arena_game_types(raw: &str) -> anyhow::Result<Vec<i16>> {
    let mut out = Vec::new();
    for item in raw.split(',') {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let m: i16 = trimmed
            .parse()
            .with_context(|| format!("invalid game type {trimmed:?}"))?;
        anyhow::ensure!(
            (0..=12).contains(&m),
            "invalid game type {m} (expected 0..=12)"
        );
        out.push(m);
    }
    if out.is_empty() {
        bail!("at least one game type must be provided");
    }
    Ok(out)
}

pub const fn game_slug(game: GameKind) -> &'static str {
    match game {
        GameKind::Myth2 => "myth2",
        GameKind::Tfl => "tfl",
        GameKind::Myth3 => "myth3",
    }
}

pub const fn default_arena_maps(game: GameKind) -> &'static str {
    match game {
        GameKind::Myth2 => "85gi,10ph,50gu",
        GameKind::Tfl => "58cm",
        GameKind::Myth3 => "20ca",
    }
}

pub const fn default_arena_modes(_game: GameKind) -> &'static str {
    "0,2,9"
}

pub const fn film_extension_for_game(game: GameKind) -> &'static str {
    match game {
        GameKind::Myth2 => "m2rec",
        GameKind::Tfl => "tflrec",
        GameKind::Myth3 => "m3rec",
    }
}

pub const fn params_const_name_for_game(game: GameKind) -> &'static str {
    match game {
        GameKind::Myth2 => "HARD",
        GameKind::Tfl => "TFL_HARD",
        GameKind::Myth3 => "M3_HARD",
    }
}

pub const fn policy_const_name_for_game(game: GameKind) -> &'static str {
    match game {
        GameKind::Myth2 => "TRAINED_V3",
        GameKind::Tfl => "TFL_TRAINED_V3",
        GameKind::Myth3 => "M3_TRAINED_V3",
    }
}
