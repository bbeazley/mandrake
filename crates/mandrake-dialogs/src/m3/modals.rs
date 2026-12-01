use mandrake_common::FourCC;
use mandrake_session::{Action, RenameFilm, SaveFilm, Text};
use mandrake_tag::font::text_flags;

use super::{
    PARCHMENT_HEADER_INK, PARCHMENT_INK, open_panel, style_button_colored, style_static_colored,
};
use crate::controls::list::list_flags;
use crate::core::{DialogStack, Hit, dialog_flags};
use crate::resources::Resources;

pub const YESN: FourCC = FourCC(*b"yesn");
pub const SAFE: FourCC = FourCC(*b"safe");
pub const STPT: FourCC = FourCC(*b"stpt");

const YESN_BG: FourCC = FourCC(*b"IYes");
const YESN_CANCEL_ART: FourCC = FourCC(*b"IYB1");
const YESN_OK_ART: FourCC = FourCC(*b"IYB2");

pub const YESN_CANCEL: i16 = 1;
pub const YESN_OK: i16 = 2;
pub const YESN_TITLE: i16 = 3;
pub const YESN_MESSAGE: i16 = 4;

const SAFE_BG_PRIMARY: FourCC = FourCC(*b"ISFD");
const SAFE_BG_FALLBACK: FourCC = FourCC(*b"insf");
const SAFE_CANCEL_PRIMARY: FourCC = FourCC(*b"ISF1");
const SAFE_CANCEL_FALLBACK: FourCC = FourCC(*b"insi");
const SAFE_OK_PRIMARY: FourCC = FourCC(*b"ISF2");
const SAFE_OK_FALLBACK: FourCC = FourCC(*b"insj");

pub const PUT_OK: i16 = 1;
pub const PUT_CANCEL: i16 = 2;
pub const PUT_EDIT: i16 = 3;
pub const PUT_NAME_LABEL: i16 = 4;
pub const PUT_HEADER: i16 = 5;
pub const PUT_LIST: i16 = 999;

pub fn open_yesno(
    title: &[u8],
    message: &[u8],
    res: &mut Resources,
    stack: &mut DialogStack,
) -> bool {
    let Some(mut dialog) = open_panel(
        YESN,
        Some(YESN_BG),
        dialog_flags::MODAL | dialog_flags::TRANSPARENT,
        res,
    ) else {
        return false;
    };
    style_button_colored(
        &mut dialog,
        YESN_CANCEL,
        YESN_CANCEL_ART,
        3,
        PARCHMENT_HEADER_INK,
        res,
    );
    style_button_colored(
        &mut dialog,
        YESN_OK,
        YESN_OK_ART,
        3,
        PARCHMENT_HEADER_INK,
        res,
    );
    dialog.set_static_text(YESN_TITLE, title);
    dialog.set_static_text(YESN_MESSAGE, message);
    style_static_colored(
        &mut dialog,
        YESN_TITLE,
        4,
        PARCHMENT_HEADER_INK,
        Some(text_flags::CENTER | text_flags::COLOR_CODES),
        res,
    );
    style_static_colored(
        &mut dialog,
        YESN_MESSAGE,
        3,
        PARCHMENT_INK,
        Some(text_flags::CENTER | text_flags::WRAP | text_flags::COLOR_CODES),
        res,
    );
    dialog.set_default_item(YESN_OK);
    dialog.set_cancel_item(YESN_CANCEL);
    stack.push(dialog);
    true
}

pub fn close_if_top(stack: &mut DialogStack, id: FourCC) {
    if stack.top().is_some_and(|d| d.id == id) {
        stack.pop();
    }
}

pub enum YesNoResult {
    None,
    Yes,
    No,
}

pub fn poll_yesno(hits: &[Hit]) -> YesNoResult {
    for hit in hits.iter().filter(|h| h.dialog == YESN) {
        match hit.item {
            YESN_OK => return YesNoResult::Yes,
            YESN_CANCEL => return YesNoResult::No,
            _ => {}
        }
    }
    YesNoResult::None
}

#[allow(clippy::too_many_arguments)]
pub fn follow_yesno<T>(
    open: &mut bool,
    data: Option<&T>,
    make_prompt: impl FnOnce(&T, &mut Resources) -> (Vec<u8>, Vec<u8>),
    yes_action: Action,
    res: &mut Resources,
    stack: &mut DialogStack,
    hits: &[Hit],
    actions: &mut Vec<Action>,
) -> bool {
    match (*open, data) {
        (false, Some(item)) => {
            let (title, msg) = make_prompt(item, res);
            *open = open_yesno(&title, &msg, res, stack);
        }
        (true, Some(_)) => match poll_yesno(hits) {
            YesNoResult::Yes => actions.push(yes_action),
            YesNoResult::No => actions.push(Action::Cancel),
            YesNoResult::None => {}
        },
        (true, None) => {
            close_if_top(stack, YESN);
            *open = false;
        }
        (false, None) => {}
    }
    *open
}

fn pick_art(res: &mut Resources, primary: FourCC, fallback: FourCC) -> FourCC {
    if res.art(primary).is_some() {
        primary
    } else {
        fallback
    }
}

struct NameModal {
    dialog_id: FourCC,
}

