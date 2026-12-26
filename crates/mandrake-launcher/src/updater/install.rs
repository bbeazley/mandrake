use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use mandrake_common::zip::{ZipArchiveReader, ZipLimits};

use super::github::{
    ReleaseInfo, download_file_with_sha256, fetch_checksums_text, lookup_sha256sum,
    verify_sha256_digest,
};
use super::location::{
    InstallLocation, InstallOutcome, STAGE_DIR_PREFIX, TEMP_FILE_PREFIX, is_allowed_macos_bundle,
    is_allowed_release_file, next_temp_seq,
};
use super::tar::extract_tar_gz_to_dir;
use super::version::{ArchiveFormat, ReleaseTarget};

const MAX_MACOS_BUNDLE_WALK_ENTRIES: usize = 4096;

pub fn download_verify_and_install<P, S>(
    release: &ReleaseInfo,
    location: &InstallLocation,
    target: ReleaseTarget,
    mut on_progress: P,
    mut on_stage: S,
) -> Result<InstallOutcome, String>
where
    P: FnMut(u64, Option<u64>),
    S: FnMut(&str),
{
    let asset = release.asset.as_ref().ok_or_else(|| {
        format!(
            "No release archive is available for platform {}.",
            target.display_name()
        )
    })?;
    let format = release.archive_format.ok_or_else(|| {
        format!(
            "Unsupported archive format for platform {}.",
            target.display_name()
        )
    })?;

    let sums_asset = release.checksums_asset.as_ref().ok_or_else(|| {
        "Release is missing SHA256SUMS.txt; refusing to install unverified archive. Update aborted."
            .to_owned()
    })?;

    let sums_text = fetch_checksums_text(&sums_asset.download_url)?;
    let expected_hex = lookup_sha256sum(&sums_text, &asset.name).ok_or_else(|| {
        format!(
            "SHA256SUMS.txt does not contain a checksum entry for `{}`. Update aborted.",
            asset.name
        )
    })?;

    let pid = std::process::id();
    let seq = next_temp_seq();
    let archive_path = location
        .install_root
        .join(format!("{TEMP_FILE_PREFIX}archive.{pid}.{seq}.tmp"));

    let expected_size = (asset.size > 0).then_some(asset.size);
    let (_, actual_sha256) =
        download_file_with_sha256(&asset.download_url, &archive_path, expected_size, |d, t| {
            on_progress(d, t);
        })?;

    let install_result = (|| -> Result<InstallOutcome, String> {
        on_stage("verifying");
        verify_sha256_digest(&actual_sha256, &expected_hex, &asset.name)?;

        on_stage("installing");
        let updated_files = match (target.os, format) {
            ("linux", ArchiveFormat::TarGz) => {
                install_linux_tar_gz(&archive_path, &location.install_root)?
            }
            ("windows", ArchiveFormat::Zip) => {
                install_windows_zip(&archive_path, &location.install_root)?
            }
            ("macos", ArchiveFormat::Zip) => {
                install_macos_zip(&archive_path, &location.install_root)?
            }
            _ => {
                return Err(format!(
                    "Unsupported update installation target {}.",
                    target.display_name()
                ));
            }
        };

        Ok(InstallOutcome {
            launcher_exe: location.launcher_exe.clone(),
            is_macos_bundle: location.is_macos_bundle,
            updated_files,
        })
    })();

    let _ = fs::remove_file(&archive_path);
    install_result
}

fn create_staging_dir(install_root: &Path) -> Result<PathBuf, String> {
    let pid = std::process::id();
    let seq = next_temp_seq();
    let stage_dir = install_root.join(format!("{STAGE_DIR_PREFIX}{pid}-{seq}"));
    fs::create_dir_all(&stage_dir)
        .map_err(|e| format!("Failed to create staging directory in install folder: {e}"))?;
    Ok(stage_dir)
}

struct SwappedItem {
    dest: PathBuf,
    old_backup: PathBuf,
    had_existing: bool,
    keep_old_backup: bool,
}

