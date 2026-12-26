mod metaserver;
mod postgame;
mod storage;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use mandrake_common::FourCC;
use mandrake_dialogs::m3::M3Dialogs;
use mandrake_dialogs::resources::Resources;
use mandrake_rec::m3::M3MonsterInitializer;
use mandrake_rec::saved_game::Snapshot;
use mandrake_render::{InterfaceFrame, InterfacePresenter};
use mandrake_session::m3::{M3_PROGRESS_FILE, M3Game, M3Prefs, films_dir};
use mandrake_session::report::PostgameReport;
use mandrake_session::saves::{LocalZone, SaveFile, autosave_name, quicksave_name};
use mandrake_session::{
    Action, FrameInput, GameEvent, GameStart, MetaserverSettings, Overlay, Request, Screen,
    Session, SoundCue, UiEvent,
};
use mandrake_tag::TagArchive;
use mandrake_view::canvas_fit::CanvasFit;
use mandrake_view::interface_picture::{InterfaceFilter, InterfacePicture};
use winit::event::WindowEvent;
use winit::keyboard::ModifiersState;

use crate::app::cursor::{CursorBitmap, SoftwareCursor};
use crate::app::input::WheelNotches;
use crate::app::menu_sound::NO_MENU_MUSIC;
use crate::args::Args;
use crate::audio_out::AudioLink;
use crate::clock::Instant;
use crate::metaserver::StartupFlow;
use crate::ui_scale::UiScale;

use super::audio::{
    M3_EPILOGUE_MUSIC, M3_MENU_MUSIC_TRACKS, M3_UI_SOUND_CANCEL, M3_UI_SOUND_MENU_IN,
    M3_UI_SOUND_MENU_OUT, M3_UI_SOUND_OK, M3MenuSound, m3_sound_preference_flags,
};

pub use postgame::film_pages_from_sim;
pub(crate) use postgame::{epilogue_page_from_carnage, m3_monster_display_name};
pub(crate) use storage::{
    current_m3_timestamp, delete_m3_file, rename_m3_film, save_m3_last_film,
    write_m3_last_recording, write_m3_save_file,
};

pub(crate) const M3_MENU_TITLE: &str = "Myth III: The Wolf Age";
pub(crate) const OVERLAY_CANVAS: (u32, u32) = crate::ui_scale::ZOOM_REFERENCE;
const UNIT_TRADING_BASE_HEIGHT: i32 = 146;

pub(crate) fn overlay_fit(ui: UiScale) -> CanvasFit {
    crate::ui_scale::dialog_fit(ui, OVERLAY_CANVAS)
}

fn ui_scale_for(size: (u32, u32), zoom_percent: Option<u16>) -> UiScale {
    let mode = match zoom_percent {
        Some(pct) => crate::ui_scale::UiScaleMode::Zoom(pct),
        None => crate::ui_scale::UiScaleMode::Native,
    };
    UiScale::new(mode, size.0, size.1)
}

pub(crate) fn unit_trading_overlay_fit(
    ui: UiScale,
    hud_defs: &super::hud::M3HudDialogDefs,
    dialog_height: i32,
) -> CanvasFit {
    let base = overlay_fit(ui);
    let layout = super::hud::M3HudLayout::compute_for_ui(ui, hud_defs, 1.0);
    let aligned_top = ui.view_bars((layout.unit_set_bar.top, 0)).0;
    let scaled_h = (f64::from(dialog_height.max(1)) * base.factor).round() as i32;
    let max_y = (ui.window.1 as i32 - scaled_h).max(0);
    let origin_y = aligned_top.clamp(0, max_y);
    CanvasFit {
        origin: (base.origin.0, origin_y),
        factor: base.factor,
        size: base.size,
    }
}

