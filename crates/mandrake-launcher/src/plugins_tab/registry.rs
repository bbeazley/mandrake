use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use egui::{CornerRadius, Margin, RichText, Stroke, Vec2};
use mandrake_common::plugin_registry::{
    DEFAULT_PLUGIN_MAX_DOWNLOAD_BYTES, MAX_REGISTRY_MANIFEST_BYTES, PluginRegistryEntry,
    PluginRegistryManifest, resolve_redirect_url, target_filename_for_raw_entry,
    validate_fetch_url, validate_resolved_addrs,
};
use mandrake_conf::plugin_settings::{
    PluginsSettings, parse_plugin_registry_manifest, read_plugins_settings_file,
    write_plugins_settings_file,
};
use mandrake_tag::plugin_catalog::{
    Myth2PluginInfo, VerifiedPluginInstall, install_staged_myth2_download,
};

use super::widgets::pill_badge;
use super::{PluginsTabNotice, PluginsTabState};
use crate::format_bytes;
use crate::theme::LauncherPalette;

const MAX_REDIRECTS: usize = 5;

#[derive(Clone, Debug)]
pub(super) struct LauncherFetchPolicy {
    pub(super) allowed_hosts: Vec<String>,
    #[cfg(test)]
    pub(super) allow_insecure_loopback_http: bool,
}

impl LauncherFetchPolicy {
    pub(super) fn production(allowed_hosts: Vec<String>) -> Self {
        Self {
            allowed_hosts,
            #[cfg(test)]
            allow_insecure_loopback_http: false,
        }
    }

    #[cfg(test)]
    pub(super) fn for_loopback_tests(allowed_hosts: Vec<String>) -> Self {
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

    pub(super) fn validate_url(
        &self,
        url: &str,
    ) -> Result<mandrake_common::plugin_registry::ParsedUrl, String> {
        validate_fetch_url(url, &self.allowed_hosts, self.allow_insecure_loopback())
            .map_err(|e| e.to_string())
    }
}

#[derive(Debug)]
struct SsrfSafeResolver {
    inner: ureq::unversioned::resolver::DefaultResolver,
    allow_loopback: bool,
}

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

fn build_agent(policy: &LauncherFetchPolicy, body_timeout_secs: u64) -> ureq::Agent {
    let allow_insecure = policy.allow_insecure_loopback();
    let config = ureq::Agent::config_builder()
        .https_only(!allow_insecure)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(15)))
        .timeout_recv_body(Some(Duration::from_secs(body_timeout_secs)))
        .user_agent("mandrake-launcher-plugin-fetch")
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

fn http_get_with_redirects(
    agent: &ureq::Agent,
    initial_url: &str,
    policy: &LauncherFetchPolicy,
) -> Result<ureq::http::Response<ureq::Body>, String> {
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
                    "too many redirects (limit {MAX_REDIRECTS}) starting from {initial_url}"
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
        return Ok(resp);
    }
    Err(format!("too many redirects from {initial_url}"))
}

