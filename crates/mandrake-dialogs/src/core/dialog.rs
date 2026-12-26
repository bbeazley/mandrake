use std::sync::Arc;

use mandrake_common::FourCC;
use mandrake_session::UiKey;
use mandrake_tag::font::Bitmap32;
use mandrake_tag::{DialogDefinition, DialogItem, Rect};
use mandrake_view::interface_bitmap::{
    BACKGROUND_ORDER, InterfaceArt, copy_bitmap, tile_and_bevel_rectangle,
};

use super::{DEFAULT_BACKGROUND, Hit, PRESS_TICKS, dialog_flags};
use crate::controls::{Behaviour, Click, Control, DrawContext, Key, item_flags};
use crate::resources::{BAIE, Resources};
use crate::slices::{ThreeSlice, draw_three_slice};

#[derive(Debug, Clone, Copy)]
pub(super) struct Pending {
    pub(super) item: i16,
    pub(super) countdown: i32,
    pub(super) just_pressed: bool,
}

pub struct Dialog {
    pub id: FourCC,
    pub(super) flags: u16,
    pub(super) bounds: Rect,
    pub(super) items: Vec<Control>,
    pub(super) focus: i16,
    pub(super) default_item: i16,
    pub(super) cancel_item: i16,
    pub(super) tracking: i16,
    pub(super) pending: Option<Pending>,
    pub(super) background: Option<(Arc<InterfaceArt>, i32)>,
    pub(super) direct_background: bool,
    pub(super) opacity: u8,
    pub(super) slices: Option<ThreeSlice>,
    pub(super) background_drawn: Option<Vec<u32>>,
    pub(super) background_draws: u32,
    pub(super) visible: bool,
    pub(super) dirty: bool,
    pub(super) bitmap: Bitmap32,
    pub(super) newest_item_first: bool,
    pub(super) double_clicked_item: Option<i16>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct MouseInput {
    pub(super) shift: bool,
    pub(super) double: bool,
    pub(super) now_tick: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Pointer {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) held: bool,
}

impl Dialog {
    pub fn new(def: &DialogDefinition, id: FourCC, flags: u16, res: &mut Resources) -> Self {
        let (w, h) = (def.width().max(0), def.height().max(0));
        let background = if flags & dialog_flags::NO_BACKGROUND == 0 {
            res.art(BAIE).map(|a| (a, DEFAULT_BACKGROUND))
        } else {
            None
        };
        let items = def.items.iter().map(|i| Control::new(i, res)).collect();
        let mut dialog = Self {
            id,
            flags,
            bounds: def.rect,
            items,
            focus: -1,
            default_item: -1,
            cancel_item: -1,
            tracking: -1,
            pending: None,
            background,
            direct_background: false,
            opacity: 255,
            slices: None,
            background_drawn: None,
            background_draws: 0,
            visible: flags & dialog_flags::HIDDEN == 0,
            dirty: true,
            bitmap: Bitmap32::new(w, h, 0xff00_0000),
            newest_item_first: false,
            double_clicked_item: None,
        };
        dialog.handle_tab(true);
        dialog
    }

    pub fn add_control(
        &mut self,
        kind: FourCC,
        id: i16,
        rect: Rect,
        name: &[u8],
        res: &mut Resources,
    ) {
        self.items.retain(|c| c.item.id != id);
        let item = DialogItem {
            kind,
            field_04: 0,
            id: id as u32,
            fields_08: [0; 4],
            rect,
            name: name.to_vec(),
        };
        self.items.push(Control::new(&item, res));
        self.dirty = true;
    }

    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    pub fn move_to(&mut self, left: i32, top: i32) {
        let (w, h) = (self.bounds.width(), self.bounds.height());
        self.bounds = Rect::new(top, left, top + h, left + w);
    }

    pub fn bitmap(&self) -> &Bitmap32 {
        &self.bitmap
    }

    pub fn control(&self, id: i16) -> Option<&Control> {
        self.items.iter().find(|c| c.item.id == id)
    }

    pub fn control_mut(&mut self, id: i16) -> Option<&mut Control> {
        self.items.iter_mut().find(|c| c.item.id == id)
    }

    pub fn take_double_clicked_item(&mut self) -> Option<i16> {
        self.double_clicked_item.take()
    }

    pub fn focus(&self) -> i16 {
        self.focus
    }

    pub fn is_tracking(&self) -> bool {
        self.tracking != -1
    }

