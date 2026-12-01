//! Configure Controls dialog modeled directly on Myth II 1.8.5's `!key` layout.

use mandrake_common::FourCC;
use mandrake_session::{
    CONTROL_BINDING_COUNT, CONTROL_BINDING_SPECS, CapsLockPref, ControlsPreferences,
    ControlsPresetPref, HorizMouseMovementPref, MouseWheelPref, RightClickPref, UiEvent, UiKey,
    myth_key_name,
};
use mandrake_tag::font::{STYLE_BOLD, STYLE_PLAIN, text_flags};
use mandrake_tag::{DialogDefinition, Rect};

use super::ScreenFrame;
use crate::controls::key_list::KeyRow;
use crate::controls::list::list_flags;
use crate::controls::numb::Format;
use crate::core::{Dialog, DialogStack, dialog_flags};
use crate::resources::Resources;

pub const KEY_DIALOG: FourCC = FourCC(*b"!key");
const TFL_KEY_ART: FourCC = FourCC(*b"incp");
const BUTT: FourCC = FourCC(*b"butt");
const CHEK: FourCC = FourCC(*b"chek");
const NUMB: FourCC = FourCC(*b"numb");
const SLST: FourCC = FourCC(*b"slst");
const STAT: FourCC = FourCC(*b"stat");
const KEYL: FourCC = FourCC(*b"keyl");

const DIALOG_W: i32 = 640;
const DIALOG_H: i32 = 480;
const HALF_COUNT: usize = CONTROL_BINDING_COUNT / 2;

pub const OK: i16 = 1;
pub const CANCEL: i16 = 2;
pub const HELP_BOX: i16 = 3;
pub const LEFT_LIST: i16 = 4;
pub const RIGHT_LIST: i16 = 5;
pub const CURRENT_SET_LBL: i16 = 6;
pub const CURRENT_SET: i16 = 7;
pub const REVERT_SET: i16 = 8;
pub const RIGHT_CLICK_LBL: i16 = 9;
pub const RIGHT_CLICK: i16 = 10;
pub const MOUSE_WHEEL_LBL: i16 = 11;
pub const MOUSE_WHEEL: i16 = 12;
pub const CAPS_LOCK_LBL: i16 = 13;
pub const CAPS_LOCK: i16 = 14;
pub const HORIZ_MVMT_LBL: i16 = 15;
pub const HORIZ_MVMT: i16 = 16;

pub const ENABLE_MOUSE_MOVEMENT: i16 = 17;
pub const TOP_CORNERS_ROTATE: i16 = 18;
pub const BOTTOM_CORNERS_ORBIT: i16 = 19;
pub const REVERSE_AXIS: i16 = 20;
pub const LEFT_CLICK_NO_GESTURE: i16 = 21;
pub const TFL_MOUSE_ACTIONS: i16 = 22;

pub const USE_CONTROL_BAR_INV: i16 = 23;
pub const SYS_KEY_LAYOUT: i16 = 24;
pub const ALT_PRESET_RECALL: i16 = 25;
pub const RIGHT_CLICK_THROUGH_UI: i16 = 26;
pub const TILDE_IGNORES_INV: i16 = 27;
pub const ALT_UNIT_SELECTION: i16 = 28;

const FALLBACK_TITLE: i16 = 140;

const KEY_ESCAPE: u8 = 0x00;
const KEY_DELETE: u8 = 0x1d;
const KEY_FORWARD_DELETE: u8 = 0x4f;

pub enum ControlsOutcome {
    Open,
    Saved(Box<ControlsPreferences>),
    Cancelled,
}

pub struct ControlsModal {
    draft: ControlsPreferences,
    use_tfl_art: bool,
    selected_action: Option<usize>,
    last_pointer: Option<(i32, i32)>,
    last_set_row: Option<usize>,
    last_horiz_row: Option<usize>,
}

