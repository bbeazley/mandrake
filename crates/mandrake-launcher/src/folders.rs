use std::path::{Path, PathBuf};

use mandrake_tag::tfl::Game;

use crate::toml_patch::{
    ConfiguredGamePaths, Value, read_game_paths, remove_file_keys, set_file_values,
};
use crate::user_dirs::DEFAULT_CONF_NAME;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FolderValidation {
    Valid { label: &'static str },
    Unconfigured,
    Invalid { hint: String },
}

impl FolderValidation {
    pub fn is_valid(&self) -> bool {
        matches!(self, Self::Valid { .. })
    }
}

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
    match game {
        Game::Myth2 => {
            if picked.join("tags").join("small install").is_file()
                || Game::detect(picked) == Some(Game::Myth2)
            {
                return picked.to_path_buf();
            }
            if let Some(parent) = picked.parent()
                && (picked.join("small install").is_file()
                    || Game::detect(parent) == Some(Game::Myth2))
            {
                return parent.to_path_buf();
            }
            picked.to_path_buf()
        }
        Game::Tfl => {
            if Game::detect(picked) == Some(Game::Tfl) {
                return picked.to_path_buf();
            }
            if let Some(parent) = picked.parent()
                && Game::detect(parent) == Some(Game::Tfl)
            {
                return parent.to_path_buf();
            }
            picked.to_path_buf()
        }
        Game::Myth3 => {
            if Game::detect(picked) == Some(Game::Myth3)
                || picked.join("tags").join("small.tag").is_file()
            {
                return picked.to_path_buf();
            }
            if let Some(parent) = picked.parent()
                && (Game::detect(parent) == Some(Game::Myth3) || picked.join("small.tag").is_file())
            {
                return parent.to_path_buf();
            }
            picked.to_path_buf()
        }
    }
}

pub fn validate_game_dir(game: Game, dir: Option<&Path>) -> FolderValidation {
    let Some(dir) = dir.filter(|p| !p.as_os_str().is_empty()) else {
        return FolderValidation::Unconfigured;
    };
    if !dir.is_dir() {
        return FolderValidation::Invalid {
            hint: "Folder does not exist".to_owned(),
        };
    }
    let tags_dir = dir.join("tags");
    if !tags_dir.is_dir() {
        return FolderValidation::Invalid {
            hint: "Missing tags/ folder".to_owned(),
        };
    }
    match game {
        Game::Myth2 => {
            let small_install = tags_dir.join("small install");
            if small_install.is_file() {
                FolderValidation::Valid {
                    label: "Valid Myth II data",
                }
            } else {
                FolderValidation::Invalid {
                    hint: "Missing tags/small install".to_owned(),
                }
            }
        }
        Game::Tfl => {
            if Game::detect(dir) == Some(Game::Tfl) {
                FolderValidation::Valid {
                    label: "Valid TFL data",
                }
            } else {
                FolderValidation::Invalid {
                    hint: "Missing TFL tag archives (tags/*.gor)".to_owned(),
                }
            }
        }
        Game::Myth3 => {
            if Game::detect(dir) == Some(Game::Myth3) {
                FolderValidation::Valid {
                    label: "Valid Myth III data",
                }
            } else if tags_dir.join("small.tag").is_file() {
                FolderValidation::Invalid {
                    hint: "tags/small.tag is not a valid Myth III tag archive".to_owned(),
                }
            } else {
                FolderValidation::Invalid {
                    hint: "Missing tags/small.tag".to_owned(),
                }
            }
        }
    }
}

pub fn auto_detect_game_dir(game: Game) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    match game {
        Game::Myth2 => {
            candidates.push(mandrake_common::data_dirs::myth2_dir());
            if let Some(home) = crate::user_dirs::home_dir() {
                candidates.push(home.join("Myth II"));
                candidates.push(home.join("Games").join("Myth II"));
            }
        }
        Game::Tfl => {
            candidates.push(mandrake_common::data_dirs::tfl_dir());
            if let Some(home) = crate::user_dirs::home_dir() {
                candidates.push(home.join("Myth_TFL"));
                candidates.push(home.join("Games").join("Myth_TFL"));
            }
        }
        Game::Myth3 => {
            candidates.push(mandrake_common::data_dirs::myth3_dir());
            if let Some(home) = crate::user_dirs::home_dir() {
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

#[derive(Clone, Debug, Default)]
pub struct GlobalGameFolders {
    pub configured: ConfiguredGamePaths,
    pub detected_myth2: Option<PathBuf>,
    pub detected_tfl: Option<PathBuf>,
    pub detected_myth3: Option<PathBuf>,
}

impl GlobalGameFolders {
    pub fn load(config_dir: &Path) -> Self {
        let base_conf = config_dir.join(DEFAULT_CONF_NAME);
        let configured = std::fs::read_to_string(&base_conf)
            .map(|text| read_game_paths(&text, Some(config_dir)))
            .unwrap_or_default();
        let mut folders = Self {
            configured,
            detected_myth2: None,
            detected_tfl: None,
            detected_myth3: None,
        };
        folders.refresh_auto_detect();
        folders
    }

    pub fn refresh_auto_detect(&mut self) {
        self.detected_myth2 = auto_detect_game_dir(Game::Myth2);
        self.detected_tfl = auto_detect_game_dir(Game::Tfl);
        self.detected_myth3 = auto_detect_game_dir(Game::Myth3);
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

    pub fn validation(&self, game: Game) -> FolderValidation {
        validate_game_dir(game, self.effective_dir(game))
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
