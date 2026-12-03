use std::path::PathBuf;

use mandrake_common::FourCC;
use tracing::info;

use super::tfl_flow::films_own;
use super::{AfterFilm, AfterMap, OpenOverlay, Session, State};
use crate::action::{Action, GameEvent, GameStart, LevelStart, Request};
use crate::catalog::Catalog;
use crate::m3::{
    M3_CAMPAIGN_END_CUTSCENE, M3_CUTSCENE_LEVEL, M3_FIRST_LEVEL, M3_MAX_VISITED, M3_TRAINING_LEVEL,
    M3AfterCutscene, M3Cutscene, M3Game, NO_PLUGIN, epilogue_level, level_briefing, level_header,
    level_hints, level_subtitle, parse_m3_cutscene, solo_levels,
};
use crate::progress::Progress;
use crate::report::{EpiloguePage, PostgameReport};
use crate::rules::{self, PostgameChoice, PostgameRule};
use crate::screen::{
    Cutscene, Films, Hints, LevelEntry, NewGame, Paused, Postgame, Restoring, SavedGames,
};
use crate::text::Text;
use crate::tfl::LevelCarry;

impl Session {
    pub fn new_m3(mut game: M3Game, progress: Option<Progress>) -> Self {
        let progress = match progress {
            Some(progress) => {
                info!(
                    "Myth III progress: {} levels played, from our file",
                    progress.visited.len()
                );
                game.prefs.visited = progress.visited.iter().map(|v| v.mesh).collect();
                game.prefs.difficulty = progress.difficulty;
                progress
            }
            None => game.imported_progress(),
        };
        let catalog = Catalog {
            difficulties: game.difficulties(),
            campaign_end: game.campaign_end(),
            ..Catalog::default()
        };
        let mut s = Self::new(catalog, progress);
        s.m3 = Some(Box::new(game));
        s.m3_main_menu();
        s
    }

    pub fn m3(&self) -> Option<&M3Game> {
        self.m3.as_deref()
    }

    fn m3_mut(&mut self) -> &mut M3Game {
        self.m3.as_mut().expect("Myth III menus")
    }

    pub fn m3_level(&self) -> Option<(FourCC, i16)> {
        self.m3()?.level
    }

    pub fn m3_carry(&self) -> Option<&dyn LevelCarry> {
        self.m3()?.carry.as_deref()
    }

    pub fn m3_map_over(&mut self, carry: Box<dyn LevelCarry>) {
        let (veterans, permanent) = carry.counts();
        info!(
            "Myth III game over: {veterans} veterans and {permanent} permanent rankings for next level"
        );
        self.m3_mut().carry = Some(carry);
    }

    pub fn m3_restored(&mut self, carry: Box<dyn LevelCarry>) {
        self.m3_mut().carry = Some(carry);
    }

    pub fn m3_back_to_menu(&mut self) {
        self.game.film = None;
        self.game.restore = false;
        self.m3_main_menu();
    }

    pub fn m3_back_to_films(&mut self) {
        self.game.film = None;
        self.m3_films();
    }

    pub fn m3_film_over(&mut self, report: Option<PostgameReport>) {
        match report {
            Some(report) => {
                self.game.film = None;
                self.state = State::FilmReport(report);
            }
            None => self.m3_back_to_films(),
        }
    }

    pub fn m3_list_films(&mut self) {
        let folder = self.m3_mut().film_folder();
        self.m3_event(GameEvent::FilmsListed(folder));
    }

    pub fn m3_list_saves(&mut self) {
        let folder = self.m3_mut().save_folder();
        self.m3_event(GameEvent::SavesListed(folder));
    }

    pub fn m3_walk_to_level(&mut self, level: &str, difficulty: i16) -> Result<(), String> {
        self.walk_to_solo_level(
            level,
            difficulty,
            M3_TRAINING_LEVEL,
            "Myth III",
            Self::m3_main_menu,
        )
    }

    pub fn m3_level_over(
        &mut self,
        level: FourCC,
        difficulty: i16,
        end_reason: i16,
        epilogue: Option<EpiloguePage>,
    ) {
        let report = PostgameReport {
            end_code: end_reason,
            epilogue,
            ..PostgameReport::default()
        };
        self.m3_finish_level(level, difficulty, report);
    }

