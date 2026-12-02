use std::collections::BTreeMap;
use std::fmt;

use mandrake_tag::tfl::Game;

use crate::toml_patch::{Value, remove_keys, with_values};

pub const KEY_NAMES: [&str; 100] = [
    "Escape",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
    "F13",
    "F14",
    "F15",
    "Backquote",
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
    "0",
    "Minus",
    "Plus",
    "Delete",
    "Tab",
    "Q",
    "W",
    "E",
    "R",
    "T",
    "Y",
    "U",
    "I",
    "O",
    "P",
    "Left Brace",
    "Right Brace",
    "Backslash",
    "Caps Lock",
    "A",
    "S",
    "D",
    "F",
    "G",
    "H",
    "J",
    "K",
    "L",
    "Semicolon",
    "Quote",
    "Return",
    "Shift",
    "Z",
    "X",
    "C",
    "V",
    "B",
    "N",
    "M",
    "Less Than",
    "Greater Than",
    "Question Mark",
    "Control",
    "Option",
    "Alt/Command",
    "Space",
    "Up Arrow",
    "Down Arrow",
    "Left Arrow",
    "Right Arrow",
    "Help",
    "Home",
    "Page Up",
    "Forward Delete",
    "End",
    "Page Down",
    "Keypad Clear",
    "Keypad Equal",
    "Keypad Slash",
    "Keypad Asterisk",
    "Keypad 0",
    "Keypad 1",
    "Keypad 2",
    "Keypad 3",
    "Keypad 4",
    "Keypad 5",
    "Keypad 6",
    "Keypad 7",
    "Keypad 8",
    "Keypad 9",
    "Keypad Minus",
    "Keypad Plus",
    "Keypad Enter",
    "Keypad Period",
];

const KEY_ALIASES: [(&str, u8); 22] = [
    ("Esc", 0x00),
    ("Grave", 0x10),
    ("Tilde", 0x10),
    ("Equal", 0x1c),
    ("Equals", 0x1c),
    ("Backspace", 0x1d),
    ("Enter", 0x38),
    ("Ctrl", 0x44),
    ("Alt", 0x46),
    ("Command", 0x46),
    ("Cmd", 0x46),
    ("Up", 0x48),
    ("Down", 0x49),
    ("Left", 0x4a),
    ("Right", 0x4b),
    ("Insert", 0x4c),
    ("PageUp", 0x4e),
    ("PageDown", 0x51),
    ("Comma", 0x41),
    ("Period", 0x42),
    ("Slash", 0x43),
    ("Apostrophe", 0x37),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MythKey(pub u8);

impl MythKey {
    pub const ESCAPE: Self = Self(0x00);
    pub const SHIFT: Self = Self(0x39);
    pub const CONTROL: Self = Self(0x44);
    pub const OPTION: Self = Self(0x45);
    pub const ALT_COMMAND: Self = Self(0x46);

    pub fn name(self) -> &'static str {
        KEY_NAMES.get(self.0 as usize).copied().unwrap_or("?")
    }

    pub fn from_name(name: &str) -> Option<Self> {
        let norm = |s: &str| {
            s.chars()
                .filter(|c| !c.is_whitespace() && *c != '_')
                .flat_map(char::to_lowercase)
                .collect::<String>()
        };
        let wanted = norm(name);
        if wanted.is_empty() {
            return None;
        }
        KEY_NAMES
            .iter()
            .position(|n| norm(n) == wanted)
            .map(|i| Self(i as u8))
            .or_else(|| {
                KEY_ALIASES
                    .iter()
                    .find(|(n, _)| norm(n) == wanted)
                    .map(|&(_, code)| Self(code))
            })
    }

    pub const fn is_modifier(self) -> bool {
        matches!(
            self,
            Self::SHIFT | Self::CONTROL | Self::OPTION | Self::ALT_COMMAND
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyModifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyBinding {
    pub key: MythKey,
    pub modifiers: KeyModifiers,
}

impl KeyBinding {
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let (mods, key) = if text == "+" {
            ("", "Plus")
        } else if let Some(prefix) = text.strip_suffix("++") {
            (prefix, "Plus")
        } else {
            match text.rfind('+') {
                Some(i) if i > 0 => (&text[..i], &text[i + 1..]),
                _ => ("", text),
            }
        };
        let key = MythKey::from_name(key).ok_or_else(|| format!("unknown key name {key:?}"))?;
        let mut modifiers = KeyModifiers::default();
        for m in mods.split('+').map(str::trim).filter(|m| !m.is_empty()) {
            match m.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => modifiers.ctrl = true,
                "shift" => modifiers.shift = true,
                "alt" | "option" | "cmd" | "command" | "alt/command" => modifiers.alt = true,
                _ => return Err(format!("unknown modifier {m:?} in {text:?}")),
            }
        }
        Ok(Self { key, modifiers })
    }
}

impl fmt::Display for KeyBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.modifiers.ctrl {
            f.write_str("Ctrl+")?;
        }
        if self.modifiers.shift {
            f.write_str("Shift+")?;
        }
        if self.modifiers.alt {
            f.write_str("Alt+")?;
        }
        f.write_str(self.key.name())
    }
}

