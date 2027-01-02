use std::collections::VecDeque;
use std::sync::Arc;

use mandrake_tag::font::RgbColor;
use mandrake_view::interface_bitmap::InterfaceArt;

use super::{Kind, List};
use crate::controls::carnage::StatsRows;
use crate::controls::game_list::{self, GameRow};
use crate::controls::lobby_rows::{self, ChatRow, PlayerRow};
use crate::controls::mpll::MissingPluginRow;

const COUNTDOWN_TICKS_PER_SECOND: u64 = 30;
const REFRESH_INTERVAL_TICKS: u64 = 60 * 30;
const CHAT_ROWS: usize = 0x400;

pub(super) enum ListPayload {
    None,
    Carnage(Option<StatsRows>),
    Players {
        rows: Vec<PlayerRow>,
        nepi: Option<Arc<InterfaceArt>>,
        last_refresh_tick: Option<u64>,
        refresh_needed: bool,
    },
    Games {
        rows: Vec<GameRow>,
        negi: Option<Arc<InterfaceArt>>,
        last_countdown_tick: Option<u64>,
    },
    Chat {
        rows: VecDeque<ChatRow>,
        base: usize,
    },
    MissingPlugins {
        rows: Vec<MissingPluginRow>,
        url_click: Option<usize>,
        sba: Option<Arc<InterfaceArt>>,
    },
}

impl List {
    pub fn set_carnage_rows(&mut self, rows: StatsRows) {
        self.clear();
        for index in 0..rows.len() {
            self.add_row(b"", index as i32, true);
        }
        self.payload = ListPayload::Carnage(Some(rows));
    }

    pub fn set_player_rows(&mut self, rows: Vec<PlayerRow>, nepi: Option<Arc<InterfaceArt>>) {
        let chosen = self.selected_value();
        let (first, within) = (self.first, self.within);
        self.line_height = self.player_row_height();
        self.rows.clear();
        for row in &rows {
            self.add_row(&row.name, row.id, !row.dimmed);
        }
        match &mut self.payload {
            ListPayload::Players {
                rows: slot,
                nepi: art,
                ..
            } => {
                *slot = rows;
                *art = nepi;
            }
            _ => {
                self.payload = ListPayload::Players {
                    rows,
                    nepi,
                    last_refresh_tick: None,
                    refresh_needed: false,
                };
            }
        }
        if let Some(id) = chosen {
            self.select_value(id);
        }
        if first < self.rows.len() {
            self.first = first;
            self.within = within;
        }
        self.layout();
    }

    pub fn set_game_rows(
        &mut self,
        rows: Vec<GameRow>,
        negi: Option<Arc<InterfaceArt>>,
        now_tick: u64,
    ) {
        let chosen = self.selected_value();
        let (first, within) = (self.first, self.within);
        let effective_negi = match &mut self.payload {
            ListPayload::Games { negi: art, .. } => {
                if let Some(new_art) = negi {
                    *art = Some(new_art);
                }
                art.clone()
            }
            _ => negi,
        };
        self.line_height =
            game_list::row_height_for_font(effective_negi.as_ref(), self.font_line_height());
        self.rows.clear();
        for row in &rows {
            self.add_row(&row.name, row.game_id as i32, true);
        }
        self.payload = ListPayload::Games {
            rows,
            negi: effective_negi,
            last_countdown_tick: Some(now_tick),
        };
        if let Some(id) = chosen {
            self.select_value(id);
        }
        if first < self.rows.len() {
            self.first = first;
            self.within = within;
        }
        self.layout();
    }

    pub fn game_rows(&self) -> &[GameRow] {
        match &self.payload {
            ListPayload::Games { rows, .. } => rows,
            _ => &[],
        }
    }

    pub fn selected_game_id(&self) -> Option<u32> {
        self.selected_value().map(|v| v as u32)
    }

    pub fn take_refresh_needed(&mut self) -> bool {
        match &mut self.payload {
            ListPayload::Players { refresh_needed, .. } => std::mem::take(refresh_needed),
            _ => false,
        }
    }

    pub fn reset_refresh_timer(&mut self, now_tick: u64) {
        if let ListPayload::Players {
            last_refresh_tick,
            refresh_needed,
            ..
        } = &mut self.payload
        {
            *last_refresh_tick = Some(now_tick);
            *refresh_needed = false;
        }
    }

