use egui::{CornerRadius, Margin, RichText, Stroke, Vec2};
use mandrake_common::desktop::open_url;

use super::state::{BagradaConnectionPhase, draw_pill_badge, member_tag_badge};
use crate::app::LauncherApp;
use crate::bagrada_api::{
    DEFAULT_BAGRADA_API_TITLE, DEFAULT_BAGRADA_RANK_SERVER_BASE, validate_link_verify_url,
};
use crate::theme::LauncherPalette;

impl LauncherApp {
    pub(in crate::app) fn render_bagrada_account_card(&mut self, ui: &mut egui::Ui) {
        let palette = LauncherPalette::for_ui(ui);
        let mut do_toggle_collapsed = false;
        let mut do_connect = false;
        let mut do_disconnect = false;
        let mut do_start_link = false;
        let mut do_cancel_link = false;
        let mut do_unlink = false;
        let mut copy_code: Option<String> = None;
        let mut open_verify: Option<String> = None;
        let mut apply_slug: Option<String> = None;
        let mut apply_base: Option<String> = None;
        let mut reset_base = false;

        let collapsed = self.bagrada.account_card_collapsed;
        let active_slug = self.state.bagrada_api_title.clone();
        let active_base_url = self.state.bagrada_api_base.clone();
        let has_key = self.bagrada.has_linked_key;
        let game_running = self.running_rx.is_some();
        let link_prompt_active = self.bagrada.link_prompt.is_some();
        let is_disconnected = matches!(
            self.bagrada.connection_phase,
            BagradaConnectionPhase::Disconnected
        );

        egui::Frame::group(ui.style())
            .fill(palette.card_bg)
            .stroke(Stroke::new(1.0, palette.card_border))
            .inner_margin(if collapsed {
                Margin::symmetric(14, 8)
            } else {
                Margin::same(14)
            })
            .corner_radius(CornerRadius::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());

                let disclosure_label = if collapsed {
                    "▸ Account Link & Room Connection"
                } else {
                    "▾ Account Link & Room Connection"
                };
                let draw_disclosure = |ui: &mut egui::Ui| -> egui::Response {
                    ui.add(
                        egui::Button::new(
                            RichText::new(disclosure_label)
                                .size(15.0)
                                .strong()
                                .color(palette.heading_text),
                        )
                        .frame(false),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(if collapsed {
                        "Expand account link and room connection settings"
                    } else {
                        "Minimize account link and room connection section"
                    })
                };

                if collapsed {
                    let phase_snapshot = self.bagrada.connection_phase.clone();
                    let draw_minimized_status = |ui: &mut egui::Ui| match &phase_snapshot {
                        BagradaConnectionPhase::Disconnected => {
                            if has_key {
                                draw_pill_badge(
                                    ui,
                                    &format!("Linked ({active_slug})"),
                                    palette.info_banner_bg,
                                    palette.info_banner_border,
                                    palette.status_ok_text,
                                );
                            } else {
                                draw_pill_badge(
                                    ui,
                                    &format!("Not linked ({active_slug})"),
                                    palette.warn_banner_bg,
                                    palette.warn_banner_border,
                                    palette.warn_banner_text,
                                );
                            }
                        }
                        BagradaConnectionPhase::Connecting { instance_id } => {
                            ui.spinner();
                            let desc = match instance_id {
                                Some(id) => format!("Connecting (#{id})..."),
                                None => "Connecting...".to_owned(),
                            };
                            ui.label(RichText::new(desc).small().color(palette.secondary_text));
                        }
                        BagradaConnectionPhase::Connected {
                            room,
                            you,
                            companion,
                            ..
                        } => {
                            let tag = member_tag_badge(&you.tag, &you.game, you.system);
                            let who = if tag.is_empty() {
                                you.name.clone()
                            } else {
                                format!("{tag} {}", you.name)
                            };
                            ui.label(
                                RichText::new(format!(
                                    "Connected as {who} in Room {}",
                                    room.room_id
                                ))
                                .small()
                                .strong()
                                .color(palette.status_ok_text),
                            );
                            if *companion || game_running {
                                draw_pill_badge(
                                    ui,
                                    "Companion mode",
                                    palette.selected_badge_bg,
                                    palette.selected_badge_border,
                                    palette.selected_badge_text,
                                );
                            }
                        }
                        BagradaConnectionPhase::Reconnecting { in_seconds, reason } => {
                            ui.spinner();
                            let short_reason: String = reason.chars().take(36).collect();
                            let desc = if short_reason.trim().is_empty() {
                                format!("Reconnecting in {in_seconds}s...")
                            } else if reason.chars().count() > 36 {
                                format!("Reconnecting in {in_seconds}s ({short_reason}…)...")
                            } else {
                                format!("Reconnecting in {in_seconds}s ({short_reason})...")
                            };
                            ui.label(RichText::new(desc).small().color(palette.status_warn_text));
                        }
                    };

                    let mut draw_minimized_action = |ui: &mut egui::Ui| {
                        if is_disconnected {
                            if has_key {
                                let connect_btn = egui::Button::new(
                                    RichText::new("Connect Room Chat")
                                        .small()
                                        .strong()
                                        .color(palette.play_enabled_text),
                                )
                                .fill(palette.play_enabled_bg);
                                if ui.add(connect_btn).clicked() {
                                    do_connect = true;
                                }
                            } else {
                                let link_btn = egui::Button::new(
                                    RichText::new("Link Account...")
                                        .small()
                                        .strong()
                                        .color(palette.selected_badge_text),
                                )
                                .fill(palette.selected_badge_bg)
                                .stroke(Stroke::new(1.0, palette.selected_badge_border));
                                if ui.add_enabled(!link_prompt_active, link_btn).clicked() {
                                    do_start_link = true;
                                }
                            }
                        } else if ui
                            .add(egui::Button::new(RichText::new("Disconnect").small()))
                            .clicked()
                        {
                            do_disconnect = true;
                        }
                    };

                    if ui.available_width() >= 860.0 {
                        ui.horizontal(|ui| {
                            if draw_disclosure(ui).clicked() {
                                do_toggle_collapsed = true;
                            }
                            draw_minimized_status(ui);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add(egui::Button::new(RichText::new("Expand").small()))
                                        .clicked()
                                    {
                                        do_toggle_collapsed = true;
                                    }
                                    draw_minimized_action(ui);
                                },
                            );
                        });
                    } else {
                        ui.horizontal(|ui| {
                            if draw_disclosure(ui).clicked() {
                                do_toggle_collapsed = true;
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add(egui::Button::new(RichText::new("Expand").small()))
                                        .clicked()
                                    {
                                        do_toggle_collapsed = true;
                                    }
                                },
                            );
                        });
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            draw_minimized_status(ui);
                            draw_minimized_action(ui);
                        });
                    }
                    return;
                }

                ui.horizontal(|ui| {
                    if draw_disclosure(ui).clicked() {
                        do_toggle_collapsed = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(egui::Button::new(RichText::new("Minimize").small()))
                            .clicked()
                        {
                            do_toggle_collapsed = true;
                        }
                    });
                });
                ui.label(
                    RichText::new(
                        "Link your Bagrada account via device code to chat, whisper, and stay connected in companion mode while playing.",
                    )
                    .small()
                    .color(palette.muted_text),
                );
                ui.add_space(8.0);

                ui.horizontal_wrapped(|ui| {
                    if has_key {
                        draw_pill_badge(
                            ui,
                            &format!("Linked ({active_slug})"),
                            palette.info_banner_bg,
                            palette.info_banner_border,
                            palette.status_ok_text,
                        );
                    } else {
                        draw_pill_badge(
                            ui,
                            &format!("Not linked ({active_slug})"),
                            palette.warn_banner_bg,
                            palette.warn_banner_border,
                            palette.warn_banner_text,
                        );
                    }

                    match &self.bagrada.connection_phase {
                        BagradaConnectionPhase::Disconnected => {
                            if has_key {
                                let connect_btn = egui::Button::new(
                                    RichText::new("Connect Room Chat")
                                        .strong()
                                        .color(palette.play_enabled_text),
                                )
                                .fill(palette.play_enabled_bg);
                                if ui.add(connect_btn).clicked() {
                                    do_connect = true;
                                }
                                if ui.button("Unlink").clicked() {
                                    do_unlink = true;
                                }
                            } else {
                                let link_btn = egui::Button::new(
                                    RichText::new("Link Account...")
                                        .strong()
                                        .color(palette.selected_badge_text),
                                )
                                .fill(palette.selected_badge_bg)
                                .stroke(Stroke::new(1.0, palette.selected_badge_border));
                                if ui.add_enabled(!link_prompt_active, link_btn).clicked() {
                                    do_start_link = true;
                                }
                            }
                        }
                        BagradaConnectionPhase::Connecting { instance_id } => {
                            ui.spinner();
                            let desc = match instance_id {
                                Some(id) => format!("Connecting to room instance #{id}..."),
                                None => "Connecting to Bagrada room...".to_owned(),
                            };
                            ui.label(RichText::new(desc).color(palette.secondary_text));
                            if ui.button("Disconnect").clicked() {
                                do_disconnect = true;
                            }
                        }
                        BagradaConnectionPhase::Connected {
                            room,
                            you,
                            companion,
                            ..
                        } => {
                            let tag = member_tag_badge(&you.tag, &you.game, you.system);
                            let who = if tag.is_empty() {
                                you.name.clone()
                            } else {
                                format!("{tag} {}", you.name)
                            };
                            ui.label(
                                RichText::new(format!(
                                    "Connected as {who} in Room {}",
                                    room.room_id
                                ))
                                .strong()
                                .color(palette.status_ok_text),
                            );
                            if *companion || game_running {
                                draw_pill_badge(
                                    ui,
                                    "Companion mode (following active Myth client)",
                                    palette.selected_badge_bg,
                                    palette.selected_badge_border,
                                    palette.selected_badge_text,
                                );
                            }
                            if ui.button("Disconnect").clicked() {
                                do_disconnect = true;
                            }
                        }
                        BagradaConnectionPhase::Reconnecting { in_seconds, reason } => {
                            ui.spinner();
                            ui.label(
                                RichText::new(format!(
                                    "Reconnecting in {in_seconds}s ({reason})..."
                                ))
                                .color(palette.status_warn_text),
                            );
                            if ui.button("Disconnect").clicked() {
                                do_disconnect = true;
                            }
                        }
                    }
                });

                if let Some((link_title, prompt)) = &self.bagrada.link_prompt {
                    let verified_link =
                        validate_link_verify_url(&prompt.verify_url, &active_base_url);
                    ui.add_space(8.0);
                    egui::Frame::group(ui.style())
                        .fill(palette.info_banner_bg)
                        .stroke(Stroke::new(1.0, palette.info_banner_border))
                        .inner_margin(Margin::same(10))
                        .corner_radius(CornerRadius::same(6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(format!(
                                    "Approve `{link_title}` on Bagrada using this device code:"
                                ))
                                .small()
                                .color(palette.info_banner_text),
                            );
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(&prompt.user_code)
                                        .monospace()
                                        .size(19.0)
                                        .strong()
                                        .color(palette.title_text),
                                );
                                if ui.button("Copy Code").clicked() {
                                    copy_code = Some(prompt.user_code.clone());
                                }
                                match &verified_link {
                                    Ok(valid) => {
                                        let label = valid.button_label();
                                        let tip = valid.hover_tooltip();
                                        if ui.button(label).on_hover_text(tip).clicked() {
                                            open_verify = Some(valid.url.clone());
                                        }
                                    }
                                    Err(reason) => {
                                        ui.add_enabled(
                                            false,
                                            egui::Button::new("Open Verification Link"),
                                        )
                                        .on_disabled_hover_text(reason);
                                    }
                                }
                                if ui.button("Cancel").clicked() {
                                    do_cancel_link = true;
                                }
                                ui.spinner();
                                ui.label(
                                    RichText::new("Waiting for approval...")
                                        .small()
                                        .color(palette.secondary_text),
                                );
                            });
                            if let Err(reason) = &verified_link {
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(reason)
                                        .small()
                                        .color(palette.status_error_text),
                                );
                            }
                        });
                }

                if let Some(err) = &self.bagrada.link_error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(err).small().color(palette.status_error_text));
                }
                if let Some(err) = &self.bagrada.connection_error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(err).small().color(palette.status_error_text));
                }

                ui.add_space(6.0);
                let force_open_api = std::mem::take(&mut self.bagrada.force_open_api_settings);
                egui::CollapsingHeader::new(
                    RichText::new("API Settings")
                        .small()
                        .strong()
                        .color(palette.secondary_text),
                )
                .id_salt("bagrada_api_settings")
                .open(force_open_api.then_some(true))
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("API Title Slug:")
                                .small()
                                .color(palette.secondary_text),
                        );
                        let slug_resp = ui.add_sized(
                            Vec2::new(150.0, 24.0),
                            egui::TextEdit::singleline(&mut self.bagrada.title_slug_input)
                                .hint_text(DEFAULT_BAGRADA_API_TITLE),
                        );
                        let enter_slug =
                            slug_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if ui.button("Apply Slug").clicked() || enter_slug {
                            apply_slug = Some(self.bagrada.title_slug_input.clone());
                        }
                        if self.state.bagrada_api_title != DEFAULT_BAGRADA_API_TITLE
                            && ui.button("Use Default").clicked()
                        {
                            apply_slug = Some(DEFAULT_BAGRADA_API_TITLE.to_owned());
                        }
                    });

                    if !self.bagrada.approved_titles.is_empty() {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new("Approved Titles:")
                                    .small()
                                    .color(palette.muted_text),
                            );
                            for t in &self.bagrada.approved_titles {
                                let slug = t.slug.trim();
                                if slug.is_empty() {
                                    continue;
                                }
                                let chip_label = if t.tag.trim().is_empty() {
                                    slug.to_owned()
                                } else {
                                    format!("[{}] {}", t.tag.trim(), slug)
                                };
                                let selected = self.state.bagrada_api_title == slug;
                                let resp = ui
                                    .selectable_label(selected, RichText::new(chip_label).small());
                                if !t.name.trim().is_empty() || !t.description.trim().is_empty() {
                                    let tip = if t.description.trim().is_empty() {
                                        t.name.trim().to_owned()
                                    } else {
                                        format!("{}: {}", t.name.trim(), t.description.trim())
                                    };
                                    resp.clone().on_hover_text(tip);
                                }
                                if resp.clicked() && !selected {
                                    apply_slug = Some(slug.to_owned());
                                }
                            }
                        });
                    }

                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("Rank-Server Base URL:")
                                .small()
                                .color(palette.secondary_text),
                        );
                        let base_resp = ui.add_sized(
                            Vec2::new(280.0, 24.0),
                            egui::TextEdit::singleline(&mut self.bagrada.base_url_input)
                                .hint_text(DEFAULT_BAGRADA_RANK_SERVER_BASE),
                        );
                        let enter_base =
                            base_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if ui.button("Apply URL").clicked() || enter_base {
                            apply_base = Some(self.bagrada.base_url_input.clone());
                        }
                        if self.state.bagrada_api_base != DEFAULT_BAGRADA_RANK_SERVER_BASE
                            && ui.button("Reset").clicked()
                        {
                            reset_base = true;
                        }
                    });

                    if let Some(err) = &self.bagrada.settings_error {
                        ui.add_space(4.0);
                        ui.label(RichText::new(err).small().color(palette.status_error_text));
                    }
                });
            });

        let ctx = ui.ctx().clone();
        if do_toggle_collapsed {
            self.set_bagrada_account_collapsed(!collapsed);
        }
        if let Some(code) = copy_code {
            ctx.copy_text(code);
            self.status_notice = Some("Copied Bagrada device link code to clipboard.".to_owned());
        }
        if let Some(url) = open_verify
            && let Err(e) = open_url(&url)
        {
            self.bagrada.link_error = Some(e);
            self.bagrada.account_card_collapsed = false;
        }
        if do_connect {
            self.connect_bagrada_room(Some(&ctx));
        }
        if do_disconnect {
            self.disconnect_bagrada_room();
        }
        if do_start_link {
            self.start_bagrada_link(Some(&ctx), true);
        }
        if do_cancel_link {
            self.cancel_bagrada_link();
        }
        if do_unlink {
            self.unlink_bagrada_account();
        }
        if let Some(slug) = apply_slug {
            self.apply_bagrada_title_slug(&slug);
        }
        if reset_base {
            self.apply_bagrada_base_url(DEFAULT_BAGRADA_RANK_SERVER_BASE, Some(&ctx));
        } else if let Some(base) = apply_base {
            self.apply_bagrada_base_url(&base, Some(&ctx));
        }
    }
}
