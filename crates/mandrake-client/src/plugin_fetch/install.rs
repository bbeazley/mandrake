use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use mandrake_common::plugin_fetch_io::{
    FetchUrlPolicy, StagingPartFile, resolve_existing_ci_path, stream_to_staging_file,
};
use mandrake_common::plugin_registry::{
    ArchiveKind, is_protected_stock_archive_name, sanitize_peer_plugin_filename,
};
use mandrake_session::plugin_fetch::PluginFetchConfirmItem;

use super::http::{build_fetch_agent, http_get_with_redirects};

pub(crate) fn download_and_install_m2pt_item(
    game_dir: &Path,
    item: &PluginFetchConfirmItem,
    max_bytes: u64,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<Vec<mandrake_tag::plugin_catalog::VerifiedPluginInstall>, String> {
    let Some((authority, url_checksum)) =
        mandrake_net::plugin_transfer::parse_m2pt_source_url(&item.source_url)
    else {
        return Err(format!("invalid peer plugin URL `{}`", item.source_url));
    };
    let addr: std::net::SocketAddr = authority
        .parse()
        .map_err(|e| format!("invalid peer socket address `{authority}`: {e}"))?;
    if item.plugin_checksum == 0
        || item.plugin_checksum == u32::MAX
        || item.plugin_checksum != url_checksum
    {
        return Err(format!(
            "refused mismatched peer checksum 0x{:08x}",
            item.plugin_checksum
        ));
    }
    if item.archive_kind != ArchiveKind::Raw {
        return Err("peer transfers only accept raw Myth II plugins".to_owned());
    }
    if is_protected_stock_archive_name(&item.target_filename)
        || is_protected_stock_archive_name(&item.plugin_name)
    {
        return Err(format!(
            "refused protected stock or patch archive `{}`",
            item.target_filename
        ));
    }
    let clean_target =
        sanitize_peer_plugin_filename(&item.target_filename).map_err(|e| format!("{e}"))?;
    if item.size_bytes == 0 || item.size_bytes > max_bytes {
        return Err(format!(
            "{}: declared size {} bytes exceeds cap of {max_bytes} bytes",
            item.plugin_name, item.size_bytes
        ));
    }
    let expected_sha = mandrake_net::plugin_transfer::parse_sha256_hex_bytes(&item.sha256)?;

    let plugins_dir = game_dir.join("plugins");
    let final_dest = resolve_existing_ci_path(&plugins_dir, &clean_target);
    if final_dest.exists() {
        return Err(format!(
            "refused to overwrite existing plugin `{}`",
            final_dest.display()
        ));
    }
    let (part_guard, mut part_file) = StagingPartFile::create(&plugins_dir, "plugin-fetch")?;
    on_progress(0, item.size_bytes);
    mandrake_net::plugin_transfer::fetch_peer_plugin_to_writer(
        addr,
        item.plugin_checksum,
        &expected_sha,
        item.size_bytes,
        max_bytes,
        mandrake_net::plugin_transfer::M2PT_HEADER_TIMEOUT,
        cancel,
        &mut part_file,
        on_progress,
    )
    .map_err(|e| format!("{}: {e}", item.plugin_name))?;
    part_file
        .sync_all()
        .map_err(|e| format!("failed flushing staging file: {e}"))?;
    drop(part_file);

    let check_file = fs::File::open(part_guard.path())
        .map_err(|e| format!("{}: {e}", part_guard.path().display()))?;
    let verified = mandrake_tag::plugin_catalog::verify_myth2_plugin_reader(
        Box::new(check_file),
        &clean_target,
        Some(item.plugin_checksum),
        max_bytes,
    )?;
    if verified.header_type != mandrake_tag::tag_files::TYPE_PLUGIN {
        return Err(format!(
            "refused non-plugin archive type {} from peer",
            verified.header_type
        ));
    }

    let (installed, _) = mandrake_tag::plugin_catalog::install_staged_myth2_download_with_options(
        &mandrake_tag::plugin_catalog::PluginInstallOptions {
            staged_path: part_guard.path(),
            plugins_dir: &plugins_dir,
            archive_kind: ArchiveKind::Raw,
            expected_sha256: &item.sha256,
            expected_checksum: Some(item.plugin_checksum),
            target_filename: &clean_target,
            max_bytes,
            allow_overwrite: false,
            require_plugin_type: true,
            only_expected_checksum_entry: false,
        },
    )?;
    Ok(installed)
}

pub(crate) fn download_and_install_item_with_policy(
    game_dir: &Path,
    item: &PluginFetchConfirmItem,
    max_bytes: u64,
    policy: &FetchUrlPolicy,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<Vec<mandrake_tag::plugin_catalog::VerifiedPluginInstall>, String> {
    if item.source_url.starts_with("m2pt://") {
        return download_and_install_m2pt_item(game_dir, item, max_bytes, cancel, on_progress);
    }
    policy.validate_url(&item.source_url)?;
    let is_checksum_only = item.sha256.trim().is_empty();
    if is_checksum_only && (item.plugin_checksum == 0 || item.plugin_checksum == u32::MAX) {
        return Err(
            "refused unverified plugin download without SHA-256 or expected checksum".to_owned(),
        );
    }
    if item.size_bytes > max_bytes {
        return Err(format!(
            "{}: declared size {} bytes exceeds cap of {max_bytes} bytes",
            item.plugin_name, item.size_bytes
        ));
    }

    let plugins_dir = game_dir.join("plugins");
    if !is_checksum_only
        && item.archive_kind == ArchiveKind::Raw
        && !item.target_filename.is_empty()
    {
        let existing_dest = resolve_existing_ci_path(&plugins_dir, &item.target_filename);
        if existing_dest.exists() {
            if let Ok(existing_file) = fs::File::open(&existing_dest)
                && let Ok(existing) = mandrake_tag::plugin_catalog::verify_myth2_plugin_reader(
                    Box::new(existing_file),
                    &item.target_filename,
                    None,
                    max_bytes,
                )
                && item.plugin_checksum != 0
                && existing.checksum != item.plugin_checksum
            {
                return Err(format!(
                    "refused to overwrite existing plugin `{}` (installed checksum 0x{:08x} differs from 0x{:08x})",
                    existing_dest.display(),
                    existing.checksum,
                    item.plugin_checksum
                ));
            }
            return Err(format!(
                "refused to overwrite existing plugin `{}`",
                existing_dest.display()
            ));
        }
    }

    let raw_fallback_target = if is_checksum_only {
        let candidate = if !item.target_filename.is_empty() {
            item.target_filename.as_str()
        } else {
            item.plugin_name.as_str()
        };
        let clean = sanitize_peer_plugin_filename(candidate)
            .unwrap_or_else(|_| format!("plugin-{:08x}", item.plugin_checksum));
        if is_protected_stock_archive_name(&clean)
            || mandrake_tag::tag_files::REQUIRED_PATCHES
                .iter()
                .any(|patch| patch.eq_ignore_ascii_case(clean.trim()))
        {
            return Err(format!(
                "refused protected stock or patch archive `{clean}`"
            ));
        }
        Some(clean)
    } else {
        None
    };

    let (part_guard, part_file) = StagingPartFile::create(&plugins_dir, "plugin-fetch")?;
    let effective_policy = if is_checksum_only {
        policy.clone().with_external_redirects(true)
    } else {
        policy.clone()
    };
    let agent = build_fetch_agent(&effective_policy, 300);
    let (_final_url, mut resp) =
        http_get_with_redirects(&agent, &item.source_url, &effective_policy)?;
    let content_len = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    let mut reader = resp.body_mut().as_reader();
    stream_to_staging_file(
        &mut reader,
        part_file,
        &item.plugin_name,
        content_len,
        item.size_bytes,
        max_bytes,
        Some(cancel),
        on_progress,
    )?;

    let (archive_kind, expected_sha256, target_filename) = if is_checksum_only {
        let mut magic = [0u8; 4];
        let is_zip = fs::File::open(part_guard.path())
            .and_then(|mut f| f.read_exact(&mut magic))
            .is_ok()
            && &magic == b"PK\x03\x04";
        let kind = if is_zip {
            ArchiveKind::Zip
        } else {
            ArchiveKind::Raw
        };
        let target = if is_zip {
            String::new()
        } else {
            raw_fallback_target.expect("checksum-only downloads validate raw fallback target")
        };
        let (_, actual_sha256) =
            mandrake_tag::plugin_catalog::sha256_file_hex_bounded(part_guard.path(), max_bytes)?;
        (kind, actual_sha256, target)
    } else {
        (
            item.archive_kind,
            item.sha256.clone(),
            item.target_filename.clone(),
        )
    };

    let expected_checksum = (item.plugin_checksum != 0).then_some(item.plugin_checksum);
    let (installed, _) = mandrake_tag::plugin_catalog::install_staged_myth2_download_with_options(
        &mandrake_tag::plugin_catalog::PluginInstallOptions {
            staged_path: part_guard.path(),
            plugins_dir: &plugins_dir,
            archive_kind,
            expected_sha256: &expected_sha256,
            expected_checksum,
            target_filename: &target_filename,
            max_bytes,
            allow_overwrite: false,
            require_plugin_type: true,
            only_expected_checksum_entry: is_checksum_only,
        },
    )?;
    Ok(installed)
}
