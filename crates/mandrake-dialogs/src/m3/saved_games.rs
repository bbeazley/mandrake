use mandrake_common::FourCC;
use mandrake_session::{
    Action, Overlay, SaveDetails, SaveGame, SavedGames, Screen, Snapshot, Text,
};
use mandrake_tag::font::text_flags;

use super::modals::follow_yesno;
use super::{
    DIBA, PARCHMENT_HEADER_INK, PARCHMENT_INK, format_difficulty, open_panel, open_parchment_panel,
    set_preview_snapshot, style_button_colored, style_parchment_list, style_static_colored,
};
use crate::core::{Dialog, DialogStack, dialog_flags};
use crate::resources::Resources;
use crate::screens::{OpenScreen, ScreenFrame};

pub const LOAH: FourCC = FourCC(*b"loah");
pub const LOAE: FourCC = FourCC(*b"loae");
pub const LOAG: FourCC = FourCC(*b"loag");
pub const LOAF: FourCC = FourCC(*b"loaf");

const LOAD_BG_ART: FourCC = FourCC(*b"LBG1");
const LOAD_TITLE_ART: FourCC = FourCC(*b"LTit");
const LOAD_LEFT_ART: FourCC = FourCC(*b"LLLi");
const LOAD_RIGHT_ART: FourCC = FourCC(*b"LRLi");
const LOAD_CANCEL_ART: FourCC = FourCC(*b"LB01");
const LOAD_OK_ART: FourCC = FourCC(*b"LB02");
const LOAD_DELETE_ART: FourCC = FourCC(*b"LB03");

pub const LOAE_LIST: i16 = 999;
pub const LOAE_TITLE: i16 = 3;
pub const LOAE_DELETE: i16 = 2;

pub const LOAG_CANCEL: i16 = 10;
pub const LOAG_LOAD: i16 = 11;
pub const LOAG_NAME: i16 = 4;
pub const LOAG_LEVEL: i16 = 5;
pub const LOAG_LEVEL_DATE: i16 = 6;
pub const LOAG_SAVE_DATE: i16 = 7;
pub const LOAG_DIFFICULTY: i16 = 8;

pub const SAVI: FourCC = FourCC(*b"savi");
pub const SAVE: FourCC = FourCC(*b"save");
pub const SAVG: FourCC = FourCC(*b"savg");
pub const SAVF: FourCC = FourCC(*b"savf");

const SAVE_BG_ART: FourCC = FourCC(*b"SBG1");
const SAVE_TITLE_ART: FourCC = FourCC(*b"STit");
const SAVE_LEFT_ART: FourCC = FourCC(*b"SLLi");
const SAVE_RIGHT_ART: FourCC = FourCC(*b"IRLi");
const SAVE_CANCEL_ART: FourCC = FourCC(*b"SBu1");
const SAVE_OK_ART: FourCC = FourCC(*b"SBu2");

pub const SAVE_LIST: i16 = 999;
pub const SAVE_HEADER: i16 = 3;
pub const SAVE_TITLE_LABEL: i16 = 1;
pub const SAVE_EDIT: i16 = 2;

pub const SAVG_CANCEL: i16 = 10;
pub const SAVG_SAVE: i16 = 11;
pub const SAVG_NAME: i16 = 4;
pub const SAVG_LEVEL: i16 = 5;
pub const SAVG_LEVEL_DATE: i16 = 6;
pub const SAVG_SAVE_DATE: i16 = 7;
pub const SAVG_DIFFICULTY: i16 = 8;

type SnapKey = (u32, u32, usize, u64);

fn hash_bytes(bytes: &[u8]) -> u64 {
    const K: u64 = 0x517c_c1b7_2722_0a95;
    let mut h: u64 = bytes.len() as u64;
    let (chunks, rem) = bytes.as_chunks::<8>();
    for chunk in chunks {
        let word = u64::from_le_bytes(*chunk);
        h = (h.rotate_left(5) ^ word).wrapping_mul(K);
    }
    if !rem.is_empty() {
        let mut tail = [0u8; 8];
        tail[..rem.len()].copy_from_slice(rem);
        h = (h.rotate_left(5) ^ u64::from_le_bytes(tail)).wrapping_mul(K);
    }
    h
}

