use mandrake_tag::tfl::Game;
#[cfg(not(target_arch = "wasm32"))]
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[cfg(not(target_arch = "wasm32"))]
use super::{plugin_sidecar_dirs, resolve_ci_subdir};

#[cfg(not(target_arch = "wasm32"))]
type PresetSnapshot = BTreeMap<PathBuf, (std::time::SystemTime, u64)>;

#[cfg(not(target_arch = "wasm32"))]
fn collect_watched_dir(dir: &Path, root_sidecar_only: bool, out: &mut PresetSnapshot) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let lower = name.to_ascii_lowercase();
        let matches = if root_sidecar_only {
            lower.ends_with(".preset.toml") || lower.ends_with(".lighting.toml")
        } else {
            lower.ends_with(".toml")
        };
        if !matches {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let key = std::fs::canonicalize(&path).unwrap_or(path);
        out.insert(key, (modified, meta.len()));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn snapshot_preset_files(
    active_game: Game,
    plugins_dir: Option<&Path>,
    config_dir: Option<&Path>,
) -> PresetSnapshot {
    let mut out = PresetSnapshot::new();
    if let Some(dir) = config_dir {
        let presets_dir = resolve_ci_subdir(dir, "presets");
        collect_watched_dir(&resolve_ci_subdir(&presets_dir, "synced"), false, &mut out);
        collect_watched_dir(&resolve_ci_subdir(dir, "lighting"), false, &mut out);
        collect_watched_dir(&presets_dir, false, &mut out);
    }
    for dir in plugin_sidecar_dirs(active_game, plugins_dir) {
        collect_watched_dir(&dir, true, &mut out);
        collect_watched_dir(&resolve_ci_subdir(&dir, "lighting"), false, &mut out);
        collect_watched_dir(&resolve_ci_subdir(&dir, "presets"), false, &mut out);
    }
    out
}

#[derive(Debug)]
pub(crate) struct PresetWatch {
    #[cfg(not(target_arch = "wasm32"))]
    active_game: Game,
    #[cfg(not(target_arch = "wasm32"))]
    plugins_dir: Option<PathBuf>,
    #[cfg(not(target_arch = "wasm32"))]
    config_dir: Option<PathBuf>,
    #[cfg(not(target_arch = "wasm32"))]
    seen: PresetSnapshot,
    #[cfg(not(target_arch = "wasm32"))]
    pending: Option<PresetSnapshot>,
    #[cfg(not(target_arch = "wasm32"))]
    next: std::time::Instant,
}

impl PresetWatch {
    pub(crate) fn new(
        active_game: Game,
        plugins_dir: Option<&Path>,
        config_dir: Option<&Path>,
    ) -> Self {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (active_game, plugins_dir, config_dir);
            Self {}
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let seen = snapshot_preset_files(active_game, plugins_dir, config_dir);
            Self {
                active_game,
                plugins_dir: plugins_dir.map(Path::to_path_buf),
                config_dir: config_dir.map(Path::to_path_buf),
                seen,
                pending: None,
                next: std::time::Instant::now() + crate::config_watch::INTERVAL,
            }
        }
    }

    pub(crate) fn poll(&mut self) -> Option<PathBuf> {
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.poll_at(std::time::Instant::now())
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn poll_at(&mut self, now: std::time::Instant) -> Option<PathBuf> {
        if now < self.next {
            return None;
        }
        self.next = now + crate::config_watch::INTERVAL;
        let current = snapshot_preset_files(
            self.active_game,
            self.plugins_dir.as_deref(),
            self.config_dir.as_deref(),
        );
        if current == self.seen {
            self.pending = None;
            return None;
        }
        if self.pending.as_ref() != Some(&current) {
            self.pending = Some(current);
            return None;
        }
        let changed = current
            .iter()
            .find(|(path, stamp)| self.seen.get(*path) != Some(*stamp))
            .map(|(path, _)| path.clone())
            .or_else(|| {
                self.seen
                    .keys()
                    .find(|path| !current.contains_key(*path))
                    .cloned()
            });
        self.pending = None;
        self.seen = current;
        changed
    }
}
