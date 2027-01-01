use mandrake_common::FourCC;
use mandrake_session::screen::{ForcedGameplay, SoloGameplayOption};
use mandrake_session::{Action, NewGame, Screen};

use super::{OpenScreen, ScreenFrame, main_menu};
use crate::controls::button::button_flags;
use crate::controls::list::{EntryLook, List, list_flags};
use crate::core::{Dialog, DialogStack, dialog_flags};
use crate::resources::{BAIE, Resources};

pub const NEW_GAME: FourCC = FourCC(*b"!new");
pub const TFL_WARNING: FourCC = FourCC(*b"vtfl");
pub const CHOOSE_PLUGINS: FourCC = FourCC(*b"chpl");

const CHOOSE_PLUGINS_BG: FourCC = FourCC(*b"insp");
const PLUGIN_PREVIEW_ART: FourCC = FourCC(*b"##p#");

pub const OK: i16 = 1;
pub const CANCEL: i16 = 2;
pub const TAGSETS: i16 = 3;
pub const LEVELS: i16 = 6;
pub const DIFFICULTIES: i16 = 8;
pub const DESCRIPTION: i16 = 9;
pub const ACTIVE_TAGSETS: i16 = 11;
pub const ANTI_CLUMP: i16 = 12;
pub const TFL: i16 = 13;
pub const SPLASH: i16 = 14;
pub const CAMPAIGN_CAPTION: i16 = 15;
pub const CAMPAIGNS: i16 = 16;
pub const PREVIEW: i16 = 17;
pub const FILTER: i16 = 18;

pub const CHPL_OK: i16 = 1;
pub const CHPL_CANCEL: i16 = 2;
pub const CHPL_INACTIVE: i16 = 4;
pub const CHPL_ACTIVE: i16 = 5;
pub const CHPL_PREVIEW: i16 = 7;
pub const CHPL_ACTIVATE: i16 = 8;
pub const CHPL_DEACTIVATE: i16 = 9;
pub const CHPL_STATUS: i16 = 10;

const BAIE_RIGHT_ARROW: i32 = 17;
const BAIE_LEFT_ARROW: i32 = 18;

const WARNING_TEXT: i16 = 1;
const WARNING_FULL_TFL: i16 = 2;
const WARNING_ANTI_CLUMP: i16 = 3;
const WARNING_CANCEL: i16 = 4;

const NO_FILTER: &[u8] = b"(search)";
const SPLASH_ART: bool = true;
const PREVIEW_ART: bool = false;

const CHECKBOX_FLAGS: u32 = button_flags::SHAPE_LEFT | button_flags::STATE_WHEN_DISABLED;

fn list_of(dialog: &mut Dialog, id: i16) -> Option<&mut List> {
    dialog.control_mut(id)?.list_mut()
}

pub fn open(
    data: &NewGame,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    res.dialog(NEW_GAME)?;
    if !data.no_menu {
        main_menu::push_behind(res, stack);
    }
    open_over_game(data, res, stack)
}

