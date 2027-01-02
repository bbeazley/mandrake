use std::path::PathBuf;

use mandrake_common::FourCC;
use mandrake_rec::header::MonsterInitializer;

use crate::action::{Action, GameEvent, GameStart, LevelStart, Request};
use crate::catalog::Catalog;
use crate::films::FilmFolder;
use crate::progress::Progress;
use crate::report::PostgameReport;
use crate::rules;
use crate::saves::{SaveFile, SaveFolder};
use crate::screen::{
    Briefing, Cutscene, Films, Hints, INTRO_CUTSCENE, Loading, MainMenu, Narration, NewGame,
    Overlay, Paused, Postgame, Restoring, SaveGame, SavedGames, Screen, SoloGameplayOption,
};

mod campaign_flow;
mod films_flow;
#[path = "../m3_flow.rs"]
mod m3_flow;
#[path = "../net_flow/mod.rs"]
mod net_flow;
mod new_game;
mod saves_flow;
#[path = "../solo_flow.rs"]
mod solo_flow;
#[path = "../tfl_flow.rs"]
mod tfl_flow;

pub const RESTORE_TICKS_PER_STEP: u32 = 0x708;

#[derive(Debug, Default)]
pub(super) struct FilmEditState {
    pub(super) save_film_wanted: bool,
    pub(super) film_deleted: Option<usize>,
    pub(super) renamed_tags: Vec<(Vec<u8>, crate::text::Text)>,
    pub(super) rename_tag_name: Option<crate::text::Text>,
}

#[derive(Debug, Default)]
pub(super) struct PluginFetchState {
    pub(super) auto_fetch: bool,
    pub(super) modal: Option<crate::plugin_fetch::PluginFetchModal>,
    pub(super) checked_missing_plugins: Vec<crate::plugin_fetch::MissingPluginSpec>,
    pub(super) pending_film_resume: Option<PathBuf>,
}

#[derive(Debug)]
pub struct Session {
    catalog: Catalog,
    progress: Progress,
    main_menu: MainMenu,
    state: State,
    game: GameSetup,
    active_tagsets: Vec<String>,
    veterans: Vec<MonsterInitializer>,
    veterans_backup: Vec<MonsterInitializer>,
    reset_rankings: bool,
    net_load: Option<GameStart>,
    mission_advances: u32,
    requests: Vec<Request>,
    progress_changed: bool,
    films: FilmFolder,
    film_row: Option<usize>,
    saves: SaveFolder,
    restoring: (crate::text::Text, u32),
    film_saved: Option<Vec<u8>>,
    film_edits: FilmEditState,
    last_saved: Option<SaveFile>,
    last_saved_deleted: Option<mandrake_common::FourCC>,
    last_saved_gone: bool,
    autosave_next: bool,
    networking: Option<Box<crate::net::Networking>>,
    net: Option<net_flow::NetGame>,
    metaserver: Option<crate::metaserver::MetaserverSession>,
    pending_metaserver_startup_target: Option<crate::metaserver::MetaserverStartupTarget>,
    show_ping: bool,
    game_kind: crate::net::GameKind,
    tfl_data: crate::net::DataChecksums,
    tfl_private_checksum: u32,
    tfl_external_plugins: Vec<crate::net::TflExternalPlugin>,
    m3_foundation_checksum: Option<u32>,
    tfl: Option<Box<crate::tfl::TflGame>>,
    m3: Option<Box<crate::m3::M3Game>>,
    m3_in_m2_enabled: bool,
    m3_in_m2_catalog: Option<mandrake_m3_in_m2::M3MapsetCatalog>,
    plugin_fetch_state: PluginFetchState,
    refreshed_installed_plugins: Vec<crate::net::Plugin>,
}

#[derive(Debug)]
struct GameSetup {
    mesh: Option<FourCC>,
    plugin_checksum: i32,
    difficulty: i16,
    plugins: Vec<String>,
    film: Option<PathBuf>,
    restore: bool,
    start: LevelStart,
    gameplay: SoloGameplayOption,
    selected_gameplay: SoloGameplayOption,
    net: Option<crate::net::NetGameStart>,
}

