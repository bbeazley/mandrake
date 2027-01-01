use std::path::{Path, PathBuf};

use mandrake_common::FourCC;
use tracing::info;

use super::{OpenOverlay, Session, State};
use crate::action::{Action, GameEvent, GameStart, LevelStart, Request};
use crate::report::PostgameReport;
use crate::rules::PostgameChoice;
use crate::saves::SaveFile;
use crate::screen::{Films, NewGame, Paused, SavedGames};

pub(super) trait SoloFlow {
    const LOG_NAME: &'static str;
    const EMITS_PAUSE_REQUESTS: bool;
    const DROP_GAME_ON_QUIT: bool;
    const USES_LOADING_STATE: bool;

    fn main_menu(s: &mut Session);
    fn new_game(
        s: &mut Session,
        all_levels: bool,
        include_secret: bool,
        last: Option<FourCC>,
    ) -> NewGame;
    fn start_chosen_level(s: &mut Session, level: FourCC, difficulty: i16);
    fn start_level(s: &mut Session, level: FourCC, difficulty: i16);
    fn restart_level(s: &mut Session, level: FourCC, difficulty: i16);
    fn load_film(s: &mut Session, path: PathBuf);
    fn continue_saved_game(s: &mut Session, save: &SaveFile);
    fn open_saved_games_list(s: &mut Session);
    fn list_films(s: &mut Session);
    fn current_level(s: &Session) -> Option<(FourCC, i16)>;
    fn can_save(s: &Session) -> bool;
    fn is_our_film(s: &Session, path: &Path) -> bool;
    fn apply_save_rules(_s: &mut Session) {}
    fn take_epilogue(s: &mut Session) -> Option<(FourCC, i16, PostgameChoice)>;
    fn on_postgame_exit(
        s: &mut Session,
        level: FourCC,
        difficulty: i16,
        choice: PostgameChoice,
        action: Action,
    );
}

pub(super) fn choose_difficulty(new_game: &mut NewGame, difficulty: i16, log_name: &str) {
    if usize::try_from(difficulty).is_ok_and(|d| d < new_game.difficulties.len()) {
        new_game.difficulty = difficulty;
    } else {
        tracing::debug!(difficulty, "{log_name}: no such difficulty");
    }
}

pub(super) fn films_own(films: &Films, action: &Action) -> bool {
    films.save_film.is_none()
        && films.delete_film.is_none()
        && films.rename_film.is_none()
        && matches!(
            action,
            Action::ViewFilm | Action::ReplayLastFilm | Action::Cancel
        )
}

impl Session {
    pub(super) fn solo_back_to_menu<F: SoloFlow>(&mut self) {
        self.game.film = None;
        self.game.restore = false;
        F::main_menu(self);
    }

    pub(super) fn solo_open_films<F: SoloFlow>(&mut self) {
        self.state = State::Films(Films::default());
        F::list_films(self);
    }

    pub(super) fn solo_back_to_films<F: SoloFlow>(&mut self) {
        self.game.film = None;
        self.solo_open_films::<F>();
    }

    pub(super) fn solo_film_over<F: SoloFlow>(&mut self, report: Option<PostgameReport>) {
        match report {
            Some(report) => {
                self.game.film = None;
                self.state = State::FilmReport(report);
            }
            None => self.solo_back_to_films::<F>(),
        }
    }

    pub(super) fn solo_film_rules<F: SoloFlow>(&mut self) {
        let ours = self
            .selected_film_path()
            .is_some_and(|p| F::is_our_film(self, p));
        self.disable_film_edits_unless(ours);
    }

