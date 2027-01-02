mod draw;
mod events;
mod overlays;
mod tick;

pub(crate) use draw::tfl_markers;
pub(super) use overlays::{HudGpu, draw_hud};
pub(crate) use overlays::{LiveGpu, quit_dialog_fit, quit_fit};
pub(super) use tick::play_sounds;

use crate::{tfl_frame_parts, tfl_input, tfl_live, tfl_menu, tfl_sound};

use super::input::*;
use super::scene::{TflScene, start_camera};
use super::shell::*;
use crate::app::view_settings::ViewSettings;
use crate::args::Args;
use crate::audio_out::AudioLink;
use crate::camera_control::MotionClock;
use crate::carnage_report::{EndStage, MapEnd};
use crate::clock::Instant;
use crate::controls::ControlAction;
use crate::move_marker::{LocalSprites, TFL_MAX_LOCAL_SPRITES};
use crate::object_history::{self, FRACTION_ONE};
use crate::tfl_game::TflReplay;
use crate::tfl_hud::{TflHud, TflHudSetup};
use crate::tfl_map::TflMap;
use crate::tfl_objects::TFL_CELL_SIZE;
use crate::ui_scale::UiScale;
use mandrake_common::FourCC;
use mandrake_session::UiEvent;
use mandrake_sim::game_speed::{GameMode, GameSpeed};
use mandrake_view::camera::{Camera, CameraState, ObserverController};
use mandrake_view::interface_picture::InterfaceFilter;
use mandrake_view::selection::state::HoverTracker;
use std::time::Duration;
use tfl_frame_parts::Part;
use tfl_menu::dialogs::TflQuitDialog;
use tracing::info;

pub(super) const TICK: Duration = Duration::from_micros(33_333);

pub(super) const CATCH_UP: Duration = Duration::from_millis(250);

pub(super) const RESTORE_FRAME_BUDGET: Duration = Duration::from_millis(100);

pub(super) const END_GAME_TICKS: i32 = 300;

pub(super) const SKETCH_COMMAND: u8 = 12;

pub(super) fn catch_up_from(last_tick: Instant, now: Instant) -> Instant {
    match now.checked_sub(CATCH_UP) {
        Some(earliest) if earliest > last_tick => earliest,
        _ => last_tick,
    }
}

pub(super) fn camera_alpha(since_tick: Duration) -> f32 {
    (since_tick.as_secs_f32() / TICK.as_secs_f32()).clamp(0.0, 1.0)
}

pub(super) const fn shows_system_cursor(drawn: bool) -> bool {
    !drawn
}

pub(super) fn lap(parts: &mut Option<tfl_frame_parts::FrameParts>, part: Part) {
    if let Some(p) = parts.as_mut() {
        p.lap(part);
    }
}

pub(super) struct Gpu<'a> {
    pub(super) device: &'a wgpu::Device,
    pub(super) queue: &'a wgpu::Queue,
    pub(super) interface_format: wgpu::TextureFormat,
    pub(super) ui: UiScale,
    pub(super) ui_filter: InterfaceFilter,
    pub(super) menu_filter: InterfaceFilter,
}

#[derive(Default)]
pub(super) struct ModalOverlays {
    pub(super) quit: Option<TflQuitDialog>,
    pub(super) quit_events: Vec<UiEvent>,
    pub(super) net_pause: Option<mandrake_session::Paused>,
    pub(super) net_trade: Option<mandrake_session::screen::UnitTrading>,
    pub(super) modeless_press: bool,
    pub(super) quit_gpu: Option<LiveGpu>,
}

pub(super) struct RenderInterp {
    pub(super) smooth: bool,
    pub(super) camera_before: CameraState,
    pub(super) render_camera: Camera,
    pub(super) motion: MotionClock,
    pub(super) motion_tick: Option<u32>,
    pub(super) fraction: i32,
    pub(super) hover_frames: bool,
    pub(super) hover: HoverTracker,
}

