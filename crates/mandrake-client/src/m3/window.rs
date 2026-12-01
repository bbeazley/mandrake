use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use mandrake_common::FourCC;
use mandrake_m3_render::M3GroundMarkerDraw;
use mandrake_m3_sim::formations::{FormationDefinition, build_formation};
use mandrake_m3_sim::{
    M3CameraHint, M3GameOutcome, M3GameOutcomeKind, M3PlayerCommand, M3Sim, M3SimSnapshot,
};
use mandrake_rec::m3::{M3Recording, M3Thumbnail};
use mandrake_rec::saved_game::Snapshot;
use mandrake_view::camera::{Camera, CameraState, ObserverController};
use tracing::{info, warn};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};

use crate::app::game_scene::{FrameScene, GameScene, SceneFrame};
use crate::app::shell::{Shell, ShellHost, run_event_loop};
use crate::args::Args;
use crate::audio_out::AudioLink;
use crate::camera_control::CameraControl;
use crate::clock::Instant;
use crate::controls::{self, ControlAction, Controls, HeldKeys, WheelEffect, WheelState};
use crate::game_speed::GAME_SPEEDS;
use crate::headless_render::{Offscreen, headless_device};
use crate::m3_audio::{M3AudioPlayer, m3_listener};
use crate::m3_hud::{M3HudAction, M3HudState, M3ScreenFade, M3SubtitleTracker};
use crate::picking::{ray_terrain_intersection, unproject_cursor};
use crate::selection_input::{self, AttackGroundStep, Outcome, SelectionMachine};
use crate::ui_scale::{UiFilter, UiScale, UiScaleMode};

use super::effects::{M3GroundMarkerKind, M3GroundMarkers, m3_marker_kind_for_slot};
use super::hud_sync::{
    END_CELEBRATION_TICKS, M3CasualtyTracker, M3EndGame, M3EntryFade, M3UnitNameEntry,
    compose_entry_fade, compute_script_fade, initial_m3_hud_state, load_m3_unit_names,
    selected_summary_from_snapshot, subtitle_tracker_from_snapshot,
    team_vitality_pct_from_snapshot, update_hud_units_interpolated_with_set,
};
use super::map::{
    M3Map, init_m3_sim, load_m3_map, load_m3_map_by_id, place_camera_at, start_camera,
};
use super::picking::{
    M3MouseState, M3PickBoundsCache, M3SelectionWorld, command_for_bottom_button,
    facing_angle_between, monster_is_hidden_submerged_enemy, pick_monster_at_screen,
    world_to_m3_fixed,
};
use super::recording::M3LiveRecorder;
use super::scene::M3GpuScene;

pub(super) const OBSERVER_TICK: Duration = Duration::from_micros(33_333);
pub(super) const OBSERVER_CATCH_UP: Duration = Duration::from_millis(250);
pub(super) const DEFAULT_SPEED_INDEX: usize = 5;
pub(super) fn shortest_angle_delta(from: f32, to: f32) -> f32 {
    let mut d = (to - from).rem_euclid(std::f32::consts::TAU);
    if d > std::f32::consts::PI {
        d -= std::f32::consts::TAU;
    }
    d
}

