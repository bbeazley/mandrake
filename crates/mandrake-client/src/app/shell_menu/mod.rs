mod console_script;
mod front_end;
#[cfg(test)]
mod plugin_tests;
#[cfg(test)]
pub(crate) mod tests;
mod walk;

use crate::app::cutscene::{self, Cutscene};
use crate::app::input::WheelNotches;
use crate::app::menu_sound::{MenuSound, NO_MENU_MUSIC};
use crate::app::myth2_scene::Myth2Scene;
use crate::app::shell::{
    Shell, ShellGpu, ShellHost, acquire_surface, clear_target, idle_control_flow,
};
use crate::app::sound::sound_preference_flags;
use crate::args::{Args, BudgetOverlay, ScriptStep};
use crate::audio_out::AudioLink;
use crate::clock::Instant;
use crate::interface_config::InterfaceConfig;
use crate::map_load::MeshQuery;
use crate::settings::{self, SavedProgress};
use crate::window_surface::{self, SurfaceTimeoutLog};
use mandrake_common::FourCC;
use mandrake_dialogs::EngineDialogs;
use mandrake_render::{DrawInterface, InterfaceFrame, InterfacePresenter};
use mandrake_session::{
    Action, Catalog, FrameInput, FrontEnd, GameEvent, Overlay, Progress, Request, Screen, Session,
    UiEvent,
};
use mandrake_tag::TagLookup;
use mandrake_tag::mesh_links::CampaignTags;
use mandrake_tag::tag_files::{
    dialog_tag_files_with_metaserver, engine_interface_tag_files_with_options,
};
use mandrake_view::interface_picture::InterfaceFilter;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tracing::{debug, info, warn};
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::EventLoop;
use winit::keyboard::ModifiersState;

pub(crate) use front_end::WindowFrontEnd;
use front_end::*;
use walk::*;

pub(in crate::app) const MENU_TITLE: &str = "Myth II: Soulblighter";

pub(crate) fn run_menu(args: Args) -> anyhow::Result<()> {
    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(idle_control_flow());
    let mut host = ShellHost::new(args);
    let mut game = Myth2Scene::new();
    game.start_menu(&mut host)?;
    crate::app::shell::run_event_loop(event_loop, Shell::new(host, Box::new(game)))?;
    Ok(())
}

#[cfg(test)]
pub(crate) use crate::menu_input::ui_key;
pub(crate) use crate::menu_input::{key_events, push_ui_event};

pub(crate) struct Menu {
    pub(super) session: Session,
    pub(super) front_end: Box<dyn WindowFrontEnd>,
    pub(super) events: Vec<UiEvent>,
    pub(super) event_buf: Vec<UiEvent>,
    pub(super) wheel_notches: WheelNotches,
    pub(super) clock: Instant,
    pub(super) timeouts: SurfaceTimeoutLog,
    pub(super) sound: MenuSound,
    pub(super) fade: Option<mandrake_render::ScreenFade>,
    pub(in crate::app) config: InterfaceConfig,
    pub(super) game_dir: PathBuf,
    pub(super) metaserver_plugin: Option<String>,
    pub(super) seed: u32,
    pub(super) disabled_plugins: Vec<String>,
    pub(super) pending_clicked_urls: Vec<mandrake_session::Text>,
    pub(super) progress_path: Option<PathBuf>,
    pub(super) script: VecDeque<ScriptStep>,
    pub(in crate::app) fail_next_load: bool,
    pub(super) budget_frames: u32,
    pub(super) shift_held: bool,
    pub(super) ctrl_held: bool,
    pub(super) front_end_dirty: bool,
    pub(super) tags: Option<CampaignTags>,
    pub(super) on_menu: bool,
    pub(super) front_end_on_briefing: bool,
    pub(super) briefing_drawn: bool,
    pub(super) cutscene: Option<Cutscene>,
    pub(super) audio: Option<AudioLink>,
    pub(super) menu_filter: InterfaceFilter,
    pub(super) m3_in_m2_enabled: bool,
    pub(super) mandrake_m3_dir: Option<PathBuf>,
    pub(super) m3_in_m2_catalog: Option<mandrake_m3_in_m2::M3MapsetCatalog>,
    pub(super) m3_preview_cache:
        RefCell<HashMap<(u32, FourCC), Option<mandrake_session::PreviewImage>>>,
    pub(in crate::app) menu_console: crate::dev_console::DevConsole,
    pub(super) console_renderer: crate::dev_console::DevConsoleRenderer,
    pub(super) console_overlay: Option<mandrake_render::overlay::OverlayRenderer>,
    pub(in crate::app) score_reported_for_match: bool,
    pub(in crate::app) cli_metaserver_host: Option<String>,
}