pub fn format_binding_list(bindings: &[KeyBinding]) -> String {
    if bindings.is_empty() {
        return "(Unbound)".to_owned();
    }
    bindings
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControlsProfile {
    Myth2,
    Tfl,
}

impl ControlsProfile {
    pub const ALL: [Self; 2] = [Self::Myth2, Self::Tfl];

    pub const fn for_game(game: Game) -> Self {
        match game {
            Game::Tfl => Self::Tfl,
            Game::Myth2 | Game::Myth3 => Self::Myth2,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Myth2 => "Myth II / Myth III",
            Self::Tfl => "The Fallen Lords",
        }
    }

    pub const fn table_name(self) -> &'static str {
        match self {
            Self::Myth2 => "[controls]",
            Self::Tfl => "[tfl.controls]",
        }
    }

    pub const fn root_table(self) -> &'static [&'static str] {
        match self {
            Self::Myth2 => &["controls"],
            Self::Tfl => &["tfl", "controls"],
        }
    }

    pub const fn bindings_table(self) -> &'static [&'static str] {
        match self {
            Self::Myth2 => &["controls", "bindings"],
            Self::Tfl => &["tfl", "controls", "bindings"],
        }
    }

    pub const fn options_table(self) -> &'static [&'static str] {
        match self {
            Self::Myth2 => &["controls", "options"],
            Self::Tfl => &["tfl", "controls", "options"],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LayoutPreset {
    #[default]
    RightHanded,
    LeftHanded,
}

impl LayoutPreset {
    pub const fn config_name(self) -> &'static str {
        match self {
            Self::RightHanded => "right_handed",
            Self::LeftHanded => "left_handed",
        }
    }

    pub fn parse(raw: &str, profile: ControlsProfile) -> Option<Self> {
        let lower = raw.trim().to_ascii_lowercase();
        match (profile, lower.as_str()) {
            (_, "right_handed") | (ControlsProfile::Tfl, "tfl_right_handed") => {
                Some(Self::RightHanded)
            }
            (_, "left_handed") | (ControlsProfile::Tfl, "tfl_left_handed") => {
                Some(Self::LeftHanded)
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActionGroup {
    Camera,
    SelectionAndOrders,
    FormationsPresets,
    GameAndClient,
}

impl ActionGroup {
    pub const ALL: [Self; 4] = [
        Self::Camera,
        Self::SelectionAndOrders,
        Self::FormationsPresets,
        Self::GameAndClient,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Camera => "Camera",
            Self::SelectionAndOrders => "Selection & Orders",
            Self::FormationsPresets => "Formations / Presets (1–0)",
            Self::GameAndClient => "Game & Client Keys",
        }
    }
}

macro_rules! control_actions {
    ($($variant:ident => {
        config: $cfg:literal,
        label: $label:literal,
        group: $group:ident,
        myth2: [$($m2:literal),*],
        tfl: [$($tfl:literal),*],
    },)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum ControlAction {
            $($variant,)*
        }

        impl ControlAction {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)*];

            pub const fn config_name(self) -> &'static str {
                match self {
                    $(Self::$variant => $cfg,)*
                }
            }

            pub const fn label(self) -> &'static str {
                match self {
                    $(Self::$variant => $label,)*
                }
            }

            pub const fn group(self) -> ActionGroup {
                match self {
                    $(Self::$variant => ActionGroup::$group,)*
                }
            }

            pub fn from_config_name(name: &str) -> Option<Self> {
                match name {
                    $($cfg => Some(Self::$variant),)*
                    _ => None,
                }
            }

            pub fn default_binding_names(self, profile: ControlsProfile) -> &'static [&'static str] {
                match profile {
                    ControlsProfile::Myth2 => match self {
                        $(Self::$variant => &[$($m2),*],)*
                    },
                    ControlsProfile::Tfl => match self {
                        $(Self::$variant => &[$($tfl),*],)*
                    },
                }
            }
        }
    };
}