    pub(super) fn solo_leave_epilogue<F: SoloFlow>(
        &mut self,
        level: FourCC,
        difficulty: i16,
        choice: &PostgameChoice,
        action: Action,
    ) {
        let to = match action {
            Action::NextLevel => {
                self.autosave_next = choice.next_mesh.is_some();
                choice.next_mesh
            }
            Action::SkipLevel => choice.skip_mesh,
            Action::LastSavedGame if self.last_saved_gone => {
                let last = self.progress.last_level;
                let mut new_game = F::new_game(self, false, false, last);
                new_game.no_menu = true;
                self.state = State::NewGame(new_game);
                return;
            }
            Action::LastSavedGame if self.last_saved.is_some() => {
                if let Some(save) = self.last_saved.clone() {
                    F::continue_saved_game(self, &save);
                }
                return;
            }
            Action::RestartLevel | Action::LastSavedGame => {
                F::restart_level(self, level, difficulty);
                return;
            }
            _ => None,
        };
        match to {
            Some(next) => F::start_level(self, next, difficulty),
            None => F::main_menu(self),
        }
    }

    pub(super) fn solo_act_common<F: SoloFlow>(&mut self, action: Action) {
        match (&mut self.state, action) {
            (
                State::MainMenu,
                Action::NewGame {
                    all_levels,
                    include_secret,
                },
            ) => {
                self.set_last_saved(None);
                let last = self.progress.last_level;
                self.state = State::NewGame(F::new_game(self, all_levels, include_secret, last));
            }
            (State::MainMenu, Action::OpenSavedGames) if self.main_menu.saved_games => {
                self.state = State::SavedGames(SavedGames::default());
                F::open_saved_games_list(self);
            }
            (State::MainMenu, Action::Quit) => {
                self.state = State::Quit;
                self.requests.push(Request::Exit);
            }
            (
                State::NewGame(new_game) | State::Playing(Some(OpenOverlay::NewGame(new_game))),
                Action::ChooseDifficulty(difficulty),
            ) => {
                choose_difficulty(new_game, difficulty, F::LOG_NAME);
            }
            (State::NewGame(new_game), Action::StartLevel) => {
                let (level, difficulty) = (new_game.level, new_game.difficulty);
                self.set_last_saved(None);
                let Some(level) = level else {
                    F::main_menu(self);
                    return;
                };
                F::start_chosen_level(self, level, difficulty);
            }
            (State::Playing(Some(OpenOverlay::NewGame(new_game))), Action::StartLevel) => {
                let (level, difficulty) = (new_game.level, new_game.difficulty);
                if let Some(level) = level {
                    self.requests.push(Request::DropGame);
                    self.set_last_saved(None);
                    F::start_chosen_level(self, level, difficulty);
                }
            }
            (State::NewGame(_), Action::Cancel) => {
                self.set_last_saved(None);
                F::main_menu(self);
            }
            (State::Playing(overlay @ Some(OpenOverlay::NewGame(_))), Action::Cancel) => {
                *overlay = None;
                self.set_last_saved(None);
                if F::EMITS_PAUSE_REQUESTS {
                    self.requests.push(Request::SetPaused(false));
                }
            }
            (State::Playing(Some(OpenOverlay::NewGame(_))), action) => {
                tracing::debug!(?action, "{}: New Game is open over the game", F::LOG_NAME);
            }
            (State::Films(films), action) if films_own(films, &action) => match action {
                Action::ViewFilm if films.can_view && !films.find_plugins => {
                    let row = films.selected;
                    if let Some(film) = row.and_then(|row| self.films.films.get(row)) {
                        let path = film.path.clone();
                        self.film_row = row;
                        F::load_film(self, path);
                    }
                }
                Action::ReplayLastFilm if films.last_film => {
                    if let Some(film) = &self.films.last {
                        let path = film.path.clone();
                        F::load_film(self, path);
                    }
                }
                Action::Cancel => F::main_menu(self),
                action => tracing::debug!(?action, "{}: not on Saved Films", F::LOG_NAME),
            },
            (State::Films(_), action) => {
                self.myth2_act(action);
                self.solo_film_rules::<F>();
            }
            (State::Postgame(after), action)
                if after.screen.save_film.is_some()
                    || matches!(action, Action::SaveFilm | Action::SaveFilmAs(_)) =>
            {
                self.myth2_act(action);
            }
            (State::FilmReport(_), Action::CloseReport) => F::main_menu(self),
            (
                State::Postgame(after),
                action @ (Action::NextLevel
                | Action::SkipLevel
                | Action::RestartLevel
                | Action::LastSavedGame
                | Action::QuitToMenu),
            ) => {
                let exits = &after.screen.exits;
                let shown = match action {
                    Action::NextLevel => exits.next,
                    Action::SkipLevel => exits.skip,
                    Action::RestartLevel => exits.restart,
                    Action::LastSavedGame => exits.last_saved,
                    _ => exits.quit,
                };
                if !shown {
                    tracing::debug!(?action, "{}: not on the epilogue", F::LOG_NAME);
                    return;
                }
                if let Some((level, difficulty, choice)) = F::take_epilogue(self) {
                    F::on_postgame_exit(self, level, difficulty, choice, action);
                }
            }
            (State::Playing(None), Action::OpenPause) => {
                let film = self.game.film.is_some();
                let paused = Paused {
                    can_save: F::can_save(self),
                    can_open: self.saves.any && !film,
                    can_revert: self.last_saved.is_some() && !film,
                    can_restart: !film,
                    replay: film,
                    network: None,
                };
                if F::EMITS_PAUSE_REQUESTS {
                    self.requests.push(Request::SetPaused(true));
                }
                self.state = State::Playing(Some(OpenOverlay::Paused(paused)));
            }
            (State::Playing(Some(OpenOverlay::Paused(paused))), Action::OpenSavedGames)
                if paused.can_open =>
            {
                self.state = State::Playing(Some(OpenOverlay::SavedGames(SavedGames::default())));
                F::open_saved_games_list(self);
            }
            (State::SavedGames(_) | State::Playing(Some(OpenOverlay::SavedGames(_))), action) => {
                self.saved_games_act(action);
                F::apply_save_rules(self);
            }
            (State::Playing(overlay @ Some(OpenOverlay::Paused(_))), Action::Resume) => {
                *overlay = None;
                if F::EMITS_PAUSE_REQUESTS {
                    self.requests.push(Request::SetPaused(false));
                }
            }
            (State::Playing(Some(OpenOverlay::Paused(paused))), Action::RestartLevel)
                if paused.can_restart =>
            {
                if let Some((level, difficulty)) = F::current_level(self) {
                    self.requests.push(Request::DropGame);
                    F::restart_level(self, level, difficulty);
                }
            }
            (State::Playing(Some(OpenOverlay::Paused(paused))), Action::SaveGame)
                if paused.can_save =>
            {
                self.open_save_game();
            }
            (State::Playing(Some(OpenOverlay::Paused(paused))), Action::LastSavedGame)
                if paused.can_revert && self.last_saved_gone =>
            {
                let last = self.progress.last_level;
                let new_game = F::new_game(self, false, false, last);
                self.state = State::Playing(Some(OpenOverlay::NewGame(new_game)));
            }
            (State::Playing(Some(OpenOverlay::Paused(paused))), Action::LastSavedGame)
                if paused.can_revert =>
            {
                if let Some(save) = self.last_saved.clone() {
                    self.requests.push(Request::DropGame);
                    F::continue_saved_game(self, &save);
                }
            }
            (State::Playing(None | Some(OpenOverlay::Paused(_))), Action::Quicksave) => {
                if F::can_save(self) {
                    self.requests.push(Request::Quicksave);
                }
            }
            (State::Playing(Some(OpenOverlay::SaveGame(_))), action) => {
                self.save_game_overlay_act(action);
            }
            (State::Loading(_), Action::QuitToMenu) if F::USES_LOADING_STATE => {
                if F::DROP_GAME_ON_QUIT {
                    self.requests.push(Request::DropGame);
                }
                self.solo_back_to_menu::<F>();
            }
            (State::Restoring(_) | State::Playing(_), Action::QuitToMenu) => {
                if F::DROP_GAME_ON_QUIT {
                    self.requests.push(Request::DropGame);
                }
                self.solo_back_to_menu::<F>();
            }
            (state, action) => {
                tracing::debug!(?action, screen = state.name(), "{}: ignored", F::LOG_NAME);
            }
        }
    }

