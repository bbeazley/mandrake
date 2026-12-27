use super::*;

#[test]
fn a_cursor_leaving_the_window_goes_back_on_the_nearest_edge() {
    let size = (1920, 1080);
    assert_eq!(
        confined_cursor_target((3.0, 500.0), size),
        Some((0.0, 500.0))
    );
    assert_eq!(
        confined_cursor_target((-40.0, 500.0), size),
        Some((0.0, 500.0))
    );
    assert_eq!(
        confined_cursor_target((1917.0, 20.0), size),
        Some((1919.0, 20.0))
    );
    assert_eq!(
        confined_cursor_target((900.0, 1.0), size),
        Some((900.0, 0.0))
    );
    assert_eq!(
        confined_cursor_target((900.0, 1200.0), size),
        Some((900.0, 1079.0))
    );
    assert_eq!(confined_cursor_target((10.0, 10.0), (0, 0)), None);
}

#[test]
fn system_keyboard_layout_switches_between_logical_and_physical_keys() {
    let key_of = |ch: &str, physical: KeyCode, system: bool| {
        myth_key_with_layout(
            &Key::Character(ch.into()),
            KeyLocation::Standard,
            Some(physical),
            system,
        )
    };
    let named = |name: &str| MythKey::from_name(name);

    assert_eq!(key_of("a", KeyCode::KeyQ, true), named("A"));
    assert_eq!(key_of("a", KeyCode::KeyQ, false), named("Q"));
    assert_eq!(key_of("z", KeyCode::KeyW, true), named("Z"));
    assert_eq!(key_of("z", KeyCode::KeyW, false), named("W"));
    assert_eq!(key_of("q", KeyCode::KeyA, true), named("Q"));
    assert_eq!(key_of("q", KeyCode::KeyA, false), named("A"));
    assert_eq!(key_of("w", KeyCode::KeyZ, true), named("W"));
    assert_eq!(key_of("w", KeyCode::KeyZ, false), named("Z"));

    assert_eq!(key_of("z", KeyCode::KeyY, true), named("Z"));
    assert_eq!(key_of("z", KeyCode::KeyY, false), named("Y"));
    assert_eq!(key_of("y", KeyCode::KeyZ, true), named("Y"));
    assert_eq!(key_of("y", KeyCode::KeyZ, false), named("Z"));

    assert_eq!(key_of("C", KeyCode::KeyC, true), named("C"));
    assert_eq!(key_of("+", KeyCode::Equal, true), named("Plus"));
    assert_eq!(key_of("~", KeyCode::Backquote, true), named("Backquote"));

    assert_eq!(key_of("é", KeyCode::Digit2, true), named("2"));
    assert_eq!(key_of("!", KeyCode::Digit1, true), named("1"));
    // AZERTY's number row: `"`, `'`, `-` and `_` are its 3, 4, 6 and 8, not Quote or Minus.
    assert_eq!(key_of("\"", KeyCode::Digit3, true), named("3"));
    assert_eq!(key_of("'", KeyCode::Digit4, true), named("4"));
    assert_eq!(key_of("-", KeyCode::Digit6, true), named("6"));
    assert_eq!(key_of("_", KeyCode::Digit8, true), named("8"));
    assert_eq!(key_of("'", KeyCode::Quote, true), named("Quote"));
    assert_eq!(key_of("-", KeyCode::Minus, true), named("Minus"));

    assert_eq!(
        myth_key_with_layout(
            &Key::Character("0".into()),
            KeyLocation::Numpad,
            Some(KeyCode::Numpad0),
            true,
        ),
        named("Keypad 0")
    );
    assert_eq!(
        myth_key_with_layout(
            &Key::Named(NamedKey::Insert),
            KeyLocation::Numpad,
            Some(KeyCode::Numpad0),
            true,
        ),
        named("Keypad 0")
    );
    assert_eq!(
        myth_key_with_layout(
            &Key::Named(NamedKey::Escape),
            KeyLocation::Standard,
            None,
            true,
        ),
        named("Escape")
    );
}

