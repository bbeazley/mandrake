//! PreferencesState <-> mandrake.toml and runtime Args/ViewSettings mapping.

use std::path::Path;

use mandrake_session::{
    CONTROL_BINDING_COUNT, CONTROL_BINDING_SPECS, CapsLockPref, ControlsPreferences,
    ControlsPresetPref, CutsceneFilterPref, EnhancedWaterPref, FogPref, FpsCapPref, HdrPref,
    HorizMouseMovementPref, MenuArtPref, MouseWheelPref, PreferencesState, RightClickPref,
    SamplingPref, SpriteFilterPref, TflSelectionPref, TflSoundRulesPref, TflStatusBarPref,
    UiFilterPref, UiScalePref,
};

use super::{NEW_FILE_HEADER, Value, with_values};
use crate::app::fps_cap::FpsCap;
use crate::app::view_settings::ViewSettings;
use crate::args::{
    Args, CutsceneHd, DetailShadows, DetailTextures, Fog, HdSprites, HdrMode, Lighting, TenBit,
    Vsync, Water,
};
use crate::controls::{
    Binding, CapsLock, ControlAction, Controls, HorizMouseMovement, MouseWheel, RightClick,
};
use crate::interface_config::{
    CutsceneFilter, InterfaceConfig, MenuArt, SelectionChoice, StatusBar,
};
use crate::tfl_sound::TflSoundRules;
use crate::ui_scale::{Sampling, UiFilter, UiScaleMode};

const DEMO_WATER_MAPS: [&str; 3] = ["85tl", "85tk", "85tc"];

pub(crate) fn controls_from_runtime(controls: &Controls) -> ControlsPreferences {
    let bindings: [Option<String>; CONTROL_BINDING_COUNT] = std::array::from_fn(|i| {
        let action = ControlAction::from_config_name(CONTROL_BINDING_SPECS[i].0)?;
        controls.bindings(action).first().map(ToString::to_string)
    });
    let preset = if bindings[0].as_deref() == Some("Keypad 8") {
        ControlsPresetPref::LeftHanded
    } else {
        ControlsPresetPref::RightHanded
    };
    let o = &controls.options;
    ControlsPreferences {
        preset,
        bindings,
        right_click: match o.right_click {
            RightClick::Ignored => RightClickPref::Ignored,
            RightClick::GestureMove => RightClickPref::GestureMove,
            RightClick::AttackGround => RightClickPref::AttackGround,
            RightClick::DeselectUnits => RightClickPref::DeselectUnits,
        },
        mouse_wheel: match o.mouse_wheel {
            MouseWheel::Ignored => MouseWheelPref::Ignored,
            MouseWheel::Move => MouseWheelPref::Move,
            MouseWheel::Zoom => MouseWheelPref::Zoom,
            MouseWheel::CyclePresets => MouseWheelPref::CyclePresets,
            MouseWheel::CycleInventory => MouseWheelPref::CycleInventory,
        },
        caps_lock: match o.caps_lock {
            CapsLock::Ignored => CapsLockPref::Ignored,
            CapsLock::SelectionBoxes => CapsLockPref::SelectionBoxes,
            CapsLock::HealthBars => CapsLockPref::HealthBars,
            CapsLock::PlayerStats => CapsLockPref::PlayerStats,
            CapsLock::ChatBacklog => CapsLockPref::ChatBacklog,
        },
        horiz_mouse_movement: match o.horiz_mouse_movement {
            HorizMouseMovement::Ignored => HorizMouseMovementPref::Ignored,
            HorizMouseMovement::Move => HorizMouseMovementPref::Move,
            HorizMouseMovement::Rotate => HorizMouseMovementPref::Rotate,
            HorizMouseMovement::Orbit => HorizMouseMovementPref::Orbit,
        },
        enable_mouse_movement: o.enable_mouse_movement,
        top_corners_rotate_camera: o.top_corners_rotate_camera,
        bottom_corners_orbit_camera: o.bottom_corners_orbit_camera,
        reverse_axis: o.reverse_axis,
        left_click_doesnt_gesture: o.left_click_doesnt_gesture,
        tfl_mouse_actions: o.tfl_mouse_actions,
        use_control_bar_inventory: o.use_control_bar_inventory,
        alternate_preset_recall: o.alternate_preset_recall,
        right_click_through_ui: o.right_click_through_ui,
        tilde_ignores_inventory: o.tilde_ignores_inventory,
        system_keyboard_layout: o.system_keyboard_layout,
        alternate_unit_selection: o.alternate_unit_selection,
    }
}