impl ControlsModal {
    pub fn open(
        data: &ControlsPreferences,
        is_tfl: bool,
        res: &mut Resources,
        stack: &mut DialogStack,
    ) -> Self {
        let key_art = if is_tfl {
            res.art(TFL_KEY_ART)
        } else {
            res.art(KEY_DIALOG)
        };
        let use_tfl_art = is_tfl && key_art.is_some();
        let def = DialogDefinition {
            version: 0,
            rect: Rect::new(0, 0, DIALOG_H, DIALOG_W),
            items: Vec::new(),
        };
        let mut dialog = Dialog::new(
            &def,
            KEY_DIALOG,
            dialog_flags::CENTERED | dialog_flags::MODAL | dialog_flags::NO_TAB,
            res,
        );
        if use_tfl_art {
            dialog.set_background(key_art, 0);
            build_tfl_incp_controls(&mut dialog, res);
        } else {
            if let Some(art) = key_art {
                dialog.set_background(Some(art), 0);
            } else {
                add_heading(
                    &mut dialog,
                    FALLBACK_TITLE,
                    Rect::new(14, 20, 34, 340),
                    b"CONFIGURE CONTROLS",
                    res,
                );
            }

            dialog.add_control(KEYL, LEFT_LIST, Rect::new(45, 14, 333, 242), b"", res);
            if let Some((item, list)) = dialog.control_mut(LEFT_LIST).and_then(|c| c.key_list_mut())
            {
                list.set_split_x(item, 112);
            }

            dialog.add_control(KEYL, RIGHT_LIST, Rect::new(45, 248, 333, 478), b"", res);
            if let Some((item, list)) = dialog
                .control_mut(RIGHT_LIST)
                .and_then(|c| c.key_list_mut())
            {
                list.set_split_x(item, 124);
            }

            add_label(
                &mut dialog,
                CURRENT_SET_LBL,
                Rect::new(47, 495, 63, 635),
                b"Current Set:",
                res,
            );
            add_selector(
                &mut dialog,
                CURRENT_SET,
                Rect::new(61, 499, 77, 619),
                &ControlsPresetPref::LABELS,
                res,
            );
            dialog.add_control(
                BUTT,
                REVERT_SET,
                Rect::new(79, 511, 101, 600),
                b"Revert Set",
                res,
            );

            add_label(
                &mut dialog,
                RIGHT_CLICK_LBL,
                Rect::new(106, 495, 122, 635),
                b"Right Click:",
                res,
            );
            add_selector(
                &mut dialog,
                RIGHT_CLICK,
                Rect::new(120, 499, 136, 619),
                &RightClickPref::LABELS,
                res,
            );

            add_label(
                &mut dialog,
                MOUSE_WHEEL_LBL,
                Rect::new(139, 495, 155, 635),
                b"Mouse Wheel:",
                res,
            );
            add_selector(
                &mut dialog,
                MOUSE_WHEEL,
                Rect::new(153, 499, 169, 619),
                &MouseWheelPref::LABELS,
                res,
            );

            add_label(
                &mut dialog,
                CAPS_LOCK_LBL,
                Rect::new(172, 495, 188, 635),
                b"Caps Lock:",
                res,
            );
            add_selector(
                &mut dialog,
                CAPS_LOCK,
                Rect::new(186, 499, 202, 619),
                &CapsLockPref::LABELS,
                res,
            );

            add_label(
                &mut dialog,
                HORIZ_MVMT_LBL,
                Rect::new(205, 495, 221, 635),
                b"Horiz Mouse Mvmt:",
                res,
            );
            add_selector(
                &mut dialog,
                HORIZ_MVMT,
                Rect::new(219, 499, 235, 619),
                &HorizMouseMovementPref::LABELS,
                res,
            );

            dialog.add_control(
                CHEK,
                ENABLE_MOUSE_MOVEMENT,
                Rect::new(354, 20, 371, 246),
                b"Enable Mouse Movement",
                res,
            );
            dialog.add_control(
                CHEK,
                TOP_CORNERS_ROTATE,
                Rect::new(371, 36, 388, 246),
                b"Top Corners Rotate Camera",
                res,
            );
            dialog.add_control(
                CHEK,
                BOTTOM_CORNERS_ORBIT,
                Rect::new(388, 36, 405, 246),
                b"Bottom Corners Orbit Camera",
                res,
            );
            dialog.add_control(
                CHEK,
                REVERSE_AXIS,
                Rect::new(405, 36, 422, 246),
                b"Reverse Axis",
                res,
            );
            dialog.add_control(
                CHEK,
                LEFT_CLICK_NO_GESTURE,
                Rect::new(422, 20, 439, 246),
                b"Left Click Doesn't Gesture",
                res,
            );
            dialog.add_control(
                CHEK,
                TFL_MOUSE_ACTIONS,
                Rect::new(439, 20, 456, 246),
                b"TFL Mouse Actions",
                res,
            );

            dialog.add_control(
                CHEK,
                USE_CONTROL_BAR_INV,
                Rect::new(354, 254, 371, 480),
                b"Use Control Bar Inventory",
                res,
            );
            dialog.add_control(
                CHEK,
                ALT_PRESET_RECALL,
                Rect::new(371, 254, 388, 480),
                b"Alternate Preset Recall",
                res,
            );
            dialog.add_control(
                CHEK,
                RIGHT_CLICK_THROUGH_UI,
                Rect::new(388, 254, 405, 480),
                b"Right Click Through UI",
                res,
            );
            dialog.add_control(
                CHEK,
                TILDE_IGNORES_INV,
                Rect::new(405, 254, 422, 480),
                b"Tilde Ignores Inventory",
                res,
            );
            dialog.add_control(
                CHEK,
                SYS_KEY_LAYOUT,
                Rect::new(422, 254, 439, 480),
                b"System Keyboard Layout",
                res,
            );
            dialog.add_control(
                CHEK,
                ALT_UNIT_SELECTION,
                Rect::new(439, 254, 456, 480),
                b"Alternate Unit Selection",
                res,
            );

            add_help_box(&mut dialog, HELP_BOX, Rect::new(352, 490, 430, 614), res);

            dialog.add_control(BUTT, CANCEL, Rect::new(442, 484, 464, 544), b"Cancel", res);
            dialog.add_control(BUTT, OK, Rect::new(442, 556, 464, 616), b"OK", res);
        }

        dialog.set_default_item(OK);
        dialog.set_cancel_item(CANCEL);

        let mut modal = Self {
            draft: data.clone(),
            use_tfl_art,
            selected_action: None,
            last_pointer: None,
            last_set_row: None,
            last_horiz_row: None,
        };
        modal.sync_controls(&mut dialog);
        stack.push(dialog);
        modal
    }

