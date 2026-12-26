use std::sync::Arc;

use mandrake_common::FourCC;
use mandrake_tag::font::{RgbColor, text_flags};
use mandrake_view::interface_bitmap::InterfaceArt;

use super::*;
use crate::controls::button::button_flags;
use crate::controls::edit::edit_flags;
use crate::core::{Dialog, DialogStack, dialog_flags};
use crate::m3::{
    PARCHMENT_HEADER_INK, PARCHMENT_INK, decode_art_frame_rgba, open_panel, style_static_colored,
};
use crate::resources::Resources;

pub(super) fn mult_line(res: &mut Resources, index: usize, fallback: &[u8]) -> Vec<u8> {
    let line = res.raw_string_line(STLI_MULT, index);
    if line.is_empty() {
        fallback.to_vec()
    } else {
        line.to_vec()
    }
}

pub(crate) fn style_m3_button_seq(
    dialog: &mut Dialog,
    item_id: i16,
    art: Option<Arc<InterfaceArt>>,
    sequence: i32,
    font_slot: usize,
    color: RgbColor,
    res: &Resources,
) {
    let family = res.m3_font(font_slot).cloned();
    if let Some((item, button)) = dialog.control_mut(item_id).and_then(|c| c.button_mut()) {
        button.set_flags(button_flags::TOP_LEFT | button_flags::NO_SHADOW);
        button.set_shape(item, art, sequence);
        button.set_text_color(item, color);
        button.set_font(item, family);
    }
}

pub(crate) fn style_m3_checkbox(
    dialog: &mut Dialog,
    item_id: i16,
    font_slot: usize,
    color: RgbColor,
    res: &mut Resources,
) {
    let art = res.art(CHECK_ART);
    let family = res.m3_font(font_slot).cloned();
    if let Some((item, button)) = dialog.control_mut(item_id).and_then(|c| c.button_mut()) {
        button.set_flags(
            button_flags::SHAPE_LEFT
                | button_flags::TOP_LEFT
                | button_flags::NO_SHADOW
                | button_flags::STATE_WHEN_DISABLED,
        );
        button.set_checked_shape(item, art, 0, 1);
        button.set_text_color(item, color);
        button.set_font(item, family);
    }
}

pub(crate) fn style_m3_edit(
    dialog: &mut Dialog,
    item_id: i16,
    font_slot: usize,
    color: RgbColor,
    max_len: usize,
    res: &Resources,
) {
    let family = res.m3_font(font_slot).cloned();
    if let Some((item, edit)) = dialog.control_mut(item_id).and_then(|c| c.edit_mut()) {
        edit.set_font(item, family);
        edit.set_color(item, color);
        edit.set_flag(item, edit_flags::NO_BOX, true);
        edit.set_flag(item, edit_flags::FOCUS_RING, false);
        edit.set_max_length(max_len);
    }
}

