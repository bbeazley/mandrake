use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;

use anyhow::{anyhow, bail, ensure};
use mandrake_net::game_description::MAX_PLUGINS;
use mandrake_net::game_kind::GameKind;
use mandrake_net::metaserver::wire::DEFAULT_LOGIN_PORT;
use mandrake_net::tfl::TflWireMode;

use super::{
    Config, DEFAULT_DOWNLOAD_URL, DEFAULT_MAX_ROOMS, DEFAULT_PORT, DEFAULT_ROOM_CREATE_RATE_LIMIT,
    DEFAULT_ROOM_EMPTY_REAP_SECS, DEFAULT_ROOM_IDLE_TIMEOUT_SECS, DEFAULT_ROOM_PORT_END,
    DEFAULT_ROOM_PORT_START, DEFAULT_ROOMS_CONTROL_BIND, DEFAULT_SERVER_MAX_DOWNLOAD_MB,
    DEFAULT_SPECTATOR_MAX_CLIENTS, DEFAULT_SPECTATOR_PORT, DEFAULT_TFL_DATA_WORDS, GameConfig,
    MAX_ALLOWED_ROOMS, MAX_ALLOWED_SPECTATORS, MAX_PLANNING_TIME_SECONDS, MAX_SERVER_DOWNLOAD_MB,
    MAX_SPECTATOR_DELAY_SECONDS, MetaserverHostConfig, RoomsConfig, RotationEntry,
    ServerPluginsConfig, SpectatorConfig, TableKeys, find_tfl_plugin,
};

#[derive(Default)]
pub(crate) struct ParsedPluginsTable {
    pub allow_downloads: Option<bool>,
    pub allow_peer_uploads: Option<bool>,
    pub max_download_mb: Option<u64>,
    pub offered_plugins: Option<Vec<String>>,
}

pub(crate) fn parse_plugins_table(
    t: &dyn toml_edit::TableLike,
    allow_peer_uploads_key: bool,
) -> anyhow::Result<ParsedPluginsTable> {
    let mut keys = TableKeys::new(t);
    let allow_downloads = match keys.get("allow_downloads") {
        None => None,
        Some(item) => Some(
            item.as_bool()
                .ok_or_else(|| anyhow!("[plugins] allow_downloads: not true or false"))?,
        ),
    };
    let allow_peer_uploads = if allow_peer_uploads_key {
        match keys.get("allow_peer_uploads") {
            None => None,
            Some(item) => Some(
                item.as_bool()
                    .ok_or_else(|| anyhow!("[plugins] allow_peer_uploads: not true or false"))?,
            ),
        }
    } else {
        None
    };
    let max_download_mb = match integer(keys.get("max_download_mb"), "[plugins] max_download_mb")? {
        None => None,
        Some(mb) => {
            ensure!(
                (1..=MAX_SERVER_DOWNLOAD_MB as i64).contains(&mb),
                "[plugins] max_download_mb {mb}: must be 1..={MAX_SERVER_DOWNLOAD_MB}"
            );
            Some(mb as u64)
        }
    };
    let offered_plugins = match keys.get("offered_plugins") {
        None => None,
        Some(item) => {
            let arr = item
                .as_array()
                .ok_or_else(|| anyhow!("[plugins] offered_plugins: not an array"))?;
            let mut names = Vec::with_capacity(arr.len());
            for v in arr.iter() {
                let raw = v
                    .as_str()
                    .ok_or_else(|| anyhow!("[plugins] offered_plugins: not a string"))?;
                ensure!(
                    !raw.bytes().any(|b| b < 0x20 || b == 0x7f),
                    "[plugins] offered_plugins {raw:?}: contains control characters"
                );
                let clean = mandrake_common::plugin_registry::sanitize_peer_plugin_filename(raw)
                    .map_err(|e| anyhow!("[plugins] offered_plugins {raw:?}: {e}"))?;
                names.push(clean);
            }
            Some(names)
        }
    };
    keys.finish("[plugins]")?;
    Ok(ParsedPluginsTable {
        allow_downloads,
        allow_peer_uploads,
        max_download_mb,
        offered_plugins,
    })
}