    pub fn select_action(&mut self, dialog: &mut Dialog, action_idx: Option<usize>) {
        self.selected_action = action_idx.filter(|&i| i < CONTROL_BINDING_COUNT);
        self.sync_selection(dialog);
    }

    pub fn frame(&mut self, frame: &mut ScreenFrame<'_>) -> ControlsOutcome {
        let Some(dialog) = frame.stack.find_mut(KEY_DIALOG) else {
            return ControlsOutcome::Cancelled;
        };

        let mut had_raw_key = false;
        for ev in frame.input.events {
            if let UiEvent::PointerMoved { x, y } = *ev {
                self.last_pointer = Some((x, y));
            }
            if matches!(ev, UiEvent::RawKey { pressed: true, .. }) {
                had_raw_key = true;
            }
        }

        if let Some(action_idx) = self.selected_action {
            for ev in frame.input.events {
                match *ev {
                    UiEvent::RawKey {
                        code,
                        pressed: true,
                    } => {
                        if code == KEY_ESCAPE {
                            self.selected_action = None;
                        } else if code == KEY_DELETE || code == KEY_FORWARD_DELETE {
                            self.draft.bindings[action_idx] = None;
                            self.selected_action = None;
                        } else if let Some(name) = myth_key_name(code) {
                            self.draft.bindings[action_idx] = Some(name.to_owned());
                            self.selected_action = None;
                        }
                        self.sync_controls(dialog);
                        break;
                    }
                    UiEvent::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        ..
                    } if !had_raw_key => {
                        match key {
                            UiKey::Escape => self.selected_action = None,
                            UiKey::Backspace | UiKey::Delete => {
                                self.draft.bindings[action_idx] = None;
                                self.selected_action = None;
                            }
                            other => {
                                if let Some(name) = ui_key_fallback_name(other) {
                                    self.draft.bindings[action_idx] = Some(name);
                                    self.selected_action = None;
                                }
                            }
                        }
                        self.sync_controls(dialog);
                        break;
                    }
                    UiEvent::Button {
                        left: false,
                        pressed: true,
                    } => {
                        self.draft.bindings[action_idx] = None;
                        self.selected_action = None;
                        self.sync_controls(dialog);
                        break;
                    }
                    _ => {}
                }
            }
        } else {
            for ev in frame.input.events {
                if let UiEvent::Button {
                    left: false,
                    pressed: true,
                } = *ev
                    && let Some((px, py)) = self.last_pointer
                    && let Some(idx) = action_at_screen_point(dialog, px, py)
                {
                    self.draft.bindings[idx] = None;
                    self.sync_controls(dialog);
                }
            }
        }

