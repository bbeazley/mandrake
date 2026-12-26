use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::bail;
use mandrake_net::game_kind::GameKind;

static TEMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(1);

pub fn is_complete_myth2_data_dir(dir: &Path) -> bool {
    let tags = dir.join("tags");
    let has_foundation = mandrake_tag::tag_files::FOUNDATION_FILES
        .iter()
        .chain(mandrake_tag::tag_files::INTERNATIONAL_FILES.iter())
        .any(|name| tags.join(name).is_file());
    has_foundation && mandrake_tag::tag_files::engine_tag_files(dir, &[]).complete()
}

pub fn is_valid_game_dir(kind: GameKind, dir: &Path) -> bool {
    match kind {
        GameKind::Myth2 => is_complete_myth2_data_dir(dir),
        GameKind::Tfl => mandrake_tag::tag_files::open_tfl_tags(dir).is_ok(),
        GameKind::Myth3 => mandrake_tag::m3::open_m3_tags(dir).is_ok(),
    }
}

pub fn discover_data_dir(kind: GameKind) -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok();
    let exe_dir = mandrake_common::data_dirs::portable_exe_dir();
    let os_config_base = mandrake_common::user_dirs::os_config_base();
    let home_dir = mandrake_common::user_dirs::home_dir();

    let env_name = match kind {
        GameKind::Myth2 => "MYTH2_DATA_DIR",
        GameKind::Tfl => "TFL_DATA_DIR",
        GameKind::Myth3 => "MYTH3_DATA_DIR",
    };

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(env_dir) = std::env::var_os(env_name).filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(env_dir));
    }

    let conf_name = mandrake_common::user_dirs::DEFAULT_CONF_NAME;
    let mut conf_paths: Vec<PathBuf> = Vec::new();
    if let Some(dir) = cwd.as_deref() {
        conf_paths.push(dir.join(conf_name));
    }
    if let Some(dir) = exe_dir.as_deref() {
        conf_paths.push(dir.join(conf_name));
    }
    if let Some(os_base) = os_config_base.as_deref() {
        conf_paths.push(
            os_base
                .join(mandrake_common::user_dirs::APP_DIR)
                .join(conf_name),
        );
    }
    for conf_path in conf_paths {
        if let Ok(text) = std::fs::read_to_string(&conf_path) {
            let paths = mandrake_conf::toml_patch::read_game_paths(
                &text,
                conf_path.parent(),
                home_dir.as_deref(),
            );
            let configured = match kind {
                GameKind::Myth2 => paths.myth2_data,
                GameKind::Tfl => paths.tfl_data,
                GameKind::Myth3 => paths.myth3_data,
            };
            if let Some(dir) = configured {
                candidates.push(dir);
            }
        }
    }

    if let Some(dir) = exe_dir.as_deref() {
        candidates.push(dir.to_path_buf());
    }
    if let Some(dir) = cwd.as_deref() {
        candidates.push(dir.to_path_buf());
    }
    if let Some(dir) = exe_dir.as_deref() {
        candidates.push(dir.join("data"));
    }
    if let Some(dir) = cwd.as_deref() {
        candidates.push(dir.join("data"));
    }

    candidates
        .into_iter()
        .find(|dir| is_valid_game_dir(kind, dir))
}

pub fn resolve_game_dir(kind: GameKind, explicit: Option<PathBuf>) -> anyhow::Result<PathBuf> {
    if let Some(dir) = explicit {
        return Ok(dir);
    }
    if let Some(dir) = discover_data_dir(kind) {
        return Ok(dir);
    }
    let env_var = match kind {
        GameKind::Myth2 => "MYTH2_DATA_DIR",
        GameKind::Tfl => "TFL_DATA_DIR",
        GameKind::Myth3 => "MYTH3_DATA_DIR",
    };
    bail!(
        "could not locate {} game data directory; pass --data-dir <PATH> or set {env_var}",
        kind.name()
    )
}

#[cfg(unix)]
fn link_entry(src: &Path, dst: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(src, dst)
}

#[cfg(not(unix))]
fn link_entry(_src: &Path, _dst: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "separate --plugins-dir is only supported on Unix",
    ))
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

pub struct PreparedGameDir {
    path: PathBuf,
    temp_root: Option<PathBuf>,
}

impl PreparedGameDir {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for PreparedGameDir {
    fn drop(&mut self) {
        if let Some(root) = &self.temp_root {
            let _ = std::fs::remove_dir_all(root);
        }
    }
}

pub fn prepare_game_dir(
    kind: GameKind,
    data_dir: Option<&Path>,
    plugins_dir: Option<&Path>,
    validate_assets: bool,
) -> Result<PreparedGameDir, String> {
    let resolved = match data_dir {
        Some(dir) => dir.to_path_buf(),
        None => match discover_data_dir(kind) {
            Some(dir) => dir,
            None if !validate_assets => std::env::temp_dir(),
            None => {
                return Err(format!(
                    "could not auto-discover a {} data directory; pass --data-dir <PATH>",
                    kind.name()
                ));
            }
        },
    };
    if validate_assets && !resolved.is_dir() {
        return Err(format!(
            "data directory does not exist: {}",
            resolved.display()
        ));
    }

    let Some(plugins) = plugins_dir.filter(|_| matches!(kind, GameKind::Myth2 | GameKind::Myth3))
    else {
        return Ok(PreparedGameDir {
            path: resolved,
            temp_root: None,
        });
    };
    if same_path(plugins, &resolved.join("plugins")) {
        return Ok(PreparedGameDir {
            path: resolved,
            temp_root: None,
        });
    }

    let id = TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp_root = std::env::temp_dir().join(format!("mandrake-bot-{}-{id}", std::process::id()));
    let game_dir = temp_root.join("game");
    std::fs::create_dir_all(&game_dir)
        .map_err(|e| format!("create temp game dir {}: {e}", game_dir.display()))?;
    let abs = |p: &Path| {
        std::fs::canonicalize(p).map_err(|e| format!("canonicalize {}: {e}", p.display()))
    };
    for entry in std::fs::read_dir(&resolved)
        .map_err(|e| format!("read data_dir {}: {e}", resolved.display()))?
    {
        let entry = entry.map_err(|e| format!("read_dir entry: {e}"))?;
        if entry.file_name() != "plugins" {
            link_entry(&abs(&entry.path())?, &game_dir.join(entry.file_name()))
                .map_err(|e| format!("link {}: {e}", entry.path().display()))?;
        }
    }
    link_entry(&abs(plugins)?, &game_dir.join("plugins"))
        .map_err(|e| format!("link plugins_dir {}: {e}", plugins.display()))?;

    Ok(PreparedGameDir {
        path: game_dir,
        temp_root: Some(temp_root),
    })
}
