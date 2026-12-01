//! Mandrake Preferences dialog modeled directly on Myth II 1.8.5's `!prf` layout.

use mandrake_common::FourCC;
use mandrake_session::{Action, PreferencesPreset, PreferencesState, Screen, UiScalePref};
use mandrake_tag::font::{STYLE_BOLD, STYLE_PLAIN, text_flags};
use mandrake_tag::{DialogDefinition, Rect};

use super::controls::{ControlsModal, ControlsOutcome};
use super::{OpenScreen, ScreenFrame, main_menu};
use crate::controls::button::button_flags;
use crate::controls::list::list_flags;
use crate::core::{Dialog, DialogStack, dialog_flags};
use crate::resources::{BAIE, Resources};

pub const PREF: FourCC = FourCC(*b"!prf");
const TFL_PREF_ART: FourCC = FourCC(*b"inmp");
const BUTT: FourCC = FourCC(*b"butt");
const CHEK: FourCC = FourCC(*b"chek");
const SLID: FourCC = FourCC(*b"slid");
const SLST: FourCC = FourCC(*b"slst");
const STAT: FourCC = FourCC(*b"stat");

const DIALOG_W: i32 = 640;
const DIALOG_H: i32 = 480;
const TFL_DIALOG_W: i32 = 560;
const TFL_DIALOG_H: i32 = 358;
const SLIDER_THUMB_SEQ: i32 = 14;
const ARROW_BUTTON_SEQ: i32 = 19;
const DOUBLE_ARROW_SEQ: i32 = 15;

pub const OK: i16 = 1;
pub const CANCEL: i16 = 2;
pub const CONTROLS: i16 = 4;
pub const DEFAULTS: i16 = 5;
pub const VOLUME_LBL: i16 = 6;
pub const VOLUME_SLIDER: i16 = 7;

// Graphics well (left)
pub const FULLSCREEN: i16 = 12;
pub const DETAIL_TEXTURES: i16 = 13;
pub const TEN_BIT: i16 = 14;
pub const LIGHTING: i16 = 15;
pub const FOG: i16 = 16;
pub const FPS_CAP: i16 = 17;
pub const HDR: i16 = 19;
pub const PRESET_LBL: i16 = 21;
pub const PRESET_LIST: i16 = 22;
pub const UI_SCALE_LBL: i16 = 23;
pub const UI_SCALE_LIST: i16 = 24;
pub const GAMMA_LBL: i16 = 25;
pub const GAMMA_SLIDER: i16 = 26;
pub const DETAIL_SHADOWS: i16 = 38;
pub const VSYNC: i16 = 39;
pub const HD_SPRITES: i16 = 41;

// Sound well (top-right)
pub const TFL_SOUND_RULES: i16 = 37;
pub const VOLUME_INFO: i16 = 100;

// Options well (bottom-right)
pub const LANDSCAPE: i16 = 110;
pub const UI_FILTER: i16 = 111;
pub const SPRITE_FILTER: i16 = 112;
pub const WATER: i16 = 113;
pub const MENU_ART: i16 = 114;
pub const CUTSCENE_FILTER: i16 = 115;
pub const CONTROL_BAR: i16 = 116;
pub const CUTSCENE_HD: i16 = 117;
pub const TFL_STATUS_BAR: i16 = 118;
pub const TFL_SELECTION: i16 = 119;
pub const TFL_SMOOTHING: i16 = 120;
pub const TFL_HOVER_FRAMES: i16 = 121;
pub const TFL_SPRITE_INTERP: i16 = 122;

// Restart notice (between Options well and Cancel/OK)
pub const RESTART_NOTE: i16 = 130;

// Fallback headings when `.256 !prf` is unavailable (e.g. TFL or art-less tests).
const FALLBACK_TITLE: i16 = 140;
const FALLBACK_GRAPHICS: i16 = 141;
const FALLBACK_SOUND: i16 = 142;
const FALLBACK_OPTIONS: i16 = 143;

const MYTH2_PRESET_ROWS: [PreferencesPreset; 4] = [
    PreferencesPreset::ModernRetro,
    PreferencesPreset::TwiceBornHd,
    PreferencesPreset::Original,
    PreferencesPreset::Custom,
];

const TFL_PRESET_ROWS: [PreferencesPreset; 3] = [
    PreferencesPreset::ModernRetro,
    PreferencesPreset::Original,
    PreferencesPreset::Custom,
];

const UI_SCALE_ROWS: [UiScalePref; 9] = [
    UiScalePref::Native,
    UiScalePref::Pct100,
    UiScalePref::Pct125,
    UiScalePref::Pct150,
    UiScalePref::Pct175,
    UiScalePref::Pct200,
    UiScalePref::Pct250,
    UiScalePref::Pct300,
    UiScalePref::Fit768p,
];