    fn m3_finish_level(&mut self, level: FourCC, difficulty: i16, report: PostgameReport) {
        let end_reason = report.end_code;
        let header = epilogue_level(&self.m3_mut().archive, level, end_reason);
        let can_revert = self.last_saved.is_some();
        let rule =
            rules::postgame_with(&rules::M3_EPILOGUE, header.as_ref(), end_reason, can_revert);
        info!("Myth III game over: {level}, end code {end_reason}: {rule:?}");
        self.game.film = None;
        match rule {
            PostgameRule::ToMenu => self.m3_main_menu(),
            PostgameRule::RestartFresh => {
                self.veterans.clear();
                self.veterans_backup.clear();
                self.m3_load_level(level, difficulty, LevelStart::Restart);
            }
            PostgameRule::Undrawn(choice) => {
                if let Some(next) = choice.mark_visited {
                    self.m3_mark_visited(next);
                }
                let default = if choice.won {
                    Action::NextLevel
                } else {
                    Action::LastSavedGame
                };
                self.m3_leave_epilogue(level, difficulty, &choice, default);
            }
            PostgameRule::Dialog(choice) => {
                if let Some(next) = choice.mark_visited {
                    self.m3_mark_visited(next);
                }
                let ambient = (choice.ambient != FourCC([0; 4])).then_some(choice.ambient);
                let (narration_text, narration_scroll_step_ticks) =
                    level_header(&self.m3_mut().archive, level).map_or((None, 0), |h| {
                        if choice.won {
                            (h.victory_text, h.victory_scroll_step_ticks)
                        } else {
                            (h.defeat_text, h.defeat_scroll_step_ticks)
                        }
                    });
                let page = Postgame {
                    report,
                    art: Some(choice.art),
                    art_sequence: choice.art_sequence,
                    ambient,
                    narration_text,
                    narration_scroll_step_ticks,
                    exits: choice.exits.clone(),
                    save_film: None,
                };
                let m3 = self.m3_mut();
                m3.level = Some((level, difficulty));
                m3.epilogue = Some(choice.clone());
                let after = AfterMap {
                    screen: page,
                    next_mesh: choice.next_mesh,
                    skip_mesh: choice.skip_mesh,
                    network: None,
                };
                if choice.campaign_end {
                    self.state = State::CampaignEnd(self.catalog.campaign_end.clone(), after);
                } else {
                    self.state = State::Postgame(after);
                }
            }
        }
        self.save_progress_if_changed();
    }

