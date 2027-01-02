use std::cell::RefCell;

use mandrake_render::overlay::{OverlayDraw, OverlayImage, OverlayLayer, OverlayRenderer};
use mandrake_tag::font::{Bitmap32, FontFamily, STYLE_PLAIN, TextLocale, string_width, text_flags};

use crate::spectator::{SpectatorLobbySnapshot, SpectatorPhase, SpectatorStatus};

use super::render::{
    BG_DARK, BORDER_TINT, BTN_HOVER, TEXT_ACCENT, TEXT_MUTED, TEXT_PRIMARY, bitmap_to_rgba,
    draw_label, push_rect_border, rgb8, truncate_chars,
};
use super::{
    KillFeedEntry, KillFeedLog, ReplayHudState, ReplayStatsSnapshot, TICKS_PER_SECOND, UiRect,
};

const MAX_ROSTER_TEAMS: usize = 9;
pub const MAX_KILL_FEED_ROWS: usize = 5;
pub const KILL_FEED_LIFETIME_TICKS: u32 = 180;
pub const KILL_FEED_FADE_TICKS: u32 = 45;

const TEAM_ROW_H: i32 = 20;
const KILL_STRIP_H: i32 = 22;
const KILL_STRIP_GAP: i32 = 4;
const BAR_H: i32 = 38;
const BANNER_H: i32 = 26;
const BOTTOM_MARGIN: i32 = 14;
const SIDE_MARGIN: i32 = 12;
const KILL_PILL_MAX_ALPHA: u32 = 100;

const FALLBACK_CHAR_WIDTH_PX: i32 = 11;
const FALLBACK_FONT_MARGIN_PX: i32 = 4;
const MAX_ROSTER_PANEL_W: i32 = 460;
const MAX_KILL_FEED_W: i32 = 420;
const MAX_KILL_UNIT_NAME_CHARS: usize = 24;
const MAX_TEAM_NAME_CHARS: usize = 64;
const ROSTER_SWATCH_X: i32 = 10;
const ROSTER_SWATCH_W: i32 = 8;
const ROSTER_SWATCH_GAP: i32 = 8;
const ROSTER_NAME_UNITS_GAP: i32 = 16;
const ROSTER_UNITS_KL_GAP: i32 = 14;
const ROSTER_RIGHT_PAD: i32 = 12;