        if self.use_tfl_art {
            let set_sel = dialog
                .control_mut(CURRENT_SET)
                .and_then(|c| c.list_mut())
                .and_then(|l| l.selected());
            if set_sel != self.last_set_row
                && let Some(row) = set_sel
            {
                let preset = ControlsPresetPref::from_index(row);
                if preset != self.draft.preset {
                    self.draft.apply_preset(preset);
                    self.selected_action = None;
                    self.sync_controls(dialog);
                } else {
                    self.last_set_row = Some(row);
                }
            }

            let horiz_sel = dialog
                .control_mut(HORIZ_MVMT)
                .and_then(|c| c.list_mut())
                .and_then(|l| l.selected());
            if horiz_sel != self.last_horiz_row
                && let Some(row) = horiz_sel
            {
                self.draft.horiz_mouse_movement = HorizMouseMovementPref::from_index(row);
                self.last_horiz_row = Some(row);
            }
        }

        let hits: Vec<i16> = frame
            .hits
            .iter()
            .filter(|h| h.dialog == KEY_DIALOG)
            .map(|h| h.item)
            .collect();

        for item in hits {
            match item {
                OK => return ControlsOutcome::Saved(Box::new(self.draft.clone())),
                CANCEL => return ControlsOutcome::Cancelled,
                LEFT_LIST => {
                    let row = dialog
                        .control(LEFT_LIST)
                        .and_then(|c| c.key_list())
                        .and_then(|l| l.selected());
                    self.selected_action = row;
                    self.sync_selection(dialog);
                }
                RIGHT_LIST => {
                    let row = dialog
                        .control(RIGHT_LIST)
                        .and_then(|c| c.key_list())
                        .and_then(|l| l.selected())
                        .map(|r| HALF_COUNT + r);
                    self.selected_action = row;
                    self.sync_selection(dialog);
                }
                CURRENT_SET => {
                    if let Some(val) = selector_value(dialog, CURRENT_SET) {
                        let preset = ControlsPresetPref::from_index(val as usize);
                        if preset != self.draft.preset {
                            self.draft.apply_preset(preset);
                            self.selected_action = None;
                            self.sync_controls(dialog);
                        }
                    }
                }
                REVERT_SET => {
                    self.draft.revert_to_preset();
                    self.selected_action = None;
                    self.sync_controls(dialog);
                }
                RIGHT_CLICK => {
                    if let Some(val) = selector_value(dialog, RIGHT_CLICK) {
                        self.draft.right_click = RightClickPref::from_index(val as usize);
                    }
                }
                MOUSE_WHEEL => {
                    if let Some(val) = selector_value(dialog, MOUSE_WHEEL) {
                        self.draft.mouse_wheel = MouseWheelPref::from_index(val as usize);
                    }
                }
                CAPS_LOCK => {
                    if let Some(val) = selector_value(dialog, CAPS_LOCK) {
                        self.draft.caps_lock = CapsLockPref::from_index(val as usize);
                    }
                }
                HORIZ_MVMT => {
                    if let Some(val) = selector_value(dialog, HORIZ_MVMT) {
                        self.draft.horiz_mouse_movement =
                            HorizMouseMovementPref::from_index(val as usize);
                    }
                }
                ENABLE_MOUSE_MOVEMENT => {
                    self.draft.enable_mouse_movement = !self.draft.enable_mouse_movement;
                    self.sync_controls(dialog);
                }
                TOP_CORNERS_ROTATE => {
                    self.draft.top_corners_rotate_camera = !self.draft.top_corners_rotate_camera;
                    self.sync_controls(dialog);
                }
                BOTTOM_CORNERS_ORBIT => {
                    self.draft.bottom_corners_orbit_camera =
                        !self.draft.bottom_corners_orbit_camera;
                    self.sync_controls(dialog);
                }
                REVERSE_AXIS => {
                    self.draft.reverse_axis = !self.draft.reverse_axis;
                    self.sync_controls(dialog);
                }
                LEFT_CLICK_NO_GESTURE => {
                    self.draft.left_click_doesnt_gesture = !self.draft.left_click_doesnt_gesture;
                    self.sync_controls(dialog);
                }
                TFL_MOUSE_ACTIONS => {
                    self.draft.tfl_mouse_actions = !self.draft.tfl_mouse_actions;
                    self.sync_controls(dialog);
                }
                USE_CONTROL_BAR_INV => {
                    self.draft.use_control_bar_inventory = !self.draft.use_control_bar_inventory;
                    self.sync_controls(dialog);
                }
                ALT_PRESET_RECALL => {
                    self.draft.alternate_preset_recall = !self.draft.alternate_preset_recall;
                    self.sync_controls(dialog);
                }
                RIGHT_CLICK_THROUGH_UI => {
                    self.draft.right_click_through_ui = !self.draft.right_click_through_ui;
                    self.sync_controls(dialog);
                }
                TILDE_IGNORES_INV => {
                    self.draft.tilde_ignores_inventory = !self.draft.tilde_ignores_inventory;
                    self.sync_controls(dialog);
                }
                SYS_KEY_LAYOUT => {
                    self.draft.system_keyboard_layout = !self.draft.system_keyboard_layout;
                    self.sync_controls(dialog);
                }
                ALT_UNIT_SELECTION => {
                    self.draft.alternate_unit_selection = !self.draft.alternate_unit_selection;
                    self.sync_controls(dialog);
                }
                _ => {}
            }
        }

