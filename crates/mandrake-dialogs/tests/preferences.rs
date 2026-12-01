use mandrake_dialogs::EngineDialogs;
use mandrake_dialogs::core::DialogStack;
use mandrake_dialogs::resources::Resources;
use mandrake_dialogs::screens::{controls, preferences};
use mandrake_session::{
    Action, CapsLockPref, ControlsPresetPref, EnhancedWaterPref, FrameInput, FrontEnd,
    HorizMouseMovementPref, MenuArtPref, MouseWheelPref, PreferencesPreset, PreferencesState,
    RightClickPref, Screen, UiEvent, UiKey,
};

const DOWN: UiEvent = UiEvent::Button {
    left: true,
    pressed: true,
};
const UP: UiEvent = UiEvent::Button {
    left: true,
    pressed: false,
};

fn frame_input(now_ms: u64, size: (u32, u32), events: &[UiEvent]) -> FrameInput<'_> {
    FrameInput {
        now_ms,
        size,
        events,
        sound_busy: false,
        shift_held: false,
    }
}

fn click_control(
    fe: &mut EngineDialogs,
    screen: &Screen<'_>,
    size: (u32, u32),
    id: i16,
    now_ms: &mut u64,
) -> Vec<Action> {
    let dialog = fe.stack().find(preferences::PREF).expect("pref dialog");
    let bounds = dialog.bounds();
    let r = dialog.control(id).expect("control").item.rect;
    let x = bounds.left + (r.left + r.right) / 2;
    let y = bounds.top + (r.top + r.bottom) / 2;
    let events = [UiEvent::PointerMoved { x, y }, DOWN, UP];
    *now_ms += 34;
    let mut out = fe.frame(screen, &frame_input(*now_ms, size, &events));
    for _ in 0..4 {
        *now_ms += 34;
        let next = fe.frame(screen, &frame_input(*now_ms, size, &[]));
        out.actions.extend(next.actions);
    }
    out.actions
}

#[test]
fn preferences_dialog_myth2_hides_tfl_and_handles_controls() {
    let res = Resources::from_source(|_, _| None);
    let mut fe = EngineDialogs::with_resources(res);
    let initial = PreferencesState::default();
    let screen = Screen::Preferences(&initial);
    let size = (640, 480);
    let mut now_ms = 0;

    fe.frame(&screen, &frame_input(now_ms, size, &[]));
    let d = fe
        .stack()
        .find(preferences::PREF)
        .expect("pref dialog open");
    assert!(d.control(preferences::FULLSCREEN).is_some());
    assert!(d.control(preferences::HD_SPRITES).is_some());
    assert!(d.control(preferences::MENU_ART).is_some());
    assert!(d.control(preferences::DETAIL_SHADOWS).is_none());
    assert!(d.control(preferences::TFL_SOUND_RULES).is_none());
    assert!(d.control(preferences::TFL_STATUS_BAR).is_none());
    assert!(d.control(preferences::TFL_SELECTION).is_none());
    assert!(d.control(preferences::TFL_SMOOTHING).is_none());
    assert!(d.control(preferences::TFL_HOVER_FRAMES).is_none());
    assert!(d.control(preferences::TFL_SPRITE_INTERP).is_none());
    assert!(!d.control(preferences::RESTART_NOTE).unwrap().item.visible());

    click_control(&mut fe, &screen, size, preferences::FULLSCREEN, &mut now_ms);
    click_control(
        &mut fe,
        &screen,
        size,
        preferences::DETAIL_TEXTURES,
        &mut now_ms,
    );
    click_control(&mut fe, &screen, size, preferences::HD_SPRITES, &mut now_ms);
    click_control(&mut fe, &screen, size, preferences::VSYNC, &mut now_ms);
    click_control(&mut fe, &screen, size, preferences::WATER, &mut now_ms);
    click_control(&mut fe, &screen, size, preferences::MENU_ART, &mut now_ms);

    let d = fe.stack().find(preferences::PREF).expect("pref dialog");
    assert!(d.control(preferences::RESTART_NOTE).unwrap().item.visible());

    let actions = click_control(&mut fe, &screen, size, preferences::OK, &mut now_ms);
    let [Action::SavePreferences(saved)] = actions.as_slice() else {
        panic!("expected SavePreferences, got {actions:?}");
    };
    assert_eq!(saved.preset(), PreferencesPreset::Custom);
    assert!(!saved.fullscreen);
    assert!(saved.detail_textures);
    assert!(saved.hd_sprites);
    assert!(saved.vsync);
    assert_eq!(saved.enhanced_water, EnhancedWaterPref::AllMaps);
    assert_eq!(saved.menu_art, MenuArtPref::Stock);

    click_control(&mut fe, &screen, size, preferences::DEFAULTS, &mut now_ms);
    let actions = click_control(&mut fe, &screen, size, preferences::OK, &mut now_ms);
    let [Action::SavePreferences(reset)] = actions.as_slice() else {
        panic!("expected SavePreferences after Defaults, got {actions:?}");
    };
    assert_eq!(**reset, PreferencesState::default());

    let actions = click_control(&mut fe, &screen, size, preferences::CANCEL, &mut now_ms);
    assert_eq!(actions, vec![Action::CancelPreferences]);
}

