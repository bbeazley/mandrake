use super::*;

impl ClientApp {
    /// In fullscreen, put a cursor that left the window back on the edge it crossed, so a
    /// neighbouring monitor doesn't take it and the edge keeps scrolling.
    pub(super) fn keep_cursor_in_window(&mut self) -> bool {
        if !self.controls.options.confine_cursor
            || !self.focused
            || self.freecam_mouse_captured()
            || self.dev_console.is_open()
        {
            return false;
        }
        let Some(window) = self.window.clone() else {
            return false;
        };
        if !crate::app::shell::is_window_fullscreen(&window) {
            return false;
        }
        let Some((x, y)) =
            confined_cursor_target(self.current_cursor_pos, (self.width, self.height))
        else {
            return false;
        };
        if window
            .set_cursor_position(winit::dpi::PhysicalPosition::new(x, y))
            .is_err()
        {
            return false;
        }
        self.current_cursor_pos = (x as f32, y as f32);
        self.cursor_in_window = true;
        true
    }

    pub(crate) fn cursor_ground_point(&self) -> Option<[f32; 3]> {
        let (cx, cy) = self.current_cursor_pos;
        if self.minimap_order_drag {
            let (lx, ly) = self.ui.to_logical(cx, cy);
            let (x, y) = self.minimap_drag_point(lx, ly)?;
            let p = self.sim.command_point_to_world(x, y);
            let h = self
                .mesh_tag
                .terrain_height_at(x as f32 / 512.0, y as f32 / 512.0);
            return Some([p.x.to_f32(), h, p.z.to_f32()]);
        }
        let media = self
            .gpu_state
            .as_ref()
            .and_then(|gpu| gpu.rig.sprite_mgr.scenery_objects.media.as_deref());
        if media.is_some() {
            use selection_input::SelectionWorld;
            let (x, y) = PickWorld::myth2(
                &self.sim,
                &self.mesh_tag,
                &self.render_camera,
                (self.width, self.height),
                None,
                Vec::new(),
                media,
                (
                    view_bars(&self.ui),
                    media::local_time(self.sim.current_tick),
                ),
            )
            .gesture_point((cx as i16, cy as i16))?;
            let p = self.sim.command_point_to_world(x, y);
            let z = self
                .mesh_tag
                .elevation_at((x >> 9).max(0) as usize, (y >> 9).max(0) as usize)
                .unwrap_or(0);
            return Some([p.x.to_f32(), f32::from(z) / 512.0, p.z.to_f32()]);
        }
        let (ray_orig, ray_dir) =
            unproject_cursor(cx, cy, self.width, self.height, &self.render_camera);
        ray_terrain_intersection(ray_orig, ray_dir, &self.mesh_tag)
    }

    pub(crate) fn poll_action(&mut self) -> selection_input::InputAction {
        let (left, right) = std::mem::take(&mut self.pressed_since_poll);
        let clamp = |v: f32, size: u32| v.clamp(0.0, size.saturating_sub(1) as f32) as i16;
        let keys = &self.held_keys;
        let suppress_clear = self.selection_mode() == command_bar::SELECTION_MODE_INVENTORY
            && !self.controls.options.tilde_ignores_inventory
            && keys.is_down(BACKQUOTE_KEY);
        let console_open = self.dev_console.is_open();
        let poll = selection_input::PollState {
            cursor: (
                clamp(self.current_cursor_pos.0, self.width),
                clamp(self.current_cursor_pos.1, self.height),
            ),
            left: !console_open && (self.mouse_left_down || left),
            right: !console_open && (self.mouse_right_down || right),
            alt: !console_open && keys.is_down(MythKey::ALT_COMMAND),
            option: !console_open && keys.is_down(MythKey::OPTION),
            control: !console_open && keys.is_down(MythKey::CONTROL),
            shift: !console_open && keys.is_down(MythKey::SHIFT),
            clear_selection: !console_open
                && !suppress_clear
                && self.controls.is_held(ControlAction::ClearSelection, keys),
            attack_ground: !console_open
                && self.controls.is_held(ControlAction::AttackGround, keys),
        };
        self.selection_actions.poll(poll)
    }