impl ServerPluginsConfig {
    fn parse(t: &dyn toml_edit::TableLike) -> anyhow::Result<Self> {
        let parsed = parse_plugins_table(t, true)?;
        Ok(Self {
            allow_downloads: parsed.allow_downloads.unwrap_or(false),
            allow_peer_uploads: parsed.allow_peer_uploads.unwrap_or(false),
            max_download_mb: parsed
                .max_download_mb
                .unwrap_or(DEFAULT_SERVER_MAX_DOWNLOAD_MB),
            offered_plugins: parsed.offered_plugins,
        })
    }
}

impl SpectatorConfig {
    fn parse(t: &dyn toml_edit::TableLike) -> anyhow::Result<Self> {
        let mut keys = TableKeys::new(t);
        let enabled = match keys.get("enabled") {
            None => false,
            Some(item) => item
                .as_bool()
                .ok_or_else(|| anyhow!("[spectator] enabled: not true or false"))?,
        };
        let bind = match string(keys.get("bind"), "[spectator] bind")? {
            None => SocketAddr::from((Ipv4Addr::UNSPECIFIED, DEFAULT_SPECTATOR_PORT)),
            Some(raw) => raw
                .trim()
                .parse::<SocketAddr>()
                .map_err(|e| anyhow!("[spectator] bind {raw:?}: {e}"))?,
        };
        let password = string(keys.get("password"), "[spectator] password")?.unwrap_or_default();
        ensure!(
            password.len() <= mandrake_net::spectator::MAX_PASSWORD_LEN,
            "[spectator] password length {} exceeds maximum {}",
            password.len(),
            mandrake_net::spectator::MAX_PASSWORD_LEN
        );
        let delay_seconds = match integer(keys.get("delay_seconds"), "[spectator] delay_seconds")? {
            None => 0,
            Some(s) => {
                ensure!(
                    (0..=i64::from(MAX_SPECTATOR_DELAY_SECONDS)).contains(&s),
                    "[spectator] delay_seconds {s}: must be 0..={MAX_SPECTATOR_DELAY_SECONDS}"
                );
                s as u32
            }
        };
        let max_spectators =
            match integer(keys.get("max_spectators"), "[spectator] max_spectators")? {
                None => DEFAULT_SPECTATOR_MAX_CLIENTS,
                Some(n) => {
                    ensure!(
                        (1..=MAX_ALLOWED_SPECTATORS as i64).contains(&n),
                        "[spectator] max_spectators {n}: must be 1..={MAX_ALLOWED_SPECTATORS}"
                    );
                    n as usize
                }
            };
        keys.finish("[spectator]")?;
        Ok(Self {
            enabled,
            bind,
            password,
            delay_seconds,
            max_spectators,
        })
    }
}

