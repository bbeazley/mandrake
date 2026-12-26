use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use mandrake_session::net::{DownloadProgress, Plugin};
use tracing::{info, warn};

use super::{
    DownloadTarget, M3DownloadContext, check_expected_length, install_non_overwriting,
    part_etag_path, plugin_url, sanitize_download_plugin_name, verify_downloaded_target,
};

const MAX_DOWNLOAD_REDIRECTS: usize = 5;

#[derive(Debug)]
struct DownloadsSsrfResolver {
    inner: ureq::unversioned::resolver::DefaultResolver,
    allow_local_lan: bool,
    allow_link_local: bool,
}

impl ureq::unversioned::resolver::Resolver for DownloadsSsrfResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        let addrs = self.inner.resolve(uri, config, timeout)?;
        let slice: Vec<SocketAddr> = addrs.iter().copied().collect();
        if let Err(reason) = mandrake_common::plugin_registry::validate_resolved_download_addrs(
            &slice,
            self.allow_local_lan,
            self.allow_link_local,
        ) {
            return Err(ureq::Error::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                reason,
            )));
        }
        Ok(addrs)
    }
}

fn build_download_agent(allow_local_lan: bool, allow_link_local: bool) -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(15)))
        .timeout_recv_body(Some(Duration::from_secs(30)))
        .user_agent("mandrake")
        .build();
    let resolver = DownloadsSsrfResolver {
        inner: ureq::unversioned::resolver::DefaultResolver::default(),
        allow_local_lan,
        allow_link_local,
    };
    ureq::Agent::with_parts(
        config,
        ureq::unversioned::transport::DefaultConnector::default(),
        resolver,
    )
}

fn content_length(r: &ureq::http::Response<ureq::Body>) -> Option<u64> {
    r.headers()
        .get("content-length")?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn strong_etag(r: &ureq::http::Response<ureq::Body>) -> Option<String> {
    let raw = r.headers().get("etag")?.to_str().ok()?.trim();
    if raw.is_empty() || raw.starts_with("W/") || raw.starts_with("w/") {
        return None;
    }
    Some(raw.to_owned())
}

fn sha256_header(r: &ureq::http::Response<ureq::Body>) -> Result<Option<String>, String> {
    let Some(raw) = r.headers().get("x-plugin-sha256") else {
        return Ok(None);
    };
    let s = raw
        .to_str()
        .map_err(|_| "invalid non-ASCII X-Plugin-Sha256 header".to_owned())?
        .trim();
    if s.is_empty() {
        return Ok(None);
    }
    if !mandrake_common::plugin_registry::is_valid_sha256_hex(s) {
        return Err(format!("invalid X-Plugin-Sha256 header `{s}`"));
    }
    Ok(Some(s.to_ascii_lowercase()))
}

fn call_with_validated_redirects(
    initial_url: &str,
    allow_local_lan: bool,
    allow_link_local: bool,
    mut send: impl FnMut(&str) -> Result<ureq::http::Response<ureq::Body>, String>,
) -> Result<(String, ureq::http::Response<ureq::Body>), String> {
    let mut current_url = initial_url.trim().to_owned();
    for hop in 0..=MAX_DOWNLOAD_REDIRECTS {
        let parsed = mandrake_common::plugin_registry::validate_server_download_url(
            &current_url,
            allow_local_lan,
            allow_link_local,
        )
        .map_err(|e| e.to_string())?;
        let resp = send(&current_url)?;
        let status = resp.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if hop == MAX_DOWNLOAD_REDIRECTS {
                return Err(format!(
                    "too many redirects (limit {MAX_DOWNLOAD_REDIRECTS}) from {initial_url}"
                ));
            }
            let location = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| format!("redirect HTTP {status} missing Location header"))?;
            let next_url =
                mandrake_common::plugin_registry::resolve_redirect_url(&parsed, location)
                    .map_err(|e| e.to_string())?;
            let next_parsed = mandrake_common::plugin_registry::validate_server_download_url(
                &next_url,
                allow_local_lan,
                allow_link_local,
            )
            .map_err(|e| e.to_string())?;
            if parsed.scheme == "https" && next_parsed.scheme != "https" {
                return Err(format!("refused HTTPS downgrade redirect to `{next_url}`"));
            }
            current_url = next_url;
            continue;
        }
        return Ok((current_url, resp));
    }
    Err(format!("too many redirects from {initial_url}"))
}

