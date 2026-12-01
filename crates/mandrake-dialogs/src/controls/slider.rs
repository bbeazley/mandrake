use std::sync::Arc;

use mandrake_common::FourCC;
use mandrake_session::UiKey;
use mandrake_tag::Rect;
use mandrake_tag::font::{Bitmap32, RgbColor};
use mandrake_view::interface_bitmap::{InterfaceArt, draw_bitmap_from_sequence};

use super::list::{fill_rect, frame_rect};
use super::{Click, ControlProc, DrawContext, ItemState, Key};
use crate::resources::Resources;

pub const THUMB_ART_ID: FourCC = FourCC(*b"NS04");

const DEFAULT_THUMB_WIDTH: i32 = 24;
const TRACK_FILL: RgbColor = [0x2000, 0x2000, 0x2000];
const TRACK_BORDER: RgbColor = [0x8000, 0x7000, 0x5000];
const THUMB_IDLE: RgbColor = [0xc000, 0xa800, 0x7000];
const THUMB_ACTIVE: RgbColor = [0xf7f7, 0xe9e9, 0xa7a7];
const THUMB_BORDER: RgbColor = [0x0000, 0x0000, 0x0000];

pub struct Slider {
    min: i32,
    max: i32,
    value: i32,
    dragging: bool,
    track_click_lock: bool,
    wants_focus: bool,
    thumb_art: Option<Arc<InterfaceArt>>,
    normal_sequence: i32,
    active_sequence: i32,
    track_art: Option<(Arc<InterfaceArt>, i32)>,
}

impl Slider {
    pub fn new(item: &mut ItemState, res: &mut Resources) -> Self {
        item.dirty = true;
        let thumb_art = res.art(THUMB_ART_ID);
        Self {
            min: 0,
            max: 0,
            value: 0,
            dragging: false,
            track_click_lock: false,
            wants_focus: false,
            thumb_art,
            normal_sequence: 0,
            active_sequence: 1,
            track_art: None,
        }
    }

    pub const fn min(&self) -> i32 {
        self.min
    }

    pub const fn max(&self) -> i32 {
        self.max
    }

    pub const fn value(&self) -> i32 {
        self.value
    }

    pub const fn is_dragging(&self) -> bool {
        self.dragging
    }

    pub fn set_range(&mut self, item: &mut ItemState, min: i32, max: i32) {
        let max = max.max(min);
        let clamped = self.value.clamp(min, max);
        if self.min != min || self.max != max || self.value != clamped {
            self.min = min;
            self.max = max;
            self.value = clamped;
            item.dirty = true;
        }
    }

    pub fn set_value(&mut self, item: &mut ItemState, value: i32) {
        self.set_value_internal(item, value);
    }

    pub fn set_range_and_value(&mut self, item: &mut ItemState, min: i32, max: i32, value: i32) {
        let max = max.max(min);
        let clamped = value.clamp(min, max);
        if self.min != min || self.max != max || self.value != clamped {
            self.min = min;
            self.max = max;
            self.value = clamped;
            item.dirty = true;
        }
    }

    pub fn set_thumb_art(
        &mut self,
        item: &mut ItemState,
        art: Option<Arc<InterfaceArt>>,
        normal_sequence: i32,
        active_sequence: i32,
    ) {
        self.thumb_art = art;
        self.normal_sequence = normal_sequence;
        self.active_sequence = active_sequence;
        item.dirty = true;
    }

    pub fn set_track_art(
        &mut self,
        item: &mut ItemState,
        art: Option<Arc<InterfaceArt>>,
        sequence: i32,
    ) {
        self.track_art = art.map(|a| (a, sequence));
        item.dirty = true;
    }

    fn set_value_internal(&mut self, item: &mut ItemState, value: i32) -> bool {
        let clamped = value.clamp(self.min, self.max);
        if self.value != clamped {
            self.value = clamped;
            item.dirty = true;
            true
        } else {
            false
        }
    }

    fn thumb_width(&self, rect: Rect) -> i32 {
        let max_w = rect.width().max(1);
        let art_w = self
            .thumb_art
            .as_ref()
            .and_then(|art| art.bitmap(self.normal_sequence, 0, 0))
            .map(|(bm, _)| bm.width)
            .filter(|&w| w > 0);
        art_w.unwrap_or(DEFAULT_THUMB_WIDTH).clamp(1, max_w)
    }

