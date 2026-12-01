use mandrake_common::FourCC;
use mandrake_session::{Action, Hints, Overlay, Paused, Restoring, Screen, UiEvent, UiKey};
use mandrake_tag::font::{self, text_flags};

use super::modals::close_if_top;
use super::{PARCHMENT_INK, TEXT_COLOR, open_panel, style_static_colored};
use crate::controls::button::button_flags;
use crate::controls::list::list_flags;
use crate::core::{Dialog, DialogStack, dialog_flags, format_one};
use crate::resources::Resources;
use crate::screens::{OpenScreen, ScreenFrame};

pub const PADI: FourCC = FourCC(*b"padi");
pub const QUDJ: FourCC = FourCC(*b"qudj");
pub const HIDI: FourCC = FourCC(*b"hidi");
pub const PROG: FourCC = FourCC(*b"prog");
pub const PRDB: FourCC = FourCC(*b"prdb");

const PAUSE_BG: FourCC = FourCC(*b"IPau");
const HINTS_BG: FourCC = FourCC(*b"IHin");
const INGAME_ART: FourCC = FourCC(*b"IGam");
const PROG_BG: FourCC = FourCC(*b"IOKx");

const PADI_SAVE_SEQ: i32 = 2;
const PADI_OPEN_SEQ: i32 = 3;
const PADI_REVERT_SEQ: i32 = 4;
const PADI_RESTART_SEQ: i32 = 5;
const PADI_BUTTON_SEQ: i32 = 6;
const HIDI_RESUME_SEQ: i32 = 5;

pub const PADI_SAVE: i16 = 1;
pub const PADI_OPEN: i16 = 2;
pub const PADI_REVERT: i16 = 3;
pub const PADI_RESTART: i16 = 4;
pub const PADI_QUIT: i16 = 6;
pub const PADI_RESUME: i16 = 7;
pub const PADI_SAVE_LABEL: i16 = 8;
pub const PADI_OPEN_LABEL: i16 = 9;
pub const PADI_REVERT_LABEL: i16 = 10;
pub const PADI_RESTART_LABEL: i16 = 11;
pub const PADI_TITLE: i16 = 12;
pub const PADI_PROMPT: i16 = 13;

pub const QUDJ_YES: i16 = 1;
pub const QUDJ_NO: i16 = 2;

pub const HIDI_TITLE: i16 = 1;
pub const HIDI_CHAT: i16 = 444;
pub const HIDI_RESUME: i16 = 3;

const RESTORING_STRINGS: FourCC = FourCC(*b"in05");
const RESTORING_LINE: usize = 1;

fn escape_pressed(events: &[UiEvent]) -> bool {
    events.iter().any(|e| {
        matches!(
            e,
            UiEvent::Key {
                key: UiKey::Escape,
                pressed: true,
                repeat: false,
                ..
            }
        )
    })
}

fn style_overlay_button(
    dialog: &mut Dialog,
    id: i16,
    art_id: FourCC,
    sequence: i32,
    colored: bool,
    res: &mut Resources,
) {
    let art = res.art(art_id);
    if let Some((item, button)) = dialog.control_mut(id).and_then(|c| c.button_mut()) {
        button.set_flags(button_flags::TOP_LEFT);
        button.set_shape(item, art, sequence);
        if colored {
            button.set_text_color(item, TEXT_COLOR);
        }
    }
}

fn style_overlay_static(dialog: &mut Dialog, id: i16, flags: Option<u32>) {
    if let Some((item, stat)) = dialog.control_mut(id).and_then(|c| c.static_text_mut()) {
        stat.set_appearance(item, None, font::STYLE_PLAIN, Some(TEXT_COLOR), flags);
    }
}

fn apply_paused_state(dialog: &mut Dialog, data: &Paused) {
    let show_solo = !data.replay;
    for id in [
        PADI_SAVE,
        PADI_OPEN,
        PADI_REVERT,
        PADI_RESTART,
        PADI_SAVE_LABEL,
        PADI_OPEN_LABEL,
        PADI_REVERT_LABEL,
        PADI_RESTART_LABEL,
    ] {
        dialog.set_visible_if(id, show_solo);
    }
    dialog.set_enabled_if(PADI_SAVE, show_solo && data.can_save);
    dialog.set_enabled_if(PADI_OPEN, show_solo && data.can_open);
    dialog.set_enabled_if(PADI_REVERT, show_solo && data.can_revert);
    dialog.set_enabled_if(PADI_RESTART, show_solo && data.can_restart);
    dialog.set_enabled_if(PADI_SAVE_LABEL, show_solo && data.can_save);
    dialog.set_enabled_if(PADI_OPEN_LABEL, show_solo && data.can_open);
    dialog.set_enabled_if(PADI_REVERT_LABEL, show_solo && data.can_revert);
    dialog.set_enabled_if(PADI_RESTART_LABEL, show_solo && data.can_restart);
}

