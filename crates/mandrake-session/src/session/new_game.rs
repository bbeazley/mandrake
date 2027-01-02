use mandrake_common::FourCC;

use crate::action::{Action, LevelStart, Request};
use crate::rules;
use crate::screen::{ForcedGameplay, NewGame, SoloGameplayOption};

use super::{GameSetup, OpenOverlay, Session, State, solo_flow};

pub(super) fn forced_gameplay_of_entry(flags: u32) -> Option<ForcedGameplay> {
    if flags & rules::ENTRY_FORCES_ANTI_CLUMP != 0 {
        Some(ForcedGameplay::AntiClump)
    } else if flags & rules::ENTRY_FORCES_TFL != 0 {
        Some(ForcedGameplay::Tfl)
    } else {
        None
    }
}

fn combine_plugins(campaign_plugins: &[String], active_tagsets: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(campaign_plugins.len() + active_tagsets.len());
    for plugin in campaign_plugins.iter().chain(active_tagsets.iter()) {
        if !out
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(plugin))
        {
            out.push(plugin.clone());
        }
    }
    out
}

pub(super) fn resolve_gameplay(
    forced: Option<ForcedGameplay>,
    selected: SoloGameplayOption,
) -> SoloGameplayOption {
    match forced {
        Some(ForcedGameplay::AntiClump) => SoloGameplayOption::AntiClump,
        Some(ForcedGameplay::Tfl) => SoloGameplayOption::Tfl,
        None => selected,
    }
}

impl Session {
    pub(super) fn new_game_act(&mut self, action: Action) {
        match (&mut self.state, action) {
            (
                State::NewGame(_) | State::Playing(Some(OpenOverlay::NewGame(_))),
                Action::ChooseCampaign {
                    index,
                    all_levels,
                    include_secret,
                },
            ) => self.choose_campaign(index, all_levels, include_secret),
            (
                State::NewGame(_) | State::Playing(Some(OpenOverlay::NewGame(_))),
                Action::ChooseLevel(mesh),
            ) => self.choose_level(mesh),
            (
                State::NewGame(new_game) | State::Playing(Some(OpenOverlay::NewGame(new_game))),
                Action::ChooseDifficulty(difficulty),
            ) => solo_flow::choose_difficulty(new_game, difficulty, "session"),
            (
                State::NewGame(new_game) | State::Playing(Some(OpenOverlay::NewGame(new_game))),
                Action::SetGameplayOption(option),
            ) => {
                if new_game.gameplay_options && new_game.forced_gameplay.is_none() {
                    new_game.selected_gameplay = option;
                }
            }
            (
                State::NewGame(_) | State::Playing(Some(OpenOverlay::NewGame(_))),
                Action::SetActiveTagsets(tagsets),
            ) => self.set_active_tagsets(tagsets),
            (State::NewGame(_), Action::StartLevel) => self.start_new_game(),
            (State::Playing(Some(OpenOverlay::NewGame(new_game))), Action::StartLevel)
                if new_game.level.is_some() =>
            {
                self.requests.push(Request::DropGame);
                self.start_new_game();
            }
            (State::NewGame(_), Action::Cancel) => {
                self.remember_new_game_choices();
                self.set_last_saved(None);
                self.state = State::MainMenu;
            }
            (State::Playing(overlay @ Some(OpenOverlay::NewGame(_))), Action::Cancel) => {
                let Some(OpenOverlay::NewGame(new_game)) = overlay.take() else {
                    unreachable!("matched above");
                };
                self.remember_choices_of(&new_game);
                self.set_last_saved(None);
                self.requests.push(Request::SetPaused(false));
            }
            (State::Playing(Some(OpenOverlay::NewGame(_))), action) => {
                tracing::debug!(?action, "session: New Game is open over the game");
            }
            (state, action) => {
                tracing::debug!(?action, screen = state.name(), "session: ignored");
            }
        }
    }

    pub(super) fn open_new_game(&mut self, all_levels: bool, include_secret: bool) {
        let new_game = self.new_game_dialog(all_levels, include_secret);
        self.state = State::NewGame(new_game);
    }

