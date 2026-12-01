use mandrake_common::FourCC;
use mandrake_session::{Action, FilmDetails, Films, Screen, Text};
use mandrake_tag::font::text_flags;

use super::modals::{
    RenameFilmModal, SaveFilmModal, YESN, close_if_top, follow_save_film, follow_yesno,
};
use super::{
    DIBA, PARCHMENT_HEADER_INK, PARCHMENT_INK, format_difficulty, open_panel, open_parchment_panel,
    set_preview_art, style_button_colored, style_parchment_list, style_static_colored,
};
use crate::controls::list::list_flags;
use crate::core::{DialogStack, dialog_flags};
use crate::resources::Resources;
use crate::screens::{OpenScreen, ScreenFrame};

pub const FILQ: FourCC = FourCC(*b"filq");
pub const FILP: FourCC = FourCC(*b"filp");
pub const FILN: FourCC = FourCC(*b"filn");
pub const FILO: FourCC = FourCC(*b"filo");

const BG_ART: FourCC = FourCC(*b"FBG1");
const TITLE_ART: FourCC = FourCC(*b"FTit");
const LEFT_ART: FourCC = FourCC(*b"FLLi");
const RIGHT_ART: FourCC = FourCC(*b"FRLi");

const CANCEL_ART: FourCC = FourCC(*b"FB01");
const PLAY_ART: FourCC = FourCC(*b"FB02");
const DELETE_ART: FourCC = FourCC(*b"FB03");
const RENAME_ART: FourCC = FourCC(*b"FB04");
const SAVE_ART: FourCC = FourCC(*b"FB05");

pub const FILP_LIST: i16 = 999;
pub const FILP_PLAYERS: i16 = 555;
pub const FILP_TITLE: i16 = 3;
pub const FILP_PLAYERS_LABEL: i16 = 4;
pub const FILP_DELETE: i16 = 5;
pub const FILP_RENAME: i16 = 6;
pub const FILP_SAVE: i16 = 7;

pub const FILN_CANCEL: i16 = 10;
pub const FILN_PLAY: i16 = 11;
pub const FILN_NAME: i16 = 4;
pub const FILN_MAP: i16 = 5;
pub const FILN_DATE: i16 = 6;
pub const FILN_DATE_LABEL: i16 = 7;
pub const FILN_DIFFICULTY: i16 = 8;