#[test]
fn preferences_dialog_tfl_shows_tfl_and_hides_myth2_only() {
    let mut res = Resources::from_source(|_, _| None);
    let mut stack = DialogStack::new();
    let initial = PreferencesState::default();
    let _open = preferences::open_modal(&initial, true, &mut res, &mut stack).expect("open tfl");
    let d = stack.find(preferences::PREF).expect("tfl pref dialog");
    assert!(d.control(preferences::DETAIL_SHADOWS).is_some());
    assert!(d.control(preferences::TFL_SOUND_RULES).is_some());
    assert!(d.control(preferences::TFL_STATUS_BAR).is_some());
    assert!(d.control(preferences::TFL_SELECTION).is_some());
    assert!(d.control(preferences::TFL_SMOOTHING).is_some());
    assert!(d.control(preferences::TFL_HOVER_FRAMES).is_some());
    assert!(d.control(preferences::TFL_SPRITE_INTERP).is_some());
    assert!(d.control(preferences::DETAIL_TEXTURES).is_none());
    assert!(d.control(preferences::HD_SPRITES).is_none());
    assert!(d.control(preferences::MENU_ART).is_none());
}

fn click_in_dialog(
    fe: &mut EngineDialogs,
    screen: &Screen<'_>,
    size: (u32, u32),
    dialog_id: mandrake_common::FourCC,
    id: i16,
    now_ms: &mut u64,
) -> Vec<Action> {
    let dialog = fe.stack().find(dialog_id).expect("dialog open");
    let bounds = dialog.bounds();
    let r = dialog.control(id).expect("control").item.rect;
    let x = bounds.left + (r.left + r.right) / 2;
    let y = bounds.top + (r.top + r.bottom) / 2;
    click_point(fe, screen, size, x, y, now_ms)
}

fn click_point(
    fe: &mut EngineDialogs,
    screen: &Screen<'_>,
    size: (u32, u32),
    x: i32,
    y: i32,
    now_ms: &mut u64,
) -> Vec<Action> {
    let events = [UiEvent::PointerMoved { x, y }, DOWN, UP];
    *now_ms += 34;
    let mut out = fe.frame(screen, &frame_input(*now_ms, size, &events));
    for _ in 0..4 {
        *now_ms += 34;
        let next = fe.frame(screen, &frame_input(*now_ms, size, &[]));
        out.actions.extend(next.actions);
    }
    out.actions
}

fn send_events(
    fe: &mut EngineDialogs,
    screen: &Screen<'_>,
    size: (u32, u32),
    events: &[UiEvent],
    now_ms: &mut u64,
) -> Vec<Action> {
    *now_ms += 34;
    let mut out = fe.frame(screen, &frame_input(*now_ms, size, events));
    for _ in 0..2 {
        *now_ms += 34;
        let next = fe.frame(screen, &frame_input(*now_ms, size, &[]));
        out.actions.extend(next.actions);
    }
    out.actions
}