pub fn open_paused(
    data: &Paused,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    let mut dialog = open_panel(
        PADI,
        Some(PAUSE_BG),
        dialog_flags::MODAL | dialog_flags::TRANSPARENT,
        res,
    )?;
    for (id, seq, colored) in [
        (PADI_SAVE, PADI_SAVE_SEQ, false),
        (PADI_OPEN, PADI_OPEN_SEQ, false),
        (PADI_REVERT, PADI_REVERT_SEQ, false),
        (PADI_RESTART, PADI_RESTART_SEQ, false),
        (PADI_QUIT, PADI_BUTTON_SEQ, true),
        (PADI_RESUME, PADI_BUTTON_SEQ, true),
    ] {
        style_overlay_button(&mut dialog, id, PAUSE_BG, seq, colored, res);
    }
    for id in [
        PADI_SAVE_LABEL,
        PADI_OPEN_LABEL,
        PADI_REVERT_LABEL,
        PADI_RESTART_LABEL,
        PADI_TITLE,
        PADI_PROMPT,
    ] {
        style_overlay_static(&mut dialog, id, None);
    }
    apply_paused_state(&mut dialog, data);
    dialog.set_default_item(PADI_RESUME);
    dialog.set_cancel_item(PADI_RESUME);
    stack.push(dialog);
    Some(Box::new(PausedScreen {
        confirm_quit: false,
    }))
}

struct PausedScreen {
    confirm_quit: bool,
}

impl OpenScreen for PausedScreen {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        let Screen::Playing {
            overlay: Some(Overlay::Paused(data)),
        } = screen
        else {
            return;
        };

        if self.confirm_quit {
            for hit in frame.hits.iter().filter(|h| h.dialog == QUDJ) {
                match hit.item {
                    QUDJ_YES => {
                        frame.out.actions.push(Action::QuitToMenu);
                        return;
                    }
                    QUDJ_NO => {
                        close_if_top(frame.stack, QUDJ);
                        self.confirm_quit = false;
                        return;
                    }
                    _ => {}
                }
            }
            return;
        }

        if let Some(dialog) = frame.stack.find_mut(PADI) {
            apply_paused_state(dialog, data);
        }

        if escape_pressed(frame.input.events) {
            frame.out.actions.push(Action::Resume);
            return;
        }

        for hit in frame.hits.iter().filter(|h| h.dialog == PADI) {
            match hit.item {
                PADI_SAVE => frame.out.actions.push(Action::SaveGame),
                PADI_OPEN => frame.out.actions.push(Action::OpenSavedGames),
                PADI_REVERT => frame.out.actions.push(Action::LastSavedGame),
                PADI_RESTART => frame.out.actions.push(Action::RestartLevel),
                PADI_RESUME => frame.out.actions.push(Action::Resume),
                PADI_QUIT => {
                    if data.replay {
                        frame.out.actions.push(Action::QuitToMenu);
                    } else if let Some(mut qudj) = open_panel(
                        QUDJ,
                        None,
                        dialog_flags::MODAL | dialog_flags::TRANSPARENT,
                        frame.res,
                    ) {
                        let bg = frame.res.art(PAUSE_BG);
                        qudj.set_background(bg, 0);
                        for id in [QUDJ_YES, QUDJ_NO] {
                            style_overlay_button(
                                &mut qudj,
                                id,
                                PAUSE_BG,
                                PADI_BUTTON_SEQ,
                                true,
                                frame.res,
                            );
                        }
                        if let Some(def) = frame.res.dialog(QUDJ) {
                            for item in &def.items {
                                style_overlay_static(&mut qudj, item.id as i16, None);
                            }
                        }
                        qudj.set_default_item(QUDJ_YES);
                        qudj.set_cancel_item(QUDJ_NO);
                        frame.stack.push(qudj);
                        self.confirm_quit = true;
                    } else {
                        frame.out.actions.push(Action::QuitToMenu);
                    }
                }
                _ => {}
            }
        }
    }
}

