use crate::action::{Action, LevelStart, Request};
use crate::films::{self, FilmFile, FilmFolder};
use crate::saves;
use crate::screen::{DeleteFilm, FilmDetails, Films, RenameFilm, SaveFilm};

use super::{GameSetup, Session, State};

impl Session {
    pub(super) fn films_act(&mut self, action: Action) {
        match (&mut self.state, action) {
            (State::Films(films), Action::SaveFilmAs(name)) if films.save_film.is_some() => {
                self.save_film_as(name);
            }
            (State::Films(films), Action::Cancel) if films.save_film.is_some() => {
                films.save_film = None;
            }
            (State::Films(films), _) if films.save_film.is_some() => {
                tracing::debug!("session: the Save Film prompt is open");
            }
            (State::Films(films), Action::ConfirmDeleteFilm) if films.delete_film.is_some() => {
                self.delete_film();
            }
            (State::Films(films), Action::Cancel) if films.delete_film.is_some() => {
                films.delete_film = None;
            }
            (State::Films(films), _) if films.delete_film.is_some() => {
                tracing::debug!("session: Delete Film's question is open");
            }
            (State::Films(films), Action::CloseNotice)
                if films.rename_film.as_ref().is_some_and(|r| r.exists) =>
            {
                if let Some(prompt) = &mut films.rename_film {
                    prompt.exists = false;
                }
            }
            (State::Films(films), _) if films.rename_film.as_ref().is_some_and(|r| r.exists) => {
                tracing::debug!("session: the notice over Rename Film is open");
            }
            (State::Films(films), Action::RenameFilmAs(name)) if films.rename_film.is_some() => {
                self.rename_film_as(&name);
            }
            (State::Films(films), Action::Cancel) if films.rename_film.is_some() => {
                films.rename_film = None;
                self.renamed(None);
            }
            (State::Films(films), _) if films.rename_film.is_some() => {
                tracing::debug!("session: Rename Film's prompt is open");
            }
            (State::Films(films), Action::DeleteFilm) if films.delete => self.ask_delete_film(),
            (State::Films(films), Action::RenameFilm) if films.rename => self.open_rename_film(),
            (State::Films(films), Action::SaveFilm) if films.save_last => self.want_save_film(),
            (State::Films(_), Action::ChooseFilm(row)) => self.choose_film(Some(row)),
            (State::Films(films), Action::ViewFilm) if films.can_view && !films.find_plugins => {
                let row = films.selected;
                if let Some(film) = row.and_then(|row| self.films.films.get(row)).cloned() {
                    self.film_row = row;
                    self.play_film(&film);
                }
            }
            (State::Films(films), Action::ViewFilm) if films.can_view && films.find_plugins => {
                let row = films.selected;
                if let Some(film) = row.and_then(|row| self.films.films.get(row)).cloned() {
                    self.find_missing_film_plugins(row, &film);
                }
            }
            (State::Films(films), Action::FindMissingPlugins) if films.find_plugins => {
                let row = films.selected;
                if let Some(film) = row.and_then(|row| self.films.films.get(row)).cloned() {
                    self.find_missing_film_plugins(row, &film);
                }
            }
            (State::Films(films), Action::ReplayLastFilm) if films.last_film => {
                if let Some(film) = self.films.last.clone() {
                    self.play_film(&film);
                }
            }
            (State::Films(_), Action::Cancel) => self.state = State::MainMenu,
            (state, action) => {
                tracing::debug!(?action, screen = state.name(), "session: ignored");
            }
        }
    }