fn snap_key(snap: Option<&Snapshot>) -> Option<SnapKey> {
    snap.map(|s| (s.width, s.height, s.rgba.len(), hash_bytes(&s.rgba)))
}

fn difficulty_prefix(res: &mut Resources) -> Vec<u8> {
    // Work around `bina:savg` item 8 referencing `;load;4` ("Delete") instead of `;load;3`.
    let prefix = res.raw_string_line(FourCC(*b"load"), 3);
    if prefix.is_empty() {
        b"DIFFICULTY:".to_vec()
    } else {
        prefix.to_vec()
    }
}

fn format_difficulty_line(prefix: &[u8], difficulty: Option<i16>, res: &mut Resources) -> Vec<u8> {
    let Some(diff) = difficulty else {
        return Vec::new();
    };
    let label = format_difficulty(diff, res);
    let mut out = prefix.to_vec();
    if !label.is_empty() {
        out.push(b' ');
        out.extend_from_slice(&label);
    }
    out
}

fn apply_save_details(
    dialog: &mut Dialog,
    items: [i16; 4],
    diff_prefix: &[u8],
    details: Option<&SaveDetails>,
    fallback_date: &[u8],
    res: &mut Resources,
) {
    let [level_id, level_date_id, save_date_id, diff_id] = items;
    if let Some(d) = details {
        dialog.set_static_text(level_id, &d.level.0);
        dialog.set_static_text(level_date_id, &d.level_date.0);
        let save_date = if d.save_date.0.is_empty() {
            fallback_date
        } else {
            &d.save_date.0
        };
        dialog.set_static_text(save_date_id, save_date);
        let diff = format_difficulty_line(diff_prefix, d.difficulty, res);
        dialog.set_static_text(diff_id, &diff);
    } else {
        dialog.set_static_text(level_id, b"");
        dialog.set_static_text(level_date_id, b"");
        dialog.set_static_text(save_date_id, fallback_date);
        dialog.set_static_text(diff_id, b"");
    }
}

fn format_replace_prompt(existing: &[u8], res: &mut Resources) -> (Vec<u8>, Vec<u8>) {
    let title = res.raw_string_line(FourCC(*b"save"), 5).to_vec();
    let title = if title.is_empty() {
        b"Saved Game Already Exists".to_vec()
    } else {
        title
    };
    let template = res.raw_string_line(FourCC(*b"save"), 6);
    let msg = if let Some(pos) = template.windows(2).position(|w| w == b"%s") {
        let mut out = Vec::with_capacity(template.len() - 2 + existing.len());
        out.extend_from_slice(&template[..pos]);
        out.extend_from_slice(existing);
        out.extend_from_slice(&template[pos + 2..]);
        out
    } else if !template.is_empty() {
        template.to_vec()
    } else {
        let mut out = b"Replace \"".to_vec();
        out.extend_from_slice(existing);
        out.extend_from_slice(b"\"?");
        out
    };
    (title, msg)
}