const ROW_FOCUS_TINT: [u8; 3] = [84, 72, 42];
const LIVE_DOT_COLOR: [u8; 3] = [255, 245, 230];
const BADGE_TEXT_COLOR: [u16; 3] = rgb8(255, 250, 240);
pub const AUTO_CAM_PILL_LABEL: &str = "AUTO CAM";
const AUTO_CAM_ON_COLOR: [u8; 3] = [36, 138, 92];
const AUTO_CAM_ON_HOVER: [u8; 3] = [48, 166, 112];
const AUTO_CAM_ON_BORDER: [u8; 3] = [110, 224, 168];
const AUTO_CAM_OFF_COLOR: [u8; 3] = [48, 52, 62];
const AUTO_CAM_OFF_HOVER: [u8; 3] = [68, 74, 88];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BroadcastHudAction {
    FocusTeam { slot: usize, team_index: i16 },
    ToggleAutoCamera,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BroadcastPhaseBadge {
    pub label: String,
    pub color: [u8; 3],
    pub detail: Option<String>,
}

pub fn format_phase_badge(status: &SpectatorStatus) -> BroadcastPhaseBadge {
    match &status.phase {
        SpectatorPhase::Live => {
            let label = if status.delay_ticks > 0 {
                let secs = status.delay_ticks / TICKS_PER_SECOND;
                format!("LIVE -{secs}s DELAY")
            } else {
                "LIVE".to_owned()
            };
            BroadcastPhaseBadge {
                label,
                color: [204, 52, 48],
                detail: None,
            }
        }
        SpectatorPhase::CatchingUp {
            current_tick,
            target_tick,
        } => BroadcastPhaseBadge {
            label: "CATCHING UP".to_owned(),
            color: [204, 144, 44],
            detail: Some(format!(
                "Fast-forwarding {} / {}",
                ReplayHudState::format_time(*current_tick),
                ReplayHudState::format_time(*target_tick)
            )),
        },
        SpectatorPhase::BufferingDelay { remaining_ticks } => {
            let secs = remaining_ticks.div_ceil(TICKS_PER_SECOND);
            BroadcastPhaseBadge {
                label: "BUFFERING DELAY".to_owned(),
                color: [188, 132, 48],
                detail: Some(format!("Broadcast delay buffer: {secs}s remaining")),
            }
        }
        SpectatorPhase::WaitingForMatch => {
            let detail = status.lobby_status.as_ref().map(|lobby| {
                let map = if lobby.map_name.trim().is_empty() {
                    "Lobby"
                } else {
                    lobby.map_name.trim()
                };
                let count = lobby.players.len();
                let suffix = lobby.waiting_reason.trim();
                if suffix.is_empty() {
                    format!("{map} - {count} player(s) in lobby")
                } else {
                    format!("{map} ({count}p) - {suffix}")
                }
            });
            BroadcastPhaseBadge {
                label: "WAITING FOR MATCH".to_owned(),
                color: [68, 124, 200],
                detail,
            }
        }
        SpectatorPhase::MatchEnded => BroadcastPhaseBadge {
            label: "MATCH ENDED".to_owned(),
            color: [112, 118, 132],
            detail: Some("Waiting for next match...".to_owned()),
        },
        SpectatorPhase::Disconnected(reason) => BroadcastPhaseBadge {
            label: "DISCONNECTED".to_owned(),
            color: [168, 48, 48],
            detail: (!reason.trim().is_empty()).then(|| reason.trim().to_owned()),
        },
    }
}

pub fn kill_feed_entry_alpha(entry_tick: u32, current_tick: u32) -> u8 {
    let age = current_tick.saturating_sub(entry_tick);
    if age >= KILL_FEED_LIFETIME_TICKS {
        return 0;
    }
    let fade_start = KILL_FEED_LIFETIME_TICKS - KILL_FEED_FADE_TICKS;
    if age <= fade_start {
        return 255;
    }
    let remaining = KILL_FEED_LIFETIME_TICKS - age;
    ((remaining * 255) / KILL_FEED_FADE_TICKS).min(255) as u8
}

pub fn active_kill_entries(
    kill_feed: &KillFeedLog,
    current_tick: u32,
) -> Vec<(&KillFeedEntry, u8)> {
    kill_feed
        .recent_up_to(current_tick, MAX_KILL_FEED_ROWS)
        .into_iter()
        .filter_map(|e| {
            let alpha = kill_feed_entry_alpha(e.tick, current_tick);
            (alpha > 0).then_some((e, alpha))
        })
        .collect()
}

pub fn measure_text_width(
    text: &str,
    font: Option<&FontFamily>,
    locale: Option<&TextLocale>,
) -> i32 {
    if text.is_empty() {
        return 0;
    }
    if let Some(font) = font {
        let default_locale;
        let loc = match locale {
            Some(l) => l,
            None => {
                default_locale = TextLocale::from_stli_bytes(&[]);
                &default_locale
            }
        };
        let encoded = mandrake_common::mac_roman::encode(text);
        let w = string_width(font, STYLE_PLAIN, &encoded, loc);
        if w > 0 {
            return w;
        }
    }
    (text.chars().count() as i32) * FALLBACK_CHAR_WIDTH_PX
}

fn font_margin(font: Option<&FontFamily>) -> i32 {
    font.map_or(FALLBACK_FONT_MARGIN_PX, |f| f.base.margin().max(2))
}

fn text_box_width(text: &str, font: Option<&FontFamily>, locale: Option<&TextLocale>) -> i32 {
    measure_text_width(text, font, locale) + font_margin(font) + 4
}

pub fn badge_pill_width(
    label: &str,
    max_w: i32,
    font: Option<&FontFamily>,
    locale: Option<&TextLocale>,
) -> i32 {
    let dot_space = if label.starts_with("LIVE") { 20 } else { 0 };
    let pad_x = if label.starts_with("LIVE") { 14 } else { 16 };
    let desired = dot_space + text_box_width(label, font, locale) + pad_x;
    desired.clamp(76, max_w.max(76))
}

pub fn auto_camera_pill_width(
    max_w: i32,
    font: Option<&FontFamily>,
    locale: Option<&TextLocale>,
) -> i32 {
    let desired = text_box_width(AUTO_CAM_PILL_LABEL, font, locale) + 12;
    desired.clamp(68, max_w.max(68))
}

pub fn kill_strip_width(
    entry: &KillFeedEntry,
    max_w: i32,
    font: Option<&FontFamily>,
    locale: Option<&TextLocale>,
) -> i32 {
    let margin = font_margin(font);
    let left_pad = 10.max(margin + 4);
    let right_pad = 12.max(margin + 6);
    let victim = truncate_chars(&entry.victim_name, MAX_KILL_UNIT_NAME_CHARS);
    let total_text_w = if let Some(killer) = entry.killer_name.as_deref() {
        let killer = truncate_chars(killer, MAX_KILL_UNIT_NAME_CHARS);
        measure_text_width(&killer, font, locale).max(1)
            + measure_text_width(" > ", font, locale).max(1)
            + measure_text_width(&victim, font, locale).max(1)
    } else {
        measure_text_width(&victim, font, locale).max(1)
            + measure_text_width(" slain", font, locale).max(1)
    };
    (total_text_w + left_pad + right_pad + 4).clamp(96, max_w.max(96))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RosterColumns {
    pub swatch_x: i32,
    pub name_x: i32,
    pub name_w: i32,
    pub units_x: i32,
    pub units_w: i32,
    pub kl_x: i32,
    pub kl_w: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BroadcastHudLayout {
    pub bar: UiRect,
    pub badge: UiRect,
    pub server_box: UiRect,
    pub auto_camera_pill: UiRect,
    pub clock_box: UiRect,
    pub status_banner: Option<UiRect>,
    pub roster_panel: Option<UiRect>,
    pub roster_columns: Option<RosterColumns>,
    pub team_rows: Vec<(usize, i16, UiRect)>,
    pub kill_feed_area: Option<UiRect>,
}

impl BroadcastHudLayout {
    pub fn compute(
        viewport_w: i32,
        viewport_h: i32,
        teams: &[super::TeamArmyRow],
        kill_count: usize,
        has_status_banner: bool,
    ) -> Self {
        Self::compute_with_badge(
            viewport_w,
            viewport_h,
            teams,
            kill_count,
            has_status_banner,
            "LIVE -30s DELAY",
        )
    }

    pub fn compute_with_badge(
        viewport_w: i32,
        viewport_h: i32,
        teams: &[super::TeamArmyRow],
        kill_count: usize,
        has_status_banner: bool,
        badge_label: &str,
    ) -> Self {
        Self::compute_measured(
            viewport_w,
            viewport_h,
            teams,
            &[],
            kill_count,
            has_status_banner,
            badge_label,
            "Tournament Arena",
            "00:42",
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn compute_measured(
        viewport_w: i32,
        viewport_h: i32,
        teams: &[super::TeamArmyRow],
        active_kills: &[(&KillFeedEntry, u8)],
        kill_count: usize,
        has_status_banner: bool,
        badge_label: &str,
        server_name: &str,
        clock_label: &str,
        font: Option<&FontFamily>,
        locale: Option<&TextLocale>,
    ) -> Self {
        let vw = viewport_w.max(320);
        let vh = viewport_h.max(240);

        let pad = 8;
        let gap = 8;
        let max_bar_w = (vw - 32).clamp(280, (vw - 700).clamp(588, 820));

        let clock_w = (text_box_width(clock_label, font, locale) + 8)
            .max(64)
            .min((max_bar_w / 3).max(64));
        let auto_cam_w = auto_camera_pill_width((max_bar_w / 3).max(68), font, locale);
        let max_badge_w = (max_bar_w - pad * 2 - clock_w - auto_cam_w - gap * 2).max(76);
        let badge_w = badge_pill_width(badge_label, max_badge_w, font, locale);
        let desired_server_w = if server_name.is_empty() {
            0
        } else {
            text_box_width(server_name, font, locale) + 8
        };
        let desired_bar_w = if desired_server_w > 0 {
            pad + badge_w + gap + desired_server_w + gap + auto_cam_w + gap + clock_w + pad
        } else {
            pad + badge_w + gap + auto_cam_w + gap + clock_w + pad
        };
        let min_bar_w = (pad + badge_w + gap + auto_cam_w + gap + clock_w + pad).min(max_bar_w);
        let bar_w = desired_bar_w.clamp(min_bar_w, max_bar_w);
        let bar_h = BAR_H;
        let bar_x = (vw - bar_w) / 2;
        let bar_y = (vh - bar_h - BOTTOM_MARGIN).max(8);
        let bar = UiRect::new(bar_x, bar_y, bar_w, bar_h);

        let inner_y = bar_y + 5;
        let inner_h = bar_h - 10;

        let clock_box = UiRect::new(bar_x + bar_w - pad - clock_w, inner_y, clock_w, inner_h);
        let auto_camera_pill =
            UiRect::new(clock_box.x - gap - auto_cam_w, inner_y, auto_cam_w, inner_h);
        let badge = UiRect::new(bar_x + pad, inner_y, badge_w, inner_h);
        let server_x = badge.x + badge.w + gap;
        let server_w = (auto_camera_pill.x - gap - server_x).max(0);
        let server_box = UiRect::new(server_x, inner_y, server_w, inner_h);

        let status_banner = if has_status_banner {
            let banner_w = bar_w.min(vw - 32);
            let banner_x = (vw - banner_w) / 2;
            let banner_y = (bar_y - BANNER_H - 6).max(8);
            Some(UiRect::new(banner_x, banner_y, banner_w, BANNER_H))
        } else {
            None
        };

        let visible_teams = teams.len().min(MAX_ROSTER_TEAMS);
        let mut team_rows = Vec::with_capacity(visible_teams);
        let mut roster_columns = None;
        let roster_panel = if visible_teams > 0 {
            let name_x = ROSTER_SWATCH_X + ROSTER_SWATCH_W + ROSTER_SWATCH_GAP;
            let mut max_name_w = 48;
            let mut max_units_w = 32;
            let mut max_kl_w = 48;
            for (slot, team) in teams.iter().take(visible_teams).enumerate() {
                let name_label = format!(
                    "[{}] {}",
                    slot + 1,
                    truncate_chars(&team.team_name, MAX_TEAM_NAME_CHARS)
                );
                let units_label = format!("{}/{}", team.alive_units, team.total_units);
                let kl_label = format!("K:{} L:{}", team.kills, team.losses);
                max_name_w = max_name_w.max(text_box_width(&name_label, font, locale));
                max_units_w = max_units_w.max(text_box_width(&units_label, font, locale));
                max_kl_w = max_kl_w.max(text_box_width(&kl_label, font, locale));
            }
            let header_w = text_box_width("Teams (1-9)", font, locale) + 16;
            let desired_panel_w = (name_x
                + max_name_w
                + ROSTER_NAME_UNITS_GAP
                + max_units_w
                + ROSTER_UNITS_KL_GAP
                + max_kl_w
                + ROSTER_RIGHT_PAD)
                .max(header_w)
                .max(220);
            let max_panel_w = MAX_ROSTER_PANEL_W.min(vw - SIDE_MARGIN * 2).max(220);
            let panel_w = desired_panel_w.min(max_panel_w);

            let kl_w = max_kl_w.min((panel_w - name_x - 40).max(24));
            let kl_x = panel_w - ROSTER_RIGHT_PAD - kl_w;
            let units_w = max_units_w.min((kl_x - ROSTER_UNITS_KL_GAP - name_x - 24).max(24));
            let units_x = kl_x - ROSTER_UNITS_KL_GAP - units_w;
            let name_w = (units_x - ROSTER_NAME_UNITS_GAP - name_x).max(24);
            roster_columns = Some(RosterColumns {
                swatch_x: ROSTER_SWATCH_X,
                name_x,
                name_w,
                units_x,
                units_w,
                kl_x,
                kl_w,
            });

            let panel_x = SIDE_MARGIN;
            let fits_beside_bar = panel_x + panel_w + SIDE_MARGIN <= bar.x;
            let panel_bottom = if fits_beside_bar {
                vh - BOTTOM_MARGIN
            } else {
                (bar_y - 8).max(56)
            };
            let desired_h = 24 + visible_teams as i32 * TEAM_ROW_H + 8;
            let max_panel_h = (panel_bottom - 48).max(48);
            let panel_h = desired_h.min(max_panel_h);
            let panel_y = (panel_bottom - panel_h).max(8);
            let panel = UiRect::new(panel_x, panel_y, panel_w, panel_h);

            let team_start_y = panel.y + 24;
            for (slot, team) in teams.iter().take(visible_teams).enumerate() {
                let y = team_start_y + slot as i32 * TEAM_ROW_H;
                if y + TEAM_ROW_H > panel.y + panel.h - 4 {
                    break;
                }
                team_rows.push((
                    slot,
                    team.team_index,
                    UiRect::new(panel.x + 6, y, panel.w - 12, TEAM_ROW_H),
                ));
            }
            Some(panel)
        } else {
            None
        };

        let visible_kills = if !active_kills.is_empty() {
            active_kills.len().min(MAX_KILL_FEED_ROWS)
        } else {
            kill_count.min(MAX_KILL_FEED_ROWS)
        };
        let kill_feed_area = if visible_kills > 0 {
            let max_feed_w = MAX_KILL_FEED_W.min(vw - SIDE_MARGIN * 2).max(160);
            let feed_w = if !active_kills.is_empty() {
                active_kills
                    .iter()
                    .take(visible_kills)
                    .map(|(entry, _)| kill_strip_width(entry, max_feed_w, font, locale))
                    .max()
                    .unwrap_or(200)
                    .min(max_feed_w)
            } else {
                280.min(max_feed_w)
            };
            let feed_x = (vw - SIDE_MARGIN - feed_w).max(SIDE_MARGIN);
            let fits_beside_bar = feed_x >= bar.x + bar.w + SIDE_MARGIN;
            let feed_bottom = if fits_beside_bar {
                vh - BOTTOM_MARGIN
            } else {
                (bar_y - 8).max(56)
            };
            let feed_h = visible_kills as i32 * KILL_STRIP_H
                + (visible_kills.saturating_sub(1) as i32) * KILL_STRIP_GAP;
            let feed_y = (feed_bottom - feed_h).max(8);
            Some(UiRect::new(feed_x, feed_y, feed_w, feed_h))
        } else {
            None
        };

        Self {
            bar,
            badge,
            server_box,
            auto_camera_pill,
            clock_box,
            status_banner,
            roster_panel,
            roster_columns,
            team_rows,
            kill_feed_area,
        }
    }
}

#[derive(Clone, Debug)]
struct CachedBroadcastLayout {
    viewport_w: i32,
    viewport_h: i32,
    team_count: usize,
    has_status_banner: bool,
    layout: BroadcastHudLayout,
}

#[derive(Clone, Debug)]
pub struct BroadcastHudState {
    pub visible: bool,
    pub clean_obs: bool,
    pub scores_toggled: bool,
    pub auto_camera_enabled: bool,
    saved_visible_before_clean_obs: bool,
    pub cursor_pos: Option<(f32, f32)>,
    pub focused_team: Option<i16>,
    last_focused_slot: Option<usize>,
    focused_unit_cursor: usize,
    cached_layout: RefCell<Option<CachedBroadcastLayout>>,
}

impl Default for BroadcastHudState {
    fn default() -> Self {
        Self::new()
    }
}

impl BroadcastHudState {
    pub fn new() -> Self {
        Self {
            visible: true,
            clean_obs: false,
            scores_toggled: true,
            auto_camera_enabled: true,
            saved_visible_before_clean_obs: true,
            cursor_pos: None,
            focused_team: None,
            last_focused_slot: None,
            focused_unit_cursor: 0,
            cached_layout: RefCell::new(None),
        }
    }

    pub(crate) fn has_cached_layout(&self) -> bool {
        self.cached_layout.borrow().is_some()
    }

    pub(crate) fn cache_layout(
        &self,
        viewport_w: i32,
        viewport_h: i32,
        team_count: usize,
        has_status_banner: bool,
        layout: BroadcastHudLayout,
    ) {
        *self.cached_layout.borrow_mut() = Some(CachedBroadcastLayout {
            viewport_w,
            viewport_h,
            team_count,
            has_status_banner,
            layout,
        });
    }

    fn resolved_layout(
        &self,
        viewport_w: i32,
        viewport_h: i32,
        stats: &ReplayStatsSnapshot,
        kill_count: usize,
        has_status_banner: bool,
    ) -> BroadcastHudLayout {
        if let Some(cached) = self.cached_layout.borrow().as_ref()
            && cached.viewport_w == viewport_w
            && cached.viewport_h == viewport_h
            && cached.team_count == stats.teams.len().min(MAX_ROSTER_TEAMS)
            && cached.has_status_banner == has_status_banner
        {
            return cached.layout.clone();
        }
        self.layout(viewport_w, viewport_h, stats, kill_count, has_status_banner)
    }

    pub fn is_hud_drawn(&self) -> bool {
        self.visible && !self.clean_obs
    }

    pub fn hide_game_hud(&self) -> bool {
        self.clean_obs
    }

    pub fn toggle_scores(&mut self) -> bool {
        self.scores_toggled = !self.scores_toggled;
        self.scores_toggled
    }

    pub fn toggle_visible(&mut self) -> bool {
        if self.clean_obs {
            self.clean_obs = false;
            self.visible = true;
            return true;
        }
        self.visible = !self.visible;
        if !self.visible {
            self.cursor_pos = None;
        }
        self.visible
    }

    pub fn toggle_clean_obs(&mut self) -> bool {
        if self.clean_obs {
            self.clean_obs = false;
            self.visible = self.saved_visible_before_clean_obs;
        } else {
            self.saved_visible_before_clean_obs = self.visible;
            self.clean_obs = true;
            self.cursor_pos = None;
        }
        self.clean_obs
    }

    pub fn reset_focus(&mut self) {
        self.focused_team = None;
        self.last_focused_slot = None;
        self.focused_unit_cursor = 0;
    }

    pub fn select_team_focus_target(
        &mut self,
        slot: usize,
        team_index: i16,
        unit_positions: &[[f32; 3]],
    ) -> Option<[f32; 3]> {
        if unit_positions.is_empty() {
            return None;
        }
        let same_team =
            self.last_focused_slot == Some(slot) && self.focused_team == Some(team_index);
        self.focused_team = Some(team_index);
        self.last_focused_slot = Some(slot);

        if !same_team || unit_positions.len() == 1 {
            self.focused_unit_cursor = 0;
            return Some(centroid_of(unit_positions));
        }

        let idx = self.focused_unit_cursor % unit_positions.len();
        self.focused_unit_cursor = self.focused_unit_cursor.wrapping_add(1);
        Some(unit_positions[idx])
    }

    pub fn layout(
        &self,
        viewport_w: i32,
        viewport_h: i32,
        stats: &ReplayStatsSnapshot,
        kill_count: usize,
        has_status_banner: bool,
    ) -> BroadcastHudLayout {
        BroadcastHudLayout::compute(
            viewport_w,
            viewport_h,
            &stats.teams,
            kill_count,
            has_status_banner,
        )
    }

    pub fn layout_with_badge(
        &self,
        viewport_w: i32,
        viewport_h: i32,
        stats: &ReplayStatsSnapshot,
        kill_count: usize,
        has_status_banner: bool,
        badge_label: &str,
    ) -> BroadcastHudLayout {
        BroadcastHudLayout::compute_with_badge(
            viewport_w,
            viewport_h,
            &stats.teams,
            kill_count,
            has_status_banner,
            badge_label,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn contains_point(
        &self,
        px: f32,
        py: f32,
        viewport_w: i32,
        viewport_h: i32,
        stats: &ReplayStatsSnapshot,
        kill_count: usize,
        has_status_banner: bool,
    ) -> bool {
        if !self.is_hud_drawn() {
            return false;
        }
        let layout =
            self.resolved_layout(viewport_w, viewport_h, stats, kill_count, has_status_banner);
        layout.bar.contains(px, py)
            || layout.status_banner.is_some_and(|r| r.contains(px, py))
            || layout.roster_panel.is_some_and(|r| r.contains(px, py))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_pointer_move(
        &mut self,
        px: f32,
        py: f32,
        viewport_w: i32,
        viewport_h: i32,
        stats: &ReplayStatsSnapshot,
        kill_count: usize,
        has_status_banner: bool,
    ) -> bool {
        if !self.is_hud_drawn() {
            return false;
        }
        self.cursor_pos = Some((px, py));
        self.contains_point(
            px,
            py,
            viewport_w,
            viewport_h,
            stats,
            kill_count,
            has_status_banner,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_pointer_down(
        &mut self,
        px: f32,
        py: f32,
        viewport_w: i32,
        viewport_h: i32,
        stats: &ReplayStatsSnapshot,
        kill_count: usize,
        has_status_banner: bool,
    ) -> (bool, Option<BroadcastHudAction>) {
        if !self.is_hud_drawn() {
            return (false, None);
        }
        self.cursor_pos = Some((px, py));
        let layout =
            self.resolved_layout(viewport_w, viewport_h, stats, kill_count, has_status_banner);
        if layout.auto_camera_pill.contains(px, py) {
            return (true, Some(BroadcastHudAction::ToggleAutoCamera));
        }
        for &(slot, team_index, rect) in &layout.team_rows {
            if rect.contains(px, py) {
                return (
                    true,
                    Some(BroadcastHudAction::FocusTeam { slot, team_index }),
                );
            }
        }
        let hit = layout.bar.contains(px, py)
            || layout.status_banner.is_some_and(|r| r.contains(px, py))
            || layout.roster_panel.is_some_and(|r| r.contains(px, py));
        (hit, None)
    }
}

pub fn centroid_of(positions: &[[f32; 3]]) -> [f32; 3] {
    if positions.is_empty() {
        return [0.0; 3];
    }
    let mut sum = [0.0f64; 3];
    for p in positions {
        sum[0] += f64::from(p[0]);
        sum[1] += f64::from(p[1]);
        sum[2] += f64::from(p[2]);
    }
    let n = positions.len() as f64;
    [
        (sum[0] / n) as f32,
        (sum[1] / n) as f32,
        (sum[2] / n) as f32,
    ]
}

#[derive(Clone, Debug, Default)]
pub struct BroadcastSessionData {
    pub state: BroadcastHudState,
    pub stats: ReplayStatsSnapshot,
    pub kill_feed: KillFeedLog,
}

impl BroadcastSessionData {
    pub fn new() -> Self {
        Self {
            state: BroadcastHudState::new(),
            stats: ReplayStatsSnapshot::default(),
            kill_feed: KillFeedLog::new(),
        }
    }

    pub fn reset_for_new_match(&mut self) {
        self.stats = ReplayStatsSnapshot::default();
        self.kill_feed.clear();
        self.state.reset_focus();
    }

    pub fn from_previous(prev: Option<Self>) -> Self {
        match prev {
            Some(mut data) => {
                data.reset_for_new_match();
                data
            }
            None => Self::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BarTextKey {
    bar: UiRect,
    badge: UiRect,
    server_box: UiRect,
    auto_camera_pill: UiRect,
    auto_camera_enabled: bool,
    clock_box: UiRect,
    badge_label: String,
    server_name: String,
    clock_label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BannerTextKey {
    rect: UiRect,
    text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RosterPanelTextKey {
    panel: UiRect,
    columns: RosterColumns,
    team_lines: Vec<(String, String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct KillStripKey {
    max_w: i32,
    killer_name: Option<String>,
    killer_color: Option<[u8; 3]>,
    victim_name: String,
    victim_color: [u8; 3],
}

struct CachedKillStrip {
    key: KillStripKey,
    strip_w: i32,
    accent_color: [u8; 3],
    image: OverlayImage,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TeamRosterSig {
    team_index: i16,
    team_name: String,
    alive_units: u32,
    total_units: u32,
    kills: u32,
    losses: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ActiveKillSig {
    tick: u32,
    victim_id: u32,
    victim_color: [u8; 3],
    killer_color: Option<[u8; 3]>,
    victim_name: std::sync::Arc<str>,
    killer_name: Option<std::sync::Arc<str>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BroadcastFrameKey {
    viewport_w: i32,
    viewport_h: i32,
    auto_camera_enabled: bool,
    focused_team: Option<i16>,
    font_ptr: usize,
    locale_ptr: Option<usize>,
    current_tick: u32,
    delay_ticks: u32,
    phase: SpectatorPhase,
    server_name: String,
    lobby_status: Option<SpectatorLobbySnapshot>,
    teams: Vec<TeamRosterSig>,
    active_kills: Vec<ActiveKillSig>,
}

impl BroadcastFrameKey {
    #[allow(clippy::too_many_arguments)]
    fn matches(
        &self,
        viewport_w: i32,
        viewport_h: i32,
        auto_camera_enabled: bool,
        focused_team: Option<i16>,
        font: &FontFamily,
        locale: Option<&TextLocale>,
        status: &SpectatorStatus,
        stats: &ReplayStatsSnapshot,
        kill_feed: &KillFeedLog,
    ) -> bool {
        if self.viewport_w != viewport_w
            || self.viewport_h != viewport_h
            || self.auto_camera_enabled != auto_camera_enabled
            || self.focused_team != focused_team
            || self.font_ptr != (font as *const FontFamily as usize)
            || self.locale_ptr != locale.map(|l| l as *const TextLocale as usize)
            || self.current_tick != status.current_tick
            || self.delay_ticks != status.delay_ticks
            || self.phase != status.phase
            || self.server_name != status.server_name
            || self.lobby_status != status.lobby_status
        {
            return false;
        }
        let visible_teams = stats.teams.len().min(MAX_ROSTER_TEAMS);
        if self.teams.len() != visible_teams {
            return false;
        }
        for (sig, team) in self
            .teams
            .iter()
            .zip(stats.teams.iter().take(visible_teams))
        {
            if sig.team_index != team.team_index
                || sig.alive_units != team.alive_units
                || sig.total_units != team.total_units
                || sig.kills != team.kills
                || sig.losses != team.losses
                || sig.team_name != team.team_name
            {
                return false;
            }
        }
        let mut active_iter = kill_feed
            .entries_up_to(status.current_tick)
            .iter()
            .rev()
            .take(MAX_KILL_FEED_ROWS)
            .filter(|e| kill_feed_entry_alpha(e.tick, status.current_tick) > 0);
        for sig in &self.active_kills {
            let Some(entry) = active_iter.next() else {
                return false;
            };
            if sig.tick != entry.tick
                || sig.victim_id != entry.victim_id
                || sig.victim_color != entry.victim_color
                || sig.killer_color != entry.killer_color
                || sig.victim_name.as_ref() != entry.victim_name.as_ref()
                || sig.killer_name.as_deref() != entry.killer_name.as_deref()
            {
                return false;
            }
        }
        active_iter.next().is_none()
    }

    #[allow(clippy::too_many_arguments)]
    fn from_inputs(
        viewport_w: i32,
        viewport_h: i32,
        auto_camera_enabled: bool,
        focused_team: Option<i16>,
        font: &FontFamily,
        locale: Option<&TextLocale>,
        status: &SpectatorStatus,
        stats: &ReplayStatsSnapshot,
        active_kills: &[(&KillFeedEntry, u8)],
    ) -> Self {
        Self {
            viewport_w,
            viewport_h,
            auto_camera_enabled,
            focused_team,
            font_ptr: font as *const FontFamily as usize,
            locale_ptr: locale.map(|l| l as *const TextLocale as usize),
            current_tick: status.current_tick,
            delay_ticks: status.delay_ticks,
            phase: status.phase.clone(),
            server_name: status.server_name.clone(),
            lobby_status: status.lobby_status.clone(),
            teams: stats
                .teams
                .iter()
                .take(MAX_ROSTER_TEAMS)
                .map(|t| TeamRosterSig {
                    team_index: t.team_index,
                    team_name: t.team_name.clone(),
                    alive_units: t.alive_units,
                    total_units: t.total_units,
                    kills: t.kills,
                    losses: t.losses,
                })
                .collect(),
            active_kills: active_kills
                .iter()
                .map(|(e, _)| ActiveKillSig {
                    tick: e.tick,
                    victim_id: e.victim_id,
                    victim_color: e.victim_color,
                    killer_color: e.killer_color,
                    victim_name: std::sync::Arc::clone(&e.victim_name),
                    killer_name: e.killer_name.as_ref().map(std::sync::Arc::clone),
                })
                .collect(),
        }
    }
}

#[derive(Default)]
pub struct BroadcastHudRenderer {
    white: Option<OverlayImage>,
    last_frame_key: Option<BroadcastFrameKey>,
    last_badge: Option<BroadcastPhaseBadge>,
    last_layout: Option<BroadcastHudLayout>,
    bar_key: Option<BarTextKey>,
    bar_image: Option<(UiRect, OverlayImage)>,
    banner_key: Option<BannerTextKey>,
    banner_image: Option<(UiRect, OverlayImage)>,
    roster_key: Option<RosterPanelTextKey>,
    roster_image: Option<(UiRect, OverlayImage)>,
    kill_strips: Vec<CachedKillStrip>,
}

impl BroadcastHudRenderer {
    pub fn new() -> Self {
        Self::default()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        renderer: &OverlayRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        viewport_w: i32,
        viewport_h: i32,
        state: &BroadcastHudState,
        status: &SpectatorStatus,
        stats: &ReplayStatsSnapshot,
        kill_feed: &KillFeedLog,
        font: Option<&FontFamily>,
        locale: Option<&TextLocale>,
    ) {
        if !state.is_hud_drawn() {
            return;
        }
        if self.white.is_none() {
            self.white = Some(renderer.create_image(device, queue, 1, 1, &[0xff; 4]));
        }
        let Some(font) = font else {
            self.last_frame_key = None;
            self.last_badge = None;
            self.last_layout = None;
            self.bar_key = None;
            self.bar_image = None;
            self.banner_key = None;
            self.banner_image = None;
            self.roster_key = None;
            self.roster_image = None;
            self.kill_strips.clear();
            return;
        };
        if self.last_frame_key.as_ref().is_some_and(|key| {
            key.matches(
                viewport_w,
                viewport_h,
                state.auto_camera_enabled,
                state.focused_team,
                font,
                locale,
                status,
                stats,
                kill_feed,
            )
        }) {
            if !state.has_cached_layout()
                && let Some(layout) = self.last_layout.as_ref()
            {
                state.cache_layout(
                    viewport_w,
                    viewport_h,
                    stats.teams.len().min(MAX_ROSTER_TEAMS),
                    self.last_badge.as_ref().is_some_and(|b| b.detail.is_some()),
                    layout.clone(),
                );
            }
            return;
        }
        let default_locale = TextLocale::from_stli_bytes(&[]);
        let resolved_locale = locale.unwrap_or(&default_locale);

        let badge = format_phase_badge(status);
        let active_kills = active_kill_entries(kill_feed, status.current_tick);
        let badge_label = truncate_chars(&badge.label, 32);
        let server_name = truncate_chars(&status.server_name, 48);
        let clock_label = ReplayHudState::format_time(status.current_tick);
        let layout = BroadcastHudLayout::compute_measured(
            viewport_w,
            viewport_h,
            &stats.teams,
            &active_kills,
            active_kills.len(),
            badge.detail.is_some(),
            &badge_label,
            &server_name,
            &clock_label,
            Some(font),
            Some(resolved_locale),
        );
        state.cache_layout(
            viewport_w,
            viewport_h,
            stats.teams.len().min(MAX_ROSTER_TEAMS),
            badge.detail.is_some(),
            layout.clone(),
        );
        self.last_layout = Some(layout.clone());

        let bar_key = BarTextKey {
            bar: layout.bar,
            badge: layout.badge,
            server_box: layout.server_box,
            auto_camera_pill: layout.auto_camera_pill,
            auto_camera_enabled: state.auto_camera_enabled,
            clock_box: layout.clock_box,
            badge_label,
            server_name,
            clock_label,
        };
        if self.bar_key.as_ref() != Some(&bar_key) {
            let bmp = rasterize_bottom_bar(&bar_key, font, resolved_locale);
            let img = renderer.create_image(
                device,
                queue,
                bmp.width as u32,
                bmp.height as u32,
                &bitmap_to_rgba(&bmp),
            );
            self.bar_image = Some((layout.bar, img));
            self.bar_key = Some(bar_key);
        }

        if let (Some(banner_rect), Some(detail)) = (layout.status_banner, badge.detail.as_deref()) {
            let bkey = BannerTextKey {
                rect: banner_rect,
                text: truncate_chars(detail, 80),
            };
            if self.banner_key.as_ref() != Some(&bkey) {
                let bmp = rasterize_banner(&bkey, font, resolved_locale);
                let img = renderer.create_image(
                    device,
                    queue,
                    bmp.width as u32,
                    bmp.height as u32,
                    &bitmap_to_rgba(&bmp),
                );
                self.banner_image = Some((banner_rect, img));
                self.banner_key = Some(bkey);
            }
        } else {
            self.banner_key = None;
            self.banner_image = None;
        }

        if let (Some(panel), Some(columns)) = (layout.roster_panel, layout.roster_columns) {
            let team_lines: Vec<(String, String, String)> = stats
                .teams
                .iter()
                .take(MAX_ROSTER_TEAMS)
                .enumerate()
                .map(|(idx, t)| {
                    let name = format!(
                        "[{}] {}",
                        idx + 1,
                        truncate_chars(&t.team_name, MAX_TEAM_NAME_CHARS)
                    );
                    let units = format!("{}/{}", t.alive_units, t.total_units);
                    let kl = format!("K:{} L:{}", t.kills, t.losses);
                    (name, units, kl)
                })
                .collect();
            let rkey = RosterPanelTextKey {
                panel,
                columns,
                team_lines,
            };
            if self.roster_key.as_ref() != Some(&rkey) {
                let bmp = rasterize_roster_panel(&rkey, font, resolved_locale);
                let img = renderer.create_image(
                    device,
                    queue,
                    bmp.width as u32,
                    bmp.height as u32,
                    &bitmap_to_rgba(&bmp),
                );
                self.roster_image = Some((panel, img));
                self.roster_key = Some(rkey);
            }
        } else {
            self.roster_key = None;
            self.roster_image = None;
        }

        if let Some(feed_area) = layout.kill_feed_area {
            let mut prev_cache = std::mem::take(&mut self.kill_strips);
            let mut next_cache = Vec::with_capacity(active_kills.len());
            for (entry, _) in &active_kills {
                let kkey = kill_strip_key(entry, feed_area.w);
                if let Some(pos) = prev_cache.iter().position(|c| c.key == kkey) {
                    next_cache.push(prev_cache.swap_remove(pos));
                } else {
                    let (bmp, strip_w) = rasterize_kill_strip(&kkey, font, resolved_locale);
                    let img = renderer.create_image(
                        device,
                        queue,
                        bmp.width as u32,
                        bmp.height as u32,
                        &bitmap_to_rgba(&bmp),
                    );
                    let accent_color = kkey.killer_color.unwrap_or(kkey.victim_color);
                    next_cache.push(CachedKillStrip {
                        key: kkey,
                        strip_w,
                        accent_color,
                        image: img,
                    });
                }
            }
            self.kill_strips = next_cache;
        } else {
            self.kill_strips.clear();
        }

        self.last_badge = Some(badge);
        self.last_frame_key = Some(BroadcastFrameKey::from_inputs(
            viewport_w,
            viewport_h,
            state.auto_camera_enabled,
            state.focused_team,
            font,
            locale,
            status,
            stats,
            &active_kills,
        ));
    }

    pub fn draws<'a>(
        &'a self,
        viewport_w: i32,
        viewport_h: i32,
        state: &BroadcastHudState,
        status: &SpectatorStatus,
        stats: &ReplayStatsSnapshot,
        kill_feed: &KillFeedLog,
    ) -> Vec<OverlayDraw<'a>> {
        if !state.is_hud_drawn() {
            return Vec::new();
        }
        let Some(white) = self.white.as_ref() else {
            return Vec::new();
        };
        let layer = OverlayLayer::Dialog;
        let fallback_badge;
        let badge = if let Some(cached) = self.last_badge.as_ref() {
            cached
        } else {
            fallback_badge = format_phase_badge(status);
            &fallback_badge
        };
        let fallback_layout;
        let layout = if let Some(cached) = self.last_layout.as_ref() {
            cached
        } else {
            let active_kills = active_kill_entries(kill_feed, status.current_tick);
            fallback_layout = BroadcastHudLayout::compute_measured(
                viewport_w,
                viewport_h,
                &stats.teams,
                &active_kills,
                active_kills.len(),
                badge.detail.is_some(),
                &badge.label,
                &status.server_name,
                &ReplayHudState::format_time(status.current_tick),
                None,
                None,
            );
            &fallback_layout
        };
        let mut draws = Vec::with_capacity(64);

        // Bottom-center broadcast bar backdrop, border, and phase badge pill.
        draws.push(OverlayDraw::fill(
            layer,
            white,
            layout.bar.to_dst(),
            BG_DARK,
            218,
        ));
        push_rect_border(&mut draws, layer, white, layout.bar, BORDER_TINT, 190);
        draws.push(OverlayDraw::fill(
            layer,
            white,
            layout.badge.to_dst(),
            badge.color,
            240,
        ));
        if badge.label.starts_with("LIVE") {
            let dot_size = 8;
            let dot_x = layout.badge.x + 10;
            let dot_y = layout.badge.y + (layout.badge.h - dot_size) / 2;
            draws.push(OverlayDraw::fill(
                layer,
                white,
                [dot_x, dot_y, dot_size, dot_size],
                LIVE_DOT_COLOR,
                250,
            ));
        }
        let auto_cam_hovered = state
            .cursor_pos
            .is_some_and(|(px, py)| layout.auto_camera_pill.contains(px, py));
        let (pill_fill, pill_border, pill_alpha) = if state.auto_camera_enabled {
            (
                if auto_cam_hovered {
                    AUTO_CAM_ON_HOVER
                } else {
                    AUTO_CAM_ON_COLOR
                },
                AUTO_CAM_ON_BORDER,
                240,
            )
        } else {
            (
                if auto_cam_hovered {
                    AUTO_CAM_OFF_HOVER
                } else {
                    AUTO_CAM_OFF_COLOR
                },
                BORDER_TINT,
                200,
            )
        };
        draws.push(OverlayDraw::fill(
            layer,
            white,
            layout.auto_camera_pill.to_dst(),
            pill_fill,
            pill_alpha,
        ));
        push_rect_border(
            &mut draws,
            layer,
            white,
            layout.auto_camera_pill,
            pill_border,
            if state.auto_camera_enabled { 235 } else { 150 },
        );
        if let Some((rect, img)) = self.bar_image.as_ref() {
            draws.push(OverlayDraw::at(layer, img, rect.x, rect.y, 255));
        }

        // Optional status / lobby waiting banner just above the bottom-center bar.
        if let Some(banner_rect) = layout.status_banner {
            draws.push(OverlayDraw::fill(
                layer,
                white,
                banner_rect.to_dst(),
                BG_DARK,
                198,
            ));
            push_rect_border(&mut draws, layer, white, banner_rect, BORDER_TINT, 160);
            if let Some((rect, img)) = self.banner_image.as_ref() {
                draws.push(OverlayDraw::at(layer, img, rect.x, rect.y, 255));
            }
        }

        // Bottom-left Team Rosters panel (clear of top-right overhead minimap).
        if let Some(panel) = layout.roster_panel {
            draws.push(OverlayDraw::fill(
                layer,
                white,
                panel.to_dst(),
                BG_DARK,
                204,
            ));
            push_rect_border(&mut draws, layer, white, panel, BORDER_TINT, 180);

            for &(slot, team_index, row_rect) in &layout.team_rows {
                let is_hovered = state
                    .cursor_pos
                    .is_some_and(|(px, py)| row_rect.contains(px, py));
                let is_focused = state.focused_team == Some(team_index);
                if is_hovered {
                    draws.push(OverlayDraw::fill(
                        layer,
                        white,
                        row_rect.to_dst(),
                        BTN_HOVER,
                        180,
                    ));
                } else if is_focused {
                    draws.push(OverlayDraw::fill(
                        layer,
                        white,
                        row_rect.to_dst(),
                        ROW_FOCUS_TINT,
                        165,
                    ));
                }
                if let Some(team) = stats.teams.get(slot) {
                    draws.push(OverlayDraw::fill(
                        layer,
                        white,
                        [row_rect.x + 4, row_rect.y + 5, 8, 10],
                        team.color,
                        245,
                    ));
                }
            }

            if let Some((rect, img)) = self.roster_image.as_ref() {
                draws.push(OverlayDraw::at(layer, img, rect.x, rect.y, 255));
            }
        }

        // Bottom-right transparent CS-style scrolling kill feed (no opaque box).
        if let Some(feed_area) = layout.kill_feed_area {
            let right_edge = feed_area.x + feed_area.w;
            let bottom_edge = feed_area.y + feed_area.h;
            let active_alphas = kill_feed
                .entries_up_to(status.current_tick)
                .iter()
                .rev()
                .take(MAX_KILL_FEED_ROWS)
                .filter_map(|e| {
                    let alpha = kill_feed_entry_alpha(e.tick, status.current_tick);
                    (alpha > 0).then_some(alpha)
                });
            for (idx, (alpha, strip)) in active_alphas.zip(self.kill_strips.iter()).enumerate() {
                let strip_y =
                    bottom_edge - (idx as i32 + 1) * KILL_STRIP_H - idx as i32 * KILL_STRIP_GAP;
                let strip_w = strip.strip_w.min(feed_area.w).max(60);
                let strip_x = right_edge - strip_w;
                let bg_alpha = ((u32::from(alpha) * KILL_PILL_MAX_ALPHA) / 255) as u8;
                draws.push(OverlayDraw::fill(
                    layer,
                    white,
                    [strip_x, strip_y, strip_w, KILL_STRIP_H],
                    BG_DARK,
                    bg_alpha,
                ));
                draws.push(OverlayDraw::fill(
                    layer,
                    white,
                    [right_edge - 3, strip_y + 2, 3, KILL_STRIP_H - 4],
                    strip.accent_color,
                    alpha,
                ));
                draws.push(OverlayDraw::at(
                    layer,
                    &strip.image,
                    strip_x,
                    strip_y,
                    alpha,
                ));
            }
        }

        draws
    }
}

fn kill_strip_key(entry: &KillFeedEntry, max_w: i32) -> KillStripKey {
    KillStripKey {
        max_w,
        killer_name: entry
            .killer_name
            .as_deref()
            .map(|k| truncate_chars(k, MAX_KILL_UNIT_NAME_CHARS)),
        killer_color: entry.killer_color,
        victim_name: truncate_chars(&entry.victim_name, MAX_KILL_UNIT_NAME_CHARS),
        victim_color: entry.victim_color,
    }
}

fn legible_team_rgb(c: [u8; 3]) -> [u16; 3] {
    let lift = |v: u8| ((u16::from(v) * 3 + 255) / 4).min(255) as u8;
    rgb8(lift(c[0]), lift(c[1]), lift(c[2]))
}

fn rasterize_bottom_bar(key: &BarTextKey, font: &FontFamily, locale: &TextLocale) -> Bitmap32 {
    let mut bmp = Bitmap32::new(key.bar.w.max(1), key.bar.h.max(1), 0);
    let rel = |r: UiRect| UiRect::new(r.x - key.bar.x, r.y - key.bar.y, r.w, r.h);

    let center = text_flags::CENTER | text_flags::MIDDLE | text_flags::SHADOW;
    let right_mid = text_flags::RIGHT | text_flags::MIDDLE | text_flags::SHADOW;

    let badge_rel = rel(key.badge);
    let badge_text_rect = if key.badge_label.starts_with("LIVE") {
        UiRect::new(
            badge_rel.x + 20,
            badge_rel.y,
            (badge_rel.w - 26).max(1),
            badge_rel.h,
        )
    } else {
        UiRect::new(
            badge_rel.x + 6,
            badge_rel.y,
            (badge_rel.w - 12).max(1),
            badge_rel.h,
        )
    };
    draw_label(
        &mut bmp,
        badge_text_rect,
        &key.badge_label,
        font,
        BADGE_TEXT_COLOR,
        center,
        locale,
    );

    if key.server_box.w > 24 && !key.server_name.is_empty() {
        draw_label(
            &mut bmp,
            rel(key.server_box),
            &key.server_name,
            font,
            TEXT_PRIMARY,
            center,
            locale,
        );
    }

    let auto_cam_rel = rel(key.auto_camera_pill);
    draw_label(
        &mut bmp,
        UiRect::new(
            auto_cam_rel.x + 4,
            auto_cam_rel.y,
            (auto_cam_rel.w - 8).max(1),
            auto_cam_rel.h,
        ),
        AUTO_CAM_PILL_LABEL,
        font,
        if key.auto_camera_enabled {
            BADGE_TEXT_COLOR
        } else {
            TEXT_MUTED
        },
        center,
        locale,
    );

    draw_label(
        &mut bmp,
        rel(key.clock_box),
        &key.clock_label,
        font,
        TEXT_ACCENT,
        right_mid,
        locale,
    );
    bmp
}

fn rasterize_banner(key: &BannerTextKey, font: &FontFamily, locale: &TextLocale) -> Bitmap32 {
    let mut bmp = Bitmap32::new(key.rect.w.max(1), key.rect.h.max(1), 0);
    let center = text_flags::CENTER | text_flags::MIDDLE | text_flags::SHADOW;
    draw_label(
        &mut bmp,
        UiRect::new(6, 0, key.rect.w - 12, key.rect.h),
        &key.text,
        font,
        TEXT_PRIMARY,
        center,
        locale,
    );
    bmp
}

fn rasterize_roster_panel(
    key: &RosterPanelTextKey,
    font: &FontFamily,
    locale: &TextLocale,
) -> Bitmap32 {
    let w = key.panel.w.max(1);
    let h = key.panel.h.max(1);
    let mut bmp = Bitmap32::new(w, h, 0);
    let left_mid = text_flags::MIDDLE | text_flags::SHADOW;
    let right_mid = text_flags::RIGHT | text_flags::MIDDLE | text_flags::SHADOW;
    let cols = key.columns;

    if !key.team_lines.is_empty() {
        draw_label(
            &mut bmp,
            UiRect::new(8, 4, w - 16, 18),
            "Teams (1-9)",
            font,
            TEXT_ACCENT,
            left_mid,
            locale,
        );
        let team_start_y = 24;
        for (idx, (name, units, kl)) in key.team_lines.iter().enumerate() {
            let y = team_start_y + idx as i32 * TEAM_ROW_H;
            if y + TEAM_ROW_H > h - 4 {
                break;
            }
            draw_label(
                &mut bmp,
                UiRect::new(cols.name_x, y, cols.name_w, TEAM_ROW_H),
                name,
                font,
                TEXT_PRIMARY,
                left_mid,
                locale,
            );
            draw_label(
                &mut bmp,
                UiRect::new(cols.units_x, y, cols.units_w, TEAM_ROW_H),
                units,
                font,
                TEXT_MUTED,
                right_mid,
                locale,
            );
            draw_label(
                &mut bmp,
                UiRect::new(cols.kl_x, y, cols.kl_w, TEAM_ROW_H),
                kl,
                font,
                TEXT_MUTED,
                right_mid,
                locale,
            );
        }
    }

    bmp
}

fn rasterize_kill_strip(
    key: &KillStripKey,
    font: &FontFamily,
    locale: &TextLocale,
) -> (Bitmap32, i32) {
    let margin = font.base.margin().max(2);
    let left_pad = 10.max(margin + 4);
    let right_pad = 12.max(margin + 6);
    let left_mid = text_flags::MIDDLE | text_flags::SHADOW;
    let victim_rgb = legible_team_rgb(key.victim_color);

    if let Some(killer) = key.killer_name.as_deref() {
        let sep = " > ";
        let w_k = measure_text_width(killer, Some(font), Some(locale)).max(1);
        let w_s = measure_text_width(sep, Some(font), Some(locale)).max(1);
        let w_v = measure_text_width(&key.victim_name, Some(font), Some(locale)).max(1);
        let total_text_w = w_k + w_s + w_v;
        let strip_w = (total_text_w + left_pad + right_pad + 4).clamp(96, key.max_w.max(96));
        let mut bmp = Bitmap32::new(strip_w, KILL_STRIP_H, 0);

        let content_x = (strip_w - right_pad - total_text_w).max(left_pad);
        let killer_rgb = key.killer_color.map_or(TEXT_PRIMARY, legible_team_rgb);
        // Offset each segment's rect left by `margin` so draw_string's left margin
        // lands pen.0 on the exact cursor x while keeping `avail > seg_w`.
        let k_rect_x = (content_x - margin).max(0);
        if k_rect_x < strip_w {
            let k_rect_w = (w_k + margin * 2 + 4).min(strip_w - k_rect_x);
            if k_rect_w > 0 {
                draw_label(
                    &mut bmp,
                    UiRect::new(k_rect_x, 0, k_rect_w, KILL_STRIP_H),
                    killer,
                    font,
                    killer_rgb,
                    left_mid,
                    locale,
                );
            }
        }
        let s_rect_x = (content_x + w_k - margin).max(0);
        if s_rect_x < strip_w {
            let s_rect_w = (w_s + margin * 2 + 4).min(strip_w - s_rect_x);
            if s_rect_w > 0 {
                draw_label(
                    &mut bmp,
                    UiRect::new(s_rect_x, 0, s_rect_w, KILL_STRIP_H),
                    sep,
                    font,
                    TEXT_MUTED,
                    left_mid,
                    locale,
                );
            }
        }
        let v_rect_x = (content_x + w_k + w_s - margin).max(0);
        if v_rect_x < strip_w {
            let avail = strip_w - v_rect_x;
            let v_rect_w = (w_v + margin * 2 + 4)
                .min(strip_w - right_pad + margin + 4 - v_rect_x)
                .clamp(1, avail);
            draw_label(
                &mut bmp,
                UiRect::new(v_rect_x, 0, v_rect_w, KILL_STRIP_H),
                &key.victim_name,
                font,
                victim_rgb,
                left_mid,
                locale,
            );
        }
        (bmp, strip_w)
    } else {
        let suffix = " slain";
        let w_v = measure_text_width(&key.victim_name, Some(font), Some(locale)).max(1);
        let w_s = measure_text_width(suffix, Some(font), Some(locale)).max(1);
        let total_text_w = w_v + w_s;
        let strip_w = (total_text_w + left_pad + right_pad + 4).clamp(96, key.max_w.max(96));
        let mut bmp = Bitmap32::new(strip_w, KILL_STRIP_H, 0);

        let content_x = (strip_w - right_pad - total_text_w).max(left_pad);
        let v_rect_x = (content_x - margin).max(0);
        if v_rect_x < strip_w {
            let v_rect_w = (w_v + margin * 2 + 4).min(strip_w - v_rect_x);
            if v_rect_w > 0 {
                draw_label(
                    &mut bmp,
                    UiRect::new(v_rect_x, 0, v_rect_w, KILL_STRIP_H),
                    &key.victim_name,
                    font,
                    victim_rgb,
                    left_mid,
                    locale,
                );
            }
        }
        let s_rect_x = (content_x + w_v - margin).max(0);
        if s_rect_x < strip_w {
            let avail = strip_w - s_rect_x;
            let s_rect_w = (w_s + margin * 2 + 4)
                .min(strip_w - right_pad + margin + 4 - s_rect_x)
                .clamp(1, avail);
            draw_label(
                &mut bmp,
                UiRect::new(s_rect_x, 0, s_rect_w, KILL_STRIP_H),
                suffix,
                font,
                TEXT_MUTED,
                left_mid,
                locale,
            );
        }
        (bmp, strip_w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay_hud::TeamArmyRow;
    use crate::spectator::SpectatorLobbySnapshot;
    use mandrake_net::game_kind::GameKind;
    use mandrake_net::spectator::SpectatorLobbyPlayer;

    fn sample_status(phase: SpectatorPhase, delay_ticks: u32) -> SpectatorStatus {
        SpectatorStatus {
            server_name: "Tournament Arena".to_owned(),
            game_kind: GameKind::Myth2,
            phase,
            delay_ticks,
            horizon_tick: 1200,
            current_tick: 900,
            lobby_status: None,
            match_id: Some(1),
        }
    }

    fn sample_stats() -> ReplayStatsSnapshot {
        ReplayStatsSnapshot {
            current_tick: 900,
            teams: vec![
                TeamArmyRow {
                    team_index: 0,
                    team_name: "Blue Team".to_owned(),
                    color: [60, 120, 220],
                    alive_units: 12,
                    total_units: 16,
                    kills: 5,
                    losses: 4,
                    damage_dealt: 200,
                    damage_taken: 150,
                },
                TeamArmyRow {
                    team_index: 1,
                    team_name: "Red Team".to_owned(),
                    color: [220, 60, 60],
                    alive_units: 10,
                    total_units: 15,
                    kills: 4,
                    losses: 5,
                    damage_dealt: 180,
                    damage_taken: 210,
                },
            ],
        }
    }

    fn sample_kill(tick: u32, victim_id: u32, victim: &str) -> KillFeedEntry {
        KillFeedEntry {
            tick,
            victim_id,
            victim_name: std::sync::Arc::from(victim),
            victim_team: 1,
            victim_color: [220, 60, 60],
            killer_name: Some(std::sync::Arc::from("Warrior")),
            killer_team: Some(0),
            killer_color: Some([60, 120, 220]),
            world_pos: None,
        }
    }

    #[test]
    fn phase_badge_formats_all_spectator_phases() {
        assert_eq!(
            format_phase_badge(&sample_status(SpectatorPhase::Live, 0)).label,
            "LIVE"
        );
        assert_eq!(
            format_phase_badge(&sample_status(SpectatorPhase::Live, 900)).label,
            "LIVE -30s DELAY"
        );
        let catching = format_phase_badge(&sample_status(
            SpectatorPhase::CatchingUp {
                current_tick: 300,
                target_tick: 900,
            },
            0,
        ));
        assert_eq!(catching.label, "CATCHING UP");
        assert!(catching.detail.as_deref().unwrap().contains("00:10"));
        assert!(catching.detail.as_deref().unwrap().contains("00:30"));

        let buffering = format_phase_badge(&sample_status(
            SpectatorPhase::BufferingDelay {
                remaining_ticks: 45,
            },
            900,
        ));
        assert_eq!(buffering.label, "BUFFERING DELAY");
        assert!(buffering.detail.as_deref().unwrap().contains("2s"));

        let mut waiting_status = sample_status(SpectatorPhase::WaitingForMatch, 0);
        waiting_status.lobby_status = Some(SpectatorLobbySnapshot {
            map_name: "Gimble in the Wabe".to_owned(),
            game_type: 0,
            players: vec![SpectatorLobbyPlayer {
                name: "Alice".to_owned(),
                team_name: "Light".to_owned(),
                primary_color: [0, 0, 65535],
                secondary_color: [65535, 65535, 65535],
                ready: true,
                is_bot: false,
            }],
            waiting_reason: "Waiting for host".to_owned(),
        });
        let waiting = format_phase_badge(&waiting_status);
        assert_eq!(waiting.label, "WAITING FOR MATCH");
        assert!(
            waiting
                .detail
                .as_deref()
                .unwrap()
                .contains("Gimble in the Wabe")
        );

        assert_eq!(
            format_phase_badge(&sample_status(SpectatorPhase::MatchEnded, 0)).label,
            "MATCH ENDED"
        );
        let disc = format_phase_badge(&sample_status(
            SpectatorPhase::Disconnected("connection reset".to_owned()),
            0,
        ));
        assert_eq!(disc.label, "DISCONNECTED");
        assert_eq!(disc.detail.as_deref(), Some("connection reset"));
    }

    fn synthetic_proportional_font() -> FontFamily {
        use mandrake_common::FourCC;
        use mandrake_tag::font::{FONT_DEFINITION_SIZE, FontTag};

        let mut data = Vec::new();
        let mut count = 0u32;
        for ch in (32u8..=126u8).chain(std::iter::once(0x99u8)) {
            let adv: i16 = match ch {
                b' ' => 6,
                b'i' | b'l' | b'!' | b'.' | b':' | b'1' => 6,
                b'[' | b']' | b'-' | b'/' => 7,
                b'W' | b'M' => 13,
                b'A'..=b'Z' => 11,
                _ => 9,
            };
            let w = (adv - 1).max(2);
            let h = 11i16;
            for v in [ch as i16, adv, w, h, 0, 10, 0, 0] {
                data.extend_from_slice(&v.to_be_bytes());
            }
            let n = (w * h) as usize;
            data.extend(std::iter::repeat_n(0x00u8, n));
            if n & 1 == 1 {
                data.push(0);
            }
            count += 1;
        }
        let mut d = vec![0u8; FONT_DEFINITION_SIZE];
        d[4..6].copy_from_slice(&12i16.to_be_bytes());
        d[6..8].copy_from_slice(&3i16.to_be_bytes());
        d[0x0c..0x10].copy_from_slice(&count.to_be_bytes());
        d[0x10..0x14].copy_from_slice(&(FONT_DEFINITION_SIZE as u32).to_be_bytes());
        d[0x14..0x18].copy_from_slice(&(data.len() as u32).to_be_bytes());
        d[0x18..0x28].fill(0xff);
        d.extend(data);
        FontFamily::from_font(FourCC(*b"test"), FontTag::from_bytes(&d).unwrap())
    }

    #[test]
    fn bottom_center_bar_fits_delay_badge_server_and_clock_at_1x() {
        let stats = sample_stats();
        let layout = BroadcastHudLayout::compute_with_badge(
            1280,
            720,
            &stats.teams,
            3,
            true,
            "LIVE -3s DELAY",
        );

        // Bar sits at bottom-center with crisp 1x height.
        assert!(layout.bar.y > 720 / 2, "bar must be in bottom half");
        assert_eq!(layout.bar.y + layout.bar.h, 720 - BOTTOM_MARGIN);
        assert_eq!(layout.bar.h, BAR_H);
        let center_x = layout.bar.x + layout.bar.w / 2;
        assert!((center_x - 640).abs() <= 1, "bar must be centered");

        // Badge dynamically sizes wide enough for "LIVE -3s DELAY" without clipping.
        let live_only =
            BroadcastHudLayout::compute_with_badge(1280, 720, &stats.teams, 0, false, "LIVE");
        assert!(
            layout.badge.w > live_only.badge.w,
            "delay badge ({}) should be wider than LIVE badge ({})",
            layout.badge.w,
            live_only.badge.w
        );
        let badge_text_w = measure_text_width("LIVE -3s DELAY", None, None);
        assert!(
            layout.badge.w - 26 - font_margin(None) > badge_text_w,
            "badge width {} must fit 'LIVE -3s DELAY' ({badge_text_w}px) without truncation",
            layout.badge.w
        );
        let clock_text_w = measure_text_width("00:42", None, None);
        assert!(
            layout.clock_box.w - font_margin(None) > clock_text_w,
            "clock width {} must fit '00:42' ({clock_text_w}px) without truncation",
            layout.clock_box.w
        );
        assert!(layout.badge.x + layout.badge.w < layout.clock_box.x);

        // Status banner sits cleanly just above the bottom-center bar.
        let banner = layout.status_banner.expect("status banner present");
        assert!(banner.y + banner.h <= layout.bar.y);
    }

    #[test]
    fn zero_truncation_for_live_delay_clock_bot_team_and_kill_feed() {
        let font = synthetic_proportional_font();
        let locale = TextLocale::from_stli_bytes(&[]);
        let margin = font.base.margin();

        let teams = vec![
            TeamArmyRow {
                team_index: 0,
                team_name: "[Bot] Cruniac".to_owned(),
                color: [60, 120, 220],
                alive_units: 27,
                total_units: 29,
                kills: 12,
                losses: 2,
                damage_dealt: 540,
                damage_taken: 110,
            },
            TeamArmyRow {
                team_index: 1,
                team_name: "[Bot] Balin".to_owned(),
                color: [220, 60, 60],
                alive_units: 18,
                total_units: 29,
                kills: 2,
                losses: 12,
                damage_dealt: 110,
                damage_taken: 540,
            },
        ];

        let kill_bowman = KillFeedEntry {
            tick: 900,
            victim_id: 42,
            victim_name: std::sync::Arc::from("Dwarf"),
            victim_team: 1,
            victim_color: [220, 60, 60],
            killer_name: Some(std::sync::Arc::from("Bowman")),
            killer_team: Some(0),
            killer_color: Some([60, 120, 220]),
            world_pos: None,
        };
        let active_kills = [(&kill_bowman, 255u8)];

        for badge_label in ["LIVE -3s DELAY", "CATCHING UP 82%", "BUFFERING DELAY 3s"] {
            let layout = BroadcastHudLayout::compute_measured(
                1280,
                720,
                &teams,
                &active_kills,
                active_kills.len(),
                false,
                badge_label,
                "Tournament Arena",
                "00:42",
                Some(&font),
                Some(&locale),
            );

            // 1. Bottom-center bar: badge, server name, and clock never truncate.
            let badge_inner_w = if badge_label.starts_with("LIVE") {
                layout.badge.w - 26
            } else {
                layout.badge.w - 12
            };
            let badge_px = string_width(&font, STYLE_PLAIN, badge_label.as_bytes(), &locale);
            assert!(
                badge_inner_w - margin > badge_px,
                "badge '{badge_label}' ({badge_px}px) must fit inside inner width {badge_inner_w}px"
            );

            let clock_px = string_width(&font, STYLE_PLAIN, b"00:42", &locale);
            assert!(
                layout.clock_box.w - margin > clock_px,
                "clock '00:42' ({clock_px}px) must fit inside clock_box ({}px)",
                layout.clock_box.w
            );

            let srv_px = string_width(&font, STYLE_PLAIN, b"Tournament Arena", &locale);
            assert!(
                layout.server_box.w - margin > srv_px,
                "server name ({srv_px}px) must fit inside server_box ({}px)",
                layout.server_box.w
            );

            // 2. Bottom-left TEAMS panel: zero truncation & non-overlapping columns.
            let roster = layout.roster_panel.expect("roster panel present");
            let cols = layout.roster_columns.expect("roster columns present");
            assert!(cols.swatch_x + ROSTER_SWATCH_W < cols.name_x);
            assert!(
                cols.name_x + cols.name_w + ROSTER_NAME_UNITS_GAP <= cols.units_x,
                "name column ({}..{}) must not overlap units column ({})",
                cols.name_x,
                cols.name_x + cols.name_w,
                cols.units_x
            );
            assert!(
                cols.units_x + cols.units_w + ROSTER_UNITS_KL_GAP <= cols.kl_x,
                "units column ({}..{}) must not overlap K/L column ({})",
                cols.units_x,
                cols.units_x + cols.units_w,
                cols.kl_x
            );
            assert!(cols.kl_x + cols.kl_w <= roster.w);

            let team_px = string_width(&font, STYLE_PLAIN, b"[1] [Bot] Cruniac", &locale);
            assert!(
                cols.name_w - margin > team_px,
                "'[1] [Bot] Cruniac' ({team_px}px) must fit inside name_w ({}px) without truncation",
                cols.name_w
            );
            let units_px = string_width(&font, STYLE_PLAIN, b"27/29", &locale);
            assert!(cols.units_w - margin > units_px);
            let kl_px = string_width(&font, STYLE_PLAIN, b"K:12 L:2", &locale);
            assert!(cols.kl_w - margin > kl_px);

            // 3. Bottom-right kill feed: "Bowman > Dwarf" never truncates.
            let feed = layout.kill_feed_area.expect("kill feed present");
            let kkey = kill_strip_key(&kill_bowman, feed.w);
            assert_eq!(kkey.killer_name.as_deref(), Some("Bowman"));
            assert_eq!(kkey.victim_name, "Dwarf");
            let (bmp, strip_w) = rasterize_kill_strip(&kkey, &font, &locale);
            assert_eq!(bmp.width, strip_w);
            let full_kill_px = string_width(&font, STYLE_PLAIN, b"Bowman", &locale)
                + string_width(&font, STYLE_PLAIN, b" > ", &locale)
                + string_width(&font, STYLE_PLAIN, b"Dwarf", &locale);
            assert!(
                strip_w >= full_kill_px + 22,
                "kill strip width {strip_w} must fit full 'Bowman > Dwarf' ({full_kill_px}px) + padding"
            );
            assert!(strip_w <= feed.w);
        }
    }

    #[test]
    fn hit_testing_uses_cached_font_measured_layout() {
        let font = synthetic_proportional_font();
        let locale = TextLocale::from_stli_bytes(&[]);
        let mut state = BroadcastHudState::new();
        let stats = sample_stats();
        let measured = BroadcastHudLayout::compute_measured(
            1280,
            720,
            &stats.teams,
            &[],
            0,
            false,
            "LIVE -3s DELAY",
            "Tournament Arena",
            "00:42",
            Some(&font),
            Some(&locale),
        );
        state.cache_layout(1280, 720, stats.teams.len(), false, measured.clone());

        let (_, team0, rect0) = measured.team_rows[0];
        let px = (rect0.x + rect0.w - 4) as f32;
        let py = (rect0.y + rect0.h / 2) as f32;
        assert!(state.contains_point(px, py, 1280, 720, &stats, 0, false));
        assert_eq!(
            state.on_pointer_down(px, py, 1280, 720, &stats, 0, false),
            (
                true,
                Some(BroadcastHudAction::FocusTeam {
                    slot: 0,
                    team_index: team0,
                })
            )
        );
    }

    #[test]
    fn roster_panel_bottom_left_and_kill_feed_bottom_right_clear_of_minimap() {
        let stats = sample_stats();
        let layout = BroadcastHudLayout::compute_with_badge(
            1280,
            720,
            &stats.teams,
            5,
            false,
            "LIVE -3S DELAY",
        );

        // Top-right overhead minimap region at 1280x720 (roughly x >= 850, y <= 360).
        let minimap_left = 850;
        let minimap_bottom = 360;

        let roster = layout.roster_panel.expect("roster panel present");
        assert_eq!(roster.x, SIDE_MARGIN);
        assert!(roster.y > minimap_bottom, "roster must stay in bottom half");
        assert!(
            roster.x + roster.w < layout.bar.x || roster.y + roster.h <= layout.bar.y,
            "roster must not overlap bottom-center bar at 1280x720"
        );
        assert!(roster.x + roster.w < minimap_left);

        let feed = layout.kill_feed_area.expect("kill feed area present");
        assert_eq!(feed.x + feed.w, 1280 - SIDE_MARGIN);
        assert!(
            feed.y > minimap_bottom,
            "kill feed ({}) must stay clear of top-right minimap (bottom={})",
            feed.y,
            minimap_bottom
        );
        assert!(
            feed.x > layout.bar.x + layout.bar.w,
            "kill feed must not overlap bottom-center bar at 1280x720"
        );
    }

    #[test]
    fn kill_feed_fades_over_final_45_ticks_and_expires_at_180_ticks() {
        assert_eq!(kill_feed_entry_alpha(100, 100), 255);
        assert_eq!(kill_feed_entry_alpha(100, 235), 255);
        let mid_fade = kill_feed_entry_alpha(100, 258);
        assert!(
            mid_fade > 0 && mid_fade < 255,
            "expected partial fade alpha, got {mid_fade}"
        );
        assert_eq!(kill_feed_entry_alpha(100, 280), 0);
        assert_eq!(kill_feed_entry_alpha(100, 500), 0);

        let mut log = KillFeedLog::new();
        log.record(sample_kill(100, 1, "Old Thrall"));
        log.record(sample_kill(200, 2, "Fresh Thrall"));
        log.record(sample_kill(260, 3, "Newest Thrall"));

        let active = active_kill_entries(&log, 280);
        assert_eq!(active.len(), 2, "tick-100 kill must expire at tick 280");
        assert_eq!(active[0].0.victim_name.as_ref(), "Newest Thrall");
        assert_eq!(active[0].1, 255);
        assert_eq!(active[1].0.victim_name.as_ref(), "Fresh Thrall");
        assert_eq!(active[1].1, 255);
    }

    #[test]
    fn broadcast_layout_hit_tests_team_rows_and_respects_visibility() {
        let mut state = BroadcastHudState::new();
        let stats = sample_stats();
        let layout = state.layout(1280, 720, &stats, 2, false);
        assert_eq!(layout.team_rows.len(), 2);
        let (_, team1, rect1) = layout.team_rows[1];
        assert_eq!(team1, 1);

        let cx = (rect1.x + rect1.w / 2) as f32;
        let cy = (rect1.y + rect1.h / 2) as f32;
        assert!(state.contains_point(cx, cy, 1280, 720, &stats, 2, false));
        assert_eq!(
            state.on_pointer_down(cx, cy, 1280, 720, &stats, 2, false),
            (
                true,
                Some(BroadcastHudAction::FocusTeam {
                    slot: 1,
                    team_index: 1,
                })
            )
        );

        state.toggle_visible();
        assert!(!state.is_hud_drawn());
        assert!(!state.contains_point(cx, cy, 1280, 720, &stats, 2, false));
        assert_eq!(
            state.on_pointer_down(cx, cy, 1280, 720, &stats, 2, false),
            (false, None)
        );
    }

    #[test]
    fn scores_toggled_defaults_true_and_survives_cross_match_reset() {
        let mut session = BroadcastSessionData::new();
        assert!(session.state.scores_toggled);

        assert!(!session.state.toggle_scores());
        assert!(!session.state.scores_toggled);

        let carried = BroadcastSessionData::from_previous(Some(session));
        assert!(
            !carried.state.scores_toggled,
            "toggled-off scoreboard preference must survive cross-match reload"
        );
    }

    #[test]
    fn clean_obs_toggle_hides_both_huds_and_restores_prior_visibility() {
        let mut state = BroadcastHudState::new();
        assert!(state.is_hud_drawn());
        assert!(!state.hide_game_hud());

        assert!(state.toggle_clean_obs());
        assert!(!state.is_hud_drawn());
        assert!(state.hide_game_hud());

        assert!(!state.toggle_clean_obs());
        assert!(state.is_hud_drawn());
        assert!(!state.hide_game_hud());

        // When Broadcast HUD was manually hidden first, entering & leaving clean OBS preserves hidden.
        assert!(!state.toggle_visible());
        assert!(!state.is_hud_drawn());
        assert!(state.toggle_clean_obs());
        assert!(state.hide_game_hud());
        assert!(!state.toggle_clean_obs());
        assert!(!state.hide_game_hud());
        assert!(!state.is_hud_drawn());

        // Pressing F10 while in Clean OBS exits Clean OBS and shows Broadcast HUD.
        assert!(state.toggle_clean_obs());
        assert!(state.toggle_visible());
        assert!(!state.hide_game_hud());
        assert!(state.is_hud_drawn());
    }

    #[test]
    fn team_focus_snaps_to_centroid_then_cycles_units_on_repeat() {
        let mut state = BroadcastHudState::new();
        let units = [[10.0, 0.0, 20.0], [30.0, 0.0, 40.0], [50.0, 0.0, 60.0]];

        // First press on team 0 -> centroid.
        let p0 = state.select_team_focus_target(0, 0, &units).unwrap();
        assert_eq!(p0, [30.0, 0.0, 40.0]);

        // Repeat presses on team 0 -> cycle through individual units.
        assert_eq!(state.select_team_focus_target(0, 0, &units), Some(units[0]));
        assert_eq!(state.select_team_focus_target(0, 0, &units), Some(units[1]));
        assert_eq!(state.select_team_focus_target(0, 0, &units), Some(units[2]));
        assert_eq!(state.select_team_focus_target(0, 0, &units), Some(units[0]));

        // Switching to team 1 resets to team 1's centroid.
        let team1_units = [[100.0, 2.0, 200.0], [120.0, 2.0, 220.0]];
        assert_eq!(
            state.select_team_focus_target(1, 1, &team1_units),
            Some([110.0, 2.0, 210.0])
        );
        assert_eq!(state.select_team_focus_target(2, 2, &[]), None);
    }

    #[test]
    fn hidden_or_clean_obs_broadcast_renderer_emits_zero_draws() {
        let renderer = BroadcastHudRenderer::new();
        let mut state = BroadcastHudState::new();
        let status = sample_status(SpectatorPhase::Live, 0);
        let stats = sample_stats();
        let kill_feed = KillFeedLog::new();

        state.toggle_visible();
        assert!(
            renderer
                .draws(1280, 720, &state, &status, &stats, &kill_feed)
                .is_empty()
        );

        state.toggle_visible();
        state.toggle_clean_obs();
        assert!(
            renderer
                .draws(1280, 720, &state, &status, &stats, &kill_feed)
                .is_empty()
        );
    }

    #[test]
    fn mac_roman_accented_names_round_trip_and_measure_without_question_marks() {
        let font = synthetic_proportional_font();
        let locale = TextLocale::from_stli_bytes(&[]);

        assert_eq!(truncate_chars("Ghôl", MAX_KILL_UNIT_NAME_CHARS), "Ghôl");
        assert_eq!(truncate_chars("Ghôl", 3), "Ghô");

        let encoded = mandrake_common::mac_roman::encode("Ghôl");
        assert_eq!(encoded, b"Gh\x99l");
        assert!(!encoded.contains(&b'?'));

        let expected_w = string_width(&font, STYLE_PLAIN, b"Gh\x99l", &locale);
        assert!(expected_w > 0);
        assert_eq!(
            measure_text_width("Ghôl", Some(&font), Some(&locale)),
            expected_w
        );

        let kill = KillFeedEntry {
            tick: 900,
            victim_id: 7,
            victim_name: std::sync::Arc::from("Ghôl"),
            victim_team: 1,
            victim_color: [220, 60, 60],
            killer_name: Some(std::sync::Arc::from("Ghôl")),
            killer_team: Some(0),
            killer_color: Some([60, 120, 220]),
            world_pos: None,
        };
        let kkey = kill_strip_key(&kill, 420);
        assert_eq!(kkey.victim_name, "Ghôl");
        assert_eq!(kkey.killer_name.as_deref(), Some("Ghôl"));
        let (bmp, strip_w) = rasterize_kill_strip(&kkey, &font, &locale);
        assert_eq!(
            strip_w,
            kill_strip_width(&kill, 420, Some(&font), Some(&locale))
        );
        assert_eq!(bmp.width, strip_w);
        assert!(bmp.pixels.iter().any(|&p| (p >> 24) != 0));
    }

    #[test]
    fn auto_camera_pill_sizes_without_truncation_and_hit_tests_cleanly() {
        let font = synthetic_proportional_font();
        let locale = TextLocale::from_stli_bytes(&[]);
        let stats = sample_stats();
        let layout = BroadcastHudLayout::compute_measured(
            1280,
            720,
            &stats.teams,
            &[],
            0,
            false,
            "LIVE -30s DELAY",
            "Tournament Arena",
            "12:34",
            Some(&font),
            Some(&locale),
        );
        let label_w = measure_text_width(AUTO_CAM_PILL_LABEL, Some(&font), Some(&locale));
        assert!(
            layout.auto_camera_pill.w >= label_w + 12,
            "AUTO CAM pill ({}) must fit full measured label width ({})",
            layout.auto_camera_pill.w,
            label_w
        );
        assert!(
            layout.auto_camera_pill.x >= layout.badge.x + layout.badge.w,
            "AUTO CAM pill must not overlap status badge"
        );
        assert!(
            layout.auto_camera_pill.x + layout.auto_camera_pill.w <= layout.clock_box.x,
            "AUTO CAM pill must not overlap clock box"
        );

        let mut state = BroadcastHudState::new();
        assert!(state.auto_camera_enabled);
        state.cache_layout(1280, 720, stats.teams.len(), false, layout.clone());
        let cx = (layout.auto_camera_pill.x + layout.auto_camera_pill.w / 2) as f32;
        let cy = (layout.auto_camera_pill.y + layout.auto_camera_pill.h / 2) as f32;
        assert_eq!(
            state.on_pointer_down(cx, cy, 1280, 720, &stats, 0, false),
            (true, Some(BroadcastHudAction::ToggleAutoCamera))
        );

        // Clean OBS feed hides the pill and ignores clicks.
        state.toggle_clean_obs();
        assert_eq!(
            state.on_pointer_down(cx, cy, 1280, 720, &stats, 0, false),
            (false, None)
        );
    }

    #[test]
    fn rasterize_kill_strip_guards_narrow_viewport_with_long_unit_names() {
        let font = synthetic_proportional_font();
        let locale = TextLocale::from_stli_bytes(&[]);

        let long_killer_key = KillStripKey {
            max_w: 96,
            killer_name: Some("MMMMMMMMMMMMMMMMMMMMMMMM".to_owned()),
            killer_color: Some([60, 120, 220]),
            victim_name: "WWWWWWWWWWWWWWWWWWWWWWWW".to_owned(),
            victim_color: [220, 60, 60],
        };
        let (bmp, strip_w) = rasterize_kill_strip(&long_killer_key, &font, &locale);
        assert_eq!(strip_w, 96);
        assert_eq!(bmp.width, 96);
        assert_eq!(bmp.height, KILL_STRIP_H);

        let long_victim_only_key = KillStripKey {
            max_w: 96,
            killer_name: None,
            killer_color: None,
            victim_name: "WWWWWWWWWWWWWWWWWWWWWWWW".to_owned(),
            victim_color: [220, 60, 60],
        };
        let (bmp2, strip_w2) = rasterize_kill_strip(&long_victim_only_key, &font, &locale);
        assert_eq!(strip_w2, 96);
        assert_eq!(bmp2.width, 96);
        assert_eq!(bmp2.height, KILL_STRIP_H);
    }

    #[test]
    fn frame_dirty_key_matches_unchanged_and_invalidates_on_any_change() {
        let font = synthetic_proportional_font();
        let locale = TextLocale::from_stli_bytes(&[]);
        let status = sample_status(SpectatorPhase::Live, 300);
        let stats = sample_stats();
        let mut kill_feed = KillFeedLog::new();
        kill_feed.record(sample_kill(890, 1, "Thrall"));
        let active = active_kill_entries(&kill_feed, status.current_tick);

        let key = BroadcastFrameKey::from_inputs(
            1280,
            720,
            true,
            None,
            &font,
            Some(&locale),
            &status,
            &stats,
            &active,
        );
        assert!(key.matches(
            1280,
            720,
            true,
            None,
            &font,
            Some(&locale),
            &status,
            &stats,
            &kill_feed,
        ));

        // Viewport change invalidates.
        assert!(!key.matches(
            1920,
            1080,
            true,
            None,
            &font,
            Some(&locale),
            &status,
            &stats,
            &kill_feed,
        ));
        // Auto-cam toggle invalidates.
        assert!(!key.matches(
            1280,
            720,
            false,
            None,
            &font,
            Some(&locale),
            &status,
            &stats,
            &kill_feed,
        ));
        // Focused team change invalidates.
        assert!(!key.matches(
            1280,
            720,
            true,
            Some(0),
            &font,
            Some(&locale),
            &status,
            &stats,
            &kill_feed,
        ));
        // Tick change invalidates.
        let mut next_tick = status.clone();
        next_tick.current_tick += 1;
        assert!(!key.matches(
            1280,
            720,
            true,
            None,
            &font,
            Some(&locale),
            &next_tick,
            &stats,
            &kill_feed,
        ));
        // Phase / server name / delay change invalidates.
        let mut next_phase = status.clone();
        next_phase.phase = SpectatorPhase::MatchEnded;
        assert!(!key.matches(
            1280,
            720,
            true,
            None,
            &font,
            Some(&locale),
            &next_phase,
            &stats,
            &kill_feed,
        ));
        let mut next_server = status.clone();
        next_server.server_name = "Other Server".to_owned();
        assert!(!key.matches(
            1280,
            720,
            true,
            None,
            &font,
            Some(&locale),
            &next_server,
            &stats,
            &kill_feed,
        ));
        // Team stats change invalidates.
        let mut next_stats = stats.clone();
        next_stats.teams[0].kills += 1;
        assert!(!key.matches(
            1280,
            720,
            true,
            None,
            &font,
            Some(&locale),
            &status,
            &next_stats,
            &kill_feed,
        ));
        // New kill feed entry invalidates.
        let mut next_feed = kill_feed.clone();
        next_feed.record(sample_kill(900, 2, "Myrmidon"));
        assert!(!key.matches(
            1280,
            720,
            true,
            None,
            &font,
            Some(&locale),
            &status,
            &stats,
            &next_feed,
        ));
    }
}
