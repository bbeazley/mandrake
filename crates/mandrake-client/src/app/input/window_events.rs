use super::*;

impl ClientApp {
    pub(crate) fn redraw(
        &mut self,
        surface: Option<crate::window_surface::FrameSurface<'_>>,
        front_end: Option<&mut dyn mandrake_render::DrawInterface>,
    ) {
        self.poll_volume_adjustment();
        match self.own_pause.take() {
            Some(mut own) if front_end.is_none() && own.is_open() => {
                let actions = own.step(self.dialog_ui().logical);
                if self.own_pause_actions(&mut own, actions) {
                    self.render_frame(surface, Some(own.front_end()));
                } else {
                    self.render_frame(surface, None);
                }
                self.own_pause.set(Some(own));
            }
            own => {
                self.own_pause.set(own);
                self.render_frame(surface, front_end);
            }
        }
        self.sync_freecam_cursor();
        let frame = self.camera_frame();
        self.camera_control.view_built(&self.observer, frame);
    }

    pub(super) fn open_own_pause(&mut self) {
        let originator = self.net.as_ref().is_some_and(|net| net.is_host());
        let gameplay = self.sim.engine.formation_globals.gameplay_version;
        let data = mandrake_session::Paused {
            network: Some(mandrake_session::screen::NetPause {
                originator,
                rehost_items: originator
                    && !self.sim.game_over()
                    && gameplay > mandrake_common::game_options::GAMEPLAY_1_7_2,
                can_rehost: true,
            }),
            ..mandrake_session::Paused::default()
        };
        let Some(own) = self.own_pause.as_mut() else {
            return;
        };
        info!("Pause dialog open at tick {}", self.sim.current_tick);
        own.open(data);
        self.input_taken();
        self.set_paused(true);
    }

    pub(super) fn own_pause_actions(
        &mut self,
        own: &mut crate::app::shell_menu::OwnPauseDialog,
        actions: Vec<mandrake_session::Action>,
    ) -> bool {
        for action in actions {
            match action {
                mandrake_session::Action::Resume => {
                    info!("Pause dialog closed at tick {}", self.sim.current_tick);
                    own.close(self.dialog_ui().logical);
                    self.set_paused(false);
                    self.cursor_in_window = own.cursor_in_window;
                    return false;
                }
                mandrake_session::Action::QuitToMenu => {
                    info!("Pause dialog: Quit at tick {}", self.sim.current_tick);
                    own.close(self.dialog_ui().logical);
                    self.set_paused(false);
                    if let Some(net) = self.net.take() {
                        info!("net: leaving the game");
                        net.leave();
                    }
                    self.quit();
                    return false;
                }
                mandrake_session::Action::LastSavedGame
                | mandrake_session::Action::RestartLevel => {
                    let kind = if action == mandrake_session::Action::LastSavedGame {
                        2
                    } else {
                        3
                    };
                    info!("Pause dialog closed at tick {}", self.sim.current_tick);
                    own.close(self.dialog_ui().logical);
                    self.set_paused(false);
                    self.cursor_in_window = own.cursor_in_window;
                    self.force_network_endgame(kind);
                    return false;
                }
                action => info!(?action, "pause dialog: not in a direct window"),
            }
        }
        true
    }

