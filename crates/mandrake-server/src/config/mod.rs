use std::collections::BTreeSet;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow, ensure};
use mandrake_common::game_options::{
    CARRY_VETERANS, COOPERATIVE, HOST_OBSERVER, UNIT_TRADING, VETERANS,
};
use mandrake_net::game_description::{FLAG_PASSWORD, GameDescription, PluginList};
use mandrake_net::game_kind::GameKind;
use mandrake_net::m3::M3_HOST_OBSERVER;
use mandrake_net::tfl::{DataChecksums, TflWireMode};

mod discovery;
mod parse;
mod plugins;
#[cfg(test)]
mod tests;

pub use mandrake_tag::tag_files::DEFAULT_TFL_DATA_WORDS;
pub(crate) use parse::parse_plugins_table;
pub(crate) use plugins::find_tfl_plugin;
pub use plugins::{resolve_m3_plugin_list, resolve_myth2_plugin_list};

pub const DEFAULT_PORT: u16 = 3453;
pub const DEFAULT_SERVER_NAME: &str = "Myth II Server";
pub const DEFAULT_MYTH2_MAP: [u8; 4] = *b"85gi";
pub const DEFAULT_MYTH2_GAME_TYPE: i16 = 0;
pub const DEFAULT_MYTH2_TIME_LIMIT_MINUTES: i32 = 10;
pub const DEFAULT_MYTH2_MAX_PLAYERS: i16 = 16;
pub const SERVER_TOML_NAME: &str = "server.toml";

pub(super) const MISSING_MYTH2_DATA_HELP: &str = "\
could not find a complete Myth II 1.8.5 installation (tags/ and required 1.8.5 patches in plugins/).

To start mandrake-server:
  1. Place mandrake-server inside your Myth II folder (the folder containing tags/), or configure your Myth II folder in mandrake-launcher; OR
  2. Copy server.example.toml to server.toml, set data_dir to your Myth II folder, and run mandrake-server (or pass mandrake-server path/to/server.toml).";

#[derive(Debug, Clone)]
pub enum ResolvedConfig {
    LoadedFile { config: Config, path: PathBuf },
    AutoDiscovered(Config),
}

pub(crate) struct DiscoveryInputs<'a> {
    pub cwd: Option<&'a Path>,
    pub exe_dir: Option<&'a Path>,
    pub os_config_base: Option<&'a Path>,
    pub home_dir: Option<&'a Path>,
    pub env_myth2_data_dir: Option<&'a Path>,
}
pub const DEFAULT_ROOMS_CONTROL_BIND: &str = "127.0.0.1:3452";
pub const DEFAULT_MAX_ROOMS: usize = 8;
pub const MAX_ALLOWED_ROOMS: usize = 64;
pub const DEFAULT_ROOM_PORT_START: u16 = 3453;
pub const DEFAULT_ROOM_PORT_END: u16 = 3460;
pub const DEFAULT_ROOM_IDLE_TIMEOUT_SECS: u64 = 120;
pub const DEFAULT_ROOM_EMPTY_REAP_SECS: u64 = 30;
pub const DEFAULT_ROOM_CREATE_RATE_LIMIT: u32 = 5;
pub const DEFAULT_SERVER_MAX_DOWNLOAD_MB: u64 = 512;
pub const MAX_SERVER_DOWNLOAD_MB: u64 = 4096;
pub const DEFAULT_SPECTATOR_PORT: u16 = mandrake_net::spectator::DEFAULT_SPECTATOR_PORT;
pub const DEFAULT_SPECTATOR_MAX_CLIENTS: usize = 32;
pub const MAX_ALLOWED_SPECTATORS: usize = 256;
pub const MAX_SPECTATOR_DELAY_SECONDS: u32 = 300;
pub(super) const TICKS_A_SECOND: i32 = 30;
pub(super) const TICKS_A_MINUTE: i32 = 1800;
pub(super) const MAX_PLANNING_TIME_SECONDS: i64 = 600;

pub(crate) struct TableKeys<'a> {
    table: &'a dyn toml_edit::TableLike,
    seen: BTreeSet<&'static str>,
}

impl<'a> TableKeys<'a> {
    pub(crate) fn new(table: &'a dyn toml_edit::TableLike) -> Self {
        Self {
            table,
            seen: BTreeSet::new(),
        }
    }