fn read_bounded(
    mut resp: ureq::http::Response<ureq::Body>,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    if let Some(len) = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        && len > max_bytes as u64
    {
        return Err(format!(
            "manifest response Content-Length {len} exceeds {max_bytes} bytes"
        ));
    }
    let mut reader = resp.body_mut().as_reader();
    let mut out = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("failed reading response body: {e}"))?;
        if n == 0 {
            break;
        }
        if out.len().saturating_add(n) > max_bytes {
            return Err(format!("manifest response exceeded {max_bytes} bytes"));
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

pub(super) fn fetch_registry_manifest_with_policy(
    registry_url: &str,
    policy: &LauncherFetchPolicy,
) -> Result<PluginRegistryManifest, String> {
    let trimmed = registry_url.trim();
    if trimmed.is_empty() {
        return Err("Enter a plugin registry URL first.".to_owned());
    }
    let agent = build_agent(policy, 20);
    let resp = http_get_with_redirects(&agent, trimmed, policy)?;
    let bytes = read_bounded(resp, MAX_REGISTRY_MANIFEST_BYTES)?;
    parse_plugin_registry_manifest(&bytes)
}

struct PartFileGuard(PathBuf);

impl Drop for PartFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub(super) fn download_and_install_entry_with_policy(
    game_dir: &Path,
    entry: &PluginRegistryEntry,
    max_bytes: u64,
    policy: &LauncherFetchPolicy,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<Vec<VerifiedPluginInstall>, String> {
    policy.validate_url(&entry.url)?;
    if entry.size_bytes > max_bytes {
        return Err(format!(
            "{}: declared size {} exceeds cap {}",
            entry.name,
            format_bytes(entry.size_bytes),
            format_bytes(max_bytes)
        ));
    }
    let target_filename = target_filename_for_raw_entry(entry).map_err(|e| e.to_string())?;
    let plugins_dir = game_dir.join("plugins");
    fs::create_dir_all(&plugins_dir).map_err(|e| format!("{}: {e}", plugins_dir.display()))?;

    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let pid = std::process::id();
    let (guard, mut part_file) = loop {
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let p = plugins_dir.join(format!(".launcher-fetch-{pid}-{seq}.part"));
        match fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(f) => break (PartFileGuard(p), f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", p.display())),
        }
    };

    let agent = build_agent(policy, 300);
    let mut resp = http_get_with_redirects(&agent, &entry.url, policy)?;
    let content_len = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    if let Some(len) = content_len
        && len > max_bytes
    {
        return Err(format!(
            "{}: Content-Length {} exceeds cap {}",
            entry.name,
            format_bytes(len),
            format_bytes(max_bytes)
        ));
    }
    let total_expected = if entry.size_bytes > 0 {
        entry.size_bytes
    } else {
        content_len.unwrap_or(0)
    };
    on_progress(0, total_expected);

    let mut reader = resp.body_mut().as_reader();
    let mut buf = [0u8; 32 * 1024];
    let mut downloaded = 0u64;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("failed downloading {}: {e}", entry.name))?;
        if n == 0 {
            break;
        }
        downloaded = downloaded.saturating_add(n as u64);
        if downloaded > max_bytes {
            return Err(format!(
                "{}: download exceeds cap {}",
                entry.name,
                format_bytes(max_bytes)
            ));
        }
        part_file
            .write_all(&buf[..n])
            .map_err(|e| format!("failed writing staging file: {e}"))?;
        on_progress(downloaded, total_expected.max(downloaded));
    }
    part_file
        .sync_all()
        .map_err(|e| format!("failed flushing staging file: {e}"))?;
    drop(part_file);

    if entry.size_bytes > 0 && downloaded != entry.size_bytes {
        return Err(format!(
            "{}: downloaded {downloaded} bytes, manifest expected {}",
            entry.name, entry.size_bytes
        ));
    }

    let expected_checksum = (entry.checksum != 0).then_some(entry.checksum);
    let (installed, _) = install_staged_myth2_download(
        &guard.0,
        &plugins_dir,
        entry.archive_kind,
        &entry.sha256,
        expected_checksum,
        &target_filename,
        max_bytes,
    )?;
    Ok(installed)
}

pub(super) enum RegistryInstallEvent {
    Progress { done: u64, total: u64 },
    Done(Result<Vec<VerifiedPluginInstall>, String>),
}

pub(super) struct PluginRegistryUiState {
    pub(super) settings: PluginsSettings,
    pub(super) registry_url_input: String,
    pub(super) manifest: Option<PluginRegistryManifest>,
    pub(super) expanded: bool,
    pub(super) fetch_rx: Option<Receiver<Result<PluginRegistryManifest, String>>>,
    pub(super) download_rx: Option<Receiver<RegistryInstallEvent>>,
    pub(super) downloading_name: Option<String>,
    pub(super) progress_bytes: (u64, u64),
}

impl PluginRegistryUiState {
    pub(super) fn load(config_dir: &Path) -> Self {
        let settings = read_plugins_settings_file(&config_dir.join("mandrake.toml"));
        let url_input = settings.registry_url.clone();
        Self {
            settings,
            registry_url_input: url_input,
            manifest: None,
            expanded: false,
            fetch_rx: None,
            download_rx: None,
            downloading_name: None,
            progress_bytes: (0, 0),
        }
    }