    pub(super) fn own_pause_event(&mut self, event: &WindowEvent) {
        let mapped = self.event_for_dialog(event);
        let Some(own) = self.own_pause.as_mut() else {
            return;
        };
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                self.current_cursor_pos = (position.x as f32, position.y as f32);
                own.cursor_in_window = true;
            }
            WindowEvent::CursorLeft { .. } => own.cursor_in_window = false,
            _ => {}
        }
        own.window_event(mapped.as_ref().unwrap_or(event));
        let held = own.held;
        self.key_under_dialog(event, held);
        if let WindowEvent::KeyboardInput {
            event:
                key_event @ KeyEvent {
                    state: ElementState::Pressed,
                    repeat: false,
                    ..
                },
            ..
        } = event
        {
            let mods = binding_modifiers(held);
            let quits = myth_key_for_event(key_event, self.controls.options.system_keyboard_layout)
                .is_some_and(|key| {
                    self.controls
                        .actions_for_press_with(key, mods)
                        .contains(&ControlAction::Quit)
                });
            if quits {
                self.quit();
            }
        }
    }

    pub(super) fn key_event_myth(&mut self, key: MythKey, state: ElementState, repeat: bool) {
        match state {
            ElementState::Pressed => {
                let held = self.held_keys.modifiers();
                if crate::crash_report::is_bug_bundle_shortcut(key, held) {
                    if !repeat {
                        self.bug_bundle_requested = cfg!(not(target_arch = "wasm32"));
                    }
                    return;
                }
                if let Some(delta) = ui_scale::zoom_key_delta(key, held) {
                    if !repeat {
                        self.adjust_ui_zoom(delta);
                    }
                    return;
                }
                if key == BACKQUOTE_KEY && held.ctrl && held.alt && self.freecam_allowed() {
                    if !repeat {
                        self.toggle_freecam_mode();
                    }
                    return;
                }
                self.held_keys.press(key);
                if key == audio_out::VOLUME_DOWN_KEY || key == audio_out::VOLUME_UP_KEY {
                    if !repeat {
                        self.poll_volume_adjustment();
                    }
                    return;
                }
                if !repeat {
                    if key.0 == view_selection::state::CAPS_LOCK_KEY as u8 {
                        self.caps_lock_key.press();
                    }
                    self.press_key(key);
                } else {
                    self.repeat_key(key);
                }
            }
            ElementState::Released => {
                self.held_keys.release(key);
                if key == audio_out::VOLUME_DOWN_KEY || key == audio_out::VOLUME_UP_KEY {
                    self.poll_volume_adjustment();
                }
            }
        }
    }

    pub(crate) fn window_event(&mut self, event: WindowEvent) {
        if self
            .own_pause
            .as_ref()
            .is_some_and(crate::app::shell_menu::OwnPauseDialog::is_open)
            && !matches!(event, WindowEvent::Occluded(_) | WindowEvent::Focused(_))
        {
            self.own_pause_event(&event);
            return;
        }
        match event {
            WindowEvent::Occluded(occluded) => {
                if occluded != self.occluded {
                    debug!(
                        "Window {}; rendering {}",
                        if occluded { "occluded" } else { "visible" },
                        if occluded { "paused" } else { "resumed" }
                    );
                }
                self.occluded = occluded;
            }
            WindowEvent::Focused(true) => {
                debug!("window focused at tick {}", self.sim.current_tick);
                self.focused = true;
                self.sync_freecam_cursor();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.winit_modifiers = modifiers.state();
            }
            WindowEvent::Focused(false) => {
                debug!("window unfocused at tick {}", self.sim.current_tick);
                self.focused = false;
                self.winit_modifiers = winit::keyboard::ModifiersState::empty();
                self.clear_held_input();
                self.sync_freecam_cursor();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if self.handle_dev_console_key(&event) {
                    return;
                }
                let key = myth_key_for_event(&event, self.controls.options.system_keyboard_layout);
                if event.state == ElementState::Pressed && self.chat_typing() {
                    self.typing_key_myth(key, event.text.as_deref(), event.repeat);
                    return;
                }
                if let Some(key) = key {
                    self.key_event_myth(key, event.state, event.repeat);
                }
                let pressed = event.state == ElementState::Pressed && !event.repeat;
                self.update_display_chat(key.filter(|_| pressed));
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if self.dev_console.is_open() {
                    if state == ElementState::Released {
                        match button {
                            MouseButton::Left => self.mouse_left_down = false,
                            MouseButton::Right => self.mouse_right_down = false,
                            _ => {}
                        }
                    }
                    return;
                }
                if self.freecam_mouse_captured() {
                    return;
                }
                let pressed = state == ElementState::Pressed;
                match button {
                    MouseButton::Left => {
                        let (cx, cy) = self
                            .ui
                            .to_logical(self.current_cursor_pos.0, self.current_cursor_pos.1);
                        if self.broadcast_hud_visible()
                            && let Some(status) = self.spectator_status()
                        {
                            let (vw, vh) = (self.ui.logical.0 as i32, self.ui.logical.1 as i32);
                            let badge = crate::replay_hud::format_phase_badge(&status);
                            if pressed {
                                let (consumed, action) =
                                    self.broadcast_hud.as_mut().map_or((false, None), |b| {
                                        let kills = b.kill_feed.count_up_to(status.current_tick);
                                        b.state.on_pointer_down(
                                            cx as f32,
                                            cy as f32,
                                            vw,
                                            vh,
                                            &b.stats,
                                            kills,
                                            badge.detail.is_some(),
                                        )
                                    });
                                if let Some(action) = action {
                                    self.handle_broadcast_hud_action(action);
                                }
                                if consumed {
                                    return;
                                }
                            } else if !self.mouse_left_down
                                && self.broadcast_hud.as_ref().is_some_and(|b| {
                                    let kills = b.kill_feed.count_up_to(status.current_tick);
                                    b.state.contains_point(
                                        cx as f32,
                                        cy as f32,
                                        vw,
                                        vh,
                                        &b.stats,
                                        kills,
                                        badge.detail.is_some(),
                                    )
                                })
                            {
                                return;
                            }
                        }
                        if self.replay_theater_visible() {
                            let (vw, vh) = (self.ui.logical.0 as i32, self.ui.logical.1 as i32);
                            if pressed {
                                let (consumed, action) =
                                    self.replay_theater.as_mut().map_or((false, None), |t| {
                                        t.state.on_pointer_down(cx as f32, cy as f32, vw, vh)
                                    });
                                if let Some(action) = action {
                                    self.handle_replay_hud_action(action);
                                }
                                if consumed {
                                    return;
                                }
                            } else {
                                let was_dragging = self
                                    .replay_theater
                                    .as_mut()
                                    .is_some_and(|t| t.state.on_pointer_up());
                                let over_hud = !self.mouse_left_down
                                    && self.replay_theater.as_ref().is_some_and(|t| {
                                        t.state.contains_point(cx as f32, cy as f32, vw, vh)
                                    });
                                if was_dragging || over_hud {
                                    return;
                                }
                            }
                        }
                        if let Some(hud) = self.hud.as_mut() {
                            if pressed && !self.mouse_left_down && hud.press(cx, cy) {
                                return;
                            }
                            if !pressed && hud.tracking() {
                                if let Some(event) = hud.release(cx, cy) {
                                    self.hud_event(event);
                                }
                                return;
                            }
                        }
                        if self.minimap_press(cx, cy, pressed) {
                            return;
                        }
                        if pressed {
                            if !self.minimap_contains(cx, cy) {
                                self.minimap_click_location = None;
                                self.minimap_order_drag = false;
                            }
                            self.chat_click();
                        }
                        self.mouse_left_down = pressed;
                        if pressed {
                            self.pressed_since_poll.0 = true;
                        }
                    }
                    MouseButton::Right => {
                        let (cx, cy) = self
                            .ui
                            .to_logical(self.current_cursor_pos.0, self.current_cursor_pos.1);
                        if pressed
                            && self.broadcast_hud_visible()
                            && let Some(status) = self.spectator_status()
                            && self.broadcast_hud.as_ref().is_some_and(|b| {
                                let badge = crate::replay_hud::format_phase_badge(&status);
                                let kills = b.kill_feed.count_up_to(status.current_tick);
                                b.state.contains_point(
                                    cx as f32,
                                    cy as f32,
                                    self.ui.logical.0 as i32,
                                    self.ui.logical.1 as i32,
                                    &b.stats,
                                    kills,
                                    badge.detail.is_some(),
                                )
                            })
                        {
                            return;
                        }
                        if pressed
                            && self.replay_theater_visible()
                            && self.replay_theater.as_ref().is_some_and(|t| {
                                t.state.contains_point(
                                    cx as f32,
                                    cy as f32,
                                    self.ui.logical.0 as i32,
                                    self.ui.logical.1 as i32,
                                )
                            })
                        {
                            return;
                        }
                        if pressed
                            && self.held_keys.is_down(MythKey::SHIFT)
                            && !self.held_keys.is_down(MythKey::OPTION)
                            && self.minimap_reset_zoom(cx, cy)
                        {
                            return;
                        }
                        if pressed {
                            if self.minimap_contains(cx, cy) {
                                let point = self
                                    .can_issue_minimap_right_order()
                                    .then(|| self.minimap_order_point(cx, cy))
                                    .flatten();
                                self.minimap_click_location = point;
                                self.minimap_order_drag = point.is_some();
                                if point.is_none() && !self.controls.options.right_click_through_ui
                                {
                                    return;
                                }
                            } else {
                                self.minimap_click_location = None;
                                self.minimap_order_drag = false;
                                if !self.controls.options.right_click_through_ui
                                    && self
                                        .hud
                                        .as_ref()
                                        .is_some_and(|h| h.bar_at(cx, cy).is_some())
                                {
                                    return;
                                }
                            }
                        }
                        self.mouse_right_down = pressed;
                        if pressed {
                            self.chat_click();
                            self.pressed_since_poll.1 = true;
                        }
                    }
                    _ => {}
                }
            }
            WindowEvent::CursorEntered { .. } => self.cursor_in_window = true,
            WindowEvent::CursorLeft { .. } => {
                if self.keep_cursor_in_window() {
                    return;
                }
                self.cursor_in_window = false;
                if let Some(theater) = self.replay_theater.as_mut() {
                    theater.state.hovered_tick = None;
                    theater.state.cursor_pos = None;
                }
                if let Some(broadcast) = self.broadcast_hud.as_mut() {
                    broadcast.state.cursor_pos = None;
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if self.freecam_mouse_captured() {
                    return;
                }
                self.cursor_in_window = true;
                self.current_cursor_pos = (position.x as f32, position.y as f32);
                if self.dev_console.is_open() {
                    return;
                }
                let (ix, iy) = self.ui.to_logical(position.x as f32, position.y as f32);
                if self.broadcast_hud_visible()
                    && let Some(status) = self.spectator_status()
                {
                    let (vw, vh) = (self.ui.logical.0 as i32, self.ui.logical.1 as i32);
                    let badge = crate::replay_hud::format_phase_badge(&status);
                    if let Some(broadcast) = self.broadcast_hud.as_mut() {
                        let kills = broadcast.kill_feed.count_up_to(status.current_tick);
                        let _ = broadcast.state.on_pointer_move(
                            ix as f32,
                            iy as f32,
                            vw,
                            vh,
                            &broadcast.stats,
                            kills,
                            badge.detail.is_some(),
                        );
                    }
                }
                if self.replay_theater_visible() {
                    let (vw, vh) = (self.ui.logical.0 as i32, self.ui.logical.1 as i32);
                    let (action, dragging) =
                        self.replay_theater.as_mut().map_or((None, false), |t| {
                            let a = t.state.on_pointer_move(ix as f32, iy as f32, vw, vh);
                            (a, t.state.dragging_scrub)
                        });
                    if let Some(action) = action {
                        self.handle_replay_hud_action(action);
                    }
                    if dragging {
                        return;
                    }
                }
                if let Some(hud) = self.hud.as_mut() {
                    hud.moved(ix, iy);
                }
                if self.minimap.as_ref().is_some_and(|m| m.dragging) {
                    self.minimap_drag(ix, iy);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if self.dev_console.is_open() {
                    let notches = self.wheel_notches.push(delta);
                    if notches != 0 {
                        self.dev_console.handle_mouse_wheel(notches);
                    }
                    return;
                }
                if self.freecam.active {
                    return;
                }
                let notches = self.wheel_notches.push(delta);
                if notches != 0 {
                    let up = notches > 0;
                    let shift = self.held_keys.modifiers().shift;
                    for _ in 0..notches.unsigned_abs() {
                        match self
                            .wheel
                            .notch(up, shift, self.controls.options.mouse_wheel)
                        {
                            WheelEffect::ZoomPreset(zoom_in) => {
                                self.disengage_auto_camera();
                                self.observer.cycle_zoom_preset(zoom_in);
                            }
                            WheelEffect::CyclePresets { up } => {
                                self.selection_machine.presets.wheel_notch(up);
                            }
                            WheelEffect::NotImplemented(controls::MouseWheel::CycleInventory) => {
                                self.cycle_inventory(up);
                            }
                            WheelEffect::NotImplemented(mode) => {
                                let label = match mode {
                                    controls::MouseWheel::Ignored => {
                                        "option mouse_wheel = \"ignored\""
                                    }
                                    controls::MouseWheel::Move => "option mouse_wheel = \"move\"",
                                    controls::MouseWheel::Zoom => "option mouse_wheel = \"zoom\"",
                                    controls::MouseWheel::CyclePresets => {
                                        "option mouse_wheel = \"cycle_presets\""
                                    }
                                    controls::MouseWheel::CycleInventory => {
                                        "option mouse_wheel = \"cycle_inventory\""
                                    }
                                };
                                self.not_implemented.report(label);
                            }
                            WheelEffect::None | WheelEffect::Hold => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }

    pub(in crate::app) fn clear_held_input(&mut self) {
        self.held_keys.clear();
        self.dialog_volume_keys = (false, false, false);
        self.volume_adjust.reset();
        self.wheel.clear();
        self.wheel_notches.clear();
        self.observer.stop();
        self.freecam.velocities = [0.0; 3];
        self.mouse_left_down = false;
        self.mouse_right_down = false;
        self.pressed_since_poll = (false, false);
        self.minimap_click_location = None;
        self.minimap_order_drag = false;
        if let Some(hud) = self.hud.as_mut()
            && hud.tracking()
        {
            let _ = hud.release(i32::MIN, i32::MIN);
        }
        if let Some(minimap) = self.minimap.as_mut() {
            minimap.dragging = false;
            minimap.map.release();
        }
        if let Some(theater) = self.replay_theater.as_mut() {
            theater.state.dragging_scrub = false;
            theater.state.hovered_tick = None;
        }
    }

    pub(crate) fn input_taken(&mut self) {
        self.clear_held_input();
        self.cursor_in_window = false;
        self.pending_presses.clear();
        self.sync_freecam_cursor();
    }

    pub(crate) fn take_dialog_ask(&mut self) -> Option<DialogAsk> {
        self.dialog_ask.take()
    }

    pub(crate) fn set_hints_open(&mut self, open: bool) {
        if self.hints_open == Some(open) {
            return;
        }
        let Some(hud) = self.hud.as_mut() else {
            return;
        };
        self.hints_open = Some(open);
        let item = mandrake_tag::hud::status_item::HELP;
        if hud
            .button(hud::BarId::Status, item)
            .is_some_and(|b| (b.state == 1) != open)
        {
            let _ = hud.push(hud::BarId::Status, item);
        }
    }

    pub(crate) fn dialog_ui(&self) -> ui_scale::UiScale {
        self.ui
    }

    pub(crate) fn event_for_dialog(&self, event: &WindowEvent) -> Option<WindowEvent> {
        let WindowEvent::CursorMoved {
            device_id,
            position,
        } = event
        else {
            return None;
        };
        let (x, y) = self
            .dialog_ui()
            .to_logical(position.x as f32, position.y as f32);
        Some(WindowEvent::CursorMoved {
            device_id: *device_id,
            position: PhysicalPosition::new(f64::from(x), f64::from(y)),
        })
    }

    pub(crate) fn key_under_dialog(&mut self, event: &WindowEvent, held: ModifiersState) {
        let WindowEvent::KeyboardInput {
            event: key_event @ KeyEvent { state, repeat, .. },
            ..
        } = event
        else {
            return;
        };
        let Some(key) = myth_key_for_event(key_event, self.controls.options.system_keyboard_layout)
        else {
            return;
        };
        if self.volume_key_under_dialog_myth(key, *state, *repeat, held) {
            return;
        }
        if *state != ElementState::Pressed {
            return;
        }
        self.speed_key_under_dialog_myth(key, held);
        if *repeat {
            return;
        }
        self.zoom_key_under_dialog_myth(key, held);
        self.quicksave_key_under_dialog_myth(key, held);
    }

    pub(super) fn volume_key_under_dialog_myth(
        &mut self,
        key: MythKey,
        state: ElementState,
        repeat: bool,
        held: ModifiersState,
    ) -> bool {
        if key != audio_out::VOLUME_DOWN_KEY && key != audio_out::VOLUME_UP_KEY {
            return false;
        }
        let pressed = state == ElementState::Pressed;
        if key == audio_out::VOLUME_DOWN_KEY {
            self.dialog_volume_keys.0 = pressed;
        } else {
            self.dialog_volume_keys.1 = pressed;
        }
        self.dialog_volume_keys.2 = held.shift_key();
        if !pressed || !repeat {
            self.poll_volume_adjustment();
        }
        true
    }

    pub(super) fn speed_key_under_dialog_myth(&mut self, key: MythKey, held: ModifiersState) {
        if self.net.is_none() {
            return;
        }
        let mods = binding_modifiers(held);
        for action in self.controls.actions_for_press_with(key, mods) {
            match action {
                ControlAction::GameSpeedDown => self.adjust_game_speed(false, mods.shift),
                ControlAction::GameSpeedUp => self.adjust_game_speed(true, mods.shift),
                _ => {}
            }
        }
    }

    pub(super) fn quicksave_key_under_dialog_myth(&mut self, key: MythKey, held: ModifiersState) {
        if !self.session_map || held.shift_key() || held.control_key() {
            return;
        }
        let mods = binding_modifiers(held);
        let quicksave = self
            .controls
            .actions_for_press_with(key, mods)
            .contains(&ControlAction::Quicksave);
        if quicksave {
            self.dialog_ask = Some(DialogAsk::Quicksave);
        }
    }

    pub(super) fn zoom_key_under_dialog_myth(&mut self, key: MythKey, held: ModifiersState) {
        let held = binding_modifiers(held);
        if let Some(delta) = ui_scale::zoom_key_delta(key, held) {
            self.adjust_ui_zoom(delta);
        }
    }

    pub(crate) fn set_view_drop(&mut self, drop: i32) {
        if let Some(hud) = self.hud.as_mut() {
            hud.set_view_drop(drop);
        }
        if let Some(minimap) = self.minimap.as_mut() {
            minimap.map.view_drop = drop;
        }
    }

    pub(crate) fn input_given(&mut self, facts: WindowFacts) {
        self.cursor_in_window = facts.cursor_in_window;
        self.current_cursor_pos = facts.cursor;
        self.sync_freecam_cursor();
    }

    pub(crate) fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) -> bool {
        self.update_title_tick();
        let local = self.net.is_some().then(|| self.game_speed.polls());
        if let Some(hud) = self.hud.as_mut() {
            hud.set_local_time(local);
        }
        if self.replay_film_ended()
            && let Some(budget) = self.frame_budget.as_mut()
        {
            budget.finish_early();
        }
        if self.frame_budget.as_ref().is_some_and(|b| b.finished()) {
            self.quit();
            return false;
        }
        let now = self.machine_clock.elapsed().as_secs_f64();
        if self.map_end.as_ref().is_some_and(|end| end.finished(now)) {
            self.finish_map();
            return false;
        }
        if self.window.is_none() {
            return false;
        }
        if !self.occluded {
            return true;
        }
        self.update_physics_and_simulation();
        self.poll_volume_adjustment();
        let to_next_tick = (1.0 / 30.0 - self.physics_accumulator).max(0.001);
        event_loop.set_control_flow(ControlFlow::WaitUntil(
            Instant::now() + std::time::Duration::from_secs_f32(to_next_tick),
        ));
        false
    }
}