    pub(crate) fn step_selection(&mut self, action: selection_input::InputAction) {
        let now_ms = self.machine_clock.elapsed().as_millis() as u32;
        let pointer_active = self.cursor_in_window
            && self.focused
            && !self.freecam_mouse_captured()
            && !self.dev_console.is_open();
        let sprites = self
            .gpu_state
            .as_ref()
            .map(|gpu| (&gpu.rig.sprite_mgr, &self.unit_animator));
        let (sim, camera, viewport) = (&self.sim, &self.render_camera, (self.width, self.height));
        let cursor = self.current_cursor_pos;
        self.hover.update(now_ms, pointer_active, || {
            hover_pick(sim, camera, viewport, cursor, sprites)
        });
        self.interface.targets.update(action.elapsed);
        self.interface.order_hide.update(action.elapsed);
        let replay = self.is_observer_readonly() || self.sim.engine.mode == 0;
        self.selection_machine.modern_mouse_controls = self.controls.options.modern_mouse_controls;
        let step = self.selection_machine.attack_ground_right_press(
            &action,
            &self.selected_unit_ids,
            replay,
        );
        self.attack_ground_step(step);
        let mut selection = self.selected_unit_ids.clone();
        let overhead_map_click = self.minimap_click_location.take().or_else(|| {
            self.minimap_order_drag.then(|| {
                let (lx, ly) = self
                    .ui
                    .to_logical(f32::from(action.cursor.0), f32::from(action.cursor.1));
                self.minimap_drag_point(lx, ly)
            })?
        });
        let mut world = PickWorld::myth2(
            &self.sim,
            &self.mesh_tag,
            &self.render_camera,
            (self.width, self.height),
            self.gpu_state
                .as_ref()
                .map(|gpu| (&gpu.rig.sprite_mgr, &self.unit_animator)),
            selection.clone(),
            self.gpu_state
                .as_ref()
                .and_then(|gpu| gpu.rig.sprite_mgr.scenery_objects.media.as_deref()),
            (
                view_bars(&self.ui),
                media::local_time(self.sim.current_tick),
            ),
        )
        .with_overhead_map_click(overhead_map_click);
        let selection_mode = self.selection_mode();
        let machine = &mut self.selection_machine;
        machine.left_drag_bands = self.controls.options.left_click_doesnt_gesture;
        machine.alternate_unit_selection =
            self.controls.options.alternate_unit_selection || crate::touch_input::gesture_drag();
        machine.context = selection_input::PressContext {
            game_type: (self.sim.engine.game_type),
            game_options_high: self.sim.game_options_high,
            selection_mode,
        };
        machine.set_lasso(crate::touch_input::lasso());
        let before = machine.state();
        let (left, right) = if before == selection_input::State::Idle {
            (
                selection_input::LEFT_PRESSED,
                selection_input::RIGHT_PRESSED,
            )
        } else {
            (selection_input::LEFT_HELD, selection_input::RIGHT_HELD)
        };
        let menu_exit = matches!(
            machine.context.selection_mode,
            crate::app::detach::SELECTION_MODE_DETACH | command_bar::SELECTION_MODE_ALLY
        ) && (action.flags.test(left) || action.flags.test(right));
        let outcome = if menu_exit {
            selection_input::Outcome::None
        } else {
            machine.update(&action, &mut world, &mut selection)
        };
        let after = machine.state();
        if outcome == selection_input::Outcome::Released(selection_input::State::Band) {
            crate::touch_input::clear_lasso();
        }
        let f = action.flags;
        let mouse_busy = if before == selection_input::State::Idle {
            f.test(selection_input::LEFT_PRESSED) || f.test(selection_input::RIGHT_PRESSED)
        } else {
            f.test(selection_input::LEFT_HELD) || f.test(selection_input::RIGHT_HELD)
        };
        if !mouse_busy && !self.mouse_left_down && !self.mouse_right_down {
            self.minimap_order_drag = false;
        }
        let replaced =
            machine.looking() || matches!(outcome, selection_input::Outcome::SelectOnly(_));
        if replaced && let Some(h) = self.hud.as_mut() {
            h.console.clear();
        }
        if menu_exit {
            self.detach_mouse_exit();
        }
        if after != before {
            debug!(
                "selection state {before:?} -> {after:?} at t {} cursor {:?} band {:?}",
                action.time,
                action.cursor,
                self.selection_machine.band_bounds()
            );
        }
        if selection != self.selected_unit_ids {
            self.set_selection(selection);
        }
        self.selection_outcome(outcome, &action);
        let keys_run = !mouse_busy && !f.test(selection_input::CLEAR_SELECTION);
        if keys_run && self.selection_mode() == command_bar::SELECTION_MODE_ATTACK_GROUND {
            let step = self.selection_machine.attack_ground_countdown(&action);
            self.attack_ground_step(step);
        }
        let poll = crate::local_input::PresetPoll {
            mouse_busy,
            ..self.preset_poll(i32::from(action.elapsed))
        };
        let effects = self.selection_machine.presets.poll(poll);
        self.preset_effects(effects);
        let polled = keys_run && action != selection_input::InputAction::default();
        self.wheel_poll(polled);
        if polled
            && !self.preset_mode_skips_keys()
            && self
                .controls
                .is_held(ControlAction::CenterSelection, &self.held_keys)
        {
            self.center_selection(false);
        }
        if keys_run {
            let step =
                self.selection_machine
                    .attack_ground_key(&action, &self.selected_unit_ids, replay);
            self.attack_ground_step(step);
        }
        if after != selection_input::State::Gesture {
            self.move_gesture = None;
        } else {
            if self.move_gesture.is_none() {
                self.move_gesture = self.gesture_visual();
            }
            let ground = self.cursor_ground_point();
            if let (Some(g), Some(ground)) = (self.move_gesture.as_mut(), ground) {
                g.drag_to(ground);
            }
        }
    }

