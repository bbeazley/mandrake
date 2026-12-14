#[cfg(not(target_arch = "wasm32"))]
use std::fs;
#[cfg(not(target_arch = "wasm32"))]
use std::io::{Read, Write};
use std::path::Path;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
#[cfg(not(target_arch = "wasm32"))]
use std::time::{Duration, SystemTime};

use mandrake_common::plugin_registry::validate_fetch_url;
#[cfg(not(target_arch = "wasm32"))]
use mandrake_common::plugin_registry::{
    DEFAULT_PLUGIN_MAX_DOWNLOAD_BYTES, MAX_REGISTRY_MANIFEST_BYTES, PluginRegistryEntry,
    PluginRegistryManifest, RegistryMatchQuality, resolve_redirect_url,
    target_filename_for_raw_entry, validate_resolved_addrs,
};
use mandrake_session::plugin_fetch::{
    MissingPluginSpec, PluginFetchConfirmItem, PluginFetchEvent, PluginFetchSource,
};

#[cfg(not(target_arch = "wasm32"))]
const MAX_REDIRECTS: usize = 5;
#[cfg(not(target_arch = "wasm32"))]
const MANIFEST_CACHE_TTL_SECS: u64 = 15 * 60;

#[derive(Clone, Debug)]
pub(crate) struct FetchSecurityPolicy {
    pub(crate) allowed_hosts: Vec<String>,
    #[cfg(test)]
    pub(crate) allow_insecure_loopback_http: bool,
}

