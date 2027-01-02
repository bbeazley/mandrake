use std::path::{Path, PathBuf};

use anyhow::bail;
use mandrake_net::game_kind::GameKind;
use mandrake_net::tfl::TflWireMode;

use super::{
    Config, DEFAULT_MYTH2_GAME_TYPE, DEFAULT_MYTH2_MAP, DEFAULT_MYTH2_MAX_PLAYERS,
    DEFAULT_MYTH2_TIME_LIMIT_MINUTES, DEFAULT_PORT, DEFAULT_SERVER_NAME, DEFAULT_TFL_DATA_WORDS,
    DiscoveryInputs, GameConfig, MISSING_MYTH2_DATA_HELP, ResolvedConfig, RoomsConfig,
    SERVER_TOML_NAME, ServerPluginsConfig, SpectatorConfig,
};

impl Config {
    pub fn default_myth2(data_dir: PathBuf, base_dir: &Path) -> Config {
        let os_cfg = mandrake_common::user_dirs::os_config_base();
        Self::default_myth2_with_os_config(data_dir, base_dir, os_cfg.as_deref())
    }

    pub(crate) fn default_myth2_with_os_config(
        data_dir: PathBuf,
        base_dir: &Path,
        os_config_base: Option<&Path>,
    ) -> Config {
        let (films_dir, work_dir) = if mandrake_common::user_dirs::dir_is_writable(base_dir) {
            (base_dir.join("films"), base_dir.join("work"))
        } else {
            let temp_root = std::env::temp_dir().join("mandrake-server");
            let films = os_config_base
                .filter(|cfg_base| {
                    cfg_base
                        .ancestors()
                        .find(|p| p.is_dir())
                        .is_some_and(mandrake_common::user_dirs::dir_is_writable)
                })
                .map(|cfg_base| {
                    cfg_base
                        .join(mandrake_common::user_dirs::APP_DIR)
                        .join("server")
                        .join("films")
                })
                .unwrap_or_else(|| temp_root.join("films"));
            (films, temp_root.join("work"))
        };

        Config {
            kind: GameKind::Myth2,
            tfl_wire: TflWireMode::Mandrake,
            tfl_plugin: None,
            tfl_data_words: DEFAULT_TFL_DATA_WORDS,
            tfl_data_words_explicit: false,
            data_dir,
            plugins_dir: None,
            port: DEFAULT_PORT,
            name: DEFAULT_SERVER_NAME.to_owned(),
            films_dir,
            work_dir,
            download_url: None,
            download_url_explicit: false,
            experimental_m3_maps: false,
            myth3_data: None,
            m3_maps_dir: base_dir.join(mandrake_m3_in_m2::M3_MAPS_SUBDIR),
            m3_assets_dir: base_dir.join(mandrake_m3_in_m2::M3_ASSETS_SUBDIR),
            bot_params: None,
            bot_policy: None,
            lobby_message: None,
            game: GameConfig {
                description_file: None,
                map: Some(DEFAULT_MYTH2_MAP),
                plugins: Vec::new(),
                game_type: Some(DEFAULT_MYTH2_GAME_TYPE),
                time_limit_minutes: Some(DEFAULT_MYTH2_TIME_LIMIT_MINUTES),
                planning_time_seconds: None,
                difficulty: None,
                max_players: Some(DEFAULT_MYTH2_MAX_PLAYERS),
                cooperative: None,
                unit_trading: None,
                veterans: None,
                password: String::new(),
                rotation: Vec::new(),
            },
            metaserver: None,
            control: None,
            rooms: RoomsConfig::default(),
            plugins: ServerPluginsConfig::default(),
            spectator: SpectatorConfig::default(),
        }
    }

    pub fn resolve_default() -> anyhow::Result<ResolvedConfig> {
        let cwd = std::env::current_dir().ok();
        let exe_dir = mandrake_common::data_dirs::portable_exe_dir();
        let os_config_base = mandrake_common::user_dirs::os_config_base();
        let home_dir = mandrake_common::user_dirs::home_dir();
        let env_myth2 = std::env::var_os("MYTH2_DATA_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let inputs = DiscoveryInputs {
            cwd: cwd.as_deref(),
            exe_dir: exe_dir.as_deref(),
            os_config_base: os_config_base.as_deref(),
            home_dir: home_dir.as_deref(),
            env_myth2_data_dir: env_myth2.as_deref(),
        };
        Self::resolve_default_with(&inputs, Self::is_complete_myth2_data_dir)
    }

    pub(crate) fn resolve_default_with(
        inputs: &DiscoveryInputs<'_>,
        is_valid_myth2_dir: impl Fn(&Path) -> bool,
    ) -> anyhow::Result<ResolvedConfig> {
        for dir in [inputs.cwd, inputs.exe_dir].into_iter().flatten() {
            let server_toml = dir.join(SERVER_TOML_NAME);
            if server_toml.is_file() {
                let config = Self::load(&server_toml)?;
                return Ok(ResolvedConfig::LoadedFile {
                    config,
                    path: server_toml,
                });
            }
        }

        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(env_dir) = inputs
            .env_myth2_data_dir
            .filter(|p| !p.as_os_str().is_empty())
        {
            candidates.push(env_dir.to_path_buf());
        }

        let conf_name = mandrake_common::user_dirs::DEFAULT_CONF_NAME;
        let mut conf_paths: Vec<PathBuf> = Vec::new();
        if let Some(cwd) = inputs.cwd {
            conf_paths.push(cwd.join(conf_name));
        }
        if let Some(exe_dir) = inputs.exe_dir {
            conf_paths.push(exe_dir.join(conf_name));
        }
        if let Some(os_base) = inputs.os_config_base {
            conf_paths.push(
                os_base
                    .join(mandrake_common::user_dirs::APP_DIR)
                    .join(conf_name),
            );
        }
        for conf_path in conf_paths {
            if let Ok(text) = std::fs::read_to_string(&conf_path) {
                let configured = mandrake_conf::toml_patch::read_game_paths(
                    &text,
                    conf_path.parent(),
                    inputs.home_dir,
                );
                if let Some(myth2_dir) = configured.myth2_data {
                    candidates.push(myth2_dir);
                }
            }
        }

        if let Some(exe_dir) = inputs.exe_dir {
            candidates.push(exe_dir.to_path_buf());
        }
        if let Some(cwd) = inputs.cwd {
            candidates.push(cwd.to_path_buf());
        }
        if let Some(exe_dir) = inputs.exe_dir {
            candidates.push(exe_dir.join("data"));
        }
        if let Some(cwd) = inputs.cwd {
            candidates.push(cwd.join("data"));
        }

        if let Some(data_dir) = candidates.into_iter().find(|dir| is_valid_myth2_dir(dir)) {
            let base_dir = inputs
                .exe_dir
                .or(inputs.cwd)
                .unwrap_or_else(|| Path::new("."));
            let config =
                Self::default_myth2_with_os_config(data_dir, base_dir, inputs.os_config_base);
            return Ok(ResolvedConfig::AutoDiscovered(config));
        }

        bail!("{MISSING_MYTH2_DATA_HELP}");
    }
}