    pub fn thumb_rect(&self, rect: Rect) -> Rect {
        let tw = self.thumb_width(rect);
        let travel = (rect.width() - tw).max(0);
        let span = self.max - self.min;
        let offset = if span > 0 {
            ((i64::from(self.value - self.min) * i64::from(travel)) / i64::from(span)) as i32
        } else {
            0
        };
        let left = rect.left + offset;
        Rect::new(rect.top, left, rect.bottom, left + tw)
    }

    fn value_for_x(&self, rect: Rect, x: i32) -> i32 {
        let span = self.max - self.min;
        if span <= 0 {
            return self.min;
        }
        let tw = self.thumb_width(rect);
        let travel = (rect.width() - tw).max(0);
        if travel == 0 {
            return self.min;
        }
        let rel = i64::from((x - rect.left - tw / 2).clamp(0, travel));
        let step = (rel * i64::from(span) + i64::from(travel) / 2) / i64::from(travel);
        (self.min + step as i32).clamp(self.min, self.max)
    }
}

impl ControlProc for Slider {
    fn draw(&self, item: &ItemState, ctx: &DrawContext<'_>, bitmap: &mut Bitmap32) {
        let rect = item.rect;
        if rect.width() <= 0 || rect.height() <= 0 {
            return;
        }
        let transparency = if item.enabled() { 0 } else { 0x8000 };
        let thumb = self.thumb_rect(rect);

        if let Some((art, seq)) = &self.track_art {
            draw_bitmap_from_sequence(bitmap, art, *seq, 0, 0, rect, 0, 0, transparency);
        }

        if let Some(art) = &self.thumb_art {
            let active = (self.dragging || item.pressed) && item.enabled();
            let seq = if active
                && self.active_sequence >= 0
                && art.coll.sequence(self.active_sequence as usize).is_some()
            {
                self.active_sequence
            } else {
                self.normal_sequence
            };
            draw_bitmap_from_sequence(bitmap, art, seq, 0, 0, thumb, 0, 0, transparency);
            return;
        }

        let track_h = (rect.height() / 4).clamp(4, rect.height());
        let track_top = rect.top + (rect.height() - track_h) / 2;
        let track_rect = Rect::new(track_top, rect.left, track_top + track_h, rect.right);
        fill_rect(bitmap, TRACK_FILL, track_rect, transparency);
        frame_rect(bitmap, TRACK_BORDER, track_rect, transparency);

        let thumb_color = if (self.dragging || item.pressed || ctx.focused) && item.enabled() {
            THUMB_ACTIVE
        } else {
            THUMB_IDLE
        };
        fill_rect(bitmap, thumb_color, thumb, transparency);
        frame_rect(bitmap, THUMB_BORDER, thumb, transparency);
    }

    fn click(&mut self, item: &mut ItemState, click: &Click) -> bool {
        // After a single-step click on the track outside the thumb, ignore held frames until release
        // so holding the button does not repeatedly jump across steps.
        if self.track_click_lock {
            if !click.held {
                self.track_click_lock = false;
                item.set_pressed(false);
                item.dirty = true;
                return true;
            }
            return false;
        }

        if !click.held {
            let was_dragging = self.dragging;
            self.dragging = false;
            item.set_pressed(false);
            item.dirty = true;
            return was_dragging || item.rect.contains(click.point.0, click.point.1);
        }

        if self.dragging {
            let next = self.value_for_x(item.rect, click.point.0);
            self.set_value_internal(item, next);
            return false;
        }

        let thumb = self.thumb_rect(item.rect);
        if thumb.contains(click.point.0, click.point.1) {
            self.dragging = true;
            self.wants_focus = true;
            item.set_pressed(true);
            item.dirty = true;
            return false;
        }

        if item.rect.contains(click.point.0, click.point.1) {
            let delta = if click.point.0 < thumb.left { -1 } else { 1 };
            self.set_value_internal(item, self.value + delta);
            self.track_click_lock = true;
            self.wants_focus = true;
            item.dirty = true;
        }
        false
    }

    fn key(&mut self, item: &mut ItemState, key: &Key) -> bool {
        let next = match key.key {
            UiKey::Left | UiKey::Down => self.value.saturating_sub(1),
            UiKey::Right | UiKey::Up => self.value.saturating_add(1),
            UiKey::Home => self.min,
            UiKey::End => self.max,
            _ => return false,
        };
        self.set_value_internal(item, next)
    }

