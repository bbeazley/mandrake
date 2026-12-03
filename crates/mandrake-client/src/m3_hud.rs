use std::collections::HashMap;

use crate::app::cursor::CursorBitmap;
use crate::ui_scale::{UiFilter, UiScale};
use mandrake_common::FourCC;
use mandrake_render::{InterfaceScaler, OverlayDraw, OverlayImage, OverlayLayer, OverlayRenderer};
use mandrake_tag::font::{
    self, Bitmap32, FontFamily, RgbColor, STYLE_PLAIN, TextClip, TextLocale, text_flags,
};
use mandrake_tag::m3::M3MeshTag;
use mandrake_tag::{CollectionTag, DialogDefinition, Rect, StringListTag, TagArchive};
use mandrake_view::camera::Camera;
use mandrake_view::interface_bitmap::{self, InterfaceArt, placement};
use mandrake_view::interface_picture::InterfaceFilter;

const IGAM_ID: FourCC = FourCC(*b"IGam");
const PLLE_ID: FourCC = FourCC(*b"plle");
const SCROLL_UP_ID: FourCC = FourCC(*b"NS01");
const SCROLL_DOWN_ID: FourCC = FourCC(*b"NS03");
const UPIC_ID: FourCC = FourCC(*b"upic");
const INGA_STLI_ID: FourCC = FourCC(*b"inga");
const BINA_LEBC: FourCC = FourCC(*b"lebc");
const BINA_MABA: FourCC = FourCC(*b"maba");
const BINA_RIBA: FourCC = FourCC(*b"riba");
const BINA_UNSB: FourCC = FourCC(*b"unsb");
const BINA_MABU: FourCC = FourCC(*b"mabu");
const BINA_BOBB: FourCC = FourCC(*b"bobb");

const SEQ_MAIN_BAR: i32 = 0;
const SEQ_LEFT_BG: i32 = 1;
const SEQ_LEFT_LENS: i32 = 2;
const SEQ_LEFT_OVERLAY: i32 = 3;
const SEQ_RIGHT_BG: i32 = 4;
const SEQ_RIGHT_BUTTONS: i32 = 5;
const SEQ_BOTTOM_FIRST: i32 = 6;
const SEQ_NUMBER_BTN_1: i32 = 24;
const SEQ_NUMBER_BTN_2: i32 = 25;
const SEQ_MAP_BUTTON: i32 = 30;
const SEQ_MAP_PENCIL: i32 = 31;
const SEQ_MAP_ERASER: i32 = 32;
const SEQ_MAP_SCALE: i32 = 33;
const SEQ_ICON_SWORD1: i32 = 34;
const SEQ_ICON_SHIELD1: i32 = 38;
const SEQ_ICON_CROWN: i32 = 41;
const SEQ_ICON_COMET: i32 = 42;
const SEQ_ICON_VETERAN: i32 = 43;

const MESH_FLAG_EXPLORED_MAP: u32 = 0x0008_0000;
const MESH_FLAG_UNCLAMPED_WINDOW: u32 = 0x0800_0000;
const OVERHEAD_SCROLL_WINDOW_PX: i32 = 128;
const OVERHEAD_MAP_ALPHA: u8 = 191;

const TOP_BAR_BASE_HEIGHT: i32 = 102;
const LEFT_CAP_BASE_WIDTH: i32 = 98;
const RIGHT_BAR_BASE_WIDTH: i32 = 77;
const STATUS_BAR_BASE_WIDTH: i32 = 309;
const STATUS_BAR_BASE_HEIGHT: i32 = 46;
const SCROLLBAR_WIDTH: i32 = 15;
const UNIT_SET_COUNT: usize = 11;
const BOTTOM_BUTTON_COUNT: usize = 18;

