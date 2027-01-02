use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use mandrake_common::FourCC;
use mandrake_m3_render::M3GroundMarkerDraw;
#[cfg(test)]
use mandrake_m3_sim::M3PlayerCommand;
use mandrake_m3_sim::{M3GameOutcomeKind, M3Sim, M3SimSnapshot};
use mandrake_rec::m3::{M3MonsterInitializer, M3Recording, M3SavedObserver, M3Thumbnail};
use mandrake_rec::saved_game::Snapshot;
use mandrake_view::camera::{Camera, CameraState, ObserverController, myth_observer};
use mandrake_view::model_surfaces::WorldFrame;

use crate::app::cursor::CursorBitmap;
use crate::args::Args;
use crate::audio_out::AudioLink;
use crate::camera_control::CameraControl;
use crate::clock::Instant;
use crate::controls::{Controls, HeldKeys, WheelState};
use crate::game_speed::GAME_SPEEDS;
use crate::m3_audio::M3AudioPlayer;
use crate::m3_hud::{M3HudState, M3PopupTracker, M3SubtitleTracker};
use crate::selection_input::SelectionMachine;
use crate::ui_scale::{UiFilter, UiScale, UiScaleMode};

use super::effects::M3GroundMarkers;
use super::hud_sync::{
    M3CasualtyTracker, M3EndGame, M3EntryFade, M3HudUnitsSyncCache, M3NotificationStrings,
    M3UnitNameEntry, hud_units_from_snapshot_for_team, initial_m3_hud_state_for_team,
    load_m3_unit_names, subtitle_tracker_from_snapshot, sync_m3_hud_flags,
    sync_m3_observer_minimap,
};
use super::input::{M3RightOrbitDrag, M3SavedCameraPose, M3ScriptedCameraPan, M3SelectionPrompts};
use super::map::{
    M3Map, init_m3_sim_with_veterans, observer_limits, place_camera_at, start_camera,
    start_camera_for,
};
use super::picking::{M3MouseState, M3PickBoundsCache};
use super::ragdoll::M3RagdollManager;
use super::recording::M3LiveRecorder;
use super::scene::M3GpuScene;

use super::frame_budget::M3FrameBudget;
#[cfg(test)]
pub(super) use super::game_scene_tests as tests;

pub(super) const OBSERVER_TICK: Duration = Duration::from_micros(33_333);
pub(super) const OBSERVER_CATCH_UP: Duration = Duration::from_millis(250);
pub(super) const DEFAULT_SPEED_INDEX: usize = 5;

pub(super) fn catch_up_from(last_tick: Instant, now: Instant) -> Instant {
    match now.checked_sub(OBSERVER_CATCH_UP) {
        Some(earliest) if earliest > last_tick => earliest,
        _ => last_tick,
    }
}

pub(super) fn camera_alpha(since_tick: Duration) -> f32 {
    (since_tick.as_secs_f32() / OBSERVER_TICK.as_secs_f32()).clamp(0.0, 1.0)
}

