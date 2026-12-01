use std::sync::Arc;

use mandrake_tag::Rect;
use mandrake_tag::font::{self, Bitmap32, FontFamily, RgbColor, TextClip, text_flags};

use super::list::{fill_rect, frame_rect};
use super::{Click, ControlProc, DrawContext, ItemState};
use crate::resources::Resources;

const BLACK: RgbColor = [0, 0, 0];
const SELECTED_FILL: RgbColor = [0xb800, 0xb800, 0xb800];
const LABEL_PAD_RIGHT: i32 = 5;
const KEY_PAD_LEFT: i32 = 4;

#[derive(Debug, Clone)]
pub struct KeyRow {
    pub label: &'static str,
    pub binding: String,
}

pub struct KeyList {
    rows: Vec<KeyRow>,
    selected: Option<usize>,
    split_x: i32,
    family: Option<Arc<FontFamily>>,
    text_color: RgbColor,
}

impl KeyList {
    pub fn new(res: &mut Resources) -> Self {
        Self {
            rows: Vec::new(),
            selected: None,
            split_x: 114,
            family: res.font(0).cloned(),
            text_color: res.dialog_color(0),
        }
    }

    pub fn set_split_x(&mut self, item: &mut ItemState, split_x: i32) {
        self.split_x = split_x;
        item.dirty = true;
    }

    pub fn set_rows(&mut self, item: &mut ItemState, rows: Vec<KeyRow>) {
        self.rows = rows;
        item.dirty = true;
    }

    pub fn set_binding(&mut self, item: &mut ItemState, row: usize, binding: String) {
        if let Some(entry) = self.rows.get_mut(row)
            && entry.binding != binding
        {
            entry.binding = binding;
            item.dirty = true;
        }
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn set_selected(&mut self, item: &mut ItemState, selected: Option<usize>) {
        let clamped = selected.filter(|&i| i < self.rows.len());
        if self.selected != clamped {
            self.selected = clamped;
            item.dirty = true;
        }
    }

    pub fn row_at(&self, rect: Rect, y: i32) -> Option<usize> {
        if self.rows.is_empty() || y < rect.top || y >= rect.bottom {
            return None;
        }
        let row_h = (rect.height() / self.rows.len() as i32).max(1);
        let idx = ((y - rect.top) / row_h) as usize;
        (idx < self.rows.len()).then_some(idx)
    }
}

impl ControlProc for KeyList {
    fn draw(&self, item: &ItemState, ctx: &DrawContext<'_>, bitmap: &mut Bitmap32) {
        let rect = item.rect;
        if self.rows.is_empty() || rect.width() <= 4 || rect.height() <= 4 {
            return;
        }
        let transparency = if item.enabled() { 0 } else { 0x8000 };
        frame_rect(bitmap, BLACK, rect, 0x8000);

        let row_h = (rect.height() / self.rows.len() as i32).max(1);
        let split = (rect.left + self.split_x).clamp(rect.left + 8, rect.right - 8);

        for (i, row) in self.rows.iter().enumerate() {
            let top = rect.top + i as i32 * row_h;
            let bottom = if i + 1 == self.rows.len() {
                rect.bottom
            } else {
                top + row_h
            };
            let label_rect = Rect::new(top, rect.left + 1, bottom, split - 1);
            let key_rect = Rect::new(top, split, bottom, rect.right - 1);
            let is_selected = self.selected == Some(i);

            fill_rect(
                bitmap,
                BLACK,
                Rect::new(top, rect.left + 1, bottom - 1, split - 1),
                0xc000,
            );

            if is_selected {
                fill_rect(
                    bitmap,
                    SELECTED_FILL,
                    Rect::new(top + 1, split + 1, bottom - 1, rect.right - 2),
                    0,
                );
                frame_rect(
                    bitmap,
                    BLACK,
                    Rect::new(top, split, bottom, rect.right - 1),
                    0,
                );
            } else {
                fill_rect(
                    bitmap,
                    BLACK,
                    Rect::new(top, split, bottom - 1, rect.right - 1),
                    0x6800,
                );
            }

            if i + 1 < self.rows.len() && !is_selected {
                fill_rect(
                    bitmap,
                    BLACK,
                    Rect::new(bottom - 1, rect.left + 1, bottom, rect.right - 1),
                    0x9000,
                );
            }

            if let Some(family) = &self.family {
                let label_text_rect = Rect::new(
                    label_rect.top,
                    label_rect.left + 2,
                    label_rect.bottom,
                    (label_rect.right - LABEL_PAD_RIGHT).max(label_rect.left + 2),
                );
                font::draw_string(
                    bitmap,
                    label_text_rect,
                    TextClip::None,
                    family,
                    font::STYLE_PLAIN,
                    row.label.as_bytes(),
                    self.text_color,
                    text_flags::MIDDLE | text_flags::RIGHT | text_flags::SHADOW,
                    transparency,
                    ctx.res.locale(),
                );

                let key_text_rect = Rect::new(
                    key_rect.top,
                    key_rect.left + KEY_PAD_LEFT,
                    key_rect.bottom,
                    (key_rect.right - 2).max(key_rect.left + KEY_PAD_LEFT),
                );
                let (key_color, key_flags) = if is_selected {
                    (BLACK, text_flags::MIDDLE)
                } else {
                    (self.text_color, text_flags::MIDDLE | text_flags::SHADOW)
                };
                if !row.binding.is_empty() {
                    font::draw_string(
                        bitmap,
                        key_text_rect,
                        TextClip::None,
                        family,
                        font::STYLE_PLAIN,
                        row.binding.as_bytes(),
                        key_color,
                        key_flags,
                        transparency,
                        ctx.res.locale(),
                    );
                }
            }
        }
    }

    fn click(&mut self, item: &mut ItemState, click: &Click) -> bool {
        if !item.rect.contains(click.point.0, click.point.1) {
            return false;
        }
        if click.held {
            if let Some(row) = self.row_at(item.rect, click.point.1) {
                self.selected = Some(row);
                item.dirty = true;
            }
            return false;
        }
        self.row_at(item.rect, click.point.1).is_some()
    }
}