    pub(super) fn films_listed(&mut self, folder: FilmFolder) {
        self.main_menu.films = folder.any;
        self.films = folder;
        if let State::Films(films) = &self.state {
            let prompt = films.save_film.clone();
            let saved = self
                .film_saved
                .take()
                .and_then(|name| self.films.films.iter().position(|f| f.file_name == name));
            let deleted = self
                .film_edits
                .film_deleted
                .take()
                .map(|row| row.saturating_sub(1));
            let row = saved
                .or(deleted)
                .or_else(|| self.film_row.take())
                .filter(|&row| row < self.films.films.len())
                .or_else(|| (!self.films.films.is_empty()).then_some(0));
            self.choose_film(row);
            if let State::Films(films) = &mut self.state {
                films.save_film = prompt;
            }
        }
        if std::mem::take(&mut self.film_edits.save_film_wanted) {
            self.open_save_film();
        }
        if let Some(resume_path) = self.plugin_fetch_state.pending_film_resume.take()
            && matches!(self.state, State::Films(_))
            && let Some((row, film)) = self
                .films
                .films
                .iter()
                .enumerate()
                .find(|(_, f)| f.path == resume_path)
                .map(|(r, f)| (r, f.clone()))
        {
            if !film.game.plugins_missing {
                self.film_row = Some(row);
                self.play_film(&film);
            } else {
                self.plugin_fetch_state.modal =
                    Some(crate::plugin_fetch::PluginFetchModal::Notice {
                        message: crate::text::Text(
                            b"Plugins were reloaded, but this recording still has missing plugins."
                                .to_vec(),
                        ),
                    });
            }
        }
    }

    pub(super) fn want_save_film(&mut self) {
        self.film_edits.save_film_wanted = true;
        self.requests.push(Request::ListFilms);
    }

    fn open_save_film(&mut self) {
        if !self.films.last_exists {
            tracing::info!("session: no last recording to save");
            return;
        }
        let prompt = SaveFilm {
            names: self.films.names.clone(),
            name: self.films.untitled.clone(),
            last_name: self.films.last_name.clone(),
        };
        match &mut self.state {
            State::Postgame(after) => after.screen.save_film = Some(prompt),
            State::Films(films) => films.save_film = Some(prompt),
            state => tracing::debug!(screen = state.name(), "session: no Save Film here"),
        }
    }

    pub(super) fn save_film_as(&mut self, name: crate::text::Text) {
        let no_ext = self.tfl.is_some() || self.m3.is_some();
        let prompt = match &mut self.state {
            State::Postgame(after) => &mut after.screen.save_film,
            State::Films(films) => &mut films.save_film,
            _ => return,
        };
        let Some(open) = prompt else {
            return;
        };
        let ok = if no_ext {
            !name.0.eq_ignore_ascii_case(films::tfl::LAST_RECORDING_FILE)
                && !name.0.eq_ignore_ascii_case(&open.last_name.0)
                && saves::save_name_ok(&name.0)
        } else {
            films::film_name_ok(&name.0, &open.last_name.0)
        };
        if !ok {
            tracing::debug!(name = %name.to_plain_utf8(), "session: not a film's name");
            return;
        }
        *prompt = None;
        self.requests.push(Request::SaveFilm { name });
    }

    fn chosen_film(&self) -> Option<(usize, &FilmFile)> {
        let State::Films(films) = &self.state else {
            return None;
        };
        let row = films.selected?;
        Some((row, self.films.films.get(row)?))
    }

    fn ask_delete_film(&mut self) {
        let Some((_, film)) = self.chosen_film() else {
            return;
        };
        let name = self
            .film_edits
            .renamed_tags
            .iter()
            .find(|(file, _)| *file == film.file_name)
            .map_or_else(
                || films::found_tag_name(&film.file_name),
                |(_, n)| n.clone(),
            );
        if let State::Films(films) = &mut self.state {
            films.delete_film = Some(DeleteFilm { name });
        }
    }

    fn delete_film(&mut self) {
        let Some((row, film)) = self.chosen_film() else {
            return;
        };
        let file_name = film.file_name.clone();
        if let State::Films(films) = &mut self.state {
            films.delete_film = None;
        }
        self.film_edits
            .renamed_tags
            .retain(|(file, _)| *file != file_name);
        self.film_edits.film_deleted = Some(row);
        self.requests.push(Request::DeleteFilm { file_name });
        self.requests.push(Request::ListFilms);
    }

    fn open_rename_film(&mut self) {
        let Some((_, film)) = self.chosen_film() else {
            return;
        };
        let initial = if self.tfl.is_some() || self.m3.is_some() {
            film.file_name.clone()
        } else {
            films::display_name(&film.file_name)
        };
        let prompt = RenameFilm {
            names: self.films.names.clone(),
            name: crate::text::Text(initial),
            exists: false,
        };
        if let State::Films(films) = &mut self.state {
            films.rename_film = Some(prompt);
        }
    }

