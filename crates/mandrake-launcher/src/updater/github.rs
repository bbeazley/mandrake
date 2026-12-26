use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::IpAddr;
use std::path::Path;
use std::time::{Duration, Instant};

use mandrake_common::plugin_registry::{
    ParsedUrl, is_disallowed_ssrf_ip, is_loopback_host, parse_http_url,
};
use mandrake_common::report::{Sha256, hex_encode};

use crate::net_http::{
    build_ssrf_safe_agent, call_get_with_validated_redirects, read_bounded_response,
};

use super::version::{ArchiveFormat, ReleaseTarget, SemVer};

pub const GITHUB_RELEASES_API_URL: &str =
    "https://api.github.com/repos/bbeazley/mandrake/releases/latest";
pub const GITHUB_RELEASES_PAGE_URL: &str = "https://github.com/bbeazley/mandrake/releases";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

const MAX_RELEASE_JSON_BYTES: u64 = 2 * 1024 * 1024;
const MAX_CHECKSUMS_BYTES: u64 = 1024 * 1024;
pub(super) const MAX_ARCHIVE_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
const MAX_GITHUB_REDIRECTS: usize = 10;

const ALLOWED_GITHUB_API_HOSTS: [&str; 1] = ["api.github.com"];
const ALLOWED_GITHUB_DOWNLOAD_HOSTS: [&str; 3] = [
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: SemVer,
    pub html_url: String,
    pub body: String,
    pub asset: Option<ReleaseAsset>,
    pub archive_format: Option<ArchiveFormat>,
    pub checksums_asset: Option<ReleaseAsset>,
}

pub(crate) fn is_loopback_http_url(raw: &str) -> bool {
    let Ok(parsed) = parse_http_url(raw) else {
        return false;
    };
    parsed.scheme == "http" && is_loopback_host(&parsed.host)
}

pub(crate) fn is_allowed_github_html_url(raw: &str) -> bool {
    let Ok(parsed) = parse_http_url(raw) else {
        return false;
    };
    if parsed.scheme == "https" {
        return parsed.host == "github.com";
    }
    #[cfg(test)]
    if is_loopback_http_url(raw) {
        return true;
    }
    false
}

pub(crate) fn is_allowed_github_download_url(raw: &str) -> bool {
    let Ok(parsed) = parse_http_url(raw) else {
        return false;
    };
    if parsed.scheme == "https" {
        return ALLOWED_GITHUB_DOWNLOAD_HOSTS.contains(&parsed.host.as_str());
    }
    #[cfg(test)]
    if is_loopback_http_url(raw) {
        return true;
    }
    false
}

pub(crate) fn validate_github_api_url(
    raw: &str,
    allow_loopback: bool,
) -> Result<ParsedUrl, String> {
    let parsed = parse_http_url(raw).map_err(|e| format!("Invalid GitHub API URL `{raw}`: {e}"))?;
    if allow_loopback && parsed.scheme == "http" && is_loopback_host(&parsed.host) {
        return Ok(parsed);
    }
    if parsed.scheme != "https" || !ALLOWED_GITHUB_API_HOSTS.contains(&parsed.host.as_str()) {
        return Err(format!("Refused untrusted GitHub API URL `{raw}`."));
    }
    if let Ok(ip) = parsed.host.parse::<IpAddr>()
        && is_disallowed_ssrf_ip(ip)
    {
        return Err(format!(
            "Refused GitHub API URL pointing to private or reserved IP `{ip}`."
        ));
    }
    Ok(parsed)
}

pub(crate) fn validate_github_download_url(
    raw: &str,
    allow_loopback: bool,
) -> Result<ParsedUrl, String> {
    let parsed =
        parse_http_url(raw).map_err(|e| format!("Invalid release download URL `{raw}`: {e}"))?;
    if allow_loopback && parsed.scheme == "http" && is_loopback_host(&parsed.host) {
        return Ok(parsed);
    }
    if parsed.scheme != "https" || !ALLOWED_GITHUB_DOWNLOAD_HOSTS.contains(&parsed.host.as_str()) {
        return Err(format!("Refused untrusted release download URL `{raw}`."));
    }
    if let Ok(ip) = parsed.host.parse::<IpAddr>()
        && is_disallowed_ssrf_ip(ip)
    {
        return Err(format!(
            "Refused release download URL pointing to private or reserved IP `{ip}`."
        ));
    }
    Ok(parsed)
}

