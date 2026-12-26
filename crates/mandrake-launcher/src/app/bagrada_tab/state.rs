use std::collections::VecDeque;
use std::path::Path;

use egui::{Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use mandrake_tag::tfl::Game;

use crate::bagrada_api::{
    ApprovedTitle, BagradaWorkerHandle, LinkStart, RoomListing, RoomMember, StatusInstance,
    WelcomeRoom, game_from_bagrada_title, has_device_key,
};
use crate::theme::LauncherPalette;

pub(super) const MAX_CHAT_HISTORY: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) enum BagradaConnectionPhase {
    Disconnected,
    Connecting {
        instance_id: Option<i32>,
    },
    Connected {
        instance_id: i32,
        room: WelcomeRoom,
        you: RoomMember,
        companion: bool,
    },
    Reconnecting {
        in_seconds: u64,
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) enum BagradaChatLine {
    Chat {
        from: u64,
        name: String,
        text: String,
    },
    WhisperIn {
        from: u64,
        name: String,
        text: String,
    },
    WhisperOut {
        to: u64,
        to_name: String,
        text: String,
    },
    Notice {
        text: String,
        is_error: bool,
    },
}

pub(in crate::app) struct BagradaTabState {
    pub(in crate::app) worker: Option<BagradaWorkerHandle>,
    pub(in crate::app) initial_refresh_done: bool,
    pub(in crate::app) refreshing_status: bool,
    pub(in crate::app) status_error: Option<String>,
    pub(in crate::app) instances: Vec<StatusInstance>,
    pub(in crate::app) approved_titles: Vec<ApprovedTitle>,
    pub(in crate::app) selected_instance_id: Option<i32>,
    pub(in crate::app) has_linked_key: bool,
    pub(in crate::app) account_card_collapsed: bool,
    pub(in crate::app) force_open_api_settings: bool,
    pub(in crate::app) link_prompt: Option<(String, LinkStart)>,
    pub(in crate::app) link_error: Option<String>,
    pub(in crate::app) connection_phase: BagradaConnectionPhase,
    pub(in crate::app) connection_error: Option<String>,
    pub(in crate::app) members: Vec<RoomMember>,
    pub(in crate::app) listings: Vec<RoomListing>,
    pub(in crate::app) selected_member_id: Option<u64>,
    pub(in crate::app) whisper_mode: bool,
    pub(in crate::app) chat_log: VecDeque<BagradaChatLine>,
    pub(in crate::app) chat_input: String,
    pub(in crate::app) refocus_chat_input: bool,
    pub(in crate::app) title_slug_input: String,
    pub(in crate::app) base_url_input: String,
    pub(in crate::app) settings_error: Option<String>,
}

impl BagradaTabState {
    pub(in crate::app) fn new(
        config_dir: &Path,
        api_base: &str,
        api_title: &str,
        last_instance: Option<i32>,
        persisted_collapsed: Option<bool>,
    ) -> Self {
        let has_linked_key = has_device_key(config_dir, api_title);
        Self {
            worker: None,
            initial_refresh_done: false,
            refreshing_status: false,
            status_error: None,
            instances: Vec::new(),
            approved_titles: Vec::new(),
            selected_instance_id: last_instance,
            has_linked_key,
            account_card_collapsed: persisted_collapsed.unwrap_or(has_linked_key),
            force_open_api_settings: false,
            link_prompt: None,
            link_error: None,
            connection_phase: BagradaConnectionPhase::Disconnected,
            connection_error: None,
            members: Vec::new(),
            listings: Vec::new(),
            selected_member_id: None,
            whisper_mode: false,
            chat_log: VecDeque::new(),
            chat_input: String::new(),
            refocus_chat_input: false,
            title_slug_input: api_title.to_owned(),
            base_url_input: api_base.to_owned(),
            settings_error: None,
        }
    }

    pub(in crate::app) fn push_chat_line(&mut self, line: BagradaChatLine) {
        while self.chat_log.len() >= MAX_CHAT_HISTORY {
            self.chat_log.pop_front();
        }
        self.chat_log.push_back(line);
    }

    pub(in crate::app) fn sort_members(&mut self) {
        self.members.sort_by(|a, b| {
            a.system
                .cmp(&b.system)
                .then_with(|| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                })
                .then_with(|| a.user_id.cmp(&b.user_id))
        });
    }

    pub(in crate::app) fn sort_listings(&mut self) {
        self.listings.sort_by(|a, b| {
            a.in_progress
                .cmp(&b.in_progress)
                .then_with(|| b.joinable.cmp(&a.joinable))
                .then_with(|| a.title.cmp(&b.title))
                .then_with(|| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                })
                .then_with(|| a.host.cmp(&b.host))
        });
    }

    pub(in crate::app) fn connected_instance_id(&self) -> Option<i32> {
        match &self.connection_phase {
            BagradaConnectionPhase::Connected { instance_id, .. } => Some(*instance_id),
            _ => None,
        }
    }

    pub(in crate::app) fn is_connected(&self) -> bool {
        matches!(
            self.connection_phase,
            BagradaConnectionPhase::Connected { .. }
        )
    }

    pub(in crate::app) fn is_session_active(&self) -> bool {
        !matches!(self.connection_phase, BagradaConnectionPhase::Disconnected)
    }

    pub(in crate::app) fn selected_room_id(&self) -> Option<i16> {
        let sel = self.selected_instance_id?;
        if let BagradaConnectionPhase::Connected {
            instance_id, room, ..
        } = &self.connection_phase
            && *instance_id == sel
            && let Some(id) = room.room_id_i16()
        {
            return Some(id);
        }
        self.instances
            .iter()
            .find(|i| i.instance_id == sel)
            .and_then(StatusInstance::primary_room)
            .and_then(|r| r.room_id_i16())
    }

    pub(in crate::app) fn member_name(&self, user_id: u64) -> Option<&str> {
        self.members
            .iter()
            .find(|m| m.user_id == user_id)
            .map(|m| m.name.as_str())
    }
}