    fn rename_film_as(&mut self, name: &crate::text::Text) {
        let no_ext = self.tfl.is_some() || self.m3.is_some();
        let ok = if no_ext {
            !name.0.eq_ignore_ascii_case(films::tfl::LAST_RECORDING_FILE)
                && saves::save_name_ok(&name.0)
        } else {
            films::rename_name_ok(&name.0)
        };
        if !ok {
            tracing::debug!(name = %name.to_plain_utf8(), "session: not a film's name");
            return;
        }
        let Some((_, film)) = self.chosen_film() else {
            return;
        };
        let file_name = film.file_name.clone();
        let exists = name.0 != file_name
            && self
                .films
                .file_names
                .iter()
                .any(|f| f.eq_ignore_ascii_case(&name.0));
        let State::Films(films) = &mut self.state else {
            return;
        };
        if exists {
            if let Some(prompt) = &mut films.rename_film {
                prompt.exists = true;
            }
            return;
        }
        films.rename_film = None;
        if name.0 == file_name {
            self.renamed(None);
            return;
        }
        self.film_edits.rename_tag_name = if no_ext {
            mandrake_rec::writer::save_names(&name.0)
                .map(|(tag_name, _, _)| crate::text::Text(tag_name))
        } else {
            mandrake_rec::writer::film_names(&name.0)
                .map(|(tag_name, _, _)| crate::text::Text(tag_name))
        };
        self.requests.push(Request::RenameFilm {
            file_name,
            name: name.clone(),
        });
    }

    pub(super) fn renamed(&mut self, file_name: Option<Vec<u8>>) {
        let old = self.chosen_film().map(|(_, f)| f.file_name.clone());
        let tag_name = self.film_edits.rename_tag_name.take();
        if let (Some(new), Some(tag_name)) = (&file_name, tag_name)
            && Some(new) != old.as_ref()
        {
            self.film_edits
                .renamed_tags
                .retain(|(file, _)| Some(file) != old.as_ref());
            self.film_edits.renamed_tags.push((new.clone(), tag_name));
        }
        self.film_saved = file_name.or(old);
        self.requests.push(Request::ListFilms);
    }

    pub(super) fn film_saved(&mut self, saved: Option<Vec<u8>>) {
        let Some(file_name) = saved else {
            return;
        };
        match &mut self.state {
            State::Postgame(after) => after.screen.exits.save_film = false,
            State::Films(_) => {
                self.film_saved = Some(file_name);
                self.requests.push(Request::ListFilms);
            }
            _ => {}
        }
    }

    fn choose_film(&mut self, row: Option<usize>) {
        let State::Films(films) = &mut self.state else {
            return;
        };
        let row = row.filter(|&row| row < self.films.films.len());
        let chosen = row.map(|row| &self.films.films[row]);
        *films = Films {
            names: self.films.films.iter().map(|f| f.name.clone()).collect(),
            selected: row,
            details: chosen.map(|f| FilmDetails {
                name: films::short_name(&f.name),
                game: f.game.clone(),
            }),
            can_view: chosen.is_some_and(|f| f.game.map_name.is_some() || f.game.plugins_missing),
            find_plugins: chosen
                .is_some_and(|f| f.game.map_name.is_none() || !f.game.plugins_present),
            last_film: self.films.last.is_some(),
            save_last: self.films.last.is_some(),
            delete: chosen.is_some(),
            rename: chosen.is_some_and(|f| f.file_name != self.films.last_name.0),
            save_film: None,
            delete_film: None,
            rename_film: None,
        };
    }

    fn play_film(&mut self, film: &FilmFile) {
        let plugins: Vec<String> = film.game.plugins.iter().map(|p| p.name.clone()).collect();
        let plugin_checksum = self.plugin_checksum_for_mesh(
            film.game.mesh,
            film.game.plugins.iter().rev().map(|p| p.checksum),
            &plugins,
        );
        self.game = GameSetup {
            mesh: Some(film.game.mesh),
            plugin_checksum,
            difficulty: film.game.difficulty,
            plugins,
            film: Some(film.path.clone()),
            restore: false,
            start: LevelStart::ChangeMap,
            ..GameSetup::default()
        };
        self.load_level();
    }