control_actions! {
    MoveForward => {
        config: "move_forward",
        label: "Move Forward",
        group: Camera,
        myth2: ["W"],
        tfl: ["W"],
    },
    MoveBackward => {
        config: "move_backward",
        label: "Move Backward",
        group: Camera,
        myth2: ["S"],
        tfl: ["S"],
    },
    MoveLeft => {
        config: "move_left",
        label: "Move Left",
        group: Camera,
        myth2: ["Z"],
        tfl: ["Z"],
    },
    MoveRight => {
        config: "move_right",
        label: "Move Right",
        group: Camera,
        myth2: ["X"],
        tfl: ["X"],
    },
    TurnLeft => {
        config: "turn_left",
        label: "Turn Left",
        group: Camera,
        myth2: ["A"],
        tfl: ["A"],
    },
    TurnRight => {
        config: "turn_right",
        label: "Turn Right",
        group: Camera,
        myth2: ["D"],
        tfl: ["D"],
    },
    OrbitLeft => {
        config: "orbit_left",
        label: "Orbit Left",
        group: Camera,
        myth2: ["Q"],
        tfl: ["Q"],
    },
    OrbitRight => {
        config: "orbit_right",
        label: "Orbit Right",
        group: Camera,
        myth2: ["E"],
        tfl: ["E"],
    },
    ZoomIn => {
        config: "zoom_in",
        label: "Zoom In",
        group: Camera,
        myth2: ["C"],
        tfl: ["C"],
    },
    ZoomOut => {
        config: "zoom_out",
        label: "Zoom Out",
        group: Camera,
        myth2: ["V"],
        tfl: ["V"],
    },
    OrbitZoomModifier => {
        config: "orbit_zoom_modifier",
        label: "Orbit / Zoom Modifier",
        group: Camera,
        myth2: ["Keypad 0"],
        tfl: ["Keypad 0"],
    },

    ClearSelection => {
        config: "clear_selection",
        label: "Clear Selection",
        group: SelectionAndOrders,
        myth2: ["Backquote"],
        tfl: ["Backquote"],
    },
    RotatePreset => {
        config: "rotate_preset",
        label: "Rotate Preset",
        group: SelectionAndOrders,
        myth2: ["F"],
        tfl: ["F"],
    },
    StopUnits => {
        config: "stop_units",
        label: "Stop Units",
        group: SelectionAndOrders,
        myth2: ["Space"],
        tfl: ["Space"],
    },
    SelectAll => {
        config: "select_all",
        label: "Select All",
        group: SelectionAndOrders,
        myth2: ["Return"],
        tfl: ["Return"],
    },
    ClearPreset => {
        config: "clear_preset",
        label: "Clear Preset",
        group: SelectionAndOrders,
        myth2: ["Delete"],
        tfl: ["Delete"],
    },
    RecallSetPreset => {
        config: "recall_set_preset",
        label: "Recall / Set Preset (Modifier)",
        group: SelectionAndOrders,
        myth2: ["Alt/Command"],
        tfl: ["Alt/Command"],
    },
    CenterSelection => {
        config: "center_selection",
        label: "Center Selection",
        group: SelectionAndOrders,
        myth2: ["H"],
        tfl: ["H"],
    },
    ScatterUnits => {
        config: "scatter_units",
        label: "Scatter Units",
        group: SelectionAndOrders,
        myth2: ["B"],
        tfl: ["B"],
    },
    RetreatUnits => {
        config: "retreat_units",
        label: "Retreat Units",
        group: SelectionAndOrders,
        myth2: ["R"],
        tfl: ["R"],
    },
    AttackGround => {
        config: "attack_ground",
        label: "Attack Ground (Modifier)",
        group: SelectionAndOrders,
        myth2: ["Control"],
        tfl: ["Control"],
    },
    SpecialAbility => {
        config: "special_ability",
        label: "Special Ability",
        group: SelectionAndOrders,
        myth2: ["T"],
        tfl: ["T"],
    },
    RenameUnits => {
        config: "rename_units",
        label: "Rename Units",
        group: SelectionAndOrders,
        myth2: ["N"],
        tfl: ["N"],
    },
    DetachUnits => {
        config: "detach_units",
        label: "Detach Units",
        group: SelectionAndOrders,
        myth2: ["Backslash"],
        tfl: ["Backslash"],
    },
    GuardUnits => {
        config: "guard_units",
        label: "Guard Units",
        group: SelectionAndOrders,
        myth2: ["G"],
        tfl: ["G"],
    },
    Taunt => {
        config: "taunt",
        label: "Taunt",
        group: SelectionAndOrders,
        myth2: ["U"],
        tfl: [],
    },
    RotateUnitsRight => {
        config: "rotate_units_right",
        label: "Rotate Units Right",
        group: SelectionAndOrders,
        myth2: ["Right Arrow"],
        tfl: [],
    },
    RotateUnitsLeft => {
        config: "rotate_units_left",
        label: "Rotate Units Left",
        group: SelectionAndOrders,
        myth2: ["Left Arrow"],
        tfl: [],
    },
    Inventory => {
        config: "inventory",
        label: "Inventory",
        group: SelectionAndOrders,
        myth2: ["I"],
        tfl: [],
    },
    FormBreakAlliance => {
        config: "form_break_alliance",
        label: "Form / Break Alliance",
        group: SelectionAndOrders,
        myth2: ["Plus"],
        tfl: [],
    },

    PresetSelection1 => {
        config: "preset_selection_1",
        label: "Preset Selection 1",
        group: FormationsPresets,
        myth2: ["1"],
        tfl: ["1"],
    },
    PresetSelection2 => {
        config: "preset_selection_2",
        label: "Preset Selection 2",
        group: FormationsPresets,
        myth2: ["2"],
        tfl: ["2"],
    },
    PresetSelection3 => {
        config: "preset_selection_3",
        label: "Preset Selection 3",
        group: FormationsPresets,
        myth2: ["3"],
        tfl: ["3"],
    },
    PresetSelection4 => {
        config: "preset_selection_4",
        label: "Preset Selection 4",
        group: FormationsPresets,
        myth2: ["4"],
        tfl: ["4"],
    },
    PresetSelection5 => {
        config: "preset_selection_5",
        label: "Preset Selection 5",
        group: FormationsPresets,
        myth2: ["5"],
        tfl: ["5"],
    },
    PresetSelection6 => {
        config: "preset_selection_6",
        label: "Preset Selection 6",
        group: FormationsPresets,
        myth2: ["6"],
        tfl: ["6"],
    },
    PresetSelection7 => {
        config: "preset_selection_7",
        label: "Preset Selection 7",
        group: FormationsPresets,
        myth2: ["7"],
        tfl: ["7"],
    },
    PresetSelection8 => {
        config: "preset_selection_8",
        label: "Preset Selection 8",
        group: FormationsPresets,
        myth2: ["8"],
        tfl: ["8"],
    },
    PresetSelection9 => {
        config: "preset_selection_9",
        label: "Preset Selection 9",
        group: FormationsPresets,
        myth2: ["9"],
        tfl: ["9"],
    },
    PresetSelection0 => {
        config: "preset_selection_0",
        label: "Preset Selection 0",
        group: FormationsPresets,
        myth2: ["0"],
        tfl: ["0"],
    },

    ChatMessage => {
        config: "chat_message",
        label: "Chat Message",
        group: GameAndClient,
        myth2: ["Y"],
        tfl: ["Y"],
    },
    DisplayChat => {
        config: "display_chat",
        label: "Display Chat",
        group: GameAndClient,
        myth2: ["Up Arrow"],
        tfl: ["Up Arrow"],
    },
    OverheadMap => {
        config: "overhead_map",
        label: "Overhead Map",
        group: GameAndClient,
        myth2: ["Tab"],
        tfl: ["Tab"],
    },
    PauseGame => {
        config: "pause_game",
        label: "Pause Game",
        group: GameAndClient,
        myth2: ["Escape"],
        tfl: ["Escape"],
    },
    Quit => {
        config: "quit",
        label: "Quit Client",
        group: GameAndClient,
        myth2: ["Ctrl+Q"],
        tfl: ["Ctrl+Q"],
    },
    GameSpeedDown => {
        config: "game_speed_down",
        label: "Game Speed Down",
        group: GameAndClient,
        myth2: ["F1"],
        tfl: ["F1"],
    },
    GameSpeedUp => {
        config: "game_speed_up",
        label: "Game Speed Up",
        group: GameAndClient,
        myth2: ["F2"],
        tfl: ["F2"],
    },
    Screenshot => {
        config: "screenshot",
        label: "Screenshot",
        group: GameAndClient,
        myth2: ["F13", "Alt+F12"],
        tfl: ["F13", "Alt+F12"],
    },
    ToggleFpsDisplay => {
        config: "toggle_fps_display",
        label: "Toggle FPS Display",
        group: GameAndClient,
        myth2: ["Forward Delete", "Shift+Delete"],
        tfl: ["Forward Delete"],
    },
    ToggleFullscreen => {
        config: "toggle_fullscreen",
        label: "Toggle Fullscreen",
        group: GameAndClient,
        myth2: ["Alt+F11"],
        tfl: ["Alt+F11"],
    },
    Quicksave => {
        config: "quicksave",
        label: "Quicksave",
        group: GameAndClient,
        myth2: ["F5", "F12"],
        tfl: ["F5", "F12"],
    },
    ToggleControlBar => {
        config: "toggle_control_bar",
        label: "Toggle Control Bar",
        group: GameAndClient,
        myth2: ["Shift+F6"],
        tfl: ["Shift+F6"],
    },
    ShowScores => {
        config: "show_scores",
        label: "Show Scores (Held)",
        group: GameAndClient,
        myth2: ["F7"],
        tfl: ["F7"],
    },
    ToggleScores => {
        config: "toggle_scores",
        label: "Toggle Scores",
        group: GameAndClient,
        myth2: ["Shift+F7"],
        tfl: ["Shift+F7"],
    },
    ShowKeyBindings => {
        config: "show_key_bindings",
        label: "Show Key Bindings (Held)",
        group: GameAndClient,
        myth2: ["F8"],
        tfl: ["F8"],
    },
}

