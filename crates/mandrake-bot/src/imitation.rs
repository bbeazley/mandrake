use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{anyhow, bail};
use mandrake_common::{FourCC, NativeVfs, game_options};
use mandrake_rec::command::{
    AttackLocationCommand, CommandPayload, MovementCommand, PickUpCommand, TargetCommand,
};
use mandrake_rec::{Recording, WORLD_UNITS_PER_CELL};
use mandrake_sim::engine_move::distance2d;
use mandrake_sim::engine_rng::GameParameters;
use mandrake_sim::players::{GameSetup, Player, PlayerName};
use mandrake_sim::{MapSource, Simulation};
use mandrake_tag::tag_files::{
    FOUNDATION_FILES, INTERNATIONAL_FILES, TYPE_PLUGIN, TagFileHead, order_engine_tag_files,
    plugin_name,
};
use mandrake_tag::tagset::chosen_metaserver;
use mandrake_tag::{MeshTag, SBMonoHeader, TagArchive, decode_c_string};

use crate::commands::TARGET_FLAG_SPECIAL;
use crate::myth2::Myth2WorldView;
use crate::params::BotParams;
use crate::policy::{
    DEFAULT_TASK_B1, DEFAULT_TASK_W1, DEFAULT_TASK_W2, FormationChoice, MacroAction,
    POLICY_FEATURES, POLICY_FORMATIONS, POLICY_HIDDEN, POLICY_MACRO_ACTIONS,
    POLICY_TARGET_FEATURES, POLICY_TASK_FEATURES, POLICY_TASK_HIDDEN, TacticalPolicyNet,
    TaskFeatureCtx, effective_game_type, extract_policy_features, extract_target_features,
    extract_task_features_view, select_primary_objective_flag,
};
use crate::roles::{
    RoleCache, UnitRole, is_enemy_perceivable, is_monster_alive_and_present, monster_combat_value,
};
use crate::strategy::{
    GAME_TYPE_LAST_MAN_ON_THE_HILL, KOTH_CAPTURE_RADIUS, LMOTH_CAPTURE_RADIUS, LookaheadCtx,
    SquadGroup, SquadSlot, SquadTask, SquadTaskKind, TaskEmitCtx, TaskKey, WorldSnapshot,
    build_squad_group_from_units_view, build_world_snapshot, build_world_snapshot_view,
    emit_candidate_tasks_view, evaluate_squad_task_lookahead_view, role_task_affinity,
};
use crate::terrain::{InfluenceGrid, TerrainGrid, sample_ground_z};
use crate::trace::{detect_bot_net_ids, extract_player_infos};
use crate::world::BotWorldView;

const MAX_REPLAY_TICKS: u32 = 60_000;
const SNAPSHOT_EVERY: u32 = 512;
const MOVE_DEDUP_TICKS: u32 = 30;
const TASK_DEDUP_TICKS: u32 = 60;
const TARGET_DEDUP_TICKS: u32 = 30;
const MAX_CACHED_EXTRA_ARCHIVES: usize = 8;
const MOVEMENT_FLAG_FORMATION: u16 = 0x0008;
const MAX_RIVAL_TARGETS: usize = 4;
const MAX_RIVAL_TASKS: usize = 4;
const MAX_TASK_MATCH_DIST_WU: i32 = 10 * WORLD_UNITS_PER_CELL;
const TASK_LOGIT_SCALE: f32 = 4.0;
pub const MAX_DIR_WALK_DEPTH: usize = 16;

const PRIOR_TASK_W1: [[i16; POLICY_TASK_FEATURES]; POLICY_TASK_HIDDEN] = [
    [96, 160, 128, 0, -16, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [112, 0, -192, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 176, 0, 0, 0, 0, 32, 0, 0, 0, 0, 0],
    [0, 0, 0, -192, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 192, 0, 64, 48, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 32, -192, 0, 0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, -48, 208, 0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 48, 0, 0, 0, 160, 96, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 0, 0, -112, -208, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 48, 0, 0, 64, 192, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 176, 192, -48, 0],
    [0, 0, 0, 0, 0, 32, 0, 0, 0, 0, 0, -80, 192, 48],
];

const PRIOR_TASK_B1: [i32; POLICY_TASK_HIDDEN] = [
    -65_536, 4_096, -8_192, -8_192, 0, -8_192, 0, -20_480, -20_480, -16_384, 0, 0,
];

const PRIOR_TASK_W2: [i16; POLICY_TASK_HIDDEN] =
    [40, -44, 36, -48, 52, -52, -64, 40, -76, 36, -64, 48];

const IGNORED_PLUGIN_EXTENSIONS: &[&str] = &[
    "txt", "rtf", "pdf", "doc", "docx", "html", "htm", "jpg", "jpeg", "png", "gif", "bmp", "url",
    "webloc", "ini", "md", "zip", "7z", "rar", "exe", "dll", "app", "part", "etag",
];

#[derive(Debug, Clone)]
pub struct MovementSample {
    pub features: [i16; POLICY_FEATURES],
    pub has_objective_flag: bool,
    pub macro_label: MacroAction,
    pub formation_label: Option<FormationChoice>,
    pub weight: f32,
}

#[derive(Debug, Clone)]
pub struct TargetPairSample {
    pub chosen: [i16; POLICY_TARGET_FEATURES],
    pub rival: [i16; POLICY_TARGET_FEATURES],
    pub weight: f32,
}

#[derive(Debug, Clone)]
pub struct TaskPairSample {
    pub chosen: [i16; POLICY_TASK_FEATURES],
    pub rival: [i16; POLICY_TASK_FEATURES],
    pub weight: f32,
}

#[derive(Debug, Clone)]
pub struct FilmDemonstrations {
    pub film_key: String,
    pub game_type: i16,
    pub movements: Vec<MovementSample>,
    pub target_pairs: Vec<TargetPairSample>,
    pub task_pairs: Vec<TaskPairSample>,
}

#[derive(Debug, Clone, Default)]
pub struct DatasetExtractStats {
    pub total_films_found: usize,
    pub films_replayed: usize,
    pub films_skipped_missing_plugin: usize,
    pub films_skipped_stop: usize,
    pub films_skipped_other: usize,
    pub total_movement_samples: usize,
    pub total_formation_samples: usize,
    pub total_target_pairs: usize,
    pub total_task_pairs: usize,
    pub macro_counts: [usize; POLICY_MACRO_ACTIONS],
    pub formation_counts: [usize; POLICY_FORMATIONS],
}

#[derive(Debug, Clone)]
pub struct ImitationDataset {
    pub films: Vec<FilmDemonstrations>,
    pub stats: DatasetExtractStats,
}

#[derive(Debug, Clone, Copy)]
pub struct ImitationTrainConfig {
    pub epochs: usize,
    pub batch_size: usize,
    pub learning_rate: f32,
    pub weight_decay: f32,
    pub val_fraction_pct: usize,
    pub seed: u64,
}

impl Default for ImitationTrainConfig {
    fn default() -> Self {
        Self {
            epochs: 60,
            batch_size: 64,
            learning_rate: 0.006,
            weight_decay: 0.001,
            val_fraction_pct: 15,
            seed: 20_261_221,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PolicyEvalMetrics {
    pub macro_loss: f64,
    pub uniform_macro_loss: f64,
    pub macro_top1_pct: f64,
    pub macro_samples: usize,
    pub formation_loss: f64,
    pub uniform_formation_loss: f64,
    pub formation_top1_pct: f64,
    pub formation_samples: usize,
    pub target_loss: f64,
    pub uniform_target_loss: f64,
    pub target_pair_acc_pct: f64,
    pub target_pairs: usize,
    pub task_loss: f64,
    pub uniform_task_loss: f64,
    pub task_pair_acc_pct: f64,
    pub task_pairs: usize,
}

#[derive(Debug, Clone)]
pub struct ImitationTrainOutcome {
    pub policy: TacticalPolicyNet,
    pub train_films: usize,
    pub val_films: usize,
    pub train_metrics: PolicyEvalMetrics,
    pub val_metrics: PolicyEvalMetrics,
}

pub struct TagCorpus {
    base_tag_paths: Vec<PathBuf>,
    base_ordered_paths: Vec<PathBuf>,
    installed: Vec<TagFileHead>,
    metaserver: String,
    m3_catalog: Option<mandrake_m3_in_m2::M3MapsetCatalog>,
}

pub struct ResolvedFilmM3Override {
    pub patched_m2_bytes: Vec<u8>,
    pub patched_m2_mesh: MeshTag,
    pub map_display_name: Option<String>,
}

enum FilmOutcome {
    Extracted(FilmDemonstrations),
    SkippedMissingPlugin,
    SkippedStop,
    SkippedOther,
}

struct PendingMove {
    features: [i16; POLICY_FEATURES],
    has_objective_flag: bool,
    macro_label: MacroAction,
    formation_label: Option<FormationChoice>,
    team: i16,
}

struct PendingTargetPair {
    chosen: [i16; POLICY_TARGET_FEATURES],
    rival: [i16; POLICY_TARGET_FEATURES],
    team: i16,
}

struct PendingTaskPair {
    chosen: [i16; POLICY_TASK_FEATURES],
    rival: [i16; POLICY_TASK_FEATURES],
    team: i16,
}

enum HumanTaskOrder<'a> {
    Move {
        unit_ids: &'a [u16],
        dest: (i32, i32),
    },
    PickUp {
        unit_ids: &'a [u16],
        object: (i16, i16),
    },
    AttackLocation {
        unit_ids: &'a [u16],
        target: (i32, i32),
    },
}

struct FilmCommandExtractor {
    terrain: TerrainGrid,
    roles: RoleCache,
    bot_net_id_list: Vec<u8>,
    pending_moves: Vec<PendingMove>,
    pending_targets: Vec<PendingTargetPair>,
    pending_tasks: Vec<PendingTaskPair>,
    last_move_tick: BTreeMap<i16, u32>,
    last_target_tick: BTreeMap<i16, u32>,
    last_task_tick: BTreeMap<i16, u32>,
    last_matched_task: BTreeMap<(u8, i16, SquadSlot), TaskKey>,
}

pub fn extract_imitation_dataset(
    game_dir: &Path,
    films_dir: &Path,
    extra_plugins_dir: Option<&Path>,
    threads: usize,
) -> anyhow::Result<ImitationDataset> {
    let corpus = build_tag_corpus(game_dir, extra_plugins_dir)?;
    let mut film_paths = Vec::new();
    collect_m2rec_paths(films_dir, 0, &mut film_paths);
    film_paths.sort();

    let total_films_found = film_paths.len();
    if total_films_found == 0 {
        bail!("no .m2rec files found in {}", films_dir.display());
    }

    let default_threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let worker_count = if threads == 0 {
        default_threads
    } else {
        threads
    }
    .clamp(1, total_films_found);

    let next_idx = AtomicUsize::new(0);
    let done_count = AtomicUsize::new(0);
    let outcomes: Mutex<Vec<(usize, FilmOutcome)>> =
        Mutex::new(Vec::with_capacity(total_films_found));

    std::thread::scope(|s| {
        for _ in 0..worker_count {
            s.spawn(|| {
                let vfs = NativeVfs::new(".");
                let mut thread_base: BTreeMap<PathBuf, TagArchive> = BTreeMap::new();
                for path in &corpus.base_ordered_paths {
                    if let Ok(arch) = TagArchive::open(&vfs, &path.to_string_lossy()) {
                        thread_base.insert(path.clone(), arch);
                    }
                }
                let mut thread_extra: BTreeMap<PathBuf, TagArchive> = BTreeMap::new();
                loop {
                    let i = next_idx.fetch_add(1, Ordering::Relaxed);
                    if i >= total_films_found {
                        break;
                    }
                    let res = replay_and_extract_film(
                        films_dir,
                        &film_paths[i],
                        &corpus,
                        &thread_base,
                        &mut thread_extra,
                    );
                    let finished = done_count.fetch_add(1, Ordering::Relaxed) + 1;
                    if finished.is_multiple_of(10) || finished == total_films_found {
                        eprintln!("  replayed {finished}/{total_films_found} films...");
                    }
                    outcomes
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push((i, res));
                }
            });
        }
    });

    let mut ordered = outcomes.into_inner().unwrap_or_else(|e| e.into_inner());
    ordered.sort_by_key(|(idx, _)| *idx);

    let mut stats = DatasetExtractStats {
        total_films_found,
        ..DatasetExtractStats::default()
    };
    let mut films = Vec::new();

    for (_, outcome) in ordered {
        match outcome {
            FilmOutcome::Extracted(demo) => {
                stats.films_replayed += 1;
                stats.total_movement_samples += demo.movements.len();
                stats.total_target_pairs += demo.target_pairs.len();
                stats.total_task_pairs += demo.task_pairs.len();
                for m in &demo.movements {
                    stats.macro_counts[m.macro_label.index()] += 1;
                    if let Some(f) = m.formation_label {
                        stats.total_formation_samples += 1;
                        stats.formation_counts[f.index()] += 1;
                    }
                }
                if !demo.movements.is_empty()
                    || !demo.target_pairs.is_empty()
                    || !demo.task_pairs.is_empty()
                {
                    films.push(demo);
                }
            }
            FilmOutcome::SkippedMissingPlugin => stats.films_skipped_missing_plugin += 1,
            FilmOutcome::SkippedStop => stats.films_skipped_stop += 1,
            FilmOutcome::SkippedOther => stats.films_skipped_other += 1,
        }
    }

    Ok(ImitationDataset { films, stats })
}

pub fn build_tag_corpus(
    game_dir: &Path,
    extra_plugins_dir: Option<&Path>,
) -> anyhow::Result<TagCorpus> {
    let tags_dir = game_dir.join("tags");
    let mut base_tag_paths = Vec::new();
    for name in INTERNATIONAL_FILES.iter().chain(FOUNDATION_FILES.iter()) {
        let p = tags_dir.join(name);
        if p.is_file() {
            base_tag_paths.push(p);
        }
    }
    if base_tag_paths.is_empty() {
        bail!("no Myth II tag foundations found in {}", tags_dir.display());
    }

    let mut installed = Vec::new();
    let plugins_dir = game_dir.join("plugins");
    if plugins_dir.is_dir() {
        scan_plugin_files_flat(&plugins_dir, &mut installed);
    }
    if let Some(extra) = extra_plugins_dir
        && extra.is_dir()
    {
        scan_plugin_files_recursive(extra, 0, &mut installed);
    }

    let metaserver = chosen_metaserver(game_dir);
    let base_check = order_engine_tag_files(
        &|name| {
            let p = tags_dir.join(name);
            p.is_file().then_some(p)
        },
        &installed,
        &[],
        &metaserver,
    );
    if base_check.paths.is_empty() {
        bail!("no Myth II tag archives found in {}", game_dir.display());
    }

    let vfs = NativeVfs::new(".");
    for path in &base_check.paths {
        let _ = TagArchive::open(&vfs, &path.to_string_lossy())
            .map_err(|e| anyhow!("opening {}: {e}", path.display()))?;
    }

    let env_myth3 = std::env::var_os("MYTH3_DATA_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let m3_sources = mandrake_m3_in_m2::discover_m3_assets(game_dir, env_myth3.as_deref());
    let m3_catalog = if m3_sources.has_base() || !m3_sources.plugins.is_empty() {
        mandrake_m3_in_m2::M3MapsetCatalog::build(m3_sources).ok()
    } else {
        None
    };

    Ok(TagCorpus {
        base_tag_paths,
        base_ordered_paths: base_check.paths,
        installed,
        metaserver,
        m3_catalog,
    })
}

fn scan_plugin_files_flat(dir: &Path, out: &mut Vec<TagFileHead>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_file()
            && !should_ignore_plugin_candidate(&path)
            && let Some(head) = read_tag_head(&path)
        {
            out.push(head);
        }
    }
}

fn scan_plugin_files_recursive(dir: &Path, depth: usize, out: &mut Vec<TagFileHead>) {
    if depth >= MAX_DIR_WALK_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<(PathBuf, Option<std::fs::FileType>)> = entries
        .flatten()
        .map(|e| {
            let ft = e.file_type().ok();
            (e.path(), ft)
        })
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    for (path, ft) in items {
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if fname.starts_with('.') || fname == "__MACOSX" {
            continue;
        }
        if ft.is_some_and(|t| t.is_symlink()) {
            continue;
        }
        if path.is_dir() {
            scan_plugin_files_recursive(&path, depth + 1, out);
        } else if path.is_file()
            && !should_ignore_plugin_candidate(&path)
            && let Some(head) = read_tag_head(&path)
            && !out.iter().any(|existing| {
                existing.name.eq_ignore_ascii_case(&head.name)
                    && existing.header.checksum == head.header.checksum
            })
        {
            out.push(head);
        }
    }
}

fn should_ignore_plugin_candidate(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return true;
    };
    if name.starts_with('.') {
        return true;
    }
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        return IGNORED_PLUGIN_EXTENSIONS
            .iter()
            .any(|ig| ext.eq_ignore_ascii_case(ig));
    }
    false
}

fn read_tag_head(path: &Path) -> Option<TagFileHead> {
    let name = plugin_name(path)?;
    let mut file = File::open(path).ok()?;
    let header = SBMonoHeader::read(&mut file).ok()?;
    (header.signature == SBMonoHeader::SIG_DNG2 || header.signature == SBMonoHeader::SIG_MTH2)
        .then_some(TagFileHead {
            path: path.to_path_buf(),
            name,
            header,
        })
}

fn collect_m2rec_paths(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth >= MAX_DIR_WALK_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_symlink()) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            collect_m2rec_paths(&path, depth + 1, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("m2rec"))
        {
            out.push(path);
        }
    }
}

