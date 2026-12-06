use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use egui::{Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use mandrake_common::report::{
    MAX_CONTACT_BYTES, MAX_DESCRIPTION_BYTES, PendingCrashReport, RedactionContext, ReportKind,
    ReportSubmission, read_pending_report, resolve_report_endpoint_with_config,
};

use super::LauncherApp;
use crate::bug_report::{
    PreparedFilm, PreparedScreenshot, RECENT_SCREENSHOT_MAX_AGE, SubmissionDraft, UploadSuccess,
    build_local_bundle, build_manual_report, build_report_submission, discover_last_recording,
    discover_recent_screenshot, enforce_byte_limit, format_byte_size, format_preview_json,
    prepare_film_attachment, prepare_screenshot_attachment, read_session_log_tail,
    redact_and_cap_config, report_game_display_name, report_kind_title, save_offline_bundle,
    strip_newlines_in_place, unix_timestamp_secs, upload_report, user_screenshot_dirs,
};
use crate::os_integration::{pick_open_image_file, pick_save_file};
use crate::theme::LauncherPalette;

#[derive(Clone, Debug, PartialEq, Eq)]
enum UploadState {
    Idle,
    Uploading,
    Success(UploadSuccess),
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InspectTab {
    Json,
    Log,
}

pub(super) struct ReportModalState {
    pending: PendingCrashReport,
    source_pending_path: Option<PathBuf>,
    description: String,
    contact: String,

    include_log_and_config: bool,
    log_config_bytes: usize,

    film: Option<PreparedFilm>,
    film_warning: Option<String>,
    include_film: bool,

    screenshot: Option<PreparedScreenshot>,
    screenshot_warning: Option<String>,
    include_screenshot: bool,
    screenshot_is_recent_auto: bool,

    pub(super) inspect_expanded: bool,
    inspect_tab: InspectTab,
    preview_dirty: bool,
    cached_preview_json: String,

    endpoint: Option<String>,
    upload_state: UploadState,
    copied_id: bool,
    save_status: Option<Result<PathBuf, String>>,

    upload_rx: Option<Receiver<Result<UploadSuccess, String>>>,
    image_picker_rx: Option<Receiver<Option<PathBuf>>>,
    save_picker_rx: Option<Receiver<Option<PathBuf>>>,
}

impl ReportModalState {
    fn from_pending(
        pending: PendingCrashReport,
        source_pending_path: Option<PathBuf>,
        config_dir: &Path,
        folders: &crate::folders::GlobalGameFolders,
        fallback_game: mandrake_tag::tfl::Game,
        config_report_url: Option<&str>,
    ) -> Self {
        let log_config_bytes = pending.log_tail.as_ref().map_or(0, String::len)
            + pending.config_toml.as_ref().map_or(0, String::len);
        let include_log_and_config = log_config_bytes > 0;

        let mut film = None;
        let mut film_warning = None;
        if let Some((film_path, game_slug)) =
            discover_last_recording(&pending, config_dir, folders, fallback_game, None)
        {
            match prepare_film_attachment(&film_path, &game_slug) {
                Ok(prepared) => film = Some(prepared),
                Err(msg) => film_warning = Some(msg),
            }
        }
        let include_film = film.is_some();

        let mut screenshot = None;
        let mut screenshot_warning = None;
        let mut include_screenshot = false;
        let mut screenshot_is_recent_auto = false;

        if let Some(shot_path) = pending
            .screenshot_path
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_file())
        {
            match prepare_screenshot_attachment(&shot_path) {
                Ok(prepared) => {
                    screenshot = Some(prepared);
                    include_screenshot = true;
                }
                Err(msg) => screenshot_warning = Some(msg),
            }
        } else if !cfg!(test) {
            let dirs = user_screenshot_dirs();
            if let Some(recent_shot) = discover_recent_screenshot(&dirs, RECENT_SCREENSHOT_MAX_AGE)
                && let Ok(prepared) = prepare_screenshot_attachment(&recent_shot)
            {
                screenshot = Some(prepared);
                include_screenshot = false;
                screenshot_is_recent_auto = true;
            }
        }

        let endpoint = resolve_report_endpoint_with_config(config_report_url);

        Self {
            pending,
            source_pending_path,
            description: String::new(),
            contact: String::new(),
            include_log_and_config,
            log_config_bytes,
            film,
            film_warning,
            include_film,
            screenshot,
            screenshot_warning,
            include_screenshot,
            screenshot_is_recent_auto,
            inspect_expanded: false,
            inspect_tab: InspectTab::Json,
            preview_dirty: true,
            cached_preview_json: String::new(),
            endpoint,
            upload_state: UploadState::Idle,
            copied_id: false,
            save_status: None,
            upload_rx: None,
            image_picker_rx: None,
            save_picker_rx: None,
        }
    }

    fn build_submission(&self) -> ReportSubmission {
        let ctx = RedactionContext::from_env();
        let draft = SubmissionDraft {
            pending: &self.pending,
            description: &self.description,
            contact: &self.contact,
            include_log_and_config: self.include_log_and_config,
            film: self
                .include_film
                .then(|| self.film.as_ref().map(|f| &f.attachment))
                .flatten(),
            screenshot: self
                .include_screenshot
                .then(|| self.screenshot.as_ref().map(|s| &s.attachment))
                .flatten(),
        };
        build_report_submission(&draft, &ctx)
    }

    fn ensure_preview_fresh(&mut self) {
        if self.preview_dirty {
            let sub = self.build_submission();
            self.cached_preview_json = format_preview_json(&sub);
            self.preview_dirty = false;
        }
    }

    fn window_title(&self) -> &'static str {
        match self.pending.kind {
            ReportKind::Manual => "Report a Bug",
            ReportKind::SimStop => "Report Game Stop",
            ReportKind::Panic
            | ReportKind::FatalError
            | ReportKind::AbnormalExit
            | ReportKind::Hang => "Report Crash",
        }
    }

    fn default_bundle_filename(&self) -> String {
        format!(
            "mandrake-report-{}-{}.json",
            self.pending.kind.as_str(),
            unix_timestamp_secs()
        )
    }
}