impl Menu {
    pub(in crate::app) fn new(args: &Args, audio: Option<AudioLink>) -> anyhow::Result<Self> {
        if let Some(error) = crate::args::session_error(args) {
            anyhow::bail!(error);
        }
        let config = crate::interface_config::load(args.conf.as_deref(), args.headless)
            .with_menu_art(args.menu_art.clone());
        let game_dir = args
            .archive
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| anyhow::anyhow!("--archive {:?} has no game folder", args.archive))?
            .to_path_buf();
        let seed = crate::clock::SystemTime::now()
            .duration_since(crate::clock::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let ui_filter = args.ui_filter.map(Into::into);
        let persist =
            crate::conf::persist_imported_profile(args.conf.as_deref(), args.is_headless());
        let saved_metaserver =
            settings::load_user_metaserver_settings_with_persist(Some(&game_dir), persist)
                .unwrap_or_else(|err| {
                    warn!("settings: metaserver settings were not loaded: {err}");
                    mandrake_session::MetaserverSettings::default()
                });
        let resolved_metaserver = crate::metaserver::resolve_startup_plugin(
            &game_dir,
            args.metaserver_plugin.as_deref(),
            &saved_metaserver,
        );
        let metaserver = resolved_metaserver.as_deref();
        let front_end = engine_front_end(&game_dir, config.clone(), ui_filter, metaserver, seed)?;
        let start = Instant::now();
        let (tags, mut catalog) =
            build_menu_tags_and_catalog(&game_dir, metaserver, &args.disabled_plugins);
        let m3_in_m2_enabled = args.experimental_m3_maps_enabled();
        let mandrake_m3_dir = settings::mandrake_m3_dir_for_conf(args.conf.as_deref());
        let m3_in_m2_catalog = if m3_in_m2_enabled {
            let sources = mandrake_m3_dir
                .as_deref()
                .map(|dir| mandrake_m3_in_m2::discover_m3_assets(dir, args.m3_data.as_deref()))
                .unwrap_or_default();
            match mandrake_m3_in_m2::M3MapsetCatalog::build(sources) {
                Ok(m3_catalog) => {
                    if !m3_catalog.mapsets.is_empty() {
                        info!(
                            "menus: indexed {} Myth III virtual mapset(s)",
                            m3_catalog.mapsets.len()
                        );
                        catalog.append_m3_mapsets(&m3_catalog);
                    } else {
                        info!("menus: Myth III maps in Myth II enabled, no Myth III assets found");
                    }
                    Some(m3_catalog)
                }
                Err(e) => {
                    warn!("menus: failed to index Myth III assets: {e}");
                    None
                }
            }
        } else {
            None
        };
        if sound_preference_flags(&args.archive) & NO_MENU_MUSIC != 0 {
            catalog.menu_music.clear();
        }
        let path = settings::user_progress_path();
        let (progress, can_save) = read_progress(path.as_deref(), &game_dir);
        info!(
            "menus: {} campaigns and the player's progress in {} ms",
            catalog.campaigns.len(),
            start.elapsed().as_millis()
        );
        let mut menu = Self::with(front_end, catalog, progress);
        menu.session
            .set_plugin_auto_fetch(args.plugins_settings.auto_fetch);
        if m3_in_m2_enabled {
            menu.session.set_m3_in_m2(true, m3_in_m2_catalog.clone());
        }
        menu.m3_in_m2_enabled = m3_in_m2_enabled;
        menu.mandrake_m3_dir = mandrake_m3_dir;
        menu.m3_in_m2_catalog = m3_in_m2_catalog;
        menu.sound = MenuSound::new_with_metaserver(
            audio.clone(),
            game_dir.clone(),
            config.menu_art.plugin_name().map(str::to_owned),
            resolved_metaserver.clone(),
            seed,
        )
        .into_async();
        menu.audio = audio;
        menu.menu_filter = ui_filter.unwrap_or_else(|| config.menu_filter.into());
        menu.config = config
            .with_cutscene_filter(args.cutscene_filter)
            .with_cutscene_hd(args.cutscene_hd.map(|hd| hd == crate::args::CutsceneHd::On));
        menu.game_dir = game_dir;
        menu.metaserver_plugin = resolved_metaserver;
        menu.seed = seed;
        menu.disabled_plugins = args.disabled_plugins.clone();
        menu.progress_path = path.filter(|_| can_save);
        let skip_intro_for_net =
            args.metaserver_startup_requested() || args.interactive_join_address().is_some();
        menu.script = args
            .session_script
            .iter()
            .copied()
            .filter(|s| !skip_intro_for_net || *s != ScriptStep::Intro)
            .collect();
        menu.tags = Some(tags);
        {
            let cli_host =
                crate::metaserver::normalize_cli_host_override(args.metaserver_host.as_deref());
            let ms_config = crate::metaserver::discover_metaserver_config(
                &menu.game_dir,
                saved_metaserver,
                menu.metaserver_plugin.clone(),
                cli_host.as_deref(),
            );
            menu.cli_metaserver_host = cli_host;
            menu.session.set_metaserver_config(ms_config);
            menu.front_end
                .set_metaserver_settings(menu.session.metaserver_settings().cloned());
            let initial_net =
                settings::load_user_net_settings_with_persist(Some(&menu.game_dir), persist)
                    .unwrap_or_else(|err| {
                        warn!("settings: net profile was not loaded: {err}");
                        settings::net_defaults()
                    });
            menu.set_metaserver_host_port(initial_net.port);
            menu.set_metaserver_game_name(crate::metaserver::default_metaserver_game_name(
                &initial_net,
            ));
        }
        menu.after_session();
        if let (true, Some(save)) = (args.session, &args.replay)
            && is_saved_game(save)
        {
            walk_to_save(&mut menu, save)?;
        } else if let (true, Some(film)) = (args.session, &args.replay) {
            walk_to_film(&mut menu, film)?;
        } else if args.session {
            let mesh = args
                .play
                .as_deref()
                .and_then(|name| MeshQuery::from_arg(name).id)
                .ok_or_else(|| anyhow::anyhow!("--session: --play takes a mesh's four letters"))?;
            walk_to_level(&mut menu.session, mesh, args.difficulty)?;
        }
        Ok(menu)
    }