    pub(super) fn save(&self, config_dir: &Path, notice: &mut PluginsTabNotice) {
        let path = config_dir.join("mandrake.toml");
        if let Err(err) = write_plugins_settings_file(&path, &self.settings) {
            notice.error = Some(format!(
                "Failed to update [plugins] in mandrake.toml: {err}"
            ));
        }
    }

    pub(super) fn start_manifest_fetch(
        &mut self,
        ctx: Option<&egui::Context>,
        notice: &mut PluginsTabNotice,
    ) {
        let url = self.registry_url_input.trim().to_owned();
        if url.is_empty() {
            notice.error =
                Some("Enter a curated plugin registry URL before refreshing.".to_owned());
            return;
        }
        let policy = LauncherFetchPolicy::production(self.settings.allowed_hosts.clone());
        if let Err(err) = policy.validate_url(&url) {
            notice.error = Some(err);
            return;
        }
        self.settings.registry_url = url.clone();
        let (tx, rx) = mpsc::channel();
        self.fetch_rx = Some(rx);
        let repaint = ctx.cloned();
        std::thread::spawn(move || {
            let res = fetch_registry_manifest_with_policy(&url, &policy);
            let _ = tx.send(res);
            if let Some(c) = repaint {
                c.request_repaint();
            }
        });
    }

    pub(super) fn start_entry_install(
        &mut self,
        game_dir: &Path,
        entry: PluginRegistryEntry,
        ctx: Option<&egui::Context>,
        notice: &mut PluginsTabNotice,
    ) {
        if self.download_rx.is_some() {
            return;
        }
        let policy = LauncherFetchPolicy::production(self.settings.allowed_hosts.clone());
        if let Err(err) = policy.validate_url(&entry.url) {
            notice.error = Some(err);
            return;
        }
        self.downloading_name = Some(entry.name.clone());
        self.progress_bytes = (0, entry.size_bytes);
        let (tx, rx) = mpsc::channel();
        self.download_rx = Some(rx);
        let dir = game_dir.to_path_buf();
        let repaint = ctx.cloned();
        std::thread::spawn(move || {
            let mut progress = |done: u64, total: u64| {
                let _ = tx.send(RegistryInstallEvent::Progress { done, total });
                if let Some(c) = &repaint {
                    c.request_repaint();
                }
            };
            let res = download_and_install_entry_with_policy(
                &dir,
                &entry,
                DEFAULT_PLUGIN_MAX_DOWNLOAD_BYTES,
                &policy,
                &mut progress,
            );
            let _ = tx.send(RegistryInstallEvent::Done(res));
            if let Some(c) = &repaint {
                c.request_repaint();
            }
        });
    }

    pub(super) fn poll(&mut self, ctx: &egui::Context, notice: &mut PluginsTabNotice) -> bool {
        let mut catalog_changed = false;
        if let Some(rx) = &self.fetch_rx {
            match rx.try_recv() {
                Ok(Ok(manifest)) => {
                    self.fetch_rx = None;
                    let count = manifest.entries.len();
                    self.manifest = Some(manifest);
                    self.expanded = true;
                    notice.status = Some(format!("Loaded plugin registry ({count} entries)."));
                }
                Ok(Err(err)) => {
                    self.fetch_rx = None;
                    notice.error = Some(err);
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint();
                }
                Err(TryRecvError::Disconnected) => {
                    self.fetch_rx = None;
                    notice.error = Some("Registry fetch worker stopped unexpectedly.".to_owned());
                }
            }
        }

        if let Some(rx) = &self.download_rx {
            loop {
                match rx.try_recv() {
                    Ok(RegistryInstallEvent::Progress { done, total }) => {
                        self.progress_bytes = (done, total);
                    }
                    Ok(RegistryInstallEvent::Done(Ok(installed))) => {
                        self.download_rx = None;
                        self.downloading_name = None;
                        self.progress_bytes = (0, 0);
                        catalog_changed = true;
                        notice.catalog_changed = true;
                        let n = installed.len();
                        notice.status = Some(if n == 1 {
                            format!(
                                "Installed `{}` into plugins/.",
                                installed[0].verified.plugin_name
                            )
                        } else {
                            format!("Installed {n} plugins into plugins/.")
                        });
                        break;
                    }
                    Ok(RegistryInstallEvent::Done(Err(err))) => {
                        self.download_rx = None;
                        self.downloading_name = None;
                        self.progress_bytes = (0, 0);
                        notice.error = Some(err);
                        break;
                    }
                    Err(TryRecvError::Empty) => {
                        ctx.request_repaint();
                        break;
                    }
                    Err(TryRecvError::Disconnected) => {
                        self.download_rx = None;
                        self.downloading_name = None;
                        self.progress_bytes = (0, 0);
                        notice.error =
                            Some("Plugin download worker stopped unexpectedly.".to_owned());
                        break;
                    }
                }
            }
        }
        catalog_changed
    }
}

