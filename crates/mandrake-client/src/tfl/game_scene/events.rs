use crate::app::game_scene::{FrameScene, GameScene, SceneFrame};
use crate::app::shell::ShellHost;
use crate::clock::Instant;
use crate::controls::{ControlAction, HeldKeys};
use crate::tfl_frame_parts::Part;
use crate::tfl_game::TflReplay;
use crate::tfl_hud::TflHud;
use tracing::info;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::keyboard::{KeyCode, PhysicalKey};

use super::super::input::KeyIn;
use super::super::shell::TflApp;
use super::{GameView, LiveGame, TICK};

enum PointerPreamble {
    Consumed,
    Continue { replay_hud_moved_consumed: bool },
}

impl TflApp {
    fn wire_net_waker(&mut self, host: &ShellHost) {
        if let Some(waker) = host.net_waker()
            && let Some(menus) = self.menus.as_mut()
        {
            menus.ensure_waker(waker);
        }
    }

    pub(in crate::tfl) fn confined_cursor_on_leave(
        &self,
        is_fullscreen: bool,
    ) -> Option<(f64, f64)> {
        #[cfg(not(target_arch = "wasm32"))]
        if self.sprite_gen.is_some() {
            return None;
        }
        if !is_fullscreen
            || !self.controls.options.confine_cursor
            || !self.focused
            || self.dev_console.is_open()
            || !self.game.as_ref().is_some_and(|g| !g.modal())
        {
            return None;
        }
        let (mx, my) = self.mouse?;
        crate::app::input::confined_cursor_target((mx as f32, my as f32), self.size)
    }

    fn keep_cursor_in_window(&mut self) -> bool {
        let Some(window) = self.window.clone() else {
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
        self.mouse = Some((x.floor() as i32, y.floor() as i32));
        true
    }

    fn handle_pointer_and_focus_preamble(
        &mut self,
        event: &WindowEvent,
        console_open: bool,
    ) -> PointerPreamble {
        let mut replay_hud_moved_consumed = false;
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse = Some((position.x.floor() as i32, position.y.floor() as i32));
                if !console_open {
                    if self.replay_hud_moved() {
                        replay_hud_moved_consumed = true;
                    } else {
                        self.bar_moved();
                    }
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if self.keep_cursor_in_window() {
                    return PointerPreamble::Consumed;
                }
                self.mouse = None;
                if let Some(theater) = self.game.as_mut().and_then(|g| g.film.theater.as_mut()) {
                    theater.state.hovered_tick = None;
                    theater.state.cursor_pos = None;
                }
            }
            WindowEvent::Focused(true) => {
                self.focused = true;
            }
            WindowEvent::Focused(false) => {
                self.focused = false;
                self.mouse = None;
            }
            _ => {}
        }
        PointerPreamble::Continue {
            replay_hud_moved_consumed,
        }
    }

