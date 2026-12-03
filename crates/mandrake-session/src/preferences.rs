//! Mandrake Preferences dialog state and option enums.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PreferencesTab {
    #[default]
    Display,
    Audio,
    Controls,
    Interface,
}

impl PreferencesTab {
    pub const ALL: [Self; 4] = [Self::Display, Self::Audio, Self::Controls, Self::Interface];

    pub const fn from_index(index: usize) -> Self {
        match index {
            0 => Self::Display,
            1 => Self::Audio,
            2 => Self::Controls,
            3 => Self::Interface,
            _ => Self::Display,
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::Display => 0,
            Self::Audio => 1,
            Self::Controls => 2,
            Self::Interface => 3,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Display => "Display",
            Self::Audio => "Audio",
            Self::Controls => "Controls",
            Self::Interface => "Interface",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreferencesPreset {
    ModernRetro,
    TwiceBornHd,
    Original,
    Custom,
}

impl PreferencesPreset {
    pub const fn next_selectable(self) -> Self {
        match self {
            Self::ModernRetro => Self::TwiceBornHd,
            Self::TwiceBornHd => Self::Original,
            Self::Original | Self::Custom => Self::ModernRetro,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::ModernRetro => "Modern-Retro",
            Self::TwiceBornHd => "Twice Born HD",
            Self::Original => "Original",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiScalePref {
    Native,
    Pct100,
    Pct125,
    Pct150,
    Pct175,
    #[default]
    Pct200,
    Pct250,
    Pct300,
    Fit768p,
}

impl UiScalePref {
    pub const fn next(self) -> Self {
        match self {
            Self::Native => Self::Pct100,
            Self::Pct100 => Self::Pct125,
            Self::Pct125 => Self::Pct150,
            Self::Pct150 => Self::Pct175,
            Self::Pct175 => Self::Pct200,
            Self::Pct200 => Self::Pct250,
            Self::Pct250 => Self::Pct300,
            Self::Pct300 => Self::Fit768p,
            Self::Fit768p => Self::Native,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Native => "Native",
            Self::Pct100 => "100%",
            Self::Pct125 => "125%",
            Self::Pct150 => "150%",
            Self::Pct175 => "175%",
            Self::Pct200 => "200%",
            Self::Pct250 => "250%",
            Self::Pct300 => "300%",
            Self::Fit768p => "768p",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiFilterPref {
    #[default]
    Lanczos2,
    Sharp,
    Linear,
    Nearest,
}

impl UiFilterPref {
    pub const fn next(self) -> Self {
        match self {
            Self::Lanczos2 => Self::Sharp,
            Self::Sharp => Self::Linear,
            Self::Linear => Self::Nearest,
            Self::Nearest => Self::Lanczos2,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Lanczos2 => "Lanczos2",
            Self::Sharp => "Sharp",
            Self::Linear => "Linear",
            Self::Nearest => "Nearest",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpriteFilterPref {
    #[default]
    Sharp,
    Linear,
    Lanczos2,
    Nearest,
}

impl SpriteFilterPref {
    pub const fn next(self) -> Self {
        match self {
            Self::Sharp => Self::Linear,
            Self::Linear => Self::Lanczos2,
            Self::Lanczos2 => Self::Nearest,
            Self::Nearest => Self::Sharp,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Sharp => "Sharp",
            Self::Linear => "Linear",
            Self::Lanczos2 => "Lanczos2",
            Self::Nearest => "Nearest",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SamplingPref {
    #[default]
    Software,
    Linear,
    Bicubic,
    Sharp,
}

impl SamplingPref {
    pub const fn next(self) -> Self {
        match self {
            Self::Software => Self::Linear,
            Self::Linear => Self::Bicubic,
            Self::Bicubic => Self::Sharp,
            Self::Sharp => Self::Software,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Software => "Software",
            Self::Linear => "Linear",
            Self::Bicubic => "Bicubic",
            Self::Sharp => "Sharp",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FogPref {
    #[default]
    On,
    Engine,
    Off,
}

impl FogPref {
    pub const fn next(self) -> Self {
        match self {
            Self::On => Self::Engine,
            Self::Engine => Self::Off,
            Self::Off => Self::On,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::On => "On",
            Self::Engine => "Engine",
            Self::Off => "Off",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EnhancedWaterPref {
    Off,
    #[default]
    DemoMaps,
    AllMaps,
}

impl EnhancedWaterPref {
    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::DemoMaps,
            Self::DemoMaps => Self::AllMaps,
            Self::AllMaps => Self::Off,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::DemoMaps => "Demo Maps",
            Self::AllMaps => "All Maps",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FpsCapPref {
    #[default]
    Auto,
    Fps60,
    Fps120,
    Fps144,
    Fps240,
    Off,
}

impl FpsCapPref {
    pub const fn next(self) -> Self {
        match self {
            Self::Auto => Self::Fps60,
            Self::Fps60 => Self::Fps120,
            Self::Fps120 => Self::Fps144,
            Self::Fps144 => Self::Fps240,
            Self::Fps240 => Self::Off,
            Self::Off => Self::Auto,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Fps60 => "60",
            Self::Fps120 => "120",
            Self::Fps144 => "144",
            Self::Fps240 => "240",
            Self::Off => "Off",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HdrPref {
    #[default]
    Auto,
    On,
    Off,
}

impl HdrPref {
    pub const fn next(self) -> Self {
        match self {
            Self::Auto => Self::On,
            Self::On => Self::Off,
            Self::Off => Self::Auto,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::On => "On",
            Self::Off => "Off",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TflSoundRulesPref {
    #[default]
    Myth2,
    Tfl,
}

impl TflSoundRulesPref {
    pub const fn next(self) -> Self {
        match self {
            Self::Myth2 => Self::Tfl,
            Self::Tfl => Self::Myth2,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Myth2 => "Myth II",
            Self::Tfl => "TFL 1.5",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum MenuArtPref {
    #[default]
    Art800x600,
    Stock,
    Plugin(String),
}

impl MenuArtPref {
    pub fn next(&self) -> Self {
        match self {
            Self::Art800x600 => Self::Stock,
            Self::Stock | Self::Plugin(_) => Self::Art800x600,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Art800x600 => "800x600",
            Self::Stock => "Stock",
            Self::Plugin(name) => name.as_str(),
        }
    }

    pub fn toml_value(&self) -> &str {
        match self {
            Self::Art800x600 => "800x600",
            Self::Stock => "stock",
            Self::Plugin(name) => name.as_str(),
        }
    }

    pub fn from_toml_str(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed.eq_ignore_ascii_case("800x600") {
            Some(Self::Art800x600)
        } else if trimmed.eq_ignore_ascii_case("stock") {
            Some(Self::Stock)
        } else {
            Some(Self::Plugin(raw.to_owned()))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CutsceneFilterPref {
    #[default]
    Fsr1,
    Sharp,
    Lanczos2,
    Linear,
    Nearest,
}

impl CutsceneFilterPref {
    pub const fn next(self) -> Self {
        match self {
            Self::Fsr1 => Self::Sharp,
            Self::Sharp => Self::Lanczos2,
            Self::Lanczos2 => Self::Linear,
            Self::Linear => Self::Nearest,
            Self::Nearest => Self::Fsr1,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fsr1 => "FSR1",
            Self::Sharp => "Sharp",
            Self::Lanczos2 => "Lanczos2",
            Self::Linear => "Linear",
            Self::Nearest => "Nearest",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TflStatusBarPref {
    Original,
    #[default]
    FitWidth,
}

impl TflStatusBarPref {
    pub const fn next(self) -> Self {
        match self {
            Self::Original => Self::FitWidth,
            Self::FitWidth => Self::Original,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::FitWidth => "Fit Width",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TflSelectionPref {
    #[default]
    Myth2,
    Tfl,
}

impl TflSelectionPref {
    pub const fn next(self) -> Self {
        match self {
            Self::Myth2 => Self::Tfl,
            Self::Tfl => Self::Myth2,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Myth2 => "Myth II",
            Self::Tfl => "TFL 1.5",
        }
    }
}

pub const CONTROL_BINDING_COUNT: usize = 32;

pub const CONTROL_BINDING_SPECS: [(&str, &str); CONTROL_BINDING_COUNT] = [
    ("move_forward", "Move Forward"),
    ("move_backward", "Move Backward"),
    ("move_left", "Move Left"),
    ("move_right", "Move Right"),
    ("turn_left", "Turn Left"),
    ("turn_right", "Turn Right"),
    ("orbit_left", "Orbit Left"),
    ("orbit_right", "Orbit Right"),
    ("zoom_in", "Zoom In"),
    ("zoom_out", "Zoom Out"),
    ("clear_selection", "Clear Selection"),
    ("rotate_preset", "Rotate Preset"),
    ("stop_units", "Stop Units"),
    ("select_all", "Select All"),
    ("clear_preset", "Clear Preset"),
    ("recall_set_preset", "Recall/Set Preset"),
    ("center_selection", "Center Selection"),
    ("scatter_units", "Scatter Units"),
    ("retreat_units", "Retreat Units"),
    ("attack_ground", "Attack Ground"),
    ("special_ability", "Special Ability"),
    ("rename_units", "Rename Units"),
    ("chat_message", "Chat Message"),
    ("detach_units", "Detach Units"),
    ("guard_units", "Guard Units"),
    ("overhead_map", "Overhead Map"),
    ("pause_game", "Pause Game"),
    ("display_chat", "Display Chat"),
    ("taunt", "Taunt"),
    ("rotate_units_right", "Rotate Units Right"),
    ("rotate_units_left", "Rotate Units Left"),
    ("inventory", "Inventory"),
];

pub const MYTH_KEY_NAMES: [&str; 100] = [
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

pub fn myth_key_name(code: u8) -> Option<&'static str> {
    MYTH_KEY_NAMES.get(code as usize).copied()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ControlsPresetPref {
    #[default]
    RightHanded,
    LeftHanded,
}

impl ControlsPresetPref {
    pub const ALL: [Self; 2] = [Self::RightHanded, Self::LeftHanded];
    pub const LABELS: [&'static str; 2] = ["Right Handed", "Left Handed"];

    pub const fn index(self) -> usize {
        match self {
            Self::RightHanded => 0,
            Self::LeftHanded => 1,
        }
    }

    pub const fn from_index(index: usize) -> Self {
        match index {
            1 => Self::LeftHanded,
            _ => Self::RightHanded,
        }
    }

    pub const fn label(self) -> &'static str {
        Self::LABELS[self.index()]
    }

    pub const fn config_name(self) -> &'static str {
        match self {
            Self::RightHanded => "right_handed",
            Self::LeftHanded => "left_handed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RightClickPref {
    Ignored,
    #[default]
    GestureMove,
    AttackGround,
    DeselectUnits,
}

impl RightClickPref {
    pub const LABELS: [&'static str; 4] =
        ["Ignored", "Gesture Move", "Attack Ground", "Deselect Units"];

    pub const fn index(self) -> usize {
        match self {
            Self::Ignored => 0,
            Self::GestureMove => 1,
            Self::AttackGround => 2,
            Self::DeselectUnits => 3,
        }
    }

    pub const fn from_index(index: usize) -> Self {
        match index {
            0 => Self::Ignored,
            1 => Self::GestureMove,
            2 => Self::AttackGround,
            _ => Self::DeselectUnits,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseWheelPref {
    Ignored,
    Move,
    #[default]
    Zoom,
    CyclePresets,
    CycleInventory,
}

impl MouseWheelPref {
    pub const LABELS: [&'static str; 5] = [
        "Ignored",
        "Move",
        "Zoom",
        "Cycle Presets",
        "Cycle Inventory",
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::Ignored => 0,
            Self::Move => 1,
            Self::Zoom => 2,
            Self::CyclePresets => 3,
            Self::CycleInventory => 4,
        }
    }

    pub const fn from_index(index: usize) -> Self {
        match index {
            0 => Self::Ignored,
            1 => Self::Move,
            2 => Self::Zoom,
            3 => Self::CyclePresets,
            _ => Self::CycleInventory,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CapsLockPref {
    Ignored,
    #[default]
    SelectionBoxes,
    HealthBars,
    PlayerStats,
    ChatBacklog,
}

impl CapsLockPref {
    pub const LABELS: [&'static str; 5] = [
        "Ignored",
        "Selection Boxes",
        "Health Bars",
        "Player Stats",
        "Chat Backlog",
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::Ignored => 0,
            Self::SelectionBoxes => 1,
            Self::HealthBars => 2,
            Self::PlayerStats => 3,
            Self::ChatBacklog => 4,
        }
    }

    pub const fn from_index(index: usize) -> Self {
        match index {
            0 => Self::Ignored,
            1 => Self::SelectionBoxes,
            2 => Self::HealthBars,
            3 => Self::PlayerStats,
            _ => Self::ChatBacklog,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HorizMouseMovementPref {
    Ignored,
    #[default]
    Move,
    Rotate,
    Orbit,
}

impl HorizMouseMovementPref {
    pub const LABELS: [&'static str; 4] = ["Ignored", "Move (Pan)", "Rotate", "Orbit"];

    pub const fn index(self) -> usize {
        match self {
            Self::Ignored => 0,
            Self::Move => 1,
            Self::Rotate => 2,
            Self::Orbit => 3,
        }
    }

    pub const fn from_index(index: usize) -> Self {
        match index {
            0 => Self::Ignored,
            1 => Self::Move,
            2 => Self::Rotate,
            _ => Self::Orbit,
        }
    }
}

const RIGHT_HANDED_DEFAULTS: [&str; CONTROL_BINDING_COUNT] = [
    "W",
    "S",
    "Z",
    "X",
    "A",
    "D",
    "Q",
    "E",
    "C",
    "V",
    "Backquote",
    "F",
    "Space",
    "Return",
    "Delete",
    "Alt/Command",
    "H",
    "B",
    "R",
    "Control",
    "T",
    "N",
    "Y",
    "Backslash",
    "G",
    "Tab",
    "Escape",
    "Up Arrow",
    "U",
    "Right Arrow",
    "Left Arrow",
    "I",
];

const LEFT_HANDED_CAMERA: [&str; 10] = [
    "Keypad 8",
    "Keypad 5",
    "Keypad 1",
    "Keypad 3",
    "Keypad 4",
    "Keypad 6",
    "Keypad 7",
    "Keypad 9",
    "Keypad Plus",
    "Keypad Minus",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlsPreferences {
    pub preset: ControlsPresetPref,
    pub bindings: [Option<String>; CONTROL_BINDING_COUNT],
    pub right_click: RightClickPref,
    pub mouse_wheel: MouseWheelPref,
    pub caps_lock: CapsLockPref,
    pub horiz_mouse_movement: HorizMouseMovementPref,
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

impl Default for ControlsPreferences {
    fn default() -> Self {
        Self {
            preset: ControlsPresetPref::RightHanded,
            bindings: Self::preset_bindings(ControlsPresetPref::RightHanded),
            right_click: RightClickPref::GestureMove,
            mouse_wheel: MouseWheelPref::Zoom,
            caps_lock: CapsLockPref::SelectionBoxes,
            horiz_mouse_movement: HorizMouseMovementPref::Move,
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
}

impl ControlsPreferences {
    pub fn preset_bindings(preset: ControlsPresetPref) -> [Option<String>; CONTROL_BINDING_COUNT] {
        let mut out = std::array::from_fn(|i| Some(RIGHT_HANDED_DEFAULTS[i].to_owned()));
        if preset == ControlsPresetPref::LeftHanded {
            for (i, key) in LEFT_HANDED_CAMERA.iter().enumerate() {
                out[i] = Some((*key).to_owned());
            }
        }
        out
    }

    pub fn apply_preset(&mut self, preset: ControlsPresetPref) {
        self.preset = preset;
        self.bindings = Self::preset_bindings(preset);
    }

    pub fn revert_to_preset(&mut self) {
        self.bindings = Self::preset_bindings(self.preset);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreferencesState {
    pub fullscreen: bool,
    pub ui_scale: UiScalePref,
    pub ui_filter: UiFilterPref,
    pub sprite_filter: SpriteFilterPref,
    pub sampling: SamplingPref,
    pub lighting: bool,
    pub fog: FogPref,
    pub enhanced_water: EnhancedWaterPref,
    pub detail_textures: bool,
    pub hd_sprites: bool,
    pub detail_shadows: bool,
    pub vsync: bool,
    pub fps_cap: FpsCapPref,
    pub hdr: HdrPref,
    pub ten_bit: bool,

    pub master_volume_pct: u16,
    pub tfl_sound_rules: TflSoundRulesPref,

    pub control_bar: bool,
    pub menu_art: MenuArtPref,
    pub cutscene_filter: CutsceneFilterPref,
    pub cutscene_hd: bool,
    pub tfl_status_bar: TflStatusBarPref,
    pub tfl_selection: TflSelectionPref,
    pub tfl_smoothing: bool,
    pub tfl_sprite_interpolation: bool,
    pub tfl_hover_frames: bool,
    pub m3_ragdolls: bool,

    pub controls: ControlsPreferences,
}

impl Default for PreferencesState {
    fn default() -> Self {
        Self::modern_retro()
    }
}

impl PreferencesState {
    pub fn modern_retro() -> Self {
        Self {
            fullscreen: true,
            ui_scale: UiScalePref::Pct200,
            ui_filter: UiFilterPref::Lanczos2,
            sprite_filter: SpriteFilterPref::Sharp,
            sampling: SamplingPref::Software,
            lighting: true,
            fog: FogPref::On,
            enhanced_water: EnhancedWaterPref::DemoMaps,
            detail_textures: false,
            hd_sprites: false,
            detail_shadows: true,
            vsync: false,
            fps_cap: FpsCapPref::Auto,
            hdr: HdrPref::Auto,
            ten_bit: true,

            master_volume_pct: 100,
            tfl_sound_rules: TflSoundRulesPref::Myth2,

            control_bar: false,
            menu_art: MenuArtPref::Art800x600,
            cutscene_filter: CutsceneFilterPref::Fsr1,
            cutscene_hd: true,
            tfl_status_bar: TflStatusBarPref::FitWidth,
            tfl_selection: TflSelectionPref::Myth2,
            tfl_smoothing: true,
            tfl_sprite_interpolation: true,
            tfl_hover_frames: true,
            m3_ragdolls: false,

            controls: ControlsPreferences::default(),
        }
    }

    pub const fn preset(&self) -> PreferencesPreset {
        if matches!(
            (
                self.ui_scale,
                self.ui_filter,
                self.sprite_filter,
                self.sampling,
                self.lighting,
                self.fog,
                self.enhanced_water,
                self.detail_textures,
                self.hd_sprites,
                self.detail_shadows,
            ),
            (
                UiScalePref::Pct200,
                UiFilterPref::Lanczos2,
                SpriteFilterPref::Sharp,
                SamplingPref::Software,
                true,
                FogPref::On,
                EnhancedWaterPref::DemoMaps,
                false,
                false,
                true,
            )
        ) {
            PreferencesPreset::ModernRetro
        } else if matches!(
            (
                self.ui_scale,
                self.ui_filter,
                self.sprite_filter,
                self.sampling,
                self.lighting,
                self.fog,
                self.enhanced_water,
                self.detail_textures,
                self.hd_sprites,
                self.detail_shadows,
            ),
            (
                UiScalePref::Pct200,
                UiFilterPref::Lanczos2,
                SpriteFilterPref::Sharp,
                SamplingPref::Software,
                true,
                FogPref::On,
                EnhancedWaterPref::DemoMaps,
                true,
                true,
                true,
            )
        ) {
            PreferencesPreset::TwiceBornHd
        } else if matches!(
            (
                self.ui_scale,
                self.ui_filter,
                self.sprite_filter,
                self.sampling,
                self.lighting,
                self.fog,
                self.enhanced_water,
                self.detail_textures,
                self.hd_sprites,
                self.detail_shadows,
            ),
            (
                UiScalePref::Native,
                UiFilterPref::Nearest,
                SpriteFilterPref::Linear,
                SamplingPref::Linear,
                false,
                FogPref::Engine,
                EnhancedWaterPref::DemoMaps,
                false,
                false,
                false,
            )
        ) {
            PreferencesPreset::Original
        } else {
            PreferencesPreset::Custom
        }
    }

    pub fn apply_preset(&mut self, preset: PreferencesPreset) {
        match preset {
            PreferencesPreset::ModernRetro => {
                self.ui_scale = UiScalePref::Pct200;
                self.ui_filter = UiFilterPref::Lanczos2;
                self.sprite_filter = SpriteFilterPref::Sharp;
                self.sampling = SamplingPref::Software;
                self.lighting = true;
                self.fog = FogPref::On;
                self.enhanced_water = EnhancedWaterPref::DemoMaps;
                self.detail_textures = false;
                self.hd_sprites = false;
                self.detail_shadows = true;
            }
            PreferencesPreset::TwiceBornHd => {
                self.ui_scale = UiScalePref::Pct200;
                self.ui_filter = UiFilterPref::Lanczos2;
                self.sprite_filter = SpriteFilterPref::Sharp;
                self.sampling = SamplingPref::Software;
                self.lighting = true;
                self.fog = FogPref::On;
                self.enhanced_water = EnhancedWaterPref::DemoMaps;
                self.detail_textures = true;
                self.hd_sprites = true;
                self.detail_shadows = true;
            }
            PreferencesPreset::Original => {
                self.ui_scale = UiScalePref::Native;
                self.ui_filter = UiFilterPref::Nearest;
                self.sprite_filter = SpriteFilterPref::Linear;
                self.sampling = SamplingPref::Linear;
                self.lighting = false;
                self.fog = FogPref::Engine;
                self.enhanced_water = EnhancedWaterPref::DemoMaps;
                self.detail_textures = false;
                self.hd_sprites = false;
                self.detail_shadows = false;
            }
            PreferencesPreset::Custom => {}
        }
    }

    pub fn needs_restart(&self, other: &Self) -> bool {
        self.menu_art != other.menu_art
            || self.ten_bit != other.ten_bit
            || self.hdr as u8 != other.hdr as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_art_pref_variants_labels_and_restart() {
        assert_eq!(MenuArtPref::Art800x600.label(), "800x600");
        assert_eq!(MenuArtPref::Stock.label(), "Stock");
        let custom = MenuArtPref::Plugin("Expansive Interface 1024x768".to_owned());
        assert_eq!(custom.label(), "Expansive Interface 1024x768");
        assert_eq!(custom.toml_value(), "Expansive Interface 1024x768");
        assert_eq!(
            MenuArtPref::from_toml_str("800x600"),
            Some(MenuArtPref::Art800x600)
        );
        assert_eq!(
            MenuArtPref::from_toml_str("stock"),
            Some(MenuArtPref::Stock)
        );
        assert_eq!(
            MenuArtPref::from_toml_str("Expansive Interface 1024x768"),
            Some(custom.clone())
        );
        assert_eq!(MenuArtPref::from_toml_str(""), None);
        assert_eq!(MenuArtPref::from_toml_str("   "), None);

        let a = PreferencesState::modern_retro();
        let mut b = a.clone();
        assert!(!a.needs_restart(&b));
        b.menu_art = custom.clone();
        assert!(a.needs_restart(&b));
        let mut c = b.clone();
        assert!(!b.needs_restart(&c));
        c.menu_art = MenuArtPref::Plugin("Other Interface".to_owned());
        assert!(b.needs_restart(&c));
    }
}