impl LauncherApp {
    pub fn open_pending_crash_report(&mut self, path: &Path) {
        match read_pending_report(path) {
            Ok(mut pending) => {
                let ctx = RedactionContext::from_env();
                if pending.log_tail.is_none() {
                    pending.log_tail = read_session_log_tail(&self.config_dir, None, &ctx);
                }
                if pending.config_toml.is_none()
                    && let Ok(raw) = self.store.read_raw_toml(&self.state.preset)
                {
                    pending.config_toml = Some(redact_and_cap_config(&raw, &ctx));
                }
                self.open_report_modal(pending, Some(path.to_path_buf()));
            }
            Err(e) => {
                self.error_notice = Some(format!(
                    "Could not open crash report {}: {e}",
                    path.display()
                ));
            }
        }
    }

    pub(super) fn open_report_modal(
        &mut self,
        pending: PendingCrashReport,
        source_pending_path: Option<PathBuf>,
    ) {
        self.key_capture = None;
        self.modal = None;
        self.report_modal = Some(ReportModalState::from_pending(
            pending,
            source_pending_path,
            &self.config_dir,
            &self.folders,
            self.state.game,
            self.state.report_url.as_deref(),
        ));
    }

    pub(super) fn open_manual_bug_report(&mut self) {
        let ctx = RedactionContext::from_env();
        let active_toml = self.store.read_raw_toml(&self.state.preset).ok();
        let preset_label = self.state.preset.display_name();
        let (pending, source_path) = build_manual_report(
            &self.config_dir,
            self.state.game,
            &preset_label,
            active_toml.as_deref(),
            &self.folders,
            &ctx,
        );
        self.open_report_modal(pending, source_path);
    }