impl PluginsTabState {
    pub(super) fn render_myth2_registry_panel(
        &mut self,
        ui: &mut egui::Ui,
        config_dir: &Path,
        m2_dir: Option<&Path>,
        plugins: &[Myth2PluginInfo],
        notice: &mut PluginsTabNotice,
    ) {
        let palette = LauncherPalette::for_ui(ui);
        let search_query = self.search.trim().to_ascii_lowercase();

        egui::Frame::group(ui.style())
            .fill(palette.card_bg)
            .stroke(Stroke::new(1.0, palette.card_border))
            .inner_margin(Margin::symmetric(12, 8))
            .corner_radius(CornerRadius::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    let mut auto_fetch = self.registry.settings.auto_fetch;
                    if ui
                        .checkbox(
                            &mut auto_fetch,
                            "Auto-fetch missing plugins (with confirmation)",
                        )
                        .on_hover_text(
                            "When enabled ([plugins] auto_fetch = true), Myth II prompts to fetch missing plugins for saved films and multiplayer games.",
                        )
                        .changed()
                    {
                        self.registry.settings.auto_fetch = auto_fetch;
                        self.registry.save(config_dir, notice);
                        if notice.error.is_none() {
                            notice.status = Some(format!(
                                "Updated [plugins] auto_fetch = {} in mandrake.toml.",
                                auto_fetch
                            ));
                        }
                    }

                    ui.separator();

                    let mut peer_uploads = self.registry.settings.allow_peer_uploads;
                    if ui
                        .checkbox(&mut peer_uploads, "Share lobby plugins with peers")
                        .on_hover_text(
                            "When enabled ([plugins] allow_peer_uploads = true), hosting a Myth II multiplayer game allows joining Mandrake peers to download active third-party lobby plugins directly from you.",
                        )
                        .changed()
                    {
                        self.registry.settings.allow_peer_uploads = peer_uploads;
                        self.registry.save(config_dir, notice);
                        if notice.error.is_none() {
                            notice.status = Some(format!(
                                "Updated [plugins] allow_peer_uploads = {} in mandrake.toml.",
                                peer_uploads
                            ));
                        }
                    }

                    ui.separator();

                    let toggle_label = if self.registry.expanded {
                        "Hide Registry Browser"
                    } else {
                        "Browse Registry..."
                    };
                    if ui.button(toggle_label).clicked() {
                        self.registry.expanded = !self.registry.expanded;
                    }

                    if let Some(name) = &self.registry.downloading_name {
                        let (done, total) = self.registry.progress_bytes;
                        ui.spinner();
                        let label = if total > 0 {
                            format!(
                                "Downloading {name} ({}/{})",
                                format_bytes(done),
                                format_bytes(total)
                            )
                        } else {
                            format!("Downloading {name} ({})", format_bytes(done))
                        };
                        ui.label(RichText::new(label).small().color(palette.accent_text));
                    }
                });