impl RoomsConfig {
    fn parse(t: &dyn toml_edit::TableLike) -> anyhow::Result<Self> {
        let mut keys = TableKeys::new(t);
        let enabled = match keys.get("enabled") {
            None => false,
            Some(item) => item
                .as_bool()
                .ok_or_else(|| anyhow!("[rooms] enabled: not true or false"))?,
        };
        let max_rooms = match integer(keys.get("max_rooms"), "[rooms] max_rooms")? {
            None => DEFAULT_MAX_ROOMS,
            Some(n) => {
                ensure!(n >= 1, "[rooms] max_rooms {n}: must be at least 1");
                let clamped = (n as usize).clamp(1, MAX_ALLOWED_ROOMS);
                if n as usize > MAX_ALLOWED_ROOMS {
                    tracing::warn!(
                        "[rooms] max_rooms {n} exceeds {MAX_ALLOWED_ROOMS}; clamping to {clamped}"
                    );
                }
                clamped
            }
        };
        let port_start = match integer(keys.get("port_start"), "[rooms] port_start")? {
            None => DEFAULT_ROOM_PORT_START,
            Some(p) => {
                let port = u16::try_from(p).map_err(|_| anyhow!("[rooms] port_start {p}"))?;
                ensure!(port > 0, "[rooms] port_start must be non-zero");
                port
            }
        };
        let port_end = match integer(keys.get("port_end"), "[rooms] port_end")? {
            None => DEFAULT_ROOM_PORT_END,
            Some(p) => {
                let port = u16::try_from(p).map_err(|_| anyhow!("[rooms] port_end {p}"))?;
                ensure!(port > 0, "[rooms] port_end must be non-zero");
                port
            }
        };
        let bind_addr = match string(keys.get("bind_addr"), "[rooms] bind_addr")? {
            None => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            Some(raw) => raw
                .trim()
                .parse::<IpAddr>()
                .map_err(|e| anyhow!("[rooms] bind_addr {raw:?}: {e}"))?,
        };
        let allow_non_loopback_control = match keys.get("allow_non_loopback_control") {
            None => false,
            Some(item) => item
                .as_bool()
                .ok_or_else(|| anyhow!("[rooms] allow_non_loopback_control: not true or false"))?,
        };
        let control_bind = string(keys.get("control_bind"), "[rooms] control_bind")?
            .unwrap_or_else(|| DEFAULT_ROOMS_CONTROL_BIND.to_owned());
        let idle_timeout_secs =
            match integer(keys.get("idle_timeout_secs"), "[rooms] idle_timeout_secs")? {
                None => DEFAULT_ROOM_IDLE_TIMEOUT_SECS,
                Some(s) => u64::try_from(s)
                    .map_err(|_| anyhow!("[rooms] idle_timeout_secs {s}: must be non-negative"))?,
            };
        let empty_reap_secs = match integer(keys.get("empty_reap_secs"), "[rooms] empty_reap_secs")?
        {
            None => DEFAULT_ROOM_EMPTY_REAP_SECS,
            Some(s) => u64::try_from(s)
                .map_err(|_| anyhow!("[rooms] empty_reap_secs {s}: must be non-negative"))?,
        };
        let create_rate_limit_per_ip = match integer(
            keys.get("create_rate_limit_per_ip"),
            "[rooms] create_rate_limit_per_ip",
        )? {
            None => DEFAULT_ROOM_CREATE_RATE_LIMIT,
            Some(limit) => {
                let v = u32::try_from(limit)
                    .map_err(|_| anyhow!("[rooms] create_rate_limit_per_ip {limit}"))?;
                ensure!(
                    v >= 1,
                    "[rooms] create_rate_limit_per_ip must be at least 1"
                );
                v
            }
        };
        let public_host = match string(keys.get("public_host"), "[rooms] public_host")? {
            None => None,
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    let (host, port) =
                        mandrake_common::invite_url::parse_host_and_optional_port(trimmed)
                            .map_err(|e| anyhow!("[rooms] public_host {raw:?}: {e}"))?;
                    Some(mandrake_common::invite_url::format_authority(&host, port))
                }
            }
        };
        keys.finish("[rooms]")?;
        if enabled {
            ensure!(
                port_end >= port_start,
                "[rooms] port_end ({port_end}) must be >= port_start ({port_start})"
            );
            let pool_size = usize::from(port_end - port_start) + 1;
            ensure!(
                pool_size >= max_rooms,
                "[rooms] port range {port_start}..={port_end} ({pool_size} ports) is smaller than max_rooms ({max_rooms})"
            );
            let control_addr: SocketAddr = control_bind
                .parse()
                .map_err(|e| anyhow!("[rooms] control_bind {control_bind:?}: {e}"))?;
            ensure!(
                control_addr.ip().is_loopback() || allow_non_loopback_control,
                "[rooms] control_bind {control_bind:?} must be loopback (set allow_non_loopback_control = true only if explicitly required)"
            );
            if !control_addr.ip().is_loopback() {
                tracing::warn!(
                    "[rooms] control_bind {control_bind:?} is non-loopback; keep it unreachable from the public internet"
                );
            }
        }
        Ok(Self {
            enabled,
            max_rooms,
            port_start,
            port_end,
            bind_addr,
            control_bind,
            allow_non_loopback_control,
            idle_timeout_secs,
            empty_reap_secs,
            create_rate_limit_per_ip,
            public_host,
        })
    }
}

