use mandrake_tag::Rect;
use mandrake_tag::font::{
    self, Bitmap32, FontFamily, STYLE_PLAIN, TextClip, TextLocale, text_flags,
};
use mandrake_view::interface_bitmap::{self, InterfaceArt, placement};

use super::gpu::MapButtonsKey;
use super::strings::*;
use super::*;

pub(super) struct TopBarRenderParams<'a> {
    pub(super) bar_width: i32,
    pub(super) defs: &'a M3HudDialogDefs,
    pub(super) art: Option<&'a InterfaceArt>,
    pub(super) scroll_up_art: Option<&'a InterfaceArt>,
    pub(super) scroll_down_art: Option<&'a InterfaceArt>,
    pub(super) portrait_art: Option<&'a InterfaceArt>,
    pub(super) ammo_icon_art: Option<&'a InterfaceArt>,
    pub(super) font_large: Option<&'a FontFamily>,
    pub(super) font_title: Option<&'a FontFamily>,
    pub(super) font_small: Option<&'a FontFamily>,
    pub(super) locale: &'a TextLocale,
    pub(super) strings: &'a M3HudStrings,
    pub(super) title_lines: &'a [String],
    pub(super) selected_summary: Option<&'a M3SelectedUnitSummary>,
    pub(super) pause_hovered: bool,
    pub(super) pause_pressed: bool,
    pub(super) hints_hovered: bool,
    pub(super) hints_pressed: bool,
    pub(super) history_hovered: bool,
    pub(super) history_pressed: bool,
    pub(super) paused: bool,
    pub(super) hints_open: bool,
    pub(super) dialogue_history_open: bool,
    pub(super) inventory_text: Option<&'a str>,
}

pub(super) fn render_top_bar_bitmap_with_history(params: TopBarRenderParams<'_>) -> Bitmap32 {
    let TopBarRenderParams {
        bar_width,
        defs,
        art,
        scroll_up_art,
        scroll_down_art,
        portrait_art,
        ammo_icon_art,
        font_large,
        font_title,
        font_small,
        locale,
        strings,
        title_lines,
        selected_summary,
        pause_hovered,
        pause_pressed,
        hints_hovered,
        hints_pressed,
        history_hovered,
        history_pressed,
        paused,
        hints_open,
        dialogue_history_open,
        inventory_text,
    } = params;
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
pub(super) fn render_unit_set_bitmap(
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

pub(super) fn render_map_buttons_bitmap(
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

pub(super) fn render_bottom_bar_bitmap(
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

pub(super) fn blit_scroll_arrow(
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

pub(super) fn wrap_dialogue_history_lines(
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

pub(super) struct DialogueHistoryRenderParams<'a> {
    pub(super) width: i32,
    pub(super) height: i32,
    pub(super) scale: f32,
    pub(super) viewport_width: i32,
    pub(super) art: Option<&'a InterfaceArt>,
    pub(super) scroll_up_art: Option<&'a InterfaceArt>,
    pub(super) scroll_down_art: Option<&'a InterfaceArt>,
    pub(super) font_large: Option<&'a FontFamily>,
    pub(super) font_title: Option<&'a FontFamily>,
    pub(super) font_small: Option<&'a FontFamily>,
    pub(super) locale: &'a TextLocale,
    pub(super) history: &'a [String],
    pub(super) scroll_offset: usize,
    pub(super) up_hovered: bool,
    pub(super) up_pressed: bool,
    pub(super) down_hovered: bool,
    pub(super) down_pressed: bool,
}

pub(super) fn render_dialogue_history_bitmap(
    params: DialogueHistoryRenderParams<'_>,
) -> (Bitmap32, usize) {
    let DialogueHistoryRenderParams {
        width,
        height,
        scale,
        viewport_width,
        art,
        scroll_up_art,
        scroll_down_art,
        font_large,
        font_title,
        font_small,
        locale,
        history,
        scroll_offset,
        up_hovered,
        up_pressed,
        down_hovered,
        down_pressed,
    } = params;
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

pub(super) fn fill_bitmap_rect(bmp: &mut Bitmap32, rect: Rect, argb: u32) {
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

pub(super) fn blit_scaled_sequence_frame(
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
pub(super) fn render_status_bar_bitmap(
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

pub(super) fn event_banner_bitmap_height(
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

pub(super) fn console_prompt_height(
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

pub(super) fn render_event_banner_bitmap(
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

pub(super) const SUBTITLE_PAD_X: i32 = 3;
pub(super) const SUBTITLE_PAD_Y: i32 = 3;
pub(super) const SUBTITLE_MAX_HEIGHT: i32 = 220;
pub(super) const SUBTITLE_BG_ARGB: u32 = 0xff00_0000;

pub(super) fn fps_frame_rect(layout: &M3HudLayout, minimap_bottom: Option<i32>) -> Rect {
    let gap = scale_px(6, layout.scale).max(4);
    let top = minimap_bottom.unwrap_or(layout.map_bar.bottom) + gap;
    let right = layout.minimap.right.max(1);
    let bottom = layout.subtitle_bar.top.max(top + 1);
    Rect::new(top, 0, bottom, right)
}

pub(super) fn subtitle_bitmap_height(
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

pub(super) fn render_subtitle_bitmap(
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

pub(super) fn popup_band_rect(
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

pub(super) fn draw_popup_bitmap(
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

pub(super) fn render_popup_rgba(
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