    fn handle_keyboard_input(&mut self, event: &winit::event::KeyEvent) {
        if self.handle_dev_console_key(event) {
            return;
        }
        let mapped = crate::app::input::myth_key_for_event(
            event,
            self.controls.options.system_keyboard_layout,
        );
        if let Some(key) = mapped.filter(|&k| {
            k == crate::audio_out::VOLUME_DOWN_KEY || k == crate::audio_out::VOLUME_UP_KEY
        }) {
            match event.state {
                ElementState::Pressed => {
                    self.keys.press(key);
                    if !event.repeat {
                        self.poll_volume_adjustment();
                    }
                }
                ElementState::Released => {
                    self.keys.release(key);
                    self.poll_volume_adjustment();
                }
            }
            return;
        }
        let key_in = KeyIn {
            pressed: event.state == ElementState::Pressed,
            repeat: event.repeat,
            text: event.text.as_deref(),
        };
        if let PhysicalKey::Code(code) = event.physical_key {
            if self.live_key_with(code, mapped, key_in) {
                return;
            }
            if self.text_key(mapped, event) {
                return;
            }
            if code == KeyCode::F9 && event.state == ElementState::Pressed && !event.repeat {
                let on = crate::sprite_interp::toggle();
                println!("TFL: sprite in-betweens {}", if on { "on" } else { "off" });
                if let Some(game) = self.game.as_mut() {
                    game.world += 1;
                }
                return;
            }
            if code == KeyCode::Escape && event.state == ElementState::Pressed {
                if self.menus.is_some() {
                    self.leave_game();
                } else {
                    self.exit = true;
                }
                return;
            }
        } else if self.text_key(mapped, event) {
            return;
        }
        if let Some(key) = mapped {
            match event.state {
                ElementState::Pressed if !event.repeat => {
                    if key.0 == mandrake_view::selection::state::CAPS_LOCK_KEY as u8 {
                        self.caps_lock_key.press();
                    }
                    self.keys.press(key);
                    self.press(key);
                }
                ElementState::Pressed => {
                    self.keys.press(key);
                    let actions = self.controls.actions_for_press(key, &self.keys);
                    if self.game.as_ref().is_some_and(|g| g.live.is_some()) {
                        self.double_tap_event(key, &actions, true);
                    }
                    let mut delta = 0i16;
                    for action in actions {
                        match action {
                            ControlAction::DarkenLighting => {
                                delta -= crate::lighting::NIGHT_BRIGHTNESS_STEP;
                            }
                            ControlAction::BrightenLighting => {
                                delta += crate::lighting::NIGHT_BRIGHTNESS_STEP;
                            }
                            _ => {}
                        }
                    }
                    if delta != 0 {
                        self.adjust_night_brightness(delta);
                    }
                }
                ElementState::Released => self.keys.release(key),
            }
        }
    }

    fn handle_focus_lost(&mut self) {
        self.keys = HeldKeys::default();
        self.wheel.clear();
        self.wheel_notches.clear();
        if let Some(game) = self.game.as_mut() {
            game.observer.stop();
            game.volume_adjust.reset();
            if let Some(theater) = game.film.theater.as_mut() {
                theater.state.on_pointer_up();
            }
        }
    }

    fn handle_mouse_and_wheel_event(
        &mut self,
        event: &WindowEvent,
        replay_hud_moved_consumed: bool,
    ) {
        match event {
            WindowEvent::CursorMoved { .. } if replay_hud_moved_consumed => {}
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } if self.replay_hud_click() => {}
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } if self.replay_hud_release() => {}
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Right,
                ..
            } if self.replay_hud_contains_cursor() => {}
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } if self.bar_click() => {}
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } if self.bar_release() => {}
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Right,
                ..
            } if !self.controls.options.right_click_through_ui
                && self.right_click_blocked_by_ui() => {}
            WindowEvent::CursorMoved { .. }
            | WindowEvent::MouseInput { .. }
            | WindowEvent::ModifiersChanged(_)
                if self.game.as_ref().is_some_and(|g| {
                    g.live.is_some() || g.overlays.quit.is_some() || g.replay.is_some()
                }) =>
            {
                self.live_mouse(event);
            }
            WindowEvent::MouseWheel { delta, .. } if self.game.is_some() => {
                if self.dev_console.is_open() {
                    let notches = self.wheel_notches.push(*delta);
                    if notches != 0 {
                        self.dev_console.handle_mouse_wheel(notches);
                    }
                    return;
                }
                let notches = self.wheel_notches.push(*delta);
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
}

impl GameScene for TflApp {
    fn opening_title(&self) -> Option<String> {
        Some(self.title())
    }

    fn finish(&mut self) {
        self.end_live_game();
    }

    fn hides_system_cursor(&self) -> bool {
        !self.system_arrow && !self.dev_console.is_open()
    }

    fn dev_console_open(&self) -> bool {
        self.game.is_some() && self.dev_console.is_open()
    }

    fn on_window(&mut self, host: &ShellHost, window: &std::sync::Arc<winit::window::Window>) {
        self.window = Some(std::sync::Arc::clone(window));
        if self.hides_system_cursor() {
            window.set_cursor_visible(false);
        }
        self.wire_net_waker(host);
    }