pub fn open(
    data: &Films,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    if let Some(diba) = open_panel(DIBA, Some(BG_ART), 0, res) {
        stack.push(diba);
    }
    if let Some(filq) = open_panel(FILQ, Some(TITLE_ART), dialog_flags::TRANSPARENT, res) {
        stack.push(filq);
    }

    let mut filp = open_parchment_panel(FILP, Some(LEFT_ART), dialog_flags::TRANSPARENT, res)?;
    style_static_colored(
        &mut filp,
        FILP_TITLE,
        3,
        PARCHMENT_HEADER_INK,
        Some(text_flags::COLOR_CODES),
        res,
    );
    style_static_colored(
        &mut filp,
        FILP_PLAYERS_LABEL,
        3,
        PARCHMENT_HEADER_INK,
        Some(text_flags::COLOR_CODES),
        res,
    );
    style_button_colored(
        &mut filp,
        FILP_DELETE,
        DELETE_ART,
        3,
        PARCHMENT_HEADER_INK,
        res,
    );
    style_button_colored(
        &mut filp,
        FILP_RENAME,
        RENAME_ART,
        3,
        PARCHMENT_HEADER_INK,
        res,
    );
    style_button_colored(&mut filp, FILP_SAVE, SAVE_ART, 3, PARCHMENT_HEADER_INK, res);
    style_parchment_list(&mut filp, FILP_LIST, res);
    style_parchment_list(&mut filp, FILP_PLAYERS, res);
    if let Some(players) = filp.list_mut(FILP_PLAYERS) {
        players.set_flag(list_flags::NO_ROW_CLICKS, true);
    }
    filp.set_focus(FILP_LIST);
    stack.push(filp);

    let mut filn = open_parchment_panel(FILN, Some(RIGHT_ART), dialog_flags::TRANSPARENT, res)?;
    let diff_prefix = filn
        .control(FILN_DIFFICULTY)
        .and_then(|c| c.static_text())
        .map(|s| s.text().to_vec())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| b"Difficulty:".to_vec());
    style_button_colored(
        &mut filn,
        FILN_CANCEL,
        CANCEL_ART,
        3,
        PARCHMENT_HEADER_INK,
        res,
    );
    style_button_colored(&mut filn, FILN_PLAY, PLAY_ART, 3, PARCHMENT_HEADER_INK, res);
    for id in [FILN_NAME, FILN_MAP, FILN_DATE] {
        style_static_colored(
            &mut filn,
            id,
            3,
            PARCHMENT_INK,
            Some(text_flags::COLOR_CODES),
            res,
        );
    }
    for id in [FILN_DATE_LABEL, FILN_DIFFICULTY] {
        style_static_colored(
            &mut filn,
            id,
            3,
            PARCHMENT_HEADER_INK,
            Some(text_flags::COLOR_CODES),
            res,
        );
    }
    filn.set_default_item(FILN_PLAY);
    filn.set_cancel_item(FILN_CANCEL);
    stack.push(filn);

    if let Some(filo) = open_panel(FILO, None, dialog_flags::TRANSPARENT, res) {
        stack.push(filo);
    }

    let mut screen = FilmsScreen {
        names: Vec::new(),
        selected: None,
        details: None,
        diff_prefix,
        save_modal: None,
        rename_modal: None,
        delete_open: false,
    };
    screen.sync(data, res, stack);
    Some(Box::new(screen))
}

struct FilmsScreen {
    names: Vec<Text>,
    selected: Option<usize>,
    details: Option<FilmDetails>,
    diff_prefix: Vec<u8>,
    save_modal: Option<SaveFilmModal>,
    rename_modal: Option<RenameFilmModal>,
    delete_open: bool,
}

impl FilmsScreen {
    fn sync(&mut self, data: &Films, res: &mut Resources, stack: &mut DialogStack) {
        if self.names != data.names {
            self.names = data.names.clone();
            if let Some(filp) = stack.find_mut(FILP)
                && let Some(list) = filp.list_mut(FILP_LIST)
            {
                list.clear();
                for (row, name) in data.names.iter().enumerate() {
                    list.add_row(&name.0, row as i32, true);
                }
            }
        }

        if self.selected != data.selected {
            self.selected = data.selected;
            if let Some(filp) = stack.find_mut(FILP)
                && let Some(list) = filp.list_mut(FILP_LIST)
            {
                match data.selected {
                    Some(row) => list.select(row),
                    None => list.clear_selection(),
                }
            }
        }

        if self.details != data.details {
            self.details = data.details.clone();
            if let Some(filp) = stack.find_mut(FILP)
                && let Some(players) = filp.list_mut(FILP_PLAYERS)
            {
                players.clear();
                if let Some(details) = &data.details {
                    for (row, player) in details.game.players.iter().enumerate() {
                        players.add_row(&player.0, row as i32, true);
                    }
                }
            }
            if let Some(filn) = stack.find_mut(FILN) {
                if let Some(details) = &data.details {
                    filn.set_static_text(FILN_NAME, &details.name.0);
                    let map = details
                        .game
                        .map_name
                        .as_ref()
                        .map(|m| m.0.as_slice())
                        .unwrap_or(&[]);
                    filn.set_static_text(FILN_MAP, map);
                    filn.set_static_text(FILN_DATE, &details.game.date.0);
                    let diff_name = format_difficulty(details.game.difficulty, res);
                    let mut diff = self.diff_prefix.clone();
                    if !diff_name.is_empty() {
                        diff.push(b' ');
                        diff.extend_from_slice(&diff_name);
                    }
                    filn.set_static_text(FILN_DIFFICULTY, &diff);
                } else {
                    filn.set_static_text(FILN_NAME, b"");
                    filn.set_static_text(FILN_MAP, b"");
                    filn.set_static_text(FILN_DATE, b"");
                    filn.set_static_text(FILN_DIFFICULTY, &self.diff_prefix);
                }
            }
            let art = data.details.as_ref().and_then(|d| d.game.art);
            if let Some(filo) = stack.find_mut(FILO) {
                set_preview_art(filo, art, res);
            }
        }

        if let Some(filp) = stack.find_mut(FILP) {
            filp.set_enabled_if(FILP_DELETE, data.delete);
            filp.set_enabled_if(FILP_RENAME, data.rename);
            filp.set_enabled_if(FILP_SAVE, data.save_last);
        }
        if let Some(filn) = stack.find_mut(FILN) {
            filn.set_enabled_if(FILN_PLAY, data.can_view);
        }
    }
}

