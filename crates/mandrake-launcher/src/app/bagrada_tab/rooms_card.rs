use std::ffi::OsString;

use egui::{CornerRadius, Margin, RichText, Stroke};
use mandrake_session::metaserver::{ROOM_TYPE_RANKED, ROOM_TYPE_TOURNAMENT};
use mandrake_tag::tfl::Game;

use super::state::{BagradaConnectionPhase, draw_pill_badge};
use crate::app::{ALL_GAMES, LauncherApp};
use crate::bagrada_api::{StatusRoom, build_metaserver_host_args, build_metaserver_room_args};
use crate::folders::game_short_label;
use crate::theme::LauncherPalette;

#[derive(Clone, Debug)]
struct RoomCardSummary {
    instance_id: i32,
    room_id: i32,
    room_name: Option<String>,
    players: u32,
    games: u32,
    room_type: i16,
    requires_films: bool,
    has_api: bool,
}

impl LauncherApp {
    pub(super) fn render_bagrada_rooms_card(&mut self, ui: &mut egui::Ui) {
        let palette = LauncherPalette::for_ui(ui);
        let mut clicked_refresh = false;
        let mut clicked_instance: Option<i32> = None;
        let mut quick_launch: Option<(Game, Vec<OsString>)> = None;

        let selected_inst = self.bagrada.selected_instance_id;
        let selected_room_id = self.bagrada.selected_room_id();
        let connected_inst = self.bagrada.connected_instance_id();

        Self::section_frame(
            ui,
            "Bagrada Metaserver Rooms",
            Some(
                "Browse live multi-title Bagrada rooms and launch straight into Myth II, The Fallen Lords, or Myth III.",
            ),
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    let refresh_btn = ui.add_enabled(
                        !self.bagrada.refreshing_status,
                        egui::Button::new("Refresh Rooms"),
                    );
                    if refresh_btn.clicked() {
                        clicked_refresh = true;
                    }
                    if self.bagrada.refreshing_status {
                        ui.spinner();
                        ui.label(
                            RichText::new("Refreshing Bagrada status...")
                                .small()
                                .color(palette.secondary_text),
                        );
                    } else if let Some(err) = &self.bagrada.status_error {
                        ui.label(RichText::new(err).small().color(palette.status_error_text));
                    } else if self.bagrada.instances.is_empty() {
                        ui.label(
                            RichText::new("Click Refresh Rooms to load live Bagrada instances.")
                                .small()
                                .color(palette.muted_text),
                        );
                    }
                });

                let mut room_cards: Vec<RoomCardSummary> = self
                    .bagrada
                    .instances
                    .iter()
                    .map(|inst| {
                        let room = inst.primary_room();
                        let mut room_id = room.map_or(0, |r| r.room_id);
                        let mut players = room.map_or(0, |r| r.player_count);
                        let mut games = room.map_or(0, |r| r.game_count);
                        if let BagradaConnectionPhase::Connected {
                            instance_id,
                            room: live_room,
                            ..
                        } = &self.bagrada.connection_phase
                            && *instance_id == inst.instance_id
                        {
                            room_id = live_room.room_id;
                            players =
                                self.bagrada.members.iter().filter(|m| !m.system).count() as u32;
                            games = self.bagrada.listings.len() as u32;
                        }
                        RoomCardSummary {
                            instance_id: inst.instance_id,
                            room_id,
                            room_name: room.and_then(StatusRoom::display_name).map(str::to_owned),
                            players,
                            games,
                            room_type: room.map_or(0, |r| r.room_type),
                            requires_films: room.is_some_and(|r| r.requires_films),
                            has_api: inst.has_api_url(),
                        }
                    })
                    .collect();

                if let BagradaConnectionPhase::Connected {
                    instance_id, room, ..
                } = &self.bagrada.connection_phase
                    && !room_cards.iter().any(|c| c.instance_id == *instance_id)
                {
                    let players = self.bagrada.members.iter().filter(|m| !m.system).count() as u32;
                    let games = self.bagrada.listings.len() as u32;
                    room_cards.push(RoomCardSummary {
                        instance_id: *instance_id,
                        room_id: room.room_id,
                        room_name: None,
                        players,
                        games,
                        room_type: 0,
                        requires_films: false,
                        has_api: true,
                    });
                }