    pub(super) fn with(
        front_end: Box<dyn WindowFrontEnd>,
        catalog: Catalog,
        progress: Progress,
    ) -> Self {
        Self {
            session: Session::new(catalog, progress),
            front_end,
            events: Vec::new(),
            event_buf: Vec::new(),
            wheel_notches: WheelNotches::default(),
            clock: Instant::now(),
            timeouts: SurfaceTimeoutLog::default(),
            sound: MenuSound::new(None, PathBuf::new(), None, 0),
            fade: None,
            config: InterfaceConfig::defaults(),
            game_dir: PathBuf::new(),
            metaserver_plugin: None,
            seed: 0,
            disabled_plugins: Vec::new(),
            pending_clicked_urls: Vec::new(),
            progress_path: None,
            script: VecDeque::new(),
            fail_next_load: false,
            budget_frames: 0,
            shift_held: false,
            ctrl_held: false,
            front_end_dirty: false,
            tags: None,
            on_menu: false,
            front_end_on_briefing: false,
            briefing_drawn: false,
            cutscene: None,
            audio: None,
            menu_filter: InterfaceFilter::default(),
            m3_in_m2_enabled: false,
            mandrake_m3_dir: None,
            m3_in_m2_catalog: None,
            m3_preview_cache: RefCell::new(HashMap::new()),
            menu_console: crate::dev_console::DevConsole::new(),
            console_renderer: crate::dev_console::DevConsoleRenderer::new(),
            console_overlay: None,
            score_reported_for_match: false,
            cli_metaserver_host: None,
        }
    }