pub fn open_load(
    data: &SavedGames,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    if let Some(diba) = open_panel(DIBA, Some(LOAD_BG_ART), 0, res) {
        stack.push(diba);
    }
    if let Some(loah) = open_panel(LOAH, Some(LOAD_TITLE_ART), dialog_flags::TRANSPARENT, res) {
        stack.push(loah);
    }

    let mut loae = open_parchment_panel(LOAE, Some(LOAD_LEFT_ART), dialog_flags::TRANSPARENT, res)?;
    style_static_colored(
        &mut loae,
        LOAE_TITLE,
        3,
        PARCHMENT_HEADER_INK,
        Some(text_flags::COLOR_CODES),
        res,
    );
    style_button_colored(
        &mut loae,
        LOAE_DELETE,
        LOAD_DELETE_ART,
        3,
        PARCHMENT_HEADER_INK,
        res,
    );
    style_parchment_list(&mut loae, LOAE_LIST, res);
    loae.set_focus(LOAE_LIST);
    stack.push(loae);

    let mut loag =
        open_parchment_panel(LOAG, Some(LOAD_RIGHT_ART), dialog_flags::TRANSPARENT, res)?;
    style_button_colored(
        &mut loag,
        LOAG_CANCEL,
        LOAD_CANCEL_ART,
        3,
        PARCHMENT_HEADER_INK,
        res,
    );
    style_button_colored(
        &mut loag,
        LOAG_LOAD,
        LOAD_OK_ART,
        3,
        PARCHMENT_HEADER_INK,
        res,
    );
    for id in [LOAG_NAME, LOAG_LEVEL, LOAG_LEVEL_DATE] {
        style_static_colored(
            &mut loag,
            id,
            3,
            PARCHMENT_INK,
            Some(text_flags::COLOR_CODES),
            res,
        );
    }
    for id in [LOAG_SAVE_DATE, LOAG_DIFFICULTY] {
        style_static_colored(
            &mut loag,
            id,
            3,
            PARCHMENT_HEADER_INK,
            Some(text_flags::COLOR_CODES),
            res,
        );
    }
    loag.set_static_text(LOAG_LEVEL, b"");
    loag.set_static_text(LOAG_LEVEL_DATE, b"");
    loag.set_static_text(LOAG_DIFFICULTY, b"");
    loag.set_default_item(LOAG_LOAD);
    loag.set_cancel_item(LOAG_CANCEL);
    stack.push(loag);

    if let Some(loaf) = open_panel(LOAF, None, dialog_flags::TRANSPARENT, res) {
        stack.push(loaf);
    }

    let diff_prefix = difficulty_prefix(res);
    let mut screen = LoadScreen {
        names: Vec::new(),
        selected: None,
        date: Text::default(),
        details: None,
        diff_prefix,
        snapshot: None,
        delete_open: false,
    };
    screen.sync(data, res, stack);
    Some(Box::new(screen))
}

struct LoadScreen {
    names: Vec<Text>,
    selected: Option<usize>,
    date: Text,
    details: Option<SaveDetails>,
    diff_prefix: Vec<u8>,
    snapshot: Option<SnapKey>,
    delete_open: bool,
}

impl LoadScreen {
    fn sync(&mut self, data: &SavedGames, res: &mut Resources, stack: &mut DialogStack) {
        if self.names != data.names {
            self.names = data.names.clone();
            if let Some(loae) = stack.find_mut(LOAE)
                && let Some(list) = loae.list_mut(LOAE_LIST)
            {
                list.clear();
                for (row, name) in data.names.iter().enumerate() {
                    list.add_row(&name.0, row as i32, true);
                }
            }
        }

        if self.selected != data.selected || self.date != data.date || self.details != data.details
        {
            self.selected = data.selected;
            self.date = data.date.clone();
            self.details = data.details.clone();
            if let Some(loae) = stack.find_mut(LOAE)
                && let Some(list) = loae.list_mut(LOAE_LIST)
            {
                match data.selected {
                    Some(row) => list.select(row),
                    None => list.clear_selection(),
                }
            }
            if let Some(loag) = stack.find_mut(LOAG) {
                let name = data
                    .selected
                    .and_then(|r| data.names.get(r))
                    .map(|n| n.0.as_slice())
                    .unwrap_or(&[]);
                loag.set_static_text(LOAG_NAME, name);
                apply_save_details(
                    loag,
                    [LOAG_LEVEL, LOAG_LEVEL_DATE, LOAG_SAVE_DATE, LOAG_DIFFICULTY],
                    &self.diff_prefix,
                    data.details.as_ref(),
                    &data.date.0,
                    res,
                );
            }
        }

        let key = snap_key(data.snapshot.as_ref());
        if self.snapshot != key {
            self.snapshot = key;
            if let Some(loaf) = stack.find_mut(LOAF) {
                set_preview_snapshot(loaf, data.snapshot.as_ref(), None, res);
            }
        }

        if let Some(loae) = stack.find_mut(LOAE) {
            loae.set_enabled_if(LOAE_DELETE, data.delete);
        }
        if let Some(loag) = stack.find_mut(LOAG) {
            loag.set_enabled_if(LOAG_LOAD, data.can_open);
        }
    }
}

impl OpenScreen for LoadScreen {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        let data = match screen {
            Screen::SavedGames(data)
            | Screen::Playing {
                overlay: Some(Overlay::SavedGames(data)),
            } => *data,
            _ => return,
        };