pub const LEFT_HANDED_CAMERA_BINDINGS: [(ControlAction, &str); 10] = [
    (ControlAction::MoveForward, "Keypad 8"),
    (ControlAction::MoveBackward, "Keypad 5"),
    (ControlAction::MoveLeft, "Keypad 1"),
    (ControlAction::MoveRight, "Keypad 3"),
    (ControlAction::TurnLeft, "Keypad 4"),
    (ControlAction::TurnRight, "Keypad 6"),
    (ControlAction::OrbitLeft, "Keypad 7"),
    (ControlAction::OrbitRight, "Keypad 9"),
    (ControlAction::ZoomIn, "Keypad Plus"),
    (ControlAction::ZoomOut, "Keypad Minus"),
];

pub const RIGHT_HANDED_CAMERA_BINDINGS: [(ControlAction, &str); 10] = [
    (ControlAction::MoveForward, "W"),
    (ControlAction::MoveBackward, "S"),
    (ControlAction::MoveLeft, "Z"),
    (ControlAction::MoveRight, "X"),
    (ControlAction::TurnLeft, "A"),
    (ControlAction::TurnRight, "D"),
    (ControlAction::OrbitLeft, "Q"),
    (ControlAction::OrbitRight, "E"),
    (ControlAction::ZoomIn, "C"),
    (ControlAction::ZoomOut, "V"),
];