    pub(in crate::app) fn clear_local_order_marks(&mut self, clear_prompts: bool) {
        let now = media::local_time(self.sim.current_tick);
        self.local_sprites
            .remove_local_sprites(move_marker::RemoveMode::ClearUnlessTimed, now);
        self.sim.local_waypoints.clear();
        if clear_prompts && let Some(h) = self.hud.as_mut() {
            h.console.clear();
        }
    }

    pub(super) fn attack_ground_step(&mut self, step: selection_input::AttackGroundStep) {
        use selection_input::AttackGroundStep as S;
        if step == S::None {
            return;
        }
        self.clear_local_order_marks(false);
        if let Some(h) = self.hud.as_mut() {
            match step {
                S::Enter => h.attack_ground_mode(),
                S::Exit => h.console.clear(),
                S::None | S::Refused => {}
            }
        }
    }

    pub(super) fn selection_outcome(
        &mut self,
        outcome: selection_input::Outcome,
        action: &selection_input::InputAction,
    ) {
        use selection_input::Outcome;
        match outcome {
            Outcome::SelectOnly(id) | Outcome::Added(id) => {
                if let Some(u) = self.sim.units.get(&id) {
                    info!(
                        "Selected unit #{} ({}, team {}) at ({:.1}, {:.1})",
                        id,
                        u.archetype,
                        u.team,
                        u.position.x.to_f32(),
                        u.position.z.to_f32(),
                    );
                }
                self.play_unit_voices(&[id], mandrake_tag::MonsterSoundType::SELECTION);
            }
            Outcome::Attack { target } => self.order_attack_on(target, action.flags),
            Outcome::AttackGround { point, special } => self.order_attack_point(point, special),
            Outcome::AttackModel { point, special } => self.order_attack_model(point, special),
            Outcome::AttackAgain {
                attackers,
                target,
                shift,
            } => self.order_attack_again(&attackers, target, shift),
            Outcome::Move {
                point,
                facing,
                add_waypoint,
            } => self.order_ground_move(point, facing, add_waypoint),
            Outcome::UnitOrder { facing } => self.order_unit_click(facing),
            Outcome::PickUp {
                index,
                identifier,
                units,
            } => self.order_pick_up(index, identifier, &units),
            Outcome::Ignored | Outcome::None | Outcome::Released(_) => {}
        }
    }

    pub(super) fn gesture_visual(&self) -> Option<MoveGesture> {
        let origin = match self.selection_machine.press_pick() {
            selection_input::PressPick::Ground((x, y)) => {
                let p = self.sim.command_point_to_world(x, y);
                let h = self
                    .mesh_tag
                    .terrain_height_at(x as f32 / 512.0, y as f32 / 512.0);
                return Some(MoveGesture {
                    origin: [p.x.to_f32(), h, p.z.to_f32()],
                    on_selection: false,
                    facing: None,
                });
            }
            selection_input::PressPick::Unit(id) => self.sim.units.get(&id)?.position,
            selection_input::PressPick::Other => return None,
        };
        Some(MoveGesture {
            origin: [origin.x.to_f32(), origin.y.to_f32(), origin.z.to_f32()],
            on_selection: true,
            facing: None,
        })
    }

    pub(super) fn minimap_contains(&self, x: i32, y: i32) -> bool {
        let origin = world_frame(self.ui.logical.0, self.ui.logical.1).1;
        self.minimap
            .as_ref()
            .is_some_and(|mm| mm.map.takes(x - origin.0, y - origin.1))
    }