    pub(super) fn trigger_banner_save_bundle(
        &mut self,
        ctx: &egui::Context,
        pending: PendingCrashReport,
    ) {
        if self.banner_save_rx.is_some() {
            return;
        }
        let default_name = format!(
            "mandrake-report-{}-{}.json",
            pending.kind.as_str(),
            unix_timestamp_secs()
        );
        let start_dir = self.config_dir.clone();
        let folders = self.folders.clone();
        let fallback_game = self.state.game;
        let (tx, rx) = mpsc::channel();
        self.banner_save_rx = Some(rx);
        let repaint_ctx = ctx.clone();

        std::thread::spawn(move || {
            let picked = pick_save_file(
                "Save Offline Diagnostic Bundle",
                Some(&start_dir),
                &default_name,
                "Diagnostic Bundle",
                "json",
            );
            let result = picked.map(|dest| {
                let redaction_ctx = RedactionContext::from_env();
                let film =
                    discover_last_recording(&pending, &start_dir, &folders, fallback_game, None)
                        .and_then(|(p, game)| prepare_film_attachment(&p, &game).ok());
                let screenshot = pending
                    .screenshot_path
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
                    .filter(|p| p.is_file())
                    .and_then(|p| prepare_screenshot_attachment(&p).ok());
                let draft = SubmissionDraft {
                    pending: &pending,
                    description: "",
                    contact: "",
                    include_log_and_config: true,
                    film: film.as_ref().map(|f| &f.attachment),
                    screenshot: screenshot.as_ref().map(|s| &s.attachment),
                };
                let bundle = build_local_bundle(&draft, &redaction_ctx);
                save_offline_bundle(&dest, &bundle).map(|()| dest)
            });
            let _ = tx.send(result);
            repaint_ctx.request_repaint();
        });
    }

    pub(super) fn poll_report_modal_tasks(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.banner_save_rx
            && let Ok(result) = rx.try_recv()
        {
            self.banner_save_rx = None;
            if let Some(res) = result {
                match res {
                    Ok(path) => {
                        self.status_notice =
                            Some(format!("Saved diagnostic bundle to {}", path.display()));
                        self.error_notice = None;
                    }
                    Err(e) => {
                        self.error_notice = Some(e);
                    }
                }
            }
        }

        let Some(modal) = self.report_modal.as_mut() else {
            return;
        };

        if let Some(rx) = &modal.upload_rx {
            if let Ok(result) = rx.try_recv() {
                modal.upload_rx = None;
                match result {
                    Ok(success) => {
                        if let Some(src) = modal.source_pending_path.take() {
                            let _ = std::fs::remove_file(src);
                        }
                        modal.upload_state = UploadState::Success(success);
                        modal.copied_id = false;
                    }
                    Err(err) => {
                        modal.upload_state = UploadState::Error(err);
                    }
                }
            } else {
                ctx.request_repaint();
            }
        }

        if let Some(rx) = &modal.image_picker_rx
            && let Ok(picked) = rx.try_recv()
        {
            modal.image_picker_rx = None;
            if let Some(path) = picked {
                match prepare_screenshot_attachment(&path) {
                    Ok(prepared) => {
                        modal.screenshot = Some(prepared);
                        modal.screenshot_warning = None;
                        modal.include_screenshot = true;
                        modal.screenshot_is_recent_auto = false;
                        modal.preview_dirty = true;
                    }
                    Err(err) => {
                        modal.screenshot_warning = Some(err);
                    }
                }
            }
        }

        if let Some(rx) = &modal.save_picker_rx
            && let Ok(picked) = rx.try_recv()
        {
            modal.save_picker_rx = None;
            if let Some(dest) = picked {
                let ctx_red = RedactionContext::from_env();
                let draft = SubmissionDraft {
                    pending: &modal.pending,
                    description: &modal.description,
                    contact: &modal.contact,
                    include_log_and_config: modal.include_log_and_config,
                    film: modal
                        .include_film
                        .then(|| modal.film.as_ref().map(|f| &f.attachment))
                        .flatten(),
                    screenshot: modal
                        .include_screenshot
                        .then(|| modal.screenshot.as_ref().map(|s| &s.attachment))
                        .flatten(),
                };
                let bundle = build_local_bundle(&draft, &ctx_red);
                modal.save_status = Some(save_offline_bundle(&dest, &bundle).map(|()| dest));
            }
        }
    }

