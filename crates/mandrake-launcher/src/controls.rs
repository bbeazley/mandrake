pub use mandrake_conf::controls::{
    ActionGroup, Binding as KeyBinding, CapsLock as CapsLockOption, ControlAction, ControlOptions,
    ControlsConfig, ControlsProfile, ControlsSet, HorizMouseMovement as HorizMouseMovementOption,
    KEY_NAMES, LEFT_HANDED_CAMERA_BINDINGS, LayoutPreset, Modifiers as KeyModifiers,
    MouseWheel as MouseWheelOption, MythKey, RIGHT_HANDED_CAMERA_BINDINGS,
    RightClick as RightClickOption, format_binding_list, read_controls_profile, read_controls_set,
    write_controls_profile, write_controls_set,
};

pub fn egui_key_to_myth_key(key: egui::Key, physical_key: Option<egui::Key>) -> Option<MythKey> {
    if physical_key == Some(egui::Key::Plus) {
        return MythKey::from_name("Keypad Plus");
    }
    if physical_key == Some(egui::Key::Equals) {
        return MythKey::from_name("Plus");
    }
    let name = match key {
        egui::Key::Escape => "Escape",
        egui::Key::F1 => "F1",
        egui::Key::F2 => "F2",
        egui::Key::F3 => "F3",
        egui::Key::F4 => "F4",
        egui::Key::F5 => "F5",
        egui::Key::F6 => "F6",
        egui::Key::F7 => "F7",
        egui::Key::F8 => "F8",
        egui::Key::F9 => "F9",
        egui::Key::F10 => "F10",
        egui::Key::F11 => "F11",
        egui::Key::F12 => "F12",
        egui::Key::F13 => "F13",
        egui::Key::F14 => "F14",
        egui::Key::F15 => "F15",
        egui::Key::Backtick => "Backquote",
        egui::Key::Num1 => "1",
        egui::Key::Num2 => "2",
        egui::Key::Num3 => "3",
        egui::Key::Num4 => "4",
        egui::Key::Num5 => "5",
        egui::Key::Num6 => "6",
        egui::Key::Num7 => "7",
        egui::Key::Num8 => "8",
        egui::Key::Num9 => "9",
        egui::Key::Num0 => "0",
        egui::Key::Minus => "Minus",
        egui::Key::Equals | egui::Key::Plus => "Plus",
        egui::Key::Backspace => "Delete",
        egui::Key::Tab => "Tab",
        egui::Key::Q => "Q",
        egui::Key::W => "W",
        egui::Key::E => "E",
        egui::Key::R => "R",
        egui::Key::T => "T",
        egui::Key::Y => "Y",
        egui::Key::U => "U",
        egui::Key::I => "I",
        egui::Key::O => "O",
        egui::Key::P => "P",
        egui::Key::OpenBracket | egui::Key::OpenCurlyBracket => "Left Brace",
        egui::Key::CloseBracket | egui::Key::CloseCurlyBracket => "Right Brace",
        egui::Key::Backslash | egui::Key::Pipe => "Backslash",
        egui::Key::CapsLock => "Caps Lock",
        egui::Key::A => "A",
        egui::Key::S => "S",
        egui::Key::D => "D",
        egui::Key::F => "F",
        egui::Key::G => "G",
        egui::Key::H => "H",
        egui::Key::J => "J",
        egui::Key::K => "K",
        egui::Key::L => "L",
        egui::Key::Semicolon | egui::Key::Colon => "Semicolon",
        egui::Key::Quote => "Quote",
        egui::Key::Enter => "Return",
        egui::Key::ShiftLeft | egui::Key::ShiftRight => "Shift",
        egui::Key::Z => "Z",
        egui::Key::X => "X",
        egui::Key::C => "C",
        egui::Key::V => "V",
        egui::Key::B => "B",
        egui::Key::N => "N",
        egui::Key::M => "M",
        egui::Key::Comma => "Less Than",
        egui::Key::Period => "Greater Than",
        egui::Key::Slash | egui::Key::Questionmark => "Question Mark",
        egui::Key::ControlLeft | egui::Key::ControlRight => "Control",
        egui::Key::AltLeft | egui::Key::AltRight | egui::Key::SuperLeft | egui::Key::SuperRight => {
            "Alt/Command"
        }
        egui::Key::Space => "Space",
        egui::Key::ArrowUp => "Up Arrow",
        egui::Key::ArrowDown => "Down Arrow",
        egui::Key::ArrowLeft => "Left Arrow",
        egui::Key::ArrowRight => "Right Arrow",
        egui::Key::Insert | egui::Key::Help => "Help",
        egui::Key::Home => "Home",
        egui::Key::PageUp => "Page Up",
        egui::Key::Delete => "Forward Delete",
        egui::Key::End => "End",
        egui::Key::PageDown => "Page Down",
        egui::Key::NumLock | egui::Key::Clear => "Keypad Clear",
        _ => return None,
    };
    MythKey::from_name(name)
}

pub fn is_egui_modifier_key(key: egui::Key) -> bool {
    matches!(
        key,
        egui::Key::ShiftLeft
            | egui::Key::ShiftRight
            | egui::Key::ControlLeft
            | egui::Key::ControlRight
            | egui::Key::AltLeft
            | egui::Key::AltRight
            | egui::Key::SuperLeft
            | egui::Key::SuperRight
    )
}

pub fn binding_from_egui_key(
    key: egui::Key,
    physical_key: Option<egui::Key>,
    modifiers: egui::Modifiers,
) -> Option<KeyBinding> {
    let myth_key = egui_key_to_myth_key(key, physical_key)?;
    if myth_key.is_modifier() {
        return Some(KeyBinding {
            key: myth_key,
            modifiers: KeyModifiers::default(),
        });
    }
    Some(KeyBinding {
        key: myth_key,
        modifiers: KeyModifiers {
            ctrl: modifiers.ctrl,
            shift: modifiers.shift,
            alt: modifiers.alt || modifiers.mac_cmd,
        },
    })
}
