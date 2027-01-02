use crate::action::{Action, LevelStart, Request};
use crate::films;
use crate::saves::{self, SaveFile, SaveFolder};
use crate::screen::{DeleteSave, Restoring, SaveDetails, SaveGame, SavedGames};

use super::{GameSetup, OpenOverlay, RESTORE_TICKS_PER_STEP, Session, State, net_flow};

fn save_details_of(save: &SaveFile) -> SaveDetails {
    SaveDetails {
        level: save.game.map_name.clone().unwrap_or_default(),
        level_date: save.game.map_subtitle.clone().unwrap_or_default(),
        save_date: save.date.clone(),
        difficulty: Some(save.game.difficulty),
    }
}

impl Session {
    pub(super) fn save_game_overlay_act(&mut self, action: Action) {
        let is_tfl = self.tfl.is_some();
        match (&mut self.state, action) {
            (State::Playing(Some(OpenOverlay::SaveGame(prompt))), Action::SaveGameAs(name))
                if prompt.replace.is_none() =>
            {
                self.save_game_as(name);
            }
            (State::Playing(Some(OpenOverlay::SaveGame(prompt))), Action::ReplaceSave) => {
                if let Some(name) = prompt.replace.take() {
                    self.save_game(name);
                }
            }
            (State::Playing(Some(OpenOverlay::SaveGame(prompt))), Action::Cancel)
                if prompt.replace.is_some() =>
            {
                prompt.replace = None;
            }
            (State::Playing(overlay @ Some(OpenOverlay::SaveGame(_))), Action::Cancel) => {
                *overlay = None;
                if !is_tfl {
                    self.requests.push(Request::SetPaused(false));
                }
            }
            (State::Playing(Some(OpenOverlay::SaveGame(_))), action) => {
                tracing::debug!(?action, "session: Save Game's prompt is open");
            }
            _ => {}
        }
    }

    pub(super) fn saved_games_act(&mut self, action: Action) {
        let Some(saves) = self.saved_games_mut() else {
            return;
        };
        let question = saves.delete_save.is_some();
        let (selected, can_open, delete) = (saves.selected, saves.can_open, saves.delete);
        match action {
            Action::ConfirmDeleteSave if question => self.delete_save(),
            Action::Cancel if question => {
                if let Some(saves) = self.saved_games_mut() {
                    saves.delete_save = None;
                }
            }
            _ if question => tracing::debug!("session: Delete's question is open"),
            Action::DeleteSave if delete => self.ask_delete_save(),
            Action::ChooseSave(row) => self.choose_save(Some(row)),
            Action::OpenSave if selected.is_none() => self.leave_saved_games(),
            Action::OpenSave if can_open => {
                if let Some(save) = selected.and_then(|row| self.saves.saves.get(row)).cloned() {
                    if matches!(self.state, State::Playing(_)) {
                        self.requests.push(Request::DropGame);
                    }
                    if self.m3.is_some() {
                        self.m3_continue_saved_game(&save);
                    } else if self.tfl.is_some() {
                        self.tfl_continue_saved_game(&save);
                    } else {
                        self.continue_saved_game(&save);
                    }
                }
            }
            Action::Cancel => self.leave_saved_games(),
            action => tracing::debug!(?action, "session: Saved Games is open"),
        }
    }

    pub(super) fn saves_listed(&mut self, folder: SaveFolder) {
        self.main_menu.saved_games = folder.any;
        self.saves = folder;
        if let Some(subgroup) = self.last_saved_deleted.take() {
            match self.saves.saves.iter().find(|s| s.subgroup == subgroup) {
                Some(save) => self.last_saved = Some(save.clone()),
                None => self.last_saved_gone = true,
            }
        }
        if let State::Playing(Some(OpenOverlay::SaveGame(prompt))) = &mut self.state {
            prompt.names = self.saves.saves.iter().map(|s| s.name.clone()).collect();
            prompt.save_details = self.saves.saves.iter().map(save_details_of).collect();
        }
        if self.saved_games_mut().is_some() {
            let row = (!self.saves.saves.is_empty()).then_some(0);
            self.choose_save(row);
        }
    }

