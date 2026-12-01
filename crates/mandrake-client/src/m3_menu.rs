use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mandrake_common::FourCC;
use mandrake_dialogs::m3::M3Dialogs;
use mandrake_dialogs::resources::Resources;
use mandrake_m3_sim::M3CarnageReport;
use mandrake_rec::m3::{M3Recording, M3RecordingHeader};
use mandrake_rec::saved_game::Snapshot;
use mandrake_render::{InterfaceFrame, InterfacePresenter};
use mandrake_session::films::FilmGame;
use mandrake_session::m3::{
    M3_LAST_RECORDING_FILE, M3_PROGRESS_FILE, M3Game, M3Prefs, films_dir, level_header, level_name,
    look_up_film, m3_string, m3_string_lines,
};
use mandrake_session::report::{EpiloguePage, PostgameReport, ReportSection, SectionKind};
use mandrake_session::saves::{LocalZone, SaveFile, autosave_name, date_string, quicksave_name};
use mandrake_session::{
    Action, FrameInput, FrontEnd, GameEvent, GameStart, Overlay, Progress, Request, Screen,
    Session, SoundCue, Text, UiEvent,
};
use mandrake_tag::TagArchive;
use mandrake_view::canvas_fit::CanvasFit;
use mandrake_view::interface_picture::{InterfaceFilter, InterfacePicture};
use winit::event::WindowEvent;
use winit::keyboard::ModifiersState;

use crate::app::input::WheelNotches;
use crate::app::menu_sound::NO_MENU_MUSIC;
use crate::args::Args;
use crate::audio_out::AudioLink;
use crate::clock::Instant;
use crate::m3_audio::{
    M3_EPILOGUE_MUSIC, M3_MENU_MUSIC_TRACKS, M3_UI_SOUND_CANCEL, M3_UI_SOUND_MENU_IN,
    M3_UI_SOUND_MENU_OUT, M3_UI_SOUND_OK, M3MenuSound,
};
use crate::ui_scale::UiScale;

const MAX_FILM_BYTES: u64 = 64 * 1024 * 1024;

pub(crate) const M3_MENU_TITLE: &str = "Myth III: The Wolf Age";
pub(crate) const OVERLAY_CANVAS: (u32, u32) = crate::ui_scale::ZOOM_REFERENCE;

pub(crate) fn overlay_fit(ui: UiScale) -> CanvasFit {
    crate::ui_scale::dialog_fit(ui, OVERLAY_CANVAS)
}