    pub(super) fn render_report_modal(&mut self, ctx: &egui::Context) {
        if self.report_modal.is_none() {
            return;
        }

        let dark_mode = ctx.theme() == egui::Theme::Dark;
        let scrim = if dark_mode {
            Color32::from_black_alpha(135)
        } else {
            Color32::from_black_alpha(85)
        };
        let screen_rect = ctx.content_rect();
        egui::Area::new(egui::Id::unique("bug_report_modal_backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(screen_rect.min)
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(screen_rect.size(), egui::Sense::click());
                ui.painter().rect_filled(rect, 0.0, scrim);
            });

        let mut close_requested = false;
        let mut trigger_upload = false;
        let mut trigger_pick_image = false;
        let mut trigger_save_bundle = false;

        let Some(modal) = self.report_modal.as_mut() else {
            return;
        };

        let title = modal.window_title();
        let is_uploading = modal.upload_state == UploadState::Uploading;
        let is_succeeded = matches!(modal.upload_state, UploadState::Success(_));
        let editable = !is_uploading && !is_succeeded;

        let body_max_height = (screen_rect.height() - 185.0).clamp(260.0, 620.0);

        egui::Window::new(title)
            .id(egui::Id::unique("bug_report_modal_window"))
            .order(egui::Order::Foreground)
            .collapsible(false)
            .auto_sized()
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(640.0);
                let palette = LauncherPalette::for_ui(ui);

                ui.label(
                    RichText::new(
                        "Nothing is sent until you click Send Report. Personal paths, usernames, IPs, and player names are redacted automatically.",
                    )
                    .small()
                    .color(palette.secondary_text),
                );
                ui.add_space(6.0);

                egui::ScrollArea::vertical()
                    .id_salt("bug_report_modal_scroll")
                    .max_height(body_max_height)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        render_summary_card(ui, modal, &palette);
                        ui.add_space(6.0);

                        render_user_inputs(ui, modal, editable, &palette);
                        ui.add_space(6.0);

                        render_attachments_card(
                            ui,
                            modal,
                            editable,
                            &palette,
                            &mut trigger_pick_image,
                        );
                        ui.add_space(6.0);

                        render_inspect_section(ui, ctx, modal, &palette);
                    });

                ui.add_space(6.0);
                render_status_banners(ui, ctx, modal, &palette);

                ui.add_space(2.0);
                ui.separator();
                ui.add_space(4.0);

                ui.horizontal(|ui| {
                    let save_enabled = modal.save_picker_rx.is_none();
                    if ui
                        .add_enabled(save_enabled, egui::Button::new("Save Offline Bundle..."))
                        .on_hover_text("Save the exact redacted report bundle as a local .json file")
                        .clicked()
                    {
                        trigger_save_bundle = true;
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let send_enabled =
                            modal.endpoint.is_some() && !is_uploading && !is_succeeded;
                        let (fill, text_color) = if send_enabled {
                            (palette.play_enabled_bg, palette.play_enabled_text)
                        } else {
                            (palette.play_disabled_bg, palette.body_text)
                        };
                        let send_label = if is_uploading {
                            "Sending..."
                        } else if is_succeeded {
                            "Sent"
                        } else {
                            "Send Report"
                        };
                        let send_btn = egui::Button::new(
                            RichText::new(send_label).strong().color(text_color),
                        )
                        .fill(fill)
                        .min_size(Vec2::new(124.0, 30.0));
                        let send_resp = ui.add_enabled(send_enabled, send_btn);
                        if !send_enabled {
                            let reason = if is_succeeded {
                                "This report has already been submitted."
                            } else if is_uploading {
                                "Upload in progress."
                            } else {
                                "Online upload is disabled in debug builds unless MANDRAKE_REPORT_URL is set. Use Save Offline Bundle instead."
                            };
                            send_resp.clone().on_disabled_hover_text(reason);
                        }
                        if send_resp.clicked() {
                            trigger_upload = true;
                        }

                        let close_label = if is_succeeded { "Close" } else { "Cancel" };
                        if ui
                            .add(egui::Button::new(close_label).min_size(Vec2::new(82.0, 30.0)))
                            .clicked()
                        {
                            close_requested = true;
                        }
                    });
                });
            });

        if trigger_pick_image && modal.image_picker_rx.is_none() {
            let start_dir = user_screenshot_dirs()
                .into_iter()
                .find(|d| d.is_dir())
                .or_else(|| Some(self.config_dir.clone()));
            let (tx, rx) = mpsc::channel();
            modal.image_picker_rx = Some(rx);
            let repaint_ctx = ctx.clone();
            std::thread::spawn(move || {
                let picked =
                    pick_open_image_file("Choose Screenshot to Attach", start_dir.as_deref());
                let _ = tx.send(picked);
                repaint_ctx.request_repaint();
            });
        }

        if trigger_save_bundle && modal.save_picker_rx.is_none() {
            let default_name = modal.default_bundle_filename();
            let start_dir = self.config_dir.clone();
            let (tx, rx) = mpsc::channel();
            modal.save_picker_rx = Some(rx);
            let repaint_ctx = ctx.clone();
            std::thread::spawn(move || {
                let picked = pick_save_file(
                    "Save Offline Diagnostic Bundle",
                    Some(&start_dir),
                    &default_name,
                    "Diagnostic Bundle",
                    "json",
                );
                let _ = tx.send(picked);
                repaint_ctx.request_repaint();
            });
        }

        if trigger_upload && let Some(endpoint) = modal.endpoint.clone() {
            let submission = modal.build_submission();
            modal.upload_state = UploadState::Uploading;
            let (tx, rx) = mpsc::channel();
            modal.upload_rx = Some(rx);
            let repaint_ctx = ctx.clone();
            std::thread::spawn(move || {
                let res = upload_report(&endpoint, submission);
                let _ = tx.send(res);
                repaint_ctx.request_repaint();
            });
        }

        if close_requested {
            self.report_modal = None;
        }
    }
}