pub fn open(
    data: &PreferencesState,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    main_menu::push_behind(res, stack);
    open_modal(data, false, res, stack)
}

pub fn open_modal(
    data: &PreferencesState,
    is_tfl: bool,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    let bg_art = if is_tfl {
        res.art(TFL_PREF_ART)
    } else {
        res.art(PREF)
    };
    let use_tfl_art = is_tfl && bg_art.is_some();
    let has_prf_art = !is_tfl && bg_art.is_some();
    let (dialog_w, dialog_h) = if use_tfl_art {
        (TFL_DIALOG_W, TFL_DIALOG_H)
    } else {
        (DIALOG_W, DIALOG_H)
    };
    let def = DialogDefinition {
        version: 0,
        rect: Rect::new(0, 0, dialog_h, dialog_w),
        items: Vec::new(),
    };
    let mut dialog = Dialog::new(
        &def,
        PREF,
        dialog_flags::CENTERED | dialog_flags::MODAL,
        res,
    );
    let baie = res.art(BAIE);

    if use_tfl_art {
        dialog.set_background(bg_art, 0);
        build_tfl_inmp_controls(&mut dialog, data, baie, res);
    } else {
        if let Some(art) = bg_art {
            dialog.set_background(Some(art), 0);
        } else {
            add_heading(
                &mut dialog,
                FALLBACK_TITLE,
                Rect::new(14, 22, 34, 300),
                b"PREFERENCES",
                res,
            );
            add_heading(
                &mut dialog,
                FALLBACK_GRAPHICS,
                Rect::new(46, 22, 64, 280),
                b"Graphics",
                res,
            );
            add_heading(
                &mut dialog,
                FALLBACK_SOUND,
                Rect::new(46, 324, 64, 580),
                b"Sound",
                res,
            );
            add_heading(
                &mut dialog,
                FALLBACK_OPTIONS,
                Rect::new(172, 324, 190, 580),
                b"Options",
                res,
            );
        }

        // Graphics well (left)
        dialog.add_control(
            CHEK,
            FULLSCREEN,
            Rect::new(76, 28, 92, 162),
            b"Fullscreen",
            res,
        );
        dialog.add_control(
            CHEK,
            LIGHTING,
            Rect::new(76, 166, 92, 283),
            b"Lighting",
            res,
        );

        if is_tfl {
            dialog.add_control(
                CHEK,
                DETAIL_SHADOWS,
                Rect::new(98, 28, 114, 162),
                b"Detail Shadows",
                res,
            );
            dialog.add_control(
                CHEK,
                TEN_BIT,
                Rect::new(120, 28, 136, 162),
                b"10-bit Surface",
                res,
            );
        } else {
            dialog.add_control(
                CHEK,
                DETAIL_TEXTURES,
                Rect::new(98, 28, 114, 162),
                b"Detail Textures",
                res,
            );
            dialog.add_control(
                CHEK,
                HD_SPRITES,
                Rect::new(120, 28, 136, 162),
                b"HD Sprites",
                res,
            );
            dialog.add_control(
                CHEK,
                TEN_BIT,
                Rect::new(142, 28, 158, 162),
                b"10-bit Surface",
                res,
            );
        }

        add_arrow_cycle(
            &mut dialog,
            FOG,
            Rect::new(97, 166, 115, 283),
            baie.clone(),
            res,
        );
        dialog.add_control(CHEK, VSYNC, Rect::new(120, 166, 136, 283), b"VSync", res);
        add_arrow_cycle(
            &mut dialog,
            FPS_CAP,
            Rect::new(141, 166, 159, 283),
            baie.clone(),
            res,
        );
        add_arrow_cycle(
            &mut dialog,
            HDR,
            Rect::new(163, 166, 181, 283),
            baie.clone(),
            res,
        );

        add_label(
            &mut dialog,
            PRESET_LBL,
            Rect::new(187, 36, 203, 160),
            b"Preset:",
            res,
        );
        dialog.add_control(SLST, PRESET_LIST, Rect::new(201, 40, 270, 274), b"", res);
        if let Some(list) = dialog.control_mut(PRESET_LIST).and_then(|c| c.list_mut()) {
            let rows: &[PreferencesPreset] = if is_tfl {
                &TFL_PRESET_ROWS
            } else {
                &MYTH2_PRESET_ROWS
            };
            for (i, preset) in rows.iter().enumerate() {
                let enabled = *preset != PreferencesPreset::Custom;
                list.add_row(preset.label().as_bytes(), i as i32, enabled);
            }
        }

        add_label(
            &mut dialog,
            UI_SCALE_LBL,
            Rect::new(285, 36, 301, 160),
            b"UI Scale:",
            res,
        );
        dialog.add_control(SLST, UI_SCALE_LIST, Rect::new(299, 40, 411, 274), b"", res);
        if let Some(list) = dialog.control_mut(UI_SCALE_LIST).and_then(|c| c.list_mut()) {
            for (i, scale) in UI_SCALE_ROWS.iter().enumerate() {
                list.add_row(scale.label().as_bytes(), i as i32, true);
            }
        }

        if has_prf_art {
            add_label(
                &mut dialog,
                GAMMA_LBL,
                Rect::new(427, 35, 443, 94),
                b"Gamma:",
                res,
            );
            dialog.add_control(SLID, GAMMA_SLIDER, Rect::new(426, 95, 442, 275), b"", res);
            if let Some((item, slider)) = dialog
                .control_mut(GAMMA_SLIDER)
                .and_then(|c| c.slider_mut())
            {
                slider.set_range_and_value(item, 0, 100, 50);
                slider.set_thumb_art(item, baie.clone(), SLIDER_THUMB_SEQ, SLIDER_THUMB_SEQ);
            }
            dialog.set_enabled(GAMMA_LBL, false);
            dialog.set_enabled(GAMMA_SLIDER, false);
        }

        // Sound well (top-right)
        add_label(
            &mut dialog,
            VOLUME_LBL,
            Rect::new(69, 330, 84, 395),
            b"Volume:",
            res,
        );
        dialog.add_control(SLID, VOLUME_SLIDER, Rect::new(68, 396, 84, 576), b"", res);
        if let Some((item, slider)) = dialog
            .control_mut(VOLUME_SLIDER)
            .and_then(|c| c.slider_mut())
        {
            slider.set_range_and_value(item, 0, 150, i32::from(data.master_volume_pct.min(150)));
            if has_prf_art {
                slider.set_thumb_art(item, baie.clone(), SLIDER_THUMB_SEQ, SLIDER_THUMB_SEQ);
            }
        }
        add_label(
            &mut dialog,
            VOLUME_INFO,
            Rect::new(96, 330, 114, 598),
            b"",
            res,
        );
        if is_tfl {
            add_arrow_cycle(
                &mut dialog,
                TFL_SOUND_RULES,
                Rect::new(122, 327, 140, 598),
                baie.clone(),
                res,
            );
        }

        // Options well (bottom-right)
        if is_tfl {
            let tfl_cycles: [(i16, i32); 5] = [
                (LANDSCAPE, 198),
                (UI_FILTER, 216),
                (SPRITE_FILTER, 234),
                (WATER, 252),
                (CUTSCENE_FILTER, 270),
            ];
            for (id, y) in tfl_cycles {
                add_arrow_cycle(
                    &mut dialog,
                    id,
                    Rect::new(y, 327, y + 18, 598),
                    baie.clone(),
                    res,
                );
            }
            add_arrow_cycle(
                &mut dialog,
                TFL_STATUS_BAR,
                Rect::new(288, 327, 306, 458),
                baie.clone(),
                res,
            );
            add_arrow_cycle(
                &mut dialog,
                TFL_SELECTION,
                Rect::new(288, 462, 306, 598),
                baie.clone(),
                res,
            );
            dialog.add_control(
                CHEK,
                CONTROL_BAR,
                Rect::new(309, 327, 325, 458),
                b"Control Bar",
                res,
            );
            dialog.add_control(
                CHEK,
                CUTSCENE_HD,
                Rect::new(309, 462, 325, 598),
                b"HD Cutscenes",
                res,
            );
            dialog.add_control(
                CHEK,
                TFL_SMOOTHING,
                Rect::new(329, 327, 345, 458),
                b"Smoothing",
                res,
            );
            dialog.add_control(
                CHEK,
                TFL_HOVER_FRAMES,
                Rect::new(329, 462, 345, 598),
                b"Hover Frames",
                res,
            );
            dialog.add_control(
                CHEK,
                TFL_SPRITE_INTERP,
                Rect::new(349, 327, 365, 598),
                b"Sprite Interpolation",
                res,
            );
        } else {
            let m2_cycles: [(i16, i32); 6] = [
                (LANDSCAPE, 200),
                (UI_FILTER, 222),
                (SPRITE_FILTER, 244),
                (WATER, 266),
                (MENU_ART, 288),
                (CUTSCENE_FILTER, 310),
            ];
            for (id, y) in m2_cycles {
                add_arrow_cycle(
                    &mut dialog,
                    id,
                    Rect::new(y, 327, y + 18, 596),
                    baie.clone(),
                    res,
                );
            }
            dialog.add_control(
                CHEK,
                CONTROL_BAR,
                Rect::new(334, 327, 350, 596),
                b"Control Bar",
                res,
            );
            dialog.add_control(
                CHEK,
                CUTSCENE_HD,
                Rect::new(356, 327, 372, 596),
                b"HD Cutscenes",
                res,
            );
        }

        // Buttons inside bottom of Options well (exact `!prf` coordinates)
        dialog.add_control(
            BUTT,
            DEFAULTS,
            Rect::new(392, 342, 414, 467),
            b"Defaults",
            res,
        );
        dialog.add_control(
            BUTT,
            CONTROLS,
            Rect::new(392, 486, 414, 562),
            b"Controls...",
            res,
        );

        // Restart notice (between Options well and Cancel/OK)
        add_label(
            &mut dialog,
            RESTART_NOTE,
            Rect::new(420, 327, 436, 616),
            b"Restart required for surface / menu art.",
            res,
        );
        if let Some((item, st)) = dialog
            .control_mut(RESTART_NOTE)
            .and_then(|c| c.static_text_mut())
        {
            st.set_appearance(
                item,
                None,
                STYLE_PLAIN,
                Some(res.dialog_color(10)),
                Some(text_flags::SHADOW),
            );
        }

        // Footer buttons (exact `!prf` coordinates)
        dialog.add_control(BUTT, CANCEL, Rect::new(442, 484, 464, 544), b"Cancel", res);
        dialog.add_control(BUTT, OK, Rect::new(442, 556, 464, 616), b"OK", res);
    }

    dialog.set_default_item(OK);
    dialog.set_cancel_item(CANCEL);

    let mut screen = PreferencesScreen {
        initial: data.clone(),
        draft: data.clone(),
        is_tfl,
        last_preset_row: None,
        last_scale_row: None,
        controls_modal: None,
    };
    screen.sync_controls(&mut dialog);
    stack.push(dialog);
    Some(Box::new(screen))
}