    pub(super) fn cached_m3_preview(
        &self,
        catalog: &mandrake_m3_in_m2::M3MapsetCatalog,
        mapset: &mandrake_m3_in_m2::M3MapsetEntry,
        mesh: FourCC,
    ) -> Option<mandrake_session::PreviewImage> {
        let key = (mapset.plugin.checksum, mesh);
        if let Some(cached) = self.m3_preview_cache.borrow().get(&key) {
            return cached.clone();
        }
        let decoded = catalog
            .decode_map_preview_rgba(mapset, mesh)
            .map(mandrake_session::PreviewImage::from);
        self.m3_preview_cache
            .borrow_mut()
            .insert(key, decoded.clone());
        decoded
    }

    pub(in crate::app) fn list_films(&mut self) {
        let Some(tags) = &self.tags else {
            self.session.game_event(GameEvent::FilmsListed(
                mandrake_session::FilmFolder::default(),
            ));
            return;
        };
        let started = Instant::now();
        let folder = mandrake_session::films::list_folder_with_m3_preview(
            &self.game_dir,
            tags,
            self.m3_in_m2_enabled,
            self.m3_in_m2_catalog.as_ref(),
            |cat, mapset, mesh| self.cached_m3_preview(cat, mapset, mesh),
        );
        debug!(
            "menus: {} films in {} ms",
            folder.films.len(),
            started.elapsed().as_millis()
        );
        self.front_end_dirty = true;
        self.session.game_event(GameEvent::FilmsListed(folder));
    }

    pub(in crate::app) fn describe_net_game(&self, game: &mut mandrake_session::FilmGame) {
        if let Some(tags) = &self.tags {
            mandrake_session::films::FilmTags::new(tags).look_up_with_m3_preview(
                game,
                self.m3_in_m2_enabled,
                self.m3_in_m2_catalog.as_ref(),
                |cat, mapset, mesh| self.cached_m3_preview(cat, mapset, mesh),
            );
        }
    }

    pub(in crate::app) fn game_dir(&self) -> &Path {
        &self.game_dir
    }

    pub(in crate::app) fn set_plugin_auto_fetch(&mut self, enabled: bool) {
        self.session.set_plugin_auto_fetch(enabled);
    }

    pub(in crate::app) fn m3_download_context(
        &self,
    ) -> Option<crate::net_game::download::M3DownloadContext> {
        if !self.m3_in_m2_enabled {
            return None;
        }
        let mandrake_dir = self.mandrake_m3_dir.as_ref()?;
        Some(crate::net_game::download::M3DownloadContext {
            m3_maps_dir: mandrake_dir.join(mandrake_m3_in_m2::M3_MAPS_SUBDIR),
            base: self
                .m3_in_m2_catalog
                .as_ref()
                .and_then(|c| c.sources.base.clone()),
            stock_mp_content_crc: self
                .m3_in_m2_catalog
                .as_ref()
                .and_then(|c| c.stock_mp_content_crc),
            catalog: self.m3_in_m2_catalog.clone(),
        })
    }

    pub(in crate::app) fn refresh_m3_in_m2_catalog(&mut self, explicit_m3_dir: Option<&Path>) {
        if !self.m3_in_m2_enabled {
            self.m3_preview_cache.borrow_mut().clear();
            self.m3_in_m2_catalog = None;
            self.session.set_m3_in_m2(false, None);
            return;
        }
        let Some(mandrake_dir) = self.mandrake_m3_dir.as_deref() else {
            return;
        };
        let sources = mandrake_m3_in_m2::discover_m3_assets(mandrake_dir, explicit_m3_dir);
        match mandrake_m3_in_m2::M3MapsetCatalog::build(sources) {
            Ok(m3_catalog) => {
                self.m3_preview_cache.borrow_mut().clear();
                self.session.set_m3_in_m2(true, Some(m3_catalog.clone()));
                self.m3_in_m2_catalog = Some(m3_catalog);
            }
            Err(e) => {
                warn!("menus: failed to refresh Myth III map catalog: {e}");
            }
        }
    }

    pub(in crate::app) fn metaserver_plugin(&self) -> Option<&str> {
        self.metaserver_plugin.as_deref()
    }

    pub(in crate::app) fn has_metaserver_screen(&self) -> bool {
        self.session.metaserver_screen().is_some()
    }