pub fn open_over_game(
    data: &NewGame,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    let def = res.dialog(NEW_GAME)?;
    let art = res.art(NEW_GAME);
    let mut dialog = Dialog::new(&def, NEW_GAME, dialog_flags::MODAL, res);
    dialog.set_background(art, 0);
    if let Some(list) = list_of(&mut dialog, DIFFICULTIES) {
        list.set_flag(list_flags::KEEP_SELECTION, true);
        list.set_flag(list_flags::NO_SCROLLBAR, true);
        list.set_flag(list_flags::FRAME, false);
    }
    if let Some(list) = list_of(&mut dialog, LEVELS) {
        list.set_double_click_item(OK);
        list.set_flag(list_flags::FOCUS_RING, false);
        list.set_flag(list_flags::FRAME, true);
    }
    if let Some(list) = list_of(&mut dialog, CAMPAIGNS) {
        list.set_flag(list_flags::FRAME, false);
    }
    dialog.set_list_unfocusable(ACTIVE_TAGSETS);
    if let Some(list) = list_of(&mut dialog, ACTIVE_TAGSETS) {
        list.set_flag(list_flags::FOCUS_RING, false);
        list.set_flag(list_flags::FRAME, true);
        list.set_flag(list_flags::NO_ROW_CLICKS, true);
    }
    for id in [ANTI_CLUMP, TFL] {
        if let Some((_, button)) = dialog.control_mut(id).and_then(|c| c.button_mut()) {
            button.set_flags(CHECKBOX_FLAGS);
        }
    }
    if let Some((item, edit)) = dialog.control_mut(FILTER).and_then(|c| c.edit_mut()) {
        edit.set_text(item, NO_FILTER);
    }
    if let Some(list) = list_of(&mut dialog, DIFFICULTIES) {
        for (index, difficulty) in data.difficulties.iter().enumerate() {
            list.add_row(&difficulty.name.0, index as i32, true);
        }
    }
    dialog.set_focus(LEVELS);
    dialog.set_default_item(OK);
    dialog.set_cancel_item(CANCEL);
    let mut screen = Open {
        shown: Shown::default(),
        filter: NO_FILTER.to_vec(),
        campaigns_by_name: false,
        warning_open: false,
        chpl: None,
    };
    screen.sync_campaigns(&mut dialog, data);
    screen.shown.update(&mut dialog, data, res, 0);
    stack.push(dialog);
    Some(Box::new(screen))
}

#[derive(Default)]
struct Shown {
    campaigns: Vec<mandrake_session::Text>,
    levels: Vec<mandrake_session::LevelEntry>,
    level: Option<FourCC>,
    campaign: Option<usize>,
    difficulty: Option<i16>,
    active_tagsets: Vec<String>,
    art: Option<(Vec<String>, Option<FourCC>, Option<FourCC>)>,
    enables: Option<(bool, bool, Option<ForcedGameplay>, SoloGameplayOption)>,
}

impl Shown {
    fn update(&mut self, dialog: &mut Dialog, data: &NewGame, res: &mut Resources, tick: u64) {
        if self.levels != data.levels {
            if let Some(list) = list_of(dialog, LEVELS) {
                list.clear();
                for (index, level) in data.levels.iter().enumerate() {
                    let look = EntryLook {
                        listed: level.listed,
                        order: level.order,
                    };
                    list.add_entry(&level.name.0, index as i32, level.selectable, look);
                }
            }
            self.levels.clone_from(&data.levels);
            self.level = None;
        }
        if self.level != data.level {
            if let Some(list) = list_of(dialog, LEVELS) {
                match data.levels.iter().position(|l| Some(l.mesh) == data.level) {
                    Some(row) => {
                        list.select_value(row as i32);
                        list.show_selected();
                    }
                    None => list.clear_selection(),
                }
            }
            self.level = data.level;
        }
        if self.campaign != Some(data.campaign) {
            if let Some(list) = list_of(dialog, CAMPAIGNS) {
                list.select_value(data.campaign as i32);
                list.show_selected();
            }
            self.campaign = Some(data.campaign);
        }
        if self.difficulty != Some(data.difficulty) {
            if let Some(list) = list_of(dialog, DIFFICULTIES) {
                list.select_value(i32::from(data.difficulty));
                list.show_selected();
            }
            let description = usize::try_from(data.difficulty)
                .ok()
                .and_then(|d| data.difficulties.get(d))
                .map(|d| d.description.0.as_slice())
                .unwrap_or_default();
            if let Some((item, text)) = dialog
                .control_mut(DESCRIPTION)
                .and_then(|c| c.static_text_mut())
            {
                text.set_text(item, description);
            }
            self.difficulty = Some(data.difficulty);
        }
        if self.active_tagsets != data.active_tagsets {
            if let Some(list) = list_of(dialog, ACTIVE_TAGSETS) {
                list.clear();
                for (index, name) in data.active_tagsets.iter().enumerate() {
                    let encoded = mandrake_common::mac_roman::encode(name);
                    list.add_row(&encoded, index as i32, true);
                }
            }
            self.active_tagsets.clone_from(&data.active_tagsets);
        }
        let art_changed = self.art.as_ref().is_none_or(|(plugins, preview, splash)| {
            *plugins != data.art_plugins || *preview != data.preview || *splash != data.splash
        });
        if art_changed {
            set_art(dialog, SPLASH, data, SPLASH_ART, res, tick);
            set_art(dialog, PREVIEW, data, PREVIEW_ART, res, tick);
            self.art = Some((data.art_plugins.clone(), data.preview, data.splash));
        }
        let enables = (
            data.tagsets,
            data.gameplay_options,
            data.forced_gameplay,
            data.selected_gameplay,
        );
        if self.enables != Some(enables) {
            set_enables(dialog, data);
            self.enables = Some(enables);
        }
    }
}