impl ControlAction {
    pub fn preset_default_bindings(
        self,
        profile: ControlsProfile,
        preset: LayoutPreset,
    ) -> Vec<KeyBinding> {
        if preset == LayoutPreset::LeftHanded
            && let Some(&(_, key)) = LEFT_HANDED_CAMERA_BINDINGS
                .iter()
                .find(|&&(action, _)| action == self)
        {
            return vec![KeyBinding::parse(key).expect("shipped left-handed key is valid")];
        }
        self.default_binding_names(profile)
            .iter()
            .map(|s| KeyBinding::parse(s).expect("shipped default key is valid"))
            .collect()
    }
}

macro_rules! option_enum {
    ($name:ident { $($variant:ident => ($cfg:literal, $label:literal),)* }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name {
            $($variant,)*
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)*];

            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $cfg,)*
                }
            }

            pub const fn label(self) -> &'static str {
                match self {
                    $(Self::$variant => $label,)*
                }
            }

            pub fn parse(raw: &str) -> Option<Self> {
                match raw.trim().to_ascii_lowercase().as_str() {
                    $($cfg => Some(Self::$variant),)*
                    _ => None,
                }
            }
        }
    };
}

option_enum! {
    RightClickOption {
        Ignored => ("ignored", "Ignored"),
        GestureMove => ("gesture_move", "Gesture Move"),
        AttackGround => ("attack_ground", "Attack Ground"),
        DeselectUnits => ("deselect_units", "Deselect Units"),
    }
}

option_enum! {
    MouseWheelOption {
        Ignored => ("ignored", "Ignored"),
        Move => ("move", "Move"),
        Zoom => ("zoom", "Zoom"),
        CyclePresets => ("cycle_presets", "Cycle Presets"),
        CycleInventory => ("cycle_inventory", "Cycle Inventory"),
    }
}

option_enum! {
    CapsLockOption {
        Ignored => ("ignored", "Ignored"),
        SelectionBoxes => ("selection_boxes", "Selection Boxes"),
        HealthBars => ("health_bars", "Health Bars"),
        PlayerStats => ("player_stats", "Player Stats"),
        ChatBacklog => ("chat_backlog", "Chat Backlog"),
    }
}

