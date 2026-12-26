use mandrake_common::FourCC;
use mandrake_session::metaserver::{
    GamePasswordPrompt, MetaserverConnecting, MetaserverError, UrlPromptModal,
};
use mandrake_session::{MetaserverAction, Text};
use mandrake_tag::font::text_flags;

use super::*;
use crate::controls::edit::edit_flags;
use crate::core::{DialogStack, dialog_flags};
use crate::m3::modals::{
    YESN, YESN_CANCEL, YESN_MESSAGE, YESN_OK, YESN_TITLE, YesNoResult, open_yesno, poll_yesno,
};
use crate::m3::net::{
    OKDI, OKDI_MESSAGE, OKDI_OK, OKDI_TITLE, PROG_BAR, open_okdi, open_progress_modal,
    style_m3_edit, update_progress_modal,
};
use crate::m3::{
    DIBA, PARCHMENT_HEADER_INK, PARCHMENT_INK, PARCHMENT_SELECT_BG, TEXT_COLOR, open_panel,
    style_button_colored, style_static_colored,
};
use crate::resources::Resources;
use crate::screens::metaserver::room::non_empty;
use crate::screens::metaserver::{INMS, MetaserverFrame, find_player, player_info, url_prompt};

pub(super) fn push_standalone_bg(res: &mut Resources, stack: &mut DialogStack) {
    if !stack.is_empty() {
        return;
    }
    let bg = if res.art(STANDALONE_BG_ART).is_some() {
        STANDALONE_BG_ART
    } else {
        BG_ART
    };
    if let Some(diba) = open_panel(DIBA, Some(bg), 0, res) {
        stack.push(diba);
    }
}

pub(super) fn pick_art(res: &mut Resources, primary: FourCC, fallback: FourCC) -> FourCC {
    if res.art(primary).is_some() {
        primary
    } else {
        fallback
    }
}

pub struct M3ProgressModal {
    pub(super) dialog_id: FourCC,
    pub(super) text_id: i16,
    pub(super) button_id: i16,
    pub(super) connecting: bool,
    pub(super) message: Vec<u8>,
}

