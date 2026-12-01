use mandrake_common::FourCC;
use mandrake_session::{Action, Narration, Postgame, Screen, SoundCue};

use super::modals::{SaveFilmModal, follow_save_film};
use super::{
    DIBA, TEXT_COLOR, advance_prologue_scroll, is_skip_event, open_panel, set_jpeg_background,
    style_button,
};
use crate::core::{DialogStack, dialog_flags};
use crate::resources::Resources;
use crate::screens::{OpenScreen, ScreenFrame};

pub const INSU: FourCC = FourCC(*b"insu");
pub const INGE: FourCC = FourCC(*b"inge");

const BUTTON_ART: FourCC = FourCC(*b"SFB1");
const EPILOGUE_JPEG: FourCC = FourCC(*b"epil");

pub const QUIT: i16 = 1;
pub const SAVE_FILM: i16 = 2;
pub const REVERT: i16 = 3;
pub const RESTART: i16 = 4;
pub const NEXT_LEVEL: i16 = 5;
pub const REPORT_ITEM: i16 = 1099;
pub const PROLOGUE_ITEM: i16 = 2222;

pub const INGE_PROLOGUE: i16 = 1;
const SCROLL_STEP_TICKS: i32 = 4;
const SOUND_FADE_TICKS: u16 = 15;

fn narration_text_for(data: &Postgame, res: &Resources) -> Option<Vec<u8>> {
    let audio = data.ambient?;
    let bytes = audio.0;
    let text_id = match &bytes[2..4] {
        b"ss" => FourCC([bytes[0], bytes[1], b's', b'v']),
        b"ff" => FourCC([bytes[0], bytes[1], b'f', b'a']),
        _ => return None,
    };
    let mut raw = res.tag(FourCC(*b"text"), text_id)?;
    while raw.last() == Some(&0) {
        raw.pop();
    }
    Some(raw)
}

pub fn open(
    data: &Postgame,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    let mut dialog = open_panel(INSU, None, 0, res)?;
    if let Some(art_id) = data.art
        && !set_jpeg_background(&mut dialog, art_id, res)
        && let Some(art) = res.art(art_id)
    {
        dialog.set_background(Some(art), i32::from(data.art_sequence));
    }

    for id in [QUIT, SAVE_FILM, REVERT, RESTART, NEXT_LEVEL] {
        style_button(&mut dialog, id, BUTTON_ART, 3, res);
    }

    let exits = &data.exits;
    dialog.set_visible(QUIT, exits.quit);
    dialog.set_visible(SAVE_FILM, true);
    dialog.set_enabled(SAVE_FILM, exits.save_film);
    dialog.set_visible(REVERT, exits.last_saved);
    dialog.set_visible(RESTART, exits.restart);
    dialog.set_visible(NEXT_LEVEL, exits.next);

    let default = if exits.next {
        NEXT_LEVEL
    } else if exits.last_saved {
        REVERT
    } else if exits.restart {
        RESTART
    } else {
        QUIT
    };
    dialog.set_default_item(default);
    dialog.set_cancel_item(if exits.quit { QUIT } else { default });

    if let Some((item, report)) = dialog.control_mut(REPORT_ITEM).and_then(|c| c.report_mut()) {
        report.set_page(item, data.report.epilogue.as_ref());
        report.set_colors(item, [TEXT_COLOR; 3]);
    }

    let has_prologue = if let Some(text) = narration_text_for(data, res) {
        let family = res.m3_font(2).or_else(|| res.font(0)).cloned();
        if let (Some(family), Some((item, prol))) = (
            family,
            dialog
                .control_mut(PROLOGUE_ITEM)
                .and_then(|c| c.prologue_mut()),
        ) {
            prol.set_data(item, TEXT_COLOR, &family, &text, res);
            true
        } else {
            false
        }
    } else {
        false
    };

    stack.push(dialog);
    Some(Box::new(PostgameScreen {
        ambient_started: false,
        has_prologue,
        clock_ms: None,
        credit: 0,
        save_modal: None,
    }))
}

struct PostgameScreen {
    ambient_started: bool,
    has_prologue: bool,
    clock_ms: Option<u64>,
    credit: i32,
    save_modal: Option<SaveFilmModal>,
}