    fn solo_finish_loaded<F: SoloFlow>(&mut self) {
        self.requests.push(Request::BeginPlay);
        let autosave = std::mem::take(&mut self.autosave_next) && !self.game.restore;
        if std::mem::take(&mut self.game.restore) {
            self.game.film = None;
        }
        self.state = State::Playing(None);
        if autosave && F::can_save(self) {
            self.requests.push(Request::Autosave);
        }
    }

    pub(super) fn solo_event_common<F: SoloFlow>(&mut self, event: GameEvent) {
        match (&self.state, event) {
            (State::Restoring(_), GameEvent::Loaded) => self.solo_finish_loaded::<F>(),
            (
                State::Loading(_),
                GameEvent::LoadingProgress {
                    name,
                    fraction,
                    visible,
                },
            ) if F::USES_LOADING_STATE => {
                if let State::Loading(loading) = &mut self.state {
                    if let Some(name) = name {
                        loading.name = name;
                    }
                    loading.fraction = fraction.clamp(0, 256);
                    loading.visible = visible;
                }
            }
            (State::Loading(_), GameEvent::Loaded) if F::USES_LOADING_STATE => {
                self.solo_finish_loaded::<F>();
            }
            (State::Playing(_), GameEvent::Loaded) if !F::USES_LOADING_STATE => {
                self.solo_finish_loaded::<F>();
            }
            (_, GameEvent::FilmsListed(folder)) => {
                self.films_listed(folder);
                self.solo_film_rules::<F>();
            }
            (_, GameEvent::FilmSaved(saved)) => {
                self.film_saved(saved);
                self.solo_film_rules::<F>();
            }
            (State::Films(_), GameEvent::FilmRenamed(file_name)) => {
                self.renamed(Some(file_name));
                self.solo_film_rules::<F>();
            }
            (_, GameEvent::SavesListed(folder)) => {
                self.saves_listed(folder);
                F::apply_save_rules(self);
            }
            (_, GameEvent::GameSaved(saved)) => self.game_saved(saved),
            (State::Restoring(_), GameEvent::Restoring { ticks }) if self.game.restore => {
                self.restoring(ticks);
            }
            (State::Loading(_), GameEvent::Restoring { ticks })
                if F::USES_LOADING_STATE && self.game.restore =>
            {
                self.restoring(ticks);
            }
            (State::Playing(Some(OpenOverlay::SaveGame(_))), GameEvent::Snapshot(snapshot)) => {
                self.snapshot_taken(snapshot);
            }
            (State::Loading(_), GameEvent::LoadFailed(error)) if F::USES_LOADING_STATE => {
                tracing::error!(%error, "{}: level failed to load", F::LOG_NAME);
                self.autosave_next = false;
                self.solo_back_to_menu::<F>();
            }
            (State::Restoring(_) | State::Playing(_), GameEvent::LoadFailed(error)) => {
                tracing::error!(%error, "{}: level failed to load", F::LOG_NAME);
                self.autosave_next = false;
                self.solo_back_to_menu::<F>();
            }
            (state, event) => {
                tracing::debug!(?event, screen = state.name(), "{}: ignored", F::LOG_NAME);
            }
        }
    }