fn build_tfl_inmp_controls(
    dialog: &mut Dialog,
    data: &PreferencesState,
    baie: Option<std::sync::Arc<mandrake_view::interface_bitmap::InterfaceArt>>,
    res: &mut Resources,
) {
    // Sound well (top-left, baked "Sound" heading + blue slider track)
    add_label(
        dialog,
        VOLUME_LBL,
        Rect::new(68, 23, 84, 83),
        b"Volume:",
        res,
    );
    dialog.add_control(SLID, VOLUME_SLIDER, Rect::new(68, 83, 84, 263), b"", res);
    if let Some((item, slider)) = dialog
        .control_mut(VOLUME_SLIDER)
        .and_then(|c| c.slider_mut())
    {
        slider.set_range_and_value(item, 0, 150, i32::from(data.master_volume_pct.min(150)));
        slider.set_thumb_art(item, baie.clone(), SLIDER_THUMB_SEQ, SLIDER_THUMB_SEQ);
    }
    add_label(dialog, VOLUME_INFO, Rect::new(91, 25, 107, 260), b"", res);
    add_arrow_cycle(
        dialog,
        TFL_SOUND_RULES,
        Rect::new(112, 23, 130, 260),
        baie.clone(),
        res,
    );

    // Graphics well (top-right, baked "Graphics" heading + dark list box + blue slider track)
    dialog.add_control(
        CHEK,
        FULLSCREEN,
        Rect::new(59, 286, 75, 378),
        b"Fullscreen",
        res,
    );
    dialog.add_control(
        CHEK,
        LIGHTING,
        Rect::new(59, 382, 75, 464),
        b"Lighting",
        res,
    );
    dialog.add_control(CHEK, VSYNC, Rect::new(59, 466, 75, 538), b"VSync", res);
    dialog.add_control(
        CHEK,
        DETAIL_SHADOWS,
        Rect::new(77, 286, 93, 408),
        b"Detail Shadows",
        res,
    );
    dialog.add_control(
        CHEK,
        TEN_BIT,
        Rect::new(77, 412, 93, 536),
        b"10-bit Surface",
        res,
    );
    add_label(
        dialog,
        PRESET_LBL,
        Rect::new(98, 290, 114, 346),
        b"Preset:",
        res,
    );
    add_arrow_cycle(dialog, FOG, Rect::new(96, 350, 114, 442), baie.clone(), res);
    add_arrow_cycle(dialog, HDR, Rect::new(96, 444, 114, 536), baie.clone(), res);
    dialog.add_control(SLST, PRESET_LIST, Rect::new(115, 296, 158, 461), b"", res);
    if let Some(list) = dialog.control_mut(PRESET_LIST).and_then(|c| c.list_mut()) {
        list.set_flag(list_flags::FRAME, false);
        list.set_flag(list_flags::FOCUS_RING, false);
        for (i, preset) in TFL_PRESET_ROWS.iter().enumerate() {
            let enabled = *preset != PreferencesPreset::Custom;
            list.add_row(preset.label().as_bytes(), i as i32, enabled);
        }
    }
    add_label(
        dialog,
        GAMMA_LBL,
        Rect::new(174, 291, 190, 350),
        b"Gamma:",
        res,
    );
    dialog.add_control(SLID, GAMMA_SLIDER, Rect::new(174, 351, 190, 531), b"", res);
    if let Some((item, slider)) = dialog
        .control_mut(GAMMA_SLIDER)
        .and_then(|c| c.slider_mut())
    {
        slider.set_range_and_value(item, 0, 100, 50);
        slider.set_thumb_art(item, baie.clone(), SLIDER_THUMB_SEQ, SLIDER_THUMB_SEQ);
    }
    dialog.set_enabled(GAMMA_LBL, false);
    dialog.set_enabled(GAMMA_SLIDER, false);

    // Bottom-left well (baked dark list box + burlap below)
    add_label(
        dialog,
        UI_SCALE_LBL,
        Rect::new(164, 29, 178, 150),
        b"UI Scale:",
        res,
    );
    dialog.add_control(SLST, UI_SCALE_LIST, Rect::new(178, 29, 263, 195), b"", res);
    if let Some(list) = dialog.control_mut(UI_SCALE_LIST).and_then(|c| c.list_mut()) {
        list.set_flag(list_flags::FRAME, false);
        list.set_flag(list_flags::FOCUS_RING, false);
        for (i, scale) in UI_SCALE_ROWS.iter().enumerate() {
            list.add_row(scale.label().as_bytes(), i as i32, true);
        }
    }
    add_arrow_cycle(
        dialog,
        FPS_CAP,
        Rect::new(268, 23, 286, 138),
        baie.clone(),
        res,
    );
    add_arrow_cycle(
        dialog,
        TFL_STATUS_BAR,
        Rect::new(268, 140, 286, 264),
        baie.clone(),
        res,
    );
    add_arrow_cycle(
        dialog,
        TFL_SELECTION,
        Rect::new(286, 23, 304, 140),
        baie.clone(),
        res,
    );
    dialog.add_control(
        CHEK,
        CUTSCENE_HD,
        Rect::new(287, 144, 303, 264),
        b"HD Cutscenes",
        res,
    );
    dialog.add_control(
        CHEK,
        TFL_SMOOTHING,
        Rect::new(305, 23, 321, 140),
        b"Smoothing",
        res,
    );
    dialog.add_control(
        CHEK,
        TFL_HOVER_FRAMES,
        Rect::new(305, 144, 321, 264),
        b"Hover Frames",
        res,
    );
    dialog.add_control(
        CHEK,
        TFL_SPRITE_INTERP,
        Rect::new(323, 23, 339, 264),
        b"Sprite Interpolation",
        res,
    );

    // Bottom-right open burlap area (display/filter options + buttons)
    let tfl_cycles: [(i16, i32); 4] = [
        (LANDSCAPE, 202),
        (UI_FILTER, 220),
        (SPRITE_FILTER, 238),
        (WATER, 256),
    ];
    for (id, y) in tfl_cycles {
        add_arrow_cycle(
            dialog,
            id,
            Rect::new(y, 282, y + 18, 538),
            baie.clone(),
            res,
        );
    }
    add_arrow_cycle(
        dialog,
        CUTSCENE_FILTER,
        Rect::new(274, 282, 292, 430),
        baie.clone(),
        res,
    );
    dialog.add_control(
        CHEK,
        CONTROL_BAR,
        Rect::new(275, 434, 291, 538),
        b"Control Bar",
        res,
    );

    dialog.add_control(
        BUTT,
        DEFAULTS,
        Rect::new(295, 284, 317, 386),
        b"Defaults",
        res,
    );
    dialog.add_control(
        BUTT,
        CONTROLS,
        Rect::new(295, 404, 317, 516),
        b"Controls...",
        res,
    );

    add_label(
        dialog,
        RESTART_NOTE,
        Rect::new(324, 282, 344, 400),
        b"Restart required.",
        res,
    );
    if let Some((item, st)) = dialog
        .control_mut(RESTART_NOTE)
        .and_then(|c| c.static_text_mut())
    {
        st.set_appearance(
            item,
            None,
            STYLE_PLAIN,
            Some(res.dialog_color(10)),
            Some(text_flags::SHADOW),
        );
    }

    dialog.add_control(BUTT, CANCEL, Rect::new(322, 404, 344, 464), b"Cancel", res);
    dialog.add_control(BUTT, OK, Rect::new(322, 476, 344, 536), b"OK", res);
}

