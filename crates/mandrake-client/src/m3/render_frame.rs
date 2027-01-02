use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::PhysicalKey;

use crate::app::game_scene::{FrameScene, GameScene, SceneFrame};
use crate::app::shell::ShellHost;
use crate::clock::Instant;
use crate::command_bar::{SELECTION_MODE_ATTACK_GROUND, SELECTION_MODE_SPECIAL};
use crate::controls::{self, HeldKeys};
use crate::game_speed::GAME_SPEEDS;
use crate::m3_hud::{M3_POPUP_ACTION_HOLD_TICKS, M3CursorKind, M3HudAction, M3HudCursor};

use super::game_scene::*;
use super::hud_sync::{M3EndGame, compose_entry_fade};
use super::input::{M3RightOrbitDrag, axes_nonzero};
use super::ragdoll::M3RagdollManager;
use super::scene::M3GpuScene;

impl M3WindowApp {
    pub(super) fn set_os_cursor_visible(&mut self, visible: bool) {
        let want_hidden = !visible && self.render_host.has_custom_cursor;
        if self.render_host.os_cursor_hidden != want_hidden {
            if let Some(window) = &self.render_host.window {
                window.set_cursor_visible(!want_hidden);
            }
            self.render_host.os_cursor_hidden = want_hidden;
        }
    }

    pub(super) fn confined_cursor_on_leave(&self, is_fullscreen: bool) -> Option<(f64, f64)> {
        if !is_fullscreen
            || !self.input.controls.options.confine_cursor
            || !self.render_host.focused
            || self.render_host.dev_console.is_open()
            || self.render_host.suppress_hud_cursor
            || self.pending_menu_overlay.is_some()
        {
            return None;
        }
        let pos = self.input.mouse?;
        crate::app::input::confined_cursor_target(pos, self.render_host.size)
    }

    pub(super) fn keep_cursor_in_window(&mut self) -> bool {
        let Some(window) = self.render_host.window.clone() else {
            return false;
        };
        let is_fullscreen = crate::app::shell::is_window_fullscreen(&window);
        let Some((x, y)) = self.confined_cursor_on_leave(is_fullscreen) else {
            return false;
        };
        if window
            .set_cursor_position(winit::dpi::PhysicalPosition::new(x, y))
            .is_err()
        {
            return false;
        }
        self.input.mouse = Some((x as f32, y as f32));
        self.input.mouse_input.cursor = (x.floor() as i32, y.floor() as i32);
        self.set_os_cursor_visible(false);
        true
    }

    pub(super) fn active_cursor_kind(&self) -> M3CursorKind {
        if self.input.middle_drag_last.is_some()
            || matches!(
                self.input.right_orbit_drag,
                Some(M3RightOrbitDrag::Active { .. })
            )
        {
            return M3CursorKind::Hand;
        }
        if let Some((x, y)) = self.input.mouse
            && !self.render_host.dev_console.is_open()
            && self.render_host.size.0 > 0
            && self.render_host.size.1 > 0
        {
            let edge = controls::edge_scroll_axes(
                x,
                y,
                self.render_host.size.0 as f32,
                self.render_host.size.1 as f32,
                &self.input.controls.options,
            );
            if axes_nonzero(edge) {
                return M3CursorKind::Scroll;
            }
        }
        if !self.is_replay && self.hud_sync.end_game.is_none() {
            let mode = self.input.selection_machine.context.selection_mode;
            if mode == SELECTION_MODE_SPECIAL || mode == SELECTION_MODE_ATTACK_GROUND {
                return M3CursorKind::Attack;
            }
            let local_team = self.view_team_index();
            if local_team >= 0
                && !self.input.selection_machine.looking()
                && !self.input.selected_unit_ids.is_empty()
                && let Some(hovered_id) = self.input.hovered_monster_id
                && let Some(snap) = self.latest_snapshot.as_ref()
                && snap.monsters.iter().any(|m| {
                    m.active
                        && m.monster_id == hovered_id
                        && !self.hud_sync.hud_state.is_allied_with_local(m.team_index)
                        && !m.is_ambient
                })
            {
                return M3CursorKind::Attack;
            }
        }
        if self.hud_sync.hud_state.minimap_pen_active {
            return M3CursorKind::Hand;
        }
        M3CursorKind::Default
    }

    pub(super) fn sync_hud_cursor(&mut self) {
        self.hud_sync.hud_state.cursor =
            if self.render_host.suppress_hud_cursor || self.render_host.dev_console.is_open() {
                None
            } else {
                self.input.mouse.map(|pos| M3HudCursor {
                    pos,
                    kind: self.active_cursor_kind(),
                })
            };
    }

