use std::path::{Path, PathBuf};

pub use mandrake_common::user_dirs::{
    APP_DIR, DEFAULT_CONF_NAME, LEGACY_APP_DIR, config_base_from, home_dir, home_dir_from,
};

pub const LAUNCHER_STATE_NAME: &str = "launcher.toml";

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
    let base = mandrake_common::user_dirs::os_config_base()?;
    mandrake_common::user_dirs::migrate_legacy_config_once(&base);
    Some(base.join(APP_DIR))
}

pub fn resolve_config_dir() -> Option<PathBuf> {
    mandrake_common::user_dirs::resolve_portable_or_os_config_dir(os_config_dir(), !cfg!(test))
}

pub fn expand_game_folder(value: &str, base_dir: Option<&Path>, home: Option<&Path>) -> PathBuf {
    mandrake_common::user_dirs::expand_path_value(value, base_dir, home)
}