fn add_label(dialog: &mut Dialog, id: i16, rect: Rect, text: &[u8], res: &mut Resources) {
    dialog.add_control(STAT, id, rect, text, res);
    if let Some((item, st)) = dialog.control_mut(id).and_then(|c| c.static_text_mut()) {
        st.set_appearance(
            item,
            None,
            STYLE_PLAIN,
            Some(res.dialog_color(0)),
            Some(text_flags::SHADOW),
        );
    }
}

fn add_heading(dialog: &mut Dialog, id: i16, rect: Rect, text: &[u8], res: &mut Resources) {
    dialog.add_control(STAT, id, rect, text, res);
    if let Some((item, st)) = dialog.control_mut(id).and_then(|c| c.static_text_mut()) {
        st.set_appearance(
            item,
            None,
            STYLE_BOLD,
            Some(res.dialog_color(0)),
            Some(text_flags::SHADOW),
        );
    }
}

fn add_arrow_cycle(
    dialog: &mut Dialog,
    id: i16,
    rect: Rect,
    baie: Option<std::sync::Arc<mandrake_view::interface_bitmap::InterfaceArt>>,
    res: &mut Resources,
) {
    dialog.add_control(BUTT, id, rect, b"", res);
    let color = res.dialog_color(10);
    let seq = if baie
        .as_ref()
        .is_some_and(|a| a.coll.sequence(ARROW_BUTTON_SEQ as usize).is_some())
    {
        ARROW_BUTTON_SEQ
    } else {
        DOUBLE_ARROW_SEQ
    };
    if let Some((item, btn)) = dialog.control_mut(id).and_then(|c| c.button_mut()) {
        btn.set_flags(button_flags::SHAPE_LEFT);
        btn.set_shape(item, baie, seq);
        btn.set_text_color(item, color);
    }
}