pub(super) struct FilmReplayState {
    pub(super) sound: Option<tfl_sound::TflLevelSound>,
    pub(super) end_tick: Option<u32>,
    pub(super) ui: Option<tfl_input::FilmInterface>,
    pub(super) mouse: Mouse,
    pub(super) time: u64,
    pub(super) theater:
        Option<crate::replay_hud::ReplayTheater<mandrake_tfl_sim::TflSimCheckpoint>>,
    pub(super) tracker: super::replay_theater::TflReplayTracker,
}

pub(super) struct SaveEndState {
    pub(super) snapshots: tfl_menu::TflSnapshots,
    pub(super) snapshot_copy: Option<Option<crate::screenshot::Readback>>,
    pub(super) restoring: Option<u32>,
    pub(super) end: MapEnd,
    pub(super) end_announced: bool,
}

pub(super) struct GameView {
    pub(super) map: TflMap,
    pub(super) camera: Camera,
    pub(super) observer: ObserverController,
    pub(super) director: crate::director_bridge::DirectorBridge,
    pub(super) last_director_frame: Instant,
    pub(super) replay: Option<TflReplay>,
    pub(super) speed: GameSpeed,
    pub(super) volume_adjust: crate::audio_out::VolumeAdjuster,
    pub(super) paused: bool,
    pub(super) typed: tfl_input::TypedKeys,
    pub(super) presses: Vec<(ControlAction, bool)>,
    pub(super) obmo: ObmoCamera,
    pub(super) camera_control: crate::camera_control::CameraControl,
    pub(super) scene: Option<TflScene>,
    pub(super) live: Option<Live>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) spectator: Option<crate::spectator::tfl::TflSpectatorState>,
    pub(super) broadcast_hud: Option<crate::replay_hud::BroadcastSessionData>,
    pub(super) hud: Option<TflHud>,
    pub(super) hud_gpu: Option<HudGpu>,
    pub(super) world: u64,
    pub(super) sound_rules: tfl_sound::TflSoundRules,
    pub(super) look: Option<super::scene::TflLook>,
    pub(super) settings_path: Option<std::path::PathBuf>,
    pub(super) overlays: ModalOverlays,
    pub(super) interp: RenderInterp,
    pub(super) film: FilmReplayState,
    pub(super) save: SaveEndState,
}

pub(super) fn end_stage(replay: Option<&TflReplay>, film_end: Option<u32>) -> EndStage {
    let Some(sim) = replay
        .filter(|r| r.stop().is_none())
        .and_then(TflReplay::sim)
    else {
        return EndStage::Playing;
    };
    match sim.map_actions.game.ended_at {
        Some(at) => match END_GAME_TICKS - sim.tick.saturating_sub(at) as i32 {
            left if left <= 0 => EndStage::Over,
            left => EndStage::Live { ticks_left: left },
        },
        None if film_end.is_some_and(|end| sim.tick >= end) => EndStage::FilmFrozen,
        None => EndStage::Playing,
    }
}

pub(super) fn report_follows(game: &GameView) -> bool {
    game.live.is_none()
        && game
            .replay
            .as_ref()
            .and_then(TflReplay::sim)
            .is_some_and(|s| s.game_options & mandrake_common::game_options::COOPERATIVE == 0)
}

pub(super) fn steps_on(replay: Option<&TflReplay>, film_end: Option<u32>) -> bool {
    !matches!(
        end_stage(replay, film_end),
        EndStage::Over | EndStage::FilmFrozen
    )
}

pub(super) fn live_viewer(sim: &mandrake_tfl_sim::TflSim) -> crate::tfl_hud_selection::Viewer {
    if crate::tfl_hud::local_team_eliminated(sim) {
        return crate::tfl_hud_selection::Viewer::FILM;
    }
    crate::tfl_hud_selection::Viewer {
        player: sim.local_player() as i8,
        team: sim.local_team().ok().flatten().unwrap_or(-1),
    }
}

#[allow(clippy::large_enum_variant)]
pub(super) enum LiveGame {
    Solo(tfl_live::TflLive),
    Net(Box<crate::tfl_net::TflNetWindow>),
}

impl LiveGame {
    pub(super) fn tick(&self) -> u32 {
        match self {
            Self::Solo(l) => l.tick(),
            Self::Net(n) => n.tick(),
        }
    }