fn render_summary_card(ui: &mut egui::Ui, modal: &ReportModalState, palette: &LauncherPalette) {
    let pending = &modal.pending;
    egui::Frame::group(ui.style())
        .fill(palette.card_bg)
        .stroke(Stroke::new(1.0, palette.card_border))
        .inner_margin(Margin::same(8))
        .corner_radius(CornerRadius::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Report Summary")
                    .strong()
                    .color(palette.heading_text),
            );
            ui.add_space(2.0);

            egui::Grid::new("bug_report_summary_grid")
                .num_columns(2)
                .spacing(Vec2::new(10.0, 2.0))
                .show(ui, |ui| {
                    ui.label(RichText::new("Report:").small().color(palette.muted_text));
                    ui.horizontal(|ui| {
                        let kind_color = match pending.kind {
                            ReportKind::Manual => palette.accent_text,
                            ReportKind::SimStop => palette.status_warn_text,
                            _ => palette.status_error_text,
                        };
                        ui.label(
                            RichText::new(report_kind_title(pending.kind))
                                .strong()
                                .color(kind_color),
                        );
                        ui.label(RichText::new("•").color(palette.muted_text));
                        ui.label(
                            RichText::new(report_game_display_name(
                                pending.session.game.as_deref(),
                            ))
                            .strong()
                            .color(palette.body_text),
                        );
                        ui.label(RichText::new("•").color(palette.muted_text));
                        ui.label(
                            RichText::new(format!(
                                "v{} ({}, {} {})",
                                pending.build.version,
                                short_commit(&pending.build.commit),
                                pending.build.os,
                                pending.build.arch
                            ))
                            .small()
                            .color(palette.secondary_text),
                        );
                    });
                    ui.end_row();

                    if let Some(session_line) = format_session_summary(pending) {
                        ui.label(RichText::new("Session:").small().color(palette.muted_text));
                        ui.label(RichText::new(session_line).small().color(palette.body_text));
                        ui.end_row();
                    }

                    if let Some(env_line) = format_environment_summary(pending) {
                        ui.label(RichText::new("System:").small().color(palette.muted_text));
                        ui.label(RichText::new(env_line).small().color(palette.body_text));
                        ui.end_row();
                    }

                    if let Some(err_line) = format_failure_summary(pending) {
                        ui.label(RichText::new("Error:").small().color(palette.muted_text));
                        ui.add(
                            egui::Label::new(
                                RichText::new(err_line)
                                    .monospace()
                                    .small()
                                    .color(palette.status_error_text),
                            )
                            .wrap()
                            .selectable(true),
                        );
                        ui.end_row();
                    }
                });
        });
}