#[test]
fn pixel_wheel_accumulates_before_emitting_a_notch() {
    let mut wheel = WheelNotches::default();
    let px = |y| MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, y));
    assert_eq!(wheel.push(px(15.0)), 0);
    assert_eq!(wheel.push(px(15.0)), 0);
    assert_eq!(wheel.push(px(15.0)), 1);
    assert_eq!(wheel.push(px(-10.0)), 0);
    assert_eq!(wheel.push(px(-30.0)), -1);
    assert_eq!(wheel.push(MouseScrollDelta::LineDelta(0.0, 2.0)), 1);
    assert_eq!(wheel.push(MouseScrollDelta::LineDelta(0.0, -2.0)), -1);
}

#[test]
fn binding_modifiers_maps_super_to_alt() {
    let mods = binding_modifiers(ModifiersState::SUPER);
    assert!(mods.alt && !mods.ctrl && !mods.shift);
}

fn test_client_app() -> ClientApp {
    let cell_width: u16 = 16;
    let cell_height: u16 = 16;
    let total_cells = u32::from(cell_width) * u32::from(cell_height);
    let mesh_tag = mandrake_tag::MeshTag {
        mesh_id: mandrake_common::FourCC::new(*b"test"),
        landscape_tag: mandrake_common::FourCC::new(*b"lnds"),
        media_tag: mandrake_common::FourCC::new(*b"medi"),
        submesh_w: 1,
        submesh_h: 1,
        cell_width,
        cell_height,
        total_cells,
        mesh_offset: 0,
        mesh_size: 0,
        cells: vec![
            mandrake_tag::Myth2Cell {
                physical_height: 0,
                normal: 0,
                flags: 0,
                first_object_index: -1,
                media_height: 0,
                model_index: -1,
            };
            total_cells as usize
        ],
        palette_count: 0,
        palette_offset: 0,
        marker_count: 0,
        marker_offset: 0,
        palettes: Vec::new(),
        markers: Vec::new(),
        string_list_tag: None,
        overhead_tag: None,
        pregame_story_tag: None,
        postgame_tag: None,
        next_mesh_id: None,
        landscape_shading: mandrake_tag::LandscapeShading::default(),
        reverb: None,
    };
    let archive = mandrake_tag::TagArchive::from_monolith_tags("test", Vec::new()).unwrap();
    let sim = mandrake_sim::Simulation::new(0);
    let camera = mandrake_view::camera::Camera::default();
    let controls = crate::controls::Controls::default();
    let observer_constants =
        mandrake_view::camera::myth_observer::ObserverPhysicsConstants::default();
    ClientApp::new(
        mesh_tag,
        mandrake_tag::MeshConnectorList::default(),
        "test".to_string(),
        None,
        archive,
        None,
        sim,
        None,
        1280,
        720,
        camera,
        None,
        crate::scenery::SceneryObjects::default(),
        controls,
        observer_constants,
        None,
    )
}

fn key_event(app: &mut ClientApp, code: KeyCode, state: ElementState, repeat: bool) {
    let key = myth_key(code).expect("test keycode maps to MythKey");
    app.key_event_myth(key, state, repeat);
}

fn press_freecam_shortcut(app: &mut ClientApp, with_shift: bool) {
    key_event(app, KeyCode::ControlLeft, ElementState::Pressed, false);
    key_event(app, KeyCode::AltLeft, ElementState::Pressed, false);
    if with_shift {
        key_event(app, KeyCode::ShiftLeft, ElementState::Pressed, false);
    }
    key_event(app, KeyCode::Backquote, ElementState::Pressed, false);
    key_event(app, KeyCode::Backquote, ElementState::Released, false);
    if with_shift {
        key_event(app, KeyCode::ShiftLeft, ElementState::Released, false);
    }
    key_event(app, KeyCode::AltLeft, ElementState::Released, false);
    key_event(app, KeyCode::ControlLeft, ElementState::Released, false);
}