pub fn resolve_film_tag_paths(rec: &Recording, corpus: &TagCorpus) -> Option<Vec<PathBuf>> {
    if mandrake_session::m3_in_m2::check_m3_rec_plugins(
        &rec.header.active_plugins,
        corpus.m3_catalog.is_some(),
        corpus.m3_catalog.as_ref(),
    )
    .is_err()
    {
        return None;
    }
    let requested: Vec<&str> = rec
        .header
        .active_plugins
        .iter()
        .filter(|p| !mandrake_m3_in_m2::is_m3_virtual_url(&p.url))
        .map(|p| p.name.as_str())
        .collect();
    let mut files = order_engine_tag_files(
        &|name| {
            corpus
                .base_tag_paths
                .iter()
                .find(|p| p.file_name().and_then(|n| n.to_str()) == Some(name))
                .cloned()
        },
        &corpus.installed,
        &requested,
        &corpus.metaserver,
    );
    if files.paths.is_empty() {
        return None;
    }
    if !files.missing_plugins.is_empty() {
        let mut recovered = Vec::new();
        for missing_name in &files.missing_plugins {
            let info = rec
                .header
                .active_plugins
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case(missing_name));
            let matched = corpus.installed.iter().find(|cand| {
                if cand.header.r#type != TYPE_PLUGIN {
                    return false;
                }
                if let Some(pinfo) = info
                    && pinfo.checksum != 0
                    && pinfo.checksum != u32::MAX
                    && u32::from_be_bytes(cand.header.checksum) == pinfo.checksum
                {
                    return true;
                }
                let internal_name = decode_c_string(&cand.header.name);
                !internal_name.is_empty() && internal_name.eq_ignore_ascii_case(missing_name)
            });
            recovered.push(matched?.path.clone());
        }
        files.paths.extend(recovered);
        files.missing_plugins.clear();
    }
    Some(files.paths)
}

pub fn resolve_film_m3_override(
    rec: &Recording,
    corpus: &TagCorpus,
    tag_paths: &[PathBuf],
) -> anyhow::Result<Option<ResolvedFilmM3Override>> {
    let m3_match = mandrake_session::m3_in_m2::check_m3_rec_plugins(
        &rec.header.active_plugins,
        corpus.m3_catalog.is_some(),
        corpus.m3_catalog.as_ref(),
    )
    .map_err(|refusal| anyhow!("{}", refusal.join_notice_str()))?;
    let mandrake_session::m3_in_m2::M3PluginMatch::Matched(mapset) = m3_match else {
        return Ok(None);
    };
    let catalog = corpus
        .m3_catalog
        .as_ref()
        .ok_or_else(|| anyhow!("Myth III mapset catalog unavailable"))?;
    let base_path = tag_paths
        .first()
        .ok_or_else(|| anyhow!("no Myth II foundation archive"))?;
    let vfs = NativeVfs::new(".");
    let overrides: Vec<TagArchive> = tag_paths[1..]
        .iter()
        .filter_map(|p| TagArchive::open(&vfs, &p.to_string_lossy()).ok())
        .collect();
    let m2_layered = TagArchive::open(&vfs, &base_path.to_string_lossy())
        .map_err(|e| anyhow!("opening {}: {e}", base_path.display()))?
        .with_overrides(overrides);
    let mesh_id = rec.header.mesh_tag_id;
    let m3_map =
        mandrake_m3_in_m2::load_m3_in_m2_map_from_catalog(catalog, mapset, mesh_id, &m2_layered)
            .map_err(|e| anyhow!("loading Myth III map {mesh_id}: {e}"))?;
    let map_display_name = mapset
        .maps
        .iter()
        .find(|m| m.id == mesh_id)
        .map(|m| m.name.clone());
    Ok(Some(ResolvedFilmM3Override {
        patched_m2_bytes: m3_map.patched_m2_bytes,
        patched_m2_mesh: m3_map.patched_m2_mesh,
        map_display_name,
    }))
}

