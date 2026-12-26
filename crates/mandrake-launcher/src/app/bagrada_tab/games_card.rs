use std::ffi::OsString;

use egui::RichText;
use mandrake_tag::tfl::Game;

use super::state::draw_pill_badge;
use crate::app::LauncherApp;
use crate::bagrada_api::{
    StatusGamePreview, StatusInstance, bagrada_title_label, build_metaserver_join_args,
    game_from_bagrada_title, sanitize_metaserver_game_arg,
};
use crate::folders::game_short_label;
use crate::theme::LauncherPalette;

#[derive(Clone, Debug)]
struct DisplayGameRow {
    host_user_id: Option<u32>,
    host_display: String,
    title_slug: String,
    title_badge: String,
    target_game: Option<Game>,
    name: String,
    map: String,
    mode: String,
    players_display: String,
    in_progress: bool,
    joinable: bool,
}

impl LauncherApp {
    fn collect_selected_room_games(&self) -> Vec<DisplayGameRow> {
        let Some(sel_inst) = self.bagrada.selected_instance_id else {
            return Vec::new();
        };
        if self.bagrada.connected_instance_id() == Some(sel_inst) {
            return self
                .bagrada
                .listings
                .iter()
                .map(|l| {
                    let host_user_id = u32::try_from(l.host).ok().filter(|&id| id > 0);
                    let host_display = self
                        .bagrada
                        .member_name(l.host)
                        .map(str::to_owned)
                        .unwrap_or_else(|| {
                            if l.host > 0 {
                                format!("#{}", l.host)
                            } else {
                                "—".to_owned()
                            }
                        });
                    DisplayGameRow {
                        host_user_id,
                        host_display,
                        title_slug: l.title.clone(),
                        title_badge: bagrada_title_label(&l.title),
                        target_game: game_from_bagrada_title(&l.title),
                        name: l.name.clone(),
                        map: if l.map.trim().is_empty() {
                            "—".to_owned()
                        } else {
                            l.map.clone()
                        },
                        mode: if l.mode.trim().is_empty() {
                            "—".to_owned()
                        } else {
                            l.mode.clone()
                        },
                        players_display: if l.max_players > 0 {
                            format!("{}/{}", l.players, l.max_players)
                        } else {
                            l.players.to_string()
                        },
                        in_progress: l.in_progress,
                        joinable: l.joinable && !l.in_progress,
                    }
                })
                .collect();
        }

        let Some(room) = self
            .bagrada
            .instances
            .iter()
            .find(|i| i.instance_id == sel_inst)
            .and_then(StatusInstance::primary_room)
        else {
            return Vec::new();
        };
        let previews: Vec<StatusGamePreview> = room.game_previews();
        previews
            .into_iter()
            .map(|g| {
                let target_game = if g.title.trim().is_empty() {
                    Some(Game::Myth2)
                } else {
                    game_from_bagrada_title(&g.title)
                };
                let title_badge = if g.title.trim().is_empty() {
                    "Myth II".to_owned()
                } else {
                    bagrada_title_label(&g.title)
                };
                let host_display = if !g.host_name.is_empty() {
                    g.host_name
                } else if let Some(uid) = g.host_user_id {
                    format!("#{uid}")
                } else {
                    "—".to_owned()
                };
                let players_display = match (g.players, g.max_players) {
                    (Some(p), Some(m)) if m > 0 => format!("{p}/{m}"),
                    (Some(p), _) => p.to_string(),
                    _ => "—".to_owned(),
                };
                let joinable = g.joinable.unwrap_or(!g.in_progress) && !g.in_progress;
                DisplayGameRow {
                    host_user_id: g.host_user_id,
                    host_display,
                    title_slug: g.title,
                    title_badge,
                    target_game,
                    name: g.name,
                    map: if g.map.is_empty() {
                        "—".to_owned()
                    } else {
                        g.map
                    },
                    mode: if g.mode.is_empty() {
                        "—".to_owned()
                    } else {
                        g.mode
                    },
                    players_display,
                    in_progress: g.in_progress,
                    joinable,
                }
            })
            .collect()
    }