        if follow_yesno(
            &mut self.delete_open,
            data.delete_save.as_ref(),
            |delete, _| {
                let mut msg = b"Delete \"".to_vec();
                msg.extend_from_slice(&delete.name.0);
                msg.extend_from_slice(b"\"?");
                (b"DELETE SAVED GAME".to_vec(), msg)
            },
            Action::ConfirmDeleteSave,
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
                (LOAE, LOAE_LIST) => {
                    let row = frame
                        .stack
                        .find(LOAE)
                        .and_then(|d| d.selected_list_value(LOAE_LIST))
                        .and_then(|v| usize::try_from(v).ok());
                    if let Some(row) = row {
                        frame.out.actions.push(Action::ChooseSave(row));
                        if double_click && data.can_open {
                            frame.out.actions.push(Action::OpenSave);
                        }
                    }
                }
                (LOAE, LOAE_DELETE) => frame.out.actions.push(Action::DeleteSave),
                (LOAG, LOAG_LOAD) => {
                    if data.can_open {
                        frame.out.actions.push(Action::OpenSave);
                    }
                }
                (LOAG, LOAG_CANCEL) => frame.out.actions.push(Action::Cancel),
                _ => {}
            }
        }
    }
}

pub fn open_save(
    data: &SaveGame,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    if let Some(diba) = open_panel(DIBA, Some(SAVE_BG_ART), 0, res) {
        stack.push(diba);
    }
    if let Some(savi) = open_panel(SAVI, Some(SAVE_TITLE_ART), dialog_flags::TRANSPARENT, res) {
        stack.push(savi);
    }

    let mut save = open_parchment_panel(SAVE, Some(SAVE_LEFT_ART), dialog_flags::TRANSPARENT, res)?;
    style_static_colored(
        &mut save,
        SAVE_HEADER,
        3,
        PARCHMENT_HEADER_INK,
        Some(text_flags::COLOR_CODES),
        res,
    );
    style_static_colored(
        &mut save,
        SAVE_TITLE_LABEL,
        3,
        PARCHMENT_HEADER_INK,
        Some(text_flags::COLOR_CODES),
        res,
    );
    style_parchment_list(&mut save, SAVE_LIST, res);
    save.set_edit_text(SAVE_EDIT, &data.name.0);
    save.set_focus(SAVE_EDIT);
    stack.push(save);

    let mut savg =
        open_parchment_panel(SAVG, Some(SAVE_RIGHT_ART), dialog_flags::TRANSPARENT, res)?;
    style_button_colored(
        &mut savg,
        SAVG_CANCEL,
        SAVE_CANCEL_ART,
        3,
        PARCHMENT_HEADER_INK,
        res,
    );
    style_button_colored(
        &mut savg,
        SAVG_SAVE,
        SAVE_OK_ART,
        3,
        PARCHMENT_HEADER_INK,
        res,
    );
    for id in [SAVG_NAME, SAVG_LEVEL, SAVG_LEVEL_DATE] {
        style_static_colored(
            &mut savg,
            id,
            3,
            PARCHMENT_INK,
            Some(text_flags::COLOR_CODES),
            res,
        );
    }
    for id in [SAVG_SAVE_DATE, SAVG_DIFFICULTY] {
        style_static_colored(
            &mut savg,
            id,
            3,
            PARCHMENT_HEADER_INK,
            Some(text_flags::COLOR_CODES),
            res,
        );
    }
    savg.set_static_text(SAVG_NAME, &data.name.0);
    savg.set_static_text(SAVG_LEVEL, b"");
    savg.set_static_text(SAVG_LEVEL_DATE, b"");
    savg.set_static_text(SAVG_SAVE_DATE, b"");
    savg.set_static_text(SAVG_DIFFICULTY, b"");
    savg.set_default_item(SAVG_SAVE);
    savg.set_cancel_item(SAVG_CANCEL);
    savg.set_enabled(
        SAVG_SAVE,
        mandrake_session::saves::save_name_ok(&data.name.0),
    );
    stack.push(savg);

    if let Some(savf) = open_panel(SAVF, None, dialog_flags::TRANSPARENT, res) {
        stack.push(savf);
    }

    let diff_prefix = difficulty_prefix(res);
    let selected_row = data.names.iter().position(|n| n.0 == data.name.0);
    let mut screen = SaveScreen {
        names: Vec::new(),
        selected_row,
        shown_details: None,
        diff_prefix,
        snapshot: None,
        last_name: data.name.0.clone(),
        replace_open: false,
    };
    screen.sync(data, res, stack);
    Some(Box::new(screen))
}