    pub(super) fn walk_to_solo_level(
        &mut self,
        level: &str,
        difficulty: i16,
        training: FourCC,
        game_name: &str,
        to_main_menu: fn(&mut Self),
    ) -> Result<(), String> {
        to_main_menu(self);
        if level.as_bytes() == training.0 {
            self.act(Action::Tutorial);
            return Ok(());
        }
        self.act(Action::NewGame {
            all_levels: true,
            include_secret: true,
        });
        let State::NewGame(new_game) = &self.state else {
            return Err("--play: New Game has no list of levels".to_owned());
        };
        let wanted = level.to_lowercase();
        let found = new_game
            .levels
            .iter()
            .find(|l| l.mesh.0 == level.as_bytes())
            .or_else(|| {
                new_game
                    .levels
                    .iter()
                    .find(|l| l.name.to_plain_utf8().to_lowercase().contains(&wanted))
            })
            .map(|l| l.mesh);
        let Some(level_id) = found else {
            to_main_menu(self);
            return Err(format!("--play: no solo level of {game_name} is {level:?}"));
        };
        self.act(Action::ChooseLevel(level_id));
        self.act(Action::ChooseDifficulty(difficulty));
        self.act(Action::StartLevel);
        Ok(())
    }

    pub(super) fn selected_film_path(&self) -> Option<&Path> {
        let State::Films(films) = &self.state else {
            return None;
        };
        films
            .selected
            .and_then(|row| self.films.films.get(row))
            .map(|f| f.path.as_path())
    }

