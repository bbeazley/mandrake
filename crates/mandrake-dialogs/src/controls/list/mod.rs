mod payload;
mod render;
mod scrollbar;

use std::collections::VecDeque;
use std::sync::Arc;

use mandrake_session::UiKey;
use mandrake_tag::font::{self, Bitmap32, FontFamily, RgbColor};
use mandrake_tag::{DialogItem, Rect};
use mandrake_view::interface_bitmap::InterfaceArt;

use self::payload::ListPayload;
pub(in crate::controls) use self::render::{fill_rect, frame_rect, inset};
use self::scrollbar::BAR_WIDTH;
use super::game_list;
use super::lobby_rows;
use super::mpll;
use super::{Click, ControlProc, DrawContext, ItemState, Key};
use crate::resources::{BAIE, Resources};

pub mod list_flags {
    pub const SCROLLABLE: u16 = 0x01;
    pub const FOCUSABLE: u16 = 0x02;
    pub const KEEP_SELECTION: u16 = 0x08;
    pub const FRAME: u16 = 0x20;
    pub const TILED_TRACK: u16 = 0x40;
    pub const TOGGLE: u16 = 0x80;
    pub const FOCUS_RING: u16 = 0x100;
    pub const SELECT_DISABLED: u16 = 0x400;
    pub const ROW_STYLE: u16 = 0x800;
    pub const NO_ROW_CLICKS: u16 = 0x1000;
    pub const CLICK_UNSELECTS: u16 = 0x4000;
    pub const NO_SCROLLBAR: u16 = 0x8000;
}
use list_flags as lf;