    fn find_missing_film_plugins(&mut self, row: Option<usize>, film: &FilmFile) {
        if let Some(notice) = &film.game.plugin_notice {
            self.plugin_fetch_state.modal = Some(crate::plugin_fetch::PluginFetchModal::Notice {
                message: notice.clone(),
            });
            return;
        }
        let installed = self.effective_installed_plugins();
        let mut missing = crate::plugin_fetch::missing_film_plugins(&film.game.plugins, &installed);
        if missing.is_empty() && film.game.plugins_missing {
            for p in &film.game.plugins {
                let encoded = mandrake_rec::mac_roman::encode(&p.name);
                if !crate::net::is_built_in_plugin_name(p.checksum as u32, &encoded)
                    && !mandrake_m3_in_m2::is_m3_virtual_url(&p.url)
                {
                    missing.push(crate::plugin_fetch::MissingPluginSpec::from_film_plugin(p));
                }
            }
        }
        if missing.is_empty() {
            self.plugin_fetch_state.modal = Some(crate::plugin_fetch::PluginFetchModal::Notice {
                message: crate::text::Text(
                    b"No downloadable Myth II plugins were listed for this recording.".to_vec(),
                ),
            });
            return;
        }
        self.begin_plugin_resolve(
            crate::plugin_fetch::PluginFetchSource::Film {
                row,
                path: film.path.clone(),
            },
            missing,
            true,
        );
    }

    pub(super) fn begin_plugin_resolve(
        &mut self,
        source: crate::plugin_fetch::PluginFetchSource,
        plugins: Vec<crate::plugin_fetch::MissingPluginSpec>,
        explicit: bool,
    ) {
        if plugins.is_empty() {
            return;
        }
        if !self.plugin_fetch_state.auto_fetch {
            if explicit {
                self.plugin_fetch_state.modal = Some(crate::plugin_fetch::PluginFetchModal::Notice {
                    message: crate::text::Text(
                        b"Automatic plugin lookup is disabled ([plugins] auto_fetch = false).\rEnable auto_fetch in mandrake.toml or pass --plugin-auto-fetch on.".to_vec(),
                    ),
                });
            }
            return;
        }
        if explicit {
            let message = crate::plugin_fetch::format_resolving_message(&plugins);
            self.plugin_fetch_state.modal =
                Some(crate::plugin_fetch::PluginFetchModal::Resolving {
                    source: source.clone(),
                    message,
                });
        }
        self.requests.push(Request::ResolveMissingPlugins {
            source,
            explicit,
            plugins,
        });
    }

    pub(super) fn plugin_fetch_act(&mut self, action: Action) {
        use crate::plugin_fetch::{PluginFetchModal, format_downloading_message};
        let Some(modal) = self.plugin_fetch_state.modal.take() else {
            return;
        };
        match (modal, action) {
            (PluginFetchModal::Confirm { source, items, .. }, Action::ConfirmPluginFetch) => {
                let first_name = items
                    .first()
                    .map(|i| i.plugin_name.clone())
                    .unwrap_or_default();
                let total_bytes: u64 = items
                    .iter()
                    .fold(0u64, |acc, i| acc.saturating_add(i.size_bytes));
                let message = format_downloading_message(&first_name, 0, total_bytes);
                self.plugin_fetch_state.modal = Some(PluginFetchModal::Downloading {
                    source: source.clone(),
                    plugin_name: crate::text::Text(mandrake_rec::mac_roman::encode(&first_name)),
                    done_bytes: 0,
                    total_bytes,
                    message,
                });
                self.requests
                    .push(Request::StartPluginFetch { source, items });
            }
            (
                PluginFetchModal::Confirm { .. } | PluginFetchModal::Resolving { .. },
                Action::CancelPluginFetch | Action::Cancel,
            ) => {}
            (PluginFetchModal::Downloading { .. }, Action::CancelPluginFetch | Action::Cancel) => {
                self.requests.push(Request::CancelPluginFetch);
            }
            (
                PluginFetchModal::Notice { .. },
                Action::DismissPluginFetchNotice | Action::Ok | Action::Cancel,
            ) => {}
            (modal, action) => {
                tracing::debug!(?action, "session: plugin fetch modal is open");
                self.plugin_fetch_state.modal = Some(modal);
            }
        }
    }