pub(crate) fn scale_overlay_dst(dst: [i32; 4], fit: CanvasFit) -> [i32; 4] {
    let x0 = fit.origin.0 + (f64::from(dst[0]) * fit.factor).round() as i32;
    let y0 = fit.origin.1 + (f64::from(dst[1]) * fit.factor).round() as i32;
    let x1 = fit.origin.0 + (f64::from(dst[0] + dst[2]) * fit.factor).round() as i32;
    let y1 = fit.origin.1 + (f64::from(dst[1] + dst[3]) * fit.factor).round() as i32;
    [x0, y0, (x1 - x0).max(1), (y1 - y0).max(1)]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum M3Launch {
    Level { level: FourCC, difficulty: i16 },
    Film(PathBuf),
    Restore(PathBuf),
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum M3SaveRequest {
    Named(Vec<u8>),
    Autosave,
    Quicksave,
}

#[derive(Debug, Default)]
pub(crate) struct M3MenuStep {
    pub launch: Option<M3Launch>,
    pub paused: Option<bool>,
    pub drop_game: bool,
    pub take_snapshot: bool,
    pub save_game: Vec<M3SaveRequest>,
}

impl M3MenuStep {
    fn merge(&mut self, other: Self) {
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

pub(crate) struct M3ProgressFile {
    path: PathBuf,
    game_dir: PathBuf,
}

impl M3ProgressFile {
    fn load(&self) -> Result<Option<Progress>, String> {
        match crate::settings::load_progress(&self.path, &self.game_dir)? {
            crate::settings::SavedProgress::Own(text) => Progress::from_text(&text).map(Some),
            _ => Ok(None),
        }
    }

    fn save(&self, progress: &Progress) {
        if let Err(e) =
            crate::settings::save_progress(&self.path, &self.game_dir, &progress.to_text())
        {
            tracing::warn!(
                "Myth III progress: not saved to {}: {e}",
                self.path.display()
            );
        }
    }
}

pub(crate) fn our_m3_films_dir() -> Option<PathBuf> {
    crate::user_dirs::config_file("m3-recordings")
}

pub(crate) fn our_m3_saves_dir() -> Option<PathBuf> {
    crate::user_dirs::config_file("m3-saves")
}

fn open_session_with_archive(
    game_dir: &Path,
    archive: Arc<TagArchive>,
    our_films: Option<PathBuf>,
    our_saves: Option<PathBuf>,
    progress_path: Option<PathBuf>,
) -> (Session, Option<M3ProgressFile>) {
    let game = M3Game::with_shared_archive(
        game_dir,
        archive,
        M3Prefs::read(game_dir),
        our_films,
        our_saves,
    );
    let file = progress_path.map(|path| M3ProgressFile {
        path,
        game_dir: game.game_dir.clone(),
    });
    let (progress, file) = match file.as_ref().map(|f| (f.load(), f)) {
        Some((Ok(progress), _)) => (progress, file),
        Some((Err(e), f)) => {
            tracing::warn!(
                "Myth III progress: {}: {e}; using game preferences without saving",
                f.path.display()
            );
            (None, None)
        }
        None => (None, None),
    };
    (Session::new_m3(game, progress), file)
}

fn launch_of(start: &GameStart) -> M3Launch {
    match &start.film {
        Some(path) if start.restore => M3Launch::Restore(path.clone()),
        Some(path) => M3Launch::Film(path.clone()),
        None => M3Launch::Level {
            level: start.mesh,
            difficulty: start.difficulty,
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuScreenTag {
    MainMenu,
    SubMenu,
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
            Screen::NewGame(_) | Screen::Films(_) | Screen::SavedGames(_) => Self::SubMenu,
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

pub(crate) struct M3Menus {
    session: Session,
    progress: Option<M3ProgressFile>,
    dialogs: M3Dialogs,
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
    last_cursor: Option<(i32, i32)>,
    last_compact_overlay: bool,
    last_overlay_fit: Option<CanvasFit>,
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

    pub(crate) fn new_with_dirs(
        game_dir: &Path,
        args: &Args,
        audio: Option<AudioLink>,
        menu_filter: InterfaceFilter,
        our_films: Option<PathBuf>,
        our_saves: Option<PathBuf>,
        progress_path: Option<PathBuf>,
    ) -> anyhow::Result<Self> {
        let archive = Arc::new(
            mandrake_tag::m3::open_m3_tags(game_dir)
                .map_err(|e| anyhow::anyhow!("Myth III tags in {}: {e}", game_dir.display()))?,
        );
        let (session, progress) = open_session_with_archive(
            game_dir,
            Arc::clone(&archive),
            our_films,
            our_saves,
            progress_path,
        );
        let audio = audio.filter(|_| !args.mute);
        let flags = crate::app::sound::sound_preference_flags(&args.archive);
        let music_enabled = !args.mute && (flags & NO_MENU_MUSIC == 0);
        let seed = crate::clock::SystemTime::now()
            .duration_since(crate::clock::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dialogs_archive = Arc::clone(&archive);
        let dialogs_res = Resources::from_source(move |group, id| {
            let entry = dialogs_archive.find_tag_by_id(group, id)?;
            dialogs_archive.get_tag_data(entry).ok()
        });
        let sound = M3MenuSound::new(audio, archive, game_dir.to_path_buf(), seed);
        let dialogs = M3Dialogs::with_resources(dialogs_res).with_menu_filter(menu_filter);
        let last_screen = MenuScreenTag::of(&session.screen());
        Ok(Self {
            session,
            progress,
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
            last_cursor: None,
            last_compact_overlay: false,
            last_overlay_fit: None,
            #[cfg(not(target_arch = "wasm32"))]
            allow_native_dialogs: crate::folder_picker::allows_native_dialogs(args),
        })
    }

    #[cfg(test)]
    pub(crate) fn session(&self) -> &Session {
        &self.session
    }

    pub(crate) fn has_overlay(&self) -> bool {
        matches!(
            self.session.screen(),
            Screen::Playing { overlay: Some(_) } | Screen::Restoring(_)
        )
    }

    pub(crate) fn is_compact_overlay(&self) -> bool {
        matches!(
            self.session.screen(),
            Screen::Playing {
                overlay: Some(Overlay::Paused(_) | Overlay::Hints(_)),
            }
        )
    }

    pub(crate) fn record_cursor(&mut self, x: i32, y: i32) {
        self.last_cursor = Some((x, y));
    }

    #[cfg(test)]
    pub(crate) fn dialogs(&self) -> &M3Dialogs {
        &self.dialogs
    }

    #[cfg(test)]
    pub(crate) fn overlay_layer_dsts(&mut self, ui: UiScale) -> Vec<[i32; 4]> {
        if !self.last_compact_overlay {
            return Vec::new();
        }
        let fit = overlay_fit(ui);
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

    #[cfg(test)]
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
                crate::app::shell_menu::key_events(
                    event.physical_key,
                    event.state == winit::event::ElementState::Pressed,
                    event.repeat,
                    event.text.as_deref(),
                    self.modifiers,
                    &mut self.events,
                );
            }
            WindowEvent::Focused(false) => {
                self.clear_input();
            }
            other => {
                if let WindowEvent::CursorMoved { position, .. } = other {
                    self.last_cursor = Some((position.x.floor() as i32, position.y.floor() as i32));
                }
                if let Some(ev) = crate::app::shell_menu::ui_event(other) {
                    self.events.push(ev);
                }
            }
        }
    }

    fn now_ms(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }

    fn update_menu_music(&mut self, now_ms: u64) {
        let tag = MenuScreenTag::of(&self.session.screen());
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

    fn pump_requests(&mut self) -> M3MenuStep {
        let mut step = M3MenuStep::default();
        for _ in 0..4 {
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

    pub(crate) fn step(&mut self, ui: UiScale) -> M3MenuStep {
        if let Some(launch) = self.pending_launch.take() {
            return M3MenuStep {
                launch: Some(launch),
                ..M3MenuStep::default()
            };
        }
        let now_ms = self.now_ms();
        self.sound.update(now_ms);
        self.update_menu_music(now_ms);

        let compact = self.is_compact_overlay();
        let mut events = std::mem::take(&mut self.events);
        let size = if compact {
            let fit = overlay_fit(ui);
            if self.last_overlay_fit != Some(fit)
                && !events
                    .iter()
                    .any(|e| matches!(e, UiEvent::PointerMoved { .. }))
                && let Some((cx, cy)) = self.last_cursor
            {
                events.push(UiEvent::PointerMoved { x: cx, y: cy });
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
            sound_busy: self.sound.busy(),
        };
        let out = self.dialogs.frame(&self.session.screen(), &input);
        for cue in out.sounds {
            self.sound.cue(cue, now_ms);
        }

        let mut combined = M3MenuStep::default();
        for action in out.actions {
            self.play_action_sfx(&action);
            self.session.act(action);
            let step = self.pump_requests();
            let has_launch = step.launch.is_some();
            combined.merge(step);
            if has_launch {
                self.sound.stop();
                break;
            }
        }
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
        let presenter = self
            .presenter
            .get_or_insert_with(|| InterfacePresenter::new(frame));
        let picture = if self.last_compact_overlay {
            let fit = overlay_fit(ui);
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
    }

    pub(crate) fn release_gpu(&mut self) {
        self.presenter = None;
    }

    pub(crate) fn stop_sound(&mut self) {
        self.sound.stop();
    }

    pub(crate) fn notify_loaded(&mut self) -> M3MenuStep {
        self.session.game_event(GameEvent::Loaded);
        self.pump_requests()
    }

    pub(crate) fn notify_load_failed(&mut self, err: String) -> M3MenuStep {
        tracing::error!("Myth III: level load failed: {err}");
        #[cfg(not(target_arch = "wasm32"))]
        let message = err.clone();
        self.session.game_event(GameEvent::LoadFailed(err));
        let step = self.pump_requests();
        #[cfg(not(target_arch = "wasm32"))]
        if self.allow_native_dialogs {
            crate::folder_picker::show_error_dialog("Failed to load level", &message);
        }
        step
    }

    pub(crate) fn notify_map_over(&mut self, report: PostgameReport) -> M3MenuStep {
        self.session.game_event(GameEvent::MapOver {
            report,
            veterans: Vec::new(),
        });
        self.pump_requests()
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

    #[cfg(test)]
    pub(crate) fn act(&mut self, action: Action) -> M3MenuStep {
        self.session.act(action);
        self.pump_requests()
    }
}

pub(crate) fn current_m3_timestamp() -> String {
    let now = crate::clock::SystemTime::now()
        .duration_since(crate::clock::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    date_string(now, &LocalZone::system())
}

fn validate_single_file_name(file_name: &[u8]) -> std::io::Result<String> {
    let name = String::from_utf8_lossy(file_name).into_owned();
    if name.is_empty() || name.contains(['/', '\\', '\0']) || name == "." || name == ".." {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("invalid file name: {name:?}"),
        ));
    }
    Ok(name)
}

fn atomic_write(dir: &Path, file_name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let target = dir.join(file_name);
    let tmp = dir.join(format!("{file_name}.tmp"));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, &target)?;
    Ok(target)
}

fn retag_m3_header(file: &mut [u8], tag_name: &[u8], tag_id: Option<FourCC>) {
    let name_slot = &mut file[4..36];
    name_slot.fill(0);
    let len = tag_name.len().min(31);
    name_slot[..len].copy_from_slice(&tag_name[..len]);
    if let Some(id) = tag_id {
        file[40..44].copy_from_slice(&id.0);
    }
}

fn read_bounded_film(path: &Path, max_bytes: u64) -> std::io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("film exceeds maximum size of {max_bytes} bytes"),
        ));
    }
    Ok(bytes)
}

fn read_m3_film_subgroup_prefix(path: &Path) -> Option<(Vec<u8>, FourCC)> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut tag = [0u8; M3RecordingHeader::TAG_HEADER_SIZE];
    file.read_exact(&mut tag).ok()?;
    let is_tag = (tag[36..40] == M3RecordingHeader::TAG_TYPE.0
        || tag[36..40] == M3RecordingHeader::SAVE_TAG_TYPE.0)
        && tag[60..64] == M3RecordingHeader::SIGNATURE.0;
    if !is_tag {
        return None;
    }
    let data_offset = u64::from(u32::from_be_bytes([tag[44], tag[45], tag[46], tag[47]]))
        .max(M3RecordingHeader::TAG_HEADER_SIZE as u64);
    file.seek(SeekFrom::Start(data_offset)).ok()?;
    let mut body = [0u8; 0x1c];
    file.read_exact(&mut body).ok()?;
    let version = u16::from_be_bytes([body[0], body[1]]);
    let thumb_off = u32::from_be_bytes([body[0x0c], body[0x0d], body[0x0e], body[0x0f]]) as usize;
    let thumb_sz = u32::from_be_bytes([body[0x10], body[0x11], body[0x12], body[0x13]]) as usize;
    if version != 3 || thumb_off != M3RecordingHeader::FIXED_HEADER_SIZE || thumb_sz < 320 * 240 * 4
    {
        return None;
    }
    let name_end = tag[4..36].iter().position(|&b| b == 0).unwrap_or(32);
    let id = FourCC([tag[40], tag[41], tag[42], tag[43]]);
    Some((tag[4..4 + name_end].to_vec(), id))
}

fn scan_taken_subgroups(dir: &Path) -> Vec<(Vec<u8>, FourCC)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if let Some(found) = read_m3_film_subgroup_prefix(&path) {
            out.push(found);
        }
    }
    out
}

pub(crate) fn write_m3_last_recording(dir: &Path, rec: &M3Recording) -> std::io::Result<PathBuf> {
    let bytes = rec
        .to_bytes()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    let name = String::from_utf8_lossy(M3_LAST_RECORDING_FILE);
    atomic_write(dir, &name, &bytes)
}

pub(crate) fn save_m3_last_film(
    ours: &Path,
    install_films: &Path,
    name: &[u8],
) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, ErrorKind};
    let (tag_name, file_name, _) = mandrake_rec::writer::save_names(name)
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "empty film name"))?;
    if file_name.eq_ignore_ascii_case(M3_LAST_RECORDING_FILE) {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "cannot overwrite Last Recording",
        ));
    }
    let last_name = String::from_utf8_lossy(M3_LAST_RECORDING_FILE);
    let src = if ours.join(last_name.as_ref()).is_file() {
        ours.join(last_name.as_ref())
    } else {
        install_films.join(last_name.as_ref())
    };
    let mut bytes = read_bounded_film(&src, MAX_FILM_BYTES)?;
    if !M3RecordingHeader::is_m3_film(&bytes) {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "Last Recording is not a valid Myth III film",
        ));
    }
    let existing = scan_taken_subgroups(ours);
    let taken: Vec<FourCC> = existing.iter().map(|(_, id)| *id).collect();
    let id = existing
        .iter()
        .find(|(n, _)| n == &tag_name)
        .map(|(_, id)| *id)
        .unwrap_or_else(|| mandrake_rec::writer::subgroup_for_name(&tag_name, &taken));
    retag_m3_header(&mut bytes, &tag_name, Some(id));
    let file_str = validate_single_file_name(&file_name)?;
    atomic_write(ours, &file_str, &bytes)?;
    Ok(file_name)
}