    pub(super) fn new_game_dialog(&self, all_levels: bool, include_secret: bool) -> NewGame {
        let campaign = self
            .progress
            .last_campaign
            .and_then(|checksum| {
                self.catalog
                    .campaigns
                    .iter()
                    .position(|c| c.checksum == checksum)
            })
            .unwrap_or(0);
        let mut new_game = NewGame {
            campaigns: self
                .catalog
                .campaigns
                .iter()
                .map(|c| c.name.clone())
                .collect(),
            campaign,
            difficulties: self.catalog.difficulties.clone(),
            difficulty: self.progress.difficulty,
            tagsets: !self.catalog.tagsets.is_empty(),
            available_tagsets: self.catalog.tagsets.clone(),
            active_tagsets: self.sanitized_tagsets(&self.active_tagsets),
            gameplay_options: true,
            ..NewGame::default()
        };
        self.fill_level_list(
            &mut new_game,
            self.progress.last_level,
            all_levels,
            include_secret,
        );
        new_game
    }

    pub(super) fn new_game_mut(&mut self) -> Option<&mut NewGame> {
        match &mut self.state {
            State::NewGame(new_game) | State::Playing(Some(OpenOverlay::NewGame(new_game))) => {
                Some(new_game)
            }
            _ => None,
        }
    }

    fn new_game_ref(&self) -> Option<&NewGame> {
        match &self.state {
            State::NewGame(new_game) | State::Playing(Some(OpenOverlay::NewGame(new_game))) => {
                Some(new_game)
            }
            _ => None,
        }
    }

    pub(super) fn fill_level_list(
        &self,
        new_game: &mut NewGame,
        current: Option<FourCC>,
        all_levels: bool,
        include_secret: bool,
    ) {
        let list = self
            .catalog
            .campaigns
            .get(new_game.campaign)
            .map(|campaign| {
                rules::level_list(
                    &campaign.entries,
                    &self.progress.visited,
                    current,
                    all_levels,
                    include_secret,
                )
            })
            .unwrap_or_default();
        new_game.levels = list.levels;
        self.set_chosen_level(new_game, list.selected);
    }

    fn set_chosen_level(&self, new_game: &mut NewGame, mesh: Option<FourCC>) {
        let campaign = self.catalog.campaigns.get(new_game.campaign);
        let level = mesh.and_then(|mesh| {
            campaign
                .and_then(|c| self.catalog.level_of_campaign(mesh, c.checksum))
                .or_else(|| self.catalog.level(mesh))
        });
        let entry = mesh.and_then(|mesh| campaign?.entries.iter().find(|e| e.mesh == mesh));
        new_game.level = mesh;
        new_game.can_start = mesh.is_some();
        new_game.description = level.map(|l| l.description.clone()).unwrap_or_default();
        new_game.preview = level.and_then(|l| l.preview);
        new_game.splash = level.and_then(|l| l.splash);
        let campaign_plugins = campaign.map(|c| c.plugins.as_slice()).unwrap_or(&[]);
        new_game.art_plugins = combine_plugins(campaign_plugins, &new_game.active_tagsets);
        new_game.forced_gameplay = entry.and_then(|e| forced_gameplay_of_entry(e.flags));
        new_game.tfl_conflict = campaign
            .filter(|c| c.checksum != -1)
            .map(|c| c.name.clone())
            .or_else(|| {
                new_game
                    .active_tagsets
                    .first()
                    .map(|name| crate::text::Text(mandrake_common::mac_roman::encode(name)))
            });
    }

