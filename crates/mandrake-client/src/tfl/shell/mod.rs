mod lifecycle;
mod menus;
mod overlays;
#[cfg(test)]
mod tests;

use crate::{tfl_frame_parts, tfl_live, tfl_menu};

use crate::app::cursor::{CursorBitmap, SoftwareCursor};
use crate::app::cutscene::{Cutscene, HdLookup};
#[cfg(not(target_arch = "wasm32"))]
use crate::app::game_scene::SceneFrame;
use crate::app::game_scene::SceneSetup;
use crate::app::menu_sound::{MenuSound, NO_MENU_MUSIC};
use crate::app::shell_game::{LoadFlow, LoadWork};
use crate::app::view_settings::ViewSettings;
use crate::args::Args;
use crate::audio_out::AudioLink;
use crate::controls::{Controls, HeldKeys};
use crate::tfl_game::TflReplay;
use crate::tfl_map::TflMap;
use crate::tfl_map::load_tfl_map_with_plugin;
use crate::ui_scale::{UiFilter, UiScale};
use mandrake_common::FourCC;
#[cfg(not(target_arch = "wasm32"))]
use mandrake_dialogs::canvas::CanvasFit;
use mandrake_render::InterfaceFrame;
use mandrake_session::UiEvent;
use mandrake_view::interface_bitmap::InterfaceArt;
use mandrake_view::interface_picture::InterfaceFilter;

use crate::clock::Instant;
#[cfg(not(target_arch = "wasm32"))]
use tfl_menu::dialogs::CANVAS;
use tfl_menu::dialogs::{MenuInput, TflDialogs, TflQuitDialog};
use tfl_menu::{ProgressFile, TflLaunch, TflMovie};
use tracing::info;
#[cfg(not(target_arch = "wasm32"))]
use winit::event::{ElementState, WindowEvent};
use winit::keyboard::ModifiersState;

use super::game_scene::*;
use super::input::*;

use crate::metaserver::{
    MenuMetaserverRuntime, ShellMetaserverRequest, StartupFlow, normalize_cli_host_override,
    note_metaserver_action_for_cli_override, report_metaserver_score_once,
    resolve_metaserver_settings_for_disk_save, update_metaserver_user_id,
};

pub(in crate::tfl) use menus::{MenuGpu, Menus};
pub(in crate::tfl) use overlays::{QuitDialogCache, draw_menus, draw_quit};
#[cfg(not(target_arch = "wasm32"))]
pub(in crate::tfl) use overlays::{
    SpriteCacheOverlay, SpriteCachePhase, sprite_cache_overlay_needed,
};

pub(crate) fn opens_menus(args: &Args) -> bool {
    let mut a = args.clone();
    a.frame_budget = None;
    crate::args::wants_menu(&a) || a.play.is_some()
}

pub(crate) const NETWORK_GAME_MODE: i16 = 1;

pub(in crate::tfl) fn resolve_cli_tfl_plugin(
    game_dir: &std::path::Path,
    args: &Args,
) -> Option<mandrake_tag::tfl::TflExternalPlugin> {
    let name = args.tfl_plugin.as_deref()?;
    let found = mandrake_tag::tfl::find_tfl_external_plugin_by_name(game_dir, name);
    if found.is_none() {
        tracing::warn!(
            plugin = name,
            dir = %game_dir.display(),
            "TFL: --tfl-plugin not found in tags/plugins; continuing with stock tags"
        );
    }
    found
}

