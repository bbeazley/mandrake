mod blit;
mod dialog;
mod host;
mod stack;

use mandrake_common::FourCC;
#[cfg(test)]
use mandrake_session::{UiEvent, UiKey};
#[cfg(test)]
use mandrake_tag::font::Bitmap32;
#[cfg(test)]
use mandrake_tag::{DialogDefinition, DialogItem, Rect};

#[cfg(test)]
use crate::controls::{Key, item_flags};
#[cfg(test)]
use crate::resources::Resources;

#[cfg(test)]
pub(crate) use self::blit::blit_straight_alpha_opacity;
pub(crate) use self::blit::{BlitBlend, blit, blit_alpha_opacity};
pub use self::dialog::Dialog;
pub(crate) use self::host::DialogCanvasHost;
pub use self::stack::DialogStack;

pub mod dialog_flags {
    pub const HIDDEN: u16 = 0x02;
    pub const NO_BACKGROUND: u16 = 0x04;
    pub const CENTERED: u16 = 0x10;
    pub const NO_TAB: u16 = 0x20;
    pub const CENTERED_ACROSS: u16 = 0x100;
    pub const CENTERED_DOWN: u16 = 0x200;
    pub const MODAL: u16 = 0x18;
    pub const TRANSPARENT: u16 = 0x8000;
}

const DEFAULT_BACKGROUND: i32 = 5;
const PRESS_TICKS: i32 = 3;
const DOUBLE_CLICK_TICKS: u64 = 15;
const DOUBLE_CLICK_PIXELS: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub dialog: FourCC,
    pub item: i16,
}

pub(crate) const TICKS_PER_SECOND: u64 = 30;
pub(crate) const CANVAS_BLACK: u32 = 0xff00_0000;