fn replay_and_extract_film(
    base_dir: &Path,
    path: &Path,
    corpus: &TagCorpus,
    thread_base: &BTreeMap<PathBuf, TagArchive>,
    extra_archives: &mut BTreeMap<PathBuf, TagArchive>,
) -> FilmOutcome {
    let film_key = path
        .strip_prefix(base_dir)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned();
    let Ok(bytes) = std::fs::read(path) else {
        return FilmOutcome::SkippedOther;
    };
    let Ok(rec) = Recording::from_bytes(&bytes) else {
        return FilmOutcome::SkippedOther;
    };
    if rec.header.is_saved_game()
        || rec.header.game_type == 13
        || (rec.header.game_options_flags & game_options::COOPERATIVE != 0)
    {
        return FilmOutcome::SkippedOther;
    }

    let Some(tag_paths) = resolve_film_tag_paths(&rec, corpus) else {
        return FilmOutcome::SkippedMissingPlugin;
    };

    if tag_paths
        .iter()
        .any(|p| !thread_base.contains_key(p) && !extra_archives.contains_key(p))
        && extra_archives.len() >= MAX_CACHED_EXTRA_ARCHIVES
    {
        extra_archives.clear();
    }
    let vfs = NativeVfs::new(".");
    for p in &tag_paths {
        if !thread_base.contains_key(p) && !extra_archives.contains_key(p) {
            let Ok(arch) = TagArchive::open(&vfs, &p.to_string_lossy()) else {
                return FilmOutcome::SkippedOther;
            };
            extra_archives.insert(p.clone(), arch);
        }
    }
    let ordered_archives: Vec<&TagArchive> = tag_paths
        .iter()
        .filter_map(|p| thread_base.get(p).or_else(|| extra_archives.get(p)))
        .collect();

    let mesh_id = rec.header.mesh_tag_id;
    let m3_override = match resolve_film_m3_override(&rec, corpus, &tag_paths) {
        Ok(ov) => ov,
        Err(_) => return FilmOutcome::SkippedMissingPlugin,
    };
    let (mesh_data, mesh, has_m3_override) = match m3_override {
        Some(ov) => (ov.patched_m2_bytes, ov.patched_m2_mesh, true),
        None => {
            let Some(data) = ordered_archives.iter().rev().find_map(|a| {
                a.find_tag_by_id(FourCC::new(*b"mesh"), mesh_id)
                    .and_then(|e| a.get_tag_data(e).ok())
            }) else {
                return FilmOutcome::SkippedMissingPlugin;
            };
            let Ok(m) = MeshTag::from_bytes(&data) else {
                return FilmOutcome::SkippedOther;
            };
            (data, m, false)
        }
    };
    let tags = |g: [u8; 4], id: FourCC| {
        if has_m3_override && g == *b"mesh" && id == mesh_id {
            return Some(mesh_data.clone());
        }
        ordered_archives.iter().rev().find_map(|a| {
            a.find_tag_by_id(FourCC::new(g), id)
                .and_then(|e| a.get_tag_data(e).ok())
        })
    };
    let Some(params) = GameParameters::from_film(&bytes) else {
        return FilmOutcome::SkippedOther;
    };
    let Some(setup) = GameSetup::from_film(&bytes) else {
        return FilmOutcome::SkippedOther;
    };

    let map = MapSource {
        mesh_data: &mesh_data,
        mesh: &mesh,
        tags: &tags,
        params,
    };
    let (mut sim, set_up) = Simulation::replay_film(&rec, setup, &map);
    if set_up.load.is_err() || sim.engine_stop.is_some() {
        return FilmOutcome::SkippedStop;
    }

    let fallback_names: Vec<String> = rec.header.players.iter().map(|p| p.name.clone()).collect();
    let bot_net_ids = collect_bot_net_ids(
        &sim.engine.players.players,
        &sim.engine.players.names,
        &fallback_names,
    );

    let mut syncs = BTreeMap::<u32, Vec<u32>>::new();
    for tc in &rec.tick_commands {
        for c in &tc.commands {
            if let CommandPayload::Sync(s) = &c.payload
                && s.snapshot_tick == tc.tick - tc.tick % SNAPSHOT_EVERY
            {
                syncs
                    .entry(s.snapshot_tick)
                    .or_default()
                    .push(s.random_seed);
            }
        }
    }

    let mut extractor = FilmCommandExtractor {
        terrain: TerrainGrid::from_world(&sim.engine),
        roles: RoleCache::default(),
        bot_net_id_list: bot_net_ids.iter().copied().collect(),
        pending_moves: Vec::new(),
        pending_targets: Vec::new(),
        pending_tasks: Vec::new(),
        last_move_tick: BTreeMap::new(),
        last_target_tick: BTreeMap::new(),
        last_task_tick: BTreeMap::new(),
        last_matched_task: BTreeMap::new(),
    };

    let film_last = rec.tick_commands.iter().map(|t| t.tick).max().unwrap_or(0);
    let tick_limit = film_last.saturating_add(400).min(MAX_REPLAY_TICKS);
    let mut tc_cursor = 0usize;

    while sim.current_tick <= tick_limit
        && sim.engine_stop.is_none()
        && !sim.ticks_stopped()
        && !sim.engine.game.game_over
    {
        let t = sim.current_tick;
        let seed = if t == 0 {
            rec.header.seed
        } else {
            sim.rng.state
        };
        if syncs.get(&t).is_some_and(|s| s.iter().any(|&x| x != seed)) {
            return FilmOutcome::SkippedStop;
        }

        while tc_cursor < rec.tick_commands.len() && rec.tick_commands[tc_cursor].tick < t {
            tc_cursor += 1;
        }
        let in_planning = sim.pre_game || sim.engine.game.state == 0;
        if !in_planning
            && tc_cursor < rec.tick_commands.len()
            && rec.tick_commands[tc_cursor].tick == t
        {
            for cmd in &rec.tick_commands[tc_cursor].commands {
                if is_bot_command(
                    &sim.engine.players.players,
                    sim.engine.formation_globals.gameplay_version,
                    &bot_net_ids,
                    cmd.player_index,
                ) {
                    continue;
                }
                match &cmd.payload {
                    CommandPayload::Movement(mov) => {
                        extractor.extract_movement_command(&sim, t, cmd.player_index, mov);
                        if !mov.waypoints.is_empty() {
                            extractor.extract_task_demonstration(
                                &sim,
                                t,
                                cmd.player_index,
                                HumanTaskOrder::Move {
                                    unit_ids: &mov.unit_ids,
                                    dest: (mov.waypoints[0].x, mov.waypoints[0].y),
                                },
                            );
                        }
                    }
                    CommandPayload::PickUp(PickUpCommand {
                        object_index,
                        object_identifier,
                        unit_ids,
                        ..
                    }) => {
                        extractor.extract_task_demonstration(
                            &sim,
                            t,
                            cmd.player_index,
                            HumanTaskOrder::PickUp {
                                unit_ids,
                                object: (*object_index, *object_identifier),
                            },
                        );
                    }
                    CommandPayload::AttackLocation(AttackLocationCommand {
                        target_x,
                        target_y,
                        unit_ids,
                        ..
                    }) => {
                        extractor.extract_task_demonstration(
                            &sim,
                            t,
                            cmd.player_index,
                            HumanTaskOrder::AttackLocation {
                                unit_ids,
                                target: (*target_x, *target_y),
                            },
                        );
                    }
                    CommandPayload::Target(tgt) => {
                        extractor.extract_target_command(&sim, t, cmd.player_index, tgt);
                    }
                    _ => {}
                }
            }
        }

        sim.step_with_commands();
        if sim.current_tick <= t {
            break;
        }
    }

    if sim.engine_stop.is_some() {
        return FilmOutcome::SkippedStop;
    }

    let favored_teams = identify_winning_or_leading_teams(&sim, &mut extractor.roles);
    let team_weight = |team: i16| -> f32 {
        if favored_teams.contains(&team) {
            1.5
        } else {
            1.0
        }
    };

    let movements = extractor
        .pending_moves
        .into_iter()
        .map(|pm| MovementSample {
            features: pm.features,
            has_objective_flag: pm.has_objective_flag,
            macro_label: pm.macro_label,
            formation_label: pm.formation_label,
            weight: team_weight(pm.team),
        })
        .collect();
    let target_pairs = extractor
        .pending_targets
        .into_iter()
        .map(|pt| TargetPairSample {
            chosen: pt.chosen,
            rival: pt.rival,
            weight: team_weight(pt.team),
        })
        .collect();
    let task_pairs = extractor
        .pending_tasks
        .into_iter()
        .map(|pk| TaskPairSample {
            chosen: pk.chosen,
            rival: pk.rival,
            weight: team_weight(pk.team),
        })
        .collect();

    FilmOutcome::Extracted(FilmDemonstrations {
        film_key,
        game_type: rec.header.game_type,
        movements,
        target_pairs,
        task_pairs,
    })
}

fn collect_bot_net_ids(
    players: &[Player],
    names: &[PlayerName],
    fallback_names: &[String],
) -> BTreeSet<u8> {
    let infos = extract_player_infos(players, names, fallback_names);
    detect_bot_net_ids(&infos).into_iter().collect()
}

fn is_bot_command(
    players: &[Player],
    gameplay_version: i32,
    bot_net_ids: &BTreeSet<u8>,
    raw_player_index: u8,
) -> bool {
    if bot_net_ids.is_empty() || raw_player_index == 0xff {
        return false;
    }
    let net_id = if gameplay_version > game_options::GAMEPLAY_1_8_4 {
        let id = i32::from(raw_player_index as i8);
        players
            .iter()
            .find(|p| p.id == id)
            .and_then(|p| u8::try_from(p.id).ok())
    } else {
        players
            .get(usize::from(raw_player_index))
            .and_then(|p| u8::try_from(p.id).ok())
    };
    net_id.is_some_and(|id| bot_net_ids.contains(&id))
}

impl FilmCommandExtractor {
    fn extract_movement_command(
        &mut self,
        sim: &Simulation,
        tick: u32,
        _player_key: u8,
        mov: &MovementCommand,
    ) {
        if mov.waypoints.is_empty() || mov.unit_ids.is_empty() {
            return;
        }
        let world = &sim.engine;
        let unit_indices = resolve_alive_unit_indices(world, &mov.unit_ids);
        if unit_indices.is_empty() {
            return;
        }

        let first = &world.monsters[unit_indices[0]];
        let owner = first.owner;
        let team = first.team;
        if let Some(&prev) = self.last_move_tick.get(&team)
            && tick.saturating_sub(prev) < MOVE_DEDUP_TICKS
        {
            return;
        }
        self.last_move_tick.insert(team, tick);

        let snapshot = build_world_snapshot(sim, &mut self.roles, owner, team);
        if snapshot.our_value <= 0 {
            return;
        }
        let empty_influence = InfluenceGrid::default();
        let features = extract_policy_features(
            sim,
            team,
            &snapshot,
            &self.terrain,
            &empty_influence,
            &mut self.roles,
        );

        let group_center = world.centerpoint(&unit_indices);
        let dest = (mov.waypoints[0].x, mov.waypoints[0].y);

        let threat_pos = snapshot
            .enemy_clusters
            .iter()
            .map(|c| c.center)
            .min_by_key(|&c| distance2d(c.0 - group_center.0, c.1 - group_center.1))
            .or_else(|| {
                snapshot
                    .enemy_points
                    .iter()
                    .map(|&(p, _)| p)
                    .min_by_key(|&p| distance2d(p.0 - group_center.0, p.1 - group_center.1))
            });

        let game_type = effective_game_type(sim);
        let cap_radius = if game_type == GAME_TYPE_LAST_MAN_ON_THE_HILL {
            LMOTH_CAPTURE_RADIUS
        } else {
            KOTH_CAPTURE_RADIUS
        };
        let obj_flag = select_primary_objective_flag(sim, team, snapshot.army_center)
            .map(|(pos, _)| (pos, cap_radius));
        let has_objective_flag = obj_flag.is_some();

        let macro_label =
            classify_human_macro_action(group_center, dest, threat_pos, obj_flag, &self.terrain);
        let formation_label = if unit_indices.len() >= 2 && mov.flags & MOVEMENT_FLAG_FORMATION != 0
        {
            FormationChoice::from_formation_id(mov.formation)
        } else {
            None
        };

        self.pending_moves.push(PendingMove {
            features,
            has_objective_flag,
            macro_label,
            formation_label,
            team,
        });
    }

    fn extract_task_demonstration(
        &mut self,
        sim: &Simulation,
        tick: u32,
        player_key: u8,
        order: HumanTaskOrder<'_>,
    ) {
        let unit_ids = match &order {
            HumanTaskOrder::Move { unit_ids, .. }
            | HumanTaskOrder::PickUp { unit_ids, .. }
            | HumanTaskOrder::AttackLocation { unit_ids, .. } => *unit_ids,
        };
        if unit_ids.is_empty() {
            return;
        }
        let unit_indices = resolve_alive_unit_indices(&sim.engine, unit_ids);
        if unit_indices.is_empty() {
            return;
        }
        let first = &sim.engine.monsters[unit_indices[0]];
        let owner = first.owner;
        let team = first.team;
        if let Some(&prev) = self.last_task_tick.get(&team)
            && tick.saturating_sub(prev) < TASK_DEDUP_TICKS
        {
            return;
        }

        let view = Myth2WorldView::new(sim);
        let mut snapshot = build_world_snapshot_view(&view, &mut self.roles, owner, team);
        if snapshot.our_value <= 0 {
            return;
        }
        snapshot.populate_human_enemy_teams(&view, &self.bot_net_id_list);
        let influence = self
            .terrain
            .build_influence(&snapshot.friendly_points, &snapshot.enemy_points);

        let slot = infer_commanded_squad_slot(&view, &mut self.roles, &snapshot, &unit_indices);
        let Some(squad) =
            build_squad_group_from_units_view(&view, &mut self.roles, slot, &unit_indices)
        else {
            return;
        };

        let candidates = emit_candidate_tasks_view(&TaskEmitCtx {
            world: &view,
            tick,
            bot_team: team,
            params: &BotParams::HARD,
            snapshot: &snapshot,
            terrain: &self.terrain,
            influence: &influence,
            game_plan: None,
        });
        if candidates.len() < 2 {
            return;
        }

        let Some(chosen_idx) = match_human_order_to_candidate(&view, &squad, &candidates, &order)
        else {
            return;
        };

        let prev_key = self
            .last_matched_task
            .get(&(player_key, team, squad.slot))
            .copied();

        let mut other_friendlies: Vec<((i32, i32), i32)> = Vec::new();
        for idx in 0..sim.engine.monsters.len() {
            if unit_indices.contains(&idx) {
                continue;
            }
            let m = &sim.engine.monsters[idx];
            if m.team != team {
                continue;
            }
            let Some(def) = sim.engine.monster_definitions.get(m.definition) else {
                continue;
            };
            if !is_monster_alive_and_present(m, def) {
                continue;
            }
            let profile = self.roles.monster_profile(&sim.engine, idx);
            other_friendlies.push((m.position, monster_combat_value(m, &profile)));
        }

        let estimated_allocated_value = |task: &SquadTask| -> i32 {
            let rad = task.zone_radius_wu.max(4 * WORLD_UNITS_PER_CELL);
            other_friendlies
                .iter()
                .filter(|&&(pos, _)| {
                    distance2d(pos.0 - task.goal_pos.0, pos.1 - task.goal_pos.1) <= rad
                })
                .map(|&(_, val)| val)
                .fold(0i32, i32::saturating_add)
        };

        let mut pre_rivals: Vec<(i32, usize)> = (0..candidates.len())
            .filter(|&ti| ti != chosen_idx)
            .map(|ti| {
                let t = &candidates[ti];
                let aff = role_task_affinity(squad.role, squad.slot, t);
                let dist = distance2d(t.goal_pos.0 - squad.center.0, t.goal_pos.1 - squad.center.1);
                let est_prior = t.base_urgency.saturating_add(aff).saturating_sub(dist / 32);
                (est_prior, ti)
            })
            .collect();
        pre_rivals.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        pre_rivals.truncate(MAX_RIVAL_TASKS + 2);

        let mut la_ctx = LookaheadCtx {
            world: &view,
            tick,
            bot_team: team,
            params: &BotParams::HARD,
            snapshot: &snapshot,
            terrain: &self.terrain,
            influence: &influence,
            roles: &mut self.roles,
            game_plan: None,
        };

        let eval_candidate = |la_ctx: &mut LookaheadCtx<'_, Myth2WorldView<'_>>, ti: usize| {
            let task = &candidates[ti];
            let lookahead = evaluate_squad_task_lookahead_view(la_ctx, &squad, task);
            let affinity = role_task_affinity(squad.role, squad.slot, task);
            let has_task_continuity = prev_key == Some(task.key);
            let alloc_val = estimated_allocated_value(task);
            let feats = extract_task_features_view(&TaskFeatureCtx {
                squad: &squad,
                task,
                lookahead: &lookahead,
                allocated_value: alloc_val,
                role_affinity: affinity,
                has_task_continuity,
            });
            let prior = task
                .base_urgency
                .saturating_add(affinity)
                .saturating_add(lookahead.net_trade_score)
                .saturating_sub((lookahead.travel_ticks * 2) / 9);
            (feats, prior)
        };

        let (chosen_feats, _) = eval_candidate(&mut la_ctx, chosen_idx);
        let mut rivals: Vec<(i32, usize, [i16; POLICY_TASK_FEATURES])> =
            Vec::with_capacity(pre_rivals.len());
        for &(_, ti) in &pre_rivals {
            let (feats, prior) = eval_candidate(&mut la_ctx, ti);
            if feats != chosen_feats {
                rivals.push((prior, ti, feats));
            }
        }
        rivals.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

        let mut added = 0usize;
        for (_, _, rival_feats) in rivals {
            if added >= MAX_RIVAL_TASKS {
                break;
            }
            self.pending_tasks.push(PendingTaskPair {
                chosen: chosen_feats,
                rival: rival_feats,
                team,
            });
            added += 1;
        }

        if added > 0 {
            self.last_task_tick.insert(team, tick);
            self.last_matched_task
                .insert((player_key, team, squad.slot), candidates[chosen_idx].key);
        }
    }