pub(crate) fn run_tfl(args: &Args, game_dir: &std::path::Path) -> anyhow::Result<()> {
    if args.capture_spec().is_none() && args.screenshot.is_none() && opens_menus(args) {
        return run_window(args, None, None, None);
    }
    let plugin = resolve_cli_tfl_plugin(game_dir, args);
    let plugin_path = plugin.as_ref().map(|p| p.path.as_path());
    let mut map = load_tfl_map_with_plugin(
        game_dir,
        args.replay.as_deref(),
        args.mesh.as_deref(),
        plugin_path,
    )?;
    if let Some(spec) = args.capture_spec() {
        return super::headless::capture_tfl_video(&mut map, game_dir, args, &spec, plugin_path);
    }
    let Some(out) = args.screenshot.as_deref() else {
        let replay = TflReplay::new_as_with_plugin(game_dir, &map, 0, plugin_path);
        return run_tfl_window(args, map, replay);
    };
    super::headless::run_tfl_headless(args, game_dir, &mut map, out, plugin_path)
}

pub(crate) fn run_tfl_window(
    args: &Args,
    map: TflMap,
    replay: Option<TflReplay>,
) -> anyhow::Result<()> {
    run_window(args, Some(map), replay, None)
}

pub(crate) fn run_tfl_net_window(
    args: &Args,
    game_dir: &std::path::Path,
    net: crate::tfl_net::TflNetWindow,
) -> anyhow::Result<()> {
    let mut net = net;
    let (map, replay) = net.load(game_dir)?;
    run_window(args, Some(map), replay, Some(Box::new(net)))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn run_tfl_spectator_window(
    args: &Args,
    map: TflMap,
    replay: Option<TflReplay>,
    spectator: crate::spectator::tfl::TflSpectatorState,
) -> anyhow::Result<()> {
    let (controls, _) = crate::controls::tfl::load(args.conf.as_deref());
    let host = crate::app::shell::ShellHost::new(args.clone());
    let interp = host.view().sprite_interpolation;
    crate::sprite_interp::install(interp);
    host.run_scene(controls.clone(), |args, setup| {
        let mut app = TflApp::new(args, setup, Some(map), replay, controls)?;
        if let Some(game) = app.game.as_mut() {
            game.film.end_tick = None;
            game.spectator = Some(spectator);
            let broadcast = crate::replay_hud::BroadcastSessionData::new();
            let auto_cam = broadcast.state.auto_camera_enabled;
            if let Some(hud) = game.hud.as_mut() {
                hud.set_scores_toggled(broadcast.state.scores_toggled);
            }
            game.broadcast_hud = Some(broadcast);
            if auto_cam {
                game.engage_auto_camera();
            }
            game.reseed_tfl_alive_monsters();
            game.sync_broadcast_hud_for_render();
        }
        Ok(Box::new(app))
    })
}

pub(in crate::tfl) fn run_window(
    args: &Args,
    map: Option<TflMap>,
    replay: Option<TflReplay>,
    net: Option<Box<crate::tfl_net::TflNetWindow>>,
) -> anyhow::Result<()> {
    let (controls, _) = crate::controls::tfl::load(args.conf.as_deref());
    let host = crate::app::shell::ShellHost::new(args.clone());
    let interp = host.view().sprite_interpolation;
    crate::sprite_interp::install(interp);
    println!(
        "TFL: sprite in-betweens {} (F9 toggles; cache {})",
        if interp { "on" } else { "off" },
        crate::sprite_interp::cache_dir("tfl").map_or("none".into(), |d| d.display().to_string())
    );
    host.run_scene(controls.clone(), |args, setup| {
        let mut app = TflApp::new(args, setup, map, replay, controls)?;
        if let Some(net) = net {
            app.start_network_game(net);
        }
        Ok(Box::new(app))
    })
}

pub(in crate::tfl) fn tfl_cursor_from_archive(
    archive: &mandrake_tag::TagArchive,
) -> Option<CursorBitmap> {
    const CURSOR_SEQUENCE: i32 = 3;
    let collection = interface_collection(archive);
    let art = InterfaceArt::from_bytes(crate::tfl_map::tag_data(archive, b".256", collection)?)?;
    CursorBitmap::of_art(&art, CURSOR_SEQUENCE)
}

pub(in crate::tfl) fn interface_collection(archive: &mandrake_tag::TagArchive) -> FourCC {
    let stin = FourCC::new(*b"stin");
    crate::tfl_map::tag_data(archive, b"inte", stin)
        .and_then(|d| mandrake_tag::interface::InterfaceDefinition::from_bytes(&d).ok())
        .and_then(|d| d.collection)
        .unwrap_or(stin)
}

pub(in crate::tfl) fn apply_tfl_quit_actions<C>(
    ctx: &mut C,
    actions: impl IntoIterator<Item = mandrake_session::Action>,
    mut on_quit_to_menu: impl FnMut(&mut C),
    mut on_action: impl FnMut(&mut C, mandrake_session::Action),
) {
    for action in actions {
        if action == mandrake_session::Action::QuitToMenu {
            on_quit_to_menu(ctx);
        }
        on_action(ctx, action);
    }
}

pub(crate) struct TflApp {
    pub(in crate::tfl) args: Args,
    pub(in crate::tfl) view: ViewSettings,
    pub(in crate::tfl) audio: Option<AudioLink>,
    pub(in crate::tfl) depth: Option<((u32, u32), wgpu::TextureView)>,
    pub(in crate::tfl) scene_scale: Option<mandrake_render::SceneScaleTarget>,
    pub(in crate::tfl) water_pipelines: Option<mandrake_render::water::SharedWaterPipelines>,
    pub(in crate::tfl) size: (u32, u32),
    pub(in crate::tfl) exit: bool,
    pub(in crate::tfl) load: LoadFlow<TflLaunch>,
    pub(in crate::tfl) fade: Option<mandrake_render::ScreenFade>,
    pub(in crate::tfl) cursor: Option<SoftwareCursor>,
    pub(in crate::tfl) system_arrow: bool,
    pub(in crate::tfl) window: Option<std::sync::Arc<winit::window::Window>>,
    pub(in crate::tfl) focused: bool,
    pub(in crate::tfl) mouse: Option<(i32, i32)>,
    pub(in crate::tfl) ui: Option<UiScale>,
    pub(in crate::tfl) game: Option<GameView>,
    pub(in crate::tfl) report_backdrop: Option<GameView>,
    pub(in crate::tfl) menus: Option<Menus>,
    pub(in crate::tfl) controls: Controls,
    pub(in crate::tfl) keys: HeldKeys,
    pub(in crate::tfl) caps_lock_key: crate::interface_state::CapsLockKey,
    pub(in crate::tfl) menu_filter: InterfaceFilter,
    pub(in crate::tfl) cutscene_filter: InterfaceFilter,
    pub(in crate::tfl) ui_filter: Option<UiFilter>,
    pub(in crate::tfl) wheel: crate::controls::WheelState,
    pub(in crate::tfl) wheel_notches: crate::app::input::WheelNotches,
    pub(in crate::tfl) last_tick: Instant,
    pub(in crate::tfl) started: Instant,
    pub(in crate::tfl) parts: Option<tfl_frame_parts::FrameParts>,
    pub(in crate::tfl) tfl_tags: Option<std::sync::Arc<mandrake_tag::TagArchive>>,
    pub(in crate::tfl) quit_cache: QuitDialogCache,
    pub(in crate::tfl) held_actions: Vec<u16>,
    pub(in crate::tfl) dev_console: crate::dev_console::DevConsole,
    pub(in crate::tfl) frame_timing: crate::dev_console::FrameTimingTracker,
    pub(in crate::tfl) fps_cap_override: Option<crate::app::fps_cap::FpsCap>,
    pub(in crate::tfl) ui_zoom_override: Option<u16>,
    pub(in crate::tfl) saved_sun: Option<crate::lighting::DirectionalSun>,
    pub(in crate::tfl) winit_modifiers: ModifiersState,
    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::tfl) sprite_gen: Option<SpriteCacheOverlay>,
}