    pub(super) fn saved_games_mut(&mut self) -> Option<&mut SavedGames> {
        match &mut self.state {
            State::SavedGames(saves) | State::Playing(Some(OpenOverlay::SavedGames(saves))) => {
                Some(saves)
            }
            State::Net(net_flow::NetState::Active(_, net_flow::LobbyView::GameOptions(o))) => {
                o.picker.as_deref_mut()
            }
            _ => None,
        }
    }

    fn leave_saved_games(&mut self) {
        if let State::Playing(overlay) = &mut self.state {
            *overlay = None;
            self.requests.push(Request::SetPaused(false));
        } else if self.m3.is_some() {
            self.m3_main_menu();
        } else {
            self.state = State::MainMenu;
        }
    }

    pub(super) fn choose_save(&mut self, row: Option<usize>) {
        if self.saved_games_mut().is_none() {
            return;
        }
        let row = row.filter(|&row| row < self.saves.saves.len());
        let chosen = row.map(|row| &self.saves.saves[row]);
        let shown = SavedGames {
            names: self.saves.saves.iter().map(|s| s.name.clone()).collect(),
            selected: row,
            snapshot: chosen.and_then(|s| s.snapshot.clone()),
            date: chosen.map(|s| s.date.clone()).unwrap_or_default(),
            details: chosen.map(save_details_of),
            can_open: chosen.is_some_and(|s| s.game.plugins_present && s.game.map_name.is_some()),
            delete: true,
            delete_save: None,
        };
        if let Some(saves) = self.saved_games_mut() {
            *saves = shown;
        }
    }

    pub(super) fn ask_delete_save(&mut self) {
        let selected = self.saved_games_mut().and_then(|saves| saves.selected);
        let Some(save) = selected.and_then(|row| self.saves.saves.get(row)) else {
            return;
        };
        let question = DeleteSave {
            name: films::found_tag_name(&save.name.0),
        };
        if let Some(saves) = self.saved_games_mut() {
            saves.delete_save = Some(question);
        }
    }

    pub(super) fn delete_save(&mut self) {
        let Some(saves) = self.saved_games_mut() else {
            return;
        };
        saves.delete_save = None;
        let selected = saves.selected;
        let Some(save) = selected.and_then(|row| self.saves.saves.get(row)) else {
            return;
        };
        if self
            .last_saved
            .as_ref()
            .is_some_and(|l| l.path == save.path)
        {
            self.last_saved_deleted = Some(save.subgroup);
        }
        self.requests.push(Request::DeleteSave {
            file_name: save.name.0.clone(),
        });
        self.requests.push(Request::ListSaves);
    }

    pub(super) fn set_last_saved(&mut self, save: Option<SaveFile>) {
        self.last_saved = save;
        self.last_saved_deleted = None;
        self.last_saved_gone = false;
    }

    pub(super) fn revert_to_missing_save_in_game(&mut self) {
        let new_game = self.new_game_dialog(false, false);
        self.state = State::Playing(Some(OpenOverlay::NewGame(new_game)));
    }

    fn continue_saved_game(&mut self, save: &SaveFile) {
        let plugins: Vec<String> = save.game.plugins.iter().map(|p| p.name.clone()).collect();
        let plugin_checksum = self.plugin_checksum_for_mesh(
            save.game.mesh,
            save.game.plugins.iter().rev().map(|p| p.checksum),
            &plugins,
        );
        self.game = GameSetup {
            mesh: Some(save.game.mesh),
            plugin_checksum,
            difficulty: save.game.difficulty,
            plugins,
            film: Some(save.path.clone()),
            restore: true,
            start: LevelStart::ChangeMap,
            ..GameSetup::default()
        };
        if self.progress.difficulty != save.game.difficulty {
            self.progress.difficulty = save.game.difficulty;
            self.progress_changed = true;
        }
        self.veterans.clone_from(&save.veterans);
        self.veterans_backup.clone_from(&save.veterans);
        self.reset_rankings = false;
        self.restoring = (save.name.clone(), save.end_tick);
        self.set_last_saved(Some(save.clone()));
        self.load_level();
    }