    pub fn is_press_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn set_background(&mut self, art: Option<Arc<InterfaceArt>>, sequence: i32) {
        self.background = art.map(|a| (a, sequence));
        self.direct_background = false;
        self.slices = None;
        self.background_drawn = None;
        self.dirty = true;
    }

    pub fn set_background_direct(&mut self, art: Option<Arc<InterfaceArt>>, sequence: i32) {
        if let Some(a) = art.as_ref()
            && let Some((bm, _)) = a.bitmap(sequence, 0, 0)
        {
            let new_w = self.bitmap.width.max(bm.width);
            let new_h = self.bitmap.height.max(bm.height);
            if new_w != self.bitmap.width || new_h != self.bitmap.height {
                self.bounds = Rect::new(
                    self.bounds.top,
                    self.bounds.left,
                    self.bounds.top + new_h,
                    self.bounds.left + new_w,
                );
                self.bitmap = Bitmap32::new(new_w, new_h, 0xff00_0000);
            }
        }
        self.background = art.map(|a| (a, sequence));
        self.direct_background = true;
        self.slices = None;
        self.background_drawn = None;
        self.dirty = true;
    }

    pub fn set_opacity(&mut self, opacity: u8) {
        self.opacity = opacity;
    }

    pub const fn opacity(&self) -> u8 {
        self.opacity
    }

    pub fn set_panel_visible(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            self.dirty = true;
        }
    }

    pub const fn is_panel_visible(&self) -> bool {
        self.visible
    }

    pub fn set_background_three_slice(
        &mut self,
        art: Option<Arc<InterfaceArt>>,
        sequence: i32,
        slice: ThreeSlice,
    ) {
        self.set_background(art, sequence);
        self.slices = Some(slice);
    }

    pub fn set_background_rgba(&mut self, width: u32, height: u32, rgba: &[u8]) {
        self.background = None;
        self.slices = None;
        let (dw, dh) = (
            self.bitmap.width.max(0) as usize,
            self.bitmap.height.max(0) as usize,
        );
        let mut drawn = vec![0xff00_0000u32; dw * dh];
        let (sw, sh) = (width as usize, height as usize);
        if dw > 0 && dh > 0 && sw > 0 && sh > 0 && rgba.len() >= sw * sh * 4 {
            let pack = |r: u8, g: u8, b: u8, a: u8| -> u32 {
                if a == 255 {
                    0xff00_0000 | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
                } else {
                    let a = u32::from(a);
                    let r = (u32::from(r) * a + 127) / 255;
                    let g = (u32::from(g) * a + 127) / 255;
                    let b = (u32::from(b) * a + 127) / 255;
                    0xff00_0000 | (r << 16) | (g << 8) | b
                }
            };
            if sw == dw && sh == dh {
                let (chunks, _) = rgba.as_chunks::<4>();
                for (dst, px) in drawn.iter_mut().zip(chunks) {
                    *dst = pack(px[0], px[1], px[2], px[3]);
                }
            } else {
                for dy in 0..dh {
                    let sy = ((dy as f32 + 0.5) * sh as f32 / dh as f32 - 0.5)
                        .clamp(0.0, (sh - 1) as f32);
                    let y0 = sy.floor() as usize;
                    let y1 = (y0 + 1).min(sh - 1);
                    let fy = sy - y0 as f32;
                    for dx in 0..dw {
                        let sx = ((dx as f32 + 0.5) * sw as f32 / dw as f32 - 0.5)
                            .clamp(0.0, (sw - 1) as f32);
                        let x0 = sx.floor() as usize;
                        let x1 = (x0 + 1).min(sw - 1);
                        let fx = sx - x0 as f32;
                        let sample = |x: usize, y: usize| -> [f32; 4] {
                            let o = (y * sw + x) * 4;
                            [
                                f32::from(rgba[o]),
                                f32::from(rgba[o + 1]),
                                f32::from(rgba[o + 2]),
                                f32::from(rgba[o + 3]),
                            ]
                        };
                        let c00 = sample(x0, y0);
                        let c10 = sample(x1, y0);
                        let c01 = sample(x0, y1);
                        let c11 = sample(x1, y1);
                        let lerp = |i: usize| -> u8 {
                            let top = c00[i] + (c10[i] - c00[i]) * fx;
                            let bot = c01[i] + (c11[i] - c01[i]) * fx;
                            (top + (bot - top) * fy).round().clamp(0.0, 255.0) as u8
                        };
                        drawn[dy * dw + dx] = pack(lerp(0), lerp(1), lerp(2), lerp(3));
                    }
                }
            }
        }
        self.background_drawn = Some(drawn);
        self.background_draws += 1;
        self.dirty = true;
    }

