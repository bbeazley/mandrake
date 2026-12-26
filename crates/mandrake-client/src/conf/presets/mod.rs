mod embedded;
mod watch;

#[cfg(test)]
mod tests;

use crate::conf::layered::LayeredFile;
use crate::controls::Diagnostic;
use crate::fog::config::FogLayer;
use crate::landscape_override::PresetOrigin;
use crate::lighting::LightingLayer;
use crate::lighting::projectiles::GameRules;
use crate::water::config::{WaterPresetLayer, WaterTablePatch};
use mandrake_tag::tfl::Game;
use std::collections::BTreeSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub(crate) use embedded::{load_embedded_presets_from_archive, read_plugin_header_info};
#[cfg(target_arch = "wasm32")]
use mandrake_conf::preset_sidecar::PresetDiagnostic;
#[cfg(test)]
pub(crate) use mandrake_conf::preset_sidecar::parse_preset_file;
pub(crate) use mandrake_conf::preset_sidecar::{
    ActivePlugin, MAX_PRESET_FILE_BYTES, ParsedPresetFile, PresetCheckReport,
    PresetSectionDiagnostics as PresetDiagnostics, PresetValidationMode, non_numeric_stem,
    normalize_preset_line_endings, parse_preset_file_with_origin, plugin_name_matches,
};
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use mandrake_conf::preset_sidecar::{PresetCheckResult, PresetSeverity};
pub(crate) use watch::PresetWatch;

use embedded::{
    open_archive_for_embedded_preset, plugin_archive_search_dirs, scan_plugin_archives_in_dir,
    scan_plugin_headers,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PluginPresets {
    pub(crate) lighting: Vec<LayeredFile<LightingLayer>>,
    pub(crate) fog: Vec<LayeredFile<FogLayer>>,
    pub(crate) water: Vec<WaterPresetLayer>,
    pub(crate) projectile_lighting: Vec<GameRules>,
    pub(crate) diagnostics: PresetDiagnostics,
}

impl PluginPresets {
    pub(crate) fn log_diagnostics(&self) {
        for d in &self.diagnostics.common {
            eprintln!("presets: {d}");
        }
        for d in &self.diagnostics.lighting {
            eprintln!("lighting: {d}");
        }
        for d in &self.diagnostics.fog {
            eprintln!("fog: {d}");
        }
        for d in &self.diagnostics.water {
            tracing::warn!("water: {d}");
        }
        for d in &self.diagnostics.projectile_lighting {
            eprintln!("projectile_lighting: {d}");
        }
    }

    pub(super) fn push_file(&mut self, parsed: ParsedPresetFile) {
        if parsed.lighting.default.is_set() || !parsed.lighting.maps.is_empty() {
            self.lighting.push(parsed.lighting);
        }
        if parsed.fog.default.is_set() || !parsed.fog.maps.is_empty() {
            self.fog.push(parsed.fog);
        }
        if !parsed.water.is_empty() {
            self.water.push(parsed.water);
        }
        if !parsed.projectile_lighting.is_empty() {
            self.projectile_lighting.push(parsed.projectile_lighting);
        }
    }
}

pub(crate) fn myth2_plugins_dir(archive: &Path) -> Option<PathBuf> {
    archive
        .parent()
        .and_then(Path::parent)
        .map(|g| g.join("plugins"))
}

pub(crate) fn tfl_plugins_dir(args: &crate::args::Args) -> PathBuf {
    args.tfl_data
        .clone()
        .unwrap_or_else(crate::tfl_map::default_tfl_dir)
        .join("plugins")
}

pub(crate) fn resolve_ci_subdir(base: &Path, name: &str) -> PathBuf {
    if let Some(found) = mandrake_common::fs_ci::find_ci_child_dir(base, name) {
        return found;
    }
    if let Some(found) =
        mandrake_common::fs_ci::vfs_find_ci_child_dir(mandrake_common::game_vfs(), base, name)
    {
        return found;
    }
    base.join(name)
}

pub(crate) fn plugin_sidecar_dirs(active_game: Game, plugins_dir: Option<&Path>) -> Vec<PathBuf> {
    let Some(dir) = plugins_dir else {
        return Vec::new();
    };
    let mut dirs = Vec::new();
    let mut seen = BTreeSet::new();
    let mut push_unique = |candidate: PathBuf| {
        let key = std::fs::canonicalize(&candidate).unwrap_or_else(|_| candidate.clone());
        if seen.insert(key) {
            dirs.push(candidate);
        }
    };

    if dir
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("plugins"))
        && let Some(parent) = dir.parent()
    {
        let parent_is_tags = parent
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("tags"));
        if !parent_is_tags {
            let tags_dir = resolve_ci_subdir(parent, "tags");
            let tags_plugins = resolve_ci_subdir(&tags_dir, "plugins");
            if active_game == Game::Tfl
                || tags_plugins.is_dir()
                || !mandrake_common::game_vfs()
                    .list_dir(&tags_plugins.to_string_lossy())
                    .is_empty()
            {
                push_unique(tags_plugins);
            }
        }
    }

    push_unique(dir.to_path_buf());
    dirs
}

