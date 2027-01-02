use crate::app::ClientApp;
use crate::{camera_control, controls};
use mandrake_view::camera::{FreecamInput, MAX_FREE_PITCH, ObserverController, myth_observer};
use tracing::{debug, info};
use winit::window::CursorGrabMode;

const FREECAM_KEY_Q: controls::MythKey = controls::MythKey(0x1f);
const FREECAM_KEY_W: controls::MythKey = controls::MythKey(0x20);
const FREECAM_KEY_E: controls::MythKey = controls::MythKey(0x21);
const FREECAM_KEY_A: controls::MythKey = controls::MythKey(0x2d);
const FREECAM_KEY_S: controls::MythKey = controls::MythKey(0x2e);
const FREECAM_KEY_D: controls::MythKey = controls::MythKey(0x2f);

#[derive(Clone, Debug, Default)]
pub(crate) struct FreecamState {
    pub(crate) active: bool,
    pub(crate) saved_normal: Option<ObserverController>,
    pub(crate) saved_freecam: Option<ObserverController>,
    pub(crate) velocities: [f32; 3],
    pub(crate) prev_eye: [f32; 3],
    pub(crate) cursor_captured: bool,
    pub(crate) ignore_first_motion: bool,
    pub(crate) dialog_has_input: bool,
}

impl ClientApp {
    pub(crate) fn freecam_allowed(&self) -> bool {
        self.net.is_none()
            || (self.sim.game_option_flags() & mandrake_common::game_options::COOPERATIVE != 0)
    }

    pub(crate) fn freecam_mouse_captured(&self) -> bool {
        self.freecam.active
            && self.focused
            && !self.sim_paused
            && !self.chat_typing()
            && !self.dev_console.is_open()
            && !self.freecam.dialog_has_input
            && !self
                .own_pause
                .as_ref()
                .is_some_and(crate::app::shell_menu::OwnPauseDialog::is_open)
            && !self.camera_control.user_camera_locked()
    }

    pub(crate) fn sync_freecam_cursor(&mut self) {
        let want = self.freecam_mouse_captured();
        if want != self.freecam.cursor_captured {
            if let Some(window) = self.window.as_ref() {
                if want {
                    window.set_cursor_visible(false);
                    if let Err(err) = window
                        .set_cursor_grab(CursorGrabMode::Locked)
                        .or_else(|_| window.set_cursor_grab(CursorGrabMode::Confined))
                    {
                        debug!("freecam cursor grab unavailable: {err}");
                    }
                } else {
                    let _ = window.set_cursor_grab(CursorGrabMode::None);
                    window.set_cursor_visible(true);
                }
            }
            self.freecam.ignore_first_motion = want;
            self.freecam.cursor_captured = want;
        }
    }

    pub(crate) fn release_freecam_cursor(&mut self) {
        if self.freecam.cursor_captured {
            if let Some(window) = self.window.as_ref() {
                let _ = window.set_cursor_grab(CursorGrabMode::None);
                window.set_cursor_visible(true);
            }
            self.freecam.cursor_captured = false;
            self.freecam.ignore_first_motion = false;
        }
    }

    pub(crate) fn set_dialog_has_input(&mut self, has_input: bool) {
        if self.freecam.dialog_has_input != has_input {
            self.freecam.dialog_has_input = has_input;
            self.sync_freecam_cursor();
        }
    }

    pub(crate) fn toggle_freecam_mode(&mut self) {
        if !self.freecam.active {
            self.disengage_auto_camera();
            self.freecam.saved_normal = Some(self.observer.clone());
            if let Some(saved) = self.freecam.saved_freecam.take() {
                self.observer = saved;
            } else {
                let (mut eye, elevation) = self.observer.eye_and_elevation();
                let mesh = &self.mesh_tag;
                let half_w = mesh.cell_width as f32 * 0.5;
                let half_d = mesh.cell_height as f32 * 0.5;
                let ground_height = mesh.terrain_height_at(half_w - eye[0], eye[2] + half_d);
                eye[1] = eye[1].max(ground_height + myth_observer::MIN_TERRAIN_CLEARANCE);
                self.observer.origin = eye;
                self.observer.base_elevation = elevation.clamp(-MAX_FREE_PITCH, MAX_FREE_PITCH);
                self.observer.zoom = 0.0;
                self.observer.stop();
            }
            self.freecam.active = true;
            self.freecam.velocities = [0.0; 3];
            self.freecam.prev_eye = self.observer.origin;
            self.wheel.clear();
            self.wheel_notches.clear();
            self.place_camera_at_observer();
            self.prev_camera_state = self.camera.current_state();
            self.render_camera = self.camera.clone();
            self.sync_freecam_cursor();
            info!("Free camera mode ON");
        } else {
            self.freecam.saved_freecam = Some(self.observer.clone());
            if let Some(normal) = self.freecam.saved_normal.take() {
                self.observer = normal;
            }
            self.freecam.active = false;
            self.freecam.velocities = [0.0; 3];
            self.place_camera_at_observer();
            self.prev_camera_state = self.camera.current_state();
            self.render_camera = self.camera.clone();
            self.sync_freecam_cursor();
            info!("Free camera mode OFF");
        }
    }