    pub(in crate::app) fn active_game_is_metaserver(&self) -> bool {
        self.session.active_game_is_metaserver()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::app) fn metaserver_game_host_port(&self, game_id: u32) -> Option<(String, u16)> {
        let (mandrake_session::MetaserverScreen::Room(room)
        | mandrake_session::MetaserverScreen::MissingPlugins(room, _)) =
            self.session.metaserver_screen()?
        else {
            return None;
        };
        let game = room.game(game_id)?;
        if game.port == 0 || game.host_address.trim().is_empty() {
            return None;
        }
        Some((game.host_address.clone(), game.port))
    }

    pub(in crate::app) fn set_metaserver_host_port(&mut self, port: u16) {
        self.front_end.set_metaserver_host_port(port);
    }

    pub(in crate::app) fn set_metaserver_game_name(&mut self, name: mandrake_session::Text) {
        self.front_end.set_metaserver_game_name(name);
    }

    pub(in crate::app) fn set_metaserver_startup_target(
        &mut self,
        target: Option<mandrake_session::MetaserverStartupTarget>,
    ) {
        self.session.set_metaserver_startup_target(target);
    }

    pub(in crate::app) fn metaserver_settings(
        &self,
    ) -> Option<&mandrake_session::MetaserverSettings> {
        self.session.metaserver_settings()
    }

    pub(in crate::app) fn metaserver_active_host(&self) -> String {
        self.session
            .metaserver_config()
            .map(|c| c.active_endpoint().0)
            .unwrap_or_default()
    }

    pub(in crate::app) fn metaserver_action(
        &mut self,
        action: mandrake_session::MetaserverAction,
    ) -> Vec<Request> {
        self.front_end_dirty = true;
        self.session.metaserver_action(action);
        self.after_session();
        self.session.take_requests()
    }

    pub(in crate::app) fn metaserver_event(
        &mut self,
        event: mandrake_session::MetaserverSessionEvent,
    ) -> Vec<Request> {
        self.front_end_dirty = true;
        self.session.metaserver_event(event);
        self.after_session();
        self.session.take_requests()
    }

    pub(in crate::app) fn metaserver_tick(&mut self) {
        let now_ms = self.clock.elapsed().as_millis() as u64;
        self.session
            .metaserver_action(mandrake_session::MetaserverAction::Tick { now_ms });
    }

    pub(in crate::app) fn drain_metaserver_requests(
        &mut self,
    ) -> Vec<mandrake_session::MetaserverRequest> {
        self.session.drain_metaserver_requests()
    }

    pub(in crate::app) fn session_and_score_flag_mut(&mut self) -> (&mut Session, &mut bool) {
        (&mut self.session, &mut self.score_reported_for_match)
    }

    pub(in crate::app) fn mark_front_end_dirty(&mut self) {
        self.front_end_dirty = true;
    }

    pub(in crate::app) fn drain_clicked_urls(&mut self) -> Vec<mandrake_session::Text> {
        std::mem::take(&mut self.pending_clicked_urls)
    }

    pub(in crate::app) fn reload_metaserver_plugin(
        &mut self,
        plugin: Option<String>,
    ) -> anyhow::Result<()> {
        let interface = self.config.menu_art.plugin_name();
        self.front_end.reload_metaserver_tags(
            &self.game_dir,
            interface,
            plugin.as_deref(),
            self.seed,
        )?;
        let (tags, _catalog) =
            build_menu_tags_and_catalog(&self.game_dir, plugin.as_deref(), &self.disabled_plugins);
        self.tags = Some(tags);
        self.sound = MenuSound::new_with_metaserver(
            self.audio.clone(),
            self.game_dir.clone(),
            interface.map(str::to_owned),
            plugin.clone(),
            self.seed,
        )
        .into_async();
        self.metaserver_plugin = plugin;
        self.front_end_dirty = true;
        Ok(())
    }