impl NameModal {
    #[allow(clippy::too_many_arguments)]
    fn open(
        preferred: FourCC,
        fallback: FourCC,
        initial_name: &[u8],
        names: &[Text],
        selectable_list: bool,
        ok_enabled: bool,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Option<Self> {
        let dialog_id = if res.dialog(preferred).is_some() {
            preferred
        } else {
            fallback
        };
        let bg = pick_art(res, SAFE_BG_PRIMARY, SAFE_BG_FALLBACK);
        let cancel_art = pick_art(res, SAFE_CANCEL_PRIMARY, SAFE_CANCEL_FALLBACK);
        let ok_art = pick_art(res, SAFE_OK_PRIMARY, SAFE_OK_FALLBACK);
        let mut dialog = open_panel(
            dialog_id,
            Some(bg),
            dialog_flags::MODAL | dialog_flags::TRANSPARENT,
            res,
        )?;
        style_button_colored(
            &mut dialog,
            PUT_CANCEL,
            cancel_art,
            3,
            PARCHMENT_HEADER_INK,
            res,
        );
        style_button_colored(&mut dialog, PUT_OK, ok_art, 3, PARCHMENT_HEADER_INK, res);
        for id in [PUT_HEADER, PUT_NAME_LABEL] {
            style_static_colored(
                &mut dialog,
                id,
                3,
                PARCHMENT_HEADER_INK,
                Some(text_flags::COLOR_CODES),
                res,
            );
        }
        dialog.set_edit_text(PUT_EDIT, initial_name);
        dialog.set_default_item(PUT_OK);
        dialog.set_cancel_item(PUT_CANCEL);
        if let Some(list) = dialog.list_mut(PUT_LIST) {
            list.set_flag(list_flags::FRAME, false);
            list.set_flag(list_flags::FOCUS_RING, false);
            list.clear();
            for (row, name) in names.iter().enumerate() {
                list.add_row(&name.0, row as i32, selectable_list);
            }
            if selectable_list && !names.is_empty() {
                list.select(0);
            } else {
                list.clear_selection();
            }
            if selectable_list {
                list.set_double_click_item(PUT_OK);
            }
        }
        dialog.set_focus(PUT_EDIT);
        dialog.set_enabled(PUT_OK, ok_enabled);
        stack.push(dialog);
        Some(Self { dialog_id })
    }

    fn frame(
        &mut self,
        stack: &mut DialogStack,
        hits: &[Hit],
        actions: &mut Vec<Action>,
        list_names: Option<&[Text]>,
        validate: impl Fn(&[u8]) -> bool,
        mut make_action: impl FnMut(Text) -> Action,
    ) {
        let Some(dialog) = stack.find_mut(self.dialog_id) else {
            return;
        };
        for hit in hits.iter().filter(|h| h.dialog == self.dialog_id) {
            match hit.item {
                PUT_OK => {
                    let name = dialog.edit_text_slice(PUT_EDIT).to_vec();
                    if validate(&name) {
                        actions.push(make_action(Text(name)));
                    }
                }
                PUT_CANCEL => actions.push(Action::Cancel),
                PUT_LIST => {
                    if let Some(names) = list_names {
                        let row = dialog.list_mut(PUT_LIST).and_then(|l| l.selected());
                        if let Some(name) = row.and_then(|r| names.get(r)) {
                            dialog.set_edit_text(PUT_EDIT, &name.0);
                        }
                    }
                }
                _ => {}
            }
        }
        let ok = validate(dialog.edit_text_slice(PUT_EDIT));
        dialog.set_enabled_if(PUT_OK, ok);
    }

    fn close(self, stack: &mut DialogStack) {
        close_if_top(stack, self.dialog_id);
    }
}

pub struct SaveFilmModal(NameModal);

impl SaveFilmModal {
    pub fn open(data: &SaveFilm, res: &mut Resources, stack: &mut DialogStack) -> Option<Self> {
        let ok = mandrake_session::films::film_name_ok(&data.name.0, &data.last_name.0);
        NameModal::open(SAFE, STPT, &data.name.0, &data.names, true, ok, res, stack).map(Self)
    }

    pub fn frame(
        &mut self,
        data: &SaveFilm,
        stack: &mut DialogStack,
        hits: &[Hit],
        actions: &mut Vec<Action>,
    ) {
        self.0.frame(
            stack,
            hits,
            actions,
            Some(&data.names),
            |name| mandrake_session::films::film_name_ok(name, &data.last_name.0),
            Action::SaveFilmAs,
        );
    }

    pub fn close(self, stack: &mut DialogStack) {
        self.0.close(stack);
    }
}

pub fn follow_save_film(
    modal: &mut Option<SaveFilmModal>,
    data: Option<&SaveFilm>,
    res: &mut Resources,
    stack: &mut DialogStack,
    hits: &[Hit],
    actions: &mut Vec<Action>,
) -> bool {
    match (modal.as_mut(), data) {
        (None, Some(data)) => {
            *modal = SaveFilmModal::open(data, res, stack);
        }
        (Some(open), Some(data)) => open.frame(data, stack, hits, actions),
        (Some(_), None) => {
            if let Some(open) = modal.take() {
                open.close(stack);
            }
        }
        (None, None) => {}
    }
    modal.is_some()
}

pub struct RenameFilmModal(NameModal);

impl RenameFilmModal {
    pub fn open(data: &RenameFilm, res: &mut Resources, stack: &mut DialogStack) -> Option<Self> {
        let ok = mandrake_session::films::rename_name_ok(&data.name.0);
        NameModal::open(STPT, SAFE, &data.name.0, &data.names, false, ok, res, stack).map(Self)
    }

    pub fn frame(&mut self, stack: &mut DialogStack, hits: &[Hit], actions: &mut Vec<Action>) {
        self.0.frame(
            stack,
            hits,
            actions,
            None,
            mandrake_session::films::rename_name_ok,
            Action::RenameFilmAs,
        );
    }

    pub fn close(self, stack: &mut DialogStack) {
        self.0.close(stack);
    }
}