struct SaveScreen {
    names: Vec<Text>,
    selected_row: Option<usize>,
    shown_details: Option<SaveDetails>,
    diff_prefix: Vec<u8>,
    snapshot: Option<SnapKey>,
    last_name: Vec<u8>,
    replace_open: bool,
}

impl SaveScreen {
    fn sync_details(&mut self, data: &SaveGame, res: &mut Resources, stack: &mut DialogStack) {
        let active = self
            .selected_row
            .and_then(|r| data.save_details.get(r))
            .or(data.details.as_ref());
        if self.shown_details.as_ref() != active {
            self.shown_details = active.cloned();
            if let Some(savg) = stack.find_mut(SAVG) {
                apply_save_details(
                    savg,
                    [SAVG_LEVEL, SAVG_LEVEL_DATE, SAVG_SAVE_DATE, SAVG_DIFFICULTY],
                    &self.diff_prefix,
                    active,
                    b"",
                    res,
                );
            }
        }
    }

    fn sync(&mut self, data: &SaveGame, res: &mut Resources, stack: &mut DialogStack) {
        if self.names != data.names {
            self.names = data.names.clone();
            self.selected_row = data.names.iter().position(|n| n.0 == self.last_name);
            if let Some(save) = stack.find_mut(SAVE)
                && let Some(list) = save.list_mut(SAVE_LIST)
            {
                list.clear();
                for (row, name) in data.names.iter().enumerate() {
                    list.add_row(&name.0, row as i32, true);
                }
                match self.selected_row {
                    Some(row) => list.select(row),
                    None => list.clear_selection(),
                }
            }
        }
        self.sync_details(data, res, stack);
        let key = snap_key(data.snapshot.as_ref());
        if self.snapshot != key {
            self.snapshot = key;
            if let Some(savf) = stack.find_mut(SAVF) {
                set_preview_snapshot(savf, data.snapshot.as_ref(), None, res);
            }
        }
    }
}

impl OpenScreen for SaveScreen {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        let Screen::Playing {
            overlay: Some(Overlay::SaveGame(data)),
        } = screen
        else {
            return;
        };