fn set_art(
    dialog: &mut Dialog,
    id: i16,
    data: &NewGame,
    splash: bool,
    res: &mut Resources,
    tick: u64,
) {
    let tag = if splash { data.splash } else { data.preview };
    let art = tag.and_then(|tag| res.art_of_plugins(&data.art_plugins, tag));
    let visible = art.is_some();
    if let Some((item, bitmap)) = dialog.control_mut(id).and_then(|c| c.bitmap_mut()) {
        bitmap.set_drawing_flags(item, 0, tick);
        bitmap.set_art(item, art, 0, 0);
    }
    dialog.set_visible(id, visible);
}

fn set_enables(dialog: &mut Dialog, data: &NewGame) {
    dialog.set_enabled(TAGSETS, data.tagsets);
    let free = data.gameplay_options && data.forced_gameplay.is_none();
    dialog.set_enabled(ANTI_CLUMP, free);
    dialog.set_enabled(TFL, free);
    let effective = data.effective_gameplay();
    set_check(
        dialog,
        ANTI_CLUMP,
        effective == SoloGameplayOption::AntiClump,
    );
    set_check(dialog, TFL, effective == SoloGameplayOption::Tfl);
}

fn set_check(dialog: &mut Dialog, id: i16, on: bool) {
    if let Some((item, button)) = dialog.control_mut(id).and_then(|c| c.button_mut()) {
        button.set_state(item, i32::from(on));
    }
}

fn checked(dialog: &mut Dialog, id: i16) -> bool {
    dialog
        .control_mut(id)
        .and_then(|c| c.button_mut())
        .is_some_and(|(_, button)| button.state() != 0)
}

struct ChoosePluginsState {
    inactive: Vec<String>,
    active: Vec<String>,
}

struct Open {
    shown: Shown,
    filter: Vec<u8>,
    campaigns_by_name: bool,
    warning_open: bool,
    chpl: Option<ChoosePluginsState>,
}

impl Open {
    fn sync_campaigns(&mut self, dialog: &mut Dialog, data: &NewGame) {
        if self.shown.campaigns == data.campaigns {
            return;
        }
        if let Some(list) = list_of(dialog, CAMPAIGNS) {
            list.clear();
            for (index, name) in data.campaigns.iter().enumerate() {
                list.add_row(&name.0, index as i32, true);
            }
        }
        self.shown.campaigns.clone_from(&data.campaigns);
        self.shown.campaign = None;
        if self.campaigns_by_name {
            self.apply_campaign_sort(dialog, data);
        }
        self.apply_campaign_filter_rows(dialog);
    }

    fn apply_campaign_filter_rows(&self, dialog: &mut Dialog) {
        if self.filter == NO_FILTER {
            return;
        }
        let Some(list) = list_of(dialog, CAMPAIGNS) else {
            return;
        };
        for row in 0..list.row_count() {
            let holds = list
                .row_text(row)
                .is_some_and(|name| holds_any_case(name, &self.filter));
            list.set_row_visible(row, holds);
        }
    }

