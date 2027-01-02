use mandrake_common::FourCC;
use mandrake_rec::header::MonsterInitializer;

use crate::action::{Action, GameStart, LevelStart, Request};
use crate::catalog::Level;
use crate::report::PostgameReport;
use crate::rules::{self, PostgameChoice, PostgameRule};
use crate::screen::{
    Briefing, Cutscene, Hints, Loading, Paused, Postgame, SavedGames, SoloGameplayOption,
};

use super::new_game::resolve_gameplay;
use super::{AfterFilm, AfterMap, OpenOverlay, Session, State, net_flow};

impl Session {
    pub(super) fn playing_act(&mut self, action: Action) {
        let owner = self.net_game().is_some_and(net_flow::NetGame::owner);
        let save_allowed = self.net_game().is_some_and(net_flow::NetGame::save_allowed);
        let game_over = self.net_game().is_some_and(net_flow::NetGame::game_over);
        match (&mut self.state, action) {
            (State::Playing(overlay @ None), Action::OpenPause) => {
                let no_net_pause = self
                    .game
                    .net
                    .as_ref()
                    .is_some_and(|n| n.kind.commands().pause.is_none());
                let has_forced_end = self
                    .game
                    .net
                    .as_ref()
                    .is_some_and(|n| n.kind.commands().forced_end.is_some());
                let meta_died = self
                    .metaserver
                    .as_ref()
                    .is_some_and(crate::metaserver::MetaserverSession::connection_lost_in_game);
                *overlay = Some(OpenOverlay::Paused(Paused {
                    can_save: self.game.can_save_game()
                        || (self.game.net.is_some() && save_allowed),
                    can_open: self.saves.any && self.game.net.is_none(),
                    can_revert: self.last_saved.is_some()
                        && self.game.film.is_none()
                        && self.game.net.is_none(),
                    can_restart: self.game.film.is_none() && self.game.net.is_none(),
                    replay: self.game.film.is_some(),
                    network: self.game.net.as_ref().map(|net| crate::screen::NetPause {
                        originator: net.host || owner,
                        rehost_items: (net.host || owner) && has_forced_end && !game_over,
                        can_rehost: has_forced_end && !meta_died,
                    }),
                }));
                if !no_net_pause {
                    self.requests.push(Request::SetPaused(true));
                }
            }
            (State::Playing(None), Action::OpenHints) => self.open_hints(),
            (
                State::Playing(None | Some(OpenOverlay::Paused(_) | OpenOverlay::Hints(_))),
                Action::Quicksave,
            ) if self.game.can_save_game() => {
                self.requests.push(Request::Quicksave);
            }
            (State::Playing(Some(OpenOverlay::Paused(paused))), Action::OpenSavedGames)
                if paused.can_open =>
            {
                self.state = State::Playing(Some(OpenOverlay::SavedGames(SavedGames::default())));
                self.requests.push(Request::ListSaves);
            }
            (State::Playing(overlay @ Some(OpenOverlay::Hints(_))), Action::CloseHints) => {
                *overlay = None;
                self.requests.push(Request::SetPaused(false));
            }
            (State::Playing(Some(OpenOverlay::Hints(hints))), Action::SetShowHints(show)) => {
                hints.show_at_start = show;
                if self.progress.show_hints != show {
                    self.progress.show_hints = show;
                    self.progress_changed = true;
                }
            }
            (State::Playing(Some(OpenOverlay::Hints(_))), Action::SetHintIndex(index)) => {
                if self.progress.hint_index != index {
                    self.progress.hint_index = index;
                    self.progress_changed = true;
                }
            }
            (State::Playing(overlay @ Some(OpenOverlay::Paused(_))), Action::Resume) => {
                *overlay = None;
                if !self
                    .game
                    .net
                    .as_ref()
                    .is_some_and(|n| n.kind.commands().pause.is_none())
                {
                    self.requests.push(Request::SetPaused(false));
                }
            }
            (
                State::Playing(Some(OpenOverlay::Paused(paused))),
                action @ (Action::LastSavedGame | Action::RestartLevel),
            ) if paused
                .network
                .is_some_and(|n| n.rehost_items && n.can_rehost)
                && self
                    .game
                    .net
                    .as_ref()
                    .is_some_and(|n| n.kind.commands().forced_end.is_some()) =>
            {
                self.state = State::Playing(None);
                self.requests.push(Request::SetPaused(false));
                let kind = if action == Action::LastSavedGame {
                    2
                } else {
                    3
                };
                self.requests
                    .push(Request::Net(crate::net::NetRequest::ForceEnd(kind)));
            }
            (State::Playing(Some(OpenOverlay::Paused(paused))), Action::RestartLevel)
                if paused.can_restart =>
            {
                self.requests.push(Request::DropGame);
                self.restart_level();
            }
            (State::Playing(Some(OpenOverlay::Paused(paused))), Action::SaveGame)
                if paused.can_save =>
            {
                self.open_save_game();
            }
            (State::Playing(Some(OpenOverlay::Paused(paused))), Action::LastSavedGame)
                if paused.can_revert && self.last_saved_gone =>
            {
                self.revert_to_missing_save_in_game();
            }
            (State::Playing(Some(OpenOverlay::Paused(paused))), Action::LastSavedGame)
                if paused.can_revert =>
            {
                self.requests.push(Request::DropGame);
                self.revert_to_last_saved_game();
            }
            (State::Playing(Some(OpenOverlay::Paused(_))), Action::QuitToMenu) => {
                self.game.film = None;
                self.game.restore = false;
                self.requests.push(Request::DropGame);
                self.state = State::MainMenu;
            }
            (state, action) => {
                tracing::debug!(?action, screen = state.name(), "session: ignored");
            }
        }
    }