fn set_caption(dialog: &mut Dialog, id: i16, text: &str) {
    if let Some((item, btn)) = dialog.control_mut(id).and_then(|c| c.button_mut()) {
        btn.set_caption(item, text.as_bytes());
    }
}

fn set_checked(dialog: &mut Dialog, id: i16, checked: bool) {
    if let Some((item, btn)) = dialog.control_mut(id).and_then(|c| c.button_mut()) {
        btn.set_state(item, i32::from(checked));
    }
}

fn set_text(dialog: &mut Dialog, id: i16, text: &str) {
    if let Some((item, st)) = dialog.control_mut(id).and_then(|c| c.static_text_mut()) {
        st.set_text(item, text.as_bytes());
    }
}

struct PreferencesScreen {
    initial: PreferencesState,
    draft: PreferencesState,
    is_tfl: bool,
    last_preset_row: Option<usize>,
    last_scale_row: Option<usize>,
    controls_modal: Option<ControlsModal>,
}

impl PreferencesScreen {
    fn preset_rows(&self) -> &'static [PreferencesPreset] {
        if self.is_tfl {
            &TFL_PRESET_ROWS
        } else {
            &MYTH2_PRESET_ROWS
        }
    }

    fn format_volume_info(&self) -> String {
        if self.is_tfl {
            format!("Master Level: {}%", self.draft.master_volume_pct)
        } else {
            format!(
                "Master Level: {}% (applies live on OK)",
                self.draft.master_volume_pct
            )
        }
    }

    fn sync_controls(&mut self, dialog: &mut Dialog) {
        let d = &self.draft;
        set_checked(dialog, FULLSCREEN, d.fullscreen);
        set_checked(dialog, LIGHTING, d.lighting);
        set_checked(dialog, DETAIL_TEXTURES, d.detail_textures);
        set_caption(dialog, FOG, &format!("Fog: {}", d.fog.label()));
        set_checked(dialog, HD_SPRITES, d.hd_sprites);
        set_checked(dialog, VSYNC, d.vsync);
        set_checked(dialog, TEN_BIT, d.ten_bit);
        set_caption(dialog, FPS_CAP, &format!("FPS: {}", d.fps_cap.label()));
        set_checked(dialog, DETAIL_SHADOWS, d.detail_shadows);
        set_caption(dialog, HDR, &format!("HDR: {}", d.hdr.label()));

        let rows = self.preset_rows();
        let custom_idx = rows.len() - 1;
        let preset = d.preset();
        let preset_idx = rows.iter().position(|&p| p == preset).unwrap_or(custom_idx);
        if let Some(c) = dialog.control_mut(PRESET_LIST) {
            if let Some(list) = c.list_mut() {
                list.set_row_enabled(custom_idx, preset_idx == custom_idx);
                list.select(preset_idx);
            }
            c.item.dirty = true;
        }
        self.last_preset_row = Some(preset_idx);

        let scale_idx = UI_SCALE_ROWS
            .iter()
            .position(|&s| s == d.ui_scale)
            .unwrap_or(0);
        if let Some(c) = dialog.control_mut(UI_SCALE_LIST) {
            if let Some(list) = c.list_mut() {
                list.select(scale_idx);
                list.show_selected();
            }
            c.item.dirty = true;
        }
        self.last_scale_row = Some(scale_idx);

        if let Some((item, slider)) = dialog
            .control_mut(VOLUME_SLIDER)
            .and_then(|c| c.slider_mut())
        {
            slider.set_value(item, i32::from(d.master_volume_pct.min(150)));
        }
        let vol_info = self.format_volume_info();
        set_text(dialog, VOLUME_INFO, &vol_info);
        set_caption(
            dialog,
            TFL_SOUND_RULES,
            &format!("Sound Rules: {}", d.tfl_sound_rules.label()),
        );

        set_caption(
            dialog,
            LANDSCAPE,
            &format!("Landscape: {}", d.sampling.label()),
        );
        set_caption(
            dialog,
            UI_FILTER,
            &format!("UI Filter: {}", d.ui_filter.label()),
        );
        set_caption(
            dialog,
            SPRITE_FILTER,
            &format!("Sprite Filter: {}", d.sprite_filter.label()),
        );
        set_caption(
            dialog,
            WATER,
            &format!("Water: {}", d.enhanced_water.label()),
        );
        set_caption(
            dialog,
            MENU_ART,
            &format!("Menu Art: {}", d.menu_art.label()),
        );
        set_caption(
            dialog,
            CUTSCENE_FILTER,
            &format!("Cutscenes: {}", d.cutscene_filter.label()),
        );
        set_checked(dialog, CONTROL_BAR, d.control_bar);
        set_checked(dialog, CUTSCENE_HD, d.cutscene_hd);
        set_caption(
            dialog,
            TFL_STATUS_BAR,
            &format!("Bar: {}", d.tfl_status_bar.label()),
        );
        set_caption(
            dialog,
            TFL_SELECTION,
            &format!("Select: {}", d.tfl_selection.label()),
        );
        set_checked(dialog, TFL_SMOOTHING, d.tfl_smoothing);
        set_checked(dialog, TFL_HOVER_FRAMES, d.tfl_hover_frames);
        set_checked(dialog, TFL_SPRITE_INTERP, d.tfl_sprite_interpolation);

        dialog.set_visible(RESTART_NOTE, self.draft.needs_restart(&self.initial));
    }

    fn handle_hit(&mut self, item: i16, dialog: &mut Dialog) -> Option<Action> {
        match item {
            OK => return Some(Action::SavePreferences(Box::new(self.draft.clone()))),
            CANCEL => return Some(Action::CancelPreferences),
            DEFAULTS => {
                let controls = self.draft.controls.clone();
                self.draft = PreferencesState {
                    controls,
                    ..PreferencesState::default()
                };
                self.sync_controls(dialog);
            }
            FULLSCREEN => {
                self.draft.fullscreen = !self.draft.fullscreen;
                self.sync_controls(dialog);
            }
            LIGHTING => {
                self.draft.lighting = !self.draft.lighting;
                self.sync_controls(dialog);
            }
            DETAIL_TEXTURES => {
                self.draft.detail_textures = !self.draft.detail_textures;
                self.sync_controls(dialog);
            }
            FOG => {
                self.draft.fog = self.draft.fog.next();
                self.sync_controls(dialog);
            }
            HD_SPRITES => {
                self.draft.hd_sprites = !self.draft.hd_sprites;
                self.sync_controls(dialog);
            }
            VSYNC => {
                self.draft.vsync = !self.draft.vsync;
                self.sync_controls(dialog);
            }
            TEN_BIT => {
                self.draft.ten_bit = !self.draft.ten_bit;
                self.sync_controls(dialog);
            }
            FPS_CAP => {
                self.draft.fps_cap = self.draft.fps_cap.next();
                self.sync_controls(dialog);
            }
            DETAIL_SHADOWS => {
                self.draft.detail_shadows = !self.draft.detail_shadows;
                self.sync_controls(dialog);
            }
            HDR => {
                self.draft.hdr = self.draft.hdr.next();
                self.sync_controls(dialog);
            }
            TFL_SOUND_RULES => {
                self.draft.tfl_sound_rules = self.draft.tfl_sound_rules.next();
                self.sync_controls(dialog);
            }
            LANDSCAPE => {
                self.draft.sampling = self.draft.sampling.next();
                self.sync_controls(dialog);
            }
            UI_FILTER => {
                self.draft.ui_filter = self.draft.ui_filter.next();
                self.sync_controls(dialog);
            }
            SPRITE_FILTER => {
                self.draft.sprite_filter = self.draft.sprite_filter.next();
                self.sync_controls(dialog);
            }
            WATER => {
                self.draft.enhanced_water = self.draft.enhanced_water.next();
                self.sync_controls(dialog);
            }
            MENU_ART => {
                self.draft.menu_art = self.draft.menu_art.next();
                self.sync_controls(dialog);
            }
            CUTSCENE_FILTER => {
                self.draft.cutscene_filter = self.draft.cutscene_filter.next();
                self.sync_controls(dialog);
            }
            CONTROL_BAR => {
                self.draft.control_bar = !self.draft.control_bar;
                self.sync_controls(dialog);
            }
            CUTSCENE_HD => {
                self.draft.cutscene_hd = !self.draft.cutscene_hd;
                self.sync_controls(dialog);
            }
            TFL_STATUS_BAR => {
                self.draft.tfl_status_bar = self.draft.tfl_status_bar.next();
                self.sync_controls(dialog);
            }
            TFL_SELECTION => {
                self.draft.tfl_selection = self.draft.tfl_selection.next();
                self.sync_controls(dialog);
            }
            TFL_SMOOTHING => {
                self.draft.tfl_smoothing = !self.draft.tfl_smoothing;
                self.sync_controls(dialog);
            }
            TFL_HOVER_FRAMES => {
                self.draft.tfl_hover_frames = !self.draft.tfl_hover_frames;
                self.sync_controls(dialog);
            }
            TFL_SPRITE_INTERP => {
                self.draft.tfl_sprite_interpolation = !self.draft.tfl_sprite_interpolation;
                self.sync_controls(dialog);
            }
            _ => {}
        }
        None
    }
}