pub(crate) fn scale_overlay_dst(dst: [i32; 4], fit: CanvasFit) -> [i32; 4] {
    let x0 = fit.origin.0 + (f64::from(dst[0]) * fit.factor).round() as i32;
    let y0 = fit.origin.1 + (f64::from(dst[1]) * fit.factor).round() as i32;
    let x1 = fit.origin.0 + (f64::from(dst[0] + dst[2]) * fit.factor).round() as i32;
    let y1 = fit.origin.1 + (f64::from(dst[1] + dst[3]) * fit.factor).round() as i32;
    [x0, y0, (x1 - x0).max(1), (y1 - y0).max(1)]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum M3Launch {
    Level {
        level: FourCC,
        difficulty: i16,
        veterans: Vec<M3MonsterInitializer>,
    },
    Film(PathBuf),
    Restore(PathBuf),
    NetGame(FourCC),
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum M3SaveRequest {
    Named(Vec<u8>),
    Autosave,
    Quicksave,
}

#[derive(Debug, Default)]
pub struct M3MenuStep {
    pub launch: Option<M3Launch>,
    pub paused: Option<bool>,
    pub drop_game: bool,
    pub take_snapshot: bool,
    pub save_game: Vec<M3SaveRequest>,
}

impl M3MenuStep {
    pub(super) fn merge(&mut self, other: Self) {
        if other.drop_game {
            self.drop_game = true;
        }
        if let Some(p) = other.paused {
            self.paused = Some(p);
        }
        if other.take_snapshot {
            self.take_snapshot = true;
        }
        self.save_game.extend(other.save_game);
        if let Some(launch) = other.launch {
            self.launch = Some(launch);
        }
    }
}

pub(crate) fn our_m3_films_dir() -> Option<PathBuf> {
    crate::user_dirs::config_file("m3-recordings")
}

pub(crate) fn our_m3_saves_dir() -> Option<PathBuf> {
    crate::user_dirs::config_file("m3-saves")
}

fn open_session_with_archives(
    game_dir: &Path,
    archive: Arc<TagArchive>,
    net_archive: Arc<TagArchive>,
    our_films: Option<PathBuf>,
    our_saves: Option<PathBuf>,
    progress_path: Option<PathBuf>,
) -> (Session, Option<crate::settings::ProgressFile>) {
    let game = M3Game::with_shared_archives(
        game_dir,
        archive,
        net_archive,
        M3Prefs::read(game_dir),
        our_films,
        our_saves,
    );
    let file = progress_path
        .map(|path| crate::settings::ProgressFile::new(path, game.game_dir.clone(), "Myth III"));
    let (progress, file) = match file.as_ref().map(|f| (f.load(), f)) {
        Some((Ok(progress), _)) => (progress, file),
        Some((Err(e), f)) => {
            tracing::warn!(
                "Myth III progress: {}: {e}; using game preferences without saving",
                f.path().display()
            );
            (None, None)
        }
        None => (None, None),
    };
    (Session::new_m3(game, progress), file)
}

fn launch_of(start: &GameStart) -> M3Launch {
    if start.net.is_some() {
        return M3Launch::NetGame(start.mesh);
    }
    match &start.film {
        Some(path) if start.restore => M3Launch::Restore(path.clone()),
        Some(path) => M3Launch::Film(path.clone()),
        None => M3Launch::Level {
            level: start.mesh,
            difficulty: start.difficulty,
            veterans: start.veterans.iter().cloned().map(Into::into).collect(),
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuScreenTag {
    MainMenu,
    SubMenu,
    Cutscene,
    Briefing,
    Postgame,
    CampaignEnd,
    FilmReport,
    Playing,
    Overlay,
    Other,
}

impl MenuScreenTag {
    fn of(screen: &Screen<'_>) -> Self {
        match screen {
            Screen::MainMenu(_) => Self::MainMenu,
            Screen::NewGame(_) | Screen::Films(_) | Screen::SavedGames(_) | Screen::Net(_) => {
                Self::SubMenu
            }
            Screen::Cutscene(_) => Self::Cutscene,
            Screen::Briefing(_) => Self::Briefing,
            Screen::Postgame(_) => Self::Postgame,
            Screen::CampaignEnd(_) => Self::CampaignEnd,
            Screen::FilmReport(_) => Self::FilmReport,
            Screen::Playing { overlay: None } => Self::Playing,
            Screen::Playing { overlay: Some(_) } | Screen::Restoring(_) => Self::Overlay,
            _ => Self::Other,
        }
    }
}

pub struct M3Menus {
    pub(super) session: Session,
    progress: Option<crate::settings::ProgressFile>,
    pub(super) net: super::menu_net::M3MenuNet,
    pub(super) metaserver: crate::metaserver::MetaserverConnection,
    pub(super) metaserver_waker_set: bool,
    pub(super) active_metaserver_game_id: u32,
    pub(super) metaserver_user_id: u32,
    pub(super) score_reported_for_match: bool,
    pub(super) metaserver_settings: MetaserverSettings,
    pub(super) disk_metaserver_host_override: Option<String>,
    pub(super) cli_metaserver_host: Option<String>,
    startup_flow: StartupFlow,
    pub(super) metaserver_settings_path: Option<PathBuf>,
    pub(super) game_dir: PathBuf,
    pub(super) dialogs: M3Dialogs,
    presenter: Option<InterfacePresenter>,
    sound: M3MenuSound,
    music_enabled: bool,
    music_index: usize,
    events: Vec<UiEvent>,
    wheel: WheelNotches,
    clock: Instant,
    modifiers: ModifiersState,
    last_screen: MenuScreenTag,
    pending_launch: Option<M3Launch>,
    prompt_snapshot: Option<Snapshot>,
    menu_filter: InterfaceFilter,
    cursor: Option<SoftwareCursor>,
    cursor_in_window: bool,
    last_cursor: Option<(i32, i32)>,
    last_compact_overlay: bool,
    last_overlay_fit: Option<CanvasFit>,
    hud_defs: super::hud::M3HudDialogDefs,
    console_font: Option<mandrake_tag::font::FontFamily>,
    console_locale: mandrake_tag::font::TextLocale,
    #[cfg(not(target_arch = "wasm32"))]
    allow_native_dialogs: bool,
}

impl M3Menus {
    pub(crate) fn new(
        game_dir: &Path,
        args: &Args,
        audio: Option<AudioLink>,
        menu_filter: InterfaceFilter,
    ) -> anyhow::Result<Self> {
        let progress_path = crate::user_dirs::config_file(M3_PROGRESS_FILE);
        Self::new_with_dirs(
            game_dir,
            args,
            audio,
            menu_filter,
            our_m3_films_dir(),
            our_m3_saves_dir(),
            progress_path,
        )
    }

    pub fn new_headless(
        game_dir: &Path,
        args: &Args,
        settings_path: Option<PathBuf>,
    ) -> anyhow::Result<Self> {
        Self::new_with_net_settings(
            game_dir,
            args,
            None,
            InterfaceFilter::default(),
            None,
            None,
            None,
            settings_path,
        )
    }

    pub(crate) fn new_with_dirs(
        game_dir: &Path,
        args: &Args,
        audio: Option<AudioLink>,
        menu_filter: InterfaceFilter,
        our_films: Option<PathBuf>,
        our_saves: Option<PathBuf>,
        progress_path: Option<PathBuf>,
    ) -> anyhow::Result<Self> {
        Self::new_with_net_settings(
            game_dir,
            args,
            audio,
            menu_filter,
            our_films,
            our_saves,
            progress_path,
            crate::settings::user_net_profile_path(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_with_net_settings(
        game_dir: &Path,
        args: &Args,
        audio: Option<AudioLink>,
        menu_filter: InterfaceFilter,
        our_films: Option<PathBuf>,
        our_saves: Option<PathBuf>,
        progress_path: Option<PathBuf>,
        net_settings_path: Option<PathBuf>,
    ) -> anyhow::Result<Self> {
        let plugin_refs: Vec<&str> = args.plugin.iter().map(String::as_str).collect();
        let tag_files = mandrake_tag::m3::m3_tag_files_with_plugins(game_dir, &plugin_refs);
        if !tag_files.missing_plugins.is_empty() {
            tracing::warn!(
                "Myth III plugins not installed: {}",
                tag_files.missing_plugins.join(", ")
            );
        }
        let archive = Arc::new(
            mandrake_tag::m3::open_m3_tag_files(game_dir, &tag_files, args.include_local())
                .map_err(|e| anyhow::anyhow!("Myth III tags in {}: {e}", game_dir.display()))?,
        );
        let net_base_archive =
            Arc::new(mandrake_tag::m3::open_m3_tags(game_dir).map_err(|e| {
                anyhow::anyhow!("Myth III stock tags in {}: {e}", game_dir.display())
            })?);
        let (mut session, progress) = open_session_with_archives(
            game_dir,
            Arc::clone(&archive),
            Arc::clone(&net_base_archive),
            our_films,
            our_saves,
            progress_path,
        );
        let saved_metaserver = match net_settings_path.as_deref() {
            Some(p) if crate::settings::user_net_profile_path().as_deref() == Some(p) => {
                crate::settings::load_user_m3_metaserver_settings()
            }
            Some(p) => crate::settings::load_m3_metaserver_settings(p),
            None => Ok(MetaserverSettings::default()),
        }
        .unwrap_or_else(|err| {
            tracing::warn!("settings: Myth III metaserver settings were not loaded: {err}");
            MetaserverSettings::default()
        });
        let disk_metaserver_host_override = saved_metaserver.host_override.clone();
        let cli_metaserver_host =
            crate::metaserver::normalize_cli_host_override(args.metaserver_host.as_deref());
        let ms_config = super::metaserver::discover_m3_metaserver_config(
            &archive,
            saved_metaserver,
            cli_metaserver_host.as_deref(),
        );
        session.enable_metaserver(ms_config);
        let mut metaserver_settings = session.metaserver_settings().cloned().unwrap_or_default();
        if args.metaserver_startup_requested() {
            metaserver_settings.use_metaserver = true;
        }
        let net_settings = match net_settings_path.as_deref() {
            Some(p) if crate::settings::user_net_profile_path().as_deref() == Some(p) => {
                crate::settings::load_user_m3_net_settings().ok()
            }
            Some(p) => crate::settings::load_m3_net_settings(p).ok(),
            None => None,
        }
        .unwrap_or_else(crate::settings::net_defaults);
        let mut net = super::menu_net::M3MenuNet::new_with_metaserver_host(
            game_dir.to_path_buf(),
            Arc::clone(&net_base_archive),
            true,
            net_settings_path.clone(),
            cli_metaserver_host.clone(),
        );
        net.set_metaserver_startup_requested(StartupFlow::suppresses_auto_server_or_intro(args));
        let initial_game_name = super::metaserver::default_m3_game_name(&net_settings);
        let startup_flow = StartupFlow::arm(
            args,
            &mut session,
            &metaserver_settings,
            initial_game_name.clone(),
            net_settings.port,
            net_settings_path.as_deref(),
        );
        let audio = audio.filter(|_| !args.mute);
        let flags = m3_sound_preference_flags(game_dir);
        let music_enabled = !args.mute && (flags & NO_MENU_MUSIC == 0);
        let seed = crate::clock::SystemTime::now()
            .duration_since(crate::clock::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dialogs_archive = Arc::clone(&archive);
        let dialogs_res = Resources::from_source(move |group, id| {
            let entry = dialogs_archive.find_tag_by_id(group, id)?;
            dialogs_archive.get_tag_data(entry).ok()
        });
        let cursor = CursorBitmap::m3_default_from_archive(&archive).map(SoftwareCursor::new);
        let hud_defs = super::hud::M3HudDialogDefs::from_archive(&archive);
        let (console_font, console_locale) = super::hud::load_m3_console_font_and_locale(&archive);
        let sound = M3MenuSound::new(audio, archive, game_dir.to_path_buf(), seed);
        let mut dialogs = M3Dialogs::with_resources(dialogs_res).with_menu_filter(menu_filter);
        dialogs.set_metaserver_settings(Some(metaserver_settings.clone()));
        dialogs.set_metaserver_host_port(net_settings.port);
        dialogs.set_metaserver_game_name(initial_game_name);
        let last_screen = MenuScreenTag::of(&session.screen());
        Ok(Self {
            session,
            progress,
            net,
            metaserver: crate::metaserver::MetaserverConnection::new(),
            metaserver_waker_set: false,
            active_metaserver_game_id: 0,
            metaserver_user_id: 0,
            score_reported_for_match: false,
            metaserver_settings,
            disk_metaserver_host_override,
            cli_metaserver_host,
            startup_flow,
            metaserver_settings_path: net_settings_path,
            game_dir: game_dir.to_path_buf(),
            dialogs,
            presenter: None,
            sound,
            music_enabled,
            music_index: 0,
            events: Vec::new(),
            wheel: WheelNotches::default(),
            clock: Instant::now(),
            modifiers: ModifiersState::empty(),
            last_screen,
            pending_launch: None,
            prompt_snapshot: None,
            menu_filter,
            cursor,
            cursor_in_window: false,
            last_cursor: None,
            last_compact_overlay: false,
            last_overlay_fit: None,
            hud_defs,
            console_font,
            console_locale,
            #[cfg(not(target_arch = "wasm32"))]
            allow_native_dialogs: crate::folder_picker::allows_native_dialogs(args),
        })
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    pub fn dialogs(&self) -> &M3Dialogs {
        &self.dialogs
    }

    pub fn dialogs_mut(&mut self) -> &mut M3Dialogs {
        &mut self.dialogs
    }

    pub(crate) fn has_active_text_input(&self) -> bool {
        self.dialogs
            .stack()
            .top()
            .filter(|d| d.is_panel_visible())
            .is_some_and(|d| {
                let focus = d.focus();
                focus >= 0
                    && d.control(focus)
                        .is_some_and(|c| c.item.live() && c.edit().is_some())
            })
    }

    pub(crate) fn cancel_pointer_tracking(&mut self) {
        self.events.push(UiEvent::PointerMoved { x: -1, y: -1 });
        self.events.push(UiEvent::Button {
            left: true,
            pressed: false,
        });
    }

    pub(crate) fn console_font(&self) -> Option<&mandrake_tag::font::FontFamily> {
        self.console_font.as_ref()
    }

    pub(crate) fn console_locale(&self) -> &mandrake_tag::font::TextLocale {
        &self.console_locale
    }

    pub(crate) fn refresh_plugins(&mut self, args: &Args) -> Result<usize, String> {
        let plugin_refs: Vec<&str> = args.plugin.iter().map(String::as_str).collect();
        let tag_files = mandrake_tag::m3::m3_tag_files_with_plugins(&self.game_dir, &plugin_refs);
        let archive = Arc::new(
            mandrake_tag::m3::open_m3_tag_files(&self.game_dir, &tag_files, args.include_local())
                .map_err(|e| format!("Myth III tags in {}: {e}", self.game_dir.display()))?,
        );
        let net_base_archive = Arc::new(
            mandrake_tag::m3::open_m3_tags(&self.game_dir)
                .map_err(|e| format!("Myth III stock tags in {}: {e}", self.game_dir.display()))?,
        );
        let (console_font, console_locale) = super::hud::load_m3_console_font_and_locale(&archive);
        self.console_font = console_font;
        self.console_locale = console_locale;
        Ok(self.session.refresh_m3_archives(archive, net_base_archive))
    }

    pub fn net(&self) -> &super::menu_net::M3MenuNet {
        &self.net
    }

    pub fn net_mut(&mut self) -> &mut super::menu_net::M3MenuNet {
        &mut self.net
    }

    pub fn reset_dialogs(&mut self) {
        self.dialogs.reset();
    }

    pub fn can_open_unit_trading(&self) -> bool {
        matches!(self.session.screen(), Screen::Playing { overlay: None })
    }

    pub fn is_net_loading(&self) -> bool {
        matches!(self.session.screen(), Screen::Loading(_))
    }

    pub fn has_overlay(&self) -> bool {
        matches!(
            self.session.screen(),
            Screen::Playing { overlay: Some(_) } | Screen::Restoring(_)
        )
    }

    pub(crate) fn is_compact_overlay(&self) -> bool {
        self.session.metaserver_screen().is_none()
            && matches!(
                self.session.screen(),
                Screen::Playing {
                    overlay: Some(Overlay::Paused(_) | Overlay::Hints(_) | Overlay::UnitTrading(_)),
                }
            )
    }

    pub(crate) fn is_unit_trading_overlay(&self) -> bool {
        matches!(
            self.session.screen(),
            Screen::Playing {
                overlay: Some(Overlay::UnitTrading(_)),
            }
        )
    }

    pub(crate) fn active_overlay_fit(&self, ui: UiScale) -> CanvasFit {
        if self.is_unit_trading_overlay() {
            let dialog_h = self
                .dialogs
                .stack()
                .find(mandrake_dialogs::m3::unit_trading::UNTR)
                .or_else(|| {
                    self.dialogs
                        .stack()
                        .find(mandrake_dialogs::m3::unit_trading::UNT8)
                })
                .or_else(|| {
                    self.dialogs
                        .stack()
                        .find(mandrake_dialogs::m3::unit_trading::UNT1)
                })
                .map_or(UNIT_TRADING_BASE_HEIGHT, |d| d.bounds().height());
            unit_trading_overlay_fit(ui, &self.hud_defs, dialog_h)
        } else {
            overlay_fit(ui)
        }
    }

    pub fn active_overlay_fit_scaled(
        &self,
        size: (u32, u32),
        zoom_percent: Option<u16>,
    ) -> CanvasFit {
        self.active_overlay_fit(ui_scale_for(size, zoom_percent))
    }

    pub fn top_bar_bottom_scaled(&self, size: (u32, u32), zoom_percent: Option<u16>) -> i32 {
        let ui = ui_scale_for(size, zoom_percent);
        let layout = super::hud::M3HudLayout::compute_for_ui(ui, &self.hud_defs, 1.0);
        ui.view_bars((layout.unit_set_bar.top, 0)).0
    }

    pub fn overlay_layer_dsts_scaled(
        &mut self,
        size: (u32, u32),
        zoom_percent: Option<u16>,
    ) -> Vec<[i32; 4]> {
        self.overlay_layer_dsts(ui_scale_for(size, zoom_percent))
    }

    #[cfg(all(test, feature = "slow-tests"))]
    pub(crate) fn hud_defs(&self) -> &super::hud::M3HudDialogDefs {
        &self.hud_defs
    }

    pub(crate) fn has_cursor(&self) -> bool {
        self.cursor.is_some()
    }

    pub(crate) fn record_cursor(&mut self, x: i32, y: i32) {
        self.last_cursor = Some((x, y));
        self.cursor_in_window = true;
    }

    pub(crate) fn clear_cursor(&mut self) {
        self.cursor_in_window = false;
    }

    pub(crate) fn overlay_layer_dsts(&mut self, ui: UiScale) -> Vec<[i32; 4]> {
        if !self.last_compact_overlay {
            return Vec::new();
        }
        let fit = self.active_overlay_fit(ui);
        match self.dialogs.picture(OVERLAY_CANVAS) {
            InterfacePicture::Layers { layers, .. } => layers
                .into_iter()
                .map(|l| scale_overlay_dst(l.dst, fit))
                .collect(),
            InterfacePicture::Menu(_) => Vec::new(),
        }
    }

    pub(crate) fn our_films_dir(&self) -> Option<&Path> {
        self.session.m3()?.our_films.as_deref()
    }

    pub(crate) fn our_saves_dir(&self) -> Option<&Path> {
        self.session.m3()?.our_saves.as_deref()
    }

    pub(crate) fn quicksave_name(&self) -> Vec<u8> {
        let folder = self
            .session
            .m3()
            .map(M3Game::save_folder)
            .unwrap_or_default();
        quicksave_name(&folder)
    }

    pub(crate) fn autosave_name(&self) -> Vec<u8> {
        let now = crate::clock::SystemTime::now()
            .duration_since(crate::clock::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        autosave_name(now, &LocalZone::system())
    }

    #[cfg(all(test, feature = "slow-tests"))]
    pub(crate) fn is_playing(&self) -> bool {
        matches!(self.session.screen(), Screen::Playing { .. })
    }

    pub(crate) fn clear_input(&mut self) {
        self.events.clear();
        self.wheel = WheelNotches::default();
        self.modifiers = ModifiersState::empty();
    }

    pub(crate) fn on_window_event(&mut self, event: &WindowEvent) {
        match event {
            WindowEvent::ModifiersChanged(m) => {
                self.modifiers = m.state();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let notches = self.wheel.push(*delta);
                let dir = if notches > 0 { 1 } else { -1 };
                for _ in 0..notches.unsigned_abs() {
                    self.events.push(UiEvent::Wheel(dir));
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                crate::menu_input::key_events(
                    event.physical_key,
                    event.state == winit::event::ElementState::Pressed,
                    event.repeat,
                    event.text.as_deref(),
                    self.modifiers,
                    &mut self.events,
                );
            }
            WindowEvent::Focused(false) => {
                self.cursor_in_window = false;
                self.clear_input();
            }
            WindowEvent::CursorEntered { .. } => {
                self.cursor_in_window = true;
            }
            WindowEvent::CursorLeft { .. } => {
                self.cursor_in_window = false;
            }
            other => {
                if let WindowEvent::CursorMoved { position, .. } = other {
                    self.last_cursor = Some((position.x.floor() as i32, position.y.floor() as i32));
                    self.cursor_in_window = true;
                }
                if let Some(ev) = crate::menu_input::ui_event(other) {
                    self.events.push(ev);
                }
            }
        }
    }

    pub(super) fn now_ms(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }

    fn update_menu_music(&mut self, now_ms: u64) {
        let tag = if self.session.metaserver_screen().is_some() {
            MenuScreenTag::SubMenu
        } else {
            MenuScreenTag::of(&self.session.screen())
        };
        if tag != self.last_screen {
            let prev = self.last_screen;
            self.last_screen = tag;
            match (prev, tag) {
                (MenuScreenTag::MainMenu, MenuScreenTag::SubMenu)
                | (MenuScreenTag::Playing, MenuScreenTag::Overlay) => {
                    self.sound.play_ui_sfx(M3_UI_SOUND_MENU_IN);
                }
                (MenuScreenTag::SubMenu, MenuScreenTag::MainMenu)
                | (MenuScreenTag::Overlay, MenuScreenTag::Playing) => {
                    self.sound.play_ui_sfx(M3_UI_SOUND_MENU_OUT);
                }
                _ => {}
            }
            if prev == MenuScreenTag::Postgame && tag != MenuScreenTag::Postgame {
                self.sound.stop();
            }
            if tag == MenuScreenTag::CampaignEnd && self.music_enabled {
                self.sound
                    .cue(SoundCue::Narration(M3_EPILOGUE_MUSIC), now_ms);
            }
        }

        if self.music_enabled
            && matches!(tag, MenuScreenTag::MainMenu | MenuScreenTag::SubMenu)
            && !self.sound.busy()
        {
            let track = M3_MENU_MUSIC_TRACKS[self.music_index % M3_MENU_MUSIC_TRACKS.len()];
            self.music_index = (self.music_index + 1) % M3_MENU_MUSIC_TRACKS.len();
            self.sound.cue(SoundCue::Music(track), now_ms);
        }
    }

    fn play_action_sfx(&mut self, action: &Action) {
        match action {
            Action::Cancel | Action::Quit | Action::QuitToMenu | Action::CloseHints => {
                self.sound.play_ui_sfx(M3_UI_SOUND_CANCEL);
            }
            Action::NewGame { .. }
            | Action::OpenFilms
            | Action::OpenSavedGames
            | Action::StartLevel
            | Action::ViewFilm
            | Action::OpenSave
            | Action::NextLevel
            | Action::RestartLevel
            | Action::Resume
            | Action::CloseReport => {
                self.sound.play_ui_sfx(M3_UI_SOUND_OK);
            }
            _ => {}
        }
    }

    pub(super) fn pump_requests(&mut self) -> M3MenuStep {
        self.pump_requests_with_game(None)
    }

    pub(crate) fn pump_requests_with_game(
        &mut self,
        mut game: Option<&mut super::net::M3NetWindow>,
    ) -> M3MenuStep {
        #[cfg(target_arch = "wasm32")]
        self.net
            .set_bridge_base(self.metaserver.bridge_base().map(str::to_owned));
        let mut step = M3MenuStep::default();
        for _ in 0..16 {
            let requests = self.session.take_requests();
            if requests.is_empty() {
                break;
            }
            let mut followup = false;
            for request in requests {
                match request {
                    Request::SaveProgress(progress) => {
                        if let Some(file) = self.progress.as_ref() {
                            file.save(&progress);
                        }
                    }
                    Request::LoadGame(start) => {
                        step.launch = Some(launch_of(&start));
                    }
                    Request::Exit => {
                        step.launch = Some(M3Launch::Quit);
                    }
                    Request::SetPaused(paused) => {
                        step.paused = Some(paused);
                    }
                    Request::DropGame => {
                        step.drop_game = true;
                    }
                    Request::ListFilms => {
                        self.session.m3_list_films();
                        followup = true;
                    }
                    Request::ListSaves => {
                        self.session.m3_list_saves();
                        followup = true;
                    }
                    Request::SaveFilm { name } => {
                        let saved = self.session.m3().and_then(|m3| {
                            let ours = m3.our_films.as_deref()?;
                            let install = films_dir(&m3.game_dir);
                            match save_m3_last_film(ours, &install, &name.0) {
                                Ok(file) => {
                                    tracing::info!(
                                        "Myth III: saved film {}",
                                        String::from_utf8_lossy(&file)
                                    );
                                    Some(file)
                                }
                                Err(e) => {
                                    tracing::warn!(
                                        "Myth III: Save Film {} failed: {e}",
                                        name.to_plain_utf8()
                                    );
                                    None
                                }
                            }
                        });
                        self.session.game_event(GameEvent::FilmSaved(saved));
                        followup = true;
                    }
                    Request::DeleteFilm { file_name } => {
                        if let Some(ours) = self.session.m3().and_then(|m| m.our_films.as_deref())
                            && let Err(e) = delete_m3_file(ours, &file_name)
                        {
                            tracing::warn!(
                                "Myth III: Delete Film {} failed: {e}",
                                String::from_utf8_lossy(&file_name)
                            );
                        }
                    }
                    Request::RenameFilm { file_name, name } => {
                        let now = self
                            .session
                            .m3()
                            .and_then(|m3| {
                                let ours = m3.our_films.as_deref()?;
                                let existing = m3.film_folder().file_names;
                                match rename_m3_film(ours, &file_name, &name.0, &existing) {
                                    Ok(renamed) => Some(renamed),
                                    Err(e) => {
                                        tracing::warn!(
                                            "Myth III: Rename Film {} failed: {e}",
                                            String::from_utf8_lossy(&file_name)
                                        );
                                        None
                                    }
                                }
                            })
                            .unwrap_or(file_name);
                        self.session.game_event(GameEvent::FilmRenamed(now));
                        followup = true;
                    }
                    Request::DeleteSave { file_name } => {
                        if let Some(ours) = self.session.m3().and_then(|m| m.our_saves.as_deref())
                            && let Err(e) = delete_m3_file(ours, &file_name)
                        {
                            tracing::warn!(
                                "Myth III: Delete Save {} failed: {e}",
                                String::from_utf8_lossy(&file_name)
                            );
                        }
                    }
                    Request::TakeSnapshot => {
                        self.prompt_snapshot = None;
                        step.take_snapshot = true;
                    }
                    Request::SaveGame { name } => {
                        step.save_game.push(M3SaveRequest::Named(name.0));
                    }
                    Request::Autosave => {
                        step.save_game.push(M3SaveRequest::Autosave);
                    }
                    Request::Quicksave => {
                        step.save_game.push(M3SaveRequest::Quicksave);
                    }
                    Request::BeginPlay => {}
                    req @ (Request::SaveNetPlayer(_)
                    | Request::Net(_)
                    | Request::NetChatTo(..)
                    | Request::DescribeNetGame(_)) => {
                        if let Request::SaveNetPlayer(ref settings) = req {
                            self.dialogs.set_metaserver_host_port(settings.port);
                            self.dialogs.set_metaserver_game_name(
                                super::metaserver::default_m3_game_name(settings),
                            );
                        }
                        let on_metaserver = self.session.active_game_is_metaserver();
                        let events = self.net.perform(req, game.as_deref_mut(), on_metaserver);
                        if !events.is_empty() {
                            followup = true;
                            for event in events {
                                self.session.game_event(GameEvent::Net(event));
                            }
                        }
                    }
                    other => {
                        tracing::debug!(?other, "Myth III menus: unhandled request");
                    }
                }
            }
            if !followup {
                break;
            }
        }
        step
    }

    pub(crate) fn feed_net_events(
        &mut self,
        events: Vec<mandrake_session::net::NetEvent>,
        game: Option<&mut super::net::M3NetWindow>,
    ) -> M3MenuStep {
        for event in events {
            self.session.game_event(GameEvent::Net(event));
        }
        self.pump_requests_with_game(game)
    }

    pub(crate) fn step(&mut self, ui: UiScale) -> M3MenuStep {
        self.step_with_game(ui, None)
    }

    pub fn step_headless(&mut self, size: (u32, u32)) -> M3MenuStep {
        self.step_headless_with_game(size, None)
    }

    pub fn step_headless_with_game(
        &mut self,
        size: (u32, u32),
        game: Option<&mut super::net::M3NetWindow>,
    ) -> M3MenuStep {
        self.step_headless_scaled(size, None, game)
    }

    pub fn step_headless_scaled(
        &mut self,
        size: (u32, u32),
        zoom_percent: Option<u16>,
        game: Option<&mut super::net::M3NetWindow>,
    ) -> M3MenuStep {
        self.step_with_game(ui_scale_for(size, zoom_percent), game)
    }

    pub fn feed_net_events_headless(
        &mut self,
        events: Vec<mandrake_session::net::NetEvent>,
        game: Option<&mut super::net::M3NetWindow>,
    ) -> M3MenuStep {
        self.feed_net_events(events, game)
    }

    pub fn notify_loaded_headless(&mut self) -> M3MenuStep {
        self.notify_loaded()
    }

    pub fn notify_map_over_headless(
        &mut self,
        report: PostgameReport,
        veterans: Vec<M3MonsterInitializer>,
    ) -> M3MenuStep {
        self.notify_map_over(report, veterans)
    }

    pub(crate) fn step_with_game(
        &mut self,
        ui: UiScale,
        game: Option<&mut super::net::M3NetWindow>,
    ) -> M3MenuStep {
        self.step_with_game_and_sim(ui, game, None)
    }

    pub(crate) fn step_with_game_and_sim(
        &mut self,
        ui: UiScale,
        mut game: Option<&mut super::net::M3NetWindow>,
        sim: Option<&mandrake_m3_sim::M3Sim>,
    ) -> M3MenuStep {
        if let Some(launch) = self.pending_launch.take() {
            return M3MenuStep {
                launch: Some(launch),
                ..M3MenuStep::default()
            };
        }
        let mut combined = M3MenuStep::default();
        if game.is_none() {
            self.net.step(&mut self.session);
            self.startup_flow
                .dispatch_pending_session(&mut self.session);
            let net_step = self.pump_requests_with_game(None);
            self.drain_metaserver_requests();
            let has_launch = net_step.launch.is_some();
            combined.merge(net_step);
            if has_launch {
                self.sound.stop();
                return combined;
            }
        }
        let meta_step = self.metaserver_step(game.as_deref_mut());
        let meta_has_launch = meta_step.launch.is_some();
        combined.merge(meta_step);
        if meta_has_launch {
            self.sound.stop();
            return combined;
        }
        self.dialogs.set_metaserver_host_port(self.net.host_port());
        let now_ms = self.now_ms();
        self.sound.update(now_ms);
        self.update_menu_music(now_ms);

        let compact = self.is_compact_overlay();
        let mut events = std::mem::take(&mut self.events);
        let size = if compact {
            let fit = self.active_overlay_fit(ui);
            if self.last_overlay_fit != Some(fit)
                && !events
                    .iter()
                    .any(|e| matches!(e, UiEvent::PointerMoved { .. }))
                && let Some((cx, cy)) = self.last_cursor
            {
                events.insert(0, UiEvent::PointerMoved { x: cx, y: cy });
            }
            for event in &mut events {
                if let UiEvent::PointerMoved { x, y } = event {
                    (*x, *y) = fit.to_canvas(*x, *y);
                }
            }
            self.last_overlay_fit = Some(fit);
            OVERLAY_CANVAS
        } else {
            self.last_overlay_fit = None;
            ui.window
        };
        self.last_compact_overlay = compact;

        let input = FrameInput {
            events: &events,
            now_ms,
            size,
            shift_held: self.modifiers.shift_key(),
            ctrl_held: self.modifiers.control_key(),
            sound_busy: self.sound.busy(),
        };
        let out = {
            let screen = self.session.screen();
            let metaserver_screen = self.session.metaserver_screen();
            self.dialogs
                .frame_with_metaserver(&screen, metaserver_screen.as_ref(), &input)
        };
        for cue in out.sounds {
            self.sound.cue(cue, now_ms);
        }
        for url in out.clicked_urls {
            if let Err(err) = crate::metaserver::open_url(&url) {
                tracing::warn!("Myth III metaserver: {err}");
            }
        }
        for action in out.metaserver_actions {
            crate::metaserver::note_metaserver_action_for_cli_override(
                &action,
                &mut self.cli_metaserver_host,
            );
            self.session.metaserver_action(action);
            let step = self.pump_requests_with_game(game.as_deref_mut());
            self.drain_metaserver_requests();
            let has_launch = step.launch.is_some();
            combined.merge(step);
            if has_launch {
                self.sound.stop();
                return combined;
            }
        }
        self.drain_metaserver_requests();

        for action in out.actions {
            if action == Action::QuitToMenu
                && let (Some(sim), Some(net)) = (sim, game.as_deref())
            {
                self.report_metaserver_game_score(sim, net);
            }
            self.play_action_sfx(&action);
            self.session.act(action);
            let step = self.pump_requests_with_game(game.as_deref_mut());
            self.drain_metaserver_requests();
            let has_launch = step.launch.is_some();
            combined.merge(step);
            if has_launch {
                self.sound.stop();
                break;
            }
        }
        self.drain_metaserver_requests();
        self.update_menu_music(now_ms);
        combined
    }

    pub(crate) fn draw(&mut self, frame: &mut InterfaceFrame<'_>, ui: UiScale, clear_black: bool) {
        if clear_black {
            crate::app::shell::clear_target(
                frame.encoder,
                frame.target,
                wgpu::Color::BLACK,
                "m3 menu clear",
            );
        }
        let compact_fit = self
            .last_compact_overlay
            .then(|| self.active_overlay_fit(ui));
        let presenter = self
            .presenter
            .get_or_insert_with(|| InterfacePresenter::new(frame));
        let picture = if let Some(fit) = compact_fit {
            match self.dialogs.picture(OVERLAY_CANVAS) {
                InterfacePicture::Layers {
                    mut layers,
                    revision,
                } => {
                    for layer in &mut layers {
                        layer.dst = scale_overlay_dst(layer.dst, fit);
                    }
                    InterfacePicture::Layers { layers, revision }
                }
                other => other,
            }
        } else {
            self.dialogs.picture(frame.size)
        };
        presenter.draw(frame, picture, self.menu_filter);
        if self.cursor_in_window
            && let Some(at) = self.last_cursor
            && let Some(cursor) = self.cursor.as_mut()
        {
            cursor.draw(
                frame.device,
                frame.queue,
                frame.format,
                frame.encoder,
                frame.target,
                &ui,
                at,
                self.menu_filter,
            );
        }
    }

    pub(crate) fn release_gpu(&mut self) {
        self.presenter = None;
        if let Some(cursor) = &mut self.cursor {
            cursor.release_gpu();
        }
    }

    pub(crate) fn stop_sound(&mut self) {
        self.sound.stop();
    }

    pub(crate) fn notify_loaded(&mut self) -> M3MenuStep {
        self.session.game_event(GameEvent::Loaded);
        let step = self.pump_requests();
        self.drain_metaserver_requests();
        step
    }

    pub(crate) fn notify_load_failed(&mut self, err: String) -> M3MenuStep {
        tracing::error!("Myth III: level load failed: {err}");
        #[cfg(not(target_arch = "wasm32"))]
        let message = err.clone();
        self.session.game_event(GameEvent::LoadFailed(err));
        let step = self.pump_requests();
        self.drain_metaserver_requests();
        #[cfg(not(target_arch = "wasm32"))]
        if self.allow_native_dialogs {
            crate::folder_picker::show_error_dialog("Failed to load level", &message);
        }
        step
    }

    pub(crate) fn notify_map_over(
        &mut self,
        report: PostgameReport,
        veterans: Vec<M3MonsterInitializer>,
    ) -> M3MenuStep {
        self.session.game_event(GameEvent::MapOver {
            report,
            veterans: veterans.into_iter().map(Into::into).collect(),
        });
        let step = self.pump_requests();
        self.drain_metaserver_requests();
        step
    }

    pub(crate) fn open_pause(&mut self) -> M3MenuStep {
        self.session.act(Action::OpenPause);
        self.pump_requests()
    }

    pub(crate) fn open_hints(&mut self) -> M3MenuStep {
        self.session.act(Action::OpenHints);
        self.pump_requests()
    }

    pub(crate) fn quicksave(&mut self) -> M3MenuStep {
        self.session.act(Action::Quicksave);
        self.pump_requests()
    }

    pub(crate) fn notify_restoring(&mut self, ticks: u32) -> M3MenuStep {
        self.session.game_event(GameEvent::Restoring { ticks });
        self.pump_requests()
    }

    pub(crate) fn notify_snapshot(&mut self, snapshot: Snapshot) -> M3MenuStep {
        self.prompt_snapshot = Some(snapshot.clone());
        self.session.game_event(GameEvent::Snapshot(snapshot));
        self.pump_requests()
    }

    pub(crate) fn take_prompt_snapshot(&mut self) -> Option<Snapshot> {
        self.prompt_snapshot.take()
    }

    pub(crate) fn notify_game_saved(&mut self, saved: Option<SaveFile>) -> M3MenuStep {
        self.session.game_event(GameEvent::GameSaved(saved));
        self.pump_requests()
    }

    pub fn act(&mut self, action: Action) -> M3MenuStep {
        self.session.act(action);
        let step = self.pump_requests();
        self.drain_metaserver_requests();
        step
    }

    pub fn push_ui_event(&mut self, event: UiEvent) {
        self.events.push(event);
    }
}