    pub(super) fn stop(&self) -> Option<String> {
        match self {
            Self::Solo(l) => l.stop().map(ToString::to_string),
            Self::Net(n) => n.stop().map(str::to_string),
        }
    }

    pub(super) fn give(&mut self, command: mandrake_rec::CommandPacket) -> bool {
        match self {
            Self::Solo(l) => l.give(command),
            Self::Net(n) => crate::tfl_net::give(&mut n.play.net, &command),
        }
    }

    pub(super) fn solo(&self) -> Option<&tfl_live::TflLive> {
        match self {
            Self::Solo(l) => Some(l),
            Self::Net(_) => None,
        }
    }

    pub(super) fn solo_mut(&mut self) -> Option<&mut tfl_live::TflLive> {
        match self {
            Self::Solo(l) => Some(l),
            Self::Net(_) => None,
        }
    }

    pub(super) fn net(&self) -> Option<&crate::tfl_net::TflNetWindow> {
        match self {
            Self::Solo(_) => None,
            Self::Net(n) => Some(n),
        }
    }

    pub(super) fn net_mut(&mut self) -> Option<&mut crate::tfl_net::TflNetWindow> {
        match self {
            Self::Solo(_) => None,
            Self::Net(n) => Some(n),
        }
    }

    pub(super) fn is_net(&self) -> bool {
        matches!(self, Self::Net(_))
    }
}

pub(super) struct Live {
    pub(super) game: LiveGame,
    pub(super) selection: tfl_input::TflSelection,
    pub(super) sound: tfl_sound::TflLevelSound,
    pub(super) mouse: Mouse,
    pub(super) time: u64,
    pub(super) local_sprites: LocalSprites,
    pub(super) marker_collection: FourCC,
    pub(super) game_time: i32,
    pub(super) level: FourCC,
    pub(super) difficulty: i16,
}

impl Live {
    pub(super) fn start(
        view: &GameView,
        mut game: LiveGame,
        args: &Args,
        audio: Option<AudioLink>,
        (level, difficulty): (FourCC, i16),
    ) -> Self {
        let sources = view
            .replay
            .as_ref()
            .and_then(TflReplay::sim)
            .map(|s| s.sound_sources().to_vec())
            .unwrap_or_default();
        let mut sound = tfl_sound::TflLevelSound::open_with_config(
            &view.map,
            &sources,
            audio.filter(|_| !args.mute),
            crate::app::sound::sound_preference_flags(&args.archive),
            view.sound_rules,
            args.sound_3d_enabled(),
            args.reverb_mode(),
        );
        if let LiveGame::Solo(solo) = &mut game {
            sound.set_restored_ambient_volumes(&solo.take_restored_ambient_volumes());
        }
        if game.is_net() {
            sound.load_myth2_whisper(&args.archive);
        }
        println!("TFL game: sound: {}", sound.summary());
        let mut selection = tfl_input::TflSelection::with_rules(selection_rules(args));
        selection.strings = tfl_input::SelectionStrings::of_map(&view.map);
        selection.chat_allowed = game.is_net();
        let game_time = game.tick() as i32;
        Self {
            game,
            selection,
            sound,
            mouse: Mouse::default(),
            time: 0,
            local_sprites: LocalSprites::with_capacity(TFL_MAX_LOCAL_SPRITES),
            marker_collection: interface_collection(&view.map.archive),
            game_time,
            level,
            difficulty,
        }
    }
}

pub(crate) fn sketch_payload(flags: u16, points: &[u16]) -> Vec<u8> {
    let mut p = flags.to_be_bytes().to_vec();
    p.extend((points.len() as i16).to_be_bytes());
    for w in points {
        p.extend(w.to_be_bytes());
    }
    p
}