    pub(crate) fn get(&mut self, key: &'static str) -> Option<&'a toml_edit::Item> {
        self.seen.insert(key);
        self.table.get(key)
    }

    pub(crate) fn finish(self, prefix: &str) -> anyhow::Result<()> {
        for (key, _) in self.table.iter() {
            ensure!(
                self.seen.contains(key),
                if prefix.is_empty() {
                    format!("unknown key {key:?}")
                } else {
                    format!("unknown key {prefix} {key:?}")
                }
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub kind: GameKind,
    pub tfl_wire: TflWireMode,
    pub tfl_plugin: Option<String>,
    pub tfl_data_words: DataChecksums,
    pub(super) tfl_data_words_explicit: bool,
    pub data_dir: PathBuf,
    pub plugins_dir: Option<PathBuf>,
    pub port: u16,
    pub name: String,
    pub films_dir: PathBuf,
    pub work_dir: PathBuf,
    pub download_url: Option<String>,
    pub(super) download_url_explicit: bool,
    pub experimental_m3_maps: bool,
    pub myth3_data: Option<PathBuf>,
    pub m3_maps_dir: PathBuf,
    pub m3_assets_dir: PathBuf,
    pub bot_params: Option<PathBuf>,
    pub bot_policy: Option<PathBuf>,
    pub lobby_message: Option<String>,
    pub game: GameConfig,
    pub metaserver: Option<MetaserverHostConfig>,
    pub rooms: RoomsConfig,
    pub plugins: ServerPluginsConfig,
    pub spectator: SpectatorConfig,
    /// Where a controlling program connects (`[control] bind`), on this machine only.
    pub control: Option<SocketAddr>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct SpectatorConfig {
    pub enabled: bool,
    pub bind: SocketAddr,
    pub password: String,
    pub delay_seconds: u32,
    pub max_spectators: usize,
}

impl Default for SpectatorConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bind: SocketAddr::from((Ipv4Addr::UNSPECIFIED, DEFAULT_SPECTATOR_PORT)),
            password: String::new(),
            delay_seconds: 0,
            max_spectators: DEFAULT_SPECTATOR_MAX_CLIENTS,
        }
    }
}

impl SpectatorConfig {
    pub fn delay_ticks(&self) -> u32 {
        self.delay_seconds.saturating_mul(TICKS_A_SECOND as u32)
    }
}

impl fmt::Debug for SpectatorConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpectatorConfig")
            .field("enabled", &self.enabled)
            .field("bind", &self.bind)
            .field("password", &"<redacted>")
            .field("delay_seconds", &self.delay_seconds)
            .field("max_spectators", &self.max_spectators)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerPluginsConfig {
    pub allow_downloads: bool,
    pub allow_peer_uploads: bool,
    pub max_download_mb: u64,
    pub offered_plugins: Option<Vec<String>>,
}

impl Default for ServerPluginsConfig {
    fn default() -> Self {
        Self {
            allow_downloads: false,
            allow_peer_uploads: false,
            max_download_mb: DEFAULT_SERVER_MAX_DOWNLOAD_MB,
            offered_plugins: None,
        }
    }
}

impl ServerPluginsConfig {
    pub fn max_download_bytes(&self) -> u64 {
        self.max_download_mb << 20
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomsConfig {
    pub enabled: bool,
    pub max_rooms: usize,
    pub port_start: u16,
    pub port_end: u16,
    pub bind_addr: IpAddr,
    pub control_bind: String,
    pub allow_non_loopback_control: bool,
    pub idle_timeout_secs: u64,
    pub empty_reap_secs: u64,
    pub create_rate_limit_per_ip: u32,
    pub public_host: Option<String>,
}

impl Default for RoomsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_rooms: DEFAULT_MAX_ROOMS,
            port_start: DEFAULT_ROOM_PORT_START,
            port_end: DEFAULT_ROOM_PORT_END,
            bind_addr: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            control_bind: DEFAULT_ROOMS_CONTROL_BIND.to_owned(),
            allow_non_loopback_control: false,
            idle_timeout_secs: DEFAULT_ROOM_IDLE_TIMEOUT_SECS,
            empty_reap_secs: DEFAULT_ROOM_EMPTY_REAP_SECS,
            create_rate_limit_per_ip: DEFAULT_ROOM_CREATE_RATE_LIMIT,
            public_host: None,
        }
    }
}

impl RoomsConfig {
    pub fn pool_ports(&self) -> impl Iterator<Item = u16> {
        self.port_start..=self.port_end
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct MetaserverHostConfig {
    pub host: String,
    pub port: u16,
    pub login: String,
    pub password: String,
    pub room_id: i16,
    pub advertised_port: Option<u16>,
    pub allow_private_proxy_connect: bool,
}

impl fmt::Debug for MetaserverHostConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MetaserverHostConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("login", &self.login)
            .field("password", &"<redacted>")
            .field("room_id", &self.room_id)
            .field("advertised_port", &self.advertised_port)
            .field(
                "allow_private_proxy_connect",
                &self.allow_private_proxy_connect,
            )
            .finish()
    }
}

pub const DEFAULT_DOWNLOAD_URL: &str = "http://{host}:8080/plugins/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RotationEntry {
    pub map: [u8; 4],
    pub game_type: Option<i16>,
    pub time_limit_minutes: Option<i32>,
    pub plugins: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default)]