    pub(in crate::app) fn refresh_plugins(
        &mut self,
        args: &Args,
    ) -> Vec<mandrake_session::net::Plugin> {
        self.disabled_plugins = args.disabled_plugins.clone();
        self.m3_in_m2_enabled = args.experimental_m3_maps_enabled();
        self.mandrake_m3_dir = settings::mandrake_m3_dir_for_conf(args.conf.as_deref());
        let (tags, mut catalog) = build_menu_tags_and_catalog(
            &self.game_dir,
            self.metaserver_plugin.as_deref(),
            &self.disabled_plugins,
        );
        self.refresh_m3_in_m2_catalog(args.m3_data.as_deref());
        if sound_preference_flags(&args.archive) & NO_MENU_MUSIC != 0 {
            catalog.menu_music.clear();
        }
        self.tags = Some(tags);
        self.front_end.invalidate_plugin_art_cache();
        let interface = self.config.menu_art.plugin_name().map(str::to_owned);
        self.sound.stop();
        self.sound = MenuSound::new_with_metaserver(
            self.audio.clone(),
            self.game_dir.clone(),
            interface,
            self.metaserver_plugin.clone(),
            self.seed,
        )
        .into_async();
        let installed = crate::app::shell_net::installed_plugins(&self.game_dir);
        self.session.refresh_plugins(catalog, installed.clone());
        self.list_films();
        self.list_saves();
        self.front_end_dirty = true;
        installed
    }

    pub(in crate::app) fn last_recording_name(&self) -> Vec<u8> {
        self.tags.as_ref().map_or_else(
            || b"Last Recording".to_vec(),
            |tags| mandrake_session::films::FilmTags::new(tags).last_recording_name(),
        )
    }

    pub(in crate::app) fn save_film(&mut self, name: &mandrake_session::Text) -> Vec<Request> {
        let last = self.last_recording_name();
        let saved = match mandrake_session::films::save_last_film(&self.game_dir, &last, &name.0) {
            Ok(file) => {
                info!("Save Film: {}", String::from_utf8_lossy(&file));
                Some(file)
            }
            Err(e) => {
                warn!("Save Film: {} wasn't saved: {e}", name.to_plain_utf8());
                None
            }
        };
        self.game_event(GameEvent::FilmSaved(saved))
    }

    pub(in crate::app) fn delete_film(&mut self, file_name: &[u8]) {
        let shown = String::from_utf8_lossy(file_name).into_owned();
        match mandrake_session::films::delete_film(&self.game_dir, file_name) {
            Ok(()) => info!("Delete Film: {shown}"),
            Err(e) => warn!("Delete Film: {shown} wasn't deleted: {e}"),
        }
    }

    pub(in crate::app) fn delete_save(&mut self, file_name: &[u8]) {
        let shown = String::from_utf8_lossy(file_name).into_owned();
        match mandrake_session::saves::delete_save(&self.game_dir, file_name) {
            Ok(()) => info!("Delete Saved Game: {shown}"),
            Err(e) => warn!("Delete Saved Game: {shown} wasn't deleted: {e}"),
        }
    }

    pub(in crate::app) fn rename_film(
        &mut self,
        file_name: &[u8],
        name: &mandrake_session::Text,
    ) -> Vec<Request> {
        let shown = String::from_utf8_lossy(file_name).into_owned();
        let now = match mandrake_session::films::rename_film(&self.game_dir, file_name, &name.0) {
            Ok(now) => {
                info!("Rename Film: {shown} is {}", String::from_utf8_lossy(&now));
                now
            }
            Err(e) => {
                warn!("Rename Film: {shown} wasn't renamed: {e}");
                file_name.to_vec()
            }
        };
        self.game_event(GameEvent::FilmRenamed(now))
    }

    pub(in crate::app) fn save_game(
        &mut self,
        name: &[u8],
        data: Option<Vec<u8>>,
    ) -> (bool, Vec<Request>) {
        let shown = String::from_utf8_lossy(name).into_owned();
        let written = match data {
            Some(data) => mandrake_session::saves::write_save(&self.game_dir, name, &data)
                .map_err(|e| e.to_string()),
            None => Err("this map isn't recorded".to_owned()),
        };
        let saved = match written {
            Ok(path) => {
                info!("Save Game: {}", path.display());
                let zone = mandrake_session::saves::LocalZone::system();
                self.tags.as_ref().and_then(|tags| {
                    mandrake_session::saves::read_save(
                        &path,
                        &mandrake_session::films::FilmTags::new(tags),
                        &zone,
                    )
                })
            }
            Err(e) => {
                warn!("Save Game: {shown} wasn't saved: {e}");
                None
            }
        };
        let ok = saved.is_some();
        (ok, self.game_event(GameEvent::GameSaved(saved)))
    }