pub fn parse_github_release(
    json_bytes: &[u8],
    target: ReleaseTarget,
) -> Result<ReleaseInfo, String> {
    let value: serde_json::Value = serde_json::from_slice(json_bytes)
        .map_err(|e| format!("Invalid GitHub release JSON: {e}"))?;

    let tag_name = value
        .get("tag_name")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "GitHub release response is missing tag_name.".to_owned())?
        .to_owned();

    let version = SemVer::parse(&tag_name)
        .ok_or_else(|| format!("Latest GitHub release tag `{tag_name}` is not a valid version."))?;

    let html_url = value
        .get("html_url")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|url| is_allowed_github_html_url(url))
        .unwrap_or(GITHUB_RELEASES_PAGE_URL)
        .to_owned();

    let body = value
        .get("body")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();

    let expected = target.expected_asset_name(&tag_name);
    let mut matched_asset = None;
    let mut matched_format = None;
    let mut checksums_asset = None;

    if let Some(assets) = value.get("assets").and_then(serde_json::Value::as_array) {
        for item in assets {
            let Some(name) = item.get("name").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let Some(download_url) = item
                .get("browser_download_url")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|url| is_allowed_github_download_url(url))
            else {
                continue;
            };
            let size = item
                .get("size")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);

            if let Some((expected_name, format)) = &expected
                && name == expected_name
            {
                matched_asset = Some(ReleaseAsset {
                    name: name.to_owned(),
                    download_url: download_url.to_owned(),
                    size,
                });
                matched_format = Some(*format);
            } else if name == "SHA256SUMS.txt" {
                checksums_asset = Some(ReleaseAsset {
                    name: name.to_owned(),
                    download_url: download_url.to_owned(),
                    size,
                });
            }
        }
    }

    Ok(ReleaseInfo {
        tag_name,
        version,
        html_url,
        body,
        asset: matched_asset,
        archive_format: matched_format,
        checksums_asset,
    })
}

pub fn lookup_sha256sum(text: &str, filename: &str) -> Option<String> {
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(ws_idx) = line.find(|c: char| c.is_ascii_whitespace()) else {
            continue;
        };
        let digest = &line[..ws_idx];
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let rest = line[ws_idx..].trim_start();
        let rest = rest.strip_prefix('*').unwrap_or(rest);
        let entry_name = rest.strip_prefix("./").unwrap_or(rest);
        if entry_name == filename {
            return Some(digest.to_ascii_lowercase());
        }
    }
    None
}