pub(crate) fn apply_controls_to_runtime(prefs: &ControlsPreferences, controls: &mut Controls) {
    for (i, &(config_name, _)) in CONTROL_BINDING_SPECS.iter().enumerate() {
        let Some(action) = ControlAction::from_config_name(config_name) else {
            continue;
        };
        let list = match prefs.bindings[i].as_deref() {
            Some(text) if !text.is_empty() => match Binding::parse(text) {
                Ok(b) => vec![b],
                Err(_) => continue,
            },
            _ => Vec::new(),
        };
        controls.set_bindings(action, list);
    }
    let o = &mut controls.options;
    o.right_click = match prefs.right_click {
        RightClickPref::Ignored => RightClick::Ignored,
        RightClickPref::GestureMove => RightClick::GestureMove,
        RightClickPref::AttackGround => RightClick::AttackGround,
        RightClickPref::DeselectUnits => RightClick::DeselectUnits,
    };
    o.mouse_wheel = match prefs.mouse_wheel {
        MouseWheelPref::Ignored => MouseWheel::Ignored,
        MouseWheelPref::Move => MouseWheel::Move,
        MouseWheelPref::Zoom => MouseWheel::Zoom,
        MouseWheelPref::CyclePresets => MouseWheel::CyclePresets,
        MouseWheelPref::CycleInventory => MouseWheel::CycleInventory,
    };
    o.caps_lock = match prefs.caps_lock {
        CapsLockPref::Ignored => CapsLock::Ignored,
        CapsLockPref::SelectionBoxes => CapsLock::SelectionBoxes,
        CapsLockPref::HealthBars => CapsLock::HealthBars,
        CapsLockPref::PlayerStats => CapsLock::PlayerStats,
        CapsLockPref::ChatBacklog => CapsLock::ChatBacklog,
    };
    o.horiz_mouse_movement = match prefs.horiz_mouse_movement {
        HorizMouseMovementPref::Ignored => HorizMouseMovement::Ignored,
        HorizMouseMovementPref::Move => HorizMouseMovement::Move,
        HorizMouseMovementPref::Rotate => HorizMouseMovement::Rotate,
        HorizMouseMovementPref::Orbit => HorizMouseMovement::Orbit,
    };
    o.enable_mouse_movement = prefs.enable_mouse_movement;
    o.top_corners_rotate_camera = prefs.top_corners_rotate_camera;
    o.bottom_corners_orbit_camera = prefs.bottom_corners_orbit_camera;
    o.reverse_axis = prefs.reverse_axis;
    o.left_click_doesnt_gesture = prefs.left_click_doesnt_gesture;
    o.tfl_mouse_actions = prefs.tfl_mouse_actions;
    o.use_control_bar_inventory = prefs.use_control_bar_inventory;
    o.alternate_preset_recall = prefs.alternate_preset_recall;
    o.right_click_through_ui = prefs.right_click_through_ui;
    o.tilde_ignores_inventory = prefs.tilde_ignores_inventory;
    o.system_keyboard_layout = prefs.system_keyboard_layout;
    o.alternate_unit_selection = prefs.alternate_unit_selection;
}