fn render_user_inputs(
    ui: &mut egui::Ui,
    modal: &mut ReportModalState,
    editable: bool,
    palette: &LauncherPalette,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("What happened? (optional)")
                .strong()
                .color(palette.heading_text),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let len = modal.description.len();
            let color = if len >= MAX_DESCRIPTION_BYTES {
                palette.status_warn_text
            } else {
                palette.muted_text
            };
            ui.label(
                RichText::new(format!("{len} / {MAX_DESCRIPTION_BYTES} bytes"))
                    .small()
                    .color(color),
            );
        });
    });
    let desc_resp = ui.add_enabled(
        editable,
        egui::TextEdit::multiline(&mut modal.description)
            .id_salt("bug_report_description")
            .desired_rows(2)
            .desired_width(f32::INFINITY)
            .hint_text("Describe what you were doing right before the issue occurred..."),
    );
    if desc_resp.changed() {
        enforce_byte_limit(&mut modal.description, MAX_DESCRIPTION_BYTES);
        modal.preview_dirty = true;
    }

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Contact handle, e.g. Discord (optional)")
                .strong()
                .color(palette.heading_text),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let len = modal.contact.len();
            let color = if len >= MAX_CONTACT_BYTES {
                palette.status_warn_text
            } else {
                palette.muted_text
            };
            ui.label(
                RichText::new(format!("{len} / {MAX_CONTACT_BYTES} bytes"))
                    .small()
                    .color(color),
            );
        });
    });
    let contact_resp = ui.add_enabled(
        editable,
        egui::TextEdit::singleline(&mut modal.contact)
            .id_salt("bug_report_contact")
            .desired_width(f32::INFINITY)
            .hint_text("@handle or email (only if you want a follow-up)"),
    );
    if contact_resp.changed() {
        strip_newlines_in_place(&mut modal.contact);
        enforce_byte_limit(&mut modal.contact, MAX_CONTACT_BYTES);
        modal.preview_dirty = true;
    }
}

fn render_attachments_card(
    ui: &mut egui::Ui,
    modal: &mut ReportModalState,
    editable: bool,
    palette: &LauncherPalette,
    trigger_pick_image: &mut bool,
) {
    egui::Frame::group(ui.style())
        .fill(palette.card_bg)
        .stroke(Stroke::new(1.0, palette.card_border))
        .inner_margin(Margin::same(8))
        .corner_radius(CornerRadius::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Attachments & Diagnostic Data")
                    .strong()
                    .color(palette.heading_text),
            );
            ui.add_space(2.0);

            let has_log_or_cfg = modal.log_config_bytes > 0;
            let log_label = if has_log_or_cfg {
                format!(
                    "Redacted session log & config ({})",
                    format_byte_size(modal.log_config_bytes)
                )
            } else {
                "Redacted session log & config (none available)".to_owned()
            };
            if ui
                .add_enabled(
                    editable && has_log_or_cfg,
                    egui::Checkbox::new(&mut modal.include_log_and_config, log_label),
                )
                .changed()
            {
                modal.preview_dirty = true;
            }

            if let Some(film) = &modal.film {
                let label = format!(
                    "Last film recording — {} ({})",
                    film.source_label,
                    format_byte_size(film.wire_bytes)
                );
                let resp = ui.add_enabled(
                    editable,
                    egui::Checkbox::new(&mut modal.include_film, label),
                );
                if resp.changed() {
                    modal.preview_dirty = true;
                }
                resp.on_hover_text(format!(
                    "Raw film size: {} (uploaded as {})",
                    format_byte_size(film.raw_bytes),
                    film.attachment.encoding
                ));
            } else if let Some(warn) = &modal.film_warning {
                ui.label(RichText::new(warn).small().color(palette.status_warn_text));
            }

            ui.horizontal(|ui| {
                let mut clear_shot = false;
                if let Some(shot) = &modal.screenshot {
                    let recent_tag = if modal.screenshot_is_recent_auto {
                        ", recent"
                    } else {
                        ""
                    };
                    let label = format!(
                        "Screenshot — {} ({}x{}, {}{})",
                        shot.source_label,
                        shot.attachment.width,
                        shot.attachment.height,
                        format_byte_size(shot.wire_bytes),
                        recent_tag
                    );
                    if ui
                        .add_enabled(
                            editable,
                            egui::Checkbox::new(&mut modal.include_screenshot, label),
                        )
                        .changed()
                    {
                        modal.preview_dirty = true;
                    }
                    if ui
                        .add_enabled(
                            editable && modal.image_picker_rx.is_none(),
                            egui::Button::new("Choose image..."),
                        )
                        .clicked()
                    {
                        *trigger_pick_image = true;
                    }
                    if ui
                        .add_enabled(editable, egui::Button::new("Clear"))
                        .clicked()
                    {
                        clear_shot = true;
                    }
                } else {
                    ui.label(
                        RichText::new("Screenshot (optional): none attached")
                            .color(palette.secondary_text),
                    );
                    if ui
                        .add_enabled(
                            editable && modal.image_picker_rx.is_none(),
                            egui::Button::new("Choose image..."),
                        )
                        .clicked()
                    {
                        *trigger_pick_image = true;
                    }
                }
                if clear_shot {
                    modal.screenshot = None;
                    modal.include_screenshot = false;
                    modal.screenshot_is_recent_auto = false;
                    modal.screenshot_warning = None;
                    modal.preview_dirty = true;
                }
            });

            if let Some(warn) = &modal.screenshot_warning {
                ui.label(RichText::new(warn).small().color(palette.status_warn_text));
            }
        });
}