    pub(super) fn handle_plugin_fetch_event(
        &mut self,
        event: crate::plugin_fetch::PluginFetchEvent,
    ) {
        use crate::plugin_fetch::{
            PluginFetchEvent, PluginFetchModal, PluginFetchSource, format_confirm_message,
            format_downloading_message, format_error_message, format_unavailable_message,
        };
        match event {
            PluginFetchEvent::Resolved {
                source,
                explicit,
                items,
                unavailable,
                error,
            } => {
                if !items.is_empty() {
                    let message = format_confirm_message(&items, &unavailable);
                    self.plugin_fetch_state.modal = Some(PluginFetchModal::Confirm {
                        source,
                        items,
                        unavailable,
                        message,
                    });
                } else if source == PluginFetchSource::NetLobby
                    && self.try_fallback_server_download_for_lobby()
                {
                    self.plugin_fetch_state.modal = None;
                } else if explicit {
                    self.plugin_fetch_state.modal = Some(PluginFetchModal::Notice {
                        message: format_unavailable_message(&unavailable, error.as_deref()),
                    });
                } else if matches!(
                    self.plugin_fetch_state.modal,
                    Some(PluginFetchModal::Resolving { .. })
                ) {
                    self.plugin_fetch_state.modal = None;
                }
            }
            PluginFetchEvent::Progress {
                plugin_name,
                done_bytes,
                total_bytes,
            } => {
                if let Some(PluginFetchModal::Downloading { source, .. }) =
                    self.plugin_fetch_state.modal.take()
                {
                    let message = format_downloading_message(&plugin_name, done_bytes, total_bytes);
                    self.plugin_fetch_state.modal = Some(PluginFetchModal::Downloading {
                        source,
                        plugin_name: crate::text::Text(mandrake_rec::mac_roman::encode(
                            &plugin_name,
                        )),
                        done_bytes,
                        total_bytes,
                        message,
                    });
                }
            }
            PluginFetchEvent::Done {
                source,
                installed_plugins: _,
                error,
            } => {
                if let Some(err) = error {
                    if source == PluginFetchSource::NetLobby
                        && self.try_fallback_server_download_for_lobby()
                    {
                        self.plugin_fetch_state.modal = None;
                        return;
                    }
                    self.plugin_fetch_state.modal = Some(PluginFetchModal::Notice {
                        message: format_error_message(&err),
                    });
                    return;
                }
                self.plugin_fetch_state.modal = None;
                match source {
                    PluginFetchSource::Film { row, path } => {
                        if let Some((found_row, film)) = self
                            .films
                            .films
                            .iter()
                            .enumerate()
                            .find(|(_, f)| f.path == path)
                            .or_else(|| row.and_then(|r| self.films.films.get(r).map(|f| (r, f))))
                            .map(|(r, f)| (r, f.clone()))
                        {
                            if !film.game.plugins_missing {
                                self.film_row = Some(found_row);
                                self.play_film(&film);
                            } else {
                                self.plugin_fetch_state.pending_film_resume = Some(path);
                                self.requests.push(Request::ListFilms);
                            }
                        } else {
                            self.plugin_fetch_state.pending_film_resume = Some(path);
                            self.requests.push(Request::ListFilms);
                        }
                    }
                    PluginFetchSource::NetLobby => {
                        self.finish_net_lobby_fetch();
                    }
                    PluginFetchSource::MetaserverRoom { game_id } => {
                        let bridge = if let Some(ms) = &mut self.metaserver {
                            ms.join_game_after_plugin_fetch(self.game_kind, game_id)
                        } else {
                            crate::metaserver::SessionBridge::None
                        };
                        self.apply_metaserver_bridge(bridge);
                    }
                }
            }
        }
    }
}