impl M3ProgressModal {
    pub(super) fn open_connecting(
        data: &MetaserverConnecting,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self> {
        push_standalone_bg(res, stack);
        let msg = if data.message.0.is_empty() {
            non_empty(
                res.string_line(INMS, STRING_CONNECTING),
                b"Connecting to network servers...",
            )
        } else {
            data.message.0.clone()
        };
        let (dialog_id, text_id, _bar_id, button_id) =
            open_progress_modal(&msg, false, true, res, stack)?;
        Some(Self {
            dialog_id,
            text_id,
            button_id,
            connecting: true,
            message: msg,
        })
    }

    pub(super) fn open_error(
        data: &MetaserverError,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self> {
        push_standalone_bg(res, stack);
        let msg = data.message.0.clone();
        let dialog_id = open_okdi(b"PLAYMYTH", &msg, res, stack)?;
        let (text_id, button_id) = if dialog_id == OKDI {
            (OKDI_MESSAGE, OKDI_OK)
        } else {
            (1, 2)
        };
        Some(Self {
            dialog_id,
            text_id,
            button_id,
            connecting: false,
            message: msg,
        })
    }

    pub(super) fn dialog_id(&self) -> FourCC {
        self.dialog_id
    }

    pub(super) fn frame_connecting(
        &mut self,
        data: &MetaserverConnecting,
        frame: &mut MetaserverFrame<'_>,
    ) {
        let next = if data.message.0.is_empty() {
            non_empty(
                frame.res.string_line(INMS, STRING_CONNECTING),
                b"Connecting to network servers...",
            )
        } else {
            data.message.0.clone()
        };
        self.frame_common(&next, frame);
    }

    pub(super) fn frame_error(&mut self, data: &MetaserverError, frame: &mut MetaserverFrame<'_>) {
        self.frame_common(&data.message.0, frame);
    }

    pub(super) fn frame_common(&mut self, next: &[u8], frame: &mut MetaserverFrame<'_>) {
        if self.message != next {
            if self.connecting {
                update_progress_modal(
                    frame.stack,
                    self.dialog_id,
                    self.text_id,
                    PROG_BAR,
                    Some(next),
                    None,
                );
            } else if let Some(d) = frame.stack.find_mut(self.dialog_id) {
                d.set_static_text(self.text_id, next);
            }
            self.message = next.to_vec();
        }
        if frame
            .hits
            .iter()
            .any(|h| h.dialog == self.dialog_id && h.item == self.button_id)
        {
            let action = if self.connecting {
                MetaserverAction::Cancel
            } else {
                MetaserverAction::DismissError
            };
            frame.out.metaserver_actions.push(action);
        }
    }
}

pub struct M3PasswordModal;

impl M3PasswordModal {
    pub(super) fn open(
        data: &GamePasswordPrompt,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self> {
        let bg = pick_art(res, GEID_BG_PRIMARY, GEID_BG_FALLBACK);
        let cancel_art = pick_art(res, GEID_CANCEL_ART, GEID_BTN_FALLBACK);
        let ok_art = pick_art(res, GEID_OK_ART, GEID_BTN_FALLBACK);
        let mut dialog = open_panel(
            GEID,
            Some(bg),
            dialog_flags::MODAL | dialog_flags::TRANSPARENT | dialog_flags::CENTERED,
            res,
        )?;
        style_button_colored(
            &mut dialog,
            GEID_CANCEL,
            cancel_art,
            3,
            PARCHMENT_HEADER_INK,
            res,
        );
        style_button_colored(&mut dialog, GEID_OK, ok_art, 3, PARCHMENT_HEADER_INK, res);
        dialog.set_static_text(GEID_TITLE, b"GAME PASSWORD");
        let prompt = if data.game_name.0.is_empty() {
            b"Enter the password for this game:".to_vec()
        } else {
            let mut p = b"Enter the password for \"".to_vec();
            p.extend_from_slice(&data.game_name.0);
            p.extend_from_slice(b"\":");
            p
        };
        dialog.set_static_text(GEID_MESSAGE, &prompt);
        style_static_colored(
            &mut dialog,
            GEID_TITLE,
            5,
            PARCHMENT_HEADER_INK,
            Some(text_flags::CENTER | text_flags::COLOR_CODES),
            res,
        );
        style_static_colored(
            &mut dialog,
            GEID_MESSAGE,
            5,
            PARCHMENT_INK,
            Some(
                text_flags::CENTER
                    | text_flags::MIDDLE
                    | text_flags::WRAP
                    | text_flags::COLOR_CODES,
            ),
            res,
        );
        style_m3_edit(&mut dialog, GEID_EDIT, 5, TEXT_COLOR, PASSWORD_MAX, res);
        if let Some((item, edit)) = dialog.control_mut(GEID_EDIT).and_then(|c| c.edit_mut()) {
            edit.set_flag(item, edit_flags::NO_BOX, false);
            edit.set_flag(item, edit_flags::PASSWORD, true);
            if !data.password.0.is_empty() {
                edit.set_text(item, &data.password.0);
            }
        }
        dialog.set_focus(GEID_EDIT);
        dialog.set_default_item(GEID_OK);
        dialog.set_cancel_item(GEID_CANCEL);
        stack.push(dialog);
        Some(Self)
    }

    pub(super) fn frame(&mut self, _data: &GamePasswordPrompt, frame: &mut MetaserverFrame<'_>) {
        let Some(dialog) = frame.stack.find_mut(GEID) else {
            return;
        };
        let password = dialog.edit_text_slice(GEID_EDIT).to_vec();
        for hit in frame.hits.iter().filter(|h| h.dialog == GEID) {
            match hit.item {
                GEID_OK => frame
                    .out
                    .metaserver_actions
                    .push(MetaserverAction::SubmitGamePassword(Text(password.clone()))),
                GEID_CANCEL => frame.out.metaserver_actions.push(MetaserverAction::Cancel),
                _ => {}
            }
        }
    }
}

pub struct M3UrlPromptModal {
    pub(super) dialog_id: FourCC,
    pub(super) shown: Vec<u8>,
}

impl M3UrlPromptModal {
    pub(super) fn open(
        data: &UrlPromptModal,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self> {
        push_standalone_bg(res, stack);
        let text = url_prompt::format_prompt(data);
        if open_yesno(b"OPEN LINK", &text, res, stack) {
            if let Some(d) = stack.find_mut(YESN) {
                d.set_button_caption(YESN_OK, b"Yes");
                d.set_button_caption(YESN_CANCEL, b"No");
                style_static_colored(
                    d,
                    YESN_TITLE,
                    5,
                    PARCHMENT_HEADER_INK,
                    Some(text_flags::CENTER | text_flags::COLOR_CODES),
                    res,
                );
                style_static_colored(
                    d,
                    YESN_MESSAGE,
                    5,
                    PARCHMENT_INK,
                    Some(text_flags::CENTER | text_flags::WRAP | text_flags::COLOR_CODES),
                    res,
                );
            }
            return Some(Self {
                dialog_id: YESN,
                shown: text,
            });
        }
        let id = open_okdi(b"OPEN LINK", &text, res, stack)?;
        if id == OKDI
            && let Some(d) = stack.find_mut(OKDI)
        {
            style_static_colored(
                d,
                OKDI_TITLE,
                5,
                PARCHMENT_HEADER_INK,
                Some(text_flags::CENTER | text_flags::COLOR_CODES),
                res,
            );
            style_static_colored(
                d,
                OKDI_MESSAGE,
                5,
                PARCHMENT_INK,
                Some(text_flags::CENTER | text_flags::WRAP | text_flags::COLOR_CODES),
                res,
            );
        }
        Some(Self {
            dialog_id: id,
            shown: text,
        })
    }

    pub(super) fn dialog_id(&self) -> FourCC {
        self.dialog_id
    }

    pub(super) fn frame(&mut self, data: &UrlPromptModal, frame: &mut MetaserverFrame<'_>) {
        let next = url_prompt::format_prompt(data);
        if next != self.shown {
            if let Some(d) = frame.stack.find_mut(self.dialog_id) {
                let text_id = if self.dialog_id == YESN {
                    YESN_MESSAGE
                } else if self.dialog_id == OKDI {
                    OKDI_MESSAGE
                } else {
                    1
                };
                d.set_static_text(text_id, &next);
            }
            self.shown = next;
        }
        if self.dialog_id == YESN {
            match poll_yesno(frame.hits) {
                YesNoResult::Yes => frame
                    .out
                    .metaserver_actions
                    .push(MetaserverAction::ConfirmUrl),
                YesNoResult::No => frame
                    .out
                    .metaserver_actions
                    .push(MetaserverAction::DeclineUrl),
                YesNoResult::None => {}
            }
        } else {
            let ok_item = if self.dialog_id == OKDI { OKDI_OK } else { 2 };
            if frame
                .hits
                .iter()
                .any(|h| h.dialog == self.dialog_id && h.item == ok_item)
            {
                frame
                    .out
                    .metaserver_actions
                    .push(MetaserverAction::DeclineUrl);
            }
        }
    }
}

pub(super) fn open_m3_find_player(
    data: &mandrake_session::metaserver::FindPlayerModal,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<find_player::FindPlayerScreen> {
    let screen = find_player::FindPlayerScreen::open_centered(data, res, stack)?;
    if let Some(dialog) = stack.find_mut(find_player::FIPL)
        && let Some(list) = dialog.list_mut(find_player::RESULTS)
    {
        list.set_font(res.m3_font(2).cloned());
        list.set_row_colors(
            TEXT_COLOR,
            [0x8000, 0x7400, 0x5800],
            PARCHMENT_SELECT_BG,
            PARCHMENT_INK,
        );
    }
    Some(screen)
}

pub(super) fn open_m3_player_info(
    data: &mandrake_session::metaserver::PlayerInfoModal,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<player_info::PlayerInfoScreen> {
    let screen = player_info::PlayerInfoScreen::open_centered(data, res, stack)?;
    if let Some(dialog) = stack.find_mut(player_info::STAT) {
        if let Some(list) = dialog.list_mut(player_info::CATEGORIES) {
            list.set_font(res.m3_font(2).cloned());
            list.set_row_colors(
                TEXT_COLOR,
                [0x8000, 0x7400, 0x5800],
                PARCHMENT_SELECT_BG,
                PARCHMENT_INK,
            );
        }
        if let Some((item, btn)) = dialog
            .control_mut(player_info::ORDER_SCORES)
            .and_then(|c| c.button_mut())
        {
            btn.set_text_color(item, PARCHMENT_INK);
        }
    }
    Some(screen)
}
