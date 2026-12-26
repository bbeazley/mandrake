#[cfg(not(target_arch = "wasm32"))]
mod http;

#[cfg(test)]
mod tests;

#[cfg(not(target_arch = "wasm32"))]
use std::fs::{self, File};
use std::net::SocketAddr;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::path::PathBuf;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use mandrake_session::net::{DownloadProgress, Plugin};
#[cfg(not(target_arch = "wasm32"))]
use mandrake_tag::header::SBMonoHeader;

#[cfg(not(target_arch = "wasm32"))]
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

enum Message {
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Progress(DownloadProgress),
    Done(Result<(), String>),
}

#[derive(Clone, Debug, Default)]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) struct M3DownloadContext {
    pub(crate) m3_maps_dir: PathBuf,
    pub(crate) base: Option<mandrake_m3_in_m2::M3BaseSource>,
    pub(crate) stock_mp_content_crc: Option<u32>,
    pub(crate) catalog: Option<mandrake_m3_in_m2::M3MapsetCatalog>,
}

pub(crate) struct Download {
    cancel: Arc<AtomicBool>,
    messages: mpsc::Receiver<Message>,
    done: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Polled {
    pub(crate) progress: Option<DownloadProgress>,
    pub(crate) done: Option<Result<(), String>>,
}

impl Download {
    #[allow(dead_code)]
    pub(crate) fn start(
        base: &str,
        host: &str,
        plugins: Vec<Plugin>,
        dir: PathBuf,
        max_bytes: u64,
    ) -> Download {
        Self::start_with_m3_and_peer(base, host, None, plugins, dir, max_bytes, None)
    }

