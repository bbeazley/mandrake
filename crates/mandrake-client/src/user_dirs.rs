use std::ffi::OsString;
use std::path::PathBuf;

pub use mandrake_common::legacy_config::APP_DIR;
#[cfg(not(target_arch = "wasm32"))]
pub use mandrake_common::legacy_config::LEGACY_APP_DIR;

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

pub fn pictures_home_from(
    env: impl Fn(&str) -> Option<OsString>,
    windows: bool,
) -> Option<OsString> {
    let set = |name: &str| env(name).filter(|v| !v.is_empty());
    set("HOME").or_else(|| windows.then(|| set("USERPROFILE")).flatten())
}

pub fn cache_base_from(env: impl Fn(&str) -> Option<OsString>, windows: bool) -> Option<PathBuf> {
    let set = |name: &str| env(name).filter(|v| !v.is_empty());
    set("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| set("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .or_else(|| {
            windows
                .then(|| {
                    set("LOCALAPPDATA").map(PathBuf::from).or_else(|| {
                        set("USERPROFILE").map(|u| PathBuf::from(u).join("AppData").join("Local"))
                    })
                })
                .flatten()
        })
}

pub fn cache_base() -> Option<PathBuf> {
    if cfg!(target_arch = "wasm32") {
        return None;
    }
    cache_base_from(real_env, cfg!(windows))
}

fn real_env(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

pub fn config_base() -> Option<PathBuf> {
    if cfg!(target_arch = "wasm32") {
        return Some(PathBuf::from(WEB_CONFIG_BASE));
    }
    if cfg!(test) {
        return Some(
            std::env::temp_dir().join(format!("{TEST_CONFIG_BASE}-{}", std::process::id())),
        );
    }
    config_base_from(real_env, cfg!(windows))
}

pub const TEST_CONFIG_BASE: &str = "mandrake-client-test-config";

#[cfg(test)]
pub fn config_dir_from(env: impl Fn(&str) -> Option<OsString>, windows: bool) -> Option<PathBuf> {
    Some(config_base_from(env, windows)?.join(APP_DIR))
}

pub const WEB_CONFIG_BASE: &str = "/config";

pub fn config_file(name: &str) -> Option<PathBuf> {
    Some(config_dir()?.join(name))
}

#[cfg(not(target_arch = "wasm32"))]
fn ensure_legacy_config_migrated(base: &std::path::Path) {
    static MIGRATED: std::sync::Once = std::sync::Once::new();
    MIGRATED.call_once(|| {
        let report = mandrake_common::legacy_config::migrate_legacy_config_in(base);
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
    });
}

pub fn config_dir() -> Option<PathBuf> {
    let base = config_base()?;
    #[cfg(not(target_arch = "wasm32"))]
    if !cfg!(test) {
        ensure_legacy_config_migrated(&base);
    }
    Some(base.join(APP_DIR))
}

pub fn pictures_home() -> Option<String> {
    pictures_home_from(real_env, cfg!(windows)).and_then(|h| h.into_string().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| OsString::from(v))
        }
    }

    fn base(vars: &[(&str, &str)], windows: bool) -> Option<PathBuf> {
        config_base_from(env(vars), windows)
    }

    #[test]
    fn config_base_order_per_os() {
        let all = [
            ("XDG_CONFIG_HOME", "/x"),
            ("HOME", "/h"),
            ("APPDATA", r"C:\Users\b\AppData\Roaming"),
        ];
        for windows in [false, true] {
            assert_eq!(base(&all, windows), Some(PathBuf::from("/x")));
            let no_xdg = [("XDG_CONFIG_HOME", ""), all[1], all[2]];
            assert_eq!(base(&no_xdg, windows), Some(PathBuf::from("/h/.config")));
            assert_eq!(base(&[], windows), None);
        }
        let appdata_only = [all[2]];
        assert_eq!(base(&appdata_only, false), None);
        assert_eq!(
            base(&appdata_only, true),
            Some(PathBuf::from(r"C:\Users\b\AppData\Roaming"))
        );
        assert_eq!(base(&[("APPDATA", "")], true), None);
        let empty_home = [("HOME", ""), all[2]];
        assert_eq!(base(&empty_home, false), Some(PathBuf::from(".config")));
        assert_eq!(
            base(&empty_home, true),
            Some(PathBuf::from(r"C:\Users\b\AppData\Roaming"))
        );
        assert_eq!(APP_DIR, "mandrake");
        assert_eq!(
            config_dir_from(env(&[("XDG_CONFIG_HOME", "/x")]), false),
            Some(PathBuf::from("/x/mandrake"))
        );
        assert_eq!(
            config_dir_from(env(&[("HOME", "/h")]), false),
            Some(PathBuf::from("/h/.config/mandrake"))
        );
        assert_eq!(
            config_dir_from(env(&appdata_only), true),
            Some(PathBuf::from(r"C:\Users\b\AppData\Roaming").join("mandrake"))
        );
    }

    #[test]
    fn cache_base_order_per_os() {
        let cache = |vars: &[(&str, &str)], windows: bool| cache_base_from(env(vars), windows);
        assert_eq!(
            cache(&[("XDG_CACHE_HOME", "/c"), ("HOME", "/h")], false),
            Some(PathBuf::from("/c"))
        );
        assert_eq!(
            cache(&[("XDG_CACHE_HOME", ""), ("HOME", "/h")], false),
            Some(PathBuf::from("/h/.cache"))
        );
        assert_eq!(cache(&[("XDG_CACHE_HOME", "")], false), None);
        assert_eq!(
            cache(&[("LOCALAPPDATA", r"C:\Users\b\AppData\Local")], false),
            None
        );
        assert_eq!(
            cache(&[("LOCALAPPDATA", r"C:\Users\b\AppData\Local")], true),
            Some(PathBuf::from(r"C:\Users\b\AppData\Local"))
        );
        assert_eq!(
            cache(&[("USERPROFILE", r"C:\Users\b")], true),
            Some(PathBuf::from(r"C:\Users\b").join("AppData").join("Local"))
        );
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
        let real = config_dir_from(real_env, cfg!(windows));
        assert_ne!(Some(dir), real);
    }

    #[test]
    fn pictures_home_order_per_os() {
        let home = |vars: &[(&str, &str)], windows| pictures_home_from(env(vars), windows);
        let both = [("HOME", "/h"), ("USERPROFILE", r"C:\Users\b")];
        assert_eq!(home(&both, false), Some("/h".into()));
        assert_eq!(home(&both, true), Some("/h".into()));
        let profile = [("HOME", ""), both[1]];
        assert_eq!(home(&profile, false), None);
        assert_eq!(home(&profile, true), Some(r"C:\Users\b".into()));
        assert_eq!(home(&[], true), None);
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