pub(crate) fn format_one(format: &[u8], arg: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(format.len() + arg.len());
    let mut i = 0;
    let mut used = false;
    while i < format.len() {
        if format[i] == b'%' && i + 1 < format.len() {
            match format[i + 1] {
                b'%' => {
                    out.push(b'%');
                    i += 2;
                    continue;
                }
                b's' | b'd' if !used => {
                    out.extend_from_slice(arg);
                    used = true;
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        out.push(format[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod hit_tests {
    use super::*;
    use mandrake_tag::TagLookup;

    fn item(kind: &[u8; 4], id: u32, rect: Rect) -> DialogItem {
        DialogItem {
            kind: FourCC(*kind),
            field_04: 0,
            id,
            fields_08: [0; 4],
            rect,
            name: Vec::new(),
        }
    }

    #[test]
    fn in_tfl_a_later_item_takes_a_click_over_an_earlier_one_it_overlaps() {
        let mut res = Resources::new(TagLookup::empty());
        let def = DialogDefinition {
            version: 1,
            rect: Rect::new(0, 0, 480, 640),
            items: vec![
                item(b"bitm", 1, Rect::new(0, 0, 480, 640)),
                item(b"butt", 3, Rect::new(280, 160, 300, 380)),
            ],
        };
        let click = |mut stack: DialogStack, res: &mut Resources| {
            stack.push(Dialog::new(&def, FourCC(*b"main"), 0, res));
            let mut hits = Vec::new();
            for event in [
                UiEvent::PointerMoved { x: 256, y: 288 },
                UiEvent::Button {
                    left: true,
                    pressed: true,
                },
                UiEvent::Button {
                    left: true,
                    pressed: false,
                },
            ] {
                stack.event(&event, &mut hits);
            }
            for t in 1..=10 {
                stack.tick(1, t, &mut hits);
            }
            hits.iter().map(|h| h.item).collect::<Vec<i16>>()
        };
        assert_eq!(
            click(DialogStack::tfl(), &mut res),
            [3],
            "TFL: the button, not the background under it"
        );
        assert_eq!(click(DialogStack::new(), &mut res), [1], "Myth II");
    }

    #[test]
    fn blit_clips_negative_and_overflowing_rects() {
        let mut dst = Bitmap32::new(4, 4, 0);
        let src = Bitmap32::new(4, 4, 0xffff_0000);
        blit(&mut dst, Rect::new(-2, -2, 2, 2), &src);
        assert_eq!(dst.get(0, 0), 0xffff_0000);
        assert_eq!(dst.get(1, 1), 0xffff_0000);
        assert_eq!(dst.get(2, 2), 0);
        let mut dst2 = Bitmap32::new(4, 4, 0);
        blit(&mut dst2, Rect::new(3, 3, 7, 7), &src);
        assert_eq!(dst2.get(3, 3), 0xffff_0000);
        assert_eq!(dst2.get(2, 2), 0);
        blit(&mut dst2, Rect::new(10, 10, 14, 14), &src);
        blit(&mut dst2, Rect::new(-10, -10, -6, -6), &src);
    }

    #[test]
    fn disabling_item_clears_pending_press_and_blocks_focused_input() {
        let mut res = Resources::new(TagLookup::empty());
        let def = DialogDefinition {
            version: 1,
            rect: Rect::new(0, 0, 200, 200),
            items: vec![
                item(b"butt", 1, Rect::new(10, 10, 30, 80)),
                item(b"edit", 2, Rect::new(40, 10, 60, 120)),
            ],
        };
        let mut dialog = Dialog::new(&def, FourCC(*b"test"), 0, &mut res);
        dialog.control_mut(1).unwrap().item.flags |= item_flags::SINGLE_STATE;
        dialog.press_item(1, false);
        assert!(dialog.is_press_pending());
        dialog.set_enabled(1, false);
        assert!(!dialog.is_press_pending());
        let mut hits = Vec::new();
        for t in 1..=5 {
            dialog.tick(1, t, &mut hits);
        }
        assert!(hits.is_empty());

        dialog.set_focus(2);
        dialog.set_enabled(2, false);
        dialog.text('a', &mut hits);
        dialog.key_down(
            &Key {
                key: UiKey::Backspace,
                repeat: false,
                shift: false,
                alt: false,
                now_tick: 1,
            },
            &mut hits,
        );
        assert!(dialog.edit_text_slice(2).is_empty());
        assert!(hits.is_empty());
    }

    #[test]
    fn unchanged_default_cancel_and_visibility_do_not_dirty_dialog() {
        let mut res = Resources::new(TagLookup::empty());
        let def = DialogDefinition {
            version: 1,
            rect: Rect::new(0, 0, 100, 100),
            items: vec![
                item(b"butt", 1, Rect::new(10, 10, 30, 80)),
                item(b"butt", 2, Rect::new(40, 10, 60, 80)),
            ],
        };
        let mut dialog = Dialog::new(&def, FourCC(*b"test"), 0, &mut res);
        dialog.set_default_item(1);
        dialog.set_cancel_item(2);
        dialog.redraw(&res, 0);
        assert!(!dialog.is_dirty());
        dialog.set_default_item(1);
        dialog.set_cancel_item(2);
        dialog.set_visible(1, true);
        assert!(!dialog.is_dirty());
    }

    #[test]
    fn wheel_over_dialog_background_falls_back_to_focus() {
        let mut res = Resources::new(TagLookup::empty());
        let def = DialogDefinition {
            version: 1,
            rect: Rect::new(0, 0, 200, 200),
            items: vec![item(b"list", 1, Rect::new(10, 10, 50, 100))],
        };
        let mut dialog = Dialog::new(&def, FourCC(*b"test"), 0, &mut res);
        if let Some(list) = dialog.list_mut(1) {
            for i in 0..20 {
                list.add_row(b"row", i, true);
            }
        }
        dialog.set_focus(1);
        dialog.redraw(&res, 0);
        assert!(!dialog.is_dirty());
        dialog.wheel(-1, 150, 150);
        assert!(dialog.is_dirty());
    }

    #[test]
    fn set_background_rgba_draws_exact_and_scaled_and_blends_alpha() {
        let mut res = Resources::new(TagLookup::empty());
        let def = DialogDefinition {
            version: 1,
            rect: Rect::new(0, 0, 2, 2),
            items: Vec::new(),
        };
        let mut dialog = Dialog::new(
            &def,
            FourCC(*b"insu"),
            dialog_flags::NO_BACKGROUND,
            &mut res,
        );
        let rgba_2x2 = [
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 200, 100, 50, 128,
        ];
        dialog.set_background_rgba(2, 2, &rgba_2x2);
        assert_eq!(dialog.background_draws(), 1);
        dialog.redraw(&res, 0);
        assert_eq!(dialog.bitmap().get(0, 0), 0xffff_0000);
        assert_eq!(dialog.bitmap().get(1, 0), 0xff00_ff00);
        assert_eq!(dialog.bitmap().get(0, 1), 0xff00_00ff);
        let blended = dialog.bitmap().get(1, 1);
        assert_eq!(blended >> 24, 0xff);
        assert!(((blended >> 16) & 0xff) >= 99 && ((blended >> 16) & 0xff) <= 101);

        let rgba_1x1 = [0x12, 0x34, 0x56, 255];
        dialog.set_background_rgba(1, 1, &rgba_1x1);
        assert_eq!(dialog.background_draws(), 2);
        dialog.redraw(&res, 0);
        for y in 0..2 {
            for x in 0..2 {
                assert_eq!(dialog.bitmap().get(x, y), 0xff12_3456);
            }
        }
    }

    #[test]
    fn blitters_guard_extreme_coords_overflows_and_truncated_buffers() {
        let mut canvas = Bitmap32::new(4, 4, 0xff10_2030);
        let src = Bitmap32::new(2, 2, 0x80ff_0000);

        let extreme_rects = [
            Rect::new(i32::MIN, i32::MIN, i32::MIN, i32::MIN),
            Rect::new(i32::MAX, i32::MAX, i32::MAX, i32::MAX),
            Rect::new(i32::MIN, 0, 0, 2),
            Rect::new(0, i32::MIN, 2, 0),
            Rect::new(i32::MAX - 1, i32::MAX - 1, i32::MAX, i32::MAX),
            Rect::new(-100, -100, -98, -98),
            Rect::new(4, 0, 6, 2),
            Rect::new(0, 4, 2, 6),
        ];
        for rect in extreme_rects {
            blit(&mut canvas, rect, &src);
            blit_alpha_opacity(&mut canvas, rect, &src, 200);
            blit_straight_alpha_opacity(&mut canvas, rect, &src, 200);
        }
        assert!(canvas.pixels.iter().all(|&p| p == 0xff10_2030));

        let truncated_src = Bitmap32 {
            width: 4,
            height: 4,
            pixels: vec![0xffff_ffff; 3],
        };
        let overflow_src = Bitmap32 {
            width: i32::MAX,
            height: i32::MAX,
            pixels: vec![0xffff_ffff; 1],
        };
        let zero_src = Bitmap32 {
            width: 0,
            height: 2,
            pixels: Vec::new(),
        };
        let neg_src = Bitmap32 {
            width: -2,
            height: 2,
            pixels: vec![0xffff_ffff; 4],
        };
        for bad in [&truncated_src, &overflow_src, &zero_src, &neg_src] {
            blit(&mut canvas, Rect::new(0, 0, 4, 4), bad);
            blit_alpha_opacity(&mut canvas, Rect::new(0, 0, 4, 4), bad, 255);
            blit_straight_alpha_opacity(&mut canvas, Rect::new(0, 0, 4, 4), bad, 255);
        }
        assert!(canvas.pixels.iter().all(|&p| p == 0xff10_2030));

        let mut truncated_dst = Bitmap32 {
            width: 4,
            height: 4,
            pixels: vec![0xff00_0000; 2],
        };
        blit(&mut truncated_dst, Rect::new(0, 0, 2, 2), &src);
        blit_alpha_opacity(&mut truncated_dst, Rect::new(0, 0, 2, 2), &src, 255);
        blit_straight_alpha_opacity(&mut truncated_dst, Rect::new(0, 0, 2, 2), &src, 255);
        assert_eq!(truncated_dst.pixels, [0xff00_0000; 2]);
    }

    #[test]
    fn blit_blended_matches_opaque_and_straight_alpha_math() {
        let src = Bitmap32::new(2, 2, 0x80c8_6432);

        let mut opaque_dst = Bitmap32::new(2, 2, 0xff00_0000);
        blit_alpha_opacity(&mut opaque_dst, Rect::new(0, 0, 2, 2), &src, 0);
        assert!(opaque_dst.pixels.iter().all(|&p| p == 0xff00_0000));
        blit_alpha_opacity(&mut opaque_dst, Rect::new(0, 0, 2, 2), &src, 255);
        for &px in &opaque_dst.pixels {
            assert_eq!(px >> 24, 0xff);
            assert_eq!((px >> 16) & 0xff, (0xc8 * 0x80 + 127) / 255);
            assert_eq!((px >> 8) & 0xff, (0x64 * 0x80 + 127) / 255);
            assert_eq!(px & 0xff, (0x32 * 0x80 + 127) / 255);
        }

        let mut straight_dst = Bitmap32::new(2, 2, 0x0000_0000);
        blit_straight_alpha_opacity(&mut straight_dst, Rect::new(0, 0, 2, 2), &src, 255);
        assert!(straight_dst.pixels.iter().all(|&p| p == 0x80c8_6432));

        let overlay = Bitmap32::new(2, 2, 0x8000_ff00);
        blit_straight_alpha_opacity(&mut straight_dst, Rect::new(0, 0, 2, 2), &overlay, 255);
        for &px in &straight_dst.pixels {
            let out_a = px >> 24;
            assert!(out_a > 0x80 && out_a < 0xff, "unexpected alpha {out_a:#x}");
            assert!(((px >> 8) & 0xff) > 0x64);
        }
    }

    #[test]
    fn dialog_canvas_host_tracks_revisions_ticks_and_static_cache() {
        let mut host = DialogCanvasHost::new((8, 6));
        assert_eq!(host.canvas_size(), (8, 6));
        assert_eq!(host.window(), (8, 6));
        assert_eq!(host.revision(), 0);
        assert_eq!(host.static_revision(), 0);
        assert_eq!(host.advance_tick(100), (3, 0));
        assert_eq!(host.advance_tick(200), (6, 3));
        assert_eq!(host.now_tick(), 6);

        let _ = host.canvas_or_init(|| Bitmap32::new(8, 6, 0xff11_2233));
        assert!(host.has_cached_canvas());
        host.set_window_invalidating((16, 12));
        assert!(!host.has_cached_canvas());
        assert_eq!(host.window(), (16, 12));

        let mut draws = 0;
        host.compose_static_with((8, 6), CANVAS_BLACK, |_| draws += 1);
        host.compose_static_with((8, 6), CANVAS_BLACK, |_| draws += 1);
        assert_eq!(draws, 1);

        host.mark_dirty(true, false);
        assert_eq!(host.revision(), 1);
        assert_eq!(host.static_revision(), 0);
        host.compose_static_with((8, 6), CANVAS_BLACK, |_| draws += 1);
        assert_eq!(draws, 1);

        host.mark_dirty(true, true);
        assert_eq!(host.revision(), 2);
        assert_eq!(host.static_revision(), 2);
        host.compose_static_with((10, 8), CANVAS_BLACK, |_| draws += 1);
        assert_eq!(draws, 2);
        assert_eq!(
            (host.static_canvas().width, host.static_canvas().height),
            (10, 8)
        );

        let _ = host.canvas_or_init(|| Bitmap32::new(10, 8, 0xff22_3344));
        assert!(host.has_cached_canvas());
        let rev_before_reset = host.revision();
        let static_rev_before_reset = host.static_revision();
        host.reset();
        assert_eq!(host.now_tick(), 0);
        assert!(!host.has_cached_canvas());
        assert!(host.revision() > rev_before_reset);
        assert_eq!(host.static_revision(), host.revision());
        assert!(host.static_revision() > static_rev_before_reset);
        host.compose_static_with((10, 8), CANVAS_BLACK, |_| draws += 1);
        assert_eq!(draws, 3);
    }
}
