use mandrake_tag::Rect;
use mandrake_tag::font::Bitmap32;
use mandrake_view::interface_bitmap::{
    draw_bitmap_from_sequence, placement, tile_and_bevel_rectangle,
};

use super::{List, PAGE_PART, Track, lf};

pub(super) const ARROW_RATE: i32 = 4;
pub(super) const BAR_WIDTH: i32 = 16;
pub(super) const ARROW_HEIGHT: i32 = 0xe;
const BAR_SEQUENCE: i32 = 0;
const TRACK_SEQUENCE: i32 = 4;
const SIZED_THUMB_FRAMES: i32 = 7;

impl List {
    pub(super) const fn has_bar(&self) -> bool {
        self.flags & lf::NO_SCROLLBAR == 0
    }

    pub(super) const fn bar_rect(&self) -> Rect {
        let b = self.bounds;
        Rect::new(b.top, b.right - BAR_WIDTH, b.bottom, b.right)
    }

    fn sized_thumb(&self) -> bool {
        self.baie
            .as_ref()
            .is_some_and(|a| a.frames(BAR_SEQUENCE) >= SIZED_THUMB_FRAMES)
    }

    fn thumb_rect(&self, bar: Rect) -> Option<Rect> {
        let sized = self.sized_thumb();
        let track = bar.height() - if sized { ARROW_HEIGHT * 2 } else { 0x2a };
        let (content, view) = (self.content_height(), self.view_height());
        if content <= view {
            return None;
        }
        let scroll = self.scroll();
        if sized {
            let height = (view * track / content).max(ARROW_HEIGHT);
            let mut at = scroll * track / content;
            if track < at + height {
                at = track - height;
            }
            let top = at + bar.top + ARROW_HEIGHT;
            Some(Rect::new(top, bar.left, top + height, bar.right))
        } else {
            let at = scroll * track / (content - view) + bar.top;
            Some(Rect::new(
                at + ARROW_HEIGHT,
                bar.left,
                at + ARROW_HEIGHT * 2,
                bar.right,
            ))
        }
    }

    pub(super) fn click_bar(&mut self, point: (i32, i32)) -> bool {
        if !self.has_bar() || self.flags & lf::SCROLLABLE == 0 {
            return false;
        }
        let (x, y) = point;
        let bar = self.bar_rect();
        if !self.rows.is_empty() {
            if self.tracking == Track::Thumb {
                self.drag_thumb(bar, y);
            } else if bar.contains(x, y) {
                self.press_bar(bar, y);
                return true;
            }
        }
        !matches!(self.tracking, Track::None | Track::Unselected | Track::Row)
    }

    pub(super) fn drag_thumb(&mut self, bar: Rect, y: i32) {
        let (content, view) = (self.content_height(), self.view_height());
        let scroll = if self.sized_thumb() {
            let (low, high) = (bar.top + ARROW_HEIGHT, bar.bottom - ARROW_HEIGHT);
            if high <= low {
                return;
            }
            let at = (y + self.grab).clamp(low, high);
            let scroll = (at - low) * content / (high - low);
            scroll.min(content - view)
        } else {
            let (low, high) = (bar.top + 0x15, bar.bottom - 0x15);
            if high <= low {
                return;
            }
            let at = y.clamp(low, high);
            (at - low) * (content - view) / (high - low)
        };
        self.set_scroll(scroll);
    }

    fn press_bar(&mut self, bar: Rect, y: i32) {
        let Some(thumb) = self.thumb_rect(bar) else {
            return;
        };
        let up_arrow_end = bar.top + ARROW_HEIGHT;
        let down_arrow_top = bar.bottom - ARROW_HEIGHT;
        let page = self.view_height() / PAGE_PART;
        let (part, delta) = if y < up_arrow_end {
            (Track::ArrowUp, -ARROW_RATE)
        } else if y < thumb.top {
            (Track::PageUp, -page)
        } else if y < thumb.bottom {
            (Track::Thumb, 0)
        } else if y < down_arrow_top {
            (Track::PageDown, page)
        } else {
            (Track::ArrowDown, ARROW_RATE)
        };
        if self.tracking != Track::None && self.tracking != part {
            return;
        }
        self.tracking = part;
        if part == Track::Thumb {
            self.grab = thumb.top - y;
        } else {
            self.move_by(delta);
        }
    }

