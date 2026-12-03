use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub use mandrake_common::legacy_config::{APP_DIR, LEGACY_APP_DIR};
pub const DEFAULT_CONF_NAME: &str = "mandrake.toml";
pub const LAUNCHER_STATE_NAME: &str = "launcher.toml";

pub fn config_base_from(env: impl Fn(&str) -> Option<OsString>, windows: bool) -> Option<PathBuf> {
    env("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env("HOME")
                .filter(|h| !(windows && h.is_empty()))
                .map(|h| PathBuf::from(h).join(".config"))
        })
        .or_else(|| {
            windows
                .then(|| env("APPDATA"))
                .flatten()
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
}

pub fn home_dir_from(env: impl Fn(&str) -> Option<OsString>, windows: bool) -> Option<PathBuf> {
    let set = |name: &str| env(name).filter(|v| !v.is_empty());
    set("HOME")
        .or_else(|| windows.then(|| set("USERPROFILE")).flatten())
        .map(PathBuf::from)
}

pub fn home_dir() -> Option<PathBuf> {
    home_dir_from(|name| std::env::var_os(name), cfg!(windows))
}

fn ensure_legacy_config_migrated(base: &Path) {
    static MIGRATED: std::sync::Once = std::sync::Once::new();
    MIGRATED.call_once(|| {
        let _ = mandrake_common::legacy_config::migrate_legacy_config_in(base);
    });
}

pub fn os_config_dir() -> Option<PathBuf> {
    if cfg!(test) {
        return Some(
            std::env::temp_dir()
                .join(format!(
                    "mandrake-launcher-test-config-{}",
                    std::process::id()
                ))
                .join(APP_DIR),
        );
    }
    let base = config_base_from(|name| std::env::var_os(name), cfg!(windows))?;
    ensure_legacy_config_migrated(&base);
    Some(base.join(APP_DIR))
}

fn dir_is_writable(dir: &Path) -> bool {
    let check_file = dir.join(format!(
        ".mandrake-launcher-write-check-{}",
        std::process::id()
    ));
    if std::fs::write(&check_file, b"").is_ok() {
        let _ = std::fs::remove_file(&check_file);
        true
    } else {
        false
    }
}

pub fn resolve_config_dir() -> Option<PathBuf> {
    let os_dir = os_config_dir();
    if !cfg!(test)
        && let Some(dir) = mandrake_common::data_dirs::portable_exe_dir()
    {
        let portable = dir.join(DEFAULT_CONF_NAME);
        if portable.is_file() || dir_is_writable(&dir) {
            return Some(dir);
        }
    }
    os_dir
}

pub fn expand_game_folder(value: &str, base_dir: Option<&Path>, home: Option<&Path>) -> PathBuf {
    if let (Some(rest), Some(home)) = (value.strip_prefix("~/"), home) {
        return home.join(rest);
    }
    let path = PathBuf::from(value);
    match base_dir {
        Some(dir) if path.is_relative() => dir.join(path),
        _ => path,
    }
}