pub(crate) fn from_runtime(
    args: &Args,
    view: &ViewSettings,
    interface: &InterfaceConfig,
    master_volume: f32,
    controls: &Controls,
) -> PreferencesState {
    let ui_scale = match args.ui_scale {
        None | Some(UiScaleMode::Native) => UiScalePref::Native,
        Some(UiScaleMode::Lines768) => UiScalePref::Fit768p,
        Some(UiScaleMode::Zoom(pct)) => match pct {
            0..=112 => UiScalePref::Pct100,
            113..=137 => UiScalePref::Pct125,
            138..=162 => UiScalePref::Pct150,
            163..=187 => UiScalePref::Pct175,
            188..=225 => UiScalePref::Pct200,
            226..=275 => UiScalePref::Pct250,
            _ => UiScalePref::Pct300,
        },
    };
    let ui_filter = match view.ui_filter.unwrap_or(UiFilter::Lanczos2) {
        UiFilter::Lanczos2 => UiFilterPref::Lanczos2,
        UiFilter::Sharp => UiFilterPref::Sharp,
        UiFilter::Linear => UiFilterPref::Linear,
        UiFilter::Nearest => UiFilterPref::Nearest,
    };
    let sprite_filter = match view.sprite_filter.unwrap_or(UiFilter::Sharp) {
        UiFilter::Sharp => SpriteFilterPref::Sharp,
        UiFilter::Linear => SpriteFilterPref::Linear,
        UiFilter::Lanczos2 => SpriteFilterPref::Lanczos2,
        UiFilter::Nearest => SpriteFilterPref::Nearest,
    };
    let sampling = match view.sampling {
        Sampling::Software => SamplingPref::Software,
        Sampling::Linear => SamplingPref::Linear,
        Sampling::Bicubic => SamplingPref::Bicubic,
        Sampling::Sharp => SamplingPref::Sharp,
    };
    let fog = match args.fog {
        Some(Fog::On) => FogPref::On,
        Some(Fog::Engine) => FogPref::Engine,
        Some(Fog::Off) => FogPref::Off,
        None => {
            if view.sampling == Sampling::Linear {
                FogPref::Engine
            } else {
                FogPref::On
            }
        }
    };
    let enhanced_water = match view.water {
        Some(Water::Enhanced) if view.water_maps.is_empty() => EnhancedWaterPref::AllMaps,
        Some(Water::Enhanced) => EnhancedWaterPref::DemoMaps,
        Some(Water::Off) | None => EnhancedWaterPref::Off,
    };
    let fps_cap = match args.fps_cap {
        None | Some(FpsCap::Auto) => FpsCapPref::Auto,
        Some(FpsCap::Off) => FpsCapPref::Off,
        Some(FpsCap::Fixed(n)) => match n {
            0..=90 => FpsCapPref::Fps60,
            91..=132 => FpsCapPref::Fps120,
            133..=192 => FpsCapPref::Fps144,
            _ => FpsCapPref::Fps240,
        },
    };
    let hdr = match args.hdr {
        None | Some(HdrMode::Auto) => HdrPref::Auto,
        Some(HdrMode::On) => HdrPref::On,
        Some(HdrMode::Off) => HdrPref::Off,
    };
    let ten_bit = args.ten_bit != Some(TenBit::Off);
    let vsync = args.vsync == Some(Vsync::On);

    let cutscene_filter = match args.cutscene_filter.unwrap_or(interface.cutscene_filter) {
        CutsceneFilter::Fsr1 => CutsceneFilterPref::Fsr1,
        CutsceneFilter::Sharp => CutsceneFilterPref::Sharp,
        CutsceneFilter::Lanczos2 => CutsceneFilterPref::Lanczos2,
        CutsceneFilter::Linear => CutsceneFilterPref::Linear,
        CutsceneFilter::Nearest => CutsceneFilterPref::Nearest,
    };
    let cutscene_hd = args
        .cutscene_hd
        .map_or(interface.cutscene_hd, |hd| hd == CutsceneHd::On);
    let menu_art = match interface.menu_art {
        MenuArt::Interface800x600 => MenuArtPref::Art800x600,
        MenuArt::Stock => MenuArtPref::Stock,
    };
    let tfl_status_bar = match interface.status_bar {
        StatusBar::Original => TflStatusBarPref::Original,
        StatusBar::FitWidth => TflStatusBarPref::FitWidth,
    };
    let tfl_selection = match args.selection.unwrap_or(interface.selection) {
        SelectionChoice::Myth2 => TflSelectionPref::Myth2,
        SelectionChoice::Tfl => TflSelectionPref::Tfl,
    };
    let tfl_sound_rules = match view.sound_rules {
        TflSoundRules::Myth2 => TflSoundRulesPref::Myth2,
        TflSoundRules::Tfl => TflSoundRulesPref::Tfl,
    };

    PreferencesState {
        fullscreen: interface.fullscreen,
        ui_scale,
        ui_filter,
        sprite_filter,
        sampling,
        lighting: view.extras.lighting,
        fog,
        enhanced_water,
        detail_textures: view.detail_textures,
        hd_sprites: view.hd_sprites,
        detail_shadows: view.extras.detail_shadows,
        vsync,
        fps_cap,
        hdr,
        ten_bit,

        master_volume_pct: (master_volume.clamp(0.0, 1.5) * 100.0).round() as u16,
        tfl_sound_rules,

        control_bar: interface.control_bar,
        menu_art,
        cutscene_filter,
        cutscene_hd,
        tfl_status_bar,
        tfl_selection,
        tfl_smoothing: view.smoothing,
        tfl_sprite_interpolation: view.sprite_interpolation,
        tfl_hover_frames: view.hover_frames,

        controls: controls_from_runtime(controls),
    }
}