    #[allow(dead_code)]
    pub(crate) fn start_with_m3(
        base: &str,
        host: &str,
        plugins: Vec<Plugin>,
        dir: PathBuf,
        max_bytes: u64,
        m3_ctx: Option<M3DownloadContext>,
    ) -> Download {
        Self::start_with_m3_and_peer(base, host, None, plugins, dir, max_bytes, m3_ctx)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_with_m3_and_peer(
        base: &str,
        host: &str,
        peer_addr: Option<SocketAddr>,
        plugins: Vec<Plugin>,
        dir: PathBuf,
        max_bytes: u64,
        m3_ctx: Option<M3DownloadContext>,
    ) -> Download {
        let cancel = Arc::new(AtomicBool::new(false));
        let (send, messages) = mpsc::channel();
        let flag = cancel.clone();
        #[cfg(target_arch = "wasm32")]
        {
            let raw_base = base.to_owned();
            let _ = (host, peer_addr, &m3_ctx);
            wasm_bindgen_futures::spawn_local(async move {
                let result =
                    download_all_browser(&raw_base, &plugins, &dir, max_bytes, &flag, &|p| {
                        let _ = send.send(Message::Progress(p));
                    })
                    .await;
                let _ = send.send(Message::Done(result));
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (allow_local_lan, allow_link_local) = download_ip_policy(peer_addr, host);
            let base = base.replace("{host}", host);
            std::thread::spawn(move || {
                let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
                let progress = |p| {
                    let _ = send.send(Message::Progress(p));
                };
                let result = http::download_all(
                    &base,
                    &plugins,
                    &dir,
                    max_bytes,
                    allow_local_lan,
                    allow_link_local,
                    m3_ctx.as_ref(),
                    &flag,
                    &progress,
                );
                let _ = send.send(Message::Done(result));
            });
        }
        Download {
            cancel,
            messages,
            done: false,
        }
    }

    pub(crate) fn poll(&mut self) -> Polled {
        let mut out = Polled::default();
        loop {
            match self.messages.try_recv() {
                Ok(Message::Progress(p)) => out.progress = Some(p),
                Ok(Message::Done(r)) => {
                    self.done = true;
                    out.done = Some(r);
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if !self.done {
                        self.done = true;
                        out.done = Some(Err("the download's thread ended".into()));
                    }
                    break;
                }
            }
        }
        out
    }

    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub(crate) fn host_of(address: &str) -> &str {
    let address = address.trim();
    if address.starts_with('[') {
        return address.find(']').map_or(address, |end| &address[..=end]);
    }
    match address.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => address,
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn download_ip_policy(peer_addr: Option<SocketAddr>, joined_host: &str) -> (bool, bool) {
    if let Some(addr) = peer_addr {
        let ip = addr.ip();
        return (
            mandrake_common::plugin_registry::is_loopback_or_lan_ip(ip),
            mandrake_common::plugin_registry::is_link_local_ip(ip),
        );
    }
    let norm = mandrake_common::plugin_registry::normalize_host(host_of(joined_host));
    if norm == "localhost" {
        return (true, false);
    }
    if let Ok(ip) = norm.parse::<std::net::IpAddr>() {
        return (
            mandrake_common::plugin_registry::is_loopback_or_lan_ip(ip),
            mandrake_common::plugin_registry::is_link_local_ip(ip),
        );
    }
    (false, false)
}

pub(crate) fn plain_file_name(name: &[u8]) -> Option<String> {
    if let Some(nul_idx) = name.iter().position(|&b| b == 0)
        && name[nul_idx..].iter().any(|&b| b != 0)
    {
        return None;
    }
    let raw = mandrake_net::player_data::until_nul(name);
    if raw.is_empty() || raw.len() > 31 || raw.iter().any(|&b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let decoded = mandrake_rec::mac_roman::decode(raw);
    let plain = !decoded.contains("..")
        && mandrake_common::plugin_registry::is_safe_plugin_filename(&decoded);
    plain.then_some(decoded)
}

pub(super) fn sanitize_download_plugin_name(name: &[u8]) -> Result<String, String> {
    let decoded_display =
        mandrake_rec::mac_roman::decode(mandrake_net::player_data::until_nul(name));
    let Some(plain) = plain_file_name(name) else {
        return Err(format!("{decoded_display:?} is not a plain file name"));
    };
    let clean = mandrake_common::plugin_registry::sanitize_peer_plugin_filename(&plain)
        .map_err(|e| e.to_string())?;
    if mandrake_common::plugin_registry::is_protected_stock_archive_name(&clean)
        || mandrake_tag::tag_files::REQUIRED_PATCHES
            .iter()
            .any(|rp| rp.eq_ignore_ascii_case(&clean))
    {
        return Err(format!(
            "refused protected stock or patch archive `{clean}`"
        ));
    }
    Ok(clean)
}

pub(crate) fn plugin_url(base: &str, checksum: u32) -> String {
    format!("{base}{checksum:08x}")
}

#[cfg(test)]
pub(crate) fn verify_myth2_plugin_bytes(
    bytes: &[u8],
    target_name: &str,
    checksum: u32,
    max_bytes: u64,
) -> Result<mandrake_tag::plugin_catalog::VerifiedMyth2Plugin, String> {
    crate::plugin_fetch::wasm::verify_myth2_plugin_bytes_type1(
        bytes,
        target_name,
        checksum,
        max_bytes,
    )
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn resolve_browser_plugin_base(
    raw_base: &str,
    site_host: Option<&str>,
    is_https: bool,
) -> Result<String, String> {
    let trimmed = raw_base.trim();
    if trimmed.is_empty() {
        return Ok("/plugins/".to_owned());
    }
    let ensure_slash = |s: &str| -> String {
        if s.ends_with('/') {
            s.to_owned()
        } else {
            format!("{s}/")
        }
    };
    if trimmed.starts_with('/') && !trimmed.starts_with("//") {
        return Ok(ensure_slash(trimmed));
    }
    let had_placeholder = trimmed.contains("{host}");
    let expanded = trimmed.replace("{host}", site_host.unwrap_or("localhost"));
    let parsed = mandrake_common::plugin_registry::parse_http_url(&expanded)
        .map_err(|e| format!("invalid plugin download URL `{trimmed}`: {e}"))?;
    let path_only = parsed
        .path_and_query
        .split(['?', '#'])
        .next()
        .unwrap_or("/");
    let same_host = site_host
        .map(host_of)
        .map(mandrake_common::plugin_registry::normalize_host)
        .is_some_and(|h| h == parsed.host);
    if had_placeholder || same_host {
        let rel = if path_only.starts_with("/api/plugins") {
            "/api/plugins/"
        } else if path_only.starts_with("/plugins") {
            "/plugins/"
        } else {
            path_only
        };
        return Ok(ensure_slash(rel));
    }
    if is_https && parsed.scheme != "https" {
        return Err(format!(
            "refused non-HTTPS cross-origin plugin download `{expanded}`"
        ));
    }
    Ok(ensure_slash(&expanded))
}

#[cfg(target_arch = "wasm32")]
async fn download_all_browser(
    raw_base: &str,
    plugins: &[Plugin],
    dir: &std::path::Path,
    max_bytes: u64,
    cancel: &AtomicBool,
    progress: &dyn Fn(DownloadProgress),
) -> Result<(), String> {
    let origin = crate::web::site_origin();
    let base = resolve_browser_plugin_base(
        raw_base,
        origin.as_ref().map(|o| o.host.as_str()),
        origin.as_ref().is_some_and(|o| o.is_https),
    )?;
    let dir_str = dir.to_string_lossy().replace('\\', "/");
    let dir_clean = dir_str.trim_end_matches('/');

    let mut target_names = Vec::with_capacity(plugins.len());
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
            return Err(
                "Myth III map pack downloads are only supported on desktop platforms.".to_owned(),
            );
        }
        let clean_name = sanitize_download_plugin_name(&p.name)?;
        target_names.push(clean_name);
    }

    let mut sizes = Vec::with_capacity(plugins.len());
    let mut already_present = Vec::with_capacity(plugins.len());
    for (p, name) in plugins.iter().zip(&target_names) {
        if cancel.load(Ordering::SeqCst) {
            return Err("cancelled".to_owned());
        }
        let (_, existing) = crate::plugin_fetch::wasm::check_existing_vfs_plugin(
            dir_clean, name, p.checksum, max_bytes,
        )?;
        if let Some(verified) = existing {
            sizes.push(verified.file_size);
            already_present.push(true);
            continue;
        }
        already_present.push(false);
        let url = plugin_url(&base, p.checksum);
        let meta = crate::web::web_fetch::head_plugin(&url).await?;
        if matches!(meta.status, 403 | 404 | 410) {
            return Err(format!("{name}: server returned HTTP {}", meta.status));
        }
        let size = (meta.status == 200)
            .then_some(meta.content_length)
            .flatten()
            .unwrap_or(0);
        if size > max_bytes {
            return Err(format!("{name}: {size} bytes exceeds cap of {max_bytes}"));
        }
        sizes.push(size);
    }

    let total: u64 = sizes.iter().fold(0u64, |acc, &s| acc.saturating_add(s));
    let mut before = 0u64;
    for (index, (p, name)) in plugins.iter().zip(&target_names).enumerate() {
        if already_present[index] {
            before = before.saturating_add(sizes[index]);
            continue;
        }
        let url = plugin_url(&base, p.checksum);
        let (_, len) = crate::plugin_fetch::wasm::fetch_and_install_browser_raw_plugin(
            &url,
            dir_clean,
            name,
            p.checksum,
            None,
            None,
            max_bytes,
            cancel,
            &mut |received, item_total| {
                progress(DownloadProgress {
                    index,
                    received: before.saturating_add(received),
                    total: total.max(before.saturating_add(item_total)),
                });
            },
        )
        .await?;
        before = before.saturating_add(sizes[index].max(len));
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn check_plugin_file(
    path: &Path,
    target_name: &str,
    checksum: u32,
    max_bytes: u64,
) -> Result<(), String> {
    if mandrake_common::plugin_registry::is_protected_stock_archive_name(target_name) {
        return Err(format!(
            "refused protected stock or patch archive `{target_name}`"
        ));
    }
    let len = fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > max_bytes {
        return Err(format!("{len} bytes, more than the cap of {max_bytes}"));
    }
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let h = SBMonoHeader::read(&mut f).map_err(|e| format!("no tag-file header: {e}"))?;
    if h.r#type != mandrake_tag::tag_files::TYPE_PLUGIN {
        return Err(format!("a file of type {}, not a plugin", h.r#type));
    }
    if h.signature != SBMonoHeader::SIG_DNG2 && h.signature != SBMonoHeader::SIG_MTH2 {
        return Err("no tag-file signature".into());
    }
    let theirs = u32::from_be_bytes(h.checksum);
    if theirs != checksum {
        return Err(format!(
            "checksum {theirs:08x}, the game's is {checksum:08x}"
        ));
    }
    if u64::from(h.size) != len {
        return Err(format!("{len} bytes, its header says {}", h.size));
    }
    let check_file = File::open(path).map_err(|e| e.to_string())?;
    let verified = mandrake_tag::plugin_catalog::verify_myth2_plugin_reader(
        Box::new(check_file),
        target_name,
        Some(checksum),
        max_bytes,
    )?;
    if verified.header_type != mandrake_tag::tag_files::TYPE_PLUGIN {
        return Err(format!(
            "a file of type {}, not a plugin",
            verified.header_type
        ));
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn part_etag_path(part: &Path) -> PathBuf {
    let mut os = part.as_os_str().to_os_string();
    os.push(".etag");
    PathBuf::from(os)
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn check_expected_length(received: u64, len: u64, max_bytes: u64) -> Result<(), String> {
    let expected = received.saturating_add(len);
    if expected > max_bytes {
        return Err(format!(
            "{expected} bytes, more than the cap of {max_bytes}"
        ));
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) enum DownloadTarget {
    Myth2 {
        dir: PathBuf,
        file_name: String,
    },
    M3Pack {
        dir: PathBuf,
        file_name: String,
        virtual_url: String,
    },
}

#[cfg(not(target_arch = "wasm32"))]
impl DownloadTarget {
    pub(super) fn dir(&self) -> &Path {
        match self {
            Self::Myth2 { dir, .. } | Self::M3Pack { dir, .. } => dir,
        }
    }

    pub(super) fn file_name(&self) -> &str {
        match self {
            Self::Myth2 { file_name, .. } | Self::M3Pack { file_name, .. } => file_name,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn verify_downloaded_target(
    target: &DownloadTarget,
    path: &Path,
    checksum: u32,
    max_bytes: u64,
    m3_ctx: Option<&M3DownloadContext>,
) -> Result<(), String> {
    match target {
        DownloadTarget::Myth2 { file_name, .. } => {
            check_plugin_file(path, file_name, checksum, max_bytes)
        }
        DownloadTarget::M3Pack { virtual_url, .. } => {
            let ctx = m3_ctx.ok_or_else(|| {
                "Myth III maps in Myth II is disabled; cannot verify Myth III pack".to_owned()
            })?;
            mandrake_m3_in_m2::verify_m3_download_for_catalog(
                path,
                virtual_url,
                checksum,
                max_bytes,
                ctx.catalog.as_ref(),
                ctx.base.as_ref(),
                ctx.stock_mp_content_crc,
            )
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn install_non_overwriting(part: &Path, dest: &Path) -> Result<(), String> {
    match fs::hard_link(part, dest) {
        Ok(()) => {
            let _ = fs::remove_file(part);
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Err(format!(
            "refused to overwrite existing plugin file `{}`",
            dest.display()
        )),
        Err(err) if err.kind() == std::io::ErrorKind::Unsupported => {
            if dest.exists() {
                return Err(format!(
                    "refused to overwrite existing plugin file `{}`",
                    dest.display()
                ));
            }
            fs::rename(part, dest).map_err(|e| format!("{}: {e}", dest.display()))
        }
        Err(err) => Err(format!("{}: {err}", dest.display())),
    }
}