    pub(super) fn render_bagrada_games_card(&mut self, ui: &mut egui::Ui) {
        let palette = LauncherPalette::for_ui(ui);
        let selected_room_id = self.bagrada.selected_room_id();
        let rows = self.collect_selected_room_games();
        let mut pending_join: Option<(Game, Vec<OsString>)> = None;

        Self::section_frame(
            ui,
            "Hosted Games (All Titles)",
            Some(
                "One-click Join switches to that Myth title's preset and plugin profile and enters the hosted lobby.",
            ),
            |ui| {
                if rows.is_empty() {
                    ui.label(
                        RichText::new("No hosted games are currently listed in this room.")
                            .italics()
                            .color(palette.muted_text),
                    );
                    return;
                }

                egui::Grid::new("bagrada_hosted_games_grid")
                    .num_columns(8)
                    .striped(true)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        for hdr in [
                            "Title", "Game", "Host", "Map", "Mode", "Players", "Status", "",
                        ] {
                            ui.label(
                                RichText::new(hdr)
                                    .small()
                                    .strong()
                                    .color(palette.secondary_text),
                            );
                        }
                        ui.end_row();

                        for (idx, row) in rows.iter().enumerate() {
                            draw_pill_badge(
                                ui,
                                &row.title_badge,
                                palette.info_banner_bg,
                                palette.info_banner_border,
                                palette.info_banner_text,
                            );
                            ui.label(RichText::new(&row.name).strong().color(palette.body_text));
                            ui.label(
                                RichText::new(&row.host_display).color(palette.secondary_text),
                            );
                            ui.label(RichText::new(&row.map).color(palette.body_text));
                            ui.label(RichText::new(&row.mode).color(palette.secondary_text));
                            ui.label(
                                RichText::new(&row.players_display)
                                    .monospace()
                                    .color(palette.body_text),
                            );
                            let (status_label, status_color) = if row.in_progress {
                                ("In Progress", palette.status_warn_text)
                            } else if row.joinable {
                                ("Open", palette.status_ok_text)
                            } else {
                                ("Closed", palette.muted_text)
                            };
                            ui.label(
                                RichText::new(status_label)
                                    .small()
                                    .strong()
                                    .color(status_color),
                            );

                            match (selected_room_id, row.target_game) {
                                (Some(room_id), Some(target_game)) => {
                                    let clean_name = sanitize_metaserver_game_arg(&row.name);
                                    let has_join_target =
                                        row.host_user_id.is_some() || clean_name.is_some();
                                    let play_check = self.can_play_game(target_game);
                                    let can_join =
                                        row.joinable && has_join_target && play_check.is_ok();
                                    let disabled_reason = if !row.joinable {
                                        if row.in_progress {
                                            "Game is already in progress.".to_owned()
                                        } else {
                                            "Game lobby is closed.".to_owned()
                                        }
                                    } else if !has_join_target {
                                        "Game listing does not have a valid host or game name."
                                            .to_owned()
                                    } else {
                                        play_check.err().unwrap_or_default()
                                    };
                                    let btn = egui::Button::new(
                                        RichText::new("Join").small().strong().color(if can_join {
                                            palette.play_enabled_text
                                        } else {
                                            palette.play_disabled_text
                                        }),
                                    )
                                    .fill(if can_join {
                                        palette.play_enabled_bg
                                    } else {
                                        palette.play_disabled_bg
                                    });
                                    let resp = ui
                                        .push_id(("bagrada_join_btn", idx), |ui| {
                                            ui.add_enabled(can_join, btn)
                                        })
                                        .inner;
                                    if !can_join {
                                        resp.clone().on_disabled_hover_text(disabled_reason);
                                    } else {
                                        resp.clone().on_hover_text(format!(
                                            "Launch {} and join `{}` in Room {room_id}",
                                            game_short_label(target_game),
                                            clean_name.as_deref().unwrap_or(&row.host_display)
                                        ));
                                    }
                                    if resp.clicked() {
                                        let args = build_metaserver_join_args(
                                            room_id,
                                            row.host_user_id,
                                            clean_name.as_deref(),
                                        );
                                        pending_join = Some((target_game, args));
                                    }
                                }
                                (_, None) => {
                                    ui.add_enabled(false, egui::Button::new("External"))
                                        .on_disabled_hover_text(format!(
                                            "Hosted by external Bagrada API title `{}`.",
                                            row.title_slug
                                        ));
                                }
                                (None, Some(_)) => {
                                    ui.add_enabled(false, egui::Button::new("Join"))
                                        .on_disabled_hover_text("Select a room first.");
                                }
                            }
                            ui.end_row();
                        }
                    });
            },
        );

        if let Some((target_game, args)) = pending_join {
            let ctx = ui.ctx().clone();
            self.launch_bagrada_metaserver_game(&ctx, target_game, &args);
        }
    }
}