pub(crate) fn open_okdi(
    title: &[u8],
    message: &[u8],
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<FourCC> {
    if let Some(mut dialog) = open_panel(
        OKDI,
        Some(OKDI_BG),
        dialog_flags::MODAL | dialog_flags::TRANSPARENT | dialog_flags::CENTERED,
        res,
    ) {
        let art = res.art(OKDI_BTN_ART);
        style_m3_button_seq(&mut dialog, OKDI_OK, art, 0, 3, PARCHMENT_HEADER_INK, res);
        dialog.set_static_text(OKDI_TITLE, title);
        dialog.set_static_text(OKDI_MESSAGE, message);
        style_static_colored(
            &mut dialog,
            OKDI_TITLE,
            4,
            PARCHMENT_HEADER_INK,
            Some(text_flags::CENTER | text_flags::COLOR_CODES),
            res,
        );
        style_static_colored(
            &mut dialog,
            OKDI_MESSAGE,
            3,
            PARCHMENT_INK,
            Some(
                text_flags::CENTER
                    | text_flags::MIDDLE
                    | text_flags::WRAP
                    | text_flags::COLOR_CODES,
            ),
            res,
        );
        dialog.set_default_item(OKDI_OK);
        dialog.set_cancel_item(OKDI_OK);
        stack.push(dialog);
        return Some(OKDI);
    }
    let mut dialog = open_panel(
        PRDN,
        Some(PRDN_BG),
        dialog_flags::MODAL | dialog_flags::CENTERED,
        res,
    )?;
    dialog.set_static_text(PRDB_TEXT, message);
    dialog.set_button_caption(PRDB_CANCEL, b"OK");
    dialog.set_default_item(PRDB_CANCEL);
    dialog.set_cancel_item(PRDB_CANCEL);
    stack.push(dialog);
    Some(PRDN)
}

pub(crate) fn open_progress_modal(
    message: &[u8],
    with_bar: bool,
    cancellable: bool,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<(FourCC, i16, i16, i16)> {
    if let Some(mut dialog) = open_panel(
        PROG,
        Some(OKDI_BG),
        dialog_flags::MODAL | dialog_flags::TRANSPARENT | dialog_flags::CENTERED,
        res,
    ) {
        let art = res.art(OKDI_BTN_ART);
        style_m3_button_seq(
            &mut dialog,
            PROG_CANCEL,
            art,
            0,
            3,
            PARCHMENT_HEADER_INK,
            res,
        );
        dialog.set_static_text(PROG_TEXT, message);
        style_static_colored(
            &mut dialog,
            PROG_TEXT,
            3,
            PARCHMENT_INK,
            Some(
                text_flags::CENTER
                    | text_flags::MIDDLE
                    | text_flags::WRAP
                    | text_flags::COLOR_CODES,
            ),
            res,
        );
        dialog.set_visible(PROG_BAR, with_bar);
        dialog.set_visible(PROG_CANCEL, cancellable);
        dialog.set_enabled(PROG_CANCEL, cancellable);
        if cancellable {
            dialog.set_cancel_item(PROG_CANCEL);
        }
        stack.push(dialog);
        return Some((PROG, PROG_TEXT, PROG_BAR, PROG_CANCEL));
    }
    let id = if with_bar { PRDB } else { PRDN };
    let mut dialog = open_panel(
        id,
        Some(PRDN_BG),
        dialog_flags::MODAL | dialog_flags::CENTERED,
        res,
    )?;
    dialog.set_static_text(PRDB_TEXT, message);
    dialog.set_visible(PRDB_CANCEL, cancellable);
    dialog.set_enabled(PRDB_CANCEL, cancellable);
    if cancellable {
        dialog.set_cancel_item(PRDB_CANCEL);
    }
    stack.push(dialog);
    Some((id, PRDB_TEXT, PRDB_BAR, PRDB_CANCEL))
}

pub(crate) fn update_progress_modal(
    stack: &mut DialogStack,
    dialog_id: FourCC,
    text_id: i16,
    bar_id: i16,
    text: Option<&[u8]>,
    fraction: Option<i16>,
) {
    let Some(dialog) = stack.find_mut(dialog_id) else {
        return;
    };
    if let Some(line) = text {
        dialog.set_static_text(text_id, line);
    }
    if let Some(frac) = fraction
        && let Some((item, bar)) = dialog.control_mut(bar_id).and_then(|c| c.progress_mut())
    {
        bar.set_fraction(item, frac.clamp(0, 0x100));
    }
}

pub(super) fn compose_flag_rgba(
    colors: [[u16; 4]; 2],
    icon: i16,
    flag: Option<&InterfaceArt>,
    mask: Option<&InterfaceArt>,
    nepi: Option<&InterfaceArt>,
) -> Option<(u32, u32, Vec<u8>)> {
    let flag = flag?;
    let (bm, _) = flag.bitmap(0, 0, 0)?;
    let (w, h, mut rgba) = decode_art_frame_rgba(flag, bm)?;
    let mask_rgba = mask.and_then(|m| {
        let (mb, _) = m.bitmap(0, 0, 0)?;
        decode_art_frame_rgba(m, mb)
    });
    let primary = [
        (colors[0][0] >> 8) as u32,
        (colors[0][1] >> 8) as u32,
        (colors[0][2] >> 8) as u32,
    ];
    let secondary = [
        (colors[1][0] >> 8) as u32,
        (colors[1][1] >> 8) as u32,
        (colors[1][2] >> 8) as u32,
    ];
    let primary = if primary == [0, 0, 0] {
        [180, 48, 36]
    } else {
        primary
    };
    let secondary = if secondary == [0, 0, 0] {
        [220, 195, 110]
    } else {
        secondary
    };
    let total = (w as usize) * (h as usize);
    for i in 0..total {
        let off = i * 4;
        if rgba[off + 3] == 0 {
            continue;
        }
        let shade = u32::from(rgba[off]);
        let use_secondary = mask_rgba.as_ref().is_some_and(|(mw, mh, mpx)| {
            *mw == w && *mh == h && mpx[off + 3] > 0 && mpx[off] > 127
        });
        let tint = if use_secondary { secondary } else { primary };
        rgba[off] = ((tint[0] * shade + 127) / 255) as u8;
        rgba[off + 1] = ((tint[1] * shade + 127) / 255) as u8;
        rgba[off + 2] = ((tint[2] * shade + 127) / 255) as u8;
    }

    if let Some(nepi) = nepi
        && let Some((ib, _)) = nepi.bitmap(0, -1, i32::from(icon))
        && ib.width > 0
        && ib.height > 0
    {
        let palette = nepi.coll.palette_of_colors(&colors);
        let scale = 4i32;
        let iw = ib.width * scale;
        let ih = ib.height * scale;
        let x0 = (w as i32 - iw) / 2;
        let y0 = (h as i32 - ih) / 2;
        for sy in 0..ib.height {
            for sx in 0..ib.width {
                let Some((idx, _)) = ib.pixels[(sy * ib.width + sx) as usize] else {
                    continue;
                };
                let c = palette
                    .get(usize::from(idx))
                    .copied()
                    .unwrap_or([0, 0, 0, 255]);
                if c[3] == 0 {
                    continue;
                }
                for dy in 0..scale {
                    let y = y0 + sy * scale + dy;
                    if !(0..h as i32).contains(&y) {
                        continue;
                    }
                    for dx in 0..scale {
                        let x = x0 + sx * scale + dx;
                        if !(0..w as i32).contains(&x) {
                            continue;
                        }
                        let off = ((y as usize) * (w as usize) + (x as usize)) * 4;
                        if rgba[off + 3] == 0 {
                            continue;
                        }
                        rgba[off] = c[0];
                        rgba[off + 1] = c[1];
                        rgba[off + 2] = c[2];
                    }
                }
            }
        }
    }
    Some((w, h, rgba))
}

pub(super) fn update_flag_preview(
    dialog: &mut Dialog,
    colors: [[u16; 4]; 2],
    icon: i16,
    flag: Option<&InterfaceArt>,
    mask: Option<&InterfaceArt>,
    nepi: Option<&InterfaceArt>,
) {
    if let Some((w, h, rgba)) = compose_flag_rgba(colors, icon, flag, mask, nepi)
        && let Some((item, bmp)) = dialog.control_mut(LANN_FLAG).and_then(|c| c.bitmap_mut())
    {
        bmp.set_rgba(item, w, h, rgba);
    }
}