    pub(super) fn postgame_act(&mut self, action: Action) {
        match (&mut self.state, action) {
            (State::Postgame(after), Action::SaveFilmAs(name))
                if after.screen.save_film.is_some() =>
            {
                self.save_film_as(name);
            }
            (State::Postgame(after), Action::Cancel) if after.screen.save_film.is_some() => {
                after.screen.save_film = None;
            }
            (State::Postgame(after), _) if after.screen.save_film.is_some() => {
                tracing::debug!("session: the Save Film prompt is open");
            }
            (State::Postgame(after), Action::SaveFilm) if after.screen.exits.save_film => {
                self.want_save_film();
            }
            (State::Postgame(after), Action::NextLevel) if after.screen.exits.next => {
                let mesh = after.next_mesh;
                self.autosave_next = mesh.is_some();
                self.change_level(mesh);
            }
            (State::Postgame(after), Action::SkipLevel) if after.screen.exits.skip => {
                let mesh = after.skip_mesh;
                self.change_level(mesh);
            }
            (State::Postgame(after), Action::RestartLevel) if after.screen.exits.restart => {
                self.restart_level();
            }
            (State::Postgame(after), Action::LastSavedGame) if after.screen.exits.last_saved => {
                self.revert_to_last_saved_game();
            }
            (State::Postgame(_), Action::QuitToMenu) => self.state = State::MainMenu,
            (state, action) => {
                tracing::debug!(?action, screen = state.name(), "session: ignored");
            }
        }
    }

    pub(super) fn start_tutorial(&mut self) {
        self.game.mesh = Some(rules::TUTORIAL);
        self.game.plugin_checksum = -1;
        self.game.plugins.clear();
        self.game.film = None;
        self.game.restore = false;
        self.game.start = LevelStart::ChangeMap;
        self.game.gameplay = SoloGameplayOption::Default;
        self.game.selected_gameplay = SoloGameplayOption::Default;
        self.veterans.clear();
        self.reset_rankings = true;
        self.enter_level();
    }

    fn change_level(&mut self, mesh: Option<FourCC>) {
        let Some(mesh) = mesh else {
            self.state = State::MainMenu;
            return;
        };
        let forced = self.forced_gameplay_for(self.game.plugin_checksum, mesh);
        self.game.mesh = Some(mesh);
        self.game.start = LevelStart::ChangeMap;
        self.game.gameplay = resolve_gameplay(forced, self.game.selected_gameplay);
        self.enter_level();
    }