    fn apply_campaign_sort(&self, dialog: &mut Dialog, data: &NewGame) {
        let mut order: Vec<usize> = (0..data.campaigns.len()).collect();
        if self.campaigns_by_name {
            let first = order.len().min(1);
            order[first..].sort_by_key(|&i| data.campaigns[i].0.to_ascii_lowercase());
        }
        if let Some(list) = list_of(dialog, CAMPAIGNS) {
            list.sort_by(|value| {
                order
                    .iter()
                    .position(|&i| i as i32 == value)
                    .unwrap_or(usize::MAX)
            });
            list.show_selected();
        }
    }

    fn filter_campaigns(&mut self, dialog: &mut Dialog) {
        let Some(text) = dialog
            .control(FILTER)
            .and_then(|c| c.edit())
            .map(|e| e.text())
        else {
            return;
        };
        if text == self.filter.as_slice() {
            return;
        };
        self.filter.clear();
        self.filter.extend_from_slice(text);
        self.apply_campaign_filter_rows(dialog);
    }

    fn sort_campaigns(&mut self, dialog: &mut Dialog, data: &NewGame) {
        self.campaigns_by_name = !self.campaigns_by_name;
        self.apply_campaign_sort(dialog, data);
    }

    fn ok(&mut self, frame: &mut ScreenFrame<'_>, data: &NewGame) {
        if !data.can_start {
            return;
        }
        let tfl_on = data.gameplay_options
            && data.forced_gameplay.is_none()
            && frame
                .stack
                .find_mut(NEW_GAME)
                .is_some_and(|d| checked(d, TFL));
        match data.tfl_conflict.as_ref().filter(|_| tfl_on) {
            Some(plugin) => self.warn(frame, &plugin.0),
            None => frame.out.actions.push(Action::StartLevel),
        }
    }

    fn warn(&mut self, frame: &mut ScreenFrame<'_>, plugin: &[u8]) {
        let Some(def) = frame.res.dialog(TFL_WARNING) else {
            frame.out.actions.push(Action::StartLevel);
            return;
        };
        let mut dialog = Dialog::new(&def, TFL_WARNING, dialog_flags::MODAL, frame.res);
        let text = [
            b"Warning: \"",
            plugin,
            b"\" possibly conflicts with full TFL Gameplay and may fail to load.\r\r".as_slice(),
            b"Anti-clumping is a safer alternative if you're not sure it will work with TFL.",
        ]
        .concat();
        if let Some((item, static_text)) = dialog
            .control_mut(WARNING_TEXT)
            .and_then(|c| c.static_text_mut())
        {
            static_text.set_text(item, &text);
        }
        dialog.set_default_item(WARNING_ANTI_CLUMP);
        dialog.set_cancel_item(WARNING_CANCEL);
        frame.stack.push(dialog);
        self.warning_open = true;
    }

    fn warning_hit(&mut self, item: i16, frame: &mut ScreenFrame<'_>) {
        if !matches!(item, WARNING_FULL_TFL | WARNING_ANTI_CLUMP | WARNING_CANCEL) {
            return;
        }
        frame.stack.pop();
        self.warning_open = false;
        if item == WARNING_ANTI_CLUMP {
            if let Some(dialog) = frame.stack.find_mut(NEW_GAME) {
                set_check(dialog, TFL, false);
                set_check(dialog, ANTI_CLUMP, true);
            }
            frame
                .out
                .actions
                .push(Action::SetGameplayOption(SoloGameplayOption::AntiClump));
        }
        if item != WARNING_CANCEL {
            frame.out.actions.push(Action::StartLevel);
        }
    }