    pub fn background_draws(&self) -> u32 {
        self.background_draws
    }

    pub fn set_default_item(&mut self, id: i16) {
        if self.default_item == id {
            return;
        }
        if self.default_item != -1
            && let Some(c) = self.control_mut(id)
        {
            c.keyboard = None;
        }
        self.default_item = id;
        self.dirty = true;
    }

    pub fn set_cancel_item(&mut self, id: i16) {
        if self.cancel_item == id {
            return;
        }
        self.cancel_item = id;
        self.dirty = true;
    }

    pub fn set_keyboard_equivalent(&mut self, id: i16, ch: char, alt: bool) {
        if let Some(c) = self.control_mut(id) {
            c.keyboard = Some((ch.to_ascii_uppercase(), alt));
        }
    }

    pub fn set_enabled(&mut self, id: i16, enabled: bool) {
        self.set_item_flag(id, item_flags::DISABLED, !enabled);
    }

    pub fn set_visible(&mut self, id: i16, visible: bool) {
        if self.set_item_flag(id, item_flags::HIDDEN, !visible) {
            self.dirty = true;
        }
    }

    pub(super) fn set_item_flag(&mut self, id: i16, flag: u16, on: bool) -> bool {
        let tracked = self.tracking == id;
        let pending = self.pending.is_some_and(|p| p.item == id);
        let Some(c) = self.control_mut(id) else {
            return false;
        };
        if (c.item.flags & flag != 0) == on {
            return false;
        }
        if on {
            c.item.flags |= flag;
            if tracked || pending {
                c.item.set_pressed(false);
            }
            if let Some((item, popup)) = c.icon_popup_mut() {
                popup.close(item);
            }
            if let Some((item, popup)) = c.room_popup_mut() {
                popup.close(item);
            }
        } else {
            c.item.flags &= !flag;
        }
        c.item.dirty = true;
        if on {
            if tracked {
                self.tracking = -1;
            }
            if pending {
                self.pending = None;
            }
        }
        true
    }

    pub fn edit_text_slice(&self, id: i16) -> &[u8] {
        self.control(id)
            .and_then(Control::edit)
            .map_or(&[], crate::controls::edit::Edit::text)
    }

    pub fn set_edit_text(&mut self, id: i16, text: &[u8]) {
        if let Some((item, e)) = self.control_mut(id).and_then(Control::edit_mut) {
            e.set_text(item, text);
        }
    }

    pub fn set_static_text(&mut self, id: i16, text: &[u8]) {
        if let Some((item, t)) = self.control_mut(id).and_then(Control::static_text_mut) {
            t.set_text(item, text);
        }
    }

    pub fn set_button_caption(&mut self, id: i16, name: &[u8]) {
        if let Some((item, b)) = self.control_mut(id).and_then(Control::button_mut) {
            b.set_caption(item, name);
        }
    }

    pub fn set_button_caption_if_changed(&mut self, id: i16, name: &[u8]) {
        if let Some((item, b)) = self.control_mut(id).and_then(Control::button_mut)
            && b.caption() != name
        {
            b.set_caption(item, name);
        }
    }

    pub fn is_checked(&self, id: i16) -> bool {
        self.control(id)
            .and_then(Control::button)
            .is_some_and(|b| b.state() != 0)
    }

    pub fn set_checked(&mut self, id: i16, on: bool) {
        if let Some((item, b)) = self.control_mut(id).and_then(Control::button_mut) {
            b.set_state(item, i32::from(on));
        }
    }

    pub fn is_enabled(&self, id: i16) -> bool {
        self.control(id).is_some_and(|c| c.item.enabled())
    }

    pub fn set_enabled_if(&mut self, id: i16, enabled: bool) {
        if self
            .control(id)
            .is_some_and(|c| c.item.enabled() != enabled)
        {
            self.set_enabled(id, enabled);
        }
    }

    pub fn set_visible_if(&mut self, id: i16, visible: bool) {
        if self
            .control(id)
            .is_some_and(|c| c.item.visible() != visible)
        {
            self.set_visible(id, visible);
        }
    }

    pub fn list_mut(&mut self, id: i16) -> Option<&mut crate::controls::list::List> {
        self.control_mut(id)?.list_mut()
    }