    pub(crate) fn on_mouse_motion(&mut self, dx: f32, dy: f32) {
        if !self.freecam_mouse_captured() {
            return;
        }
        if self.freecam.ignore_first_motion {
            self.freecam.ignore_first_motion = false;
            return;
        }
        self.observer.apply_freecam_look(dx, dy);
        self.place_camera_at_observer();
    }
    pub(crate) fn step_observer(&mut self, accepted: bool) {
        if self.following() {
            let visibility = self.minimap.as_ref().map(|m| &m.vis);
            camera_control::step_user_observer(
                &self.camera_control,
                &mut self.observer,
                Default::default(),
                visibility,
            );
            self.place_camera_at_observer();
            return;
        }
        if self.freecam.active {
            if self.camera_control.user_camera_locked() {
                return;
            }
            let input = if accepted && self.focused {
                let axis = |pos: controls::MythKey, neg: controls::MythKey| {
                    (self.held_keys.is_down(pos) as u8 as f32)
                        - (self.held_keys.is_down(neg) as u8 as f32)
                };
                FreecamInput {
                    forward: axis(FREECAM_KEY_W, FREECAM_KEY_S),
                    left: axis(FREECAM_KEY_A, FREECAM_KEY_D),
                    up: axis(FREECAM_KEY_E, FREECAM_KEY_Q),
                    boost: self.held_keys.is_down(controls::MythKey::SHIFT),
                }
            } else {
                FreecamInput::default()
            };
            self.observer
                .step_freecam(&mut self.freecam.velocities, input);
            self.place_camera_at_observer();
            return;
        }
        if !self.camera_control.user_camera_locked() {
            self.step_touch_camera();
        }
        let keys = if accepted {
            self.controls.keyboard_axes(&self.held_keys)
        } else {
            Default::default()
        };
        let edge = if accepted
            && self.cursor_in_window
            && !self.mouse_left_down
            && !self.dev_console.is_open()
        {
            let options = self.controls.options;
            if options.top_corners_rotate_camera {
                self.not_implemented
                    .report("option top_corners_rotate_camera");
            }
            if options.bottom_corners_orbit_camera {
                self.not_implemented
                    .report("option bottom_corners_orbit_camera");
            }
            match options.horiz_mouse_movement {
                controls::HorizMouseMovement::Rotate => {
                    self.not_implemented.report(
                        "option horiz_mouse_movement = \"rotate\" (the side edges move instead)",
                    );
                }
                controls::HorizMouseMovement::Orbit => {
                    self.not_implemented.report(
                        "option horiz_mouse_movement = \"orbit\" (the side edges move instead)",
                    );
                }
                controls::HorizMouseMovement::Ignored | controls::HorizMouseMovement::Move => {}
            }
            controls::edge_scroll_axes(
                self.current_cursor_pos.0,
                self.current_cursor_pos.1,
                self.width as f32,
                self.height as f32,
                &options,
            )
        } else {
            Default::default()
        };
        let wheel = self.wheel.tick(self.controls.options.mouse_wheel);
        let axes = controls::sum_axes(&[keys, edge, wheel]);
        if crate::director_bridge::axes_nonzero(axes) {
            self.disengage_auto_camera();
        }
        if self.director.is_active() && !self.camera_control.user_camera_locked() {
            return;
        }
        self.observer.zoom_locked = self.held_keys.modifiers().shift;
        let visibility = self.minimap.as_ref().map(|m| &m.vis);
        if self.camera_control.explored_only && visibility.is_none() {
            self.not_implemented
                .report("explored-only camera limit without an overhead map");
        }
        camera_control::step_user_observer(
            &self.camera_control,
            &mut self.observer,
            axes,
            visibility,
        );
        if !self.camera_control.user_camera_locked() {
            self.step_touch_follow();
        }
        self.place_camera_at_observer();
    }

    pub(crate) fn auto_camera_allowed(&self) -> bool {
        self.is_spectator() || self.replay.is_some()
    }

    fn sync_broadcast_auto_camera(&mut self) {
        if let Some(b) = self.broadcast_hud.as_mut() {
            b.state.auto_camera_enabled = self.director.is_enabled();
        }
    }

