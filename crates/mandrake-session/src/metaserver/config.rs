use std::collections::BTreeMap;

use mandrake_net::metaserver::crypto::{decode_saved_password, encode_saved_password};
use mandrake_net::metaserver::wire::DEFAULT_LOGIN_PORT;

use crate::text::Text;

pub const DEFAULT_METASERVER_PLUGIN: &str = "bagrada metaserver";
pub const DEFAULT_METASERVER_HOST: &str = "meta.bagrada.net";
pub const DEFAULT_SERVER_LABEL: &str = "Default";
pub const BUDDY_ORDER_REFRESH_INTERVAL_MS: u64 = 60_000;
pub const STARTUP_JOIN_WAIT_MS: u64 = 3_000;

pub const SPECIAL_MAX_RANK: i16 = 800;

pub const ROOM_TYPE_UNRANKED: i16 = 0;
pub const ROOM_TYPE_RANKED: i16 = 1;
pub const ROOM_TYPE_TOURNAMENT: i16 = 2;

pub const ROOM_FLAG_LOCKED: u16 = 0x0004;

pub use mandrake_net::game_description::{
    FLAG_CLOSED as GAME_FLAG_CLOSED, FLAG_IN_PROGRESS as GAME_FLAG_IN_PROGRESS,
    FLAG_MIDGAME_ALLOWED as GAME_FLAG_MIDGAME_ALLOWED,
};

#[derive(Clone, PartialEq, Eq)]
pub struct MetaserverSettings {
    pub plugin: String,
    pub login: Text,
    pub encoded_password: Vec<u8>,
    pub save_password: bool,
    pub update_appearance: bool,
    pub last_room: Option<i16>,
    pub host_override: Option<String>,
    pub use_metaserver: bool,
}

impl std::fmt::Debug for MetaserverSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MetaserverSettings")
            .field("plugin", &self.plugin)
            .field("login", &self.login)
            .field("encoded_password", &"<REDACTED>")
            .field("save_password", &self.save_password)
            .field("update_appearance", &self.update_appearance)
            .field("last_room", &self.last_room)
            .field("host_override", &self.host_override)
            .field("use_metaserver", &self.use_metaserver)
            .finish()
    }
}

impl Default for MetaserverSettings {
    fn default() -> Self {
        Self {
            plugin: DEFAULT_METASERVER_PLUGIN.to_string(),
            login: Text::default(),
            encoded_password: Vec::new(),
            save_password: false,
            update_appearance: false,
            last_room: None,
            host_override: None,
            use_metaserver: true,
        }
    }
}

impl MetaserverSettings {
    pub fn set_password_plaintext(&mut self, password: &[u8]) {
        self.encoded_password = encode_saved_password(password);
    }

    pub fn password_plaintext(&self) -> Vec<u8> {
        decode_saved_password(&self.encoded_password)
    }

    pub fn clear_password(&mut self) {
        self.encoded_password.clear();
    }

    pub fn is_guest(&self) -> bool {
        self.login.0.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaserverPlugin {
    pub name: String,
    pub host: String,
    pub port: u16,
}

impl MetaserverPlugin {
    pub fn from_host_spec(name: impl Into<String>, host_spec: &str) -> Self {
        let (host, port) = parse_host_port(host_spec, DEFAULT_LOGIN_PORT);
        Self {
            name: name.into(),
            host,
            port,
        }
    }
}

pub fn parse_host_port(spec: &str, default_port: u16) -> (String, u16) {
    let trimmed = spec.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some((host, after)) = rest.split_once(']')
            && !host.is_empty()
        {
            if after.is_empty() {
                return (host.to_string(), default_port);
            }
            if let Some(port_str) = after.strip_prefix(':')
                && let Ok(port) = port_str.parse::<u16>()
                && port != 0
            {
                return (host.to_string(), port);
            }
        }
        return (trimmed.to_string(), default_port);
    }
    if let Some((host, port_str)) = trimmed.rsplit_once(':')
        && !host.contains(':')
        && let Ok(port) = port_str.parse::<u16>()
        && port != 0
    {
        return (host.to_string(), port);
    }
    (trimmed.to_string(), default_port)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaserverConfig {
    pub settings: MetaserverSettings,
    pub installed_plugins: Vec<MetaserverPlugin>,
    pub active_plugin: Option<String>,
    pub default_host: String,
    pub default_port: u16,
    pub room_names: BTreeMap<i16, Text>,
}

impl Default for MetaserverConfig {
    fn default() -> Self {
        Self {
            settings: MetaserverSettings::default(),
            installed_plugins: Vec::new(),
            active_plugin: Some(DEFAULT_METASERVER_PLUGIN.to_string()),
            default_host: String::new(),
            default_port: DEFAULT_LOGIN_PORT,
            room_names: BTreeMap::new(),
        }
    }
}

impl MetaserverConfig {
    pub fn active_endpoint(&self) -> (String, u16) {
        if let Some(ref override_spec) = self.settings.host_override {
            let trimmed = override_spec.trim();
            if !trimmed.is_empty() {
                return parse_host_port(trimmed, DEFAULT_LOGIN_PORT);
            }
        }
        if let Some(ref active) = self.active_plugin
            && let Some(plugin) = self
                .installed_plugins
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case(active))
                .filter(|p| !p.host.trim().is_empty())
        {
            return (plugin.host.clone(), plugin.port);
        }
        (self.default_host.clone(), self.default_port)
    }

    pub fn room_name(&self, room_id: i16) -> Text {
        self.room_names
            .get(&room_id)
            .cloned()
            .unwrap_or_else(|| Text(format!("Room {room_id}").into_bytes()))
    }
}