    fn extract_target_command(
        &mut self,
        sim: &Simulation,
        tick: u32,
        _player_key: u8,
        tgt: &TargetCommand,
    ) {
        if tgt.flags & TARGET_FLAG_SPECIAL != 0
            || tgt.unit_ids.is_empty()
            || tgt.target_ids.is_empty()
        {
            return;
        }
        let world = &sim.engine;
        let attackers = resolve_alive_unit_indices(world, &tgt.unit_ids);
        if attackers.is_empty() {
            return;
        }

        let team = world.monsters[attackers[0]].team;
        if let Some(&prev) = self.last_target_tick.get(&team)
            && tick.saturating_sub(prev) < TARGET_DEDUP_TICKS
        {
            return;
        }

        let Some(chosen_idx) = world
            .monster_index_by_identifier(tgt.target_ids[0])
            .filter(|&idx| is_enemy_perceivable(world, idx, team))
        else {
            return;
        };
        self.last_target_tick.insert(team, tick);

        let shooter_center = world.centerpoint(&attackers);
        let shooter_z = sample_ground_z(world, shooter_center);
        let raw_max_range = attackers
            .iter()
            .map(|&idx| self.roles.monster_profile(world, idx).max_range)
            .max()
            .unwrap_or(8 * WORLD_UNITS_PER_CELL);
        let max_range_wu = raw_max_range.max(8 * WORLD_UNITS_PER_CELL);
        let high_arc = attackers.iter().any(|&idx| {
            self.roles.monster_profile(world, idx).role == UnitRole::ExplosiveArtillery
        });

        let chosen_feats = extract_target_features(
            world,
            &mut self.roles,
            shooter_center,
            shooter_z,
            max_range_wu,
            high_arc,
            chosen_idx,
        );

        let candidate_window =
            (max_range_wu + 6 * WORLD_UNITS_PER_CELL).max(12 * WORLD_UNITS_PER_CELL);
        let mut candidates: Vec<(i32, usize)> = Vec::new();
        for idx in 0..world.monsters.len() {
            if idx == chosen_idx || !is_enemy_perceivable(world, idx, team) {
                continue;
            }
            let d = distance2d(
                world.monsters[idx].position.0 - shooter_center.0,
                world.monsters[idx].position.1 - shooter_center.1,
            );
            if d <= candidate_window {
                candidates.push((d, idx));
            }
        }
        candidates.sort_by_key(|&(d, idx)| (d, idx));

        let mut added = 0usize;
        for (_, rival_idx) in candidates {
            if added >= MAX_RIVAL_TARGETS {
                break;
            }
            let rival_feats = extract_target_features(
                world,
                &mut self.roles,
                shooter_center,
                shooter_z,
                max_range_wu,
                high_arc,
                rival_idx,
            );
            if rival_feats == chosen_feats {
                continue;
            }
            self.pending_targets.push(PendingTargetPair {
                chosen: chosen_feats,
                rival: rival_feats,
                team,
            });
            added += 1;
        }
    }
}

fn resolve_alive_unit_indices(
    world: &mandrake_sim::engine_rng::EngineWorld,
    unit_ids: &[u16],
) -> Vec<usize> {
    unit_ids
        .iter()
        .filter_map(|&id| world.monster_index_by_identifier(id))
        .filter(|&idx| {
            let m = &world.monsters[idx];
            world
                .monster_definitions
                .get(m.definition)
                .is_some_and(|def| is_monster_alive_and_present(m, def) && m.team >= 0)
        })
        .collect()
}

fn infer_commanded_squad_slot<W: BotWorldView + ?Sized>(
    world: &W,
    roles: &mut RoleCache,
    snapshot: &WorldSnapshot,
    unit_indices: &[usize],
) -> SquadSlot {
    if !snapshot.friendly_vips.is_empty()
        && unit_indices
            .iter()
            .all(|idx| snapshot.friendly_vips.contains(idx))
    {
        return SquadSlot::VipSelf;
    }

    let mut counts = [0usize; 5];
    for &idx in unit_indices {
        match roles.unit_profile(world, idx).role {
            UnitRole::MeleeVanguard => counts[0] += 1,
            UnitRole::RangedDirect => counts[1] += 1,
            UnitRole::ExplosiveArtillery => counts[2] += 1,
            UnitRole::Detonator => counts[3] += 1,
            UnitRole::HealerSupport => counts[4] += 1,
        }
    }
    let dominant = counts
        .iter()
        .enumerate()
        .max_by_key(|&(_, &c)| c)
        .map_or(0, |(i, _)| i);
    match dominant {
        0 => {
            let total_vanguard = snapshot.friendly_vanguard.len();
            if unit_indices.len() == 1 && total_vanguard >= 3 {
                SquadSlot::VanguardScout
            } else if unit_indices.len() * 2 <= total_vanguard && total_vanguard >= 4 {
                SquadSlot::VanguardFlank
            } else {
                SquadSlot::VanguardCenter
            }
        }
        1 => SquadSlot::RangedMain,
        2 => SquadSlot::ArtilleryMain,
        3 => SquadSlot::DetonatorStrike,
        _ => SquadSlot::HealerSupport,
    }
}

fn match_human_order_to_candidate<W: BotWorldView + ?Sized>(
    world: &W,
    squad: &SquadGroup,
    candidates: &[SquadTask],
    order: &HumanTaskOrder<'_>,
) -> Option<usize> {
    match *order {
        HumanTaskOrder::PickUp {
            object: (obj_idx, obj_id),
            ..
        } => {
            let direct = candidates
                .iter()
                .enumerate()
                .filter(|(_, t)| {
                    t.pickup_object == Some((obj_idx, obj_id))
                        || (obj_id != 0 && t.pickup_object.is_some_and(|(_, id)| id == obj_id))
                })
                .max_by_key(|(_, t)| t.base_urgency)
                .map(|(i, _)| i);
            if direct.is_some() {
                return direct;
            }
            let mut obj_pos = None;
            for fi in 0..world.objective_flag_count() {
                if let Some(flag) = world.objective_flag(fi)
                    && ((obj_id != 0 && flag.object_identifier == obj_id)
                        || (obj_idx >= 0 && flag.object_index == obj_idx))
                {
                    obj_pos = Some(flag.position);
                    break;
                }
            }
            let pos = obj_pos?;
            candidates
                .iter()
                .enumerate()
                .filter(|(_, t)| {
                    matches!(t.kind, SquadTaskKind::FetchObject | SquadTaskKind::HoldZone)
                })
                .filter_map(|(i, t)| {
                    let d = distance2d(t.goal_pos.0 - pos.0, t.goal_pos.1 - pos.1);
                    (d <= 6 * WORLD_UNITS_PER_CELL).then_some(((d, -t.base_urgency), i))
                })
                .min_by_key(|&(k, _)| k)
                .map(|(_, i)| i)
        }
        HumanTaskOrder::AttackLocation { target, .. } => candidates
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                let eff_dist = match t.kind {
                    SquadTaskKind::AttackCluster => {
                        distance2d(t.facing_pos.0 - target.0, t.facing_pos.1 - target.1)
                            .min(distance2d(t.goal_pos.0 - target.0, t.goal_pos.1 - target.1))
                    }
                    SquadTaskKind::PerchOverwatch => {
                        let d_perch = distance2d(
                            squad.center.0 - t.goal_pos.0,
                            squad.center.1 - t.goal_pos.1,
                        );
                        if d_perch <= 8 * WORLD_UNITS_PER_CELL {
                            distance2d(t.facing_pos.0 - target.0, t.facing_pos.1 - target.1)
                        } else {
                            return None;
                        }
                    }
                    _ => distance2d(t.goal_pos.0 - target.0, t.goal_pos.1 - target.1)
                        .saturating_add(2 * WORLD_UNITS_PER_CELL),
                };
                (eff_dist <= MAX_TASK_MATCH_DIST_WU).then_some(((eff_dist, -t.base_urgency), i))
            })
            .min_by_key(|&(k, _)| k)
            .map(|(_, i)| i),
        HumanTaskOrder::Move { dest, .. } => {
            let step_dist = distance2d(dest.0 - squad.center.0, dest.1 - squad.center.1);
            let best = candidates
                .iter()
                .enumerate()
                .filter_map(|(i, t)| {
                    let goal_dist = distance2d(t.goal_pos.0 - dest.0, t.goal_pos.1 - dest.1);
                    let eff_dist = match t.kind {
                        SquadTaskKind::AttackCluster => {
                            let facing_dist =
                                distance2d(t.facing_pos.0 - dest.0, t.facing_pos.1 - dest.1);
                            goal_dist.min(facing_dist.saturating_add(2 * WORLD_UNITS_PER_CELL))
                        }
                        SquadTaskKind::HoldZone
                        | SquadTaskKind::FetchObject
                        | SquadTaskKind::EscortTarget => {
                            let ring = t
                                .zone_radius_wu
                                .clamp(WORLD_UNITS_PER_CELL, 5 * WORLD_UNITS_PER_CELL);
                            if goal_dist <= ring {
                                goal_dist / 2
                            } else {
                                goal_dist
                            }
                        }
                        _ => goal_dist,
                    };
                    (eff_dist <= MAX_TASK_MATCH_DIST_WU).then_some(((eff_dist, -t.base_urgency), i))
                })
                .min_by_key(|&(k, _)| k)
                .map(|(_, i)| i)?;

            let chosen = &candidates[best];
            let chosen_goal_dist =
                distance2d(chosen.goal_pos.0 - dest.0, chosen.goal_pos.1 - dest.1);
            if step_dist < WORLD_UNITS_PER_CELL
                && chosen_goal_dist > chosen.zone_radius_wu.max(2 * WORLD_UNITS_PER_CELL)
            {
                return None;
            }
            Some(best)
        }
    }
}