#[test]
fn controls_dialog_rebind_unbind_escape_presets_and_options() {
    let res = Resources::from_source(|_, _| None);
    let mut fe = EngineDialogs::with_resources(res);
    let initial = PreferencesState::default();
    let screen = Screen::Preferences(&initial);
    let size = (640, 480);
    let mut now_ms = 0;

    fe.frame(&screen, &frame_input(now_ms, size, &[]));
    let pref = fe.stack().find(preferences::PREF).expect("pref open");
    assert!(pref.control(preferences::CONTROLS).unwrap().item.enabled());

    click_control(&mut fe, &screen, size, preferences::CONTROLS, &mut now_ms);
    let key_dlg = fe
        .stack()
        .find(controls::KEY_DIALOG)
        .expect("controls modal open");
    assert!(
        key_dlg
            .control(controls::REVERSE_AXIS)
            .unwrap()
            .item
            .enabled()
    );
    for id in [
        controls::TOP_CORNERS_ROTATE,
        controls::BOTTOM_CORNERS_ORBIT,
        controls::USE_CONTROL_BAR_INV,
        controls::RIGHT_CLICK_THROUGH_UI,
        controls::TILDE_IGNORES_INV,
        controls::SYS_KEY_LAYOUT,
        controls::ALT_UNIT_SELECTION,
    ] {
        assert!(!key_dlg.control(id).unwrap().item.enabled(), "item {id}");
    }

    let (row0_x, row0_y) = {
        let b = key_dlg.bounds();
        let r = key_dlg.control(controls::LEFT_LIST).unwrap().item.rect;
        (b.left + r.left + 80, b.top + r.top + 8)
    };
    click_point(&mut fe, &screen, size, row0_x, row0_y, &mut now_ms);
    send_events(
        &mut fe,
        &screen,
        size,
        &[UiEvent::RawKey {
            code: 0x26, // I
            pressed: true,
        }],
        &mut now_ms,
    );

    click_point(&mut fe, &screen, size, row0_x, row0_y + 18, &mut now_ms);
    send_events(
        &mut fe,
        &screen,
        size,
        &[UiEvent::Key {
            key: UiKey::Backspace,
            pressed: true,
            repeat: false,
            shift: false,
            alt: false,
        }],
        &mut now_ms,
    );

    click_point(&mut fe, &screen, size, row0_x, row0_y + 36, &mut now_ms);
    send_events(
        &mut fe,
        &screen,
        size,
        &[UiEvent::RawKey {
            code: 0x00, // Escape cancels capture without closing modal
            pressed: true,
        }],
        &mut now_ms,
    );
    assert!(fe.stack().find(controls::KEY_DIALOG).is_some());

    click_in_dialog(
        &mut fe,
        &screen,
        size,
        controls::KEY_DIALOG,
        controls::ENABLE_MOUSE_MOVEMENT,
        &mut now_ms,
    );
    let key_dlg = fe.stack().find(controls::KEY_DIALOG).expect("still open");
    assert!(
        !key_dlg
            .control(controls::REVERSE_AXIS)
            .unwrap()
            .item
            .enabled()
    );

    let (rc_x, rc_y) = {
        let b = key_dlg.bounds();
        let r = key_dlg.control(controls::RIGHT_CLICK).unwrap().item.rect;
        (b.left + r.right - 8, b.top + r.top + 4)
    };
    click_point(&mut fe, &screen, size, rc_x, rc_y, &mut now_ms);

    let actions = click_in_dialog(
        &mut fe,
        &screen,
        size,
        controls::KEY_DIALOG,
        controls::OK,
        &mut now_ms,
    );
    let [Action::SaveControls(saved)] = actions.as_slice() else {
        panic!("expected SaveControls, got {actions:?}");
    };
    assert_eq!(saved.bindings[0].as_deref(), Some("I"));
    assert_eq!(saved.bindings[1], None);
    assert_eq!(saved.bindings[2].as_deref(), Some("Z"));
    assert!(!saved.enable_mouse_movement);
    assert_eq!(saved.right_click, RightClickPref::AttackGround);
    assert!(fe.stack().find(controls::KEY_DIALOG).is_none());
    assert!(fe.stack().find(preferences::PREF).is_some());

    click_control(&mut fe, &screen, size, preferences::CONTROLS, &mut now_ms);
    let key_dlg = fe.stack().find(controls::KEY_DIALOG).expect("reopened");
    let (set_x, set_y) = {
        let b = key_dlg.bounds();
        let r = key_dlg.control(controls::CURRENT_SET).unwrap().item.rect;
        (b.left + r.right - 8, b.top + r.top + 4)
    };
    click_point(&mut fe, &screen, size, set_x, set_y, &mut now_ms);
    let actions = click_in_dialog(
        &mut fe,
        &screen,
        size,
        controls::KEY_DIALOG,
        controls::OK,
        &mut now_ms,
    );
    let [Action::SaveControls(left_handed)] = actions.as_slice() else {
        panic!("expected SaveControls, got {actions:?}");
    };
    assert_eq!(left_handed.preset, ControlsPresetPref::LeftHanded);
    assert_eq!(left_handed.bindings[0].as_deref(), Some("Keypad 8"));
    assert_eq!(left_handed.mouse_wheel, MouseWheelPref::Zoom);
    assert_eq!(left_handed.caps_lock, CapsLockPref::SelectionBoxes);
    assert_eq!(
        left_handed.horiz_mouse_movement,
        HorizMouseMovementPref::Move
    );

    click_control(&mut fe, &screen, size, preferences::CONTROLS, &mut now_ms);
    let actions = click_in_dialog(
        &mut fe,
        &screen,
        size,
        controls::KEY_DIALOG,
        controls::CANCEL,
        &mut now_ms,
    );
    assert!(actions.is_empty());
    assert!(fe.stack().find(controls::KEY_DIALOG).is_none());
}