impl Config {
    pub fn parse(text: &str, base: &Path) -> anyhow::Result<Config> {
        let doc = toml_edit::Document::parse(text.to_string()).map_err(|e| anyhow!("{e}"))?;
        let mut root = TableKeys::new(doc.as_table());
        let data_dir = string(root.get("data_dir"), "data_dir")?
            .map(|s| base.join(s))
            .ok_or_else(|| anyhow!("no data_dir"))?;
        let game_kind_raw = string(root.get("game_kind"), "game_kind")?;
        let game_item = root.get("game");
        let (kind, game, has_game_plugins) = match (game_kind_raw.as_deref(), game_item) {
            (Some(_), Some(item)) if item.is_str() => {
                bail!("game and game_kind cannot both be set as strings")
            }
            (None, Some(item)) if item.is_str() => {
                let raw = item.as_str().expect("checked is_str");
                (parse_game_kind(raw)?, GameConfig::default(), false)
            }
            (raw, item) => {
                let kind = match raw {
                    None => GameKind::Myth2,
                    Some(s) => parse_game_kind(s)?,
                };
                let (game, has_plugins) = match item {
                    None => (GameConfig::default(), false),
                    Some(item) => {
                        let t = item
                            .as_table_like()
                            .ok_or_else(|| anyhow!("[game] is not a table"))?;
                        GameConfig::parse(t, base)?
                    }
                };
                (kind, game, has_plugins)
            }
        };
        ensure!(
            kind == GameKind::Myth2 || !has_game_plugins,
            "[game] plugins is only supported for Myth II (game_kind = \"myth2\")"
        );
        ensure!(
            kind != GameKind::Tfl
                || game
                    .rotation
                    .iter()
                    .all(|r| r.plugins.as_ref().is_none_or(|p| p.len() <= 1)),
            "[game.rotation] plugins on a TFL server takes at most 1 external plugin"
        );
        let tfl_wire_raw = string(root.get("tfl_wire"), "tfl_wire")?;
        let has_tfl_wire = tfl_wire_raw.is_some();
        let tfl_wire = match tfl_wire_raw.as_deref() {
            None | Some("mandrake") => TflWireMode::Mandrake,
            Some("1.5") => TflWireMode::Stock15,
            Some(other) => bail!("tfl_wire {other:?}: \"mandrake\" or \"1.5\""),
        };
        ensure!(
            kind == GameKind::Tfl || !has_tfl_wire,
            "tfl_wire is a TFL instance's (game_kind = \"tfl\")"
        );
        let tfl_plugin = string(root.get("tfl_plugin"), "tfl_plugin")?;
        ensure!(
            kind == GameKind::Tfl || tfl_plugin.is_none(),
            "tfl_plugin is a TFL instance's (game_kind = \"tfl\")"
        );
        let tfl_words_item = root.get("tfl_data_words");
        let has_tfl_words = tfl_words_item.is_some();
        let tfl_data_words = match tfl_words_item {
            None if kind == GameKind::Tfl => {
                let active_plugin_checksum = tfl_plugin
                    .as_deref()
                    .and_then(|spec| find_tfl_plugin(&data_dir, spec))
                    .map(|p| p.checksum);
                mandrake_tag::tag_files::tfl_data_checksums(&data_dir, active_plugin_checksum)
                    .unwrap_or(DEFAULT_TFL_DATA_WORDS)
            }
            None => DEFAULT_TFL_DATA_WORDS,
            Some(item) => {
                let words: Vec<u32> = item
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_integer().and_then(|v| u32::try_from(v).ok()))
                            .collect()
                    })
                    .unwrap_or_default();
                ensure!(
                    words.len() == 2,
                    "tfl_data_words: two 32-bit words, the install's first and second data checksums"
                );
                [words[0], words[1]]
            }
        };
        ensure!(
            kind == GameKind::Tfl || !has_tfl_words,
            "tfl_data_words is a TFL instance's (game_kind = \"tfl\")"
        );
        let port = match integer(root.get("port"), "port")? {
            None => DEFAULT_PORT,
            Some(p) => u16::try_from(p).map_err(|_| anyhow!("port {p}"))?,
        };
        let raw_download_url = string(root.get("download_url"), "download_url")?;
        let download_url_explicit = raw_download_url.is_some();
        let download_url = match raw_download_url {
            None => Some(DEFAULT_DOWNLOAD_URL.to_string()),
            Some(u) if u.is_empty() => None,
            Some(u) => {
                ensure!(
                    (u.starts_with("http://") || u.starts_with("https://"))
                        && u.ends_with('/')
                        && u.len() <= mandrake_net::ours::DOWNLOADS_URL_MAX
                        && !u.contains(char::is_control),
                    "download_url {u:?}: an http:// or https:// URL ending in /"
                );
                Some(u)
            }
        };
        let download_url =
            download_url.filter(|_| matches!(kind, GameKind::Myth2 | GameKind::Myth3));
        let plugins_dir = string(root.get("plugins_dir"), "plugins_dir")?.map(|s| base.join(s));
        let experimental_m3_maps = match root.get("experimental_m3_maps") {
            None => false,
            Some(item) => item
                .as_bool()
                .ok_or_else(|| anyhow!("experimental_m3_maps: not true or false"))?,
        };
        ensure!(
            kind == GameKind::Myth2 || !experimental_m3_maps,
            "experimental_m3_maps is only supported for Myth II (game_kind = \"myth2\")"
        );
        let myth3_data = string(root.get("myth3_data"), "myth3_data")?
            .filter(|s| !s.trim().is_empty())
            .map(|s| base.join(s));
        ensure!(
            kind == GameKind::Myth2 || myth3_data.is_none(),
            "myth3_data is only supported for Myth II (game_kind = \"myth2\")"
        );
        let explicit_m3_maps_dir = string(root.get("m3_maps_dir"), "m3_maps_dir")?
            .filter(|s| !s.trim().is_empty())
            .map(|s| base.join(s));
        ensure!(
            kind == GameKind::Myth2 || explicit_m3_maps_dir.is_none(),
            "m3_maps_dir is only supported for Myth II (game_kind = \"myth2\")"
        );
        let m3_maps_dir =
            explicit_m3_maps_dir.unwrap_or_else(|| base.join(mandrake_m3_in_m2::M3_MAPS_SUBDIR));
        let explicit_m3_assets_dir = string(root.get("m3_assets_dir"), "m3_assets_dir")?
            .filter(|s| !s.trim().is_empty())
            .map(|s| base.join(s));
        ensure!(
            kind == GameKind::Myth2 || explicit_m3_assets_dir.is_none(),
            "m3_assets_dir is only supported for Myth II (game_kind = \"myth2\")"
        );
        let m3_assets_dir = explicit_m3_assets_dir
            .unwrap_or_else(|| base.join(mandrake_m3_in_m2::M3_ASSETS_SUBDIR));
        let bot_params = string(root.get("bot_params"), "bot_params")?
            .filter(|s| !s.trim().is_empty())
            .map(|s| base.join(s));
        let bot_policy = string(root.get("bot_policy"), "bot_policy")?
            .filter(|s| !s.trim().is_empty())
            .map(|s| base.join(s));
        let lobby_message = string(root.get("lobby_message"), "lobby_message")?
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let name = string(root.get("name"), "name")?.unwrap_or_else(|| match kind {
            GameKind::Myth3 => "Myth III Server".into(),
            GameKind::Myth2 | GameKind::Tfl => "Myth II Server".into(),
        });
        let films_dir = string(root.get("films_dir"), "films_dir")?
            .map(|s| base.join(s))
            .unwrap_or_else(|| base.join("films"));
        let work_dir = string(root.get("work_dir"), "work_dir")?
            .map(|s| base.join(s))
            .unwrap_or_else(|| base.join("work"));
        let metaserver = match root.get("metaserver") {
            None => None,
            Some(item) => {
                let t = item
                    .as_table_like()
                    .ok_or_else(|| anyhow!("[metaserver] is not a table"))?;
                Some(MetaserverHostConfig::parse(t)?)
            }
        };
        ensure!(
            matches!(kind, GameKind::Myth2 | GameKind::Myth3) || metaserver.is_none(),
            "[metaserver] is only supported for Myth II (game_kind = \"myth2\") and Myth III (game_kind = \"myth3\")"
        );
        let rooms = match root.get("rooms") {
            None => RoomsConfig::default(),
            Some(item) => {
                let t = item
                    .as_table_like()
                    .ok_or_else(|| anyhow!("[rooms] is not a table"))?;
                RoomsConfig::parse(t)?
            }
        };
        ensure!(
            !(rooms.enabled && metaserver.is_some()),
            "[rooms] and [metaserver] cannot both be enabled"
        );
        let plugins = match root.get("plugins") {
            None => ServerPluginsConfig::default(),
            Some(item) => {
                let t = item
                    .as_table_like()
                    .ok_or_else(|| anyhow!("[plugins] is not a table"))?;
                ServerPluginsConfig::parse(t)?
            }
        };
        let spectator = match root.get("spectator") {
            None => SpectatorConfig::default(),
            Some(item) => {
                let t = item
                    .as_table_like()
                    .ok_or_else(|| anyhow!("[spectator] is not a table"))?;
                SpectatorConfig::parse(t)?
            }
        };
        ensure!(
            !(spectator.enabled && rooms.enabled),
            "[spectator] is only supported for a single server (not with [rooms])"
        );
        let control = match root.get("control") {
            None => None,
            Some(item) => {
                let t = item
                    .as_table_like()
                    .ok_or_else(|| anyhow!("[control] is not a table"))?;
                let mut keys = TableKeys::new(t);
                let bind = string(keys.get("bind"), "[control] bind")?
                    .ok_or_else(|| anyhow!("[control] bind is required"))?;
                keys.finish("[control]")?;
                let addr: SocketAddr = bind
                    .parse()
                    .map_err(|e| anyhow!("[control] bind {bind:?}: {e}"))?;
                ensure!(
                    addr.ip().is_loopback(),
                    "[control] bind {bind:?}: must be loopback"
                );
                Some(addr)
            }
        };
        ensure!(
            control.is_none() || !rooms.enabled,
            "[control] is only supported for a single server (not with [rooms])"
        );
        root.finish("")?;
        Ok(Config {
            kind,
            tfl_wire,
            tfl_plugin,
            tfl_data_words,
            tfl_data_words_explicit: has_tfl_words,
            data_dir,
            download_url,
            download_url_explicit,
            experimental_m3_maps,
            myth3_data,
            m3_maps_dir,
            m3_assets_dir,
            bot_params,
            bot_policy,
            lobby_message,
            plugins_dir,
            port,
            name,
            films_dir,
            work_dir,
            game,
            metaserver,
            rooms,
            plugins,
            spectator,
            control,
        })
    }
}