    fn open_chpl(&mut self, frame: &mut ScreenFrame<'_>, data: &NewGame) {
        if !data.tagsets {
            return;
        }
        let Some(def) = frame.res.dialog(CHOOSE_PLUGINS) else {
            return;
        };
        let bg = frame.res.art(CHOOSE_PLUGINS_BG);
        let mut dialog = Dialog::new(&def, CHOOSE_PLUGINS, dialog_flags::MODAL, frame.res);
        dialog.set_background(bg, 0);
        if let Some(list) = list_of(&mut dialog, CHPL_INACTIVE) {
            list.set_double_click_item(CHPL_ACTIVATE);
            list.set_flag(list_flags::FOCUS_RING, false);
            list.set_flag(list_flags::FRAME, true);
        }
        if let Some(list) = list_of(&mut dialog, CHPL_ACTIVE) {
            list.set_double_click_item(CHPL_DEACTIVATE);
            list.set_flag(list_flags::FOCUS_RING, false);
            list.set_flag(list_flags::FRAME, true);
        }
        let baie = frame.res.art(BAIE);
        if let Some((item, button)) = dialog
            .control_mut(CHPL_ACTIVATE)
            .and_then(|c| c.button_mut())
        {
            button.set_shape(item, baie.clone(), BAIE_RIGHT_ARROW);
        }
        if let Some((item, button)) = dialog
            .control_mut(CHPL_DEACTIVATE)
            .and_then(|c| c.button_mut())
        {
            button.set_shape(item, baie, BAIE_LEFT_ARROW);
        }
        if let Some((item, text)) = dialog
            .control_mut(CHPL_STATUS)
            .and_then(|c| c.static_text_mut())
        {
            text.set_text(item, b"");
        }
        dialog.set_default_item(CHPL_OK);
        dialog.set_cancel_item(CHPL_CANCEL);
        dialog.set_focus(CHPL_INACTIVE);

        let active: Vec<String> = data
            .active_tagsets
            .iter()
            .filter(|name| {
                data.available_tagsets
                    .iter()
                    .any(|avail| avail.eq_ignore_ascii_case(name))
            })
            .cloned()
            .collect();
        let mut inactive: Vec<String> = data
            .available_tagsets
            .iter()
            .filter(|avail| !active.iter().any(|act| act.eq_ignore_ascii_case(avail)))
            .cloned()
            .collect();
        inactive.sort_by_key(|name| name.to_ascii_lowercase());
        let state = ChoosePluginsState { inactive, active };
        populate_chpl_lists(&mut dialog, &state, None, None);
        sync_chpl_controls(&mut dialog, &state, None, frame.res, frame.now_tick);
        frame.stack.push(dialog);
        self.chpl = Some(state);
    }