pub(crate) fn is_valid_sha256_hex(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn verify_sha256_hex(
    actual_hex: &str,
    expected_hex: &str,
    label: &str,
) -> Result<(), String> {
    let actual_norm = actual_hex.trim().to_ascii_lowercase();
    let expected_norm = expected_hex.trim().to_ascii_lowercase();
    if !is_valid_sha256_hex(&expected_norm) {
        return Err(format!("Invalid SHA-256 digest for `{label}`."));
    }
    if actual_norm != expected_norm {
        return Err(format!(
            "SHA-256 checksum mismatch for `{label}` (expected {expected_norm}, got {actual_norm})."
        ));
    }
    Ok(())
}

pub fn verify_sha256_digest(
    actual_hex: &str,
    expected_hex: &str,
    asset_name: &str,
) -> Result<(), String> {
    let actual_norm = actual_hex.trim().to_ascii_lowercase();
    let expected_norm = expected_hex.trim().to_ascii_lowercase();
    if !is_valid_sha256_hex(&expected_norm) {
        return Err(format!(
            "Invalid SHA-256 digest in SHA256SUMS.txt for `{asset_name}`."
        ));
    }
    if actual_norm != expected_norm {
        return Err(format!(
            "SHA-256 checksum mismatch for `{asset_name}` (expected {expected_norm}, got {actual_norm}). Update aborted."
        ));
    }
    Ok(())
}

pub fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let mut file = File::open(path)
        .map_err(|e| format!("Failed to open {} for hashing: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Failed to read {} for hashing: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

fn build_metadata_agent(allow_loopback_http: bool) -> ureq::Agent {
    let ua = format!("mandrake-launcher/{CURRENT_VERSION}");
    build_ssrf_safe_agent(
        allow_loopback_http,
        Duration::from_secs(10),
        Duration::from_secs(15),
        Duration::from_secs(20),
        &ua,
    )
}

fn build_download_agent(allow_loopback_http: bool) -> ureq::Agent {
    let ua = format!("mandrake-launcher/{CURRENT_VERSION}");
    build_ssrf_safe_agent(
        allow_loopback_http,
        Duration::from_secs(15),
        Duration::from_secs(30),
        Duration::from_secs(600),
        &ua,
    )
}

fn format_github_http_error(
    status: u16,
    headers: &ureq::http::HeaderMap,
    body: &[u8],
    context: &str,
) -> String {
    let api_msg = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v.get("message")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        });

    let rate_remaining = headers
        .get("x-ratelimit-remaining")
        .and_then(|v| v.to_str().ok())
        .map(str::trim);

    match status {
        403 | 429
            if rate_remaining == Some("0")
                || api_msg
                    .as_deref()
                    .is_some_and(|m| m.to_ascii_lowercase().contains("rate limit")) =>
        {
            "GitHub API rate limit reached. Try again later or download the update manually from GitHub Releases."
                .to_owned()
        }
        404 => format!("No published release found ({context}, HTTP 404)."),
        _ => match api_msg {
            Some(msg) if !msg.is_empty() => {
                format!("GitHub error during {context} (HTTP {status}): {msg}")
            }
            _ => format!("GitHub request failed during {context} (HTTP {status})."),
        },
    }
}

pub fn fetch_latest_release(target: ReleaseTarget) -> Result<ReleaseInfo, String> {
    let agent = build_metadata_agent(false);
    let mut resp = call_get_with_validated_redirects(
        &agent,
        GITHUB_RELEASES_API_URL,
        MAX_GITHUB_REDIRECTS,
        &[
            ("Accept", "application/vnd.github+json"),
            ("X-GitHub-Api-Version", "2022-11-28"),
        ],
        |u| validate_github_api_url(u, false),
    )
    .map_err(|e| format!("Could not reach GitHub Releases: {e}"))?;

    let status = resp.status().as_u16();
    let body = read_bounded_response(&mut resp, MAX_RELEASE_JSON_BYTES)?;
    if status != 200 {
        return Err(format_github_http_error(
            status,
            resp.headers(),
            &body,
            "release check",
        ));
    }

    parse_github_release(&body, target)
}

pub fn fetch_checksums_text(url: &str) -> Result<String, String> {
    if !is_allowed_github_download_url(url) {
        return Err(format!(
            "Refused untrusted SHA256SUMS.txt download URL `{url}`."
        ));
    }
    let allow_loopback = cfg!(test) && is_loopback_http_url(url);
    let agent = build_metadata_agent(allow_loopback);
    let mut resp = call_get_with_validated_redirects(&agent, url, MAX_GITHUB_REDIRECTS, &[], |u| {
        validate_github_download_url(u, allow_loopback)
    })
    .map_err(|e| format!("Failed to download SHA256SUMS.txt: {e}"))?;
    let status = resp.status().as_u16();
    let body = read_bounded_response(&mut resp, MAX_CHECKSUMS_BYTES)?;
    if status != 200 {
        return Err(format_github_http_error(
            status,
            resp.headers(),
            &body,
            "SHA256SUMS.txt download",
        ));
    }
    String::from_utf8(body).map_err(|e| format!("SHA256SUMS.txt is not valid UTF-8: {e}"))
}

pub fn download_file_with_sha256<F>(
    url: &str,
    dest_path: &Path,
    expected_size: Option<u64>,
    mut on_progress: F,
) -> Result<(u64, String), String>
where
    F: FnMut(u64, Option<u64>),
{
    if !is_allowed_github_download_url(url) {
        return Err(format!("Refused untrusted release download URL `{url}`."));
    }
    let allow_loopback = cfg!(test) && is_loopback_http_url(url);
    let agent = build_download_agent(allow_loopback);
    let mut resp = call_get_with_validated_redirects(&agent, url, MAX_GITHUB_REDIRECTS, &[], |u| {
        validate_github_download_url(u, allow_loopback)
    })
    .map_err(|e| format!("Failed to start release download: {e}"))?;

    let status = resp.status().as_u16();
    if status != 200 {
        let body = read_bounded_response(&mut resp, 32 * 1024).unwrap_or_default();
        return Err(format_github_http_error(
            status,
            resp.headers(),
            &body,
            "archive download",
        ));
    }

    let content_length = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .or(expected_size)
        .filter(|&n| n > 0);

    if let Some(total) = content_length
        && total > MAX_ARCHIVE_DOWNLOAD_BYTES
    {
        return Err(format!(
            "Release archive size ({total} bytes) exceeds maximum allowed limit."
        ));
    }

    let mut file = File::create(dest_path)
        .map_err(|e| format!("Failed to create temporary download file: {e}"))?;

    let mut reader = resp.body_mut().as_reader();
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut downloaded = 0u64;
    let mut last_report = Instant::now();
    on_progress(0, content_length);

    let result = (|| -> Result<(u64, String), String> {
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| format!("Error reading release archive stream: {e}"))?;
            if n == 0 {
                break;
            }
            downloaded = downloaded
                .checked_add(n as u64)
                .ok_or_else(|| "Download size overflow.".to_owned())?;
            if downloaded > MAX_ARCHIVE_DOWNLOAD_BYTES {
                return Err("Release archive exceeded maximum allowed download size.".to_owned());
            }
            file.write_all(&buf[..n])
                .map_err(|e| format!("Failed writing downloaded archive: {e}"))?;
            hasher.update(&buf[..n]);

            if last_report.elapsed() >= Duration::from_millis(60) {
                on_progress(downloaded, content_length);
                last_report = Instant::now();
            }
        }
        file.flush()
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("Failed to flush downloaded archive: {e}"))?;
        on_progress(downloaded, content_length.or(Some(downloaded)));
        Ok((downloaded, hex_encode(&hasher.finalize())))
    })();

    if result.is_err() {
        let _ = fs::remove_file(dest_path);
    }
    result
}