pub fn classify_human_macro_action(
    origin: (i32, i32),
    dest: (i32, i32),
    threat_pos: Option<(i32, i32)>,
    objective_flag: Option<((i32, i32), i32)>,
    terrain: &TerrainGrid,
) -> MacroAction {
    if let Some((flag_pos, cap_radius)) = objective_flag {
        let dist_dest_flag = distance2d(dest.0 - flag_pos.0, dest.1 - flag_pos.1);
        let dist_origin_flag = distance2d(origin.0 - flag_pos.0, origin.1 - flag_pos.1);
        if dist_dest_flag <= cap_radius + WORLD_UNITS_PER_CELL {
            return MacroAction::ContestObjective;
        }
        if dist_dest_flag <= cap_radius + 9 * WORLD_UNITS_PER_CELL
            && dist_dest_flag <= dist_origin_flag + 3 * WORLD_UNITS_PER_CELL
        {
            return MacroAction::StageNearObjective;
        }
    }

    let Some(threat) = threat_pos else {
        return MacroAction::DirectAdvance;
    };

    let tx = threat.0 - origin.0;
    let ty = threat.1 - origin.1;
    let t_dist = distance2d(tx, ty).max(1);

    let mx = dest.0 - origin.0;
    let my = dest.1 - origin.1;
    let m_dist = distance2d(mx, my);
    let dest_dist_threat = distance2d(dest.0 - threat.0, dest.1 - threat.1);

    let forward_wu = ((i64::from(mx) * i64::from(tx) + i64::from(my) * i64::from(ty))
        / i64::from(t_dist)) as i32;
    let lateral_wu = ((i64::from(mx) * i64::from(-ty) + i64::from(my) * i64::from(tx)).abs()
        / i64::from(t_dist)) as i32;

    if forward_wu <= -2 * WORLD_UNITS_PER_CELL
        && dest_dist_threat > t_dist + (3 * WORLD_UNITS_PER_CELL) / 2
    {
        return MacroAction::RetreatOrDisengage;
    }

    let origin_z = terrain.tile_at_world(origin.0, origin.1).mean_z;
    let dest_z = terrain.tile_at_world(dest.0, dest.1).mean_z;
    let threat_z = terrain.tile_at_world(threat.0, threat.1).mean_z;
    if m_dist <= 3 * WORLD_UNITS_PER_CELL
        || ((dest_z >= origin_z + 96 || dest_z >= threat_z + 128)
            && dest_dist_threat >= 5 * WORLD_UNITS_PER_CELL
            && forward_wu < t_dist / 2)
    {
        return MacroAction::HoldOrCrestPerch;
    }

    if lateral_wu >= (5 * WORLD_UNITS_PER_CELL) / 2 && lateral_wu * 10 >= forward_wu.max(1) * 7 {
        return MacroAction::FlankMove;
    }

    MacroAction::DirectAdvance
}

fn identify_winning_or_leading_teams(sim: &Simulation, roles: &mut RoleCache) -> Vec<i16> {
    let world = &sim.engine;
    let explicit_winner = if world.game.winner >= 0 {
        Some(world.game.winner)
    } else {
        sim.game_end()
            .and_then(|e| (e.winner >= 0).then_some(e.winner))
    };
    if let Some(win_team) = explicit_winner {
        let mut out = vec![win_team];
        for pl in &world.players.players {
            let t = i16::from(pl.team);
            if t >= 0 && !out.contains(&t) && world.teams_are_allied(win_team, t) {
                out.push(t);
            }
        }
        return out;
    }

    let mut team_scores: BTreeMap<i16, i64> = BTreeMap::new();
    for idx in 0..world.monsters.len() {
        let m = &world.monsters[idx];
        let Some(def) = world.monster_definitions.get(m.definition) else {
            continue;
        };
        if !is_monster_alive_and_present(m, def) || m.team < 0 {
            continue;
        }
        let profile = roles.monster_profile(world, idx);
        *team_scores.entry(m.team).or_insert(0) += i64::from(monster_combat_value(m, &profile));
    }
    for tr in &world.statistics.team_rankings {
        if tr.team >= 0 {
            *team_scores.entry(tr.team).or_insert(0) += i64::from(tr.damage_dealt) / 2;
        }
    }
    let Some(&best) = team_scores.values().max() else {
        return Vec::new();
    };
    if best <= 0 {
        return Vec::new();
    }
    team_scores
        .into_iter()
        .filter_map(|(t, s)| (s == best).then_some(t))
        .collect()
}

#[derive(Clone)]
struct FloatPolicyNet {
    w1: [[f32; POLICY_FEATURES]; POLICY_HIDDEN],
    b1: [f32; POLICY_HIDDEN],
    macro_w: [[f32; POLICY_HIDDEN]; POLICY_MACRO_ACTIONS],
    macro_b: [f32; POLICY_MACRO_ACTIONS],
    form_w: [[f32; POLICY_HIDDEN]; POLICY_FORMATIONS],
    form_b: [f32; POLICY_FORMATIONS],
    target_w: [f32; POLICY_TARGET_FEATURES],
    task_w1: [[f32; POLICY_TASK_FEATURES]; POLICY_TASK_HIDDEN],
    task_b1: [f32; POLICY_TASK_HIDDEN],
    task_w2: [f32; POLICY_TASK_HIDDEN],
}

impl FloatPolicyNet {
    fn new_he(rng: &mut OfflineRng, has_task_samples: bool) -> Self {
        let s1 = (2.0f32 / (POLICY_FEATURES as f32)).sqrt();
        let s2 = (1.0f32 / (POLICY_HIDDEN as f32)).sqrt();
        let mut w1 = [[0.0f32; POLICY_FEATURES]; POLICY_HIDDEN];
        for row in &mut w1 {
            for w in row.iter_mut() {
                *w = rng.next_normal() * s1;
            }
        }
        let mut macro_w = [[0.0f32; POLICY_HIDDEN]; POLICY_MACRO_ACTIONS];
        for row in &mut macro_w {
            for w in row.iter_mut() {
                *w = rng.next_normal() * s2;
            }
        }
        let mut form_w = [[0.0f32; POLICY_HIDDEN]; POLICY_FORMATIONS];
        for row in &mut form_w {
            for w in row.iter_mut() {
                *w = rng.next_normal() * s2;
            }
        }
        let mut target_w = [0.0f32; POLICY_TARGET_FEATURES];
        for w in &mut target_w {
            *w = rng.next_normal() * 0.25;
        }

        let mut task_w1 = [[0.0f32; POLICY_TASK_FEATURES]; POLICY_TASK_HIDDEN];
        let mut task_b1 = [0.0f32; POLICY_TASK_HIDDEN];
        let mut task_w2 = [0.0f32; POLICY_TASK_HIDDEN];
        if has_task_samples {
            let st1 = 0.04f32 * (2.0f32 / (POLICY_TASK_FEATURES as f32)).sqrt();
            let st2 = 0.04f32 * (1.0f32 / (POLICY_TASK_HIDDEN as f32)).sqrt();
            for h in 0..POLICY_TASK_HIDDEN {
                task_b1[h] = (PRIOR_TASK_B1[h] as f32) / 65_536.0;
                task_w2[h] = f32::from(PRIOR_TASK_W2[h]) / 256.0 + rng.next_normal() * st2;
                for j in 0..POLICY_TASK_FEATURES {
                    task_w1[h][j] =
                        f32::from(PRIOR_TASK_W1[h][j]) / 256.0 + rng.next_normal() * st1;
                }
            }
        } else {
            for h in 0..POLICY_TASK_HIDDEN {
                task_b1[h] = (DEFAULT_TASK_B1[h] as f32) / 65_536.0;
                task_w2[h] = f32::from(DEFAULT_TASK_W2[h]) / 256.0;
                for j in 0..POLICY_TASK_FEATURES {
                    task_w1[h][j] = f32::from(DEFAULT_TASK_W1[h][j]) / 256.0;
                }
            }
        }

        Self {
            w1,
            b1: [0.05; POLICY_HIDDEN],
            macro_w,
            macro_b: [0.0; POLICY_MACRO_ACTIONS],
            form_w,
            form_b: [0.0; POLICY_FORMATIONS],
            target_w,
            task_w1,
            task_b1,
            task_w2,
        }
    }

    fn quantize(&self) -> TacticalPolicyNet {
        let q_i16 = |x: f32| -> i16 { (x * 256.0).round().clamp(-32_000.0, 32_000.0) as i16 };
        let q_b32 = |x: f32| -> i32 { (x * 65_536.0).round().clamp(-1.0e9, 1.0e9) as i32 };

        let mut net = TacticalPolicyNet::ZERO;
        for h in 0..POLICY_HIDDEN {
            net.b1[h] = q_b32(self.b1[h]);
            for j in 0..POLICY_FEATURES {
                net.w1[h][j] = q_i16(self.w1[h][j]);
            }
        }
        for a in 0..POLICY_MACRO_ACTIONS {
            net.macro_b[a] = q_b32(self.macro_b[a]);
            for h in 0..POLICY_HIDDEN {
                net.macro_w[a][h] = q_i16(self.macro_w[a][h]);
            }
        }
        for f in 0..POLICY_FORMATIONS {
            net.form_b[f] = q_b32(self.form_b[f]);
            for h in 0..POLICY_HIDDEN {
                net.form_w[f][h] = q_i16(self.form_w[f][h]);
            }
        }
        for k in 0..POLICY_TARGET_FEATURES {
            net.target_w[k] = q_i16(self.target_w[k]);
        }
        for h in 0..POLICY_TASK_HIDDEN {
            net.task_b1[h] = q_b32(self.task_b1[h]);
            net.task_w2[h] = q_i16(self.task_w2[h]);
            for j in 0..POLICY_TASK_FEATURES {
                net.task_w1[h][j] = q_i16(self.task_w1[h][j]);
            }
        }
        net
    }
}

#[derive(Clone)]
struct AdamState {
    m: Vec<f32>,
    v: Vec<f32>,
    step: u32,
}

impl AdamState {
    fn new(len: usize) -> Self {
        Self {
            m: vec![0.0; len],
            v: vec![0.0; len],
            step: 0,
        }
    }

    fn update(
        &mut self,
        params: &mut [f32],
        grads: &[f32],
        priors: &[f32],
        decay_rates: &[f32],
        lr: f32,
    ) {
        self.step = self.step.saturating_add(1);
        let beta1 = 0.9f32;
        let beta2 = 0.999f32;
        let eps = 1.0e-8f32;
        let bc1 = 1.0 - beta1.powi(self.step as i32);
        let bc2 = 1.0 - beta2.powi(self.step as i32);

        for i in 0..params.len() {
            let g = grads[i].clamp(-10.0, 10.0);
            self.m[i] = beta1 * self.m[i] + (1.0 - beta1) * g;
            self.v[i] = beta2 * self.v[i] + (1.0 - beta2) * g * g;
            let m_hat = self.m[i] / bc1;
            let v_hat = self.v[i] / bc2;
            let wd = decay_rates[i];
            if wd > 0.0 {
                params[i] -= lr * wd * (params[i] - priors[i]);
            }
            params[i] -= lr * m_hat / (v_hat.sqrt() + eps);
            params[i] = params[i].clamp(-16.0, 16.0);
        }
    }
}

const BASE_FLOAT_PARAMS: usize = POLICY_HIDDEN * POLICY_FEATURES
    + POLICY_HIDDEN
    + POLICY_MACRO_ACTIONS * POLICY_HIDDEN
    + POLICY_MACRO_ACTIONS
    + POLICY_FORMATIONS * POLICY_HIDDEN
    + POLICY_FORMATIONS
    + POLICY_TARGET_FEATURES;

const TASK_FLOAT_PARAMS: usize =
    POLICY_TASK_HIDDEN * POLICY_TASK_FEATURES + POLICY_TASK_HIDDEN + POLICY_TASK_HIDDEN;

const TOTAL_FLOAT_PARAMS: usize = BASE_FLOAT_PARAMS + TASK_FLOAT_PARAMS;

fn flatten_net(
    net: &FloatPolicyNet,
    base_wd: f32,
    has_move_samples: bool,
    has_target_samples: bool,
    has_task_samples: bool,
) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
    let mut p = Vec::with_capacity(TOTAL_FLOAT_PARAMS);
    let mut priors = Vec::with_capacity(TOTAL_FLOAT_PARAMS);
    let mut rates = Vec::with_capacity(TOTAL_FLOAT_PARAMS);
    let move_wd = if has_move_samples {
        base_wd.max(0.0)
    } else {
        0.0
    };
    let target_wd = if has_target_samples {
        base_wd.max(0.0)
    } else {
        0.0
    };
    let task_w1_wd = if has_task_samples {
        (base_wd.max(0.0) * 1_600.0).clamp(0.80, 2.00)
    } else {
        0.0
    };
    let task_wd = if has_task_samples {
        (base_wd.max(0.0) * 900.0).clamp(0.45, 1.20)
    } else {
        0.0
    };
    let task_b_wd = task_w1_wd;

    for row in &net.w1 {
        p.extend_from_slice(row);
        priors.extend(std::iter::repeat_n(0.0, POLICY_FEATURES));
        rates.extend(std::iter::repeat_n(move_wd, POLICY_FEATURES));
    }
    p.extend_from_slice(&net.b1);
    priors.extend(std::iter::repeat_n(0.0, POLICY_HIDDEN));
    rates.extend(std::iter::repeat_n(0.0, POLICY_HIDDEN));
    for row in &net.macro_w {
        p.extend_from_slice(row);
        priors.extend(std::iter::repeat_n(0.0, POLICY_HIDDEN));
        rates.extend(std::iter::repeat_n(move_wd, POLICY_HIDDEN));
    }
    p.extend_from_slice(&net.macro_b);
    priors.extend(std::iter::repeat_n(0.0, POLICY_MACRO_ACTIONS));
    rates.extend(std::iter::repeat_n(0.0, POLICY_MACRO_ACTIONS));
    for row in &net.form_w {
        p.extend_from_slice(row);
        priors.extend(std::iter::repeat_n(0.0, POLICY_HIDDEN));
        rates.extend(std::iter::repeat_n(move_wd, POLICY_HIDDEN));
    }
    p.extend_from_slice(&net.form_b);
    priors.extend(std::iter::repeat_n(0.0, POLICY_FORMATIONS));
    rates.extend(std::iter::repeat_n(0.0, POLICY_FORMATIONS));
    p.extend_from_slice(&net.target_w);
    priors.extend(std::iter::repeat_n(0.0, POLICY_TARGET_FEATURES));
    rates.extend(std::iter::repeat_n(target_wd, POLICY_TARGET_FEATURES));
    for (h, row) in net.task_w1.iter().enumerate() {
        p.extend_from_slice(row);
        for (j, &w0) in PRIOR_TASK_W1[h].iter().enumerate() {
            priors.push(f32::from(w0) / 256.0);
            let col_wd = if j == 4 { task_w1_wd * 8.0 } else { task_w1_wd };
            rates.push(col_wd);
        }
    }
    p.extend_from_slice(&net.task_b1);
    for &b0 in &PRIOR_TASK_B1 {
        priors.push((b0 as f32) / 65_536.0);
    }
    rates.extend(std::iter::repeat_n(task_b_wd, POLICY_TASK_HIDDEN));
    p.extend_from_slice(&net.task_w2);
    for &w0 in &PRIOR_TASK_W2 {
        priors.push(f32::from(w0) / 256.0);
    }
    rates.extend(std::iter::repeat_n(task_wd, POLICY_TASK_HIDDEN));
    debug_assert_eq!(p.len(), TOTAL_FLOAT_PARAMS);
    debug_assert_eq!(priors.len(), TOTAL_FLOAT_PARAMS);
    debug_assert_eq!(rates.len(), TOTAL_FLOAT_PARAMS);
    (p, priors, rates)
}