                if self.registry.expanded {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Registry URL:")
                                .small()
                                .strong()
                                .color(palette.secondary_text),
                        );
                        let resp = ui.add_sized(
                            Vec2::new((ui.available_width() - 210.0).max(180.0), 22.0),
                            egui::TextEdit::singleline(&mut self.registry.registry_url_input)
                                .hint_text("https://.../registry.json"),
                        );
                        let enter_save =
                            resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if ui.button("Save").clicked() || enter_save {
                            let url = self.registry.registry_url_input.trim().to_owned();
                            if !url.is_empty()
                                && let Err(err) = LauncherFetchPolicy::production(
                                    self.registry.settings.allowed_hosts.clone(),
                                )
                                .validate_url(&url)
                            {
                                notice.error = Some(err);
                            } else {
                                self.registry.settings.registry_url = url;
                                self.registry.save(config_dir, notice);
                                if notice.error.is_none() {
                                    notice.status = Some(
                                        "Saved [plugins] registry_url in mandrake.toml.".to_owned(),
                                    );
                                }
                            }
                        }

                        let busy = self.registry.fetch_rx.is_some();
                        if ui
                            .add_enabled(!busy, egui::Button::new("Fetch"))
                            .clicked()
                        {
                            self.registry.save(config_dir, notice);
                            let ctx = ui.ctx().clone();
                            self.registry.start_manifest_fetch(Some(&ctx), notice);
                        }
                        if busy {
                            ui.spinner();
                        }
                    });

                    ui.label(
                        RichText::new(format!(
                            "Allowed HTTPS hosts: {}",
                            self.registry.settings.allowed_hosts.join(", ")
                        ))
                        .small()
                        .color(palette.muted_text),
                    );

                    if let Some(manifest) = &self.registry.manifest {
                        let matching: Vec<PluginRegistryEntry> = manifest
                            .entries
                            .iter()
                            .filter(|e| {
                                search_query.is_empty()
                                    || e.name.to_ascii_lowercase().contains(&search_query)
                                    || e.description
                                        .as_deref()
                                        .is_some_and(|d| d.to_ascii_lowercase().contains(&search_query))
                            })
                            .cloned()
                            .collect();
                        ui.add_space(4.0);
                        if matching.is_empty() {
                            ui.label(
                                RichText::new("No curated registry entries match the current search.")
                                    .italics()
                                    .small()
                                    .color(palette.muted_text),
                            );
                        } else {
                            let mut install_req: Option<PluginRegistryEntry> = None;
                            egui::ScrollArea::vertical()
                                .id_salt("myth2_registry_entries")
                                .max_height(150.0)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    for entry in matching {
                                        let installed_exact = plugins.iter().any(|p| {
                                            p.checksum == entry.checksum
                                                || p.plugin_name.eq_ignore_ascii_case(&entry.name)
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(&entry.name)
                                                    .strong()
                                                    .small()
                                                    .color(palette.body_text),
                                            );
                                            ui.label(
                                                RichText::new(format!(
                                                    "0x{:08x}  ({})",
                                                    entry.checksum,
                                                    format_bytes(entry.size_bytes)
                                                ))
                                                .small()
                                                .color(palette.muted_text),
                                            );
                                            if installed_exact {
                                                pill_badge(
                                                    ui,
                                                    "Installed",
                                                    palette.selected_badge_bg,
                                                    palette.selected_badge_border,
                                                    palette.selected_badge_text,
                                                );
                                            }
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    let can_install = m2_dir.is_some()
                                                        && self.registry.download_rx.is_none();
                                                    let btn_label = if installed_exact {
                                                        "Reinstall"
                                                    } else {
                                                        "Install"
                                                    };
                                                    if ui
                                                        .add_enabled(
                                                            can_install,
                                                            egui::Button::new(btn_label).small(),
                                                        )
                                                        .clicked()
                                                    {
                                                        install_req = Some(entry.clone());
                                                    }
                                                },
                                            );
                                        });
                                    }
                                });
                            if let (Some(entry), Some(dir)) = (install_req, m2_dir) {
                                let ctx = ui.ctx().clone();
                                self.registry.start_entry_install(dir, entry, Some(&ctx), notice);
                            }
                        }
                    }
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandrake_common::FourCC;
    use mandrake_common::plugin_registry::ArchiveKind;
    use mandrake_common::report::{Sha256, hex_encode};
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU64, Ordering};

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
            data: b"hello".to_vec(),
        };
        mandrake_tag::write_monolith(&header, &[], &[tag]).expect("write monolith")
    }

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mandrake-launcher-reg-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    struct MockHttpRoute {
        path: String,
        status: u16,
        body: Vec<u8>,
        headers: Vec<(String, String)>,
    }

    fn spawn_http_routes(routes: Vec<MockHttpRoute>) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let expected_reqs = routes.len().max(1);
        let handle = std::thread::spawn(move || {
            for _ in 0..expected_reqs {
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
                let found = routes.iter().find(|route| route.path == path).map(|route| {
                    (
                        route.status,
                        route.body.as_slice(),
                        route.headers.as_slice(),
                    )
                });
                let (code, body, headers) = found.unwrap_or((404, b"not found", &[]));
                let mut head = format!("HTTP/1.1 {code} OK\r\nContent-Length: {}\r\n", body.len());
                for (k, v) in headers {
                    head.push_str(&format!("{k}: {v}\r\n"));
                }
                head.push_str("Connection: close\r\n\r\n");
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body);
                let _ = stream.flush();
            }
        });
        (base, handle)
    }

    #[test]
    fn registry_settings_persist_to_mandrake_toml_and_fetch_installs_verified_plugin() {
        let dir = temp_dir("e2e");
        let cfg_dir = dir.join("cfg");
        let game_dir = dir.join("game");
        fs::create_dir_all(&cfg_dir).unwrap();
        fs::create_dir_all(game_dir.join("plugins")).unwrap();

        let plug_bytes = synthetic_myth2_plugin("Launcher Demo", 0xCAFE_1234);
        let mut h = Sha256::new();
        h.update(&plug_bytes);
        let sha = hex_encode(&h.finalize());

        let (base, handle) = spawn_http_routes(vec![
            MockHttpRoute {
                path: "/registry.json".to_owned(),
                status: 200,
                body: serde_json::to_vec(&serde_json::json!({
                    "schema_version": 1,
                    "entries": [{
                        "name": "Launcher Demo",
                        "checksum": "0xcafe1234",
                        "sha256": sha,
                        "size_bytes": plug_bytes.len(),
                        "url": "",
                        "archive_kind": "raw",
                        "filename": "Launcher Demo.plug"
                    }]
                }))
                .unwrap(),
                headers: Vec::new(),
            },
            MockHttpRoute {
                path: "/Launcher_Demo.plug".to_owned(),
                status: 200,
                body: plug_bytes.clone(),
                headers: Vec::new(),
            },
        ]);
        let _ = handle;

        let mut tab = PluginsTabState::load(&cfg_dir).0;
        let mut notice = PluginsTabNotice::none();
        tab.registry.settings.auto_fetch = false;
        tab.registry.settings.registry_url = format!("{base}/registry.json");
        tab.registry.save(&cfg_dir, &mut notice);
        assert!(notice.error.is_none());

        let reloaded = PluginRegistryUiState::load(&cfg_dir);
        assert!(!reloaded.settings.auto_fetch);
        assert_eq!(
            reloaded.settings.registry_url,
            format!("{base}/registry.json")
        );

        let policy = LauncherFetchPolicy::for_loopback_tests(vec!["127.0.0.1".to_owned()]);
        let entry = PluginRegistryEntry {
            name: "Launcher Demo".to_owned(),
            checksum: 0xCAFE_1234,
            sha256: sha,
            size_bytes: plug_bytes.len() as u64,
            url: format!("{base}/Launcher_Demo.plug"),
            archive_kind: ArchiveKind::Raw,
            filename: Some("Launcher Demo.plug".to_owned()),
            description: None,
        };
        let mut progress_seen = false;
        let installed = download_and_install_entry_with_policy(
            &game_dir,
            &entry,
            1024 * 1024,
            &policy,
            &mut |_, _| progress_seen = true,
        )
        .expect("verified install");
        assert!(progress_seen);
        assert_eq!(installed.len(), 1);
        assert!(game_dir.join("plugins/Launcher Demo.plug").is_file());

        let _ = fs::remove_dir_all(&dir);
    }
}