        ControlsOutcome::Open
    }

    fn sync_controls(&mut self, dialog: &mut Dialog) {
        let left_rows: Vec<KeyRow> = (0..HALF_COUNT)
            .map(|i| KeyRow {
                label: CONTROL_BINDING_SPECS[i].1,
                binding: self.draft.bindings[i].clone().unwrap_or_default(),
            })
            .collect();
        if let Some((item, list)) = dialog.control_mut(LEFT_LIST).and_then(|c| c.key_list_mut()) {
            list.set_rows(item, left_rows);
        }

        let right_rows: Vec<KeyRow> = (HALF_COUNT..CONTROL_BINDING_COUNT)
            .map(|i| KeyRow {
                label: CONTROL_BINDING_SPECS[i].1,
                binding: self.draft.bindings[i].clone().unwrap_or_default(),
            })
            .collect();
        if let Some((item, list)) = dialog
            .control_mut(RIGHT_LIST)
            .and_then(|c| c.key_list_mut())
        {
            list.set_rows(item, right_rows);
        }

        if self.use_tfl_art {
            let set_idx = self.draft.preset.index();
            if let Some(c) = dialog.control_mut(CURRENT_SET) {
                if let Some(list) = c.list_mut() {
                    list.select(set_idx);
                }
                c.item.dirty = true;
            }
            self.last_set_row = Some(set_idx);

            let horiz_idx = self.draft.horiz_mouse_movement.index();
            if let Some(c) = dialog.control_mut(HORIZ_MVMT) {
                if let Some(list) = c.list_mut() {
                    list.select(horiz_idx);
                }
                c.item.dirty = true;
            }
            self.last_horiz_row = Some(horiz_idx);
        } else {
            set_selector_value(dialog, CURRENT_SET, self.draft.preset.index() as i32);
            set_selector_value(
                dialog,
                HORIZ_MVMT,
                self.draft.horiz_mouse_movement.index() as i32,
            );
        }
        set_selector_value(dialog, RIGHT_CLICK, self.draft.right_click.index() as i32);
        set_selector_value(dialog, MOUSE_WHEEL, self.draft.mouse_wheel.index() as i32);
        set_selector_value(dialog, CAPS_LOCK, self.draft.caps_lock.index() as i32);

        let edge_on = self.draft.enable_mouse_movement;
        set_checked(dialog, ENABLE_MOUSE_MOVEMENT, edge_on);
        set_checked(
            dialog,
            TOP_CORNERS_ROTATE,
            self.draft.top_corners_rotate_camera,
        );
        set_checked(
            dialog,
            BOTTOM_CORNERS_ORBIT,
            self.draft.bottom_corners_orbit_camera,
        );
        set_checked(dialog, REVERSE_AXIS, self.draft.reverse_axis);
        dialog.set_enabled(TOP_CORNERS_ROTATE, false);
        dialog.set_enabled(BOTTOM_CORNERS_ORBIT, false);
        dialog.set_enabled(REVERSE_AXIS, edge_on);

        set_checked(
            dialog,
            LEFT_CLICK_NO_GESTURE,
            self.draft.left_click_doesnt_gesture,
        );
        set_checked(dialog, TFL_MOUSE_ACTIONS, self.draft.tfl_mouse_actions);

        set_checked(
            dialog,
            USE_CONTROL_BAR_INV,
            self.draft.use_control_bar_inventory,
        );
        set_checked(
            dialog,
            ALT_PRESET_RECALL,
            self.draft.alternate_preset_recall,
        );
        set_checked(
            dialog,
            RIGHT_CLICK_THROUGH_UI,
            self.draft.right_click_through_ui,
        );
        set_checked(
            dialog,
            TILDE_IGNORES_INV,
            self.draft.tilde_ignores_inventory,
        );
        set_checked(dialog, SYS_KEY_LAYOUT, self.draft.system_keyboard_layout);
        set_checked(
            dialog,
            ALT_UNIT_SELECTION,
            self.draft.alternate_unit_selection,
        );
        dialog.set_enabled(USE_CONTROL_BAR_INV, false);
        dialog.set_enabled(RIGHT_CLICK_THROUGH_UI, false);
        dialog.set_enabled(TILDE_IGNORES_INV, false);
        dialog.set_enabled(SYS_KEY_LAYOUT, false);
        dialog.set_enabled(ALT_UNIT_SELECTION, false);

        self.sync_selection(dialog);
    }

    fn sync_selection(&self, dialog: &mut Dialog) {
        let left_sel = self.selected_action.filter(|&i| i < HALF_COUNT);
        let right_sel = self.selected_action.and_then(|i| i.checked_sub(HALF_COUNT));
        if let Some((item, list)) = dialog.control_mut(LEFT_LIST).and_then(|c| c.key_list_mut()) {
            list.set_selected(item, left_sel);
        }
        if let Some((item, list)) = dialog
            .control_mut(RIGHT_LIST)
            .and_then(|c| c.key_list_mut())
        {
            list.set_selected(item, right_sel);
        }

        if let Some(idx) = self.selected_action {
            // Suppress Return/Escape dialog shortcuts while capturing a key binding.
            dialog.set_default_item(-1);
            dialog.set_cancel_item(-1);
            let label = CONTROL_BINDING_SPECS[idx].1;
            let msg = format!("Press key for:\r{label}\r\rDel: Unbind\rEsc: Cancel");
            set_text(dialog, HELP_BOX, &msg);
        } else {
            dialog.set_default_item(OK);
            dialog.set_cancel_item(CANCEL);
            set_text(dialog, HELP_BOX, "");
        }
    }
}

