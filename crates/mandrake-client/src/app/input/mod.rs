mod commands;
mod keymap;
mod selection;
#[cfg(test)]
mod tests;
mod window_events;

use crate::app::ClientApp;
use crate::app::shell::{WindowFacts, binding_modifiers};
use crate::clock::Instant;
use crate::controls::{ControlAction, MythKey, WheelEffect};
use crate::interface_setup::world_frame;
use crate::overlays::MoveGesture;
use crate::picking::{
    PickWorld, drawn_units_in_rect, hover_pick, ray_terrain_intersection, unproject_cursor,
};
use crate::region_view::{VIEW_BARS, ViewBars, view_bars};
use crate::{
    audio_out, command_bar, controls, hud, media, move_marker, selection_input, selection_rules,
    ui_scale,
};
use mandrake_view::selection as view_selection;
use tracing::{debug, info};
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::keyboard::{Key, KeyCode, KeyLocation, ModifiersState, NamedKey, PhysicalKey};

pub(super) const BACKQUOTE_KEY: MythKey = MythKey(0x10);

use keymap::UP_ARROW;
#[cfg(test)]
pub(crate) use keymap::{
    alt_and_super_myth_keys_for_os, myth_key, myth_key_with_layout, named_myth_key_for_os,
};
pub(crate) use keymap::{confined_cursor_target, myth_key_for_event};

const PIXELS_PER_WHEEL_NOTCH: f64 = 40.0;

#[derive(Default)]
pub(crate) struct WheelNotches {
    pixels: f64,
}

impl WheelNotches {
    pub(crate) fn clear(&mut self) {
        self.pixels = 0.0;
    }

    pub(crate) fn push(&mut self, delta: MouseScrollDelta) -> i32 {
        match delta {
            MouseScrollDelta::LineDelta(_, y) => {
                self.pixels = 0.0;
                if y > 0.0 {
                    1
                } else if y < 0.0 {
                    -1
                } else {
                    0
                }
            }
            MouseScrollDelta::PixelDelta(pos) => {
                if pos.y == 0.0 {
                    return 0;
                }
                if self.pixels != 0.0 && pos.y.signum() != self.pixels.signum() {
                    self.pixels = 0.0;
                }
                self.pixels += pos.y;
                let notches = (self.pixels / PIXELS_PER_WHEEL_NOTCH).trunc() as i32;
                self.pixels -= f64::from(notches) * PIXELS_PER_WHEEL_NOTCH;
                notches
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DialogAsk {
    Pause,
    Hints,
    Quicksave,
}

pub(crate) fn right_click_mode(option: controls::RightClick) -> selection_input::RightClickMode {
    use selection_input::RightClickMode;
    match option {
        controls::RightClick::Ignored => RightClickMode::Ignored,
        controls::RightClick::GestureMove => RightClickMode::GestureMove,
        controls::RightClick::AttackGround => RightClickMode::AttackGround,
        controls::RightClick::DeselectUnits => RightClickMode::DeselectUnits,
    }
}

pub(crate) fn toggle_status_bar(hud: &mut hud::Hud, bars: &ViewBars) -> bool {
    let shown = hud.toggle_status_bar();
    bars.set_status_bar(shown);
    shown
}

pub(crate) fn toggle_control_bar(hud: &mut hud::Hud, bars: &ViewBars) -> Option<bool> {
    let shown = hud.toggle_control_bar()?;
    bars.set_control_bar(shown);
    Some(shown)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModelessRoute {
    Dialog,
    Game,
    Both,
}

pub(crate) fn modeless_route(
    event: &WindowEvent,
    pointer: (i32, i32),
    rect: [i32; 4],
    pressed_in_dialog: &mut bool,
    right_click_through_ui: bool,
) -> ModelessRoute {
    let inside = pointer.0 >= rect[0]
        && pointer.0 < rect[0] + rect[2]
        && pointer.1 >= rect[1]
        && pointer.1 < rect[1] + rect[3];
    match event {
        WindowEvent::CursorMoved { .. }
        | WindowEvent::CursorEntered { .. }
        | WindowEvent::CursorLeft { .. } => ModelessRoute::Both,
        WindowEvent::MouseInput {
            button: MouseButton::Right,
            ..
        } if right_click_through_ui => ModelessRoute::Game,
        WindowEvent::MouseInput {
            state: ElementState::Pressed,
            ..
        } => {
            if inside || *pressed_in_dialog {
                *pressed_in_dialog = true;
                ModelessRoute::Dialog
            } else {
                ModelessRoute::Game
            }
        }
        WindowEvent::MouseInput {
            state: ElementState::Released,
            ..
        } => {
            if std::mem::take(pressed_in_dialog) {
                ModelessRoute::Dialog
            } else {
                ModelessRoute::Game
            }
        }
        WindowEvent::MouseWheel { .. } if inside => ModelessRoute::Dialog,
        _ => ModelessRoute::Game,
    }
}