impl MetaserverHostConfig {
    fn parse(t: &dyn toml_edit::TableLike) -> anyhow::Result<Self> {
        let mut keys = TableKeys::new(t);
        let raw_host = string(keys.get("host"), "[metaserver] host")?
            .ok_or_else(|| anyhow!("[metaserver] host is required"))?;
        let explicit_port = match integer(keys.get("port"), "[metaserver] port")? {
            None => None,
            Some(p) => {
                let port = u16::try_from(p).map_err(|_| anyhow!("[metaserver] port {p}"))?;
                ensure!(port > 0, "[metaserver] port must be non-zero");
                Some(port)
            }
        };
        let default_port = explicit_port.unwrap_or(DEFAULT_LOGIN_PORT);
        let (host, port) = mandrake_session::metaserver::parse_host_port(&raw_host, default_port);
        ensure!(!host.trim().is_empty(), "[metaserver] host cannot be empty");
        ensure!(port > 0, "[metaserver] port must be non-zero");
        let login = string(keys.get("login"), "[metaserver] login")?.unwrap_or_default();
        let password = string(keys.get("password"), "[metaserver] password")?.unwrap_or_default();
        let room_id = match integer(keys.get("room_id"), "[metaserver] room_id")? {
            None => 0,
            Some(r) => i16::try_from(r).map_err(|_| anyhow!("[metaserver] room_id {r}"))?,
        };
        let advertised_port =
            match integer(keys.get("advertised_port"), "[metaserver] advertised_port")? {
                None => None,
                Some(p) => {
                    let port = u16::try_from(p)
                        .map_err(|_| anyhow!("[metaserver] advertised_port {p}"))?;
                    ensure!(port > 0, "[metaserver] advertised_port must be non-zero");
                    Some(port)
                }
            };
        let allow_private_proxy_connect = match keys.get("allow_private_proxy_connect") {
            None => false,
            Some(item) => item
                .as_bool()
                .ok_or_else(|| anyhow!("[metaserver] allow_private_proxy_connect: not a bool"))?,
        };
        keys.finish("[metaserver]")?;
        Ok(Self {
            host,
            port,
            login,
            password,
            room_id,
            advertised_port,
            allow_private_proxy_connect,
        })
    }
}

