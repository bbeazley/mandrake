use std::path::{Path, PathBuf};

use mandrake_common::user_dirs::{DEFAULT_CONF_NAME, home_dir};
use mandrake_conf::toml_patch::{
    ConfiguredGamePaths, Value, read_game_paths, remove_file_keys, set_file_values,
};
use mandrake_tag::tfl::Game;
pub use mandrake_tag::tfl::game::FolderValidation;

pub fn game_label(game: Game) -> &'static str {
    match game {
        Game::Myth2 => "Myth II: Soulblighter",
        Game::Tfl => "Myth: The Fallen Lords",
        Game::Myth3 => "Myth III: The Wolf Age",
    }
}

pub fn game_short_label(game: Game) -> &'static str {
    match game {
        Game::Myth2 => "Myth II",
        Game::Tfl => "The Fallen Lords",
        Game::Myth3 => "Myth III",
    }
}

pub fn game_conf_key(game: Game) -> &'static str {
    match game {
        Game::Myth2 => "myth2_data",
        Game::Tfl => "tfl_data",
        Game::Myth3 => "myth3_data",
    }
}

pub fn game_cli_name(game: Game) -> &'static str {
    match game {
        Game::Myth2 => "soulblighter",
        Game::Tfl => "tfl",
        Game::Myth3 => "myth3",
    }
}

pub fn normalize_game_dir(game: Game, picked: &Path) -> PathBuf {
    game.normalize_game_dir(picked)
}

pub fn validate_game_dir(game: Game, dir: Option<&Path>) -> FolderValidation {
    game.validate_game_dir(dir)
}

pub fn auto_detect_game_dir(game: Game) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    match game {
        Game::Myth2 => {
            candidates.push(mandrake_common::data_dirs::myth2_dir());
            if let Some(home) = home_dir() {
                candidates.push(home.join("Myth II"));
                candidates.push(home.join("Games").join("Myth II"));
            }
        }
        Game::Tfl => {
            candidates.push(mandrake_common::data_dirs::tfl_dir());
            if let Some(home) = home_dir() {
                candidates.push(home.join("Myth_TFL"));
                candidates.push(home.join("Games").join("Myth_TFL"));
            }
        }
        Game::Myth3 => {
            candidates.push(mandrake_common::data_dirs::myth3_dir());
            if let Some(home) = home_dir() {
                candidates.push(home.join("Myth III - The Wolf Age"));
                candidates.push(home.join("Games").join("Myth III - The Wolf Age"));
            }
        }
    }
    for dir in candidates {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let abs = if dir.is_relative() {
            std::env::current_dir().map_or(dir.clone(), |cwd| cwd.join(&dir))
        } else {
            dir
        };
        if validate_game_dir(game, Some(&abs)).is_valid() {
            return Some(abs);
        }
    }
    None
}

#[derive(Clone, Debug)]
pub struct GlobalGameFolders {
    pub configured: ConfiguredGamePaths,
    pub detected_myth2: Option<PathBuf>,
    pub detected_tfl: Option<PathBuf>,
    pub detected_myth3: Option<PathBuf>,
    cached_validations: [FolderValidation; 3],
}

impl Default for GlobalGameFolders {
    fn default() -> Self {
        Self {
            configured: ConfiguredGamePaths::default(),
            detected_myth2: None,
            detected_tfl: None,
            detected_myth3: None,
            cached_validations: [
                FolderValidation::Unconfigured,
                FolderValidation::Unconfigured,
                FolderValidation::Unconfigured,
            ],
        }
    }
}

impl GlobalGameFolders {
    fn game_index(game: Game) -> usize {
        match game {
            Game::Myth2 => 0,
            Game::Tfl => 1,
            Game::Myth3 => 2,
        }
    }

    pub fn load(config_dir: &Path) -> Self {
        let base_conf = config_dir.join(DEFAULT_CONF_NAME);
        let home = home_dir();
        let configured = std::fs::read_to_string(&base_conf)
            .map(|text| read_game_paths(&text, Some(config_dir), home.as_deref()))
            .unwrap_or_default();
        let mut folders = Self {
            configured,
            ..Self::default()
        };
        folders.refresh_auto_detect();
        folders
    }

    pub fn refresh_auto_detect(&mut self) {
        self.detected_myth2 = auto_detect_game_dir(Game::Myth2);
        self.detected_tfl = auto_detect_game_dir(Game::Tfl);
        self.detected_myth3 = auto_detect_game_dir(Game::Myth3);
        self.refresh_validations();
    }

    pub fn refresh_validation(&mut self, game: Game) {
        self.cached_validations[Self::game_index(game)] =
            validate_game_dir(game, self.effective_dir(game));
    }

    pub fn refresh_validations(&mut self) {
        for game in [Game::Myth2, Game::Tfl, Game::Myth3] {
            self.refresh_validation(game);
        }
    }

    pub fn configured_dir(&self, game: Game) -> Option<&Path> {
        match game {
            Game::Myth2 => self.configured.myth2_data.as_deref(),
            Game::Tfl => self.configured.tfl_data.as_deref(),
            Game::Myth3 => self.configured.myth3_data.as_deref(),
        }
    }

    pub fn detected_dir(&self, game: Game) -> Option<&Path> {
        match game {
            Game::Myth2 => self.detected_myth2.as_deref(),
            Game::Tfl => self.detected_tfl.as_deref(),
            Game::Myth3 => self.detected_myth3.as_deref(),
        }
    }

    pub fn effective_dir(&self, game: Game) -> Option<&Path> {
        self.configured_dir(game)
            .or_else(|| self.detected_dir(game))
    }

    pub fn is_auto_detected(&self, game: Game) -> bool {
        self.configured_dir(game).is_none() && self.detected_dir(game).is_some()
    }

    pub fn validation(&self, game: Game) -> &FolderValidation {
        &self.cached_validations[Self::game_index(game)]
    }

    pub fn set_dir(
        &mut self,
        config_dir: &Path,
        game: Game,
        picked: &Path,
    ) -> Result<PathBuf, String> {
        let normalized = normalize_game_dir(game, picked);
        let base_conf = config_dir.join(DEFAULT_CONF_NAME);
        let value = Value::Str(normalized.to_string_lossy().into_owned());
        set_file_values(&base_conf, &["game"], &[(game_conf_key(game), value)])?;
        match game {
            Game::Myth2 => self.configured.myth2_data = Some(normalized.clone()),
            Game::Tfl => self.configured.tfl_data = Some(normalized.clone()),
            Game::Myth3 => self.configured.myth3_data = Some(normalized.clone()),
        }
        self.refresh_validation(game);
        Ok(normalized)
    }

    pub fn clear_dir(&mut self, config_dir: &Path, game: Game) -> Result<(), String> {
        let base_conf = config_dir.join(DEFAULT_CONF_NAME);
        remove_file_keys(&base_conf, &["game"], &[game_conf_key(game)])?;
        match game {
            Game::Myth2 => self.configured.myth2_data = None,
            Game::Tfl => self.configured.tfl_data = None,
            Game::Myth3 => self.configured.myth3_data = None,
        }
        self.refresh_auto_detect();
        Ok(())
    }
}