    pub(crate) fn engage_auto_camera(&mut self) {
        if !self.auto_camera_allowed()
            || self.freecam.active
            || self.camera_control.user_camera_locked()
        {
            return;
        }
        self.director.engage(&self.observer);
        self.sync_broadcast_auto_camera();
    }

    pub(crate) fn disengage_auto_camera(&mut self) {
        if self.director.is_active() {
            self.director.disengage();
            self.sync_broadcast_auto_camera();
        }
    }

    pub(crate) fn toggle_auto_camera(&mut self) {
        if !self.auto_camera_allowed() || self.camera_control.user_camera_locked() {
            return;
        }
        if self.freecam.active {
            self.toggle_freecam_mode();
        }
        let on = self.director.toggle(&self.observer);
        self.sync_broadcast_auto_camera();
        info!("Auto-Camera {}", if on { "ON" } else { "OFF" });
    }

    pub(crate) fn direct_or_glide_minimap(&mut self, point: (i32, i32)) {
        if self.freecam.active || self.camera_control.user_camera_locked() {
            return;
        }
        let pos = self
            .camera_frame()
            .from_engine([point.0 as f32, point.1 as f32, 0.0]);
        self.director
            .direct_or_glide(pos[0], pos[2], self.sim.current_tick, &self.observer);
        self.sync_broadcast_auto_camera();
    }

    pub(crate) fn step_auto_camera(&mut self, dt_secs: f32) {
        if !self.director.is_active()
            || self.freecam.active
            || self.camera_control.user_camera_locked()
            || self.following()
        {
            return;
        }
        let kill_feed = self
            .broadcast_hud
            .as_ref()
            .map(|b| &b.kill_feed)
            .or_else(|| self.replay_theater.as_ref().map(|t| &t.kill_feed));
        let limits = self.camera_control.limits.as_ref();
        if self.director.step_myth2(
            &self.sim,
            &self.mesh_tag,
            kill_feed,
            dt_secs,
            &mut self.observer,
            limits,
        ) {
            self.place_camera_at_observer();
            self.prev_camera_state = self.camera.current_state();
        }
    }

    pub(crate) fn camera_frame(&self) -> mandrake_view::model_surfaces::WorldFrame {
        mandrake_view::model_surfaces::WorldFrame::new(
            self.mesh_tag.cell_width,
            self.mesh_tag.cell_height,
        )
    }

    pub(crate) fn seed_observer(&mut self, state: camera_control::ObserverState) {
        let frame = self.camera_frame();
        self.camera_control.seed(state, &mut self.observer, frame);
    }

    pub(crate) fn camera_after_tick(&mut self, tick: i32) {
        let frame = self.camera_frame();
        let cells = (
            i32::from(self.mesh_tag.cell_width),
            i32::from(self.mesh_tag.cell_height),
        );
        let runs =
            self.camera_control
                .after_tick(&mut self.sim, tick, &mut self.observer, frame, cells);
        for run in &runs {
            info!("Camera action (obmo) at tick {}: {run:?}", run.time);
        }
        if self.camera_control.flags & camera_control::FLAG_TRACK != 0 {
            self.not_implemented
                .report("camera control flag 4 (update_object_tracking)");
        }
        if self.camera_control.user_camera_locked() {
            self.place_camera_at_observer();
        }
    }

    fn following(&self) -> bool {
        self.frame_budget
            .as_ref()
            .is_some_and(|b| b.focus.is_some())
    }

    pub(crate) fn follow_unit(&mut self) {
        let Some(focus) = self.frame_budget.as_mut().and_then(|b| b.focus.as_mut()) else {
            return;
        };
        let unit = focus.unit();
        let Some(point) = focus.step(&self.sim) else {
            return;
        };
        if !self.camera_control.user_camera_locked() {
            let frame = self.camera_frame();
            let mut loc = self
                .camera_control
                .observer(&self.observer, frame)
                .location();
            loc.point = point;
            self.camera_control
                .set_observer_location(loc, &mut self.observer, frame);
            self.place_camera_at_observer();
        }
        let eye = self.camera.eye_position();
        let observer = self
            .camera_control
            .observer(&self.observer, self.camera_frame());
        if let Some(unit) = unit {
            info!(
                target: "frame_budget_follow",
                "tick {} unit {unit} point {},{} eye {:.3},{:.3},{:.3} observer {:?},{:?},{:?},{:?} \
                 view-camera {:?},{:?},{:?},{:?},{:?},{:?}",
                self.sim.current_tick,
                point.0,
                point.1,
                eye[0],
                eye[1],
                eye[2],
                observer.x,
                observer.y,
                observer.facing,
                observer.zoom,
                self.camera.target[0],
                self.camera.target[1],
                self.camera.target[2],
                self.camera.distance,
                self.camera.yaw,
                self.camera.pitch,
            );
        } else {
            info!(
                target: "frame_budget_follow",
                "tick {} focus point {},{} eye {:.3},{:.3},{:.3} observer {:?},{:?},{:?},{:?} \
                 view-camera {:?},{:?},{:?},{:?},{:?},{:?}",
                self.sim.current_tick,
                point.0,
                point.1,
                eye[0],
                eye[1],
                eye[2],
                observer.x,
                observer.y,
                observer.facing,
                observer.zoom,
                self.camera.target[0],
                self.camera.target[1],
                self.camera.target[2],
                self.camera.distance,
                self.camera.yaw,
                self.camera.pitch,
            );
        }
    }

