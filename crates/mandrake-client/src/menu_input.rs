use crate::app::input::WheelNotches;
use mandrake_session::{UiEvent, UiKey};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};

pub(crate) fn ui_event(event: &WindowEvent) -> Option<UiEvent> {
    let mut wheel = WheelNotches::default();
    let mut out = Vec::with_capacity(1);
    push_ui_event(event, &mut wheel, &mut out);
    out.into_iter().next()
}

pub(crate) fn push_ui_event(event: &WindowEvent, wheel: &mut WheelNotches, out: &mut Vec<UiEvent>) {
    match event {
        WindowEvent::CursorMoved { position, .. } => out.push(UiEvent::PointerMoved {
            x: position.x.floor() as i32,
            y: position.y.floor() as i32,
        }),
        WindowEvent::MouseInput { state, button, .. } => {
            let left = match button {
                MouseButton::Left => true,
                MouseButton::Right => false,
                _ => return,
            };
            out.push(UiEvent::Button {
                left,
                pressed: *state == ElementState::Pressed,
            });
        }
        WindowEvent::MouseWheel { delta, .. } => {
            let notches = wheel.push(*delta);
            let dir = if notches > 0 { 1 } else { -1 };
            for _ in 0..notches.unsigned_abs() {
                out.push(UiEvent::Wheel(dir));
            }
        }
        _ => {}
    }
}

pub(crate) fn ui_key(code: KeyCode) -> Option<UiKey> {
    use KeyCode as K;
    Some(match code {
        K::Enter | K::NumpadEnter => UiKey::Return,
        K::Escape => UiKey::Escape,
        K::Space => UiKey::Space,
        K::Tab => UiKey::Tab,
        K::Backspace => UiKey::Backspace,
        K::Delete => UiKey::Delete,
        K::ArrowLeft => UiKey::Left,
        K::ArrowRight => UiKey::Right,
        K::ArrowUp => UiKey::Up,
        K::ArrowDown => UiKey::Down,
        K::Home => UiKey::Home,
        K::End => UiKey::End,
        K::PageUp => UiKey::PageUp,
        K::PageDown => UiKey::PageDown,
        K::KeyA => UiKey::Char('a'),
        K::KeyB => UiKey::Char('b'),
        K::KeyC => UiKey::Char('c'),
        K::KeyD => UiKey::Char('d'),
        K::KeyE => UiKey::Char('e'),
        K::KeyF => UiKey::Char('f'),
        K::KeyG => UiKey::Char('g'),
        K::KeyH => UiKey::Char('h'),
        K::KeyI => UiKey::Char('i'),
        K::KeyJ => UiKey::Char('j'),
        K::KeyK => UiKey::Char('k'),
        K::KeyL => UiKey::Char('l'),
        K::KeyM => UiKey::Char('m'),
        K::KeyN => UiKey::Char('n'),
        K::KeyO => UiKey::Char('o'),
        K::KeyP => UiKey::Char('p'),
        K::KeyQ => UiKey::Char('q'),
        K::KeyR => UiKey::Char('r'),
        K::KeyS => UiKey::Char('s'),
        K::KeyT => UiKey::Char('t'),
        K::KeyU => UiKey::Char('u'),
        K::KeyV => UiKey::Char('v'),
        K::KeyW => UiKey::Char('w'),
        K::KeyX => UiKey::Char('x'),
        K::KeyY => UiKey::Char('y'),
        K::KeyZ => UiKey::Char('z'),
        K::Digit0 => UiKey::Char('0'),
        K::Digit1 => UiKey::Char('1'),
        K::Digit2 => UiKey::Char('2'),
        K::Digit3 => UiKey::Char('3'),
        K::Digit4 => UiKey::Char('4'),
        K::Digit5 => UiKey::Char('5'),
        K::Digit6 => UiKey::Char('6'),
        K::Digit7 => UiKey::Char('7'),
        K::Digit8 => UiKey::Char('8'),
        K::Digit9 => UiKey::Char('9'),
        _ => return None,
    })
}

pub(crate) fn key_events(
    code: PhysicalKey,
    pressed: bool,
    repeat: bool,
    text: Option<&str>,
    held: ModifiersState,
    out: &mut Vec<UiEvent>,
) {
    if let PhysicalKey::Code(code) = code
        && let Some(key) = ui_key(code)
    {
        out.push(UiEvent::Key {
            key,
            pressed,
            repeat,
            shift: held.shift_key(),
            alt: held.alt_key(),
        });
    }
    if pressed && !held.alt_key() && !held.control_key() {
        out.extend(
            text.unwrap_or_default()
                .chars()
                .filter(|c| !c.is_control())
                .map(UiEvent::Text),
        );
    }
}