pub(crate) fn sidecar_config_dir(
    conf: Option<&Path>,
    used_path: Option<&Path>,
    headless: bool,
) -> Option<PathBuf> {
    if headless {
        conf.and_then(Path::parent).map(Path::to_path_buf)
    } else {
        used_path
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(crate::user_dirs::config_dir)
    }
}

pub(crate) fn resolve_active_plugins(
    names: &[String],
    plugins_dir: Option<&Path>,
) -> Vec<ActivePlugin> {
    resolve_active_plugins_with_hints(names, plugins_dir, &[])
}

pub(crate) fn resolve_active_plugins_with_hints(
    names: &[String],
    plugins_dir: Option<&Path>,
    hints: &[ActivePlugin],
) -> Vec<ActivePlugin> {
    if names.is_empty() {
        return Vec::new();
    }
    let mut scanned = Vec::new();
    for sidecar_dir in plugin_sidecar_dirs(Game::Tfl, plugins_dir) {
        scan_plugin_headers(&sidecar_dir, &mut scanned);
    }
    names
        .iter()
        .map(|name| {
            let checksum = scanned
                .iter()
                .find(|(file_name, header_name, _)| {
                    plugin_name_matches(file_name, name)
                        || (!header_name.is_empty() && plugin_name_matches(header_name, name))
                })
                .and_then(|(_, _, c)| *c)
                .or_else(|| {
                    hints
                        .iter()
                        .find(|h| plugin_name_matches(&h.name, name))
                        .and_then(|h| h.checksum)
                });
            ActivePlugin::new(name.clone(), checksum)
        })
        .collect()
}

pub(crate) fn active_plugin_from_path(path: &Path) -> Option<ActivePlugin> {
    let file_name = path.file_name()?.to_string_lossy().into_owned();
    let fallback_name = if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gor"))
    {
        path.file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or(file_name)
    } else {
        file_name
    };
    match read_plugin_header_info(path) {
        Some((header_name, checksum)) => {
            let trimmed = header_name.trim();
            let name = if trimmed.is_empty() {
                fallback_name
            } else {
                trimmed.to_owned()
            };
            Some(ActivePlugin::new(name, checksum))
        }
        None => Some(ActivePlugin::from_name(fallback_name)),
    }
}

pub(crate) fn discover_for_run(
    active_game: Game,
    conf: Option<&Path>,
    headless: bool,
    plugins_dir: Option<&Path>,
    active_plugins: &[ActivePlugin],
) -> PluginPresets {
    let conf_path = crate::conf::to_read(conf, headless);
    let config_dir = sidecar_config_dir(conf, conf_path.as_deref(), headless);
    discover_presets(
        active_game,
        plugins_dir,
        config_dir.as_deref(),
        active_plugins,
    )
}

fn list_preset_dir_files(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    let mut push = |p: PathBuf| {
        let Some(name_os) = p.file_name() else {
            return;
        };
        let key = std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
        if seen.insert(key) {
            let lower = name_os.to_string_lossy().to_ascii_lowercase();
            files.push((lower, p));
        }
    };

    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.filter_map(Result::ok) {
            let p = e.path();
            if p.is_file() {
                push(p);
            }
        }
    }

    let vfs = mandrake_common::game_vfs();
    for entry_str in vfs.list_dir(&dir.to_string_lossy()) {
        if vfs.is_file(&entry_str) {
            push(PathBuf::from(entry_str));
        }
    }

    #[cfg(target_arch = "wasm32")]
    if let Ok(entries) = crate::config_store::list_dir(dir) {
        for p in entries {
            if crate::config_store::is_file(&p) {
                push(p);
            }
        }
    }

    files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    files
}

enum PresetReadError {
    Oversized(u64),
    Io(String),
}