impl Default for GameSetup {
    fn default() -> Self {
        Self {
            mesh: None,
            plugin_checksum: -1,
            difficulty: 0,
            plugins: Vec::new(),
            film: None,
            restore: false,
            start: LevelStart::default(),
            gameplay: SoloGameplayOption::Default,
            selected_gameplay: SoloGameplayOption::Default,
            net: None,
        }
    }
}

impl GameSetup {
    fn can_save_game(&self) -> bool {
        self.film.is_none() && self.net.is_none() && self.mesh != Some(rules::TUTORIAL)
    }
}

static HIDDEN_LOADING: Loading = Loading {
    name: crate::Text(Vec::new()),
    fraction: 0,
    visible: false,
};

#[derive(Debug)]
enum State {
    MainMenu,
    NewGame(NewGame),
    Briefing(Briefing),
    Loading(Loading),
    Playing(Option<OpenOverlay>),
    CampaignEnd(Narration, AfterMap),
    Postgame(AfterMap),
    Films(Films),
    FilmReport(PostgameReport),
    SavedGames(SavedGames),
    Restoring(Restoring),
    Cutscene(Cutscene, AfterFilm),
    Net(net_flow::NetState),
    Quit,
}

#[derive(Debug)]
enum AfterFilm {
    MainMenu,
    Load,
    Show(Box<State>),
    Tfl(crate::tfl::AfterMovie),
    M3(crate::m3::M3AfterCutscene),
}

#[derive(Debug)]
enum OpenOverlay {
    Hints(Hints),
    Paused(Paused),
    SaveGame(SaveGame),
    SavedGames(SavedGames),
    NewGame(NewGame),
    UnitTrading(crate::screen::UnitTrading),
}

#[derive(Debug)]
pub(crate) struct AfterMap {
    screen: Postgame,
    next_mesh: Option<FourCC>,
    skip_mesh: Option<FourCC>,
    network: Option<net_flow::NetEpilogue>,
}

impl Session {
    pub fn new(catalog: Catalog, progress: Progress) -> Self {
        let main_menu = MainMenu {
            new_game: true,
            tutorial: true,
            multiplayer: false,
            saved_games: false,
            films: false,
            intro: false,
            preferences: false,
            music: catalog.menu_music.clone(),
        };
        let game = GameSetup {
            difficulty: progress.difficulty,
            ..GameSetup::default()
        };
        Self {
            catalog,
            progress,
            main_menu,
            state: State::MainMenu,
            game,
            active_tagsets: Vec::new(),
            veterans: Vec::new(),
            veterans_backup: Vec::new(),
            reset_rankings: false,
            net_load: None,
            mission_advances: 0,
            requests: Vec::new(),
            progress_changed: false,
            films: FilmFolder::default(),
            film_row: None,
            saves: SaveFolder::default(),
            restoring: Default::default(),
            film_saved: None,
            film_edits: FilmEditState::default(),
            last_saved: None,
            last_saved_deleted: None,
            last_saved_gone: false,
            autosave_next: false,
            networking: None,
            net: None,
            metaserver: None,
            pending_metaserver_startup_target: None,
            show_ping: true,
            game_kind: crate::net::GameKind::Myth2,
            tfl_data: [0, mandrake_net::tfl::NO_PLUGIN],
            tfl_private_checksum: mandrake_net::tfl::NO_PLUGIN,
            tfl_external_plugins: Vec::new(),
            m3_foundation_checksum: None,
            tfl: None,
            m3: None,
            m3_in_m2_enabled: false,
            m3_in_m2_catalog: None,
            plugin_fetch_state: PluginFetchState::default(),
            refreshed_installed_plugins: Vec::new(),
        }
    }

    pub fn set_plugin_auto_fetch(&mut self, enabled: bool) {
        self.plugin_fetch_state.auto_fetch = enabled;
        if let Some(ms) = &mut self.metaserver {
            ms.set_auto_fetch_plugins(enabled);
        }
        self.recompute_metaserver_compatibility();
    }