impl OpenScreen for FilmsScreen {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        let Screen::Films(data) = screen else {
            return;
        };

        if self.delete_open && data.delete_film.is_none() {
            close_if_top(frame.stack, YESN);
            self.delete_open = false;
        }
        if self.rename_modal.is_some()
            && data.rename_film.is_none()
            && let Some(modal) = self.rename_modal.take()
        {
            modal.close(frame.stack);
        }
        if self.save_modal.is_some()
            && data.save_film.is_none()
            && let Some(modal) = self.save_modal.take()
        {
            modal.close(frame.stack);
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

        match (self.rename_modal.as_mut(), data.rename_film.as_ref()) {
            (None, Some(rename)) => {
                self.rename_modal = RenameFilmModal::open(rename, frame.res, frame.stack);
                if self.rename_modal.is_some() {
                    return;
                }
            }
            (Some(modal), Some(_)) => {
                modal.frame(frame.stack, frame.hits, &mut frame.out.actions);
                return;
            }
            (Some(_), None) => {
                if let Some(modal) = self.rename_modal.take() {
                    modal.close(frame.stack);
                }
            }
            (None, None) => {}
        }

        if follow_yesno(
            &mut self.delete_open,
            data.delete_film.as_ref(),
            |delete, _| {
                let mut msg = b"Delete \"".to_vec();
                msg.extend_from_slice(&delete.name.0);
                msg.extend_from_slice(b"\"?");
                (b"DELETE FILM".to_vec(), msg)
            },
            Action::ConfirmDeleteFilm,
            frame.res,
            frame.stack,
            frame.hits,
            &mut frame.out.actions,
        ) {
            return;
        }

        let double_click = frame.stack.take_double_click();
        self.sync(data, frame.res, frame.stack);

        for hit in frame.hits {
            match (hit.dialog, hit.item) {
                (FILP, FILP_LIST) => {
                    let row = frame
                        .stack
                        .find(FILP)
                        .and_then(|d| d.selected_list_value(FILP_LIST))
                        .and_then(|v| usize::try_from(v).ok());
                    if let Some(row) = row {
                        frame.out.actions.push(Action::ChooseFilm(row));
                        if double_click && data.can_view {
                            frame.out.actions.push(Action::ViewFilm);
                        }
                    }
                }
                (FILP, FILP_DELETE) => frame.out.actions.push(Action::DeleteFilm),
                (FILP, FILP_RENAME) => frame.out.actions.push(Action::RenameFilm),
                (FILP, FILP_SAVE) => frame.out.actions.push(Action::SaveFilm),
                (FILN, FILN_PLAY) => {
                    if data.can_view {
                        frame.out.actions.push(Action::ViewFilm);
                    }
                }
                (FILN, FILN_CANCEL) => frame.out.actions.push(Action::Cancel),
                _ => {}
            }
        }
    }
}