fn read_vfs_preset_text(path_str: &str) -> Option<Result<String, PresetReadError>> {
    let vfs = mandrake_common::game_vfs();
    if !vfs.is_file(path_str) {
        return None;
    }
    let mut reader = match vfs.open_reader(path_str) {
        Ok(r) => r,
        Err(e) => return Some(Err(PresetReadError::Io(e.to_string()))),
    };
    if let Ok(len) = reader.seek(SeekFrom::End(0)) {
        if len > MAX_PRESET_FILE_BYTES as u64 {
            return Some(Err(PresetReadError::Oversized(len)));
        }
        let _ = reader.seek(SeekFrom::Start(0));
    }
    let mut buf = Vec::new();
    if let Err(e) = reader
        .take((MAX_PRESET_FILE_BYTES + 1) as u64)
        .read_to_end(&mut buf)
    {
        return Some(Err(PresetReadError::Io(e.to_string())));
    }
    if buf.len() > MAX_PRESET_FILE_BYTES {
        return Some(Err(PresetReadError::Oversized(buf.len() as u64)));
    }
    Some(String::from_utf8(buf).map_err(|e| PresetReadError::Io(e.to_string())))
}

fn read_preset_sidecar_text(path: &Path) -> Result<String, PresetReadError> {
    if let Ok(meta) = std::fs::metadata(path)
        && meta.is_file()
    {
        if meta.len() > MAX_PRESET_FILE_BYTES as u64 {
            return Err(PresetReadError::Oversized(meta.len()));
        }
        let text = std::fs::read_to_string(path).map_err(|e| PresetReadError::Io(e.to_string()))?;
        if text.len() > MAX_PRESET_FILE_BYTES {
            return Err(PresetReadError::Oversized(text.len() as u64));
        }
        return Ok(text);
    }

    let path_str = path.to_string_lossy();
    if let Some(res) = read_vfs_preset_text(&path_str) {
        return res;
    }

    #[cfg(target_arch = "wasm32")]
    if crate::config_store::is_file(path) {
        let text = crate::config_store::read_to_string(path)
            .map_err(|e| PresetReadError::Io(e.to_string()))?;
        if text.len() > MAX_PRESET_FILE_BYTES {
            return Err(PresetReadError::Oversized(text.len() as u64));
        }
        return Ok(text);
    }

    std::fs::read_to_string(path).map_err(|e| PresetReadError::Io(e.to_string()))
}

pub(crate) fn discover_presets(
    active_game: Game,
    plugins_dir: Option<&Path>,
    config_dir: Option<&Path>,
    active_plugins: &[ActivePlugin],
) -> PluginPresets {
    let mut presets = PluginPresets::default();
    let mut loaded_paths: BTreeSet<PathBuf> = BTreeSet::new();
    let sidecar_dirs = plugin_sidecar_dirs(active_game, plugins_dir);

    let mut scanned_archives = Vec::new();
    let archive_dirs = plugin_archive_search_dirs(active_game, &sidecar_dirs, config_dir);
    if !active_plugins.is_empty() {
        for dir in &archive_dirs {
            scan_plugin_archives_in_dir(dir, &mut scanned_archives);
        }
    }
    let scanned_headers: Vec<(String, String, Option<u32>)> = scanned_archives
        .iter()
        .map(|a| (a.file_name.clone(), a.header_name.clone(), a.checksum))
        .collect();
    let effective_active = expand_active_plugins(active_plugins, &scanned_headers);

    if let Some(dir) = config_dir {
        let presets_dir = resolve_ci_subdir(dir, "presets");
        scan_preset_subdir(
            active_game,
            &resolve_ci_subdir(&presets_dir, "synced"),
            &effective_active,
            true,
            &mut loaded_paths,
            &mut presets,
        );
    }

    if !active_plugins.is_empty() {
        let mut loaded_archives: BTreeSet<PathBuf> = BTreeSet::new();
        for active in active_plugins {
            let matched = scanned_archives
                .iter()
                .find(|a| active.checksum.is_some() && a.checksum == active.checksum)
                .or_else(|| {
                    scanned_archives.iter().find(|a| {
                        header_matches_active(&a.file_name, &a.header_name, a.checksum, active)
                    })
                });
            if let Some(found) = matched {
                let key = std::fs::canonicalize(&found.path).unwrap_or_else(|_| found.path.clone());
                if loaded_archives.insert(key)
                    && let Some(archive) = open_archive_for_embedded_preset(&found.path)
                {
                    let label = found.path.display().to_string();
                    load_embedded_presets_from_archive(
                        active_game,
                        &archive,
                        &label,
                        &effective_active,
                        &mut presets,
                    );
                }
            }
        }
    }

    for dir in &sidecar_dirs {
        let files: Vec<(String, PathBuf)> = list_preset_dir_files(dir)
            .into_iter()
            .filter(|(lower, _)| {
                lower.ends_with(".lighting.toml") || lower.ends_with(".preset.toml")
            })
            .collect();
        if !files.is_empty() {
            for active in active_plugins {
                let stems = candidate_stems_for_active(active, &scanned_headers);
                for ext in [".lighting.toml", ".preset.toml"] {
                    for stem in &stems {
                        let cand = format!("{stem}{ext}");
                        for (lower, path) in &files {
                            if *lower == cand && mark_loaded_path(&mut loaded_paths, path) {
                                load_preset_path(
                                    active_game,
                                    path,
                                    &effective_active,
                                    false,
                                    &mut presets,
                                );
                            }
                        }
                    }
                }
            }
        }

        scan_preset_subdir(
            active_game,
            &resolve_ci_subdir(dir, "lighting"),
            &effective_active,
            false,
            &mut loaded_paths,
            &mut presets,
        );
        scan_preset_subdir(
            active_game,
            &resolve_ci_subdir(dir, "presets"),
            &effective_active,
            false,
            &mut loaded_paths,
            &mut presets,
        );
    }

    if let Some(dir) = config_dir {
        scan_preset_subdir(
            active_game,
            &resolve_ci_subdir(dir, "lighting"),
            &effective_active,
            false,
            &mut loaded_paths,
            &mut presets,
        );
        scan_preset_subdir(
            active_game,
            &resolve_ci_subdir(dir, "presets"),
            &effective_active,
            false,
            &mut loaded_paths,
            &mut presets,
        );
    }

    presets
}