    pub fn plugin_auto_fetch(&self) -> bool {
        self.plugin_fetch_state.auto_fetch
    }

    pub fn plugin_fetch_modal(&self) -> Option<&crate::plugin_fetch::PluginFetchModal> {
        self.plugin_fetch_state.modal.as_ref()
    }

    pub fn refresh_plugins(&mut self, mut catalog: Catalog, installed: Vec<crate::net::Plugin>) {
        if matches!(
            self.state,
            State::Loading(_) | State::Playing(_) | State::Restoring(_)
        ) {
            tracing::warn!(
                screen = self.state.name(),
                "session: ignoring plugin refresh while a map or load is active"
            );
            return;
        }
        if self.m3_in_m2_enabled {
            catalog.replace_m3_mapsets(self.m3_in_m2_catalog.as_ref());
        }
        let previous_new_game = if let State::NewGame(current) = &self.state {
            let previous_checksum = self
                .catalog
                .campaigns
                .get(current.campaign)
                .map(|c| c.checksum);
            Some((previous_checksum, current.level, current.difficulty))
        } else {
            None
        };
        self.catalog = catalog;
        self.active_tagsets = self.sanitized_tagsets(&self.active_tagsets);
        self.main_menu.music = self.catalog.menu_music.clone();
        self.refreshed_installed_plugins = installed.clone();
        self.net_plugins_refreshed(installed);
        if let Some((previous_checksum, previous_level, difficulty)) = previous_new_game {
            let mut next = self.new_game_dialog(false, false);
            if let Some(checksum) = previous_checksum
                && let Some(idx) = self
                    .catalog
                    .campaigns
                    .iter()
                    .position(|c| c.checksum == checksum)
            {
                next.campaign = idx;
                self.fill_level_list(&mut next, previous_level, false, false);
            }
            if usize::try_from(difficulty).is_ok_and(|d| d < next.difficulties.len()) {
                next.difficulty = difficulty;
            }
            self.state = State::NewGame(next);
        }
        if self.main_menu.films || matches!(self.state, State::Films(_)) {
            self.requests.push(Request::ListFilms);
        }
        if self.main_menu.saved_games || matches!(self.state, State::SavedGames(_)) {
            self.requests.push(Request::ListSaves);
        }
    }

    pub fn set_m3_in_m2(
        &mut self,
        enabled: bool,
        catalog: Option<mandrake_m3_in_m2::M3MapsetCatalog>,
    ) {
        self.m3_in_m2_enabled = enabled;
        if enabled {
            self.catalog.replace_m3_mapsets(catalog.as_ref());
            self.m3_in_m2_catalog = catalog;
        } else {
            self.catalog.replace_m3_mapsets(None);
            self.m3_in_m2_catalog = None;
        }
        self.refresh_open_game_options_mapsets();
        self.recompute_metaserver_compatibility();
    }

    pub fn m3_in_m2_enabled(&self) -> bool {
        self.m3_in_m2_enabled
    }

    pub fn m3_in_m2_catalog(&self) -> Option<&mandrake_m3_in_m2::M3MapsetCatalog> {
        self.m3_in_m2_catalog.as_ref()
    }

    pub fn set_tfl(&mut self, data: crate::net::DataChecksums) {
        self.game_kind = crate::net::GameKind::Tfl;
        self.tfl_data = data;
        self.tfl_private_checksum = data[1];
        self.recompute_metaserver_compatibility();
    }

    pub fn set_tfl_external_plugins(&mut self, plugins: Vec<crate::net::TflExternalPlugin>) {
        self.tfl_external_plugins = plugins.clone();
        if let Some(tfl) = self.tfl.as_mut() {
            tfl.external_plugins = plugins;
        }
        self.recompute_metaserver_compatibility();
    }

    pub fn tfl_external_plugins(&self) -> &[crate::net::TflExternalPlugin] {
        &self.tfl_external_plugins
    }