    pub(super) fn disable_film_edits_unless(&mut self, ours: bool) {
        if let State::Films(films) = &mut self.state
            && !ours
        {
            films.delete = false;
            films.rename = false;
        }
    }

    pub(super) fn mark_level_visited(
        &mut self,
        level: FourCC,
        plugin: i32,
        max_visited: usize,
        label: &str,
    ) -> bool {
        if self.progress.mark_visited_up_to(level, plugin, max_visited) {
            info!("{label}: {level} visited");
            self.progress_changed = true;
            true
        } else {
            false
        }
    }

    pub(super) fn begin_restore_saved_game(
        &mut self,
        save: &SaveFile,
        start: LevelStart,
        next_state: State,
        label: &str,
    ) -> (FourCC, i16) {
        let (level, difficulty) = (save.game.mesh, save.game.difficulty);
        info!(
            "{label}: restoring {} ({level}, tick {})",
            save.name.to_plain_utf8(),
            save.end_tick
        );
        self.game.mesh = Some(level);
        self.game.difficulty = difficulty;
        self.game.film = Some(save.path.clone());
        self.game.restore = true;
        self.restoring = (save.name.clone(), save.end_tick);
        self.set_last_saved(Some(save.clone()));
        self.requests.push(Request::LoadGame(GameStart {
            start,
            mesh: level,
            difficulty,
            plugins: Vec::new(),
            veterans: save.veterans.clone(),
            reset_rankings: false,
            gameplay: crate::screen::SoloGameplayOption::Default,
            film: Some(save.path.clone()),
            restore: true,
            net: None,
        }));
        self.state = next_state;
        (level, difficulty)
    }
}

#[cfg(test)]
mod tests {
    use mandrake_common::FourCC;
    use mandrake_tag::TagArchive;
    use mandrake_tag::header::encode_c_string;
    use mandrake_tag::tfl::gor::GorTagHeader;

    use crate::m3::{LEVEL_LISTED, LEVEL_SOLO as M3_SOLO, M3_FIRST_LEVEL, M3Game, M3Prefs};
    use crate::report::PostgameReport;
    use crate::tfl::{LEVEL_SOLO as TFL_SOLO, TflGame, TflPrefs};
    use crate::{Action, GameEvent, Overlay, Request, Screen, Session};

    fn gor_tag(
        name: &str,
        group: [u8; 4],
        id: [u8; 4],
        version: u16,
        data: Vec<u8>,
    ) -> (GorTagHeader, Vec<u8>) {
        let hdr = GorTagHeader {
            name: name.to_owned(),
            name_bytes: encode_c_string(name),
            group: FourCC(group),
            id: FourCC(id),
            reserved: 0,
            version,
            unknown_2c: 0,
            flags: 0,
            offset: 0,
            size: data.len() as u32,
            user_data: 0,
        };
        (hdr, data)
    }