impl OpenScreen for PostgameScreen {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        let Screen::Postgame(data) = screen else {
            return;
        };

        if !self.ambient_started {
            self.ambient_started = true;
            self.clock_ms = Some(frame.input.now_ms);
            if let Some(ambient) = data.ambient {
                frame.out.sounds.push(SoundCue::Ambient(ambient));
            }
        }

        if follow_save_film(
            &mut self.save_modal,
            data.save_film.as_ref(),
            frame.res,
            frame.stack,
            frame.hits,
            &mut frame.out.actions,
        ) {
            return;
        }

        if let Some(dialog) = frame.stack.find_mut(INSU) {
            dialog.set_enabled_if(SAVE_FILM, data.exits.save_film);
            if self.has_prologue {
                let elapsed_ms = frame
                    .input
                    .now_ms
                    .saturating_sub(self.clock_ms.unwrap_or(frame.input.now_ms));
                advance_prologue_scroll(
                    dialog,
                    PROLOGUE_ITEM,
                    &mut self.credit,
                    frame.ticks,
                    SCROLL_STEP_TICKS,
                    elapsed_ms,
                    7.5,
                );
            }
        }

        for hit in frame.hits.iter().filter(|h| h.dialog == INSU) {
            let action = match hit.item {
                QUIT => Some(Action::QuitToMenu),
                SAVE_FILM => Some(Action::SaveFilm),
                REVERT => Some(Action::LastSavedGame),
                RESTART => Some(Action::RestartLevel),
                NEXT_LEVEL => Some(Action::NextLevel),
                _ => None,
            };
            if let Some(action) = action {
                frame.out.actions.push(action);
            }
        }
    }
}

pub fn open_campaign_end(
    data: &Narration,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    let art_id = data.art.unwrap_or(EPILOGUE_JPEG);
    if let Some(mut diba) = open_panel(DIBA, None, 0, res) {
        if !set_jpeg_background(&mut diba, art_id, res)
            && let Some(art) = res.art(art_id)
        {
            diba.set_background(Some(art), 0);
        }
        stack.push(diba);
    }

    if let Some(mut inge) = open_panel(
        INGE,
        None,
        dialog_flags::CENTERED | dialog_flags::TRANSPARENT,
        res,
    ) {
        let family = res.m3_font(3).or_else(|| res.font(4)).cloned();
        if let (Some(family), Some((item, prol))) = (
            family,
            inge.control_mut(INGE_PROLOGUE)
                .and_then(|c| c.prologue_mut()),
        ) {
            prol.set_data(item, TEXT_COLOR, &family, &data.text.0, res);
        }
        stack.push(inge);
    }

    Some(Box::new(CampaignEndScreen {
        narration: data.narration,
        started: false,
        clock_ms: None,
        credit: 0,
        over: false,
        done_sent: false,
    }))
}

struct CampaignEndScreen {
    narration: Option<FourCC>,
    started: bool,
    clock_ms: Option<u64>,
    credit: i32,
    over: bool,
    done_sent: bool,
}

impl OpenScreen for CampaignEndScreen {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        if !matches!(screen, Screen::CampaignEnd(_)) {
            return;
        }
        let now_ms = frame.input.now_ms;
        let sound_busy = frame.input.sound_busy;
        let double_click = frame.stack.take_double_click();

        if !self.started {
            self.started = true;
            self.clock_ms = Some(now_ms);
            if let Some(narration) = self.narration {
                frame.out.sounds.push(SoundCue::Narration(narration));
            }
        }

        if frame.input.events.iter().any(is_skip_event) || double_click {
            self.over = true;
        } else if let Some(dialog) = frame.stack.find_mut(INGE) {
            let elapsed_ms = now_ms.saturating_sub(self.clock_ms.unwrap_or(now_ms));
            let done = advance_prologue_scroll(
                dialog,
                INGE_PROLOGUE,
                &mut self.credit,
                frame.ticks,
                SCROLL_STEP_TICKS,
                elapsed_ms,
                7.5,
            );
            if done && !sound_busy {
                self.over = true;
            }
        }

        if self.over && !self.done_sent {
            self.done_sent = true;
            frame.out.sounds.push(SoundCue::FadeOut {
                ticks: SOUND_FADE_TICKS,
            });
            frame.out.actions.push(Action::NarrationDone);
        }
    }
}