    pub(in crate::app) fn quicksave_name(&mut self) -> Vec<u8> {
        let folder = self
            .tags
            .as_ref()
            .map(|tags| mandrake_session::saves::list_folder(&self.game_dir, tags))
            .unwrap_or_default();
        mandrake_session::saves::quicksave_name(&folder)
    }

    pub(in crate::app) fn list_saves(&mut self) {
        let Some(tags) = &self.tags else {
            self.session.game_event(GameEvent::SavesListed(
                mandrake_session::SaveFolder::default(),
            ));
            return;
        };
        let started = Instant::now();
        let folder = mandrake_session::saves::list_folder(&self.game_dir, tags);
        debug!(
            "menus: {} saves in {} ms",
            folder.saves.len(),
            started.elapsed().as_millis()
        );
        self.front_end_dirty = true;
        self.session.game_event(GameEvent::SavesListed(folder));
    }

    pub(super) fn after_session(&mut self) {
        let on_menu = matches!(self.session.screen(), Screen::MainMenu(_));
        if on_menu && !self.on_menu {
            self.list_films();
            self.list_saves();
            let intro = !self.game_dir.as_os_str().is_empty()
                && cutscene::found(&self.game_dir, mandrake_session::INTRO_CUTSCENE);
            self.session.game_event(GameEvent::IntroFound(intro));
        }
        self.on_menu = on_menu;
    }

    pub(in crate::app) fn game_event(&mut self, event: GameEvent) -> Vec<Request> {
        self.front_end_dirty = true;
        self.session.game_event(event);
        self.after_session();
        self.session.take_requests()
    }

    pub(in crate::app) fn overlay_open(&self) -> bool {
        matches!(self.session.screen(), Screen::Playing { overlay: Some(_) })
    }

    pub(in crate::app) fn hints_open(&self) -> bool {
        matches!(
            self.session.screen(),
            Screen::Playing {
                overlay: Some(Overlay::Hints(_))
            }
        )
    }

    pub(in crate::app) fn act(&mut self, action: Action) -> Vec<Request> {
        self.front_end_dirty = true;
        self.session.act(action);
        self.after_session();
        self.session.take_requests()
    }

    pub(in crate::app) fn over_the_game(&self) -> bool {
        !self.has_metaserver_screen() && matches!(self.session.screen(), Screen::Playing { .. })
    }

    pub(in crate::app) fn front_end(&mut self) -> &mut dyn mandrake_render::DrawInterface {
        self
    }

    pub(in crate::app) fn play_cutscene(&mut self, name: &str) -> Vec<Request> {
        self.sound.stop();
        self.cutscene = Cutscene::open(
            &self.game_dir,
            name,
            self.audio.clone(),
            self.config.cutscene_hd,
        );
        if self.cutscene.is_some() {
            return Vec::new();
        }
        self.game_event(GameEvent::CutsceneOver)
    }

    pub(super) fn step_cutscene(&mut self) -> Vec<Request> {
        let Some(film) = &mut self.cutscene else {
            return Vec::new();
        };
        film.update(Instant::now());
        if !film.is_over() {
            return Vec::new();
        }
        self.cutscene = None;
        self.game_event(GameEvent::CutsceneOver)
    }

    pub(in crate::app) fn stop_sound(&mut self) {
        self.sound.stop();
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::app) fn briefing_preload_game(&self) -> Option<mandrake_session::GameStart> {
        (!self.fail_next_load)
            .then(|| self.session.briefing_preload_game())
            .flatten()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::app) fn awaiting_first_briefing_frame(&self) -> bool {
        matches!(self.session.screen(), Screen::Briefing(_)) && !self.briefing_drawn
    }

    pub(in crate::app) fn save_progress(&self, progress: &Progress) {
        let Some(path) = &self.progress_path else {
            return;
        };
        if let Err(e) = settings::save_progress(path, &self.game_dir, &progress.to_text()) {
            warn!("progress: {}: {e}", path.display());
        }
    }