impl OpenScreen for PreferencesScreen {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        if !matches!(screen, Screen::Preferences(_)) {
            return;
        }
        if let Some(modal) = self.controls_modal.as_mut() {
            match modal.frame(frame) {
                ControlsOutcome::Open => return,
                ControlsOutcome::Saved(controls) => {
                    self.draft.controls = (*controls).clone();
                    self.controls_modal = None;
                    frame.stack.pop();
                    frame.out.actions.push(Action::SaveControls(controls));
                    return;
                }
                ControlsOutcome::Cancelled => {
                    self.controls_modal = None;
                    frame.stack.pop();
                    return;
                }
            }
        }
        let Some(dialog) = frame.stack.find_mut(PREF) else {
            return;
        };

        if let Some((_, slider)) = dialog
            .control_mut(VOLUME_SLIDER)
            .and_then(|c| c.slider_mut())
        {
            let pct = slider.value().clamp(0, 150) as u16;
            if pct != self.draft.master_volume_pct {
                self.draft.master_volume_pct = pct;
                let vol_info = self.format_volume_info();
                set_text(dialog, VOLUME_INFO, &vol_info);
            }
        }

        let preset_sel = dialog
            .control_mut(PRESET_LIST)
            .and_then(|c| c.list_mut())
            .and_then(|l| l.selected());
        if preset_sel != self.last_preset_row
            && let Some(row) = preset_sel
            && let Some(&preset) = self.preset_rows().get(row)
            && preset != PreferencesPreset::Custom
        {
            self.draft.apply_preset(preset);
            self.sync_controls(dialog);
        }

        let scale_sel = dialog
            .control_mut(UI_SCALE_LIST)
            .and_then(|c| c.list_mut())
            .and_then(|l| l.selected());
        if scale_sel != self.last_scale_row
            && let Some(row) = scale_sel
            && let Some(&scale) = UI_SCALE_ROWS.get(row)
        {
            self.draft.ui_scale = scale;
            self.sync_controls(dialog);
        }

        let hits: Vec<i16> = frame
            .hits
            .iter()
            .filter(|h| h.dialog == PREF)
            .map(|h| h.item)
            .collect();
        for item in hits {
            if item == CONTROLS {
                self.controls_modal = Some(ControlsModal::open(
                    &self.draft.controls,
                    self.is_tfl,
                    frame.res,
                    frame.stack,
                ));
                return;
            }
            if let Some(action) = self.handle_hit(item, dialog) {
                frame.out.actions.push(action);
                return;
            }
        }
    }
}