fn unflatten_net(p: &[f32], net: &mut FloatPolicyNet) {
    let mut off = 0usize;
    for row in &mut net.w1 {
        row.copy_from_slice(&p[off..off + POLICY_FEATURES]);
        off += POLICY_FEATURES;
    }
    net.b1.copy_from_slice(&p[off..off + POLICY_HIDDEN]);
    off += POLICY_HIDDEN;
    for row in &mut net.macro_w {
        row.copy_from_slice(&p[off..off + POLICY_HIDDEN]);
        off += POLICY_HIDDEN;
    }
    net.macro_b
        .copy_from_slice(&p[off..off + POLICY_MACRO_ACTIONS]);
    off += POLICY_MACRO_ACTIONS;
    for row in &mut net.form_w {
        row.copy_from_slice(&p[off..off + POLICY_HIDDEN]);
        off += POLICY_HIDDEN;
    }
    net.form_b.copy_from_slice(&p[off..off + POLICY_FORMATIONS]);
    off += POLICY_FORMATIONS;
    net.target_w
        .copy_from_slice(&p[off..off + POLICY_TARGET_FEATURES]);
    off += POLICY_TARGET_FEATURES;
    for row in &mut net.task_w1 {
        row.copy_from_slice(&p[off..off + POLICY_TASK_FEATURES]);
        off += POLICY_TASK_FEATURES;
    }
    net.task_b1
        .copy_from_slice(&p[off..off + POLICY_TASK_HIDDEN]);
    off += POLICY_TASK_HIDDEN;
    net.task_w2
        .copy_from_slice(&p[off..off + POLICY_TASK_HIDDEN]);
    off += POLICY_TASK_HIDDEN;
    debug_assert_eq!(off, TOTAL_FLOAT_PARAMS);
}

pub fn split_films_train_val(
    films: &[FilmDemonstrations],
    val_fraction_pct: usize,
) -> (Vec<&FilmDemonstrations>, Vec<&FilmDemonstrations>) {
    let mut keyed: Vec<(u64, &FilmDemonstrations)> = films
        .iter()
        .map(|f| (hash_film_key(&f.film_key), f))
        .collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.film_key.cmp(&b.1.film_key)));

    if keyed.len() < 2 || val_fraction_pct == 0 {
        return (keyed.into_iter().map(|(_, f)| f).collect(), Vec::new());
    }
    let val_count = ((keyed.len() * val_fraction_pct + 50) / 100)
        .max(1)
        .min(keyed.len() - 1);
    let val: Vec<&FilmDemonstrations> = keyed[..val_count].iter().map(|&(_, f)| f).collect();
    let train: Vec<&FilmDemonstrations> = keyed[val_count..].iter().map(|&(_, f)| f).collect();
    (train, val)
}

pub fn train_imitation_policy(
    films: &[FilmDemonstrations],
    cfg: &ImitationTrainConfig,
) -> ImitationTrainOutcome {
    let (train_films_vec, val_films_vec) = split_films_train_val(films, cfg.val_fraction_pct);
    let train_moves: Vec<&MovementSample> = train_films_vec
        .iter()
        .flat_map(|f| f.movements.iter())
        .collect();
    let train_targets: Vec<&TargetPairSample> = train_films_vec
        .iter()
        .flat_map(|f| f.target_pairs.iter())
        .collect();
    let train_tasks: Vec<&TaskPairSample> = train_films_vec
        .iter()
        .flat_map(|f| f.task_pairs.iter())
        .collect();

    let mut rng = OfflineRng::new(cfg.seed);
    let mut net = FloatPolicyNet::new_he(&mut rng, !train_tasks.is_empty());
    let (mut flat_params, prior_params, decay_rates) = flatten_net(
        &net,
        cfg.weight_decay,
        !train_moves.is_empty(),
        !train_targets.is_empty(),
        !train_tasks.is_empty(),
    );
    let mut adam = AdamState::new(flat_params.len());

    let epochs = cfg.epochs.max(1);
    let batch_size = cfg.batch_size.max(8);
    let mut move_order: Vec<usize> = (0..train_moves.len()).collect();
    let mut target_order: Vec<usize> = (0..train_targets.len()).collect();
    let mut task_order: Vec<usize> = (0..train_tasks.len()).collect();

    let mut best_quantized = net.quantize();
    let mut best_score = f64::INFINITY;

    for epoch in 0..epochs {
        let progress = (epoch as f32) / (epochs.max(1) as f32);
        let cosine = 0.5 * (1.0 + (std::f32::consts::PI * progress).cos());
        let lr = cfg.learning_rate * (0.1 + 0.9 * cosine);

        rng.shuffle(&mut move_order);
        rng.shuffle(&mut target_order);
        rng.shuffle(&mut task_order);

        let move_batches = move_order.len().div_ceil(batch_size);
        let target_batches = target_order.len().div_ceil(batch_size);
        let task_batches = task_order.len().div_ceil(batch_size);
        let steps = move_batches.max(target_batches).max(task_batches).max(1);

        for step_idx in 0..steps {
            unflatten_net(&flat_params, &mut net);
            let mut grads = vec![0.0f32; TOTAL_FLOAT_PARAMS];

            if !move_order.is_empty() {
                let m_batch_idx = step_idx % move_batches;
                let start = m_batch_idx * batch_size;
                let end = (start + batch_size).min(move_order.len());
                let slice = &move_order[start..end];
                accumulate_movement_batch_grads(&net, &train_moves, slice, &mut grads);
            }

            if !target_order.is_empty() {
                let t_batch_idx = step_idx % target_batches;
                let start = t_batch_idx * batch_size;
                let end = (start + batch_size).min(target_order.len());
                let slice = &target_order[start..end];
                accumulate_target_batch_grads(&net, &train_targets, slice, &mut grads);
            }

            if !task_order.is_empty() {
                let k_batch_idx = step_idx % task_batches;
                let start = k_batch_idx * batch_size;
                let end = (start + batch_size).min(task_order.len());
                let slice = &task_order[start..end];
                accumulate_task_batch_grads(&net, &train_tasks, slice, &mut grads);
            }

            adam.update(&mut flat_params, &grads, &prior_params, &decay_rates, lr);
            if !train_tasks.is_empty() {
                let w2_off = TOTAL_FLOAT_PARAMS - POLICY_TASK_HIDDEN;
                for h in 0..POLICY_TASK_HIDDEN {
                    let v = &mut flat_params[w2_off + h];
                    *v = if PRIOR_TASK_W2[h] >= 0 {
                        v.clamp(0.08, 0.36)
                    } else {
                        v.clamp(-0.36, -0.08)
                    };
                }
            }
        }

        unflatten_net(&flat_params, &mut net);
        let cand_q = net.quantize();
        let eval_slice = if val_films_vec.is_empty() {
            &train_films_vec
        } else {
            &val_films_vec
        };
        let metrics = evaluate_quantized_policy(&cand_q, eval_slice);
        let combined_loss = metrics.macro_loss
            + 0.75 * metrics.formation_loss
            + metrics.target_loss
            + metrics.task_loss;
        if combined_loss <= best_score {
            best_score = combined_loss;
            best_quantized = cand_q;
        }
    }

    let train_metrics = evaluate_quantized_policy(&best_quantized, &train_films_vec);
    let val_metrics = if val_films_vec.is_empty() {
        train_metrics
    } else {
        evaluate_quantized_policy(&best_quantized, &val_films_vec)
    };

    ImitationTrainOutcome {
        policy: best_quantized,
        train_films: train_films_vec.len(),
        val_films: val_films_vec.len(),
        train_metrics,
        val_metrics,
    }
}

fn accumulate_movement_batch_grads(
    net: &FloatPolicyNet,
    samples: &[&MovementSample],
    indices: &[usize],
    grads: &mut [f32],
) {
    if indices.is_empty() {
        return;
    }
    let inv_n = 1.0f32 / (indices.len() as f32);

    let off_w1 = 0usize;
    let off_b1 = off_w1 + POLICY_HIDDEN * POLICY_FEATURES;
    let off_mw = off_b1 + POLICY_HIDDEN;
    let off_mb = off_mw + POLICY_MACRO_ACTIONS * POLICY_HIDDEN;
    let off_fw = off_mb + POLICY_MACRO_ACTIONS;
    let off_fb = off_fw + POLICY_FORMATIONS * POLICY_HIDDEN;

    for &sample_idx in indices {
        let s = samples[sample_idx];
        let w = s.weight * inv_n;

        let mut x = [0.0f32; POLICY_FEATURES];
        for j in 0..POLICY_FEATURES {
            x[j] = f32::from(s.features[j]) / 256.0;
        }

        let mut z = [0.0f32; POLICY_HIDDEN];
        let mut h = [0.0f32; POLICY_HIDDEN];
        for hi in 0..POLICY_HIDDEN {
            let mut acc = net.b1[hi];
            for j in 0..POLICY_FEATURES {
                acc += net.w1[hi][j] * x[j];
            }
            z[hi] = acc;
            h[hi] = acc.clamp(0.0, 8.0);
        }

        let active_macro = if s.has_objective_flag {
            POLICY_MACRO_ACTIONS
        } else {
            4
        };
        let mut m_logits = [-1.0e9f32; POLICY_MACRO_ACTIONS];
        for a in 0..active_macro {
            let mut acc = net.macro_b[a];
            for hi in 0..POLICY_HIDDEN {
                acc += net.macro_w[a][hi] * h[hi];
            }
            m_logits[a] = acc;
        }
        let m_probs = softmax_slice(&m_logits[..active_macro]);

        let mut dh = [0.0f32; POLICY_HIDDEN];
        let target_a = s.macro_label.index();
        if target_a < active_macro {
            for a in 0..active_macro {
                let indicator = if a == target_a { 1.0 } else { 0.0 };
                let dl = w * (m_probs[a] - indicator);
                grads[off_mb + a] += dl;
                for hi in 0..POLICY_HIDDEN {
                    grads[off_mw + a * POLICY_HIDDEN + hi] += dl * h[hi];
                    dh[hi] += dl * net.macro_w[a][hi];
                }
            }
        }

        if let Some(form_label) = s.formation_label {
            let mut f_logits = [0.0f32; POLICY_FORMATIONS];
            for f in 0..POLICY_FORMATIONS {
                let mut acc = net.form_b[f];
                for hi in 0..POLICY_HIDDEN {
                    acc += net.form_w[f][hi] * h[hi];
                }
                f_logits[f] = acc;
            }
            let f_probs = softmax_slice(&f_logits);
            let target_f = form_label.index();
            for f in 0..POLICY_FORMATIONS {
                let indicator = if f == target_f { 1.0 } else { 0.0 };
                let dl = 0.85 * w * (f_probs[f] - indicator);
                grads[off_fb + f] += dl;
                for hi in 0..POLICY_HIDDEN {
                    grads[off_fw + f * POLICY_HIDDEN + hi] += dl * h[hi];
                    dh[hi] += dl * net.form_w[f][hi];
                }
            }
        }

        for hi in 0..POLICY_HIDDEN {
            if z[hi] > 0.0 && z[hi] < 8.0 {
                let dz = dh[hi];
                grads[off_b1 + hi] += dz;
                for j in 0..POLICY_FEATURES {
                    grads[off_w1 + hi * POLICY_FEATURES + j] += dz * x[j];
                }
            }
        }
    }
}