    pub(in crate::app) fn has_input(&self) -> bool {
        self.has_metaserver_screen()
            || (self.session.front_end_has_input() && !self.modeless_open())
    }

    pub(in crate::app) fn modeless_open(&self) -> bool {
        self.cutscene.is_none()
            && matches!(
                self.session.screen(),
                Screen::Playing {
                    overlay: Some(Overlay::UnitTrading(_))
                }
            )
    }

    pub(in crate::app) fn modeless_rect(&self) -> Option<[i32; 4]> {
        self.modeless_open()
            .then(|| self.front_end.modeless_rect())
            .flatten()
    }
}

impl DrawInterface for Menu {
    fn draw(&mut self, frame: &mut InterfaceFrame<'_>) {
        self.sync_front_end(frame.size);
        self.front_end.draw(frame);
        self.mark_frame_drawn();
    }
}

pub(crate) struct OwnPauseDialog {
    front_end: Box<dyn WindowFrontEnd>,
    events: Vec<UiEvent>,
    event_buf: Vec<UiEvent>,
    wheel_notches: WheelNotches,
    clock: Instant,
    data: Option<mandrake_session::Paused>,
    pub(crate) held: ModifiersState,
    pub(crate) cursor_in_window: bool,
}

impl OwnPauseDialog {
    pub(crate) fn new(args: &Args) -> anyhow::Result<Self> {
        let config = crate::interface_config::load(args.conf.as_deref(), args.headless)
            .with_menu_art(args.menu_art.clone());
        let game_dir = args
            .archive
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| anyhow::anyhow!("--archive {:?} has no game folder", args.archive))?;
        let ui_filter = args.ui_filter.map(Into::into);
        Ok(Self {
            front_end: engine_front_end(
                game_dir,
                config,
                ui_filter,
                args.metaserver_plugin.as_deref(),
                0,
            )?,
            events: Vec::new(),
            event_buf: Vec::new(),
            wheel_notches: WheelNotches::default(),
            clock: Instant::now(),
            data: None,
            held: ModifiersState::empty(),
            cursor_in_window: true,
        })
    }

    pub(crate) fn is_open(&self) -> bool {
        self.data.is_some()
    }

    pub(crate) fn open(&mut self, data: mandrake_session::Paused) {
        self.events.clear();
        self.wheel_notches.clear();
        self.data = Some(data);
    }

    pub(crate) fn close(&mut self, size: (u32, u32)) {
        self.data = None;
        self.events.clear();
        self.wheel_notches.clear();
        let screen = Screen::Playing { overlay: None };
        self.frame(&screen, size);
    }

    pub(crate) fn window_event(&mut self, event: &WindowEvent) {
        if let WindowEvent::ModifiersChanged(modifiers) = event {
            self.held = modifiers.state();
        } else if let WindowEvent::KeyboardInput { event: key, .. } = event {
            key_events(
                key.physical_key,
                key.state == ElementState::Pressed,
                key.repeat,
                key.text.as_deref(),
                self.held,
                &mut self.events,
            );
        } else {
            push_ui_event(event, &mut self.wheel_notches, &mut self.events);
        }
    }

    pub(crate) fn step(&mut self, size: (u32, u32)) -> Vec<Action> {
        let Some(data) = self.data.take() else {
            return Vec::new();
        };
        let screen = Screen::Playing {
            overlay: Some(Overlay::Paused(&data)),
        };
        let actions = self.frame(&screen, size);
        self.data = Some(data);
        actions
    }

    fn frame(&mut self, screen: &Screen<'_>, size: (u32, u32)) -> Vec<Action> {
        self.event_buf.clear();
        std::mem::swap(&mut self.events, &mut self.event_buf);
        let input = FrameInput {
            now_ms: self.clock.elapsed().as_millis() as u64,
            size,
            events: &self.event_buf,
            sound_busy: false,
            shift_held: false,
            ctrl_held: false,
        };
        let actions = self.front_end.frame(screen, &input).actions;
        self.event_buf.clear();
        actions
    }

    pub(crate) fn front_end(&mut self) -> &mut dyn DrawInterface {
        &mut *self.front_end
    }
}