fn render_inspect_section(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    modal: &mut ReportModalState,
    palette: &LauncherPalette,
) {
    ui.horizontal(|ui| {
        let arrow = if modal.inspect_expanded { "▼" } else { "▶" };
        if ui
            .button(format!("{arrow} Inspect Data (exact redacted payload)"))
            .clicked()
        {
            modal.inspect_expanded = !modal.inspect_expanded;
        }
        if modal.inspect_expanded {
            ui.add_space(6.0);
            ui.selectable_value(&mut modal.inspect_tab, InspectTab::Json, "JSON");
            let has_log = modal.include_log_and_config
                && modal
                    .pending
                    .log_tail
                    .as_deref()
                    .is_some_and(|l| !l.is_empty());
            if has_log {
                ui.selectable_value(&mut modal.inspect_tab, InspectTab::Log, "Session Log");
            } else if modal.inspect_tab == InspectTab::Log {
                modal.inspect_tab = InspectTab::Json;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Copy JSON").clicked() {
                    modal.ensure_preview_fresh();
                    ctx.copy_text(modal.cached_preview_json.clone());
                }
            });
        }
    });

    if modal.inspect_expanded {
        modal.ensure_preview_fresh();
        ui.add_space(4.0);
        egui::Frame::group(ui.style())
            .fill(palette.card_bg)
            .stroke(Stroke::new(1.0, palette.card_border))
            .inner_margin(Margin::same(8))
            .corner_radius(CornerRadius::same(6))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("bug_report_inspect_scroll", modal.inspect_tab as u8))
                    .max_height(185.0)
                    .show(ui, |ui| {
                        let mut view_text = match modal.inspect_tab {
                            InspectTab::Json => modal.cached_preview_json.clone(),
                            InspectTab::Log => modal
                                .pending
                                .log_tail
                                .clone()
                                .unwrap_or_else(|| "(No session log)".to_owned()),
                        };
                        ui.add_sized(
                            Vec2::new(ui.available_width(), 175.0),
                            egui::TextEdit::multiline(&mut view_text)
                                .font(egui::TextStyle::Monospace)
                                .interactive(false),
                        );
                    });
            });
    }
}