fn remove_path_no_follow(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn rollback_swaps(swapped: &[SwappedItem]) {
    for item in swapped.iter().rev() {
        let _ = remove_path_no_follow(&item.dest);
        if item.had_existing {
            let _ = fs::rename(&item.old_backup, &item.dest);
        }
    }
}

fn finalize_swaps(swapped: &[SwappedItem]) {
    for item in swapped {
        if item.had_existing && !item.keep_old_backup {
            let _ = remove_path_no_follow(&item.old_backup);
        }
    }
}

fn replace_file_with_old_backup(
    staged_path: &Path,
    dest_path: &Path,
    keep_old_backup: bool,
    swapped: &mut Vec<SwappedItem>,
) -> Result<(), String> {
    let dest_name = dest_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let old_path = dest_path.with_file_name(format!("{dest_name}.old"));

    if fs::symlink_metadata(&old_path).is_ok()
        && let Err(e) = remove_path_no_follow(&old_path)
    {
        rollback_swaps(swapped);
        return Err(format!(
            "Failed to remove stale backup `{dest_name}.old`: {e}"
        ));
    }

    let had_existing = if fs::symlink_metadata(dest_path).is_ok() {
        if let Err(e) = fs::rename(dest_path, &old_path) {
            rollback_swaps(swapped);
            return Err(format!(
                "Failed to move existing `{dest_name}` aside before updating: {e}"
            ));
        }
        true
    } else {
        false
    };

    if let Err(err) = fs::rename(staged_path, dest_path) {
        if had_existing {
            let _ = fs::rename(&old_path, dest_path);
        }
        rollback_swaps(swapped);
        return Err(format!("Failed to install updated `{dest_name}`: {err}"));
    }

    swapped.push(SwappedItem {
        dest: dest_path.to_path_buf(),
        old_backup: old_path,
        had_existing,
        keep_old_backup,
    });
    Ok(())
}

pub(super) fn swap_staged_files_transactionally(
    stage_dir: &Path,
    install_root: &Path,
    to_install: &[String],
    keep_old_for_name: Option<&str>,
    mut before_swap_hook: impl FnMut(&str) -> Result<(), String>,
) -> Result<(), String> {
    let mut swapped = Vec::with_capacity(to_install.len());
    for name in to_install {
        if let Err(err) = before_swap_hook(name) {
            rollback_swaps(&swapped);
            return Err(err);
        }
        let staged_path = stage_dir.join(name);
        let dest_path = install_root.join(name);
        let keep_old = keep_old_for_name == Some(name.as_str());
        replace_file_with_old_backup(&staged_path, &dest_path, keep_old, &mut swapped)?;
    }
    finalize_swaps(&swapped);
    Ok(())
}

pub fn install_linux_tar_gz(
    archive_path: &Path,
    install_root: &Path,
) -> Result<Vec<String>, String> {
    install_linux_tar_gz_with_hook(archive_path, install_root, |_| Ok(()))
}

pub(super) fn install_linux_tar_gz_with_hook(
    archive_path: &Path,
    install_root: &Path,
    before_swap_hook: impl FnMut(&str) -> Result<(), String>,
) -> Result<Vec<String>, String> {
    let stage_dir = create_staging_dir(install_root)?;
    let result = (|| -> Result<Vec<String>, String> {
        let entries = extract_tar_gz_to_dir(archive_path, &stage_dir, Some("mandrake"))?;
        let mut to_install: Vec<String> = Vec::new();
        let mut seen_install: HashSet<String> = HashSet::new();
        for entry in entries {
            if is_allowed_release_file(&entry.rel_path) {
                if !seen_install.insert(entry.rel_path.clone()) {
                    return Err(format!(
                        "Refused duplicate release entry `{}` in archive.",
                        entry.rel_path
                    ));
                }
                to_install.push(entry.rel_path);
            }
        }
        if !to_install.iter().any(|n| n == "mandrake-launcher") {
            return Err(
                "Release archive does not contain `mandrake-launcher`. Update aborted.".to_owned(),
            );
        }

        swap_staged_files_transactionally(
            &stage_dir,
            install_root,
            &to_install,
            None,
            before_swap_hook,
        )?;
        Ok(to_install)
    })();

    let _ = fs::remove_dir_all(&stage_dir);
    result
}

pub fn install_windows_zip(
    archive_path: &Path,
    install_root: &Path,
) -> Result<Vec<String>, String> {
    install_windows_zip_with_hook(archive_path, install_root, |_| Ok(()))
}

pub(super) fn install_windows_zip_with_hook(
    archive_path: &Path,
    install_root: &Path,
    before_swap_hook: impl FnMut(&str) -> Result<(), String>,
) -> Result<Vec<String>, String> {
    let stage_dir = create_staging_dir(install_root)?;
    let result = (|| -> Result<Vec<String>, String> {
        let limits = ZipLimits {
            max_entries: 256,
            max_central_dir_bytes: 16 * 1024 * 1024,
            max_entry_bytes: 256 * 1024 * 1024,
            max_total_bytes: 512 * 1024 * 1024,
            ratio_threshold_bytes: 64 * 1024,
            max_expansion_ratio: 100,
        };
        let mut zip = ZipArchiveReader::open_with_limits(archive_path, limits)
            .map_err(|e| format!("Failed to open release ZIP archive: {e}"))?;

        let mut to_install: Vec<String> = Vec::new();
        let mut seen_names: HashSet<String> = HashSet::new();
        let entry_count = zip.entries().len();
        for idx in 0..entry_count {
            let norm = zip.entries()[idx].normalized_path.clone();
            let candidate = norm.strip_prefix("mandrake/").unwrap_or(&norm);
            if !is_allowed_release_file(candidate) {
                continue;
            }
            if !seen_names.insert(candidate.to_ascii_lowercase()) {
                return Err(format!(
                    "Refused duplicate release entry `{candidate}` in ZIP archive."
                ));
            }
            let staged_path = stage_dir.join(candidate);
            let mut out = File::create(&staged_path)
                .map_err(|e| format!("Failed staging `{candidate}`: {e}"))?;
            zip.extract_to_writer(idx, &mut out)
                .map_err(|e| format!("Failed extracting `{candidate}` from ZIP: {e}"))?;
            out.flush()
                .and_then(|()| out.sync_all())
                .map_err(|e| format!("Failed syncing staged `{candidate}`: {e}"))?;
            to_install.push(candidate.to_owned());
        }

        if !to_install.iter().any(|n| n == "mandrake-launcher.exe") {
            return Err(
                "Release archive does not contain `mandrake-launcher.exe`. Update aborted."
                    .to_owned(),
            );
        }

        // Windows locks the running executable against overwrite, so rename it to `.old`
        // before placing the replacement; the next launch removes the stale backup.
        swap_staged_files_transactionally(
            &stage_dir,
            install_root,
            &to_install,
            Some("mandrake-launcher.exe"),
            before_swap_hook,
        )?;
        Ok(to_install)
    })();

    let _ = fs::remove_dir_all(&stage_dir);
    result
}

pub(crate) fn validate_macos_zip_archive(archive_path: &Path) -> Result<(), String> {
    let limits = ZipLimits {
        max_entries: 1024,
        max_central_dir_bytes: 16 * 1024 * 1024,
        max_entry_bytes: 256 * 1024 * 1024,
        max_total_bytes: 512 * 1024 * 1024,
        ratio_threshold_bytes: 64 * 1024,
        max_expansion_ratio: 100,
    };
    ZipArchiveReader::open_with_limits(archive_path, limits)
        .map_err(|e| format!("Failed to validate macOS release ZIP archive: {e}"))?;
    Ok(())
}

fn validate_symlink_within_bundle(
    bundle_root: &Path,
    canonical_root: &Path,
    link_path: &Path,
) -> Result<(), String> {
    let target = fs::read_link(link_path).map_err(|e| {
        format!(
            "Failed reading symlink `{}` inside staged bundle: {e}",
            link_path.display()
        )
    })?;
    if target.is_absolute() {
        return Err(format!(
            "Refused absolute symlink `{}` -> `{}` inside staged macOS bundle.",
            link_path.display(),
            target.display()
        ));
    }
    let rel_link = link_path.strip_prefix(bundle_root).map_err(|_| {
        format!(
            "Staged symlink `{}` is outside bundle root.",
            link_path.display()
        )
    })?;
    let mut resolved_parts: Vec<std::ffi::OsString> = rel_link
        .parent()
        .map(|p| {
            p.components()
                .filter_map(|c| match c {
                    Component::Normal(s) => Some(s.to_os_string()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();

    for comp in target.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir => {
                return Err(format!(
                    "Refused symlink `{}` escaping staged macOS bundle root.",
                    link_path.display()
                ));
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if resolved_parts.pop().is_none() {
                    return Err(format!(
                        "Refused symlink `{}` -> `{}` escaping staged macOS bundle root.",
                        link_path.display(),
                        target.display()
                    ));
                }
            }
            Component::Normal(seg) => resolved_parts.push(seg.to_os_string()),
        }
    }

    if let Ok(canon_target) = fs::canonicalize(link_path)
        && !canon_target.starts_with(canonical_root)
    {
        return Err(format!(
            "Refused symlink `{}` resolving outside staged macOS bundle root.",
            link_path.display()
        ));
    }

    Ok(())
}

fn validate_staged_bundle_tree(bundle_root: &Path) -> Result<(), String> {
    let root_meta = fs::symlink_metadata(bundle_root).map_err(|e| {
        format!(
            "Failed inspecting staged bundle `{}`: {e}",
            bundle_root.display()
        )
    })?;
    if root_meta.file_type().is_symlink() || !root_meta.file_type().is_dir() {
        return Err(format!(
            "Refused non-directory or symlink staged bundle `{}`.",
            bundle_root.display()
        ));
    }
    let canonical_root = fs::canonicalize(bundle_root).map_err(|e| {
        format!(
            "Failed canonicalizing staged bundle `{}`: {e}",
            bundle_root.display()
        )
    })?;

    let mut stack = vec![bundle_root.to_path_buf()];
    let mut visited = 0usize;
    while let Some(dir) = stack.pop() {
        let entries = fs::read_dir(&dir).map_err(|e| {
            format!(
                "Failed reading staged bundle directory `{}`: {e}",
                dir.display()
            )
        })?;
        for entry in entries {
            let entry =
                entry.map_err(|e| format!("Failed reading entry inside staged bundle: {e}"))?;
            visited += 1;
            if visited > MAX_MACOS_BUNDLE_WALK_ENTRIES {
                return Err(format!(
                    "Staged macOS bundle exceeds maximum entry limit ({MAX_MACOS_BUNDLE_WALK_ENTRIES})."
                ));
            }
            let ft = entry
                .file_type()
                .map_err(|e| format!("Failed inspecting entry type in staged bundle: {e}"))?;
            let path = entry.path();
            if ft.is_symlink() {
                validate_symlink_within_bundle(bundle_root, &canonical_root, &path)?;
            } else if ft.is_dir() {
                stack.push(path);
            } else if !ft.is_file() {
                return Err(format!(
                    "Refused unsupported special file `{}` in staged macOS bundle.",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

pub fn install_macos_staged(stage_dir: &Path, install_root: &Path) -> Result<Vec<String>, String> {
    let mandrake_app = stage_dir.join("Mandrake.app");
    let contents_dir = mandrake_app.join("Contents");
    let macos_dir = contents_dir.join("MacOS");
    let launcher_in_stage = macos_dir.join("mandrake-launcher");

    for dir_path in [&mandrake_app, &contents_dir, &macos_dir] {
        let meta = fs::symlink_metadata(dir_path).map_err(|_| {
            "Release archive does not contain `Mandrake.app/Contents/MacOS/mandrake-launcher`. Update aborted."
                .to_owned()
        })?;
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return Err(format!(
                "Refused symlink or non-directory path `{}` in macOS update archive.",
                dir_path.display()
            ));
        }
    }
    let launcher_meta = fs::symlink_metadata(&launcher_in_stage).map_err(|_| {
        "Release archive does not contain `Mandrake.app/Contents/MacOS/mandrake-launcher`. Update aborted."
            .to_owned()
    })?;
    if launcher_meta.file_type().is_symlink() || !launcher_meta.file_type().is_file() {
        return Err(
            "Refused non-regular file or symlink for `Mandrake.app/Contents/MacOS/mandrake-launcher`. Update aborted."
                .to_owned(),
        );
    }

    let mut staged_files: Vec<(String, PathBuf)> = Vec::new();
    let mut staged_bundles: Vec<(String, PathBuf)> = Vec::new();
    let read_dir = fs::read_dir(stage_dir)
        .map_err(|e| format!("Failed reading macOS staging directory: {e}"))?;
    for entry in read_dir {
        let entry = entry.map_err(|e| format!("Failed reading staging directory entry: {e}"))?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let ft = entry
            .file_type()
            .map_err(|e| format!("Failed inspecting staged entry `{name}`: {e}"))?;
        if ft.is_symlink() {
            return Err(format!(
                "Refused top-level symlink `{name}` in macOS update archive."
            ));
        }
        if is_allowed_macos_bundle(&name) {
            if !ft.is_dir() {
                return Err(format!(
                    "Refused non-directory or symlink `{name}` in macOS update archive."
                ));
            }
            staged_bundles.push((name, path));
        } else if ft.is_file() && is_allowed_release_file(&name) {
            staged_files.push((name, path));
        }
    }
    staged_files.sort_by(|a, b| a.0.cmp(&b.0));
    staged_bundles.sort_by(|a, b| {
        (a.0 != "Mandrake.app")
            .cmp(&(b.0 != "Mandrake.app"))
            .then_with(|| a.0.cmp(&b.0))
    });

    for (_, staged_bundle) in &staged_bundles {
        validate_staged_bundle_tree(staged_bundle)?;
    }

    let mut installed = Vec::new();
    let mut swapped: Vec<SwappedItem> = Vec::new();

    for (bundle_name, staged_bundle) in staged_bundles {
        let dest_bundle = install_root.join(&bundle_name);
        let old_bundle = install_root.join(format!("{bundle_name}.old"));

        if fs::symlink_metadata(&old_bundle).is_ok()
            && let Err(e) = remove_path_no_follow(&old_bundle)
        {
            rollback_swaps(&swapped);
            return Err(format!(
                "Failed removing previous backup `{bundle_name}.old`: {e}"
            ));
        }
        let had_existing = if fs::symlink_metadata(&dest_bundle).is_ok() {
            if let Err(e) = fs::rename(&dest_bundle, &old_bundle) {
                rollback_swaps(&swapped);
                return Err(format!("Failed moving existing `{bundle_name}` aside: {e}"));
            }
            true
        } else {
            false
        };
        if let Err(err) = fs::rename(&staged_bundle, &dest_bundle) {
            if had_existing {
                let _ = fs::rename(&old_bundle, &dest_bundle);
            }
            rollback_swaps(&swapped);
            return Err(format!("Failed installing updated `{bundle_name}`: {err}"));
        }
        swapped.push(SwappedItem {
            dest: dest_bundle,
            old_backup: old_bundle,
            had_existing,
            keep_old_backup: true,
        });
        installed.push(bundle_name);
    }

    for (name, path) in staged_files {
        let dest = install_root.join(&name);
        replace_file_with_old_backup(&path, &dest, false, &mut swapped)?;
        installed.push(name);
    }

    finalize_swaps(&swapped);
    Ok(installed)
}

pub fn install_macos_zip(archive_path: &Path, install_root: &Path) -> Result<Vec<String>, String> {
    validate_macos_zip_archive(archive_path)?;
    let stage_dir = create_staging_dir(install_root)?;
    let result = (|| -> Result<Vec<String>, String> {
        // `ditto -x -k` preserves macOS ad-hoc codesign signatures and bundle metadata.
        let status = Command::new("ditto")
            .arg("-x")
            .arg("-k")
            .arg(archive_path)
            .arg(&stage_dir)
            .status()
            .map_err(|e| format!("Failed to invoke `ditto` to extract macOS archive: {e}"))?;
        if !status.success() {
            return Err(format!(
                "`ditto` failed to extract macOS release archive (exit status {status})."
            ));
        }
        install_macos_staged(&stage_dir, install_root)
    })();

    let _ = fs::remove_dir_all(&stage_dir);
    result
}