impl GameConfig {
    fn parse(t: &dyn toml_edit::TableLike, base: &Path) -> anyhow::Result<(GameConfig, bool)> {
        let mut keys = TableKeys::new(t);
        let map = match string(keys.get("map"), "map")? {
            None => None,
            Some(m) => {
                let b = m.as_bytes();
                ensure!(
                    b.len() == 4,
                    "[game] map {m:?}: a mesh tag is four characters"
                );
                Some([b[0], b[1], b[2], b[3]])
            }
        };
        let (plugins, has_plugins) = match keys.get("plugins") {
            None => (Vec::new(), false),
            Some(item) => (parse_game_plugins(item, "[game] plugins")?, true),
        };
        let cooperative = match keys.get("cooperative") {
            None => None,
            Some(i) => Some(
                i.as_bool()
                    .ok_or_else(|| anyhow!("[game] cooperative: not true or false"))?,
            ),
        };
        let unit_trading = match keys.get("unit_trading") {
            None => None,
            Some(i) => Some(
                i.as_bool()
                    .ok_or_else(|| anyhow!("[game] unit_trading: not true or false"))?,
            ),
        };
        let veterans = match keys.get("veterans") {
            None => None,
            Some(i) => Some(
                i.as_bool()
                    .ok_or_else(|| anyhow!("[game] veterans: not true or false"))?,
            ),
        };
        let description_file =
            string(keys.get("description_file"), "description_file")?.map(|s| base.join(s));
        let game_type = short(&mut keys, "game_type")?;
        let time_limit_minutes = integer(keys.get("time_limit_minutes"), "time_limit_minutes")?
            .map(|v| i32::try_from(v).map_err(|_| anyhow!("time_limit_minutes {v}")))
            .transpose()?;
        let planning_time_seconds =
            match integer(keys.get("planning_time_seconds"), "planning_time_seconds")? {
                None => None,
                Some(v) => {
                    ensure!(
                        (0..=MAX_PLANNING_TIME_SECONDS).contains(&v),
                        "[game] planning_time_seconds {v}: must be 0..={MAX_PLANNING_TIME_SECONDS}"
                    );
                    Some(v as i32)
                }
            };
        let difficulty = short(&mut keys, "difficulty")?;
        let max_players = short(&mut keys, "max_players")?;
        let password = string(keys.get("password"), "password")?.unwrap_or_default();
        let rotation = match keys.get("rotation") {
            None => Vec::new(),
            Some(item) => {
                if let Some(tables) = item.as_array_of_tables() {
                    let mut entries = Vec::with_capacity(tables.len());
                    for table in tables.iter() {
                        entries.push(RotationEntry::parse(table)?);
                    }
                    entries
                } else if let Some(arr) = item.as_array() {
                    let mut entries = Vec::with_capacity(arr.len());
                    for v in arr.iter() {
                        let t = v
                            .as_inline_table()
                            .ok_or_else(|| anyhow!("[[game.rotation]]: entry is not a table"))?;
                        entries.push(RotationEntry::parse(t)?);
                    }
                    entries
                } else {
                    bail!("[[game.rotation]]: must be an array of tables");
                }
            }
        };
        keys.finish("[game]")?;
        Ok((
            GameConfig {
                description_file,
                map,
                plugins,
                game_type,
                time_limit_minutes,
                planning_time_seconds,
                difficulty,
                max_players,
                cooperative,
                unit_trading,
                veterans,
                password,
                rotation,
            },
            has_plugins,
        ))
    }
}