fn render_status_banners(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    modal: &mut ReportModalState,
    palette: &LauncherPalette,
) {
    match &modal.upload_state {
        UploadState::Idle => {
            if modal.endpoint.is_none() {
                egui::Frame::group(ui.style())
                    .fill(palette.warn_banner_bg)
                    .stroke(Stroke::new(1.0, palette.warn_banner_border))
                    .inner_margin(Margin::same(8))
                    .corner_radius(CornerRadius::same(6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(
                                "Online upload is disabled in debug builds. Use Save Offline Bundle… below, or set MANDRAKE_REPORT_URL to test uploads.",
                            )
                            .small()
                            .color(palette.warn_banner_text),
                        );
                    });
                ui.add_space(4.0);
            }
        }
        UploadState::Uploading => {
            egui::Frame::group(ui.style())
                .fill(palette.info_banner_bg)
                .stroke(Stroke::new(1.0, palette.info_banner_border))
                .inner_margin(Margin::same(8))
                .corner_radius(CornerRadius::same(6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new("Solving challenge and uploading report...")
                                .color(palette.info_banner_text),
                        );
                    });
                });
            ui.add_space(4.0);
        }
        UploadState::Success(info) => {
            let report_id = info.report_id.clone();
            let deduplicated = info.deduplicated;
            egui::Frame::group(ui.style())
                .fill(palette.info_banner_bg)
                .stroke(Stroke::new(1.0, palette.info_banner_border))
                .inner_margin(Margin::same(10))
                .corner_radius(CornerRadius::same(6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let heading = if deduplicated {
                        "Report recorded (grouped with matching reports)."
                    } else {
                        "Report submitted successfully!"
                    };
                    ui.label(
                        RichText::new(heading)
                            .strong()
                            .color(palette.status_ok_text),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Reference ID:")
                                .small()
                                .color(palette.info_banner_text),
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new(&report_id)
                                    .monospace()
                                    .strong()
                                    .color(palette.title_text),
                            )
                            .selectable(true),
                        );
                        let copy_label = if modal.copied_id {
                            "Copied!"
                        } else {
                            "Copy ID"
                        };
                        if ui.button(copy_label).clicked() {
                            ctx.copy_text(report_id);
                            modal.copied_id = true;
                        }
                    });
                });
            ui.add_space(4.0);
        }
        UploadState::Error(err) => {
            egui::Frame::group(ui.style())
                .fill(palette.error_banner_bg)
                .stroke(Stroke::new(1.0, palette.error_banner_border))
                .inner_margin(Margin::same(8))
                .corner_radius(CornerRadius::same(6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(err).color(palette.error_banner_text));
                });
            ui.add_space(4.0);
        }
    }

    if let Some(save_res) = &modal.save_status {
        match save_res {
            Ok(path) => {
                egui::Frame::group(ui.style())
                    .fill(palette.info_banner_bg)
                    .stroke(Stroke::new(1.0, palette.info_banner_border))
                    .inner_margin(Margin::same(8))
                    .corner_radius(CornerRadius::same(6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(format!("Saved offline bundle to {}", path.display()))
                                .small()
                                .color(palette.info_banner_text),
                        );
                    });
            }
            Err(err) => {
                egui::Frame::group(ui.style())
                    .fill(palette.notice_error_bg)
                    .stroke(Stroke::new(1.0, palette.notice_error_border))
                    .inner_margin(Margin::same(8))
                    .corner_radius(CornerRadius::same(6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(err).small().color(palette.notice_error_text));
                    });
            }
        }
    }
}

fn short_commit(commit: &str) -> &str {
    if commit.len() > 9 {
        &commit[..9]
    } else {
        commit
    }
}

fn format_session_summary(pending: &PendingCrashReport) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(map) = &pending.session.map_name {
        if let Some(tag) = &pending.session.mesh_tag {
            parts.push(format!("{map} ({tag})"));
        } else {
            parts.push(map.clone());
        }
    } else if let Some(mode) = &pending.session.mode {
        parts.push(mode.clone());
    }
    if let Some(tick) = pending.session.tick {
        parts.push(format!("Tick {tick}"));
    }
    if let Some(preset) = &pending.session.graphics_preset {
        parts.push(format!("Preset: {preset}"));
    }
    (!parts.is_empty()).then(|| parts.join("  •  "))
}

fn format_environment_summary(pending: &PendingCrashReport) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(gpu) = &pending.environment.gpu_name {
        if let Some(backend) = &pending.environment.gpu_backend {
            parts.push(format!("{gpu} ({backend})"));
        } else {
            parts.push(gpu.clone());
        }
    }
    if let Some(os) = &pending.environment.os_version {
        parts.push(os.clone());
    }
    (!parts.is_empty()).then(|| parts.join("  •  "))
}

fn format_failure_summary(pending: &PendingCrashReport) -> Option<String> {
    let failure = pending.failure.as_ref()?;
    let mut parts = Vec::new();
    if let Some(msg) = failure.message.as_deref().filter(|m| !m.is_empty()) {
        parts.push(msg.to_owned());
    }
    if let Some(loc) = failure.location.as_deref().filter(|l| !l.is_empty()) {
        parts.push(format!("at {loc}"));
    }
    if let Some(sig) = failure.signal {
        parts.push(format!("(signal {sig})"));
    } else if let Some(code) = failure.exit_code {
        parts.push(format!("(exit code {code})"));
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}