fn build_tfl_incp_controls(dialog: &mut Dialog, res: &mut Resources) {
    dialog.add_control(KEYL, LEFT_LIST, Rect::new(45, 22, 333, 246), b"", res);
    if let Some((item, list)) = dialog.control_mut(LEFT_LIST).and_then(|c| c.key_list_mut()) {
        list.set_split_x(item, 112);
    }

    dialog.add_control(KEYL, RIGHT_LIST, Rect::new(45, 258, 333, 486), b"", res);
    if let Some((item, list)) = dialog
        .control_mut(RIGHT_LIST)
        .and_then(|c| c.key_list_mut())
    {
        list.set_split_x(item, 124);
    }

    add_label(
        dialog,
        CURRENT_SET_LBL,
        Rect::new(47, 503, 63, 616),
        b"Current Set:",
        res,
    );
    dialog.add_control(SLST, CURRENT_SET, Rect::new(64, 505, 132, 614), b"", res);
    if let Some(list) = dialog.control_mut(CURRENT_SET).and_then(|c| c.list_mut()) {
        list.set_flag(list_flags::FRAME, false);
        list.set_flag(list_flags::FOCUS_RING, false);
        for (i, label) in ControlsPresetPref::LABELS.iter().enumerate() {
            list.add_row(label.as_bytes(), i as i32, true);
        }
    }
    dialog.add_control(
        BUTT,
        REVERT_SET,
        Rect::new(138, 508, 160, 608),
        b"Revert Set",
        res,
    );

    add_label(
        dialog,
        RIGHT_CLICK_LBL,
        Rect::new(174, 496, 190, 628),
        b"Right Click:",
        res,
    );
    add_selector(
        dialog,
        RIGHT_CLICK,
        Rect::new(190, 498, 206, 622),
        &RightClickPref::LABELS,
        res,
    );

    add_label(
        dialog,
        MOUSE_WHEEL_LBL,
        Rect::new(212, 496, 228, 628),
        b"Mouse Wheel:",
        res,
    );
    add_selector(
        dialog,
        MOUSE_WHEEL,
        Rect::new(228, 498, 244, 622),
        &MouseWheelPref::LABELS,
        res,
    );

    add_label(
        dialog,
        CAPS_LOCK_LBL,
        Rect::new(250, 496, 266, 628),
        b"Caps Lock:",
        res,
    );
    add_selector(
        dialog,
        CAPS_LOCK,
        Rect::new(266, 498, 282, 622),
        &CapsLockPref::LABELS,
        res,
    );

    dialog.add_control(
        CHEK,
        ENABLE_MOUSE_MOVEMENT,
        Rect::new(350, 27, 366, 240),
        b"Enable Mouse Movement",
        res,
    );
    add_label(
        dialog,
        HORIZ_MVMT_LBL,
        Rect::new(372, 31, 388, 240),
        b"Horizontal Mouse Movement:",
        res,
    );
    dialog.add_control(SLST, HORIZ_MVMT, Rect::new(389, 34, 433, 207), b"", res);
    if let Some(list) = dialog.control_mut(HORIZ_MVMT).and_then(|c| c.list_mut()) {
        list.set_flag(list_flags::FRAME, false);
        list.set_flag(list_flags::FOCUS_RING, false);
        for (i, label) in HorizMouseMovementPref::LABELS.iter().enumerate() {
            list.add_row(label.as_bytes(), i as i32, true);
        }
    }
    dialog.add_control(
        CHEK,
        REVERSE_AXIS,
        Rect::new(438, 27, 454, 240),
        b"Reverse Axis",
        res,
    );

    add_help_box(dialog, HELP_BOX, Rect::new(354, 265, 455, 400), res);

    dialog.add_control(
        CHEK,
        LEFT_CLICK_NO_GESTURE,
        Rect::new(352, 414, 368, 624),
        b"Left Click Doesn't Gesture",
        res,
    );
    dialog.add_control(
        CHEK,
        TFL_MOUSE_ACTIONS,
        Rect::new(372, 414, 388, 624),
        b"TFL Mouse Actions",
        res,
    );
    dialog.add_control(
        CHEK,
        ALT_PRESET_RECALL,
        Rect::new(392, 414, 408, 624),
        b"Alternate Preset Recall",
        res,
    );

    dialog.add_control(BUTT, CANCEL, Rect::new(440, 484, 462, 544), b"Cancel", res);
    dialog.add_control(BUTT, OK, Rect::new(440, 556, 462, 616), b"OK", res);
}