pub(crate) fn delete_m3_file(dir: &Path, file_name: &[u8]) -> std::io::Result<()> {
    let name = validate_single_file_name(file_name)?;
    std::fs::remove_file(dir.join(name))
}

pub(crate) fn rename_m3_film(
    ours: &Path,
    file_name: &[u8],
    new_name: &[u8],
    existing: &[Vec<u8>],
) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, ErrorKind};
    let old_name = validate_single_file_name(file_name)?;
    let (tag_name, new_file, _) = mandrake_rec::writer::save_names(new_name)
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "empty film name"))?;
    let same = new_file == file_name;
    if !same
        && (new_file.eq_ignore_ascii_case(M3_LAST_RECORDING_FILE)
            || existing.iter().any(|f| f.eq_ignore_ascii_case(&new_file)))
    {
        return Ok(file_name.to_vec());
    }
    let old_path = ours.join(&old_name);
    let mut bytes = read_bounded_film(&old_path, MAX_FILM_BYTES)?;
    if !M3RecordingHeader::is_m3_film(&bytes) {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "not a valid Myth III film",
        ));
    }
    retag_m3_header(&mut bytes, &tag_name, None);
    let new_str = validate_single_file_name(&new_file)?;
    atomic_write(ours, &new_str, &bytes)?;
    if !same {
        let _ = std::fs::remove_file(&old_path);
    }
    Ok(new_file)
}