    /// The page's two-finger drag (`touch_input`): the ground under the fingers stays under them.
    fn step_touch_camera(&mut self) {
        self.with_touch_host(|host, _, _| crate::touch_input::step_camera(host));
    }

    /// Following units from the page (`touch_input`), after the camera's other movement.
    fn step_touch_follow(&mut self) {
        let frame = self.camera_frame();
        self.with_touch_host(|host, engine, selection| {
            let mut focus = |units: &mut Vec<u32>| {
                units.retain(|&id| engine.monster_index_by_identifier(id as u16).is_some());
                let (mut sum, mut n) = ([0.0f32; 2], 0.0f32);
                for &id in units.iter() {
                    let Some(i) = engine.monster_index_by_identifier(id as u16) else {
                        continue;
                    };
                    let m = &engine.monsters[i];
                    let p = frame.from_engine([
                        m.position.0 as f32,
                        m.position.1 as f32,
                        m.object.z as f32,
                    ]);
                    sum = [sum[0] + p[0], sum[1] + p[2]];
                    n += 1.0;
                }
                (n > 0.0).then(|| [sum[0] / n, sum[1] / n])
            };
            crate::touch_input::step_follow(host, selection, &mut focus);
        });
    }

    fn with_touch_host(
        &mut self,
        f: impl FnOnce(
            &mut dyn crate::touch_input::TouchCameraHost,
            &mandrake_sim::engine_rng::EngineWorld,
            &[u32],
        ),
    ) {
        struct Host<'a> {
            observer: &'a mut mandrake_view::camera::ObserverController,
            camera: &'a mandrake_view::camera::Camera,
            mesh: &'a mandrake_tag::MeshTag,
            size: (u32, u32),
            control: &'a camera_control::CameraControl,
            visibility: Option<&'a crate::minimap::Visibility>,
        }
        impl crate::touch_input::TouchCameraHost for Host<'_> {
            fn ground_at(&self, at: (f32, f32)) -> Option<[f32; 2]> {
                let (o, d) = self.camera.screen_ray(at.0, at.1, self.size.0, self.size.1);
                crate::picking::ray_terrain_intersection(o, d, self.mesh).map(|p| [p[0], p[2]])
            }
            fn position(&self) -> ([f32; 2], f32) {
                (
                    [self.observer.origin[0], self.observer.origin[2]],
                    self.observer.yaw,
                )
            }
            fn shift(&mut self, dx: f32, dz: f32, orbit: f32) {
                camera_control::shift_user_observer(
                    self.control,
                    self.observer,
                    (dx, dz, orbit),
                    self.visibility,
                );
            }
        }
        let mut host = Host {
            observer: &mut self.observer,
            camera: &self.camera,
            mesh: &self.mesh_tag,
            size: (self.width, self.height),
            control: &self.camera_control,
            visibility: self.minimap.as_ref().map(|m| &m.vis),
        };
        f(&mut host, &self.sim.engine, &self.selected_unit_ids);
    }

    pub(crate) fn place_camera_at_observer(&mut self) {
        if self.freecam.active && !self.camera_control.user_camera_locked() {
            self.observer.apply_free_to(&mut self.camera);
            return;
        }
        let mesh = &self.mesh_tag;
        let half_w = mesh.cell_width as f32 * 0.5;
        let half_d = mesh.cell_height as f32 * 0.5;
        self.observer.apply_to(&mut self.camera, |x, z| {
            mesh.terrain_height_at(half_w - x, z + half_d)
        });
    }

    pub(crate) fn set_observer_location(&mut self, p: (i32, i32)) {
        if self.freecam.active || self.camera_control.user_camera_locked() {
            return;
        }
        let frame = self.camera_frame();
        let mut loc = self
            .camera_control
            .observer(&self.observer, frame)
            .location();
        loc.point = p;
        self.camera_control
            .set_observer_location(loc, &mut self.observer, frame);
        self.place_camera_at_observer();
        self.prev_camera_state = self.camera.current_state();
        self.render_camera = self.camera.clone();
        info!(
            "Overhead map click: view centre to world ({}, {})",
            p.0, p.1
        );
    }
}
