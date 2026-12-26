use super::*;

pub(super) const UP_ARROW: MythKey = MythKey(0x48);

pub(crate) fn myth_key(code: KeyCode) -> Option<MythKey> {
    use KeyCode::*;
    let name = match code {
        Escape => "Escape",
        F1 => "F1",
        F2 => "F2",
        F3 => "F3",
        F4 => "F4",
        F5 => "F5",
        F6 => "F6",
        F7 => "F7",
        F8 => "F8",
        F9 => "F9",
        F10 => "F10",
        F11 => "F11",
        F12 => "F12",
        F13 => "F13",
        F14 => "F14",
        F15 => "F15",
        Backquote => "Backquote",
        Digit1 => "1",
        Digit2 => "2",
        Digit3 => "3",
        Digit4 => "4",
        Digit5 => "5",
        Digit6 => "6",
        Digit7 => "7",
        Digit8 => "8",
        Digit9 => "9",
        Digit0 => "0",
        Minus => "Minus",
        Equal => "Plus",
        Backspace => "Delete",
        Tab => "Tab",
        KeyQ => "Q",
        KeyW => "W",
        KeyE => "E",
        KeyR => "R",
        KeyT => "T",
        KeyY => "Y",
        KeyU => "U",
        KeyI => "I",
        KeyO => "O",
        KeyP => "P",
        BracketLeft => "Left Brace",
        BracketRight => "Right Brace",
        Backslash => "Backslash",
        CapsLock => "Caps Lock",
        KeyA => "A",
        KeyS => "S",
        KeyD => "D",
        KeyF => "F",
        KeyG => "G",
        KeyH => "H",
        KeyJ => "J",
        KeyK => "K",
        KeyL => "L",
        Semicolon => "Semicolon",
        Quote => "Quote",
        Enter => "Return",
        ShiftLeft | ShiftRight => "Shift",
        KeyZ => "Z",
        KeyX => "X",
        KeyC => "C",
        KeyV => "V",
        KeyB => "B",
        KeyN => "N",
        KeyM => "M",
        Comma => "Less Than",
        Period => "Greater Than",
        Slash => "Question Mark",
        ControlLeft | ControlRight => "Control",
        AltLeft | AltRight => {
            return Some(alt_and_super_myth_keys_for_os(cfg!(target_os = "macos")).0);
        }
        SuperLeft | SuperRight => {
            return Some(alt_and_super_myth_keys_for_os(cfg!(target_os = "macos")).1);
        }
        Space => "Space",
        ArrowUp => "Up Arrow",
        ArrowDown => "Down Arrow",
        ArrowLeft => "Left Arrow",
        ArrowRight => "Right Arrow",
        Insert | Help => "Help",
        Home => "Home",
        PageUp => "Page Up",
        Delete => "Forward Delete",
        End => "End",
        PageDown => "Page Down",
        NumLock => "Keypad Clear",
        NumpadEqual => "Keypad Equal",
        NumpadDivide => "Keypad Slash",
        NumpadMultiply => "Keypad Asterisk",
        Numpad0 => "Keypad 0",
        Numpad1 => "Keypad 1",
        Numpad2 => "Keypad 2",
        Numpad3 => "Keypad 3",
        Numpad4 => "Keypad 4",
        Numpad5 => "Keypad 5",
        Numpad6 => "Keypad 6",
        Numpad7 => "Keypad 7",
        Numpad8 => "Keypad 8",
        Numpad9 => "Keypad 9",
        NumpadSubtract => "Keypad Minus",
        NumpadAdd => "Keypad Plus",
        NumpadEnter => "Keypad Enter",
        NumpadDecimal => "Keypad Period",
        _ => return None,
    };
    MythKey::from_name(name)
}

pub(crate) const fn alt_and_super_myth_keys_for_os(is_macos: bool) -> (MythKey, MythKey) {
    if is_macos {
        (MythKey::OPTION, MythKey::ALT_COMMAND)
    } else {
        (MythKey::ALT_COMMAND, MythKey::OPTION)
    }
}

fn named_myth_key(named: NamedKey) -> Option<MythKey> {
    named_myth_key_for_os(named, cfg!(target_os = "macos"))
}

pub(crate) fn named_myth_key_for_os(named: NamedKey, is_macos: bool) -> Option<MythKey> {
    let name = match named {
        NamedKey::Escape => "Escape",
        NamedKey::F1 => "F1",
        NamedKey::F2 => "F2",
        NamedKey::F3 => "F3",
        NamedKey::F4 => "F4",
        NamedKey::F5 => "F5",
        NamedKey::F6 => "F6",
        NamedKey::F7 => "F7",
        NamedKey::F8 => "F8",
        NamedKey::F9 => "F9",
        NamedKey::F10 => "F10",
        NamedKey::F11 => "F11",
        NamedKey::F12 => "F12",
        NamedKey::F13 => "F13",
        NamedKey::F14 => "F14",
        NamedKey::F15 => "F15",
        NamedKey::Backspace => "Delete",
        NamedKey::Tab => "Tab",
        NamedKey::CapsLock => "Caps Lock",
        NamedKey::Enter => "Return",
        NamedKey::Shift => "Shift",
        NamedKey::Control => "Control",
        NamedKey::Alt => return Some(alt_and_super_myth_keys_for_os(is_macos).0),
        NamedKey::Super | NamedKey::Meta => {
            return Some(alt_and_super_myth_keys_for_os(is_macos).1);
        }
        NamedKey::Space => "Space",
        NamedKey::ArrowUp => "Up Arrow",
        NamedKey::ArrowDown => "Down Arrow",
        NamedKey::ArrowLeft => "Left Arrow",
        NamedKey::ArrowRight => "Right Arrow",
        NamedKey::Insert | NamedKey::Help => "Help",
        NamedKey::Home => "Home",
        NamedKey::PageUp => "Page Up",
        NamedKey::Delete => "Forward Delete",
        NamedKey::End => "End",
        NamedKey::PageDown => "Page Down",
        NamedKey::NumLock => "Keypad Clear",
        _ => return None,
    };
    MythKey::from_name(name)
}