#[test]
fn freecam_toggle_shortcuts_preserve_selection() {
    let mut app = test_client_app();
    app.set_selection(vec![42]);
    assert!(!app.freecam.active);

    key_event(&mut app, KeyCode::ControlLeft, ElementState::Pressed, false);
    key_event(&mut app, KeyCode::AltLeft, ElementState::Pressed, false);
    key_event(&mut app, KeyCode::Backquote, ElementState::Pressed, false);
    assert!(app.freecam.active);
    key_event(&mut app, KeyCode::Backquote, ElementState::Pressed, true);
    assert!(app.freecam.active, "key repeat must not toggle back off");
    key_event(&mut app, KeyCode::Backquote, ElementState::Released, false);
    key_event(&mut app, KeyCode::AltLeft, ElementState::Released, false);
    key_event(
        &mut app,
        KeyCode::ControlLeft,
        ElementState::Released,
        false,
    );
    assert_eq!(
        app.selected_unit_ids,
        vec![42],
        "freecam shortcut must not clear unit selection"
    );

    press_freecam_shortcut(&mut app, true);
    assert!(!app.freecam.active);
    assert_eq!(app.selected_unit_ids, vec![42]);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn freecam_allowed_in_solo_replay_coop_and_blocked_in_competitive_net() {
    let mut app = test_client_app();
    assert!(app.freecam_allowed());

    app.sim.engine.mode = 0;
    app.sim.engine.game_options &= !mandrake_common::game_options::COOPERATIVE;
    assert!(app.freecam_allowed(), "replays allow freecam");

    let player = mandrake_net::player_data::JoinRequest {
        name: b"Tester".to_vec(),
        password: Vec::new(),
        player: mandrake_net::player_data::PlayerData::new(b"Tester", b"Team", [0; 8]),
    };
    let description = mandrake_session::net::host_description(
        &mandrake_session::Text(b"Test".to_vec()),
        &mandrake_session::Text(Vec::new()),
        0,
    );
    let options = mandrake_net::endpoint::HostOptions {
        player,
        password: Vec::new(),
        description,
    };
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
    let endpoint = mandrake_net::endpoint::Endpoint::host_at(addr, options, 0).unwrap();
    app.net = Some(crate::net_game::NetPlay::new(
        endpoint,
        std::time::Instant::now(),
        false,
    ));
    app.sim.engine.game_options &= !mandrake_common::game_options::COOPERATIVE;
    assert!(!app.freecam_allowed());
    press_freecam_shortcut(&mut app, false);
    assert!(
        !app.freecam.active,
        "competitive network games must block freecam"
    );

    app.sim.engine.game_options |= mandrake_common::game_options::COOPERATIVE;
    assert!(app.freecam_allowed());
    press_freecam_shortcut(&mut app, false);
    assert!(app.freecam.active, "coop network games allow freecam");
}

#[test]
fn freecam_saves_and_restores_normal_and_freecam_positions() {
    let mut app = test_client_app();
    app.observer.set_zoom(-1.0);
    app.place_camera_at_observer();
    let normal_observer = app.observer.clone();
    let eye_before = app.camera.eye_position();
    let yaw_before = app.camera.yaw;
    let pitch_before = app.camera.pitch;

    press_freecam_shortcut(&mut app, false);
    assert!(app.freecam.active);
    let eye_after = app.camera.eye_position();
    for i in 0..3 {
        assert!((eye_after[i] - eye_before[i]).abs() < 1e-4);
    }
    assert!((app.camera.yaw - yaw_before).abs() < 1e-5);
    assert!((app.camera.pitch - pitch_before).abs() < 1e-5);

    app.on_mouse_motion(1.0, 1.0);
    app.on_mouse_motion(20.0, -30.0);
    key_event(&mut app, KeyCode::KeyW, ElementState::Pressed, false);
    key_event(&mut app, KeyCode::KeyE, ElementState::Pressed, false);
    for _ in 0..10 {
        app.step_observer(true);
    }
    key_event(&mut app, KeyCode::KeyW, ElementState::Released, false);
    key_event(&mut app, KeyCode::KeyE, ElementState::Released, false);
    let freecam_observer = app.observer.clone();
    assert_ne!(freecam_observer.origin, normal_observer.origin);

    app.set_observer_location((1024, 1024));
    assert_eq!(app.observer.origin, freecam_observer.origin);
    app.set_selection(vec![42]);
    app.center_selection(false);
    assert_eq!(app.observer.origin, freecam_observer.origin);
    app.dispatch_press(ControlAction::ZoomOut, true);
    assert_eq!(app.observer.zoom, freecam_observer.zoom);

    press_freecam_shortcut(&mut app, false);
    assert!(!app.freecam.active);
    assert_eq!(app.observer, normal_observer);

    press_freecam_shortcut(&mut app, false);
    assert!(app.freecam.active);
    assert_eq!(app.observer, freecam_observer);
}

#[test]
fn freecam_mouse_motion_discards_first_delta_and_respects_capture_guards() {
    let mut app = test_client_app();
    app.controls.options.confine_cursor = true;
    press_freecam_shortcut(&mut app, false);
    assert!(app.freecam_mouse_captured());
    assert!(app.freecam.cursor_captured);
    assert!(
        !app.keep_cursor_in_window(),
        "cursor confinement must bail out while freecam captures the mouse"
    );

    let yaw0 = app.observer.yaw;
    let elev0 = app.observer.base_elevation;
    app.on_mouse_motion(50.0, 25.0);
    assert_eq!(app.observer.yaw, yaw0, "first delta after capture ignored");
    assert_eq!(app.observer.base_elevation, elev0);

    app.on_mouse_motion(10.0, -5.0);
    assert!(
        (app.observer.yaw
            - (yaw0 - 10.0 * mandrake_view::camera::FREECAM_MOUSE_SENSITIVITY)
                .rem_euclid(core::f32::consts::TAU))
        .abs()
            < 1e-5
    );
    assert!(
        (app.observer.base_elevation
            - (elev0 - 5.0 * mandrake_view::camera::FREECAM_MOUSE_SENSITIVITY))
            .abs()
            < 1e-5
    );

    let yaw1 = app.observer.yaw;
    app.set_paused(true);
    assert!(!app.freecam.cursor_captured);
    app.on_mouse_motion(30.0, 10.0);
    assert_eq!(app.observer.yaw, yaw1, "paused blocks mouse look");
    app.set_paused(false);
    assert!(app.freecam.cursor_captured);
    app.on_mouse_motion(99.0, 99.0);
    assert_eq!(app.observer.yaw, yaw1, "first delta after resume ignored");

    app.window_event(WindowEvent::Focused(false));
    assert!(!app.freecam.cursor_captured);
    app.on_mouse_motion(20.0, 0.0);
    assert_eq!(app.observer.yaw, yaw1, "unfocused blocks mouse look");
    app.window_event(WindowEvent::Focused(true));
    assert!(app.freecam.cursor_captured);

    app.set_dialog_has_input(true);
    assert!(!app.freecam.cursor_captured);
    app.on_mouse_motion(20.0, 0.0);
    assert_eq!(app.observer.yaw, yaw1, "dialog blocks mouse look");
    app.set_dialog_has_input(false);
    assert!(app.freecam.cursor_captured);
}

#[test]
fn freecam_flight_and_render_camera_interpolation() {
    let mut app = test_client_app();
    press_freecam_shortcut(&mut app, false);
    app.observer.yaw = 0.0;
    app.observer.base_elevation = 0.0;
    app.observer.origin = [0.0, 10.0, 0.0];
    app.freecam.prev_eye = app.observer.origin;

    key_event(&mut app, KeyCode::KeyW, ElementState::Pressed, false);
    key_event(&mut app, KeyCode::KeyE, ElementState::Pressed, false);
    key_event(&mut app, KeyCode::ShiftLeft, ElementState::Pressed, false);
    for _ in 0..5 {
        app.freecam.prev_eye = app.observer.origin;
        app.step_observer(true);
    }
    let prev = app.freecam.prev_eye;
    let curr = app.observer.origin;
    assert!(curr[2] < prev[2], "W moves forward along -Z at yaw 0");
    assert!(curr[1] > prev[1], "E moves upward along +Y");

    let tick_interval = 1.0 / 30.0;
    app.physics_accumulator = tick_interval * 0.5;
    app.update_render_camera(tick_interval);
    let rendered_eye = app.render_camera.eye_position();
    for i in 0..3 {
        let expected = (prev[i] + curr[i]) * 0.5;
        assert!(
            (rendered_eye[i] - expected).abs() < 1e-4,
            "axis {i}: got {} != {expected}",
            rendered_eye[i]
        );
    }
}

fn minimap_test_app() -> (ClientApp, (i32, i32), (i32, i32)) {
    let mut app = test_client_app();
    app.sim.engine.mode = 1;
    app.sim.engine.local_player = 0;
    app.sim
        .engine
        .players
        .players
        .push(mandrake_sim::players::Player {
            flags: 0,
            field_09: 0,
            team: 0,
            field_0b: 0,
            id: 0,
        });
    app.sim
        .engine
        .players
        .teams
        .push(mandrake_sim::players::Team {
            flags: 0,
            players: 1,
            player: 0,
        });
    app.sim.engine.mesh_cells = (16, 16);
    app.sim.engine.cells = mandrake_sim::passability::MeshCells::from_mesh(&app.mesh_tag).into();
    app.sim.engine.monster_definitions.push(
        mandrake_sim::engine_rng::MonsterDefinition::from_bytes(
            mandrake_common::FourCC(*b"test"),
            &[0u8; 0x300],
        )
        .expect("synthetic monster def"),
    );
    app.sim
        .engine
        .monsters
        .push(mandrake_sim::engine_rng::EngineMonster {
            index: 0,
            identifier: 42,
            first_draw: 0,
            definition: 0,
            object: mandrake_sim::engine_rng::EngineObject::new(
                0,
                mandrake_common::FourCC(*b"test"),
            ),
            mode: 1,
            anim_state: 0x1a,
            speed: 0,
            position: (0, 0),
            flags: 0,
            flags_8: 0,
            ambient: None,
            unmodelled: None,
            mirrored: false,
            team: 0,
            owner: 0,
            facing: 0,
            impassable: 0,
            neighbours: 0,
            formation: Default::default(),
            cell_link: 0,
            flying_height: 0,
        });
    app.hud = Some(crate::hud::tests::synthetic_hud(1280, 720));
    let tables = [
        crate::minimap::BlipTable {
            shading: vec![0; 256],
            index: [0xff; 20],
        },
        crate::minimap::BlipTable {
            shading: vec![0; 256],
            index: [0xff; 20],
        },
    ];
    let mut overhead = crate::minimap::OverheadMap::from_map(
        vec![1; 100 * 100],
        100,
        100,
        tables,
        (16, 16),
        0,
        (1280, 720),
        false,
    );
    overhead.state = crate::minimap::MapState::Shown;
    overhead.rect = [20, 1100, 120, 1200];
    overhead.overlay.fill(1);
    let origin = world_frame(app.ui.logical.0, app.ui.logical.1).1;
    let click_frame = (1150, 70);
    let click_logical = (click_frame.0 + origin.0, click_frame.1 + origin.1);
    let expected_world = overhead
        .order_point(click_frame.0, click_frame.1)
        .expect("minimap test pixel is active");
    let start = crate::world_view::MinimapStart {
        mesh_cells: (16, 16),
        team_colors: Vec::new(),
        team_mode: false,
        view: crate::world_view::MinimapView {
            visibility: Vec::new(),
            rules: crate::minimap::BlipRules {
                mode: 1,
                game_type: 0,
                game_options: 0,
                local_team: 0,
                local_player: 0,
                local_team_eliminated: false,
                team_mode: false,
                solo_replay: false,
                allied_selectable: false,
                alliances: Default::default(),
            },
            local_team: 0,
            game_options: 0,
        },
    };
    let mut mm =
        crate::minimap::Minimap::from_rgba(&vec![0xff; 8 * 8 * 4], 8, 8, 0, &start, (1280, 720))
            .expect("synthetic minimap");
    mm.map = overhead;
    app.minimap = Some(mm);
    app.set_selection(vec![42]);
    app.current_cursor_pos = (click_logical.0 as f32, click_logical.1 as f32);
    (app, click_logical, expected_world)
}

fn mouse_event(app: &mut ClientApp, button: MouseButton, state: ElementState) {
    #[allow(deprecated)]
    app.window_event(WindowEvent::MouseInput {
        device_id: winit::event::DeviceId::dummy(),
        state,
        button,
    });
}

#[test]
fn attack_ground_left_click_on_minimap_orders_minimap_point_without_moving_camera() {
    let (mut app, _, expected_world) = minimap_test_app();
    app.hud.as_mut().unwrap().attack_ground_mode();
    let observer_before = app.observer.origin;

    mouse_event(&mut app, MouseButton::Left, ElementState::Pressed);
    assert_eq!(app.observer.origin, observer_before);
    assert_eq!(app.minimap_click_location, Some(expected_world));

    let action = app.poll_action();
    app.step_selection(action);
    assert_eq!(app.minimap_click_location, None);
    assert!(app.sim.local_commands.iter().any(|cmd| matches!(
        cmd,
        mandrake_sim::QueuedCommand::AttackLocation(loc)
            if (loc.point.0, loc.point.1) == expected_world && loc.unit_ids == vec![42]
    )));
}

#[test]
fn right_click_attack_ground_on_minimap_not_blocked_and_orders_same_tick() {
    let (mut app, _, expected_world) = minimap_test_app();
    app.controls.options.right_click_through_ui = false;
    app.controls.options.right_click = controls::RightClick::AttackGround;
    app.selection_machine.right_click = selection_input::RightClickMode::AttackGround;

    mouse_event(&mut app, MouseButton::Right, ElementState::Pressed);
    assert!(app.mouse_right_down);
    assert_eq!(app.minimap_click_location, Some(expected_world));

    let action = app.poll_action();
    app.step_selection(action);
    assert_eq!(
        app.selection_mode(),
        command_bar::SELECTION_MODE_ATTACK_GROUND
    );
    assert!(app.sim.local_commands.iter().any(|cmd| matches!(
        cmd,
        mandrake_sim::QueuedCommand::AttackLocation(loc)
            if (loc.point.0, loc.point.1) == expected_world && loc.unit_ids == vec![42]
    )));
}

#[test]
fn right_click_gesture_move_on_minimap_orders_move_at_minimap_point_on_release() {
    let (mut app, _, expected_world) = minimap_test_app();
    app.controls.options.right_click_through_ui = false;
    app.controls.options.right_click = controls::RightClick::GestureMove;
    app.selection_machine.right_click = selection_input::RightClickMode::GestureMove;

    mouse_event(&mut app, MouseButton::Right, ElementState::Pressed);
    assert!(app.mouse_right_down);
    assert_eq!(app.minimap_click_location, Some(expected_world));

    let action = app.poll_action();
    app.step_selection(action);
    assert_eq!(
        app.selection_machine.press_pick(),
        selection_input::PressPick::Ground(expected_world)
    );
    assert_eq!(app.minimap_click_location, None);

    mouse_event(&mut app, MouseButton::Right, ElementState::Released);
    let action = app.poll_action();
    app.step_selection(action);
    assert!(app.walking_orders.contains(&42));
    assert!(app.sim.local_commands.iter().any(|cmd| matches!(
        cmd,
        mandrake_sim::QueuedCommand::Movement(m)
            | mandrake_sim::QueuedCommand::MatchedMovement(m, _)
            if m.points == vec![expected_world] && m.unit_ids == vec![42]
    )));
}

#[test]
fn option_left_click_on_minimap_sets_order_point_instead_of_moving_camera() {
    let (mut app, _, expected_world) = minimap_test_app();
    let observer_before = app.observer.origin;
    app.held_keys.press(MythKey::OPTION);

    mouse_event(&mut app, MouseButton::Left, ElementState::Pressed);
    assert_eq!(app.observer.origin, observer_before);
    assert_eq!(app.minimap_click_location, Some(expected_world));
    assert!(app.mouse_left_down);
}

#[test]
fn fast_press_and_release_preserves_minimap_click_location_until_step_selection() {
    let (mut app, _, expected_world) = minimap_test_app();
    app.hud.as_mut().unwrap().attack_ground_mode();

    mouse_event(&mut app, MouseButton::Left, ElementState::Pressed);
    mouse_event(&mut app, MouseButton::Left, ElementState::Released);
    assert_eq!(app.minimap_click_location, Some(expected_world));

    let action = app.poll_action();
    app.step_selection(action);
    assert_eq!(app.minimap_click_location, None);
    assert!(app.sim.local_commands.iter().any(|cmd| matches!(
        cmd,
        mandrake_sim::QueuedCommand::AttackLocation(loc)
            if (loc.point.0, loc.point.1) == expected_world
    )));
}

#[test]
fn normal_left_click_on_minimap_moves_camera_and_does_not_set_order_point() {
    let (mut app, _, _) = minimap_test_app();
    let observer_before = app.observer.origin;

    mouse_event(&mut app, MouseButton::Left, ElementState::Pressed);
    assert_ne!(app.observer.origin, observer_before);
    assert_eq!(app.minimap_click_location, None);
    assert!(!app.mouse_left_down);
}

#[test]
fn winit_alt_and_super_map_distinctly_to_option_and_alt_command() {
    assert_eq!(
        alt_and_super_myth_keys_for_os(true),
        (MythKey::OPTION, MythKey::ALT_COMMAND)
    );
    assert_eq!(
        alt_and_super_myth_keys_for_os(false),
        (MythKey::ALT_COMMAND, MythKey::OPTION)
    );
    assert_eq!(
        named_myth_key_for_os(NamedKey::Alt, true),
        Some(MythKey::OPTION)
    );
    assert_eq!(
        named_myth_key_for_os(NamedKey::Super, true),
        Some(MythKey::ALT_COMMAND)
    );
    assert_eq!(
        named_myth_key_for_os(NamedKey::Meta, true),
        Some(MythKey::ALT_COMMAND)
    );
    assert_eq!(
        named_myth_key_for_os(NamedKey::Alt, false),
        Some(MythKey::ALT_COMMAND)
    );
    assert_eq!(
        named_myth_key_for_os(NamedKey::Super, false),
        Some(MythKey::OPTION)
    );
    assert_eq!(
        named_myth_key_for_os(NamedKey::Meta, false),
        Some(MythKey::OPTION)
    );

    let alt = myth_key(KeyCode::AltLeft).expect("AltLeft maps");
    let sup = myth_key(KeyCode::SuperLeft).expect("SuperLeft maps");
    assert_ne!(alt, sup);
    assert!(
        (alt == MythKey::OPTION && sup == MythKey::ALT_COMMAND)
            || (alt == MythKey::ALT_COMMAND && sup == MythKey::OPTION)
    );
    assert_eq!(
        myth_key_with_layout(
            &Key::Named(if cfg!(target_os = "macos") {
                NamedKey::Alt
            } else {
                NamedKey::Super
            }),
            KeyLocation::Standard,
            None,
            true,
        ),
        Some(MythKey::OPTION)
    );
}

#[test]
fn modern_mouse_option_left_click_on_minimap_pans_camera_instead_of_ordering() {
    let (mut app, _, _) = minimap_test_app();
    app.controls.options.modern_mouse_controls = true;
    app.selection_machine.modern_mouse_controls = true;
    let observer_before = app.observer.origin;
    app.held_keys.press(MythKey::OPTION);

    mouse_event(&mut app, MouseButton::Left, ElementState::Pressed);
    assert_ne!(app.observer.origin, observer_before);
    assert_eq!(app.minimap_click_location, None);
    assert!(!app.minimap_order_drag);
    assert!(!app.mouse_left_down);
}

#[test]
fn shift_right_click_on_unzoomed_minimap_queues_waypoint_and_zoomed_resets_zoom() {
    let (mut app, _, expected_world) = minimap_test_app();
    app.controls.options.right_click = controls::RightClick::GestureMove;
    app.selection_machine.right_click = selection_input::RightClickMode::GestureMove;
    app.held_keys.press(MythKey::SHIFT);

    mouse_event(&mut app, MouseButton::Right, ElementState::Pressed);
    assert!(
        app.mouse_right_down,
        "unzoomed minimap must not swallow Shift+Right-Click as reset_zoom"
    );
    assert_eq!(app.minimap_click_location, Some(expected_world));
    let action = app.poll_action();
    app.step_selection(action);
    mouse_event(&mut app, MouseButton::Right, ElementState::Released);
    let action = app.poll_action();
    app.step_selection(action);
    assert_eq!(app.sim.local_waypoints, vec![expected_world]);

    let origin = world_frame(app.ui.logical.0, app.ui.logical.1).1;
    {
        let mm = app.minimap.as_mut().unwrap();
        mm.map.update_with(
            1,
            1,
            (1280, 720),
            crate::minimap::MapSight {
                center: (8, 8),
                explored: &|_, _| true,
            },
            |_| {},
        );
        let rect = mm.map.rect;
        let fx = (rect[1] + rect[3]) / 2;
        let fy = (rect[0] + rect[2]) / 2;
        assert!(mm.map.begin_resize(fx, fy));
        mm.map.resize_drag(fy + 80);
        mm.map.release();
    }
    let zoomed_rect = app.minimap.as_ref().unwrap().map.rect;
    let click_x = (zoomed_rect[1] + zoomed_rect[3]) / 2 + origin.0;
    let click_y = (zoomed_rect[0] + zoomed_rect[2]) / 2 + origin.1;
    app.current_cursor_pos = (click_x as f32, click_y as f32);
    app.mouse_right_down = false;

    mouse_event(&mut app, MouseButton::Right, ElementState::Pressed);
    assert!(
        !app.mouse_right_down,
        "zoomed minimap must intercept Shift+Right-Click to reset zoom"
    );
}

#[test]
fn minimap_right_drag_resolves_gesture_facing_from_minimap_not_3d_viewport() {
    let (mut app, click_logical, expected_world) = minimap_test_app();
    app.controls.options.right_click = controls::RightClick::GestureMove;
    app.selection_machine.right_click = selection_input::RightClickMode::GestureMove;

    mouse_event(&mut app, MouseButton::Right, ElementState::Pressed);
    let action = app.poll_action();
    app.step_selection(action);
    assert!(app.minimap_order_drag);

    let origin = world_frame(app.ui.logical.0, app.ui.logical.1).1;
    let end_logical = (click_logical.0, click_logical.1 + 20);
    let end_world = app
        .minimap
        .as_ref()
        .unwrap()
        .map
        .order_point(end_logical.0 - origin.0, end_logical.1 - origin.1)
        .expect("drag target on minimap");
    let expected_facing = mandrake_math::engine::arctangent(
        end_world.0.wrapping_sub(expected_world.0),
        end_world.1.wrapping_sub(expected_world.1),
    );

    app.current_cursor_pos = (end_logical.0 as f32, end_logical.1 as f32);
    let action = app.poll_action();
    app.step_selection(action);
    assert_eq!(
        app.selection_machine.state(),
        selection_input::State::Gesture
    );

    mouse_event(&mut app, MouseButton::Right, ElementState::Released);
    let action = app.poll_action();
    app.step_selection(action);
    assert!(!app.minimap_order_drag);
    assert!(app.sim.local_commands.iter().any(|cmd| matches!(
        cmd,
        mandrake_sim::QueuedCommand::Movement(m)
            | mandrake_sim::QueuedCommand::MatchedMovement(m, _)
            if m.points == vec![expected_world] && m.header.facing == expected_facing
    )));
}

#[test]
fn minimap_orders_blocked_in_replay_empty_selection_or_non_order_right_click_modes() {
    let (mut app, _, _) = minimap_test_app();
    app.controls.options.right_click_through_ui = false;
    app.controls.options.right_click = controls::RightClick::DeselectUnits;
    app.selection_machine.right_click = selection_input::RightClickMode::DeselectUnits;
    mouse_event(&mut app, MouseButton::Right, ElementState::Pressed);
    assert!(!app.mouse_right_down);
    assert_eq!(app.selected_unit_ids, vec![42]);

    app.controls.options.right_click = controls::RightClick::GestureMove;
    app.selection_machine.right_click = selection_input::RightClickMode::GestureMove;
    app.set_selection(Vec::new());
    mouse_event(&mut app, MouseButton::Right, ElementState::Pressed);
    assert!(!app.mouse_right_down);

    app.set_selection(vec![42]);
    app.sim.engine.mode = 0;
    mouse_event(&mut app, MouseButton::Right, ElementState::Pressed);
    assert!(!app.mouse_right_down);
}