    pub(super) fn cancel_active_mouse_input(&mut self) {
        self.input.middle_drag_last = None;
        self.input.right_orbit_drag = None;
        self.input.minimap_click_location = None;
        self.input.minimap_order_drag = false;
        self.input.mouse_input.clear_buttons();
        self.input.hud_left_down = false;
        let _ = self.replay_hud_on_left_up();
        self.input.pending_clear_selection = false;
        self.hud_sync.hud_state.selection_box = None;
        self.hud_sync.hud_state.formation_line = None;
        self.hud_sync.ground_markers.clear_preview();
        self.input.hovered_monster_id = None;
        if let Some(scene) = self.render_host.scene.as_mut() {
            scene.hud.cancel_input();
        }
    }
}

impl GameScene for M3WindowApp {
    fn opening_title(&self) -> Option<String> {
        Some(self.title())
    }

    fn hides_system_cursor(&self) -> bool {
        self.render_host.has_custom_cursor && !self.render_host.dev_console.is_open()
    }

    fn dev_console_open(&self) -> bool {
        self.render_host.dev_console.is_open()
    }

    fn on_window(&mut self, _host: &ShellHost, window: &std::sync::Arc<winit::window::Window>) {
        self.render_host.window = Some(std::sync::Arc::clone(window));
        if self.hides_system_cursor() {
            window.set_cursor_visible(false);
            self.render_host.os_cursor_hidden = true;
        }
    }

    fn finish(&mut self) {
        self.set_os_cursor_visible(true);
        self.audio.stop_all();
        if let Some(rm) = self.render_host.ragdolls.as_mut() {
            rm.clear();
        }
        if let Some(net) = self.net.take() {
            net.leave();
            return;
        }
        if !self.is_replay
            && let Some(rec) = self.recording.as_mut()
        {
            rec.write_last_recording(self.sim_tick, None);
        }
    }

    fn on_event(&mut self, host: &mut ShellHost, event_loop: &ActiveEventLoop, event: WindowEvent) {
        host.scene_event(self, event_loop, event);
    }

    fn on_wait(&mut self, host: &mut ShellHost, event_loop: &ActiveEventLoop) {
        host.scene_wait(self, event_loop);
    }

    fn game_tick(&self) -> Option<u32> {
        Some(self.sim_tick)
    }

    fn release_gpu(&mut self) -> bool {
        self.set_os_cursor_visible(true);
        self.render_host.window = None;
        self.render_host.scene = None;
        self.render_host.depth = None;
        self.render_host.scene_scale = None;
        true
    }
}

impl FrameScene for M3WindowApp {
    fn title(&self) -> String {
        if self.net.is_some() {
            format!(
                "Myth III — {} ({}) (network game)",
                self.map.mesh_name, self.map.mesh.mesh.mesh_id
            )
        } else {
            format!(
                "Myth III — {} ({})",
                self.map.mesh_name, self.map.mesh.mesh.mesh_id
            )
        }
    }