pub(crate) fn apply_to_runtime(
    prefs: &PreferencesState,
    args: &mut Args,
    view: &mut ViewSettings,
    interface: &mut InterfaceConfig,
) {
    args.ui_scale = Some(match prefs.ui_scale {
        UiScalePref::Native => UiScaleMode::Native,
        UiScalePref::Pct100 => UiScaleMode::from_zoom(100),
        UiScalePref::Pct125 => UiScaleMode::Zoom(125),
        UiScalePref::Pct150 => UiScaleMode::Zoom(150),
        UiScalePref::Pct175 => UiScaleMode::Zoom(175),
        UiScalePref::Pct200 => UiScaleMode::Zoom(200),
        UiScalePref::Pct250 => UiScaleMode::Zoom(250),
        UiScalePref::Pct300 => UiScaleMode::Zoom(300),
        UiScalePref::Fit768p => UiScaleMode::Lines768,
    });
    args.ui_filter = Some(match prefs.ui_filter {
        UiFilterPref::Lanczos2 => UiFilter::Lanczos2,
        UiFilterPref::Sharp => UiFilter::Sharp,
        UiFilterPref::Linear => UiFilter::Linear,
        UiFilterPref::Nearest => UiFilter::Nearest,
    });
    args.sprite_filter = Some(match prefs.sprite_filter {
        SpriteFilterPref::Sharp => UiFilter::Sharp,
        SpriteFilterPref::Linear => UiFilter::Linear,
        SpriteFilterPref::Lanczos2 => UiFilter::Lanczos2,
        SpriteFilterPref::Nearest => UiFilter::Nearest,
    });
    args.sampling = match prefs.sampling {
        SamplingPref::Software => Sampling::Software,
        SamplingPref::Linear => Sampling::Linear,
        SamplingPref::Bicubic => Sampling::Bicubic,
        SamplingPref::Sharp => Sampling::Sharp,
    };
    args.lighting = Some(if prefs.lighting {
        Lighting::On
    } else {
        Lighting::Off
    });
    args.fog = Some(match prefs.fog {
        FogPref::On => Fog::On,
        FogPref::Engine => Fog::Engine,
        FogPref::Off => Fog::Off,
    });
    match prefs.enhanced_water {
        EnhancedWaterPref::Off => {
            args.water = Some(Water::Off);
            args.water_maps.clear();
        }
        EnhancedWaterPref::DemoMaps => {
            args.water = Some(Water::Enhanced);
            args.water_maps = DEMO_WATER_MAPS.iter().map(|s| (*s).to_owned()).collect();
        }
        EnhancedWaterPref::AllMaps => {
            args.water = Some(Water::Enhanced);
            args.water_maps.clear();
        }
    }
    args.detail_textures = Some(if prefs.detail_textures {
        DetailTextures::On
    } else {
        DetailTextures::Off
    });
    args.hd_sprites = Some(if prefs.hd_sprites {
        HdSprites::On
    } else {
        HdSprites::Off
    });
    args.detail_shadows = Some(if prefs.detail_shadows {
        DetailShadows::On
    } else {
        DetailShadows::Off
    });
    args.vsync = Some(if prefs.vsync { Vsync::On } else { Vsync::Off });
    args.fps_cap = Some(match prefs.fps_cap {
        FpsCapPref::Auto => FpsCap::Auto,
        FpsCapPref::Fps60 => FpsCap::Fixed(60),
        FpsCapPref::Fps120 => FpsCap::Fixed(120),
        FpsCapPref::Fps144 => FpsCap::Fixed(144),
        FpsCapPref::Fps240 => FpsCap::Fixed(240),
        FpsCapPref::Off => FpsCap::Off,
    });
    args.hdr = Some(match prefs.hdr {
        HdrPref::Auto => HdrMode::Auto,
        HdrPref::On => HdrMode::On,
        HdrPref::Off => HdrMode::Off,
    });
    args.ten_bit = Some(if prefs.ten_bit {
        TenBit::On
    } else {
        TenBit::Off
    });
    args.master_volume = Some(f32::from(prefs.master_volume_pct.min(150)) / 100.0);
    args.cutscene_filter = Some(match prefs.cutscene_filter {
        CutsceneFilterPref::Fsr1 => CutsceneFilter::Fsr1,
        CutsceneFilterPref::Sharp => CutsceneFilter::Sharp,
        CutsceneFilterPref::Lanczos2 => CutsceneFilter::Lanczos2,
        CutsceneFilterPref::Linear => CutsceneFilter::Linear,
        CutsceneFilterPref::Nearest => CutsceneFilter::Nearest,
    });
    args.cutscene_hd = Some(if prefs.cutscene_hd {
        CutsceneHd::On
    } else {
        CutsceneHd::Off
    });
    args.selection = Some(match prefs.tfl_selection {
        TflSelectionPref::Myth2 => SelectionChoice::Myth2,
        TflSelectionPref::Tfl => SelectionChoice::Tfl,
    });

    interface.fullscreen = prefs.fullscreen;
    interface.control_bar = prefs.control_bar;
    interface.menu_art = match prefs.menu_art {
        MenuArtPref::Art800x600 => MenuArt::Interface800x600,
        MenuArtPref::Stock => MenuArt::Stock,
    };
    interface.cutscene_filter = args.cutscene_filter.unwrap_or(interface.cutscene_filter);
    interface.cutscene_hd = prefs.cutscene_hd;
    interface.status_bar = match prefs.tfl_status_bar {
        TflStatusBarPref::Original => StatusBar::Original,
        TflStatusBarPref::FitWidth => StatusBar::FitWidth,
    };
    interface.selection = args.selection.unwrap_or(interface.selection);

    *view = ViewSettings::of(args);
    view.smoothing = prefs.tfl_smoothing;
    view.sprite_interpolation = prefs.tfl_sprite_interpolation;
    view.hover_frames = prefs.tfl_hover_frames;
    view.sound_rules = match prefs.tfl_sound_rules {
        TflSoundRulesPref::Myth2 => TflSoundRules::Myth2,
        TflSoundRulesPref::Tfl => TflSoundRules::Tfl,
    };
}

