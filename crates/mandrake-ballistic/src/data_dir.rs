use std::path::{Path, PathBuf};

use mandrake_common::user_dirs::{
    APP_DIR, DEFAULT_CONF_NAME, expand_path_value, home_dir, migrate_legacy_config_once,
    os_config_base,
};
use mandrake_tag::m3::{
    M3_PATCH_ARCHIVE, is_m3_data_dir, m3_ballistic_plugin, m3_installed_plugins,
};
use mandrake_tag::tfl::Game;
use mandrake_tag::tfl::game::FolderValidation;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DataDirValidation {
    Valid {
        ballistic_plugin: Option<PathBuf>,
        has_patch: bool,
        plugin_count: usize,
        has_local: bool,
    },
    Unconfigured,
    Invalid {
        reason: String,
    },
}

impl DataDirValidation {
    pub fn is_valid(&self) -> bool {
        matches!(self, Self::Valid { .. })
    }

    pub fn ballistic_plugin(&self) -> Option<&Path> {
        match self {
            Self::Valid {
                ballistic_plugin, ..
            } => ballistic_plugin.as_deref(),
            _ => None,
        }
    }
}

pub fn normalize_myth3_dir(picked: &Path) -> PathBuf {
    Game::Myth3.normalize_game_dir(picked)
}

pub fn validate_myth3_dir(dir: Option<&Path>) -> DataDirValidation {
    match Game::Myth3.validate_game_dir(dir) {
        FolderValidation::Unconfigured => DataDirValidation::Unconfigured,
        FolderValidation::Invalid { hint } => DataDirValidation::Invalid { reason: hint },
        FolderValidation::Valid { .. } => {
            let Some(dir) = dir else {
                return DataDirValidation::Unconfigured;
            };
            let ballistic_plugin = m3_ballistic_plugin(dir).map(|info| info.path);
            let has_patch = has_patch_file(dir);
            let plugin_count = m3_installed_plugins(dir).len();
            let has_local = dir.join("local").is_dir() || dir.join("Local").is_dir();

            DataDirValidation::Valid {
                ballistic_plugin,
                has_patch,
                plugin_count,
                has_local,
            }
        }
    }
}

fn has_patch_file(dir: &Path) -> bool {
    let plugins = dir.join("plugins");
    if plugins.join(M3_PATCH_ARCHIVE).is_file() {
        return true;
    }
    std::fs::read_dir(&plugins)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .any(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|name| name.eq_ignore_ascii_case(M3_PATCH_ARCHIVE))
        })
}

pub fn read_myth3_dir_from_toml(toml_path: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(toml_path).ok()?;
    let doc = text.parse::<toml_edit::DocumentMut>().ok()?;
    let raw = doc.get("game")?.get("myth3_data")?.as_str()?.trim();
    if raw.is_empty() {
        return None;
    }
    Some(expand_path_value(
        raw,
        toml_path.parent(),
        home_dir().as_deref(),
    ))
}

fn candidate_toml_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(dir) = mandrake_common::data_dirs::portable_exe_dir() {
        paths.push(dir.join(DEFAULT_CONF_NAME));
    }
    if let Some(base) = os_config_base() {
        if !cfg!(test) {
            migrate_legacy_config_once(&base);
        }
        paths.push(base.join(APP_DIR).join(DEFAULT_CONF_NAME));
    }
    paths.push(PathBuf::from(DEFAULT_CONF_NAME));
    paths
}

pub fn discover_myth3_dir() -> Option<PathBuf> {
    let primary = mandrake_common::data_dirs::myth3_dir();
    if is_m3_data_dir(&primary) {
        return Some(primary);
    }

    for conf in candidate_toml_paths() {
        if let Some(configured) = read_myth3_dir_from_toml(&conf)
            && is_m3_data_dir(&configured)
        {
            return Some(configured);
        }
    }

    if let Some(home) = home_dir() {
        for rel in [
            "Myth III - The Wolf Age",
            "Games/Myth III - The Wolf Age",
            "Games/Myth3",
        ] {
            let candidate = home.join(rel);
            if is_m3_data_dir(&candidate) {
                return Some(candidate);
            }
        }
    }

    None
}