    pub fn tfl_data(&self) -> crate::net::DataChecksums {
        self.tfl_data
    }

    pub(super) fn tfl_plugin_entries(&self) -> Vec<crate::net::Plugin> {
        if self.tfl_external_plugins.is_empty() {
            return Vec::new();
        }
        let mut entries = Vec::with_capacity(self.tfl_external_plugins.len() + 1);
        entries.push(crate::net::Plugin {
            checksum: self.tfl_private_checksum,
            name: crate::net::TFL_NO_PLUGIN_LABEL.to_vec(),
            url: Vec::new(),
        });
        for plugin in &self.tfl_external_plugins {
            entries.push(crate::net::Plugin {
                checksum: plugin.checksum,
                name: mandrake_common::mac_roman::encode(&plugin.name),
                url: Vec::new(),
            });
        }
        entries
    }

    pub fn set_m3_net(&mut self, foundation_checksum: u32) {
        self.game_kind = crate::net::GameKind::Myth3;
        self.m3_foundation_checksum = Some(foundation_checksum);
        self.recompute_metaserver_compatibility();
    }

    pub fn set_m3_net_catalog(
        &mut self,
        foundation_checksum: u32,
        net_mapsets: Vec<crate::catalog::Campaign>,
        net_max_teams: Vec<crate::catalog::MaxTeams>,
    ) {
        self.set_m3_net(foundation_checksum);
        self.catalog.net_mapsets = net_mapsets;
        self.catalog.net_max_teams = net_max_teams;
    }

    pub fn game_kind(&self) -> crate::net::GameKind {
        self.game_kind
    }

    pub fn briefing_preload_game(&self) -> Option<GameStart> {
        if self.tfl.is_some()
            || self.m3.is_some()
            || self.net_load.is_some()
            || self.game.net.is_some()
            || self.game.film.is_some()
        {
            return None;
        }
        let pregame = match &self.state {
            State::Briefing(_) | State::Cutscene(_, AfterFilm::Load) => true,
            State::Cutscene(_, AfterFilm::Show(inner)) => {
                matches!(inner.as_ref(), State::Briefing(_))
            }
            _ => false,
        };
        pregame.then(|| self.solo_game_start()).flatten()
    }