pub(crate) fn write_m3_save_file(
    ours: &Path,
    archive: &TagArchive,
    name: &[u8],
    rec: &mut M3Recording,
) -> std::io::Result<SaveFile> {
    use std::io::{Error, ErrorKind};
    let (tag_name, file_name, _) = mandrake_rec::writer::save_names(name)
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "empty save name"))?;
    let existing = scan_taken_subgroups(ours);
    let taken: Vec<FourCC> = existing.iter().map(|(_, id)| *id).collect();
    let id = existing
        .iter()
        .find(|(n, _)| n == &tag_name)
        .map(|(_, id)| *id)
        .unwrap_or_else(|| mandrake_rec::writer::subgroup_for_name(&tag_name, &taken));

    rec.header.name = String::from_utf8_lossy(&tag_name).into_owned();
    rec.header.tag_type = M3RecordingHeader::SAVE_TAG_TYPE;
    rec.header.tag_id = id;
    rec.header.version = 3;
    rec.header.sub_version = 1;
    if rec.header.timestamp.is_empty() {
        rec.header.timestamp = current_m3_timestamp();
    }

    let bytes = rec
        .to_bytes()
        .map_err(|e| Error::new(ErrorKind::InvalidData, e.to_string()))?;
    let file_str = validate_single_file_name(&file_name)?;
    let path = atomic_write(ours, &file_str, &bytes)?;

    let modified = crate::clock::SystemTime::now()
        .duration_since(crate::clock::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let snapshot = rec.header.thumbnail.as_ref().map(|t| Snapshot {
        width: u32::from(t.width),
        height: u32::from(t.height),
        rgba: t.to_rgba(),
    });
    let mut game = FilmGame {
        mode: rec.header.mode,
        game_type: rec.header.game_type,
        options: rec.header.game_options_flags,
        time_limit: rec.header.time_limit as i32,
        mesh: rec.header.mesh_tag_id,
        difficulty: rec.header.difficulty,
        planning_time: rec.header.planning_time as i32,
        ..FilmGame::default()
    };
    look_up_film(archive, &mut game);

    Ok(SaveFile {
        path,
        name: Text(tag_name),
        modified,
        date: Text(rec.header.timestamp.as_bytes().to_vec()),
        game,
        end_tick: rec.header.end_tick,
        veterans: Vec::new(),
        snapshot,
        subgroup: id,
    })
}