pub(crate) fn with_preferences(text: &str, prefs: &PreferencesState) -> Result<String, String> {
    let ui_scale_val = match prefs.ui_scale {
        UiScalePref::Native => Value::Str("native".to_owned()),
        UiScalePref::Pct100 => Value::Int(100),
        UiScalePref::Pct125 => Value::Int(125),
        UiScalePref::Pct150 => Value::Int(150),
        UiScalePref::Pct175 => Value::Int(175),
        UiScalePref::Pct200 => Value::Int(200),
        UiScalePref::Pct250 => Value::Int(250),
        UiScalePref::Pct300 => Value::Int(300),
        UiScalePref::Fit768p => Value::Str("768p".to_owned()),
    };
    let ui_filter_str = match prefs.ui_filter {
        UiFilterPref::Lanczos2 => "lanczos2",
        UiFilterPref::Sharp => "sharp",
        UiFilterPref::Linear => "linear",
        UiFilterPref::Nearest => "nearest",
    };
    let sprite_filter_str = match prefs.sprite_filter {
        SpriteFilterPref::Sharp => "sharp",
        SpriteFilterPref::Linear => "linear",
        SpriteFilterPref::Lanczos2 => "lanczos2",
        SpriteFilterPref::Nearest => "nearest",
    };
    let sampling_str = match prefs.sampling {
        SamplingPref::Software => "software",
        SamplingPref::Linear => "linear",
        SamplingPref::Bicubic => "bicubic",
        SamplingPref::Sharp => "sharp",
    };
    let fog_str = match prefs.fog {
        FogPref::On => "on",
        FogPref::Engine => "engine",
        FogPref::Off => "off",
    };
    let (water_str, water_maps_val) = match prefs.enhanced_water {
        EnhancedWaterPref::Off => ("off", Value::Strs(Vec::new())),
        EnhancedWaterPref::DemoMaps => (
            "enhanced",
            Value::Strs(DEMO_WATER_MAPS.iter().map(|s| (*s).to_owned()).collect()),
        ),
        EnhancedWaterPref::AllMaps => ("enhanced", Value::Strs(Vec::new())),
    };
    let fps_cap_val = match prefs.fps_cap {
        FpsCapPref::Auto => Value::Str("auto".to_owned()),
        FpsCapPref::Fps60 => Value::Int(60),
        FpsCapPref::Fps120 => Value::Int(120),
        FpsCapPref::Fps144 => Value::Int(144),
        FpsCapPref::Fps240 => Value::Int(240),
        FpsCapPref::Off => Value::Str("off".to_owned()),
    };
    let hdr_str = match prefs.hdr {
        HdrPref::Auto => "auto",
        HdrPref::On => "on",
        HdrPref::Off => "off",
    };
    let display_values = [
        ("ui_scale", ui_scale_val),
        ("ui_filter", Value::from(ui_filter_str)),
        ("sprite_filter", Value::from(sprite_filter_str)),
        ("sampling", Value::from(sampling_str)),
        (
            "lighting",
            Value::from(if prefs.lighting { "on" } else { "off" }),
        ),
        ("fog", Value::from(fog_str)),
        ("water", Value::from(water_str)),
        ("water_maps", water_maps_val),
        ("detail_textures", Value::from(prefs.detail_textures)),
        ("hd_sprites", Value::from(prefs.hd_sprites)),
        ("detail_shadows", Value::from(prefs.detail_shadows)),
        ("vsync", Value::from(prefs.vsync)),
        ("fps_cap", fps_cap_val),
        ("hdr", Value::from(hdr_str)),
        ("ten_bit", Value::from(prefs.ten_bit)),
    ];

    let tfl_sound_str = match prefs.tfl_sound_rules {
        TflSoundRulesPref::Myth2 => "myth2",
        TflSoundRulesPref::Tfl => "tfl",
    };
    let display_tfl_values = [
        ("smoothing", Value::from(prefs.tfl_smoothing)),
        (
            "sprite_interpolation",
            Value::from(prefs.tfl_sprite_interpolation),
        ),
        ("hover_frames", Value::from(prefs.tfl_hover_frames)),
        ("sound_rules", Value::from(tfl_sound_str)),
    ];

    let vol = f64::from(prefs.master_volume_pct.min(150)) / 100.0;
    let sound_values = [("volume", Value::Float(vol))];

    let menu_art_str = match prefs.menu_art {
        MenuArtPref::Art800x600 => "800x600",
        MenuArtPref::Stock => "stock",
    };
    let cutscene_filter_str = match prefs.cutscene_filter {
        CutsceneFilterPref::Fsr1 => "fsr1",
        CutsceneFilterPref::Sharp => "sharp",
        CutsceneFilterPref::Lanczos2 => "lanczos2",
        CutsceneFilterPref::Linear => "linear",
        CutsceneFilterPref::Nearest => "nearest",
    };
    let status_bar_str = match prefs.tfl_status_bar {
        TflStatusBarPref::Original => "original",
        TflStatusBarPref::FitWidth => "fit_width",
    };
    let selection_str = match prefs.tfl_selection {
        TflSelectionPref::Myth2 => "myth2",
        TflSelectionPref::Tfl => "tfl",
    };
    let interface_values = [
        ("fullscreen", Value::from(prefs.fullscreen)),
        ("control_bar", Value::from(prefs.control_bar)),
        ("menu_art", Value::from(menu_art_str)),
        ("cutscene_filter", Value::from(cutscene_filter_str)),
        ("cutscene_hd", Value::from(prefs.cutscene_hd)),
        ("status_bar", Value::from(status_bar_str)),
        ("selection", Value::from(selection_str)),
    ];

    let out = with_values(text, &["display"], &display_values)?;
    let out = with_values(&out, &["display", "tfl"], &display_tfl_values)?;
    let out = with_values(&out, &["sound"], &sound_values)?;
    with_values(&out, &["interface"], &interface_values)
}