    pub(super) fn m3_act(&mut self, action: Action) {
        info!("Myth III menus: {action:?}");
        match (&mut self.state, action) {
            (State::MainMenu, Action::NewGame { all_levels }) => {
                self.set_last_saved(None);
                let last = self.progress.last_level;
                let m3 = self.m3_mut();
                self.state = State::NewGame(m3_new_game(m3, all_levels, last));
            }
            (State::MainMenu, Action::Tutorial) => {
                self.set_last_saved(None);
                self.veterans.clear();
                self.veterans_backup.clear();
                let m3 = self.m3_mut();
                m3.carry = None;
                let difficulty = m3.prefs.difficulty;
                self.m3_start_level(M3_TRAINING_LEVEL, difficulty);
            }
            (State::MainMenu, Action::OpenFilms) if self.main_menu.films => {
                self.m3_films();
            }
            (State::MainMenu, Action::OpenSavedGames) if self.main_menu.saved_games => {
                self.m3_saved_games();
            }
            (State::MainMenu, Action::Quit) => {
                self.state = State::Quit;
                self.requests.push(Request::Exit);
            }
            (
                State::NewGame(_) | State::Playing(Some(OpenOverlay::NewGame(_))),
                Action::ChooseLevel(mesh),
            ) => {
                let Some(m3) = self.m3.as_ref() else {
                    return;
                };
                let (preview, description) = level_header(&m3.archive, mesh)
                    .map(|h| (h.level_picture_256, Text(level_subtitle(&m3.archive, &h))))
                    .unwrap_or((None, Text::default()));
                if let Some(new_game) = self.new_game_mut()
                    && new_game
                        .levels
                        .iter()
                        .any(|l| l.mesh == mesh && l.selectable)
                {
                    new_game.level = Some(mesh);
                    new_game.can_start = true;
                    new_game.preview = preview;
                    new_game.description = description;
                }
            }
            (
                State::NewGame(new_game) | State::Playing(Some(OpenOverlay::NewGame(new_game))),
                Action::ChooseDifficulty(difficulty),
            ) => {
                if usize::try_from(difficulty).is_ok_and(|d| d < new_game.difficulties.len()) {
                    new_game.difficulty = difficulty;
                }
            }
            (State::NewGame(new_game), Action::StartLevel) => {
                let (level, difficulty) = (new_game.level, new_game.difficulty);
                self.set_last_saved(None);
                let Some(level) = level else {
                    self.m3_main_menu();
                    return;
                };
                self.m3_start_chosen_level(level, difficulty);
            }
            (State::Playing(Some(OpenOverlay::NewGame(new_game))), Action::StartLevel) => {
                let (level, difficulty) = (new_game.level, new_game.difficulty);
                if let Some(level) = level {
                    self.requests.push(Request::DropGame);
                    self.set_last_saved(None);
                    self.m3_start_chosen_level(level, difficulty);
                }
            }
            (State::NewGame(_), Action::Cancel) => {
                self.set_last_saved(None);
                self.m3_main_menu();
            }
            (State::Playing(overlay @ Some(OpenOverlay::NewGame(_))), Action::Cancel) => {
                *overlay = None;
                self.set_last_saved(None);
                self.requests.push(Request::SetPaused(false));
            }
            (State::Films(films), action) if films_own(films, &action) => match action {
                Action::ViewFilm if films.can_view && !films.find_plugins => {
                    let row = films.selected;
                    if let Some(film) = row.and_then(|row| self.films.films.get(row)) {
                        let path = film.path.clone();
                        self.film_row = row;
                        self.m3_load_film(path);
                    }
                }
                Action::ReplayLastFilm if films.last_film => {
                    if let Some(film) = &self.films.last {
                        let path = film.path.clone();
                        self.m3_load_film(path);
                    }
                }
                Action::Cancel => self.m3_main_menu(),
                action => tracing::debug!(?action, "Myth III menus: not on Saved Films"),
            },
            (State::Films(_), action) => {
                self.myth2_act(action);
                self.m3_film_rules();
            }
            (
                State::Cutscene(_, AfterFilm::M3(_)),
                Action::NarrationDone | Action::BriefingDone,
            ) => {
                self.m3_cutscene_done();
            }
            (State::Briefing(_), Action::BriefingDone | Action::NarrationDone) => {
                let m3 = self.m3_mut();
                let pending_start = m3.pending_start.take();
                let post = m3.pending_post_cutscene.take();
                if let Some((level, difficulty, start)) = pending_start {
                    if let Some(cutscene) = post {
                        self.m3_play_cutscene(
                            cutscene,
                            M3AfterCutscene::PostBriefing {
                                level,
                                difficulty,
                                start,
                            },
                        );
                    } else {
                        self.m3_load_level(level, difficulty, start);
                    }
                } else {
                    self.m3_main_menu();
                }
            }
            (State::CampaignEnd(..), Action::NarrationDone) => {
                let State::CampaignEnd(_, after) =
                    std::mem::replace(&mut self.state, State::MainMenu)
                else {
                    unreachable!("matched above");
                };
                if let Some(cutscene) =
                    parse_m3_cutscene(&self.m3_mut().archive, M3_CAMPAIGN_END_CUTSCENE)
                {
                    self.m3_mut().pending_after_campaign_end = Some(Box::new(after));
                    self.m3_play_cutscene(cutscene, M3AfterCutscene::CampaignEnd);
                } else {
                    self.state = State::Postgame(after);
                }
            }
            (State::CampaignEnd(..), Action::QuitToMenu | Action::Cancel) => {
                self.m3_main_menu();
            }
            (State::Postgame(after), action)
                if after.screen.save_film.is_some()
                    || matches!(action, Action::SaveFilm | Action::SaveFilmAs(_)) =>
            {
                self.myth2_act(action);
            }
            (State::FilmReport(_), Action::CloseReport) => self.m3_main_menu(),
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
                    tracing::debug!(?action, "Myth III menus: not on the epilogue");
                    return;
                }
                let m3 = self.m3_mut();
                if let (Some((level, difficulty)), Some(choice)) = (m3.level, m3.epilogue.take()) {
                    self.m3_leave_epilogue(level, difficulty, &choice, action);
                }
            }
            (State::Playing(None), Action::OpenPause) => {
                let film = self.game.film.is_some();
                let paused = Paused {
                    can_save: self.m3_can_save(),
                    can_open: self.saves.any && !film,
                    can_revert: self.last_saved.is_some() && !film,
                    can_restart: !film,
                    replay: film,
                    network: None,
                };
                self.requests.push(Request::SetPaused(true));
                self.state = State::Playing(Some(OpenOverlay::Paused(paused)));
            }
            (State::Playing(None), Action::OpenHints) if self.game.film.is_none() => {
                let hints = self.m3_hints_for_current_level();
                if let Some(hints) = hints {
                    self.requests.push(Request::SetPaused(true));
                    self.state = State::Playing(Some(OpenOverlay::Hints(hints)));
                }
            }
            (State::Playing(overlay @ Some(OpenOverlay::Hints(_))), Action::CloseHints) => {
                *overlay = None;
                self.requests.push(Request::SetPaused(false));
            }
            (State::Playing(Some(OpenOverlay::Paused(paused))), Action::OpenSavedGames)
                if paused.can_open =>
            {
                self.state = State::Playing(Some(OpenOverlay::SavedGames(SavedGames::default())));
                self.m3_list_saves();
            }
            (State::SavedGames(_) | State::Playing(Some(OpenOverlay::SavedGames(_))), action) => {
                self.saved_games_act(action);
                self.m3_save_rules();
            }
            (State::Playing(overlay @ Some(OpenOverlay::Paused(_))), Action::Resume) => {
                *overlay = None;
                self.requests.push(Request::SetPaused(false));
            }
            (State::Playing(Some(OpenOverlay::Paused(paused))), Action::RestartLevel)
                if paused.can_restart =>
            {
                if let Some((level, difficulty)) = self.m3_mut().level {
                    self.requests.push(Request::DropGame);
                    self.m3_load_level(level, difficulty, LevelStart::Restart);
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
                let m3 = self.m3_mut();
                self.state =
                    State::Playing(Some(OpenOverlay::NewGame(m3_new_game(m3, false, last))));
            }
            (State::Playing(Some(OpenOverlay::Paused(paused))), Action::LastSavedGame)
                if paused.can_revert =>
            {
                if let Some(save) = self.last_saved.clone() {
                    self.requests.push(Request::DropGame);
                    self.m3_continue_saved_game(&save);
                }
            }
            (State::Playing(None | Some(OpenOverlay::Paused(_))), Action::Quicksave) => {
                if self.m3_can_save() {
                    self.requests.push(Request::Quicksave);
                }
            }
            (State::Playing(Some(OpenOverlay::SaveGame(_))), action) => {
                self.save_game_overlay_act(action);
            }
            (State::Restoring(_) | State::Playing(_), Action::QuitToMenu) => {
                self.requests.push(Request::DropGame);
                self.m3_back_to_menu();
            }
            (state, action) => {
                tracing::debug!(?action, screen = state.name(), "Myth III menus: ignored");
            }
        }
    }

    pub(super) fn m3_event(&mut self, event: GameEvent) {
        match (&self.state, event) {
            (State::Playing(_) | State::Restoring(_), GameEvent::Loaded) => {
                self.requests.push(Request::BeginPlay);
                let autosave = std::mem::take(&mut self.autosave_next) && !self.game.restore;
                if std::mem::take(&mut self.game.restore) {
                    self.game.film = None;
                }
                self.state = State::Playing(None);
                if autosave && self.m3_can_save() {
                    self.requests.push(Request::Autosave);
                }
            }
            (State::Playing(_), GameEvent::MapOver { report, veterans }) => {
                self.requests.push(Request::DropGame);
                if self.game.film.take().is_some() {
                    self.state = State::FilmReport(report);
                    return;
                }
                if report.end_code == 1 {
                    self.veterans = veterans;
                } else {
                    self.veterans.clone_from(&self.veterans_backup);
                }
                if let Some((level, difficulty)) = self.m3_level() {
                    self.m3_finish_level(level, difficulty, report);
                } else {
                    self.m3_main_menu();
                }
            }
            (_, GameEvent::FilmsListed(folder)) => {
                self.films_listed(folder);
                self.m3_film_rules();
            }
            (_, GameEvent::FilmSaved(saved)) => {
                self.film_saved(saved);
                self.m3_film_rules();
            }
            (State::Films(_), GameEvent::FilmRenamed(file_name)) => {
                self.renamed(Some(file_name));
                self.m3_film_rules();
            }
            (_, GameEvent::SavesListed(folder)) => {
                self.saves_listed(folder);
                self.m3_save_rules();
            }
            (_, GameEvent::GameSaved(saved)) => self.game_saved(saved),
            (State::Restoring(_), GameEvent::Restoring { ticks }) if self.game.restore => {
                self.restoring(ticks);
            }
            (State::Playing(Some(OpenOverlay::SaveGame(_))), GameEvent::Snapshot(snapshot)) => {
                self.snapshot_taken(snapshot);
            }
            (State::Cutscene(_, AfterFilm::M3(_)), GameEvent::CutsceneOver) => {
                self.m3_cutscene_done();
            }
            (State::Restoring(_) | State::Playing(_), GameEvent::LoadFailed(error)) => {
                tracing::error!(%error, "Myth III menus: level failed to load");
                self.autosave_next = false;
                self.m3_back_to_menu();
            }
            (state, event) => {
                tracing::debug!(?event, screen = state.name(), "Myth III menus: ignored");
            }
        }
    }

    pub(super) fn m3_main_menu(&mut self) {
        self.autosave_next = false;
        let (films, has_m3_saves) = {
            let m3 = self.m3_mut();
            m3.pending_start = None;
            m3.pending_post_cutscene = None;
            m3.pending_after_campaign_end = None;
            (m3.has_films(), m3.has_saves())
        };
        self.saves.any = has_m3_saves;
        self.main_menu = crate::MainMenu {
            new_game: true,
            tutorial: true,
            films,
            intro: false,
            saved_games: has_m3_saves,
            multiplayer: false,
            preferences: false,
            music: self.catalog.menu_music.clone(),
        };
        self.state = State::MainMenu;
    }

    fn m3_films(&mut self) {
        self.state = State::Films(Films::default());
        self.m3_list_films();
    }

    fn m3_saved_games(&mut self) {
        self.state = State::SavedGames(SavedGames::default());
        self.m3_list_saves();
    }

    fn m3_film_rules(&mut self) {
        if let Some(m3) = self.m3.as_ref() {
            let ours = self.selected_film_path().is_some_and(|p| m3.is_our_film(p));
            self.disable_film_edits_unless(ours);
        }
    }

    fn m3_save_rules(&mut self) {
        let ours = match (self.saved_games_ref(), &self.m3) {
            (Some(saves), Some(m3)) => saves
                .selected
                .and_then(|row| self.saves.saves.get(row))
                .is_some_and(|s| m3.is_our_save(&s.path)),
            _ => return,
        };
        if let Some(saves) = self.saved_games_mut()
            && !ours
        {
            saves.delete = false;
        }
    }

    fn saved_games_ref(&self) -> Option<&SavedGames> {
        match &self.state {
            State::SavedGames(saves) | State::Playing(Some(OpenOverlay::SavedGames(saves))) => {
                Some(saves)
            }
            _ => None,
        }
    }

    fn m3_mark_visited(&mut self, level: FourCC) {
        if self.mark_level_visited(level, NO_PLUGIN, M3_MAX_VISITED, "Myth III progress") {
            self.m3_mut().prefs.visited.push(level);
        }
    }

    fn m3_start_chosen_level(&mut self, level: FourCC, difficulty: i16) {
        self.veterans.clear();
        self.veterans_backup.clear();
        let m3 = self.m3_mut();
        m3.prefs.difficulty = difficulty;
        m3.carry = None;
        if self.progress.difficulty != difficulty || self.progress.last_level != Some(level) {
            self.progress.difficulty = difficulty;
            self.progress.last_level = Some(level);
            self.progress_changed = true;
        }
        self.m3_mark_visited(level);
        self.m3_begin_level(level, difficulty, LevelStart::NewGame);
    }

    fn m3_start_level(&mut self, level: FourCC, difficulty: i16) {
        self.m3_mark_visited(level);
        self.m3_begin_level(level, difficulty, LevelStart::ChangeMap);
    }

    fn m3_begin_level(&mut self, level: FourCC, difficulty: i16, start: LevelStart) {
        let (mut pre, post) = {
            let archive = &self.m3_mut().archive;
            let Some(header) = level_header(archive, level) else {
                self.m3_load_level(level, difficulty, start);
                return;
            };
            let pre: Vec<M3Cutscene> = header
                .pre_briefing_cutscenes
                .into_iter()
                .flatten()
                .filter_map(|tag| parse_m3_cutscene(archive, tag))
                .collect();
            let post = header
                .post_briefing_cutscene
                .and_then(|tag| parse_m3_cutscene(archive, tag));
            (pre, post)
        };

        if !pre.is_empty() {
            let first = pre.remove(0);
            let m3 = self.m3_mut();
            m3.level = Some((level, difficulty));
            m3.pending_start = Some((level, difficulty, start));
            m3.pending_post_cutscene = None;
            self.game.mesh = Some(level);
            self.game.difficulty = difficulty;
            self.game.film = None;
            self.game.restore = false;
            self.m3_play_cutscene(
                first,
                M3AfterCutscene::PreBriefing {
                    level,
                    difficulty,
                    start,
                    remaining: pre,
                    post,
                },
            );
        } else {
            self.m3_enter_briefing_or_load(level, difficulty, start, post);
        }
    }

    fn m3_enter_briefing_or_load(
        &mut self,
        level: FourCC,
        difficulty: i16,
        start: LevelStart,
        post: Option<M3Cutscene>,
    ) {
        if let Some(briefing) = level_briefing(&self.m3_mut().archive, level) {
            let m3 = self.m3_mut();
            m3.level = Some((level, difficulty));
            m3.pending_start = Some((level, difficulty, start));
            m3.pending_post_cutscene = post;
            self.game.mesh = Some(level);
            self.game.difficulty = difficulty;
            self.game.film = None;
            self.game.restore = false;
            self.state = State::Briefing(briefing);
        } else if let Some(cutscene) = post {
            self.m3_play_cutscene(
                cutscene,
                M3AfterCutscene::PostBriefing {
                    level,
                    difficulty,
                    start,
                },
            );
        } else {
            self.m3_load_level(level, difficulty, start);
        }
    }

    fn m3_play_cutscene(&mut self, cutscene: M3Cutscene, after: M3AfterCutscene) {
        let name = cutscene.tag.to_string();
        self.state = State::Cutscene(
            Cutscene {
                name,
                movie: None,
                m3: Some(cutscene),
            },
            AfterFilm::M3(after),
        );
    }

    fn m3_cutscene_done(&mut self) {
        let State::Cutscene(_, AfterFilm::M3(after)) =
            std::mem::replace(&mut self.state, State::MainMenu)
        else {
            return;
        };
        match after {
            M3AfterCutscene::PreBriefing {
                level,
                difficulty,
                start,
                mut remaining,
                post,
            } => {
                if !remaining.is_empty() {
                    let next = remaining.remove(0);
                    self.m3_play_cutscene(
                        next,
                        M3AfterCutscene::PreBriefing {
                            level,
                            difficulty,
                            start,
                            remaining,
                            post,
                        },
                    );
                } else {
                    self.m3_enter_briefing_or_load(level, difficulty, start, post);
                }
            }
            M3AfterCutscene::PostBriefing {
                level,
                difficulty,
                start,
            } => {
                self.m3_load_level(level, difficulty, start);
            }
            M3AfterCutscene::CampaignEnd => {
                if let Some(after_map) = self.m3_mut().pending_after_campaign_end.take() {
                    self.state = State::Postgame(*after_map);
                } else {
                    self.m3_main_menu();
                }
            }
        }
    }

    fn m3_load_level(&mut self, level: FourCC, difficulty: i16, start: LevelStart) {
        if matches!(start, LevelStart::Restart) {
            self.veterans.clone_from(&self.veterans_backup);
        } else {
            self.veterans_backup.clone_from(&self.veterans);
        }
        let m3 = self.m3_mut();
        m3.level = Some((level, difficulty));
        m3.pending_start = None;
        self.game.mesh = Some(level);
        self.game.difficulty = difficulty;
        self.game.film = None;
        self.game.restore = false;
        self.requests.push(Request::LoadGame(GameStart {
            start,
            mesh: level,
            difficulty,
            plugins: Vec::new(),
            veterans: self.veterans.clone(),
            reset_rankings: matches!(start, LevelStart::NewGame),
            film: None,
            restore: false,
            net: None,
        }));
        self.state = State::Playing(None);
    }

    fn m3_load_film(&mut self, path: PathBuf) {
        self.game.film = Some(path.clone());
        self.game.restore = false;
        self.requests.push(Request::LoadGame(GameStart {
            start: LevelStart::ChangeMap,
            mesh: FourCC([0; 4]),
            difficulty: self.game.difficulty,
            plugins: Vec::new(),
            veterans: Vec::new(),
            reset_rankings: false,
            film: Some(path),
            restore: false,
            net: None,
        }));
        self.state = State::Playing(None);
    }

    pub(super) fn m3_continue_saved_game(&mut self, save: &crate::saves::SaveFile) {
        self.veterans.clone_from(&save.veterans);
        self.veterans_backup.clone_from(&save.veterans);
        let next_state = State::Restoring(Restoring {
            name: save.name.clone(),
            fraction: 0,
            network: false,
        });
        let level_diff =
            self.begin_restore_saved_game(save, LevelStart::ChangeMap, next_state, "Myth III");
        self.m3_mut().level = Some(level_diff);
    }

    fn m3_can_save(&self) -> bool {
        self.game.film.is_none()
            && self
                .m3()
                .and_then(|m| m.level)
                .is_some_and(|(level, _)| level != M3_TRAINING_LEVEL && level != M3_CUTSCENE_LEVEL)
    }

    fn m3_hints_for_current_level(&self) -> Option<Hints> {
        let (level, _) = self.m3_level()?;
        let m3 = self.m3()?;
        let level_hints = level_hints(&m3.archive, level);
        Some(Hints {
            level: level_hints,
            ..Hints::default()
        })
    }

    fn m3_leave_epilogue(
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
                let m3 = self.m3_mut();
                let mut new_game = m3_new_game(m3, false, last);
                new_game.no_menu = true;
                self.state = State::NewGame(new_game);
                return;
            }
            Action::LastSavedGame if self.last_saved.is_some() => {
                if let Some(save) = self.last_saved.clone() {
                    self.m3_continue_saved_game(&save);
                }
                return;
            }
            Action::RestartLevel | Action::LastSavedGame => {
                self.m3_load_level(level, difficulty, LevelStart::Restart);
                return;
            }
            _ => None,
        };
        match to {
            Some(next) => self.m3_start_level(next, difficulty),
            None => self.m3_main_menu(),
        }
    }
}