fn accumulate_target_batch_grads(
    net: &FloatPolicyNet,
    pairs: &[&TargetPairSample],
    indices: &[usize],
    grads: &mut [f32],
) {
    if indices.is_empty() {
        return;
    }
    let inv_n = 1.0f32 / (indices.len() as f32);
    let off_tw = BASE_FLOAT_PARAMS - POLICY_TARGET_FEATURES;

    for &pair_idx in indices {
        let p = pairs[pair_idx];
        let mut diff_feats = [0.0f32; POLICY_TARGET_FEATURES];
        let mut score_diff = 0.0f32;
        for k in 0..POLICY_TARGET_FEATURES {
            let d = f32::from(p.chosen[k] - p.rival[k]) / 256.0;
            diff_feats[k] = d;
            score_diff += net.target_w[k] * d;
        }
        let prob_wrong = 1.0 / (1.0 + score_diff.clamp(-20.0, 20.0).exp());
        let scale = -p.weight * inv_n * prob_wrong;
        for k in 0..POLICY_TARGET_FEATURES {
            grads[off_tw + k] += scale * diff_feats[k];
        }
    }
}

fn accumulate_task_batch_grads(
    net: &FloatPolicyNet,
    pairs: &[&TaskPairSample],
    indices: &[usize],
    grads: &mut [f32],
) {
    if indices.is_empty() {
        return;
    }
    let inv_n = 1.0f32 / (indices.len() as f32);
    let off_tw1 = BASE_FLOAT_PARAMS;
    let off_tb1 = off_tw1 + POLICY_TASK_HIDDEN * POLICY_TASK_FEATURES;
    let off_tw2 = off_tb1 + POLICY_TASK_HIDDEN;

    for &pair_idx in indices {
        let p = pairs[pair_idx];
        let mut x_c = [0.0f32; POLICY_TASK_FEATURES];
        let mut x_r = [0.0f32; POLICY_TASK_FEATURES];
        for j in 0..POLICY_TASK_FEATURES {
            x_c[j] = f32::from(p.chosen[j]) / 256.0;
            x_r[j] = f32::from(p.rival[j]) / 256.0;
        }

        let mut z_c = [0.0f32; POLICY_TASK_HIDDEN];
        let mut h_c = [0.0f32; POLICY_TASK_HIDDEN];
        let mut s_c = 0.0f32;

        let mut z_r = [0.0f32; POLICY_TASK_HIDDEN];
        let mut h_r = [0.0f32; POLICY_TASK_HIDDEN];
        let mut s_r = 0.0f32;

        for hi in 0..POLICY_TASK_HIDDEN {
            let mut acc_c = net.task_b1[hi];
            let mut acc_r = net.task_b1[hi];
            for j in 0..POLICY_TASK_FEATURES {
                let w = net.task_w1[hi][j];
                acc_c += w * x_c[j];
                acc_r += w * x_r[j];
            }
            z_c[hi] = acc_c;
            h_c[hi] = acc_c.clamp(0.0, 8.0);
            s_c += net.task_w2[hi] * h_c[hi];

            z_r[hi] = acc_r;
            h_r[hi] = acc_r.clamp(0.0, 8.0);
            s_r += net.task_w2[hi] * h_r[hi];
        }

        let score_diff = (s_c - s_r) * TASK_LOGIT_SCALE;
        let prob_wrong = 1.0 / (1.0 + score_diff.clamp(-20.0, 20.0).exp());
        let g_out = p.weight * inv_n * prob_wrong * TASK_LOGIT_SCALE;

        for hi in 0..POLICY_TASK_HIDDEN {
            grads[off_tw2 + hi] += g_out * (h_r[hi] - h_c[hi]);
            let w2 = net.task_w2[hi];
            if z_c[hi] > 0.0 && z_c[hi] < 8.0 {
                let dz_c = -g_out * w2;
                grads[off_tb1 + hi] += dz_c;
                let row_off = off_tw1 + hi * POLICY_TASK_FEATURES;
                for j in 0..POLICY_TASK_FEATURES {
                    grads[row_off + j] += dz_c * x_c[j];
                }
            }
            if z_r[hi] > 0.0 && z_r[hi] < 8.0 {
                let dz_r = g_out * w2;
                grads[off_tb1 + hi] += dz_r;
                let row_off = off_tw1 + hi * POLICY_TASK_FEATURES;
                for j in 0..POLICY_TASK_FEATURES {
                    grads[row_off + j] += dz_r * x_r[j];
                }
            }
        }
    }
}

pub fn evaluate_quantized_policy(
    policy: &TacticalPolicyNet,
    films: &[&FilmDemonstrations],
) -> PolicyEvalMetrics {
    let mut macro_loss_sum = 0.0f64;
    let mut macro_uniform_sum = 0.0f64;
    let mut macro_correct = 0.0f64;
    let mut macro_weight_sum = 0.0f64;
    let mut macro_samples = 0usize;

    let mut form_loss_sum = 0.0f64;
    let mut form_correct = 0.0f64;
    let mut form_weight_sum = 0.0f64;
    let mut formation_samples = 0usize;

    let mut target_loss_sum = 0.0f64;
    let mut target_correct = 0.0f64;
    let mut target_weight_sum = 0.0f64;
    let mut target_pairs = 0usize;

    let mut task_loss_sum = 0.0f64;
    let mut task_correct = 0.0f64;
    let mut task_weight_sum = 0.0f64;
    let mut task_pairs = 0usize;

    for film in films {
        for m in &film.movements {
            let eval = policy.evaluate(&m.features, m.has_objective_flag);
            let active = if m.has_objective_flag {
                POLICY_MACRO_ACTIONS
            } else {
                4
            };
            let target_idx = m.macro_label.index();
            if target_idx < active {
                let w = f64::from(m.weight);
                let logits_f: Vec<f64> = eval.macro_logits[..active]
                    .iter()
                    .map(|&l| f64::from(l) / 256.0)
                    .collect();
                let lse = log_sum_exp(&logits_f);
                macro_loss_sum += w * (lse - logits_f[target_idx]);
                macro_uniform_sum += w * (active as f64).ln();
                if eval.best_macro == m.macro_label {
                    macro_correct += w;
                }
                macro_weight_sum += w;
                macro_samples += 1;
            }

            if let Some(fl) = m.formation_label {
                let w = f64::from(m.weight);
                let logits_f: Vec<f64> = eval
                    .formation_logits
                    .iter()
                    .map(|&l| f64::from(l) / 256.0)
                    .collect();
                let lse = log_sum_exp(&logits_f);
                form_loss_sum += w * (lse - logits_f[fl.index()]);
                if eval.best_formation == fl {
                    form_correct += w;
                }
                form_weight_sum += w;
                formation_samples += 1;
            }
        }

        for tp in &film.target_pairs {
            let w = f64::from(tp.weight);
            let cs = policy.score_target(&tp.chosen);
            let rs = policy.score_target(&tp.rival);
            let diff = f64::from(cs - rs) / 256.0;
            let loss = if diff >= 0.0 {
                (-diff).exp().ln_1p()
            } else {
                -diff + diff.exp().ln_1p()
            };
            target_loss_sum += w * loss;
            if cs > rs {
                target_correct += w;
            } else if cs == rs {
                target_correct += 0.5 * w;
            }
            target_weight_sum += w;
            target_pairs += 1;
        }

        for kp in &film.task_pairs {
            let w = f64::from(kp.weight);
            let cs = policy.score_task(&kp.chosen);
            let rs = policy.score_task(&kp.rival);
            let diff = (f64::from(cs - rs) * f64::from(TASK_LOGIT_SCALE)) / 256.0;
            let loss = if diff >= 0.0 {
                (-diff).exp().ln_1p()
            } else {
                -diff + diff.exp().ln_1p()
            };
            task_loss_sum += w * loss;
            if cs > rs {
                task_correct += w;
            } else if cs == rs {
                task_correct += 0.5 * w;
            }
            task_weight_sum += w;
            task_pairs += 1;
        }
    }

    PolicyEvalMetrics {
        macro_loss: if macro_weight_sum > 0.0 {
            macro_loss_sum / macro_weight_sum
        } else {
            0.0
        },
        uniform_macro_loss: if macro_weight_sum > 0.0 {
            macro_uniform_sum / macro_weight_sum
        } else {
            0.0
        },
        macro_top1_pct: if macro_weight_sum > 0.0 {
            100.0 * macro_correct / macro_weight_sum
        } else {
            0.0
        },
        macro_samples,
        formation_loss: if form_weight_sum > 0.0 {
            form_loss_sum / form_weight_sum
        } else {
            0.0
        },
        uniform_formation_loss: if form_weight_sum > 0.0 {
            4.0f64.ln()
        } else {
            0.0
        },
        formation_top1_pct: if form_weight_sum > 0.0 {
            100.0 * form_correct / form_weight_sum
        } else {
            0.0
        },
        formation_samples,
        target_loss: if target_weight_sum > 0.0 {
            target_loss_sum / target_weight_sum
        } else {
            0.0
        },
        uniform_target_loss: if target_weight_sum > 0.0 {
            2.0f64.ln()
        } else {
            0.0
        },
        target_pair_acc_pct: if target_weight_sum > 0.0 {
            100.0 * target_correct / target_weight_sum
        } else {
            0.0
        },
        target_pairs,
        task_loss: if task_weight_sum > 0.0 {
            task_loss_sum / task_weight_sum
        } else {
            0.0
        },
        uniform_task_loss: if task_weight_sum > 0.0 {
            2.0f64.ln()
        } else {
            0.0
        },
        task_pair_acc_pct: if task_weight_sum > 0.0 {
            100.0 * task_correct / task_weight_sum
        } else {
            0.0
        },
        task_pairs,
    }
}

fn softmax_slice(logits: &[f32]) -> Vec<f32> {
    let max_l = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut exps: Vec<f32> = logits.iter().map(|&l| (l - max_l).exp()).collect();
    let sum: f32 = exps.iter().sum::<f32>().max(1.0e-9);
    for v in &mut exps {
        *v /= sum;
    }
    exps
}

fn log_sum_exp(logits: &[f64]) -> f64 {
    let max_l = logits.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let sum: f64 = logits.iter().map(|&l| (l - max_l).exp()).sum();
    max_l + sum.max(1.0e-12).ln()
}

fn hash_film_key(key: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in key.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^ (h >> 31)
}

struct OfflineRng(u64);

impl OfflineRng {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9e37_79b9_7f4a_7c15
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

    fn next_f32_open(&mut self) -> f32 {
        let bits = ((self.next_u64() >> 40) as u32) | 1;
        (bits as f32) * (1.0 / ((1u32 << 24) as f32))
    }

    fn next_normal(&mut self) -> f32 {
        let u1 = self.next_f32_open();
        let u2 = self.next_f32_open();
        (-2.0 * u1.ln()).sqrt() * (std::f32::consts::TAU * u2).cos()
    }

