use egui::{Color32, CornerRadius, Margin, RichText, Stroke, Vec2};

use super::state::{BagradaChatLine, chat_line_layout_job, draw_color_swatch, member_tag_badge};
use crate::app::LauncherApp;
use crate::bagrada_api::{StatusInstance, StatusPlayerPreview, StatusRoom};
use crate::theme::LauncherPalette;

impl LauncherApp {
    pub(super) fn render_bagrada_members_and_chat_card(&mut self, ui: &mut egui::Ui) {
        let palette = LauncherPalette::for_ui(ui);
        let sel_inst = self.bagrada.selected_instance_id;
        let live_for_selected =
            sel_inst.is_some() && self.bagrada.connected_instance_id() == sel_inst;
        let is_connected = self.bagrada.is_connected();

        let preview_players: Vec<StatusPlayerPreview> = if live_for_selected {
            Vec::new()
        } else {
            sel_inst
                .and_then(|id| self.bagrada.instances.iter().find(|i| i.instance_id == id))
                .and_then(StatusInstance::primary_room)
                .map(StatusRoom::player_previews)
                .unwrap_or_default()
        };

        let mut send_now = false;

        Self::section_frame(
            ui,
            "Room Members & Chat",
            Some(
                "Click a room member to whisper or target moderation dot-commands (.mute, .block). Room chat reaches Myth players and Bagrada's Discord.",
            ),
            |ui| {
                let wide = ui.available_width() >= 680.0;
                if wide {
                    ui.horizontal_top(|ui| {
                        let members_w = 245.0;
                        ui.allocate_ui_with_layout(
                            Vec2::new(members_w, 300.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                self.render_bagrada_members_list(
                                    ui,
                                    &palette,
                                    live_for_selected,
                                    &preview_players,
                                    true,
                                );
                            },
                        );
                        ui.separator();
                        ui.vertical(|ui| {
                            ui.set_width(ui.available_width());
                            send_now |= self.render_bagrada_chat_panel(ui, &palette, is_connected);
                        });
                    });
                } else {
                    self.render_bagrada_members_list(
                        ui,
                        &palette,
                        live_for_selected,
                        &preview_players,
                        false,
                    );
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(6.0);
                    send_now |= self.render_bagrada_chat_panel(ui, &palette, is_connected);
                }
            },
        );

        if send_now {
            self.send_bagrada_chat_input();
        }
    }