#[derive(Default)]
struct RemoteHeadInfo {
    size: u64,
    etag: Option<String>,
    sha256: Option<String>,
    already_installed: bool,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn download_all(
    base: &str,
    plugins: &[Plugin],
    dir: &Path,
    max_bytes: u64,
    allow_local_lan: bool,
    allow_link_local: bool,
    m3_ctx: Option<&M3DownloadContext>,
    cancel: &AtomicBool,
    progress: &dyn Fn(DownloadProgress),
) -> Result<(), String> {
    let mut targets = Vec::with_capacity(plugins.len());
    for p in plugins {
        if p.checksum == 0 || p.checksum == u32::MAX {
            return Err(format!(
                "refused invalid plugin checksum 0x{:08x}",
                p.checksum
            ));
        }
        let virtual_url =
            mandrake_rec::mac_roman::decode(mandrake_net::player_data::until_nul(&p.url));
        if mandrake_m3_in_m2::is_m3_virtual_url(&virtual_url) {
            let ctx = m3_ctx.ok_or_else(|| {
                "Myth III maps in Myth II is disabled; cannot download Myth III pack".to_owned()
            })?;
            let decoded_name =
                mandrake_rec::mac_roman::decode(mandrake_net::player_data::until_nul(&p.name));
            let file_name =
                mandrake_m3_in_m2::m3_download_filename_for_url(&p.name, &virtual_url, p.checksum)
                    .ok_or_else(|| format!("{decoded_name:?} is not a valid Myth III pack name"))?;
            if mandrake_common::plugin_registry::is_protected_stock_archive_name(&file_name) {
                return Err(format!(
                    "refused protected stock or patch archive `{file_name}`"
                ));
            }
            targets.push(DownloadTarget::M3Pack {
                dir: ctx.m3_maps_dir.clone(),
                file_name,
                virtual_url,
            });
        } else {
            let clean_name = sanitize_download_plugin_name(&p.name)?;
            targets.push(DownloadTarget::Myth2 {
                dir: dir.to_path_buf(),
                file_name: clean_name,
            });
        }
    }

    let mut heads = Vec::with_capacity(plugins.len());
    let agent = build_download_agent(allow_local_lan, allow_link_local);
    for (p, target) in plugins.iter().zip(&targets) {
        if cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        let existing = mandrake_common::plugin_fetch_io::resolve_existing_ci_path(
            target.dir(),
            target.file_name(),
        );
        if existing.exists() {
            match verify_downloaded_target(target, &existing, p.checksum, max_bytes, m3_ctx) {
                Ok(()) => {
                    let len = fs::metadata(&existing).map_or(0, |m| m.len());
                    heads.push(RemoteHeadInfo {
                        size: len,
                        etag: None,
                        sha256: None,
                        already_installed: true,
                    });
                    continue;
                }
                Err(_) => {
                    return Err(format!(
                        "refused to overwrite existing plugin file `{}`",
                        existing.display()
                    ));
                }
            }
        }

        let url = plugin_url(base, p.checksum);
        let (_, head_resp) =
            call_with_validated_redirects(&url, allow_local_lan, allow_link_local, |u| {
                agent.head(u).call().map_err(|e| e.to_string())
            })
            .map_err(|e| format!("{}: {e}", target.file_name()))?;
        let status = head_resp.status().as_u16();
        if matches!(status, 403 | 404 | 410) {
            return Err(format!(
                "{}: the server answered {status}",
                target.file_name()
            ));
        }
        let (size, etag, sha256) = if status == 200 {
            (
                content_length(&head_resp).unwrap_or(0),
                strong_etag(&head_resp),
                sha256_header(&head_resp).map_err(|e| format!("{}: {e}", target.file_name()))?,
            )
        } else {
            (0, None, None)
        };
        if size > max_bytes {
            return Err(format!(
                "{}: {size} bytes, more than the cap of {max_bytes}",
                target.file_name()
            ));
        }
        heads.push(RemoteHeadInfo {
            size,
            etag,
            sha256,
            already_installed: false,
        });
    }

    for target in &targets {
        fs::create_dir_all(target.dir()).map_err(|e| format!("{}: {e}", target.dir().display()))?;
    }

    let total: u64 = heads
        .iter()
        .fold(0u64, |acc, hd| acc.saturating_add(hd.size));
    let mut before = 0u64;
    for (index, ((p, target), head_info)) in plugins.iter().zip(&targets).zip(&heads).enumerate() {
        if head_info.already_installed {
            before = before.saturating_add(head_info.size);
            continue;
        }
        let name = target.file_name();
        let target_dir = target.dir();
        let url = plugin_url(base, p.checksum);
        let part = target_dir.join(format!("{:08x}.part", p.checksum));
        let etag_file = part_etag_path(&part);
        info!("download: {name} from {url}");
        let report = |received: u64| {
            progress(DownloadProgress {
                index,
                received: before.saturating_add(received),
                total: total.max(before.saturating_add(received)),
            })
        };
        report(0);
        let got = fetch(
            &agent,
            &url,
            &part,
            &etag_file,
            head_info.etag.as_deref(),
            max_bytes,
            allow_local_lan,
            allow_link_local,
            cancel,
            &report,
        );
        let checked = got.and_then(|get_sha| {
            let expected_sha = get_sha.as_deref().or(head_info.sha256.as_deref());
            if let Some(expected) = expected_sha {
                let (_, actual) =
                    mandrake_tag::plugin_catalog::sha256_file_hex_bounded(&part, max_bytes)?;
                if !actual.eq_ignore_ascii_case(expected) {
                    return Err(format!(
                        "SHA-256 mismatch (got {actual}, expected {expected})"
                    ));
                }
            }
            verify_downloaded_target(target, &part, p.checksum, max_bytes, m3_ctx)
        });
        match checked {
            Ok(()) => {
                let to =
                    mandrake_common::plugin_fetch_io::resolve_existing_ci_path(target_dir, name);
                install_non_overwriting(&part, &to)?;
                let _ = fs::remove_file(&etag_file);
                info!("download: {name} is in, {}", to.display());
                let final_len = fs::metadata(&to).map_or(0, |m| m.len());
                before = before.saturating_add(head_info.size.max(final_len));
            }
            Err(e) if cancel.load(Ordering::SeqCst) => return Err(e),
            Err(e) => {
                warn!("download: {name}: {e}; deleted");
                let _ = fs::remove_file(&part);
                let _ = fs::remove_file(&etag_file);
                return Err(format!("{name}: {e}"));
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn fetch(
    agent: &ureq::Agent,
    url: &str,
    part: &Path,
    etag_file: &Path,
    head_etag: Option<&str>,
    max_bytes: u64,
    allow_local_lan: bool,
    allow_link_local: bool,
    cancel: &AtomicBool,
    report: &dyn Fn(u64),
) -> Result<Option<String>, String> {
    for attempt in 0..2 {
        let have = if attempt == 0 {
            fs::metadata(part).map_or(0, |m| m.len())
        } else {
            0
        };
        let stored_etag = if have > 0 {
            fs::read_to_string(etag_file)
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty() && !s.starts_with("W/") && !s.starts_with("w/"))
        } else {
            None
        };
        let resume_etag = stored_etag.filter(|saved| head_etag.is_none_or(|h| h == saved.as_str()));
        let resume_offset = if resume_etag.is_some() { have } else { 0 };
        if have > 0 && resume_offset == 0 {
            let _ = fs::remove_file(part);
            let _ = fs::remove_file(etag_file);
        }

        let (_, mut response) =
            call_with_validated_redirects(url, allow_local_lan, allow_link_local, |u| {
                let mut req = agent.get(u);
                if let Some(etag) = &resume_etag {
                    req = req
                        .header("Range", format!("bytes={resume_offset}-"))
                        .header("If-Range", etag.as_str());
                }
                req.call().map_err(|e| e.to_string())
            })?;

        let status = response.status().as_u16();
        let resp_etag = strong_etag(&response);
        let resp_sha = sha256_header(&response)?;

        let (mut file, mut received) = match status {
            206 if resume_offset > 0 => {
                if let (Some(expected_etag), Some(actual_etag)) =
                    (resume_etag.as_deref(), resp_etag.as_deref())
                    && expected_etag != actual_etag
                {
                    let _ = fs::remove_file(part);
                    let _ = fs::remove_file(etag_file);
                    if attempt == 0 {
                        continue;
                    }
                    return Err("ETag changed mid-download".to_owned());
                }
                info!("download: resumed at {resume_offset} bytes");
                let f = OpenOptions::new()
                    .append(true)
                    .open(part)
                    .map_err(|e| e.to_string())?;
                (f, resume_offset)
            }
            200 => {
                if let Some(etag) = resp_etag.as_deref().or(head_etag) {
                    let _ = fs::write(etag_file, etag.as_bytes());
                } else {
                    let _ = fs::remove_file(etag_file);
                }
                (File::create(part).map_err(|e| e.to_string())?, 0)
            }
            416 if resume_offset > 0 && attempt == 0 => {
                let _ = fs::remove_file(part);
                let _ = fs::remove_file(etag_file);
                continue;
            }
            s => return Err(format!("the server answered {s}")),
        };

        if let Some(len) = content_length(&response) {
            check_expected_length(received, len, max_bytes)?;
        }
        let mut body = response.body_mut().with_config().limit(u64::MAX).reader();
        let mut buffer = vec![0u8; 64 * 1024];
        report(received);
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err("cancelled".into());
            }
            let n = body.read(&mut buffer).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            received = received.saturating_add(n as u64);
            if received > max_bytes {
                return Err(format!("more than the cap of {max_bytes} bytes"));
            }
            file.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
            report(received);
        }
        file.sync_all().map_err(|e| e.to_string())?;
        return Ok(resp_sha);
    }
    Err("download failed after retry".to_owned())
}