                if !room_cards.is_empty() {
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        for card_info in &room_cards {
                            let is_selected = selected_inst == Some(card_info.instance_id);
                            let is_live = connected_inst == Some(card_info.instance_id);
                            let card = ui.scope_builder(
                                egui::UiBuilder::new()
                                    .id_salt(("bagrada_room_card", card_info.instance_id))
                                    .sense(egui::Sense::click()),
                                |ui| {
                                    let resp = ui.response();
                                    let hovered = resp.hovered();
                                    if hovered && !is_selected {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    let (fill, stroke) = if is_selected {
                                        (
                                            palette.card_selected_bg,
                                            Stroke::new(1.5, palette.card_selected_border),
                                        )
                                    } else if hovered {
                                        (
                                            palette.card_hover_bg,
                                            Stroke::new(1.0, palette.card_hover_border),
                                        )
                                    } else {
                                        (palette.chrome_bg, Stroke::new(1.0, palette.card_border))
                                    };
                                    egui::Frame::group(ui.style())
                                        .fill(fill)
                                        .stroke(stroke)
                                        .inner_margin(Margin::symmetric(10, 7))
                                        .corner_radius(CornerRadius::same(7))
                                        .show(ui, |ui| {
                                            ui.style_mut().interaction.selectable_labels = false;
                                            ui.horizontal(|ui| {
                                                let title = match card_info.room_name.as_deref() {
                                                    Some(name) => {
                                                        format!(
                                                            "Room {} ({name})",
                                                            card_info.room_id
                                                        )
                                                    }
                                                    None => format!("Room {}", card_info.room_id),
                                                };
                                                ui.label(RichText::new(title).strong().color(
                                                    if is_selected {
                                                        palette.title_text
                                                    } else {
                                                        palette.heading_text
                                                    },
                                                ));
                                                ui.label(
                                                    RichText::new(format!(
                                                        "#{}",
                                                        card_info.instance_id
                                                    ))
                                                    .small()
                                                    .color(palette.muted_text),
                                                );
                                                if is_live {
                                                    draw_pill_badge(
                                                        ui,
                                                        "Live",
                                                        palette.play_enabled_bg,
                                                        palette.play_enabled_bg,
                                                        palette.play_enabled_text,
                                                    );
                                                }
                                            });
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{} players · {} games",
                                                        card_info.players, card_info.games
                                                    ))
                                                    .small()
                                                    .color(palette.secondary_text),
                                                );
                                                if card_info.room_type == ROOM_TYPE_RANKED {
                                                    draw_pill_badge(
                                                        ui,
                                                        "Ranked",
                                                        palette.selected_badge_bg,
                                                        palette.selected_badge_border,
                                                        palette.selected_badge_text,
                                                    );
                                                } else if card_info.room_type
                                                    == ROOM_TYPE_TOURNAMENT
                                                {
                                                    draw_pill_badge(
                                                        ui,
                                                        "Tournament",
                                                        palette.warn_banner_bg,
                                                        palette.warn_banner_border,
                                                        palette.warn_banner_text,
                                                    );
                                                }
                                                if card_info.requires_films {
                                                    draw_pill_badge(
                                                        ui,
                                                        "Films",
                                                        palette.info_banner_bg,
                                                        palette.info_banner_border,
                                                        palette.info_banner_text,
                                                    );
                                                }
                                                if !card_info.has_api {
                                                    ui.label(
                                                        RichText::new("(No API)")
                                                            .small()
                                                            .color(palette.muted_text),
                                                    );
                                                }
                                            });
                                        });
                                },
                            );
                            if card.response.clicked() {
                                clicked_instance = Some(card_info.instance_id);
                            }
                        }
                    });
                }

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    let room_desc = match selected_room_id {
                        Some(rid) => format!("Quick Launch in Room {rid}:"),
                        None => "Quick Launch (select a room above):".to_owned(),
                    };
                    ui.label(
                        RichText::new(room_desc)
                            .small()
                            .strong()
                            .color(palette.secondary_text),
                    );
                    for game in ALL_GAMES {
                        let short = game_short_label(game);
                        let play_check = self.can_play_game(game);
                        let enabled = selected_room_id.is_some() && play_check.is_ok();
                        let disabled_tip = match (&selected_room_id, &play_check) {
                            (None, _) => "Select a live Bagrada room first.".to_owned(),
                            (_, Err(reason)) => reason.clone(),
                            _ => String::new(),
                        };

                        let open_resp = ui
                            .add_enabled(enabled, egui::Button::new(format!("Open {short}")))
                            .on_hover_text(format!(
                                "Launch {short} directly into the selected Bagrada room"
                            ));
                        if !enabled {
                            open_resp.clone().on_disabled_hover_text(&disabled_tip);
                        }
                        if open_resp.clicked()
                            && let Some(rid) = selected_room_id
                        {
                            quick_launch = Some((game, build_metaserver_room_args(rid)));
                        }

                        let host_resp = ui
                            .add_enabled(enabled, egui::Button::new(format!("Host {short}")))
                            .on_hover_text(format!(
                                "Launch {short}, enter the selected Bagrada room, and host a game"
                            ));
                        if !enabled {
                            host_resp.clone().on_disabled_hover_text(&disabled_tip);
                        }
                        if host_resp.clicked()
                            && let Some(rid) = selected_room_id
                        {
                            quick_launch = Some((game, build_metaserver_host_args(rid)));
                        }
                    }
                });
            },
        );

        let ctx = ui.ctx().clone();
        if clicked_refresh {
            self.trigger_bagrada_refresh(Some(&ctx), false);
        }
        if let Some(inst_id) = clicked_instance {
            self.select_bagrada_instance(inst_id);
        }
        if let Some((target_game, args)) = quick_launch {
            self.launch_bagrada_metaserver_game(&ctx, target_game, &args);
        }
    }
}