option_enum! {
    HorizMouseMovementOption {
        Ignored => ("ignored", "Ignored"),
        Move => ("move", "Move (Pan)"),
        Rotate => ("rotate", "Rotate"),
        Orbit => ("orbit", "Orbit"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlOptions {
    pub right_click: RightClickOption,
    pub mouse_wheel: MouseWheelOption,
    pub caps_lock: CapsLockOption,
    pub horiz_mouse_movement: HorizMouseMovementOption,
    pub enable_mouse_movement: bool,
    pub top_corners_rotate_camera: bool,
    pub bottom_corners_orbit_camera: bool,
    pub reverse_axis: bool,
    pub left_click_doesnt_gesture: bool,
    pub tfl_mouse_actions: bool,
    pub use_control_bar_inventory: bool,
    pub alternate_preset_recall: bool,
    pub right_click_through_ui: bool,
    pub tilde_ignores_inventory: bool,
    pub system_keyboard_layout: bool,
    pub alternate_unit_selection: bool,
}

impl ControlOptions {
    pub fn defaults(profile: ControlsProfile) -> Self {
        Self {
            right_click: match profile {
                ControlsProfile::Myth2 => RightClickOption::GestureMove,
                ControlsProfile::Tfl => RightClickOption::AttackGround,
            },
            mouse_wheel: MouseWheelOption::Zoom,
            caps_lock: CapsLockOption::SelectionBoxes,
            horiz_mouse_movement: HorizMouseMovementOption::Move,
            enable_mouse_movement: true,
            top_corners_rotate_camera: false,
            bottom_corners_orbit_camera: false,
            reverse_axis: false,
            left_click_doesnt_gesture: false,
            tfl_mouse_actions: false,
            use_control_bar_inventory: false,
            alternate_preset_recall: false,
            right_click_through_ui: false,
            tilde_ignores_inventory: false,
            system_keyboard_layout: true,
            alternate_unit_selection: false,
        }
    }

    fn bool_mut(&mut self, name: &str) -> Option<&mut bool> {
        Some(match name {
            "enable_mouse_movement" => &mut self.enable_mouse_movement,
            "top_corners_rotate_camera" => &mut self.top_corners_rotate_camera,
            "bottom_corners_orbit_camera" => &mut self.bottom_corners_orbit_camera,
            "reverse_axis" => &mut self.reverse_axis,
            "left_click_doesnt_gesture" => &mut self.left_click_doesnt_gesture,
            "tfl_mouse_actions" => &mut self.tfl_mouse_actions,
            "use_control_bar_inventory" => &mut self.use_control_bar_inventory,
            "alternate_preset_recall" => &mut self.alternate_preset_recall,
            "right_click_through_ui" => &mut self.right_click_through_ui,
            "tilde_ignores_inventory" => &mut self.tilde_ignores_inventory,
            "system_keyboard_layout" => &mut self.system_keyboard_layout,
            "alternate_unit_selection" => &mut self.alternate_unit_selection,
            _ => return None,
        })
    }

    fn toml_entries(&self) -> [(&'static str, Value); 16] {
        [
            ("right_click", Value::from(self.right_click.as_str())),
            ("mouse_wheel", Value::from(self.mouse_wheel.as_str())),
            ("caps_lock", Value::from(self.caps_lock.as_str())),
            (
                "horiz_mouse_movement",
                Value::from(self.horiz_mouse_movement.as_str()),
            ),
            (
                "enable_mouse_movement",
                Value::from(self.enable_mouse_movement),
            ),
            (
                "top_corners_rotate_camera",
                Value::from(self.top_corners_rotate_camera),
            ),
            (
                "bottom_corners_orbit_camera",
                Value::from(self.bottom_corners_orbit_camera),
            ),
            ("reverse_axis", Value::from(self.reverse_axis)),
            (
                "left_click_doesnt_gesture",
                Value::from(self.left_click_doesnt_gesture),
            ),
            ("tfl_mouse_actions", Value::from(self.tfl_mouse_actions)),
            (
                "use_control_bar_inventory",
                Value::from(self.use_control_bar_inventory),
            ),
            (
                "alternate_preset_recall",
                Value::from(self.alternate_preset_recall),
            ),
            (
                "right_click_through_ui",
                Value::from(self.right_click_through_ui),
            ),
            (
                "tilde_ignores_inventory",
                Value::from(self.tilde_ignores_inventory),
            ),
            (
                "system_keyboard_layout",
                Value::from(self.system_keyboard_layout),
            ),
            (
                "alternate_unit_selection",
                Value::from(self.alternate_unit_selection),
            ),
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlsConfig {
    pub profile: ControlsProfile,
    pub preset: LayoutPreset,
    pub bindings: BTreeMap<ControlAction, Vec<KeyBinding>>,
    pub options: ControlOptions,
}

impl ControlsConfig {
    pub fn defaults(profile: ControlsProfile) -> Self {
        Self::for_preset(profile, LayoutPreset::RightHanded)
    }

    pub fn for_preset(profile: ControlsProfile, preset: LayoutPreset) -> Self {
        let mut bindings = BTreeMap::new();
        for &action in ControlAction::ALL {
            bindings.insert(action, action.preset_default_bindings(profile, preset));
        }
        Self {
            profile,
            preset,
            bindings,
            options: ControlOptions::defaults(profile),
        }
    }

    pub fn bindings(&self, action: ControlAction) -> &[KeyBinding] {
        self.bindings.get(&action).map_or(&[], Vec::as_slice)
    }

    pub fn set_bindings(&mut self, action: ControlAction, keys: Vec<KeyBinding>) {
        self.bindings.insert(action, keys);
    }

    pub fn unbind(&mut self, action: ControlAction) {
        self.bindings.insert(action, Vec::new());
    }

    pub fn reset_action(&mut self, action: ControlAction) {
        let default = action.preset_default_bindings(self.profile, self.preset);
        self.bindings.insert(action, default);
    }

    pub fn is_action_default(&self, action: ControlAction) -> bool {
        self.bindings(action)
            == action
                .preset_default_bindings(self.profile, self.preset)
                .as_slice()
    }

    pub fn apply_layout_preset(&mut self, preset: LayoutPreset) {
        self.preset = preset;
        let camera = match preset {
            LayoutPreset::RightHanded => &RIGHT_HANDED_CAMERA_BINDINGS,
            LayoutPreset::LeftHanded => &LEFT_HANDED_CAMERA_BINDINGS,
        };
        for &(action, key) in camera {
            let parsed = KeyBinding::parse(key).expect("shipped preset camera key is valid");
            self.bindings.insert(action, vec![parsed]);
        }
    }

    pub fn reset_to_defaults(&mut self) {
        *self = Self::defaults(self.profile);
    }

    pub fn duplicate_bindings(&self) -> BTreeMap<KeyBinding, Vec<ControlAction>> {
        let mut by_binding: BTreeMap<KeyBinding, Vec<ControlAction>> = BTreeMap::new();
        for &action in ControlAction::ALL {
            for &binding in self.bindings(action) {
                by_binding.entry(binding).or_default().push(action);
            }
        }
        by_binding.retain(|_, actions| actions.len() > 1);
        by_binding
    }

    pub fn conflicts_for(&self, action: ControlAction) -> Vec<(KeyBinding, Vec<ControlAction>)> {
        let duplicates = self.duplicate_bindings();
        let mut out = Vec::new();
        for &binding in self.bindings(action) {
            if let Some(actions) = duplicates.get(&binding) {
                let others: Vec<ControlAction> =
                    actions.iter().copied().filter(|&a| a != action).collect();
                if !others.is_empty() {
                    out.push((binding, others));
                }
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlsSet {
    pub myth2: ControlsConfig,
    pub tfl: ControlsConfig,
}

impl Default for ControlsSet {
    fn default() -> Self {
        Self {
            myth2: ControlsConfig::defaults(ControlsProfile::Myth2),
            tfl: ControlsConfig::defaults(ControlsProfile::Tfl),
        }
    }
}

impl ControlsSet {
    pub fn profile(&self, profile: ControlsProfile) -> &ControlsConfig {
        match profile {
            ControlsProfile::Myth2 => &self.myth2,
            ControlsProfile::Tfl => &self.tfl,
        }
    }

    pub fn profile_mut(&mut self, profile: ControlsProfile) -> &mut ControlsConfig {
        match profile {
            ControlsProfile::Myth2 => &mut self.myth2,
            ControlsProfile::Tfl => &mut self.tfl,
        }
    }
}

fn table_at<'a>(
    doc: &'a toml_edit::Document<String>,
    path: &[&str],
) -> Option<&'a toml_edit::Table> {
    let mut at = doc.as_table();
    for seg in path {
        at = at.get(seg)?.as_table()?;
    }
    Some(at)
}

fn parse_binding_item(item: &toml_edit::Item) -> Option<Vec<KeyBinding>> {
    let values: Vec<Option<&str>> = match item.as_array() {
        Some(array) => array.iter().map(|v| v.as_str()).collect(),
        None => vec![item.as_str()],
    };
    let mut parsed = Vec::new();
    for value in values {
        let binding = KeyBinding::parse(value?).ok()?;
        if !parsed.contains(&binding) {
            parsed.push(binding);
        }
    }
    Some(parsed)
}

pub fn read_controls_profile(
    text: &str,
    profile: ControlsProfile,
) -> Result<ControlsConfig, String> {
    let doc = toml_edit::Document::parse(text.to_owned()).map_err(|e| e.message().to_owned())?;
    let preset = table_at(&doc, profile.root_table())
        .and_then(|t| t.get("preset"))
        .and_then(|i| i.as_str())
        .and_then(|s| LayoutPreset::parse(s, profile))
        .unwrap_or(LayoutPreset::RightHanded);

    let mut config = ControlsConfig::for_preset(profile, preset);

    if let Some(table) = table_at(&doc, profile.bindings_table()) {
        for (name, item) in table.iter() {
            if let Some(action) = ControlAction::from_config_name(name)
                && let Some(parsed) = parse_binding_item(item)
            {
                config.bindings.insert(action, parsed);
            }
        }
    }

    if let Some(table) = table_at(&doc, profile.options_table()) {
        for (name, item) in table.iter() {
            if let Some(slot) = config.options.bool_mut(name) {
                if let Some(v) = item.as_bool() {
                    *slot = v;
                }
                continue;
            }
            if let Some(raw) = item.as_str() {
                match name {
                    "right_click" => {
                        if let Some(v) = RightClickOption::parse(raw) {
                            config.options.right_click = v;
                        }
                    }
                    "mouse_wheel" => {
                        if let Some(v) = MouseWheelOption::parse(raw) {
                            config.options.mouse_wheel = v;
                        }
                    }
                    "caps_lock" => {
                        if let Some(v) = CapsLockOption::parse(raw) {
                            config.options.caps_lock = v;
                        }
                    }
                    "horiz_mouse_movement" => {
                        if let Some(v) = HorizMouseMovementOption::parse(raw) {
                            config.options.horiz_mouse_movement = v;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    Ok(config)
}

pub fn read_controls_set(text: &str) -> Result<ControlsSet, String> {
    Ok(ControlsSet {
        myth2: read_controls_profile(text, ControlsProfile::Myth2)?,
        tfl: read_controls_profile(text, ControlsProfile::Tfl)?,
    })
}

fn binding_to_toml_value(bindings: &[KeyBinding]) -> Value {
    match bindings {
        [single] => Value::Str(single.to_string()),
        many => Value::Strs(many.iter().map(ToString::to_string).collect()),
    }
}

pub fn write_controls_profile(text: &str, cfg: &ControlsConfig) -> Result<String, String> {
    let profile = cfg.profile;
    let doc = toml_edit::Document::parse(text.to_owned()).map_err(|e| e.message().to_owned())?;

    let existing_preset = table_at(&doc, profile.root_table())
        .and_then(|t| t.get("preset"))
        .and_then(|i| i.as_str())
        .map(str::to_owned);

    let mut out = text.to_owned();
    match cfg.preset {
        LayoutPreset::LeftHanded => {
            if existing_preset
                .as_deref()
                .and_then(|s| LayoutPreset::parse(s, profile))
                != Some(LayoutPreset::LeftHanded)
            {
                out = with_values(
                    &out,
                    profile.root_table(),
                    &[(
                        "preset",
                        Value::from(LayoutPreset::LeftHanded.config_name()),
                    )],
                )?;
            }
        }
        LayoutPreset::RightHanded => {
            if existing_preset.is_some() {
                out = remove_keys(&out, profile.root_table(), &["preset"])?;
            }
        }
    }

    let doc = toml_edit::Document::parse(out.clone()).map_err(|e| e.message().to_owned())?;
    let existing_bindings_table = table_at(&doc, profile.bindings_table());
    let base = ControlsConfig::for_preset(profile, cfg.preset);

    let mut binding_updates: Vec<(&'static str, Value)> = Vec::new();
    let mut binding_removals: Vec<&'static str> = Vec::new();

    for &action in ControlAction::ALL {
        let name = action.config_name();
        let desired = cfg.bindings(action);
        let default = base.bindings(action);
        let existing = existing_bindings_table
            .and_then(|t| t.get(name))
            .and_then(parse_binding_item);

        if existing.as_deref() == Some(desired) {
            continue;
        }
        if desired == default {
            if existing_bindings_table.is_some_and(|t| t.contains_key(name)) {
                binding_removals.push(name);
            }
        } else {
            binding_updates.push((name, binding_to_toml_value(desired)));
        }
    }

    if !binding_removals.is_empty() {
        out = remove_keys(&out, profile.bindings_table(), &binding_removals)?;
    }
    if !binding_updates.is_empty() {
        out = with_values(&out, profile.bindings_table(), &binding_updates)?;
    }

    let doc = toml_edit::Document::parse(out.clone()).map_err(|e| e.message().to_owned())?;
    let existing_options_table = table_at(&doc, profile.options_table());
    let default_opts = ControlOptions::defaults(profile).toml_entries();
    let desired_opts = cfg.options.toml_entries();

    let mut option_updates: Vec<(&'static str, Value)> = Vec::new();
    let mut option_removals: Vec<&'static str> = Vec::new();

    for ((name, desired), (_, default)) in desired_opts.into_iter().zip(default_opts) {
        let existing_matches = existing_options_table
            .and_then(|t| t.get(name))
            .is_some_and(|item| match &desired {
                Value::Bool(b) => item.as_bool() == Some(*b),
                Value::Str(s) => item.as_str().is_some_and(|v| v.eq_ignore_ascii_case(s)),
                _ => false,
            });
        if existing_matches {
            continue;
        }
        if desired == default {
            if existing_options_table.is_some_and(|t| t.contains_key(name)) {
                option_removals.push(name);
            }
        } else {
            option_updates.push((name, desired));
        }
    }

    if !option_removals.is_empty() {
        out = remove_keys(&out, profile.options_table(), &option_removals)?;
    }
    if !option_updates.is_empty() {
        out = with_values(&out, profile.options_table(), &option_updates)?;
    }

    Ok(out)
}

pub fn write_controls_set(text: &str, controls: &ControlsSet) -> Result<String, String> {
    let out = write_controls_profile(text, &controls.myth2)?;
    write_controls_profile(&out, &controls.tfl)
}