pub(super) const M3_TARGET_HIGHLIGHT_TICKS: u8 = 7;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) struct M3TargetObjectHighlight {
    pub(super) object_index: i16,
    pub(super) object_identifier: i16,
    pub(super) remaining_ticks: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum M3OverlayRequest {
    Pause,
    Hints,
    Quicksave,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum M3SceneJumpReset {
    ForwardVfx,
    RewindAll,
}

pub(super) struct M3InputState {
    pub(super) controls: Controls,
    pub(super) keys: HeldKeys,
    pub(super) caps_lock_key: crate::interface_state::CapsLockKey,
    pub(super) wheel: WheelState,
    pub(super) wheel_notches: crate::app::input::WheelNotches,
    pub(super) mouse: Option<(f32, f32)>,
    pub(super) mouse_input: M3MouseState,
    pub(super) middle_drag_last: Option<(f32, f32)>,
    pub(super) right_orbit_drag: Option<M3RightOrbitDrag>,
    pub(super) minimap_click_location: Option<(i32, i32)>,
    pub(super) minimap_order_drag: bool,
    pub(super) pending_waypoints: Vec<(i32, i32)>,
    pub(super) hud_left_down: bool,
    pub(super) pending_clear_selection: bool,
    pub(super) selection_machine: SelectionMachine,
    pub(super) selected_unit_ids: Vec<i16>,
    pub(super) selected_set_scratch: std::collections::HashSet<i16>,
    pub(super) selectable_ids_scratch: std::collections::HashSet<i16>,
    pub(super) hovered_monster_id: Option<i16>,
    pub(super) control_groups: [Vec<i16>; 10],
    pub(super) unit_set_recording: bool,
    pub(super) active_formation: i16,
    pub(super) last_formation_press: Option<(i16, u32)>,
    pub(super) winit_modifiers: winit::keyboard::ModifiersState,
}

impl M3InputState {
    fn new(controls: Controls, caps_lock: bool) -> Self {
        let mut selection_machine = SelectionMachine::default();
        selection_machine.modern_mouse_controls = controls.options.modern_mouse_controls;
        selection_machine.left_drag_bands = controls.options.left_click_doesnt_gesture;
        selection_machine.right_click =
            crate::app::input::right_click_mode(controls.options.right_click);
        let mut caps_lock_key = crate::interface_state::CapsLockKey::default();
        if caps_lock {
            caps_lock_key.press();
        }
        Self {
            controls,
            keys: HeldKeys::default(),
            caps_lock_key,
            wheel: WheelState::default(),
            wheel_notches: crate::app::input::WheelNotches::default(),
            mouse: None,
            mouse_input: M3MouseState::default(),
            middle_drag_last: None,
            right_orbit_drag: None,
            minimap_click_location: None,
            minimap_order_drag: false,
            pending_waypoints: Vec::new(),
            hud_left_down: false,
            pending_clear_selection: false,
            selection_machine,
            selected_unit_ids: Vec::new(),
            selected_set_scratch: std::collections::HashSet::new(),
            selectable_ids_scratch: std::collections::HashSet::new(),
            hovered_monster_id: None,
            control_groups: std::array::from_fn(|_| Vec::new()),
            unit_set_recording: false,
            active_formation: 0,
            last_formation_press: None,
            winit_modifiers: winit::keyboard::ModifiersState::empty(),
        }
    }
}

pub(super) struct M3CameraRig {
    pub(super) camera: Camera,
    pub(super) camera_before: CameraState,
    pub(super) render_camera: Camera,
    pub(super) observer: ObserverController,
    pub(super) director: crate::director_bridge::DirectorBridge,
    pub(super) last_director_frame: Instant,
    pub(super) camera_control: CameraControl,
    pub(super) scripted_camera_pan: Option<M3ScriptedCameraPan>,
    pub(super) saved_camera_pose: Option<M3SavedCameraPose>,
    pub(super) last_applied_camera_seq: Option<u32>,
    pub(super) last_applied_camera_hint_tick: Option<u32>,
}

pub(super) struct M3HudSyncState {
    pub(super) entry_fade: Option<M3EntryFade>,
    pub(super) end_game: Option<M3EndGame>,
    pub(super) subtitle_tracker: M3SubtitleTracker,
    pub(super) display_chat: crate::hud::DisplayChat,
    pub(super) dialogue_history_pinned: bool,
    pub(super) popup_tracker: M3PopupTracker,
    pub(super) notification_strings: M3NotificationStrings,
    pub(super) selection_prompts: M3SelectionPrompts,
    pub(super) casualty_tracker: M3CasualtyTracker,
    pub(super) last_unit_trading_applied: bool,
    pub(super) unit_names: HashMap<FourCC, M3UnitNameEntry>,
    pub(super) pick_bounds: M3PickBoundsCache,
    pub(super) hud_state: M3HudState,
    pub(super) hud_units_cache: M3HudUnitsSyncCache,
    pub(super) ground_markers: M3GroundMarkers,
    pub(super) ground_markers_scratch: Vec<M3GroundMarkerDraw>,
    pub(super) target_object_highlight: Option<M3TargetObjectHighlight>,
    pub(super) marker_tick: u32,
}

pub(super) struct M3RenderHost {
    pub(super) size: (u32, u32),
    pub(super) ui: UiScale,
    pub(super) ui_filter: Option<UiFilter>,
    pub(super) window: Option<std::sync::Arc<winit::window::Window>>,
    pub(super) focused: bool,
    pub(super) has_custom_cursor: bool,
    pub(super) os_cursor_hidden: bool,
    pub(super) suppress_hud_cursor: bool,
    pub(super) scene: Option<M3GpuScene>,
    pub(super) ragdolls: Option<M3RagdollManager>,
    pub(super) last_ragdoll_frame: Instant,
    pub(super) frame_budget: Option<M3FrameBudget>,
    pub(super) depth: Option<((u32, u32), wgpu::TextureView)>,
    pub(super) scene_scale: Option<mandrake_render::SceneScaleTarget>,
    pub(super) dev_console: crate::dev_console::DevConsole,
    pub(super) frame_timing: crate::dev_console::FrameTimingTracker,
    pub(super) fps_cap_override: Option<crate::app::fps_cap::FpsCap>,
    pub(super) ui_zoom_override: Option<u16>,
    pub(super) ao_config: mandrake_render::GtaoConfig,
    pub(super) pending_enhanced_fire: Option<bool>,
}

pub(super) struct M3WindowApp {
    pub(super) args: Args,
    pub(super) map: M3Map,
    pub(super) sim: Option<M3Sim>,
    pub(super) net: Option<Box<super::net::M3NetWindow>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) spectator: Option<Box<crate::spectator::m3::M3SpectatorState>>,
    pub(super) net_sim_step_at: Option<Instant>,
    pub(super) chat_input: Option<(bool, String)>,
    pub(super) is_replay: bool,
    pub(super) replay_theater:
        Option<crate::replay_hud::ReplayTheater<mandrake_m3_sim::M3SimCheckpoint>>,
    pub(super) replay_tracker: super::replay_theater::M3ReplayTracker,
    pub(super) broadcast_hud: Option<crate::replay_hud::BroadcastSessionData>,
    pub(super) pending_scene_jump_reset: Option<M3SceneJumpReset>,
    pub(super) recording: Option<M3LiveRecorder>,
    pub(super) managed_by_menus: bool,
    pub(super) pending_menu_overlay: Option<M3OverlayRequest>,
    pub(super) prev_snapshot: Option<M3SimSnapshot>,
    pub(super) latest_snapshot: Option<M3SimSnapshot>,
    pub(super) snapshot_rev: u64,
    pub(super) render_alpha: f32,
    pub(super) pending_blood_marks: Vec<mandrake_m3_sim::M3BloodMark>,
    pub(super) pending_ground_stains: Vec<mandrake_m3_sim::M3GroundStain>,
    pub(super) audio: M3AudioPlayer,
    pub(super) audio_link: Option<AudioLink>,
    pub(super) volume_adjust: crate::audio_out::VolumeAdjuster,
    pub(super) last_voice_tick: Option<u32>,
    pub(super) last_tick: Instant,
    pub(super) machine_clock: Instant,
    pub(super) fps: crate::hud::FpsDisplay,
    pub(super) sim_tick: u32,
    pub(super) speed_index: usize,
    pub(super) speed_accum: i32,
    pub(super) exit: bool,
    pub(super) input: M3InputState,
    pub(super) camera_rig: M3CameraRig,
    pub(super) hud_sync: M3HudSyncState,
    pub(super) render_host: M3RenderHost,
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
        Self::new_with_veterans(args, map, controls, audio_link, ui_filter, &[])
    }

    pub(super) fn new_with_veterans(
        args: Args,
        map: M3Map,
        controls: Controls,
        audio_link: Option<AudioLink>,
        ui_filter: Option<UiFilter>,
        veterans: &[M3MonsterInitializer],
    ) -> Self {
        let cli_camera_override = args.observer.is_some()
            || args.target_x.is_some()
            || args.target_z.is_some()
            || args.zoom.is_some()
            || args.yaw.is_some()
            || args.pitch.is_some();
        let (mut sim, is_replay) = init_m3_sim_with_veterans(&map, &args, false, veterans);
        let mut camera = start_camera(&map, &args);
        let mut observer = ObserverController::from_camera(&camera);
        if !cli_camera_override {
            observer.origin[1] = myth_observer::START_HEIGHT;
        }
        observer.constants = crate::start_camera::load_m3_observer_physics_constants(
            &map.game_dir,
            &args.camera_addon,
            args.include_local() && !is_replay,
            &map.archive,
        );
        observer.min_zoom = myth_observer::MIN_ZOOM_STANDARD;
        let mut camera_control = CameraControl::new_for_map(0, false);
        camera_control.limits = Some(observer_limits(&map.mesh));
        place_camera_at(&map.mesh.mesh, &observer, &mut camera);
        let camera_before = camera.current_state();
        let render_camera = camera.clone();
        let size = (args.width, args.height);
        let ui = UiScale::new(args.ui_scale.unwrap_or_default(), size.0, size.1);

        let mut ragdolls = args.m3_ragdolls_enabled().then(M3RagdollManager::new);
        let frame_budget = args.frame_budget.map(M3FrameBudget::new);
        if let Some(from_tick) = args.frame_budget_tick
            && let Some(s) = sim.as_mut()
        {
            while s.tick < from_tick {
                if s.step().is_err() {
                    break;
                }
                if let Some(rm) = ragdolls.as_mut() {
                    let deaths = s.drain_death_events();
                    if !deaths.is_empty() {
                        rm.push_death_events(&deaths);
                    }
                    let explosions = s.drain_explosion_events();
                    if !explosions.is_empty() {
                        rm.push_explosion_events(&explosions);
                    }
                    if rm.has_pending_or_active() {
                        rm.sync_and_step_from_sim(&map.archive, &map.mesh, s, 1.0 / 30.0);
                    }
                } else {
                    let _ = s.drain_death_events();
                    let _ = s.drain_explosion_events();
                }
            }
            if let Some(rm) = ragdolls.as_mut() {
                rm.sync_and_step_from_sim(&map.archive, &map.mesh, s, 0.0);
            }
        }
        let recording = if !is_replay {
            sim.as_ref().and_then(|s| M3LiveRecorder::new_solo(s, None))
        } else {
            None
        };
        let replay_theater = if is_replay {
            sim.as_ref()
                .map(super::replay_theater::new_m3_replay_theater)
        } else {
            None
        };
        let sim_tick = sim.as_ref().map_or(0, |s| s.tick);
        let latest_snapshot = sim.as_ref().map(M3Sim::snapshot);
        let subtitle_tracker = latest_snapshot
            .as_ref()
            .map(|s| subtitle_tracker_from_snapshot(&map.archive, s))
            .unwrap_or_default();
        let local_team = sim.as_ref().map_or(0, M3Sim::local_player_team);
        let is_mp = sim.as_ref().is_some_and(M3Sim::is_network_game);
        let alliances = sim.as_ref().map_or([0; 16], |s| s.data.alliances);
        let mut casualty_tracker = M3CasualtyTracker::default();
        if let Some(snap) = latest_snapshot.as_ref() {
            casualty_tracker.observe_snapshot(snap, local_team);
        }
        let unit_names = load_m3_unit_names(&map.archive);
        let notification_strings = M3NotificationStrings::from_archive(&map.archive);
        let selection_prompts = M3SelectionPrompts::from_archive(&map.archive);
        let mut hud_state = initial_m3_hud_state_for_team(
            &map,
            latest_snapshot.as_ref(),
            local_team,
            is_mp,
            alliances,
        );
        sync_m3_observer_minimap(&mut hud_state, sim.as_ref(), None, is_replay);
        if hud_state.observer_minimap
            && local_team >= 0
            && let Some(snap) = latest_snapshot.as_ref()
        {
            hud_state.units = hud_units_from_snapshot_for_team(&map.mesh.mesh, snap, &[], None, -1);
        }
        sync_m3_hud_flags(&mut hud_state, sim.as_ref());
        let iface = crate::interface_config::load(
            args.conf.as_deref(),
            args.is_headless() || (cfg!(test) && args.conf.is_none()),
        );
        hud_state.status_bar_visible = is_replay || iface.status_bar_visible;
        hud_state.bottom_bar_visible = iface.control_bar;
        let audio = M3AudioPlayer::new_with_config(
            audio_link.as_ref().map(|l| l.audio.clone()),
            &map.archive,
            &map.mesh,
            &map.game_dir,
            args.sound_3d_enabled(),
            args.reverb_mode(),
        );
        let input = M3InputState::new(controls, args.caps_lock);
        let has_custom_cursor = CursorBitmap::m3_default_from_archive(&map.archive).is_some();
        let ao_config = mandrake_render::GtaoConfig::with_quality(args.ao_quality());
        let mut app = Self {
            args,
            map,
            sim,
            net: None,
            #[cfg(not(target_arch = "wasm32"))]
            spectator: None,
            net_sim_step_at: None,
            chat_input: None,
            is_replay,
            replay_theater,
            replay_tracker: super::replay_theater::M3ReplayTracker::default(),
            broadcast_hud: None,
            pending_scene_jump_reset: None,
            recording,
            managed_by_menus: false,
            pending_menu_overlay: None,
            prev_snapshot: None,
            latest_snapshot,
            snapshot_rev: 1,
            render_alpha: 1.0,
            pending_blood_marks: Vec::new(),
            pending_ground_stains: Vec::new(),
            audio,
            audio_link,
            volume_adjust: crate::audio_out::VolumeAdjuster::default(),
            last_voice_tick: None,
            last_tick: Instant::now(),
            machine_clock: Instant::now(),
            fps: crate::hud::FpsDisplay::default(),
            sim_tick,
            speed_index: DEFAULT_SPEED_INDEX,
            speed_accum: 0,
            exit: false,
            input,
            camera_rig: M3CameraRig {
                camera,
                camera_before,
                render_camera,
                observer,
                director: crate::director_bridge::DirectorBridge::new(),
                last_director_frame: Instant::now(),
                camera_control,
                scripted_camera_pan: None,
                saved_camera_pose: None,
                last_applied_camera_seq: None,
                last_applied_camera_hint_tick: None,
            },
            hud_sync: M3HudSyncState {
                entry_fade: None,
                end_game: None,
                subtitle_tracker,
                display_chat: crate::hud::DisplayChat::default(),
                dialogue_history_pinned: false,
                popup_tracker: M3PopupTracker::default(),
                notification_strings,
                selection_prompts,
                casualty_tracker,
                last_unit_trading_applied: false,
                unit_names,
                pick_bounds: M3PickBoundsCache::default(),
                hud_state,
                hud_units_cache: M3HudUnitsSyncCache::default(),
                ground_markers: M3GroundMarkers::default(),
                ground_markers_scratch: Vec::new(),
                target_object_highlight: None,
                marker_tick: 0,
            },
            render_host: M3RenderHost {
                size,
                ui,
                ui_filter,
                window: None,
                focused: true,
                has_custom_cursor,
                os_cursor_hidden: false,
                suppress_hud_cursor: false,
                scene: None,
                ragdolls,
                last_ragdoll_frame: Instant::now(),
                frame_budget,
                depth: None,
                scene_scale: None,
                dev_console: crate::dev_console::DevConsole::new(),
                frame_timing: crate::dev_console::FrameTimingTracker::default(),
                fps_cap_override: None,
                ui_zoom_override: None,
                ao_config,
                pending_enhanced_fire: None,
            },
            #[cfg(test)]
            dispatched_commands: Vec::new(),
            #[cfg(test)]
            emitted_voice_events: Vec::new(),
            #[cfg(test)]
            emitted_narrator_sounds: Vec::new(),
        };
        if let Some(sim) = app.sim.as_mut() {
            sim.set_overhead_map_visible(app.hud_sync.hud_state.overhead_map_visible);
        }
        if !cli_camera_override {
            app.sync_camera_hint();
        }
        app.reseed_m3_alive_monsters();
        if app.args.auto_camera && app.is_replay {
            app.engage_auto_camera();
        }
        app.sync_dev_console_initial();
        if app.args.console_open {
            app.render_host.dev_console.open();
        }
        let difficulty = app.sim.as_ref().map(|s| s.difficulty);
        crate::crash_report::enter_map(
            "myth3",
            if app.is_replay { "film_replay" } else { "solo" },
            &app.map.mesh_name,
            app.map.mesh.mesh.mesh_id.as_str(),
            difficulty,
            Some(f32::from(GAME_SPEEDS[app.speed_index]) / 256.0),
            app.hud_sync.hud_state.paused,
            &[],
        );
        app
    }

    pub(super) fn new_network(
        args: Args,
        map: M3Map,
        sim: M3Sim,
        net: Box<super::net::M3NetWindow>,
        controls: Controls,
        audio_link: Option<AudioLink>,
        ui_filter: Option<UiFilter>,
    ) -> Self {
        let cli_camera_override = args.observer.is_some()
            || args.target_x.is_some()
            || args.target_z.is_some()
            || args.zoom.is_some()
            || args.yaw.is_some()
            || args.pitch.is_some();
        let local_team = sim.local_player_team();
        let mut camera = start_camera_for(&map, &args, 1, local_team.max(0));
        let mut observer = ObserverController::from_camera(&camera);
        if !cli_camera_override {
            observer.origin[1] = myth_observer::START_HEIGHT;
        }
        observer.constants = crate::start_camera::load_m3_observer_physics_constants(
            &map.game_dir,
            &args.camera_addon,
            false,
            &map.archive,
        );
        observer.min_zoom = myth_observer::MIN_ZOOM_STANDARD;
        let mut camera_control = CameraControl::new_for_map(0, false);
        camera_control.limits = Some(observer_limits(&map.mesh));
        place_camera_at(&map.mesh.mesh, &observer, &mut camera);
        let camera_before = camera.current_state();
        let render_camera = camera.clone();
        let size = (args.width, args.height);
        let ui = UiScale::new(args.ui_scale.unwrap_or_default(), size.0, size.1);

        let ragdolls = args.m3_ragdolls_enabled().then(M3RagdollManager::new);
        let frame_budget = args.frame_budget.map(M3FrameBudget::new);
        let sim_tick = sim.tick;
        let latest_snapshot = Some(sim.snapshot());
        let subtitle_tracker = latest_snapshot
            .as_ref()
            .map(|s| subtitle_tracker_from_snapshot(&map.archive, s))
            .unwrap_or_default();
        let mut casualty_tracker = M3CasualtyTracker::default();
        if let Some(snap) = latest_snapshot.as_ref() {
            casualty_tracker.observe_snapshot(snap, local_team);
        }
        let unit_names = load_m3_unit_names(&map.archive);
        let notification_strings = M3NotificationStrings::from_archive(&map.archive);
        let selection_prompts = M3SelectionPrompts::from_archive(&map.archive);
        let mut hud_state = initial_m3_hud_state_for_team(
            &map,
            latest_snapshot.as_ref(),
            local_team,
            sim.is_network_game(),
            sim.data.alliances,
        );
        sync_m3_observer_minimap(
            &mut hud_state,
            Some(&sim),
            Some(net.play.header.players.as_slice()),
            false,
        );
        if hud_state.observer_minimap
            && local_team >= 0
            && let Some(snap) = latest_snapshot.as_ref()
        {
            hud_state.units = hud_units_from_snapshot_for_team(&map.mesh.mesh, snap, &[], None, -1);
        }
        sync_m3_hud_flags(&mut hud_state, Some(&sim));
        let iface = crate::interface_config::load(
            args.conf.as_deref(),
            args.is_headless() || (cfg!(test) && args.conf.is_none()),
        );
        hud_state.status_bar_visible = iface.status_bar_visible;
        hud_state.bottom_bar_visible = iface.control_bar;
        if let Some(player) = usize::try_from(net.play.header.local_player)
            .ok()
            .and_then(|i| net.play.header.players.get(i))
        {
            if !player.team_name.is_empty() {
                hud_state.team_name = player.team_name.clone();
            } else if !player.name.is_empty() {
                hud_state.team_name = player.name.clone();
            }
        }
        let audio = M3AudioPlayer::new_with_config(
            audio_link.as_ref().map(|l| l.audio.clone()),
            &map.archive,
            &map.mesh,
            &map.game_dir,
            args.sound_3d_enabled(),
            args.reverb_mode(),
        );
        let input = M3InputState::new(controls, args.caps_lock);
        let has_custom_cursor = CursorBitmap::m3_default_from_archive(&map.archive).is_some();
        let difficulty = sim.difficulty;
        let ao_config = mandrake_render::GtaoConfig::with_quality(args.ao_quality());
        let mut app = Self {
            args,
            map,
            sim: Some(sim),
            net: Some(net),
            #[cfg(not(target_arch = "wasm32"))]
            spectator: None,
            net_sim_step_at: None,
            chat_input: None,
            is_replay: false,
            replay_theater: None,
            replay_tracker: super::replay_theater::M3ReplayTracker::default(),
            broadcast_hud: None,
            pending_scene_jump_reset: None,
            recording: None,
            managed_by_menus: false,
            pending_menu_overlay: None,
            prev_snapshot: None,
            latest_snapshot,
            snapshot_rev: 1,
            render_alpha: 1.0,
            pending_blood_marks: Vec::new(),
            pending_ground_stains: Vec::new(),
            audio,
            audio_link,
            volume_adjust: crate::audio_out::VolumeAdjuster::default(),
            last_voice_tick: None,
            last_tick: Instant::now(),
            machine_clock: Instant::now(),
            fps: crate::hud::FpsDisplay::default(),
            sim_tick,
            speed_index: DEFAULT_SPEED_INDEX,
            speed_accum: 0,
            exit: false,
            input,
            camera_rig: M3CameraRig {
                camera,
                camera_before,
                render_camera,
                observer,
                director: crate::director_bridge::DirectorBridge::new(),
                last_director_frame: Instant::now(),
                camera_control,
                scripted_camera_pan: None,
                saved_camera_pose: None,
                last_applied_camera_seq: None,
                last_applied_camera_hint_tick: None,
            },
            hud_sync: M3HudSyncState {
                entry_fade: None,
                end_game: None,
                subtitle_tracker,
                display_chat: crate::hud::DisplayChat::default(),
                dialogue_history_pinned: false,
                popup_tracker: M3PopupTracker::default(),
                notification_strings,
                selection_prompts,
                casualty_tracker,
                last_unit_trading_applied: false,
                unit_names,
                pick_bounds: M3PickBoundsCache::default(),
                hud_state,
                hud_units_cache: M3HudUnitsSyncCache::default(),
                ground_markers: M3GroundMarkers::default(),
                ground_markers_scratch: Vec::new(),
                target_object_highlight: None,
                marker_tick: 0,
            },
            render_host: M3RenderHost {
                size,
                ui,
                ui_filter,
                window: None,
                focused: true,
                has_custom_cursor,
                os_cursor_hidden: false,
                suppress_hud_cursor: false,
                scene: None,
                ragdolls,
                last_ragdoll_frame: Instant::now(),
                frame_budget,
                depth: None,
                scene_scale: None,
                dev_console: crate::dev_console::DevConsole::new(),
                frame_timing: crate::dev_console::FrameTimingTracker::default(),
                fps_cap_override: None,
                ui_zoom_override: None,
                ao_config,
                pending_enhanced_fire: None,
            },
            #[cfg(test)]
            dispatched_commands: Vec::new(),
            #[cfg(test)]
            emitted_voice_events: Vec::new(),
            #[cfg(test)]
            emitted_narrator_sounds: Vec::new(),
        };
        if let Some(sim) = app.sim.as_mut() {
            sim.set_overhead_map_visible(app.hud_sync.hud_state.overhead_map_visible);
        }
        if !cli_camera_override {
            app.sync_camera_hint();
        }
        app.reseed_m3_alive_monsters();
        app.sync_dev_console_initial();
        if app.args.console_open {
            app.render_host.dev_console.open();
        }
        crate::crash_report::enter_map(
            "myth3",
            "network",
            &app.map.mesh_name,
            app.map.mesh.mesh.mesh_id.as_str(),
            Some(difficulty),
            Some(f32::from(GAME_SPEEDS[app.speed_index]) / 256.0),
            false,
            &[],
        );
        app
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn new_spectator(
        args: Args,
        map: M3Map,
        sim: M3Sim,
        spectator: Box<crate::spectator::m3::M3SpectatorState>,
        controls: Controls,
        audio_link: Option<AudioLink>,
        ui_filter: Option<UiFilter>,
    ) -> Self {
        let cli_camera_override = args.observer.is_some()
            || args.target_x.is_some()
            || args.target_z.is_some()
            || args.zoom.is_some()
            || args.yaw.is_some()
            || args.pitch.is_some();
        let mut camera = start_camera_for(&map, &args, 1, 0);
        let mut observer = ObserverController::from_camera(&camera);
        if !cli_camera_override {
            observer.origin[1] = myth_observer::START_HEIGHT;
        }
        observer.constants = crate::start_camera::load_m3_observer_physics_constants(
            &map.game_dir,
            &args.camera_addon,
            false,
            &map.archive,
        );
        observer.min_zoom = myth_observer::MIN_ZOOM_STANDARD;
        let mut camera_control = CameraControl::new_for_map(0, false);
        camera_control.limits = Some(observer_limits(&map.mesh));
        place_camera_at(&map.mesh.mesh, &observer, &mut camera);
        let camera_before = camera.current_state();
        let render_camera = camera.clone();
        let size = (args.width, args.height);
        let ui = UiScale::new(args.ui_scale.unwrap_or_default(), size.0, size.1);

        let ragdolls = args.m3_ragdolls_enabled().then(M3RagdollManager::new);
        let frame_budget = args.frame_budget.map(M3FrameBudget::new);
        let sim_tick = sim.tick;
        let latest_snapshot = Some(sim.snapshot());
        let subtitle_tracker = latest_snapshot
            .as_ref()
            .map(|s| subtitle_tracker_from_snapshot(&map.archive, s))
            .unwrap_or_default();
        let casualty_tracker = M3CasualtyTracker::default();
        let unit_names = load_m3_unit_names(&map.archive);
        let notification_strings = M3NotificationStrings::from_archive(&map.archive);
        let selection_prompts = M3SelectionPrompts::from_archive(&map.archive);
        let mut hud_state = initial_m3_hud_state_for_team(
            &map,
            latest_snapshot.as_ref(),
            -1,
            sim.is_network_game(),
            sim.data.alliances,
        );
        sync_m3_observer_minimap(
            &mut hud_state,
            Some(&sim),
            Some(sim.data.film.header.players.as_slice()),
            true,
        );
        if let Some(snap) = latest_snapshot.as_ref() {
            hud_state.units = hud_units_from_snapshot_for_team(&map.mesh.mesh, snap, &[], None, -1);
        }
        sync_m3_hud_flags(&mut hud_state, Some(&sim));
        let iface = crate::interface_config::load(
            args.conf.as_deref(),
            args.is_headless() || (cfg!(test) && args.conf.is_none()),
        );
        hud_state.status_bar_visible = iface.status_bar_visible;
        hud_state.bottom_bar_visible = iface.control_bar;
        let broadcast = crate::replay_hud::BroadcastSessionData::new();
        hud_state.hints_open = broadcast.state.scores_toggled;
        let audio = M3AudioPlayer::new_with_config(
            audio_link.as_ref().map(|l| l.audio.clone()),
            &map.archive,
            &map.mesh,
            &map.game_dir,
            args.sound_3d_enabled(),
            args.reverb_mode(),
        );
        let input = M3InputState::new(controls, args.caps_lock);
        let has_custom_cursor = CursorBitmap::m3_default_from_archive(&map.archive).is_some();
        let difficulty = sim.difficulty;
        let ao_config = mandrake_render::GtaoConfig::with_quality(args.ao_quality());
        let mut app = Self {
            args,
            map,
            sim: Some(sim),
            net: None,
            spectator: Some(spectator),
            net_sim_step_at: None,
            chat_input: None,
            is_replay: true,
            replay_theater: None,
            replay_tracker: super::replay_theater::M3ReplayTracker::default(),
            broadcast_hud: Some(broadcast),
            pending_scene_jump_reset: None,
            recording: None,
            managed_by_menus: false,
            pending_menu_overlay: None,
            prev_snapshot: None,
            latest_snapshot,
            snapshot_rev: 1,
            render_alpha: 1.0,
            pending_blood_marks: Vec::new(),
            pending_ground_stains: Vec::new(),
            audio,
            audio_link,
            volume_adjust: crate::audio_out::VolumeAdjuster::default(),
            last_voice_tick: None,
            last_tick: Instant::now(),
            machine_clock: Instant::now(),
            fps: crate::hud::FpsDisplay::default(),
            sim_tick,
            speed_index: DEFAULT_SPEED_INDEX,
            speed_accum: 0,
            exit: false,
            input,
            camera_rig: M3CameraRig {
                camera,
                camera_before,
                render_camera,
                observer,
                director: crate::director_bridge::DirectorBridge::new(),
                last_director_frame: Instant::now(),
                camera_control,
                scripted_camera_pan: None,
                saved_camera_pose: None,
                last_applied_camera_seq: None,
                last_applied_camera_hint_tick: None,
            },
            hud_sync: M3HudSyncState {
                entry_fade: None,
                end_game: None,
                subtitle_tracker,
                display_chat: crate::hud::DisplayChat::default(),
                dialogue_history_pinned: false,
                popup_tracker: M3PopupTracker::default(),
                notification_strings,
                selection_prompts,
                casualty_tracker,
                last_unit_trading_applied: false,
                unit_names,
                pick_bounds: M3PickBoundsCache::default(),
                hud_state,
                hud_units_cache: M3HudUnitsSyncCache::default(),
                ground_markers: M3GroundMarkers::default(),
                ground_markers_scratch: Vec::new(),
                target_object_highlight: None,
                marker_tick: 0,
            },
            render_host: M3RenderHost {
                size,
                ui,
                ui_filter,
                window: None,
                focused: true,
                has_custom_cursor,
                os_cursor_hidden: false,
                suppress_hud_cursor: false,
                scene: None,
                ragdolls,
                last_ragdoll_frame: Instant::now(),
                frame_budget,
                depth: None,
                scene_scale: None,
                dev_console: crate::dev_console::DevConsole::new(),
                frame_timing: crate::dev_console::FrameTimingTracker::default(),
                fps_cap_override: None,
                ui_zoom_override: None,
                ao_config,
                pending_enhanced_fire: None,
            },
            #[cfg(test)]
            dispatched_commands: Vec::new(),
            #[cfg(test)]
            emitted_voice_events: Vec::new(),
            #[cfg(test)]
            emitted_narrator_sounds: Vec::new(),
        };
        if let Some(sim) = app.sim.as_mut() {
            sim.set_overhead_map_visible(app.hud_sync.hud_state.overhead_map_visible);
        }
        if !cli_camera_override {
            app.sync_camera_hint();
        }
        app.reseed_m3_alive_monsters();
        if app
            .broadcast_hud
            .as_ref()
            .is_none_or(|b| b.state.auto_camera_enabled)
        {
            app.engage_auto_camera();
        }
        app.sync_dev_console_initial();
        if app.args.console_open {
            app.render_host.dev_console.open();
        }
        crate::crash_report::enter_map(
            "myth3",
            "spectator",
            &app.map.mesh_name,
            app.map.mesh.mesh.mesh_id.as_str(),
            Some(difficulty),
            Some(f32::from(GAME_SPEEDS[app.speed_index]) / 256.0),
            false,
            &[],
        );
        app
    }

    #[allow(dead_code)]
    pub(crate) fn spectator_status(&self) -> Option<crate::spectator::SpectatorStatus> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.spectator
                .as_deref()
                .map(crate::spectator::m3::M3SpectatorState::status)
        }
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    }
}