    pub(super) fn draw_bar(&self, bitmap: &mut Bitmap32, on: bool) {
        let Some(art) = self.baie.clone() else { return };
        let bar = self.bar_rect();
        if self.flags & lf::TILED_TRACK != 0 {
            let view = if on { 0 } else { 2 };
            tile_and_bevel_rectangle(bitmap, &art, TRACK_SEQUENCE, view, bar, None, None);
        }
        let part = |held: Track| {
            if !on {
                2
            } else {
                i32::from(self.tracking == held)
            }
        };
        let part_at = |bitmap: &mut Bitmap32, view, frame, rect, flags| {
            draw_bitmap_from_sequence(bitmap, &art, BAR_SEQUENCE, view, frame, rect, flags, 0, 0);
        };
        part_at(bitmap, part(Track::ArrowUp), 0, bar, placement::TOP);
        part_at(bitmap, part(Track::ArrowDown), 1, bar, placement::BOTTOM);
        let Some(thumb) = self.thumb_rect(bar) else {
            return;
        };
        let view = part(Track::Thumb);
        if !self.sized_thumb() {
            part_at(bitmap, view, 2, thumb, placement::BOTTOM << 1);
            return;
        }
        let height_of = |frame| {
            art.bitmap(BAR_SEQUENCE, 0, frame % art.frames(BAR_SEQUENCE))
                .map_or(0, |(b, _)| b.height)
        };
        let (cap_top, cap_bottom, centre, tile) =
            (height_of(3), height_of(4), height_of(5), height_of(6));
        if thumb.height() > ARROW_HEIGHT && tile > 0 {
            let x0 = thumb.left.max(0);
            let x1 = thumb.right.min(bitmap.width);
            let row_w = (x1 - x0).max(0) as usize;
            let saved_rows: Vec<i32> = if row_w > 0 {
                [thumb.top, thumb.bottom - 1]
                    .into_iter()
                    .chain(thumb.bottom..(thumb.bottom + tile).min(bitmap.height))
                    .filter(|&y| y >= 0 && y < bitmap.height)
                    .collect()
            } else {
                Vec::new()
            };
            let mut saved_pixels = Vec::with_capacity(saved_rows.len() * row_w);
            for &y in &saved_rows {
                let start = (y * bitmap.width + x0) as usize;
                saved_pixels.extend_from_slice(&bitmap.pixels[start..start + row_w]);
            }
            let mut top = thumb.top;
            while top < thumb.bottom {
                let rect = Rect::new(top, thumb.left, top + tile, thumb.right);
                part_at(bitmap, view, 6, rect, placement::TOP);
                top += tile;
            }
            for (idx, &y) in saved_rows.iter().enumerate() {
                let start = (y * bitmap.width + x0) as usize;
                let src = idx * row_w;
                bitmap.pixels[start..start + row_w]
                    .copy_from_slice(&saved_pixels[src..src + row_w]);
            }
        }
        let top = thumb.top + (thumb.height() - centre) / 2;
        let middle = Rect::new(top, thumb.left, top + centre, thumb.right);
        part_at(bitmap, view, 5, middle, placement::TOP);
        let upper = Rect::new(thumb.top, thumb.left, thumb.top + cap_top, thumb.right);
        part_at(bitmap, view, 3, upper, placement::TOP);
        let lower = Rect::new(
            thumb.bottom - cap_bottom,
            thumb.left,
            thumb.bottom,
            thumb.right,
        );
        part_at(bitmap, view, 4, lower, placement::TOP);
    }
}