pub(crate) fn epilogue_page_from_carnage(
    archive: &TagArchive,
    mesh_id: FourCC,
    difficulty: i16,
    report: &M3CarnageReport,
) -> EpiloguePage {
    let map_name = level_header(archive, mesh_id)
        .map(|h| level_name(archive, mesh_id, &h))
        .unwrap_or_else(|| mesh_id.as_str().as_bytes().to_vec());
    let diff_name = m3_string(archive, FourCC(*b"indl"), difficulty.max(0) as usize)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| b"Mighty".to_vec());
    let mut title = map_name;
    title.extend_from_slice(b" (");
    title.extend_from_slice(&diff_name);
    title.push(b')');

    let labels = m3_string_lines(archive, FourCC(*b"in03"));
    let label = |idx: usize, fallback: &[u8]| -> Text {
        Text(
            labels
                .get(idx)
                .filter(|s| !s.is_empty())
                .cloned()
                .unwrap_or_else(|| fallback.to_vec()),
        )
    };

    let mut sections = Vec::new();
    let mut by_unit: BTreeMap<FourCC, (u32, u32, u32, u32)> = BTreeMap::new();
    for u in report.units.iter().filter(|u| u.team_index == 0) {
        let entry = by_unit.entry(u.unit_tag).or_insert((0, 0, 0, 0));
        if u.alive {
            entry.0 += 1;
        } else {
            entry.3 += 1;
        }
        entry.1 = entry.1.saturating_add(u.damage_dealt);
        entry.2 = entry.2.saturating_add(u.kills);
    }

    let total_survivors: u32 = by_unit.values().map(|v| v.0).sum();
    if !by_unit.is_empty() {
        let heading_text = if total_survivors == 1 {
            "1 Survivor".to_owned()
        } else {
            format!("{total_survivors} Survivors")
        };
        let rows = by_unit
            .into_iter()
            .map(|(tag, (alive, dmg, kills, losses))| {
                let unit_name = archive
                    .find_tag_by_id(FourCC(*b"unit"), tag)
                    .map_or_else(|| tag.as_str().to_owned(), |e| e.name.clone());
                vec![
                    Text(format!("{alive} {unit_name}").into_bytes()),
                    Text(dmg.to_string().into_bytes()),
                    Text(kills.to_string().into_bytes()),
                    Text(losses.to_string().into_bytes()),
                ]
            })
            .collect();
        sections.push(ReportSection {
            kind: SectionKind::Survivors,
            heading: Text(heading_text.into_bytes()),
            columns: vec![
                label(2, b"Unit"),
                label(3, b"Damage Inflicted"),
                label(4, b"Kills"),
                label(5, b"Casualties"),
            ],
            rows,
        });
    }

    let team0 = report.teams.iter().find(|t| t.team_index == 0);
    let dmg_dealt = team0.map_or(0, |t| t.damage_dealt);
    let dmg_taken = team0.map_or(0, |t| t.damage_taken);
    let kills = team0.map_or(0, |t| t.kills);
    let casualties = team0.map_or(0, |t| t.casualties);

    let dmg_heading = if dmg_taken == 0 {
        label(10, b"No Damage Taken")
    } else {
        Text(format!("Damage Ratio {:.2}:1", dmg_dealt as f64 / dmg_taken as f64).into_bytes())
    };
    sections.push(ReportSection {
        kind: SectionKind::DamageRatio,
        heading: dmg_heading,
        columns: Vec::new(),
        rows: Vec::new(),
    });

    let (kill_heading, no_casualties) = if casualties == 0 {
        (label(11, b"No Casualties!"), true)
    } else {
        (
            Text(format!("Kill Ratio {:.2}:1", kills as f64 / casualties as f64).into_bytes()),
            false,
        )
    };
    sections.push(ReportSection {
        kind: SectionKind::KillRatio { no_casualties },
        heading: kill_heading,
        columns: Vec::new(),
        rows: Vec::new(),
    });

    EpiloguePage {
        title: Text(title),
        sections,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use mandrake_tag::m3::is_m3_data_dir;

    #[test]
    fn m3_menus_campaign_flow_01yu_postgame_to_02ci() {
        let dir = mandrake_m3_sim::m3_dir();
        if !is_m3_data_dir(&dir) {
            return;
        }
        let args = Args::parse_from(["mandrake", "--game", "myth3", "--mute"]);
        let mut menus =
            M3Menus::new(&dir, &args, None, InterfaceFilter::default()).expect("create M3Menus");
        assert!(matches!(menus.session().screen(), Screen::MainMenu(_)));

        let step = menus.act(Action::NewGame { all_levels: false });
        assert!(step.launch.is_none());
        assert!(matches!(menus.session().screen(), Screen::NewGame(_)));

        menus.act(Action::ChooseLevel(FourCC(*b"01yu")));
        menus.act(Action::ChooseDifficulty(2));
        let step = menus.act(Action::StartLevel);
        assert!(step.launch.is_none());
        assert!(matches!(menus.session().screen(), Screen::Briefing(_)));

        let step = menus.act(Action::BriefingDone);
        assert_eq!(
            step.launch,
            Some(M3Launch::Level {
                level: FourCC(*b"01yu"),
                difficulty: 2,
            })
        );

        menus.notify_loaded();
        assert!(menus.is_playing());
        assert!(!menus.has_overlay());

        let pause_step = menus.open_pause();
        assert_eq!(pause_step.paused, Some(true));
        assert!(menus.has_overlay());
        let resume_step = menus.act(Action::Resume);
        assert_eq!(resume_step.paused, Some(false));
        assert!(!menus.has_overlay());

        let hints_step = menus.open_hints();
        assert_eq!(hints_step.paused, Some(true));
        assert!(menus.has_overlay());
        let close_hints = menus.act(Action::CloseHints);
        assert_eq!(close_hints.paused, Some(false));
        assert!(!menus.has_overlay());

        let report = PostgameReport {
            end_code: 1,
            ..PostgameReport::default()
        };
        let end_step = menus.notify_map_over(report);
        assert!(end_step.drop_game);
        assert!(matches!(menus.session().screen(), Screen::Postgame(_)));

        let next_step = menus.act(Action::NextLevel);
        assert!(next_step.launch.is_none());
        assert!(matches!(menus.session().screen(), Screen::Briefing(_)));

        let launch_step = menus.act(Action::BriefingDone);
        assert_eq!(
            launch_step.launch,
            Some(M3Launch::Level {
                level: FourCC(*b"02ci"),
                difficulty: 2,
            })
        );
    }

    #[test]
    fn m3_menus_briefing_plays_mp3_narration_and_stops_on_skip() {
        let dir = mandrake_m3_sim::m3_dir();
        if !is_m3_data_dir(&dir) {
            return;
        }
        let args = Args::parse_from(["mandrake", "--game", "myth3"]);
        let audio = mandrake_audio::SharedAudio::new(44_100, 1.0);
        let link = AudioLink {
            audio: audio.clone(),
            stats: std::sync::Arc::new(crate::audio_out::CallbackStats::default()),
        };
        let mut menus = M3Menus::new(&dir, &args, Some(link), InterfaceFilter::default())
            .expect("create M3Menus");
        menus.act(Action::NewGame { all_levels: false });
        menus.act(Action::ChooseLevel(FourCC(*b"01yu")));
        menus.act(Action::StartLevel);
        assert!(matches!(menus.session().screen(), Screen::Briefing(_)));

        let ui = UiScale::new(crate::ui_scale::UiScaleMode::Native, 1600, 1200);
        let step = menus.step(ui);
        assert!(step.launch.is_none());
        assert!(
            menus.sound.busy(),
            "01yu.mp3 narration should be playing during Screen::Briefing"
        );

        menus.events.push(UiEvent::Key {
            key: mandrake_session::UiKey::Space,
            pressed: true,
            repeat: false,
            shift: false,
            alt: false,
        });
        let skip_step = menus.step(ui);
        assert_eq!(
            skip_step.launch,
            Some(M3Launch::Level {
                level: FourCC(*b"01yu"),
                difficulty: menus.session().m3_level().map_or(2, |(_, d)| d),
            })
        );
        assert!(
            !menus.sound.busy(),
            "narration should stop cleanly when briefing is skipped"
        );
    }

    #[test]
    fn m3_menus_offscreen_render_main_menu_via_menu_canvas_gpu() {
        let dir = mandrake_m3_sim::m3_dir();
        if !is_m3_data_dir(&dir) {
            return;
        }
        let Ok((device, queue)) =
            pollster::block_on(crate::headless_render::headless_device("M3 Menu Test"))
        else {
            return;
        };
        let args = Args::parse_from(["mandrake", "--game", "myth3", "--mute"]);
        let mut menus =
            M3Menus::new(&dir, &args, None, InterfaceFilter::default()).expect("create M3Menus");
        let size = (1280, 960);
        let ui = UiScale::new(crate::ui_scale::UiScaleMode::Native, size.0, size.1);
        let _ = menus.step(ui);

        let offscreen =
            crate::headless_render::Offscreen::new(&device, size, wgpu::TextureFormat::Rgba8Unorm);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("M3 Menu Render"),
        });
        let mut frame = InterfaceFrame {
            device: &device,
            queue: &queue,
            encoder: &mut encoder,
            target: &offscreen.interface,
            format: wgpu::TextureFormat::Rgba8Unorm,
            size,
        };
        menus.draw(&mut frame, ui, true);
        let pixels = offscreen
            .read(&device, &queue, encoder)
            .expect("readback M3 menu frame");
        let non_black = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[0] > 8 || px[1] > 8 || px[2] > 8)
            .count();
        assert!(
            non_black > (size.0 * size.1) as usize / 4,
            "expected rich Main Menu pixels via MenuCanvasGpu, got only {non_black}"
        );

        if let Ok(out_path) = std::env::var("M3_DUMP_MENU_PNG") {
            let img = image::RgbaImage::from_raw(size.0, size.1, pixels).expect("rgba image");
            img.save(&out_path).expect("save menu png");
        }
    }

    fn enter_01yu_playing(menus: &mut M3Menus) {
        menus.act(Action::NewGame { all_levels: false });
        menus.act(Action::ChooseLevel(FourCC(*b"01yu")));
        menus.act(Action::StartLevel);
        menus.act(Action::BriefingDone);
        menus.notify_loaded();
        assert!(menus.is_playing());
    }

    fn overlay_item_window_center(
        menus: &M3Menus,
        ui: UiScale,
        dialog_id: FourCC,
        item_id: i16,
    ) -> (f64, f64) {
        let dialog = menus
            .dialogs()
            .stack()
            .find(dialog_id)
            .unwrap_or_else(|| panic!("missing dialog {dialog_id}"));
        let b = dialog.bounds();
        let r = dialog
            .control(item_id)
            .unwrap_or_else(|| panic!("missing item {item_id} in {dialog_id}"))
            .item
            .rect;
        let dst = scale_overlay_dst(
            [b.left + r.left, b.top + r.top, r.width(), r.height()],
            overlay_fit(ui),
        );
        (
            f64::from(dst[0]) + f64::from(dst[2]) * 0.5,
            f64::from(dst[1]) + f64::from(dst[3]) * 0.5,
        )
    }

    fn click_window_point(menus: &mut M3Menus, ui: UiScale, x: f64, y: f64) -> M3MenuStep {
        use winit::dpi::PhysicalPosition;
        use winit::event::{DeviceId, ElementState, MouseButton};

        let mut combined = M3MenuStep::default();
        menus.on_window_event(&WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(x, y),
        });
        combined.merge(menus.step(ui));
        menus.on_window_event(&WindowEvent::MouseInput {
            device_id: DeviceId::dummy(),
            state: ElementState::Pressed,
            button: MouseButton::Left,
        });
        combined.merge(menus.step(ui));
        menus.on_window_event(&WindowEvent::MouseInput {
            device_id: DeviceId::dummy(),
            state: ElementState::Released,
            button: MouseButton::Left,
        });
        combined.merge(menus.step(ui));
        for _ in 0..4 {
            std::thread::sleep(std::time::Duration::from_millis(35));
            combined.merge(menus.step(ui));
        }
        combined
    }

    #[test]
    fn m3_pause_and_qudj_scale_with_ui_scale_and_clicks_land_on_buttons() {
        use crate::ui_scale::UiScaleMode;
        use mandrake_dialogs::m3::overlays;

        let dir = mandrake_m3_sim::m3_dir();
        if !is_m3_data_dir(&dir) {
            return;
        }
        let args = Args::parse_from(["mandrake", "--game", "myth3", "--mute"]);
        let mut menus =
            M3Menus::new(&dir, &args, None, InterfaceFilter::default()).expect("create M3Menus");
        enter_01yu_playing(&mut menus);
        menus.open_pause();
        assert!(menus.is_compact_overlay());

        for (window, mode) in [
            ((1920, 1080), UiScaleMode::Native),
            ((1920, 1080), UiScaleMode::Zoom(150)),
            ((1920, 1080), UiScaleMode::Zoom(200)),
            ((1280, 720), UiScaleMode::Zoom(200)),
            ((3840, 2160), UiScaleMode::Lines768),
            ((320, 240), UiScaleMode::Native),
        ] {
            let ui = UiScale::new(mode, window.0, window.1);
            let fit = overlay_fit(ui);
            let _ = menus.step(ui);
            let dsts = menus.overlay_layer_dsts(ui);
            assert_eq!(dsts.len(), 1, "{window:?} {mode:?}");
            let dst = dsts[0];
            assert!(
                (f64::from(dst[2]) - 370.0 * fit.factor).abs() <= 1.0
                    && (f64::from(dst[3]) - 225.0 * fit.factor).abs() <= 1.0,
                "{window:?} {mode:?}: got {dst:?} for factor {}",
                fit.factor
            );
            assert!(
                (f64::from(dst[0]) + f64::from(dst[2]) / 2.0 - f64::from(window.0) / 2.0).abs()
                    <= 2.0
                    && (f64::from(dst[1]) + f64::from(dst[3]) / 2.0 - f64::from(window.1) / 2.0)
                        .abs()
                        <= 2.0,
                "{window:?} {mode:?}: not centered: {dst:?}"
            );
        }

        let ui200 = UiScale::new(UiScaleMode::Zoom(200), 1920, 1080);
        let _ = menus.step(ui200);
        let (rx, ry) =
            overlay_item_window_center(&menus, ui200, overlays::PADI, overlays::PADI_RESUME);
        let resume_step = click_window_point(&mut menus, ui200, rx, ry);
        assert_eq!(resume_step.paused, Some(false));
        assert!(!menus.has_overlay());

        menus.open_pause();
        let _ = menus.step(ui200);
        let (qx, qy) =
            overlay_item_window_center(&menus, ui200, overlays::PADI, overlays::PADI_QUIT);
        let _ = click_window_point(&mut menus, ui200, qx, qy);
        assert!(menus.dialogs().stack().find(overlays::QUDJ).is_some());
        let dsts = menus.overlay_layer_dsts(ui200);
        assert_eq!(dsts.len(), 2);
        assert_eq!((dsts[0][2], dsts[0][3]), (740, 450));
        assert_eq!((dsts[1][2], dsts[1][3]), (740, 174));

        let (nx, ny) = overlay_item_window_center(&menus, ui200, overlays::QUDJ, overlays::QUDJ_NO);
        let _ = click_window_point(&mut menus, ui200, nx, ny);
        assert!(menus.dialogs().stack().find(overlays::QUDJ).is_none());

        let (qx, qy) =
            overlay_item_window_center(&menus, ui200, overlays::PADI, overlays::PADI_QUIT);
        let _ = click_window_point(&mut menus, ui200, qx, qy);
        let (yx, yy) =
            overlay_item_window_center(&menus, ui200, overlays::QUDJ, overlays::QUDJ_YES);
        let quit_step = click_window_point(&mut menus, ui200, yx, yy);
        assert!(quit_step.drop_game);
        assert!(matches!(menus.session().screen(), Screen::MainMenu(_)));
    }

    #[test]
    fn m3_overlays_offscreen_render_at_100_and_200_ui_scale() {
        use crate::ui_scale::UiScaleMode;
        use mandrake_dialogs::m3::overlays;

        let dir = mandrake_m3_sim::m3_dir();
        if !is_m3_data_dir(&dir) {
            return;
        }
        let Ok((device, queue)) =
            pollster::block_on(crate::headless_render::headless_device("M3 Overlay Scale"))
        else {
            return;
        };
        let args = Args::parse_from(["mandrake", "--game", "myth3", "--mute"]);
        let mut menus =
            M3Menus::new(&dir, &args, None, InterfaceFilter::default()).expect("create M3Menus");
        enter_01yu_playing(&mut menus);

        let size = (1920, 1080);
        let ui100 = UiScale::new(UiScaleMode::Native, size.0, size.1);
        let ui200 = UiScale::new(UiScaleMode::Zoom(200), size.0, size.1);
        let dump_dir = std::env::var("M3_DUMP_OVERLAY_DIR").ok().map(PathBuf::from);
        if let Some(ref d) = dump_dir {
            let _ = std::fs::create_dir_all(d);
        }

        let render = |menus: &mut M3Menus, ui: UiScale, name: &str| -> (usize, (u32, u32)) {
            let _ = menus.step(ui);
            let offscreen = crate::headless_render::Offscreen::new(
                &device,
                size,
                wgpu::TextureFormat::Rgba8Unorm,
            );
            let mut encoder = device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(name) });
            let mut frame = InterfaceFrame {
                device: &device,
                queue: &queue,
                encoder: &mut encoder,
                target: &offscreen.interface,
                format: wgpu::TextureFormat::Rgba8Unorm,
                size,
            };
            menus.draw(&mut frame, ui, true);
            let pixels = offscreen
                .read(&device, &queue, encoder)
                .expect("readback overlay frame");
            let mut min_x = size.0;
            let mut max_x = 0u32;
            let mut min_y = size.1;
            let mut max_y = 0u32;
            let mut lit = 0usize;
            for y in 0..size.1 {
                for x in 0..size.0 {
                    let i = ((y * size.0 + x) * 4) as usize;
                    if pixels[i] > 8 || pixels[i + 1] > 8 || pixels[i + 2] > 8 {
                        lit += 1;
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                }
            }
            if let Some(ref d) = dump_dir {
                let img = image::RgbaImage::from_raw(size.0, size.1, pixels).expect("rgba image");
                img.save(d.join(format!("{name}.png"))).expect("save png");
            }
            let span = if lit > 0 {
                (max_x - min_x + 1, max_y - min_y + 1)
            } else {
                (0, 0)
            };
            (lit, span)
        };

        menus.open_pause();
        let (lit_100, span_100) = render(&mut menus, ui100, "padi_100");
        let (lit_200, span_200) = render(&mut menus, ui200, "padi_200");
        assert!(lit_100 > 20_000, "padi at 100% should render: {lit_100}");
        assert!(
            lit_200 > lit_100 * 3,
            "padi at 200% should cover ~4x the area of 100%: {lit_100} vs {lit_200}"
        );
        assert!(
            (span_200.0 as i32 - span_100.0 as i32 * 2).abs() <= 4
                && (span_200.1 as i32 - span_100.1 as i32 * 2).abs() <= 4,
            "padi span should double at 200%: 100%={span_100:?} vs 200%={span_200:?}"
        );

        let (qx, qy) =
            overlay_item_window_center(&menus, ui200, overlays::PADI, overlays::PADI_QUIT);
        let _ = click_window_point(&mut menus, ui200, qx, qy);
        let (lit_qudj, _) = render(&mut menus, ui200, "qudj_200");
        assert!(lit_qudj > lit_100 * 3);

        menus.act(Action::Resume);
        menus.open_hints();
        let (lit_hidi_100, span_hidi_100) = render(&mut menus, ui100, "hidi_01yu_100");
        let (lit_hidi_200, span_hidi_200) = render(&mut menus, ui200, "hidi_01yu_200");
        assert!(lit_hidi_100 > 20_000);
        assert!(
            (span_hidi_200.0 as i32 - span_hidi_100.0 as i32 * 2).abs() <= 4
                && (span_hidi_200.1 as i32 - span_hidi_100.1 as i32 * 2).abs() <= 4,
            "hidi span should double at 200%: 100%={span_hidi_100:?} vs 200%={span_hidi_200:?}"
        );
        assert!(lit_hidi_200 > lit_hidi_100 * 3);
    }

    #[test]
    fn scan_taken_subgroups_reads_header_prefix_and_bounded_read_caps_size() {
        let dir =
            std::env::temp_dir().join(format!("mandrake_m3_menu_bounded_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut prefix_only = vec![0u8; M3RecordingHeader::TAG_HEADER_SIZE + 0x1c];
        prefix_only[4..11].copy_from_slice(b"My Film");
        prefix_only[36..40].copy_from_slice(&M3RecordingHeader::TAG_TYPE.0);
        prefix_only[40..44].copy_from_slice(b"mf01");
        prefix_only[44..48]
            .copy_from_slice(&(M3RecordingHeader::TAG_HEADER_SIZE as u32).to_be_bytes());
        prefix_only[60..64].copy_from_slice(&M3RecordingHeader::SIGNATURE.0);
        let body = &mut prefix_only[M3RecordingHeader::TAG_HEADER_SIZE..];
        body[0..2].copy_from_slice(&3u16.to_be_bytes());
        body[0x0c..0x10]
            .copy_from_slice(&(M3RecordingHeader::FIXED_HEADER_SIZE as u32).to_be_bytes());
        body[0x10..0x14].copy_from_slice(&((320u32 * 240 * 4) + 4).to_be_bytes());

        std::fs::write(dir.join("prefix_only"), &prefix_only).unwrap();
        std::fs::write(dir.join("short_junk"), b"short").unwrap();

        let taken = scan_taken_subgroups(&dir);
        assert_eq!(taken, vec![(b"My Film".to_vec(), FourCC(*b"mf01"))]);

        let bounded_path = dir.join("bounded_test");
        std::fs::write(&bounded_path, vec![0xab; 32]).unwrap();
        assert_eq!(read_bounded_film(&bounded_path, 32).unwrap().len(), 32);
        let err = read_bounded_film(&bounded_path, 31).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
