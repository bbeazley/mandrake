use mandrake_render::overlay::{OverlayDraw, OverlayImage, OverlayLayer, OverlayRenderer};
use mandrake_tag::font::{Bitmap32, FontFamily, TextLocale, text_flags};

use crate::spectator::{SpectatorPhase, SpectatorStatus};

use super::render::{
    BG_DARK, BORDER_TINT, BTN_HOVER, DIVIDER_TINT, TEXT_ACCENT, TEXT_KILL, TEXT_MUTED,
    TEXT_PRIMARY, bitmap_to_rgba, draw_label, push_rect_border, rgb8, truncate_ascii,
};
use super::{KillFeedLog, ReplayHudState, ReplayStatsSnapshot, TICKS_PER_SECOND, UiRect};

const MAX_ROSTER_TEAMS: usize = 9;
const MAX_KILL_FEED_ROWS: usize = 8;
const TEAM_ROW_H: i32 = 20;
const KILL_ROW_H: i32 = 16;
const ROW_FOCUS_TINT: [u8; 3] = [84, 72, 42];
const BADGE_TEXT_COLOR: [u16; 3] = rgb8(255, 250, 240);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BroadcastHudAction {
    FocusTeam { slot: usize, team_index: i16 },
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BroadcastHudLayout {
    pub top_bar: UiRect,
    pub badge: UiRect,
    pub server_box: UiRect,
    pub clock_box: UiRect,
    pub status_banner: Option<UiRect>,
    pub side_panel: Option<UiRect>,
    pub team_rows: Vec<(usize, i16, UiRect)>,
    pub kill_feed_y: Option<i32>,
}

impl BroadcastHudLayout {
    pub fn compute(
        viewport_w: i32,
        viewport_h: i32,
        teams: &[super::TeamArmyRow],
        kill_count: usize,
        has_status_banner: bool,
    ) -> Self {
        let vw = viewport_w.max(320);
        let vh = viewport_h.max(240);

        let bar_h = 30;
        let bar_w = (vw - 32).clamp(300, 620);
        let bar_x = (vw - bar_w) / 2;
        let bar_y = 8;
        let top_bar = UiRect::new(bar_x, bar_y, bar_w, bar_h);

        let pad = 6;
        let badge_w = 148.min((bar_w / 3).max(96));
        let badge = UiRect::new(bar_x + pad, bar_y + 4, badge_w, bar_h - 8);

        let clock_w = 64;
        let clock_box = UiRect::new(bar_x + bar_w - pad - clock_w, bar_y + 4, clock_w, bar_h - 8);

        let server_x = badge.x + badge.w + 8;
        let server_w = (clock_box.x - 8 - server_x).max(0);
        let server_box = UiRect::new(server_x, bar_y + 4, server_w, bar_h - 8);

        let status_banner = if has_status_banner {
            let banner_w = bar_w.min(vw - 32);
            let banner_x = (vw - banner_w) / 2;
            let banner_y = bar_y + bar_h + 4;
            Some(UiRect::new(banner_x, banner_y, banner_w, 22))
        } else {
            None
        };

        let visible_teams = teams.len().min(MAX_ROSTER_TEAMS);
        let visible_kills = kill_count.min(MAX_KILL_FEED_ROWS);

        let mut team_rows = Vec::with_capacity(visible_teams);
        let mut kill_feed_y = None;
        let side_panel = if visible_teams > 0 || visible_kills > 0 {
            let panel_w = 320.min(vw - 24).max(220);
            let panel_x = (vw - panel_w - 12).max(12);
            let panel_y = (bar_y + bar_h + 12).min((vh - 96).max(8));
            let max_panel_h = (vh - panel_y - 14).max(60);

            let roster_section_h = if visible_teams > 0 {
                24 + visible_teams as i32 * TEAM_ROW_H + 8
            } else {
                0
            };
            let kill_section_h = if visible_kills > 0 {
                24 + visible_kills as i32 * KILL_ROW_H + 8
            } else {
                0
            };
            let desired_h = (roster_section_h + kill_section_h).max(48);
            let panel_h = desired_h.min(max_panel_h);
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

            if visible_kills > 0 {
                let ky = if visible_teams > 0 {
                    panel.y + roster_section_h + 4
                } else {
                    panel.y + 6
                };
                if ky + 24 <= panel.y + panel.h {
                    kill_feed_y = Some(ky);
                }
            }
            Some(panel)
        } else {
            None
        };

        Self {
            top_bar,
            badge,
            server_box,
            clock_box,
            status_banner,
            side_panel,
            team_rows,
            kill_feed_y,
        }
    }
}

#[derive(Clone, Debug)]
pub struct BroadcastHudState {
    pub visible: bool,
    pub clean_obs: bool,
    saved_visible_before_clean_obs: bool,
    pub cursor_pos: Option<(f32, f32)>,
    pub focused_team: Option<i16>,
    last_focused_slot: Option<usize>,
    focused_unit_cursor: usize,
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
            saved_visible_before_clean_obs: true,
            cursor_pos: None,
            focused_team: None,
            last_focused_slot: None,
            focused_unit_cursor: 0,
        }
    }

    pub fn is_hud_drawn(&self) -> bool {
        self.visible && !self.clean_obs
    }

    pub fn hide_game_hud(&self) -> bool {
        self.clean_obs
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
        let layout = self.layout(viewport_w, viewport_h, stats, kill_count, has_status_banner);
        layout.top_bar.contains(px, py)
            || layout.status_banner.is_some_and(|r| r.contains(px, py))
            || layout.side_panel.is_some_and(|r| r.contains(px, py))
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
        let layout = self.layout(viewport_w, viewport_h, stats, kill_count, has_status_banner);
        for &(slot, team_index, rect) in &layout.team_rows {
            if rect.contains(px, py) {
                return (
                    true,
                    Some(BroadcastHudAction::FocusTeam { slot, team_index }),
                );
            }
        }
        let hit = layout.top_bar.contains(px, py)
            || layout.status_banner.is_some_and(|r| r.contains(px, py))
            || layout.side_panel.is_some_and(|r| r.contains(px, py));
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
struct TopBarTextKey {
    top_bar: UiRect,
    badge: UiRect,
    server_box: UiRect,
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
struct SidePanelTextKey {
    panel: UiRect,
    kill_feed_y: Option<i32>,
    team_lines: Vec<(String, String)>,
    kill_lines: Vec<String>,
}

#[derive(Default)]
pub struct BroadcastHudRenderer {
    white: Option<OverlayImage>,
    top_bar_key: Option<TopBarTextKey>,
    top_bar_image: Option<(UiRect, OverlayImage)>,
    banner_key: Option<BannerTextKey>,
    banner_image: Option<(UiRect, OverlayImage)>,
    panel_key: Option<SidePanelTextKey>,
    panel_image: Option<(UiRect, OverlayImage)>,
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
            self.top_bar_key = None;
            self.top_bar_image = None;
            self.banner_key = None;
            self.banner_image = None;
            self.panel_key = None;
            self.panel_image = None;
            return;
        };
        let default_locale = TextLocale::from_stli_bytes(&[]);
        let locale = locale.unwrap_or(&default_locale);

        let badge = format_phase_badge(status);
        let kill_count = kill_feed.count_up_to(status.current_tick);
        let layout = state.layout(
            viewport_w,
            viewport_h,
            stats,
            kill_count,
            badge.detail.is_some(),
        );

        let top_key = TopBarTextKey {
            top_bar: layout.top_bar,
            badge: layout.badge,
            server_box: layout.server_box,
            clock_box: layout.clock_box,
            badge_label: truncate_ascii(&badge.label, 20),
            server_name: truncate_ascii(&status.server_name, 34),
            clock_label: ReplayHudState::format_time(status.current_tick),
        };
        if self.top_bar_key.as_ref() != Some(&top_key) {
            let bmp = rasterize_top_bar(&top_key, font, locale);
            let img = renderer.create_image(
                device,
                queue,
                bmp.width as u32,
                bmp.height as u32,
                &bitmap_to_rgba(&bmp),
            );
            self.top_bar_image = Some((layout.top_bar, img));
            self.top_bar_key = Some(top_key);
        }

        if let (Some(banner_rect), Some(detail)) = (layout.status_banner, badge.detail.as_deref()) {
            let bkey = BannerTextKey {
                rect: banner_rect,
                text: truncate_ascii(detail, 64),
            };
            if self.banner_key.as_ref() != Some(&bkey) {
                let bmp = rasterize_banner(&bkey, font, locale);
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

        if let Some(panel) = layout.side_panel {
            let team_lines: Vec<(String, String)> = stats
                .teams
                .iter()
                .take(MAX_ROSTER_TEAMS)
                .enumerate()
                .map(|(idx, t)| {
                    let left = format!("[{}] {}", idx + 1, truncate_ascii(&t.team_name, 13));
                    let right = format!(
                        "{}/{}  K:{} L:{}",
                        t.alive_units, t.total_units, t.kills, t.losses
                    );
                    (left, right)
                })
                .collect();
            let kill_lines: Vec<String> = kill_feed
                .recent_up_to(status.current_tick, MAX_KILL_FEED_ROWS)
                .into_iter()
                .map(|e| {
                    let ts = ReplayHudState::format_time(e.tick);
                    match &e.killer_name {
                        Some(killer) => format!(
                            "{ts} {} -> {}",
                            truncate_ascii(killer, 12),
                            truncate_ascii(&e.victim_name, 12)
                        ),
                        None => format!("{ts} {} slain", truncate_ascii(&e.victim_name, 18)),
                    }
                })
                .collect();
            let pkey = SidePanelTextKey {
                panel,
                kill_feed_y: layout.kill_feed_y,
                team_lines,
                kill_lines,
            };
            if self.panel_key.as_ref() != Some(&pkey) {
                let bmp = rasterize_side_panel(&pkey, font, locale);
                let img = renderer.create_image(
                    device,
                    queue,
                    bmp.width as u32,
                    bmp.height as u32,
                    &bitmap_to_rgba(&bmp),
                );
                self.panel_image = Some((panel, img));
                self.panel_key = Some(pkey);
            }
        } else {
            self.panel_key = None;
            self.panel_image = None;
        }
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
        let badge = format_phase_badge(status);
        let kill_count = kill_feed.count_up_to(status.current_tick);
        let layout = state.layout(
            viewport_w,
            viewport_h,
            stats,
            kill_count,
            badge.detail.is_some(),
        );
        let mut draws = Vec::with_capacity(48);

        // Top broadcast bar backdrop, border, and phase badge pill.
        draws.push(OverlayDraw::fill(
            layer,
            white,
            layout.top_bar.to_dst(),
            BG_DARK,
            212,
        ));
        push_rect_border(&mut draws, layer, white, layout.top_bar, BORDER_TINT, 190);
        draws.push(OverlayDraw::fill(
            layer,
            white,
            layout.badge.to_dst(),
            badge.color,
            235,
        ));
        if let Some((rect, img)) = self.top_bar_image.as_ref() {
            draws.push(OverlayDraw::at(layer, img, rect.x, rect.y, 255));
        }

        // Optional status / lobby waiting banner.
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

        // Right-hand Team Rosters & Live Kill Feed panel.
        if let Some(panel) = layout.side_panel {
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

            if let Some(ky) = layout.kill_feed_y
                && !layout.team_rows.is_empty()
            {
                draws.push(OverlayDraw::fill(
                    layer,
                    white,
                    [panel.x + 8, ky - 4, panel.w - 16, 1],
                    DIVIDER_TINT,
                    160,
                ));
            }

            if let Some((rect, img)) = self.panel_image.as_ref() {
                draws.push(OverlayDraw::at(layer, img, rect.x, rect.y, 255));
            }
        }

        draws
    }
}

fn rasterize_top_bar(key: &TopBarTextKey, font: &FontFamily, locale: &TextLocale) -> Bitmap32 {
    let mut bmp = Bitmap32::new(key.top_bar.w.max(1), key.top_bar.h.max(1), 0);
    let rel = |r: UiRect| UiRect::new(r.x - key.top_bar.x, r.y - key.top_bar.y, r.w, r.h);

    let center = text_flags::CENTER | text_flags::MIDDLE | text_flags::SHADOW;
    let left_mid = text_flags::MIDDLE | text_flags::SHADOW;
    let right_mid = text_flags::RIGHT | text_flags::MIDDLE | text_flags::SHADOW;

    draw_label(
        &mut bmp,
        rel(key.badge),
        &key.badge_label,
        font,
        BADGE_TEXT_COLOR,
        center,
        locale,
    );
    if key.server_box.w > 24 {
        draw_label(
            &mut bmp,
            rel(key.server_box),
            &key.server_name,
            font,
            TEXT_PRIMARY,
            left_mid,
            locale,
        );
    }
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

fn rasterize_side_panel(
    key: &SidePanelTextKey,
    font: &FontFamily,
    locale: &TextLocale,
) -> Bitmap32 {
    let w = key.panel.w.max(1);
    let h = key.panel.h.max(1);
    let mut bmp = Bitmap32::new(w, h, 0);
    let left_mid = text_flags::MIDDLE | text_flags::SHADOW;
    let right_mid = text_flags::RIGHT | text_flags::MIDDLE | text_flags::SHADOW;

    if !key.team_lines.is_empty() {
        draw_label(
            &mut bmp,
            UiRect::new(8, 4, w - 16, 18),
            "TEAMS (1-9)",
            font,
            TEXT_ACCENT,
            left_mid,
            locale,
        );
        let team_start_y = 24;
        for (idx, (left, right)) in key.team_lines.iter().enumerate() {
            let y = team_start_y + idx as i32 * TEAM_ROW_H;
            if y + TEAM_ROW_H > h - 4 {
                break;
            }
            draw_label(
                &mut bmp,
                UiRect::new(22, y, (w / 2).max(80), TEAM_ROW_H),
                left,
                font,
                TEXT_PRIMARY,
                left_mid,
                locale,
            );
            draw_label(
                &mut bmp,
                UiRect::new(22, y, w - 30, TEAM_ROW_H),
                right,
                font,
                TEXT_MUTED,
                right_mid,
                locale,
            );
        }
    }

    if let Some(abs_ky) = key.kill_feed_y {
        let rel_ky = (abs_ky - key.panel.y).max(4);
        if rel_ky + 18 <= h {
            draw_label(
                &mut bmp,
                UiRect::new(8, rel_ky, w - 16, 18),
                "KILL FEED",
                font,
                TEXT_ACCENT,
                left_mid,
                locale,
            );
            let feed_start_y = rel_ky + 20;
            for (idx, line) in key.kill_lines.iter().enumerate() {
                let y = feed_start_y + idx as i32 * KILL_ROW_H;
                if y + KILL_ROW_H > h - 4 {
                    break;
                }
                draw_label(
                    &mut bmp,
                    UiRect::new(8, y, w - 16, KILL_ROW_H),
                    line,
                    font,
                    TEXT_KILL,
                    left_mid,
                    locale,
                );
            }
        }
    }

    bmp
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
}