    fn synthetic_tfl_session() -> Session {
        let make_mesh = |name: &str, id: [u8; 4], next: Option<[u8; 4]>| {
            let mut data = vec![0xffu8; 0x110];
            data[0x4c..0x50].copy_from_slice(&TFL_SOLO.to_be_bytes());
            data[0x90..0x94].copy_from_slice(b"01ep");
            if let Some(n) = next {
                data[0x9c..0xa0].copy_from_slice(&n);
            }
            data[0x108..0x10c].copy_from_slice(b"01es");
            gor_tag(name, *b"mesh", id, 7, data)
        };
        let archive = TagArchive::from_tfl_tags(
            "synthetic-tfl",
            vec![
                make_mesh("01 crows", *b"ambu", Some(*b"rend")),
                make_mesh("02 traitor", *b"rend", None),
                gor_tag(
                    "difficulties",
                    *b"stli",
                    *b"indl",
                    1,
                    b"Timid\nSimple\nNormal\nHeroic\nLegendary\n".to_vec(),
                ),
            ],
        );
        let game = TflGame::with(
            std::path::Path::new("/virtual/tfl"),
            archive,
            TflPrefs::default(),
            None,
        );
        Session::new_tfl(game, None, [0, 0])
    }

    fn synthetic_m3_session() -> Session {
        let make_mesh = |name: &str, id: [u8; 4], next: Option<[u8; 4]>| {
            let mut data = vec![0xffu8; 0x400];
            data[0x4c..0x50].copy_from_slice(&(M3_SOLO | LEVEL_LISTED).to_be_bytes());
            data[0x54..0x58].copy_from_slice(&2i32.to_be_bytes());
            data[0x74..0x7c].fill(0);
            if let Some(n) = next {
                data[0x9c..0xa0].copy_from_slice(&n);
            }
            data[0x218..0x228].fill(0);
            data[0x228..0x22c].copy_from_slice(b"v001");
            data[0x22c..0x230].copy_from_slice(b"d001");
            data[0x240..0x244].fill(0);
            gor_tag(name, *b"mesh", id, 1, data)
        };
        let archive = TagArchive::from_tfl_tags(
            "synthetic-m3",
            vec![
                make_mesh("01 first", M3_FIRST_LEVEL.0, Some(*b"02ci")),
                make_mesh("02 second", *b"02ci", None),
                gor_tag(
                    "difficulties",
                    *b"stli",
                    *b"indl",
                    1,
                    b"Timid\nSimple\nNormal\nHeroic\nLegendary\n".to_vec(),
                ),
            ],
        );
        let game = M3Game::with(
            std::path::Path::new("/virtual/m3"),
            archive,
            M3Prefs::default(),
            None,
            None,
        );
        Session::new_m3(game, None)
    }