fn push_stem_variants(out: &mut Vec<String>, raw: &str) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    let lower = trimmed.to_ascii_lowercase();
    if !out.contains(&lower) {
        out.push(lower);
    }
    if let Some(stem) = non_numeric_stem(trimmed) {
        let stem_lower = stem.to_ascii_lowercase();
        if !out.contains(&stem_lower) {
            out.push(stem_lower);
        }
    }
}

fn header_matches_active(
    file_name: &str,
    header_name: &str,
    checksum: Option<u32>,
    active: &ActivePlugin,
) -> bool {
    (checksum.is_some() && checksum == active.checksum)
        || plugin_name_matches(file_name, &active.name)
        || (!header_name.is_empty() && plugin_name_matches(header_name, &active.name))
}

fn candidate_stems_for_active(
    active: &ActivePlugin,
    scanned_headers: &[(String, String, Option<u32>)],
) -> Vec<String> {
    let mut stems = Vec::new();
    push_stem_variants(&mut stems, &active.name);
    for (file_name, header_name, checksum) in scanned_headers {
        if header_matches_active(file_name, header_name, *checksum, active) {
            push_stem_variants(&mut stems, file_name);
            push_stem_variants(&mut stems, header_name);
        }
    }
    stems
}

fn expand_active_plugins(
    active_plugins: &[ActivePlugin],
    scanned_headers: &[(String, String, Option<u32>)],
) -> Vec<ActivePlugin> {
    if active_plugins.is_empty() {
        return Vec::new();
    }
    let mut out = active_plugins.to_vec();
    for active in active_plugins {
        for (file_name, header_name, checksum) in scanned_headers {
            if header_matches_active(file_name, header_name, *checksum, active) {
                let resolved_ck = active.checksum.or(*checksum);
                for alias in [
                    file_name.as_str(),
                    header_name.as_str(),
                    active.name.as_str(),
                ] {
                    let trimmed = alias.trim();
                    if !trimmed.is_empty() {
                        let candidate = ActivePlugin::new(trimmed.to_owned(), resolved_ck);
                        if !out.contains(&candidate) {
                            out.push(candidate);
                        }
                    }
                }
            }
        }
    }
    out
}

fn mark_loaded_path(loaded_paths: &mut BTreeSet<PathBuf>, path: &Path) -> bool {
    let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    loaded_paths.insert(key)
}

fn scan_preset_subdir(
    active_game: Game,
    dir: &Path,
    active_plugins: &[ActivePlugin],
    require_scope: bool,
    loaded_paths: &mut BTreeSet<PathBuf>,
    presets: &mut PluginPresets,
) {
    let files: Vec<(String, PathBuf)> = list_preset_dir_files(dir)
        .into_iter()
        .filter(|(lower, _)| lower.ends_with(".toml"))
        .collect();
    for (_, path) in files {
        if mark_loaded_path(loaded_paths, &path) {
            load_preset_path(active_game, &path, active_plugins, require_scope, presets);
        }
    }
}