    pub fn selected_list_value(&self, id: i16) -> Option<i32> {
        self.control(id)
            .and_then(Control::list)
            .and_then(crate::controls::list::List::selected_value)
    }

    pub fn arrow_value(&self, id: i16) -> i32 {
        self.control(id)
            .and_then(Control::double_arrow)
            .map_or(0, crate::controls::numb::DoubleArrow::value)
    }

    pub fn set_arrows(&mut self, id: i16, min: i32, max: i32, value: i32) {
        if let Some((item, a)) = self.control_mut(id).and_then(Control::double_arrow_mut) {
            a.set_value(item, min, max, value);
        }
    }

    pub fn set_list_unfocusable(&mut self, id: i16) {
        if let Some(list) = self.control_mut(id).and_then(Control::list_mut) {
            list.set_flag(crate::controls::list::list_flags::FOCUSABLE, false);
        }
        if self.focus == id {
            self.set_focus(-1);
        }
    }

    pub fn set_focus(&mut self, id: i16) {
        if self.focus == id {
            return;
        }
        let old = self.focus;
        if let Some(c) = self.control_mut(old) {
            c.focus(false);
        }
        self.focus = id;
        if let Some(c) = self.control_mut(id) {
            c.focus(true);
        }
        self.dirty = true;
    }

    pub fn handle_tab(&mut self, forward: bool) -> bool {
        let count = self.items.len() as i32;
        if count == 0 {
            return false;
        }
        let focus = self.focus;
        let at = |i: i32| (count - 1 - i) as usize;
        let current = (0..count).find(|&i| self.items[at(i)].item.id == focus);
        let (mut i, step) = match current {
            Some(i) => (i, if forward { -1 } else { 1 }),
            None => (-1, 1),
        };
        for _ in 0..count {
            i = (i + step + count) % count;
            let c = &self.items[at(i)];
            if c.can_focus() && c.item.id != -1 {
                let id = c.item.id;
                self.set_focus(id);
                return true;
            }
        }
        false
    }

    pub(super) fn hit_test(&self, x: i32, y: i32) -> Option<i16> {
        let under = |c: &&Control| c.item.live() && c.item.rect.contains(x, y);
        let found = if self.newest_item_first {
            self.items.iter().rev().find(under)
        } else {
            self.items.iter().find(under)
        };
        found.map(|c| c.item.id)
    }

    pub(super) fn press(&mut self, id: i16, click: &Click) {
        let Some(c) = self.control_mut(id) else {
            return;
        };
        let whole = c.click(click);
        let wants_focus = c.take_focus_request();
        let presses = c.take_press_request();
        if wants_focus {
            self.set_focus(id);
        }
        if click.double {
            self.double_clicked_item = Some(id);
        }
        if let Some(other) = presses
            && self.control(other).is_some_and(|c| c.item.live())
        {
            self.press_item(other, click.shift);
            return;
        }
        if !whole {
            return;
        }
        if let Some(p) = self.pending
            && let Some(old) = self.control_mut(p.item)
        {
            old.item.set_pressed(false);
        }
        let Some(c) = self.control_mut(id) else {
            return;
        };
        if c.item.live() {
            let single = c.item.flags & item_flags::SINGLE_STATE != 0;
            c.item.set_pressed(single);
            c.item.dirty = true;
            self.pending = Some(Pending {
                item: id,
                countdown: if single { PRESS_TICKS } else { 0 },
                just_pressed: true,
            });
        }
    }

    pub fn press_item(&mut self, id: i16, shift: bool) {
        let Some(c) = self.control(id) else { return };
        let r = c.item.rect;
        let click = Click {
            point: (r.left + r.width() / 2, r.top + r.height() / 2),
            held: false,
            shift,
            double: false,
            now_tick: 0,
        };
        self.press(id, &click);
    }

