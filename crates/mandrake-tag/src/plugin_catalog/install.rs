use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use mandrake_common::plugin_fetch_io::resolve_existing_ci_path;
use mandrake_common::plugin_registry::{ArchiveKind, is_safe_plugin_filename};
use mandrake_common::zip::{ZipArchiveReader, ZipLimits};

use super::VerifiedMyth2Plugin;
use super::verify::verify_myth2_plugin_reader;
use crate::tag_files::REQUIRED_PATCHES;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedPluginInstall {
    pub verified: VerifiedMyth2Plugin,
    pub installed_path: PathBuf,
}

#[derive(Debug, Clone, Copy)]
pub struct PluginInstallOptions<'a> {
    pub staged_path: &'a Path,
    pub plugins_dir: &'a Path,
    pub archive_kind: ArchiveKind,
    pub expected_sha256: &'a str,
    pub expected_checksum: Option<u32>,
    pub target_filename: &'a str,
    pub max_bytes: u64,
    pub allow_overwrite: bool,
    pub require_plugin_type: bool,
    pub only_expected_checksum_entry: bool,
}

pub fn sha256_file_hex_bounded(path: &Path, max_bytes: u64) -> Result<(u64, String), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let meta_len = file
        .metadata()
        .map_err(|e| format!("{}: {e}", path.display()))?
        .len();
    if meta_len > max_bytes {
        return Err(format!(
            "downloaded file is {meta_len} bytes, exceeding limit of {max_bytes}"
        ));
    }
    let mut reader = std::io::BufReader::new(file);
    let mut hasher = mandrake_common::report::Sha256::new();
    let mut buf = [0u8; 32 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > max_bytes {
            return Err(format!(
                "downloaded file exceeds limit of {max_bytes} bytes"
            ));
        }
        hasher.update(&buf[..n]);
    }
    Ok((
        total,
        mandrake_common::report::hex_encode(&hasher.finalize()),
    ))
}

struct StagingCleanup(Vec<PathBuf>);