impl RotationEntry {
    fn parse(t: &dyn toml_edit::TableLike) -> anyhow::Result<RotationEntry> {
        let mut keys = TableKeys::new(t);
        let map_str = string(keys.get("map"), "[game.rotation] map")?
            .ok_or_else(|| anyhow!("[game.rotation] map is required"))?;
        let b = map_str.as_bytes();
        ensure!(
            b.len() == 4
                && map_str.is_ascii()
                && !b
                    .iter()
                    .any(|c| c.is_ascii_control() || c.is_ascii_whitespace()),
            "[game.rotation] map {map_str:?}: a mesh tag is four ASCII characters"
        );
        let map = [b[0], b[1], b[2], b[3]];
        let game_type = match integer(keys.get("game_type"), "[game.rotation] game_type")? {
            None => None,
            Some(v) => {
                ensure!(
                    (0..=15).contains(&v),
                    "[game.rotation] game_type {v}: must be 0..=15"
                );
                Some(v as i16)
            }
        };
        let time_limit_minutes = match integer(
            keys.get("time_limit_minutes"),
            "[game.rotation] time_limit_minutes",
        )? {
            None => None,
            Some(v) => {
                ensure!(
                    (1..=240).contains(&v),
                    "[game.rotation] time_limit_minutes {v}: must be 1..=240"
                );
                Some(v as i32)
            }
        };
        let plugins = match keys.get("plugins") {
            None => None,
            Some(item) => Some(parse_game_plugins(item, "[game.rotation] plugins")?),
        };
        keys.finish("[game.rotation]")?;
        Ok(RotationEntry {
            map,
            game_type,
            time_limit_minutes,
            plugins,
        })
    }
}