pub(super) fn net_news(
    net: &crate::tfl_net::TflNetWindow,
    frame: crate::tfl_net::WindowFrame,
    mut hud: Option<&mut TflHud>,
    sounds: &mut Vec<mandrake_tfl_sim::SoundEvent>,
) {
    let tick = net.tick();
    for (chat, shown) in frame.chats {
        let name = usize::try_from(chat.player)
            .ok()
            .and_then(|p| net.names.get(p))
            .cloned()
            .unwrap_or_default();
        println!(
            "TFL game: chat from player {} ({name}){} at tick {tick}: {}{}",
            chat.player,
            if chat.team_only { " to its team" } else { "" },
            String::from_utf8_lossy(&chat.text),
            if shown {
                format!(", sound {:#x}", crate::tfl_net::chat_sound(chat.team_only))
            } else {
                " (not shown: another team's)".into()
            }
        );
        if shown {
            if let Some(h) = hud.as_deref_mut() {
                h.chat(chat.player, &chat.text);
            }
            sounds.push(crate::tfl_net::game_sound(
                tick,
                crate::tfl_net::CHAT_SOUND_SITE,
                crate::tfl_net::chat_sound(chat.team_only),
            ));
        }
    }
    for (player, name) in frame.dropped {
        println!("TFL game: player {player} ({name}) left the game: dropped at tick {tick}");
        if let Some(h) = hud.as_deref_mut() {
            h.print(&net.left_line(&name));
        }
    }
}

pub(crate) fn drawn_world(
    replay: Option<&TflReplay>,
    fraction: i32,
) -> crate::world_view::WorldView {
    drawn_world_with_live(replay, fraction, None)
}

pub(super) fn drawn_world_with_live(
    replay: Option<&TflReplay>,
    fraction: i32,
    live: Option<&crate::world_view::tfl::ObjectHistory>,
) -> crate::world_view::WorldView {
    replay.map_or_else(Default::default, |r| {
        crate::world_view::tfl::pick_view(r, fraction, live)
    })
}

pub(super) fn selection_rules(args: &Args) -> crate::selection_input::SelectionRules {
    let interface = crate::interface_config::load(args.conf.as_deref(), false);
    let choice = interface.with_selection(args.selection).selection;
    println!("TFL game: selection by {choice:?}'s rules");
    choice.tfl_rules()
}

pub(super) fn speed_mode(game_mode: i16) -> GameMode {
    match game_mode {
        0 => GameMode::Film,
        NETWORK_GAME_MODE => GameMode::Network,
        _ => GameMode::Solo,
    }
}

pub(crate) fn game_start_camera(map: &TflMap, args: &Args, replay: Option<&TflReplay>) -> Camera {
    let network_team = replay
        .and_then(TflReplay::sim)
        .filter(|s| s.game_mode == NETWORK_GAME_MODE)
        .and_then(|s| s.local_team().ok().flatten());
    match network_team {
        Some(team) => super::scene::network_start_camera(map, args, team),
        None => start_camera(map, args),
    }
}

fn build_tfl_hud(
    args: &Args,
    view: &ViewSettings,
    map: &TflMap,
    replay: Option<&TflReplay>,
    tfl_tags: Option<std::sync::Arc<mandrake_tag::TagArchive>>,
) -> Option<TflHud> {
    tfl_tags
        .or_else(|| {
            crate::tfl_game::chosen_game(args).1.and_then(|dir| {
                let plugin = args.tfl_plugin.as_deref().and_then(|name| {
                    mandrake_tag::tfl::find_tfl_external_plugin_by_name(&dir, name)
                });
                mandrake_tag::tag_files::open_tfl_tags_with_plugin(
                    &dir,
                    plugin.as_ref().map(|p| p.path.as_path()),
                )
                .ok()
                .map(std::sync::Arc::new)
            })
        })
        .map(|archive| {
            let setup = match replay
                .and_then(TflReplay::sim)
                .filter(|s| s.game_mode == NETWORK_GAME_MODE)
            {
                Some(sim) => TflHudSetup::live_network(
                    map,
                    sim.local_player(),
                    sim.local_team().ok().flatten(),
                ),
                None => TflHudSetup::of_map(map),
            };
            let mut hud = TflHud::new(archive, setup);
            let interface = crate::interface_config::load(args.conf.as_deref(), false);
            hud.set_status_bar(interface.status_bar);
            hud.set_status_bar_shown(interface.status_bar_visible);
            hud.set_translucent_bars(view.translucent_bars);
            hud
        })
}