        if follow_yesno(
            &mut self.replace_open,
            data.replace.as_ref(),
            |existing, res| format_replace_prompt(&existing.0, res),
            Action::ReplaceSave,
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
                (SAVE, SAVE_LIST) => {
                    let row = frame
                        .stack
                        .find(SAVE)
                        .and_then(|d| d.selected_list_value(SAVE_LIST))
                        .and_then(|v| usize::try_from(v).ok());
                    if let Some(r) = row
                        && let Some(name) = data.names.get(r)
                    {
                        self.selected_row = Some(r);
                        if let Some(save) = frame.stack.find_mut(SAVE) {
                            save.set_edit_text(SAVE_EDIT, &name.0);
                        }
                        self.sync_details(data, frame.res, frame.stack);
                        if double_click && mandrake_session::saves::save_name_ok(&name.0) {
                            frame.out.actions.push(Action::SaveGameAs(name.clone()));
                        }
                    }
                }
                (SAVG, SAVG_SAVE) => {
                    let name = frame
                        .stack
                        .find(SAVE)
                        .map(|d| d.edit_text_slice(SAVE_EDIT).to_vec())
                        .unwrap_or_default();
                    if mandrake_session::saves::save_name_ok(&name) {
                        frame.out.actions.push(Action::SaveGameAs(Text(name)));
                    }
                }
                (SAVG, SAVG_CANCEL) => frame.out.actions.push(Action::Cancel),
                _ => {}
            }
        }

        let changed = frame
            .stack
            .find(SAVE)
            .map(|d| d.edit_text_slice(SAVE_EDIT) != self.last_name.as_slice())
            .unwrap_or(!self.last_name.is_empty());
        if changed {
            self.last_name.clear();
            if let Some(save) = frame.stack.find(SAVE) {
                self.last_name
                    .extend_from_slice(save.edit_text_slice(SAVE_EDIT));
            }
            self.selected_row = data.names.iter().position(|n| n.0 == self.last_name);
            self.sync_details(data, frame.res, frame.stack);
            if let Some(savg) = frame.stack.find_mut(SAVG) {
                savg.set_static_text(SAVG_NAME, &self.last_name);
                savg.set_enabled_if(
                    SAVG_SAVE,
                    mandrake_session::saves::save_name_ok(&self.last_name),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use mandrake_tag::{DialogDefinition, Rect};

    use super::*;
    use crate::core::Dialog;

    fn solid_snapshot(w: u32, h: u32, rgba: [u8; 4]) -> Snapshot {
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            pixels.extend_from_slice(&rgba);
        }
        Snapshot {
            width: w,
            height: h,
            rgba: pixels,
        }
    }

    fn make_preview_stack(id: FourCC) -> (Resources, DialogStack) {
        let mut res = Resources::from_source(|_, _| None);
        let mut stack = DialogStack::m3();
        let def = DialogDefinition {
            version: 0,
            rect: Rect::new(0, 0, 4, 4),
            items: Vec::new(),
        };
        stack.push(Dialog::new(&def, id, dialog_flags::NO_BACKGROUND, &mut res));
        (res, stack)
    }

    #[test]
    fn switching_between_identically_sized_save_thumbnails_updates_preview() {
        let snap_a = solid_snapshot(4, 4, [0xe0, 0x20, 0x10, 0xff]);
        let snap_b = solid_snapshot(4, 4, [0x10, 0x40, 0xd0, 0xff]);
        assert_ne!(snap_key(Some(&snap_a)), snap_key(Some(&snap_b)));

        let (mut res, mut stack) = make_preview_stack(LOAF);
        let mut screen = LoadScreen {
            names: Vec::new(),
            selected: None,
            date: Text::default(),
            details: None,
            diff_prefix: b"DIFFICULTY:".to_vec(),
            snapshot: None,
            delete_open: false,
        };

        let mut data = SavedGames {
            names: vec![Text(b"Save A".to_vec()), Text(b"Save B".to_vec())],
            selected: Some(0),
            date: Text(b"Day 1".to_vec()),
            snapshot: Some(snap_a),
            can_open: true,
            delete: true,
            ..SavedGames::default()
        };
        screen.sync(&data, &mut res, &mut stack);
        let _ = stack.redraw_with_static(&res, 0);
        let pixels_a = stack.find(LOAF).unwrap().bitmap().pixels.clone();

        data.selected = Some(1);
        data.snapshot = Some(snap_b);
        screen.sync(&data, &mut res, &mut stack);
        let _ = stack.redraw_with_static(&res, 1);
        let pixels_b = stack.find(LOAF).unwrap().bitmap().pixels.clone();

        assert_ne!(
            pixels_a, pixels_b,
            "switching to another save with identical thumbnail dimensions must update LOAF preview"
        );
    }

    #[test]
    fn save_screen_updates_preview_when_identically_sized_snapshot_changes() {
        let snap_a = solid_snapshot(4, 4, [0x20, 0xc0, 0x30, 0xff]);
        let snap_b = solid_snapshot(4, 4, [0xc0, 0x20, 0xb0, 0xff]);

        let (mut res, mut stack) = make_preview_stack(SAVF);
        let mut screen = SaveScreen {
            names: Vec::new(),
            selected_row: None,
            shown_details: None,
            diff_prefix: b"DIFFICULTY:".to_vec(),
            snapshot: None,
            last_name: Vec::new(),
            replace_open: false,
        };

        let mut data = SaveGame {
            names: vec![Text(b"Save A".to_vec())],
            name: Text(b"Save A".to_vec()),
            snapshot: Some(snap_a),
            ..SaveGame::default()
        };
        screen.sync(&data, &mut res, &mut stack);
        let _ = stack.redraw_with_static(&res, 0);
        let pixels_a = stack.find(SAVF).unwrap().bitmap().pixels.clone();

        data.snapshot = Some(snap_b);
        screen.sync(&data, &mut res, &mut stack);
        let _ = stack.redraw_with_static(&res, 1);
        let pixels_b = stack.find(SAVF).unwrap().bitmap().pixels.clone();

        assert_ne!(
            pixels_a, pixels_b,
            "replacing save snapshot with identical dimensions must update SAVF preview"
        );
    }
}