    pub(super) fn run_press(&mut self, ticks: i32, hits: &mut Vec<Hit>) {
        let Some(mut p) = self.pending else { return };
        let dialog = self.id;
        let Some(c) = self.control_mut(p.item) else {
            self.pending = None;
            return;
        };
        if !c.item.live() {
            c.item.set_pressed(false);
            self.pending = None;
            return;
        }
        let flags = c.item.flags;
        let report_now = p.just_pressed && flags & item_flags::REPORT_AT_PRESS != 0;
        p.just_pressed = false;
        let mut report = report_now;
        let mut ended = false;
        if flags & (item_flags::REPORT_AT_PRESS | item_flags::HOLD_PRESS)
            == item_flags::REPORT_AT_PRESS
        {
            c.item.set_pressed(false);
            ended = true;
        } else {
            p.countdown -= ticks;
            if p.countdown >= 2 {
                c.item.set_pressed(true);
            } else if p.countdown == 1 {
                c.item.set_pressed(false);
            } else {
                ended = true;
                if flags & item_flags::REPORT_AT_PRESS == 0 {
                    c.item.set_pressed(false);
                    report = true;
                }
            }
        }
        self.pending = if ended { None } else { Some(p) };
        if report {
            hits.push(Hit {
                dialog,
                item: p.item,
            });
        }
    }

    pub(super) fn press_by_key(&mut self, key: &Key) -> bool {
        let is_return = key.key == UiKey::Return;
        let is_escape = key.key == UiKey::Escape;
        let ch = key_char(key.key).map(|c| c.to_ascii_uppercase());
        let cancel_chord = ch == Some('.') && key.alt;
        for i in (0..self.items.len()).rev() {
            let c = &self.items[i];
            if !c.item.live() {
                continue;
            }
            let id = c.item.id;
            let by_equivalent = c
                .keyboard
                .is_some_and(|(k, alt)| ch == Some(k) && (!alt || key.alt));
            let by_default = id == self.default_item && is_return;
            let by_cancel = id == self.cancel_item && (cancel_chord || is_escape);
            if by_default || by_cancel || by_equivalent {
                self.press_item(id, key.shift);
                return true;
            }
        }
        false
    }

    pub(super) fn key_down(&mut self, key: &Key, hits: &mut Vec<Hit>) {
        if !key.repeat && self.press_by_key(key) {
            return;
        }
        if key.key == UiKey::Tab && self.flags & dialog_flags::NO_TAB == 0 {
            self.handle_tab(!key.shift);
            return;
        }
        let (focus, dialog) = (self.focus, self.id);
        if let Some(c) = self.control_mut(focus)
            && c.item.live()
            && c.key(key)
        {
            c.item.dirty = true;
            hits.push(Hit {
                dialog,
                item: focus,
            });
        }
    }

    pub(super) fn text(&mut self, ch: char, hits: &mut Vec<Hit>) {
        let (focus, dialog) = (self.focus, self.id);
        if let Some(c) = self.control_mut(focus)
            && c.item.live()
            && c.text(ch)
        {
            c.item.dirty = true;
            hits.push(Hit {
                dialog,
                item: focus,
            });
        }
    }

    pub(super) fn wheel(&mut self, delta: i32, x: i32, y: i32) {
        if !self.bounds_local().contains(x, y) {
            return;
        }
        let taken = self
            .hit_test(x, y)
            .and_then(|under| self.control_mut(under))
            .is_some_and(|c| c.wheel(delta));
        if !taken {
            let focus = self.focus;
            if let Some(c) = self.control_mut(focus)
                && c.item.live()
            {
                c.wheel(delta);
            }
        }
    }

    pub(super) fn mouse(&mut self, x: i32, y: i32, press: bool, held: bool, input: MouseInput) {
        if press {
            self.tracking = if self.bounds_local().contains(x, y) {
                self.hit_test(x, y).unwrap_or(-1)
            } else {
                -1
            };
        }
        if self.tracking != -1 {
            let id = self.tracking;
            let click = Click {
                point: (x, y),
                held,
                shift: input.shift,
                double: press && input.double,
                now_tick: input.now_tick,
            };
            self.press(id, &click);
            if !held {
                self.tracking = -1;
            }
        }
    }

    pub(super) const fn bounds_local(&self) -> Rect {
        Rect::new(0, 0, self.bounds.height(), self.bounds.width())
    }