    fn chpl_hit(&mut self, item: i16, frame: &mut ScreenFrame<'_>) {
        match item {
            CHPL_OK => {
                frame.stack.pop();
                if let Some(state) = self.chpl.take() {
                    frame
                        .out
                        .actions
                        .push(Action::SetActiveTagsets(state.active));
                }
            }
            CHPL_CANCEL => {
                frame.stack.pop();
                self.chpl = None;
            }
            CHPL_INACTIVE => {
                let Some(state) = self.chpl.as_ref() else {
                    return;
                };
                if let Some(dialog) = frame.stack.find_mut(CHOOSE_PLUGINS) {
                    let preview = list_of(dialog, CHPL_INACTIVE)
                        .and_then(|l| l.selected_value())
                        .and_then(|i| usize::try_from(i).ok())
                        .and_then(|i| state.inactive.get(i))
                        .map(String::as_str);
                    sync_chpl_controls(dialog, state, preview, frame.res, frame.now_tick);
                }
            }
            CHPL_ACTIVE => {
                let Some(state) = self.chpl.as_ref() else {
                    return;
                };
                if let Some(dialog) = frame.stack.find_mut(CHOOSE_PLUGINS) {
                    let preview = list_of(dialog, CHPL_ACTIVE)
                        .and_then(|l| l.selected_value())
                        .and_then(|i| usize::try_from(i).ok())
                        .and_then(|i| state.active.get(i))
                        .map(String::as_str);
                    sync_chpl_controls(dialog, state, preview, frame.res, frame.now_tick);
                }
            }
            CHPL_ACTIVATE => {
                let Some(state) = self.chpl.as_mut() else {
                    return;
                };
                let Some(dialog) = frame.stack.find_mut(CHOOSE_PLUGINS) else {
                    return;
                };
                let Some(index) = list_of(dialog, CHPL_INACTIVE)
                    .and_then(|l| l.selected_value())
                    .and_then(|i| usize::try_from(i).ok())
                    .filter(|&i| i < state.inactive.len())
                else {
                    return;
                };
                let moved = state.inactive.remove(index);
                state.active.push(moved);
                let next_inactive =
                    (!state.inactive.is_empty()).then(|| index.min(state.inactive.len() - 1));
                let next_active = Some(state.active.len() - 1);
                populate_chpl_lists(dialog, state, next_inactive, next_active);
                let preview = state.active.last().map(String::as_str);
                sync_chpl_controls(dialog, state, preview, frame.res, frame.now_tick);
            }
            CHPL_DEACTIVATE => {
                let Some(state) = self.chpl.as_mut() else {
                    return;
                };
                let Some(dialog) = frame.stack.find_mut(CHOOSE_PLUGINS) else {
                    return;
                };
                let Some(index) = list_of(dialog, CHPL_ACTIVE)
                    .and_then(|l| l.selected_value())
                    .and_then(|i| usize::try_from(i).ok())
                    .filter(|&i| i < state.active.len())
                else {
                    return;
                };
                let moved = state.active.remove(index);
                state.inactive.push(moved.clone());
                state.inactive.sort_by_key(|name| name.to_ascii_lowercase());
                let next_inactive = state
                    .inactive
                    .iter()
                    .position(|name| name.eq_ignore_ascii_case(&moved));
                let next_active =
                    (!state.active.is_empty()).then(|| index.min(state.active.len() - 1));
                populate_chpl_lists(dialog, state, next_inactive, next_active);
                let preview = next_inactive
                    .and_then(|i| state.inactive.get(i))
                    .map(String::as_str);
                sync_chpl_controls(dialog, state, preview, frame.res, frame.now_tick);
            }
            _ => {}
        }
    }
}

fn populate_chpl_lists(
    dialog: &mut Dialog,
    state: &ChoosePluginsState,
    select_inactive: Option<usize>,
    select_active: Option<usize>,
) {
    if let Some(list) = list_of(dialog, CHPL_INACTIVE) {
        list.clear();
        for (index, name) in state.inactive.iter().enumerate() {
            let encoded = mandrake_common::mac_roman::encode(name);
            list.add_row(&encoded, index as i32, true);
        }
        match select_inactive {
            Some(row) if row < state.inactive.len() => {
                list.select_value(row as i32);
                list.show_selected();
            }
            _ => list.clear_selection(),
        }
    }
    if let Some(list) = list_of(dialog, CHPL_ACTIVE) {
        list.clear();
        for (index, name) in state.active.iter().enumerate() {
            let encoded = mandrake_common::mac_roman::encode(name);
            list.add_row(&encoded, index as i32, true);
        }
        match select_active {
            Some(row) if row < state.active.len() => {
                list.select_value(row as i32);
                list.show_selected();
            }
            _ => list.clear_selection(),
        }
    }
}

fn sync_chpl_controls(
    dialog: &mut Dialog,
    _state: &ChoosePluginsState,
    preview_plugin: Option<&str>,
    res: &mut Resources,
    tick: u64,
) {
    let can_activate = list_of(dialog, CHPL_INACTIVE)
        .and_then(|l| l.selected_value())
        .is_some();
    let can_deactivate = list_of(dialog, CHPL_ACTIVE)
        .and_then(|l| l.selected_value())
        .is_some();
    dialog.set_enabled(CHPL_ACTIVATE, can_activate);
    dialog.set_enabled(CHPL_DEACTIVATE, can_deactivate);
    let art =
        preview_plugin.and_then(|name| res.art_of_plugins(&[name.to_owned()], PLUGIN_PREVIEW_ART));
    let visible = art.is_some();
    if let Some((item, bitmap)) = dialog
        .control_mut(CHPL_PREVIEW)
        .and_then(|c| c.bitmap_mut())
    {
        bitmap.set_drawing_flags(item, 0, tick);
        bitmap.set_art(item, art, 0, 0);
    }
    dialog.set_visible(CHPL_PREVIEW, visible);
}

