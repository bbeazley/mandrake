use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

pub const APP_DIR: &str = "mandrake";
pub const LEGACY_APP_DIR: &str = "myth2-sourceport";
pub const MIGRATION_MARKER: &str = ".migrated-from-myth2-sourceport";

const MAX_DEPTH: usize = 16;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MigrationReport {
    pub files_copied: usize,
    pub files_skipped: usize,
    pub errors: usize,
    pub already_migrated: bool,
}

pub fn migrate_legacy_config_in(config_base: &Path) -> MigrationReport {
    migrate_legacy_dir(
        &config_base.join(LEGACY_APP_DIR),
        &config_base.join(APP_DIR),
    )
}

pub fn migrate_legacy_dir(legacy: &Path, current: &Path) -> MigrationReport {
    let mut report = MigrationReport::default();
    if !legacy.is_dir() {
        return report;
    }
    if current.is_dir()
        && let (Ok(legacy_canon), Ok(current_canon)) =
            (fs::canonicalize(legacy), fs::canonicalize(current))
        && legacy_canon == current_canon
    {
        report.already_migrated = true;
        return report;
    }
    let marker = current.join(MIGRATION_MARKER);
    if marker.is_file() {
        report.already_migrated = true;
        return report;
    }
    if fs::create_dir_all(current).is_err() {
        report.errors += 1;
        return report;
    }
    merge_dir(legacy, current, 0, &mut report);
    if report.errors == 0 {
        let _ = fs::write(
            &marker,
            "Migrated user data from legacy myth2-sourceport config directory.\n",
        );
    }
    report
}

fn merge_dir(src_dir: &Path, dst_dir: &Path, depth: usize, report: &mut MigrationReport) {
    if depth >= MAX_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(src_dir) else {
        report.errors += 1;
        return;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            report.errors += 1;
            continue;
        };
        let file_name = entry.file_name();
        if file_name == MIGRATION_MARKER {
            continue;
        }
        let src_path = entry.path();
        let dst_path = dst_dir.join(&file_name);
        let Ok(file_type) = entry.file_type() else {
            report.errors += 1;
            continue;
        };
        let (is_dir, is_file) = if file_type.is_symlink() {
            match fs::metadata(&src_path) {
                Ok(meta) => (meta.is_dir(), meta.is_file()),
                Err(_) => continue,
            }
        } else {
            (file_type.is_dir(), file_type.is_file())
        };

        if is_dir {
            if dst_path.exists() {
                if dst_path.is_dir() {
                    merge_dir(&src_path, &dst_path, depth + 1, report);
                } else {
                    report.files_skipped += 1;
                }
            } else if fs::create_dir_all(&dst_path).is_ok() {
                merge_dir(&src_path, &dst_path, depth + 1, report);
            } else {
                report.errors += 1;
            }
        } else if is_file {
            if fs::symlink_metadata(&dst_path).is_ok() {
                report.files_skipped += 1;
                continue;
            }
            match copy_file_atomically(&src_path, &dst_path) {
                CopyOutcome::Copied => report.files_copied += 1,
                CopyOutcome::SkippedExisting => report.files_skipped += 1,
                CopyOutcome::Error => report.errors += 1,
            }
        }
    }
}

enum CopyOutcome {
    Copied,
    SkippedExisting,
    Error,
}