const COLOR_TITLE_TEXT: RgbColor = [0xf200, 0xec00, 0xd800];
const COLOR_BUTTON_TEXT: RgbColor = [0xf000, 0xe400, 0xc000];
const COLOR_UNIT_SET_ASSIGNED: RgbColor = [0xffff, 0xffff, 0xffff];
const COLOR_UNIT_SET_UNASSIGNED: RgbColor = [0x0000, 0x0000, 0x0000];
const COLOR_SUBTITLE_TEXT: RgbColor = [0xbf00, 0xbf00, 0xbf00];
const COLOR_EVENT_BANNER_TEXT: RgbColor = [0xf200, 0xec00, 0xd800];
const COLOR_POPUP_TEXT: RgbColor = [0xf200, 0xec00, 0xd800];
const COLOR_STATUS_BAR_TEXT: RgbColor = [0xffff, 0xffff, 0xffff];
const COLOR_AMMO_COUNT_TEXT: RgbColor = [0xf7f7, 0xe9e9, 0xa7a7];
const TOP_BAR_ICON_Y: i32 = 4;
const TOP_BAR_ICON_GAP: i32 = 5;
const MAX_TOP_BAR_ICONS: usize = 12;
const POPUP_BASE_HEIGHT: i32 = 22;
const POPUP_EXTRA_WIDTH: i32 = 50;
const POPUP_GAP: i32 = 20;
const POPUP_PAD_X: i32 = 10;
const POPUP_SINGLE_PAD: i32 = 32;
const POPUP_BAND_TRANSPARENCY: u32 = 0x8000;
const STATUS_BAR_FILL_ARGB: u32 = 0xffbe_bebe;
const HUD_CHROME_TINT: [u8; 3] = [191, 191, 191];
const FRUSTUM_COLOR: [u8; 3] = [235, 220, 45];
const MINIMAP_BORDER_COLOR: [u8; 3] = [38, 34, 24];
const MINIMAP_PEN_COLOR: [u8; 3] = [255, 0, 0];
const MAX_MINIMAP_STROKE_POINTS: usize = 1000;
const MINIMAP_STROKE_MIN_STEP_SQ: f32 = 0.04;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct M3HudUnit {
    pub world_pos: [f32; 3],
    pub cell_pos: (f32, f32),
    pub mons_tag: FourCC,
    pub team: i16,
    pub controllable: bool,
    pub is_ambient: bool,
    pub submerged: bool,
    pub selected: bool,
    pub hovered: bool,
    pub health_fraction: f32,
    pub radius_cells: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct M3ScreenFade {
    pub color: [f32; 3],
    pub alpha: f32,
    pub under_hud: bool,
}

impl M3ScreenFade {
    pub const fn to_white(alpha: f32) -> Self {
        Self {
            color: [1.0, 1.0, 1.0],
            alpha,
            under_hud: false,
        }
    }

    pub const fn to_black(alpha: f32) -> Self {
        Self {
            color: [0.0, 0.0, 0.0],
            alpha,
            under_hud: false,
        }
    }

    pub const fn world(color: [f32; 3], alpha: f32) -> Self {
        Self {
            color,
            alpha,
            under_hud: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3SelectedUnitSummary {
    pub heading: String,
    pub details: String,
    pub description: Option<String>,
    pub portrait_tag: Option<FourCC>,
    pub total_kills: u32,
    pub experience: u32,
    pub levels_survived: u8,
    pub is_veteran: bool,
    pub single_selection: bool,
    pub ammo_icon: Option<(FourCC, u16)>,
}

pub const M3_SUBTITLE_HOLD_TICKS: u32 = 90;
pub const M3_SUBTITLE_FADE_TICKS: u32 = 15;
pub const M3_SUBTITLE_TOTAL_TICKS: u32 = M3_SUBTITLE_HOLD_TICKS + M3_SUBTITLE_FADE_TICKS;
pub const M3_DIALOGUE_HISTORY_MAX: usize = 200;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct M3SubtitleTracker {
    text: Option<String>,
    start_tick: u32,
    history: Vec<String>,
}

impl M3SubtitleTracker {
    pub fn push(&mut self, tick: u32, text: impl Into<String>) {
        let text = text.into();
        if text.trim().is_empty() {
            return;
        }
        if self.history.last().map(String::as_str) != Some(text.as_str()) {
            if self.history.len() >= M3_DIALOGUE_HISTORY_MAX {
                self.history.remove(0);
            }
            self.history.push(text.clone());
        }
        self.text = Some(text);
        self.start_tick = tick;
    }

    pub fn history(&self) -> &[String] {
        &self.history
    }

    pub fn current(&self, now_tick: u32) -> Option<(&str, u8)> {
        let text = self.text.as_deref()?;
        let elapsed = now_tick.saturating_sub(self.start_tick);
        if elapsed >= M3_SUBTITLE_TOTAL_TICKS {
            return None;
        }
        let alpha = if elapsed <= M3_SUBTITLE_HOLD_TICKS {
            255
        } else {
            let remaining = M3_SUBTITLE_TOTAL_TICKS - elapsed;
            ((remaining * 255 + M3_SUBTITLE_FADE_TICKS / 2) / M3_SUBTITLE_FADE_TICKS) as u8
        };
        Some((text, alpha))
    }

    pub fn clear(&mut self) {
        self.text = None;
    }
}

pub const M3_POPUP_SPEED_HOLD_TICKS: u32 = 15;
pub const M3_POPUP_ACTION_HOLD_TICKS: u32 = 45;
pub const M3_POPUP_FADE_TICKS: u32 = 7;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3HudPopup {
    pub title: String,
    pub value: Option<String>,
    pub band_alpha: u8,
    pub text_alpha: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct M3PopupTracker {
    title: Option<String>,
    value: Option<String>,
    start_tick: u32,
    hold_ticks: u32,
}

impl M3PopupTracker {
    pub fn push(
        &mut self,
        now_tick: u32,
        title: impl Into<String>,
        value: Option<String>,
        hold_ticks: u32,
    ) {
        let title = title.into();
        let value = value.filter(|v| !v.is_empty());
        if title.is_empty() && value.is_none() {
            return;
        }
        self.title = Some(title);
        self.value = value;
        self.start_tick = now_tick;
        self.hold_ticks = hold_ticks.max(1);
    }

    pub fn current(&self, now_tick: u32) -> Option<M3HudPopup> {
        let title = self.title.as_deref()?;
        let elapsed = now_tick.saturating_sub(self.start_tick);
        let total = self.hold_ticks.saturating_add(M3_POPUP_FADE_TICKS);
        if elapsed >= total {
            return None;
        }
        let (band_t, text_t) = if elapsed <= self.hold_ticks {
            (POPUP_BAND_TRANSPARENCY as u16, 0u16)
        } else {
            let past = elapsed - self.hold_ticks;
            let fade = (past << 16) / M3_POPUP_FADE_TICKS;
            ((POPUP_BAND_TRANSPARENCY + fade / 2) as u16, fade as u16)
        };
        Some(M3HudPopup {
            title: title.to_owned(),
            value: self.value.clone(),
            band_alpha: mandrake_render::overlay::transparency_alpha(band_t),
            text_alpha: mandrake_render::overlay::transparency_alpha(text_t),
        })
    }

    pub fn clear(&mut self) {
        self.title = None;
        self.value = None;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum M3CursorKind {
    Default,
    Attack,
    Hand,
    Scroll,
    Unit,
    Invalid,
}

impl M3CursorKind {
    const COUNT: usize = 6;

    const fn slot(self) -> usize {
        match self {
            Self::Default => 0,
            Self::Attack => 1,
            Self::Hand => 2,
            Self::Scroll => 3,
            Self::Unit => 4,
            Self::Invalid => 5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct M3HudCursor {
    pub pos: (f32, f32),
    pub kind: M3CursorKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M3HudState {
    pub title_lines: Vec<String>,
    pub selected_summary: Option<M3SelectedUnitSummary>,
    pub subtitle: Option<String>,
    pub subtitle_alpha: u8,
    pub dialogue_history: Vec<String>,
    pub dialogue_history_open: bool,
    pub dialogue_history_scroll: usize,
    pub event_banner: Option<String>,
    pub console_prompt: Option<(String, String)>,
    pub popup: Option<M3HudPopup>,
    pub paused: bool,
    pub hints_open: bool,
    pub inventory_open: bool,
    pub carried_artifact_text: Option<String>,
    pub overhead_map_visible: bool,
    pub minimap_pen_active: bool,
    pub minimap_strokes: Vec<Vec<(f32, f32)>>,
    pub status_bar_visible: bool,
    pub team_name: String,
    pub team_vitality_pct: u8,
    pub active_unit_set: Option<usize>,
    pub populated_unit_sets: [bool; 10],
    pub active_bottom_button: Option<usize>,
    pub units: Vec<M3HudUnit>,
    pub selection_box: Option<[f32; 4]>,
    pub formation_line: Option<([f32; 2], [f32; 2])>,
    pub fade: Option<M3ScreenFade>,
    pub fps_text: Option<String>,
    pub cursor: Option<M3HudCursor>,
}

impl Default for M3HudState {
    fn default() -> Self {
        Self {
            title_lines: Vec::new(),
            selected_summary: None,
            subtitle: None,
            subtitle_alpha: 255,
            dialogue_history: Vec::new(),
            dialogue_history_open: false,
            dialogue_history_scroll: 0,
            event_banner: None,
            console_prompt: None,
            popup: None,
            paused: false,
            hints_open: false,
            inventory_open: false,
            carried_artifact_text: None,
            overhead_map_visible: true,
            minimap_pen_active: false,
            minimap_strokes: Vec::new(),
            status_bar_visible: true,
            team_name: "Light".to_owned(),
            team_vitality_pct: 100,
            active_unit_set: None,
            populated_unit_sets: [false; 10],
            active_bottom_button: None,
            units: Vec::new(),
            selection_box: None,
            formation_line: None,
            fade: None,
            fps_text: None,
            cursor: None,
        }
    }
}

impl M3HudState {
    pub fn begin_minimap_stroke(&mut self, cell_x: f32, cell_y: f32) {
        self.minimap_strokes.push(vec![(cell_x, cell_y)]);
        self.trim_minimap_strokes();
    }

    pub fn extend_minimap_stroke(&mut self, cell_x: f32, cell_y: f32) {
        if let Some(stroke) = self.minimap_strokes.last_mut() {
            if let Some(&(lx, ly)) = stroke.last() {
                let dx = cell_x - lx;
                let dy = cell_y - ly;
                if dx * dx + dy * dy < MINIMAP_STROKE_MIN_STEP_SQ {
                    return;
                }
            }
            stroke.push((cell_x, cell_y));
            self.trim_minimap_strokes();
        } else {
            self.begin_minimap_stroke(cell_x, cell_y);
        }
    }

    pub fn clear_minimap_strokes(&mut self) {
        self.minimap_strokes.clear();
    }

    fn trim_minimap_strokes(&mut self) {
        let mut total: usize = self.minimap_strokes.iter().map(Vec::len).sum();
        while total > MAX_MINIMAP_STROKE_POINTS {
            let excess = total - MAX_MINIMAP_STROKE_POINTS;
            let Some(first) = self.minimap_strokes.first_mut() else {
                break;
            };
            if first.len() <= excess {
                total -= first.len();
                self.minimap_strokes.remove(0);
            } else {
                first.drain(..excess);
                break;
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum M3HudAction {
    None,
    Consumed,
    TogglePause,
    ToggleHints,
    ToggleDialogueHistory,
    ScrollDialogueHistory(i32),
    ToggleOverheadMap,
    ToggleMinimapPen,
    ClearMinimapDrawings,
    ToggleStatusBar,
    MinimapJump { cell_x: f32, cell_y: f32 },
    MinimapDrawStart { cell_x: f32, cell_y: f32 },
    MinimapDrawPoint { cell_x: f32, cell_y: f32 },
    UnitSetButton(usize),
    BottomCommand(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HudButton {
    Pause,
    Hints,
    HistoryToggle,
    HistoryScrollUp,
    HistoryScrollDown,
    MapToggle,
    MapPencil,
    MapEraser,
    StatusToggle,
    UnitSet(usize),
    Bottom(usize),
}

#[derive(Debug, Clone)]
pub struct M3HudDialogDefs {
    pub left_cap_width: i32,
    pub right_bar_width: i32,
    pub top_bar_height: i32,
    pub header_rect: Rect,
    pub pause_rect: Rect,
    pub hints_rect: Rect,
    pub ammo_count_rect: Rect,
    pub unit_set_rect: Rect,
    pub unit_set_items: Vec<Rect>,
    pub map_bar_rect: Rect,
    pub map_bar_items: Vec<Rect>,
    pub bottom_bar_rect: Rect,
    pub bottom_bar_items: Vec<Rect>,
}

impl Default for M3HudDialogDefs {
    fn default() -> Self {
        let unit_set_items = (0..UNIT_SET_COUNT)
            .map(|i| {
                let x = (i as i32) * 38;
                Rect::new(0, x, 22, x + 36)
            })
            .collect();
        let map_bar_items = vec![
            Rect::new(0, 0, 22, 37),
            Rect::new(0, 38, 22, 58),
            Rect::new(0, 59, 22, 79),
            Rect::new(0, 80, 22, 95),
            Rect::new(0, 96, 22, 112),
        ];
        let mut bottom_bar_items = Vec::with_capacity(BOTTOM_BUTTON_COUNT);
        for i in 0..BOTTOM_BUTTON_COUNT {
            let group_gap = if i >= 8 {
                50
            } else if i >= 3 {
                25
            } else {
                0
            };
            let x = (i as i32) * 33 + group_gap;
            bottom_bar_items.push(Rect::new(0, x, 22, x + 31));
        }
        Self {
            left_cap_width: LEFT_CAP_BASE_WIDTH,
            right_bar_width: RIGHT_BAR_BASE_WIDTH,
            top_bar_height: TOP_BAR_BASE_HEIGHT,
            header_rect: Rect::new(8, 4, 24, 1100),
            pause_rect: Rect::new(25, 10, 47, 68),
            hints_rect: Rect::new(50, 10, 72, 68),
            ammo_count_rect: Rect::new(5, 1, 21, 77),
            unit_set_rect: Rect::new(96, 592, 118, 1008),
            unit_set_items,
            map_bar_rect: Rect::new(96, 1481, 118, 1595),
            map_bar_items,
            bottom_bar_rect: Rect::new(1175, 0, 1197, 640),
            bottom_bar_items,
        }
    }
}

impl M3HudDialogDefs {
    pub fn from_archive(archive: &TagArchive) -> Self {
        let mut defs = Self::default();
        let load_bina = |id: FourCC| -> Option<DialogDefinition> {
            let entry = archive.find_tag_by_id(FourCC(*b"bina"), id)?;
            let raw = archive.get_tag_data(entry).ok()?;
            DialogDefinition::from_bytes(&raw).ok()
        };

        if let Some(lebc) = load_bina(BINA_LEBC) {
            defs.left_cap_width = lebc.rect.width().max(1);
            defs.top_bar_height = lebc.rect.height().max(1);
        }
        if let Some(maba) = load_bina(BINA_MABA) {
            defs.top_bar_height = defs.top_bar_height.max(maba.rect.height());
            if let Some(stat) = maba.items.iter().find(|it| it.id == 1) {
                defs.header_rect = stat.rect;
            }
        }
        if let Some(riba) = load_bina(BINA_RIBA) {
            defs.right_bar_width = riba.rect.width().max(1);
            for item in &riba.items {
                if item.id == 1 {
                    defs.pause_rect = item.rect;
                } else if item.id == 2 {
                    defs.hints_rect = item.rect;
                } else if item.id == 3 {
                    defs.ammo_count_rect = item.rect;
                }
            }
        }
        if let Some(unsb) = load_bina(BINA_UNSB)
            && !unsb.items.is_empty()
        {
            defs.unit_set_rect = unsb.rect;
            defs.unit_set_items = unsb.items.iter().map(|it| it.rect).collect();
        }
        if let Some(mabu) = load_bina(BINA_MABU)
            && !mabu.items.is_empty()
        {
            defs.map_bar_rect = mabu.rect;
            defs.map_bar_items = mabu.items.iter().map(|it| it.rect).collect();
        }
        if let Some(bobb) = load_bina(BINA_BOBB)
            && !bobb.items.is_empty()
        {
            defs.bottom_bar_rect = bobb.rect;
            defs.bottom_bar_items = bobb.items.iter().map(|it| it.rect).collect();
        }
        defs
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct M3HudLayout {
    pub viewport: (u32, u32),
    pub scale: f32,
    pub top_bar: Rect,
    pub pause_button: Rect,
    pub hints_button: Rect,
    pub history_toggle_button: Rect,
    pub unit_set_bar: Rect,
    pub unit_set_buttons: Vec<Rect>,
    pub map_bar: Rect,
    pub map_buttons: Vec<Rect>,
    pub status_bar: Rect,
    pub minimap: Rect,
    pub bottom_bar: Rect,
    pub bottom_buttons: Vec<Rect>,
    pub subtitle_bar: Rect,
    pub event_banner_bar: Rect,
    pub console_prompt_bar: Rect,
}

fn scale_px(v: i32, s: f32) -> i32 {
    (v as f32 * s).round() as i32
}

fn scale_rect(r: Rect, origin_x: i32, origin_y: i32, s: f32) -> Rect {
    Rect::new(
        origin_y + scale_px(r.top, s),
        origin_x + scale_px(r.left, s),
        origin_y + scale_px(r.bottom, s),
        origin_x + scale_px(r.right, s),
    )
}

impl M3HudLayout {
    pub fn compute_for_ui(ui: UiScale, defs: &M3HudDialogDefs, map_aspect: f32) -> Self {
        Self::compute(ui.logical, defs, map_aspect)
    }

    pub fn compute(viewport: (u32, u32), defs: &M3HudDialogDefs, map_aspect: f32) -> Self {
        let vw = viewport.0.max(1) as i32;
        let vh = viewport.1.max(1) as i32;
        // Myth III HUD chrome is authored at 1:1 native pixels (640px minimum width); only shrink
        // below 640px so bars remain visible on tiny viewports.
        let scale = (vw as f32 / 640.0).clamp(0.5, 1.0);

        let top_h = scale_px(defs.top_bar_height, scale).max(48);
        let left_w = scale_px(defs.left_cap_width, scale);
        let right_w = scale_px(defs.right_bar_width, scale).max(48);
        let top_bar = Rect::new(0, 0, top_h, vw);
        let right_x = vw - right_w;
        let pause_button = scale_rect(defs.pause_rect, right_x, 0, scale);
        let hints_button = scale_rect(defs.hints_rect, right_x, 0, scale);
        let scroll_w = scale_px(SCROLLBAR_WIDTH, scale).max(10);
        let scroll_left = (right_x - scroll_w).max(left_w);
        let history_toggle_button = Rect::new(
            scale_px(25, scale),
            scroll_left,
            scale_px(41, scale).max(scale_px(25, scale) + 12),
            right_x.max(scroll_left + 1),
        );

        let unsb_w = scale_px(defs.unit_set_rect.width(), scale);
        let unsb_h = scale_px(defs.unit_set_rect.height(), scale).max(14);
        let mabu_w = scale_px(defs.map_bar_rect.width(), scale);
        let mabu_h = scale_px(defs.map_bar_rect.height(), scale).max(14);
        let mabu_x = (vw - mabu_w - scale_px(10, scale)).max(0);
        let unsb_y = top_h - scale_px(6, scale).max(2);
        let unsb_x = ((vw - unsb_w) / 2).max(0);
        let unit_set_bar = Rect::new(unsb_y, unsb_x, unsb_y + unsb_h, unsb_x + unsb_w);
        let unit_set_buttons = defs
            .unit_set_items
            .iter()
            .map(|&r| scale_rect(r, unsb_x, unsb_y, scale))
            .collect();

        let mabu_y = unsb_y;
        let map_bar = Rect::new(mabu_y, mabu_x, mabu_y + mabu_h, mabu_x + mabu_w);
        let map_buttons = defs
            .map_bar_items
            .iter()
            .map(|&r| scale_rect(r, mabu_x, mabu_y, scale))
            .collect();

        let status_w = scale_px(STATUS_BAR_BASE_WIDTH, scale).min(vw);
        let status_h = scale_px(STATUS_BAR_BASE_HEIGHT, scale).max(28);
        let status_y = unit_set_bar.bottom + scale_px(8, scale).max(4);
        let status_bar = Rect::new(status_y, 0, status_y + status_h, status_w);

        let aspect = map_aspect.clamp(0.5, 2.0);
        let max_dim = (vw as f32 * 0.15).min(vh as f32 * 0.20).clamp(96.0, 240.0);
        let (mm_w, mm_h) = if aspect >= 1.0 {
            (max_dim.round() as i32, (max_dim / aspect).round() as i32)
        } else {
            ((max_dim * aspect).round() as i32, max_dim.round() as i32)
        };
        let mm_margin = scale_px(18, scale).max(6);
        let mm_right = vw - mm_margin;
        let mm_top = map_bar.bottom + scale_px(8, scale).max(2);
        let minimap = Rect::new(mm_top, mm_right - mm_w, mm_top + mm_h, mm_right);

        let bobb_w = scale_px(defs.bottom_bar_rect.width(), scale).min(vw);
        let bobb_h = scale_px(defs.bottom_bar_rect.height(), scale).max(16);
        let bobb_x = (vw - bobb_w) / 2;
        let bobb_y = vh - bobb_h;
        let bottom_bar = Rect::new(bobb_y, bobb_x, vh, bobb_x + bobb_w);
        let bottom_buttons = defs
            .bottom_bar_items
            .iter()
            .map(|&r| scale_rect(r, bobb_x, bobb_y, scale))
            .collect();

        let sub_h = scale_px(20, scale).max(16);
        let sub_bottom = bottom_bar.top - scale_px(3, scale).max(1);
        let subtitle_bar = Rect::new(sub_bottom - sub_h, 0, sub_bottom, vw);

        let event_h = scale_px(20, scale).max(16);
        let event_bottom = bottom_bar.top - scale_px(3, scale).max(1);
        let event_banner_bar = Rect::new(event_bottom - event_h, 0, event_bottom, vw);

        let prompt_pad = scale_px(4, scale).max(2);
        let prompt_h = scale_px(22, scale).max(18);
        let prompt_bottom = (bottom_bar.top - prompt_pad).max(prompt_h);
        let prompt_right = (vw - prompt_pad).max(prompt_pad + 1);
        let console_prompt_bar = Rect::new(
            (prompt_bottom - prompt_h).max(0),
            prompt_pad,
            prompt_bottom,
            prompt_right,
        );

        Self {
            viewport,
            scale,
            top_bar,
            pause_button,
            hints_button,
            history_toggle_button,
            unit_set_bar,
            unit_set_buttons,
            map_bar,
            map_buttons,
            status_bar,
            minimap,
            bottom_bar,
            bottom_buttons,
            subtitle_bar,
            event_banner_bar,
            console_prompt_bar,
        }
    }

    pub fn cell_to_minimap_px(
        &self,
        cell_x: f32,
        cell_y: f32,
        cell_width: u16,
        cell_height: u16,
    ) -> (i32, i32) {
        let cw = f32::from(cell_width.max(1));
        let ch = f32::from(cell_height.max(1));
        // Overhead map art matches Myth III's horizontal world axis (cell_x = 0 on the right).
        let u = (1.0 - cell_x / cw).clamp(0.0, 1.0);
        let v = (cell_y / ch).clamp(0.0, 1.0);
        let px = self.minimap.left + (u * self.minimap.width() as f32).round() as i32;
        let py = self.minimap.top + (v * self.minimap.height() as f32).round() as i32;
        (px, py)
    }

    pub fn minimap_px_to_cell(
        &self,
        px: f32,
        py: f32,
        cell_width: u16,
        cell_height: u16,
    ) -> Option<(f32, f32)> {
        let ix = px.round() as i32;
        let iy = py.round() as i32;
        if !self.minimap.contains(ix, iy) {
            return None;
        }
        let u =
            ((px - self.minimap.left as f32) / self.minimap.width().max(1) as f32).clamp(0.0, 1.0);
        let v =
            ((py - self.minimap.top as f32) / self.minimap.height().max(1) as f32).clamp(0.0, 1.0);
        Some((
            (1.0 - u) * f32::from(cell_width),
            v * f32::from(cell_height),
        ))
    }

    pub fn dialogue_history_panel_rect(
        &self,
        status_bar_visible: bool,
        overhead_map_visible: bool,
    ) -> Rect {
        let vw = self.viewport.0.max(1) as i32;
        let vh = self.viewport.1.max(1) as i32;
        let s = self.scale;
        let gap = scale_px(8, s).max(4);
        let left = if vw >= 800 {
            scale_px(LEFT_CAP_BASE_WIDTH, s)
        } else {
            scale_px(16, s).max(4)
        };
        let main_right = self.history_toggle_button.right.min(vw - gap);
        let right = if overhead_map_visible {
            (self.minimap.left - gap).min(main_right)
        } else {
            main_right
        }
        .max((left + 160).min(vw - gap));
        let mut top = self.unit_set_bar.bottom + gap;
        if status_bar_visible && left < self.status_bar.right + gap {
            top = top.max(self.status_bar.bottom + gap);
        }
        let max_bottom = (self.subtitle_bar.top - gap).max(top + 60);
        let available_h = (max_bottom - top).max(60);
        let target_h = ((vh * 40) / 100).clamp(160, 340).min(available_h);
        Rect::new(top, left, top + target_h, right)
    }

    pub fn dialogue_history_scroll_buttons(panel: Rect, scale: f32) -> (Rect, Rect) {
        let border_r = scale_px(6, scale).max(3);
        let sb_w = scale_px(SCROLLBAR_WIDTH, scale).max(10);
        let sb_h = scale_px(16, scale).max(12);
        let sb_right = (panel.right - border_r).max(panel.left + sb_w);
        let sb_left = (sb_right - sb_w).max(panel.left);
        let up_top = panel.top + scale_px(32, scale).max(24);
        let up = Rect::new(up_top, sb_left, up_top + sb_h, sb_right);
        let down_bottom = (panel.bottom - scale_px(16, scale).max(10)).max(up.bottom + sb_h);
        let down = Rect::new(down_bottom - sb_h, sb_left, down_bottom, sb_right);
        (up, down)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn hit_test_window(
        &self,
        x: f32,
        y: f32,
        ui: UiScale,
        overhead_map_visible: bool,
        status_bar_visible: bool,
        cell_width: u16,
        cell_height: u16,
    ) -> M3HudAction {
        let (lx, ly) = ui.to_logical(x, y);
        self.hit_test(
            lx as f32,
            ly as f32,
            overhead_map_visible,
            status_bar_visible,
            cell_width,
            cell_height,
        )
    }

    pub fn hit_test(
        &self,
        x: f32,
        y: f32,
        overhead_map_visible: bool,
        status_bar_visible: bool,
        cell_width: u16,
        cell_height: u16,
    ) -> M3HudAction {
        self.hit_test_with_history(
            x,
            y,
            overhead_map_visible,
            status_bar_visible,
            false,
            cell_width,
            cell_height,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn hit_test_with_history(
        &self,
        x: f32,
        y: f32,
        overhead_map_visible: bool,
        status_bar_visible: bool,
        dialogue_history_open: bool,
        cell_width: u16,
        cell_height: u16,
    ) -> M3HudAction {
        self.hit_test_with_minimap(
            x,
            y,
            overhead_map_visible,
            status_bar_visible,
            dialogue_history_open,
            cell_width,
            cell_height,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn hit_test_with_minimap(
        &self,
        x: f32,
        y: f32,
        overhead_map_visible: bool,
        status_bar_visible: bool,
        dialogue_history_open: bool,
        cell_width: u16,
        cell_height: u16,
        minimap_view: Option<MinimapView>,
    ) -> M3HudAction {
        let ix = x.round() as i32;
        let iy = y.round() as i32;

        if self.pause_button.contains(ix, iy) {
            return M3HudAction::TogglePause;
        }
        if self.hints_button.contains(ix, iy) {
            return M3HudAction::ToggleHints;
        }
        if self.history_toggle_button.contains(ix, iy) {
            return M3HudAction::ToggleDialogueHistory;
        }
        if self.top_bar.contains(ix, iy) {
            return M3HudAction::Consumed;
        }
        for (i, r) in self.unit_set_buttons.iter().enumerate() {
            if r.contains(ix, iy) {
                return M3HudAction::UnitSetButton(i);
            }
        }
        if self.unit_set_bar.contains(ix, iy) {
            return M3HudAction::Consumed;
        }
        if let Some(first) = self.map_buttons.first()
            && first.contains(ix, iy)
        {
            return M3HudAction::ToggleOverheadMap;
        }
        if let Some(pencil_btn) = self.map_buttons.get(1)
            && pencil_btn.contains(ix, iy)
        {
            return M3HudAction::ToggleMinimapPen;
        }
        if let Some(eraser_btn) = self.map_buttons.get(2)
            && eraser_btn.contains(ix, iy)
        {
            return M3HudAction::ClearMinimapDrawings;
        }
        if let Some(status_btn) = self.map_buttons.get(4)
            && status_btn.contains(ix, iy)
        {
            return M3HudAction::ToggleStatusBar;
        }
        if self.map_bar.contains(ix, iy) {
            return M3HudAction::Consumed;
        }
        if dialogue_history_open {
            let panel = self.dialogue_history_panel_rect(status_bar_visible, overhead_map_visible);
            let (up_btn, down_btn) = Self::dialogue_history_scroll_buttons(panel, self.scale);
            if up_btn.contains(ix, iy) {
                return M3HudAction::ScrollDialogueHistory(1);
            }
            if down_btn.contains(ix, iy) {
                return M3HudAction::ScrollDialogueHistory(-1);
            }
            if panel.contains(ix, iy) {
                return M3HudAction::Consumed;
            }
        }
        if status_bar_visible && self.status_bar.contains(ix, iy) {
            return M3HudAction::Consumed;
        }
        if overhead_map_visible {
            let hit = match minimap_view {
                Some(view) => view.px_to_cell(x, y, cell_width, cell_height),
                None => self.minimap_px_to_cell(x, y, cell_width, cell_height),
            };
            if let Some((cell_x, cell_y)) = hit {
                return M3HudAction::MinimapJump { cell_x, cell_y };
            }
        }
        for (i, r) in self.bottom_buttons.iter().enumerate() {
            if r.contains(ix, iy) {
                return M3HudAction::BottomCommand(i);
            }
        }
        if self.bottom_bar.contains(ix, iy) {
            return M3HudAction::Consumed;
        }
        M3HudAction::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct MinimapView {
    rect: Rect,
    base_bottom: i32,
    src: [i32; 4],
    u0: f32,
    v0: f32,
    win_u: f32,
    win_v: f32,
}

impl MinimapView {
    fn full(rect: Rect, art_dims: (u32, u32)) -> Self {
        Self {
            rect,
            base_bottom: rect.bottom,
            src: [0, 0, art_dims.0.max(1) as i32, art_dims.1.max(1) as i32],
            u0: 0.0,
            v0: 0.0,
            win_u: 1.0,
            win_v: 1.0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_explored(
        layout: &M3HudLayout,
        ui: UiScale,
        overhead_scrolling: bool,
        art_dims: (u32, u32),
        window: (i32, i32),
        scroll: (i16, i16),
        offset: (i16, i16),
    ) -> Self {
        let art_w = art_dims.0.max(1) as i32;
        let art_h = art_dims.1.max(1) as i32;
        let win_w = window.0.clamp(1, art_w);
        let win_h = window.1.clamp(1, art_h);
        let (mm_w, mm_h) = if overhead_scrolling {
            let vw_f = ui.logical.0.max(1) as f32;
            let vh_f = ui.logical.1.max(1) as f32;
            (
                (win_w as f32 * vw_f / 1024.0).round().clamp(48.0, 240.0) as i32,
                (win_h as f32 * vh_f / 768.0).round().clamp(48.0, 240.0) as i32,
            )
        } else {
            (
                layout.minimap.width().max(1),
                layout.minimap.height().max(1),
            )
        };
        let base_left = (layout.minimap.right - mm_w).max(0);
        let base_top = layout.minimap.top;
        let base_bottom = base_top + mm_h;
        let scale_x = mm_w as f32 / win_w as f32;
        let scale_y = mm_h as f32 / win_h as f32;
        let off_x = (f32::from(offset.0) * scale_x).round() as i32;
        let off_y = (f32::from(offset.1) * scale_y).round() as i32;
        let left = base_left + off_x;
        let top = base_top + off_y;
        let sx = i32::from(scroll.0).clamp(0, (art_w - win_w).max(0));
        let sy = i32::from(scroll.1).clamp(0, (art_h - win_h).max(0));
        Self {
            rect: Rect::new(top, left, top + mm_h, left + mm_w),
            base_bottom,
            src: [0, 0, win_w, win_h],
            u0: sx as f32 / art_w as f32,
            v0: sy as f32 / art_h as f32,
            win_u: win_w as f32 / art_w as f32,
            win_v: win_h as f32 / art_h as f32,
        }
    }

    fn cell_to_px(
        &self,
        cell_x: f32,
        cell_y: f32,
        cell_width: u16,
        cell_height: u16,
    ) -> (i32, i32) {
        let cw = f32::from(cell_width.max(1));
        let ch = f32::from(cell_height.max(1));
        let u = ((1.0 - cell_x / cw) - self.u0) / self.win_u;
        let v = ((cell_y / ch) - self.v0) / self.win_v;
        (
            self.rect.left + (u * self.rect.width() as f32).round() as i32,
            self.rect.top + (v * self.rect.height() as f32).round() as i32,
        )
    }

    fn px_to_cell(
        &self,
        px: f32,
        py: f32,
        cell_width: u16,
        cell_height: u16,
    ) -> Option<(f32, f32)> {
        let ix = px.round() as i32;
        let iy = py.round() as i32;
        if !self.rect.contains(ix, iy) {
            return None;
        }
        let local_u =
            ((px - self.rect.left as f32) / self.rect.width().max(1) as f32).clamp(0.0, 1.0);
        let local_v =
            ((py - self.rect.top as f32) / self.rect.height().max(1) as f32).clamp(0.0, 1.0);
        let u = (self.u0 + local_u * self.win_u).clamp(0.0, 1.0);
        let v = (self.v0 + local_v * self.win_v).clamp(0.0, 1.0);
        Some((
            (1.0 - u) * f32::from(cell_width),
            v * f32::from(cell_height),
        ))
    }
}

pub fn load_m3_mission_title_lines(archive: &TagArchive, mesh: &M3MeshTag) -> Vec<String> {
    let Some(stli_id) = mesh.string_list_tag else {
        return Vec::new();
    };
    let Some(entry) = archive.find_tag_by_id(FourCC(*b"stli"), stli_id) else {
        return Vec::new();
    };
    let Ok(raw) = archive.get_tag_data(entry) else {
        return Vec::new();
    };
    let Ok(list) = StringListTag::from_bytes(&raw) else {
        return Vec::new();
    };
    let raw_lines: Vec<String> = list
        .strings
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    if raw_lines.len() >= 4 {
        vec![
            raw_lines[0].clone(),
            format!("{}, {}", raw_lines[1], raw_lines[2]),
            raw_lines[3].clone(),
        ]
    } else {
        raw_lines
    }
}

struct M3HudStrings {
    pause: String,
    hints: String,
    set: String,
}

impl Default for M3HudStrings {
    fn default() -> Self {
        Self {
            pause: "Pause".to_owned(),
            hints: "Hints".to_owned(),
            set: "Set".to_owned(),
        }
    }
}

impl M3HudStrings {
    fn from_archive(archive: &TagArchive) -> Self {
        let mut out = Self::default();
        let Some(entry) = archive.find_tag_by_id(FourCC(*b"stli"), INGA_STLI_ID) else {
            return out;
        };
        let Ok(raw) = archive.get_tag_data(entry) else {
            return out;
        };
        let Ok(list) = StringListTag::from_bytes(&raw) else {
            return out;
        };
        if let Some(s) = list.get(0) {
            out.pause = s.to_owned();
        }
        if let Some(s) = list.get(1) {
            out.hints = s.to_owned();
        }
        if let Some(s) = list.get(2) {
            out.set = s.to_owned();
        }
        out
    }
}

fn load_font_family(archive: &TagArchive, candidates: &[FourCC]) -> Option<FontFamily> {
    for &id in candidates {
        if let Ok(family) = FontFamily::load(id, |fid| {
            let entry = archive.find_tag_by_id(FourCC(*b"font"), fid)?;
            archive.get_tag_data(entry).ok()
        }) {
            return Some(family);
        }
    }
    None
}

fn load_locale(archive: &TagArchive) -> TextLocale {
    archive
        .find_tag_by_id(FourCC(*b"stli"), font::TEXT_LOCALE_ID)
        .and_then(|e| archive.get_tag_data(e).ok())
        .map(|d| TextLocale::from_stli_bytes(&d))
        .unwrap_or_else(|| TextLocale::from_stli_bytes(&[]))
}

fn load_m3_visibility_stencils(archive: &TagArchive) -> HashMap<FourCC, i16> {
    let mut out = HashMap::new();
    for entry in archive.find_tags_by_type(FourCC(*b"mons")) {
        let Ok(raw) = archive.get_tag_data(entry) else {
            continue;
        };
        if let Some(b) = raw.get(0x1f0..0x1f2) {
            out.insert(entry.tag_id, i16::from_be_bytes([b[0], b[1]]));
        }
    }
    out
}

fn load_overhead_map_rgba(
    archive: &TagArchive,
    mesh: &M3MeshTag,
    fallback_landscape: Option<(u32, u32, &[u8])>,
) -> Option<(u32, u32, Vec<u8>)> {
    if let Some(id) = mesh.map_art_tag
        && let Some(entry) = archive.find_tag_by_id(FourCC(*b".256"), id)
        && let Ok(raw) = archive.get_tag_data(entry)
        && let Ok(coll) = CollectionTag::from_bytes(&raw)
        && let Some(frame) = coll.frame(0)
        && frame.width > 0
        && frame.height > 0
    {
        let palette = coll.palette();
        let w = u32::from(frame.width);
        let h = u32::from(frame.height);
        let expected_pixels = usize::try_from(w)
            .ok()
            .and_then(|ww| ww.checked_mul(usize::try_from(h).ok()?));
        let expected_bytes = expected_pixels.and_then(|n| n.checked_mul(4));
        if let (Some(expected_pixels), Some(expected_bytes)) = (expected_pixels, expected_bytes)
            && frame.pixels.len() >= expected_pixels
        {
            let mut rgba = Vec::with_capacity(expected_bytes);
            for &idx in &frame.pixels[..expected_pixels] {
                if idx == 0 {
                    rgba.extend_from_slice(&[0, 0, 0, 0]);
                } else {
                    let c = palette.get(idx as usize).copied().unwrap_or([0, 0, 0, 255]);
                    rgba.extend_from_slice(&[c[0], c[1], c[2], 255]);
                }
            }
            return Some((w, h, rgba));
        }
    }

    let (lw, lh, src) = fallback_landscape?;
    resample_fallback_overhead_rgba(lw, lh, src)
}

fn resample_fallback_overhead_rgba(lw: u32, lh: u32, src: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if lw == 0 || lh == 0 {
        return None;
    }
    let src_bytes = usize::try_from(lw)
        .ok()?
        .checked_mul(usize::try_from(lh).ok()?)?
        .checked_mul(4)?;
    if src.len() < src_bytes {
        return None;
    }
    let out_w = 256u32;
    let out_h = 256u32;
    let out_bytes = (out_w as usize)
        .checked_mul(out_h as usize)?
        .checked_mul(4)?;
    let mut out = vec![0u8; out_bytes];
    for y in 0..out_h {
        let sy =
            ((u64::from(y) * u64::from(lh)) / u64::from(out_h)).min(u64::from(lh - 1)) as usize;
        for x in 0..out_w {
            let sx =
                ((u64::from(x) * u64::from(lw)) / u64::from(out_w)).min(u64::from(lw - 1)) as usize;
            let si = (sy * (lw as usize) + sx) * 4;
            let di = ((y as usize) * (out_w as usize) + (x as usize)) * 4;
            out[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
    Some((out_w, out_h, out))
}

fn encode_mac_roman(s: &str) -> Vec<u8> {
    mandrake_common::mac_roman::encode(s)
}

pub fn compute_team_vitality_pct(units: &[(i16, bool, i16, i16)], team: i16) -> u8 {
    let mut total_max: i64 = 0;
    let mut total_cur: i64 = 0;
    for &(unit_team, alive, vitality, max_vitality) in units {
        if unit_team != team || max_vitality <= 0 {
            continue;
        }
        total_max += i64::from(max_vitality);
        if alive {
            total_cur += i64::from(vitality.clamp(0, max_vitality));
        }
    }
    if total_max <= 0 {
        return 100;
    }
    ((total_cur * 100 + total_max / 2) / total_max).clamp(0, 100) as u8
}

#[derive(Debug, Clone)]
pub struct M3SelectedUnitInfo<'a> {
    pub singular_name: &'a str,
    pub plural_name: &'a str,
    pub individual_name: Option<&'a str>,
    pub flavor: Option<&'a str>,
    pub portrait_tag: Option<FourCC>,
    pub ammo_icon_tag: Option<FourCC>,
    pub ammo_remaining: i8,
    pub is_local_team: bool,
    pub vitality: i16,
    pub max_vitality: i16,
    pub kills: u32,
    pub experience: i16,
    pub levels_survived: u8,
}

pub fn format_selected_unit_summary(
    units: &[M3SelectedUnitInfo<'_>],
) -> Option<M3SelectedUnitSummary> {
    if units.is_empty() {
        return None;
    }
    if units.len() == 1 {
        let u = &units[0];
        let heading = match u.individual_name.filter(|n| !n.is_empty()) {
            Some(name) if !name.eq_ignore_ascii_case(u.singular_name) => {
                format!("{name} ({})", u.singular_name)
            }
            Some(name) => name.to_owned(),
            None => u.singular_name.to_owned(),
        };
        let vit_pct = if u.max_vitality > 0 {
            ((i32::from(u.vitality.clamp(0, u.max_vitality)) * 100 + i32::from(u.max_vitality) / 2)
                / i32::from(u.max_vitality))
            .clamp(0, 100)
        } else {
            100
        };
        let details = format!("Vitality: {vit_pct}%   Kills: {}", u.kills);
        let description = u
            .flavor
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let ammo_icon = if u.is_local_team && u.ammo_remaining > 0 {
            u.ammo_icon_tag.map(|tag| (tag, u.ammo_remaining as u16))
        } else {
            None
        };
        let experience = u.experience.max(0) as u32;
        return Some(M3SelectedUnitSummary {
            heading,
            details,
            description,
            portrait_tag: u.portrait_tag,
            total_kills: u.kills,
            experience,
            levels_survived: u.levels_survived,
            is_veteran: u.levels_survived > 0,
            single_selection: true,
            ammo_icon,
        });
    }

    let mut groups: Vec<(&str, &str, usize, Option<FourCC>)> = Vec::new();
    let mut total_cur: i64 = 0;
    let mut total_max: i64 = 0;
    let mut total_kills: u32 = 0;
    let mut total_experience: u32 = 0;
    let mut max_levels_survived: u8 = 0;
    let mut any_veteran = false;
    for u in units {
        if let Some(g) = groups.iter_mut().find(|g| g.0 == u.singular_name) {
            g.2 += 1;
            if g.3.is_none() {
                g.3 = u.portrait_tag;
            }
        } else {
            groups.push((u.singular_name, u.plural_name, 1, u.portrait_tag));
        }
        if u.max_vitality > 0 {
            total_max += i64::from(u.max_vitality);
            total_cur += i64::from(u.vitality.clamp(0, u.max_vitality));
        }
        total_kills = total_kills.saturating_add(u.kills);
        total_experience = total_experience.saturating_add(u.experience.max(0) as u32);
        max_levels_survived = max_levels_survived.max(u.levels_survived);
        if u.levels_survived > 0 {
            any_veteran = true;
        }
    }
    let heading = if groups.len() == 1 {
        format!("{} {}", units.len(), groups[0].1)
    } else {
        let breakdown: Vec<String> = groups
            .iter()
            .take(3)
            .map(|&(s, p, count, _)| format!("{count} {}", if count == 1 { s } else { p }))
            .collect();
        let suffix = if groups.len() > 3 { ", ..." } else { "" };
        format!("{}{suffix}", breakdown.join(", "))
    };
    let portrait_tag = groups.iter().max_by_key(|g| g.2).and_then(|g| g.3);
    let avg_pct = if total_max > 0 {
        ((total_cur * 100 + total_max / 2) / total_max).clamp(0, 100)
    } else {
        100
    };
    let details = format!("Avg Vitality: {avg_pct}%   Kills: {total_kills}");
    let mut names = String::new();
    for u in units {
        let Some(name) = u.individual_name.map(str::trim).filter(|n| !n.is_empty()) else {
            continue;
        };
        if !names.is_empty() {
            names.push_str(", ");
        }
        names.push_str(name);
    }
    let description = if names.is_empty() {
        None
    } else {
        names.push('.');
        Some(names)
    };
    Some(M3SelectedUnitSummary {
        heading,
        details,
        description,
        portrait_tag,
        total_kills,
        experience: total_experience,
        levels_survived: max_levels_survived,
        is_veteran: any_veteran,
        single_selection: false,
        ammo_icon: None,
    })
}

fn hud_button_frame(enabled: bool, active: bool, hovered: bool, pressed: bool) -> i32 {
    if pressed {
        1
    } else if active || hovered {
        2
    } else if enabled {
        0
    } else {
        1
    }
}

fn top_bar_experience_icon_sequences(experience: u32, levels_survived: u8) -> Vec<i32> {
    let mut seqs = Vec::with_capacity(MAX_TOP_BAR_ICONS);
    if levels_survived > 0 && seqs.len() < MAX_TOP_BAR_ICONS {
        seqs.push(SEQ_ICON_VETERAN);
    }
    let mut rem = experience;
    for (value, seq) in [
        (100, SEQ_ICON_COMET),
        (25, SEQ_ICON_CROWN),
        (5, SEQ_ICON_SHIELD1),
        (1, SEQ_ICON_SWORD1),
    ] {
        while rem >= value && seqs.len() < MAX_TOP_BAR_ICONS {
            seqs.push(seq);
            rem -= value;
        }
    }
    seqs
}

fn draw_top_bar_icons(
    bmp: &mut Bitmap32,
    art: Option<&InterfaceArt>,
    ammo_icon_art: Option<&InterfaceArt>,
    min_x: i32,
    main_right: i32,
    summary: &M3SelectedUnitSummary,
) -> (i32, Option<u16>) {
    if !summary.single_selection {
        return (main_right, None);
    }
    let mut icons: Vec<(&InterfaceArt, i32)> = Vec::with_capacity(MAX_TOP_BAR_ICONS);
    if let Some(igam) = art {
        let levels = if summary.levels_survived > 0 {
            summary.levels_survived
        } else {
            u8::from(summary.is_veteran)
        };
        for seq in top_bar_experience_icon_sequences(summary.experience, levels) {
            icons.push((igam, seq));
        }
    }
    let mut drawn_ammo_count = None;
    if let Some((_, count)) = summary.ammo_icon
        && count > 0
        && let Some(icon_art) = ammo_icon_art
        && icons.len() < MAX_TOP_BAR_ICONS
    {
        icons.push((icon_art, 0));
        drawn_ammo_count = Some(count);
    }

    let mut right_edge = main_right;
    for &(icon_art, seq) in icons.iter().rev() {
        let Some((b, _)) = icon_art.bitmap(seq, 0, 0) else {
            continue;
        };
        let x = right_edge - b.width - TOP_BAR_ICON_GAP;
        if x < min_x {
            break;
        }
        interface_bitmap::draw_bitmap_from_sequence(
            bmp,
            icon_art,
            seq,
            0,
            0,
            Rect::new(TOP_BAR_ICON_Y, x, TOP_BAR_ICON_Y + b.height, x + b.width),
            placement::LEFT | placement::TOP,
            0,
            0,
        );
        right_edge = x;
    }
    (right_edge, drawn_ammo_count)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusBodyFontTier {
    Small,
    Medium,
    Large,
}

fn status_body_font_tier(bar_width: i32) -> StatusBodyFontTier {
    if bar_width > 1280 {
        StatusBodyFontTier::Large
    } else if bar_width > 1024 {
        StatusBodyFontTier::Medium
    } else {
        StatusBodyFontTier::Small
    }
}

fn select_status_body_font<'a>(
    bar_width: i32,
    font_small: Option<&'a FontFamily>,
    font_medium: Option<&'a FontFamily>,
    font_large: Option<&'a FontFamily>,
) -> Option<&'a FontFamily> {
    match status_body_font_tier(bar_width) {
        StatusBodyFontTier::Large => font_large.or(font_medium).or(font_small),
        StatusBodyFontTier::Medium => font_medium.or(font_small),
        StatusBodyFontTier::Small => font_small.or(font_medium),
    }
}

fn load_mons_icon_arts(
    archive: &TagArchive,
    offset: usize,
    extra: &[FourCC],
) -> HashMap<FourCC, InterfaceArt> {
    let mut arts = HashMap::new();
    let mut ids: Vec<FourCC> = Vec::new();
    for entry in archive.find_tags_by_type(FourCC(*b"mons")) {
        let Ok(raw) = archive.get_tag_data(entry) else {
            continue;
        };
        if let Some(b) = raw.get(offset..offset + 4) {
            let id = FourCC([b[0], b[1], b[2], b[3]]);
            if id.0 != [0, 0, 0, 0] && id.0 != [0xff, 0xff, 0xff, 0xff] {
                ids.push(id);
            }
        }
    }
    ids.extend_from_slice(extra);
    ids.sort_by_key(|id| id.0);
    ids.dedup();
    for id in ids {
        if let Some(entry) = archive.find_tag_by_id(FourCC(*b".256"), id)
            && let Ok(raw) = archive.get_tag_data(entry)
            && let Some(art) = InterfaceArt::from_bytes(raw)
        {
            arts.insert(id, art);
        }
    }
    arts
}

fn load_portrait_arts(archive: &TagArchive) -> HashMap<FourCC, InterfaceArt> {
    load_mons_icon_arts(archive, 0x21c, &[UPIC_ID])
}

fn load_ammo_icon_arts(archive: &TagArchive) -> HashMap<FourCC, InterfaceArt> {
    load_mons_icon_arts(archive, 0x228, &[])
}

#[allow(clippy::too_many_arguments)]
fn render_top_bar_bitmap_with_history(
    bar_width: i32,
    defs: &M3HudDialogDefs,
    art: Option<&InterfaceArt>,
    scroll_up_art: Option<&InterfaceArt>,
    scroll_down_art: Option<&InterfaceArt>,
    portrait_art: Option<&InterfaceArt>,
    ammo_icon_art: Option<&InterfaceArt>,
    font_large: Option<&FontFamily>,
    font_title: Option<&FontFamily>,
    font_small: Option<&FontFamily>,
    locale: &TextLocale,
    strings: &M3HudStrings,
    title_lines: &[String],
    selected_summary: Option<&M3SelectedUnitSummary>,
    pause_hovered: bool,
    pause_pressed: bool,
    hints_hovered: bool,
    hints_pressed: bool,
    history_hovered: bool,
    history_pressed: bool,
    paused: bool,
    hints_open: bool,
    dialogue_history_open: bool,
    inventory_text: Option<&str>,
) -> Bitmap32 {
    let w = bar_width.max(defs.left_cap_width + defs.right_bar_width + 1);
    let h = defs.top_bar_height;
    let mut bmp = Bitmap32::new(w, h, 0x0000_0000);

    if let Some(art) = art {
        let main_left = defs.left_cap_width;
        let main_right = w - defs.right_bar_width;
        let tile_w = art
            .bitmap(SEQ_MAIN_BAR, 0, 0)
            .map_or(512, |(b, _)| b.width.max(1));
        let mut x = main_left;
        while x < main_right {
            let r = Rect::new(0, x, h, (x + tile_w).min(main_right));
            interface_bitmap::draw_bitmap_from_sequence(
                &mut bmp,
                art,
                SEQ_MAIN_BAR,
                0,
                0,
                r,
                placement::LEFT | placement::TOP,
                0,
                0,
            );
            x += tile_w;
        }

        let left_r = Rect::new(0, 0, h, defs.left_cap_width);
        interface_bitmap::draw_bitmap_from_sequence(
            &mut bmp,
            art,
            SEQ_LEFT_BG,
            0,
            0,
            left_r,
            placement::LEFT | placement::TOP,
            0,
            0,
        );
        if let Some(portrait) = portrait_art {
            interface_bitmap::draw_bitmap_from_sequence(
                &mut bmp, portrait, 0, 0, 0, left_r, 0, 0, 0,
            );
        }
        interface_bitmap::draw_bitmap_from_sequence(
            &mut bmp,
            art,
            SEQ_LEFT_LENS,
            0,
            0,
            left_r,
            placement::LEFT | placement::TOP,
            0,
            0xa000,
        );
        interface_bitmap::draw_bitmap_from_sequence(
            &mut bmp,
            art,
            SEQ_LEFT_OVERLAY,
            0,
            0,
            left_r,
            placement::LEFT | placement::TOP,
            0,
            0,
        );

        let right_x = w - defs.right_bar_width;
        let right_r = Rect::new(0, right_x, h, w);
        interface_bitmap::draw_bitmap_from_sequence(
            &mut bmp,
            art,
            SEQ_RIGHT_BG,
            0,
            0,
            right_r,
            placement::LEFT | placement::TOP,
            0,
            0,
        );

        let pause_r = defs.pause_rect.offset(right_x, 0);
        let pause_frame = hud_button_frame(true, paused, pause_hovered, pause_pressed);
        interface_bitmap::draw_bitmap_from_sequence(
            &mut bmp,
            art,
            SEQ_RIGHT_BUTTONS,
            0,
            pause_frame,
            pause_r,
            placement::LEFT | placement::TOP,
            0,
            0,
        );

        let hints_r = defs.hints_rect.offset(right_x, 0);
        let hints_frame = hud_button_frame(true, hints_open, hints_hovered, hints_pressed);
        interface_bitmap::draw_bitmap_from_sequence(
            &mut bmp,
            art,
            SEQ_RIGHT_BUTTONS,
            0,
            hints_frame,
            hints_r,
            placement::LEFT | placement::TOP,
            0,
            0,
        );

        let scroll_left = (main_right - SCROLLBAR_WIDTH).max(main_left);
        let scroll_right = main_right.max(scroll_left + 1);
        if let Some(up_art) = scroll_up_art {
            blit_scroll_arrow(
                &mut bmp,
                up_art,
                dialogue_history_open,
                history_hovered,
                history_pressed,
                Rect::new(25, scroll_left, 41, scroll_right),
            );
        }
        if let Some(down_art) = scroll_down_art {
            blit_scaled_sequence_frame(
                &mut bmp,
                down_art,
                0,
                0,
                Rect::new(74, scroll_left, 90, scroll_right),
            );
        }
    }

    let main_right = w - defs.right_bar_width;
    let (icons_left, drawn_ammo_count) = if let Some(summary) = selected_summary {
        draw_top_bar_icons(
            &mut bmp,
            art,
            ammo_icon_art,
            defs.left_cap_width + defs.header_rect.left,
            main_right,
            summary,
        )
    } else {
        (main_right, None)
    };

    if let Some(fam) = font_small.or(font_title) {
        let right_x = w - defs.right_bar_width;
        if let Some(count) = drawn_ammo_count {
            let count_text = count.to_string();
            let count_bytes = encode_mac_roman(&count_text);
            font::draw_string(
                &mut bmp,
                defs.ammo_count_rect.offset(right_x, 0),
                TextClip::SameAsRect,
                fam,
                STYLE_PLAIN,
                &count_bytes,
                COLOR_AMMO_COUNT_TEXT,
                text_flags::SHADOW,
                0,
                locale,
            );
        }
        let caption_flags = text_flags::CENTER | text_flags::MIDDLE | text_flags::SHADOW;
        let pause_bytes = encode_mac_roman(&strings.pause);
        font::draw_string(
            &mut bmp,
            defs.pause_rect.offset(right_x, 0),
            TextClip::SameAsRect,
            fam,
            STYLE_PLAIN,
            &pause_bytes,
            COLOR_BUTTON_TEXT,
            caption_flags,
            0,
            locale,
        );
        let hints_bytes = encode_mac_roman(&strings.hints);
        font::draw_string(
            &mut bmp,
            defs.hints_rect.offset(right_x, 0),
            TextClip::SameAsRect,
            fam,
            STYLE_PLAIN,
            &hints_bytes,
            COLOR_BUTTON_TEXT,
            caption_flags,
            0,
            locale,
        );
    }

    if let Some(summary) = selected_summary
        && let Some(header_fam) = font_small.or(font_title)
        && !summary.heading.is_empty()
    {
        let header_left = defs.left_cap_width + defs.header_rect.left;
        let header_right = (icons_left - 4)
            .min(w - defs.right_bar_width - 8)
            .max(header_left + 1);
        let header_rect = Rect::new(
            defs.header_rect.top,
            header_left,
            defs.header_rect.bottom.min(h - 2),
            header_right,
        );
        let heading_bytes = encode_mac_roman(&summary.heading);
        font::draw_string(
            &mut bmp,
            header_rect,
            TextClip::SameAsRect,
            header_fam,
            STYLE_PLAIN,
            &heading_bytes,
            COLOR_TITLE_TEXT,
            text_flags::SHADOW,
            0,
            locale,
        );
    }

    if let Some(body_fam) = select_status_body_font(w, font_small, font_title, font_large) {
        let line_h = body_fam.font(STYLE_PLAIN).line_pitch().max(13);
        let text_left = defs.left_cap_width + 5;
        let text_right = (w - defs.right_bar_width - 20).max(text_left + 1);
        let start_y = 30;
        let body_bottom = (h - 10).max(start_y + line_h);
        if let Some(summary) = selected_summary {
            if let Some(desc) = summary.description.as_deref().filter(|s| !s.is_empty()) {
                let desc_bytes = encode_mac_roman(desc);
                font::draw_string(
                    &mut bmp,
                    Rect::new(start_y, text_left, body_bottom, text_right),
                    TextClip::SameAsRect,
                    body_fam,
                    STYLE_PLAIN,
                    &desc_bytes,
                    COLOR_TITLE_TEXT,
                    text_flags::WRAP | text_flags::SHADOW,
                    0,
                    locale,
                );
            } else {
                let details_bytes = encode_mac_roman(&summary.details);
                font::draw_string(
                    &mut bmp,
                    Rect::new(
                        start_y,
                        text_left,
                        (start_y + line_h + 2).min(body_bottom),
                        text_right,
                    ),
                    TextClip::SameAsRect,
                    body_fam,
                    STYLE_PLAIN,
                    &details_bytes,
                    COLOR_BUTTON_TEXT,
                    text_flags::SHADOW,
                    0,
                    locale,
                );
                let second_y = start_y + line_h + 2;
                if let Some(inv_text) = inventory_text {
                    let bytes = encode_mac_roman(inv_text);
                    font::draw_string(
                        &mut bmp,
                        Rect::new(
                            second_y,
                            text_left,
                            (second_y + line_h + 2).min(body_bottom),
                            text_right,
                        ),
                        TextClip::SameAsRect,
                        body_fam,
                        STYLE_PLAIN,
                        &bytes,
                        COLOR_BUTTON_TEXT,
                        text_flags::SHADOW,
                        0,
                        locale,
                    );
                } else if let Some(mission_title) = title_lines.first() {
                    let bytes = encode_mac_roman(mission_title);
                    font::draw_string(
                        &mut bmp,
                        Rect::new(
                            second_y,
                            text_left,
                            (second_y + line_h + 2).min(body_bottom),
                            text_right,
                        ),
                        TextClip::SameAsRect,
                        body_fam,
                        STYLE_PLAIN,
                        &bytes,
                        COLOR_TITLE_TEXT,
                        text_flags::SHADOW,
                        0,
                        locale,
                    );
                }
            }
        } else {
            let mut y = start_y;
            let wrap_width = (text_right - text_left).max(1);
            for line in title_lines {
                if y >= body_bottom {
                    break;
                }
                let bytes = encode_mac_roman(line);
                let rect = Rect::new(y, text_left, body_bottom, text_right);
                font::draw_string(
                    &mut bmp,
                    rect,
                    TextClip::SameAsRect,
                    body_fam,
                    STYLE_PLAIN,
                    &bytes,
                    COLOR_TITLE_TEXT,
                    text_flags::WRAP | text_flags::SHADOW,
                    0,
                    locale,
                );
                let wrapped_h =
                    font::string_height(body_fam, STYLE_PLAIN, &bytes, wrap_width, locale);
                y += wrapped_h.max(line_h);
            }
        }
    }

    bmp
}

#[allow(clippy::too_many_arguments)]
fn render_unit_set_bitmap(
    defs: &M3HudDialogDefs,
    art: Option<&InterfaceArt>,
    font_small: Option<&FontFamily>,
    locale: &TextLocale,
    strings: &M3HudStrings,
    active_set: Option<usize>,
    populated: [bool; 10],
    hovered: Option<usize>,
    pressed: Option<usize>,
) -> Bitmap32 {
    let w = defs.unit_set_rect.width().max(1);
    let h = defs.unit_set_rect.height().max(1);
    let mut bmp = Bitmap32::new(w, h, 0x0000_0000);
    let labels = [
        strings.set.as_str(),
        "1",
        "2",
        "3",
        "4",
        "5",
        "6",
        "7",
        "8",
        "9",
        "10",
    ];
    for (i, &r) in defs.unit_set_items.iter().enumerate() {
        let is_populated = i > 0 && populated.get(i - 1).copied().unwrap_or(false);
        let frame = hud_button_frame(
            true,
            active_set == Some(i),
            hovered == Some(i),
            pressed == Some(i),
        );
        let seq = if i % 2 == 0 {
            SEQ_NUMBER_BTN_1
        } else {
            SEQ_NUMBER_BTN_2
        };
        if let Some(art) = art {
            interface_bitmap::draw_bitmap_from_sequence(
                &mut bmp,
                art,
                seq,
                0,
                frame,
                r,
                placement::LEFT | placement::TOP,
                0,
                0,
            );
        }
        if let Some(fam) = font_small
            && let Some(&label) = labels.get(i)
        {
            let (text_color, flags) = if i == 0 {
                (
                    COLOR_BUTTON_TEXT,
                    text_flags::CENTER | text_flags::MIDDLE | text_flags::SHADOW,
                )
            } else if is_populated || active_set == Some(i) || hovered == Some(i) {
                (
                    COLOR_UNIT_SET_ASSIGNED,
                    text_flags::CENTER | text_flags::MIDDLE | text_flags::SHADOW,
                )
            } else {
                (
                    COLOR_UNIT_SET_UNASSIGNED,
                    text_flags::CENTER | text_flags::MIDDLE,
                )
            };
            let bytes = encode_mac_roman(label);
            font::draw_string(
                &mut bmp,
                r,
                TextClip::SameAsRect,
                fam,
                STYLE_PLAIN,
                &bytes,
                text_color,
                flags,
                0,
                locale,
            );
        }
    }
    bmp
}

fn render_map_buttons_bitmap(
    defs: &M3HudDialogDefs,
    art: Option<&InterfaceArt>,
    key: &MapButtonsKey,
) -> Bitmap32 {
    let w = defs.map_bar_rect.width().max(1);
    let h = defs.map_bar_rect.height().max(1);
    let mut bmp = Bitmap32::new(w, h, 0x0000_0000);
    let seqs = [
        SEQ_MAP_BUTTON,
        SEQ_MAP_PENCIL,
        SEQ_MAP_ERASER,
        SEQ_MAP_SCALE,
        SEQ_MAP_SCALE,
    ];
    if let Some(art) = art {
        for (i, &r) in defs.map_bar_items.iter().enumerate() {
            let seq = seqs.get(i).copied().unwrap_or(SEQ_MAP_BUTTON);
            let frame = match i {
                0 => hud_button_frame(true, false, key.map_hovered, key.map_pressed),
                1 => hud_button_frame(
                    key.map_visible,
                    key.pencil_active,
                    key.pencil_hovered,
                    key.pencil_pressed,
                ),
                2 => hud_button_frame(
                    key.map_visible,
                    false,
                    key.eraser_hovered,
                    key.eraser_pressed,
                ),
                4 => hud_button_frame(
                    true,
                    key.status_visible,
                    key.status_hovered,
                    key.status_pressed,
                ),
                _ => 0,
            };
            interface_bitmap::draw_bitmap_from_sequence(&mut bmp, art, seq, 0, frame, r, 0, 0, 0);
        }
    }
    bmp
}

fn render_bottom_bar_bitmap(
    defs: &M3HudDialogDefs,
    art: Option<&InterfaceArt>,
    active_button: Option<usize>,
    hovered: Option<usize>,
    pressed: Option<usize>,
) -> Bitmap32 {
    let w = defs.bottom_bar_rect.width().max(1);
    let h = defs.bottom_bar_rect.height().max(1);
    let mut bmp = Bitmap32::new(w, h, 0x0000_0000);
    if let Some(art) = art {
        for (i, &r) in defs.bottom_bar_items.iter().enumerate() {
            let seq = SEQ_BOTTOM_FIRST + i as i32;
            let frame = hud_button_frame(
                true,
                active_button == Some(i),
                hovered == Some(i),
                pressed == Some(i),
            );
            interface_bitmap::draw_bitmap_from_sequence(
                &mut bmp,
                art,
                seq,
                0,
                frame,
                r,
                placement::LEFT | placement::TOP,
                0,
                0,
            );
        }
    }
    bmp
}

fn blit_scroll_arrow(
    bmp: &mut Bitmap32,
    art: &InterfaceArt,
    active: bool,
    hovered: bool,
    pressed: bool,
    dst: Rect,
) {
    let highlight = active || hovered || pressed;
    let (seq, frame) = if highlight && art.bitmap(1, 0, 0).is_some() {
        (1, 0)
    } else if pressed && art.bitmap(0, 0, 1).is_some() {
        (0, 1)
    } else if highlight && art.bitmap(0, 0, 2).is_some() {
        (0, 2)
    } else {
        (0, 0)
    };
    blit_scaled_sequence_frame(bmp, art, seq, frame, dst);
}

fn wrap_dialogue_history_lines(
    history: &[String],
    fam: &FontFamily,
    locale: &TextLocale,
    text_width: i32,
) -> Vec<(Vec<u8>, bool)> {
    let limit = (text_width - 2 * fam.base.margin()).max(1);
    let mut wrapped = Vec::new();
    let last_entry = history.len().saturating_sub(1);
    for (idx, entry) in history.iter().enumerate() {
        let is_latest = idx == last_entry;
        let encoded = encode_mac_roman(entry);
        let mut rest = encoded.as_slice();
        while !rest.is_empty() {
            let line = font::wrap_string(fam, STYLE_PLAIN, rest, limit, font::TEXT_WRAP, locale);
            let count = line.count.clamp(1, rest.len());
            let printed = &rest[..count];
            let end = printed
                .iter()
                .rposition(|b| !b.is_ascii_whitespace())
                .map_or(0, |i| i + 1);
            if end > 0 {
                wrapped.push((printed[..end].to_vec(), is_latest));
            }
            rest = &rest[count..];
            while rest.first().is_some_and(u8::is_ascii_whitespace) {
                rest = &rest[1..];
            }
        }
    }
    wrapped
}

#[allow(clippy::too_many_arguments)]
fn render_dialogue_history_bitmap(
    width: i32,
    height: i32,
    scale: f32,
    viewport_width: i32,
    art: Option<&InterfaceArt>,
    scroll_up_art: Option<&InterfaceArt>,
    scroll_down_art: Option<&InterfaceArt>,
    font_large: Option<&FontFamily>,
    font_title: Option<&FontFamily>,
    font_small: Option<&FontFamily>,
    locale: &TextLocale,
    history: &[String],
    scroll_offset: usize,
    up_hovered: bool,
    up_pressed: bool,
    down_hovered: bool,
    down_pressed: bool,
) -> (Bitmap32, usize) {
    const HEADER_H: i32 = 29;
    const BODY_SRC_TOP: i32 = 29;
    const BODY_SRC_H: i32 = 60;
    const BOTTOM_H: i32 = 13;
    const RAIL_W: i32 = 4;

    let w = width.max(64);
    let h = height.max(60);
    let mut bmp = Bitmap32::new(w, h, 0xff10_0c08);

    let mut header_h = HEADER_H.min(h);
    let mut bottom_h = BOTTOM_H.min((h - header_h).max(0));

    if let Some(igam) = art
        && let Some((main_b, _)) = igam.bitmap(SEQ_MAIN_BAR, 0, 0)
        && main_b.width > 0
        && main_b.height > 0
    {
        let tile_w = main_b.width;
        let src_h = main_b.height;
        let mut src_main = Bitmap32::new(tile_w, src_h, 0xff00_0000);
        interface_bitmap::draw_bitmap_from_sequence(
            &mut src_main,
            igam,
            SEQ_MAIN_BAR,
            0,
            0,
            Rect::new(0, 0, src_h, tile_w),
            placement::LEFT | placement::TOP,
            0,
            0,
        );
        header_h = HEADER_H.min(src_h).min(h);
        bottom_h = BOTTOM_H.min(src_h).min((h - header_h).max(0));
        let body_src_top = BODY_SRC_TOP.min(src_h.saturating_sub(1));
        let body_src_h = BODY_SRC_H
            .min(src_h.saturating_sub(body_src_top + bottom_h))
            .max(1);
        let body_end = (h - bottom_h).max(header_h);

        for y in 0..h {
            let sy = if y < header_h {
                y
            } else if y < body_end {
                body_src_top + ((y - header_h) % body_src_h)
            } else {
                (src_h - bottom_h + (y - body_end)).clamp(0, src_h - 1)
            };
            let srow = (sy * tile_w) as usize;
            let drow = (y * w) as usize;
            for x in 0..w {
                let sx = (x % tile_w) as usize;
                bmp.pixels[drow + x as usize] = src_main.pixels[srow + sx];
            }
        }

        if let Some((rail_b, _)) = igam.bitmap(SEQ_RIGHT_BG, 0, 0)
            && rail_b.width >= RAIL_W
            && rail_b.height > 0
        {
            let rw = rail_b.width;
            let rh = rail_b.height;
            let mut src_rail = Bitmap32::new(rw, rh, 0x0000_0000);
            interface_bitmap::draw_bitmap_from_sequence(
                &mut src_rail,
                igam,
                SEQ_RIGHT_BG,
                0,
                0,
                Rect::new(0, 0, rh, rw),
                placement::LEFT | placement::TOP,
                0,
                0,
            );
            let rail_body_top = BODY_SRC_TOP.min(rh.saturating_sub(1));
            let rail_body_h = BODY_SRC_H
                .min(rh.saturating_sub(rail_body_top + bottom_h))
                .max(1);
            for y in 0..h {
                let sy = if y < header_h {
                    y.min(rh - 1)
                } else if y < body_end {
                    rail_body_top + ((y - header_h) % rail_body_h)
                } else {
                    (rh - bottom_h + (y - body_end)).clamp(0, rh - 1)
                };
                let srow = (sy * rw) as usize;
                let drow = (y * w) as usize;
                for dx in 0..RAIL_W.min(w / 2) {
                    let px = src_rail.pixels[srow + (RAIL_W - 1 - dx) as usize];
                    if px != 0 {
                        bmp.pixels[drow + dx as usize] = px;
                        bmp.pixels[drow + (w - 1 - dx) as usize] = px;
                    }
                }
            }
        }
    }

    let (up_rect, down_rect) =
        M3HudLayout::dialogue_history_scroll_buttons(Rect::new(0, 0, h, w), scale);

    let body_fam = select_status_body_font(viewport_width, font_small, font_title, font_large);
    let text_left = 12;
    let text_right = (up_rect.left - 8).max(text_left + 16);
    let body_top = header_h + 4;
    let body_bottom = (h - bottom_h - 3).max(body_top + 14);
    let body_h = (body_bottom - body_top).max(1);

    let (max_scroll, header_status) = if let Some(fam) = body_fam {
        let line_pitch = fam.font(STYLE_PLAIN).line_pitch().max(13);
        let visible_rows = (body_h / line_pitch).max(1) as usize;
        if history.is_empty() {
            let empty_bytes = encode_mac_roman("No dialogue yet.");
            font::draw_string(
                &mut bmp,
                Rect::new(
                    body_top,
                    text_left,
                    (body_top + line_pitch).min(body_bottom),
                    text_right,
                ),
                TextClip::SameAsRect,
                fam,
                STYLE_PLAIN,
                &empty_bytes,
                COLOR_SUBTITLE_TEXT,
                text_flags::SHADOW,
                0,
                locale,
            );
            (0usize, String::new())
        } else {
            let wrapped = wrap_dialogue_history_lines(history, fam, locale, text_right - text_left);
            let total_rows = wrapped.len();
            let max_s = total_rows.saturating_sub(visible_rows);
            let clamped_scroll = scroll_offset.min(max_s);
            let end = total_rows.saturating_sub(clamped_scroll);
            let start = end.saturating_sub(visible_rows);
            for (row_idx, (bytes, is_latest)) in wrapped[start..end].iter().enumerate() {
                let y = body_top + (row_idx as i32) * line_pitch;
                if y >= body_bottom {
                    break;
                }
                let color = if *is_latest {
                    COLOR_TITLE_TEXT
                } else {
                    COLOR_SUBTITLE_TEXT
                };
                font::draw_string(
                    &mut bmp,
                    Rect::new(y, text_left, (y + line_pitch).min(body_bottom), text_right),
                    TextClip::SameAsRect,
                    fam,
                    STYLE_PLAIN,
                    bytes,
                    color,
                    text_flags::SHADOW,
                    0,
                    locale,
                );
            }
            let status = if max_s > 0 {
                format!("{}-{}/{}", start + 1, end, total_rows)
            } else if history.len() == 1 {
                "1 line".to_owned()
            } else {
                format!("{} lines", history.len())
            };
            (max_s, status)
        }
    } else {
        (0usize, String::new())
    };

    if let Some(header_fam) = font_small.or(font_title) {
        let header_top = 4;
        let header_bottom = (header_h - 4).max(header_top + 12);
        let title_bytes = encode_mac_roman("Dialogue History");
        font::draw_string(
            &mut bmp,
            Rect::new(
                header_top,
                text_left,
                header_bottom,
                (w - 96).max(text_left + 1),
            ),
            TextClip::SameAsRect,
            header_fam,
            STYLE_PLAIN,
            &title_bytes,
            COLOR_TITLE_TEXT,
            text_flags::MIDDLE | text_flags::SHADOW,
            0,
            locale,
        );
        if !header_status.is_empty() {
            let status_bytes = encode_mac_roman(&header_status);
            font::draw_string(
                &mut bmp,
                Rect::new(header_top, (w - 130).max(text_left), header_bottom, w - 10),
                TextClip::SameAsRect,
                header_fam,
                STYLE_PLAIN,
                &status_bytes,
                COLOR_BUTTON_TEXT,
                text_flags::RIGHT | text_flags::MIDDLE | text_flags::SHADOW,
                0,
                locale,
            );
        }
    }

    if let Some(up_art) = scroll_up_art {
        blit_scroll_arrow(&mut bmp, up_art, false, up_hovered, up_pressed, up_rect);
    }
    if let Some(down_art) = scroll_down_art {
        blit_scroll_arrow(
            &mut bmp,
            down_art,
            false,
            down_hovered,
            down_pressed,
            down_rect,
        );
    }

    (bmp, max_scroll)
}

fn fill_bitmap_rect(bmp: &mut Bitmap32, rect: Rect, argb: u32) {
    let x0 = rect.left.clamp(0, bmp.width);
    let x1 = rect.right.clamp(0, bmp.width);
    let y0 = rect.top.clamp(0, bmp.height);
    let y1 = rect.bottom.clamp(0, bmp.height);
    for y in y0..y1 {
        let row = (y * bmp.width) as usize;
        for x in x0..x1 {
            bmp.pixels[row + x as usize] = argb;
        }
    }
}

fn blit_scaled_sequence_frame(
    bmp: &mut Bitmap32,
    art: &InterfaceArt,
    seq: i32,
    frame: i32,
    dst: Rect,
) {
    let Some((src, _)) = art.bitmap(seq, 0, frame) else {
        return;
    };
    let dw = dst.width();
    let dh = dst.height();
    if dw <= 0 || dh <= 0 || src.width <= 0 || src.height <= 0 {
        return;
    }
    let mut src_bmp = Bitmap32::new(src.width, src.height, 0x0000_0000);
    interface_bitmap::draw_bitmap_from_sequence(
        &mut src_bmp,
        art,
        seq,
        0,
        frame,
        Rect::new(0, 0, src.height, src.width),
        placement::LEFT | placement::TOP,
        0,
        0,
    );
    let sw = src.width as f32;
    let sh = src.height as f32;
    for dy in 0..dh {
        let out_y = dst.top + dy;
        if out_y < 0 || out_y >= bmp.height {
            continue;
        }
        let sy0 = ((dy as f32) * sh / (dh as f32)).floor() as i32;
        let sy1 = (((dy + 1) as f32) * sh / (dh as f32)).ceil() as i32;
        let sy0 = sy0.clamp(0, src.height - 1);
        let sy1 = sy1.clamp(sy0 + 1, src.height);
        for dx in 0..dw {
            let out_x = dst.left + dx;
            if out_x < 0 || out_x >= bmp.width {
                continue;
            }
            let sx0 = ((dx as f32) * sw / (dw as f32)).floor() as i32;
            let sx1 = (((dx + 1) as f32) * sw / (dw as f32)).ceil() as i32;
            let sx0 = sx0.clamp(0, src.width - 1);
            let sx1 = sx1.clamp(sx0 + 1, src.width);
            let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
            for sy in sy0..sy1 {
                let srow = (sy * src.width) as usize;
                for sx in sx0..sx1 {
                    let px = src_bmp.pixels[srow + sx as usize];
                    if px != 0 {
                        r += (px >> 16) & 0xff;
                        g += (px >> 8) & 0xff;
                        b += px & 0xff;
                        n += 1;
                    }
                }
            }
            if let Some(count) = std::num::NonZeroU32::new(n) {
                let half = count.get() / 2;
                let ar = (r + half) / count;
                let ag = (g + half) / count;
                let ab = (b + half) / count;
                bmp.pixels[(out_y * bmp.width + out_x) as usize] =
                    0xff00_0000 | (ar << 16) | (ag << 8) | ab;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_status_bar_bitmap(
    plle_art: Option<&InterfaceArt>,
    scroll_up_art: Option<&InterfaceArt>,
    scroll_down_art: Option<&InterfaceArt>,
    font_small: Option<&FontFamily>,
    locale: &TextLocale,
    mission_title: &str,
    team_name: &str,
    team_vitality_pct: u8,
) -> Bitmap32 {
    let w = STATUS_BAR_BASE_WIDTH;
    let h = STATUS_BAR_BASE_HEIGHT;
    let mut bmp = Bitmap32::new(w, h, 0x0000_0000);
    let full_rect = Rect::new(0, 0, h, w);

    if let Some(plle) = plle_art {
        interface_bitmap::draw_bitmap_from_sequence(
            &mut bmp,
            plle,
            0,
            0,
            0,
            full_rect,
            placement::LEFT | placement::TOP,
            0,
            0,
        );
        interface_bitmap::draw_bitmap_from_sequence(
            &mut bmp,
            plle,
            1,
            0,
            0,
            full_rect,
            placement::LEFT | placement::BOTTOM,
            0,
            0,
        );
    }

    let inner_left = 4;
    let inner_right = 290;
    // Team rows in the original engine's in-game player list always fill the full row width;
    // vitality is conveyed by the right-aligned percentage label.
    fill_bitmap_rect(
        &mut bmp,
        Rect::new(25, inner_left, 39, inner_right),
        STATUS_BAR_FILL_ARGB,
    );

    let scroll_left = w - SCROLLBAR_WIDTH;
    if let Some(up_art) = scroll_up_art {
        blit_scaled_sequence_frame(&mut bmp, up_art, 0, 0, Rect::new(29, scroll_left, 45, w));
    }
    if let Some(down_art) = scroll_down_art {
        blit_scaled_sequence_frame(&mut bmp, down_art, 0, 0, Rect::new(24, scroll_left, 40, w));
    }

    if let Some(fam) = font_small {
        if !mission_title.is_empty() {
            let bytes = encode_mac_roman(mission_title);
            font::draw_string(
                &mut bmp,
                Rect::new(0, 0, 21, w - 4),
                TextClip::SameAsRect,
                fam,
                STYLE_PLAIN,
                &bytes,
                COLOR_STATUS_BAR_TEXT,
                text_flags::MIDDLE | text_flags::SHADOW,
                0,
                locale,
            );
        }
        let team_bytes = encode_mac_roman(team_name);
        font::draw_string(
            &mut bmp,
            Rect::new(27, 9, 40, 240),
            TextClip::SameAsRect,
            fam,
            STYLE_PLAIN,
            &team_bytes,
            COLOR_STATUS_BAR_TEXT,
            text_flags::MIDDLE | text_flags::SHADOW,
            0,
            locale,
        );
        let pct_text = format!("{}%", team_vitality_pct.min(100));
        let pct_bytes = encode_mac_roman(&pct_text);
        font::draw_string(
            &mut bmp,
            Rect::new(27, 240, 40, inner_right),
            TextClip::SameAsRect,
            fam,
            STYLE_PLAIN,
            &pct_bytes,
            COLOR_STATUS_BAR_TEXT,
            text_flags::RIGHT | text_flags::MIDDLE | text_flags::SHADOW,
            0,
            locale,
        );
    }

    bmp
}

fn event_banner_bitmap_height(
    min_height: i32,
    font_body: Option<&FontFamily>,
    locale: &TextLocale,
    text: &str,
) -> i32 {
    let min_h = min_height.max(1);
    let Some(fam) = font_body else {
        return min_h;
    };
    let bytes = encode_mac_roman(text);
    let text_h = font::string_height(fam, STYLE_PLAIN, &bytes, i32::MAX / 4, locale);
    (text_h + SUBTITLE_PAD_Y * 2).max(min_h)
}

fn console_prompt_height(
    min_height: i32,
    font_body: Option<&FontFamily>,
    locale: &TextLocale,
    left: &str,
    right: &str,
) -> i32 {
    let min_h = min_height.max(1);
    let Some(fam) = font_body else {
        return min_h;
    };
    let left_h = if left.is_empty() {
        0
    } else {
        let bytes = encode_mac_roman(left);
        font::string_height(fam, STYLE_PLAIN, &bytes, i32::MAX / 4, locale)
    };
    let right_h = if right.is_empty() {
        0
    } else {
        let bytes = encode_mac_roman(right);
        font::string_height(fam, STYLE_PLAIN, &bytes, i32::MAX / 4, locale)
    };
    (left_h.max(right_h) + SUBTITLE_PAD_Y * 2).max(min_h)
}

fn render_event_banner_bitmap(
    width: i32,
    height: i32,
    font_body: Option<&FontFamily>,
    locale: &TextLocale,
    text: &str,
) -> Bitmap32 {
    let mut bmp = Bitmap32::new(width.max(1), height.max(1), 0xff00_0000);
    if let Some(fam) = font_body {
        let rect = Rect::new(2, 3, (height - 1).max(3), (width - 6).max(4));
        let bytes = encode_mac_roman(text);
        font::draw_string(
            &mut bmp,
            rect,
            TextClip::SameAsRect,
            fam,
            STYLE_PLAIN,
            &bytes,
            COLOR_EVENT_BANNER_TEXT,
            text_flags::MIDDLE,
            0,
            locale,
        );
    }
    bmp
}

const SUBTITLE_PAD_X: i32 = 3;
const SUBTITLE_PAD_Y: i32 = 3;
const SUBTITLE_MAX_HEIGHT: i32 = 220;
const SUBTITLE_BG_ARGB: u32 = 0xff00_0000;

fn fps_frame_rect(layout: &M3HudLayout, minimap_bottom: Option<i32>) -> Rect {
    let gap = scale_px(6, layout.scale).max(4);
    let top = minimap_bottom.unwrap_or(layout.map_bar.bottom) + gap;
    let right = layout.minimap.right.max(1);
    let bottom = layout.subtitle_bar.top.max(top + 1);
    Rect::new(top, 0, bottom, right)
}

fn subtitle_bitmap_height(
    width: i32,
    min_height: i32,
    font_body: Option<&FontFamily>,
    locale: &TextLocale,
    text: &str,
) -> i32 {
    let min_h = min_height.max(1);
    let Some(fam) = font_body else {
        return min_h;
    };
    let wrap_w = (width - SUBTITLE_PAD_X * 2).max(1);
    let bytes = encode_mac_roman(text);
    let text_h = font::string_height(fam, STYLE_PLAIN, &bytes, wrap_w, locale);
    (text_h + SUBTITLE_PAD_Y * 2).clamp(min_h, SUBTITLE_MAX_HEIGHT.max(min_h))
}

fn render_subtitle_bitmap(
    width: i32,
    height: i32,
    font_body: Option<&FontFamily>,
    locale: &TextLocale,
    text: &str,
) -> Bitmap32 {
    let w = width.max(1);
    let h = height.max(1);
    let mut bmp = Bitmap32::new(w, h, SUBTITLE_BG_ARGB);
    if let Some(fam) = font_body {
        let wrap_w = (w - SUBTITLE_PAD_X * 2).max(1);
        let bytes = encode_mac_roman(text);
        let text_h = font::string_height(fam, STYLE_PLAIN, &bytes, wrap_w, locale);
        let top = ((h - text_h) / 2).max(SUBTITLE_PAD_Y);
        let rect = Rect::new(
            top,
            SUBTITLE_PAD_X,
            (h - SUBTITLE_PAD_Y).max(top + 1),
            w - SUBTITLE_PAD_X,
        );
        font::draw_string(
            &mut bmp,
            rect,
            TextClip::SameAsRect,
            fam,
            STYLE_PLAIN,
            &bytes,
            COLOR_SUBTITLE_TEXT,
            text_flags::WRAP | text_flags::SHADOW,
            0,
            locale,
        );
    }
    bmp
}

fn popup_band_rect(
    layout: &M3HudLayout,
    font_body: Option<&FontFamily>,
    locale: &TextLocale,
    title: &str,
    value: Option<&str>,
) -> Rect {
    let vw = layout.viewport.0.max(1) as i32;
    let vh = layout.viewport.1.max(1) as i32;
    let title_bytes = encode_mac_roman(title);
    let value_bytes = value.filter(|v| !v.is_empty()).map(encode_mac_roman);
    let (width, height) = if let Some(fam) = font_body {
        let title_w = font::string_width(fam, STYLE_PLAIN, &title_bytes, locale);
        let w = if let Some(ref vb) = value_bytes {
            let val_w = font::string_width(fam, STYLE_PLAIN, vb, locale);
            let avg = if title_bytes.is_empty() {
                0
            } else {
                title_w / title_bytes.len() as i32
            };
            title_w + avg + POPUP_EXTRA_WIDTH + val_w
        } else {
            title_w + POPUP_SINGLE_PAD
        };
        let line_h = font::string_height(fam, STYLE_PLAIN, &title_bytes, vw.max(1), locale);
        let h = (line_h + 6).max(scale_px(POPUP_BASE_HEIGHT, layout.scale).max(16));
        (w.clamp(64, (vw - 16).max(64)), h)
    } else {
        let chars = title.len() + value.map_or(0, |v| v.len() + 4);
        let w = ((chars as i32) * 8 + POPUP_SINGLE_PAD).clamp(64, (vw - 16).max(64));
        (w, scale_px(POPUP_BASE_HEIGHT, layout.scale).max(16))
    };
    let x = ((vw - width) / 2).max(0);
    let min_top = layout.unit_set_bar.bottom + scale_px(8, layout.scale).max(4);
    let max_top =
        (layout.subtitle_bar.top - height - scale_px(8, layout.scale).max(4)).max(min_top);
    let y = ((vh - height) / 3).clamp(min_top, max_top);
    Rect::new(y, x, y + height, x + width)
}

fn draw_popup_bitmap(
    width: i32,
    height: i32,
    font_body: Option<&FontFamily>,
    locale: &TextLocale,
    title: &str,
    value: Option<&str>,
    background: u32,
) -> Bitmap32 {
    let w = width.max(1);
    let h = height.max(1);
    let mut bmp = Bitmap32::new(w, h, background);
    let Some(fam) = font_body else {
        return bmp;
    };
    let title_bytes = encode_mac_roman(title);
    let pad = POPUP_PAD_X.min(w / 4);
    let inner_right = (w - pad).max(pad + 1);
    if let Some(val) = value.filter(|v| !v.is_empty()) {
        let val_bytes = encode_mac_roman(val);
        let (pen, _) = font::draw_string(
            &mut bmp,
            Rect::new(0, pad, h, inner_right),
            TextClip::SameAsRect,
            fam,
            STYLE_PLAIN,
            &title_bytes,
            COLOR_POPUP_TEXT,
            text_flags::MIDDLE,
            0,
            locale,
        );
        let val_left = (pen + POPUP_GAP).min(inner_right.saturating_sub(1));
        font::draw_string(
            &mut bmp,
            Rect::new(0, val_left, h, inner_right),
            TextClip::SameAsRect,
            fam,
            STYLE_PLAIN,
            &val_bytes,
            COLOR_POPUP_TEXT,
            text_flags::MIDDLE | text_flags::RIGHT,
            0,
            locale,
        );
    } else {
        font::draw_string(
            &mut bmp,
            Rect::new(0, pad, h, inner_right),
            TextClip::SameAsRect,
            fam,
            STYLE_PLAIN,
            &title_bytes,
            COLOR_POPUP_TEXT,
            text_flags::MIDDLE | text_flags::CENTER,
            0,
            locale,
        );
    }
    bmp
}

fn render_popup_rgba(
    width: i32,
    height: i32,
    font_body: Option<&FontFamily>,
    locale: &TextLocale,
    title: &str,
    value: Option<&str>,
) -> (u32, u32, Vec<u8>) {
    let black = draw_popup_bitmap(width, height, font_body, locale, title, value, 0xff00_0000);
    let white = draw_popup_bitmap(width, height, font_body, locale, title, value, 0xffff_ffff);
    (
        black.width as u32,
        black.height as u32,
        crate::command_bar::coverage_rgba(&black, &white),
    )
}

// The original engine draws a fixed-footprint ground trapezoid in cell space
// (ahead, side) relative to the observer eye and yaw, independent of pitch or aspect.
const OVERHEAD_FRUSTUM_OFFSETS: [(f32, f32); 4] =
    [(30.0, -15.0), (30.0, 15.0), (-5.0, 7.0), (-5.0, -7.0)];

pub fn project_camera_frustum_cells(
    camera: &Camera,
    _aspect: f32,
    cell_width: u16,
    cell_height: u16,
) -> Option<[(f32, f32); 4]> {
    if cell_width == 0 || cell_height == 0 {
        return None;
    }
    let cw = f32::from(cell_width);
    let ch = f32::from(cell_height);
    let eye = camera.eye_position();
    let origin_x = cw * 0.5 - eye[0];
    let origin_y = eye[2] + ch * 0.5;
    let (sin_yaw, cos_yaw) = camera.yaw.sin_cos();
    let fwd_x = sin_yaw;
    let fwd_y = -cos_yaw;
    let side_x = cos_yaw;
    let side_y = sin_yaw;
    let out = OVERHEAD_FRUSTUM_OFFSETS.map(|(ahead, side)| {
        let cell_x = (origin_x + fwd_x * ahead + side_x * side).clamp(0.0, cw);
        let cell_y = (origin_y + fwd_y * ahead + side_y * side).clamp(0.0, ch);
        (cell_x, cell_y)
    });
    Some(out)
}

#[allow(clippy::too_many_arguments)]
fn rasterize_minimap_rect(
    rgba: &mut [u8],
    width: i32,
    height: i32,
    x0: i32,
    y0: i32,
    sz: i32,
    color: [u8; 3],
    alpha: u8,
) {
    let x_start = x0.max(0);
    let y_start = y0.max(0);
    let x_end = (x0 + sz).min(width);
    let y_end = (y0 + sz).min(height);
    if alpha == 0 || x_start >= x_end || y_start >= y_end {
        return;
    }
    let w = width as usize;
    let sa = u32::from(alpha);
    let inv_sa = 255 - sa;
    for y in y_start..y_end {
        let row = (y as usize) * w;
        for x in x_start..x_end {
            let idx = (row + (x as usize)) * 4;
            let px = &mut rgba[idx..idx + 4];
            let da = u32::from(px[3]);
            if da == 0 {
                px[0] = color[0];
                px[1] = color[1];
                px[2] = color[2];
                px[3] = alpha;
            } else {
                let da_scaled = (da * inv_sa + 127) / 255;
                let out_a = (sa + da_scaled).max(1);
                px[0] = ((u32::from(color[0]) * sa + u32::from(px[0]) * da_scaled + out_a / 2)
                    / out_a) as u8;
                px[1] = ((u32::from(color[1]) * sa + u32::from(px[1]) * da_scaled + out_a / 2)
                    / out_a) as u8;
                px[2] = ((u32::from(color[2]) * sa + u32::from(px[2]) * da_scaled + out_a / 2)
                    / out_a) as u8;
                px[3] = out_a.min(255) as u8;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn rasterize_minimap_line(
    rgba: &mut [u8],
    width: i32,
    height: i32,
    origin: (i32, i32),
    p0: (i32, i32),
    p1: (i32, i32),
    color: [u8; 3],
    alpha: u8,
    clip: Rect,
    thickness: i32,
) -> bool {
    let dx = p1.0 - p0.0;
    let dy = p1.1 - p0.1;
    let steps = dx.abs().max(dy.abs()).clamp(1, 256);
    let sz = thickness.max(1);
    let half = sz / 2;
    let mut drew = false;
    for s in 0..=steps {
        let t = s as f32 / steps as f32;
        let x = p0.0 + (dx as f32 * t).round() as i32;
        let y = p0.1 + (dy as f32 * t).round() as i32;
        if clip.contains(x, y) {
            rasterize_minimap_rect(
                rgba,
                width,
                height,
                x - origin.0 - half,
                y - origin.1 - half,
                sz,
                color,
                alpha,
            );
            drew = true;
        }
    }
    drew
}

#[allow(clippy::too_many_arguments)]
fn push_line_draws_sized<'a>(
    draws: &mut Vec<OverlayDraw<'a>>,
    white: &'a OverlayImage,
    p0: (i32, i32),
    p1: (i32, i32),
    color: [u8; 3],
    alpha: u8,
    clip: Rect,
    thickness: i32,
) {
    let dx = p1.0 - p0.0;
    let dy = p1.1 - p0.1;
    let steps = dx.abs().max(dy.abs()).clamp(1, 256);
    let sz = thickness.max(1);
    let half = sz / 2;
    let horizontal_major = dx.abs() >= dy.abs();
    let mut run: Option<[i32; 4]> = None;
    for s in 0..=steps {
        let t = s as f32 / steps as f32;
        let x = p0.0 + (dx as f32 * t).round() as i32;
        let y = p0.1 + (dy as f32 * t).round() as i32;
        if !clip.contains(x, y) {
            if let Some(rect) = run.take() {
                draws.push(OverlayDraw::fill(
                    OverlayLayer::PostRasterization(2),
                    white,
                    rect,
                    color,
                    alpha,
                ));
            }
            continue;
        }
        let rx = x - half;
        let ry = y - half;
        match &mut run {
            Some(rect)
                if horizontal_major
                    && rect[1] == ry
                    && (rx == rect[0] + rect[2] || rx + sz == rect[0]) =>
            {
                let min_x = rect[0].min(rx);
                let max_x = (rect[0] + rect[2]).max(rx + sz);
                rect[0] = min_x;
                rect[2] = max_x - min_x;
            }
            Some(rect)
                if !horizontal_major
                    && rect[0] == rx
                    && (ry == rect[1] + rect[3] || ry + sz == rect[1]) =>
            {
                let min_y = rect[1].min(ry);
                let max_y = (rect[1] + rect[3]).max(ry + sz);
                rect[1] = min_y;
                rect[3] = max_y - min_y;
            }
            Some(rect) => {
                draws.push(OverlayDraw::fill(
                    OverlayLayer::PostRasterization(2),
                    white,
                    *rect,
                    color,
                    alpha,
                ));
                *rect = [rx, ry, sz, sz];
            }
            None => {
                run = Some([rx, ry, sz, sz]);
            }
        }
    }
    if let Some(rect) = run {
        draws.push(OverlayDraw::fill(
            OverlayLayer::PostRasterization(2),
            white,
            rect,
            color,
            alpha,
        ));
    }
}

fn push_line_draws<'a>(
    draws: &mut Vec<OverlayDraw<'a>>,
    white: &'a OverlayImage,
    p0: (i32, i32),
    p1: (i32, i32),
    color: [u8; 3],
    alpha: u8,
    clip: Rect,
) {
    push_line_draws_sized(draws, white, p0, p1, color, alpha, clip, 1);
}

fn minimap_unit_dot_color(team: i16, controllable: bool) -> [u8; 3] {
    match team {
        0 if controllable => [0, 255, 0],
        0 => [0, 0, 255],
        _ => [255, 0, 0],
    }
}

#[derive(PartialEq, Eq)]
struct TopBarKey {
    width: i32,
    title_lines: Vec<String>,
    selected_summary: Option<M3SelectedUnitSummary>,
    pause_hovered: bool,
    pause_pressed: bool,
    hints_hovered: bool,
    hints_pressed: bool,
    history_hovered: bool,
    history_pressed: bool,
    paused: bool,
    hints_open: bool,
    dialogue_history_open: bool,
    inventory_open: bool,
    carried_artifact_text: Option<String>,
}

impl TopBarKey {
    #[allow(clippy::too_many_arguments)]
    fn matches(
        &self,
        width: i32,
        title_lines: &[String],
        selected_summary: Option<&M3SelectedUnitSummary>,
        pause_hovered: bool,
        pause_pressed: bool,
        hints_hovered: bool,
        hints_pressed: bool,
        history_hovered: bool,
        history_pressed: bool,
        paused: bool,
        hints_open: bool,
        dialogue_history_open: bool,
        inventory_open: bool,
        carried_artifact_text: Option<&str>,
    ) -> bool {
        self.width == width
            && self.pause_hovered == pause_hovered
            && self.pause_pressed == pause_pressed
            && self.hints_hovered == hints_hovered
            && self.hints_pressed == hints_pressed
            && self.history_hovered == history_hovered
            && self.history_pressed == history_pressed
            && self.paused == paused
            && self.hints_open == hints_open
            && self.dialogue_history_open == dialogue_history_open
            && self.inventory_open == inventory_open
            && self.carried_artifact_text.as_deref() == carried_artifact_text
            && self.title_lines.as_slice() == title_lines
            && self.selected_summary.as_ref() == selected_summary
    }
}

#[derive(PartialEq, Eq)]
struct DialogueHistoryKey {
    width: i32,
    height: i32,
    viewport_width: i32,
    history: Vec<String>,
    scroll_offset: usize,
    up_hovered: bool,
    up_pressed: bool,
    down_hovered: bool,
    down_pressed: bool,
}

impl DialogueHistoryKey {
    #[allow(clippy::too_many_arguments)]
    fn matches(
        &self,
        width: i32,
        height: i32,
        viewport_width: i32,
        history: &[String],
        scroll_offset: usize,
        up_hovered: bool,
        up_pressed: bool,
        down_hovered: bool,
        down_pressed: bool,
    ) -> bool {
        self.width == width
            && self.height == height
            && self.viewport_width == viewport_width
            && self.scroll_offset == scroll_offset
            && self.up_hovered == up_hovered
            && self.up_pressed == up_pressed
            && self.down_hovered == down_hovered
            && self.down_pressed == down_pressed
            && self.history.as_slice() == history
    }
}

#[derive(PartialEq, Eq)]
struct UnitSetKey {
    active: Option<usize>,
    populated: [bool; 10],
    hovered: Option<usize>,
    pressed: Option<usize>,
}

#[derive(PartialEq, Eq)]
struct MapButtonsKey {
    map_visible: bool,
    map_hovered: bool,
    map_pressed: bool,
    pencil_active: bool,
    pencil_hovered: bool,
    pencil_pressed: bool,
    eraser_hovered: bool,
    eraser_pressed: bool,
    status_visible: bool,
    status_hovered: bool,
    status_pressed: bool,
}

#[derive(PartialEq, Eq)]
struct BottomBarKey {
    active: Option<usize>,
    hovered: Option<usize>,
    pressed: Option<usize>,
}

#[derive(PartialEq, Eq)]
struct StatusBarKey {
    mission_title: String,
    team_name: String,
    team_vitality_pct: u8,
}

impl StatusBarKey {
    fn matches(&self, mission_title: &str, team_name: &str, team_vitality_pct: u8) -> bool {
        self.team_vitality_pct == team_vitality_pct
            && self.mission_title == mission_title
            && self.team_name == team_name
    }
}

#[derive(PartialEq, Eq)]
struct SubtitleKey {
    width: i32,
    height: i32,
    text: String,
}

impl SubtitleKey {
    fn matches(&self, width: i32, height: i32, text: &str) -> bool {
        self.width == width && self.height == height && self.text == text
    }
}

#[derive(PartialEq, Eq)]
struct PopupKey {
    viewport: (u32, u32),
    title: String,
    value: Option<String>,
}

impl PopupKey {
    fn matches(&self, viewport: (u32, u32), title: &str, value: Option<&str>) -> bool {
        self.viewport == viewport && self.title == title && self.value.as_deref() == value
    }
}

const STIN_ID: FourCC = FourCC(*b"stin");
const STIN_CURSOR_SEQUENCE: i32 = 3;

fn load_m3_cursor_images(
    overlay: &OverlayRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    archive: &TagArchive,
) -> [Option<(OverlayImage, (i32, i32))>; M3CursorKind::COUNT] {
    let mut slots: [Option<(OverlayImage, (i32, i32))>; M3CursorKind::COUNT] =
        std::array::from_fn(|_| None);
    let upload = |bmp: CursorBitmap| {
        let img = overlay.create_image(device, queue, bmp.size.0, bmp.size.1, &bmp.rgba);
        (img, bmp.hot)
    };
    if let Some(default_bmp) = CursorBitmap::m3_default_from_archive(archive) {
        slots[M3CursorKind::Default.slot()] = Some(upload(default_bmp));
    }
    if let Some(entry) = archive.find_tag_by_id(FourCC(*b".256"), STIN_ID)
        && let Ok(data) = archive.get_tag_data(entry)
        && let Some(art) = InterfaceArt::from_bytes(data)
    {
        for (kind, view) in [
            (M3CursorKind::Hand, 2),
            (M3CursorKind::Attack, 3),
            (M3CursorKind::Scroll, 4),
            (M3CursorKind::Unit, 5),
            (M3CursorKind::Invalid, 6),
        ] {
            if let Some(bmp) = CursorBitmap::of_art_frame(&art, STIN_CURSOR_SEQUENCE, view, 0) {
                slots[kind.slot()] = Some(upload(bmp));
            }
        }
    }
    slots
}

pub struct M3HudGpu {
    overlay: OverlayRenderer,
    scaler: InterfaceScaler,
    defs: M3HudDialogDefs,
    art: Option<InterfaceArt>,
    plle_art: Option<InterfaceArt>,
    scroll_up_art: Option<InterfaceArt>,
    scroll_down_art: Option<InterfaceArt>,
    portraits: HashMap<FourCC, InterfaceArt>,
    ammo_icons: HashMap<FourCC, InterfaceArt>,
    font_large: Option<FontFamily>,
    font_title: Option<FontFamily>,
    font_small: Option<FontFamily>,
    locale: TextLocale,
    strings: M3HudStrings,
    cell_width: u16,
    cell_height: u16,
    overhead_explored_only: bool,
    overhead_scrolling: bool,
    overhead_art_dims: (u32, u32),
    overhead_window: (i32, i32),
    overhead_source_rgba: Option<Vec<u8>>,
    overhead_overlay_rgba: Vec<u8>,
    overhead_scroll: (i16, i16),
    overhead_offset: (i16, i16),
    overhead_overlay_dirty: bool,
    mons_stencils: HashMap<FourCC, i16>,
    visibility: crate::minimap::Visibility,
    visibility_initialized: bool,
    last_vis_sig: Vec<(i32, i32, i16, bool)>,
    white: OverlayImage,
    minimap_img: Option<OverlayImage>,
    minimap_overlay_img: Option<OverlayImage>,
    minimap_overlay_rgba: Vec<u8>,
    top_bar_img: Option<OverlayImage>,
    top_bar_key: Option<TopBarKey>,
    unit_set_img: Option<OverlayImage>,
    unit_set_key: Option<UnitSetKey>,
    map_buttons_img: Option<OverlayImage>,
    map_buttons_key: Option<MapButtonsKey>,
    bottom_bar_img: Option<OverlayImage>,
    bottom_bar_key: Option<BottomBarKey>,
    status_bar_img: Option<OverlayImage>,
    status_bar_key: Option<StatusBarKey>,
    dialogue_history_img: Option<OverlayImage>,
    dialogue_history_key: Option<DialogueHistoryKey>,
    dialogue_history_max_scroll: usize,
    subtitle_img: Option<OverlayImage>,
    subtitle_key: Option<SubtitleKey>,
    event_banner_img: Option<OverlayImage>,
    event_banner_key: Option<SubtitleKey>,
    popup_img: Option<(Rect, OverlayImage)>,
    popup_key: Option<PopupKey>,
    console_prompt_img: Option<(Rect, OverlayImage)>,
    console_prompt_key: Option<PopupKey>,
    fps: crate::hud::FpsOverlay,
    cursors: [Option<(OverlayImage, (i32, i32))>; M3CursorKind::COUNT],
    hovered: Option<HudButton>,
    pressed: Option<HudButton>,
    dragging_minimap: bool,
    drawing_minimap: bool,
    last_minimap_view: Option<MinimapView>,
}

impl M3HudGpu {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        archive: &TagArchive,
        mesh: &M3MeshTag,
        fallback_landscape: Option<(u32, u32, &[u8])>,
        format: wgpu::TextureFormat,
    ) -> Self {
        let overlay = OverlayRenderer::new(device, format);
        let scaler = InterfaceScaler::new(device, format);
        let defs = M3HudDialogDefs::from_archive(archive);
        let load_art = |id: FourCC| {
            archive
                .find_tag_by_id(FourCC(*b".256"), id)
                .and_then(|e| archive.get_tag_data(e).ok())
                .and_then(InterfaceArt::from_bytes)
        };
        let art = load_art(IGAM_ID);
        let plle_art = load_art(PLLE_ID);
        let scroll_up_art = load_art(SCROLL_UP_ID);
        let scroll_down_art = load_art(SCROLL_DOWN_ID);
        let portraits = load_portrait_arts(archive);
        let ammo_icons = load_ammo_icon_arts(archive);
        let font_large = load_font_family(
            archive,
            &[
                FourCC(*b"m3s3"),
                FourCC(*b"m3sd"),
                FourCC(*b"m3s2"),
                FourCC(*b"co1b"),
            ],
        );
        let font_title = load_font_family(
            archive,
            &[
                FourCC(*b"m3s2"),
                FourCC(*b"m3sc"),
                FourCC(*b"ti1p"),
                FourCC(*b"co1b"),
            ],
        );
        let font_small = load_font_family(
            archive,
            &[
                FourCC(*b"m3s1"),
                FourCC(*b"m3sb"),
                FourCC(*b"co#1"),
                FourCC(*b"ti1p"),
            ],
        );
        let locale = load_locale(archive);
        let strings = M3HudStrings::from_archive(archive);

        let white = overlay.create_image(device, queue, 1, 1, &[255, 255, 255, 255]);
        let mesh_flags = archive
            .find_tag_by_id(FourCC(*b"mesh"), mesh.mesh.mesh_id)
            .and_then(|e| archive.get_tag_data(e).ok())
            .and_then(|raw| {
                raw.get(0x4c..0x50)
                    .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
            })
            .unwrap_or(0);
        let overhead_explored_only = (mesh_flags & MESH_FLAG_EXPLORED_MAP) != 0;
        let overhead_scrolling =
            overhead_explored_only && (mesh_flags & MESH_FLAG_UNCLAMPED_WINDOW) == 0;
        let overhead_rgba = load_overhead_map_rgba(archive, mesh, fallback_landscape);
        let overhead_art_dims = overhead_rgba
            .as_ref()
            .map_or((154, 154), |(w, h, _)| ((*w).max(1), (*h).max(1)));
        let overhead_window = if overhead_scrolling {
            (
                (overhead_art_dims.0 as i32).clamp(1, OVERHEAD_SCROLL_WINDOW_PX),
                (overhead_art_dims.1 as i32).clamp(1, OVERHEAD_SCROLL_WINDOW_PX),
            )
        } else {
            (overhead_art_dims.0 as i32, overhead_art_dims.1 as i32)
        };
        let (overhead_source_rgba, minimap_img) = match overhead_rgba {
            Some((_, _, rgba)) if overhead_explored_only => (Some(rgba), None),
            Some((w, h, rgba)) => {
                let img = overlay.create_image_filtered(device, queue, w, h, &rgba, true);
                (Some(rgba), Some(img))
            }
            None => (None, None),
        };
        let cell_width = mesh.mesh.cell_width.max(1);
        let cell_height = mesh.mesh.cell_height.max(1);
        let mons_stencils = load_m3_visibility_stencils(archive);
        let visibility = crate::minimap::Visibility::with_stencils(
            i32::from(cell_width),
            i32::from(cell_height),
            &crate::minimap::M3_VISIBILITY_STENCILS,
        );
        let cursors = load_m3_cursor_images(&overlay, device, queue, archive);

        Self {
            overlay,
            scaler,
            defs,
            art,
            plle_art,
            scroll_up_art,
            scroll_down_art,
            portraits,
            ammo_icons,
            font_large,
            font_title,
            font_small,
            locale,
            strings,
            cell_width,
            cell_height,
            overhead_explored_only,
            overhead_scrolling,
            overhead_art_dims,
            overhead_window,
            overhead_source_rgba,
            overhead_overlay_rgba: Vec::new(),
            overhead_scroll: (0, 0),
            overhead_offset: (0, 0),
            overhead_overlay_dirty: overhead_explored_only,
            mons_stencils,
            visibility,
            visibility_initialized: false,
            last_vis_sig: Vec::new(),
            white,
            minimap_img,
            minimap_overlay_img: None,
            minimap_overlay_rgba: Vec::new(),
            top_bar_img: None,
            top_bar_key: None,
            unit_set_img: None,
            unit_set_key: None,
            map_buttons_img: None,
            map_buttons_key: None,
            bottom_bar_img: None,
            bottom_bar_key: None,
            status_bar_img: None,
            status_bar_key: None,
            dialogue_history_img: None,
            dialogue_history_key: None,
            dialogue_history_max_scroll: 0,
            subtitle_img: None,
            subtitle_key: None,
            event_banner_img: None,
            event_banner_key: None,
            popup_img: None,
            popup_key: None,
            console_prompt_img: None,
            console_prompt_key: None,
            fps: crate::hud::FpsOverlay::default(),
            cursors,
            hovered: None,
            pressed: None,
            dragging_minimap: false,
            drawing_minimap: false,
            last_minimap_view: None,
        }
    }

    pub fn layout(&self, ui: UiScale) -> M3HudLayout {
        let aspect = f32::from(self.cell_width) / f32::from(self.cell_height.max(1));
        M3HudLayout::compute_for_ui(ui, &self.defs, aspect)
    }

    pub fn dialogue_history_max_scroll(&self) -> usize {
        self.dialogue_history_max_scroll
    }

    pub fn is_over_dialogue_history(
        &self,
        x: f32,
        y: f32,
        ui: UiScale,
        state: &M3HudState,
    ) -> bool {
        if !state.dialogue_history_open {
            return false;
        }
        let layout = self.layout(ui);
        let (lx, ly) = ui.to_logical(x, y);
        layout
            .dialogue_history_panel_rect(state.status_bar_visible, state.overhead_map_visible)
            .contains(lx, ly)
    }

    fn button_for_action(action: M3HudAction) -> Option<HudButton> {
        match action {
            M3HudAction::TogglePause => Some(HudButton::Pause),
            M3HudAction::ToggleHints => Some(HudButton::Hints),
            M3HudAction::ToggleDialogueHistory => Some(HudButton::HistoryToggle),
            M3HudAction::ScrollDialogueHistory(delta) if delta > 0 => {
                Some(HudButton::HistoryScrollUp)
            }
            M3HudAction::ScrollDialogueHistory(delta) if delta < 0 => {
                Some(HudButton::HistoryScrollDown)
            }
            M3HudAction::ToggleOverheadMap => Some(HudButton::MapToggle),
            M3HudAction::ToggleMinimapPen => Some(HudButton::MapPencil),
            M3HudAction::ClearMinimapDrawings => Some(HudButton::MapEraser),
            M3HudAction::ToggleStatusBar => Some(HudButton::StatusToggle),
            M3HudAction::UnitSetButton(idx) => Some(HudButton::UnitSet(idx)),
            M3HudAction::BottomCommand(idx) => Some(HudButton::Bottom(idx)),
            _ => None,
        }
    }

    fn minimap_point_explored(&self, lx: f32, ly: f32, view: MinimapView) -> bool {
        if !self.overhead_explored_only {
            return true;
        }
        let (win_w, win_h) = self.overhead_window;
        if win_w <= 0 || win_h <= 0 || self.overhead_overlay_rgba.is_empty() {
            return false;
        }
        let rw = view.rect.width().max(1) as f32;
        let rh = view.rect.height().max(1) as f32;
        let ox = (((lx - view.rect.left as f32) * win_w as f32) / rw).floor() as i32;
        let oy = (((ly - view.rect.top as f32) * win_h as f32) / rh).floor() as i32;
        if ox < 0 || oy < 0 || ox >= win_w || oy >= win_h {
            return false;
        }
        let idx = ((oy * win_w + ox) as usize) * 4 + 3;
        self.overhead_overlay_rgba.get(idx).copied().unwrap_or(0) > 0
    }

    fn sync_visibility(&mut self, units: &[M3HudUnit]) {
        let mut sig = Vec::new();
        for u in units {
            if u.team != 0 || u.is_ambient {
                continue;
            }
            let stencil = if u.submerged {
                2
            } else {
                self.mons_stencils.get(&u.mons_tag).copied().unwrap_or(0)
            };
            if !(0..crate::minimap::M3_VISIBILITY_STENCILS.len() as i16).contains(&stencil) {
                continue;
            }
            let cx = u.cell_pos.0.floor() as i32;
            let cy = u.cell_pos.1.floor() as i32;
            sig.push((cx, cy, stencil, u.controllable));
        }
        if self.visibility_initialized && sig == self.last_vis_sig {
            return;
        }
        self.last_vis_sig = sig;
        self.visibility.reset_accumulating();
        let mut sum_owned = (0i32, 0i32);
        let mut count_owned = 0i32;
        let mut sum_other = (0i32, 0i32);
        let mut count_other = 0i32;
        for &(cx, cy, stencil, controllable) in &self.last_vis_sig {
            self.visibility.rasterize_cell(stencil as usize, cx, cy);
            if controllable {
                sum_owned.0 += cx;
                sum_owned.1 += cy;
                count_owned += 1;
            } else {
                sum_other.0 += cx;
                sum_other.1 += cy;
                count_other += 1;
            }
        }
        let center_override = if count_owned > 0 {
            Some((
                (sum_owned.0 / count_owned) as i16,
                (sum_owned.1 / count_owned) as i16,
            ))
        } else if count_other > 0 {
            Some((
                (sum_other.0 / count_other) as i16,
                (sum_other.1 / count_other) as i16,
            ))
        } else {
            None
        };
        self.visibility.commit_frame(center_override);
        self.visibility_initialized = true;
        if self.overhead_explored_only {
            self.overhead_overlay_dirty = true;
        }
    }

    fn rebuild_explored_overlay(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let Some(src) = self.overhead_source_rgba.as_deref() else {
            return;
        };
        let mw = i32::from(self.cell_width).max(1);
        let mh = i32::from(self.cell_height).max(1);
        let map_w = self.overhead_art_dims.0.max(1) as i32;
        let map_h = self.overhead_art_dims.1.max(1) as i32;
        let (win_w, win_h) = (
            self.overhead_window.0.clamp(1, map_w),
            self.overhead_window.1.clamp(1, map_h),
        );
        let step_x = (mw << 16) / map_w;
        let step_y = (mh << 16) / map_h;
        let (cx, cy) = (
            i32::from(self.visibility.center.0),
            i32::from(self.visibility.center.1),
        );
        let map_cx = (mw - cx) * map_w / mw;
        let map_cy = cy * map_h / mh;
        let sx = (map_cx - win_w / 2).clamp(0, (map_w - win_w).max(0));
        let sy = (map_cy - win_h / 2).clamp(0, (map_h - win_h).max(0));
        let copy_w = win_w.min(map_w - sx).max(0);
        let copy_h = win_h.min(map_h - sy).max(0);
        self.overhead_scroll = (sx as i16, sy as i16);

        let byte_len = (win_w as usize) * (win_h as usize) * 4;
        self.overhead_overlay_rgba.resize(byte_len, 0);
        self.overhead_overlay_rgba.fill(0);

        let (mut x0, mut x1, mut y0, mut y1) = (i16::MAX, i16::MIN, i16::MAX, i16::MIN);
        let mut acc_y = step_y * sy;
        for row in 0..copy_h {
            let cell_y = acc_y >> 16;
            let mut acc_x = (mw << 16) - 1 - sx * step_x;
            for x in 0..copy_w {
                let cell_x = acc_x >> 16;
                if self.visibility.is_explored(cell_x, cell_y) {
                    let src_i = (((row + sy) * map_w + sx + x) as usize) * 4;
                    let dst_i = ((row * win_w + x) as usize) * 4;
                    if let (Some(s), Some(d)) = (
                        src.get(src_i..src_i + 4),
                        self.overhead_overlay_rgba.get_mut(dst_i..dst_i + 4),
                    ) {
                        d.copy_from_slice(s);
                    }
                    let (xi, ri) = (x as i16, row as i16);
                    x0 = x0.min(xi);
                    x1 = x1.max(xi);
                    y0 = y0.min(ri);
                    y1 = y1.max(ri);
                }
                acc_x -= step_x;
            }
            acc_y += step_y;
        }

        let (w_us, h_us) = (win_w as usize, win_h as usize);
        if w_us >= 8 && h_us >= 8 {
            for (k, &n) in crate::minimap::CORNER_ROWS.iter().enumerate() {
                for (row, left) in [
                    (k, 0),
                    (h_us - 1 - k, 0),
                    (k, w_us - n),
                    (h_us - 1 - k, w_us - n),
                ] {
                    for x in left..(left + n).min(w_us) {
                        let dst_i = (row * w_us + x) * 4;
                        self.overhead_overlay_rgba[dst_i..dst_i + 4].fill(0);
                    }
                }
            }
        }

        self.overhead_offset = if x0 <= x1 && y0 <= y1 {
            crate::minimap::centring_offset(copy_w, copy_h, (x0, x1), (y0, y1))
        } else {
            (0, 0)
        };

        let w = win_w as u32;
        let h = win_h as u32;
        match self.minimap_img.as_ref() {
            Some(img) if img.width == w && img.height == h => {
                OverlayRenderer::update_image(queue, img, &self.overhead_overlay_rgba);
            }
            _ => {
                self.minimap_img = Some(self.overlay.create_image_filtered(
                    device,
                    queue,
                    w,
                    h,
                    &self.overhead_overlay_rgba,
                    true,
                ));
            }
        }
        self.overhead_overlay_dirty = false;
    }

    pub fn on_mouse_down(
        &mut self,
        x: f32,
        y: f32,
        ui: UiScale,
        state: &M3HudState,
    ) -> M3HudAction {
        let layout = self.layout(ui);
        let (lx, ly) = ui.to_logical(x, y);
        let action = layout.hit_test_with_minimap(
            lx as f32,
            ly as f32,
            state.overhead_map_visible,
            state.status_bar_visible,
            state.dialogue_history_open,
            self.cell_width,
            self.cell_height,
            self.last_minimap_view,
        );
        self.hovered = Self::button_for_action(action);
        if let Some(btn) = self.hovered {
            self.pressed = Some(btn);
            return M3HudAction::Consumed;
        }
        if let M3HudAction::MinimapJump { cell_x, cell_y } = action {
            if let Some(view) = self.last_minimap_view
                && !self.minimap_point_explored(lx as f32, ly as f32, view)
            {
                return M3HudAction::None;
            }
            if state.minimap_pen_active {
                self.drawing_minimap = true;
                return M3HudAction::MinimapDrawStart { cell_x, cell_y };
            }
            self.dragging_minimap = true;
        }
        action
    }

    pub fn on_mouse_move(
        &mut self,
        x: f32,
        y: f32,
        ui: UiScale,
        state: &M3HudState,
    ) -> M3HudAction {
        let layout = self.layout(ui);
        let (lx, ly) = ui.to_logical(x, y);
        let (lx_f, ly_f) = (lx as f32, ly as f32);
        if self.drawing_minimap && state.overhead_map_visible && state.minimap_pen_active {
            let mm_view = self
                .last_minimap_view
                .unwrap_or_else(|| MinimapView::full(layout.minimap, self.overhead_art_dims));
            let clamped_x = lx_f.clamp(mm_view.rect.left as f32, (mm_view.rect.right - 1) as f32);
            let clamped_y = ly_f.clamp(mm_view.rect.top as f32, (mm_view.rect.bottom - 1) as f32);
            if let Some((cell_x, cell_y)) =
                mm_view.px_to_cell(clamped_x, clamped_y, self.cell_width, self.cell_height)
            {
                return M3HudAction::MinimapDrawPoint { cell_x, cell_y };
            }
        }
        if self.dragging_minimap && state.overhead_map_visible {
            let mm_view = self
                .last_minimap_view
                .unwrap_or_else(|| MinimapView::full(layout.minimap, self.overhead_art_dims));
            let clamped_x = lx_f.clamp(mm_view.rect.left as f32, (mm_view.rect.right - 1) as f32);
            let clamped_y = ly_f.clamp(mm_view.rect.top as f32, (mm_view.rect.bottom - 1) as f32);
            if let Some((cell_x, cell_y)) =
                mm_view.px_to_cell(clamped_x, clamped_y, self.cell_width, self.cell_height)
            {
                return M3HudAction::MinimapJump { cell_x, cell_y };
            }
        }
        let hit = layout.hit_test_with_minimap(
            lx_f,
            ly_f,
            state.overhead_map_visible,
            state.status_bar_visible,
            state.dialogue_history_open,
            self.cell_width,
            self.cell_height,
            self.last_minimap_view,
        );
        self.hovered = Self::button_for_action(hit);
        M3HudAction::None
    }

    pub fn on_mouse_up(&mut self, x: f32, y: f32, ui: UiScale, state: &M3HudState) -> M3HudAction {
        let was_drawing = self.drawing_minimap;
        self.dragging_minimap = false;
        self.drawing_minimap = false;
        let Some(pressed) = self.pressed.take() else {
            return if was_drawing {
                M3HudAction::Consumed
            } else {
                M3HudAction::None
            };
        };
        let layout = self.layout(ui);
        let (lx, ly) = ui.to_logical(x, y);
        let hit = layout.hit_test_with_minimap(
            lx as f32,
            ly as f32,
            state.overhead_map_visible,
            state.status_bar_visible,
            state.dialogue_history_open,
            self.cell_width,
            self.cell_height,
            self.last_minimap_view,
        );
        self.hovered = Self::button_for_action(hit);
        match (pressed, hit) {
            (HudButton::Pause, M3HudAction::TogglePause) => M3HudAction::TogglePause,
            (HudButton::Hints, M3HudAction::ToggleHints) => M3HudAction::ToggleHints,
            (HudButton::HistoryToggle, M3HudAction::ToggleDialogueHistory) => {
                M3HudAction::ToggleDialogueHistory
            }
            (HudButton::HistoryScrollUp, M3HudAction::ScrollDialogueHistory(d)) if d > 0 => {
                M3HudAction::ScrollDialogueHistory(d)
            }
            (HudButton::HistoryScrollDown, M3HudAction::ScrollDialogueHistory(d)) if d < 0 => {
                M3HudAction::ScrollDialogueHistory(d)
            }
            (HudButton::MapToggle, M3HudAction::ToggleOverheadMap) => {
                M3HudAction::ToggleOverheadMap
            }
            (HudButton::MapPencil, M3HudAction::ToggleMinimapPen) => M3HudAction::ToggleMinimapPen,
            (HudButton::MapEraser, M3HudAction::ClearMinimapDrawings) => {
                M3HudAction::ClearMinimapDrawings
            }
            (HudButton::StatusToggle, M3HudAction::ToggleStatusBar) => M3HudAction::ToggleStatusBar,
            (HudButton::UnitSet(a), M3HudAction::UnitSetButton(b)) if a == b => {
                M3HudAction::UnitSetButton(a)
            }
            (HudButton::Bottom(a), M3HudAction::BottomCommand(b)) if a == b => {
                M3HudAction::BottomCommand(a)
            }
            _ => M3HudAction::Consumed,
        }
    }

    pub fn cancel_input(&mut self) {
        self.hovered = None;
        self.pressed = None;
        self.dragging_minimap = false;
        self.drawing_minimap = false;
    }

    fn upload_or_update_argb(
        overlay: &OverlayRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slot: &mut Option<OverlayImage>,
        bmp: &Bitmap32,
        linear: bool,
    ) {
        let w = bmp.width.max(1) as u32;
        let h = bmp.height.max(1) as u32;
        let mut rgba = Vec::with_capacity(bmp.pixels.len() * 4);
        for &px in &bmp.pixels {
            rgba.push(((px >> 16) & 0xff) as u8);
            rgba.push(((px >> 8) & 0xff) as u8);
            rgba.push((px & 0xff) as u8);
            rgba.push(((px >> 24) & 0xff) as u8);
        }
        match slot {
            Some(img) if img.width == w && img.height == h => {
                OverlayRenderer::update_image(queue, img, &rgba);
            }
            _ => {
                *slot = Some(overlay.create_image_filtered(device, queue, w, h, &rgba, linear));
            }
        }
    }

    fn upload_or_update(
        overlay: &OverlayRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slot: &mut Option<OverlayImage>,
        bmp: &Bitmap32,
        linear: bool,
        transparent_black: bool,
    ) {
        let w = bmp.width.max(1) as u32;
        let h = bmp.height.max(1) as u32;
        let mut rgba = bmp.to_rgba();
        if transparent_black {
            for px in rgba.as_chunks_mut::<4>().0 {
                if px[0] == 0 && px[1] == 0 && px[2] == 0 {
                    px[3] = 0;
                }
            }
        }
        match slot {
            Some(img) if img.width == w && img.height == h => {
                OverlayRenderer::update_image(queue, img, &rgba);
            }
            _ => {
                *slot = Some(overlay.create_image_filtered(device, queue, w, h, &rgba, linear));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        ui: UiScale,
        ui_filter: Option<UiFilter>,
        camera: &Camera,
        state: &M3HudState,
    ) {
        let viewport = ui.window;
        let layout = self.layout(ui);

        let top_bar_logical_w = ((layout.top_bar.width() as f32) / layout.scale).round() as i32;
        let pause_hovered = self.hovered == Some(HudButton::Pause);
        let pause_pressed = self.pressed == Some(HudButton::Pause);
        let hints_hovered = self.hovered == Some(HudButton::Hints);
        let hints_pressed = self.pressed == Some(HudButton::Hints);
        let history_hovered = self.hovered == Some(HudButton::HistoryToggle);
        let history_pressed = self.pressed == Some(HudButton::HistoryToggle);
        if !self.top_bar_key.as_ref().is_some_and(|k| {
            k.matches(
                top_bar_logical_w,
                &state.title_lines,
                state.selected_summary.as_ref(),
                pause_hovered,
                pause_pressed,
                hints_hovered,
                hints_pressed,
                history_hovered,
                history_pressed,
                state.paused,
                state.hints_open,
                state.dialogue_history_open,
                state.inventory_open,
                state.carried_artifact_text.as_deref(),
            )
        }) {
            let portrait_art = state.selected_summary.as_ref().and_then(|s| {
                s.portrait_tag
                    .and_then(|id| self.portraits.get(&id))
                    .or_else(|| self.portraits.get(&UPIC_ID))
            });
            let ammo_icon_art = state
                .selected_summary
                .as_ref()
                .and_then(|s| s.ammo_icon)
                .and_then(|(id, _)| self.ammo_icons.get(&id));
            let inventory_text = if state.inventory_open {
                Some(
                    state
                        .carried_artifact_text
                        .as_deref()
                        .unwrap_or("Inventory: Empty"),
                )
            } else {
                state.carried_artifact_text.as_deref()
            };
            let bmp = render_top_bar_bitmap_with_history(
                top_bar_logical_w,
                &self.defs,
                self.art.as_ref(),
                self.scroll_up_art.as_ref(),
                self.scroll_down_art.as_ref(),
                portrait_art,
                ammo_icon_art,
                self.font_large.as_ref(),
                self.font_title.as_ref(),
                self.font_small.as_ref(),
                &self.locale,
                &self.strings,
                &state.title_lines,
                state.selected_summary.as_ref(),
                pause_hovered,
                pause_pressed,
                hints_hovered,
                hints_pressed,
                history_hovered,
                history_pressed,
                state.paused,
                state.hints_open,
                state.dialogue_history_open,
                inventory_text,
            );
            Self::upload_or_update(
                &self.overlay,
                device,
                queue,
                &mut self.top_bar_img,
                &bmp,
                true,
                false,
            );
            self.top_bar_key = Some(TopBarKey {
                width: top_bar_logical_w,
                title_lines: state.title_lines.clone(),
                selected_summary: state.selected_summary.clone(),
                pause_hovered,
                pause_pressed,
                hints_hovered,
                hints_pressed,
                history_hovered,
                history_pressed,
                paused: state.paused,
                hints_open: state.hints_open,
                dialogue_history_open: state.dialogue_history_open,
                inventory_open: state.inventory_open,
                carried_artifact_text: state.carried_artifact_text.clone(),
            });
        }

        let unit_set_hovered = match self.hovered {
            Some(HudButton::UnitSet(i)) => Some(i),
            _ => None,
        };
        let unit_set_pressed = match self.pressed {
            Some(HudButton::UnitSet(i)) => Some(i),
            _ => None,
        };
        let unit_set_key = UnitSetKey {
            active: state.active_unit_set,
            populated: state.populated_unit_sets,
            hovered: unit_set_hovered,
            pressed: unit_set_pressed,
        };
        if self.unit_set_key.as_ref() != Some(&unit_set_key) {
            let bmp = render_unit_set_bitmap(
                &self.defs,
                self.art.as_ref(),
                self.font_small.as_ref(),
                &self.locale,
                &self.strings,
                unit_set_key.active,
                unit_set_key.populated,
                unit_set_key.hovered,
                unit_set_key.pressed,
            );
            Self::upload_or_update(
                &self.overlay,
                device,
                queue,
                &mut self.unit_set_img,
                &bmp,
                true,
                true,
            );
            self.unit_set_key = Some(unit_set_key);
        }

        let map_key = MapButtonsKey {
            map_visible: state.overhead_map_visible,
            map_hovered: self.hovered == Some(HudButton::MapToggle),
            map_pressed: self.pressed == Some(HudButton::MapToggle),
            pencil_active: state.minimap_pen_active && state.overhead_map_visible,
            pencil_hovered: self.hovered == Some(HudButton::MapPencil),
            pencil_pressed: self.pressed == Some(HudButton::MapPencil),
            eraser_hovered: self.hovered == Some(HudButton::MapEraser),
            eraser_pressed: self.pressed == Some(HudButton::MapEraser),
            status_visible: state.status_bar_visible,
            status_hovered: self.hovered == Some(HudButton::StatusToggle),
            status_pressed: self.pressed == Some(HudButton::StatusToggle),
        };
        if self.map_buttons_key.as_ref() != Some(&map_key) {
            let bmp = render_map_buttons_bitmap(&self.defs, self.art.as_ref(), &map_key);
            Self::upload_or_update(
                &self.overlay,
                device,
                queue,
                &mut self.map_buttons_img,
                &bmp,
                true,
                true,
            );
            self.map_buttons_key = Some(map_key);
        }

        let bottom_hovered = match self.hovered {
            Some(HudButton::Bottom(i)) => Some(i),
            _ => None,
        };
        let bottom_pressed = match self.pressed {
            Some(HudButton::Bottom(i)) => Some(i),
            _ => None,
        };
        let bottom_key = BottomBarKey {
            active: state.active_bottom_button,
            hovered: bottom_hovered,
            pressed: bottom_pressed,
        };
        if self.bottom_bar_key.as_ref() != Some(&bottom_key) {
            let bmp = render_bottom_bar_bitmap(
                &self.defs,
                self.art.as_ref(),
                bottom_key.active,
                bottom_key.hovered,
                bottom_key.pressed,
            );
            Self::upload_or_update(
                &self.overlay,
                device,
                queue,
                &mut self.bottom_bar_img,
                &bmp,
                true,
                true,
            );
            self.bottom_bar_key = Some(bottom_key);
        }

        if state.status_bar_visible {
            let mission_title = state.title_lines.first().map_or("", String::as_str);
            if !self.status_bar_key.as_ref().is_some_and(|k| {
                k.matches(mission_title, &state.team_name, state.team_vitality_pct)
            }) {
                let bmp = render_status_bar_bitmap(
                    self.plle_art.as_ref(),
                    self.scroll_up_art.as_ref(),
                    self.scroll_down_art.as_ref(),
                    self.font_small.as_ref().or(self.font_title.as_ref()),
                    &self.locale,
                    mission_title,
                    &state.team_name,
                    state.team_vitality_pct,
                );
                Self::upload_or_update_argb(
                    &self.overlay,
                    device,
                    queue,
                    &mut self.status_bar_img,
                    &bmp,
                    true,
                );
                self.status_bar_key = Some(StatusBarKey {
                    mission_title: mission_title.to_owned(),
                    team_name: state.team_name.clone(),
                    team_vitality_pct: state.team_vitality_pct,
                });
            }
        }

        let dialogue_panel_rect = if state.dialogue_history_open {
            let panel = layout
                .dialogue_history_panel_rect(state.status_bar_visible, state.overhead_map_visible);
            let pw = panel.width();
            let ph = panel.height();
            let vw = layout.viewport.0 as i32;
            let up_hovered = self.hovered == Some(HudButton::HistoryScrollUp);
            let up_pressed = self.pressed == Some(HudButton::HistoryScrollUp);
            let down_hovered = self.hovered == Some(HudButton::HistoryScrollDown);
            let down_pressed = self.pressed == Some(HudButton::HistoryScrollDown);
            if !self.dialogue_history_key.as_ref().is_some_and(|k| {
                k.matches(
                    pw,
                    ph,
                    vw,
                    &state.dialogue_history,
                    state.dialogue_history_scroll,
                    up_hovered,
                    up_pressed,
                    down_hovered,
                    down_pressed,
                )
            }) {
                let (bmp, max_scroll) = render_dialogue_history_bitmap(
                    pw,
                    ph,
                    layout.scale,
                    vw,
                    self.art.as_ref(),
                    self.scroll_up_art.as_ref(),
                    self.scroll_down_art.as_ref(),
                    self.font_large.as_ref(),
                    self.font_title.as_ref(),
                    self.font_small.as_ref(),
                    &self.locale,
                    &state.dialogue_history,
                    state.dialogue_history_scroll,
                    up_hovered,
                    up_pressed,
                    down_hovered,
                    down_pressed,
                );
                Self::upload_or_update(
                    &self.overlay,
                    device,
                    queue,
                    &mut self.dialogue_history_img,
                    &bmp,
                    false,
                    false,
                );
                self.dialogue_history_max_scroll = max_scroll;
                self.dialogue_history_key = Some(DialogueHistoryKey {
                    width: pw,
                    height: ph,
                    viewport_width: vw,
                    history: state.dialogue_history.clone(),
                    scroll_offset: state.dialogue_history_scroll,
                    up_hovered,
                    up_pressed,
                    down_hovered,
                    down_pressed,
                });
            }
            Some(panel)
        } else {
            None
        };

        if let Some(sub) = state.subtitle.as_deref().filter(|s| !s.is_empty()) {
            let sub_w = layout.subtitle_bar.width();
            let sub_base_h = layout.subtitle_bar.height();
            if !self
                .subtitle_key
                .as_ref()
                .is_some_and(|k| k.matches(sub_w, sub_base_h, sub))
            {
                let sub_font = select_status_body_font(
                    sub_w,
                    self.font_small.as_ref(),
                    self.font_title.as_ref(),
                    self.font_large.as_ref(),
                );
                let sub_h = subtitle_bitmap_height(sub_w, sub_base_h, sub_font, &self.locale, sub);
                let bmp = render_subtitle_bitmap(sub_w, sub_h, sub_font, &self.locale, sub);
                Self::upload_or_update(
                    &self.overlay,
                    device,
                    queue,
                    &mut self.subtitle_img,
                    &bmp,
                    false,
                    false,
                );
                self.subtitle_key = Some(SubtitleKey {
                    width: sub_w,
                    height: sub_base_h,
                    text: sub.to_owned(),
                });
            }
        }

        if let Some(banner) = state.event_banner.as_deref().filter(|s| !s.is_empty()) {
            let banner_w = layout.event_banner_bar.width();
            let banner_base_h = layout.event_banner_bar.height();
            if !self
                .event_banner_key
                .as_ref()
                .is_some_and(|k| k.matches(banner_w, banner_base_h, banner))
            {
                let banner_font = select_status_body_font(
                    banner_w,
                    self.font_small.as_ref(),
                    self.font_title.as_ref(),
                    self.font_large.as_ref(),
                );
                let banner_h =
                    event_banner_bitmap_height(banner_base_h, banner_font, &self.locale, banner);
                let bmp = render_event_banner_bitmap(
                    banner_w,
                    banner_h,
                    banner_font,
                    &self.locale,
                    banner,
                );
                Self::upload_or_update(
                    &self.overlay,
                    device,
                    queue,
                    &mut self.event_banner_img,
                    &bmp,
                    false,
                    false,
                );
                self.event_banner_key = Some(SubtitleKey {
                    width: banner_w,
                    height: banner_base_h,
                    text: banner.to_owned(),
                });
            }
        }

        if let Some(popup) = state.popup.as_ref().filter(|p| p.text_alpha > 0) {
            if !self
                .popup_key
                .as_ref()
                .is_some_and(|k| k.matches(layout.viewport, &popup.title, popup.value.as_deref()))
            {
                let popup_font = select_status_body_font(
                    layout.viewport.0 as i32,
                    self.font_small.as_ref(),
                    self.font_title.as_ref(),
                    self.font_large.as_ref(),
                );
                let band = popup_band_rect(
                    &layout,
                    popup_font,
                    &self.locale,
                    &popup.title,
                    popup.value.as_deref(),
                );
                let (w, h, rgba) = render_popup_rgba(
                    band.width(),
                    band.height(),
                    popup_font,
                    &self.locale,
                    &popup.title,
                    popup.value.as_deref(),
                );
                let img = self.overlay.create_image(device, queue, w, h, &rgba);
                self.popup_img = Some((band, img));
                self.popup_key = Some(PopupKey {
                    viewport: layout.viewport,
                    title: popup.title.clone(),
                    value: popup.value.clone(),
                });
            }
        } else if self.popup_key.is_some() {
            self.popup_img = None;
            self.popup_key = None;
        }

        if let Some((left, right)) = state
            .console_prompt
            .as_ref()
            .filter(|(l, r)| !l.is_empty() || !r.is_empty())
        {
            if !self
                .console_prompt_key
                .as_ref()
                .is_some_and(|k| k.matches(layout.viewport, left, Some(right.as_str())))
            {
                let prompt_font = select_status_body_font(
                    layout.viewport.0 as i32,
                    self.font_small.as_ref(),
                    self.font_title.as_ref(),
                    self.font_large.as_ref(),
                );
                let base_band = layout.console_prompt_bar;
                let prompt_h = console_prompt_height(
                    base_band.height(),
                    prompt_font,
                    &self.locale,
                    left,
                    right,
                );
                let band = Rect::new(
                    (base_band.bottom - prompt_h).max(0),
                    base_band.left,
                    base_band.bottom,
                    base_band.right,
                );
                let (w, h, rgba) = render_popup_rgba(
                    band.width(),
                    band.height(),
                    prompt_font,
                    &self.locale,
                    left,
                    Some(right.as_str()),
                );
                let img = self.overlay.create_image(device, queue, w, h, &rgba);
                self.console_prompt_img = Some((band, img));
                self.console_prompt_key = Some(PopupKey {
                    viewport: layout.viewport,
                    title: left.clone(),
                    value: Some(right.clone()),
                });
            }
        } else if self.console_prompt_key.is_some() {
            self.console_prompt_img = None;
            self.console_prompt_key = None;
        }

        self.sync_visibility(&state.units);
        if state.overhead_map_visible && self.overhead_explored_only && self.overhead_overlay_dirty
        {
            self.rebuild_explored_overlay(device, queue);
        }

        let mut world_draws: Vec<OverlayDraw<'_>> = Vec::with_capacity(16);
        let aspect = viewport.0 as f32 / viewport.1.max(1) as f32;

        if let Some([x0, y0, x1, y1]) = state.selection_box {
            let l = x0.min(x1).round() as i32;
            let t = y0.min(y1).round() as i32;
            let r = x0.max(x1).round() as i32;
            let b = y0.max(y1).round() as i32;
            let w = (r - l).max(1);
            let h = (b - t).max(1);
            let stroke = ui.factor.round().max(1.0) as i32;
            let box_color = [64, 240, 64];
            world_draws.push(OverlayDraw::fill(
                OverlayLayer::PostRasterization(1),
                &self.white,
                [l, t, w, stroke],
                box_color,
                220,
            ));
            world_draws.push(OverlayDraw::fill(
                OverlayLayer::PostRasterization(1),
                &self.white,
                [l, b, w, stroke],
                box_color,
                220,
            ));
            world_draws.push(OverlayDraw::fill(
                OverlayLayer::PostRasterization(1),
                &self.white,
                [l, t, stroke, h],
                box_color,
                220,
            ));
            world_draws.push(OverlayDraw::fill(
                OverlayLayer::PostRasterization(1),
                &self.white,
                [r, t, stroke, h + stroke],
                box_color,
                220,
            ));
        }

        if let Some((p0, p1)) = state.formation_line {
            let vp_rect = Rect::new(0, 0, viewport.1 as i32, viewport.0 as i32);
            push_line_draws(
                &mut world_draws,
                &self.white,
                (p0[0].round() as i32, p0[1].round() as i32),
                (p1[0].round() as i32, p1[1].round() as i32),
                [240, 224, 64],
                220,
                vp_rect,
            );
        }

        let mut hud_draws: Vec<OverlayDraw<'_>> = Vec::with_capacity(64 + state.units.len());
        let mut hud_content: Vec<[i32; 4]> = Vec::with_capacity(8);
        let mut minimap_bottom: Option<i32> = None;

        if state.overhead_map_visible {
            let mm_view = if self.overhead_explored_only {
                MinimapView::compute_explored(
                    &layout,
                    ui,
                    self.overhead_scrolling,
                    self.overhead_art_dims,
                    self.overhead_window,
                    self.overhead_scroll,
                    self.overhead_offset,
                )
            } else {
                MinimapView::full(layout.minimap, self.overhead_art_dims)
            };
            self.last_minimap_view = Some(mm_view);
            let mm = mm_view.rect;
            minimap_bottom = Some(mm_view.base_bottom);
            let map_cell_to_px = |cell_x: f32, cell_y: f32| -> (i32, i32) {
                mm_view.cell_to_px(cell_x, cell_y, self.cell_width, self.cell_height)
            };
            hud_content.push([mm.left - 2, mm.top - 2, mm.width() + 4, mm.height() + 4]);
            if let Some(img) = self.minimap_img.as_ref() {
                hud_draws.push(OverlayDraw {
                    layer: OverlayLayer::PostRasterization(3),
                    image: img,
                    src: mm_view.src,
                    dst: [mm.left, mm.top, mm.width(), mm.height()],
                    alpha: OVERHEAD_MAP_ALPHA,
                    tint: [255, 255, 255],
                });
            } else if !self.overhead_explored_only {
                hud_draws.push(OverlayDraw::fill(
                    OverlayLayer::PostRasterization(4),
                    &self.white,
                    [mm.left - 2, mm.top - 2, mm.width() + 4, mm.height() + 4],
                    MINIMAP_BORDER_COLOR,
                    180,
                ));
            }
            let mm_w = mm.width().max(1);
            let mm_h = mm.height().max(1);
            let byte_len = (mm_w as usize) * (mm_h as usize) * 4;
            self.minimap_overlay_rgba.resize(byte_len, 0);
            self.minimap_overlay_rgba.fill(0);
            let origin = (mm.left, mm.top);
            let mut has_minimap_overlay = false;

            for u in &state.units {
                if u.is_ambient || (u.submerged && u.team != 0) {
                    continue;
                }
                if u.team != 0 {
                    let cx = u.cell_pos.0.floor() as i32;
                    let cy = u.cell_pos.1.floor() as i32;
                    if !self.visibility.is_visible(cx, cy) {
                        continue;
                    }
                }
                let (px, py) = map_cell_to_px(u.cell_pos.0, u.cell_pos.1);
                if !mm.contains(px, py) {
                    continue;
                }
                let dot_sz = if u.selected { 4 } else { 2 };
                rasterize_minimap_rect(
                    &mut self.minimap_overlay_rgba,
                    mm_w,
                    mm_h,
                    px - origin.0 - dot_sz / 2,
                    py - origin.1 - dot_sz / 2,
                    dot_sz,
                    minimap_unit_dot_color(u.team, u.controllable),
                    245,
                );
                has_minimap_overlay = true;
            }
            for stroke in &state.minimap_strokes {
                if stroke.len() == 1 {
                    let (px, py) = map_cell_to_px(stroke[0].0, stroke[0].1);
                    if mm.contains(px, py) {
                        rasterize_minimap_rect(
                            &mut self.minimap_overlay_rgba,
                            mm_w,
                            mm_h,
                            px - origin.0 - 1,
                            py - origin.1 - 1,
                            2,
                            MINIMAP_PEN_COLOR,
                            235,
                        );
                        has_minimap_overlay = true;
                    }
                } else {
                    for seg in stroke.windows(2) {
                        let p0 = map_cell_to_px(seg[0].0, seg[0].1);
                        let p1 = map_cell_to_px(seg[1].0, seg[1].1);
                        if rasterize_minimap_line(
                            &mut self.minimap_overlay_rgba,
                            mm_w,
                            mm_h,
                            origin,
                            p0,
                            p1,
                            MINIMAP_PEN_COLOR,
                            235,
                            mm,
                            2,
                        ) {
                            has_minimap_overlay = true;
                        }
                    }
                }
            }
            if let Some(corners) =
                project_camera_frustum_cells(camera, aspect, self.cell_width, self.cell_height)
            {
                let pts: [(i32, i32); 4] =
                    std::array::from_fn(|i| map_cell_to_px(corners[i].0, corners[i].1));
                for i in 0..4 {
                    if rasterize_minimap_line(
                        &mut self.minimap_overlay_rgba,
                        mm_w,
                        mm_h,
                        origin,
                        pts[i],
                        pts[(i + 1) % 4],
                        FRUSTUM_COLOR,
                        230,
                        mm,
                        1,
                    ) {
                        has_minimap_overlay = true;
                    }
                }
            }
            if has_minimap_overlay {
                let w = mm_w as u32;
                let h = mm_h as u32;
                match self.minimap_overlay_img.as_ref() {
                    Some(img) if img.width == w && img.height == h => {
                        OverlayRenderer::update_image(queue, img, &self.minimap_overlay_rgba);
                    }
                    _ => {
                        self.minimap_overlay_img = Some(self.overlay.create_image_filtered(
                            device,
                            queue,
                            w,
                            h,
                            &self.minimap_overlay_rgba,
                            false,
                        ));
                    }
                }
                if let Some(img) = self.minimap_overlay_img.as_ref() {
                    hud_draws.push(OverlayDraw {
                        layer: OverlayLayer::PostRasterization(2),
                        image: img,
                        src: [0, 0, mm_w, mm_h],
                        dst: [mm.left, mm.top, mm_w, mm_h],
                        alpha: 255,
                        tint: [255, 255, 255],
                    });
                }
            }
        }

        let fps_frame = fps_frame_rect(&layout, minimap_bottom);
        let fps_font = select_status_body_font(
            ui.logical.0 as i32,
            self.font_small.as_ref(),
            self.font_title.as_ref(),
            self.font_large.as_ref(),
        );
        self.fps.update(
            &self.overlay,
            device,
            queue,
            state.fps_text.as_deref().map(str::as_bytes),
            fps_frame,
            |text| {
                let family = fps_font?;
                let (band, black, white) =
                    crate::hud::fps_text_image(family, STYLE_PLAIN, &self.locale, text, fps_frame);
                Some((band, crate::command_bar::coverage_rgba(&black, &white)))
            },
        );
        if let Some(draw) = self.fps.draw() {
            hud_content.push(draw.dst);
            hud_draws.push(draw);
        }

        if let Some(img) = self.top_bar_img.as_ref() {
            let r = layout.top_bar;
            let dst = [r.left, r.top, r.width(), r.height()];
            hud_content.push(dst);
            hud_draws.push(OverlayDraw {
                layer: OverlayLayer::Dialog,
                image: img,
                src: [0, 0, img.width as i32, img.height as i32],
                dst,
                alpha: 255,
                tint: HUD_CHROME_TINT,
            });
        }
        if let Some(img) = self.unit_set_img.as_ref() {
            let r = layout.unit_set_bar;
            let dst = [r.left, r.top, r.width(), r.height()];
            hud_content.push(dst);
            hud_draws.push(OverlayDraw {
                layer: OverlayLayer::Dialog,
                image: img,
                src: [0, 0, img.width as i32, img.height as i32],
                dst,
                alpha: 255,
                tint: HUD_CHROME_TINT,
            });
        }
        if let Some(img) = self.map_buttons_img.as_ref() {
            let r = layout.map_bar;
            let dst = [r.left, r.top, r.width(), r.height()];
            hud_content.push(dst);
            hud_draws.push(OverlayDraw {
                layer: OverlayLayer::Dialog,
                image: img,
                src: [0, 0, img.width as i32, img.height as i32],
                dst,
                alpha: 255,
                tint: HUD_CHROME_TINT,
            });
        }
        if state.status_bar_visible
            && let Some(img) = self.status_bar_img.as_ref()
        {
            let r = layout.status_bar;
            let dst = [r.left, r.top, r.width(), r.height()];
            hud_content.push(dst);
            hud_draws.push(OverlayDraw {
                layer: OverlayLayer::Dialog,
                image: img,
                src: [0, 0, img.width as i32, img.height as i32],
                dst,
                alpha: 255,
                tint: HUD_CHROME_TINT,
            });
        }
        if let Some(r) = dialogue_panel_rect
            && let Some(img) = self.dialogue_history_img.as_ref()
        {
            let dst = [r.left, r.top, r.width(), r.height()];
            hud_content.push(dst);
            hud_draws.push(OverlayDraw {
                layer: OverlayLayer::Dialog,
                image: img,
                src: [0, 0, img.width as i32, img.height as i32],
                dst,
                alpha: 255,
                tint: HUD_CHROME_TINT,
            });
        }
        if let Some(img) = self.bottom_bar_img.as_ref() {
            let r = layout.bottom_bar;
            let dst = [r.left, r.top, r.width(), r.height()];
            hud_content.push(dst);
            hud_draws.push(OverlayDraw {
                layer: OverlayLayer::Dialog,
                image: img,
                src: [0, 0, img.width as i32, img.height as i32],
                dst,
                alpha: 255,
                tint: HUD_CHROME_TINT,
            });
        }
        let bar_gap = scale_px(3, layout.scale).max(1);
        let mut lower_band_top: Option<i32> = None;
        if state.subtitle.as_deref().is_some_and(|s| !s.is_empty())
            && state.subtitle_alpha > 0
            && let Some(img) = self.subtitle_img.as_ref()
        {
            let r = layout.subtitle_bar;
            let h = (img.height as i32).max(r.height());
            let top = (r.bottom - h).max(0);
            let dst = [r.left, top, r.width(), h];
            lower_band_top = Some(top);
            hud_content.push(dst);
            hud_draws.push(OverlayDraw {
                layer: OverlayLayer::Dialog,
                image: img,
                src: [0, 0, img.width as i32, img.height as i32],
                dst,
                alpha: state.subtitle_alpha,
                tint: [255, 255, 255],
            });
        }
        if state.event_banner.as_deref().is_some_and(|s| !s.is_empty())
            && let Some(img) = self.event_banner_img.as_ref()
        {
            let r = layout.event_banner_bar;
            let h = (img.height as i32).max(r.height());
            let bottom = lower_band_top.map_or(r.bottom, |t| (t - bar_gap).max(h));
            let top = (bottom - h).max(0);
            let dst = [r.left, top, r.width(), h];
            lower_band_top = Some(top);
            hud_content.push(dst);
            hud_draws.push(OverlayDraw {
                layer: OverlayLayer::Dialog,
                image: img,
                src: [0, 0, img.width as i32, img.height as i32],
                dst,
                alpha: 255,
                tint: [255, 255, 255],
            });
        }
        if state.console_prompt.is_some()
            && let Some((band, img)) = self.console_prompt_img.as_ref()
        {
            let h = (img.height as i32).max(band.height());
            let bottom = lower_band_top.map_or(band.bottom, |t| (t - bar_gap).max(h));
            let top = (bottom - h).max(0);
            let dst = [band.left, top, band.width(), h];
            hud_content.push(dst);
            hud_draws.push(OverlayDraw::fill(
                OverlayLayer::Dialog,
                &self.white,
                dst,
                [0, 0, 0],
                128,
            ));
            hud_draws.push(OverlayDraw {
                layer: OverlayLayer::Dialog,
                image: img,
                src: [0, 0, img.width as i32, img.height as i32],
                dst,
                alpha: 255,
                tint: [255, 255, 255],
            });
        }
        if let Some(popup) = state.popup.as_ref().filter(|p| p.text_alpha > 0)
            && let Some((band, img)) = self.popup_img.as_ref()
        {
            let dst = [band.left, band.top, band.width(), band.height()];
            hud_content.push(dst);
            if popup.band_alpha > 0 {
                hud_draws.push(OverlayDraw::fill(
                    OverlayLayer::Dialog,
                    &self.white,
                    dst,
                    [0, 0, 0],
                    popup.band_alpha,
                ));
            }
            hud_draws.push(OverlayDraw {
                layer: OverlayLayer::Dialog,
                image: img,
                src: [0, 0, img.width as i32, img.height as i32],
                dst,
                alpha: popup.text_alpha,
                tint: [255, 255, 255],
            });
        }

        let (under_hud_fade, over_hud_fade) = match state.fade.filter(|f| f.alpha > 0.0) {
            Some(fade) => {
                let alpha = (fade.alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
                let tint = [
                    (fade.color[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (fade.color[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (fade.color[2].clamp(0.0, 1.0) * 255.0).round() as u8,
                ];
                let layer = if fade.under_hud {
                    OverlayLayer::PostRasterization(0)
                } else {
                    OverlayLayer::Dialog
                };
                let draw = OverlayDraw::fill(
                    layer,
                    &self.white,
                    [0, 0, viewport.0 as i32, viewport.1 as i32],
                    tint,
                    alpha,
                );
                if fade.under_hud {
                    (Some(draw), None)
                } else {
                    (None, Some(draw))
                }
            }
            None => (None, None),
        };
        if let Some(fade_draw) = under_hud_fade {
            world_draws.insert(0, fade_draw);
        }

        let cursor_entry = state.cursor.and_then(|c| {
            self.cursors[c.kind.slot()]
                .as_ref()
                .or_else(|| self.cursors[M3CursorKind::Default.slot()].as_ref())
                .map(|(img, hot)| (c.pos, img, *hot))
        });
        let cursor_draw_unscaled = cursor_entry.map(|(pos, img, hot)| {
            OverlayDraw::at(
                OverlayLayer::Dialog,
                img,
                pos.0.floor() as i32 - hot.0,
                pos.1.floor() as i32 - hot.1,
                0xff,
            )
        });
        let cursor_draw_logical = cursor_entry.map(|(pos, img, hot)| {
            let logical = ui.to_logical(pos.0, pos.1);
            OverlayDraw::at(
                OverlayLayer::Dialog,
                img,
                logical.0 - hot.0,
                logical.1 - hot.1,
                0xff,
            )
        });

        if !ui.is_scaled() {
            world_draws.extend(hud_draws);
            if let Some(fade_draw) = over_hud_fade {
                world_draws.push(fade_draw);
            }
            if let Some(cursor_draw) = cursor_draw_unscaled {
                world_draws.push(cursor_draw);
            }
            self.overlay
                .encode(device, queue, encoder, target, viewport, &world_draws);
        } else {
            if !world_draws.is_empty() {
                self.overlay
                    .encode(device, queue, encoder, target, viewport, &world_draws);
            }
            if over_hud_fade.is_none()
                && let Some(cursor_draw) = cursor_draw_logical
            {
                hud_content.push(cursor_draw.dst);
                hud_draws.push(cursor_draw);
            }
            let layer = self.scaler.layer_view(device, ui.logical);
            self.overlay
                .encode_cleared(device, queue, encoder, layer, ui.logical, &hud_draws);
            let filter = InterfaceFilter::from(ui.filter(ui_filter));
            self.scaler
                .composite_content(queue, encoder, target, viewport, filter, &hud_content);
            if let Some(fade_draw) = over_hud_fade {
                self.overlay
                    .encode(device, queue, encoder, target, viewport, &[fade_draw]);
                if let Some(cursor_draw) = cursor_draw_logical {
                    let layer = self.scaler.layer_view(device, ui.logical);
                    self.overlay.encode_cleared(
                        device,
                        queue,
                        encoder,
                        layer,
                        ui.logical,
                        &[cursor_draw],
                    );
                    self.scaler.composite_content(
                        queue,
                        encoder,
                        target,
                        viewport,
                        filter,
                        &[cursor_draw.dst],
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimap_projection_round_trips_cell_coordinates() {
        let defs = M3HudDialogDefs::default();
        let layout = M3HudLayout::compute((1280, 720), &defs, 1.0);
        let (px, py) = layout.cell_to_minimap_px(64.0, 32.0, 128, 128);
        assert!(layout.minimap.contains(px, py));
        let (cx, cy) = layout
            .minimap_px_to_cell(px as f32, py as f32, 128, 128)
            .expect("inside minimap");
        assert!((cx - 64.0).abs() < 1.5);
        assert!((cy - 32.0).abs() < 1.5);

        assert!(layout.minimap_px_to_cell(0.0, 0.0, 128, 128).is_none());
    }

    #[test]
    fn hit_test_detects_pause_hints_minimap_and_bars() {
        let defs = M3HudDialogDefs::default();
        let layout = M3HudLayout::compute((1280, 720), &defs, 1.0);

        let pause_x = (layout.pause_button.left + layout.pause_button.right) as f32 * 0.5;
        let pause_y = (layout.pause_button.top + layout.pause_button.bottom) as f32 * 0.5;
        assert_eq!(
            layout.hit_test(pause_x, pause_y, true, true, 128, 128),
            M3HudAction::TogglePause
        );

        let hints_x = (layout.hints_button.left + layout.hints_button.right) as f32 * 0.5;
        let hints_y = (layout.hints_button.top + layout.hints_button.bottom) as f32 * 0.5;
        assert_eq!(
            layout.hit_test(hints_x, hints_y, true, true, 128, 128),
            M3HudAction::ToggleHints
        );

        let status_btn = layout.map_buttons[4];
        let sx = (status_btn.left + status_btn.right) as f32 * 0.5;
        let sy = (status_btn.top + status_btn.bottom) as f32 * 0.5;
        assert_eq!(
            layout.hit_test(sx, sy, true, true, 128, 128),
            M3HudAction::ToggleStatusBar
        );

        let sb_x = (layout.status_bar.left + layout.status_bar.right) as f32 * 0.5;
        let sb_y = (layout.status_bar.top + layout.status_bar.bottom) as f32 * 0.5;
        assert_eq!(
            layout.hit_test(sb_x, sb_y, true, true, 128, 128),
            M3HudAction::Consumed
        );
        assert_eq!(
            layout.hit_test(sb_x, sb_y, true, false, 128, 128),
            M3HudAction::None
        );

        let mm_x = (layout.minimap.left + layout.minimap.right) as f32 * 0.5;
        let mm_y = (layout.minimap.top + layout.minimap.bottom) as f32 * 0.5;
        match layout.hit_test(mm_x, mm_y, true, true, 128, 128) {
            M3HudAction::MinimapJump { cell_x, cell_y } => {
                assert!((cell_x - 64.0).abs() < 2.0);
                assert!((cell_y - 64.0).abs() < 2.0);
            }
            other => panic!("expected MinimapJump, got {other:?}"),
        }
        assert_eq!(
            layout.hit_test(mm_x, mm_y, false, true, 128, 128),
            M3HudAction::None
        );

        let first_bottom = layout.bottom_buttons[0];
        let bx = (first_bottom.left + first_bottom.right) as f32 * 0.5;
        let by = (first_bottom.top + first_bottom.bottom) as f32 * 0.5;
        assert_eq!(
            layout.hit_test(bx, by, true, true, 128, 128),
            M3HudAction::BottomCommand(0)
        );

        let center_world = layout.hit_test(640.0, 360.0, true, true, 128, 128);
        assert_eq!(center_world, M3HudAction::None);
    }

    #[test]
    fn layout_bars_stay_within_viewport_bounds() {
        let defs = M3HudDialogDefs::default();
        for &(w, h) in &[(640u32, 480u32), (800, 600), (1280, 720), (1920, 1080)] {
            let layout = M3HudLayout::compute((w, h), &defs, 1.0);
            assert_eq!(layout.scale, 1.0);
            assert_eq!(layout.top_bar.left, 0);
            assert_eq!(layout.top_bar.right, w as i32);
            assert!(layout.minimap.right <= w as i32);
            assert!(layout.minimap.top >= layout.top_bar.bottom);
            assert_eq!(layout.bottom_bar.bottom, h as i32);
            assert!(layout.subtitle_bar.bottom <= layout.bottom_bar.top);
            assert_eq!(layout.bottom_buttons.len(), BOTTOM_BUTTON_COUNT);
            assert_eq!(layout.unit_set_buttons.len(), UNIT_SET_COUNT);
        }
    }

    #[test]
    fn frustum_projection_produces_four_in_bounds_cells() {
        let cam = Camera::new([0.0, 0.0, 0.0], 20.0, 0.0, 0.7);
        let corners =
            project_camera_frustum_cells(&cam, 16.0 / 9.0, 128, 128).expect("frustum corners");
        for (cx, cy) in corners {
            assert!((0.0..=128.0).contains(&cx));
            assert!((0.0..=128.0).contains(&cy));
        }

        let defs = M3HudDialogDefs::default();
        let layout = M3HudLayout::compute((640, 480), &defs, 1.0);
        let (px_low, _) = layout.cell_to_minimap_px(16.0, 64.0, 128, 128);
        let (px_high, _) = layout.cell_to_minimap_px(112.0, 64.0, 128, 128);
        assert!(px_low > px_high);

        let cam_rot = Camera::new([0.0, 0.0, 0.0], 20.0, 1.2, 0.7);
        let corners_rot =
            project_camera_frustum_cells(&cam_rot, 16.0 / 9.0, 128, 128).expect("rotated frustum");
        assert_ne!(corners[0], corners_rot[0]);
    }

    #[test]
    fn frustum_trapezoid_stays_compact_across_pitches_and_aspects() {
        let dist = |a: (f32, f32), b: (f32, f32)| -> f32 {
            ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
        };
        for pitch in [0.27, 0.35, 0.45, 0.54, 0.7, 1.1] {
            for aspect in [4.0 / 3.0, 16.0 / 9.0] {
                let cam = Camera::new([0.0, 0.0, 0.0], 18.0, 0.85, pitch);
                let c =
                    project_camera_frustum_cells(&cam, aspect, 256, 256).expect("frustum corners");
                let far_w = dist(c[0], c[1]);
                let near_w = dist(c[2], c[3]);
                let far_mid = ((c[0].0 + c[1].0) * 0.5, (c[0].1 + c[1].1) * 0.5);
                let near_mid = ((c[2].0 + c[3].0) * 0.5, (c[2].1 + c[3].1) * 0.5);
                let depth = dist(far_mid, near_mid);
                assert!(
                    (far_w - 30.0).abs() < 1e-3,
                    "pitch={pitch} aspect={aspect} far_w={far_w}"
                );
                assert!(
                    (near_w - 14.0).abs() < 1e-3,
                    "pitch={pitch} aspect={aspect} near_w={near_w}"
                );
                assert!(
                    (depth - 35.0).abs() < 1e-3,
                    "pitch={pitch} aspect={aspect} depth={depth}"
                );
            }
        }
    }

    #[test]
    fn minimap_dot_colors_match_team_and_controllable() {
        assert_eq!(minimap_unit_dot_color(0, true), [0, 255, 0]);
        assert_eq!(minimap_unit_dot_color(0, false), [0, 0, 255]);
        assert_eq!(minimap_unit_dot_color(1, false), [255, 0, 0]);
    }

    #[test]
    fn team_vitality_pct_tracks_damage_and_casualties() {
        assert_eq!(compute_team_vitality_pct(&[], 0), 100);
        let full = [(0, true, 100, 100), (0, true, 50, 50), (1, true, 10, 100)];
        assert_eq!(compute_team_vitality_pct(&full, 0), 100);

        let damaged = [(0, true, 50, 100), (0, false, 50, 50), (1, true, 100, 100)];
        assert_eq!(compute_team_vitality_pct(&damaged, 0), 33);

        let wiped = [(0, false, 0, 100), (0, false, 0, 50)];
        assert_eq!(compute_team_vitality_pct(&wiped, 0), 0);
    }

    #[test]
    fn hud_button_frame_distinguishes_states() {
        assert_eq!(hud_button_frame(true, false, false, false), 0);
        assert_eq!(hud_button_frame(false, false, false, false), 1);
        assert_eq!(hud_button_frame(true, true, false, false), 2);
        assert_eq!(hud_button_frame(true, false, true, false), 2);
        assert_eq!(hud_button_frame(true, true, true, true), 1);
    }

    #[test]
    fn selected_unit_summary_formats_single_same_type_and_mixed() {
        assert!(format_selected_unit_summary(&[]).is_none());

        let single = format_selected_unit_summary(&[M3SelectedUnitInfo {
            singular_name: "Barbarian",
            plural_name: "Barbarians",
            individual_name: Some("Connacht"),
            flavor: Some("“...the gathered wood carried upon his back...”"),
            portrait_tag: Some(FourCC(*b"PCoG")),
            ammo_icon_tag: None,
            ammo_remaining: 0,
            is_local_team: true,
            vitality: 80,
            max_vitality: 100,
            kills: 6,
            experience: 6,
            levels_survived: 0,
        }])
        .expect("single summary");
        assert_eq!(single.heading, "Connacht (Barbarian)");
        assert_eq!(single.details, "Vitality: 80%   Kills: 6");
        assert_eq!(
            single.description.as_deref(),
            Some("“...the gathered wood carried upon his back...”")
        );
        assert_eq!(single.portrait_tag, Some(FourCC(*b"PCoG")));
        assert_eq!(single.total_kills, 6);
        assert_eq!(single.experience, 6);
        assert_eq!(single.levels_survived, 0);
        assert!(!single.is_veteran);

        let same_type = format_selected_unit_summary(&[
            M3SelectedUnitInfo {
                singular_name: "Hearth Guard",
                plural_name: "Hearth Guardsmen",
                individual_name: Some("Alaric"),
                flavor: Some("Guard flavor"),
                portrait_tag: Some(FourCC(*b"PWar")),
                ammo_icon_tag: None,
                ammo_remaining: 0,
                is_local_team: true,
                vitality: 100,
                max_vitality: 100,
                kills: 2,
                experience: 2,
                levels_survived: 0,
            },
            M3SelectedUnitInfo {
                singular_name: "Hearth Guard",
                plural_name: "Hearth Guardsmen",
                individual_name: Some("Ulrik"),
                flavor: Some("Guard flavor"),
                portrait_tag: Some(FourCC(*b"PWar")),
                ammo_icon_tag: None,
                ammo_remaining: 0,
                is_local_team: true,
                vitality: 50,
                max_vitality: 100,
                kills: 1,
                experience: 1,
                levels_survived: 0,
            },
        ])
        .expect("same-type summary");
        assert_eq!(same_type.heading, "2 Hearth Guardsmen");
        assert_eq!(same_type.details, "Avg Vitality: 75%   Kills: 3");
        assert_eq!(same_type.description.as_deref(), Some("Alaric, Ulrik."));
        assert_eq!(same_type.portrait_tag, Some(FourCC(*b"PWar")));
        assert!(!same_type.is_veteran);

        let mixed = format_selected_unit_summary(&[
            M3SelectedUnitInfo {
                singular_name: "Barbarian",
                plural_name: "Barbarians",
                individual_name: Some("Connacht"),
                flavor: Some("Connacht flavor"),
                portrait_tag: Some(FourCC(*b"PCoG")),
                ammo_icon_tag: None,
                ammo_remaining: 0,
                is_local_team: true,
                vitality: 100,
                max_vitality: 100,
                kills: 5,
                experience: 5,
                levels_survived: 1,
            },
            M3SelectedUnitInfo {
                singular_name: "Berserk",
                plural_name: "Berserks",
                individual_name: None,
                flavor: None,
                portrait_tag: Some(FourCC(*b"PBer")),
                ammo_icon_tag: None,
                ammo_remaining: 0,
                is_local_team: true,
                vitality: 100,
                max_vitality: 100,
                kills: 0,
                experience: 0,
                levels_survived: 0,
            },
            M3SelectedUnitInfo {
                singular_name: "Berserk",
                plural_name: "Berserks",
                individual_name: None,
                flavor: None,
                portrait_tag: Some(FourCC(*b"PBer")),
                ammo_icon_tag: None,
                ammo_remaining: 0,
                is_local_team: true,
                vitality: 50,
                max_vitality: 100,
                kills: 2,
                experience: 2,
                levels_survived: 0,
            },
        ])
        .expect("mixed summary");
        assert_eq!(mixed.heading, "1 Barbarian, 2 Berserks");
        assert_eq!(mixed.details, "Avg Vitality: 83%   Kills: 7");
        assert_eq!(mixed.description.as_deref(), Some("Connacht."));
        assert_eq!(mixed.portrait_tag, Some(FourCC(*b"PBer")));
        assert!(mixed.is_veteran);

        let unnamed_multi = format_selected_unit_summary(&[
            M3SelectedUnitInfo {
                singular_name: "Thrall",
                plural_name: "Thrall",
                individual_name: None,
                flavor: None,
                portrait_tag: None,
                ammo_icon_tag: None,
                ammo_remaining: 0,
                is_local_team: true,
                vitality: 100,
                max_vitality: 100,
                kills: 0,
                experience: 0,
                levels_survived: 0,
            },
            M3SelectedUnitInfo {
                singular_name: "Thrall",
                plural_name: "Thrall",
                individual_name: Some(""),
                flavor: None,
                portrait_tag: None,
                ammo_icon_tag: None,
                ammo_remaining: 0,
                is_local_team: true,
                vitality: 100,
                max_vitality: 100,
                kills: 0,
                experience: 0,
                levels_survived: 0,
            },
        ])
        .expect("unnamed multi summary");
        assert_eq!(unnamed_multi.heading, "2 Thrall");
        assert_eq!(unnamed_multi.description, None);
    }

    #[test]
    fn status_body_font_tier_scales_by_bar_width() {
        assert_eq!(status_body_font_tier(640), StatusBodyFontTier::Small);
        assert_eq!(status_body_font_tier(1024), StatusBodyFontTier::Small);
        assert_eq!(status_body_font_tier(1025), StatusBodyFontTier::Medium);
        assert_eq!(status_body_font_tier(1280), StatusBodyFontTier::Medium);
        assert_eq!(status_body_font_tier(1281), StatusBodyFontTier::Large);
        assert_eq!(status_body_font_tier(1920), StatusBodyFontTier::Large);
    }

    #[test]
    fn mac_roman_encoding_preserves_smart_quotes_and_ellipsis() {
        let encoded = encode_mac_roman("“\u{2026}wood\u{2019}s\u{2026}”");
        assert_eq!(
            encoded,
            vec![0xd2, 0xc9, b'w', b'o', b'o', b'd', 0xd5, b's', 0xc9, 0xd3]
        );
    }

    #[test]
    fn hud_640x480_layout_matches_unit_set_map_bar_status_minimap_and_event_banner() {
        let defs = M3HudDialogDefs::default();
        let layout = M3HudLayout::compute((640, 480), &defs, 1.0);
        assert_eq!(layout.unit_set_bar.left, 112);
        assert_eq!(layout.unit_set_bar.top, 96);
        assert_eq!(layout.map_bar.left, 516);
        assert_eq!(layout.map_bar.top, 96);
        assert_eq!(layout.status_bar.top, 126);
        assert_eq!(layout.status_bar.width(), STATUS_BAR_BASE_WIDTH);
        assert_eq!(layout.status_bar.height(), STATUS_BAR_BASE_HEIGHT);
        assert_eq!(layout.minimap.left, 526);
        assert_eq!(layout.minimap.top, 126);
        assert_eq!(layout.minimap.width(), 96);
        assert_eq!(layout.minimap.height(), 96);
        assert_eq!(layout.event_banner_bar.left, 0);
        assert_eq!(layout.event_banner_bar.right, 640);
        assert_eq!(layout.event_banner_bar.top, 435);
        assert_eq!(layout.event_banner_bar.bottom, 455);
    }

    #[test]
    fn status_bar_and_event_banner_render_expected_regions() {
        let locale = TextLocale::from_stli_bytes(&[]);
        let full =
            render_status_bar_bitmap(None, None, None, None, &locale, "Defense", "Light", 100);
        let partial =
            render_status_bar_bitmap(None, None, None, None, &locale, "Defense", "Light", 70);
        assert_eq!(full.width, STATUS_BAR_BASE_WIDTH);
        assert_eq!(full.height, STATUS_BAR_BASE_HEIGHT);
        let row = (30 * full.width) as usize;
        assert_eq!(full.pixels[row + 280], STATUS_BAR_FILL_ARGB);
        assert_eq!(partial.pixels[row + 280], STATUS_BAR_FILL_ARGB);
        assert_eq!(
            full.pixels[(22 * full.width + 100) as usize],
            0x0000_0000,
            "gap between plig header and vitality row must remain transparent"
        );
        assert_eq!(
            full.pixels[(40 * full.width + 100) as usize],
            0x0000_0000,
            "gap between vitality row and plig footer must remain transparent"
        );

        let banner = render_event_banner_bitmap(640, 20, None, &locale, "Casualty.");
        assert_eq!(banner.width, 640);
        assert_eq!(banner.height, 20);
        assert_eq!(banner.pixels[0], 0xff00_0000);
    }

    #[test]
    fn subtitle_tracker_holds_fades_and_expires() {
        let mut tracker = M3SubtitleTracker::default();
        assert_eq!(tracker.current(0), None);

        tracker.push(
            100,
            "The time for running is over. We must make our stand here.",
        );
        assert_eq!(
            tracker.current(100),
            Some((
                "The time for running is over. We must make our stand here.",
                255
            ))
        );
        assert_eq!(
            tracker.current(100 + M3_SUBTITLE_HOLD_TICKS),
            Some((
                "The time for running is over. We must make our stand here.",
                255
            ))
        );

        let mid_fade = tracker
            .current(100 + M3_SUBTITLE_HOLD_TICKS + M3_SUBTITLE_FADE_TICKS / 2)
            .expect("still visible mid-fade");
        assert_eq!(
            mid_fade.0,
            "The time for running is over. We must make our stand here."
        );
        assert!(mid_fade.1 > 0 && mid_fade.1 < 255);

        let last_visible = tracker
            .current(100 + M3_SUBTITLE_TOTAL_TICKS - 1)
            .expect("visible on final fade tick");
        assert!(last_visible.1 > 0 && last_visible.1 < mid_fade.1);

        assert_eq!(tracker.current(100 + M3_SUBTITLE_TOTAL_TICKS), None);
        assert_eq!(tracker.current(1000), None);
    }

    #[test]
    fn subtitle_tracker_replaces_on_new_nonempty_line_and_ignores_empty() {
        let mut tracker = M3SubtitleTracker::default();
        tracker.push(10, "First line");
        tracker.push(50, "");
        assert_eq!(tracker.current(50), Some(("First line", 255)));

        tracker.push(80, "Second line");
        assert_eq!(tracker.current(120), Some(("Second line", 255)));
        assert_eq!(tracker.current(80 + M3_SUBTITLE_TOTAL_TICKS), None);

        tracker.push(200, "Third line");
        tracker.clear();
        assert_eq!(tracker.current(200), None);
    }

    #[test]
    fn ui_scale_preserves_native_640x480_and_scales_1080p_and_4k_hit_testing() {
        use crate::ui_scale::UiScaleMode;

        let defs = M3HudDialogDefs::default();

        for mode in [UiScaleMode::Native, UiScaleMode::Zoom(200)] {
            let ui = UiScale::new(mode, 640, 480);
            assert!(!ui.is_scaled(), "640x480 must remain 1:1 native ({mode:?})");
            assert_eq!(ui.logical, (640, 480));
            assert_eq!(ui.factor, 1.0);
            let layout = M3HudLayout::compute_for_ui(ui, &defs, 1.0);
            assert_eq!(layout, M3HudLayout::compute((640, 480), &defs, 1.0));
        }

        let cases = [
            ((1920, 1080), UiScaleMode::Native, (1920, 1080), false),
            ((1920, 1080), UiScaleMode::Zoom(150), (1280, 720), true),
            ((1920, 1080), UiScaleMode::Zoom(200), (960, 540), true),
            ((3840, 2160), UiScaleMode::Zoom(200), (1920, 1080), true),
            ((3840, 2160), UiScaleMode::Zoom(300), (1280, 720), true),
            ((3840, 2160), UiScaleMode::Lines768, (1365, 768), true),
        ];

        for ((w, h), mode, expected_logical, expected_scaled) in cases {
            let ui = UiScale::new(mode, w, h);
            assert_eq!(ui.logical, expected_logical, "{w}x{h} {mode:?}");
            assert_eq!(ui.is_scaled(), expected_scaled, "{w}x{h} {mode:?}");

            let layout = M3HudLayout::compute_for_ui(ui, &defs, 1.0);
            assert_eq!(layout.scale, 1.0, "{w}x{h} {mode:?}");
            assert_eq!(layout.top_bar.right, expected_logical.0 as i32);
            assert_eq!(layout.bottom_bar.bottom, expected_logical.1 as i32);

            let (sx, sy) = ui.axis_factors();
            let center_win = |r: Rect| -> (f32, f32) {
                let cx = f64::from(r.left + r.right) * 0.5;
                let cy = f64::from(r.top + r.bottom) * 0.5;
                ((cx * sx) as f32, (cy * sy) as f32)
            };

            let (px, py) = center_win(layout.pause_button);
            assert_eq!(
                layout.hit_test_window(px, py, ui, true, true, 128, 128),
                M3HudAction::TogglePause,
                "pause {w}x{h} {mode:?}"
            );

            let (hx, hy) = center_win(layout.hints_button);
            assert_eq!(
                layout.hit_test_window(hx, hy, ui, true, true, 128, 128),
                M3HudAction::ToggleHints,
                "hints {w}x{h} {mode:?}"
            );

            let (ux, uy) = center_win(layout.unit_set_buttons[3]);
            assert_eq!(
                layout.hit_test_window(ux, uy, ui, true, true, 128, 128),
                M3HudAction::UnitSetButton(3),
                "unit set {w}x{h} {mode:?}"
            );

            let (stx, sty) = center_win(layout.map_buttons[4]);
            assert_eq!(
                layout.hit_test_window(stx, sty, ui, true, true, 128, 128),
                M3HudAction::ToggleStatusBar,
                "status toggle {w}x{h} {mode:?}"
            );

            let (sbx, sby) = center_win(layout.status_bar);
            assert_eq!(
                layout.hit_test_window(sbx, sby, ui, true, true, 128, 128),
                M3HudAction::Consumed,
                "status bar {w}x{h} {mode:?}"
            );

            let (mmx, mmy) = center_win(layout.minimap);
            match layout.hit_test_window(mmx, mmy, ui, true, true, 128, 128) {
                M3HudAction::MinimapJump { cell_x, cell_y } => {
                    assert!((cell_x - 64.0).abs() < 2.0, "{w}x{h} {mode:?}");
                    assert!((cell_y - 64.0).abs() < 2.0, "{w}x{h} {mode:?}");
                }
                other => panic!("expected MinimapJump at {w}x{h} {mode:?}, got {other:?}"),
            }

            let (bx, by) = center_win(layout.bottom_buttons[5]);
            assert_eq!(
                layout.hit_test_window(bx, by, ui, true, true, 128, 128),
                M3HudAction::BottomCommand(5),
                "bottom cmd {w}x{h} {mode:?}"
            );

            assert_eq!(
                layout.hit_test_window(w as f32 * 0.5, h as f32 * 0.5, ui, true, true, 128, 128),
                M3HudAction::None,
                "world center {w}x{h} {mode:?}"
            );
        }
    }

    #[test]
    fn fps_frame_rect_clears_minimap_map_bar_and_status_bar() {
        let defs = M3HudDialogDefs::default();
        for &(w, h) in &[(640u32, 480u32), (1280, 720), (1920, 1080)] {
            let layout = M3HudLayout::compute((w, h), &defs, 1.0);
            let with_mm = fps_frame_rect(&layout, Some(layout.minimap.bottom));
            assert!(with_mm.top > layout.minimap.bottom);
            assert_eq!(with_mm.right, layout.minimap.right);
            assert!(with_mm.top < layout.subtitle_bar.top);

            let without_mm = fps_frame_rect(&layout, None);
            assert!(without_mm.top > layout.map_bar.bottom);
            assert_eq!(without_mm.right, layout.minimap.right);
            assert!(without_mm.top < with_mm.top);
        }
    }

    #[test]
    fn scrolling_minimap_view_clamps_to_edges_and_round_trips_clicks() {
        let defs = M3HudDialogDefs::default();
        for &(w, h) in &[(640u32, 480u32), (1280, 720), (1920, 1080)] {
            let ui = UiScale::new(crate::ui_scale::UiScaleMode::Native, w, h);
            let layout = M3HudLayout::compute_for_ui(ui, &defs, 1.0);
            let center_view = MinimapView::compute_explored(
                &layout,
                ui,
                true,
                (256, 256),
                (128, 128),
                (64, 64),
                (0, 0),
            );
            assert!(center_view.rect.left >= 0);
            assert!(center_view.rect.right <= w as i32);
            assert_eq!(center_view.rect.right, layout.minimap.right);
            assert_eq!(center_view.src, [0, 0, 128, 128]);
            assert!((center_view.u0 - 0.25).abs() < 1e-6);
            assert!((center_view.v0 - 0.25).abs() < 1e-6);

            let (px, py) = center_view.cell_to_px(128.0, 128.0, 256, 256);
            let (rx, ry) = center_view
                .px_to_cell(px as f32, py as f32, 256, 256)
                .expect("center pixel maps back to cell");
            assert!((rx - 128.0).abs() < 2.5, "{w}x{h} rx={rx}");
            assert!((ry - 128.0).abs() < 2.5, "{w}x{h} ry={ry}");

            let tl_view = MinimapView::compute_explored(
                &layout,
                ui,
                true,
                (256, 256),
                (128, 128),
                (-10, -10),
                (0, 0),
            );
            assert_eq!(tl_view.u0, 0.0);
            assert_eq!(tl_view.v0, 0.0);

            let br_view = MinimapView::compute_explored(
                &layout,
                ui,
                true,
                (256, 256),
                (128, 128),
                (200, 200),
                (0, 0),
            );
            assert!((br_view.u0 - 0.5).abs() < 1e-6);
            assert!((br_view.v0 - 0.5).abs() < 1e-6);

            let full_view = MinimapView::full(layout.minimap, (160, 160));
            assert_eq!(full_view.rect, layout.minimap);
            assert_eq!(full_view.src, [0, 0, 160, 160]);
        }
    }

    #[test]
    fn minimap_pen_and_eraser_hit_test_strokes_and_scrolling_projection() {
        let defs = M3HudDialogDefs::default();
        let ui = UiScale::new(crate::ui_scale::UiScaleMode::Native, 1280, 960);
        let layout = M3HudLayout::compute_for_ui(ui, &defs, 1.0);

        let pencil = layout.map_buttons[1];
        let eraser = layout.map_buttons[2];
        assert_eq!(
            layout.hit_test_with_minimap(
                (pencil.left + pencil.right) as f32 * 0.5,
                (pencil.top + pencil.bottom) as f32 * 0.5,
                true,
                true,
                false,
                128,
                128,
                None,
            ),
            M3HudAction::ToggleMinimapPen
        );
        assert_eq!(
            layout.hit_test_with_minimap(
                (eraser.left + eraser.right) as f32 * 0.5,
                (eraser.top + eraser.bottom) as f32 * 0.5,
                true,
                true,
                false,
                128,
                128,
                None,
            ),
            M3HudAction::ClearMinimapDrawings
        );

        let full_view = MinimapView::full(layout.minimap, (160, 160));
        let scroll_view = MinimapView::compute_explored(
            &layout,
            ui,
            true,
            (256, 256),
            (128, 128),
            (64, 64),
            (0, 0),
        );
        for (view, cw, ch) in [(full_view, 128u16, 128u16), (scroll_view, 256u16, 256u16)] {
            let cx = (view.rect.left + view.rect.right) as f32 * 0.5;
            let cy = (view.rect.top + view.rect.bottom) as f32 * 0.5;
            let (cell_x, cell_y) = view.px_to_cell(cx, cy, cw, ch).expect("center cell");
            let (px, py) = view.cell_to_px(cell_x, cell_y, cw, ch);
            assert!((px as f32 - cx).abs() <= 2.0);
            assert!((py as f32 - cy).abs() <= 2.0);
        }

        let mut state = M3HudState::default();
        state.begin_minimap_stroke(20.0, 30.0);
        state.extend_minimap_stroke(20.01, 30.01);
        assert_eq!(state.minimap_strokes[0].len(), 1);
        state.extend_minimap_stroke(25.0, 35.0);
        assert_eq!(state.minimap_strokes[0].len(), 2);

        for i in 0..(MAX_MINIMAP_STROKE_POINTS + 50) {
            state.extend_minimap_stroke(30.0 + i as f32, 40.0);
        }
        let total_pts: usize = state.minimap_strokes.iter().map(Vec::len).sum();
        assert_eq!(total_pts, MAX_MINIMAP_STROKE_POINTS);

        state.clear_minimap_strokes();
        assert!(state.minimap_strokes.is_empty());
    }

    #[test]
    fn dirty_keys_borrowed_matches_without_allocating() {
        let summary = M3SelectedUnitSummary {
            heading: "Warrior".to_owned(),
            details: "Veteran".to_owned(),
            description: Some("Frontline infantry".to_owned()),
            total_kills: 3,
            experience: 3,
            levels_survived: 1,
            is_veteran: true,
            portrait_tag: Some(FourCC(*b"upic")),
            single_selection: true,
            ammo_icon: None,
        };
        let titles = vec!["Mission One".to_owned()];
        let top = TopBarKey {
            width: 640,
            title_lines: titles.clone(),
            selected_summary: Some(summary.clone()),
            pause_hovered: false,
            pause_pressed: false,
            hints_hovered: true,
            hints_pressed: false,
            history_hovered: false,
            history_pressed: false,
            paused: false,
            hints_open: false,
            dialogue_history_open: false,
            inventory_open: false,
            carried_artifact_text: None,
        };
        assert!(top.matches(
            640,
            &titles,
            Some(&summary),
            false,
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            false,
            None,
        ));
        assert!(!top.matches(
            641,
            &titles,
            Some(&summary),
            false,
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            false,
            None,
        ));
        assert!(!top.matches(
            640, &titles, None, false, false, true, false, false, false, false, false, false,
            false, None,
        ));
        assert!(!top.matches(
            640,
            &["Other".to_owned()],
            Some(&summary),
            false,
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            false,
            None,
        ));
        assert!(!top.matches(
            640,
            &titles,
            Some(&summary),
            false,
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            true,
            None,
        ));
        assert!(!top.matches(
            640,
            &titles,
            Some(&summary),
            false,
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            false,
            Some("Artifact: Tain"),
        ));
        assert!(!top.matches(
            640,
            &titles,
            Some(&summary),
            false,
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            true,
            false,
            None,
        ));

        let status = StatusBarKey {
            mission_title: "Mission One".to_owned(),
            team_name: "Light".to_owned(),
            team_vitality_pct: 85,
        };
        assert!(status.matches("Mission One", "Light", 85));
        assert!(!status.matches("Mission Two", "Light", 85));
        assert!(!status.matches("Mission One", "Dark", 85));
        assert!(!status.matches("Mission One", "Light", 84));

        let sub = SubtitleKey {
            width: 400,
            height: 48,
            text: "Forward!".to_owned(),
        };
        assert!(sub.matches(400, 48, "Forward!"));
        assert!(!sub.matches(401, 48, "Forward!"));
        assert!(!sub.matches(400, 49, "Forward!"));
        assert!(!sub.matches(400, 48, "Retreat!"));
    }

    #[test]
    fn rasterize_minimap_line_and_rect_clip_and_draw_1px_and_2px() {
        let w = 16i32;
        let h = 16i32;
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        let clip = Rect::new(10, 10, 10 + h, 10 + w);
        let drew = rasterize_minimap_line(
            &mut rgba,
            w,
            h,
            (10, 10),
            (12, 12),
            (20, 12),
            [255, 255, 255],
            230,
            clip,
            1,
        );
        assert!(drew);
        let lit_1px = rgba.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count();
        assert_eq!(lit_1px, 9);

        rgba.fill(0);
        let drew2 = rasterize_minimap_line(
            &mut rgba,
            w,
            h,
            (10, 10),
            (12, 14),
            (16, 14),
            [245, 32, 32],
            235,
            clip,
            2,
        );
        assert!(drew2);
        let lit_2px = rgba.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count();
        assert_eq!(lit_2px, 12);
    }

    #[test]
    fn load_overhead_map_rgba_rejects_truncated_fallback_landscape() {
        let short = [0u8; 16];
        assert!(resample_fallback_overhead_rgba(256, 256, &short).is_none());
        assert!(resample_fallback_overhead_rgba(u32::MAX, u32::MAX, &short).is_none());
        assert!(resample_fallback_overhead_rgba(0, 256, &short).is_none());
    }

    #[test]
    fn popup_tracker_holds_fades_and_expires() {
        let mut tracker = M3PopupTracker::default();
        assert_eq!(tracker.current(0), None);
        tracker.push(
            100,
            "Game Speed",
            Some("Double".to_owned()),
            M3_POPUP_SPEED_HOLD_TICKS,
        );
        let held = tracker.current(100).expect("active at start");
        assert_eq!(held.title, "Game Speed");
        assert_eq!(held.value.as_deref(), Some("Double"));
        assert_eq!(held.text_alpha, 255);
        assert_eq!(held.band_alpha, 127);

        let end_hold = tracker
            .current(100 + M3_POPUP_SPEED_HOLD_TICKS)
            .expect("still held at hold boundary");
        assert_eq!(end_hold.text_alpha, 255);
        assert_eq!(end_hold.band_alpha, 127);

        let mut prev_text = end_hold.text_alpha;
        let mut prev_band = end_hold.band_alpha;
        for step in 1..M3_POPUP_FADE_TICKS {
            let fading = tracker
                .current(100 + M3_POPUP_SPEED_HOLD_TICKS + step)
                .expect("visible during fade");
            assert!(fading.text_alpha < prev_text);
            assert!(fading.band_alpha < prev_band);
            prev_text = fading.text_alpha;
            prev_band = fading.band_alpha;
        }
        assert_eq!(
            tracker.current(100 + M3_POPUP_SPEED_HOLD_TICKS + M3_POPUP_FADE_TICKS),
            None
        );

        tracker.push(200, "", None, M3_POPUP_SPEED_HOLD_TICKS);
        assert_eq!(tracker.current(200), None);
        tracker.push(200, "GAME PAUSED", None, M3_POPUP_ACTION_HOLD_TICKS);
        assert!(tracker.current(200).is_some());
        tracker.clear();
        assert_eq!(tracker.current(200), None);
    }

    #[test]
    fn top_bar_experience_icons_match_thresholds_order_and_veteran_cap() {
        assert_eq!(top_bar_experience_icon_sequences(0, 0), Vec::<i32>::new());
        assert_eq!(
            top_bar_experience_icon_sequences(1, 0),
            vec![SEQ_ICON_SWORD1]
        );
        assert_eq!(
            top_bar_experience_icon_sequences(4, 0),
            vec![
                SEQ_ICON_SWORD1,
                SEQ_ICON_SWORD1,
                SEQ_ICON_SWORD1,
                SEQ_ICON_SWORD1,
            ]
        );
        assert_eq!(
            top_bar_experience_icon_sequences(5, 0),
            vec![SEQ_ICON_SHIELD1]
        );
        assert_eq!(
            top_bar_experience_icon_sequences(6, 0),
            vec![SEQ_ICON_SHIELD1, SEQ_ICON_SWORD1]
        );
        assert_eq!(
            top_bar_experience_icon_sequences(25, 0),
            vec![SEQ_ICON_CROWN]
        );
        assert_eq!(
            top_bar_experience_icon_sequences(100, 0),
            vec![SEQ_ICON_COMET]
        );
        assert_eq!(
            top_bar_experience_icon_sequences(0, 1),
            vec![SEQ_ICON_VETERAN]
        );
        assert_eq!(
            top_bar_experience_icon_sequences(0, 5),
            vec![SEQ_ICON_VETERAN]
        );
        assert_eq!(
            top_bar_experience_icon_sequences(131, 3),
            vec![
                SEQ_ICON_VETERAN,
                SEQ_ICON_COMET,
                SEQ_ICON_CROWN,
                SEQ_ICON_SHIELD1,
                SEQ_ICON_SWORD1,
            ]
        );
        assert_eq!(
            top_bar_experience_icon_sequences(127, 7),
            vec![
                SEQ_ICON_VETERAN,
                SEQ_ICON_COMET,
                SEQ_ICON_CROWN,
                SEQ_ICON_SWORD1,
                SEQ_ICON_SWORD1,
            ]
        );
        let capped = top_bar_experience_icon_sequences(99, 2);
        assert_eq!(capped.len(), MAX_TOP_BAR_ICONS);
        assert_eq!(
            capped,
            vec![
                SEQ_ICON_VETERAN,
                SEQ_ICON_CROWN,
                SEQ_ICON_CROWN,
                SEQ_ICON_CROWN,
                SEQ_ICON_SHIELD1,
                SEQ_ICON_SHIELD1,
                SEQ_ICON_SHIELD1,
                SEQ_ICON_SHIELD1,
                SEQ_ICON_SWORD1,
                SEQ_ICON_SWORD1,
                SEQ_ICON_SWORD1,
                SEQ_ICON_SWORD1,
            ]
        );
    }

    #[test]
    fn veteran_status_requires_levels_survived_not_kill_count() {
        let fresh_five = format_selected_unit_summary(&[M3SelectedUnitInfo {
            singular_name: "Berserk",
            plural_name: "Berserks",
            individual_name: Some("Bryn"),
            flavor: None,
            portrait_tag: None,
            ammo_icon_tag: None,
            ammo_remaining: 0,
            is_local_team: true,
            vitality: 100,
            max_vitality: 100,
            kills: 5,
            experience: 5,
            levels_survived: 0,
        }])
        .expect("fresh summary");
        assert!(!fresh_five.is_veteran);
        assert_eq!(fresh_five.experience, 5);
        assert_eq!(fresh_five.levels_survived, 0);

        let vet_zero = format_selected_unit_summary(&[M3SelectedUnitInfo {
            singular_name: "Heron Guard",
            plural_name: "Heron Guards",
            individual_name: Some("Alden"),
            flavor: None,
            portrait_tag: None,
            ammo_icon_tag: None,
            ammo_remaining: 0,
            is_local_team: true,
            vitality: 100,
            max_vitality: 100,
            kills: 0,
            experience: 0,
            levels_survived: 1,
        }])
        .expect("vet summary");
        assert!(vet_zero.is_veteran);
        assert_eq!(vet_zero.experience, 0);
        assert_eq!(vet_zero.levels_survived, 1);

        let carried_vet = format_selected_unit_summary(&[M3SelectedUnitInfo {
            singular_name: "Dwarf",
            plural_name: "Dwarves",
            individual_name: Some("Bram"),
            flavor: None,
            portrait_tag: None,
            ammo_icon_tag: None,
            ammo_remaining: 0,
            is_local_team: true,
            vitality: 100,
            max_vitality: 100,
            kills: 0,
            experience: 15,
            levels_survived: 2,
        }])
        .expect("carried vet summary");
        assert!(carried_vet.is_veteran);
        assert_eq!(carried_vet.total_kills, 0);
        assert_eq!(carried_vet.experience, 15);
        assert_eq!(carried_vet.levels_survived, 2);
    }

    #[test]
    fn subtitle_tracker_accumulates_deduplicated_bounded_dialogue_history() {
        let mut tracker = M3SubtitleTracker::default();
        assert!(tracker.history().is_empty());

        tracker.push(10, "The devils! They are coming!");
        tracker.push(15, "   ");
        tracker.push(20, "The devils! They are coming!");
        tracker.push(40, "Anyone who can hold a sword, gather to the Shrine!");
        tracker.push(
            80,
            "The time for running is over. We must make our stand here.",
        );
        tracker.push(120, "The devils! They are coming!");

        assert_eq!(
            tracker.history(),
            &[
                "The devils! They are coming!".to_owned(),
                "Anyone who can hold a sword, gather to the Shrine!".to_owned(),
                "The time for running is over. We must make our stand here.".to_owned(),
                "The devils! They are coming!".to_owned(),
            ]
        );

        let mut capped = M3SubtitleTracker::default();
        for i in 0..(M3_DIALOGUE_HISTORY_MAX + 25) {
            capped.push(i as u32, format!("Line {i}"));
        }
        assert_eq!(capped.history().len(), M3_DIALOGUE_HISTORY_MAX);
        assert_eq!(
            capped.history().first().map(String::as_str),
            Some("Line 25")
        );
        assert_eq!(
            capped.history().last().map(String::as_str),
            Some("Line 224")
        );
    }

    #[test]
    fn dialogue_history_hit_test_toggles_scrolls_and_consumes_panel_clicks() {
        let defs = M3HudDialogDefs::default();
        for &(w, h) in &[(640u32, 480u32), (1024, 768), (1280, 720), (1920, 1080)] {
            let layout = M3HudLayout::compute((w, h), &defs, 1.0);
            let tx = (layout.history_toggle_button.left + layout.history_toggle_button.right)
                as f32
                * 0.5;
            let ty = (layout.history_toggle_button.top + layout.history_toggle_button.bottom)
                as f32
                * 0.5;
            assert_eq!(
                layout.hit_test_with_history(tx, ty, true, false, false, 128, 128),
                M3HudAction::ToggleDialogueHistory,
                "{w}x{h}: clicking top bar up-arrow must toggle dialogue history"
            );

            let panel = layout.dialogue_history_panel_rect(false, true);
            assert!(panel.top >= layout.unit_set_bar.bottom);
            assert!(panel.bottom <= layout.subtitle_bar.top);
            assert!(panel.right <= layout.minimap.left);

            let panel_with_sb = layout.dialogue_history_panel_rect(true, true);
            assert!(
                panel_with_sb.top >= layout.status_bar.bottom,
                "{w}x{h}: panel must clear status bar when status bar is visible"
            );

            let px = (panel.left + panel.right) as f32 * 0.5;
            let py = (panel.top + panel.bottom) as f32 * 0.5;
            assert_eq!(
                layout.hit_test_with_history(px, py, true, false, false, 128, 128),
                M3HudAction::None,
                "{w}x{h}: clicks in panel area pass through when collapsed"
            );
            assert_eq!(
                layout.hit_test_with_history(px, py, true, false, true, 128, 128),
                M3HudAction::Consumed,
                "{w}x{h}: clicks inside open panel must be consumed"
            );

            let (up_btn, down_btn) =
                M3HudLayout::dialogue_history_scroll_buttons(panel, layout.scale);
            let ux = (up_btn.left + up_btn.right) as f32 * 0.5;
            let uy = (up_btn.top + up_btn.bottom) as f32 * 0.5;
            let dx = (down_btn.left + down_btn.right) as f32 * 0.5;
            let dy = (down_btn.top + down_btn.bottom) as f32 * 0.5;
            assert_eq!(
                layout.hit_test_with_history(ux, uy, true, false, true, 128, 128),
                M3HudAction::ScrollDialogueHistory(1)
            );
            assert_eq!(
                layout.hit_test_with_history(dx, dy, true, false, true, 128, 128),
                M3HudAction::ScrollDialogueHistory(-1)
            );
        }
    }
}