pub struct GameConfig {
    pub description_file: Option<PathBuf>,
    pub map: Option<[u8; 4]>,
    pub plugins: Vec<String>,
    pub game_type: Option<i16>,
    pub time_limit_minutes: Option<i32>,
    pub planning_time_seconds: Option<i32>,
    pub difficulty: Option<i16>,
    pub max_players: Option<i16>,
    pub cooperative: Option<bool>,
    pub unit_trading: Option<bool>,
    pub veterans: Option<bool>,
    pub password: String,
    pub rotation: Vec<RotationEntry>,
}

impl Config {
    pub fn load(path: &Path) -> anyhow::Result<Config> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("config {}", path.display()))?;
        let base = path.parent().unwrap_or_else(|| Path::new("."));
        Config::parse(&text, base)
    }

    pub fn is_complete_myth2_data_dir(dir: &Path) -> bool {
        mandrake_bot::data_dir::is_complete_myth2_data_dir(dir)
    }
    pub fn effective_download_url(&self) -> Option<&str> {
        let url = self.download_url.as_deref()?;
        if self.plugins.allow_downloads
            || (self.download_url_explicit
                && url != DEFAULT_DOWNLOAD_URL
                && !self.is_own_public_plugins_url(url))
        {
            Some(url)
        } else {
            None
        }
    }

    fn is_own_public_plugins_url(&self, url: &str) -> bool {
        let Some(host) = self.rooms.public_host.as_deref() else {
            return false;
        };
        url.eq_ignore_ascii_case(&format!("https://{host}/plugins/"))
            || url.eq_ignore_ascii_case(&format!("http://{host}/plugins/"))
            || url.eq_ignore_ascii_case(&format!("https://{host}/api/plugins/"))
            || url.eq_ignore_ascii_case(&format!("http://{host}/api/plugins/"))
    }

    pub fn resolve_tfl_plugin(
        &self,
    ) -> anyhow::Result<Option<mandrake_tag::tag_files::TflExternalPlugin>> {
        let Some(spec) = self.tfl_plugin.as_deref() else {
            return Ok(None);
        };
        let plugin = find_tfl_plugin(&self.data_dir, spec).ok_or_else(|| {
            anyhow!(
                "tfl_plugin {spec:?}: not found in {}/tags/plugins",
                self.data_dir.display()
            )
        })?;
        Ok(Some(plugin))
    }

    pub fn effective_plugins_dir(&self) -> PathBuf {
        self.plugins_dir
            .clone()
            .unwrap_or_else(|| self.data_dir.join("plugins"))
    }

    pub fn game_dir(&self) -> anyhow::Result<PathBuf> {
        let Some(plugins) = self
            .plugins_dir
            .as_ref()
            .filter(|_| matches!(self.kind, GameKind::Myth2 | GameKind::Myth3))
        else {
            return Ok(self.data_dir.clone());
        };
        if same(plugins, &self.data_dir.join("plugins")) {
            return Ok(self.data_dir.clone());
        }
        let dir = self.work_dir.join("game");
        if dir.exists() {
            std::fs::remove_dir_all(&dir).with_context(|| format!("{}", dir.display()))?;
        }
        std::fs::create_dir_all(&dir).with_context(|| format!("{}", dir.display()))?;
        let abs = |p: &Path| std::fs::canonicalize(p).with_context(|| format!("{}", p.display()));
        for e in std::fs::read_dir(&self.data_dir)
            .with_context(|| format!("data_dir {}", self.data_dir.display()))?
        {
            let e = e?;
            if e.file_name() != "plugins" {
                link(&abs(&e.path())?, &dir.join(e.file_name()))?;
            }
        }
        link(&abs(plugins)?, &dir.join("plugins"))?;
        Ok(dir)
    }

    pub fn description(&self) -> anyhow::Result<GameDescription> {
        let g = &self.game;
        let mut d = match &g.description_file {
            Some(path) => {
                let bytes = std::fs::read(path)
                    .with_context(|| format!("description_file {}", path.display()))?;
                let m = mandrake_net::wire::Message::decode(&bytes)
                    .map_err(|e| anyhow!("description_file {}: {e}", path.display()))?;
                GameDescription::from_body(&m.body)
                    .map_err(|e| anyhow!("description_file {}: {e}", path.display()))?
            }
            None if self.kind == GameKind::Tfl => {
                let plugin = self.resolve_tfl_plugin()?;
                let words = if self.tfl_data_words_explicit {
                    self.tfl_data_words
                } else {
                    mandrake_tag::tag_files::tfl_data_checksums(
                        &self.data_dir,
                        plugin.as_ref().map(|p| p.checksum),
                    )
                    .unwrap_or(self.tfl_data_words)
                };
                mandrake_session::net::tfl_host_description(
                    &mandrake_session::Text(self.name.as_bytes().to_vec()),
                    &mandrake_session::Text(g.password.as_bytes().to_vec()),
                    words,
                )
            }
            None if self.kind == GameKind::Myth3 => mandrake_session::net::m3_host_description(
                &mandrake_session::Text(self.name.as_bytes().to_vec()),
                &mandrake_session::Text(g.password.as_bytes().to_vec()),
                mandrake_session::m3::m3_dir_foundation_checksum(&self.data_dir),
                None,
                PluginList::default(),
            ),
            None => mandrake_session::net::host_description(
                &mandrake_session::Text(self.name.as_bytes().to_vec()),
                &mandrake_session::Text(g.password.as_bytes().to_vec()),
                0,
            ),
        };
        let kind_ok = if self.kind == GameKind::Tfl && d.parameters.version == 0 {
            true
        } else {
            GameKind::of(&d) == self.kind
        };
        ensure!(
            kind_ok,
            "description_file: a {:?} game on a {:?} server",
            GameKind::of(&d),
            self.kind
        );
        d.game_name = self.name.as_bytes().to_vec();
        let first_rotation = g.rotation.first();
        let use_first_rotation =
            first_rotation.is_some_and(|first| g.map.is_none() || g.map == Some(first.map));
        let effective_map = g.map.or_else(|| first_rotation.map(|r| r.map));
        let effective_game_type = if use_first_rotation {
            first_rotation.and_then(|r| r.game_type).or(g.game_type)
        } else {
            g.game_type
        };
        let effective_time_limit = if use_first_rotation {
            first_rotation
                .and_then(|r| r.time_limit_minutes)
                .or(g.time_limit_minutes)
        } else {
            g.time_limit_minutes
        };
        let effective_plugins: Option<&[String]> = if use_first_rotation {
            first_rotation
                .and_then(|r| r.plugins.as_deref())
                .or_else(|| (!g.plugins.is_empty()).then_some(g.plugins.as_slice()))
        } else if !g.plugins.is_empty() {
            Some(g.plugins.as_slice())
        } else {
            None
        };
        if let Some(mesh) = effective_map {
            d.parameters.mesh = mesh;
            if g.description_file.is_none()
                && effective_plugins.is_none()
                && self.kind == GameKind::Myth2
                && self.experimental_m3_maps
            {
                let sources = mandrake_m3_in_m2::discover_m3_assets_with_dirs(
                    Some(&self.m3_assets_dir),
                    Some(&self.m3_maps_dir),
                    self.myth3_data.as_deref(),
                );
                if let Ok(catalog) = mandrake_m3_in_m2::M3MapsetCatalog::build(sources) {
                    let target = mandrake_common::FourCC::new(mesh);
                    if let Some((mapset, map_entry)) = catalog
                        .mapsets
                        .iter()
                        .find_map(|ms| ms.maps.iter().find(|m| m.id == target).map(|m| (ms, m)))
                    {
                        d.map_name = mandrake_rec::mac_roman::encode(&map_entry.name);
                        let virtual_plugin =
                            mandrake_session::m3_in_m2::virtual_plugin_for_mapset(mapset);
                        d.plugins = PluginList::for_entry_point(
                            Some(mandrake_common::game_options::GAMEPLAY_1_8_5 as i16),
                            &[virtual_plugin],
                        );
                        d.parameters.plugin_count = d.plugins.0.len() as u16;
                    }
                }
            }
        }
        if let Some(plugin_names) = effective_plugins {
            match self.kind {
                GameKind::Myth2 => {
                    d.plugins =
                        resolve_myth2_plugin_list(&self.effective_plugins_dir(), plugin_names)?;
                    d.parameters.plugin_count = d.plugins.0.len() as u16;
                }
                GameKind::Tfl => {
                    let plugin = match plugin_names.first() {
                        Some(spec) => {
                            Some(find_tfl_plugin(&self.data_dir, spec).ok_or_else(|| {
                                anyhow!(
                                    "[game.rotation] plugin {spec:?}: not found in {}/tags/plugins",
                                    self.data_dir.display()
                                )
                            })?)
                        }
                        None => None,
                    };
                    let words = mandrake_tag::tag_files::tfl_data_checksums(
                        &self.data_dir,
                        plugin.as_ref().map(|p| p.checksum),
                    )
                    .unwrap_or_else(|_| {
                        [
                            self.tfl_data_words[0],
                            plugin.map_or(mandrake_tag::tag_files::TFL_NO_PLUGIN_CHECKSUM, |p| {
                                p.checksum
                            }),
                        ]
                    });
                    d.foundation_checksum = !words[0];
                    d.field_230 = words[1];
                }
                GameKind::Myth3 => {
                    d.plugins =
                        resolve_m3_plugin_list(&self.effective_plugins_dir(), plugin_names)?;
                    d.parameters.plugin_count = d.plugins.0.len() as u16;
                }
            }
        }
        if let Some(t) = effective_game_type {
            d.parameters.game_type = t;
        }
        if let Some(m) = effective_time_limit {
            d.parameters.time_limit = m
                .checked_mul(TICKS_A_MINUTE)
                .ok_or_else(|| anyhow!("[game] time_limit_minutes {m} overflows ticks"))?;
        }
        if let Some(s) = g.planning_time_seconds {
            d.parameters.planning_time = s * TICKS_A_SECOND;
        }
        if let Some(v) = g.difficulty {
            d.parameters.difficulty = v;
        }
        if let Some(v) = g.max_players {
            d.parameters.max_players = v;
        }
        match g.cooperative {
            Some(true) => d.parameters.options |= COOPERATIVE,
            Some(false) => d.parameters.options &= !COOPERATIVE,
            None => {}
        }
        match g.unit_trading {
            Some(true) => d.parameters.options |= UNIT_TRADING,
            Some(false) => d.parameters.options &= !UNIT_TRADING,
            None => {}
        }
        match g.veterans {
            Some(true) => d.parameters.options |= VETERANS,
            Some(false) => d.parameters.options &= !(VETERANS | CARRY_VETERANS),
            None => {}
        }
        match self.kind {
            GameKind::Myth2 => d.parameters.options |= HOST_OBSERVER,
            GameKind::Myth3 => d.parameters.options |= M3_HOST_OBSERVER,
            GameKind::Tfl => {}
        }
        if g.password.is_empty() {
            d.flags &= !FLAG_PASSWORD;
        } else {
            d.flags |= FLAG_PASSWORD;
        }
        ensure!(d.parameters.mesh != [0; 4], "[game]: no map");
        Ok(d)
    }
}

fn same(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

#[cfg(unix)]
fn link(from: &Path, to: &Path) -> anyhow::Result<()> {
    std::os::unix::fs::symlink(from, to)
        .with_context(|| format!("link {} -> {}", to.display(), from.display()))
}

#[cfg(not(unix))]
fn link(_from: &Path, _to: &Path) -> anyhow::Result<()> {
    anyhow::bail!("plugins_dir apart from data_dir needs symbolic links (Unix)")
}