    pub(super) fn minimap_order_point(&self, x: i32, y: i32) -> Option<(i32, i32)> {
        let origin = world_frame(self.ui.logical.0, self.ui.logical.1).1;
        self.minimap
            .as_ref()
            .and_then(|mm| mm.map.order_point(x - origin.0, y - origin.1))
    }

    pub(super) fn minimap_drag_point(&self, x: i32, y: i32) -> Option<(i32, i32)> {
        let origin = world_frame(self.ui.logical.0, self.ui.logical.1).1;
        let (fx, fy) = (x - origin.0, y - origin.1);
        let mm = self.minimap.as_ref()?;
        if !mm.map.drawn() {
            return None;
        }
        mm.map
            .order_point(fx, fy)
            .or_else(|| Some(mm.map.clamped_world_point(fx, fy)))
    }

    pub(super) fn can_issue_minimap_left_order(&self, option: bool) -> bool {
        if self.is_observer_readonly()
            || self.sim.engine.mode == 0
            || self.selected_unit_ids.is_empty()
            || self.selection_machine.looking()
        {
            return false;
        }
        if !self.controls.options.modern_mouse_controls && option {
            return true;
        }
        matches!(
            self.selection_mode(),
            command_bar::SELECTION_MODE_ATTACK_GROUND | command_bar::SELECTION_MODE_SPECIAL
        )
    }

    pub(super) fn can_issue_minimap_right_order(&self) -> bool {
        if self.is_observer_readonly()
            || self.sim.engine.mode == 0
            || self.selected_unit_ids.is_empty()
            || self.selection_machine.looking()
        {
            return false;
        }
        self.controls.options.modern_mouse_controls
            || matches!(
                self.controls.options.right_click,
                controls::RightClick::GestureMove | controls::RightClick::AttackGround
            )
    }

    pub(super) fn minimap_reset_zoom(&mut self, x: i32, y: i32) -> bool {
        let origin = world_frame(self.ui.logical.0, self.ui.logical.1).1;
        self.minimap
            .as_mut()
            .is_some_and(|mm| mm.map.reset_zoom_at(x - origin.0, y - origin.1))
    }

    pub(super) fn minimap_press(&mut self, x: i32, y: i32, pressed: bool) -> bool {
        let origin = world_frame(self.ui.logical.0, self.ui.logical.1).1;
        let (fx, fy) = (x - origin.0, y - origin.1);
        if !pressed {
            let Some(mm) = self.minimap.as_mut() else {
                return false;
            };
            let was = mm.dragging;
            mm.dragging = false;
            mm.map.release();
            return was;
        }
        if self.mouse_left_down || !self.minimap.as_ref().is_some_and(|mm| mm.map.takes(fx, fy)) {
            return false;
        }
        let shift = self.held_keys.is_down(MythKey::SHIFT);
        let option = self.held_keys.is_down(MythKey::OPTION);
        if option && self.can_issue_minimap_left_order(true) {
            let point = self
                .minimap
                .as_ref()
                .and_then(|mm| mm.map.order_point(fx, fy));
            self.minimap_click_location = point;
            self.minimap_order_drag = point.is_some();
            return point.is_none();
        }
        if shift {
            let Some(mm) = self.minimap.as_mut() else {
                return false;
            };
            if self.held_keys.is_down(MythKey::CONTROL) || self.mouse_right_down {
                return mm.map.reset_zoom_at(fx, fy);
            }
            if mm.map.begin_resize(fx, fy) {
                mm.dragging = true;
                return true;
            }
            return false;
        }
        if self.can_issue_minimap_left_order(false) {
            let point = self
                .minimap
                .as_ref()
                .and_then(|mm| mm.map.order_point(fx, fy));
            self.minimap_click_location = point;
            self.minimap_order_drag = point.is_some();
            return point.is_none();
        }
        let director_mode = self.is_spectator() || self.replay.is_some();
        let Some(mm) = self.minimap.as_mut() else {
            return false;
        };
        let target = mm.map.click(fx, fy, true);
        if director_mode {
            if let Some(p) = target {
                self.direct_or_glide_minimap(p);
            }
            return true;
        }
        mm.dragging = true;
        if let Some(p) = target {
            self.set_observer_location(p);
        }
        true
    }

    pub(super) fn minimap_drag(&mut self, x: i32, y: i32) {
        let origin = world_frame(self.ui.logical.0, self.ui.logical.1).1;
        let (fx, fy) = (x - origin.0, y - origin.1);
        let Some(mm) = self.minimap.as_mut() else {
            return;
        };
        if mm.map.is_resizing() {
            mm.map.resize_drag(fy);
            return;
        }
        if let Some(p) = mm.map.click(fx, fy, false) {
            self.set_observer_location(p);
        }
    }