fn parse_game_plugins(item: &toml_edit::Item, key: &str) -> anyhow::Result<Vec<String>> {
    let arr = item
        .as_array()
        .ok_or_else(|| anyhow!("{key}: must be an array of plugin names"))?;
    ensure!(
        arr.len() < MAX_PLUGINS,
        "{key}: at most {} plugins",
        MAX_PLUGINS - 1
    );
    let mut names = Vec::with_capacity(arr.len());
    for v in arr.iter() {
        let raw = v
            .as_str()
            .ok_or_else(|| anyhow!("{key}: plugin name is not a string"))?;
        ensure!(!raw.trim().is_empty(), "{key}: plugin name cannot be empty");
        ensure!(
            !raw.bytes().any(|b| b < 0x20 || b == 0x7f),
            "{key} {raw:?}: contains control characters"
        );
        names.push(raw.to_owned());
    }
    Ok(names)
}

fn parse_game_kind(raw: &str) -> anyhow::Result<GameKind> {
    match raw {
        "myth2" => Ok(GameKind::Myth2),
        "tfl" => Ok(GameKind::Tfl),
        "myth3" => Ok(GameKind::Myth3),
        other => bail!("game_kind {other:?}: \"myth2\", \"tfl\", or \"myth3\""),
    }
}

fn short(keys: &mut TableKeys<'_>, key: &'static str) -> anyhow::Result<Option<i16>> {
    integer(keys.get(key), key)?
        .map(|v| i16::try_from(v).map_err(|_| anyhow!("[game] {key} {v}")))
        .transpose()
}

fn string(item: Option<&toml_edit::Item>, key: &str) -> anyhow::Result<Option<String>> {
    match item {
        None => Ok(None),
        Some(i) => match i.as_str() {
            Some(s) => Ok(Some(s.to_string())),
            None => bail!("{key}: not a string"),
        },
    }
}

fn integer(item: Option<&toml_edit::Item>, key: &str) -> anyhow::Result<Option<i64>> {
    match item {
        None => Ok(None),
        Some(i) => match i.as_integer() {
            Some(v) => Ok(Some(v)),
            None => bail!("{key}: not an integer"),
        },
    }
}