    pub(super) fn sanitized_tagsets(&self, tagsets: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        for name in tagsets {
            let Some(canonical) = self
                .catalog
                .tagsets
                .iter()
                .find(|t| t.eq_ignore_ascii_case(name))
            else {
                continue;
            };
            if !out
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(canonical))
            {
                out.push(canonical.clone());
            }
        }
        out
    }

    fn set_active_tagsets(&mut self, tagsets: Vec<String>) {
        let valid = self.sanitized_tagsets(&tagsets);
        self.active_tagsets.clone_from(&valid);
        let Some(mut new_game) = self.new_game_mut().map(std::mem::take) else {
            return;
        };
        new_game.active_tagsets = valid;
        let mesh = new_game.level;
        self.set_chosen_level(&mut new_game, mesh);
        if let Some(shown) = self.new_game_mut() {
            *shown = new_game;
        }
    }

    fn choose_campaign(&mut self, index: usize, all_levels: bool, include_secret: bool) {
        if index >= self.catalog.campaigns.len() {
            tracing::debug!(index, "session: no such campaign");
            return;
        }
        let Some(mut new_game) = self.new_game_mut().map(std::mem::take) else {
            unreachable!("only called on New Game");
        };
        new_game.campaign = index;
        new_game.selected_gameplay = SoloGameplayOption::Default;
        let current = new_game.level.or(self.progress.last_level);
        self.fill_level_list(&mut new_game, current, all_levels, include_secret);
        if let Some(shown) = self.new_game_mut() {
            *shown = new_game;
        }
    }

    fn choose_level(&mut self, mesh: FourCC) {
        let Some(mut new_game) = self.new_game_mut().map(std::mem::take) else {
            unreachable!("only called on New Game");
        };
        if new_game
            .levels
            .iter()
            .any(|l| l.mesh == mesh && l.selectable)
        {
            self.set_chosen_level(&mut new_game, Some(mesh));
        } else {
            tracing::debug!(mesh = %mesh.as_str(), "session: this level can't be chosen");
        }
        if let Some(shown) = self.new_game_mut() {
            *shown = new_game;
        }
    }

    fn remember_new_game_choices(&mut self) {
        if let Some(new_game) = self.new_game_ref().cloned() {
            self.remember_choices_of(&new_game);
        }
    }

    fn remember_choices_of(&mut self, new_game: &NewGame) {
        let Some(mesh) = new_game.level else {
            return;
        };
        let campaign = self.catalog.campaigns.get(new_game.campaign);
        let (last_level, last_campaign, difficulty) = (
            Some(mesh),
            campaign.map(|c| c.checksum),
            new_game.difficulty,
        );
        if self.progress.last_level != last_level
            || self.progress.last_campaign != last_campaign
            || self.progress.difficulty != difficulty
        {
            self.progress.last_level = last_level;
            self.progress.last_campaign = last_campaign;
            self.progress.difficulty = difficulty;
            self.progress_changed = true;
        }
    }

    fn start_new_game(&mut self) {
        let Some(new_game) = self.new_game_ref() else {
            return;
        };
        let Some(mesh) = new_game.level else {
            tracing::debug!("session: no level to start");
            return;
        };
        let campaign = self.catalog.campaigns.get(new_game.campaign);
        let campaign_plugins = campaign.map(|c| c.plugins.as_slice()).unwrap_or(&[]);
        let plugins = combine_plugins(campaign_plugins, &new_game.active_tagsets);
        let selected_gameplay = new_game.selected_gameplay;
        let gameplay = new_game.effective_gameplay();
        self.game = GameSetup {
            mesh: Some(mesh),
            plugin_checksum: campaign.map_or(-1, |c| c.checksum),
            difficulty: new_game.difficulty,
            plugins,
            film: None,
            restore: false,
            start: LevelStart::NewGame,
            gameplay,
            selected_gameplay,
            net: None,
        };
        self.remember_new_game_choices();
        self.set_last_saved(None);
        self.veterans.clear();
        self.reset_rankings = true;
        self.enter_level();
    }

    pub(super) fn forced_gameplay_for(
        &self,
        plugin_checksum: i32,
        mesh: FourCC,
    ) -> Option<ForcedGameplay> {
        self.catalog
            .campaigns
            .iter()
            .filter(|c| c.checksum == plugin_checksum)
            .find_map(|c| c.entries.iter().find(|e| e.mesh == mesh))
            .and_then(|e| forced_gameplay_of_entry(e.flags))
    }
}