    fn window_event(&mut self, event: &WindowEvent, size: (u32, u32)) {
        self.render_host.size = size;
        let console_open = self.render_host.dev_console.is_open();
        match event {
            WindowEvent::CursorEntered { .. } => {
                self.set_os_cursor_visible(console_open);
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.set_os_cursor_visible(console_open);
                let (x, y) = (position.x as f32, position.y as f32);
                self.input.mouse = Some((x, y));
                self.input.mouse_input.cursor =
                    (position.x.floor() as i32, position.y.floor() as i32);
                if console_open {
                    return;
                }
                if self.input.middle_drag_last.is_some() {
                    self.middle_mouse_drag(x, y);
                } else if self.input.right_orbit_drag.is_some() {
                    self.right_mouse_drag(x, y);
                } else if self.replay_hud_on_move(x, y, size) {
                } else {
                    let ui = self.ui_for_size(size);
                    if let Some(scene) = self.render_host.scene.as_mut() {
                        let action = scene.hud.on_mouse_move(x, y, ui, &self.hud_sync.hud_state);
                        self.apply_hud_action(action);
                    }
                    if !self.input.mouse_input.left
                        && !self.input.mouse_input.right
                        && !self.input.hud_left_down
                    {
                        self.update_hover(x, y);
                    }
                }
            }
            WindowEvent::MouseInput { state, .. } if console_open => {
                if *state == ElementState::Released {
                    self.cancel_active_mouse_input();
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                if let Some((x, y)) = self.input.mouse {
                    let ui = self.ui_for_size(size);
                    let pressed = *state == ElementState::Pressed;
                    if pressed {
                        if self.replay_hud_on_left_down(x, y, size) {
                            return;
                        }
                        let option = self.input.keys.is_down(crate::controls::MythKey::OPTION);
                        if self.can_issue_minimap_left_order(option)
                            && self.is_cursor_over_minimap(x, y)
                        {
                            if let Some(point) = self.minimap_order_point_at(x, y) {
                                self.input.minimap_click_location = Some(point);
                                self.input.minimap_order_drag = true;
                                self.input.mouse_input.press(true);
                            }
                            return;
                        }
                        let hud_action = if let Some(scene) = self.render_host.scene.as_mut() {
                            scene.hud.on_mouse_down(x, y, ui, &self.hud_sync.hud_state)
                        } else {
                            let layout = self.fallback_hud_layout(ui);
                            let (lx, ly) = ui.to_logical(x, y);
                            layout.hit_test(
                                lx as f32,
                                ly as f32,
                                self.hud_sync.hud_state.overhead_map_visible,
                                self.hud_sync.hud_state.status_bar_visible,
                                self.map.mesh.mesh.cell_width,
                                self.map.mesh.mesh.cell_height,
                            )
                        };
                        if hud_action != M3HudAction::None {
                            self.input.hud_left_down = true;
                            self.apply_hud_action(hud_action);
                        } else {
                            self.input.mouse_input.press(true);
                        }
                    } else if self.replay_hud_on_left_up() {
                    } else if self.input.hud_left_down {
                        self.input.hud_left_down = false;
                        if let Some(scene) = self.render_host.scene.as_mut() {
                            let hud_action =
                                scene.hud.on_mouse_up(x, y, ui, &self.hud_sync.hud_state);
                            self.apply_hud_action(hud_action);
                        }
                    } else {
                        self.input.mouse_input.release(true);
                    }
                } else if *state == ElementState::Released {
                    let _ = self.replay_hud_on_left_up();
                    self.input.hud_left_down = false;
                    self.input.mouse_input.release(true);
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Right,
                ..
            } => match state {
                ElementState::Pressed => {
                    if self
                        .input
                        .mouse
                        .is_some_and(|(x, y)| self.replay_hud_contains(x, y, size))
                    {
                        return;
                    }
                    self.handle_right_mouse_press();
                }
                ElementState::Released => self.handle_right_mouse_release(),
            },
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Middle,
                ..
            } => match state {
                ElementState::Pressed => {
                    self.input.middle_drag_last = self.input.mouse;
                }
                ElementState::Released => {
                    self.input.middle_drag_last = None;
                }
            },
            WindowEvent::CursorLeft { .. } => {
                if self.keep_cursor_in_window() {
                    return;
                }
                self.set_os_cursor_visible(true);
                self.input.mouse = None;
                self.input.middle_drag_last = None;
                self.input.right_orbit_drag = None;
                let _ = self.replay_hud_on_left_up();
            }
            WindowEvent::Focused(true) => {
                self.render_host.focused = true;
            }
            WindowEvent::Focused(false) => {
                self.render_host.focused = false;
                self.set_os_cursor_visible(true);
                self.input.mouse = None;
                self.input.middle_drag_last = None;
                self.input.right_orbit_drag = None;
                self.input.minimap_click_location = None;
                self.input.minimap_order_drag = false;
                self.input.pending_waypoints.clear();
                self.input.last_formation_press = None;
                self.input.keys = HeldKeys::default();
                self.volume_adjust.reset();
                self.update_dialogue_history_open(None);
                self.input.wheel.clear();
                self.input.wheel_notches.clear();
                self.camera_rig.observer.stop();
                self.input.mouse_input.clear_buttons();
                self.input.hud_left_down = false;
                let _ = self.replay_hud_on_left_up();
                self.input.pending_clear_selection = false;
                self.hud_sync.hud_state.selection_box = None;
                self.hud_sync.hud_state.formation_line = None;
                self.hud_sync.ground_markers.clear_preview();
                if let Some(scene) = self.render_host.scene.as_mut() {
                    scene.hud.cancel_input();
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.input.winit_modifiers = modifiers.state();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if self.handle_dev_console_key(event) {
                    return;
                }
                let code = match event.physical_key {
                    PhysicalKey::Code(code) => Some(code),
                    PhysicalKey::Unidentified(_) => None,
                };
                if self.chat_input.is_some() {
                    self.handle_chat_key(code, event.state, event.text.as_deref());
                    return;
                }
                let mapped = crate::app::input::myth_key_for_event(
                    event,
                    self.input.controls.options.system_keyboard_layout,
                );
                self.handle_key_input_with(code, mapped, event.state, event.repeat);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if self.render_host.dev_console.is_open() {
                    let notches = self.input.wheel_notches.push(*delta);
                    if notches != 0 {
                        self.render_host.dev_console.handle_mouse_wheel(notches);
                    }
                    return;
                }
                let notches = self.input.wheel_notches.push(*delta);
                if notches != 0 {
                    let up = if notches > 0 { 1.0 } else { -1.0 };
                    for _ in 0..notches.unsigned_abs() {
                        self.wheel_notch(up);
                    }
                }
            }
            _ => {}
        }
    }

    fn frame(&mut self, frame: SceneFrame<'_>) {
        self.render_host.size = frame.size;
        self.render_host.ui = frame.ui;
        let now = Instant::now();
        self.render_host.frame_timing.record(now);
        let frame_start = now;
        self.tick_to(now);
        self.poll_volume_adjustment();
        if self.hud_sync.entry_fade.is_some_and(|f| f.is_done(now)) {
            self.hud_sync.entry_fade = None;
        }
        let wall_dt = now
            .saturating_duration_since(self.render_host.last_ragdoll_frame)
            .as_secs_f32();
        self.render_host.last_ragdoll_frame = now;
        if let Some(rm) = self.render_host.ragdolls.as_mut()
            && let Some(snap) = self.latest_snapshot.as_ref()
        {
            let sim_dt = if self.hud_sync.hud_state.paused
                || self
                    .hud_sync
                    .end_game
                    .as_ref()
                    .is_some_and(M3EndGame::is_fading)
            {
                0.0
            } else {
                wall_dt * (f32::from(GAME_SPEEDS[self.speed_index]) / 256.0)
            };
            rm.sync_and_step(
                &self.map.archive,
                &self.map.mesh,
                snap,
                self.prev_snapshot.as_ref(),
                self.render_alpha,
                sim_dt,
            );
        }
        self.fps
            .frame_presented(self.machine_clock.elapsed().as_millis() as u32);
        self.sync_fps_text();

        self.sync_hud_cursor();
        self.sync_replay_theater_for_render();
        self.sync_broadcast_hud_for_render();
        let spectator_status = self.spectator_status();
        let hide_game_hud = self.broadcast_clean_obs();
        let target_object_ring = self.active_target_object_ring();
        let show_all_status_bars = self.show_all_status_bars();
        let _render_phase = crate::app::guard::enter_phase(crate::app::guard::HangPhase::M3Render);
        let scene_scale = mandrake_render::SceneScaleTarget::ensure(
            &mut self.render_host.scene_scale,
            frame.device,
            frame.size,
            self.args.resolution_scale,
            frame.formats.scene,
            frame.formats.interface,
        );
        let depth = match scene_scale {
            Some(scaled) => scaled.depth_view(),
            None => {
                if self
                    .render_host
                    .depth
                    .as_ref()
                    .is_none_or(|(s, _)| *s != frame.size)
                {
                    let view = crate::render_passes::create_depth_view(
                        frame.device,
                        frame.size.0,
                        frame.size.1,
                    );
                    self.render_host.depth = Some((frame.size, view));
                }
                let Some((_, depth)) = self.render_host.depth.as_ref() else {
                    return;
                };
                depth
            }
        };

        let map = &self.map;
        let live_sim = self.sim.is_some();
        let scene = self.render_host.scene.get_or_insert_with(|| {
            let mut built = M3GpuScene::new_with_streaming(
                frame.device,
                frame.queue,
                map,
                frame.formats.scene,
                frame.formats.interface,
                frame.size,
                live_sim,
                self.args.async_streaming_enabled(),
                self.args.stream_budget_mb_value(),
            );
            built.set_enhanced_fire(
                frame.device,
                frame.queue,
                &map.archive,
                self.args.fire_enhanced_enabled(),
            );
            built.set_point_light_shadows_enabled(
                self.args.lighting != Some(crate::args::Lighting::Off),
            );
            built.set_ao_config(self.render_host.ao_config);
            if let Some(sim) = self.sim.as_ref() {
                if built.streamer.is_enabled() {
                    built.prewarm_sim_assets_streaming(map, sim, frame.device, frame.queue);
                } else {
                    built.prewarm_sim_assets(map, sim, frame.device, frame.queue);
                }
            }
            if let Some(rm) = self.render_host.ragdolls.as_mut() {
                built.sync_shared_skmds_to_ragdolls(rm);
            }
            let active_units = self
                .latest_snapshot
                .as_ref()
                .map_or(built.unit_count, |s| s.monsters.iter().filter(|m| m.active).count());
            println!(
                "Myth III window: {} ('{}', {}): {} scenery, {} units, {} grsp, {} local lights (Esc to quit)",
                map.mesh.mesh.mesh_id,
                map.mesh_name,
                if self.is_replay {
                    "replay"
                } else if self.net.is_some() {
                    "network"
                } else {
                    "live solo"
                },
                built.scen_count,
                active_units,
                built.grsp_count(),
                built.local_lights.len(),
            );
            built
        });

        if let Some(enhanced) = self.render_host.pending_enhanced_fire.take() {
            scene.set_enhanced_fire(frame.device, frame.queue, &self.map.archive, enhanced);
        }

        match self.pending_scene_jump_reset.take() {
            Some(M3SceneJumpReset::RewindAll) => scene.reset_for_rewind(frame.queue, &self.map),
            Some(M3SceneJumpReset::ForwardVfx) => scene.reset_transient_vfx(),
            None => {}
        }
        if !self.pending_blood_marks.is_empty() || !self.pending_ground_stains.is_empty() {
            scene.paint_stains(
                frame.queue,
                &self.map,
                &self.pending_blood_marks,
                &self.pending_ground_stains,
            );
            self.pending_blood_marks.clear();
            self.pending_ground_stains.clear();
        }
        if let Some(snap) = self.latest_snapshot.as_ref() {
            self.hud_sync.hud_units_cache.sync(
                &mut self.hud_sync.hud_state,
                &self.map.mesh.mesh,
                self.snapshot_rev,
                self.prev_snapshot.as_ref(),
                snap,
                self.render_alpha,
                &self.input.selected_unit_ids,
                &mut self.input.selected_set_scratch,
                self.input.hovered_monster_id,
                show_all_status_bars,
            );
        }
        self.hud_sync.ground_markers.fill_active_markers(
            self.hud_sync.marker_tick,
            &mut self.hud_sync.ground_markers_scratch,
        );
        let saved_fade = self.hud_sync.hud_state.fade;
        let entry_alpha = self.hud_sync.entry_fade.map_or(0.0, |f| f.alpha(now));
        self.hud_sync.hud_state.fade = compose_entry_fade(saved_fade, entry_alpha);
        scene.set_target_object_highlight(target_object_ring);
        scene.set_show_all_status_bars(show_all_status_bars);
        scene.set_ao_config(self.render_host.ao_config);
        let broadcast_hud = spectator_status.as_ref().and_then(|status| {
            self.broadcast_hud
                .as_ref()
                .filter(|b| b.state.is_hud_drawn())
                .map(|b| (&b.state, status, &b.stats, &b.kill_feed))
        });
        let replay_hud = self
            .is_replay
            .then(|| {
                self.net
                    .is_none()
                    .then(|| {
                        self.replay_theater
                            .as_ref()
                            .filter(|t| t.state.visible)
                            .map(|t| (&t.state, &t.stats, &t.kill_feed))
                    })
                    .flatten()
            })
            .flatten();
        let console_cursor = crate::dev_console::DevConsole::cursor_blink_visible(
            self.machine_clock.elapsed().as_millis() as u64,
        );
        let dev_console = self
            .render_host
            .dev_console
            .is_open()
            .then_some((&self.render_host.dev_console, console_cursor));
        if frame.flush_streaming {
            scene.drain_streaming_sync(frame.device, frame.queue);
        } else {
            scene.pump_streaming(frame.device, frame.queue);
        }
        scene.render_scaled(super::scene::M3FrameRenderParams {
            device: frame.device,
            queue: frame.queue,
            encoder: frame.encoder,
            color: frame.color,
            interface: frame.interface,
            depth,
            scene_scale,
            ui: frame.ui,
            ui_filter: self.render_host.ui_filter,
            camera: &self.camera_rig.render_camera,
            map: &self.map,
            snapshot: self.latest_snapshot.as_ref(),
            prev_snapshot: self.prev_snapshot.as_ref(),
            alpha: self.render_alpha,
            hud_state: &self.hud_sync.hud_state,
            ground_markers: &self.hud_sync.ground_markers_scratch,
            sim_tick: self.sim_tick,
            ragdolls: self.render_host.ragdolls.as_mut(),
            replay_hud,
            broadcast_hud,
            hide_game_hud,
            dev_console,
        });
        self.hud_sync.hud_state.fade = saved_fade;
        if let Some(entry_fade) = &mut self.hud_sync.entry_fade {
            entry_fade.mark_first_frame_drawn(Instant::now());
        }
        if let Some(budget) = self.render_host.frame_budget.as_mut() {
            let elapsed_ms = frame_start.elapsed().as_secs_f32() * 1000.0;
            let ragdoll_stats = self
                .render_host
                .ragdolls
                .as_ref()
                .map(M3RagdollManager::last_stats);
            if budget.record(Instant::now(), elapsed_ms, ragdoll_stats) {
                self.exit = true;
            }
        }
    }

    fn wants_exit(&self) -> bool {
        self.exit
    }

    fn submitted(&mut self, submit_ms: f32, present_ms: f32) {
        if let Some(budget) = self.render_host.frame_budget.as_mut() {
            budget.record_submit(submit_ms, present_ms);
        }
    }

    fn shot_info(&self, size: (u32, u32)) -> crate::screenshot::ShotInfo {
        let o = self
            .camera_rig
            .camera_control
            .observer(&self.camera_rig.observer, self.camera_frame());
        let c = &self.camera_rig.render_camera;
        crate::screenshot::ShotInfo {
            film: self.args.replay.clone(),
            mesh: self.map.mesh_name.clone(),
            mesh_id: self.map.mesh.mesh.mesh_id.to_string(),
            difficulty: Some(
                self.sim
                    .as_ref()
                    .map_or(self.args.difficulty, |s| s.difficulty),
            ),
            tick: self.sim_tick,
            subtitle: self
                .hud_sync
                .hud_state
                .subtitle
                .as_ref()
                .map(|s| s.as_bytes().to_vec()),
            size,
            observer: [o.x, o.y, o.z, o.facing, o.pitch, o.zoom],
            view_camera: [
                c.target[0],
                c.target[1],
                c.target[2],
                c.distance,
                c.yaw,
                c.pitch,
            ],
            game_speed: GAME_SPEEDS[self.speed_index],
            paused: self.hud_sync.hud_state.paused,
            selection: self
                .input
                .selected_unit_ids
                .iter()
                .map(|&id| id.max(0) as u32)
                .collect(),
            fraction: 0,
            sampling: crate::screenshot::ShotInfo::sampling_name(self.args.sampling),
            fog: self.args.fog.unwrap_or(crate::args::Fog::Engine),
            fog_seconds: 0.0,
            reflection_soft_edge: false,
            hover: self.input.mouse,
            caps_lock: self.input.caps_lock_key.is_down(),
            overhead_map: self.hud_sync.hud_state.overhead_map_visible,
            ui_scale: crate::screenshot::ShotInfo::ui_scale_name(self.render_host.ui),
            argv: std::env::args().collect(),
            cwd: std::env::current_dir().ok(),
        }
    }

    fn print_line(&mut self, line: &str) {
        if crate::screenshot::is_saved_line(line) {
            self.notify_screenshot_saved();
        } else if let Some(reason) = crate::screenshot::failed_reason(line) {
            self.show_popup(
                "Screenshot Failed".to_owned(),
                Some(reason.to_owned()),
                M3_POPUP_ACTION_HOLD_TICKS,
            );
        } else if !line.is_empty() {
            self.show_popup(line.to_owned(), None, M3_POPUP_ACTION_HOLD_TICKS);
        }
    }

    fn flush_last_recording(&mut self) -> Option<std::path::PathBuf> {
        let rec = self.recording.as_mut()?;
        rec.write_last_recording(self.sim_tick, None)
    }

    fn current_camera(&self) -> Option<[f32; 6]> {
        let c = &self.camera_rig.camera;
        Some([
            c.target[0],
            c.target[1],
            c.target[2],
            c.distance,
            c.yaw,
            c.pitch,
        ])
    }

    fn take_fps_cap_override(&mut self) -> Option<crate::app::fps_cap::FpsCap> {
        self.render_host.fps_cap_override.take()
    }

    fn take_ui_zoom_override(&mut self) -> Option<u16> {
        self.render_host.ui_zoom_override.take()
    }
}