    #[test]
    fn solo_flow_tfl_choose_difficulty_bounds_and_requests() {
        let mut s = synthetic_tfl_session();
        s.act(Action::NewGame {
            all_levels: true,
            include_secret: false,
        });
        let Screen::NewGame(ng) = s.screen() else {
            panic!("expected NewGame");
        };
        assert_eq!(ng.difficulties.len(), 5);
        assert_eq!(ng.difficulty, 2);

        s.act(Action::ChooseDifficulty(-1));
        s.act(Action::ChooseDifficulty(5));
        s.act(Action::ChooseDifficulty(99));
        let Screen::NewGame(ng) = s.screen() else {
            panic!("expected NewGame");
        };
        assert_eq!(
            ng.difficulty, 2,
            "out-of-bounds difficulties must be ignored"
        );

        s.act(Action::ChooseDifficulty(4));
        let Screen::NewGame(ng) = s.screen() else {
            panic!("expected NewGame");
        };
        assert_eq!(ng.difficulty, 4);

        s.act(Action::StartLevel);
        assert!(matches!(s.screen(), Screen::Loading(_)));
        let _ = s.take_requests();
        s.game_event(GameEvent::Loaded);
        assert_eq!(s.take_requests(), [Request::BeginPlay]);

        s.act(Action::OpenPause);
        assert!(matches!(
            s.screen(),
            Screen::Playing {
                overlay: Some(Overlay::Paused(_))
            }
        ));
        assert!(
            s.take_requests().is_empty(),
            "TFL pause must not emit Request::SetPaused"
        );

        s.act(Action::Resume);
        assert!(matches!(s.screen(), Screen::Playing { overlay: None }));
        assert!(
            s.take_requests().is_empty(),
            "TFL resume must not emit Request::SetPaused"
        );

        s.tfl_level_over(FourCC(*b"ambu"), 4, 1, None);
        assert!(matches!(s.screen(), Screen::Postgame(_)));
        s.act(Action::NextLevel);
        assert!(matches!(s.screen(), Screen::Loading(_)));
        let _ = s.take_requests();
        s.game_event(GameEvent::Loaded);
        assert_eq!(s.take_requests(), [Request::BeginPlay, Request::Autosave]);

        s.act(Action::QuitToMenu);
        assert!(matches!(s.screen(), Screen::MainMenu(_)));
        assert!(
            s.take_requests().is_empty(),
            "TFL QuitToMenu must not emit Request::DropGame"
        );

        s.tfl_film_over(Some(PostgameReport::default()));
        assert!(matches!(s.screen(), Screen::FilmReport(_)));
        s.act(Action::CloseReport);
        assert!(matches!(s.screen(), Screen::MainMenu(_)));

        s.tfl_film_over(None);
        assert!(matches!(s.screen(), Screen::Films(_)));
        s.act(Action::Cancel);
        assert!(matches!(s.screen(), Screen::MainMenu(_)));
    }

    #[test]
    fn solo_flow_m3_choose_difficulty_bounds_and_requests() {
        let mut s = synthetic_m3_session();
        s.act(Action::NewGame {
            all_levels: true,
            include_secret: false,
        });
        s.act(Action::ChooseDifficulty(-1));
        s.act(Action::ChooseDifficulty(5));
        let Screen::NewGame(ng) = s.screen() else {
            panic!("expected NewGame");
        };
        assert_eq!(ng.difficulty, 2);

        s.act(Action::ChooseDifficulty(3));
        s.act(Action::StartLevel);
        assert!(matches!(s.screen(), Screen::Playing { overlay: None }));
        let _ = s.take_requests();
        s.game_event(GameEvent::Loaded);
        assert_eq!(s.take_requests(), [Request::BeginPlay]);

        s.act(Action::OpenPause);
        assert_eq!(s.take_requests(), [Request::SetPaused(true)]);
        s.act(Action::Resume);
        assert_eq!(s.take_requests(), [Request::SetPaused(false)]);

        s.m3_level_over(M3_FIRST_LEVEL, 3, 1, None);
        assert!(matches!(s.screen(), Screen::Postgame(_)));
        s.act(Action::NextLevel);
        assert!(matches!(s.screen(), Screen::Playing { overlay: None }));
        let _ = s.take_requests();
        s.game_event(GameEvent::Loaded);
        assert_eq!(s.take_requests(), [Request::BeginPlay, Request::Autosave]);

        s.act(Action::QuitToMenu);
        assert!(matches!(s.screen(), Screen::MainMenu(_)));
        assert_eq!(s.take_requests(), [Request::DropGame]);

        s.act(Action::NewGame {
            all_levels: false,
            include_secret: false,
        });
        s.act(Action::StartLevel);
        let _ = s.take_requests();
        s.game_event(GameEvent::LoadFailed("missing".to_owned()));
        assert!(matches!(s.screen(), Screen::MainMenu(_)));

        s.m3_film_over(Some(PostgameReport::default()));
        assert!(matches!(s.screen(), Screen::FilmReport(_)));
        s.act(Action::CloseReport);
        assert!(matches!(s.screen(), Screen::MainMenu(_)));
    }
}