    fn on_gpu(&mut self, host: &ShellHost, _late: bool) {
        self.wire_net_waker(host);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(overlay) = self.sprite_gen.as_mut() {
            overlay.is_integrated_or_cpu = matches!(
                host.gpu_device_type(),
                Some(wgpu::DeviceType::IntegratedGpu | wgpu::DeviceType::Cpu)
            );
        }
    }

    fn on_event(
        &mut self,
        host: &mut ShellHost,
        event_loop: &winit::event_loop::ActiveEventLoop,
        event: WindowEvent,
    ) {
        host.scene_event(self, event_loop, event);
    }

    fn on_wait(&mut self, host: &mut ShellHost, event_loop: &winit::event_loop::ActiveEventLoop) {
        self.wire_net_waker(host);
        host.scene_wait(self, event_loop);
        let net = self
            .game
            .as_ref()
            .and_then(|g| g.live.as_ref())
            .is_some_and(|l| l.game.is_net());
        let meta_active = self
            .menus
            .as_ref()
            .is_some_and(|m| m.metaserver.is_active());
        if (net || meta_active) && host.hidden() {
            if net {
                self.tick();
            } else if let Some(menus) = self.menus.as_mut()
                && let Some(launch) = menus.metaserver_step(None)
            {
                menus.pending = menus.pending.take().or(Some(launch));
            }
            event_loop.set_control_flow(winit::event_loop::ControlFlow::WaitUntil(
                crate::clock::Instant::now() + TICK / 4,
            ));
        }
    }

    fn on_wake(&mut self, host: &mut ShellHost) {
        self.wire_net_waker(host);
        if self.game.is_none()
            && let Some(menus) = self.menus.as_mut()
            && let Some(launch) = menus.metaserver_step(None)
        {
            menus.pending = menus.pending.take().or(Some(launch));
        }
    }

    fn game_tick(&self) -> Option<u32> {
        self.game.as_ref().and_then(|g| {
            g.replay
                .as_ref()
                .map(TflReplay::tick)
                .or_else(|| g.live.as_ref().map(|l| l.game.tick()))
        })
    }
}

impl FrameScene for TflApp {
    fn title(&self) -> String {
        self.window_title()
    }

    fn window_event(&mut self, event: &WindowEvent, size: (u32, u32)) {
        self.size = size;
        if let (WindowEvent::Focused(focused), Some(live)) = (
            event,
            self.game
                .as_ref()
                .and_then(|g| g.live.as_ref())
                .filter(|l| l.game.is_net()),
        ) {
            info!(
                "net: the window {} the focus at tick {}",
                if *focused { "has" } else { "lost" },
                live.game.tick()
            );
        }
        let console_open = self.game.is_some() && self.dev_console.is_open();
        let replay_hud_moved_consumed =
            match self.handle_pointer_and_focus_preamble(event, console_open) {
                PointerPreamble::Consumed => return,
                PointerPreamble::Continue {
                    replay_hud_moved_consumed,
                } => replay_hud_moved_consumed,
            };
        #[cfg(not(target_arch = "wasm32"))]
        if self.sprite_gen.is_some() {
            self.sprite_cache_event(event);
            return;
        }
        if self.game.is_none() {
            self.menu_event(event);
        }
        if let WindowEvent::ModifiersChanged(modifiers) = event {
            self.winit_modifiers = modifiers.state();
        }
        if console_open
            && matches!(
                event,
                WindowEvent::MouseInput { .. } | WindowEvent::CursorMoved { .. }
            )
        {
            if let WindowEvent::MouseInput {
                state: ElementState::Released,
                ..
            } = event
            {
                self.clear_console_mouse_buttons();
            }
            return;
        }
        match event {
            WindowEvent::KeyboardInput { event, .. } if self.game.is_some() => {
                self.handle_keyboard_input(event);
            }
            WindowEvent::Focused(false) => {
                self.handle_focus_lost();
            }
            _ => {
                self.handle_mouse_and_wheel_event(event, replay_hud_moved_consumed);
            }
        }
    }

    fn frame(&mut self, frame: SceneFrame<'_>) {
        self.frame_timing.record(Instant::now());
        #[cfg(target_arch = "wasm32")]
        {
            static FRAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            if n.is_power_of_two() || n.is_multiple_of(1800) {
                info!(
                    "web: TFL frame {n}, menus {}, game {}",
                    self.menus.is_some(),
                    self.game.is_some()
                );
            }
        }
        self.draw(frame);
    }