pub(super) fn draw_pill_badge(
    ui: &mut egui::Ui,
    text: &str,
    fill: Color32,
    border: Color32,
    text_color: Color32,
) {
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, border))
        .inner_margin(Margin::symmetric(6, 1))
        .corner_radius(CornerRadius::same(8))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().strong().color(text_color));
        });
}

pub(super) fn draw_color_swatch(ui: &mut egui::Ui, palette: &LauncherPalette, rgb24: u32) {
    let r = ((rgb24 >> 16) & 0xff) as u8;
    let g = ((rgb24 >> 8) & 0xff) as u8;
    let b = (rgb24 & 0xff) as u8;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(2), Color32::from_rgb(r, g, b));
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(2),
            Stroke::new(1.0, palette.card_border),
            egui::StrokeKind::Inside,
        );
    }
}

pub(super) fn chat_line_layout_job(
    prefix: &str,
    prefix_color: Color32,
    body: &str,
    body_color: Color32,
    body_italics: bool,
) -> egui::text::LayoutJob {
    let font_id = egui::FontId::new(13.5, egui::FontFamily::Proportional);
    let mut job = egui::text::LayoutJob::default();
    job.append(
        prefix,
        0.0,
        egui::TextFormat {
            font_id: font_id.clone(),
            color: prefix_color,
            ..Default::default()
        },
    );
    job.append(
        body,
        0.0,
        egui::TextFormat {
            font_id,
            color: body_color,
            italics: body_italics,
            ..Default::default()
        },
    );
    job
}

pub(super) fn member_tag_badge(tag: &str, game: &str, system: bool) -> String {
    if system {
        return "[Discord]".to_owned();
    }
    let trimmed_tag = tag.trim();
    if !trimmed_tag.is_empty() {
        return format!("[{}]", trimmed_tag.to_ascii_uppercase());
    }
    match game_from_bagrada_title(game) {
        Some(Game::Myth2) => "[M2]".to_owned(),
        Some(Game::Tfl) => "[TFL]".to_owned(),
        Some(Game::Myth3) => "[M3]".to_owned(),
        None => {
            let trimmed_game = game.trim();
            if trimmed_game.is_empty() {
                String::new()
            } else {
                let short: String = trimmed_game.chars().take(4).collect();
                format!("[{}]", short.to_ascii_uppercase())
            }
        }
    }
}