    pub fn screen(&self) -> Screen<'_> {
        if let State::Playing(_) = &self.state
            && let Some(r) = self.net_game().and_then(net_flow::NetGame::restoring)
        {
            return Screen::Restoring(r);
        }
        match &self.state {
            State::MainMenu => Screen::MainMenu(&self.main_menu),
            State::NewGame(new_game) => Screen::NewGame(new_game),
            State::Briefing(briefing) => Screen::Briefing(briefing),
            State::Loading(loading) => Screen::Loading(loading),
            State::Playing(overlay) => Screen::Playing {
                overlay: overlay.as_ref().map(|overlay| match overlay {
                    OpenOverlay::Hints(hints) => Overlay::Hints(hints),
                    OpenOverlay::Paused(paused) => Overlay::Paused(paused),
                    OpenOverlay::SaveGame(prompt) => Overlay::SaveGame(prompt),
                    OpenOverlay::SavedGames(saves) => Overlay::SavedGames(saves),
                    OpenOverlay::NewGame(new_game) => Overlay::NewGame(new_game),
                    OpenOverlay::UnitTrading(trading) => Overlay::UnitTrading(trading),
                }),
            },
            State::CampaignEnd(narration, _) => Screen::CampaignEnd(narration),
            State::Postgame(after) if after.network.is_some_and(|e| e.hidden()) => {
                Screen::Loading(&HIDDEN_LOADING)
            }
            State::Postgame(after) => Screen::Postgame(&after.screen),
            State::Films(films) => Screen::Films(films),
            State::FilmReport(report) => Screen::FilmReport(report),
            State::SavedGames(saves) => Screen::SavedGames(saves),
            State::Restoring(restoring) => Screen::Restoring(restoring),
            State::Cutscene(cutscene, _) => Screen::Cutscene(cutscene),
            State::Net(state) => Screen::Net(net_flow::screen(state, self.show_ping)),
            State::Quit => Screen::Quit,
        }
    }

    pub fn act(&mut self, action: Action) {
        if self.plugin_fetch_state.modal.is_some() {
            self.plugin_fetch_act(action);
            self.save_progress_if_changed();
            return;
        }
        if self.m3.is_some() {
            if let Some(action) = self.dispatch_subgame_net_action::<m3_flow::M3Flow>(action) {
                self.m3_act(action);
                self.save_progress_if_changed();
            }
            return;
        }
        if self.tfl.is_some() {
            if let Some(action) = self.dispatch_subgame_net_action::<tfl_flow::TflFlow>(action) {
                self.tfl_act(action);
                self.save_progress_if_changed();
            }
            return;
        }
        self.myth2_act(action);
    }

    fn myth2_act(&mut self, action: Action) {
        let Some(action) = self.net_act(action) else {
            self.save_progress_if_changed();
            return;
        };
        if action == Action::ReloadPlugins {
            if !matches!(
                self.state,
                State::Loading(_) | State::Playing(_) | State::Restoring(_) | State::Quit
            ) {
                self.requests.push(Request::ReloadPlugins);
            } else {
                tracing::debug!(screen = self.state.name(), "session: ignored ReloadPlugins");
            }
            self.save_progress_if_changed();
            return;
        }
        match &self.state {
            State::MainMenu => self.main_menu_act(action),
            State::NewGame(_) | State::Playing(Some(OpenOverlay::NewGame(_))) => {
                self.new_game_act(action);
            }
            State::Briefing(_) => match action {
                Action::BriefingDone => self.briefing_done(),
                action => tracing::debug!(?action, screen = "briefing", "session: ignored"),
            },
            State::Playing(Some(OpenOverlay::SaveGame(_))) => self.save_game_overlay_act(action),
            State::SavedGames(_) | State::Playing(Some(OpenOverlay::SavedGames(_))) => {
                self.saved_games_act(action);
            }
            State::Playing(_) => self.playing_act(action),
            State::CampaignEnd(..) => match action {
                Action::NarrationDone => {
                    let State::CampaignEnd(_, after) =
                        std::mem::replace(&mut self.state, State::MainMenu)
                    else {
                        unreachable!("matched above");
                    };
                    self.state = State::Postgame(after);
                    self.net_epilogue_opened();
                }
                action => tracing::debug!(?action, screen = "campaign end", "session: ignored"),
            },
            State::Postgame(_) => self.postgame_act(action),
            State::Films(_) => self.films_act(action),
            State::FilmReport(_) => match action {
                Action::CloseReport => self.state = State::MainMenu,
                action => tracing::debug!(?action, screen = "film report", "session: ignored"),
            },
            state => {
                tracing::debug!(?action, screen = state.name(), "session: ignored");
            }
        }
        self.save_progress_if_changed();
    }

    fn main_menu_act(&mut self, action: Action) {
        match action {
            Action::NewGame {
                all_levels,
                include_secret,
            } => self.open_new_game(all_levels, include_secret),
            Action::Tutorial => self.start_tutorial(),
            Action::OpenFilms if self.main_menu.films => {
                self.state = State::Films(Films::default());
                self.requests.push(Request::ListFilms);
            }
            Action::OpenSavedGames if self.main_menu.saved_games => {
                self.state = State::SavedGames(SavedGames::default());
                self.requests.push(Request::ListSaves);
            }
            Action::ReplayIntro if self.main_menu.intro => {
                self.play_cutscene(INTRO_CUTSCENE.to_owned(), AfterFilm::MainMenu);
            }
            Action::Quit => {
                self.state = State::Quit;
                self.requests.push(Request::Exit);
            }
            action => tracing::debug!(?action, screen = "main menu", "session: ignored"),
        }
    }

    pub fn game_event(&mut self, event: GameEvent) {
        if let GameEvent::PluginFetch(fetch_event) = event {
            self.handle_plugin_fetch_event(fetch_event);
            self.save_progress_if_changed();
            return;
        }
        if self.m3.is_some() {
            if let Some(event) = self.dispatch_subgame_net_event::<m3_flow::M3Flow>(event) {
                self.m3_event(event);
                self.save_progress_if_changed();
            }
            return;
        }
        if self.tfl.is_some() {
            if let Some(event) = self.dispatch_subgame_net_event::<tfl_flow::TflFlow>(event) {
                self.tfl_event(event);
                self.save_progress_if_changed();
            }
            return;
        }
        self.myth2_game_event(event);
    }

    fn myth2_game_event(&mut self, event: GameEvent) {
        let Some(event) = self.net_game_event(event) else {
            self.save_progress_if_changed();
            return;
        };
        match (&self.state, event) {
            (_, GameEvent::FilmsListed(folder)) => self.films_listed(folder),
            (_, GameEvent::IntroFound(found)) => self.main_menu.intro = found,
            (State::Cutscene(..), GameEvent::CutsceneOver) => self.cutscene_over(),
            (_, GameEvent::SavesListed(folder)) => self.saves_listed(folder),
            (_, GameEvent::FilmSaved(saved)) => self.film_saved(saved),
            (State::Films(_), GameEvent::FilmRenamed(file_name)) => self.renamed(Some(file_name)),
            (_, GameEvent::GameSaved(saved)) => self.game_saved(saved),
            (State::Playing(Some(OpenOverlay::SaveGame(_))), GameEvent::Snapshot(snapshot)) => {
                self.snapshot_taken(snapshot);
            }
            (
                State::Loading(_),
                GameEvent::LoadingProgress {
                    name,
                    fraction,
                    visible,
                },
            ) => {
                if let State::Loading(loading) = &mut self.state {
                    if let Some(name) = name {
                        loading.name = name;
                    }
                    loading.fraction = fraction.clamp(0, 256);
                    loading.visible = visible;
                }
            }
            (State::Loading(_) | State::Restoring(_), GameEvent::Loaded) => self.begin_play(),
            (State::Loading(_) | State::Restoring(_), GameEvent::Restoring { ticks })
                if self.game.restore =>
            {
                self.restoring(ticks);
            }
            (State::Loading(_) | State::Restoring(_), GameEvent::LoadFailed(error)) => {
                tracing::error!(%error, "session: the level didn't load");
                self.autosave_next = false;
                self.game.film = None;
                self.game.restore = false;
                self.state = State::MainMenu;
            }
            (State::Playing(_), GameEvent::MissionAdvanced(advances)) => {
                self.mission_advances = advances;
            }
            (State::Playing(_), GameEvent::MapOver { report, veterans }) => {
                self.map_over(report, veterans);
            }
            (state, event) => {
                tracing::debug!(?event, screen = state.name(), "session: ignored");
            }
        }
        self.save_progress_if_changed();
    }

    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.requests)
    }

    pub fn front_end_has_input(&self) -> bool {
        !matches!(self.state, State::Playing(None))
            || self.net_game().is_some_and(|n| n.restoring().is_some())
            || self.plugin_fetch_state.modal.is_some()
    }

    fn save_progress_if_changed(&mut self) {
        if std::mem::take(&mut self.progress_changed) {
            self.requests
                .push(Request::SaveProgress(self.progress.clone()));
        }
    }
}

impl State {
    fn name(&self) -> &'static str {
        match self {
            State::MainMenu => "main menu",
            State::NewGame(_) => "new game",
            State::Briefing(_) => "briefing",
            State::Loading(_) => "loading",
            State::Playing(_) => "playing",
            State::CampaignEnd(..) => "campaign end",
            State::Postgame(_) => "postgame",
            State::Films(_) => "films",
            State::FilmReport(_) => "film report",
            State::SavedGames(_) => "saved games",
            State::Restoring(_) => "restoring",
            State::Cutscene(..) => "cutscene",
            State::Net(state) => net_flow::name(state),
            State::Quit => "quit",
        }
    }
}
