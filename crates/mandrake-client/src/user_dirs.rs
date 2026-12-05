use std::path::PathBuf;

#[cfg(not(target_arch = "wasm32"))]
pub use mandrake_common::user_dirs::LEGACY_APP_DIR;
#[cfg(test)]
pub use mandrake_common::user_dirs::config_dir_from;
pub use mandrake_common::user_dirs::{
    APP_DIR, WEB_CONFIG_BASE, cache_base, pictures_home, pictures_home_from,
};

pub const TEST_CONFIG_BASE: &str = "mandrake-client-test-config";

pub fn config_base() -> Option<PathBuf> {
    if cfg!(target_arch = "wasm32") {
        return Some(PathBuf::from(WEB_CONFIG_BASE));
    }
    if cfg!(test) {
        return Some(
            std::env::temp_dir().join(format!("{TEST_CONFIG_BASE}-{}", std::process::id())),
        );
    }
    mandrake_common::user_dirs::os_config_base()
}

pub fn config_file(name: &str) -> Option<PathBuf> {
    Some(config_dir()?.join(name))
}

#[cfg(not(target_arch = "wasm32"))]
fn ensure_legacy_config_migrated(base: &std::path::Path) {
    if let Some(report) = mandrake_common::user_dirs::migrate_legacy_config_once(base) {
        if report.files_copied > 0 {
            tracing::info!(
                "Migrated {} file(s) from legacy '{}' folder to '{}'",
                report.files_copied,
                LEGACY_APP_DIR,
                APP_DIR,
            );
        }
        if report.errors > 0 {
            tracing::warn!(
                "Legacy config migration had {} error(s); remaining files will be retried on next launch",
                report.errors,
            );
        }
    }
}

pub fn config_dir() -> Option<PathBuf> {
    let base = config_base()?;
    #[cfg(not(target_arch = "wasm32"))]
    if !cfg!(test) {
        ensure_legacy_config_migrated(&base);
    }
    Some(base.join(APP_DIR))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn a_tests_config_folder_is_its_own() {
        let dir = config_dir().unwrap();
        assert!(dir.starts_with(std::env::temp_dir()), "{}", dir.display());
        assert!(
            dir.parent()
                .and_then(|b| b.file_name())
                .is_some_and(|n| n.to_string_lossy().starts_with(TEST_CONFIG_BASE)),
            "{}",
            dir.display()
        );
        let real = config_dir_from(|name| std::env::var_os(name), cfg!(windows));
        assert_ne!(Some(dir), real);
    }

    #[test]
    fn legacy_config_dir_migrates_into_current_config_dir() {
        let base = std::env::temp_dir().join(format!(
            "mandrake-client-legacy-upgrade-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let legacy = base.join(LEGACY_APP_DIR);
        std::fs::create_dir_all(legacy.join("m3-saves")).unwrap();
        std::fs::create_dir_all(legacy.join("m3-recordings")).unwrap();
        std::fs::create_dir_all(legacy.join("tfl").join("SAVE")).unwrap();
        std::fs::create_dir_all(legacy.join("tfl").join("RECO")).unwrap();
        std::fs::write(legacy.join("m3-saves").join("Save A"), b"m3save").unwrap();
        std::fs::write(legacy.join("m3-recordings").join("Film A"), b"m3film").unwrap();
        std::fs::write(legacy.join("m3-progress.txt"), b"version 1\n").unwrap();
        std::fs::write(legacy.join("tfl").join("SAVE").join("Tfl A"), b"tflsave").unwrap();
        std::fs::write(legacy.join("tfl").join("RECO").join("Tfl Film"), b"tflfilm").unwrap();
        std::fs::write(legacy.join("tfl-progress.txt"), b"version 1\n").unwrap();
        std::fs::write(legacy.join("progress.txt"), b"version 1\n").unwrap();

        let report = mandrake_common::legacy_config::migrate_legacy_config_in(&base);
        assert_eq!(report.errors, 0);
        assert_eq!(report.files_copied, 7);

        let base_str = base.to_string_lossy().into_owned();
        let dir = config_dir_from(env(&[("APPDATA", &base_str)]), true).unwrap();
        assert_eq!(dir, base.join(APP_DIR));
        assert!(dir.join("m3-saves").join("Save A").is_file());
        assert!(dir.join("m3-recordings").join("Film A").is_file());
        assert!(dir.join("m3-progress.txt").is_file());
        assert!(dir.join("tfl").join("SAVE").join("Tfl A").is_file());
        assert!(dir.join("tfl").join("RECO").join("Tfl Film").is_file());
        assert!(dir.join("tfl-progress.txt").is_file());
        assert!(dir.join("progress.txt").is_file());

        let _ = std::fs::remove_dir_all(&base);
    }
}