impl M3WindowApp {
    pub(super) fn postgame_report(&self) -> mandrake_session::PostgameReport {
        let won = if self.net.is_some() {
            self.sim
                .as_ref()
                .and_then(M3Sim::local_game_outcome)
                .is_some_and(|o| o.kind == M3GameOutcomeKind::Victory)
        } else {
            self.hud_sync
                .end_game
                .as_ref()
                .is_some_and(|eg| eg.outcome.kind == M3GameOutcomeKind::Victory)
        };
        let end_code = if won { 1 } else { 2 };
        let epilogue = self.sim.as_ref().map(|sim| {
            crate::m3_menu::epilogue_page_from_carnage(
                &self.map.archive,
                self.map.mesh.mesh.mesh_id,
                sim.difficulty,
                &sim.carnage_report(),
            )
        });
        let pages = self.sim.as_ref().map(crate::m3_menu::film_pages_from_sim);
        mandrake_session::PostgameReport {
            map: mandrake_session::Text(self.map.mesh_name.as_bytes().to_vec()),
            end_tick: self.sim_tick as i32,
            end_code,
            film: self.is_replay,
            epilogue,
            pages,
            ..mandrake_session::PostgameReport::default()
        }
    }

    pub(super) fn map_end_veterans(&self) -> Vec<M3MonsterInitializer> {
        if self.is_replay {
            return Vec::new();
        }
        if let Some(net) = self.net.as_ref() {
            if !net.play.survivors().is_empty() {
                return net.play.survivors().to_vec();
            }
            return self
                .sim
                .as_ref()
                .map_or_else(Vec::new, M3Sim::build_veterans);
        }
        let won = self
            .hud_sync
            .end_game
            .as_ref()
            .is_some_and(|eg| eg.outcome.kind == M3GameOutcomeKind::Victory);
        self.sim
            .as_ref()
            .map_or_else(Vec::new, |sim| sim.map_end_veterans(won))
    }