impl TflApp {
    #[allow(dead_code)]
    pub(crate) fn spectator_status(&self) -> Option<crate::spectator::SpectatorStatus> {
        self.game.as_ref().and_then(GameView::spectator_status)
    }

    pub(in crate::tfl) fn caps_lock(&self) -> Option<mandrake_view::selection::state::CapsLock> {
        self.caps_lock_key
            .is_down()
            .then(|| crate::interface_state::caps_lock_mode(self.controls.options.caps_lock))
    }

    pub(in crate::tfl) fn new(
        args: &Args,
        setup: SceneSetup,
        map: impl Into<Option<TflMap>>,
        replay: Option<TflReplay>,
        controls: Controls,
    ) -> anyhow::Result<Self> {
        let map: Option<TflMap> = map.into();
        let game_dir = crate::tfl_game::chosen_game(args).1;
        let base_tfl_tags = game_dir
            .as_deref()
            .and_then(|dir| mandrake_tag::tag_files::open_tfl_tags(dir).ok())
            .map(std::sync::Arc::new);
        let direct_tfl_tags = if opens_menus(args) {
            base_tfl_tags.clone()
        } else {
            game_dir
                .as_deref()
                .and_then(|dir| {
                    let plugin = resolve_cli_tfl_plugin(dir, args);
                    mandrake_tag::tag_files::open_tfl_tags_with_plugin(
                        dir,
                        plugin.as_ref().map(|p| p.path.as_path()),
                    )
                    .ok()
                })
                .map(std::sync::Arc::new)
                .or_else(|| base_tfl_tags.clone())
        };
        #[cfg(not(target_arch = "wasm32"))]
        let sprite_gen_init = if !cfg!(test)
            && let (Some(archive), Some(cache_dir)) = (
                base_tfl_tags.clone(),
                crate::sprite_interp::cache_dir("tfl"),
            )
            && sprite_cache_overlay_needed(
                &archive,
                &cache_dir,
                crate::sprite_interp::installed(),
                setup.view.sprite_interpolation,
            ) {
            Some((archive, cache_dir))
        } else {
            None
        };
        #[cfg(not(target_arch = "wasm32"))]
        let defer_game = sprite_gen_init.is_some();
        #[cfg(target_arch = "wasm32")]
        let defer_game = false;
        let (menus, game, pending_game) = if opens_menus(args) {
            let dir = game_dir
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("TFL menus: no TFL data folder"))?;
            (
                Some(Menus::new(
                    dir,
                    args,
                    setup.audio.clone(),
                    base_tfl_tags.clone(),
                )?),
                None,
                None,
            )
        } else if defer_game {
            let map = map.ok_or_else(|| anyhow::anyhow!("TFL: no map loaded"))?;
            (None, None, Some((map, replay)))
        } else {
            let map = map.ok_or_else(|| anyhow::anyhow!("TFL: no map loaded"))?;
            (
                None,
                Some(GameView::new_with_tags(
                    args,
                    &setup.view,
                    map,
                    replay,
                    direct_tfl_tags.clone(),
                )),
                None,
            )
        };
        let tfl_tags = menus
            .as_ref()
            .and_then(|m| m.session.tfl())
            .map(|t| std::sync::Arc::clone(&t.archive))
            .or(direct_tfl_tags);
        #[cfg(not(target_arch = "wasm32"))]
        let sprite_gen = sprite_gen_init.map(|(archive, cache_dir)| SpriteCacheOverlay {
            phase: SpriteCachePhase::Prompt {
                archive,
                cache_dir,
                prompt: None,
            },
            gpu: None,
            pending_game,
            events: Vec::new(),
            modifiers: ModifiersState::empty(),
            is_integrated_or_cpu: false,
        });
        #[cfg(target_arch = "wasm32")]
        let _ = pending_game;
        let cursor = tfl_tags.as_deref().and_then(tfl_cursor_from_archive);
        if cursor.is_none() {
            info!("TFL: no cursor in the interface collection; the system's shows");
        }
        let system_arrow = shows_system_cursor(cursor.is_some());
        let mut app = Self {
            args: args.clone(),
            audio: setup.audio,
            system_arrow,
            window: None,
            focused: true,
            cursor: cursor.map(SoftwareCursor::new),
            mouse: None,
            ui: None,
            depth: None,
            scene_scale: None,
            water_pipelines: None,
            size: (args.width, args.height),
            exit: false,
            load: LoadFlow::Idle,
            fade: None,
            game,
            report_backdrop: None,
            menus,
            controls,
            keys: HeldKeys::default(),
            caps_lock_key: Default::default(),
            menu_filter: setup.menu_filter,
            cutscene_filter: setup.cutscene_filter,
            ui_filter: setup.view.ui_filter,
            view: setup.view,
            wheel: Default::default(),
            wheel_notches: Default::default(),
            last_tick: Instant::now(),
            started: Instant::now(),
            parts: args
                .frame_budget
                .map(|s| tfl_frame_parts::FrameParts::new(s, args.frame_budget_wait)),
            quit_cache: QuitDialogCache::new(tfl_tags.clone()),
            tfl_tags,
            held_actions: Vec::new(),
            dev_console: crate::dev_console::DevConsole::new(),
            frame_timing: crate::dev_console::FrameTimingTracker::default(),
            fps_cap_override: None,
            ui_zoom_override: None,
            saved_sun: None,
            winit_modifiers: ModifiersState::empty(),
            #[cfg(not(target_arch = "wasm32"))]
            sprite_gen,
        };
        app.sync_dev_console_initial();
        if args.console_open {
            app.dev_console.open();
        }
        Ok(app)
    }

    pub(in crate::tfl) fn start_network_game(&mut self, net: Box<crate::tfl_net::TflNetWindow>) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(overlay) = self.sprite_gen.take()
            && let Some((map, replay)) = overlay.pending_game
        {
            self.game = Some(GameView::new_with_tags(
                &self.args,
                &self.view,
                map,
                replay,
                self.tfl_tags.clone(),
            ));
            self.sync_tfl_map_console_cvars();
        }
        let Some(view) = self.game.as_mut() else {
            tracing::error!("TFL network game: no map to play it on");
            return;
        };
        let p = &net.play.new_game.parameters;
        let level = (p.mesh, p.difficulty);
        println!(
            "TFL network game: {} (game type {}, difficulty {}), local player {} of {}",
            view.map.mesh_name,
            p.game_type,
            p.difficulty,
            net.play.new_game.local_player,
            net.play.new_game.players.len()
        );
        view.live = Some(Live::start(
            view,
            LiveGame::Net(net),
            &self.args,
            self.audio.clone(),
            level,
        ));
        view.film.end_tick = None;
        self.keys = HeldKeys::default();
        self.last_tick = Instant::now();
    }

    pub(in crate::tfl) fn window_title(&self) -> String {
        let Some(game) = &self.game else {
            return "Myth: The Fallen Lords".to_string();
        };
        let mut t = format!("Myth: The Fallen Lords - {}", game.map.mesh_name);
        if let Some(live) = &game.live {
            t += &match live.game.stop() {
                None => format!(" - tick {}", live.game.tick()),
                Some(s) => format!(" - stopped at tick {}: {s}", live.game.tick()),
            };
            if live.game.is_net() {
                t += " (network game)";
            } else if game.overlays.quit.is_some() || game.paused {
                t += " (paused)";
            }
            return t;
        }
        if let Some(r) = &game.replay {
            t += &format!(" - {}", r.status());
            if r.stop().is_none() {
                if game.paused || game.overlays.quit.is_some() {
                    t += " (paused)";
                } else if game.speed.speed() != mandrake_sim::game_speed::NORMAL_SPEED {
                    t += &format!(" ({}/256 speed)", game.speed.speed());
                }
            }
        }
        t
    }
}