impl FetchSecurityPolicy {
    pub(crate) fn production(allowed_hosts: Vec<String>) -> Self {
        Self {
            allowed_hosts,
            #[cfg(test)]
            allow_insecure_loopback_http: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn for_loopback_tests(allowed_hosts: Vec<String>) -> Self {
        Self {
            allowed_hosts,
            allow_insecure_loopback_http: true,
        }
    }

    fn allow_insecure_loopback(&self) -> bool {
        #[cfg(test)]
        {
            self.allow_insecure_loopback_http
        }
        #[cfg(not(test))]
        {
            false
        }
    }

    pub(crate) fn validate_url(
        &self,
        url: &str,
    ) -> Result<mandrake_common::plugin_registry::ParsedUrl, String> {
        validate_fetch_url(url, &self.allowed_hosts, self.allow_insecure_loopback())
            .map_err(|e| e.to_string())
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub(crate) struct SsrfSafeResolver {
    pub(crate) inner: ureq::unversioned::resolver::DefaultResolver,
    pub(crate) allow_loopback: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl ureq::unversioned::resolver::Resolver for SsrfSafeResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        let addrs = self.inner.resolve(uri, config, timeout)?;
        let slice: Vec<std::net::SocketAddr> = addrs.iter().copied().collect();
        if let Err(reason) = validate_resolved_addrs(&slice, self.allow_loopback) {
            return Err(ureq::Error::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                reason,
            )));
        }
        Ok(addrs)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn build_fetch_agent(policy: &FetchSecurityPolicy, body_timeout_secs: u64) -> ureq::Agent {
    let allow_insecure = policy.allow_insecure_loopback();
    let config = ureq::Agent::config_builder()
        .https_only(!allow_insecure)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(15)))
        .timeout_recv_body(Some(Duration::from_secs(body_timeout_secs)))
        .user_agent("mandrake-plugin-fetch")
        .build();
    let resolver = SsrfSafeResolver {
        inner: ureq::unversioned::resolver::DefaultResolver::default(),
        allow_loopback: allow_insecure,
    };
    ureq::Agent::with_parts(
        config,
        ureq::unversioned::transport::DefaultConnector::default(),
        resolver,
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn http_get_with_redirects(
    agent: &ureq::Agent,
    initial_url: &str,
    policy: &FetchSecurityPolicy,
) -> Result<(String, ureq::http::Response<ureq::Body>), String> {
    let mut current_url = initial_url.trim().to_owned();
    for hop in 0..=MAX_REDIRECTS {
        let parsed = policy.validate_url(&current_url)?;
        let resp = agent
            .get(&current_url)
            .call()
            .map_err(|e| format!("HTTP request failed for {current_url}: {e}"))?;
        let status = resp.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if hop == MAX_REDIRECTS {
                return Err(format!(
                    "too many redirects (exceeded limit of {MAX_REDIRECTS}) starting from {initial_url}"
                ));
            }
            let location = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| format!("redirect HTTP {status} missing Location header"))?;
            let next_url = resolve_redirect_url(&parsed, location).map_err(|e| e.to_string())?;
            policy.validate_url(&next_url)?;
            current_url = next_url;
            continue;
        }
        if status != 200 {
            return Err(format!("server returned HTTP {status} for {current_url}"));
        }
        return Ok((current_url, resp));
    }
    Err(format!("too many redirects from {initial_url}"))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_bounded_bytes(
    mut resp: ureq::http::Response<ureq::Body>,
    max_bytes: u64,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<u8>, String> {
    if let Some(len) = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        && len > max_bytes
    {
        return Err(format!(
            "response size {len} bytes exceeds limit of {max_bytes}"
        ));
    }
    let mut reader = resp.body_mut().as_reader();
    let mut out = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            return Err("cancelled".to_owned());
        }
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("failed reading HTTP body: {e}"))?;
        if n == 0 {
            break;
        }
        let next_len = (out.len() as u64).saturating_add(n as u64);
        if next_len > max_bytes {
            return Err(format!("response exceeded limit of {max_bytes} bytes"));
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

#[cfg(not(target_arch = "wasm32"))]
fn read_cached_manifest_if_fresh(cache_path: &Path) -> Option<PluginRegistryManifest> {
    let meta = fs::metadata(cache_path).ok()?;
    let modified = meta.modified().ok()?;
    let age = SystemTime::now().duration_since(modified).ok()?;
    if age > Duration::from_secs(MANIFEST_CACHE_TTL_SECS) {
        return None;
    }
    let bytes = fs::read(cache_path).ok()?;
    mandrake_conf::parse_plugin_registry_manifest(&bytes).ok()
}

#[cfg(not(target_arch = "wasm32"))]
fn write_manifest_cache(cache_path: &Path, manifest: &PluginRegistryManifest) {
    let Ok(bytes) = manifest.to_json_vec() else {
        return;
    };
    let _ = mandrake_common::desktop::write_replacing(cache_path, &bytes);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn fetch_manifest_with_policy(
    registry_url: &str,
    cache_path: Option<&Path>,
    sidecar_path: Option<&Path>,
    policy: &FetchSecurityPolicy,
    force_refresh: bool,
) -> Result<PluginRegistryManifest, String> {
    let trimmed_url = registry_url.trim();
    if trimmed_url.is_empty() {
        if let Some(sidecar) = sidecar_path
            && sidecar.is_file()
        {
            let bytes = fs::read(sidecar).map_err(|e| format!("{}: {e}", sidecar.display()))?;
            return mandrake_conf::parse_plugin_registry_manifest(&bytes);
        }
        return Err(
            "No curated plugin registry URL is configured. Set [plugins] registry_url in mandrake.toml or pass --plugin-registry <URL>.".to_owned(),
        );
    }

    policy.validate_url(trimmed_url)?;
    if !force_refresh
        && let Some(cache) = cache_path
        && let Some(cached) = read_cached_manifest_if_fresh(cache)
    {
        return Ok(cached);
    }

    let agent = build_fetch_agent(policy, 20);
    let fetch_res = (|| -> Result<PluginRegistryManifest, String> {
        let (_final_url, resp) = http_get_with_redirects(&agent, trimmed_url, policy)?;
        let bytes = read_bounded_bytes(resp, MAX_REGISTRY_MANIFEST_BYTES as u64, None)?;
        let manifest = mandrake_conf::parse_plugin_registry_manifest(&bytes)?;
        if let Some(cache) = cache_path {
            write_manifest_cache(cache, &manifest);
        }
        Ok(manifest)
    })();

    if let Err(err) = &fetch_res
        && let Some(cache) = cache_path
        && cache.is_file()
        && let Ok(bytes) = fs::read(cache)
        && let Ok(stale) = mandrake_conf::parse_plugin_registry_manifest(&bytes)
    {
        tracing::warn!("plugin fetch: using cached manifest after fetch error: {err}");
        return Ok(stale);
    }
    fetch_res
}

#[cfg(not(target_arch = "wasm32"))]
fn to_confirm_item(
    spec: &MissingPluginSpec,
    entry: &PluginRegistryEntry,
    quality: RegistryMatchQuality,
    policy: &FetchSecurityPolicy,
) -> Result<PluginFetchConfirmItem, String> {
    policy.validate_url(&entry.url)?;
    let target_filename = target_filename_for_raw_entry(entry).map_err(|e| e.to_string())?;
    if mandrake_tag::tag_files::REQUIRED_PATCHES
        .iter()
        .any(|patch| patch.eq_ignore_ascii_case(target_filename.trim()))
    {
        return Err(format!(
            "refused protected patch target filename `{target_filename}`"
        ));
    }
    let warning = match quality {
        RegistryMatchQuality::NameOnlyChecksumMismatch {
            expected_checksum,
            registry_checksum,
        } => Some(format!(
            "Registry checksum 0x{registry_checksum:08x} differs from expected 0x{expected_checksum:08x}."
        )),
        RegistryMatchQuality::Exact | RegistryMatchQuality::ChecksumOnly => None,
    };
    let _ = spec;
    Ok(PluginFetchConfirmItem {
        plugin_name: entry.name.clone(),
        plugin_checksum: entry.checksum,
        source_url: entry.url.clone(),
        sha256: entry.sha256.clone(),
        size_bytes: entry.size_bytes,
        archive_kind: entry.archive_kind,
        checksum_mismatch_warning: warning,
        target_filename,
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct ResolvePluginsOutcome {
    pub(crate) items: Vec<PluginFetchConfirmItem>,
    pub(crate) unavailable: Vec<String>,
    pub(crate) error: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn resolve_missing_plugins_with_policy(
    registry_url: &str,
    cache_path: Option<&Path>,
    sidecar_path: Option<&Path>,
    plugins: &[MissingPluginSpec],
    policy: &FetchSecurityPolicy,
) -> Result<ResolvePluginsOutcome, String> {
    let manifest =
        fetch_manifest_with_policy(registry_url, cache_path, sidecar_path, policy, false)?;
    let mut items: Vec<PluginFetchConfirmItem> = Vec::new();
    let mut unavailable: Vec<String> = Vec::new();
    let mut first_entry_err: Option<String> = None;

    for spec in plugins {
        let name = spec.display_name();
        if let Some(found) = manifest.lookup(&name, spec.checksum) {
            match to_confirm_item(spec, found.entry, found.quality, policy) {
                Ok(item) => {
                    if !items.iter().any(|existing| {
                        existing.plugin_name.eq_ignore_ascii_case(&item.plugin_name)
                            && existing.plugin_checksum == item.plugin_checksum
                    }) {
                        items.push(item);
                    }
                }
                Err(err) => {
                    unavailable.push(name);
                    if first_entry_err.is_none() {
                        first_entry_err = Some(err);
                    }
                }
            }
        } else {
            unavailable.push(name);
        }
    }
    Ok(ResolvePluginsOutcome {
        items,
        unavailable,
        error: first_entry_err,
    })
}

#[cfg(not(target_arch = "wasm32"))]
struct StagingFileGuard(PathBuf);

#[cfg(not(target_arch = "wasm32"))]
impl Drop for StagingFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn create_staging_part_file(plugins_dir: &Path) -> Result<(StagingFileGuard, fs::File), String> {
    use std::sync::atomic::AtomicU64;
    static PART_SEQ: AtomicU64 = AtomicU64::new(0);
    fs::create_dir_all(plugins_dir).map_err(|e| format!("{}: {e}", plugins_dir.display()))?;
    let pid = std::process::id();
    loop {
        let seq = PART_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = plugins_dir.join(format!(".plugin-fetch-{pid}-{seq}.part"));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((StagingFileGuard(path), file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn download_and_install_item_with_policy(
    game_dir: &Path,
    item: &PluginFetchConfirmItem,
    max_bytes: u64,
    policy: &FetchSecurityPolicy,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<Vec<mandrake_tag::plugin_catalog::VerifiedPluginInstall>, String> {
    policy.validate_url(&item.source_url)?;
    if item.size_bytes > max_bytes {
        return Err(format!(
            "{}: declared size {} bytes exceeds cap of {max_bytes} bytes",
            item.plugin_name, item.size_bytes
        ));
    }

    let plugins_dir = game_dir.join("plugins");
    let (part_guard, mut part_file) = create_staging_part_file(&plugins_dir)?;

    let agent = build_fetch_agent(policy, 300);
    let (_final_url, mut resp) = http_get_with_redirects(&agent, &item.source_url, policy)?;
    let content_len = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    if let Some(len) = content_len
        && len > max_bytes
    {
        return Err(format!(
            "{}: response Content-Length {len} exceeds cap of {max_bytes} bytes",
            item.plugin_name
        ));
    }
    let expected_total = if item.size_bytes > 0 {
        item.size_bytes
    } else {
        content_len.unwrap_or(0)
    };
    on_progress(0, expected_total);

    let mut reader = resp.body_mut().as_reader();
    let mut buf = [0u8; 32 * 1024];
    let mut downloaded = 0u64;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err("cancelled".to_owned());
        }
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("failed downloading {}: {e}", item.plugin_name))?;
        if n == 0 {
            break;
        }
        downloaded = downloaded.saturating_add(n as u64);
        if downloaded > max_bytes {
            return Err(format!(
                "{}: downloaded stream exceeds cap of {max_bytes} bytes",
                item.plugin_name
            ));
        }
        part_file
            .write_all(&buf[..n])
            .map_err(|e| format!("failed writing staging file: {e}"))?;
        on_progress(downloaded, expected_total.max(downloaded));
    }
    part_file
        .sync_all()
        .map_err(|e| format!("failed flushing staging file: {e}"))?;
    drop(part_file);

    if item.size_bytes > 0 && downloaded != item.size_bytes {
        return Err(format!(
            "{}: downloaded size {downloaded} bytes does not match manifest size {} bytes",
            item.plugin_name, item.size_bytes
        ));
    }

    let expected_checksum = (item.plugin_checksum != 0).then_some(item.plugin_checksum);
    let (installed, _) = mandrake_tag::plugin_catalog::install_staged_myth2_download(
        &part_guard.0,
        &plugins_dir,
        item.archive_kind,
        &item.sha256,
        expected_checksum,
        &item.target_filename,
        max_bytes,
    )?;
    Ok(installed)
}

#[derive(Default)]
pub(crate) struct PluginFetchController {
    cancel: Option<Arc<AtomicBool>>,
    rx: Option<Receiver<PluginFetchEvent>>,
    refresh_rx: Option<Receiver<Result<String, String>>>,
}

impl PluginFetchController {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn cancel(&mut self) {
        if let Some(flag) = self.cancel.take() {
            flag.store(true, Ordering::SeqCst);
        }
        self.rx = None;
    }

    pub(crate) fn start_resolve(
        &mut self,
        args: &crate::args::Args,
        source: PluginFetchSource,
        explicit: bool,
        plugins: Vec<MissingPluginSpec>,
    ) {
        self.cancel();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel);
        self.rx = Some(rx);

        #[cfg(target_arch = "wasm32")]
        {
            let _ = (args, explicit, &plugins);
            let _ = tx.send(PluginFetchEvent::Resolved {
                source,
                explicit,
                items: Vec::new(),
                unavailable: plugins
                    .iter()
                    .map(MissingPluginSpec::display_name)
                    .collect(),
                error: Some(
                    "Automatic plugin downloads are only available on desktop platforms."
                        .to_owned(),
                ),
            });
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            let registry_url = args.plugins_settings.registry_url.clone();
            let allowed_hosts = args.plugins_settings.allowed_hosts.clone();
            let conf_path = args.conf.clone();
            let cache_path =
                crate::settings::plugin_registry_cache_path(conf_path.as_deref(), &registry_url);
            let sidecar_path = crate::settings::plugin_registry_sidecar_path(conf_path.as_deref());
            std::thread::spawn(move || {
                let policy = FetchSecurityPolicy::production(allowed_hosts);
                let event = match resolve_missing_plugins_with_policy(
                    &registry_url,
                    cache_path.as_deref(),
                    sidecar_path.as_deref(),
                    &plugins,
                    &policy,
                ) {
                    Ok(outcome) => PluginFetchEvent::Resolved {
                        source,
                        explicit,
                        items: outcome.items,
                        unavailable: outcome.unavailable,
                        error: outcome.error,
                    },
                    Err(err) => PluginFetchEvent::Resolved {
                        source,
                        explicit,
                        items: Vec::new(),
                        unavailable: plugins
                            .iter()
                            .map(MissingPluginSpec::display_name)
                            .collect(),
                        error: Some(err),
                    },
                };
                let _ = tx.send(event);
            });
        }
    }

    pub(crate) fn start_download(
        &mut self,
        args: &crate::args::Args,
        game_dir: &Path,
        source: PluginFetchSource,
        items: Vec<PluginFetchConfirmItem>,
    ) {
        self.cancel();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        self.cancel = Some(cancel);
        self.rx = Some(rx);

        #[cfg(target_arch = "wasm32")]
        {
            let _ = (args, game_dir, &items, worker_cancel);
            let _ = tx.send(PluginFetchEvent::Done {
                source,
                installed_plugins: Vec::new(),
                error: Some(
                    "Automatic plugin downloads are only available on desktop platforms."
                        .to_owned(),
                ),
            });
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            let game_dir = game_dir.to_path_buf();
            let allowed_hosts = args.plugins_settings.allowed_hosts.clone();
            let download_cap = crate::settings::download_settings()
                .max_bytes
                .clamp(1024 * 1024, DEFAULT_PLUGIN_MAX_DOWNLOAD_BYTES);
            std::thread::spawn(move || {
                let policy = FetchSecurityPolicy::production(allowed_hosts);
                let mut installed_names = Vec::new();
                let total_all: u64 = items.iter().map(|i| i.size_bytes).sum();
                let mut completed_bytes = 0u64;
                let mut result_err = None;

                for item in &items {
                    if worker_cancel.load(Ordering::SeqCst) {
                        result_err = Some("cancelled".to_owned());
                        break;
                    }
                    let item_name = item.plugin_name.clone();
                    let mut report = |done: u64, total: u64| {
                        let _ = tx.send(PluginFetchEvent::Progress {
                            plugin_name: item_name.clone(),
                            done_bytes: completed_bytes.saturating_add(done),
                            total_bytes: total_all.max(completed_bytes.saturating_add(total)),
                        });
                    };
                    match download_and_install_item_with_policy(
                        &game_dir,
                        item,
                        download_cap,
                        &policy,
                        &worker_cancel,
                        &mut report,
                    ) {
                        Ok(installed) => {
                            completed_bytes = completed_bytes.saturating_add(item.size_bytes);
                            for entry in installed {
                                installed_names.push(entry.verified.plugin_name);
                            }
                        }
                        Err(err) => {
                            result_err = Some(err);
                            break;
                        }
                    }
                }
                let _ = tx.send(PluginFetchEvent::Done {
                    source,
                    installed_plugins: installed_names,
                    error: result_err,
                });
            });
        }
    }

    pub(crate) fn poll(&mut self) -> Vec<PluginFetchEvent> {
        let mut events = Vec::new();
        let Some(rx) = &self.rx else {
            return events;
        };
        let mut clear = false;
        loop {
            match rx.try_recv() {
                Ok(ev) => {
                    if matches!(
                        ev,
                        PluginFetchEvent::Resolved { .. } | PluginFetchEvent::Done { .. }
                    ) {
                        clear = true;
                    }
                    events.push(ev);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    clear = true;
                    break;
                }
            }
        }
        if clear {
            self.rx = None;
            self.cancel = None;
        }
        events
    }

    pub(crate) fn start_registry_refresh(&mut self, args: &crate::args::Args) {
        let (tx, rx) = mpsc::channel();
        self.refresh_rx = Some(rx);
        #[cfg(target_arch = "wasm32")]
        {
            let _ = args;
            let _ = tx.send(Err(
                "Plugin registry refresh is only available on desktop platforms.".to_owned(),
            ));
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let registry_url = args.plugins_settings.registry_url.clone();
            let allowed_hosts = args.plugins_settings.allowed_hosts.clone();
            let conf_path = args.conf.clone();
            std::thread::spawn(move || {
                let policy = FetchSecurityPolicy::production(allowed_hosts);
                let res = refresh_registry_manifest_blocking(
                    &registry_url,
                    conf_path.as_deref(),
                    &policy,
                );
                let _ = tx.send(res);
            });
        }
    }

    pub(crate) fn poll_registry_refresh(&mut self) -> Option<Result<String, String>> {
        let rx = self.refresh_rx.as_ref()?;
        match rx.try_recv() {
            Ok(res) => {
                self.refresh_rx = None;
                Some(res)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.refresh_rx = None;
                Some(Err("registry refresh worker terminated".to_owned()))
            }
        }
    }
}

pub(crate) fn format_plugins_registry_status(
    cfg: &mandrake_conf::plugin_settings::PluginsSettings,
) -> String {
    let url = if cfg.registry_url.trim().is_empty() {
        "<unset>"
    } else {
        cfg.registry_url.trim()
    };
    let hosts = if cfg.allowed_hosts.is_empty() {
        "<none>".to_owned()
    } else {
        cfg.allowed_hosts.join(", ")
    };
    format!(
        "auto_fetch: {}, registry_url: {url}, allowed_hosts: [{hosts}]",
        if cfg.auto_fetch { "on" } else { "off" }
    )
}

pub(crate) enum RegistryCommandOutcome {
    Status(String),
    Updated(String),
    RefreshRequested,
}

pub(crate) fn apply_plugins_registry_args(
    cfg: &mut mandrake_conf::plugin_settings::PluginsSettings,
    save_path: Option<&Path>,
    args: &[String],
    allow_refresh: bool,
) -> Result<RegistryCommandOutcome, String> {
    let sub = args.first().map(|s| s.to_ascii_lowercase());
    match sub.as_deref() {
        None | Some("status") if args.len() <= 1 => Ok(RegistryCommandOutcome::Status(
            format_plugins_registry_status(cfg),
        )),
        Some("url") => {
            let Some(raw) = args.get(1) else {
                return Err("usage: plugins.registry url <https://...|clear>".to_owned());
            };
            if args.len() > 2 {
                return Err("usage: plugins.registry url <https://...|clear>".to_owned());
            }
            let trimmed = raw.trim();
            if trimmed.eq_ignore_ascii_case("clear") || trimmed.is_empty() {
                cfg.registry_url.clear();
            } else {
                let policy = FetchSecurityPolicy::production(cfg.allowed_hosts.clone());
                policy.validate_url(trimmed)?;
                cfg.registry_url = trimmed.to_owned();
            }
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(path) = save_path {
                mandrake_conf::plugin_settings::write_plugins_settings_file(path, cfg)?;
            }
            #[cfg(target_arch = "wasm32")]
            let _ = save_path;
            Ok(RegistryCommandOutcome::Updated(
                format_plugins_registry_status(cfg),
            ))
        }
        Some("auto") => {
            let Some(val) = args.get(1) else {
                return Err("usage: plugins.registry auto <on|off>".to_owned());
            };
            if args.len() > 2 {
                return Err("usage: plugins.registry auto <on|off>".to_owned());
            }
            cfg.auto_fetch = match val.trim().to_ascii_lowercase().as_str() {
                "on" | "true" | "1" => true,
                "off" | "false" | "0" => false,
                _ => return Err("usage: plugins.registry auto <on|off>".to_owned()),
            };
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(path) = save_path {
                mandrake_conf::plugin_settings::write_plugins_settings_file(path, cfg)?;
            }
            #[cfg(target_arch = "wasm32")]
            let _ = save_path;
            Ok(RegistryCommandOutcome::Updated(
                format_plugins_registry_status(cfg),
            ))
        }
        Some("refresh") if args.len() == 1 => {
            if !allow_refresh {
                return Err(
                    "plugins.registry refresh must be run from a menu or lobby; run `plugins.registry status|url|auto` here."
                        .to_owned(),
                );
            }
            Ok(RegistryCommandOutcome::RefreshRequested)
        }
        _ => Err("usage: plugins.registry [status|url <URL>|auto on|off|refresh]".to_owned()),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn refresh_registry_manifest_blocking(
    registry_url: &str,
    conf_path: Option<&Path>,
    policy: &FetchSecurityPolicy,
) -> Result<String, String> {
    let url = registry_url.trim();
    if url.is_empty() {
        return Err(
            "no plugin registry URL configured ([plugins] registry_url is empty)".to_owned(),
        );
    }
    let cache_path = crate::settings::plugin_registry_cache_path(conf_path, url);
    let sidecar_path = crate::settings::plugin_registry_sidecar_path(conf_path);
    if let Some(p) = &cache_path {
        let _ = fs::remove_file(p);
    }
    let manifest = fetch_manifest_with_policy(
        url,
        cache_path.as_deref(),
        sidecar_path.as_deref(),
        policy,
        true,
    )?;
    Ok(format!(
        "refreshed plugin registry ({} entries) from {url}",
        manifest.entries.len()
    ))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use mandrake_common::FourCC;
    use mandrake_common::plugin_registry::{ArchiveKind, RegistryError};
    use mandrake_common::report::{Sha256, hex_encode};
    use std::io::{BufRead, BufReader};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};
    use std::sync::atomic::AtomicU64;

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mandrake-plugin-fetch-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sha256_hex_bytes(data: &[u8]) -> String {
        let mut h = Sha256::new();
        h.update(data);
        hex_encode(&h.finalize())
    }

    fn synthetic_myth2_plugin(name: &str, checksum: u32) -> Vec<u8> {
        let header = mandrake_tag::SBMonoHeader {
            r#type: mandrake_tag::tag_files::TYPE_PLUGIN,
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
            signature: mandrake_tag::SBMonoHeader::SIG_MTH2,
        };
        let tag = mandrake_tag::MonolithTag {
            header: mandrake_tag::SBTagHeader {
                identifier: 0,
                flags: 0,
                tag_type_idx: 0,
                name: mandrake_tag::encode_c_string("test"),
                tag_type: FourCC(*b"stli"),
                tag_id: FourCC(*b"test"),
                tag_data_offset: 0,
                tag_data_size: 0,
                user_data: 0,
                version: 1,
                destination: -1,
                owner_index: -1,
                signature: mandrake_tag::SBTagHeader::SIGNATURE,
            },
            data: b"synthetic-data".to_vec(),
        };
        mandrake_tag::write_monolith(&header, &[], &[tag]).expect("write monolith")
    }

    fn crc32_ieee(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &byte in data {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xedb8_8320 & mask);
            }
        }
        !crc
    }

    fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for &(name, data) in entries {
            let local_off = out.len() as u32;
            let name_bytes = name.as_bytes();
            let crc = crc32_ieee(data);
            let len = data.len() as u32;

            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(data);

            cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            cd.extend_from_slice(&((3u16 << 8) | 20u16).to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&len.to_le_bytes());
            cd.extend_from_slice(&len.to_le_bytes());
            cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&((0o100644u32) << 16).to_le_bytes());
            cd.extend_from_slice(&local_off.to_le_bytes());
            cd.extend_from_slice(name_bytes);
        }
        let cd_off = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[derive(Clone)]
    struct MockRoute {
        path: String,
        status: u16,
        body: Vec<u8>,
        headers: Vec<(String, String)>,
        omit_content_length: bool,
    }

    fn spawn_mock_server(
        routes: Vec<MockRoute>,
        requests: usize,
    ) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let handle = std::thread::spawn(move || {
            for _ in 0..requests {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                let _ = reader.read_line(&mut req_line);
                loop {
                    let mut h = String::new();
                    match reader.read_line(&mut h) {
                        Ok(0) | Err(_) => break,
                        Ok(_) if h == "\r\n" || h == "\n" => break,
                        Ok(_) => {}
                    }
                }
                let path = req_line.split_whitespace().nth(1).unwrap_or("/");
                let route = routes
                    .iter()
                    .find(|r| r.path == path)
                    .cloned()
                    .unwrap_or(MockRoute {
                        path: "/404".to_owned(),
                        status: 404,
                        body: b"not found".to_vec(),
                        headers: Vec::new(),
                        omit_content_length: false,
                    });
                let mut head = format!("HTTP/1.1 {} Test\r\n", route.status);
                if !route.omit_content_length {
                    head.push_str(&format!("Content-Length: {}\r\n", route.body.len()));
                }
                for (k, v) in route.headers {
                    head.push_str(&format!("{k}: {v}\r\n"));
                }
                head.push_str("Connection: close\r\n\r\n");
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&route.body);
                let _ = stream.flush();
            }
        });
        (base, handle)
    }

    fn dir_entries(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn e2e_raw_plugin_happy_path_verifies_and_leaves_no_staging_files() {
        let dir = temp_dir("raw-ok");
        let game_dir = dir.join("game");
        let cache_path = dir.join("cache/reg.json");
        fs::create_dir_all(game_dir.join("plugins")).unwrap();

        let plug_bytes = synthetic_myth2_plugin("Desert Storm", 0x1122_3344);
        let plug_sha = sha256_hex_bytes(&plug_bytes);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let manifest_json = format!(
            r#"{{
  "schema_version": 1,
  "entries": [{{
    "name": "Desert Storm",
    "checksum": "0x11223344",
    "sha256": "{plug_sha}",
    "size_bytes": {},
    "url": "{base}/files/Desert%20Storm.plug",
    "archive_kind": "raw",
    "filename": "Desert Storm.plug"
  }}]
}}"#,
            plug_bytes.len()
        )
        .into_bytes();

        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let _ = reader.read_line(&mut line);
                loop {
                    let mut h = String::new();
                    match reader.read_line(&mut h) {
                        Ok(0) | Err(_) => break,
                        Ok(_) if h == "\r\n" || h == "\n" => break,
                        Ok(_) => {}
                    }
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/");
                let body = if path == "/registry.json" {
                    &manifest_json
                } else {
                    &plug_bytes
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(body).unwrap();
                stream.flush().unwrap();
            }
        });

        let policy = FetchSecurityPolicy::for_loopback_tests(vec!["127.0.0.1".to_owned()]);
        let specs = vec![MissingPluginSpec {
            name: b"Desert Storm".to_vec(),
            checksum: 0x1122_3344,
            url: Vec::new(),
        }];
        let ResolvePluginsOutcome {
            items,
            unavailable,
            error: err,
        } = resolve_missing_plugins_with_policy(
            &format!("{base}/registry.json"),
            Some(&cache_path),
            None,
            &specs,
            &policy,
        )
        .unwrap();
        assert!(unavailable.is_empty());
        assert!(err.is_none());
        assert_eq!(items.len(), 1);
        assert!(cache_path.is_file());

        let cancel = AtomicBool::new(false);
        let mut progress = Vec::new();
        let installed = download_and_install_item_with_policy(
            &game_dir,
            &items[0],
            4 * 1024 * 1024,
            &policy,
            &cancel,
            &mut |done, total| progress.push((done, total)),
        )
        .expect("raw plugin install");
        let _ = server.join();

        assert!(!progress.is_empty());
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].verified.plugin_name, "Desert Storm");
        assert_eq!(installed[0].verified.checksum, 0x1122_3344);
        assert_eq!(
            dir_entries(&game_dir.join("plugins")),
            vec!["Desert Storm.plug".to_owned()]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn e2e_zip_plugin_happy_path_ignores_readme_and_installs_verified_monolith() {
        let dir = temp_dir("zip-ok");
        let game_dir = dir.join("game");
        fs::create_dir_all(game_dir.join("plugins")).unwrap();

        let plug_bytes = synthetic_myth2_plugin("Winter Siege", 0xABCD_EF01);
        let zip_bytes = build_stored_zip(&[
            ("readme.txt", b"Thanks for downloading"),
            ("nested/Winter Siege.plug", &plug_bytes),
        ]);
        let zip_sha = sha256_hex_bytes(&zip_bytes);

        let (base, server) = spawn_mock_server(
            vec![MockRoute {
                path: "/pack.zip".to_owned(),
                status: 200,
                body: zip_bytes.clone(),
                headers: Vec::new(),
                omit_content_length: false,
            }],
            1,
        );

        let policy = FetchSecurityPolicy::for_loopback_tests(vec!["127.0.0.1".to_owned()]);
        let item = PluginFetchConfirmItem {
            plugin_name: "Winter Siege".to_owned(),
            plugin_checksum: 0xABCD_EF01,
            source_url: format!("{base}/pack.zip"),
            sha256: zip_sha,
            size_bytes: zip_bytes.len() as u64,
            archive_kind: ArchiveKind::Zip,
            checksum_mismatch_warning: None,
            target_filename: "Winter Siege.plug".to_owned(),
        };
        let cancel = AtomicBool::new(false);
        let installed = download_and_install_item_with_policy(
            &game_dir,
            &item,
            4 * 1024 * 1024,
            &policy,
            &cancel,
            &mut |_, _| {},
        )
        .expect("zip plugin install");
        let _ = server.join();

        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].verified.plugin_name, "Winter Siege");
        assert_eq!(
            dir_entries(&game_dir.join("plugins")),
            vec!["Winter Siege.plug".to_owned()]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn e2e_rejects_sha256_mismatch_myth_checksum_mismatch_and_zip_slip() {
        let dir = temp_dir("rejects");
        let game_dir = dir.join("game");
        fs::create_dir_all(game_dir.join("plugins")).unwrap();

        let valid_plug = synthetic_myth2_plugin("Real Plugin", 0x2233_4455);
        let valid_sha = sha256_hex_bytes(&valid_plug);

        let mut bad_bytes = valid_plug.clone();
        let last = bad_bytes.len() - 1;
        bad_bytes[last] ^= 0xff;

        let wrong_csum_plug = synthetic_myth2_plugin("Real Plugin", 0x9999_9999);
        let wrong_csum_sha = sha256_hex_bytes(&wrong_csum_plug);

        let slip_zip = build_stored_zip(&[("../../evil.plug", &valid_plug)]);
        let slip_sha = sha256_hex_bytes(&slip_zip);

        let (base, server) = spawn_mock_server(
            vec![
                MockRoute {
                    path: "/badsha.plug".to_owned(),
                    status: 200,
                    body: bad_bytes.clone(),
                    headers: Vec::new(),
                    omit_content_length: false,
                },
                MockRoute {
                    path: "/wrongcsum.plug".to_owned(),
                    status: 200,
                    body: wrong_csum_plug.clone(),
                    headers: Vec::new(),
                    omit_content_length: false,
                },
                MockRoute {
                    path: "/slip.zip".to_owned(),
                    status: 200,
                    body: slip_zip.clone(),
                    headers: Vec::new(),
                    omit_content_length: false,
                },
            ],
            3,
        );

        let policy = FetchSecurityPolicy::for_loopback_tests(vec!["127.0.0.1".to_owned()]);
        let cancel = AtomicBool::new(false);

        let err_sha = download_and_install_item_with_policy(
            &game_dir,
            &PluginFetchConfirmItem {
                plugin_name: "Bad Sha".to_owned(),
                plugin_checksum: 0x2233_4455,
                source_url: format!("{base}/badsha.plug"),
                sha256: valid_sha,
                size_bytes: bad_bytes.len() as u64,
                archive_kind: ArchiveKind::Raw,
                checksum_mismatch_warning: None,
                target_filename: "Bad Sha.plug".to_owned(),
            },
            4 * 1024 * 1024,
            &policy,
            &cancel,
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(err_sha.contains("SHA-256"), "{err_sha}");

        let err_csum = download_and_install_item_with_policy(
            &game_dir,
            &PluginFetchConfirmItem {
                plugin_name: "Wrong Csum".to_owned(),
                plugin_checksum: 0x2233_4455,
                source_url: format!("{base}/wrongcsum.plug"),
                sha256: wrong_csum_sha,
                size_bytes: wrong_csum_plug.len() as u64,
                archive_kind: ArchiveKind::Raw,
                checksum_mismatch_warning: None,
                target_filename: "Wrong Csum.plug".to_owned(),
            },
            4 * 1024 * 1024,
            &policy,
            &cancel,
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(err_csum.contains("checksum"), "{err_csum}");

        let err_slip = download_and_install_item_with_policy(
            &game_dir,
            &PluginFetchConfirmItem {
                plugin_name: "Slip".to_owned(),
                plugin_checksum: 0x2233_4455,
                source_url: format!("{base}/slip.zip"),
                sha256: slip_sha,
                size_bytes: slip_zip.len() as u64,
                archive_kind: ArchiveKind::Zip,
                checksum_mismatch_warning: None,
                target_filename: "Slip.plug".to_owned(),
            },
            4 * 1024 * 1024,
            &policy,
            &cancel,
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(!err_slip.is_empty());

        let _ = server.join();
        assert!(dir_entries(&game_dir.join("plugins")).is_empty());
        assert!(!dir.join("evil.plug").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn e2e_security_policy_rejects_non_https_host_redirects_ssrf_and_size_caps() {
        let prod = FetchSecurityPolicy::production(
            mandrake_common::plugin_registry::default_allowed_hosts(),
        );
        assert!(
            prod.validate_url("http://tain.totalcodex.net/a.plug")
                .unwrap_err()
                .contains("HTTPS")
        );
        assert!(
            prod.validate_url("https://untrusted.example.org/a.plug")
                .unwrap_err()
                .contains("allowed_hosts")
        );
        assert!(
            prod.validate_url("https://tain.totalcodex.net/a.plug")
                .is_ok()
        );

        for ip in [
            IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
            IpAddr::V4(Ipv4Addr::new(172, 16, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)),
            IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
            IpAddr::V6("fd00::1".parse().unwrap()),
        ] {
            assert_eq!(
                validate_resolved_addrs(&[SocketAddr::new(ip, 443)], false),
                Err(RegistryError::SsrfBlocked(ip.to_string()))
            );
        }

        let dir = temp_dir("cap-redirect");
        let game_dir = dir.join("game");
        fs::create_dir_all(game_dir.join("plugins")).unwrap();

        let oversize = vec![b'x'; 8192];
        let oversize_sha = sha256_hex_bytes(&oversize);
        let (base, server) = spawn_mock_server(
            vec![
                MockRoute {
                    path: "/redir".to_owned(),
                    status: 302,
                    body: Vec::new(),
                    headers: vec![(
                        "Location".to_owned(),
                        "https://evil.example.org/evil.plug".to_owned(),
                    )],
                    omit_content_length: false,
                },
                MockRoute {
                    path: "/stream_big.plug".to_owned(),
                    status: 200,
                    body: oversize.clone(),
                    headers: Vec::new(),
                    omit_content_length: true,
                },
            ],
            2,
        );

        let policy = FetchSecurityPolicy::for_loopback_tests(vec!["127.0.0.1".to_owned()]);
        let agent = build_fetch_agent(&policy, 5);
        let err_redir =
            http_get_with_redirects(&agent, &format!("{base}/redir"), &policy).unwrap_err();
        assert!(err_redir.contains("allowed_hosts"), "{err_redir}");

        let cancel = AtomicBool::new(false);
        let err_cap = download_and_install_item_with_policy(
            &game_dir,
            &PluginFetchConfirmItem {
                plugin_name: "Oversize".to_owned(),
                plugin_checksum: 0x1,
                source_url: format!("{base}/stream_big.plug"),
                sha256: oversize_sha,
                size_bytes: 0,
                archive_kind: ArchiveKind::Raw,
                checksum_mismatch_warning: None,
                target_filename: "Oversize.plug".to_owned(),
            },
            1024,
            &policy,
            &cancel,
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(err_cap.contains("cap"), "{err_cap}");

        let _ = server.join();
        assert!(dir_entries(&game_dir.join("plugins")).is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidecar_manifest_lookup_priority_and_console_registry_commands() {
        let dir = temp_dir("sidecar-cmd");
        let sidecar = dir.join("plugin-registry.toml");
        let plug_bytes = synthetic_myth2_plugin("Sidecar Mod", 0x5566_7788);
        let plug_sha = sha256_hex_bytes(&plug_bytes);

        fs::write(
            &sidecar,
            format!(
                r#"schema_version = 1

[[entries]]
name = "Sidecar Mod"
checksum = "0x55667788"
sha256 = "{plug_sha}"
size_bytes = {}
url = "https://github.com/example/sidecar.plug"
archive_kind = "raw"
"#,
                plug_bytes.len()
            ),
        )
        .unwrap();

        let policy = FetchSecurityPolicy::production(
            mandrake_common::plugin_registry::default_allowed_hosts(),
        );
        let ResolvePluginsOutcome {
            items,
            unavailable,
            error: err,
        } = resolve_missing_plugins_with_policy(
            "",
            None,
            Some(&sidecar),
            &[MissingPluginSpec {
                name: b"Different Displayed Name".to_vec(),
                checksum: 0x5566_7788,
                url: Vec::new(),
            }],
            &policy,
        )
        .unwrap();
        assert!(unavailable.is_empty());
        assert!(err.is_none());
        assert_eq!(items[0].plugin_name, "Sidecar Mod");
        assert!(items[0].checksum_mismatch_warning.is_none());

        let ResolvePluginsOutcome {
            items: warn_items, ..
        } = resolve_missing_plugins_with_policy(
            "",
            None,
            Some(&sidecar),
            &[MissingPluginSpec {
                name: b"sidecar mod".to_vec(),
                checksum: 0x0102_0304,
                url: Vec::new(),
            }],
            &policy,
        )
        .unwrap();
        assert!(
            warn_items[0]
                .checksum_mismatch_warning
                .as_deref()
                .is_some_and(|w| w.contains("differs"))
        );

        let toml_path = dir.join("mandrake.toml");
        fs::write(&toml_path, "[display]\nfog = \"on\"\n").unwrap();
        let mut cfg = mandrake_conf::plugin_settings::PluginsSettings::default();
        assert!(
            apply_plugins_registry_args(
                &mut cfg,
                Some(&toml_path),
                &[
                    "url".to_owned(),
                    "http://tain.totalcodex.net/r.json".to_owned()
                ],
                true
            )
            .is_err()
        );
        assert!(
            apply_plugins_registry_args(
                &mut cfg,
                Some(&toml_path),
                &[
                    "url".to_owned(),
                    "https://tain.totalcodex.net/r.json".to_owned()
                ],
                true
            )
            .is_ok()
        );
        assert!(
            apply_plugins_registry_args(
                &mut cfg,
                Some(&toml_path),
                &["auto".to_owned(), "off".to_owned()],
                true
            )
            .is_ok()
        );
        let saved_toml = fs::read_to_string(&toml_path).unwrap();
        assert!(saved_toml.contains("fog = \"on\""));
        let reread = mandrake_conf::plugin_settings::read_plugins_settings(&saved_toml);
        assert!(!reread.auto_fetch);
        assert_eq!(reread.registry_url, "https://tain.totalcodex.net/r.json");

        let _ = fs::remove_dir_all(&dir);
    }
}