fn char_myth_key(s: &str) -> Option<MythKey> {
    let mut chars = s.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    if ch.is_ascii_alphabetic() {
        let upper = [ch.to_ascii_uppercase() as u8];
        return std::str::from_utf8(&upper)
            .ok()
            .and_then(MythKey::from_name);
    }
    let name = match ch {
        '`' | '~' => "Backquote",
        '1' => "1",
        '2' => "2",
        '3' => "3",
        '4' => "4",
        '5' => "5",
        '6' => "6",
        '7' => "7",
        '8' => "8",
        '9' => "9",
        '0' => "0",
        '-' | '_' => "Minus",
        '=' | '+' => "Plus",
        '[' | '{' => "Left Brace",
        ']' | '}' => "Right Brace",
        '\\' | '|' => "Backslash",
        ';' | ':' => "Semicolon",
        '\'' | '"' => "Quote",
        ',' | '<' => "Less Than",
        '.' | '>' => "Greater Than",
        '/' | '?' => "Question Mark",
        ' ' => "Space",
        _ => return None,
    };
    MythKey::from_name(name)
}

fn logical_numpad_key(logical: &Key) -> Option<MythKey> {
    let name = match logical {
        Key::Character(s) => match s.as_str() {
            "0" => "Keypad 0",
            "1" => "Keypad 1",
            "2" => "Keypad 2",
            "3" => "Keypad 3",
            "4" => "Keypad 4",
            "5" => "Keypad 5",
            "6" => "Keypad 6",
            "7" => "Keypad 7",
            "8" => "Keypad 8",
            "9" => "Keypad 9",
            "-" => "Keypad Minus",
            "+" => "Keypad Plus",
            "*" => "Keypad Asterisk",
            "/" => "Keypad Slash",
            "." => "Keypad Period",
            "=" => "Keypad Equal",
            _ => return None,
        },
        Key::Named(NamedKey::Enter) => "Keypad Enter",
        Key::Named(NamedKey::NumLock | NamedKey::Clear) => "Keypad Clear",
        _ => return None,
    };
    MythKey::from_name(name)
}

pub(crate) fn myth_key_with_layout(
    logical: &Key,
    location: KeyLocation,
    physical: Option<KeyCode>,
    system_keyboard_layout: bool,
) -> Option<MythKey> {
    if !system_keyboard_layout {
        return physical.and_then(myth_key);
    }
    if location == KeyLocation::Numpad {
        return physical
            .and_then(myth_key)
            .or_else(|| logical_numpad_key(logical));
    }
    match logical {
        Key::Named(named) => named_myth_key(*named).or_else(|| physical.and_then(myth_key)),
        Key::Character(s) => number_row_key(s.as_str(), physical)
            .or_else(|| char_myth_key(s.as_str()))
            .or_else(|| physical.and_then(myth_key)),
        _ => physical.and_then(myth_key),
    }
}

/// The number row stays the number row: on layouts such as AZERTY its keys type symbols
/// (`&é"'(-è_çà`) unless shifted, and `"`, `'`, `-` and `_` would otherwise read as Quote or Minus,
/// taking keys 3, 4, 6 and 8 away from the preset groups.
fn number_row_key(s: &str, physical: Option<KeyCode>) -> Option<MythKey> {
    let digit = match physical? {
        KeyCode::Digit1 => "1",
        KeyCode::Digit2 => "2",
        KeyCode::Digit3 => "3",
        KeyCode::Digit4 => "4",
        KeyCode::Digit5 => "5",
        KeyCode::Digit6 => "6",
        KeyCode::Digit7 => "7",
        KeyCode::Digit8 => "8",
        KeyCode::Digit9 => "9",
        KeyCode::Digit0 => "0",
        _ => return None,
    };
    if s.chars().any(|c| c.is_alphabetic()) {
        return None;
    }
    MythKey::from_name(digit)
}

/// Where to put a cursor that left the window: its last position, moved onto the nearest edge
/// (`[controls.options] confine_cursor`).
pub(crate) fn confined_cursor_target(pos: (f32, f32), size: (u32, u32)) -> Option<(f64, f64)> {
    let (w, h) = (size.0 as f32, size.1 as f32);
    if w < 1.0 || h < 1.0 {
        return None;
    }
    let (x, y) = (pos.0.clamp(0.0, w - 1.0), pos.1.clamp(0.0, h - 1.0));
    let edges = [x, w - 1.0 - x, y, h - 1.0 - y];
    let nearest = (0..4).min_by(|&a, &b| edges[a].total_cmp(&edges[b]))?;
    let (x, y) = match nearest {
        0 => (0.0, y),
        1 => (w - 1.0, y),
        2 => (x, 0.0),
        _ => (x, h - 1.0),
    };
    Some((f64::from(x), f64::from(y)))
}

pub(crate) fn myth_key_for_event(
    event: &KeyEvent,
    system_keyboard_layout: bool,
) -> Option<MythKey> {
    let physical = match event.physical_key {
        PhysicalKey::Code(code) => Some(code),
        PhysicalKey::Unidentified(_) => None,
    };
    if !system_keyboard_layout {
        return physical.and_then(myth_key);
    }
    #[cfg(not(target_arch = "wasm32"))]
    let logical = {
        use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
        event.key_without_modifiers()
    };
    #[cfg(target_arch = "wasm32")]
    let logical = event.logical_key.clone();
    myth_key_with_layout(&logical, event.location, physical, true)
}