pub(crate) fn with_controls(
    text: &str,
    prefs: &ControlsPreferences,
    is_tfl: bool,
) -> Result<String, String> {
    let root_table: &[&str] = if is_tfl {
        &["tfl", "controls"]
    } else {
        &["controls"]
    };
    let bindings_table: &[&str] = if is_tfl {
        &["tfl", "controls", "bindings"]
    } else {
        &["controls", "bindings"]
    };
    let options_table: &[&str] = if is_tfl {
        &["tfl", "controls", "options"]
    } else {
        &["controls", "options"]
    };

    let preset_values = [("preset", Value::from(prefs.preset.config_name()))];
    let binding_values: Vec<(&str, Value)> = CONTROL_BINDING_SPECS
        .iter()
        .enumerate()
        .map(|(i, &(name, _))| {
            let val = match prefs.bindings[i].as_deref() {
                Some(key) if !key.is_empty() => Value::Str(key.to_owned()),
                _ => Value::Strs(Vec::new()),
            };
            (name, val)
        })
        .collect();

    let right_click_str = match prefs.right_click {
        RightClickPref::Ignored => "ignored",
        RightClickPref::GestureMove => "gesture_move",
        RightClickPref::AttackGround => "attack_ground",
        RightClickPref::DeselectUnits => "deselect_units",
    };
    let mouse_wheel_str = match prefs.mouse_wheel {
        MouseWheelPref::Ignored => "ignored",
        MouseWheelPref::Move => "move",
        MouseWheelPref::Zoom => "zoom",
        MouseWheelPref::CyclePresets => "cycle_presets",
        MouseWheelPref::CycleInventory => "cycle_inventory",
    };
    let caps_lock_str = match prefs.caps_lock {
        CapsLockPref::Ignored => "ignored",
        CapsLockPref::SelectionBoxes => "selection_boxes",
        CapsLockPref::HealthBars => "health_bars",
        CapsLockPref::PlayerStats => "player_stats",
        CapsLockPref::ChatBacklog => "chat_backlog",
    };
    let horiz_str = match prefs.horiz_mouse_movement {
        HorizMouseMovementPref::Ignored => "ignored",
        HorizMouseMovementPref::Move => "move",
        HorizMouseMovementPref::Rotate => "rotate",
        HorizMouseMovementPref::Orbit => "orbit",
    };
    let option_values = [
        ("right_click", Value::from(right_click_str)),
        ("mouse_wheel", Value::from(mouse_wheel_str)),
        ("caps_lock", Value::from(caps_lock_str)),
        ("horiz_mouse_movement", Value::from(horiz_str)),
        (
            "enable_mouse_movement",
            Value::from(prefs.enable_mouse_movement),
        ),
        (
            "top_corners_rotate_camera",
            Value::from(prefs.top_corners_rotate_camera),
        ),
        (
            "bottom_corners_orbit_camera",
            Value::from(prefs.bottom_corners_orbit_camera),
        ),
        ("reverse_axis", Value::from(prefs.reverse_axis)),
        (
            "left_click_doesnt_gesture",
            Value::from(prefs.left_click_doesnt_gesture),
        ),
        ("tfl_mouse_actions", Value::from(prefs.tfl_mouse_actions)),
        (
            "use_control_bar_inventory",
            Value::from(prefs.use_control_bar_inventory),
        ),
        (
            "alternate_preset_recall",
            Value::from(prefs.alternate_preset_recall),
        ),
        (
            "right_click_through_ui",
            Value::from(prefs.right_click_through_ui),
        ),
        (
            "tilde_ignores_inventory",
            Value::from(prefs.tilde_ignores_inventory),
        ),
        (
            "system_keyboard_layout",
            Value::from(prefs.system_keyboard_layout),
        ),
        (
            "alternate_unit_selection",
            Value::from(prefs.alternate_unit_selection),
        ),
    ];

    let out = with_values(text, root_table, &preset_values)?;
    let out = with_values(&out, bindings_table, &binding_values)?;
    with_values(&out, options_table, &option_values)
}