    pub(super) fn take_pending_menu_overlay(&mut self) -> Option<M3OverlayRequest> {
        self.pending_menu_overlay.take()
    }

    pub(super) fn set_last_recording_dir(&mut self, dir: Option<PathBuf>) {
        crate::crash_report::set_last_recording_path(
            dir.as_ref().map(|d| d.join("Last Recording")),
        );
        if let Some(rec) = self.recording.as_mut() {
            rec.last_recording_dir = dir;
        }
    }

    pub(super) fn camera_frame(&self) -> WorldFrame {
        WorldFrame {
            half_width: f32::from(self.map.mesh.mesh.cell_width) * 0.5,
            half_height: f32::from(self.map.mesh.mesh.cell_height) * 0.5,
        }
    }

    pub(super) fn saved_observer(&self) -> M3SavedObserver {
        let observer = self
            .camera_rig
            .camera_control
            .observer(&self.camera_rig.observer, self.camera_frame());
        let location = observer.location();
        M3SavedObserver {
            x: location.point.0,
            y: location.point.1,
            facing: location.facing as i16,
            zoom: observer.zoom_factor(),
        }
    }

    pub(super) fn restore_saved_camera(&mut self, saved: Option<M3SavedObserver>) {
        self.camera_rig.scripted_camera_pan = None;
        self.camera_rig.saved_camera_pose = None;
        self.camera_rig.camera_control.flags = 0;
        self.camera_rig.camera_control.keep_control = false;
        if let Some(snap) = self.latest_snapshot.as_ref() {
            if let Some(last) = snap.camera_actions.last() {
                self.camera_rig.last_applied_camera_seq = Some(last.seq);
            }
            self.camera_rig.last_applied_camera_hint_tick = snap
                .camera_hint
                .map(|h| h.tick)
                .or_else(|| snap.camera_actions.last().map(|a| a.tick));
        }
        if let Some(saved) = saved {
            let frame = self.camera_frame();
            let location = crate::camera_control::ObserverLocation {
                point: (saved.x, saved.y),
                facing: saved.facing as u16,
            };
            let zoom = (saved.zoom as f32 / 65536.0)
                .clamp(self.camera_rig.observer.min_zoom, myth_observer::MAX_ZOOM);
            let interpolate =
                std::mem::replace(&mut self.camera_rig.camera_control.interpolate, false);
            self.camera_rig
                .camera_control
                .set_actual_observer_location_and_zoom(
                    location,
                    zoom,
                    self.sim_tick as i32,
                    &mut self.camera_rig.observer,
                    frame,
                );
            self.camera_rig.camera_control.interpolate = interpolate;
            place_camera_at(
                &self.map.mesh.mesh,
                &self.camera_rig.observer,
                &mut self.camera_rig.camera,
            );
            self.camera_rig.camera_before = self.camera_rig.camera.current_state();
            self.camera_rig.render_camera = self.camera_rig.camera.clone();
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
            .unwrap_or_else(M3Thumbnail::black)
            .with_observer(self.saved_observer());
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
        let scene = self.render_host.scene.get_or_insert_with(|| {
            let mut built = M3GpuScene::new(
                device,
                queue,
                &self.map,
                formats.scene,
                formats.interface,
                size,
                live_sim,
            );
            built.set_enhanced_fire(
                device,
                queue,
                &self.map.archive,
                self.args.fire_enhanced_enabled(),
            );
            built.set_point_light_shadows_enabled(
                self.args.lighting != Some(crate::args::Lighting::Off),
            );
            built.set_ao_config(self.render_host.ao_config);
            built
        });
        scene.drain_streaming_sync(device, queue);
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
        let mut clean_hud = self.hud_sync.hud_state.clone();
        clean_hud.paused = false;
        clean_hud.hints_open = false;
        clean_hud.status_bar_visible = false;
        clean_hud.overhead_map_visible = false;
        clean_hud.fade = None;
        clean_hud.selection_box = None;
        clean_hud.formation_line = None;
        clean_hud.cursor = None;
        let prev_status_bars = scene.show_all_status_bars;
        scene.set_show_all_status_bars(false);
        {
            let _phase = crate::app::guard::enter_phase(crate::app::guard::HangPhase::M3Render);
            scene.render_scaled(super::scene::M3FrameRenderParams {
                device,
                queue,
                encoder: &mut encoder,
                color: &color,
                interface: &interface,
                depth: &depth,
                scene_scale: None,
                ui,
                ui_filter: self.render_host.ui_filter,
                camera: &self.camera_rig.render_camera,
                map: &self.map,
                snapshot: self.latest_snapshot.as_ref(),
                prev_snapshot: self.prev_snapshot.as_ref(),
                alpha: 1.0,
                hud_state: &clean_hud,
                ground_markers: &[],
                sim_tick: self.sim_tick,
                ragdolls: self.render_host.ragdolls.as_mut(),
                replay_hud: None,
                broadcast_hud: None,
                hide_game_hud: false,
                dev_console: None,
            });
        }
        scene.set_show_all_status_bars(prev_status_bars);
        let readback = crate::screenshot::Readback::encode(device, &mut encoder, &texture);
        {
            let _phase = crate::app::guard::enter_phase(crate::app::guard::HangPhase::QueueSubmit);
            queue.submit(std::iter::once(encoder.finish()));
        }
        let read = {
            let _phase = crate::app::guard::enter_phase(crate::app::guard::HangPhase::Readback);
            readback.and_then(|rb| rb.read(device).ok())
        };
        match read {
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