    pub(super) fn enter_level(&mut self) {
        self.veterans_backup.clone_from(&self.veterans);
        let level = self.current_level();
        let visit = level.map(|l| (l.mesh, l.plugin_checksum));
        let briefing = level.filter(|l| rules::has_briefing(l)).map(|l| Briefing {
            art: l.pre_art,
            art_plugins: self.game.plugins.clone(),
            title: l.title.clone(),
            text: l.briefing_text.clone().unwrap_or_default(),
            captions: l.captions.clone(),
            narration: l.narration,
        });
        if let Some((mesh, checksum)) = visit {
            self.progress_changed |= self.progress.mark_visited(mesh, checksum);
        }
        let film = self
            .current_level()
            .and_then(|l| rules::level_film(l, rules::PREGAME_FILM))
            .map(str::to_owned);
        match (briefing, film) {
            (Some(briefing), Some(film)) if self.film_before_briefing() => {
                self.play_cutscene(film, AfterFilm::Show(Box::new(State::Briefing(briefing))));
            }
            (Some(briefing), _) => self.state = State::Briefing(briefing),
            (None, Some(film)) => self.play_cutscene(film, AfterFilm::Load),
            (None, None) => self.load_level(),
        }
    }

    fn film_before_briefing(&self) -> bool {
        self.current_level()
            .is_some_and(|l| l.flags & rules::MESH_FILM_BEFORE_BRIEFING != 0)
    }

    pub(super) fn briefing_done(&mut self) {
        let film = self
            .current_level()
            .filter(|_| !self.film_before_briefing())
            .and_then(|l| rules::level_film(l, rules::PREGAME_FILM))
            .map(str::to_owned);
        match film {
            Some(film) => self.play_cutscene(film, AfterFilm::Load),
            None => self.load_level(),
        }
    }

    pub(super) fn play_cutscene(&mut self, name: String, after: AfterFilm) {
        self.requests
            .push(Request::PlayCutscene { name: name.clone() });
        self.state = State::Cutscene(
            Cutscene {
                name,
                movie: None,
                m3: None,
            },
            after,
        );
    }

    pub(super) fn cutscene_over(&mut self) {
        let State::Cutscene(_, after) = std::mem::replace(&mut self.state, State::MainMenu) else {
            return;
        };
        match after {
            AfterFilm::MainMenu | AfterFilm::Tfl(_) | AfterFilm::M3(_) => {}
            AfterFilm::Load => self.load_level(),
            AfterFilm::Show(state) => {
                self.state = *state;
                self.net_epilogue_opened();
            }
        }
    }

    fn restart_level(&mut self) {
        self.veterans.clone_from(&self.veterans_backup);
        self.game.start = LevelStart::Restart;
        self.load_level();
    }

    pub(super) fn solo_game_start(&self) -> Option<GameStart> {
        let mesh = self.game.mesh?;
        Some(GameStart {
            start: self.game.start,
            mesh,
            difficulty: self.game.difficulty,
            plugins: self.game.plugins.clone(),
            veterans: self.veterans.clone(),
            reset_rankings: self.reset_rankings,
            gameplay: self.game.gameplay,
            film: self.game.film.clone(),
            restore: self.game.restore,
            net: self.game.net.clone(),
        })
    }

    pub(super) fn load_level(&mut self) {
        if let Some(start) = self.net_load.take() {
            self.requests.push(Request::LoadGame(start));
            self.state = State::Loading(Loading::default());
            return;
        }
        let Some(start) = self.solo_game_start() else {
            tracing::error!("session: no level to load");
            self.state = State::MainMenu;
            return;
        };
        self.reset_rankings = false;
        self.requests.push(Request::LoadGame(start));
        self.state = State::Loading(Loading::default());
    }

    pub(super) fn begin_play(&mut self) {
        self.mission_advances = 0;
        self.requests.push(Request::BeginPlay);
        self.state = State::Playing(None);
        if std::mem::take(&mut self.autosave_next) && !self.game.restore {
            self.requests.push(Request::Autosave);
        }
        if std::mem::take(&mut self.game.restore) {
            self.game.film = None;
            return;
        }
        if self.progress.show_hints && self.game.film.is_none() {
            self.open_hints();
        }
    }

    fn open_hints(&mut self) {
        let hints = self
            .current_level()
            .filter(|l| !l.no_hints_dialog)
            .map(|l| self.hints_for(l));
        if let Some(hints) = hints {
            self.requests.push(Request::SetPaused(true));
            self.state = State::Playing(Some(OpenOverlay::Hints(hints)));
        }
    }