pub(crate) fn save_controls(
    path: &Path,
    prefs: &ControlsPreferences,
    is_tfl: bool,
) -> Result<(), String> {
    let (text, exists) = match crate::config_store::read_to_string(path) {
        Ok(text) => (text, true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (NEW_FILE_HEADER.to_owned(), false),
        Err(e) => return Err(e.to_string()),
    };
    let new = with_controls(&text, prefs, is_tfl)?;
    if exists && new == text {
        return Ok(());
    }
    crate::config_store::write_replacing(path, "toml.new", &new).map_err(|e| e.to_string())
}

pub(crate) fn save_preferences(path: &Path, prefs: &PreferencesState) -> Result<(), String> {
    let (text, exists) = match crate::config_store::read_to_string(path) {
        Ok(text) => (text, true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (NEW_FILE_HEADER.to_owned(), false),
        Err(e) => return Err(e.to_string()),
    };
    let new = with_preferences(&text, prefs)?;
    if exists && new == text {
        return Ok(());
    }
    crate::config_store::write_replacing(path, "toml.new", &new).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conf::{parse_args, table_text};
    use std::ffi::OsString;

    #[test]
    fn preferences_round_trip_preserves_comments_and_other_tables() {
        let original = "\
# Player header comment
[display]
# My scale comment
ui_scale = 200 # inline comment
sampling = \"software\"

[fog]
# Keep fog table untouched
opacity = 0.42

[controls.bindings]
move_forward = \"W\"

[interface]
# Keep interface comment
fullscreen = true
";
        let prefs = PreferencesState {
            fullscreen: false,
            ui_scale: UiScalePref::Pct150,
            sampling: SamplingPref::Bicubic,
            detail_textures: true,
            hd_sprites: true,
            enhanced_water: EnhancedWaterPref::AllMaps,
            fps_cap: FpsCapPref::Fps144,
            master_volume_pct: 75,
            tfl_sound_rules: TflSoundRulesPref::Tfl,
            control_bar: true,
            menu_art: MenuArtPref::Stock,
            cutscene_filter: CutsceneFilterPref::Lanczos2,
            cutscene_hd: false,
            tfl_status_bar: TflStatusBarPref::Original,
            tfl_selection: TflSelectionPref::Tfl,
            tfl_smoothing: false,
            tfl_sprite_interpolation: false,
            tfl_hover_frames: false,
            ..Default::default()
        };

        let patched = with_preferences(original, &prefs).expect("patch toml");
        assert!(patched.contains("# Player header comment"));
        assert!(patched.contains("# My scale comment"));
        assert!(patched.contains("# inline comment"));
        assert!(patched.contains("# Keep fog table untouched"));
        assert!(patched.contains("opacity = 0.42"));
        assert!(patched.contains("move_forward = \"W\""));
        assert!(patched.contains("# Keep interface comment"));
        assert!(patched.contains("volume = 0.75"));

        // Write to a temp file and reload through parse_args + interface_config + settings!
        let dir =
            std::env::temp_dir().join(format!("mandrake-pref-roundtrip-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("mandrake.toml");
        std::fs::write(&file, &patched).expect("write temp conf");

        let args = parse_args(vec![
            OsString::from("mandrake"),
            OsString::from("--conf"),
            file.as_os_str().to_owned(),
        ])
        .expect("parse_args");
        let mut view = ViewSettings::of(&args);
        let tfl_table = table_text(&patched, &["display", "tfl"]);
        let tfl_doc = toml_edit::Document::parse(tfl_table).expect("tfl table");
        view.smoothing = tfl_doc["smoothing"].as_bool().unwrap();
        view.sprite_interpolation = tfl_doc["sprite_interpolation"].as_bool().unwrap();
        view.hover_frames = tfl_doc["hover_frames"].as_bool().unwrap();
        view.sound_rules = if tfl_doc["sound_rules"].as_str() == Some("tfl") {
            TflSoundRules::Tfl
        } else {
            TflSoundRules::Myth2
        };
        let interface = crate::interface_config::load(Some(&file), false);
        let sound_table = table_text(&patched, &["sound"]);
        let sound_doc = toml_edit::Document::parse(sound_table).expect("sound table");
        let vol = sound_doc["volume"].as_float().unwrap() as f32;

        let controls = Controls::defaults();
        let reloaded = from_runtime(&args, &view, &interface, vol, &controls);
        assert_eq!(reloaded, prefs);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn controls_round_trip_preserves_comments_for_myth2_and_tfl() {
        let original = "\
# Controls header comment
[controls]
# Keep preset comment
preset = \"right_handed\"

[controls.bindings]
move_forward = \"W\" # forward key

[controls.options]
right_click = \"gesture_move\"
";
        let mut prefs = ControlsPreferences::default();
        prefs.apply_preset(ControlsPresetPref::LeftHanded);
        prefs.bindings[1] = None;
        prefs.bindings[2] = Some("J".to_owned());
        prefs.right_click = RightClickPref::AttackGround;
        prefs.mouse_wheel = MouseWheelPref::CyclePresets;
        prefs.caps_lock = CapsLockPref::HealthBars;
        prefs.horiz_mouse_movement = HorizMouseMovementPref::Orbit;
        prefs.enable_mouse_movement = false;
        prefs.tfl_mouse_actions = true;
        prefs.alternate_unit_selection = true;

        let patched_m2 = with_controls(original, &prefs, false).expect("patch m2 controls");
        assert!(patched_m2.contains("# Controls header comment"));
        assert!(patched_m2.contains("# Keep preset comment"));
        assert!(patched_m2.contains("# forward key"));
        let table_m2 = table_text(&patched_m2, &["controls"]);
        let (reloaded_m2, _diags) = Controls::with_override(&table_m2, "mandrake.toml");
        assert_eq!(controls_from_runtime(&reloaded_m2), prefs);

        let patched_tfl = with_controls(original, &prefs, true).expect("patch tfl controls");
        let table_tfl = table_text(&patched_tfl, &["tfl", "controls"]);
        let (reloaded_tfl, _diags) = Controls::tfl_with_override(&table_tfl, "mandrake.toml");
        assert_eq!(controls_from_runtime(&reloaded_tfl), prefs);

        let mut live = Controls::defaults();
        apply_controls_to_runtime(&prefs, &mut live);
        assert_eq!(controls_from_runtime(&live), prefs);
    }
}