    fn shuffle(&mut self, slice: &mut [usize]) {
        for i in (1..slice.len()).rev() {
            let j = (self.next_u64() as usize) % (i + 1);
            slice.swap(i, j);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strategy::GAME_TYPE_BODY_COUNT;

    #[test]
    fn behavioral_cloning_trainer_converges_above_85_pct_on_synthetic_human_habits() {
        let mut films = Vec::new();
        for film_idx in 0..20usize {
            let mut movements = Vec::new();
            let mut target_pairs = Vec::new();
            let jitter = ((film_idx as i16 % 5) - 2) * 8;

            let mut f_adv = [0i16; POLICY_FEATURES];
            f_adv[0] = 200 + jitter;
            f_adv[1] = 180 + jitter;
            f_adv[8] = 220;
            f_adv[12] = 230;
            f_adv[16] = -256;
            movements.push(MovementSample {
                features: f_adv,
                has_objective_flag: false,
                macro_label: MacroAction::DirectAdvance,
                formation_label: Some(FormationChoice::LongLine),
                weight: 1.5,
            });

            let mut f_flank = [0i16; POLICY_FEATURES];
            f_flank[3] = 240 + jitter;
            f_flank[4] = 190;
            f_flank[12] = 200;
            f_flank[16] = -256;
            movements.push(MovementSample {
                features: f_flank,
                has_objective_flag: false,
                macro_label: MacroAction::FlankMove,
                formation_label: Some(FormationChoice::LooseLine),
                weight: 1.5,
            });

            let mut f_perch = [0i16; POLICY_FEATURES];
            f_perch[2] = 210 + jitter;
            f_perch[6] = 200;
            f_perch[7] = 220;
            f_perch[13] = 230;
            f_perch[16] = -256;
            movements.push(MovementSample {
                features: f_perch,
                has_objective_flag: false,
                macro_label: MacroAction::HoldOrCrestPerch,
                formation_label: Some(FormationChoice::StaggeredLine),
                weight: 1.0,
            });

            let mut f_retreat = [0i16; POLICY_FEATURES];
            f_retreat[0] = -220 + jitter;
            f_retreat[1] = -210;
            f_retreat[14] = 220;
            f_retreat[15] = 256;
            f_retreat[16] = -256;
            movements.push(MovementSample {
                features: f_retreat,
                has_objective_flag: false,
                macro_label: MacroAction::RetreatOrDisengage,
                formation_label: Some(FormationChoice::LooseLine),
                weight: 1.0,
            });

            let mut f_contest = [0i16; POLICY_FEATURES];
            f_contest[0] = 140 + jitter;
            f_contest[16] = 256;
            f_contest[18] = -256;
            f_contest[19] = 240;
            movements.push(MovementSample {
                features: f_contest,
                has_objective_flag: true,
                macro_label: MacroAction::ContestObjective,
                formation_label: Some(FormationChoice::ShortLine),
                weight: 1.5,
            });

            let mut f_stage = [0i16; POLICY_FEATURES];
            f_stage[15] = 256;
            f_stage[16] = 256;
            f_stage[18] = 0;
            f_stage[19] = 20 + jitter.abs();
            movements.push(MovementSample {
                features: f_stage,
                has_objective_flag: true,
                macro_label: MacroAction::StageNearObjective,
                formation_label: Some(FormationChoice::StaggeredLine),
                weight: 1.2,
            });

            target_pairs.push(TargetPairSample {
                chosen: [256, 0, 0, 0, 64, 220, 256, 256],
                rival: [0, 0, 0, 0, 0, 180, 256, 256],
                weight: 1.5,
            });
            target_pairs.push(TargetPairSample {
                chosen: [0, 256, 0, 0, 128, 210, 256, 256],
                rival: [0, 0, 0, 256, 0, 140, 0, 0],
                weight: 1.0,
            });

            let task_pairs = vec![
                TaskPairSample {
                    chosen: [
                        256,
                        220 + jitter,
                        256,
                        140,
                        40,
                        160,
                        0,
                        120,
                        256,
                        0,
                        0,
                        0,
                        0,
                        256,
                    ],
                    rival: [
                        256, 180, 24, -160, 210, -120, 180, -80, -256, 0, 190, 0, 0, 0,
                    ],
                    weight: 1.5,
                },
                TaskPairSample {
                    chosen: [
                        -256,
                        150,
                        256,
                        180 + jitter,
                        50,
                        200,
                        0,
                        190,
                        256,
                        256,
                        0,
                        0,
                        180,
                        0,
                    ],
                    rival: [
                        -256, 150, 256, -140, 180, -210, 220, -140, -256, -256, 220, 230, 0, 0,
                    ],
                    weight: 1.2,
                },
            ];

            films.push(FilmDemonstrations {
                film_key: format!("synthetic_match_{film_idx:02}.m2rec"),
                game_type: if film_idx % 2 == 0 {
                    GAME_TYPE_BODY_COUNT
                } else {
                    9
                },
                movements,
                target_pairs,
                task_pairs,
            });
        }

        let outcome = train_imitation_policy(
            &films,
            &ImitationTrainConfig {
                epochs: 80,
                batch_size: 24,
                learning_rate: 0.02,
                weight_decay: 0.001,
                val_fraction_pct: 15,
                seed: 20_261_221,
            },
        );
        assert_eq!(outcome.train_films, 17);
        assert_eq!(outcome.val_films, 3);
        assert!(
            outcome.val_metrics.macro_loss < outcome.val_metrics.uniform_macro_loss * 0.4,
            "val macro loss {:.3} did not beat uniform {:.3}",
            outcome.val_metrics.macro_loss,
            outcome.val_metrics.uniform_macro_loss
        );
        assert!(
            outcome.val_metrics.macro_top1_pct >= 85.0,
            "expected >=85% val macro top-1 accuracy, got {:.1}%",
            outcome.val_metrics.macro_top1_pct
        );
        assert!(
            outcome.val_metrics.formation_top1_pct >= 85.0,
            "expected >=85% val formation top-1 accuracy, got {:.1}%",
            outcome.val_metrics.formation_top1_pct
        );
        assert!(
            outcome.val_metrics.target_pair_acc_pct >= 95.0,
            "expected >=95% val target ranking accuracy, got {:.1}%",
            outcome.val_metrics.target_pair_acc_pct
        );
        assert!(
            outcome.val_metrics.task_loss < outcome.val_metrics.uniform_task_loss * 0.4,
            "val task loss {:.3} did not beat uniform {:.3}",
            outcome.val_metrics.task_loss,
            outcome.val_metrics.uniform_task_loss
        );
        assert!(
            outcome.val_metrics.task_pair_acc_pct > 85.0,
            "expected >85% val task pair accuracy, got {:.1}%",
            outcome.val_metrics.task_pair_acc_pct
        );

        let mut legacy_only_films = films.clone();
        for f in &mut legacy_only_films {
            f.task_pairs.clear();
        }
        let legacy_outcome = train_imitation_policy(
            &legacy_only_films,
            &ImitationTrainConfig {
                epochs: 8,
                batch_size: 16,
                learning_rate: 0.01,
                weight_decay: 0.001,
                val_fraction_pct: 0,
                seed: 7,
            },
        );
        assert_eq!(legacy_outcome.train_metrics.task_pairs, 0);
        assert_eq!(legacy_outcome.policy.task_w1, DEFAULT_TASK_W1);
        assert_eq!(legacy_outcome.policy.task_b1, DEFAULT_TASK_B1);
        assert_eq!(legacy_outcome.policy.task_w2, DEFAULT_TASK_W2);
    }

    fn encode_player_name(s: &str) -> PlayerName {
        let mut buf = [0u8; 32];
        let bytes = s.as_bytes();
        let len = bytes.len().min(buf.len() - 1);
        buf[..len].copy_from_slice(&bytes[..len]);
        buf
    }

    fn make_player(id: i32, team: i8) -> Player {
        Player {
            flags: 0,
            field_09: 0,
            team,
            field_0b: 0,
            id,
        }
    }

    #[test]
    fn bot_player_commands_are_detected_and_filtered() {
        let players = vec![
            make_player(0, 0),
            make_player(3, 1),
            make_player(5, 0),
            make_player(7, 1),
        ];
        let names = vec![
            encode_player_name("Alice"),
            encode_player_name("[Bot] Alpha"),
            encode_player_name("BotMaster"),
            [0u8; 32],
        ];
        let fallback_names = vec![
            "Alice".to_string(),
            "fallback".to_string(),
            "BotMaster".to_string(),
            "[Bot] Beta".to_string(),
        ];

        let bot_ids = collect_bot_net_ids(&players, &names, &fallback_names);
        assert_eq!(bot_ids, BTreeSet::from([3u8, 7u8]));

        let v_new = game_options::GAMEPLAY_1_8_4 + 1;
        assert!(!is_bot_command(&players, v_new, &bot_ids, 0));
        assert!(is_bot_command(&players, v_new, &bot_ids, 3));
        assert!(!is_bot_command(&players, v_new, &bot_ids, 5));
        assert!(is_bot_command(&players, v_new, &bot_ids, 7));
        assert!(!is_bot_command(&players, v_new, &bot_ids, 1));
        assert!(!is_bot_command(&players, v_new, &bot_ids, 0xff));

        let v_old = game_options::GAMEPLAY_1_8_4;
        assert!(!is_bot_command(&players, v_old, &bot_ids, 0));
        assert!(is_bot_command(&players, v_old, &bot_ids, 1));
        assert!(!is_bot_command(&players, v_old, &bot_ids, 2));
        assert!(is_bot_command(&players, v_old, &bot_ids, 3));
        assert!(!is_bot_command(&players, v_old, &bot_ids, 0xff));
    }

    #[test]
    fn collect_film_paths_caps_directory_recursion_depth() {
        let root =
            std::env::temp_dir().join(format!("mandrake-imitation-depth-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut cur = root.clone();
        for depth in 0..=20usize {
            std::fs::create_dir_all(&cur).expect("create dir");
            if depth == MAX_DIR_WALK_DEPTH - 1 || depth == MAX_DIR_WALK_DEPTH {
                std::fs::write(cur.join(format!("film_{depth}.m2rec")), [0u8; 64])
                    .expect("write film");
            }
            cur = cur.join("sub");
        }
        let mut found = Vec::new();
        collect_m2rec_paths(&root, 0, &mut found);
        assert_eq!(found.len(), 1);
        assert!(found[0].ends_with(format!("film_{}.m2rec", MAX_DIR_WALK_DEPTH - 1)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn match_human_order_to_candidate_handles_move_pickup_attack_location_and_skips_noise() {
        use crate::strategy::LMOTH_CAPTURE_RADIUS;

        let world = Simulation::new(1);
        let view = Myth2WorldView::new(&world);
        let squad = SquadGroup {
            slot: SquadSlot::VanguardCenter,
            role: UnitRole::MeleeVanguard,
            unit_indices: vec![0],
            unit_ids: vec![10],
            center: (6 * WORLD_UNITS_PER_CELL, 6 * WORLD_UNITS_PER_CELL),
            combat_value: 400,
            mean_speed: 20,
            min_range_wu: 0,
            max_range_wu: WORLD_UNITS_PER_CELL,
            blast_radius_wu: 0,
            attack_recovery_ticks: 15,
            duds_in_water_pct: 0,
            duds_in_water: false,
            high_arc: false,
            unit_count: 1,
        };

        let hold_hill = SquadTask::new(
            TaskKey::for_flag(SquadTaskKind::HoldZone, 0),
            (20 * WORLD_UNITS_PER_CELL, 20 * WORLD_UNITS_PER_CELL),
            (32 * WORLD_UNITS_PER_CELL, 20 * WORLD_UNITS_PER_CELL),
            LMOTH_CAPTURE_RADIUS,
            820,
            600,
        );
        let fetch_ball = SquadTask::new(
            TaskKey::for_object(SquadTaskKind::FetchObject, 444, 1),
            (14 * WORLD_UNITS_PER_CELL, 26 * WORLD_UNITS_PER_CELL),
            (14 * WORLD_UNITS_PER_CELL, 26 * WORLD_UNITS_PER_CELL),
            2 * WORLD_UNITS_PER_CELL,
            860,
            400,
        )
        .with_pickup(Some((7, 444)));
        let attack_enemy = SquadTask::new(
            TaskKey::for_cluster(SquadTaskKind::AttackCluster, 1, 0, 0),
            (18 * WORLD_UNITS_PER_CELL, 8 * WORLD_UNITS_PER_CELL),
            (32 * WORLD_UNITS_PER_CELL, 8 * WORLD_UNITS_PER_CELL),
            3 * WORLD_UNITS_PER_CELL,
            700,
            600,
        );
        let candidates = [hold_hill, fetch_ball, attack_enemy];
        let units = [10u16];

        assert_eq!(
            match_human_order_to_candidate(
                &view,
                &squad,
                &candidates,
                &HumanTaskOrder::Move {
                    unit_ids: &units,
                    dest: (21 * WORLD_UNITS_PER_CELL, 20 * WORLD_UNITS_PER_CELL),
                },
            ),
            Some(0)
        );
        assert_eq!(
            match_human_order_to_candidate(
                &view,
                &squad,
                &candidates,
                &HumanTaskOrder::PickUp {
                    unit_ids: &units,
                    object: (7, 444),
                },
            ),
            Some(1)
        );
        assert_eq!(
            match_human_order_to_candidate(
                &view,
                &squad,
                &candidates,
                &HumanTaskOrder::AttackLocation {
                    unit_ids: &units,
                    target: (31 * WORLD_UNITS_PER_CELL, 8 * WORLD_UNITS_PER_CELL),
                },
            ),
            Some(2)
        );
        assert_eq!(
            match_human_order_to_candidate(
                &view,
                &squad,
                &candidates,
                &HumanTaskOrder::Move {
                    unit_ids: &units,
                    dest: (60 * WORLD_UNITS_PER_CELL, 60 * WORLD_UNITS_PER_CELL),
                },
            ),
            None
        );
        assert_eq!(
            match_human_order_to_candidate(
                &view,
                &squad,
                &candidates,
                &HumanTaskOrder::PickUp {
                    unit_ids: &units,
                    object: (99, 9999),
                },
            ),
            None
        );
    }
}