fn m3_new_game(m3: &M3Game, all_levels: bool, last: Option<FourCC>) -> NewGame {
    let raw = solo_levels(&m3.archive, &m3.prefs, all_levels);
    let levels: Vec<LevelEntry> = raw
        .iter()
        .map(|l| LevelEntry {
            mesh: l.id,
            name: Text(l.name.clone()),
            selectable: l.selectable,
            listed: l.listed,
            order: l.order,
        })
        .collect();
    let selectable = |mesh: FourCC| {
        levels
            .iter()
            .any(|l| l.mesh == mesh && l.selectable)
            .then_some(mesh)
    };
    let level = last
        .and_then(selectable)
        .or_else(|| selectable(M3_FIRST_LEVEL))
        .or_else(|| levels.iter().find(|l| l.selectable).map(|l| l.mesh));
    let selected_info = level.and_then(|id| raw.iter().find(|l| l.id == id));
    NewGame {
        campaigns: vec![Text(b"Myth III: The Wolf Age".to_vec())],
        campaign: 0,
        levels,
        level,
        difficulties: m3.difficulties(),
        difficulty: m3.prefs.difficulty,
        description: selected_info
            .map(|l| Text(l.subtitle.clone()))
            .unwrap_or_default(),
        preview: selected_info.and_then(|l| l.preview),
        can_start: level.is_some(),
        ..NewGame::default()
    }
}