impl Drop for StagingCleanup {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn next_staging_temp_path(plugins_dir: &Path, label: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    plugins_dir.join(format!(".{label}.{pid}.{seq}.tmp"))
}

fn open_staging_temp_file(
    plugins_dir: &Path,
    label: &str,
) -> Result<(PathBuf, std::fs::File), String> {
    std::fs::create_dir_all(plugins_dir).map_err(|e| format!("{}: {e}", plugins_dir.display()))?;
    loop {
        let path = next_staging_temp_path(plugins_dir, label);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(f) => return Ok((path, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
}

fn atomic_rename_staged(src: &Path, dst: &Path) -> Result<(), String> {
    if let Err(err) = std::fs::rename(src, dst) {
        #[cfg(windows)]
        if dst.exists() {
            let _ = std::fs::remove_file(dst);
            if std::fs::rename(src, dst).is_ok() {
                return Ok(());
            }
        }
        return Err(format!("failed to install {}: {err}", dst.display()));
    }
    Ok(())
}

fn install_staged_target(src: &Path, dst: &Path, allow_overwrite: bool) -> Result<(), String> {
    if allow_overwrite {
        return atomic_rename_staged(src, dst);
    }
    match std::fs::hard_link(src, dst) {
        Ok(()) => {
            let _ = std::fs::remove_file(src);
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Err(format!(
            "refused to overwrite existing plugin `{}`",
            dst.display()
        )),
        Err(err) if err.kind() == std::io::ErrorKind::Unsupported => {
            if dst.exists() {
                return Err(format!(
                    "refused to overwrite existing plugin `{}`",
                    dst.display()
                ));
            }
            atomic_rename_staged(src, dst)
        }
        Err(err) => Err(format!("failed to install {}: {err}", dst.display())),
    }
}

fn is_zip_doc_skip_entry(normalized_path: &str) -> bool {
    let lower = normalized_path.to_ascii_lowercase();
    if lower.starts_with("__macosx/") || lower == "__macosx" {
        return true;
    }
    matches!(
        Path::new(&lower).extension().and_then(|e| e.to_str()),
        Some(
            "txt"
                | "md"
                | "pdf"
                | "url"
                | "html"
                | "htm"
                | "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "bmp"
                | "rtf"
                | "doc"
                | "docx"
                | "ds_store"
                | "ini"
        )
    )
}

fn is_protected_or_required_patch_name(name: &str) -> bool {
    let trimmed = name.trim();
    mandrake_common::plugin_registry::is_protected_stock_archive_name(trimmed)
        || REQUIRED_PATCHES
            .iter()
            .any(|patch| patch.eq_ignore_ascii_case(trimmed))
}

pub fn install_staged_myth2_download(
    staged_path: &Path,
    plugins_dir: &Path,
    archive_kind: ArchiveKind,
    expected_sha256: &str,
    expected_checksum: Option<u32>,
    target_filename: &str,
    max_bytes: u64,
) -> Result<(Vec<VerifiedPluginInstall>, String), String> {
    install_staged_myth2_download_with_options(&PluginInstallOptions {
        staged_path,
        plugins_dir,
        archive_kind,
        expected_sha256,
        expected_checksum,
        target_filename,
        max_bytes,
        allow_overwrite: true,
        require_plugin_type: false,
        only_expected_checksum_entry: false,
    })
}

pub fn install_staged_myth2_download_with_options(
    opts: &PluginInstallOptions<'_>,
) -> Result<(Vec<VerifiedPluginInstall>, String), String> {
    let explicit_target = match opts.archive_kind {
        ArchiveKind::Raw => {
            if !is_safe_plugin_filename(opts.target_filename) {
                return Err(format!(
                    "unsafe target plugin filename `{}`",
                    opts.target_filename
                ));
            }
            if is_protected_or_required_patch_name(opts.target_filename) {
                return Err(format!(
                    "refused protected stock or patch name `{}`",
                    opts.target_filename
                ));
            }
            Some(opts.target_filename)
        }
        ArchiveKind::Zip => {
            if opts.target_filename.is_empty() {
                None
            } else {
                if !is_safe_plugin_filename(opts.target_filename) {
                    return Err(format!(
                        "unsafe target plugin filename `{}`",
                        opts.target_filename
                    ));
                }
                if is_protected_or_required_patch_name(opts.target_filename) {
                    return Err(format!(
                        "refused protected stock or patch name `{}`",
                        opts.target_filename
                    ));
                }
                Some(opts.target_filename)
            }
        }
    };

    let (_, actual_sha256) = sha256_file_hex_bounded(opts.staged_path, opts.max_bytes)?;
    if !actual_sha256.eq_ignore_ascii_case(opts.expected_sha256.trim()) {
        return Err(format!(
            "SHA-256 mismatch: got {actual_sha256}, expected {}",
            opts.expected_sha256.trim().to_ascii_lowercase()
        ));
    }

    let mut cleanup = StagingCleanup(Vec::new());
    let installed = match opts.archive_kind {
        ArchiveKind::Raw => {
            let raw_target = explicit_target.expect("raw archive requires target_filename");
            install_raw_plugin(opts, raw_target, &mut cleanup)?
        }
        ArchiveKind::Zip => install_zip_plugins(opts, explicit_target, &mut cleanup)?,
    };
    Ok((installed, actual_sha256))
}

fn install_raw_plugin(
    opts: &PluginInstallOptions<'_>,
    raw_target: &str,
    cleanup: &mut StagingCleanup,
) -> Result<Vec<VerifiedPluginInstall>, String> {
    let file = std::fs::File::open(opts.staged_path)
        .map_err(|e| format!("{}: {e}", opts.staged_path.display()))?;
    let verified = verify_myth2_plugin_reader(
        Box::new(file),
        raw_target,
        opts.expected_checksum,
        opts.max_bytes,
    )?;
    if opts.require_plugin_type && verified.header_type != crate::tag_files::TYPE_PLUGIN {
        return Err(format!(
            "refused non-plugin archive type {} (`{raw_target}`)",
            verified.header_type
        ));
    }
    let dst_path = resolve_existing_ci_path(opts.plugins_dir, raw_target);
    if !opts.allow_overwrite && dst_path.exists() {
        if let Ok(existing_file) = std::fs::File::open(&dst_path)
            && let Ok(existing) = verify_myth2_plugin_reader(
                Box::new(existing_file),
                raw_target,
                None,
                opts.max_bytes,
            )
            && existing.checksum != verified.checksum
        {
            return Err(format!(
                "refused to overwrite existing plugin `{}` (installed checksum 0x{:08x} differs from 0x{:08x})",
                dst_path.display(),
                existing.checksum,
                verified.checksum
            ));
        }
        return Err(format!(
            "refused to overwrite existing plugin `{}`",
            dst_path.display()
        ));
    }
    let (tmp_path, mut tmp_file) = open_staging_temp_file(opts.plugins_dir, "plugin-raw")?;
    cleanup.0.push(tmp_path.clone());
    let mut src = std::fs::File::open(opts.staged_path)
        .map_err(|e| format!("{}: {e}", opts.staged_path.display()))?;
    std::io::copy(&mut src, &mut tmp_file).map_err(|e| e.to_string())?;
    tmp_file.sync_all().map_err(|e| e.to_string())?;
    drop(tmp_file);
    install_staged_target(&tmp_path, &dst_path, opts.allow_overwrite)?;
    Ok(vec![VerifiedPluginInstall {
        verified,
        installed_path: dst_path,
    }])
}

enum CommittedZipTarget {
    Created(PathBuf),
    Replaced { dst: PathBuf, backup: PathBuf },
}

fn rollback_zip_targets(committed: Vec<CommittedZipTarget>) {
    for action in committed.into_iter().rev() {
        match action {
            CommittedZipTarget::Created(dst) => {
                let _ = std::fs::remove_file(&dst);
            }
            CommittedZipTarget::Replaced { dst, backup } => {
                let _ = atomic_rename_staged(&backup, &dst);
            }
        }
    }
}

fn install_zip_plugins(
    opts: &PluginInstallOptions<'_>,
    explicit_target: Option<&str>,
    cleanup: &mut StagingCleanup,
) -> Result<Vec<VerifiedPluginInstall>, String> {
    let mut zip = ZipArchiveReader::open_with_limits(opts.staged_path, ZipLimits::default())
        .map_err(|e| e.to_string())?;
    let entry_count = zip.entries().len();
    let mut candidates: Vec<(PathBuf, String, VerifiedMyth2Plugin)> = Vec::new();
    let mut first_verify_err: Option<String> = None;

    for idx in 0..entry_count {
        let entry = zip.entries()[idx].clone();
        if entry.normalized_path.ends_with('/')
            || entry.file_name.is_empty()
            || is_zip_doc_skip_entry(&entry.normalized_path)
        {
            continue;
        }
        let base_name = Path::new(&entry.normalized_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_owned();
        if !is_safe_plugin_filename(&base_name) || is_protected_or_required_patch_name(&base_name) {
            continue;
        }
        let (tmp_path, mut tmp_file) = open_staging_temp_file(opts.plugins_dir, "plugin-zip")?;
        cleanup.0.push(tmp_path.clone());
        if let Err(err) = zip.extract_to_writer(idx, &mut tmp_file) {
            return Err(format!("{}: {err}", entry.normalized_path));
        }
        tmp_file.sync_all().map_err(|e| e.to_string())?;
        drop(tmp_file);
        let check_file =
            std::fs::File::open(&tmp_path).map_err(|e| format!("{}: {e}", tmp_path.display()))?;
        match verify_myth2_plugin_reader(Box::new(check_file), &base_name, None, opts.max_bytes) {
            Ok(verified) => {
                if opts.require_plugin_type && verified.header_type != crate::tag_files::TYPE_PLUGIN
                {
                    let _ = std::fs::remove_file(&tmp_path);
                    if first_verify_err.is_none() {
                        first_verify_err = Some(format!(
                            "refused non-plugin archive type {} (`{base_name}`)",
                            verified.header_type
                        ));
                    }
                } else {
                    candidates.push((tmp_path, base_name, verified));
                }
            }
            Err(err) => {
                let _ = std::fs::remove_file(&tmp_path);
                if first_verify_err.is_none() {
                    first_verify_err = Some(err);
                }
            }
        }
    }

    if candidates.is_empty() {
        return Err(first_verify_err
            .unwrap_or_else(|| "ZIP archive does not contain a valid Myth II plugin".to_owned()));
    }
    if let Some(expected) = opts.expected_checksum.filter(|&c| c != 0)
        && !candidates.iter().any(|(_, _, v)| v.checksum == expected)
    {
        let found: Vec<String> = candidates
            .iter()
            .map(|(_, _, v)| format!("0x{:08x}", v.checksum))
            .collect();
        return Err(format!(
            "Myth II plugin checksum mismatch: expected 0x{expected:08x}, ZIP contained {}",
            found.join(", ")
        ));
    }

    if opts.only_expected_checksum_entry {
        let expected = opts.expected_checksum.filter(|&c| c != 0).ok_or_else(|| {
            "expected_checksum is required when only_expected_checksum_entry is enabled".to_owned()
        })?;
        let mut kept = Vec::new();
        for candidate in candidates {
            if candidate.2.checksum == expected && kept.is_empty() {
                kept.push(candidate);
            } else {
                let _ = std::fs::remove_file(&candidate.0);
            }
        }
        candidates = kept;
    }

    let primary_idx = opts
        .expected_checksum
        .filter(|&c| c != 0)
        .and_then(|exp| candidates.iter().position(|(_, _, v)| v.checksum == exp));
    let single_candidate = candidates.len() == 1;
    let mut planned: Vec<(PathBuf, PathBuf, VerifiedMyth2Plugin, bool)> =
        Vec::with_capacity(candidates.len());
    let mut seen_targets: HashSet<String> = HashSet::new();

    for (i, (tmp_path, base_name, verified)) in candidates.into_iter().enumerate() {
        let final_name = match explicit_target {
            Some(override_name)
                if Some(i) == primary_idx || (primary_idx.is_none() && single_candidate) =>
            {
                override_name.to_owned()
            }
            _ => base_name,
        };
        if !is_safe_plugin_filename(&final_name) || is_protected_or_required_patch_name(&final_name)
        {
            return Err(format!(
                "refused protected stock or patch name `{final_name}`"
            ));
        }
        if !seen_targets.insert(final_name.to_ascii_lowercase()) {
            return Err(format!(
                "ZIP archive contains duplicate plugin filename `{final_name}`"
            ));
        }
        let dst_path = resolve_existing_ci_path(opts.plugins_dir, &final_name);
        let mut skip_existing_identical = false;
        if !opts.allow_overwrite && dst_path.exists() {
            let same_checksum = !single_candidate
                && std::fs::File::open(&dst_path)
                    .ok()
                    .and_then(|f| {
                        verify_myth2_plugin_reader(Box::new(f), &final_name, None, opts.max_bytes)
                            .ok()
                    })
                    .is_some_and(|existing| existing.checksum == verified.checksum);
            if same_checksum {
                skip_existing_identical = true;
            } else {
                return Err(format!(
                    "refused to overwrite existing plugin `{}`",
                    dst_path.display()
                ));
            }
        }
        planned.push((tmp_path, dst_path, verified, skip_existing_identical));
    }

    let mut installed = Vec::with_capacity(planned.len());
    let mut committed: Vec<CommittedZipTarget> = Vec::new();
    for (tmp_path, dst_path, verified, skip_existing_identical) in planned {
        if skip_existing_identical {
            let _ = std::fs::remove_file(&tmp_path);
        } else {
            let backup_path = if opts.allow_overwrite && dst_path.is_file() {
                let backup = next_staging_temp_path(opts.plugins_dir, "plugin-rollback");
                if let Err(err) = atomic_rename_staged(&dst_path, &backup) {
                    rollback_zip_targets(committed);
                    return Err(err);
                }
                Some(backup)
            } else {
                None
            };
            if let Err(err) = install_staged_target(&tmp_path, &dst_path, opts.allow_overwrite) {
                if let Some(backup) = backup_path {
                    let _ = atomic_rename_staged(&backup, &dst_path);
                }
                rollback_zip_targets(committed);
                return Err(err);
            }
            if let Some(backup) = backup_path {
                committed.push(CommittedZipTarget::Replaced {
                    dst: dst_path.clone(),
                    backup,
                });
            } else {
                committed.push(CommittedZipTarget::Created(dst_path.clone()));
            }
        }
        installed.push(VerifiedPluginInstall {
            verified,
            installed_path: dst_path,
        });
    }
    for action in committed {
        if let CommittedZipTarget::Replaced { backup, .. } = action {
            let _ = std::fs::remove_file(&backup);
        }
    }
    Ok(installed)
}

#[cfg(test)]
mod rollback_tests {
    use super::*;

    #[test]
    fn rollback_preserves_backup_when_restore_rename_fails() {
        let dir = std::env::temp_dir().join(format!(
            "mandrake-rollback-backup-preserve-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let backup = dir.join(".plugin-rollback.backup");
        std::fs::write(&backup, b"original-plugin-bytes").unwrap();
        let blocked_dst = dir.join("BlockedPlugin");
        std::fs::create_dir_all(&blocked_dst).unwrap();
        std::fs::write(blocked_dst.join("keep"), b"dir").unwrap();

        rollback_zip_targets(vec![CommittedZipTarget::Replaced {
            dst: blocked_dst,
            backup: backup.clone(),
        }]);

        assert!(
            backup.is_file(),
            "backup must not be deleted when restore rename fails"
        );
        assert_eq!(std::fs::read(&backup).unwrap(), b"original-plugin-bytes");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