    pub(in crate::app) fn hud_event(&mut self, event: hud::HudEvent) {
        match event {
            hud::HudEvent::Pause => self.dispatch_press(ControlAction::PauseGame, false),
            hud::HudEvent::Help { open } => {
                if open && self.session_map {
                    self.dialog_ask = Some(DialogAsk::Hints);
                } else {
                    info!(
                        "Help button: hints dialog {}",
                        if open { "open (no session)" } else { "closed" }
                    );
                }
            }
            hud::HudEvent::OverheadMap { shown } => {
                info!("Overhead map {}", if shown { "shown" } else { "hidden" });
                let local = media::local_time(self.sim.current_tick);
                if let Some(mm) = self.minimap.as_mut() {
                    mm.set_visible(shown, local);
                }
            }
            hud::HudEvent::Command { kind } => {
                if let Some(action) = command_bar::bar_action(kind) {
                    let shift = self.held_keys.modifiers().shift;
                    self.bar_action(action, shift);
                }
            }
            hud::HudEvent::Inventory { slot } => {
                let shift = self.held_keys.modifiers().shift;
                self.inventory_select_slot(slot, shift, false);
            }
        }
    }

    pub(in crate::app) fn set_selection(&mut self, mut ids: Vec<u32>) {
        let mut seen = std::collections::HashSet::new();
        ids.retain(|id| seen.insert(*id));
        for u in self.sim.units.values_mut() {
            u.selected = seen.contains(&u.id);
        }
        info!("Selected {} unit(s)", ids.len());
        if ids.is_empty()
            && let Some(h) = self.hud.as_mut()
        {
            h.console.clear();
        }
        self.interface.order_hide.units.clear();
        self.selected_unit_ids = ids;
        self.sync_control_bar_inventory();
    }

    pub(super) fn select_all(&mut self) {
        let drawn = match self.gpu_state.as_ref() {
            Some(gpu) => drawn_units_in_rect(
                &crate::world_view::myth2::drawn_units(
                    &self.sim,
                    &self.unit_animator,
                    &gpu.rig.sprite_mgr,
                ),
                &self.render_camera,
                &gpu.rig.sprite_mgr,
                (self.width, self.height),
                view_selection::PixelRect::new(-0x8000, -0x8000, 0x7fff, 0x7fff),
                |_| true,
            ),
            None => Vec::new(),
        };
        let replay = self.sim.engine.mode == 0;
        if let Some(ids) = selection_rules::select_all(
            drawn,
            |id| selection_rules::select_all_eligible(&self.sim.engine, id),
            &self.selected_unit_ids,
            replay,
        ) {
            self.set_selection(ids);
        }
    }

    pub(super) fn center_selection(&mut self, in_view_test: bool) {
        if self.freecam.active || self.camera_control.user_camera_locked() {
            return;
        }
        self.disengage_auto_camera();
        let frame = self.camera_frame();
        let observer = self.camera_control.observer(&self.observer, frame);
        let point = {
            let aspect = self.width as f32 / self.height.max(1) as f32;
            let view = self.render_camera.view_proj_matrix(aspect);
            let in_view = |p: (i32, i32, i32)| {
                let c = frame.from_engine([p.0 as f32, p.1 as f32, p.2 as f32]);
                let row = |r: usize| {
                    (0..3).map(|k| view.cols[k][r] * c[k]).sum::<f32>() + view.cols[3][r]
                };
                let (x, y, w) = (row(0), row(1), row(3));
                w > 0.0 && x.abs() <= w && y.abs() <= w
            };
            let test: Option<&dyn Fn((i32, i32, i32)) -> bool> = in_view_test.then_some(&in_view);
            let Some(p) = crate::local_input::selection_focus(
                &self.sim.engine,
                &self.selected_unit_ids,
                observer.zoom_factor(),
                test,
            ) else {
                return;
            };
            p
        };
        let angle = observer.location().facing.wrapping_sub(0x8000);
        self.camera_control.set_observer_focus(
            point,
            angle,
            crate::camera_control::view_slope(self.width, self.height.max(1)),
            self.sim.current_tick as i32,
            &mut self.observer,
            frame,
        );
        let moved = self.camera_control.observer(&self.observer, frame);
        debug!("Center selection on {point:?}: {moved:?}");
        self.place_camera_at_observer();
        self.prev_camera_state = self.camera.current_state();
        self.render_camera = self.camera.clone();
    }
}
