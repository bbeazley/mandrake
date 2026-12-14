#[cfg(not(target_arch = "wasm32"))]
use std::fs::OpenOptions;
#[cfg(not(target_arch = "wasm32"))]
use std::fs::{self, File};
#[cfg(not(target_arch = "wasm32"))]
use std::io::{Read, Write};
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::path::PathBuf;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

use mandrake_session::net::{DownloadProgress, Plugin};
use mandrake_tag::header::SBMonoHeader;
#[cfg(not(target_arch = "wasm32"))]
use tracing::{info, warn};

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
        Self::start_with_m3(base, host, plugins, dir, max_bytes, None)
    }

    pub(crate) fn start_with_m3(
        base: &str,
        host: &str,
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
            let _ = (host, &m3_ctx);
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
            let base = base.replace("{host}", host);
            std::thread::spawn(move || {
                let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
                let progress = |p| {
                    let _ = send.send(Message::Progress(p));
                };
                let result = download_all(
                    &base,
                    &plugins,
                    &dir,
                    max_bytes,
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

pub(crate) fn plain_file_name(name: &[u8]) -> Option<&str> {
    let name = std::str::from_utf8(name).ok()?;
    let plain = !name.is_empty()
        && name.len() <= 31
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.ends_with(' ')
        && !name.starts_with(' ')
        && !name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        });
    plain.then_some(name)
}

pub(crate) fn plugin_url(base: &str, checksum: u32) -> String {
    format!("{base}{checksum:08x}")
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn verify_myth2_plugin_bytes(
    bytes: &[u8],
    target_name: &str,
    checksum: u32,
    max_bytes: u64,
) -> Result<mandrake_tag::plugin_catalog::VerifiedMyth2Plugin, String> {
    if checksum == 0 || checksum == u32::MAX {
        return Err(format!("refused invalid plugin checksum 0x{checksum:08x}"));
    }
    if mandrake_common::plugin_registry::is_protected_stock_archive_name(target_name) {
        return Err(format!(
            "refused protected stock or patch archive `{target_name}`"
        ));
    }
    let len = bytes.len() as u64;
    if len > max_bytes {
        return Err(format!("{len} bytes, more than the cap of {max_bytes}"));
    }
    let mut cursor = std::io::Cursor::new(bytes);
    let h = SBMonoHeader::read(&mut cursor).map_err(|e| format!("no tag-file header: {e}"))?;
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
    mandrake_tag::plugin_catalog::verify_myth2_plugin_reader(
        Box::new(std::io::Cursor::new(bytes.to_vec())),
        target_name,
        Some(checksum),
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
        .map(|h| h.split(':').next().unwrap_or(h))
        .is_some_and(|h| h.eq_ignore_ascii_case(&parsed.host));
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
    use mandrake_common::plugin_registry::is_protected_stock_archive_name;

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
        let virtual_url =
            mandrake_rec::mac_roman::decode(mandrake_net::player_data::until_nul(&p.url));
        if mandrake_m3_in_m2::is_m3_virtual_url(&virtual_url) {
            return Err(
                "Myth III map pack downloads are only supported on desktop platforms.".to_owned(),
            );
        }
        let name = plain_file_name(&p.name).ok_or_else(|| {
            format!(
                "{:?} is not a plain file name",
                String::from_utf8_lossy(&p.name)
            )
        })?;
        if is_protected_stock_archive_name(name) {
            return Err(format!("refused protected stock or patch archive `{name}`"));
        }
        target_names.push(name.to_owned());
    }

    let mut sizes = Vec::with_capacity(plugins.len());
    for p in plugins {
        if cancel.load(Ordering::SeqCst) {
            return Err("cancelled".to_owned());
        }
        let url = plugin_url(&base, p.checksum);
        let size = crate::web::web_fetch::head_plugin(&url)
            .await
            .ok()
            .filter(|m| m.status == 200)
            .and_then(|m| m.content_length)
            .unwrap_or(0);
        if size > max_bytes {
            return Err(format!(
                "{}: {size} bytes exceeds cap of {max_bytes}",
                String::from_utf8_lossy(&p.name)
            ));
        }
        sizes.push(size);
    }

    let total: u64 = sizes.iter().sum();
    let mut before = 0u64;
    for (index, (p, name)) in plugins.iter().zip(&target_names).enumerate() {
        let vfs_path = format!("{dir_clean}/{name}");
        if mandrake_common::game_vfs().exists(&vfs_path) {
            let matches_existing = mandrake_common::game_vfs()
                .read_file(&vfs_path)
                .ok()
                .is_some_and(|existing| {
                    verify_myth2_plugin_bytes(&existing, name, p.checksum, max_bytes).is_ok()
                });
            if matches_existing {
                before = before.saturating_add(sizes[index]);
                continue;
            }
            return Err(format!(
                "refused to overwrite existing plugin file `{vfs_path}`"
            ));
        }
        let url = plugin_url(&base, p.checksum);
        let (meta, bytes) = crate::web::web_fetch::fetch_bytes_bounded(
            &url,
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
        if let Some(expected_sha) = &meta.sha256_header {
            let mut hasher = mandrake_common::report::Sha256::new();
            hasher.update(&bytes);
            let actual_sha = mandrake_common::report::hex_encode(&hasher.finalize());
            if !actual_sha.eq_ignore_ascii_case(expected_sha) {
                return Err(format!(
                    "{name}: SHA-256 mismatch (got {actual_sha}, expected {expected_sha})"
                ));
            }
        }
        verify_myth2_plugin_bytes(&bytes, name, p.checksum, max_bytes)?;
        let len = bytes.len() as u64;
        crate::web::insert_game_file(&vfs_path, bytes)?;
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
fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(15)))
        .timeout_recv_body(Some(Duration::from_secs(30)))
        .user_agent("mandrake")
        .build()
        .into()
}

#[cfg(not(target_arch = "wasm32"))]
fn content_length(r: &ureq::http::Response<ureq::Body>) -> Option<u64> {
    r.headers()
        .get("content-length")?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

#[cfg(not(target_arch = "wasm32"))]
fn check_expected_length(received: u64, len: u64, max_bytes: u64) -> Result<(), String> {
    let expected = received.saturating_add(len);
    if expected > max_bytes {
        return Err(format!(
            "{expected} bytes, more than the cap of {max_bytes}"
        ));
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
enum DownloadTarget {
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
    fn dir(&self) -> &Path {
        match self {
            Self::Myth2 { dir, .. } | Self::M3Pack { dir, .. } => dir,
        }
    }

    fn file_name(&self) -> &str {
        match self {
            Self::Myth2 { file_name, .. } | Self::M3Pack { file_name, .. } => file_name,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn download_all(
    base: &str,
    plugins: &[Plugin],
    dir: &Path,
    max_bytes: u64,
    m3_ctx: Option<&M3DownloadContext>,
    cancel: &AtomicBool,
    progress: &dyn Fn(DownloadProgress),
) -> Result<(), String> {
    let agent = agent();
    let mut targets = Vec::with_capacity(plugins.len());
    for p in plugins {
        let virtual_url =
            mandrake_rec::mac_roman::decode(mandrake_net::player_data::until_nul(&p.url));
        if mandrake_m3_in_m2::is_m3_virtual_url(&virtual_url) {
            let ctx = m3_ctx.ok_or_else(|| {
                "Myth III maps in Myth II is disabled; cannot download Myth III pack".to_owned()
            })?;
            let file_name =
                mandrake_m3_in_m2::m3_download_filename_for_url(&p.name, &virtual_url, p.checksum)
                    .ok_or_else(|| {
                        format!(
                            "{:?} is not a valid Myth III pack name",
                            String::from_utf8_lossy(&p.name)
                        )
                    })?;
            targets.push(DownloadTarget::M3Pack {
                dir: ctx.m3_maps_dir.clone(),
                file_name,
                virtual_url,
            });
        } else {
            let name = plain_file_name(&p.name).ok_or_else(|| {
                format!(
                    "{:?} is not a plain file name",
                    String::from_utf8_lossy(&p.name)
                )
            })?;
            targets.push(DownloadTarget::Myth2 {
                dir: dir.to_path_buf(),
                file_name: name.to_owned(),
            });
        }
    }
    for target in &targets {
        fs::create_dir_all(target.dir()).map_err(|e| format!("{}: {e}", target.dir().display()))?;
    }
    let mut sizes = Vec::new();
    for p in plugins {
        if cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        let size = agent
            .head(plugin_url(base, p.checksum))
            .call()
            .ok()
            .filter(|r| r.status() == 200)
            .and_then(|r| content_length(&r))
            .unwrap_or(0);
        if size > max_bytes {
            return Err(format!(
                "{}: {size} bytes, more than the cap of {max_bytes}",
                String::from_utf8_lossy(&p.name)
            ));
        }
        sizes.push(size);
    }
    let total: u64 = sizes.iter().sum();
    let mut before = 0;
    for (index, (p, target)) in plugins.iter().zip(&targets).enumerate() {
        let name = target.file_name();
        let target_dir = target.dir();
        let url = plugin_url(base, p.checksum);
        let part = target_dir.join(format!("{:08x}.part", p.checksum));
        info!("download: {name} from {url}");
        let report = |received: u64| {
            progress(DownloadProgress {
                index,
                received: before + received,
                total,
            })
        };
        report(0);
        let got = fetch(&agent, &url, &part, max_bytes, cancel, &report);
        let checked = got.and_then(|()| match target {
            DownloadTarget::Myth2 { file_name, .. } => {
                check_plugin_file(&part, file_name, p.checksum, max_bytes)
            }
            DownloadTarget::M3Pack { virtual_url, .. } => {
                let ctx = m3_ctx.expect("checked when resolving M3Pack target");
                mandrake_m3_in_m2::verify_m3_download_for_catalog(
                    &part,
                    virtual_url,
                    p.checksum,
                    max_bytes,
                    ctx.catalog.as_ref(),
                    ctx.base.as_ref(),
                    ctx.stock_mp_content_crc,
                )
            }
        });
        match checked {
            Ok(()) => {
                let to = target_dir.join(name);
                fs::rename(&part, &to).map_err(|e| format!("{}: {e}", to.display()))?;
                info!("download: {name} is in, {}", to.display());
            }
            Err(e) if cancel.load(Ordering::SeqCst) => return Err(e),
            Err(e) => {
                warn!("download: {name}: {e}; deleted");
                let _ = fs::remove_file(&part);
                return Err(format!("{name}: {e}"));
            }
        }
        before += sizes[index].max(fs::metadata(target_dir.join(name)).map_or(0, |m| m.len()));
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn fetch(
    agent: &ureq::Agent,
    url: &str,
    part: &Path,
    max_bytes: u64,
    cancel: &AtomicBool,
    report: &dyn Fn(u64),
) -> Result<(), String> {
    let have = fs::metadata(part).map_or(0, |m| m.len());
    let mut request = agent.get(url);
    if have > 0 {
        request = request.header("Range", format!("bytes={have}-"));
    }
    let mut response = request.call().map_err(|e| e.to_string())?;
    let (mut file, mut received) = match response.status().as_u16() {
        206 if have > 0 => {
            info!("download: resumed at {have} bytes");
            let f = OpenOptions::new()
                .append(true)
                .open(part)
                .map_err(|e| e.to_string())?;
            (f, have)
        }
        200 => (File::create(part).map_err(|e| e.to_string())?, 0),
        416 if have > 0 => return Ok(()),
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
        received += n as u64;
        if received > max_bytes {
            return Err(format!("more than the cap of {max_bytes} bytes"));
        }
        file.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
        report(received);
    }
    file.sync_all().map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_names_only() {
        for good in [
            "Creep MWC2020 v1.1",
            "JG's Tower Defense B12",
            "Patch 1.8.5 Maps",
        ] {
            assert_eq!(plain_file_name(good.as_bytes()), Some(good));
        }
        for bad in [
            "",
            ".",
            "..",
            "../x",
            "a/b",
            "a\\b",
            "/etc/passwd",
            "C:x",
            "x\0y",
            "x\ny",
            ".hidden",
            "trailing.",
            "a name that is longer than 31 bytes",
        ] {
            assert_eq!(plain_file_name(bad.as_bytes()), None, "{bad:?}");
        }
        assert_eq!(plain_file_name(b"\xff\xfe"), None);
    }

    #[test]
    fn the_host_of_a_join_address() {
        assert_eq!(host_of("myth.example:3453"), "myth.example");
        assert_eq!(host_of("127.0.0.1:3453"), "127.0.0.1");
        assert_eq!(host_of("[::1]:3453"), "[::1]");
        assert_eq!(host_of("myth.example"), "myth.example");
        assert_eq!(
            plugin_url("http://myth.example:8080/plugins/", 0x0bad_f00d),
            "http://myth.example:8080/plugins/0badf00d"
        );
    }

    #[test]
    fn check_expected_length_saturates_on_overflow() {
        assert!(check_expected_length(100, u64::MAX, 1 << 20).is_err());
        assert!(check_expected_length(u64::MAX, 1, 1 << 20).is_err());
        assert!(check_expected_length(512, 512, 1024).is_ok());
        assert!(check_expected_length(512, 513, 1024).is_err());
    }

    fn synthetic_monolith(kind: i16, name: &str, checksum: u32) -> Vec<u8> {
        let header = SBMonoHeader {
            r#type: kind,
            version: 1,
            name: mandrake_tag::encode_c_string(name),
            description: [0; 64],
            entry_tag_count: 0,
            tag_list_count: 1,
            checksum: checksum.to_be_bytes(),
            flags: 0,
            size: 0,
            header_checksum: [0; 4],
            padding: [0; 4],
            signature: SBMonoHeader::SIG_MTH2,
        };
        let tag = mandrake_tag::MonolithTag {
            header: mandrake_tag::SBTagHeader {
                identifier: 0,
                flags: 0,
                tag_type_idx: 0,
                name: mandrake_tag::encode_c_string("test"),
                tag_type: mandrake_common::FourCC(*b"stli"),
                tag_id: mandrake_common::FourCC(*b"test"),
                tag_data_offset: 0,
                tag_data_size: 0,
                user_data: 0,
                version: 1,
                destination: -1,
                owner_index: -1,
                signature: mandrake_tag::SBTagHeader::SIGNATURE,
            },
            data: b"payload".to_vec(),
        };
        mandrake_tag::write_monolith(&header, &[], &[tag]).unwrap()
    }

    #[test]
    fn browser_base_rewrites_same_origin_and_blocks_mixed_content() {
        assert_eq!(
            resolve_browser_plugin_base(
                "http://{host}:8080/plugins/",
                Some("play.example.com"),
                true
            )
            .unwrap(),
            "/plugins/"
        );
        assert_eq!(
            resolve_browser_plugin_base(
                "https://play.example.com:8443/api/plugins",
                Some("play.example.com"),
                true
            )
            .unwrap(),
            "/api/plugins/"
        );
        assert_eq!(
            resolve_browser_plugin_base("", Some("localhost:8080"), false).unwrap(),
            "/plugins/"
        );
        assert!(
            resolve_browser_plugin_base(
                "http://cdn.other.example/plugins/",
                Some("play.example.com"),
                true
            )
            .is_err()
        );
    }

    #[test]
    fn verify_myth2_plugin_bytes_and_disk_check_enforce_type_checksum_and_stock_guards() {
        let valid = synthetic_monolith(
            mandrake_tag::tag_files::TYPE_PLUGIN,
            "Custom Pack",
            0x1234_5678,
        );
        let verified =
            verify_myth2_plugin_bytes(&valid, "Custom Pack", 0x1234_5678, 1 << 20).unwrap();
        assert_eq!(verified.checksum, 0x1234_5678);

        assert!(
            verify_myth2_plugin_bytes(&valid, "Patch 1.5", 0x1234_5678, 1 << 20).is_err(),
            "protected patch name must be refused"
        );
        assert!(
            verify_myth2_plugin_bytes(&valid, "small install", 0x1234_5678, 1 << 20).is_err(),
            "protected stock foundation must be refused"
        );
        assert!(
            verify_myth2_plugin_bytes(&valid, "Custom Pack", 0xdead_beef, 1 << 20).is_err(),
            "checksum mismatch must fail"
        );
        assert!(verify_myth2_plugin_bytes(&valid, "Custom Pack", 0, 1 << 20).is_err());
        assert!(verify_myth2_plugin_bytes(&valid, "Custom Pack", u32::MAX, 1 << 20).is_err());

        let patch = synthetic_monolith(
            mandrake_tag::tag_files::TYPE_PATCH,
            "Custom Patch",
            0x2233_4455,
        );
        assert!(
            verify_myth2_plugin_bytes(&patch, "Custom Patch", 0x2233_4455, 1 << 20).is_err(),
            "non-plugin patch type must fail"
        );

        let dir = std::env::temp_dir().join(format!("m2-dl-check-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file_path = dir.join("Custom Pack");
        fs::write(&file_path, &valid).unwrap();
        check_plugin_file(&file_path, "Custom Pack", 0x1234_5678, 1 << 20).unwrap();
        assert!(
            check_plugin_file(&file_path, "Patch 1.8 Interface", 0x1234_5678, 1 << 20).is_err()
        );
        assert!(check_plugin_file(&file_path, "Custom Pack", 0x1111_1111, 1 << 20).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