fn holds_any_case(name: &[u8], text: &[u8]) -> bool {
    text.is_empty()
        || name
            .windows(text.len())
            .any(|window| window.eq_ignore_ascii_case(text))
}

impl OpenScreen for Open {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        let (Screen::NewGame(data)
        | Screen::Playing {
            overlay: Some(mandrake_session::Overlay::NewGame(data)),
        }) = screen
        else {
            return;
        };
        for hit in frame.hits {
            if hit.dialog == TFL_WARNING {
                self.warning_hit(hit.item, frame);
                continue;
            }
            if hit.dialog == CHOOSE_PLUGINS {
                self.chpl_hit(hit.item, frame);
                continue;
            }
            if hit.dialog != NEW_GAME || self.warning_open || self.chpl.is_some() {
                continue;
            }
            match hit.item {
                OK => {
                    self.ok(frame, data);
                    continue;
                }
                CANCEL => {
                    frame.out.actions.push(Action::Cancel);
                    continue;
                }
                TAGSETS => {
                    self.open_chpl(frame, data);
                    continue;
                }
                _ => {}
            }
            let Some(dialog) = frame.stack.find_mut(NEW_GAME) else {
                continue;
            };
            match hit.item {
                LEVELS => {
                    let row = list_of(dialog, LEVELS).and_then(|l| l.selected_value());
                    if let Some(level) = row.and_then(|r| data.levels.get(r as usize)) {
                        frame.out.actions.push(Action::ChooseLevel(level.mesh));
                    }
                }
                CAMPAIGNS => {
                    let row = list_of(dialog, CAMPAIGNS).and_then(|l| l.selected_value());
                    if let Some(index) = row {
                        frame.out.actions.push(Action::ChooseCampaign {
                            index: index as usize,
                            all_levels: frame.input.shift_held,
                            include_secret: frame.input.shift_held && frame.input.ctrl_held,
                        });
                    }
                }
                DIFFICULTIES => {
                    if let Some(row) =
                        list_of(dialog, DIFFICULTIES).and_then(|l| l.selected_value())
                    {
                        frame.out.actions.push(Action::ChooseDifficulty(row as i16));
                    }
                }
                ANTI_CLUMP => {
                    let on = data.effective_gameplay() != SoloGameplayOption::AntiClump;
                    set_check(dialog, ANTI_CLUMP, on);
                    if on {
                        set_check(dialog, TFL, false);
                    }
                    let option = if on {
                        SoloGameplayOption::AntiClump
                    } else {
                        SoloGameplayOption::Default
                    };
                    frame.out.actions.push(Action::SetGameplayOption(option));
                }
                TFL => {
                    let on = data.effective_gameplay() != SoloGameplayOption::Tfl;
                    set_check(dialog, TFL, on);
                    if on {
                        set_check(dialog, ANTI_CLUMP, false);
                    }
                    let option = if on {
                        SoloGameplayOption::Tfl
                    } else {
                        SoloGameplayOption::Default
                    };
                    frame.out.actions.push(Action::SetGameplayOption(option));
                }
                CAMPAIGN_CAPTION => self.sort_campaigns(dialog, data),
                _ => {}
            }
        }
        let tick = frame.now_tick;
        if let Some(dialog) = frame.stack.find_mut(NEW_GAME) {
            self.sync_campaigns(dialog, data);
            self.filter_campaigns(dialog);
            self.shown.update(dialog, data, frame.res, tick);
        }
    }
}