pub(super) fn axes_nonzero(a: mandrake_view::camera::myth_observer::ObserverAxes) -> bool {
    a.forward != 0.0
        || a.left != 0.0
        || a.turn_left != 0.0
        || a.orbit_left != 0.0
        || a.zoom_in != 0.0
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct M3ScriptedCameraPan {
    pub(super) start_origin_xz: [f32; 2],
    pub(super) target_origin_xz: [f32; 2],
    pub(super) start_yaw: f32,
    pub(super) target_yaw: f32,
    pub(super) start_zoom: f32,
    pub(super) target_zoom: f32,
    pub(super) step: u32,
    pub(super) duration_ticks: u32,
}

impl M3ScriptedCameraPan {
    pub(super) fn from_hint(
        mesh: &mandrake_tag::mesh::MeshTag,
        observer: &ObserverController,
        hint: M3CameraHint,
    ) -> Self {
        let half_w = f32::from(mesh.cell_width) * 0.5;
        let half_d = f32::from(mesh.cell_height) * 0.5;
        let target_x = half_w - (hint.dest[0] as f32 / 512.0);
        let target_z = (hint.dest[1] as f32 / 512.0) - half_d;
        let facing_rad = (f32::from(hint.facing) / 65536.0) * std::f32::consts::TAU;
        let target_yaw =
            (facing_rad + std::f32::consts::FRAC_PI_2).rem_euclid(std::f32::consts::TAU);
        let target_zoom = hint.zoom.map_or(observer.zoom, |z| {
            (z as f32 / 65536.0).clamp(
                observer.min_zoom,
                mandrake_view::camera::myth_observer::MAX_ZOOM,
            )
        });
        let duration_ticks = if hint.duration_fixed > 0 {
            ((hint.duration_fixed as f32 / 65536.0) * 30.0)
                .round()
                .max(1.0) as u32
        } else {
            let dist_fixed =
                (target_x - observer.origin[0]).hypot(target_z - observer.origin[2]) * 512.0;
            let dist_ticks = (dist_fixed / 32.0).round() as u32;
            let angle_ticks = (shortest_angle_delta(observer.yaw, target_yaw).abs()
                / std::f32::consts::TAU
                * 65536.0
                / 512.0)
                .round() as u32;
            dist_ticks.max(angle_ticks).clamp(1, 180)
        };
        Self {
            start_origin_xz: [observer.origin[0], observer.origin[2]],
            target_origin_xz: [target_x, target_z],
            start_yaw: observer.yaw,
            target_yaw,
            start_zoom: observer.zoom,
            target_zoom,
            step: 0,
            duration_ticks,
        }
    }

    pub(super) fn advance(&mut self, observer: &mut ObserverController) -> bool {
        self.step = self.step.saturating_add(1);
        let t = (self.step as f32 / self.duration_ticks.max(1) as f32).clamp(0.0, 1.0);
        observer.origin[0] =
            self.start_origin_xz[0] + (self.target_origin_xz[0] - self.start_origin_xz[0]) * t;
        observer.origin[2] =
            self.start_origin_xz[1] + (self.target_origin_xz[1] - self.start_origin_xz[1]) * t;
        let yaw_delta = shortest_angle_delta(self.start_yaw, self.target_yaw);
        observer.yaw = (self.start_yaw + yaw_delta * t).rem_euclid(std::f32::consts::TAU);
        observer.zoom = self.start_zoom + (self.target_zoom - self.start_zoom) * t;
        observer.velocity = [0.0; 5];
        self.step >= self.duration_ticks
    }
}

pub(super) fn catch_up_from(last_tick: Instant, now: Instant) -> Instant {
    match now.checked_sub(OBSERVER_CATCH_UP) {
        Some(earliest) if earliest > last_tick => earliest,
        _ => last_tick,
    }
}

pub(super) fn camera_alpha(since_tick: Duration) -> f32 {
    (since_tick.as_secs_f32() / OBSERVER_TICK.as_secs_f32()).clamp(0.0, 1.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum M3OverlayRequest {
    Pause,
    Hints,
    Quicksave,
}

pub(super) struct M3WindowApp {
    pub(super) args: Args,
    pub(super) map: M3Map,
    pub(super) sim: Option<M3Sim>,
    pub(super) is_replay: bool,
    pub(super) recording: Option<M3LiveRecorder>,
    pub(super) managed_by_menus: bool,
    pub(super) pending_menu_overlay: Option<M3OverlayRequest>,
    pub(super) prev_snapshot: Option<M3SimSnapshot>,
    pub(super) latest_snapshot: Option<M3SimSnapshot>,
    pub(super) render_alpha: f32,
    pub(super) pending_blood_marks: Vec<mandrake_m3_sim::M3BloodMark>,
    pub(super) pending_ground_stains: Vec<mandrake_m3_sim::M3GroundStain>,
    pub(super) audio: M3AudioPlayer,
    pub(super) controls: Controls,
    pub(super) keys: HeldKeys,
    pub(super) wheel: WheelState,
    pub(super) mouse: Option<(f32, f32)>,
    pub(super) mouse_input: M3MouseState,
    pub(super) hud_left_down: bool,
    pub(super) pending_clear_selection: bool,
    pub(super) selection_machine: SelectionMachine,
    pub(super) size: (u32, u32),
    pub(super) ui: UiScale,
    pub(super) ui_filter: Option<UiFilter>,
    pub(super) camera: Camera,
    pub(super) camera_before: CameraState,
    pub(super) render_camera: Camera,
    pub(super) observer: ObserverController,
    pub(super) camera_control: CameraControl,
    pub(super) scripted_camera_pan: Option<M3ScriptedCameraPan>,
    pub(super) last_applied_camera_hint_tick: Option<u32>,
    pub(super) ground_markers: M3GroundMarkers,
    pub(super) ground_markers_scratch: Vec<M3GroundMarkerDraw>,
    pub(super) marker_tick: u32,
    pub(super) last_voice_tick: Option<u32>,
    pub(super) last_tick: Instant,
    pub(super) machine_clock: Instant,
    pub(super) fps: crate::hud::FpsDisplay,
    pub(super) sim_tick: u32,
    pub(super) speed_index: usize,
    pub(super) speed_accum: i32,
    pub(super) selected_unit_ids: Vec<i16>,
    pub(super) selected_set_scratch: std::collections::HashSet<i16>,
    pub(super) selectable_ids_scratch: std::collections::HashSet<i16>,
    pub(super) hovered_monster_id: Option<i16>,
    pub(super) control_groups: [Vec<i16>; 10],
    pub(super) unit_set_recording: bool,
    pub(super) active_formation: i16,
    pub(super) entry_fade: Option<M3EntryFade>,
    pub(super) end_game: Option<M3EndGame>,
    pub(super) subtitle_tracker: M3SubtitleTracker,
    pub(super) casualty_tracker: M3CasualtyTracker,
    pub(super) unit_names: HashMap<FourCC, M3UnitNameEntry>,
    pub(super) pick_bounds: M3PickBoundsCache,
    pub(super) hud_state: M3HudState,
    pub(super) scene: Option<M3GpuScene>,
    pub(super) depth: Option<((u32, u32), wgpu::TextureView)>,
    pub(super) exit: bool,
    #[cfg(test)]
    pub(super) dispatched_commands: Vec<M3PlayerCommand>,
    #[cfg(test)]
    pub(super) emitted_voice_events: Vec<mandrake_m3_sim::M3SoundEvent>,
    #[cfg(test)]
    pub(super) emitted_narrator_sounds: Vec<(u32, usize, FourCC)>,
}

impl M3WindowApp {
    pub(super) fn new(
        args: Args,
        map: M3Map,
        controls: Controls,
        audio_link: Option<AudioLink>,
        ui_filter: Option<UiFilter>,
    ) -> Self {
        let mut camera = start_camera(&map, &args);
        let mut observer = ObserverController::from_camera(&camera);
        observer.constants = crate::start_camera::load_observer_physics_constants(&map.archive);
        let teams = crate::start_camera::StartTeams {
            mode: 0,
            ..crate::start_camera::StartTeams::solo()
        };
        observer.min_zoom = crate::start_camera::start_min_zoom(&[], &teams, false);
        place_camera_at(&map.mesh.mesh, &observer, &mut camera);
        let camera_before = camera.current_state();
        let render_camera = camera.clone();
        let size = (args.width, args.height);
        let ui = UiScale::new(args.ui_scale.unwrap_or_default(), size.0, size.1);

        let (sim, is_replay) = init_m3_sim(&map, &args, false);
        let recording = if !is_replay {
            sim.as_ref().and_then(|s| M3LiveRecorder::new_solo(s, None))
        } else {
            None
        };
        let latest_snapshot = sim.as_ref().map(M3Sim::snapshot);
        let subtitle_tracker = latest_snapshot
            .as_ref()
            .map(|s| subtitle_tracker_from_snapshot(&map.archive, s))
            .unwrap_or_default();
        let mut casualty_tracker = M3CasualtyTracker::default();
        if let Some(snap) = latest_snapshot.as_ref() {
            casualty_tracker.observe_snapshot(snap, 0);
        }
        let unit_names = load_m3_unit_names(&map.archive);
        let mut hud_state = initial_m3_hud_state(&map, latest_snapshot.as_ref());
        hud_state.status_bar_visible = is_replay;
        let audio = M3AudioPlayer::new(
            audio_link.map(|l| l.audio),
            &map.archive,
            &map.mesh,
            &map.game_dir,
        );
        let mut selection_machine = SelectionMachine::default();
        selection_machine.left_drag_bands = controls.options.left_click_doesnt_gesture;
        selection_machine.right_click =
            crate::app::input::right_click_mode(controls.options.right_click);
        let cli_camera_override = args.observer.is_some()
            || args.target_x.is_some()
            || args.target_z.is_some()
            || args.zoom.is_some()
            || args.yaw.is_some()
            || args.pitch.is_some();
        let mut app = Self {
            args,
            map,
            sim,
            is_replay,
            recording,
            managed_by_menus: false,
            pending_menu_overlay: None,
            prev_snapshot: None,
            latest_snapshot,
            render_alpha: 1.0,
            pending_blood_marks: Vec::new(),
            pending_ground_stains: Vec::new(),
            audio,
            controls,
            keys: HeldKeys::default(),
            wheel: WheelState::default(),
            mouse: None,
            mouse_input: M3MouseState::default(),
            hud_left_down: false,
            pending_clear_selection: false,
            selection_machine,
            size,
            ui,
            ui_filter,
            camera,
            camera_before,
            render_camera,
            observer,
            camera_control: CameraControl::new_for_map(0, false),
            scripted_camera_pan: None,
            last_applied_camera_hint_tick: None,
            ground_markers: M3GroundMarkers::default(),
            ground_markers_scratch: Vec::new(),
            marker_tick: 0,
            last_voice_tick: None,
            last_tick: Instant::now(),
            machine_clock: Instant::now(),
            fps: crate::hud::FpsDisplay::default(),
            sim_tick: 0,
            speed_index: DEFAULT_SPEED_INDEX,
            speed_accum: 0,
            selected_unit_ids: Vec::new(),
            selected_set_scratch: std::collections::HashSet::new(),
            selectable_ids_scratch: std::collections::HashSet::new(),
            hovered_monster_id: None,
            control_groups: std::array::from_fn(|_| Vec::new()),
            unit_set_recording: false,
            active_formation: 0,
            entry_fade: None,
            end_game: None,
            subtitle_tracker,
            casualty_tracker,
            unit_names,
            pick_bounds: M3PickBoundsCache::default(),
            hud_state,
            scene: None,
            depth: None,
            exit: false,
            #[cfg(test)]
            dispatched_commands: Vec::new(),
            #[cfg(test)]
            emitted_voice_events: Vec::new(),
            #[cfg(test)]
            emitted_narrator_sounds: Vec::new(),
        };
        if !cli_camera_override {
            app.sync_camera_hint();
        }
        app
    }

    pub(super) fn sync_fps_text(&mut self) {
        let mut buf = [0u8; 32];
        self.hud_state.fps_text = self
            .fps
            .write_text(&mut buf)
            .map(|bytes| String::from_utf8_lossy(bytes).into_owned());
    }

    pub(super) fn toggle_fps_display(&mut self) {
        self.fps.toggle();
        self.sync_fps_text();
    }

    pub(super) fn sync_camera_hint(&mut self) {
        let Some(hint) = self.latest_snapshot.as_ref().and_then(|s| s.camera_hint) else {
            return;
        };
        if self.last_applied_camera_hint_tick == Some(hint.tick) {
            return;
        }
        self.last_applied_camera_hint_tick = Some(hint.tick);
        self.scripted_camera_pan = Some(M3ScriptedCameraPan::from_hint(
            &self.map.mesh.mesh,
            &self.observer,
            hint,
        ));
    }

    pub(super) fn spawn_move_ground_markers(
        &mut self,
        unit_count: usize,
        point: (i32, i32),
        formation: i16,
        facing: Option<u16>,
    ) {
        if unit_count == 0 {
            return;
        }
        let resolved_facing = facing.unwrap_or_else(|| {
            self.selection_centroid()
                .map_or(0, |c| facing_angle_between(c, point))
        });
        let slots = build_formation(
            &FormationDefinition::STATIC_DEFAULT,
            formation,
            point,
            resolved_facing,
            unit_count as i32,
        );
        self.ground_markers.clear_timed();
        for ((sx, sy), _) in slots {
            let kind = m3_marker_kind_for_slot(
                &self.map.mesh.mesh,
                sx,
                sy,
                M3GroundMarkerKind::Destination,
            );
            self.ground_markers
                .spawn_timed(kind, [sx, sy], self.marker_tick);
        }
    }

    pub(super) fn spawn_attack_ground_marker(&mut self, fixed_pos: [i32; 3]) {
        self.ground_markers.clear_timed();
        self.ground_markers.spawn_timed(
            M3GroundMarkerKind::Attack,
            [fixed_pos[0], fixed_pos[1]],
            self.marker_tick,
        );
    }

    pub(super) fn update_gesture_preview_markers(&mut self, unit_count: usize) {
        let Some((p0, p1)) = self.selection_machine.held_gesture() else {
            self.ground_markers.clear_preview();
            return;
        };
        if unit_count == 0 {
            self.ground_markers.clear_preview();
            return;
        }
        let unproject_fixed = |p: (i16, i16)| -> Option<(i32, i32)> {
            let (origin, dir) = unproject_cursor(
                f32::from(p.0),
                f32::from(p.1),
                self.size.0,
                self.size.1,
                &self.render_camera,
            );
            let hit = ray_terrain_intersection(origin, dir, &self.map.mesh.mesh)?;
            Some(world_to_m3_fixed(&self.map.mesh.mesh, hit))
        };
        let Some(start_fixed) = unproject_fixed(p0) else {
            self.ground_markers.clear_preview();
            return;
        };
        let facing = unproject_fixed(p1)
            .map(|end_fixed| facing_angle_between(start_fixed, end_fixed))
            .unwrap_or(0);
        let slots = build_formation(
            &FormationDefinition::STATIC_DEFAULT,
            self.active_formation,
            start_fixed,
            facing,
            unit_count as i32,
        );
        let preview = slots
            .into_iter()
            .map(|((sx, sy), _)| {
                let kind = m3_marker_kind_for_slot(
                    &self.map.mesh.mesh,
                    sx,
                    sy,
                    M3GroundMarkerKind::Waypoint,
                );
                (kind, [sx, sy])
            })
            .collect();
        self.ground_markers.set_preview(preview);
    }

    pub(super) fn sound_listener(&self) -> mandrake_tag::sound_manager::SoundListener {
        m3_listener(&self.map.mesh.mesh, &self.camera)
    }

    pub(super) fn emit_unit_voice(&mut self, unit_ids: &[i16], sound_type: i8) {
        const VOICE_COOLDOWN_TICKS: u32 = 15;
        if unit_ids.is_empty() || self.is_replay || self.end_game.is_some() {
            return;
        }
        if let Some(last) = self.last_voice_tick
            && self.marker_tick.wrapping_sub(last) < VOICE_COOLDOWN_TICKS
        {
            return;
        }
        let Some(snap) = self.latest_snapshot.as_ref() else {
            return;
        };
        let group: Vec<(FourCC, [i32; 3])> = unit_ids
            .iter()
            .filter_map(|&id| {
                snap.monsters
                    .iter()
                    .find(|m| m.active && m.controllable && m.monster_id == id)
                    .map(|m| (m.mons_tag, [m.x, m.y, m.z]))
            })
            .collect();
        let resolved = if let Some(sim) = self.sim.as_ref() {
            mandrake_m3_sim::resolve_monster_group_sound(&sim.data, &group, sound_type)
        } else {
            None
        };
        let Some((sound_tag, pos)) = resolved else {
            return;
        };
        self.last_voice_tick = Some(self.marker_tick);
        let ev = mandrake_m3_sim::M3SoundEvent {
            tick: self.sim_tick,
            sound_tag,
            position: Some(pos),
        };
        #[cfg(test)]
        self.emitted_voice_events.push(ev);
        let listener = self.sound_listener();
        self.audio.play_events(&self.map.archive, &[ev], &listener);
    }

    pub(super) fn emit_narrator_sound(
        &mut self,
        sound_index: usize,
        listener: &mandrake_tag::sound_manager::SoundListener,
    ) {
        if let Some(tag_id) = self
            .audio
            .play_game_sound(&self.map.archive, sound_index, listener)
        {
            #[cfg(test)]
            self.emitted_narrator_sounds
                .push((self.sim_tick, sound_index, tag_id));
            let _ = tag_id;
        }
    }

    pub(super) fn ui_for_size(&self, size: (u32, u32)) -> UiScale {
        if self.ui.window == size {
            return self.ui;
        }
        let mode = match self.ui.zoom {
            Some(percent) => UiScaleMode::Zoom(percent),
            None if self.ui.is_scaled() => UiScaleMode::Lines768,
            None => UiScaleMode::Native,
        };
        UiScale::new(mode, size.0, size.1)
    }

    pub(super) fn prune_selection(&mut self) {
        if self.selected_unit_ids.is_empty() {
            return;
        }
        let Some(snap) = self.latest_snapshot.as_ref() else {
            return;
        };
        let looking = self.selection_machine.looking();
        self.selectable_ids_scratch.clear();
        for m in &snap.monsters {
            if m.active && !monster_is_hidden_submerged_enemy(m) && (looking || m.controllable) {
                self.selectable_ids_scratch.insert(m.monster_id);
            }
        }
        let selectable = &self.selectable_ids_scratch;
        self.selected_unit_ids.retain(|id| selectable.contains(id));
        if self.selected_unit_ids.is_empty() {
            self.selection_machine.stop_looking();
        }
    }

    pub(super) fn sync_hud_from_snapshot(&mut self) {
        self.prune_selection();
        for (i, group) in self.control_groups.iter().enumerate() {
            self.hud_state.populated_unit_sets[i] = !group.is_empty();
        }
        if !self.selected_unit_ids.is_empty() && self.hud_state.active_bottom_button.is_none() {
            self.hud_state.active_bottom_button =
                Some(8 + self.active_formation.clamp(0, 9) as usize);
        } else if self.selected_unit_ids.is_empty() && self.is_replay {
            self.hud_state.active_bottom_button = None;
        }
        if let Some(snap) = self.latest_snapshot.as_ref() {
            self.hud_state.team_vitality_pct = team_vitality_pct_from_snapshot(snap, 0);
            self.hud_state.selected_summary =
                selected_summary_from_snapshot(snap, &self.selected_unit_ids, &self.unit_names);
            if let Some((text, alpha)) = self.subtitle_tracker.current(snap.tick) {
                self.hud_state.subtitle = Some(text.to_owned());
                self.hud_state.subtitle_alpha = alpha;
            } else {
                self.hud_state.subtitle = None;
                self.hud_state.subtitle_alpha = 0;
            }
            self.hud_state.event_banner = self.casualty_tracker.current(snap.tick);
            if let Some(fade) = self.end_game.and_then(|eg| eg.current_fade()) {
                self.hud_state.fade = Some(fade);
            } else if let Some(fade) = snap.fade {
                self.hud_state.fade = compute_script_fade(fade, snap.tick);
            } else {
                self.hud_state.fade = None;
            }
        } else if let Some(fade) = self.end_game.and_then(|eg| eg.current_fade()) {
            self.hud_state.fade = Some(fade);
        }
    }

    pub(super) fn current_script_fade(&self) -> Option<M3ScreenFade> {
        self.latest_snapshot.as_ref().and_then(|snap| {
            snap.fade
                .and_then(|fade| compute_script_fade(fade, snap.tick))
        })
    }

    pub(super) fn begin_entry_fade(&mut self) {
        self.entry_fade = Some(M3EntryFade::new());
    }

    #[cfg(test)]
    pub(super) fn effective_fade(&self, now: Instant) -> Option<M3ScreenFade> {
        let entry_alpha = self.entry_fade.map_or(0.0, |f| f.alpha(now));
        compose_entry_fade(self.hud_state.fade, entry_alpha)
    }

    pub(super) fn trigger_end_game_with_delay(&mut self, outcome: M3GameOutcome, delay_ticks: u32) {
        if self.end_game.is_some() {
            return;
        }
        let script_fade = self.current_script_fade();
        let mut eg = M3EndGame::with_delay(outcome, delay_ticks);
        if let Some(fade) = script_fade {
            if eg.is_fading() {
                eg.seed_fade_alpha(fade.alpha);
            } else {
                eg.finish_delay_if_opaque(fade.alpha);
            }
        }
        if eg.is_fading() {
            if let Some(sim) = self.sim.as_ref() {
                println!("{}", sim.carnage_report());
                eg.printed_report = true;
            }
            self.hud_state.fade = eg.current_fade();
        }
        self.end_game = Some(eg);
    }

    pub(super) fn push_player_command(&mut self, cmd: M3PlayerCommand) {
        if self.is_replay || self.end_game.is_some() {
            return;
        }
        let voice = match &cmd {
            M3PlayerCommand::Move { unit_ids, .. }
            | M3PlayerCommand::Formation { unit_ids, .. }
            | M3PlayerCommand::Stop { unit_ids }
            | M3PlayerCommand::Scatter { unit_ids }
            | M3PlayerCommand::Guard { unit_ids }
            | M3PlayerCommand::Retreat { unit_ids } => Some((
                unit_ids.clone(),
                mandrake_tag::MonsterSoundType::MOVE_ORDER.0,
            )),
            M3PlayerCommand::Attack { unit_ids, .. }
            | M3PlayerCommand::AttackLocation { unit_ids, .. }
            | M3PlayerCommand::Special { unit_ids, .. } => Some((
                unit_ids.clone(),
                mandrake_tag::MonsterSoundType::ATTACK_ORDER.0,
            )),
        };
        if let Some((ids, sound_type)) = voice {
            self.emit_unit_voice(&ids, sound_type);
        }
        #[cfg(test)]
        self.dispatched_commands.push(cmd.clone());
        if let Some(sim) = self.sim.as_mut() {
            if let Some(rec) = self.recording.as_mut() {
                rec.record_player_command(sim.tick, &cmd, sim);
            }
            sim.push_player_command(cmd);
        }
    }

    pub(super) fn commandable_selection(&self) -> Vec<i16> {
        if self.selection_machine.looking() {
            Vec::new()
        } else {
            self.selected_unit_ids.clone()
        }
    }

    pub(super) fn terrain_fixed_z(&self, point: (i32, i32)) -> i32 {
        let col = point.0 as f32 / 512.0;
        let row = point.1 as f32 / 512.0;
        (self.map.mesh.mesh.terrain_height_at(col, row) * 512.0).round() as i32
    }

    pub(super) fn selection_centroid(&self) -> Option<(i32, i32)> {
        let snap = self.latest_snapshot.as_ref()?;
        let mut sx = 0i64;
        let mut sy = 0i64;
        let mut count = 0i64;
        for &id in &self.selected_unit_ids {
            if let Some(m) = snap
                .monsters
                .iter()
                .find(|m| m.active && m.monster_id == id)
            {
                sx += i64::from(m.x);
                sy += i64::from(m.y);
                count += 1;
            }
        }
        (count > 0).then(|| ((sx / count) as i32, (sy / count) as i32))
    }

    pub(super) fn handle_control_group(&mut self, group_idx: usize, save: bool) {
        if group_idx >= self.control_groups.len() || self.is_replay {
            return;
        }
        if save {
            self.control_groups[group_idx] = self.selected_unit_ids.clone();
            self.hud_state.populated_unit_sets[group_idx] =
                !self.control_groups[group_idx].is_empty();
            self.unit_set_recording = false;
            self.hud_state.active_unit_set =
                (!self.control_groups[group_idx].is_empty()).then_some(group_idx + 1);
        } else if !self.control_groups[group_idx].is_empty() {
            self.selected_unit_ids = self.control_groups[group_idx].clone();
            self.selection_machine.stop_looking();
            self.prune_selection();
            self.hud_state.active_unit_set = Some(group_idx + 1);
            self.sync_hud_from_snapshot();
        }
    }

    pub(super) fn apply_hud_action(&mut self, action: M3HudAction) {
        match action {
            M3HudAction::TogglePause => {
                self.hud_state.paused = !self.hud_state.paused;
                if self.hud_state.paused {
                    self.hud_state.hints_open = false;
                }
            }
            M3HudAction::ToggleHints => {
                if self.managed_by_menus {
                    self.pending_menu_overlay = Some(M3OverlayRequest::Hints);
                } else {
                    self.hud_state.hints_open = !self.hud_state.hints_open;
                    if self.hud_state.hints_open {
                        self.hud_state.paused = false;
                    }
                }
            }
            M3HudAction::ToggleOverheadMap => {
                self.hud_state.overhead_map_visible = !self.hud_state.overhead_map_visible;
                if !self.hud_state.overhead_map_visible {
                    self.hud_state.minimap_pen_active = false;
                }
            }
            M3HudAction::ToggleMinimapPen => {
                if self.hud_state.overhead_map_visible {
                    self.hud_state.minimap_pen_active = !self.hud_state.minimap_pen_active;
                } else {
                    self.hud_state.minimap_pen_active = false;
                }
            }
            M3HudAction::ClearMinimapDrawings => {
                self.hud_state.clear_minimap_strokes();
            }
            M3HudAction::ToggleStatusBar => {
                self.hud_state.status_bar_visible = !self.hud_state.status_bar_visible;
            }
            M3HudAction::MinimapJump { cell_x, cell_y } => {
                self.scripted_camera_pan = None;
                let half_w = f32::from(self.map.mesh.mesh.cell_width) * 0.5;
                let half_d = f32::from(self.map.mesh.mesh.cell_height) * 0.5;
                let world_x = half_w - cell_x;
                let world_z = cell_y - half_d;
                self.observer.origin[0] = world_x;
                self.observer.origin[2] = world_z;
                self.observer.stop();
                place_camera_at(&self.map.mesh.mesh, &self.observer, &mut self.camera);
                self.camera_before = self.camera.current_state();
            }
            M3HudAction::MinimapDrawStart { cell_x, cell_y } => {
                self.hud_state.begin_minimap_stroke(cell_x, cell_y);
            }
            M3HudAction::MinimapDrawPoint { cell_x, cell_y } => {
                self.hud_state.extend_minimap_stroke(cell_x, cell_y);
            }
            M3HudAction::UnitSetButton(idx) => {
                if idx == 0 {
                    self.unit_set_recording = !self.unit_set_recording;
                    self.hud_state.active_unit_set = self.unit_set_recording.then_some(0);
                } else if idx <= 10 {
                    let save = self.unit_set_recording || self.keys.modifiers().ctrl;
                    self.handle_control_group(idx - 1, save);
                }
            }
            M3HudAction::BottomCommand(idx) => {
                if (8..=17).contains(&idx) {
                    self.active_formation = (idx - 8) as i16;
                    self.hud_state.active_bottom_button = Some(idx);
                }
                if let Some(cmd) = command_for_bottom_button(idx, self.selected_unit_ids.clone()) {
                    self.push_player_command(cmd);
                }
            }
            M3HudAction::None | M3HudAction::Consumed => {}
        }
    }

    pub(super) fn adjust_speed(&mut self, delta: isize) {
        let max_idx = GAME_SPEEDS.len().saturating_sub(1);
        let next = (self.speed_index as isize + delta).clamp(1, max_idx as isize) as usize;
        self.speed_index = next;
    }

    pub(super) fn wheel_notch(&mut self, up: f32) {
        if up == 0.0 {
            return;
        }
        self.scripted_camera_pan = None;
        let shift = self.keys.modifiers().shift;
        if let WheelEffect::ZoomPreset(zoom_in) =
            self.wheel
                .notch(up > 0.0, shift, self.controls.options.mouse_wheel)
        {
            self.observer.cycle_zoom_preset(zoom_in);
        }
    }

    pub(super) fn update_hover(&mut self, x: f32, y: f32) {
        let Some(snap) = self.latest_snapshot.as_ref() else {
            return;
        };
        self.pick_bounds
            .ensure_for_monsters(&self.map.archive, &snap.monsters);
        let hovered = pick_monster_at_screen(
            &snap.monsters,
            &self.map.mesh.mesh,
            &self.render_camera,
            self.size,
            (x, y),
            4.0,
            &self.pick_bounds,
        )
        .map(|m| m.monster_id);
        if hovered != self.hovered_monster_id {
            self.hovered_monster_id = hovered;
            self.sync_hud_from_snapshot();
        }
    }

    pub(super) fn poll_selection(&mut self) {
        let clear = std::mem::take(&mut self.pending_clear_selection);
        let action = self
            .mouse_input
            .poll(self.size, &self.keys, &self.controls, clear);
        if self.is_replay || self.end_game.is_some() {
            self.hud_state.selection_box = None;
            self.hud_state.formation_line = None;
            self.ground_markers.clear_preview();
            return;
        }
        let Some(snap) = self.latest_snapshot.as_ref() else {
            return;
        };
        self.pick_bounds
            .ensure_for_monsters(&self.map.archive, &snap.monsters);

        self.selection_machine.left_drag_bands = self.controls.options.left_click_doesnt_gesture;
        self.selection_machine.right_click =
            crate::app::input::right_click_mode(self.controls.options.right_click);

        let mut selection: Vec<u32> = self
            .selected_unit_ids
            .iter()
            .filter_map(|&id| (id >= 0).then_some(id as u32))
            .collect();

        if self
            .selection_machine
            .attack_ground_right_press(&action, &selection, false)
            == AttackGroundStep::Enter
        {
            self.selection_machine.context.selection_mode = 2;
        } else if !action.flags.test(selection_input::LEFT_HELD)
            && !action.flags.test(selection_input::RIGHT_HELD)
        {
            match self
                .selection_machine
                .attack_ground_key(&action, &selection, false)
            {
                AttackGroundStep::Enter => self.selection_machine.context.selection_mode = 2,
                AttackGroundStep::Refused => self.selection_machine.context.selection_mode = -1,
                AttackGroundStep::None | AttackGroundStep::Exit => {
                    if self.selection_machine.context.selection_mode == 2
                        && self.selection_machine.attack_ground_countdown(&action)
                            == AttackGroundStep::Exit
                    {
                        self.selection_machine.context.selection_mode = -1;
                    }
                }
            }
        }

        let outcome = {
            let mut world = M3SelectionWorld {
                mesh: &self.map.mesh.mesh,
                camera: &self.render_camera,
                viewport: self.size,
                snap,
                pick_bounds: &self.pick_bounds,
                selected: selection.clone(),
            };
            self.selection_machine
                .update(&action, &mut world, &mut selection)
        };

        let new_ids: Vec<i16> = selection.into_iter().map(|id| id as i16).collect();
        let selection_changed = new_ids != self.selected_unit_ids;
        self.selected_unit_ids = new_ids;

        self.hud_state.selection_box = self
            .selection_machine
            .band_bounds()
            .map(|r| [r.left as f32, r.top as f32, r.right as f32, r.bottom as f32]);
        self.hud_state.formation_line = self.selection_machine.held_gesture().map(|(p0, p1)| {
            (
                [f32::from(p0.0), f32::from(p0.1)],
                [f32::from(p1.0), f32::from(p1.1)],
            )
        });

        let unit_ids = self.commandable_selection();
        self.update_gesture_preview_markers(unit_ids.len());
        let mut issued_order = false;
        match outcome {
            Outcome::Move { point, facing, .. } if !unit_ids.is_empty() => {
                issued_order = true;
                self.spawn_move_ground_markers(
                    unit_ids.len(),
                    point,
                    self.active_formation,
                    facing,
                );
                self.push_player_command(M3PlayerCommand::Move {
                    unit_ids,
                    waypoints: vec![point],
                    formation: self.active_formation,
                    facing,
                });
            }
            Outcome::Attack { target } if !unit_ids.is_empty() => {
                issued_order = true;
                let target_id = target as i16;
                self.push_player_command(M3PlayerCommand::Attack {
                    unit_ids,
                    target_ids: vec![target_id],
                });
            }
            Outcome::AttackAgain {
                attackers, target, ..
            } => {
                let ids: Vec<i16> = attackers.into_iter().map(|id| id as i16).collect();
                if !ids.is_empty() {
                    issued_order = true;
                    let target_id = target as i16;
                    self.push_player_command(M3PlayerCommand::Attack {
                        unit_ids: ids,
                        target_ids: vec![target_id],
                    });
                }
            }
            Outcome::AttackGround { point, special } if !unit_ids.is_empty() => {
                issued_order = true;
                let z = self.terrain_fixed_z(point);
                self.spawn_attack_ground_marker([point.0, point.1, z]);
                self.push_player_command(M3PlayerCommand::AttackLocation {
                    unit_ids,
                    target: [point.0, point.1, z],
                    special,
                });
                if !action.flags.test(selection_input::ATTACK_GROUND_HELD) {
                    self.selection_machine.context.selection_mode = -1;
                }
            }
            Outcome::AttackModel { point, special } if !unit_ids.is_empty() => {
                issued_order = true;
                self.spawn_attack_ground_marker([point.0, point.1, point.2]);
                self.push_player_command(M3PlayerCommand::AttackLocation {
                    unit_ids,
                    target: [point.0, point.1, point.2],
                    special,
                });
                if !action.flags.test(selection_input::ATTACK_GROUND_HELD) {
                    self.selection_machine.context.selection_mode = -1;
                }
            }
            Outcome::UnitOrder {
                facing: Some(angle),
            } if !unit_ids.is_empty() => {
                if let Some(center) = self.selection_centroid() {
                    issued_order = true;
                    self.spawn_move_ground_markers(
                        unit_ids.len(),
                        center,
                        self.active_formation,
                        Some(angle),
                    );
                    self.push_player_command(M3PlayerCommand::Move {
                        unit_ids,
                        waypoints: vec![center],
                        formation: self.active_formation,
                        facing: Some(angle),
                    });
                }
            }
            _ => {}
        }

        if selection_changed {
            if !issued_order && !self.selected_unit_ids.is_empty() {
                let ids = self.selected_unit_ids.clone();
                self.emit_unit_voice(&ids, mandrake_tag::MonsterSoundType::SELECTION.0);
            }
            self.sync_hud_from_snapshot();
        }
    }

    pub(super) fn step_sim_once(&mut self) {
        let listener = self.sound_listener();
        let was_waiting_end_game = self.end_game.as_ref().is_some_and(|eg| !eg.is_fading());
        let mut outcome_to_trigger: Option<(M3GameOutcome, u32)> = None;
        let mut sound_events = Vec::new();
        let mut casualty_voice: Option<usize> = None;
        if let Some(sim) = self.sim.as_mut() {
            if self.is_replay && sim.tick >= sim.data.film.header.end_tick {
                let outcome = sim.map_actions.game_outcome.unwrap_or(M3GameOutcome {
                    kind: M3GameOutcomeKind::Defeat,
                    end_tick: sim.tick,
                    failed_objective: false,
                });
                outcome_to_trigger = Some((outcome, 0));
            } else {
                if !self.is_replay
                    && sim.tick != 0
                    && (sim.tick & mandrake_m3_sim::SYNC_SNAPSHOT_MASK) == 0
                    && let Some(rec) = self.recording.as_mut()
                {
                    rec.record_sync(sim.tick, sim.rng.state());
                }
                match sim.step() {
                    Ok(()) => {
                        sound_events = sim.drain_sound_events();
                        for ev in sim.drain_narration_events() {
                            if let Some(sub) = ev.subtitle.or_else(|| {
                                mandrake_m3_sim::data::resolve_sound_subtitle(
                                    &self.map.archive,
                                    ev.sound_tag,
                                )
                            }) {
                                self.subtitle_tracker.push(ev.tick, sub);
                            }
                        }
                        self.pending_blood_marks.extend(sim.drain_blood_marks());
                        self.pending_ground_stains.extend(sim.drain_ground_stains());
                        let snap = sim.snapshot();
                        self.sim_tick = snap.tick;
                        self.casualty_tracker.observe_snapshot(&snap, 0);
                        casualty_voice = self.casualty_tracker.poll_voice(snap.tick);
                        if !self.is_replay
                            && self.end_game.is_none()
                            && let Some(outcome) = snap.game_over
                        {
                            outcome_to_trigger = Some((outcome, END_CELEBRATION_TICKS));
                        }
                        self.prev_snapshot = self.latest_snapshot.take();
                        self.latest_snapshot = Some(snap);
                        if let Some(rec) = self.recording.as_mut() {
                            rec.maybe_checkpoint(self.sim_tick);
                        }
                    }
                    Err(stop) => {
                        warn!("Myth III sim stopped at tick {}: {}", sim.tick, stop.reason);
                        outcome_to_trigger = Some((
                            M3GameOutcome {
                                kind: M3GameOutcomeKind::Defeat,
                                end_tick: sim.tick,
                                failed_objective: true,
                            },
                            0,
                        ));
                    }
                }
            }
        } else {
            self.sim_tick = self.sim_tick.wrapping_add(1);
            casualty_voice = self.casualty_tracker.poll_voice(self.sim_tick);
        }

        if !sound_events.is_empty() {
            self.audio
                .play_events(&self.map.archive, &sound_events, &listener);
        }
        if let Some(sound_idx) = casualty_voice {
            self.emit_narrator_sound(sound_idx, &listener);
        }
        if let Some((outcome, delay_ticks)) = outcome_to_trigger {
            self.trigger_end_game_with_delay(outcome, delay_ticks);
        } else if was_waiting_end_game {
            let script_fade = self.current_script_fade();
            if let Some(eg) = self.end_game.as_mut() {
                let transitioned = script_fade
                    .is_some_and(|fade| eg.finish_delay_if_opaque(fade.alpha))
                    || eg.step_delay();
                if transitioned {
                    if let Some(fade) = script_fade {
                        eg.seed_fade_alpha(fade.alpha);
                    }
                    if !eg.printed_report
                        && let Some(sim) = self.sim.as_ref()
                    {
                        println!("{}", sim.carnage_report());
                        eg.printed_report = true;
                    }
                    self.hud_state.fade = eg.current_fade();
                }
            }
        }
        self.sync_camera_hint();
        self.sync_hud_from_snapshot();
    }

    pub(super) fn step_observer(&mut self) {
        self.marker_tick = self.marker_tick.wrapping_add(1);
        self.ground_markers.prune_expired(self.marker_tick);
        let edge = match self.mouse {
            Some((x, y)) if self.size.0 > 0 && self.size.1 > 0 => controls::edge_scroll_axes(
                x,
                y,
                self.size.0 as f32,
                self.size.1 as f32,
                &self.controls.options,
            ),
            _ => Default::default(),
        };
        let wheel_axes = self.wheel.tick(self.controls.options.mouse_wheel);
        let axes = controls::sum_axes(&[self.controls.keyboard_axes(&self.keys), edge, wheel_axes]);
        if axes_nonzero(axes) {
            self.scripted_camera_pan = None;
        }
        self.observer.zoom_locked = self.keys.modifiers().shift;
        self.camera_before = self.camera.current_state();
        if let Some(pan) = self.scripted_camera_pan.as_mut() {
            if pan.advance(&mut self.observer) {
                self.scripted_camera_pan = None;
            }
        } else {
            crate::camera_control::step_free_observer(
                &self.camera_control,
                &mut self.observer,
                axes,
                None,
            );
        }
        place_camera_at(&self.map.mesh.mesh, &self.observer, &mut self.camera);
        self.render_camera = self.camera.clone();
        self.poll_selection();

        let listener = self.sound_listener();
        self.audio.update(1, &listener);

        if let Some(eg) = self.end_game.as_mut()
            && eg.is_fading()
        {
            let (fade, done) = eg.step();
            self.hud_state.fade = Some(fade);
            if done {
                self.exit = true;
            }
            return;
        }

        if !self.hud_state.paused {
            let speed = i32::from(GAME_SPEEDS[self.speed_index]);
            self.speed_accum += speed;
            while self.speed_accum >= 0x100
                && !self.end_game.as_ref().is_some_and(M3EndGame::is_fading)
            {
                self.speed_accum -= 0x100;
                self.step_sim_once();
            }
        }
    }

    pub(super) fn tick_to(&mut self, now: Instant) {
        self.last_tick = catch_up_from(self.last_tick, now);
        while now.saturating_duration_since(self.last_tick) >= OBSERVER_TICK {
            self.last_tick += OBSERVER_TICK;
            self.step_observer();
        }
        let alpha = camera_alpha(now.saturating_duration_since(self.last_tick));
        self.render_alpha =
            if self.hud_state.paused || self.end_game.as_ref().is_some_and(M3EndGame::is_fading) {
                1.0
            } else {
                let speed = i32::from(GAME_SPEEDS[self.speed_index]);
                if speed > 0 && speed < 0x100 {
                    ((self.speed_accum as f32 + alpha * speed as f32) / 256.0).clamp(0.0, 1.0)
                } else {
                    alpha
                }
            };
        self.render_camera = if alpha < 1.0 {
            self.camera.interpolate(&self.camera_before, alpha)
        } else {
            self.camera.clone()
        };
    }
}

impl GameScene for M3WindowApp {
    fn opening_title(&self) -> Option<String> {
        Some(self.title())
    }

    fn finish(&mut self) {
        self.audio.stop_all();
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

    fn release_gpu(&mut self) -> bool {
        self.scene = None;
        self.depth = None;
        true
    }
}

impl FrameScene for M3WindowApp {
    fn title(&self) -> String {
        format!(
            "Myth III — {} ({})",
            self.map.mesh_name, self.map.mesh.mesh.mesh_id
        )
    }

    fn window_event(&mut self, event: &WindowEvent, size: (u32, u32)) {
        self.size = size;
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                let (x, y) = (position.x as f32, position.y as f32);
                self.mouse = Some((x, y));
                self.mouse_input.cursor = (position.x.floor() as i32, position.y.floor() as i32);
                let ui = self.ui_for_size(size);
                if let Some(scene) = self.scene.as_mut() {
                    let action = scene.hud.on_mouse_move(x, y, ui, &self.hud_state);
                    self.apply_hud_action(action);
                }
                if !self.mouse_input.left && !self.mouse_input.right && !self.hud_left_down {
                    self.update_hover(x, y);
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                if let Some((x, y)) = self.mouse {
                    let ui = self.ui_for_size(size);
                    let pressed = *state == ElementState::Pressed;
                    if pressed {
                        let hud_action = if let Some(scene) = self.scene.as_mut() {
                            scene.hud.on_mouse_down(x, y, ui, &self.hud_state)
                        } else {
                            M3HudAction::None
                        };
                        if hud_action != M3HudAction::None {
                            self.hud_left_down = true;
                            self.apply_hud_action(hud_action);
                        } else {
                            self.mouse_input.press(true);
                        }
                    } else if self.hud_left_down {
                        self.hud_left_down = false;
                        if let Some(scene) = self.scene.as_mut() {
                            let hud_action = scene.hud.on_mouse_up(x, y, ui, &self.hud_state);
                            self.apply_hud_action(hud_action);
                        }
                    } else {
                        self.mouse_input.release(true);
                    }
                } else if *state == ElementState::Released {
                    self.hud_left_down = false;
                    self.mouse_input.release(true);
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Right,
                ..
            } => match state {
                ElementState::Pressed => {
                    if self.hud_state.minimap_pen_active {
                        self.hud_state.minimap_pen_active = false;
                        if let Some(scene) = self.scene.as_mut() {
                            scene.hud.cancel_input();
                        }
                    } else if self.mouse.is_some() {
                        self.mouse_input.press(false);
                    }
                }
                ElementState::Released => {
                    self.mouse_input.release(false);
                }
            },
            WindowEvent::CursorLeft { .. } => {
                self.mouse = None;
            }
            WindowEvent::Focused(false) => {
                self.mouse = None;
                self.keys = HeldKeys::default();
                self.wheel.clear();
                self.observer.stop();
                self.mouse_input.clear_buttons();
                self.hud_left_down = false;
                self.pending_clear_selection = false;
                self.hud_state.selection_box = None;
                self.hud_state.formation_line = None;
                self.ground_markers.clear_preview();
                if let Some(scene) = self.scene.as_mut() {
                    scene.hud.cancel_input();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let PhysicalKey::Code(code) = event.physical_key else {
                    return;
                };
                if event.state == ElementState::Pressed && code == KeyCode::Escape {
                    if self.end_game.is_some() {
                        self.exit = true;
                    } else if self.managed_by_menus {
                        self.pending_menu_overlay = Some(M3OverlayRequest::Pause);
                    } else if self.hud_state.paused || self.hud_state.hints_open {
                        self.hud_state.paused = false;
                        self.hud_state.hints_open = false;
                    } else {
                        self.exit = true;
                    }
                    return;
                }
                if event.state == ElementState::Pressed
                    && code == KeyCode::F7
                    && self.managed_by_menus
                {
                    self.pending_menu_overlay = Some(M3OverlayRequest::Hints);
                    return;
                }
                let myth_key = crate::app::input::myth_key(code);
                if let Some(key) = myth_key {
                    match event.state {
                        ElementState::Pressed => self.keys.press(key),
                        ElementState::Released => self.keys.release(key),
                    }
                }
                if event.state != ElementState::Pressed || event.repeat {
                    return;
                }
                let actions = myth_key
                    .map(|key| self.controls.actions_for_press(key, &self.keys))
                    .unwrap_or_default();
                let mut handled = false;
                for action in actions {
                    handled = true;
                    match action {
                        ControlAction::PauseGame => {
                            self.apply_hud_action(M3HudAction::TogglePause);
                        }
                        ControlAction::OverheadMap => {
                            self.apply_hud_action(M3HudAction::ToggleOverheadMap);
                        }
                        ControlAction::ToggleControlBar => {
                            self.apply_hud_action(M3HudAction::ToggleStatusBar);
                        }
                        ControlAction::ToggleFpsDisplay => {
                            self.toggle_fps_display();
                        }
                        ControlAction::Quicksave if self.managed_by_menus && !self.is_replay => {
                            self.pending_menu_overlay = Some(M3OverlayRequest::Quicksave);
                        }
                        ControlAction::GameSpeedDown => self.adjust_speed(-1),
                        ControlAction::GameSpeedUp => self.adjust_speed(1),
                        ControlAction::ClearSelection => {
                            self.pending_clear_selection = true;
                        }
                        ControlAction::StopUnits => {
                            let unit_ids = self.commandable_selection();
                            if !unit_ids.is_empty() {
                                self.push_player_command(M3PlayerCommand::Stop { unit_ids });
                            }
                        }
                        ControlAction::ScatterUnits => {
                            let unit_ids = self.commandable_selection();
                            if !unit_ids.is_empty() {
                                self.push_player_command(M3PlayerCommand::Scatter { unit_ids });
                            }
                        }
                        ControlAction::GuardUnits => {
                            let unit_ids = self.commandable_selection();
                            if !unit_ids.is_empty() {
                                self.push_player_command(M3PlayerCommand::Guard { unit_ids });
                            }
                        }
                        ControlAction::RetreatUnits => {
                            let unit_ids = self.commandable_selection();
                            if !unit_ids.is_empty() {
                                self.push_player_command(M3PlayerCommand::Retreat { unit_ids });
                            }
                        }
                        ControlAction::SpecialAbility => {
                            let unit_ids = self.commandable_selection();
                            if !unit_ids.is_empty() {
                                self.push_player_command(M3PlayerCommand::Special {
                                    unit_ids,
                                    target_id: None,
                                    target_pos: None,
                                });
                            }
                        }
                        ControlAction::SelectAll if !self.is_replay => {
                            if let Some(snap) = self.latest_snapshot.as_ref() {
                                self.selected_unit_ids = snap
                                    .monsters
                                    .iter()
                                    .filter(|m| m.active && m.controllable && m.team_index == 0)
                                    .map(|m| m.monster_id)
                                    .collect();
                                self.selection_machine.stop_looking();
                                self.sync_hud_from_snapshot();
                            }
                        }
                        a if a.preset_index().is_some() => {
                            let idx = a.preset_index().unwrap();
                            if self.keys.modifiers().alt {
                                self.apply_hud_action(M3HudAction::BottomCommand(8 + idx));
                            } else {
                                let save = self.unit_set_recording
                                    || self
                                        .controls
                                        .is_held(ControlAction::RecallSetPreset, &self.keys)
                                    || self.keys.modifiers().ctrl;
                                self.handle_control_group(idx, save);
                            }
                        }
                        _ => handled = false,
                    }
                }
                if !handled {
                    match code {
                        KeyCode::KeyH => self.apply_hud_action(M3HudAction::ToggleHints),
                        KeyCode::F8 => self.apply_hud_action(M3HudAction::ToggleStatusBar),
                        KeyCode::Minus => self.adjust_speed(-1),
                        KeyCode::Equal => self.adjust_speed(1),
                        KeyCode::KeyA if self.keys.modifiers().ctrl && !self.is_replay => {
                            if let Some(snap) = self.latest_snapshot.as_ref() {
                                self.selected_unit_ids = snap
                                    .monsters
                                    .iter()
                                    .filter(|m| m.active && m.controllable && m.team_index == 0)
                                    .map(|m| m.monster_id)
                                    .collect();
                                self.selection_machine.stop_looking();
                                self.sync_hud_from_snapshot();
                            }
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let up = match delta {
                    MouseScrollDelta::LineDelta(_, y) => *y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32,
                };
                self.wheel_notch(up);
            }
            _ => {}
        }
    }

    fn frame(&mut self, frame: SceneFrame<'_>) {
        self.size = frame.size;
        self.ui = frame.ui;
        let now = Instant::now();
        self.tick_to(now);
        if self.entry_fade.is_some_and(|f| f.is_done(now)) {
            self.entry_fade = None;
        }
        self.fps
            .frame_presented(self.machine_clock.elapsed().as_millis() as u32);
        self.sync_fps_text();

        if self.depth.as_ref().is_none_or(|(s, _)| *s != frame.size) {
            let view =
                crate::render_passes::create_depth_view(frame.device, frame.size.0, frame.size.1);
            self.depth = Some((frame.size, view));
        }
        let Some((_, depth)) = self.depth.as_ref() else {
            return;
        };

        let map = &self.map;
        let live_sim = self.sim.is_some();
        let scene = self.scene.get_or_insert_with(|| {
            let built = M3GpuScene::new(
                frame.device,
                frame.queue,
                map,
                frame.formats.scene,
                frame.formats.interface,
                frame.size,
                live_sim,
            );
            let active_units = self
                .latest_snapshot
                .as_ref()
                .map_or(built.unit_count, |s| s.monsters.iter().filter(|m| m.active).count());
            println!(
                "Myth III window: {} ('{}', {}): {} scenery, {} units, {} grsp, {} local lights (Esc to quit)",
                map.mesh.mesh.mesh_id,
                map.mesh_name,
                if self.is_replay { "replay" } else { "live solo" },
                built.scen_count,
                active_units,
                built.grsp_count(),
                built.local_lights.len(),
            );
            built
        });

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
            update_hud_units_interpolated_with_set(
                &mut self.hud_state.units,
                &self.map.mesh.mesh,
                self.prev_snapshot.as_ref(),
                snap,
                self.render_alpha,
                &self.selected_unit_ids,
                &mut self.selected_set_scratch,
                self.hovered_monster_id,
            );
        }
        self.ground_markers
            .fill_active_markers(self.marker_tick, &mut self.ground_markers_scratch);
        let saved_fade = self.hud_state.fade;
        let entry_alpha = self.entry_fade.map_or(0.0, |f| f.alpha(now));
        self.hud_state.fade = compose_entry_fade(saved_fade, entry_alpha);
        scene.render(
            frame.device,
            frame.queue,
            frame.encoder,
            frame.color,
            frame.interface,
            depth,
            frame.ui,
            self.ui_filter,
            &self.render_camera,
            &self.map,
            self.latest_snapshot.as_ref(),
            self.prev_snapshot.as_ref(),
            self.render_alpha,
            &self.hud_state,
            &self.ground_markers_scratch,
            self.sim_tick,
        );
        self.hud_state.fade = saved_fade;
        if let Some(entry_fade) = &mut self.entry_fade {
            entry_fade.mark_first_frame_drawn(Instant::now());
        }
    }

    fn wants_exit(&self) -> bool {
        self.exit
    }

    fn shot_info(&self, size: (u32, u32)) -> crate::screenshot::ShotInfo {
        let o = &self.observer;
        let c = &self.render_camera;
        crate::screenshot::ShotInfo {
            film: self.args.replay.clone(),
            mesh: self.map.mesh_name.clone(),
            mesh_id: self.map.mesh.mesh.mesh_id.to_string(),
            difficulty: Some(self.args.difficulty),
            tick: self.sim_tick,
            subtitle: self
                .hud_state
                .subtitle
                .as_ref()
                .map(|s| s.as_bytes().to_vec()),
            size,
            observer: [
                o.origin[0],
                o.origin[1],
                o.origin[2],
                o.yaw,
                o.base_elevation,
                o.zoom,
            ],
            view_camera: [
                c.target[0],
                c.target[1],
                c.target[2],
                c.distance,
                c.yaw,
                c.pitch,
            ],
            game_speed: GAME_SPEEDS[self.speed_index],
            paused: self.hud_state.paused,
            selection: self
                .selected_unit_ids
                .iter()
                .map(|&id| id.max(0) as u32)
                .collect(),
            fraction: 0,
            sampling: format!("{:?}", self.args.sampling),
            fog: self.args.fog.unwrap_or(crate::args::Fog::Engine),
            fog_seconds: 0.0,
            reflection_soft_edge: false,
            hover: self.mouse,
            caps_lock: false,
            overhead_map: self.hud_state.overhead_map_visible,
            ui_scale: match self.ui.zoom {
                Some(percent) => Some(percent.to_string()),
                None if self.ui.is_scaled() => Some("768p".to_owned()),
                None => None,
            },
            argv: std::env::args().collect(),
            cwd: std::env::current_dir().ok(),
        }
    }
}

pub(super) fn run_m3_headless(args: &Args, map: &M3Map) -> anyhow::Result<()> {
    let (mut sim_opt, is_replay) = init_m3_sim(map, args, true);
    let mut casualty_tracker = M3CasualtyTracker::default();
    if let Some(sim) = sim_opt.as_mut() {
        casualty_tracker.observe_team_units(
            sim.tick,
            sim.monsters
                .iter()
                .filter(|m| {
                    m.team == 0
                        && !sim
                            .data
                            .monster_defs
                            .get(&m.monster_tag)
                            .is_some_and(|d| d.is_ambient() || d.monster_class() == 6)
                })
                .map(|m| (m.identifier, m.alive)),
        );
        let target_ticks = if args.ticks > 0 {
            args.ticks
        } else if is_replay && args.screenshot.is_none() {
            sim.data.film.header.end_tick
        } else {
            0
        };
        while sim.tick < target_ticks {
            if let Err(stop) = sim.step() {
                warn!(
                    "Myth III headless sim stopped at tick {}: {}",
                    sim.tick, stop.reason
                );
                break;
            }
            casualty_tracker.observe_team_units(
                sim.tick,
                sim.monsters
                    .iter()
                    .filter(|m| {
                        m.team == 0
                            && !sim
                                .data
                                .monster_defs
                                .get(&m.monster_tag)
                                .is_some_and(|d| d.is_ambient() || d.monster_class() == 6)
                    })
                    .map(|m| (m.identifier, m.alive)),
            );
            if sim.map_actions.game_outcome.is_some() && args.ticks == 0 {
                break;
            }
        }
        if sim.map_actions.game_outcome.is_some() || (is_replay && args.screenshot.is_none()) {
            println!("{}", sim.carnage_report());
        }
        if args.headless && args.screenshot.is_none() {
            return Ok(());
        }
    }

    let snapshot = sim_opt.as_ref().map(M3Sim::snapshot);
    let sim_tick = snapshot.as_ref().map_or(args.ticks, |s| s.tick);

    let mut camera = crate::screenshot::frame_camera(&start_camera(map, args));
    if let Some(vc) = args.view_camera.as_deref()
        && vc.len() == 6
    {
        camera.target = [vc[0], vc[1], vc[2]];
        camera.distance = vc[3];
        camera.yaw = vc[4];
        camera.pitch = vc[5];
    }
    let out = args
        .screenshot
        .clone()
        .unwrap_or_else(|| PathBuf::from("m3_frame.png"));

    let (device, queue) = pollster::block_on(headless_device("Myth III First Look"))?;
    let width = args.width;
    let height = args.height;

    let mut scene = M3GpuScene::new(
        &device,
        &queue,
        map,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        wgpu::TextureFormat::Rgba8Unorm,
        (width, height),
        snapshot.is_some(),
    );
    let mut hud_state = initial_m3_hud_state(map, snapshot.as_ref());
    hud_state.event_banner = casualty_tracker.current(sim_tick);
    if let Some(snap) = snapshot.as_ref() {
        if let Some(outcome) = snap.game_over {
            hud_state.fade = Some(match outcome.kind {
                M3GameOutcomeKind::Victory => M3ScreenFade::to_white(0.5),
                M3GameOutcomeKind::Defeat => M3ScreenFade::to_black(0.5),
            });
        } else if let Some(fade) = snap.fade {
            hud_state.fade = compute_script_fade(fade, snap.tick);
        }
    }
    let offscreen = Offscreen::new(&device, (width, height), wgpu::TextureFormat::Rgba8Unorm);

    let render_start = Instant::now();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Myth III First Look Encoder"),
    });
    let ui = UiScale::new(args.ui_scale.unwrap_or_default(), width, height);
    let draw_count = scene.render(
        &device,
        &queue,
        &mut encoder,
        &offscreen.color,
        &offscreen.interface,
        &offscreen.depth,
        ui,
        args.ui_filter,
        &camera,
        map,
        snapshot.as_ref(),
        None,
        1.0,
        &hud_state,
        &[],
        sim_tick,
    );
    let pixels = offscreen.read(&device, &queue, encoder)?;
    let elapsed_ms = render_start.elapsed().as_secs_f64() * 1000.0;

    if let Some(parent) = out.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    let img = image::RgbaImage::from_raw(width, height, pixels)
        .ok_or_else(|| anyhow::anyhow!("Myth III: failed to construct RGBA image"))?;
    img.save(&out)?;

    let active_units = snapshot.as_ref().map_or(scene.unit_count, |s| {
        s.monsters.iter().filter(|m| m.active).count()
    });
    println!(
        "Myth III frame of {} ('{}', tick {}): {} scenery, {} active units ({} model draws), {} grsp, {} local lights in {:.2} ms -> {}",
        map.mesh.mesh.mesh_id,
        map.mesh_name,
        sim_tick,
        scene.scen_count,
        active_units,
        draw_count,
        scene.grsp_count(),
        scene.local_lights.len(),
        elapsed_ms,
        out.display()
    );
    Ok(())
}

impl M3WindowApp {
    pub(super) fn postgame_report(&self) -> mandrake_session::PostgameReport {
        let won = self
            .end_game
            .as_ref()
            .is_some_and(|eg| eg.outcome.kind == M3GameOutcomeKind::Victory);
        let end_code = if won { 1 } else { 2 };
        let epilogue = self.sim.as_ref().map(|sim| {
            crate::m3_menu::epilogue_page_from_carnage(
                &self.map.archive,
                self.map.mesh.mesh.mesh_id,
                self.args.difficulty,
                &sim.carnage_report(),
            )
        });
        mandrake_session::PostgameReport {
            map: mandrake_session::Text(self.map.mesh_name.as_bytes().to_vec()),
            end_tick: self.sim_tick as i32,
            end_code,
            film: self.is_replay,
            epilogue,
            ..mandrake_session::PostgameReport::default()
        }
    }

    pub(super) fn take_pending_menu_overlay(&mut self) -> Option<M3OverlayRequest> {
        self.pending_menu_overlay.take()
    }

    pub(super) fn set_last_recording_dir(&mut self, dir: Option<PathBuf>) {
        if let Some(rec) = self.recording.as_mut() {
            rec.last_recording_dir = dir;
        }
    }

    pub(super) fn build_save_recording(&self, snapshot: Option<Snapshot>) -> Option<M3Recording> {
        let thumb = snapshot
            .and_then(|s| {
                (s.width > 0
                    && s.height > 0
                    && s.rgba.len() == (s.width as usize) * (s.height as usize) * 4)
                    .then(|| M3Thumbnail::from_rgba(s.width as u16, s.height as u16, &s.rgba))
            })
            .unwrap_or_else(M3Thumbnail::black);
        self.recording
            .as_ref()
            .map(|r| r.snapshot_recording(self.sim_tick, Some(thumb)))
    }

    pub(super) fn capture_thumbnail(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        formats: crate::window_surface::SurfaceFormats,
    ) -> Snapshot {
        let size = (
            u32::from(M3Thumbnail::EXPECTED_WIDTH),
            u32::from(M3Thumbnail::EXPECTED_HEIGHT),
        );
        let live_sim = self.sim.is_some();
        let scene = self.scene.get_or_insert_with(|| {
            M3GpuScene::new(
                device,
                queue,
                &self.map,
                formats.scene,
                formats.interface,
                size,
                live_sim,
            )
        });
        let view_formats: &[wgpu::TextureFormat] = if formats.interface != formats.scene {
            &[formats.interface]
        } else {
            &[]
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("M3 Save Thumbnail Texture"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: formats.scene,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats,
        });
        let color = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let interface = texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(formats.interface),
            ..Default::default()
        });
        let depth = crate::render_passes::create_depth_view(device, size.0, size.1);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("M3 Save Thumbnail Encoder"),
        });
        let ui = UiScale::new(UiScaleMode::Native, size.0, size.1);
        let mut clean_hud = self.hud_state.clone();
        clean_hud.paused = false;
        clean_hud.hints_open = false;
        clean_hud.status_bar_visible = false;
        clean_hud.overhead_map_visible = false;
        clean_hud.fade = None;
        clean_hud.selection_box = None;
        clean_hud.formation_line = None;
        scene.render(
            device,
            queue,
            &mut encoder,
            &color,
            &interface,
            &depth,
            ui,
            self.ui_filter,
            &self.render_camera,
            &self.map,
            self.latest_snapshot.as_ref(),
            self.prev_snapshot.as_ref(),
            1.0,
            &clean_hud,
            &[],
            self.sim_tick,
        );
        let readback = crate::screenshot::Readback::encode(device, &mut encoder, &texture);
        queue.submit(std::iter::once(encoder.finish()));
        match readback.and_then(|rb| rb.read(device).ok()) {
            Some((_, pixels)) => Snapshot {
                width: size.0,
                height: size.1,
                rgba: pixels.to_rgba8().into_owned(),
            },
            None => {
                let black = M3Thumbnail::black();
                Snapshot {
                    width: size.0,
                    height: size.1,
                    rgba: black.to_rgba(),
                }
            }
        }
    }
}

pub(super) const M3_RESTORE_FRAME_BUDGET: Duration = Duration::from_millis(25);

pub(super) enum M3Mode {
    Menu,
    Restoring {
        app: Box<M3WindowApp>,
        target_tick: u32,
    },
    Game(Box<M3WindowApp>),
}

pub(super) struct M3ShellApp {
    pub(super) args: Args,
    pub(super) game_dir: PathBuf,
    pub(super) controls: Controls,
    pub(super) audio: Option<AudioLink>,
    pub(super) ui_filter: Option<UiFilter>,
    pub(super) menus: crate::m3_menu::M3Menus,
    pub(super) mode: M3Mode,
    pub(super) size: (u32, u32),
    pub(super) pending_snapshot: bool,
    pub(super) pending_saves: Vec<crate::m3_menu::M3SaveRequest>,
    pub(super) exit: bool,
}

impl M3ShellApp {
    pub(super) fn new(
        args: Args,
        game_dir: PathBuf,
        controls: Controls,
        audio: Option<AudioLink>,
        ui_filter: Option<UiFilter>,
        menu_filter: mandrake_view::interface_picture::InterfaceFilter,
    ) -> anyhow::Result<Self> {
        let menus = crate::m3_menu::M3Menus::new(&game_dir, &args, audio.clone(), menu_filter)?;
        Ok(Self::with_menus(
            args, game_dir, controls, audio, ui_filter, menus,
        ))
    }

    pub(super) fn with_menus(
        args: Args,
        game_dir: PathBuf,
        controls: Controls,
        audio: Option<AudioLink>,
        ui_filter: Option<UiFilter>,
        menus: crate::m3_menu::M3Menus,
    ) -> Self {
        let size = (args.width, args.height);
        Self {
            args,
            game_dir,
            controls,
            audio,
            ui_filter,
            menus,
            mode: M3Mode::Menu,
            size,
            pending_snapshot: false,
            pending_saves: Vec::new(),
            exit: false,
        }
    }

    pub(super) fn drop_active_game(&mut self) {
        self.pending_snapshot = false;
        self.pending_saves.clear();
        match std::mem::replace(&mut self.mode, M3Mode::Menu) {
            M3Mode::Game(mut app) => {
                app.finish();
                app.release_gpu();
            }
            M3Mode::Restoring { mut app, .. } => {
                app.audio.stop_all();
                app.release_gpu();
            }
            M3Mode::Menu => {}
        }
    }

    pub(super) fn write_save_now(
        &mut self,
        req: crate::m3_menu::M3SaveRequest,
        snapshot: Option<Snapshot>,
    ) {
        let Some(saves_dir) = self.menus.our_saves_dir().map(Path::to_path_buf) else {
            warn!("Myth III: no saves directory configured");
            let step = self.menus.notify_game_saved(None);
            self.apply_menu_step(step);
            return;
        };
        let name = match req {
            crate::m3_menu::M3SaveRequest::Named(name) => name,
            crate::m3_menu::M3SaveRequest::Autosave => self.menus.autosave_name(),
            crate::m3_menu::M3SaveRequest::Quicksave => self.menus.quicksave_name(),
        };
        let saved = if let M3Mode::Game(app) = &self.mode {
            app.build_save_recording(snapshot).and_then(|mut rec| {
                match crate::m3_menu::write_m3_save_file(
                    &saves_dir,
                    &app.map.archive,
                    &name,
                    &mut rec,
                ) {
                    Ok(file) => {
                        info!(
                            "Myth III: saved game '{}' at tick {} -> {}",
                            file.name.to_plain_utf8(),
                            file.end_tick,
                            file.path.display()
                        );
                        Some(file)
                    }
                    Err(e) => {
                        warn!("Myth III: failed to write saved game: {e}");
                        None
                    }
                }
            })
        } else {
            None
        };
        let step = self.menus.notify_game_saved(saved);
        self.apply_menu_step(step);
    }

    pub(super) fn apply_menu_step(&mut self, step: crate::m3_menu::M3MenuStep) {
        if step.drop_game {
            self.drop_active_game();
        }
        if let Some(paused) = step.paused
            && let M3Mode::Game(app) = &mut self.mode
        {
            app.hud_state.paused = paused;
        }
        if step.take_snapshot {
            self.pending_snapshot = true;
        }
        for req in step.save_game {
            match req {
                crate::m3_menu::M3SaveRequest::Named(name) => {
                    let snap = self.menus.take_prompt_snapshot();
                    self.write_save_now(crate::m3_menu::M3SaveRequest::Named(name), snap);
                }
                other => self.pending_saves.push(other),
            }
        }
        if let Some(launch) = step.launch {
            match launch {
                crate::m3_menu::M3Launch::Quit => {
                    self.drop_active_game();
                    self.menus.stop_sound();
                    self.exit = true;
                }
                crate::m3_menu::M3Launch::Level { level, difficulty } => {
                    self.launch_level(level, difficulty);
                }
                crate::m3_menu::M3Launch::Film(path) => {
                    self.launch_film(&path, false);
                }
                crate::m3_menu::M3Launch::Restore(path) => {
                    self.launch_film(&path, true);
                }
            }
        }
    }

    pub(super) fn launch_level(&mut self, level: FourCC, difficulty: i16) {
        self.menus.stop_sound();
        self.drop_active_game();
        match load_m3_map_by_id(&self.game_dir, level) {
            Ok(map) => {
                let mut args = self.args.clone();
                args.difficulty = difficulty;
                args.replay = None;
                args.mesh = Some(level.as_str().to_owned());
                let mut app = M3WindowApp::new(
                    args,
                    map,
                    self.controls.clone(),
                    self.audio.clone(),
                    self.ui_filter,
                );
                app.managed_by_menus = true;
                app.size = self.size;
                app.set_last_recording_dir(self.menus.our_films_dir().map(Path::to_path_buf));
                app.begin_entry_fade();
                self.mode = M3Mode::Game(Box::new(app));
                let step = self.menus.notify_loaded();
                self.apply_menu_step(step);
            }
            Err(err) => {
                warn!("Myth III: failed to load level {level}: {err}");
                let step = self.menus.notify_load_failed(err.to_string());
                self.apply_menu_step(step);
            }
        }
    }

    pub(super) fn launch_film(&mut self, path: &Path, restore: bool) {
        self.menus.stop_sound();
        self.drop_active_game();
        match load_m3_map(&self.game_dir, Some(path), None) {
            Ok(map) => {
                let mut args = self.args.clone();
                args.replay = Some(path.to_path_buf());
                args.mesh = None;
                let mut app = M3WindowApp::new(
                    args,
                    map,
                    self.controls.clone(),
                    self.audio.clone(),
                    self.ui_filter,
                );
                app.managed_by_menus = true;
                app.size = self.size;
                if restore {
                    let target_tick = app.sim.as_ref().map_or(0, |s| s.data.film.header.end_tick);
                    self.mode = M3Mode::Restoring {
                        app: Box::new(app),
                        target_tick,
                    };
                    if target_tick == 0 {
                        let _ = self.step_restore(M3_RESTORE_FRAME_BUDGET);
                    }
                } else {
                    app.begin_entry_fade();
                    self.mode = M3Mode::Game(Box::new(app));
                    let step = self.menus.notify_loaded();
                    self.apply_menu_step(step);
                }
            }
            Err(err) => {
                warn!("Myth III: failed to load film {}: {err}", path.display());
                let step = self.menus.notify_load_failed(err.to_string());
                self.apply_menu_step(step);
            }
        }
    }

    pub(super) fn step_restore(&mut self, budget: Duration) -> bool {
        let started = Instant::now();
        let (done, tick, err) = match &mut self.mode {
            M3Mode::Restoring { app, target_tick } => {
                let target = *target_tick;
                if let Some(sim) = app.sim.as_mut() {
                    let mut failed = None;
                    while sim.tick < target {
                        if let Err(stop) = sim.step() {
                            failed = Some(stop.reason);
                            break;
                        }
                        if started.elapsed() >= budget {
                            break;
                        }
                    }
                    (sim.tick >= target && failed.is_none(), sim.tick, failed)
                } else {
                    (false, 0, Some("Myth III restore: missing sim".to_owned()))
                }
            }
            _ => return false,
        };

        if let Some(reason) = err {
            warn!("Myth III restore failed at tick {tick}: {reason}");
            self.drop_active_game();
            let step = self.menus.notify_load_failed(reason);
            self.apply_menu_step(step);
            return false;
        }

        let step = self.menus.notify_restoring(tick);
        self.apply_menu_step(step);

        if !done {
            return true;
        }

        if let M3Mode::Restoring { mut app, .. } = std::mem::replace(&mut self.mode, M3Mode::Menu) {
            let films_dir = self.menus.our_films_dir().map(Path::to_path_buf);
            if let Some(sim) = app.sim.as_ref() {
                app.sim_tick = sim.tick;
                app.latest_snapshot = Some(sim.snapshot());
                app.prev_snapshot = None;
                app.recording = M3LiveRecorder::from_restored(sim, films_dir);
            }
            app.is_replay = false;
            app.hud_state.status_bar_visible = false;
            app.sync_hud_from_snapshot();
            app.begin_entry_fade();
            self.mode = M3Mode::Game(app);
            let step = self.menus.notify_loaded();
            self.apply_menu_step(step);
        }
        false
    }

    pub(super) fn finish_active_game_to_postgame(&mut self) {
        let M3Mode::Game(mut app) = std::mem::replace(&mut self.mode, M3Mode::Menu) else {
            return;
        };
        let report = app.postgame_report();
        app.finish();
        app.release_gpu();
        self.menus.clear_input();
        let step = self.menus.notify_map_over(report);
        self.apply_menu_step(step);
    }
}

impl GameScene for M3ShellApp {
    fn opening_title(&self) -> Option<String> {
        Some(self.title())
    }

    fn finish(&mut self) {
        self.menus.stop_sound();
        self.drop_active_game();
    }

    fn on_event(&mut self, host: &mut ShellHost, event_loop: &ActiveEventLoop, event: WindowEvent) {
        host.scene_event(self, event_loop, event);
    }

    fn on_wait(&mut self, host: &mut ShellHost, event_loop: &ActiveEventLoop) {
        host.scene_wait(self, event_loop);
    }

    fn release_gpu(&mut self) -> bool {
        self.menus.release_gpu();
        match &mut self.mode {
            M3Mode::Game(app) | M3Mode::Restoring { app, .. } => {
                app.release_gpu();
            }
            M3Mode::Menu => {}
        }
        true
    }
}

impl FrameScene for M3ShellApp {
    fn title(&self) -> String {
        match &self.mode {
            M3Mode::Menu => crate::m3_menu::M3_MENU_TITLE.to_owned(),
            M3Mode::Restoring { app, .. } | M3Mode::Game(app) => app.title(),
        }
    }

    fn window_event(&mut self, event: &WindowEvent, size: (u32, u32)) {
        self.size = size;
        if let WindowEvent::CursorMoved { position, .. } = event {
            self.menus
                .record_cursor(position.x.floor() as i32, position.y.floor() as i32);
        }
        if matches!(self.mode, M3Mode::Menu | M3Mode::Restoring { .. }) || self.menus.has_overlay()
        {
            self.menus.on_window_event(event);
            return;
        }
        if let M3Mode::Game(app) = &mut self.mode {
            app.window_event(event, size);
            if let Some(req) = app.take_pending_menu_overlay() {
                let step = match req {
                    M3OverlayRequest::Pause => self.menus.open_pause(),
                    M3OverlayRequest::Hints => self.menus.open_hints(),
                    M3OverlayRequest::Quicksave => self.menus.quicksave(),
                };
                self.apply_menu_step(step);
            }
        }
    }

    fn frame(&mut self, frame: SceneFrame<'_>) {
        self.size = frame.size;
        if matches!(self.mode, M3Mode::Restoring { .. }) {
            let still_restoring = self.step_restore(M3_RESTORE_FRAME_BUDGET);
            if still_restoring || matches!(self.mode, M3Mode::Menu) {
                let step = self.menus.step(frame.ui);
                self.apply_menu_step(step);
                let mut iface = mandrake_render::InterfaceFrame {
                    device: frame.device,
                    queue: frame.queue,
                    encoder: frame.encoder,
                    target: frame.interface,
                    format: frame.formats.interface,
                    size: frame.size,
                };
                self.menus.draw(&mut iface, frame.ui, true);
                return;
            }
        }

        if matches!(self.mode, M3Mode::Menu) {
            let step = self.menus.step(frame.ui);
            self.apply_menu_step(step);
            if matches!(self.mode, M3Mode::Menu | M3Mode::Restoring { .. }) {
                let mut iface = mandrake_render::InterfaceFrame {
                    device: frame.device,
                    queue: frame.queue,
                    encoder: frame.encoder,
                    target: frame.interface,
                    format: frame.formats.interface,
                    size: frame.size,
                };
                self.menus.draw(&mut iface, frame.ui, true);
                return;
            }
        }

        if self.menus.has_overlay() {
            let step = self.menus.step(frame.ui);
            self.apply_menu_step(step);
            if matches!(self.mode, M3Mode::Menu | M3Mode::Restoring { .. }) {
                let _ = self.menus.step(frame.ui);
                let mut iface = mandrake_render::InterfaceFrame {
                    device: frame.device,
                    queue: frame.queue,
                    encoder: frame.encoder,
                    target: frame.interface,
                    format: frame.formats.interface,
                    size: frame.size,
                };
                self.menus.draw(&mut iface, frame.ui, true);
                return;
            }
        }

        if self.pending_snapshot || !self.pending_saves.is_empty() {
            let captured = if let M3Mode::Game(app) = &mut self.mode {
                Some(app.capture_thumbnail(frame.device, frame.queue, frame.formats))
            } else {
                None
            };
            if std::mem::take(&mut self.pending_snapshot)
                && let Some(snap) = captured.clone()
            {
                let step = self.menus.notify_snapshot(snap);
                self.apply_menu_step(step);
            }
            let pending = std::mem::take(&mut self.pending_saves);
            for req in pending {
                self.write_save_now(req, captured.clone());
            }
        }

        if let M3Mode::Game(app) = &self.mode
            && app.wants_exit()
        {
            self.finish_active_game_to_postgame();
            let _ = self.menus.step(frame.ui);
            let mut iface = mandrake_render::InterfaceFrame {
                device: frame.device,
                queue: frame.queue,
                encoder: frame.encoder,
                target: frame.interface,
                format: frame.formats.interface,
                size: frame.size,
            };
            self.menus.draw(&mut iface, frame.ui, true);
            return;
        }

        let SceneFrame {
            device,
            queue,
            encoder,
            color,
            interface,
            size,
            formats,
            ui,
        } = frame;

        if let M3Mode::Game(app) = &mut self.mode {
            app.frame(SceneFrame {
                device,
                queue,
                encoder,
                color,
                interface,
                size,
                formats,
                ui,
            });
            if self.menus.has_overlay() {
                let mut iface = mandrake_render::InterfaceFrame {
                    device,
                    queue,
                    encoder,
                    target: interface,
                    format: formats.interface,
                    size,
                };
                self.menus.draw(&mut iface, ui, false);
            }
        }
    }

    fn wants_exit(&self) -> bool {
        self.exit
    }

    fn shot_info(&self, size: (u32, u32)) -> crate::screenshot::ShotInfo {
        match &self.mode {
            M3Mode::Game(app) | M3Mode::Restoring { app, .. } => app.shot_info(size),
            M3Mode::Menu => crate::screenshot::ShotInfo {
                film: None,
                mesh: crate::m3_menu::M3_MENU_TITLE.to_owned(),
                mesh_id: String::new(),
                difficulty: None,
                tick: 0,
                subtitle: None,
                size,
                observer: [0.0; 6],
                view_camera: [0.0; 6],
                game_speed: GAME_SPEEDS[DEFAULT_SPEED_INDEX],
                paused: false,
                selection: Vec::new(),
                fraction: 0,
                sampling: format!("{:?}", self.args.sampling),
                fog: self.args.fog.unwrap_or(crate::args::Fog::Engine),
                fog_seconds: 0.0,
                reflection_soft_edge: false,
                hover: None,
                caps_lock: false,
                overhead_map: false,
                ui_scale: None,
                argv: std::env::args().collect(),
                cwd: std::env::current_dir().ok(),
            },
        }
    }
}

pub(crate) fn opens_m3_menus(args: &Args) -> bool {
    crate::args::wants_menu(args)
}

pub(super) fn run_m3_menu_window(args: &Args, game_dir: &Path) -> anyhow::Result<()> {
    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let (controls, _) = controls::load(args.conf.as_deref(), false);
    let mut host = ShellHost::new(args.clone());
    let dir = game_dir.to_path_buf();
    let scene = host.make_scene(
        |args, setup| {
            Ok(Box::new(M3ShellApp::new(
                args.clone(),
                dir,
                controls.clone(),
                setup.audio,
                setup.view.ui_filter,
                setup.menu_filter,
            )?))
        },
        controls.clone(),
    )?;
    let shell = Shell::new(host, scene);
    let shell = run_event_loop(event_loop, shell)?;
    match shell.and_then(|mut s| s.take_failure()) {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

pub(super) fn run_m3_window(args: &Args, map: M3Map) -> anyhow::Result<()> {
    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let (controls, _) = controls::load(args.conf.as_deref(), false);
    let mut host = ShellHost::new(args.clone());
    let scene = host.make_scene(
        |args, setup| {
            let mut app = M3WindowApp::new(
                args.clone(),
                map,
                controls.clone(),
                setup.audio,
                setup.view.ui_filter,
            );
            app.set_last_recording_dir(crate::m3_menu::our_m3_films_dir());
            Ok(Box::new(app))
        },
        controls.clone(),
    )?;
    let shell = Shell::new(host, scene);
    let shell = run_event_loop(event_loop, shell)?;
    match shell.and_then(|mut s| s.take_failure()) {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

pub(crate) fn run_m3(args: &Args, game_dir: &Path) -> anyhow::Result<()> {
    if opens_m3_menus(args) {
        return run_m3_menu_window(args, game_dir);
    }
    let map = load_m3_map(game_dir, args.replay.as_deref(), args.mesh.as_deref())?;
    if args.screenshot.is_some() || args.headless {
        run_m3_headless(args, &map)
    } else {
        run_m3_window(args, map)
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::super::test_support::*;

    use super::super::window::*;

    #[test]
    fn m3_window_app_steps_camera_and_handles_focus_and_wheel() {
        let args = Args::parse_from(["mandrake", "--game", "myth3"]);
        let controls = Controls::default();
        let app = M3WindowApp::new(args, test_map(), controls, None, None);
        assert_eq!(app.camera.principal_offset_y, 0.0);
        assert_eq!(app.camera.near, 1.0);
        let mut app = app;
        assert_eq!(app.title(), "Myth III — Test Map (01yu)");
        assert!(!app.wants_exit());

        let initial_origin = app.observer.origin;
        if let Some(key) = crate::app::input::myth_key(KeyCode::KeyW) {
            app.keys.press(key);
        }
        let start = app.last_tick;
        app.tick_to(start + OBSERVER_TICK * 5);
        assert_ne!(app.observer.origin, initial_origin);

        app.wheel_notch(1.0);
        app.window_event(&WindowEvent::Focused(false), (1280, 720));
        assert!(app.mouse.is_none());
        assert_eq!(app.observer.velocity, [0.0; 5]);
        assert!(app.release_gpu());
    }

    #[test]
    fn camera_alpha_and_catch_up_clamp() {
        assert_eq!(camera_alpha(Duration::ZERO), 0.0);
        assert!((camera_alpha(OBSERVER_TICK / 2) - 0.5).abs() < 0.01);
        assert_eq!(camera_alpha(OBSERVER_TICK * 3), 1.0);

        let t0 = Instant::now();
        let t1 = t0 + Duration::from_secs(2);
        let clamped = catch_up_from(t0, t1);
        assert_eq!(t1.saturating_duration_since(clamped), OBSERVER_CATCH_UP);
    }

    #[test]
    fn hud_status_bar_toggle_formation_highlight_and_unit_sets() {
        let args = Args::parse_from(["mandrake", "--game", "myth3"]);
        let mut app = M3WindowApp::new(args, test_map(), Controls::default(), None, None);
        assert!(!app.hud_state.status_bar_visible);
        app.apply_hud_action(M3HudAction::ToggleStatusBar);
        assert!(app.hud_state.status_bar_visible);
        app.apply_hud_action(M3HudAction::ToggleStatusBar);
        assert!(!app.hud_state.status_bar_visible);
        assert!(initial_m3_hud_state(&test_map(), None).status_bar_visible);

        app.apply_hud_action(M3HudAction::BottomCommand(10));
        assert_eq!(app.active_formation, 2);
        assert_eq!(app.hud_state.active_bottom_button, Some(10));

        app.selected_unit_ids = vec![1, 2];
        app.handle_control_group(0, true);
        assert!(app.hud_state.populated_unit_sets[0]);
        assert!(!app.hud_state.populated_unit_sets[1]);
        assert_eq!(app.hud_state.active_unit_set, Some(1));
    }

    #[test]
    fn toggle_fps_display_action_toggles_hud_fps_text() {
        let args = Args::parse_from(["mandrake", "--game", "myth3"]);
        let controls = Controls::default();
        let mut app = M3WindowApp::new(args, test_map(), controls, None, None);
        assert_eq!(app.hud_state.fps_text, None);

        let delete_key = crate::app::input::myth_key(KeyCode::Delete).expect("Delete key");
        let actions = app.controls.actions_for_press(delete_key, &app.keys);
        assert!(
            actions.contains(&ControlAction::ToggleFpsDisplay),
            "expected ForwardDelete to trigger ToggleFpsDisplay, got {actions:?}"
        );

        app.toggle_fps_display();
        assert_eq!(app.hud_state.fps_text.as_deref(), Some("fps: --\r"));

        for f in 0..240u32 {
            app.fps.frame_presented(f * 4);
        }
        app.sync_fps_text();
        let text = app
            .hud_state
            .fps_text
            .as_deref()
            .expect("fps text when enabled");
        assert!(
            text.starts_with("fps: ") && text != "fps: --\r",
            "expected measured fps, got {text:?}"
        );

        app.toggle_fps_display();
        assert_eq!(app.hud_state.fps_text, None);
    }

    #[test]
    fn opens_m3_menus_matches_direct_launch_and_menu_rules() {
        let bare = Args::parse_from(["mandrake", "--game", "myth3"]);
        assert!(opens_m3_menus(&bare));

        let with_replay = Args::parse_from(["mandrake", "--game", "myth3", "--replay", "film.rec"]);
        assert!(!opens_m3_menus(&with_replay));

        let with_mesh = Args::parse_from(["mandrake", "--game", "myth3", "--mesh", "01yu"]);
        assert!(!opens_m3_menus(&with_mesh));

        let with_headless = Args::parse_from(["mandrake", "--game", "myth3", "--headless"]);
        assert!(!opens_m3_menus(&with_headless));

        let with_screenshot =
            Args::parse_from(["mandrake", "--game", "myth3", "--screenshot", "out.png"]);
        assert!(!opens_m3_menus(&with_screenshot));
    }

    #[test]
    fn m3_direct_window_app_has_no_entry_fade() {
        let args = Args::parse_from(["mandrake", "--game", "myth3", "--mute"]);
        let app = M3WindowApp::new(args, test_map(), Controls::default(), None, None);
        assert_eq!(app.entry_fade, None);
        assert_eq!(app.effective_fade(Instant::now()), None);
    }
}