fn load_preset_path(
    active_game: Game,
    path: &Path,
    active_plugins: &[ActivePlugin],
    require_scope: bool,
    presets: &mut PluginPresets,
) {
    let source = path.display().to_string();
    let text = match read_preset_sidecar_text(path) {
        Ok(t) => t,
        Err(PresetReadError::Oversized(len)) => {
            presets.diagnostics.common.push(Diagnostic {
                source,
                line: None,
                message: format!(
                    "preset file exceeds maximum size of {MAX_PRESET_FILE_BYTES} bytes ({len} bytes); ignored"
                ),
            });
            return;
        }
        Err(PresetReadError::Io(e)) => {
            presets.diagnostics.common.push(Diagnostic {
                source,
                line: None,
                message: format!("cannot read preset sidecar: {e}"),
            });
            return;
        }
    };
    let (mut parsed, file_diags) =
        parse_preset_file_with_origin(&text, &source, PresetOrigin::Filesystem(path.parent()));
    if require_scope && !parsed.has_any_scope_entry() {
        presets.diagnostics.common.push(Diagnostic {
            source,
            line: None,
            message: "synced preset must declare at least one `plugin`, `plugins`, or `checksums` entry; ignored".to_owned(),
        });
        return;
    }
    if !parsed.matches_game(active_game) || !parsed.matches_active(active_plugins) {
        return;
    }
    presets.diagnostics.extend(file_diags);
    if parsed.default_game != active_game {
        parsed.lighting.default = LightingLayer::default();
        parsed.fog.default = FogLayer::default();
        parsed.water.default = WaterTablePatch::default();
    }
    presets.push_file(parsed);
}

#[cfg(test)]
pub(crate) fn validate_preset_text(text: &str, source: &str, strict: bool) -> PresetCheckResult {
    mandrake_conf::preset_sidecar::validate_preset_text(
        text,
        source,
        PresetValidationMode::from_strict(strict),
    )
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn validate_preset_file(path: &Path, strict: bool) -> PresetCheckResult {
    let mode = PresetValidationMode::from_strict(strict);
    #[cfg(not(target_arch = "wasm32"))]
    {
        mandrake_conf::preset_sidecar::validate_preset_file(path, mode)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let source = path.display().to_string();
        match read_preset_sidecar_text(path) {
            Ok(text) => mandrake_conf::preset_sidecar::validate_preset_text(&text, &source, mode),
            Err(PresetReadError::Oversized(len)) => PresetCheckResult {
                diagnostics: vec![PresetDiagnostic {
                    severity: PresetSeverity::Error,
                    source,
                    line: None,
                    message: format!(
                        "preset file exceeds maximum size of {MAX_PRESET_FILE_BYTES} bytes ({len} bytes)"
                    ),
                }],
            },
            Err(PresetReadError::Io(e)) => PresetCheckResult {
                diagnostics: vec![PresetDiagnostic {
                    severity: PresetSeverity::Error,
                    source,
                    line: None,
                    message: format!("cannot read preset file: {e}"),
                }],
            },
        }
    }
}

pub(crate) fn check_preset_paths(paths: &[PathBuf], strict: bool) -> PresetCheckReport {
    #[cfg(not(target_arch = "wasm32"))]
    {
        mandrake_conf::preset_sidecar::check_preset_paths(
            paths,
            PresetValidationMode::from_strict(strict),
        )
    }
    #[cfg(target_arch = "wasm32")]
    {
        let mut report = PresetCheckReport {
            files_checked: paths.len(),
            diagnostics: Vec::new(),
        };
        for path in paths {
            let result = validate_preset_file(path, strict);
            report.diagnostics.extend(result.diagnostics);
        }
        report
    }
}

pub(crate) fn write_check_preset_report(
    report: &PresetCheckReport,
    strict: bool,
    out: &mut dyn std::io::Write,
    err: &mut dyn std::io::Write,
) -> i32 {
    report.write_report(PresetValidationMode::from_strict(strict), out, err)
}

pub(crate) fn run_check_preset_cli(paths: &[PathBuf], strict: bool) -> i32 {
    let report = check_preset_paths(paths, strict);
    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
    write_check_preset_report(&report, strict, &mut stdout, &mut stderr)
}