    fn render_bagrada_members_list(
        &mut self,
        ui: &mut egui::Ui,
        palette: &LauncherPalette,
        live_for_selected: bool,
        preview_players: &[StatusPlayerPreview],
        side_by_side: bool,
    ) {
        let count_label = if live_for_selected {
            format!("Members ({})", self.bagrada.members.len())
        } else {
            format!("Lobby Preview ({})", preview_players.len())
        };
        ui.label(
            RichText::new(count_label)
                .size(13.5)
                .strong()
                .color(palette.secondary_text),
        );
        ui.add_space(4.0);

        egui::Frame::new()
            .fill(palette.chrome_bg)
            .stroke(Stroke::new(1.0, palette.card_border))
            .inner_margin(Margin::same(6))
            .corner_radius(CornerRadius::same(6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical()
                    .id_salt("bagrada_members_scroll")
                    .max_height(if side_by_side { 260.0 } else { 160.0 })
                    .auto_shrink([false, !side_by_side])
                    .show(ui, |ui| {
                        if live_for_selected {
                            if self.bagrada.members.is_empty() {
                                ui.label(
                                    RichText::new("No members in room.")
                                        .size(13.0)
                                        .italics()
                                        .color(palette.muted_text),
                                );
                                return;
                            }
                            let snapshot = self.bagrada.members.clone();
                            for m in &snapshot {
                                let selected = self.bagrada.selected_member_id == Some(m.user_id);
                                let row = ui.scope_builder(
                                    egui::UiBuilder::new()
                                        .id_salt(("bagrada_member", m.user_id))
                                        .sense(egui::Sense::click()),
                                    |ui| {
                                        let hovered = ui.response().hovered();
                                        let fill = if selected {
                                            palette.card_selected_bg
                                        } else if hovered {
                                            palette.card_hover_bg
                                        } else {
                                            Color32::TRANSPARENT
                                        };
                                        egui::Frame::new()
                                            .fill(fill)
                                            .inner_margin(Margin::symmetric(5, 3))
                                            .corner_radius(CornerRadius::same(4))
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.style_mut().interaction.selectable_labels =
                                                    false;
                                                ui.horizontal_wrapped(|ui| {
                                                    if !m.system {
                                                        draw_color_swatch(
                                                            ui,
                                                            palette,
                                                            m.primary_color,
                                                        );
                                                    }
                                                    let badge =
                                                        member_tag_badge(&m.tag, &m.game, m.system);
                                                    if !badge.is_empty() {
                                                        ui.label(
                                                            RichText::new(badge)
                                                                .size(12.5)
                                                                .monospace()
                                                                .color(palette.accent_text),
                                                        );
                                                    }
                                                    ui.label(
                                                        RichText::new(&m.name)
                                                            .size(13.5)
                                                            .strong()
                                                            .color(palette.body_text),
                                                    );
                                                    if !m.team.trim().is_empty() {
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "({})",
                                                                m.team.trim()
                                                            ))
                                                            .small()
                                                            .color(palette.muted_text),
                                                        );
                                                    }
                                                    if m.in_game {
                                                        ui.label(
                                                            RichText::new("in game")
                                                                .small()
                                                                .italics()
                                                                .color(palette.status_warn_text),
                                                        );
                                                    }
                                                });
                                            });
                                    },
                                );
                                if row.response.clicked() && !m.system {
                                    if selected {
                                        self.bagrada.selected_member_id = None;
                                        self.bagrada.whisper_mode = false;
                                    } else {
                                        self.bagrada.selected_member_id = Some(m.user_id);
                                        self.bagrada.whisper_mode = true;
                                    }
                                }
                            }
                        } else if preview_players.is_empty() {
                            ui.label(
                                RichText::new(
                                    "Connect room chat to view live members, or refresh status.",
                                )
                                .size(13.0)
                                .italics()
                                .color(palette.muted_text),
                            );
                        } else {
                            for p in preview_players {
                                ui.horizontal_wrapped(|ui| {
                                    if let Some(rgb) = p.primary_color {
                                        draw_color_swatch(ui, palette, rgb);
                                    }
                                    let badge = member_tag_badge(&p.tag, &p.game, false);
                                    if !badge.is_empty() {
                                        ui.label(
                                            RichText::new(badge)
                                                .size(12.5)
                                                .monospace()
                                                .color(palette.accent_text),
                                        );
                                    }
                                    ui.label(
                                        RichText::new(&p.name)
                                            .size(13.5)
                                            .strong()
                                            .color(palette.body_text),
                                    );
                                    if !p.team.trim().is_empty() {
                                        ui.label(
                                            RichText::new(format!("({})", p.team.trim()))
                                                .small()
                                                .color(palette.muted_text),
                                        );
                                    }
                                    if p.in_game {
                                        ui.label(
                                            RichText::new("in game")
                                                .small()
                                                .italics()
                                                .color(palette.status_warn_text),
                                        );
                                    }
                                });
                            }
                        }
                    });
            });
    }

    fn render_bagrada_chat_panel(
        &mut self,
        ui: &mut egui::Ui,
        palette: &LauncherPalette,
        is_connected: bool,
    ) -> bool {
        let mut send_now = false;

        egui::Frame::new()
            .fill(palette.chrome_bg)
            .stroke(Stroke::new(1.0, palette.card_border))
            .inner_margin(Margin::same(8))
            .corner_radius(CornerRadius::same(6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical()
                    .id_salt("bagrada_chat_scroll")
                    .stick_to_bottom(true)
                    .max_height(260.0)
                    .min_scrolled_height(180.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        if self.bagrada.chat_log.is_empty() {
                            let placeholder = if is_connected {
                                "Connected to Bagrada room chat. Type below to chat or run .help."
                            } else {
                                "Link your Bagrada account and click Connect Room Chat to join live room chat."
                            };
                            ui.add(
                                egui::Label::new(
                                    RichText::new(placeholder)
                                        .size(13.5)
                                        .italics()
                                        .color(palette.muted_text),
                                )
                                .wrap(),
                            );
                        } else {
                            for line in &self.bagrada.chat_log {
                                match line {
                                    BagradaChatLine::Chat { name, text, .. } => {
                                        let job = chat_line_layout_job(
                                            &format!("{name}: "),
                                            palette.title_text,
                                            text,
                                            palette.body_text,
                                            false,
                                        );
                                        ui.add(egui::Label::new(job).wrap());
                                    }
                                    BagradaChatLine::WhisperIn { name, text, .. } => {
                                        let job = chat_line_layout_job(
                                            &format!("[whisper from {name}]: "),
                                            palette.accent_text,
                                            text,
                                            palette.accent_text,
                                            true,
                                        );
                                        ui.add(egui::Label::new(job).wrap());
                                    }
                                    BagradaChatLine::WhisperOut { to_name, text, .. } => {
                                        let job = chat_line_layout_job(
                                            &format!("[whisper to {to_name}]: "),
                                            palette.accent_text,
                                            text,
                                            palette.accent_text,
                                            true,
                                        );
                                        ui.add(egui::Label::new(job).wrap());
                                    }
                                    BagradaChatLine::Notice { text, is_error } => {
                                        let color = if *is_error {
                                            palette.status_warn_text
                                        } else {
                                            palette.secondary_text
                                        };
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(format!("* {text}"))
                                                    .size(13.5)
                                                    .color(color),
                                            )
                                            .wrap(),
                                        );
                                    }
                                }
                            }
                        }
                    });
            });

        ui.add_space(6.0);
        let selected_target = self.bagrada.selected_member_id.map(|uid| {
            let name = self.bagrada.member_name(uid).unwrap_or("Player").to_owned();
            (uid, name)
        });
        if let Some((_, ref target_name)) = selected_target {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("Target: {target_name}"))
                        .small()
                        .strong()
                        .color(palette.accent_text),
                );
                if ui
                    .selectable_label(self.bagrada.whisper_mode, RichText::new("Whisper").small())
                    .clicked()
                {
                    self.bagrada.whisper_mode = true;
                }
                if ui
                    .selectable_label(
                        !self.bagrada.whisper_mode,
                        RichText::new("Room Chat / Command").small(),
                    )
                    .clicked()
                {
                    self.bagrada.whisper_mode = false;
                }
                if ui.small_button("Clear Target").clicked() {
                    self.bagrada.selected_member_id = None;
                    self.bagrada.whisper_mode = false;
                }
            });
            ui.add_space(4.0);
        }

        let hint = match (&selected_target, self.bagrada.whisper_mode) {
            (_, _) if !is_connected => "Connect room chat to send messages...".to_owned(),
            (Some((_, name)), true) => format!("Whisper to {name}..."),
            (Some((_, name)), false) => {
                format!("Say to room (target: {name} for .mute / .block)...")
            }
            (None, _) => "Say to room (or .help, .time, .mutelist)...".to_owned(),
        };

        ui.add_enabled_ui(is_connected, |ui| {
            ui.horizontal(|ui| {
                let send_btn_reserve = 66.0;
                let input_w = (ui.available_width() - send_btn_reserve).max(120.0);
                let resp = ui.add_sized(
                    Vec2::new(input_w, 28.0),
                    egui::TextEdit::singleline(&mut self.bagrada.chat_input)
                        .font(egui::FontId::new(13.5, egui::FontFamily::Proportional))
                        .hint_text(hint),
                );
                if self.bagrada.refocus_chat_input {
                    resp.request_focus();
                    self.bagrada.refocus_chat_input = false;
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    send_now = true;
                }
                let can_send = is_connected && !self.bagrada.chat_input.trim().is_empty();
                if ui
                    .add_enabled(can_send, egui::Button::new("Send"))
                    .clicked()
                {
                    send_now = true;
                }
            });
        });

        send_now
    }
}