fn copy_file_atomically(src: &Path, dst: &Path) -> CopyOutcome {
    let Some(parent) = dst.parent() else {
        return CopyOutcome::Error;
    };
    let mtime = fs::metadata(src).ok().and_then(|m| m.modified().ok());
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(
        ".mandrake-migrate-{}-{seq}.tmp",
        std::process::id()
    ));

    let write_result = (|| -> io::Result<()> {
        let mut reader = File::open(src)?;
        let mut writer = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        io::copy(&mut reader, &mut writer)?;
        if let Some(modified) = mtime {
            let _ = writer.set_modified(modified);
        }
        Ok(())
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&tmp);
        return CopyOutcome::Error;
    }

    match fs::rename(&tmp, dst) {
        Ok(()) => CopyOutcome::Copied,
        Err(_) => {
            let _ = fs::remove_file(&tmp);
            if fs::symlink_metadata(dst).is_ok() {
                CopyOutcome::SkippedExisting
            } else {
                CopyOutcome::Error
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{Duration, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mandrake-legacy-config-{label}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn clean_upgrade_copies_all_game_saves_recordings_and_progress() {
        let base = unique_temp_dir("clean");
        let legacy = base.join(LEGACY_APP_DIR);
        fs::create_dir_all(legacy.join("m3-saves")).unwrap();
        fs::create_dir_all(legacy.join("m3-recordings")).unwrap();
        fs::create_dir_all(legacy.join("tfl").join("SAVE")).unwrap();
        fs::create_dir_all(legacy.join("tfl").join("RECO")).unwrap();
        fs::create_dir_all(legacy.join("downloads")).unwrap();

        let save_path = legacy.join("m3-saves").join("My Campaign Save");
        fs::write(&save_path, b"m3-save-bytes").unwrap();
        let old_mtime = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        File::options()
            .write(true)
            .open(&save_path)
            .unwrap()
            .set_modified(old_mtime)
            .unwrap();

        fs::write(legacy.join("m3-recordings").join("Epic Battle"), b"m3-film").unwrap();
        fs::write(legacy.join("m3-progress.txt"), b"version 1\nvisited m301\n").unwrap();
        fs::write(
            legacy.join("tfl").join("SAVE").join("Crow's Bridge"),
            b"tfl-save",
        )
        .unwrap();
        fs::write(
            legacy.join("tfl").join("RECO").join("LAST RECORDING"),
            b"tfl-film",
        )
        .unwrap();
        fs::write(
            legacy.join("tfl-progress.txt"),
            b"version 1\nvisited 01cb\n",
        )
        .unwrap();
        fs::write(legacy.join("progress.txt"), b"version 1\nvisited 01wa\n").unwrap();
        fs::write(legacy.join("downloads").join("plugin.zip"), b"zip").unwrap();
        fs::write(
            legacy.join("mandrake.toml"),
            b"[game]\nmyth3_data = \"/m3\"\n",
        )
        .unwrap();

        let report = migrate_legacy_config_in(&base);
        assert!(!report.already_migrated);
        assert_eq!(report.errors, 0);
        assert_eq!(report.files_copied, 9);
        assert_eq!(report.files_skipped, 0);

        let current = base.join(APP_DIR);
        assert!(current.join(MIGRATION_MARKER).is_file());
        assert_eq!(
            fs::read(current.join("m3-saves").join("My Campaign Save")).unwrap(),
            b"m3-save-bytes"
        );
        let copied_mtime = fs::metadata(current.join("m3-saves").join("My Campaign Save"))
            .unwrap()
            .modified()
            .unwrap();
        let drift = copied_mtime
            .duration_since(old_mtime)
            .or_else(|_| old_mtime.duration_since(copied_mtime))
            .unwrap_or(Duration::ZERO);
        assert!(drift <= Duration::from_secs(2));

        assert_eq!(
            fs::read(current.join("m3-recordings").join("Epic Battle")).unwrap(),
            b"m3-film"
        );
        assert_eq!(
            fs::read(current.join("m3-progress.txt")).unwrap(),
            b"version 1\nvisited m301\n"
        );
        assert_eq!(
            fs::read(current.join("tfl").join("SAVE").join("Crow's Bridge")).unwrap(),
            b"tfl-save"
        );
        assert_eq!(
            fs::read(current.join("tfl").join("RECO").join("LAST RECORDING")).unwrap(),
            b"tfl-film"
        );
        assert_eq!(
            fs::read(current.join("tfl-progress.txt")).unwrap(),
            b"version 1\nvisited 01cb\n"
        );
        assert_eq!(
            fs::read(current.join("progress.txt")).unwrap(),
            b"version 1\nvisited 01wa\n"
        );
        assert_eq!(
            fs::read(current.join("downloads").join("plugin.zip")).unwrap(),
            b"zip"
        );
        assert_eq!(
            fs::read(current.join("mandrake.toml")).unwrap(),
            b"[game]\nmyth3_data = \"/m3\"\n"
        );
        assert!(save_path.is_file());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn existing_v030_mandrake_dir_merges_missing_legacy_files_without_overwriting() {
        let base = unique_temp_dir("merge");
        let legacy = base.join(LEGACY_APP_DIR);
        let current = base.join(APP_DIR);

        fs::create_dir_all(legacy.join("m3-saves")).unwrap();
        fs::create_dir_all(legacy.join("m3-recordings")).unwrap();
        fs::write(legacy.join("m3-saves").join("Level 8"), b"old-save").unwrap();
        fs::write(
            legacy.join("m3-recordings").join("Saved Movie"),
            b"old-movie",
        )
        .unwrap();
        fs::write(
            legacy.join("m3-recordings").join("Last Recording"),
            b"old-last",
        )
        .unwrap();
        fs::write(legacy.join("m3-progress.txt"), b"old-progress").unwrap();
        fs::write(legacy.join("mandrake.original.toml"), b"old-original").unwrap();

        fs::create_dir_all(current.join("m3-recordings")).unwrap();
        fs::write(
            current.join("m3-recordings").join("Last Recording"),
            b"new-last",
        )
        .unwrap();
        fs::write(current.join("mandrake.original.toml"), b"new-original").unwrap();
        fs::write(current.join("launcher.toml"), b"game = \"myth3\"\n").unwrap();

        let report = migrate_legacy_config_in(&base);
        assert!(!report.already_migrated);
        assert_eq!(report.errors, 0);
        assert_eq!(report.files_copied, 3);
        assert_eq!(report.files_skipped, 2);

        assert_eq!(
            fs::read(current.join("m3-saves").join("Level 8")).unwrap(),
            b"old-save"
        );
        assert_eq!(
            fs::read(current.join("m3-recordings").join("Saved Movie")).unwrap(),
            b"old-movie"
        );
        assert_eq!(
            fs::read(current.join("m3-progress.txt")).unwrap(),
            b"old-progress"
        );
        assert_eq!(
            fs::read(current.join("m3-recordings").join("Last Recording")).unwrap(),
            b"new-last"
        );
        assert_eq!(
            fs::read(current.join("mandrake.original.toml")).unwrap(),
            b"new-original"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn deleted_files_stay_deleted_after_initial_migration() {
        let base = unique_temp_dir("idempotent");
        let legacy = base.join(LEGACY_APP_DIR);
        let current = base.join(APP_DIR);

        fs::create_dir_all(legacy.join("m3-saves")).unwrap();
        fs::write(legacy.join("m3-saves").join("Save 1"), b"data").unwrap();

        let first = migrate_legacy_config_in(&base);
        assert_eq!(first.files_copied, 1);

        fs::remove_file(current.join("m3-saves").join("Save 1")).unwrap();

        let second = migrate_legacy_config_in(&base);
        assert!(second.already_migrated);
        assert_eq!(second.files_copied, 0);
        assert!(!current.join("m3-saves").join("Save 1").exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn no_legacy_dir_leaves_config_base_untouched() {
        let base = unique_temp_dir("empty");
        let report = migrate_legacy_config_in(&base);
        assert_eq!(report, MigrationReport::default());
        assert!(!base.join(APP_DIR).exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_same_dir_is_a_noop() {
        let base = unique_temp_dir("symlink-same");
        let current = base.join(APP_DIR);
        fs::create_dir_all(&current).unwrap();
        fs::write(current.join("progress.txt"), b"version 1\n").unwrap();
        std::os::unix::fs::symlink(&current, base.join(LEGACY_APP_DIR)).unwrap();

        let report = migrate_legacy_config_in(&base);
        assert!(report.already_migrated);
        assert_eq!(report.errors, 0);
        assert_eq!(report.files_copied, 0);
        assert!(!current.join(MIGRATION_MARKER).exists());

        let _ = fs::remove_dir_all(&base);
    }
}
