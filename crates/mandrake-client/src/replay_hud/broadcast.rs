use mandrake_render::overlay::{OverlayDraw, OverlayImage, OverlayLayer, OverlayRenderer};
use mandrake_tag::font::{Bitmap32, FontFamily, STYLE_PLAIN, TextLocale, string_width, text_flags};

use crate::spectator::{SpectatorPhase, SpectatorStatus};

use super::render::{
    BG_DARK, BORDER_TINT, BTN_HOVER, TEXT_ACCENT, TEXT_MUTED, TEXT_PRIMARY, bitmap_to_rgba,
    draw_label, draw_label_scaled, push_rect_border, rgb8, truncate_ascii,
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
const BAR_H: i32 = 48;
const BANNER_H: i32 = 26;
const BOTTOM_MARGIN: i32 = 14;
const SIDE_MARGIN: i32 = 12;
const KILL_PILL_MAX_ALPHA: u32 = 100;

const ROW_FOCUS_TINT: [u8; 3] = [84, 72, 42];
const LIVE_DOT_COLOR: [u8; 3] = [255, 245, 230];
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

pub fn badge_pill_width(label: &str, max_w: i32) -> i32 {
    let dot_space = if label.starts_with("LIVE") { 20 } else { 0 };
    let text_w = (label.chars().count() as i32) * 16;
    let desired = text_w + dot_space + 24;
    desired.clamp(96, max_w.max(96))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BroadcastHudLayout {
    pub bar: UiRect,
    pub badge: UiRect,
    pub server_box: UiRect,
    pub clock_box: UiRect,
    pub status_banner: Option<UiRect>,
    pub roster_panel: Option<UiRect>,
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
        let vw = viewport_w.max(320);
        let vh = viewport_h.max(240);

        let wide_sides = vw >= 1024;
        let side_w = if vw >= 1200 {
            ((vw - 760) / 2 - SIDE_MARGIN * 2).clamp(260, 296)
        } else {
            256
        };
        let bar_w = if wide_sides {
            let center_avail = (vw - 2 * (SIDE_MARGIN + side_w + SIDE_MARGIN)).max(360);
            center_avail.clamp(300, 760).min(vw - 32)
        } else {
            (vw - 32).clamp(300, 760)
        };
        let bar_h = BAR_H;
        let bar_x = (vw - bar_w) / 2;
        let bar_y = (vh - bar_h - BOTTOM_MARGIN).max(8);
        let bar = UiRect::new(bar_x, bar_y, bar_w, bar_h);

        let pad = 8;
        let inner_y = bar_y + 6;
        let inner_h = bar_h - 12;

        let clock_w = 108.min((bar_w / 4).max(72));
        let clock_box = UiRect::new(bar_x + bar_w - pad - clock_w, inner_y, clock_w, inner_h);

        let max_badge_w = (bar_w - pad * 2 - clock_w - 16)
            .max(96)
            .min((bar_w * 55 / 100).max(160));
        let badge_w = badge_pill_width(badge_label, max_badge_w);
        let badge = UiRect::new(bar_x + pad, inner_y, badge_w, inner_h);

        let server_x = badge.x + badge.w + 12;
        let server_w = (clock_box.x - 12 - server_x).max(0);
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
        let roster_panel = if visible_teams > 0 {
            let panel_w = if wide_sides {
                side_w
            } else {
                260.min(vw - 24).max(200)
            };
            let panel_x = SIDE_MARGIN;
            let panel_bottom = if wide_sides {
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

        let visible_kills = kill_count.min(MAX_KILL_FEED_ROWS);
        let kill_feed_area = if visible_kills > 0 {
            let feed_w = if wide_sides {
                side_w.clamp(260, 340)
            } else {
                260.min(vw - 24).max(160)
            };
            let feed_x = (vw - SIDE_MARGIN - feed_w).max(SIDE_MARGIN);
            let feed_bottom = if wide_sides {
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
            clock_box,
            status_banner,
            roster_panel,
            team_rows,
            kill_feed_area,
        }
    }
}

#[derive(Clone, Debug)]
pub struct BroadcastHudState {
    pub visible: bool,
    pub clean_obs: bool,
    pub scores_toggled: bool,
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
            scores_toggled: true,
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
        let layout = self.layout(viewport_w, viewport_h, stats, kill_count, has_status_banner);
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
        let layout = self.layout(viewport_w, viewport_h, stats, kill_count, has_status_banner);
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
    team_lines: Vec<(String, String)>,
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

#[derive(Default)]
pub struct BroadcastHudRenderer {
    white: Option<OverlayImage>,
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
            self.bar_key = None;
            self.bar_image = None;
            self.banner_key = None;
            self.banner_image = None;
            self.roster_key = None;
            self.roster_image = None;
            self.kill_strips.clear();
            return;
        };
        let default_locale = TextLocale::from_stli_bytes(&[]);
        let locale = locale.unwrap_or(&default_locale);

        let badge = format_phase_badge(status);
        let active_kills = active_kill_entries(kill_feed, status.current_tick);
        let layout = state.layout_with_badge(
            viewport_w,
            viewport_h,
            stats,
            active_kills.len(),
            badge.detail.is_some(),
            &badge.label,
        );

        let bar_key = BarTextKey {
            bar: layout.bar,
            badge: layout.badge,
            server_box: layout.server_box,
            clock_box: layout.clock_box,
            badge_label: truncate_ascii(&badge.label, 24),
            server_name: truncate_ascii(&status.server_name, 34),
            clock_label: ReplayHudState::format_time(status.current_tick),
        };
        if self.bar_key.as_ref() != Some(&bar_key) {
            let bmp = rasterize_bottom_bar(&bar_key, font, locale);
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

        if let Some(panel) = layout.roster_panel {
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
            let rkey = RosterPanelTextKey { panel, team_lines };
            if self.roster_key.as_ref() != Some(&rkey) {
                let bmp = rasterize_roster_panel(&rkey, font, locale);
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
                    let (bmp, strip_w) = rasterize_kill_strip(&kkey, font, locale);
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
        let active_kills = active_kill_entries(kill_feed, status.current_tick);
        let layout = state.layout_with_badge(
            viewport_w,
            viewport_h,
            stats,
            active_kills.len(),
            badge.detail.is_some(),
            &badge.label,
        );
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
            for (idx, ((_, alpha), strip)) in
                active_kills.iter().zip(self.kill_strips.iter()).enumerate()
            {
                let alpha = *alpha;
                if alpha == 0 {
                    continue;
                }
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
        killer_name: entry.killer_name.as_deref().map(|k| truncate_ascii(k, 14)),
        killer_color: entry.killer_color,
        victim_name: truncate_ascii(&entry.victim_name, 14),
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
            (badge_rel.w - 24).max(1),
            badge_rel.h,
        )
    } else {
        UiRect::new(
            badge_rel.x + 4,
            badge_rel.y,
            (badge_rel.w - 8).max(1),
            badge_rel.h,
        )
    };
    draw_label_scaled(
        &mut bmp,
        badge_text_rect,
        &key.badge_label,
        font,
        BADGE_TEXT_COLOR,
        center,
        2,
        locale,
    );

    if key.server_box.w > 24 && !key.server_name.is_empty() {
        let srv_rel = rel(key.server_box);
        let text_1x = string_width(font, STYLE_PLAIN, key.server_name.as_bytes(), locale);
        let srv_scale = if text_1x > 0 && text_1x * 2 <= srv_rel.w - 8 {
            2
        } else {
            1
        };
        draw_label_scaled(
            &mut bmp,
            srv_rel,
            &key.server_name,
            font,
            TEXT_PRIMARY,
            center,
            srv_scale,
            locale,
        );
    }

    draw_label_scaled(
        &mut bmp,
        rel(key.clock_box),
        &key.clock_label,
        font,
        TEXT_ACCENT,
        right_mid,
        2,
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

    bmp
}

fn rasterize_kill_strip(
    key: &KillStripKey,
    font: &FontFamily,
    locale: &TextLocale,
) -> (Bitmap32, i32) {
    let left_pad = 10;
    let right_pad = 12;
    let left_mid = text_flags::MIDDLE | text_flags::SHADOW;
    let victim_rgb = legible_team_rgb(key.victim_color);

    if let Some(killer) = key.killer_name.as_deref() {
        let sep = " > ";
        let w_k = string_width(font, STYLE_PLAIN, killer.as_bytes(), locale).max(16);
        let w_s = string_width(font, STYLE_PLAIN, sep.as_bytes(), locale).max(10);
        let w_v = string_width(font, STYLE_PLAIN, key.victim_name.as_bytes(), locale).max(16);
        let total_text_w = w_k + w_s + w_v;
        let strip_w = (total_text_w + left_pad + right_pad).clamp(110, key.max_w.max(110));
        let mut bmp = Bitmap32::new(strip_w, KILL_STRIP_H, 0);

        let content_x = (strip_w - right_pad - total_text_w).max(left_pad);
        let killer_rgb = key.killer_color.map_or(TEXT_PRIMARY, legible_team_rgb);
        draw_label(
            &mut bmp,
            UiRect::new(content_x, 0, w_k + 2, KILL_STRIP_H),
            killer,
            font,
            killer_rgb,
            left_mid,
            locale,
        );
        draw_label(
            &mut bmp,
            UiRect::new(content_x + w_k, 0, w_s + 2, KILL_STRIP_H),
            sep,
            font,
            TEXT_MUTED,
            left_mid,
            locale,
        );
        draw_label(
            &mut bmp,
            UiRect::new(
                content_x + w_k + w_s,
                0,
                (strip_w - right_pad - (content_x + w_k + w_s)).max(1),
                KILL_STRIP_H,
            ),
            &key.victim_name,
            font,
            victim_rgb,
            left_mid,
            locale,
        );
        (bmp, strip_w)
    } else {
        let suffix = " slain";
        let w_v = string_width(font, STYLE_PLAIN, key.victim_name.as_bytes(), locale).max(16);
        let w_s = string_width(font, STYLE_PLAIN, suffix.as_bytes(), locale).max(20);
        let total_text_w = w_v + w_s;
        let strip_w = (total_text_w + left_pad + right_pad).clamp(110, key.max_w.max(110));
        let mut bmp = Bitmap32::new(strip_w, KILL_STRIP_H, 0);

        let content_x = (strip_w - right_pad - total_text_w).max(left_pad);
        draw_label(
            &mut bmp,
            UiRect::new(content_x, 0, w_v + 2, KILL_STRIP_H),
            &key.victim_name,
            font,
            victim_rgb,
            left_mid,
            locale,
        );
        draw_label(
            &mut bmp,
            UiRect::new(
                content_x + w_v,
                0,
                (strip_w - right_pad - (content_x + w_v)).max(1),
                KILL_STRIP_H,
            ),
            suffix,
            font,
            TEXT_MUTED,
            left_mid,
            locale,
        );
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

    #[test]
    fn bottom_center_bar_and_dynamic_badge_fit_delay_label_at_2x_scale() {
        let stats = sample_stats();
        let layout = BroadcastHudLayout::compute_with_badge(
            1280,
            720,
            &stats.teams,
            3,
            true,
            "LIVE -3S DELAY",
        );

        // Bar sits at bottom-center.
        assert!(layout.bar.y > 720 / 2, "bar must be in bottom half");
        assert_eq!(layout.bar.y + layout.bar.h, 720 - BOTTOM_MARGIN);
        let center_x = layout.bar.x + layout.bar.w / 2;
        assert!((center_x - 640).abs() <= 1, "bar must be centered");

        // Badge dynamically sizes wide enough for 2x "LIVE -3S DELAY" without clipping.
        let live_only =
            BroadcastHudLayout::compute_with_badge(1280, 720, &stats.teams, 0, false, "LIVE");
        assert!(
            layout.badge.w > live_only.badge.w,
            "delay badge ({}) should be wider than LIVE badge ({})",
            layout.badge.w,
            live_only.badge.w
        );
        assert!(
            layout.badge.w >= 240,
            "badge width {} must accommodate 2x 'LIVE -3S DELAY' + live dot",
            layout.badge.w
        );
        assert!(layout.badge.x + layout.badge.w < layout.clock_box.x);

        // Status banner sits cleanly just above the bottom-center bar.
        let banner = layout.status_banner.expect("status banner present");
        assert!(banner.y + banner.h <= layout.bar.y);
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
            roster.x + roster.w < layout.bar.x,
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
}