    fn can_focus(&self, item: &ItemState) -> bool {
        item.live()
    }

    fn focus(&mut self, item: &mut ItemState, _focused: bool) -> bool {
        item.dirty = true;
        true
    }

    fn wheel(&mut self, item: &mut ItemState, delta: i32) -> bool {
        if delta == 0 {
            return false;
        }
        self.set_value_internal(item, self.value + delta.signum())
    }

    fn take_focus_request(&mut self) -> bool {
        std::mem::take(&mut self.wants_focus)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controls::{Behaviour, Control};
    use crate::core::{Dialog, DialogStack, Hit, dialog_flags};
    use mandrake_session::UiEvent;
    use mandrake_tag::{DialogDefinition, DialogItem};

    fn make_slider_dialog(rect: Rect, min: i32, max: i32, value: i32) -> (DialogStack, Resources) {
        let mut res = Resources::from_source(|_, _| None);
        let def = DialogDefinition {
            version: 1,
            rect: Rect::new(0, 0, 200, 600),
            items: vec![DialogItem {
                kind: FourCC(*b"slid"),
                field_04: 0,
                id: 1,
                fields_08: [0; 4],
                rect,
                name: Vec::new(),
            }],
        };
        let mut dlg = Dialog::new(
            &def,
            FourCC(*b"newr"),
            dialog_flags::NO_BACKGROUND,
            &mut res,
        );
        let (item, slider) = dlg.control_mut(1).unwrap().slider_mut().unwrap();
        slider.set_range_and_value(item, min, max, value);
        let mut stack = DialogStack::new();
        stack.push(dlg);
        (stack, res)
    }

    fn slider_val(stack: &DialogStack) -> i32 {
        stack
            .top()
            .unwrap()
            .control(1)
            .unwrap()
            .slider()
            .unwrap()
            .value()
    }

    #[test]
    fn track_click_steps_once_and_locks_until_release() {
        let rect = Rect::new(20, 50, 60, 550);
        let (mut stack, _res) = make_slider_dialog(rect, 0, 4, 2);
        let mut hits = Vec::new();

        // Click to the right of the thumb -> increments by 1 (2 -> 3).
        stack.event(&UiEvent::PointerMoved { x: 520, y: 40 }, &mut hits);
        stack.event(
            &UiEvent::Button {
                left: true,
                pressed: true,
            },
            &mut hits,
        );
        assert_eq!(slider_val(&stack), 3);

        // Holding and moving on the track must not step again before release.
        stack.event(&UiEvent::PointerMoved { x: 530, y: 40 }, &mut hits);
        stack.tick(1, 1, &mut hits);
        assert_eq!(slider_val(&stack), 3);
        assert!(hits.is_empty());

        // Release emits a Hit.
        stack.event(
            &UiEvent::Button {
                left: true,
                pressed: false,
            },
            &mut hits,
        );
        stack.tick(1, 2, &mut hits);
        assert_eq!(
            hits,
            vec![Hit {
                dialog: FourCC(*b"newr"),
                item: 1
            }]
        );

        // Click to the left of the thumb -> decrements by 1 (3 -> 2).
        hits.clear();
        stack.event(&UiEvent::PointerMoved { x: 60, y: 40 }, &mut hits);
        stack.event(
            &UiEvent::Button {
                left: true,
                pressed: true,
            },
            &mut hits,
        );
        assert_eq!(slider_val(&stack), 2);
    }

    #[test]
    fn dragging_thumb_snaps_across_discrete_steps() {
        let rect = Rect::new(20, 50, 60, 550);
        let (mut stack, _res) = make_slider_dialog(rect, 0, 4, 0);
        let mut hits = Vec::new();

        let thumb = stack
            .top()
            .unwrap()
            .control(1)
            .unwrap()
            .slider()
            .unwrap()
            .thumb_rect(rect);
        let cx = thumb.left + thumb.width() / 2;
        let cy = thumb.top + thumb.height() / 2;

        stack.event(&UiEvent::PointerMoved { x: cx, y: cy }, &mut hits);
        stack.event(
            &UiEvent::Button {
                left: true,
                pressed: true,
            },
            &mut hits,
        );
        assert!(
            stack
                .top()
                .unwrap()
                .control(1)
                .unwrap()
                .slider()
                .unwrap()
                .is_dragging()
        );
        assert_eq!(slider_val(&stack), 0);

        // Drag to midpoint -> step 2.
        stack.event(&UiEvent::PointerMoved { x: 300, y: cy }, &mut hits);
        assert_eq!(slider_val(&stack), 2);

        // Drag past right edge -> clamps to 4.
        stack.event(&UiEvent::PointerMoved { x: 590, y: cy }, &mut hits);
        assert_eq!(slider_val(&stack), 4);

        // Drag past left edge -> clamps to 0.
        stack.event(&UiEvent::PointerMoved { x: 0, y: cy }, &mut hits);
        assert_eq!(slider_val(&stack), 0);

        // Drag to 75% -> step 3, then release and verify Hit.
        stack.event(&UiEvent::PointerMoved { x: 420, y: cy }, &mut hits);
        assert_eq!(slider_val(&stack), 3);
        stack.event(
            &UiEvent::Button {
                left: true,
                pressed: false,
            },
            &mut hits,
        );
        stack.tick(1, 1, &mut hits);
        assert!(
            !stack
                .top()
                .unwrap()
                .control(1)
                .unwrap()
                .slider()
                .unwrap()
                .is_dragging()
        );
        assert_eq!(
            hits,
            vec![Hit {
                dialog: FourCC(*b"newr"),
                item: 1
            }]
        );
    }

    #[test]
    fn keyboard_and_wheel_navigation_clamps_and_reports_hits() {
        let rect = Rect::new(20, 50, 60, 550);
        let (mut stack, _res) = make_slider_dialog(rect, 0, 4, 1);
        let mut hits = Vec::new();

        let press_key = |stack: &mut DialogStack, key: UiKey, hits: &mut Vec<Hit>| {
            stack.event(
                &UiEvent::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    shift: false,
                    alt: false,
                },
                hits,
            );
        };

        press_key(&mut stack, UiKey::Right, &mut hits);
        assert_eq!(slider_val(&stack), 2);
        assert_eq!(hits.len(), 1);

        press_key(&mut stack, UiKey::End, &mut hits);
        assert_eq!(slider_val(&stack), 4);
        assert_eq!(hits.len(), 2);

        // Pressing Right at max does not emit a spurious hit.
        press_key(&mut stack, UiKey::Right, &mut hits);
        assert_eq!(slider_val(&stack), 4);
        assert_eq!(hits.len(), 2);

        press_key(&mut stack, UiKey::Left, &mut hits);
        assert_eq!(slider_val(&stack), 3);
        assert_eq!(hits.len(), 3);

        press_key(&mut stack, UiKey::Home, &mut hits);
        assert_eq!(slider_val(&stack), 0);
        assert_eq!(hits.len(), 4);

        // Wheel over the slider steps the value.
        stack.event(&UiEvent::PointerMoved { x: 200, y: 40 }, &mut hits);
        stack.event(&UiEvent::Wheel(1), &mut hits);
        assert_eq!(slider_val(&stack), 1);
        stack.event(&UiEvent::Wheel(-1), &mut hits);
        assert_eq!(slider_val(&stack), 0);
    }

    #[test]
    fn fallback_draw_renders_non_empty_pixels() {
        let rect = Rect::new(20, 50, 60, 550);
        let (mut stack, res) = make_slider_dialog(rect, 0, 4, 2);
        stack.redraw(&res, 0);
        let bmp = stack.top().unwrap().bitmap();
        assert!(bmp.pixels.iter().any(|&p| p != 0xff00_0000));
    }

    #[test]
    fn list_fourccs_map_to_list_behaviour() {
        let mut res = Resources::from_source(|_, _| None);
        for kind in [b"lstm", b"lstg", b"plli"] {
            let item = DialogItem {
                kind: FourCC(*kind),
                field_04: 0,
                id: 10,
                fields_08: [0; 4],
                rect: Rect::new(0, 0, 100, 200),
                name: Vec::new(),
            };
            let ctrl = Control::new(&item, &mut res);
            assert!(
                matches!(ctrl.behaviour, Behaviour::List(_)),
                "expected {:?} to map to Behaviour::List",
                std::str::from_utf8(kind)
            );
        }
    }
}