pub fn open_hints(
    data: &Hints,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    let mut dialog = open_panel(
        HIDI,
        Some(HINTS_BG),
        dialog_flags::MODAL | dialog_flags::TRANSPARENT,
        res,
    )?;
    style_overlay_button(
        &mut dialog,
        HIDI_RESUME,
        INGAME_ART,
        HIDI_RESUME_SEQ,
        true,
        res,
    );
    style_overlay_static(&mut dialog, HIDI_TITLE, Some(0));
    if let Some(chat) = dialog.list_mut(HIDI_CHAT) {
        chat.set_flag(list_flags::FRAME, true);
        chat.set_flag(0x10, false);
        chat.set_flag(0x04, false);
        chat.clear();
        for line in &data.level {
            chat.add_chat_of_kind(3, b"", TEXT_COLOR, &line.0);
        }
        chat.select(0);
        chat.show_selected();
        chat.clear_selection();
    }
    dialog.set_default_item(HIDI_RESUME);
    dialog.set_cancel_item(HIDI_RESUME);
    stack.push(dialog);
    Some(Box::new(HintsScreen))
}

struct HintsScreen;

impl OpenScreen for HintsScreen {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        if !matches!(
            screen,
            Screen::Playing {
                overlay: Some(Overlay::Hints(_)),
            }
        ) {
            return;
        }
        if frame
            .hits
            .iter()
            .any(|h| h.dialog == HIDI && h.item == HIDI_RESUME)
        {
            frame.out.actions.push(Action::CloseHints);
        }
    }
}

pub fn open_restoring(
    data: &Restoring,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    let (dialog_id, bg) = if res.dialog(PROG).is_some() {
        (PROG, Some(PROG_BG))
    } else if res.dialog(PRDB).is_some() {
        (PRDB, Some(FourCC(*b"inbp")))
    } else {
        return None;
    };
    let format = res
        .raw_string_line(RESTORING_STRINGS, RESTORING_LINE)
        .to_vec();
    let format = if format.is_empty() {
        b"Restoring \"%s\"".to_vec()
    } else {
        format
    };
    let text = format_one(&format, &data.name.0);
    let mut dialog = open_panel(
        dialog_id,
        bg,
        dialog_flags::MODAL | dialog_flags::TRANSPARENT,
        res,
    )?;
    // Update the first static text item and progress bar item regardless of dialog variant.
    for id in 1..=8 {
        if dialog.control(id).and_then(|c| c.static_text()).is_some() {
            dialog.set_static_text(id, &text);
            style_static_colored(
                &mut dialog,
                id,
                3,
                PARCHMENT_INK,
                Some(text_flags::CENTER | text_flags::COLOR_CODES),
                res,
            );
            break;
        }
    }
    if !data.network {
        for id in 1..=8 {
            if dialog.control(id).and_then(|c| c.button()).is_some() {
                dialog.set_visible(id, false);
            }
        }
    }
    let bar_id = (1..=8)
        .find(|&id| {
            dialog
                .control_mut(id)
                .and_then(|c| c.progress_mut())
                .is_some()
        })
        .unwrap_or(3);
    if let Some((item, bar)) = dialog.control_mut(bar_id).and_then(|c| c.progress_mut()) {
        bar.set_fraction(item, data.fraction);
    }
    stack.push(dialog);
    Some(Box::new(RestoringScreen {
        dialog_id,
        bar_id,
        fraction: data.fraction,
    }))
}

struct RestoringScreen {
    dialog_id: FourCC,
    bar_id: i16,
    fraction: i16,
}

impl OpenScreen for RestoringScreen {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        let Screen::Restoring(data) = screen else {
            return;
        };
        if self.fraction == data.fraction {
            return;
        }
        self.fraction = data.fraction;
        if let Some(dialog) = frame.stack.find_mut(self.dialog_id)
            && let Some((item, bar)) = dialog
                .control_mut(self.bar_id)
                .and_then(|c| c.progress_mut())
        {
            bar.set_fraction(item, data.fraction);
        }
    }
}