fn init_camera_and_speed(
    args: &Args,
    map: &TflMap,
    replay: Option<&TflReplay>,
) -> (
    Camera,
    ObserverController,
    crate::camera_control::CameraControl,
    GameSpeed,
    i16,
) {
    let camera = game_start_camera(map, args, replay);
    let mut observer = ObserverController::from_camera(&camera);
    observer.constants = crate::start_camera::load_observer_physics_constants(&map.archive);
    let mode = replay
        .and_then(TflReplay::sim)
        .map_or(if map.film.is_some() { 0 } else { 2 }, |s| s.game_mode);
    let teams = crate::start_camera::StartTeams {
        mode,
        ..crate::start_camera::StartTeams::solo()
    };
    observer.min_zoom = crate::start_camera::start_min_zoom(&[], &teams, false);
    let mut camera_control = crate::camera_control::CameraControl::new_for_map(0, false);
    let mesh_data = map.tag(b"mesh", map.mesh.mesh_id);
    let speed = GameSpeed::for_map(
        speed_mode(mode),
        map.mesh.mesh_id,
        mesh_data.as_deref().unwrap_or_default(),
        args.game_speed,
    );
    match mesh_data {
        Some(data) => camera_control.set_mesh_edges(
            &data,
            (map.mesh.cell_width, map.mesh.cell_height),
            TFL_CELL_SIZE,
        ),
        None => info!("TFL: no mesh tag read; the camera has no edges"),
    }
    (camera, observer, camera_control, speed, mode)
}

impl GameView {
    pub(super) fn modal(&self) -> bool {
        self.overlays
            .quit
            .as_ref()
            .is_some_and(|q| q.modeless_rect().is_none())
    }

    pub(super) fn modeless_rect(&self) -> Option<[i32; 4]> {
        self.overlays
            .quit
            .as_ref()
            .and_then(TflQuitDialog::modeless_rect)
    }

    pub(super) fn new_with_tags(
        args: &Args,
        view: &ViewSettings,
        mut map: TflMap,
        replay: Option<TflReplay>,
        tfl_tags: Option<std::sync::Arc<mandrake_tag::TagArchive>>,
    ) -> Self {
        let hud = build_tfl_hud(args, view, &map, replay.as_ref(), tfl_tags);
        let film_end = map.film.as_ref().map(|f| f.end_tick);
        let (camera, observer, camera_control, speed, mode) =
            init_camera_and_speed(args, &map, replay.as_ref());
        let look = super::scene::TflLook::new(args, &mut map, view, false);
        let telemetry_mode = match mode {
            0 => "film_replay",
            NETWORK_GAME_MODE => {
                if args.net_host.is_some() {
                    "multiplayer_host"
                } else {
                    "multiplayer_join"
                }
            }
            _ => "solo",
        };
        let difficulty = replay
            .as_ref()
            .and_then(TflReplay::sim)
            .map(|s| s.difficulty);
        crate::crash_report::enter_map(
            "tfl",
            telemetry_mode,
            &map.mesh_name,
            map.mesh.mesh_id.as_str(),
            difficulty,
            Some(f32::from(speed.speed()) / 256.0),
            false,
            &[],
        );
        let replay_theater = if mode == 0 {
            replay
                .as_ref()
                .and_then(TflReplay::sim)
                .map(|sim| super::replay_theater::new_tfl_replay_theater(&map, sim))
        } else {
            None
        };
        let mut view = Self {
            map,
            sound_rules: view.sound_rules,
            look: Some(look),
            settings_path: if cfg!(test) {
                args.conf.clone()
            } else {
                args.conf
                    .clone()
                    .or_else(crate::settings::user_settings_path)
            },
            overlays: ModalOverlays::default(),
            interp: RenderInterp {
                smooth: view.smoothing,
                camera_before: camera.current_state(),
                render_camera: camera.clone(),
                motion: MotionClock::default(),
                motion_tick: None,
                fraction: FRACTION_ONE,
                hover_frames: view.hover_frames,
                hover: HoverTracker::default(),
            },
            film: FilmReplayState {
                sound: None,
                end_tick: film_end,
                ui: None,
                mouse: Mouse::default(),
                time: 0,
                theater: replay_theater,
                tracker: super::replay_theater::TflReplayTracker::default(),
            },
            save: SaveEndState {
                snapshots: tfl_menu::TflSnapshots::default(),
                snapshot_copy: None,
                restoring: None,
                end: MapEnd::new(false),
                end_announced: false,
            },
            camera,
            observer,
            director: crate::director_bridge::DirectorBridge::new(),
            last_director_frame: Instant::now(),
            replay,
            speed,
            volume_adjust: crate::audio_out::VolumeAdjuster::default(),
            paused: false,
            typed: tfl_input::TypedKeys::default(),
            presses: Vec::new(),
            obmo: ObmoCamera::default(),
            camera_control,
            scene: None,
            live: None,
            #[cfg(not(target_arch = "wasm32"))]
            spectator: None,
            broadcast_hud: None,
            hud,
            hud_gpu: None,
            world: 0,
        };
        view.reseed_tfl_alive_monsters();
        if args.auto_camera && view.film.theater.is_some() {
            view.engage_auto_camera();
        }
        view
    }