    pub const fn needs_idle_timer(&self) -> bool {
        matches!(self.kind, Kind::Games | Kind::Buddies | Kind::Order)
    }

    pub fn set_missing_plugin_rows(&mut self, rows: Vec<MissingPluginRow>) {
        self.clear();
        for (index, row) in rows.iter().enumerate() {
            self.add_row(&row.name, index as i32, true);
        }
        match &mut self.payload {
            ListPayload::MissingPlugins {
                rows: slot,
                url_click,
                ..
            } => {
                *slot = rows;
                *url_click = None;
            }
            _ => {
                self.payload = ListPayload::MissingPlugins {
                    rows,
                    url_click: None,
                    sba: None,
                };
            }
        }
    }

    pub fn take_missing_plugin_url_click(&mut self) -> Option<usize> {
        match &mut self.payload {
            ListPayload::MissingPlugins { url_click, .. } => url_click.take(),
            _ => None,
        }
    }

    pub fn player_row(&self, id: i32) -> Option<&PlayerRow> {
        match &self.payload {
            ListPayload::Players { rows, .. } => rows.iter().find(|p| p.id == id),
            _ => None,
        }
    }

    pub fn add_chat(&mut self, name: &[u8], color: RgbColor, text: &[u8]) {
        self.add_chat_of_kind(0, name, color, text);
    }

    pub fn add_chat_of_kind(&mut self, kind: i16, name: &[u8], color: RgbColor, text: &[u8]) {
        let Some(family) = self.family.clone() else {
            return;
        };
        if !matches!(self.payload, ListPayload::Chat { .. }) {
            self.payload = ListPayload::Chat {
                rows: VecDeque::new(),
                base: 0,
            };
        }
        let width = self.bounds.width() - lobby_rows::chat_wrap_margin(&family);
        let pieces = lobby_rows::wrap_chat(&family, &self.locale, text, width);
        for piece in pieces {
            let value = match &mut self.payload {
                ListPayload::Chat { rows, base } => {
                    let value = (*base + rows.len()) as i32;
                    rows.push_back(ChatRow {
                        kind,
                        name: name.to_vec(),
                        color,
                        text: piece,
                    });
                    value
                }
                _ => continue,
            };
            self.add_row(b"", value, true);
        }
        let mut trimmed = false;
        while self.rows.len() > CHAT_ROWS {
            self.rows.remove(0);
            trimmed = true;
        }
        if let ListPayload::Chat { rows, base } = &mut self.payload {
            while rows.len() > CHAT_ROWS {
                rows.pop_front();
                *base += 1;
            }
        }
        if trimmed {
            self.layout();
        }
        let (view, end) = (self.view_height(), self.content_end());
        if end > view {
            self.set_scroll(end - view);
        }
    }

    pub(super) fn tick_payload(&mut self, visible: bool, now_tick: u64) -> bool {
        match (self.kind, &mut self.payload) {
            (
                Kind::Games,
                ListPayload::Games {
                    rows,
                    last_countdown_tick,
                    ..
                },
            ) => {
                let Some(last) = *last_countdown_tick else {
                    *last_countdown_tick = Some(now_tick);
                    return false;
                };
                let delta = now_tick.saturating_sub(last);
                if delta < COUNTDOWN_TICKS_PER_SECOND {
                    return false;
                }
                let secs = delta / COUNTDOWN_TICKS_PER_SECOND;
                *last_countdown_tick = Some(last + secs * COUNTDOWN_TICKS_PER_SECOND);
                let mut changed = false;
                for g in rows {
                    if g.tick_second(secs as i32) {
                        changed = true;
                    }
                }
                changed
            }
            (
                Kind::Buddies | Kind::Order,
                ListPayload::Players {
                    last_refresh_tick,
                    refresh_needed,
                    ..
                },
            ) => {
                if !visible {
                    return false;
                }
                let Some(last) = *last_refresh_tick else {
                    *last_refresh_tick = Some(now_tick);
                    return false;
                };
                if now_tick.saturating_sub(last) >= REFRESH_INTERVAL_TICKS {
                    *last_refresh_tick = Some(now_tick);
                    *refresh_needed = true;
                }
                false
            }
            _ => false,
        }
    }
}