fn action_at_screen_point(dialog: &Dialog, px: i32, py: i32) -> Option<usize> {
    let b = dialog.bounds();
    let dx = px - b.left;
    let dy = py - b.top;
    if let Some(c) = dialog.control(LEFT_LIST)
        && c.item.rect.contains(dx, dy)
        && let Some(row) = c.key_list().and_then(|l| l.row_at(c.item.rect, dy))
    {
        return Some(row);
    }
    if let Some(c) = dialog.control(RIGHT_LIST)
        && c.item.rect.contains(dx, dy)
        && let Some(row) = c.key_list().and_then(|l| l.row_at(c.item.rect, dy))
    {
        return Some(HALF_COUNT + row);
    }
    None
}

fn ui_key_fallback_name(key: UiKey) -> Option<String> {
    Some(match key {
        UiKey::Return => "Return".to_owned(),
        UiKey::Space => "Space".to_owned(),
        UiKey::Tab => "Tab".to_owned(),
        UiKey::Left => "Left Arrow".to_owned(),
        UiKey::Right => "Right Arrow".to_owned(),
        UiKey::Up => "Up Arrow".to_owned(),
        UiKey::Down => "Down Arrow".to_owned(),
        UiKey::Home => "Home".to_owned(),
        UiKey::End => "End".to_owned(),
        UiKey::PageUp => "Page Up".to_owned(),
        UiKey::PageDown => "Page Down".to_owned(),
        UiKey::Char(c) if c.is_ascii_alphanumeric() => c.to_ascii_uppercase().to_string(),
        _ => return None,
    })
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

fn add_help_box(dialog: &mut Dialog, id: i16, rect: Rect, res: &mut Resources) {
    dialog.add_control(STAT, id, rect, b"", res);
    if let Some((item, st)) = dialog.control_mut(id).and_then(|c| c.static_text_mut()) {
        st.set_appearance(
            item,
            None,
            STYLE_PLAIN,
            Some(res.dialog_color(0)),
            Some(text_flags::WRAP | text_flags::SHADOW),
        );
    }
}

fn add_selector(
    dialog: &mut Dialog,
    id: i16,
    rect: Rect,
    labels: &'static [&'static str],
    res: &mut Resources,
) {
    dialog.add_control(NUMB, id, rect, b"", res);
    if let Some((item, numb)) = dialog.control_mut(id).and_then(|c| c.double_arrow_mut()) {
        numb.set_format(item, Format::Labels(labels));
        numb.set_value(item, 0, (labels.len() as i32).saturating_sub(1), 0);
        numb.set_wrapping(true);
    }
}

fn set_selector_value(dialog: &mut Dialog, id: i16, value: i32) {
    if let Some((item, numb)) = dialog.control_mut(id).and_then(|c| c.double_arrow_mut()) {
        numb.set_value(item, -1, -1, value);
    }
}

fn selector_value(dialog: &Dialog, id: i16) -> Option<i32> {
    dialog
        .control(id)
        .and_then(|c| c.double_arrow())
        .map(|n| n.value())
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