    pub(super) fn revert_to_last_saved_game(&mut self) {
        if self.last_saved_gone {
            let mut new_game = self.new_game_dialog(false, false);
            new_game.no_menu = true;
            self.state = State::NewGame(new_game);
            return;
        }
        match self.last_saved.clone() {
            Some(save) => self.continue_saved_game(&save),
            None => tracing::debug!("session: no saved game to revert to"),
        }
    }

    fn current_save_details(&self) -> Option<SaveDetails> {
        let m3 = self.m3.as_ref()?;
        let (level, difficulty) = m3.level?;
        let header = crate::m3::level_header(&m3.archive, level)?;
        Some(SaveDetails {
            level: crate::text::Text(crate::m3::level_name(&m3.archive, level, &header)),
            level_date: crate::text::Text(crate::m3::level_subtitle(&m3.archive, &header)),
            save_date: crate::text::Text::default(),
            difficulty: Some(difficulty),
        })
    }

    pub(super) fn open_save_game(&mut self) {
        let name = match &self.last_saved {
            Some(save) if !save.name.0.starts_with(saves::AUTOSAVE_PREFIX) => save.name.clone(),
            _ => self.saves.new_name.clone(),
        };
        let details = self.current_save_details();
        let prompt = SaveGame {
            names: self.saves.saves.iter().map(|s| s.name.clone()).collect(),
            name,
            snapshot: None,
            details,
            save_details: self.saves.saves.iter().map(save_details_of).collect(),
            replace: None,
        };
        self.state = State::Playing(Some(OpenOverlay::SaveGame(prompt)));
        self.requests.push(Request::TakeSnapshot);
        self.requests.push(Request::ListSaves);
    }

    pub(super) fn snapshot_taken(&mut self, snapshot: mandrake_rec::saved_game::Snapshot) {
        if let State::Playing(Some(OpenOverlay::SaveGame(prompt))) = &mut self.state {
            prompt.snapshot = Some(snapshot);
        }
    }

    fn save_game_as(&mut self, name: crate::text::Text) {
        if !saves::save_name_ok(&name.0) {
            tracing::debug!(name = %name.to_plain_utf8(), "session: not a save's name");
            return;
        }
        let file_name = mandrake_rec::writer::save_names(&name.0).map(|(_, file, _)| file);
        let taken = self
            .saves
            .saves
            .iter()
            .any(|s| Some(&s.name.0) == file_name.as_ref());
        match (&mut self.state, file_name) {
            (State::Playing(Some(OpenOverlay::SaveGame(prompt))), Some(file)) if taken => {
                prompt.replace = Some(crate::text::Text(file));
            }
            _ => self.save_game(name),
        }
    }

    fn save_game(&mut self, name: crate::text::Text) {
        self.state = State::Playing(None);
        self.requests.push(Request::SaveGame { name });
        self.requests.push(Request::SetPaused(false));
    }

    pub(super) fn game_saved(&mut self, saved: Option<SaveFile>) {
        let Some(save) = saved else {
            return;
        };
        self.main_menu.saved_games = true;
        self.saves.any = true;
        self.set_last_saved(Some(save));
    }

    pub(super) fn restoring(&mut self, ticks: u32) {
        let (name, end_tick) = &self.restoring;
        let steps = i64::from(end_tick / RESTORE_TICKS_PER_STEP + 1);
        let done = i64::from(ticks.div_ceil(RESTORE_TICKS_PER_STEP)).min(steps);
        let restoring = Restoring {
            name: name.clone(),
            fraction: ((done << 8) / steps) as i16,
            network: false,
        };
        self.state = State::Restoring(restoring);
    }
}