    #[allow(dead_code)]
    pub(crate) fn spectator_status(&self) -> Option<crate::spectator::SpectatorStatus> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.spectator
                .as_ref()
                .map(crate::spectator::tfl::TflSpectatorState::status)
        }
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    }

    pub(super) fn current_night_brightness(&self) -> Option<i16> {
        if let Some(scene) = self.scene.as_ref() {
            scene.night_brightness()
        } else if let Some(look) = self.look.as_ref() {
            look.night_brightness()
        } else {
            None
        }
    }

    pub(super) fn apply_night_brightness(&mut self, pct: i16) -> bool {
        if let Some(scene) = self.scene.as_mut() {
            scene.set_night_brightness(pct)
        } else if let Some(look) = self.look.as_mut() {
            look.set_night_brightness(pct)
        } else {
            false
        }
    }

    pub(super) fn camera_frame(&self) -> mandrake_view::model_surfaces::WorldFrame {
        super::scene::world_frame((
            u32::from(self.map.mesh.cell_width),
            u32::from(self.map.mesh.cell_height),
        ))
    }

    pub(super) fn observer_state(&self) -> crate::camera_control::ObserverState {
        self.camera_control
            .observer(&self.observer, self.camera_frame())
    }

    pub(super) fn sniff_poll_with(&mut self, held: &mut Vec<u16>, key: i16) -> bool {
        let presses = std::mem::take(&mut self.presses);
        held.extend(presses.iter().filter_map(|(a, _)| a.engine_id()));
        held.sort_unstable();
        held.dedup();
        let action = mandrake_tfl_sim::sniffing::InputAction {
            key,
            ..mandrake_tfl_sim::sniffing::InputAction::with_actions(held)
        };
        let cleared = self
            .replay
            .as_mut()
            .is_some_and(|r| !r.sniff_action(&action));
        if cleared {
            if key != -1 || !presses.is_empty() {
                println!(
                    "TFL game: the sniffer cleared the poll (key {key}, presses {:?})",
                    presses
                        .iter()
                        .map(|(a, _)| a.config_name())
                        .collect::<Vec<_>>()
                );
            }
        } else {
            press_actions(self, presses);
        }
        cleared
    }

    pub(super) fn step_observer(
        &mut self,
        axes: mandrake_view::camera::myth_observer::ObserverAxes,
        shift: bool,
    ) {
        if crate::director_bridge::axes_nonzero(axes) {
            self.disengage_auto_camera();
        }
        if self.director.is_active() && !self.camera_control.user_camera_locked() {
            return;
        }
        self.observer.zoom_locked = shift;
        self.interp.camera_before = self.camera.current_state();
        crate::camera_control::step_free_observer(
            &self.camera_control,
            &mut self.observer,
            axes,
            None,
        );
    }

    pub(super) fn auto_camera_allowed(&self) -> bool {
        self.spectator_status().is_some() || (self.live.is_none() && self.replay.is_some())
    }

    fn sync_broadcast_auto_camera(&mut self) {
        if let Some(b) = self.broadcast_hud.as_mut() {
            b.state.auto_camera_enabled = self.director.is_enabled();
        }
    }

    pub(super) fn engage_auto_camera(&mut self) {
        if !self.auto_camera_allowed() || self.camera_control.user_camera_locked() {
            return;
        }
        self.director.engage(&self.observer);
        self.last_director_frame = Instant::now();
        self.sync_broadcast_auto_camera();
    }

    pub(super) fn disengage_auto_camera(&mut self) {
        if self.director.is_active() {
            self.director.disengage();
            self.sync_broadcast_auto_camera();
        }
    }

    pub(super) fn toggle_auto_camera(&mut self) {
        if !self.auto_camera_allowed() || self.camera_control.user_camera_locked() {
            return;
        }
        let on = self.director.toggle(&self.observer);
        self.last_director_frame = Instant::now();
        self.sync_broadcast_auto_camera();
        info!("TFL Auto-Camera {}", if on { "ON" } else { "OFF" });
    }

    pub(super) fn direct_or_glide_minimap(&mut self, point: (i32, i32)) {
        if self.camera_control.user_camera_locked() {
            return;
        }
        let half_w = self.map.tfl_mesh.cell_width as f32 * TFL_CELL_SIZE * 0.5;
        let half_d = self.map.tfl_mesh.cell_height as f32 * TFL_CELL_SIZE * 0.5;
        let wx = half_w - point.0 as f32 / crate::tfl_objects::WORLD_PER_RENDER_UNIT;
        let wz = point.1 as f32 / crate::tfl_objects::WORLD_PER_RENDER_UNIT - half_d;
        let tick = self.replay.as_ref().map_or(0, TflReplay::tick);
        self.director.direct_or_glide(wx, wz, tick, &self.observer);
        self.last_director_frame = Instant::now();
        self.sync_broadcast_auto_camera();
    }

    pub(super) fn step_auto_camera(&mut self, now: Instant) {
        let dt = now
            .duration_since(self.last_director_frame)
            .as_secs_f32()
            .min(0.25);
        self.last_director_frame = now;
        if !self.director.is_active() || self.camera_control.user_camera_locked() {
            return;
        }
        let Some(sim) = self.replay.as_ref().and_then(TflReplay::sim) else {
            return;
        };
        let kill_feed = self
            .broadcast_hud
            .as_ref()
            .map(|b| &b.kill_feed)
            .or_else(|| self.film.theater.as_ref().map(|t| &t.kill_feed));
        let limits = self.camera_control.limits.as_ref();
        if self.director.step_tfl(
            sim,
            (self.map.tfl_mesh.cell_width, self.map.tfl_mesh.cell_height),
            kill_feed,
            dt,
            &mut self.observer,
            limits,
        ) {
            self.place_camera();
            self.interp.camera_before = self.camera.current_state();
        }
    }

    pub(super) fn place_camera(&mut self) {
        place_camera_at(&self.map, &self.observer, &mut self.camera);
    }

    pub(super) fn begin_frame(&mut self, since_tick: Duration, now_ms: u32) {
        let alpha = camera_alpha(since_tick);
        self.interp.render_camera = if self.interp.smooth && alpha < 1.0 {
            self.camera.interpolate(&self.interp.camera_before, alpha)
        } else {
            self.camera.clone()
        };
        self.interp.fraction = match self.replay.as_ref() {
            Some(r) if self.interp.smooth => {
                let speed = self
                    .speed
                    .speed()
                    .min(mandrake_sim::game_speed::NORMAL_SPEED);
                if self.interp.motion_tick != Some(r.tick()) {
                    self.interp.motion_tick = Some(r.tick());
                    let late = since_tick.as_millis().min(u128::from(now_ms)) as u32;
                    self.interp.motion.fraction(r.tick(), now_ms - late, speed);
                }
                object_history::frame_fraction(self.interp.motion.fraction(r.tick(), now_ms, speed))
            }
            _ => FRACTION_ONE,
        };
    }
}