    fn hints_for(&self, level: &Level) -> Hints {
        let general = self.catalog.general_hints.clone();
        let last = level.objectives.0.split(|b| *b == b'\r').count() as i64 - 1;
        Hints {
            objectives: level.objectives.clone(),
            first_open_objective: i64::from(self.mission_advances).min(last).max(0) as i32,
            tab_names: self.catalog.hint_tabs.clone(),
            first_general: self.progress.first_hint(general.len() as i32),
            general,
            level: level.hints.clone(),
            show_at_start: self.progress.show_hints,
        }
    }

    pub(super) fn map_over(&mut self, report: PostgameReport, veterans: Vec<MonsterInitializer>) {
        if self.game.film.take().is_some() {
            self.requests.push(Request::DropGame);
            self.state = State::FilmReport(report);
            return;
        }
        self.veterans = veterans;
        self.requests.push(Request::DropGame);
        let rule = rules::postgame(
            self.current_level(),
            report.end_code,
            self.last_saved.is_some(),
        );
        match rule {
            PostgameRule::ToMenu => self.state = State::MainMenu,
            PostgameRule::RestartFresh => {
                self.game.start = LevelStart::ChangeMap;
                self.veterans.clear();
                self.reset_rankings = true;
                self.enter_level();
            }
            PostgameRule::Dialog(choice) | PostgameRule::Undrawn(choice) => {
                self.open_postgame(report, choice, None)
            }
        }
    }

    pub(super) fn open_postgame(
        &mut self,
        report: PostgameReport,
        choice: PostgameChoice,
        network: Option<net_flow::NetEpilogue>,
    ) {
        if let Some(mesh) = choice.mark_visited {
            let checksum = self
                .level_in_game(mesh)
                .or_else(|| self.current_level())
                .map_or(-1, |l| l.plugin_checksum);
            self.progress_changed |= self.progress.mark_visited(mesh, checksum);
        }
        let after = AfterMap {
            screen: Postgame {
                report,
                art: Some(choice.art),
                art_plugins: self.game.plugins.clone(),
                art_sequence: choice.art_sequence,
                ambient: Some(choice.ambient),
                exits: choice.exits,
                ..Postgame::default()
            },
            next_mesh: choice.next_mesh,
            skip_mesh: choice.skip_mesh,
            network,
        };
        let next = if choice.campaign_end {
            State::CampaignEnd(self.catalog.campaign_end.clone(), after)
        } else {
            State::Postgame(after)
        };
        let index = if choice.won {
            rules::WIN_FILM
        } else {
            rules::LOSS_FILM
        };
        let film = self
            .current_level()
            .and_then(|l| rules::level_film(l, index))
            .map(str::to_owned);
        match film {
            Some(film) => self.play_cutscene(film, AfterFilm::Show(Box::new(next))),
            None => self.state = next,
        }
    }

    pub(super) fn plugin_checksum_for_mesh(
        &self,
        mesh: FourCC,
        checksums: impl IntoIterator<Item = i32>,
        names: &[String],
    ) -> i32 {
        for checksum in checksums {
            if checksum != -1 && self.catalog.level_of_campaign(mesh, checksum).is_some() {
                return checksum;
            }
        }
        for name in names.iter().rev() {
            if let Some(c) = self.catalog.campaigns.iter().find(|c| {
                c.checksum != -1
                    && (c.plugins.iter().any(|p| p.eq_ignore_ascii_case(name))
                        || c.name
                            .0
                            .eq_ignore_ascii_case(&mandrake_rec::mac_roman::encode(name)))
            }) && self.catalog.level_of_campaign(mesh, c.checksum).is_some()
            {
                return c.checksum;
            }
        }
        -1
    }

    pub(super) fn level_in_game(&self, mesh: FourCC) -> Option<&Level> {
        self.catalog
            .level_of_campaign(mesh, self.game.plugin_checksum)
            .or_else(|| self.catalog.level(mesh))
    }

    fn current_level(&self) -> Option<&Level> {
        self.level_in_game(self.game.mesh?)
    }
}