    fn wants_exit(&self) -> bool {
        self.exit
    }

    fn submitted(&mut self, submit_ms: f32, present_ms: f32) {
        if let Some(p) = self.parts.as_mut() {
            p.add(Part::Submit, submit_ms);
            p.add(Part::Present, present_ms);
        }
    }

    fn shot_info(&self, size: (u32, u32)) -> crate::screenshot::ShotInfo {
        let game = self.game.as_ref();
        let tick = game.map_or(0, |g| match g.live.as_ref() {
            Some(live) => live.game.tick(),
            None => g.replay.as_ref().map_or(0, TflReplay::tick),
        });
        let observer = game.map(GameView::observer_state);
        let camera = game.map(|g| {
            if g.interp.smooth {
                &g.interp.render_camera
            } else {
                &g.camera
            }
        });
        let hud = game.and_then(|g| g.hud.as_ref());
        let ui_scale = self.ui.and_then(crate::screenshot::ShotInfo::ui_scale_name);
        crate::screenshot::ShotInfo {
            film: self.args.replay.clone(),
            mesh: game.map_or_else(|| "tfl-menus".to_owned(), |g| g.map.mesh_name.clone()),
            mesh_id: game.map_or_else(String::new, |g| g.map.mesh.mesh_id.to_string()),
            difficulty: game
                .and_then(|g| g.replay.as_ref())
                .and_then(TflReplay::sim)
                .map(|s| s.difficulty),
            tick,
            subtitle: hud.and_then(|h| crate::screenshot::newest_subtitle(h.console_log())),
            size,
            observer: observer.map_or([0.0; 6], |o| [o.x, o.y, o.z, o.facing, o.pitch, o.zoom]),
            view_camera: camera.map_or([0.0; 6], |c| {
                [
                    c.target[0],
                    c.target[1],
                    c.target[2],
                    c.distance,
                    c.yaw,
                    c.pitch,
                ]
            }),
            game_speed: game.map_or(256, |g| g.speed.speed()),
            paused: game.is_some_and(|g| g.paused),
            selection: game
                .and_then(|g| g.live.as_ref())
                .map_or_else(Vec::new, |l| {
                    l.selection.selected.iter().map(|&s| s as u32).collect()
                }),
            fraction: game.map_or(0, |g| g.interp.fraction),
            sampling: crate::screenshot::ShotInfo::sampling_name(self.view.sampling),
            fog: if self.view.extras.fog {
                crate::args::Fog::On
            } else {
                crate::args::Fog::Off
            },
            fog_seconds: 0.0,
            reflection_soft_edge: self.view.reflection_soft_edge,
            hover: game
                .filter(|g| g.interp.hover.hovered().is_some())
                .and(self.mouse)
                .map(|(x, y)| (x as f32, y as f32)),
            caps_lock: self.caps_lock().is_some(),
            overhead_map: hud.is_some_and(TflHud::map_shown),
            ui_scale,
            argv: std::env::args().collect(),
            cwd: std::env::current_dir().ok(),
        }
    }

    fn print_line(&mut self, line: &str) {
        if let Some(hud) = self.game.as_mut().and_then(|g| g.hud.as_mut()) {
            hud.print(line.as_bytes());
        }
    }

    fn flush_last_recording(&mut self) -> Option<std::path::PathBuf> {
        let live = self.game.as_mut()?.live.as_mut()?;
        match &mut live.game {
            LiveGame::Solo(solo) => solo.write_film().and_then(Result::ok),
            LiveGame::Net(_) => None,
        }
    }

    fn current_camera(&self) -> Option<[f32; 6]> {
        let g = self.game.as_ref()?;
        let c = if g.interp.smooth {
            &g.interp.render_camera
        } else {
            &g.camera
        };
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
        self.fps_cap_override.take()
    }

    fn take_ui_zoom_override(&mut self) -> Option<u16> {
        self.ui_zoom_override.take()
    }
}