const STRING_ROW_MARGIN: i32 = 0x14;
const GUTTER_ACROSS: i32 = 1;
const GUTTER_DOWN: i32 = 2;
const PAGE_PART: i32 = 4;
const TYPE_AHEAD_TICKS: u64 = 30;
const PLUGIN_NAME_BYTES: usize = 31;
const MARK_OPEN: u8 = 0xc3;
const MARK_LOCKED: u8 = 0xa5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Plain,
    Strings,
    Entries,
    Plugins,
    Tags,
    Players,
    Buddies,
    Order,
    Games,
    Chat,
    Carnage,
    MissingPlugins,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Track {
    None,
    ArrowUp,
    ArrowDown,
    Thumb,
    PageUp,
    PageDown,
    Unselected,
    Row,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EntryLook {
    pub listed: bool,
    pub order: i16,
}

#[derive(Debug, Clone)]
struct Row {
    name: Vec<u8>,
    text: Vec<u8>,
    value: i32,
    look: EntryLook,
    top: i32,
    height: i32,
    selected: bool,
    enabled: bool,
    visible: bool,
}

pub struct List {
    kind: Kind,
    bounds: Rect,
    flags: u16,
    rows: Vec<Row>,
    first: usize,
    within: i32,
    tracking: Track,
    grab: i32,
    gutters: (i32, i32),
    payload: ListPayload,
    last_row: Option<usize>,
    double_click_item: Option<i16>,
    line_height: i32,
    player_name_padding: i32,
    locale: std::sync::Arc<font::TextLocale>,
    family: Option<Arc<FontFamily>>,
    baie: Option<Arc<InterfaceArt>>,
    colors: [RgbColor; 10],
    no_shadow: bool,
    typed: Vec<u8>,
    typed_tick: u64,
    wants_focus: bool,
    press_request: Option<i16>,
}

fn starts_with_fuzzy(name: &[u8], typed: &[u8]) -> bool {
    let skip = |s: &[u8]| {
        s.iter()
            .position(|&c| !(1..=0x20).contains(&c))
            .unwrap_or(s.len())
    };
    let name = &name[skip(name)..];
    let typed = &typed[typed.iter().position(|&c| c > 0x20).unwrap_or(typed.len())..];
    let mut at = 0;
    for &want in typed {
        while name.get(at) == Some(&b'|') && name.get(at + 1).is_some_and(|&c| c != b'\r') {
            at += 2;
        }
        if !name.get(at).is_some_and(|c| c.eq_ignore_ascii_case(&want)) {
            return false;
        }
        at += 1;
    }
    true
}

impl List {
    pub fn new(item: &DialogItem, res: &mut Resources) -> Self {
        let kind = match &item.kind.0 {
            b"slst" | b"roli" => Kind::Strings,
            b"lstm" => Kind::Entries,
            b"lstp" => Kind::Plugins,
            b"lstg" => Kind::Tags,
            b"plli" | b"plig" => Kind::Players,
            b"pbli" => Kind::Buddies,
            b"poli" => Kind::Order,
            b"gaml" => Kind::Games,
            b"chat" => Kind::Chat,
            b"cstt" => Kind::Carnage,
            b"mpll" => Kind::MissingPlugins,
            _ => Kind::Plain,
        };
        let flags = match kind {
            Kind::Plain => lf::FOCUSABLE,
            Kind::Strings | Kind::Entries | Kind::Plugins => {
                lf::FOCUSABLE | lf::KEEP_SELECTION | lf::FRAME | lf::TILED_TRACK
            }
            Kind::Tags => lf::FOCUSABLE | lf::FRAME | lf::TILED_TRACK,
            Kind::Players | Kind::Buddies | Kind::Order | Kind::Games => {
                lf::TILED_TRACK | lf::CLICK_UNSELECTS | lf::SELECT_DISABLED
            }
            Kind::Carnage => lf::TILED_TRACK,
            Kind::Chat => lf::TILED_TRACK,
            Kind::MissingPlugins => lf::FRAME | lf::TILED_TRACK | lf::SELECT_DISABLED,
        };
        let family = res.font(0).cloned();
        let plain_line_height = family
            .as_ref()
            .map_or(0, |f| f.font(font::STYLE_PLAIN).line_height());
        let (payload, line_height, gutters) = match kind {
            Kind::Carnage => (ListPayload::Carnage(None), 0x15, (2, 2)),
            Kind::Players | Kind::Buddies | Kind::Order => (
                ListPayload::Players {
                    rows: Vec::new(),
                    nepi: None,
                    last_refresh_tick: None,
                    refresh_needed: false,
                },
                0x15,
                (2, 2),
            ),
            Kind::Games => {
                let negi = res.art(mandrake_common::FourCC(*b"negi"));
                let height = game_list::row_height(negi.as_ref());
                (
                    ListPayload::Games {
                        rows: Vec::new(),
                        negi,
                        last_countdown_tick: None,
                    },
                    height,
                    (2, 2),
                )
            }
            Kind::Chat => (
                ListPayload::Chat {
                    rows: VecDeque::new(),
                    base: 0,
                },
                plain_line_height + 2,
                (1, 4),
            ),
            Kind::MissingPlugins => {
                let sba = res.art(mandrake_common::FourCC(*b"!sba"));
                let height = mpll::line_height(sba.as_ref());
                (
                    ListPayload::MissingPlugins {
                        rows: Vec::new(),
                        url_click: None,
                        sba,
                    },
                    height,
                    (2, 2),
                )
            }
            _ => (
                ListPayload::None,
                plain_line_height,
                (GUTTER_ACROSS, GUTTER_DOWN),
            ),
        };
        Self {
            kind,
            gutters,
            payload,
            bounds: item.rect,
            flags,
            rows: Vec::new(),
            first: 0,
            within: 0,
            tracking: Track::None,
            grab: 0,
            last_row: None,
            double_click_item: None,
            line_height,
            player_name_padding: 0,
            locale: std::sync::Arc::new(res.locale().clone()),
            family,
            baie: res.art(BAIE),
            colors: std::array::from_fn(|i| res.dialog_color(i as i32)),
            no_shadow: false,
            typed: Vec::new(),
            typed_tick: 0,
            wants_focus: false,
            press_request: None,
        }
    }

    pub fn set_flag(&mut self, flag: u16, on: bool) {
        let prev = self.flags;
        if on {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
        if (prev ^ self.flags) & lf::ROW_STYLE != 0 {
            self.recompute_row_heights();
        }
    }

    fn font_line_height(&self) -> i32 {
        self.family
            .as_ref()
            .map_or(0, |f| f.font(font::STYLE_PLAIN).line_height())
    }

    fn player_row_height(&self) -> i32 {
        let lh = self.font_line_height();
        if self.player_name_padding == 0 && lh <= lobby_rows::ICON_HEIGHT {
            0x15
        } else {
            (lh + 2 * self.player_name_padding).max(lobby_rows::ICON_HEIGHT) + 4
        }
    }

    fn recompute_row_heights(&mut self) {
        let lh = self.font_line_height();
        self.line_height = match self.kind {
            Kind::Players | Kind::Buddies | Kind::Order => self.player_row_height(),
            Kind::Games => {
                let negi = match &self.payload {
                    ListPayload::Games { negi, .. } => negi.as_ref(),
                    _ => None,
                };
                game_list::row_height_for_font(negi, lh)
            }
            Kind::Chat => {
                if lh > 0 {
                    lh + 2
                } else {
                    self.line_height
                }
            }
            Kind::Carnage => 0x15,
            Kind::MissingPlugins => {
                let sba = match &self.payload {
                    ListPayload::MissingPlugins { sba, .. } => sba.as_ref(),
                    _ => None,
                };
                mpll::line_height(sba)
            }
            _ => {
                if lh > 0 {
                    lh
                } else {
                    self.line_height
                }
            }
        };
        if self.kind == Kind::Strings {
            for i in 0..self.rows.len() {
                let h = self.string_row_height(&self.rows[i].name);
                self.rows[i].height = h;
            }
        } else {
            for row in &mut self.rows {
                row.height = self.line_height;
            }
        }
        self.layout();
    }

    pub fn set_player_name_padding(&mut self, padding: i32) {
        self.player_name_padding = padding.max(0);
        if matches!(self.kind, Kind::Players | Kind::Buddies | Kind::Order) {
            self.recompute_row_heights();
        }
    }

    pub const fn player_name_padding(&self) -> i32 {
        self.player_name_padding
    }

    pub const fn line_height(&self) -> i32 {
        self.line_height
    }

    pub fn set_font(&mut self, family: Option<Arc<FontFamily>>) {
        if let Some(f) = family {
            let lh = f.font(font::STYLE_PLAIN).line_height();
            self.family = Some(f);
            if lh > 0 {
                self.recompute_row_heights();
            }
        }
    }

    pub fn set_row_colors(
        &mut self,
        normal: RgbColor,
        disabled: RgbColor,
        selected_bg: RgbColor,
        selected_fg: RgbColor,
    ) {
        self.colors[3] = normal;
        self.colors[4] = disabled;
        self.colors[5] = normal;
        self.colors[6] = selected_bg;
        self.colors[7] = selected_fg;
    }

    pub fn set_no_shadow(&mut self, no_shadow: bool) {
        self.no_shadow = no_shadow;
    }

    pub const fn set_double_click_item(&mut self, item: i16) {
        self.double_click_item = Some(item);
    }

    fn row_at_point(&self, point: (i32, i32)) -> Option<(usize, i32, i32)> {
        let b = self.bounds;
        let bar = Rect::new(b.top, b.right - BAR_WIDTH, b.bottom, b.right);
        if self.rows.is_empty() || bar.contains(point.0, point.1) {
            return None;
        }
        let inner = inset(b, self.gutters.0, self.gutters.1);
        let x = point.0 - inner.left;
        let y = point.1 - inner.top + self.scroll();
        let width = inner.width() - BAR_WIDTH;
        self.rows
            .iter()
            .position(|r| {
                r.visible && (0..width).contains(&x) && (r.top..r.top + r.height).contains(&y)
            })
            .map(|row| (row, y - self.rows[row].top, width - x))
    }

    pub fn clear_selection(&mut self) {
        self.rows.iter_mut().for_each(|r| r.selected = false);
    }

    pub fn clear(&mut self) {
        self.rows.clear();
        if let ListPayload::Chat { rows, base } = &mut self.payload {
            rows.clear();
            *base = 0;
        }
        self.first = 0;
        self.within = 0;
        self.last_row = None;
        self.flags &= !lf::SCROLLABLE;
    }

    pub fn add_row(&mut self, name: &[u8], value: i32, enabled: bool) -> usize {
        let name = match self.kind {
            Kind::Plugins => &name[..name.len().min(PLUGIN_NAME_BYTES)],
            _ => name,
        };
        let height = match self.kind {
            Kind::Strings => self.string_row_height(name),
            _ => self.line_height,
        };
        let top = self
            .rows
            .last()
            .map_or(0, |r| r.top + if r.visible { r.height } else { 0 });
        self.rows.push(Row {
            name: name.to_vec(),
            text: name.to_vec(),
            value,
            look: EntryLook::default(),
            top,
            height,
            selected: false,
            enabled,
            visible: true,
        });
        if self.view_height() < top + height {
            self.flags |= lf::SCROLLABLE;
        } else {
            self.first = 0;
            self.within = 0;
            self.flags &= !lf::SCROLLABLE;
        }
        self.rows.len() - 1
    }

    fn string_row_height(&self, text: &[u8]) -> i32 {
        if self.flags & lf::ROW_STYLE == 0 {
            return self.line_height;
        }
        let Some(family) = &self.family else {
            return self.line_height;
        };
        let width = self.bounds.width() - STRING_ROW_MARGIN;
        let (mut at, mut lines, mut style) = (0, 1, font::STYLE_PLAIN);
        loop {
            let line = font::wrap_string(
                family,
                style,
                &text[at.min(text.len())..],
                width,
                font::TEXT_WRAP,
                &self.locale,
            );
            if line.end == font::LineEnd::End || line.count == 0 {
                break;
            }
            style = line.style;
            at += line.count;
            lines += 1;
        }
        let pitch = family.font(font::STYLE_PLAIN).line_pitch();
        self.line_height + (lines - 1) * pitch
    }

    pub fn add_entry(&mut self, name: &[u8], value: i32, enabled: bool, look: EntryLook) -> usize {
        let row = self.add_row(name, value, enabled);
        let mark = if enabled { MARK_OPEN } else { MARK_LOCKED };
        let r = &mut self.rows[row];
        r.look = look;
        r.text = [&[mark, b' '], name].concat();
        row
    }

    pub fn add_unmarked_entry(&mut self, name: &[u8], value: i32, look: EntryLook) -> usize {
        let row = self.add_row(name, value, true);
        self.rows[row].look = look;
        row
    }

    pub const fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub fn row_value(&self, row: usize) -> Option<i32> {
        self.rows.get(row).map(|r| r.value)
    }

    pub fn row_text(&self, row: usize) -> Option<&[u8]> {
        self.rows.get(row).map(|r| r.text.as_slice())
    }

    pub fn row_enabled(&self, row: usize) -> bool {
        self.rows.get(row).is_some_and(|r| r.enabled)
    }

    pub fn row_visible(&self, row: usize) -> bool {
        self.rows.get(row).is_some_and(|r| r.visible)
    }

    pub fn selected(&self) -> Option<usize> {
        self.rows.iter().position(|r| r.selected)
    }

    pub fn selected_value(&self) -> Option<i32> {
        self.selected().and_then(|row| self.row_value(row))
    }

    pub fn select(&mut self, row: usize) {
        if row < self.rows.len() {
            self.set_select(row);
        }
    }

    pub fn select_value(&mut self, value: i32) {
        if let Some(row) = self.rows.iter().position(|r| r.value == value) {
            self.select(row);
        }
    }

    pub fn show_selected(&mut self) {
        if let Some(row) = self.selected() {
            self.make_row_visible(row, true);
        }
    }

    pub fn remove_value(&mut self, value: i32) {
        if let Some(row) = self.rows.iter().position(|r| r.value == value) {
            self.rows.remove(row);
            self.last_row = None;
            self.layout();
            let (view, end) = (self.view_height(), self.content_end());
            self.set_scroll_clamped(self.scroll(), (end - view).max(0));
        }
    }

    pub fn set_row_enabled(&mut self, row: usize, enabled: bool) {
        if let Some(r) = self.rows.get_mut(row) {
            r.enabled = enabled;
        }
    }

    pub fn select_first_enabled(&mut self) {
        if let Some(row) = self.rows.iter().position(|r| r.enabled) {
            self.select(row);
        }
    }

    pub fn set_row_visible(&mut self, row: usize, visible: bool) {
        if let Some(r) = self.rows.get_mut(row) {
            r.visible = visible;
            self.layout();
            let (view, end) = (self.view_height(), self.content_end());
            if end > view {
                self.set_scroll_clamped(self.scroll(), end - view);
            }
        }
    }

    pub fn sort_by(&mut self, mut key: impl FnMut(i32) -> usize) {
        self.rows.sort_by_key(|r| key(r.value));
        self.layout();
    }

    const fn view_height(&self) -> i32 {
        self.bounds.height() - self.gutters.1 * 2
    }

    fn content_end(&self) -> i32 {
        self.rows.last().map_or(0, |r| r.top + r.height)
    }

    fn content_height(&self) -> i32 {
        self.rows
            .iter()
            .filter(|r| r.visible)
            .map(|r| r.height)
            .sum()
    }

    fn scroll(&self) -> i32 {
        self.rows.get(self.first).map_or(0, |r| r.top) + self.within
    }

    fn layout(&mut self) {
        let mut top = 0;
        for r in &mut self.rows {
            r.top = top;
            if r.visible {
                top += r.height;
            }
        }
        if self.view_height() < self.content_end() {
            self.flags |= lf::SCROLLABLE;
        } else {
            self.first = 0;
            self.within = 0;
            self.flags &= !lf::SCROLLABLE;
        }
    }

    fn set_scroll(&mut self, scroll: i32) {
        if let Some(row) = self
            .rows
            .iter()
            .position(|r| r.visible && r.top + r.height > scroll)
        {
            self.first = row;
            self.within = scroll - self.rows[row].top;
        }
    }

    fn set_scroll_clamped(&mut self, scroll: i32, max: i32) {
        let mut to = scroll.min(max);
        if scroll < 0 {
            to = 0;
        }
        self.set_scroll(to);
    }

    fn move_by(&mut self, delta: i32) {
        let (view, end) = (self.view_height(), self.content_end());
        if view < end {
            self.set_scroll_clamped(self.scroll() + delta, end - view);
        }
    }

    fn make_row_visible(&mut self, row: usize, centre: bool) {
        let Some(r) = self.rows.get(row) else { return };
        let (top, bottom) = (r.top, r.top + r.height);
        let (view_top, view) = (self.scroll(), self.view_height());
        let half = view / 2;
        let delta = if top < view_top {
            top - view_top - if centre { half } else { 0 }
        } else if bottom > view_top + view {
            bottom - (view_top + view) + if centre { half } else { 0 }
        } else {
            return;
        };
        if delta == 0 {
            return;
        }
        let scroll = view_top + delta;
        let max = self.content_end() - view;
        let to = if scroll < 0 { 0 } else { scroll.min(max) };
        self.set_scroll(to);
    }

    fn set_select(&mut self, row: usize) -> bool {
        if self.flags & lf::SELECT_DISABLED == 0 && !self.rows[row].enabled {
            if self.flags & lf::KEEP_SELECTION == 0 {
                self.rows.iter_mut().for_each(|r| r.selected = false);
            }
            return false;
        }
        self.rows.iter_mut().for_each(|r| r.selected = false);
        self.rows[row].selected = true;
        true
    }

    fn click_rows(&mut self, point: (i32, i32), double: bool) -> bool {
        if self.flags & lf::NO_ROW_CLICKS != 0 {
            return false;
        }
        let inner = inset(self.bounds, self.gutters.0, self.gutters.1);
        let x = point.0 - inner.left;
        let y = point.1 - inner.top + self.scroll();
        let right = inner.width() - if self.has_bar() { BAR_WIDTH } else { 0 };
        let row = self.rows.iter().position(|r| {
            r.visible && (0..right).contains(&x) && (r.top..r.top + r.height).contains(&y)
        });
        let Some(row) = row else {
            if self.flags & lf::KEEP_SELECTION == 0 {
                self.rows.iter_mut().for_each(|r| r.selected = false);
            }
            self.last_row = None;
            return false;
        };
        if self.tracking != Track::None {
            self.last_row = Some(row);
            return false;
        }
        let selected = self.rows[row].selected;
        let unselects = selected
            && (self.flags & lf::TOGGLE != 0 || (!double && self.flags & lf::CLICK_UNSELECTS != 0));
        if unselects {
            self.rows[row].selected = false;
            self.tracking = Track::Unselected;
            self.last_row = Some(row);
            return false;
        }
        let chosen = self.set_select(row);
        self.tracking = Track::Row;
        let again = chosen && double && self.last_row == Some(row);
        self.last_row = Some(row);
        again
    }

    fn find_typed(&mut self, ch: u8, now_tick: u64) -> Option<usize> {
        if now_tick >= self.typed_tick + TYPE_AHEAD_TICKS {
            self.typed.clear();
        }
        if self.typed.len() == 0x1f {
            return None;
        }
        self.typed_tick = now_tick;
        self.typed.push(ch);
        self.rows
            .iter()
            .position(|r| r.enabled && starts_with_fuzzy(&r.name, &self.typed))
    }

    fn usable(&self, row: usize) -> bool {
        self.rows[row].enabled && self.rows[row].visible
    }

    fn row_above(&self) -> usize {
        match self.selected() {
            Some(at) => (0..at).rev().find(|&r| self.usable(r)).unwrap_or(at),
            None => (1..self.rows.len()).find(|&r| self.usable(r)).unwrap_or(0),
        }
    }

    fn row_below(&self) -> usize {
        let last = self.rows.len() - 1;
        match self.selected() {
            Some(at) => (at + 1..=last).find(|&r| self.usable(r)).unwrap_or(at),
            None => (0..last).rev().find(|&r| self.usable(r)).unwrap_or(last),
        }
    }
}

impl ControlProc for List {
    fn click(&mut self, item: &mut ItemState, click: &Click) -> bool {
        item.dirty = true;
        if self.kind == Kind::MissingPlugins {
            let hit = self
                .row_at_point(click.point)
                .and_then(|(row, down, across)| {
                    let index = usize::try_from(self.rows[row].value).ok()?;
                    Some((index, down, across))
                });
            if let ListPayload::MissingPlugins {
                rows, url_click, ..
            } = &mut self.payload
                && let Some(idx) = mpll::click(rows, hit, click.held, self.baie.as_ref())
            {
                *url_click = Some(idx);
            }
        }
        if !click.held {
            self.tracking = Track::None;
            return false;
        }
        let before = self.selected();
        self.wants_focus = self.flags & lf::FOCUSABLE != 0;
        if !self.click_bar(click.point) && self.click_rows(click.point, click.double) {
            self.press_request = self.double_click_item;
        }
        before != self.selected() || click.shift
    }

    fn key(&mut self, item: &mut ItemState, key: &Key) -> bool {
        if self.rows.is_empty() {
            return false;
        }
        let to = match key.key {
            UiKey::Up => self.row_above(),
            UiKey::Down => self.row_below(),
            UiKey::Home => match (0..self.rows.len()).find(|&r| self.usable(r)) {
                Some(row) => row,
                None => return true,
            },
            UiKey::End => match (0..self.rows.len()).rev().find(|&r| self.usable(r)) {
                Some(row) => row,
                None => return false,
            },
            UiKey::PageUp | UiKey::PageDown => {
                let page = self.view_height() / PAGE_PART;
                self.move_by(if key.key == UiKey::PageUp {
                    -page
                } else {
                    page
                });
                item.dirty = true;
                return true;
            }
            UiKey::Space => match self.find_typed(b' ', key.now_tick) {
                Some(row) => row,
                None => return false,
            },
            UiKey::Char(c) if c.is_ascii() => match self.find_typed(c as u8, key.now_tick) {
                Some(row) => row,
                None => return false,
            },
            _ => return false,
        };
        self.set_select(to);
        self.make_row_visible(to, false);
        item.dirty = true;
        true
    }

    fn can_focus(&self, item: &ItemState) -> bool {
        item.live() && self.flags & lf::FOCUSABLE != 0
    }

    fn focus(&mut self, item: &mut ItemState, _focused: bool) -> bool {
        item.live() && self.flags & lf::FOCUSABLE != 0
    }

    fn take_focus_request(&mut self) -> bool {
        std::mem::take(&mut self.wants_focus)
    }

    fn take_press_request(&mut self) -> Option<i16> {
        self.press_request.take()
    }

    fn idle(&mut self, item: &mut ItemState, now_tick: u64) -> bool {
        self.tick_payload(item.visible(), now_tick)
    }

    fn wheel(&mut self, item: &mut ItemState, delta: i32) -> bool {
        if delta == 0 {
            return false;
        }
        self.move_by(-delta * self.line_height);
        item.dirty = true;
        true
    }

    fn draw(&self, item: &ItemState, ctx: &DrawContext<'_>, bitmap: &mut Bitmap32) {
        self.draw_list(item, ctx, bitmap);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controls::game_list::GameRow;
    use crate::controls::lobby_rows::PlayerRow;
    use mandrake_common::FourCC;

    fn make_list(kind: &[u8; 4], rect: Rect) -> List {
        let mut res = Resources::from_source(|_, _| None);
        let item = DialogItem {
            kind: FourCC(*kind),
            field_04: 0,
            id: 1,
            fields_08: [0; 4],
            rect,
            name: Vec::new(),
        };
        List::new(&item, &mut res)
    }

    #[test]
    fn incremental_add_row_matches_full_layout() {
        let mut list = make_list(b"list", Rect::new(0, 0, 100, 100));
        list.line_height = 14;
        for i in 0..10 {
            list.add_row(b"item", i, true);
        }
        let incremental_tops: Vec<i32> = list.rows.iter().map(|r| r.top).collect();
        let incremental_flags = list.flags;
        list.layout();
        let layout_tops: Vec<i32> = list.rows.iter().map(|r| r.top).collect();
        assert_eq!(incremental_tops, layout_tops);
        assert_eq!(incremental_flags, list.flags);
    }

    #[test]
    fn drag_thumb_on_tiny_bar_does_not_panic() {
        let mut list = make_list(b"list", Rect::new(0, 0, 20, 100));
        list.line_height = 14;
        for i in 0..5 {
            list.add_row(b"item", i, true);
        }
        list.drag_thumb(Rect::new(0, 84, 20, 100), 10);
    }

    fn make_family(line_height: i16) -> Arc<FontFamily> {
        let ascent = line_height - 2;
        let descent: i16 = 2;
        let mut data = Vec::new();
        for ch in *b" A" {
            for v in [i16::from(ch), 8, 4, 4, 0, 4, 0, 0] {
                data.extend_from_slice(&v.to_be_bytes());
            }
            data.extend(std::iter::repeat_n(0u8, 16));
        }
        let mut header = vec![0u8; 64];
        header[4..6].copy_from_slice(&ascent.to_be_bytes());
        header[6..8].copy_from_slice(&descent.to_be_bytes());
        header[8..10].copy_from_slice(&0i16.to_be_bytes());
        header[0x0c..0x10].copy_from_slice(&2i32.to_be_bytes());
        header[0x10..0x14].copy_from_slice(&64u32.to_be_bytes());
        header[0x14..0x18].copy_from_slice(&(data.len() as u32).to_be_bytes());
        header.extend_from_slice(&data);
        let base = font::FontTag::from_bytes(&header).expect("synthetic font");
        Arc::new(FontFamily {
            id: FourCC(*b"test"),
            base,
            styles: [None, None, None, None],
        })
    }

    #[test]
    fn player_row_height_preserves_default_and_scales_with_padding_and_font() {
        let mut list = make_list(b"plli", Rect::new(0, 0, 200, 300));
        assert_eq!(list.player_name_padding(), 0);
        assert_eq!(list.line_height(), 0x15);

        list.set_font(Some(make_family(13)));
        assert_eq!(list.line_height(), 0x15);

        list.set_font(Some(make_family(24)));
        list.set_player_name_padding(4);
        assert_eq!(list.player_name_padding(), 4);
        assert_eq!(list.line_height(), 36);

        let mut list_rev = make_list(b"pbli", Rect::new(0, 0, 200, 300));
        list_rev.set_player_name_padding(4);
        list_rev.set_font(Some(make_family(24)));
        assert_eq!(list_rev.line_height(), 36);

        list_rev.set_player_rows(
            vec![PlayerRow {
                id: 1,
                name: b"Connacht".to_vec(),
                ..PlayerRow::default()
            }],
            None,
        );
        assert_eq!(list_rev.line_height(), 36);
        assert_eq!(list_rev.rows[0].height, 36);
    }

    #[test]
    fn game_and_chat_lists_preserve_height_rules_across_set_font() {
        let mut games = make_list(b"gaml", Rect::new(0, 0, 300, 400));
        games.set_font(Some(make_family(12)));
        assert_eq!(games.line_height(), game_list::DEFAULT_ROW_HEIGHT);

        games.set_font(Some(make_family(22)));
        assert_eq!(games.line_height(), 52);
        games.set_game_rows(
            vec![GameRow {
                game_id: 1,
                name: b"Match".to_vec(),
                map_name: b"Map".to_vec(),
                scoring_type: 0,
                scoring_name: b"BC".to_vec(),
                player_count: 2,
                max_players: 8,
                has_password: false,
                in_progress: false,
                allows_midgame: false,
                is_closed: false,
                seconds_remaining: 0,
                time_limit_minutes: 10,
                version_text: Vec::new(),
                incompatible_reason: None,
                options_summary: Vec::new(),
            }],
            None,
            0,
        );
        assert_eq!(games.line_height(), 52);
        assert_eq!(games.rows[0].height, 52);

        let mut chat = make_list(b"chat", Rect::new(0, 0, 300, 400));
        chat.set_font(Some(make_family(24)));
        assert_eq!(chat.line_height(), 26);
    }

    #[test]
    fn string_rows_stay_single_line_unless_row_style_is_enabled() {
        let mut strings = make_list(b"slst", Rect::new(0, 0, 200, 80));
        strings.set_font(Some(make_family(30)));
        assert_eq!(strings.line_height(), 30);

        strings.add_row(b"AAAA AAAA AAAA AAAA", 10, true);
        strings.add_row(b"AAAA AAAA AAAA AAAA", 20, true);
        assert_eq!(strings.rows[0].height, 30);
        assert_eq!(strings.rows[1].top, 30);
        assert_eq!(strings.rows[1].height, 30);

        strings.set_flag(lf::ROW_STYLE, true);
        assert!(strings.rows[0].height > 30);
        assert_eq!(strings.rows[1].top, strings.rows[0].height);

        strings.set_flag(lf::ROW_STYLE, false);
        assert_eq!(strings.rows[0].height, 30);
        assert_eq!(strings.rows[1].top, 30);
    }
}