    pub(super) fn tick(&mut self, ticks: i32, now_tick: u64, hits: &mut Vec<Hit>) {
        self.run_press(ticks, hits);
        for c in &mut self.items {
            if c.item.flags & item_flags::WANTS_IDLE != 0 && c.idle(now_tick) {
                c.item.dirty = true;
            }
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty || self.items.iter().any(|c| c.item.dirty)
    }

    pub fn redraw(&mut self, res: &Resources, now_tick: u64) {
        let _ = self.redraw_static(res, now_tick);
    }

    pub(crate) fn redraw_static(&mut self, res: &Resources, now_tick: u64) -> bool {
        let static_dirty = self.dirty
            || self
                .items
                .iter()
                .any(|c| c.item.dirty && c.prologue().is_none());
        if static_dirty {
            let (w, h) = (self.bitmap.width, self.bitmap.height);
            if let Some(drawn) = &self.background_drawn {
                self.bitmap.pixels.copy_from_slice(drawn);
            } else {
                let clear = if self.flags & dialog_flags::TRANSPARENT != 0 {
                    0x0000_0000
                } else {
                    0xff00_0000
                };
                self.bitmap.pixels.fill(clear);
                if let (Some((art, sequence)), Some(slice)) = (&self.background, &self.slices) {
                    draw_three_slice(&mut self.bitmap, art, *sequence, slice);
                } else if self.direct_background {
                    if let Some((art, sequence)) = &self.background
                        && let Some((bm, _)) = art.bitmap(*sequence, 0, 0)
                    {
                        copy_bitmap(
                            &mut self.bitmap,
                            bm,
                            art.palette(),
                            0,
                            0,
                            Rect::new(0, 0, h, w),
                            0,
                        );
                    }
                } else if let Some((art, sequence)) = &self.background {
                    tile_and_bevel_rectangle(
                        &mut self.bitmap,
                        art,
                        *sequence,
                        -1,
                        Rect::new(0, 0, h, w),
                        None,
                        Some(&BACKGROUND_ORDER),
                    );
                }
                self.background_drawn = Some(self.bitmap.pixels.clone());
                self.background_draws += 1;
            }
            let focus = self.focus;
            let ctx = |focused| DrawContext {
                res,
                now_tick,
                focused,
            };
            for c in self.items.iter().rev() {
                if c.item.visible() && c.item.id != focus && c.prologue().is_none() {
                    c.draw(&ctx(false), &mut self.bitmap);
                }
            }
            if let Some(c) = self
                .items
                .iter()
                .find(|c| c.item.id == focus && c.item.visible() && c.prologue().is_none())
            {
                c.draw(&ctx(true), &mut self.bitmap);
            }
        }
        for c in &mut self.items {
            c.item.dirty = false;
        }
        self.dirty = false;
        static_dirty
    }

    pub fn draw_prologues(&self, res: &Resources, now_tick: u64, canvas: &mut Bitmap32) {
        let focus = self.focus;
        for c in self.items.iter().rev() {
            if c.item.visible()
                && let Behaviour::Prologue(prol) = &c.behaviour
            {
                let mut item = c.item.clone();
                item.rect = Rect::new(
                    item.rect.top + self.bounds.top,
                    item.rect.left + self.bounds.left,
                    item.rect.bottom + self.bounds.top,
                    item.rect.right + self.bounds.left,
                );
                let ctx = DrawContext {
                    res,
                    now_tick,
                    focused: c.item.id == focus,
                };
                use crate::controls::ControlProc;
                prol.draw(&item, &ctx, canvas);
            }
        }
    }

    pub fn gpu_prologue(&self) -> Option<(Rect, crate::controls::prol::PrologueGpuLayer<'_>)> {
        for c in self.items.iter().rev() {
            if c.item.visible()
                && let Some(prol) = c.prologue()
                && let Some(layer) = prol.gpu_layer()
            {
                let rect = Rect::new(
                    c.item.rect.top + self.bounds.top,
                    c.item.rect.left + self.bounds.left,
                    c.item.rect.bottom + self.bounds.top,
                    c.item.rect.right + self.bounds.left,
                );
                return Some((rect, layer));
            }
        }
        None
    }

    pub(super) fn place(&mut self, size: (i32, i32)) {
        let (w, h) = (self.bounds.width(), self.bounds.height());
        let centre = |screen: i32, own: i32| (screen / 2 - own / 2).max(0);
        let (across, down) = match self.flags & 0x310 {
            0 => return,
            0x100 => (true, false),
            0x200 => (false, true),
            _ => (true, true),
        };
        let (mut left, mut top) = (self.bounds.left, self.bounds.top);
        if across {
            left = centre(size.0, w);
        }
        if down {
            top = centre(size.1, h);
        }
        self.bounds = Rect::new(top, left, top + h, left + w);
    }
}

pub(super) const fn key_char(key: UiKey) -> Option<char> {
    match key {
        UiKey::Char(c) => Some(c),
        UiKey::Space => Some(' '),
        UiKey::Return => Some('\r'),
        UiKey::Tab => Some('\t'),
        UiKey::Escape => Some('\u{1b}'),
        _ => None,
    }
}
