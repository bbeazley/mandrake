use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{
    IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket,
};
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail, ensure};
use mandrake_net::wire::{self as net_wire, Body, Message, Splitter, TO_HOST};
use tracing::{info, warn};

use crate::config::TableKeys;
use crate::rooms::{RoomError, RoomResolution, validate_room_code};
use crate::site::{self, Reply, SiteConfig, json_string};
use crate::ws::{self, Decoder, Frame};

pub const BUFFER_CAP: usize = 1 << 20;
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const SESSION_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
pub const RAW_TCP_IDLE_TIMEOUT: Duration = Duration::from_secs(600);
const SITE_WRITE_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_HEAD: usize = 8192;
const READ_SIZE: usize = 16384;
const ANSWERED_KEPT: usize = 64;

#[derive(Debug, Clone)]
pub struct ProxyConfig {
    pub listen: String,
    pub path: String,
    pub target: String,
    pub targets: BTreeMap<String, String>,
    pub metaserver: Option<MetaserverProxyConfig>,
    pub max_sessions: usize,
    pub max_connections: usize,
    pub site: SiteConfig,
    pub max_downloads: usize,
    pub max_file_transfers: usize,
    pub rooms_control_url: Option<String>,
    pub public_host: Option<String>,
}

pub const DEFAULT_MAX_DOWNLOADS: usize = 4;
pub const DEFAULT_MAX_CONNECTIONS: usize = 256;
pub const DEFAULT_MAX_FILE_TRANSFERS: usize = 16;
pub const DEFAULT_METASERVER_PATH: &str = "/metaserver-ws";
pub const DEFAULT_LOBBY_ROOM: &str = "lobby";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaserverProxyConfig {
    pub path: String,
    pub login: Option<String>,
    pub rooms: BTreeMap<String, String>,
    pub games: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteMode {
    GameGreeting,
    GameNoGreeting,
    RawTcp,
}

impl ProxyConfig {
    pub fn load(path: &Path) -> anyhow::Result<ProxyConfig> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("config {}", path.display()))?;
        ProxyConfig::parse(&text).with_context(|| format!("config {}", path.display()))
    }

    pub fn parse(text: &str) -> anyhow::Result<ProxyConfig> {
        let doc = toml_edit::Document::parse(text.to_string()).map_err(|e| anyhow!("{e}"))?;
        let mut root = TableKeys::new(doc.as_table());
        let path = opt_str(&mut root, "path", "/myth2-ws")?;
        ensure!(
            path.starts_with('/') && !path.ends_with('/') || path == "/",
            "path {path:?}: starts with / and doesn't end with one"
        );
        let mut targets = BTreeMap::new();
        if let Some(t) = root.get("targets") {
            let t = t
                .as_table_like()
                .ok_or_else(|| anyhow!("[targets] is not a table"))?;
            for (name, v) in t.iter() {
                let v = v
                    .as_str()
                    .ok_or_else(|| anyhow!("targets.{name}: not a string"))?;
                targets.insert(name.to_string(), v.to_string());
            }
        }
        let metaserver = match root.get("metaserver") {
            None => None,
            Some(item) => Some(parse_metaserver_config(item, &path)?),
        };
        let max_sessions = match root.get("max_sessions") {
            None => 64,
            Some(i) => usize::try_from(
                i.as_integer()
                    .ok_or_else(|| anyhow!("max_sessions: not an integer"))?,
            )?,
        };
        let max_connections = match root.get("max_connections") {
            None => max_sessions.saturating_mul(4).max(DEFAULT_MAX_CONNECTIONS),
            Some(i) => usize::try_from(
                i.as_integer()
                    .ok_or_else(|| anyhow!("max_connections: not an integer"))?,
            )?,
        };
        let max_downloads = match root.get("max_downloads") {
            None => DEFAULT_MAX_DOWNLOADS,
            Some(i) => usize::try_from(
                i.as_integer()
                    .ok_or_else(|| anyhow!("max_downloads: not an integer"))?,
            )?,
        };
        let max_file_transfers = match root.get("max_file_transfers") {
            None => DEFAULT_MAX_FILE_TRANSFERS,
            Some(i) => usize::try_from(
                i.as_integer()
                    .ok_or_else(|| anyhow!("max_file_transfers: not an integer"))?,
            )?,
        };
        let offered_plugins = match root.get("offered_plugins") {
            None => None,
            Some(i) => Some(
                i.as_array()
                    .ok_or_else(|| anyhow!("offered_plugins: not an array"))?
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .map(str::to_string)
                            .ok_or_else(|| anyhow!("offered_plugins: not a string"))
                    })
                    .collect::<anyhow::Result<Vec<_>>>()?,
            ),
        };
        let listen = opt_str(&mut root, "listen", "0.0.0.0:8080")?;
        let target = opt_str(&mut root, "target", "127.0.0.1:3453")?;
        let experimental_m3_maps = match root.get("experimental_m3_maps") {
            None => false,
            Some(item) => item
                .as_bool()
                .ok_or_else(|| anyhow!("experimental_m3_maps: not true or false"))?,
        };
        let serve_m3_maps = match root.get("serve_m3_maps") {
            None => false,
            Some(item) => item
                .as_bool()
                .ok_or_else(|| anyhow!("serve_m3_maps: not true or false"))?,
        };
        let rooms_control_url = match root.get("rooms_control_url") {
            None => None,
            Some(i) => {
                let raw = i
                    .as_str()
                    .ok_or_else(|| anyhow!("rooms_control_url: not a string"))?;
                if raw.trim().is_empty() {
                    None
                } else {
                    Some(validate_loopback_control_url(raw)?)
                }
            }
        };
        let public_host = match root.get("public_host") {
            None => None,
            Some(i) => {
                let raw = i
                    .as_str()
                    .ok_or_else(|| anyhow!("public_host: not a string"))?;
                if raw.trim().is_empty() {
                    None
                } else {
                    Some(validate_public_authority(raw)?)
                }
            }
        };
        let mut plugin_allow_downloads: Option<bool> = None;
        let mut plugin_max_download_bytes: Option<u64> = None;
        let mut plugin_offered: Option<Vec<String>> = None;
        if let Some(p_item) = root.get("plugins") {
            let pt = p_item
                .as_table_like()
                .ok_or_else(|| anyhow!("[plugins] is not a table"))?;
            let mut p_keys = TableKeys::new(pt);
            if let Some(v) = p_keys.get("allow_downloads") {
                plugin_allow_downloads = Some(
                    v.as_bool()
                        .ok_or_else(|| anyhow!("[plugins] allow_downloads: not true or false"))?,
                );
            }
            if let Some(v) = p_keys.get("max_download_mb") {
                let mb = v
                    .as_integer()
                    .ok_or_else(|| anyhow!("[plugins] max_download_mb: not an integer"))?;
                ensure!(
                    (1..=crate::config::MAX_SERVER_DOWNLOAD_MB as i64).contains(&mb),
                    "[plugins] max_download_mb {mb}: must be 1..={}",
                    crate::config::MAX_SERVER_DOWNLOAD_MB
                );
                plugin_max_download_bytes = Some((mb as u64) << 20);
            }
            if let Some(v) = p_keys.get("offered_plugins") {
                let arr = v
                    .as_array()
                    .ok_or_else(|| anyhow!("[plugins] offered_plugins: not an array"))?;
                let mut names = Vec::with_capacity(arr.len());
                for item in arr.iter() {
                    let raw = item
                        .as_str()
                        .ok_or_else(|| anyhow!("[plugins] offered_plugins: not a string"))?;
                    let clean =
                        mandrake_common::plugin_registry::sanitize_peer_plugin_filename(raw)
                            .map_err(|e| anyhow!("[plugins] offered_plugins {raw:?}: {e}"))?;
                    names.push(clean);
                }
                plugin_offered = Some(names);
            }
            p_keys.finish("[plugins]")?;
        }
        ensure!(
            !(offered_plugins.is_some() && plugin_offered.is_some()),
            "cannot specify both root offered_plugins and [plugins] offered_plugins"
        );
        let offered_plugins = offered_plugins.or(plugin_offered);
        let site = SiteConfig {
            web_root: opt_dir(&mut root, "web_root")?,
            game_dir: opt_dir(&mut root, "game_dir")?,
            plugins_dir: opt_dir(&mut root, "plugins_dir")?,
            downloads_dir: opt_dir(&mut root, "downloads_dir")?,
            offered_plugins,
            allow_downloads: plugin_allow_downloads,
            max_download_bytes: plugin_max_download_bytes,
            tfl_dir: opt_dir(&mut root, "tfl_dir")?,
            experimental_m3_maps,
            serve_m3_maps,
            m3_maps_dir: opt_dir(&mut root, "m3_maps_dir")?,
            m3_assets_dir: opt_dir(&mut root, "m3_assets_dir")?,
            myth3_data: opt_dir(&mut root, "myth3_data")?,
        };
        root.finish("")?;
        Ok(ProxyConfig {
            listen,
            path,
            target,
            targets,
            metaserver,
            max_sessions,
            max_connections,
            site,
            max_downloads,
            max_file_transfers,
            rooms_control_url,
            public_host,
        })
    }

    pub fn route(&self, path: &str) -> Option<&str> {
        self.route_with_mode(path).map(|(target, _)| target)
    }

    pub fn route_with_mode(&self, path: &str) -> Option<(&str, RouteMode)> {
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        if let Some(ms) = &self.metaserver
            && path
                .strip_prefix(ms.path.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        {
            return ms.route(path, query);
        }
        let game = extract_game_query(query);
        let name = if path == self.path || path == "/" {
            game
        } else {
            let rest = if self.path == "/" {
                path.strip_prefix('/')?
            } else {
                path.strip_prefix(self.path.as_str())?.strip_prefix('/')?
            };
            if rest.is_empty() || rest.contains('/') || game.is_some() {
                return None;
            }
            Some(rest)
        };
        let target = match name {
            None => Some(self.target.as_str()),
            Some(n) => self.targets.get(n).map(String::as_str),
        }?;
        Some((target, RouteMode::GameGreeting))
    }
}

impl MetaserverProxyConfig {
    fn route(&self, path: &str, query: &str) -> Option<(&str, RouteMode)> {
        let rest = path.strip_prefix(self.path.as_str())?.strip_prefix('/')?;
        if rest == "login" {
            if !query.is_empty() {
                return None;
            }
            return self.login.as_deref().map(|t| (t, RouteMode::RawTcp));
        }
        if let Some(room_raw) = rest.strip_prefix("room/") {
            if !query.is_empty() || room_raw.is_empty() || room_raw.contains('/') {
                return None;
            }
            let room_id = percent_decode(room_raw)?;
            if !is_safe_allowlist_key(&room_id) {
                return None;
            }
            return self
                .rooms
                .get(&room_id)
                .map(|t| (t.as_str(), RouteMode::RawTcp));
        }
        if rest == "game" {
            let key = parse_target_query(query)?;
            return self
                .games
                .get(&key)
                .map(|t| (t.as_str(), RouteMode::GameNoGreeting));
        }
        if let Some(name_raw) = rest.strip_prefix("game/") {
            if !query.is_empty() || name_raw.is_empty() || name_raw.contains('/') {
                return None;
            }
            let name = percent_decode(name_raw)?;
            if !is_safe_allowlist_key(&name) {
                return None;
            }
            return self
                .games
                .get(&name)
                .map(|t| (t.as_str(), RouteMode::GameNoGreeting));
        }
        None
    }
}

fn parse_metaserver_config(
    item: &toml_edit::Item,
    game_path: &str,
) -> anyhow::Result<MetaserverProxyConfig> {
    let table = item
        .as_table_like()
        .ok_or_else(|| anyhow!("[metaserver] is not a table"))?;
    let mut ms = TableKeys::new(table);
    let path = opt_str(&mut ms, "path", DEFAULT_METASERVER_PATH)?;
    ensure!(
        path.starts_with('/')
            && !path.ends_with('/')
            && path != "/"
            && path != "/healthz"
            && path != game_path
            && !path.contains('?')
            && !path.contains('#')
            && !path.chars().any(char::is_whitespace)
            && !path.split('/').any(|seg| seg == "." || seg == ".."),
        "metaserver.path {path:?}: must be a clean non-root path distinct from {game_path:?}"
    );
    let login = match ms.get("login") {
        None => None,
        Some(v) => {
            let s = v
                .as_str()
                .ok_or_else(|| anyhow!("metaserver.login: not a string"))?;
            ensure!(!s.is_empty(), "metaserver.login: empty target");
            Some(s.to_string())
        }
    };
    let rooms = parse_allowlist_table(ms.get("rooms"), "metaserver.rooms")?;
    let games = parse_allowlist_table(ms.get("games"), "metaserver.games")?;
    ms.finish("metaserver.")?;
    Ok(MetaserverProxyConfig {
        path,
        login,
        rooms,
        games,
    })
}

fn parse_allowlist_table(
    item: Option<&toml_edit::Item>,
    label: &str,
) -> anyhow::Result<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    let Some(item) = item else {
        return Ok(map);
    };
    let table = item
        .as_table_like()
        .ok_or_else(|| anyhow!("[{label}] is not a table"))?;
    for (key, value) in table.iter() {
        ensure!(
            is_safe_allowlist_key(key),
            "{label}.{key:?}: invalid allowlist key"
        );
        let target = value
            .as_str()
            .ok_or_else(|| anyhow!("{label}.{key}: not a string"))?;
        ensure!(!target.is_empty(), "{label}.{key}: empty target");
        map.insert(key.to_string(), target.to_string());
    }
    Ok(map)
}

fn is_safe_allowlist_key(key: &str) -> bool {
    !key.is_empty()
        && key != "."
        && key != ".."
        && !key
            .bytes()
            .any(|b| b < 0x20 || b == 0x7f || matches!(b, b'/' | b'\\' | b'?' | b'#' | b'&'))
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = hex_nibble(*bytes.get(i + 1)?)?;
            let lo = hex_nibble(*bytes.get(i + 2)?)?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn parse_target_query(query: &str) -> Option<String> {
    if query.is_empty() {
        return None;
    }
    let mut target: Option<String> = None;
    for part in query.split('&') {
        if part.is_empty() {
            return None;
        }
        let (key, val) = part.split_once('=')?;
        if key.is_empty() {
            return None;
        }
        if key == "target" {
            if target.is_some() || val.is_empty() {
                return None;
            }
            let decoded = percent_decode(val)?;
            if !is_safe_allowlist_key(&decoded) {
                return None;
            }
            target = Some(decoded);
        }
    }
    target
}

fn opt_str(root: &mut TableKeys<'_>, key: &'static str, default: &str) -> anyhow::Result<String> {
    match root.get(key) {
        None => Ok(default.to_string()),
        Some(i) => Ok(i
            .as_str()
            .ok_or_else(|| anyhow!("{key}: not a string"))?
            .to_string()),
    }
}

fn opt_dir(
    root: &mut TableKeys<'_>,
    key: &'static str,
) -> anyhow::Result<Option<std::path::PathBuf>> {
    match root.get(key) {
        None => Ok(None),
        Some(i) => Ok(Some(
            i.as_str()
                .ok_or_else(|| anyhow!("{key}: not a string"))?
                .into(),
        )),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    fn has_token(&self, name: &str, token: &str) -> bool {
        self.headers
            .iter()
            .filter(|(n, _)| n == name)
            .flat_map(|(_, v)| v.split(','))
            .any(|t| t.trim().eq_ignore_ascii_case(token))
    }
}

fn read_head(s: &mut TcpStream) -> anyhow::Result<(Vec<u8>, Vec<u8>)> {
    read_head_within(s, HANDSHAKE_TIMEOUT)
}

pub(crate) fn read_head_within(
    s: &mut TcpStream,
    limit: Duration,
) -> anyhow::Result<(Vec<u8>, Vec<u8>)> {
    let deadline = Instant::now() + limit;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = buf.split_off(i + 4);
            return Ok((buf, rest));
        }
        ensure!(buf.len() <= MAX_HEAD, "a head over {MAX_HEAD} bytes");
        let left = deadline.saturating_duration_since(Instant::now());
        ensure!(!left.is_zero(), "no whole head in {limit:?}");
        s.set_read_timeout(Some(left))?;
        let n = s.read(&mut chunk)?;
        ensure!(n > 0, "closed in the handshake");
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn is_http_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

fn is_http_token(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(is_http_tchar)
}

pub fn parse_request(head: &[u8]) -> anyhow::Result<Request> {
    ensure!(!head.contains(&0), "nul byte in request");
    let text = std::str::from_utf8(head).map_err(|_| anyhow!("not text"))?;
    let mut lines = text.split("\r\n");
    let first = lines.next().unwrap_or("");
    ensure!(
        !first.contains(['\r', '\n']) && !first.bytes().any(|b| b < 0x20 || b == 0x7f),
        "control character in request line"
    );
    let mut parts = first.split(' ');
    let (Some(method), Some(path), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        bail!("invalid request line");
    };
    ensure!(is_http_token(method), "invalid request method");
    ensure!(!path.is_empty(), "empty request path");
    ensure!(
        version.starts_with("HTTP/1.")
            && version.len() == 8
            && version.as_bytes()[7].is_ascii_digit(),
        "invalid HTTP version"
    );
    let mut headers = Vec::new();
    let mut ended = false;
    for l in lines {
        ensure!(!l.contains(['\r', '\n']), "bare CR or LF in headers");
        if l.is_empty() {
            ended = true;
            continue;
        }
        ensure!(!ended, "unexpected line after header terminator");
        let (n, v) = l
            .split_once(':')
            .ok_or_else(|| anyhow!("malformed header"))?;
        ensure!(is_http_token(n), "invalid header name");
        ensure!(
            !v.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f),
            "control character in header value"
        );
        headers.push((n.to_ascii_lowercase(), v.trim().to_string()));
    }
    Ok(Request {
        method: method.to_string(),
        path: path.to_string(),
        headers,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Upgrade {
        target: String,
        mode: RouteMode,
        response: Vec<u8>,
    },
    Plain(Vec<u8>),
    Site {
        reply: Reply,
        head_only: bool,
    },
    RoomPlugin {
        control_url: String,
        slug: String,
        range: Option<String>,
        head_only: bool,
    },
}

pub(crate) fn plain_bytes(
    status: &str,
    extra: &str,
    body: &str,
    kind: &str,
    head_only: bool,
) -> Vec<u8> {
    let sent = if head_only { "" } else { body };
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n{sent}",
        body.len()
    )
    .into_bytes()
}

fn plain(status: &str, extra: &str, body: &str, kind: &str, head_only: bool) -> Answer {
    Answer::Plain(plain_bytes(status, extra, body, kind, head_only))
}

pub fn answer(config: &ProxyConfig, req: &Request, sessions: usize) -> Answer {
    answer_with_client(config, req, sessions, IpAddr::V4(Ipv4Addr::LOCALHOST))
}

pub fn answer_with_client(
    config: &ProxyConfig,
    req: &Request,
    sessions: usize,
    client_ip: IpAddr,
) -> Answer {
    let text = "text/plain";
    let (path_only, query) = split_path_and_query(&req.path);
    let room_api = config.rooms_control_url.is_some() && path_only.starts_with("/api/rooms/");
    let head_only = req.method == "HEAD";
    if req.method != "GET" && !head_only && !(room_api && req.method == "POST") {
        return plain(
            "405 Method Not Allowed",
            "Allow: GET, HEAD\r\n",
            "GET only\n",
            text,
            false,
        );
    }
    let upgrade = req.has_token("upgrade", "websocket");
    if !upgrade
        && let Some(control_url) = config.rooms_control_url.as_deref()
        && let Some(raw_room) = path_only.strip_prefix("/api/rooms/")
    {
        return handle_public_room_api(config, control_url, req, raw_room, client_ip, head_only);
    }
    if !upgrade && config.rooms_control_url.is_some() && path_only == "/api/rooms" {
        return plain(
            "404 Not Found",
            "",
            "{\"error\":\"not_found\"}\n",
            "application/json",
            head_only,
        );
    }
    if !upgrade
        && let Some(control_url) = config.rooms_control_url.as_deref()
        && let Some(raw_room) = path_only.strip_prefix("/join/")
    {
        return handle_join_page(config, control_url, req, raw_room, client_ip, head_only);
    }
    if !upgrade && let Some(raw_slug) = site::parse_plugin_route(path_only) {
        if let Some(reply) = site::answer_range(
            &config.site,
            &req.path,
            req.header("if-none-match"),
            req.header("accept-encoding"),
            req.header("range"),
        ) && reply.status() != "404"
        {
            return Answer::Site { reply, head_only };
        }
        if config.site.allow_downloads != Some(false)
            && let Some(control_url) = config.rooms_control_url.as_deref()
            && mandrake_common::plugin_registry::parse_plugin_checksum_slug(raw_slug).is_some()
        {
            return Answer::RoomPlugin {
                control_url: control_url.to_owned(),
                slug: raw_slug.to_ascii_lowercase(),
                range: req.header("range").map(str::to_owned),
                head_only,
            };
        }
        return plain(
            "404 Not Found",
            "Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n",
            "not found\n",
            text,
            head_only,
        );
    }
    if !upgrade
        && let Some(reply) = site::answer_range(
            &config.site,
            &req.path,
            req.header("if-none-match"),
            req.header("accept-encoding"),
            req.header("range"),
        )
    {
        return Answer::Site { reply, head_only };
    }
    if path_only == "/healthz" {
        let rooms = config.rooms_control_url.is_some();
        let body = format!(
            "{{\"status\":\"ok\",\"sessions\":{sessions},\"max_sessions\":{},\"rooms\":{rooms}}}\n",
            config.max_sessions
        );
        return plain("200 OK", "", &body, "application/json", head_only);
    }
    if let Some(control_url) = config.rooms_control_url.as_deref()
        && let Some(raw_room) = room_code_for_ws_request(config, path_only, query)
    {
        let key = match check_ws_upgrade_headers(config, req, sessions, head_only) {
            Ok(key) => key,
            Err(early) => return early,
        };
        let protocol = match select_ws_protocol(req, head_only) {
            Ok(p) => p,
            Err(early) => return early,
        };
        let res = match resolve_room_via_control(control_url, raw_room, client_ip, false) {
            Ok(res) => res,
            Err(err) => {
                return plain(
                    err.status_line,
                    &err.extra_headers,
                    &err.plain_message(),
                    text,
                    head_only,
                );
            }
        };
        let target = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), res.port).to_string();
        return Answer::Upgrade {
            target,
            mode: RouteMode::GameGreeting,
            response: format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n{protocol}\r\n",
                ws::accept_key(key)
            )
            .into_bytes(),
        };
    }
    let Some((target, mode)) = config.route_with_mode(&req.path) else {
        return plain("404 Not Found", "", "no such game\n", text, head_only);
    };
    let key = match check_ws_upgrade_headers(config, req, sessions, head_only) {
        Ok(key) => key,
        Err(early) => return early,
    };
    let protocol = match select_ws_protocol(req, head_only) {
        Ok(p) => p,
        Err(early) => return early,
    };
    Answer::Upgrade {
        target: target.to_string(),
        mode,
        response: format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n{protocol}\r\n",
            ws::accept_key(key)
        )
        .into_bytes(),
    }
}

fn check_ws_upgrade_headers<'a>(
    config: &ProxyConfig,
    req: &'a Request,
    sessions: usize,
    head_only: bool,
) -> Result<&'a str, Answer> {
    let text = "text/plain";
    let upgrade = req.has_token("upgrade", "websocket");
    if !upgrade || !req.has_token("connection", "upgrade") {
        return Err(plain(
            "426 Upgrade Required",
            "Upgrade: websocket\r\nConnection: Upgrade\r\n",
            "a WebSocket\n",
            text,
            head_only,
        ));
    }
    if req.method != "GET" {
        return Err(plain(
            "405 Method Not Allowed",
            "Allow: GET\r\n",
            "GET only\n",
            text,
            head_only,
        ));
    }
    if req.header("sec-websocket-version") != Some("13") {
        return Err(plain(
            "426 Upgrade Required",
            "Sec-WebSocket-Version: 13\r\n",
            "WebSocket version 13\n",
            text,
            head_only,
        ));
    }
    let Some(key) = req.header("sec-websocket-key").filter(|k| !k.is_empty()) else {
        return Err(plain(
            "400 Bad Request",
            "",
            "no Sec-WebSocket-Key\n",
            text,
            head_only,
        ));
    };
    if sessions >= config.max_sessions {
        return Err(plain(
            "503 Service Unavailable",
            "",
            "full\n",
            text,
            head_only,
        ));
    }
    Ok(key)
}

fn select_ws_protocol(req: &Request, head_only: bool) -> Result<String, Answer> {
    let text = "text/plain";
    match req.header("sec-websocket-protocol") {
        Some(raw) => {
            let mut selected = None;
            for token in raw.split(',').map(str::trim) {
                if !is_http_token(token) {
                    return Err(plain(
                        "400 Bad Request",
                        "",
                        "invalid Sec-WebSocket-Protocol\n",
                        text,
                        head_only,
                    ));
                }
                if selected.is_none() {
                    selected = Some(token);
                }
            }
            Ok(selected
                .map(|p| format!("Sec-WebSocket-Protocol: {p}\r\n"))
                .unwrap_or_default())
        }
        None => Ok(String::new()),
    }
}

struct Pipe {
    state: Mutex<PipeState>,
    wake: Condvar,
}

#[derive(Default)]
struct PipeState {
    chunks: VecDeque<Vec<u8>>,
    bytes: usize,
    finished: bool,
    aborted: bool,
}

impl Pipe {
    fn new() -> Pipe {
        Pipe {
            state: Mutex::new(PipeState::default()),
            wake: Condvar::new(),
        }
    }

    fn push(&self, chunk: Vec<u8>) -> Result<bool, ()> {
        let mut s = self.state.lock().unwrap();
        if s.finished || s.aborted {
            return Ok(false);
        }
        if chunk.is_empty() {
            return Ok(true);
        }
        if s.bytes + chunk.len() > BUFFER_CAP {
            return Err(());
        }
        s.bytes += chunk.len();
        s.chunks.push_back(chunk);
        self.wake.notify_all();
        Ok(true)
    }

    fn finish(&self) {
        self.state.lock().unwrap().finished = true;
        self.wake.notify_all();
    }

    fn abort(&self) {
        let mut s = self.state.lock().unwrap();
        s.aborted = true;
        s.chunks.clear();
        s.bytes = 0;
        self.wake.notify_all();
    }

    fn pop(&self) -> Option<Vec<u8>> {
        let mut s = self.state.lock().unwrap();
        loop {
            if s.aborted {
                return None;
            }
            if let Some(chunk) = s.chunks.pop_front() {
                s.bytes -= chunk.len();
                return Some(chunk);
            }
            if s.finished {
                return None;
            }
            s = self.wake.wait(s).unwrap();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerMode {
    GameGreeting { udp_port: u16 },
    GameNoGreeting,
    RawTcp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Server(ServerMode),
    Client,
}

#[derive(Debug, Default)]
pub struct Stats {
    pub ws_to_tcp: AtomicU64,
    pub tcp_to_ws: AtomicU64,
    pub pongs_answered: AtomicU64,
    pub pongs_dropped: AtomicU64,
    pub why: Mutex<Option<String>>,
}

impl Stats {
    fn note(&self, why: impl Into<String>) {
        let mut w = self.why.lock().unwrap();
        if w.is_none() {
            *w = Some(why.into());
        }
    }
}

struct Session {
    ws: TcpStream,
    tcp: TcpStream,
    to_ws: Pipe,
    to_tcp: Pipe,
    side: Side,
    stats: Arc<Stats>,
    mask: Mutex<Masks>,
    pongs: Mutex<Pongs>,
}

#[derive(Default)]
struct Pongs {
    from: Option<u8>,
    answered: VecDeque<u32>,
}

struct Follow {
    splitter: Splitter,
    whole: bool,
    held: Vec<u8>,
    learned: Option<u8>,
}

impl Session {
    fn abort(&self, why: impl Into<String>) {
        self.stats.note(why);
        self.to_ws.abort();
        self.to_tcp.abort();
        let _ = self.ws.shutdown(Shutdown::Both);
        let _ = self.tcp.shutdown(Shutdown::Both);
    }

    fn finish(&self, why: impl Into<String>, last: Option<Vec<u8>>) {
        self.stats.note(why);
        if let Some(f) = last {
            self.push_ws(f);
        }
        self.to_ws.finish();
        self.to_tcp.finish();
    }

    fn push_ws(&self, frame: Vec<u8>) {
        if self.to_ws.push(frame).is_err() {
            self.abort("the WebSocket's buffer passed 1 MiB");
        }
    }

    fn frame(&self, opcode: u8, payload: &[u8]) -> Vec<u8> {
        let mask = match self.side {
            Side::Server(_) => None,
            Side::Client => Some(self.mask.lock().unwrap().next()),
        };
        ws::encode(opcode, payload, mask)
    }

    fn read_ws(&self, early: Vec<u8>) {
        let mut d = Decoder::new(matches!(self.side, Side::Server(_)));
        d.push(&early);
        let mut greeting = match self.side {
            Side::Server(ServerMode::GameGreeting { udp_port }) => udp_port.to_be_bytes().to_vec(),
            Side::Server(ServerMode::GameNoGreeting | ServerMode::RawTcp) | Side::Client => {
                Vec::new()
            }
        };
        let mut follow = match self.side {
            Side::Server(ServerMode::GameGreeting { .. }) => Some(Follow {
                splitter: Splitter::with_greeting(),
                whole: false,
                held: Vec::new(),
                learned: None,
            }),
            Side::Server(ServerMode::GameNoGreeting) => Some(Follow {
                splitter: Splitter::without_greeting(),
                whole: false,
                held: Vec::new(),
                learned: None,
            }),
            Side::Server(ServerMode::RawTcp) | Side::Client => None,
        };
        let mut buf = vec![0u8; READ_SIZE];
        let mut ws = &self.ws;
        loop {
            loop {
                match d.next_frame() {
                    Ok(None) => break,
                    Ok(Some(Frame::Data(mut p))) => {
                        let n = greeting.len().min(p.len());
                        p[..n].copy_from_slice(&greeting[..n]);
                        greeting.drain(..n);
                        self.stats
                            .ws_to_tcp
                            .fetch_add(p.len() as u64, Ordering::Relaxed);
                        if self.to_host(&mut follow, p).is_err() {
                            return self.abort("the TCP stream's buffer passed 1 MiB");
                        }
                    }
                    Ok(Some(Frame::Ping(p))) => self.push_ws(self.frame(ws::OP_PONG, &p)),
                    Ok(Some(Frame::Pong)) => {}
                    Ok(Some(Frame::Close(code))) => {
                        let reply = match self.side {
                            Side::Server(_) => Some(self.frame(
                                ws::OP_CLOSE,
                                &code.map(ws::close_payload).unwrap_or_default(),
                            )),
                            Side::Client => None,
                        };
                        return self.finish(format!("the WebSocket closed ({code:?})"), reply);
                    }
                    Err(e) => {
                        let f = self.frame(ws::OP_CLOSE, &ws::close_payload(e.code));
                        return self.finish(format!("{} ({})", e.why, e.code), Some(f));
                    }
                }
            }
            match ws.read(&mut buf) {
                Ok(0) => return self.finish("the WebSocket's EOF", None),
                Ok(n) => d.push(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return self.finish(format!("the WebSocket's read: {e}"), None),
            }
        }
    }

    fn to_host(&self, follow: &mut Option<Follow>, p: Vec<u8>) -> Result<(), ()> {
        let Some(f) = follow.as_mut() else {
            return self.to_tcp.push(p).map(drop);
        };
        let passing = !f.whole;
        if !passing {
            f.held.extend_from_slice(&p);
        }
        f.splitter.push(&p);
        loop {
            match f.splitter.next_frame() {
                Ok(None) => break,
                Ok(Some(net_wire::Frame::Greeting(_))) => {}
                Ok(Some(net_wire::Frame::Message(m))) => {
                    if !f.whole {
                        if let Ok(Message {
                            from,
                            body: Body::Pong { .. },
                            ..
                        }) = Message::decode(&m)
                        {
                            f.learned = Some(from);
                        }
                        continue;
                    }
                    let rest = f.held.split_off(m.len());
                    let m = std::mem::replace(&mut f.held, rest);
                    if !self.page_pong_answered(&m) {
                        self.to_tcp.push(m)?;
                    }
                }
                Err(e) => {
                    warn!("proxy: the browser's stream: {e:?}; its pings are its own");
                    self.pongs.lock().unwrap().from = None;
                    let held = std::mem::take(&mut f.held);
                    *follow = None;
                    let rest = if passing { p } else { held };
                    return self.to_tcp.push(rest).map(drop);
                }
            }
        }
        if passing {
            if f.splitter.pending() == 0 && f.learned.is_some() {
                f.whole = true;
                let mut pongs = self.pongs.lock().unwrap();
                pongs.from = f.learned;
                return self.to_tcp.push(p).map(drop);
            }
            self.to_tcp.push(p)?;
        }
        Ok(())
    }

    fn page_pong_answered(&self, m: &[u8]) -> bool {
        let Ok(Message {
            from,
            body: Body::Pong { sdl_ticks },
            ..
        }) = Message::decode(m)
        else {
            return false;
        };
        let mut p = self.pongs.lock().unwrap();
        let answered = p.answered.iter().position(|t| *t == sdl_ticks);
        if let Some(i) = answered {
            p.answered.remove(i);
        } else if p.answered.len() >= ANSWERED_KEPT {
            p.answered.pop_front();
        }
        let same = p.from == Some(from);
        p.from = Some(from);
        let drop = answered.is_some() && same;
        if drop {
            self.stats.pongs_dropped.fetch_add(1, Ordering::Relaxed);
        }
        drop
    }

    fn answer_ping(&self, m: &[u8]) {
        let Ok(Message {
            body: Body::Ping { sdl_ticks, .. },
            ..
        }) = Message::decode(m)
        else {
            return;
        };
        let mut p = self.pongs.lock().unwrap();
        let Some(from) = p.from else {
            return;
        };
        if p.answered.len() >= ANSWERED_KEPT {
            return;
        }
        let Ok(pong) = Message::new(TO_HOST, from, Body::Pong { sdl_ticks }).encode() else {
            return;
        };
        p.answered.push_back(sdl_ticks);
        if self.to_tcp.push(pong).is_err() {
            drop(p);
            return self.abort("the TCP stream's buffer passed 1 MiB");
        }
        self.stats.pongs_answered.fetch_add(1, Ordering::Relaxed);
    }

    fn read_tcp(&self) {
        let mut buf = vec![0u8; READ_SIZE];
        let mut tcp = &self.tcp;
        let mut follow = match self.side {
            Side::Server(ServerMode::GameGreeting { .. }) => Some(Splitter::with_greeting()),
            Side::Server(ServerMode::GameNoGreeting) => Some(Splitter::without_greeting()),
            Side::Server(ServerMode::RawTcp) | Side::Client => None,
        };
        loop {
            match tcp.read(&mut buf) {
                Ok(0) => {
                    let close = self.frame(ws::OP_CLOSE, &ws::close_payload(ws::CLOSE_NORMAL));
                    return self.finish("the TCP stream's EOF", Some(close));
                }
                Ok(n) => {
                    self.stats.tcp_to_ws.fetch_add(n as u64, Ordering::Relaxed);
                    if let Some(s) = follow.as_mut() {
                        s.push(&buf[..n]);
                        loop {
                            match s.next_frame() {
                                Ok(Some(net_wire::Frame::Message(m))) => self.answer_ping(&m),
                                Ok(Some(net_wire::Frame::Greeting(_))) => {}
                                Ok(None) => break,
                                Err(_) => {
                                    self.pongs.lock().unwrap().from = None;
                                    follow = None;
                                    break;
                                }
                            }
                        }
                    }
                    let f = self.frame(ws::OP_BINARY, &buf[..n]);
                    self.push_ws(f);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return self.finish(format!("the TCP stream's read: {e}"), None),
            }
        }
    }

    fn write(&self, pipe: &Pipe, mut s: &TcpStream) {
        while let Some(bytes) = pipe.pop() {
            if let Err(e) = s.write_all(&bytes) {
                return self.abort(format!("a write: {e}"));
            }
        }
        let _ = s.shutdown(Shutdown::Both);
    }
}

struct Masks(u64);

impl Masks {
    fn new() -> Masks {
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(std::process::id().into());
        Masks(h.finish() | 1)
    }

    fn next(&mut self) -> [u8; 4] {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 as u32).to_le_bytes()
    }
}

pub fn run_session(ws: TcpStream, tcp: TcpStream, side: Side, early: Vec<u8>) -> Arc<Stats> {
    let read_timeout = match side {
        Side::Server(ServerMode::RawTcp) => Some(RAW_TCP_IDLE_TIMEOUT),
        Side::Server(ServerMode::GameGreeting { .. } | ServerMode::GameNoGreeting)
        | Side::Client => None,
    };
    run_session_with_timeouts(ws, tcp, side, early, read_timeout, SESSION_WRITE_TIMEOUT)
}

fn configure_session_sockets(
    ws: &TcpStream,
    tcp: &TcpStream,
    read_timeout: Option<Duration>,
    write_timeout: Duration,
) {
    let _ = ws.set_read_timeout(read_timeout);
    let _ = tcp.set_read_timeout(read_timeout);
    let _ = ws.set_write_timeout(Some(write_timeout));
    let _ = tcp.set_write_timeout(Some(write_timeout));
    let _ = ws.set_nodelay(true);
    let _ = tcp.set_nodelay(true);
}

fn run_session_with_timeouts(
    ws: TcpStream,
    tcp: TcpStream,
    side: Side,
    early: Vec<u8>,
    read_timeout: Option<Duration>,
    write_timeout: Duration,
) -> Arc<Stats> {
    let stats = Arc::new(Stats::default());
    configure_session_sockets(&ws, &tcp, read_timeout, write_timeout);
    let session = Arc::new(Session {
        ws,
        tcp,
        to_ws: Pipe::new(),
        to_tcp: Pipe::new(),
        side,
        stats: stats.clone(),
        mask: Mutex::new(Masks::new()),
        pongs: Mutex::new(Pongs::default()),
    });
    std::thread::scope(|s| {
        let a = &session;
        let spawns = [
            std::thread::Builder::new().spawn_scoped(s, move || a.read_ws(early)),
            std::thread::Builder::new().spawn_scoped(s, move || a.read_tcp()),
            std::thread::Builder::new().spawn_scoped(s, move || a.write(&a.to_ws, &a.ws)),
            std::thread::Builder::new().spawn_scoped(s, move || a.write(&a.to_tcp, &a.tcp)),
        ];
        if let Some(Err(e)) = spawns.into_iter().find(Result::is_err) {
            a.abort(format!("session thread spawn failed: {e}"));
        }
    });
    stats
}

fn connect_addrs(addrs: &[SocketAddr], timeout: Duration) -> io::Result<TcpStream> {
    if addrs.is_empty() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "no address"));
    }
    let deadline = Instant::now() + timeout;
    let mut last_err = None;
    for addr in addrs {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(last_err
                .unwrap_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "connect timed out")));
        }
        match TcpStream::connect_timeout(addr, remaining) {
            Ok(stream) => return Ok(stream),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::other("connect failed")))
}

fn connect_target(target: &str, timeout: Duration) -> io::Result<TcpStream> {
    let addrs: Vec<SocketAddr> = target.to_socket_addrs()?.collect();
    if addrs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{target}: no address"),
        ));
    }
    connect_addrs(&addrs, timeout)
}

#[derive(Default)]
struct Limits {
    connections: Arc<AtomicUsize>,
    sessions: AtomicUsize,
    downloads: AtomicUsize,
    file_transfers: AtomicUsize,
}

struct Slot<'a>(&'a AtomicUsize);

impl<'a> Slot<'a> {
    fn take(counter: &'a AtomicUsize, max: usize) -> Option<Slot<'a>> {
        counter
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < max).then_some(n + 1)
            })
            .ok()
            .map(|_| Slot(counter))
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

struct OwnedSlot(Arc<AtomicUsize>);

impl OwnedSlot {
    fn take(counter: &Arc<AtomicUsize>, max: usize) -> Option<OwnedSlot> {
        counter
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < max).then_some(n + 1)
            })
            .ok()
            .map(|_| OwnedSlot(counter.clone()))
    }
}

impl Drop for OwnedSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

const MAX_UA_LOG_CHARS: usize = 200;
const MAX_FORWARDED_LOG_CHARS: usize = 128;
const MAX_METHOD_LOG_CHARS: usize = 16;
const MAX_PATH_LOG_CHARS: usize = 256;

fn sanitize_log_field(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}'))
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let truncated: String = collapsed.chars().take(max_chars).collect();
    if truncated.is_empty() {
        "-".to_string()
    } else {
        truncated
    }
}

fn sanitize_forwarded_for(raw: Option<&str>) -> String {
    let Some(raw) = raw else {
        return "-".to_string();
    };
    let no_parens: String = raw.chars().filter(|c| !matches!(c, '(' | ')')).collect();
    sanitize_log_field(&no_parens, MAX_FORWARDED_LOG_CHARS)
}

fn sanitize_user_agent(raw: Option<&str>) -> String {
    let Some(raw) = raw else {
        return "-".to_string();
    };
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| if c == '"' { '\'' } else { c })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let truncated: String = collapsed.chars().take(MAX_UA_LOG_CHARS).collect();
    if truncated.is_empty() {
        "-".to_string()
    } else {
        truncated
    }
}

fn user_agent_log_suffix(req: &Request) -> String {
    let base_path = req.path.split('?').next().unwrap_or("");
    if !matches!(
        base_path,
        "/" | "/index.html" | "/launch" | "/needs" | "/launch-error"
    ) {
        return String::new();
    }
    format!(" ua=\"{}\"", sanitize_user_agent(req.header("user-agent")))
}

fn serve(config: &ProxyConfig, mut s: TcpStream, limits: &Limits, id: u64) {
    let peer = s.peer_addr().ok();
    let _ = s.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
    let (head, early) = match read_head(&mut s) {
        Ok(h) => h,
        Err(e) => return info!("proxy #{id} {peer:?}: no request: {e:#}"),
    };
    let req = match parse_request(&head) {
        Ok(r) => r,
        Err(e) => {
            let _ = s.write_all(&plain_bytes("400 Bad Request", "", "", "text/plain", false));
            return info!("proxy #{id} {peer:?}: a bad request: {e:#}");
        }
    };
    let forwarded = sanitize_forwarded_for(req.header("x-forwarded-for"));
    let log_method = sanitize_log_field(&req.method, MAX_METHOD_LOG_CHARS);
    let log_path = sanitize_log_field(&req.path, MAX_PATH_LOG_CHARS);
    let ua = user_agent_log_suffix(&req);
    let client_ip = resolve_client_ip(
        peer.map(|a| a.ip()),
        req.header("x-forwarded-for"),
        req.header("x-real-ip"),
    );
    let (path_only, query) = split_path_and_query(&req.path);
    let room_routed = room_code_for_ws_request(config, path_only, query).is_some();
    let (target, mode, response) = match answer_with_client(
        config,
        &req,
        limits.sessions.load(Ordering::SeqCst),
        client_ip,
    ) {
        Answer::Plain(r) => {
            let _ = s.write_all(&r);
            let status = String::from_utf8_lossy(&r[9..r.len().min(12)]).into_owned();
            if req.path != "/healthz" {
                info!(
                    "proxy #{id} {peer:?} ({forwarded}): {log_method} {log_path} -> {status}{ua}"
                );
            }
            return;
        }
        Answer::Site { reply, head_only } => {
            let _slot = match &reply {
                Reply::Part { .. } if !head_only => {
                    match Slot::take(&limits.downloads, config.max_downloads) {
                        Some(slot) => Some(slot),
                        None => {
                            let _ = s.write_all(&plain_bytes(
                                "503 Service Unavailable",
                                "Retry-After: 5\r\n",
                                "",
                                "text/plain",
                                false,
                            ));
                            return info!(
                                "site #{id} {peer:?} ({forwarded}): {log_path} -> 503, {} downloads at once",
                                config.max_downloads
                            );
                        }
                    }
                }
                Reply::File { .. } if !head_only => {
                    match Slot::take(&limits.file_transfers, config.max_file_transfers) {
                        Some(slot) => Some(slot),
                        None => {
                            let _ = s.write_all(&plain_bytes(
                                "503 Service Unavailable",
                                "Retry-After: 5\r\n",
                                "",
                                "text/plain",
                                false,
                            ));
                            return info!(
                                "site #{id} {peer:?} ({forwarded}): {log_path} -> 503, {} file transfers at once",
                                config.max_file_transfers
                            );
                        }
                    }
                }
                _ => None,
            };
            let status = reply.status().to_string();
            let _ = s.set_write_timeout(Some(SITE_WRITE_TIMEOUT));
            let sent = match &reply {
                Reply::Bytes { head, body } => s
                    .write_all(head)
                    .and_then(|_| if head_only { Ok(()) } else { s.write_all(body) }),
                Reply::File { head, path } => s.write_all(head).and_then(|_| {
                    if head_only {
                        return Ok(());
                    }
                    let mut f = std::fs::File::open(path)?;
                    io::copy(&mut f, &mut s).map(|_| ())
                }),
                Reply::Part {
                    head,
                    path,
                    start,
                    len,
                } => s.write_all(head).and_then(|_| {
                    if head_only {
                        return Ok(());
                    }
                    use std::io::Seek;
                    let mut f = std::fs::File::open(path)?;
                    f.seek(io::SeekFrom::Start(*start))?;
                    io::copy(&mut f.take(*len), &mut s).map(|_| ())
                }),
            };
            let _ = s.shutdown(Shutdown::Write);
            match sent {
                Ok(()) => info!(
                    "site #{id} {peer:?} ({forwarded}): {log_method} {log_path} -> {status}{ua}"
                ),
                Err(e) => info!(
                    "site #{id} {peer:?} ({forwarded}): {log_method} {log_path} -> {status}{ua}, cut: {e}"
                ),
            }
            return;
        }
        Answer::RoomPlugin {
            control_url,
            slug,
            range,
            head_only,
        } => {
            let _slot = if !head_only {
                match Slot::take(&limits.downloads, config.max_downloads) {
                    Some(slot) => Some(slot),
                    None => {
                        let _ = s.write_all(&plain_bytes(
                            "503 Service Unavailable",
                            "Retry-After: 5\r\n",
                            "",
                            "text/plain",
                            false,
                        ));
                        return info!(
                            "site #{id} {peer:?} ({forwarded}): {log_path} -> 503, {} downloads at once",
                            config.max_downloads
                        );
                    }
                }
            } else {
                None
            };
            let _ = s.set_write_timeout(Some(SITE_WRITE_TIMEOUT));
            let status = stream_room_plugin_from_control(
                &control_url,
                &slug,
                range.as_deref(),
                head_only,
                config.site.effective_max_download_bytes(),
                &mut s,
            );
            let _ = s.shutdown(Shutdown::Write);
            info!("site #{id} {peer:?} ({forwarded}): {log_method} {log_path} -> {status}{ua}");
            return;
        }
        Answer::Upgrade {
            target,
            mode,
            response,
        } => (target, mode, response),
    };
    let Some(_session) = Slot::take(&limits.sessions, config.max_sessions) else {
        let _ = s.write_all(&plain_bytes(
            "503 Service Unavailable",
            "",
            "full\n",
            "text/plain",
            false,
        ));
        return info!("proxy #{id} {peer:?} ({forwarded}): {log_path} -> 503");
    };
    if room_routed
        && !target
            .parse::<SocketAddr>()
            .is_ok_and(|a| a.ip().is_loopback())
    {
        let _ = s.write_all(&plain_bytes(
            "500 Internal Server Error",
            "",
            "invalid room target\n",
            "text/plain",
            false,
        ));
        return warn!("proxy #{id}: blocked non-loopback room target {target:?}");
    }
    let tcp = match connect_target(&target, CONNECT_TIMEOUT) {
        Ok(t) => t,
        Err(e) => {
            let _ = s.write_all(&plain_bytes("502 Bad Gateway", "", "", "text/plain", false));
            return warn!("proxy #{id} {peer:?} ({forwarded}): {target}: {e}");
        }
    };
    let (server_mode, udp_guard) = match mode {
        RouteMode::GameGreeting => {
            let udp = match tcp.local_addr().and_then(|a| UdpSocket::bind((a.ip(), 0))) {
                Ok(u) => u,
                Err(e) => {
                    let _ = s.write_all(&plain_bytes(
                        "500 Internal Server Error",
                        "",
                        "",
                        "text/plain",
                        false,
                    ));
                    return warn!("proxy #{id}: a UDP socket: {e}");
                }
            };
            let udp_port = udp.local_addr().map(|a| a.port()).unwrap_or(0);
            (ServerMode::GameGreeting { udp_port }, Some(udp))
        }
        RouteMode::GameNoGreeting => (ServerMode::GameNoGreeting, None),
        RouteMode::RawTcp => (ServerMode::RawTcp, None),
    };
    if let Err(e) = s.write_all(&response) {
        return info!("proxy #{id} {peer:?}: the 101: {e}");
    }
    match server_mode {
        ServerMode::GameGreeting { udp_port } => info!(
            "proxy #{id} {peer:?} ({forwarded}): {log_path} to {target} ({:?}), UDP port {udp_port}",
            tcp.peer_addr().ok()
        ),
        ServerMode::GameNoGreeting => info!(
            "proxy #{id} {peer:?} ({forwarded}): {log_path} to {target} ({:?}), no-greeting game",
            tcp.peer_addr().ok()
        ),
        ServerMode::RawTcp => info!(
            "proxy #{id} {peer:?} ({forwarded}): {log_path} to {target} ({:?}), raw tcp",
            tcp.peer_addr().ok()
        ),
    }
    let stats = run_session(s, tcp, Side::Server(server_mode), early);
    drop(udp_guard);
    info!(
        "proxy #{id}: closed, {} bytes up, {} down, pings answered {} (the page's pongs dropped {}): {}",
        stats.ws_to_tcp.load(Ordering::Relaxed),
        stats.tcp_to_ws.load(Ordering::Relaxed),
        stats.pongs_answered.load(Ordering::Relaxed),
        stats.pongs_dropped.load(Ordering::Relaxed),
        stats.why.lock().unwrap().as_deref().unwrap_or("?")
    );
}

pub fn run(config: ProxyConfig, listener: TcpListener) -> anyhow::Result<()> {
    let config = Arc::new(config);
    let limits = Arc::new(Limits::default());
    let mut id = 0u64;
    for s in listener.incoming() {
        let mut s = match s {
            Ok(s) => s,
            Err(e) => {
                warn!("proxy: accept: {e}");
                continue;
            }
        };
        let Some(conn_slot) = OwnedSlot::take(&limits.connections, config.max_connections) else {
            let _ = s.set_nonblocking(true);
            let _ = s.write(&plain_bytes(
                "503 Service Unavailable",
                "Retry-After: 5\r\n",
                "busy\n",
                "text/plain",
                false,
            ));
            warn!(
                "proxy: connection limit ({}) reached, refusing {:?}",
                config.max_connections,
                s.peer_addr().ok()
            );
            continue;
        };
        id += 1;
        let (config, limits) = (config.clone(), limits.clone());
        if let Err(e) = std::thread::Builder::new()
            .name(format!("proxy-{id}"))
            .spawn(move || {
                let _conn = conn_slot;
                serve(&config, s, &limits, id);
            })
        {
            warn!("proxy #{id}: failed to spawn connection thread: {e}");
        }
    }
    Ok(())
}

pub fn tunnel(listener: TcpListener, url: &str, once: bool) -> anyhow::Result<()> {
    let rest = url
        .strip_prefix("ws://")
        .ok_or_else(|| anyhow!("{url}: not ws://"))?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (authority, path) = (authority.to_string(), path.to_string());
    for (n, s) in listener.incoming().enumerate() {
        let local = s?;
        let (authority, path) = (authority.clone(), path.clone());
        let spawned = std::thread::Builder::new()
            .name(format!("tunnel-{n}"))
            .spawn(move || match connect_ws(&authority, &path) {
                Ok((ws, early)) => {
                    info!("tunnel #{n}: through ws://{authority}{path}");
                    let stats = run_session(ws, local, Side::Client, early);
                    info!(
                        "tunnel #{n}: closed, {} bytes up, {} down: {}",
                        stats.tcp_to_ws.load(Ordering::Relaxed),
                        stats.ws_to_tcp.load(Ordering::Relaxed),
                        stats.why.lock().unwrap().as_deref().unwrap_or("?")
                    );
                }
                Err(e) => warn!("tunnel #{n}: ws://{authority}{path}: {e:#}"),
            });
        match spawned {
            Ok(t) if once => {
                let _ = t.join();
                break;
            }
            Ok(_) => {}
            Err(e) => {
                warn!("tunnel #{n}: failed to spawn thread: {e}");
                if once {
                    break;
                }
            }
        }
    }
    Ok(())
}

pub fn connect_ws(authority: &str, path: &str) -> anyhow::Result<(TcpStream, Vec<u8>)> {
    let mut s = connect_target(authority, CONNECT_TIMEOUT)?;
    s.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    let mut key = [0u8; 16];
    let mut m = Masks::new();
    for c in key.chunks_mut(4) {
        c.copy_from_slice(&m.next());
    }
    let key = ws::base64(&key);
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: {authority}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    )?;
    let (head, early) = read_head(&mut s)?;
    let text = String::from_utf8_lossy(&head);
    ensure!(
        text.starts_with("HTTP/1.1 101"),
        "{}",
        text.lines().next().unwrap_or("")
    );
    let want = ws::accept_key(&key);
    ensure!(
        text.lines().any(|l| l
            .split_once(':')
            .is_some_and(
                |(n, v)| n.trim().eq_ignore_ascii_case("sec-websocket-accept") && v.trim() == want
            )),
        "a wrong Sec-WebSocket-Accept"
    );
    Ok((s, early))
}

const CONTROL_CALL_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONTROL_BODY: usize = 16 * 1024;

pub fn validate_loopback_control_url(raw: &str) -> anyhow::Result<String> {
    let trimmed = raw.trim();
    ensure!(!trimmed.is_empty(), "rooms_control_url is empty");
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("HTTP://"))
        .ok_or_else(|| anyhow!("rooms_control_url {raw:?}: must use http:// on loopback"))?;
    let authority = rest.strip_suffix('/').unwrap_or(rest);
    ensure!(
        !authority.is_empty()
            && !authority.chars().any(char::is_whitespace)
            && !authority.chars().any(char::is_control)
            && !authority.contains(['/', '\\', '?', '#', '@']),
        "rooms_control_url {raw:?}: must be a clean http://host:port loopback authority"
    );
    let addrs: Vec<SocketAddr> = if let Ok(sa) = authority.parse::<SocketAddr>() {
        vec![sa]
    } else {
        authority
            .to_socket_addrs()
            .map_err(|e| anyhow!("rooms_control_url {raw:?}: {e}"))?
            .collect()
    };
    ensure!(
        !addrs.is_empty() && addrs.iter().all(|a| a.ip().is_loopback() && a.port() > 0),
        "rooms_control_url {raw:?}: non-loopback address is forbidden"
    );
    Ok(format!("http://{authority}"))
}

pub fn validate_public_authority(raw: &str) -> anyhow::Result<String> {
    let (host, port) = mandrake_common::invite_url::parse_host_and_optional_port(raw.trim())
        .map_err(|e| anyhow!("invalid authority {raw:?}: {e}"))?;
    Ok(mandrake_common::invite_url::format_authority(&host, port))
}

fn split_authority_host(authority: &str) -> &str {
    if let Some(close) = authority.find(']')
        && authority.starts_with('[')
    {
        return &authority[..=close];
    }
    authority
        .split_once(':')
        .map_or(authority, |(host, _)| host)
}

fn split_path_and_query(path: &str) -> (&str, &str) {
    let (path_only, query) = path.split_once('?').unwrap_or((path, ""));
    let path_only = path_only.split('#').next().unwrap_or("");
    (path_only, query)
}

fn extract_room_query(query: &str) -> Option<&str> {
    if query.is_empty() {
        return None;
    }
    query.split('&').find_map(|kv| kv.strip_prefix("room="))
}

fn extract_game_query(query: &str) -> Option<&str> {
    query
        .split('&')
        .find_map(|kv| kv.strip_prefix("game="))
        .filter(|g| !g.is_empty())
}

fn room_code_for_ws_request<'a>(
    config: &ProxyConfig,
    path_only: &str,
    query: &'a str,
) -> Option<&'a str> {
    config.rooms_control_url.as_ref()?;
    if path_only != config.path && path_only != "/" {
        return None;
    }
    match extract_room_query(query) {
        Some(room) => Some(room),
        None if extract_game_query(query).is_some() => None,
        None => Some(DEFAULT_LOBBY_ROOM),
    }
}

fn resolve_client_ip(peer: Option<IpAddr>, xff: Option<&str>, x_real_ip: Option<&str>) -> IpAddr {
    let peer_ip = peer.unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
    if !peer_ip.is_loopback() {
        return peer_ip;
    }
    if let Some(raw) = x_real_ip
        && let Ok(ip) = raw.trim().parse::<IpAddr>()
    {
        return ip;
    }
    if let Some(raw) = xff
        && let Some(first) = raw.split(',').next()
        && let Ok(ip) = first.trim().parse::<IpAddr>()
    {
        return ip;
    }
    peer_ip
}

struct RoomControlFailure {
    status_line: &'static str,
    title: &'static str,
    code: &'static str,
    message: String,
    extra_headers: String,
    retry_after_secs: Option<u64>,
    max_rooms: Option<usize>,
}

impl RoomControlFailure {
    fn from_room_error(err: RoomError) -> Box<Self> {
        let extra_headers = err.extra_headers();
        let (title, retry_after_secs, max_rooms) = match &err {
            RoomError::InvalidCode(_) => ("Invalid Room Code", None, None),
            RoomError::RateLimited { retry_after_secs } => {
                ("Too Many Requests", Some(*retry_after_secs), None)
            }
            RoomError::Full { max_rooms } => ("Server Full", None, Some(*max_rooms)),
            RoomError::WorkerFailed(_) => ("Room Unavailable", None, None),
            RoomError::Stopped => ("Server Shutting Down", None, None),
        };
        Box::new(Self {
            status_line: err.status_line(),
            title,
            code: err.code(),
            message: err.to_string(),
            extra_headers,
            retry_after_secs,
            max_rooms,
        })
    }

    fn new(
        status_line: &'static str,
        title: &'static str,
        code: &'static str,
        message: impl Into<String>,
    ) -> Box<Self> {
        Box::new(Self {
            status_line,
            title,
            code,
            message: message.into(),
            extra_headers: String::new(),
            retry_after_secs: None,
            max_rooms: None,
        })
    }

    fn to_json(&self) -> String {
        if let Some(retry) = self.retry_after_secs {
            format!(
                "{{\"error\":{},\"retry_after_secs\":{retry},\"message\":{}}}",
                json_string(self.code),
                json_string(&self.message),
            )
        } else if let Some(max_rooms) = self.max_rooms {
            format!(
                "{{\"error\":{},\"max_rooms\":{max_rooms},\"message\":{}}}",
                json_string(self.code),
                json_string(&self.message),
            )
        } else {
            format!(
                "{{\"error\":{},\"message\":{}}}",
                json_string(self.code),
                json_string(&self.message),
            )
        }
    }

    fn plain_message(&self) -> String {
        format!("{}\n", self.message)
    }
}

fn resolve_room_via_control(
    control_url: &str,
    raw_room: &str,
    client_ip: IpAddr,
    use_post: bool,
) -> Result<RoomResolution, Box<RoomControlFailure>> {
    let room = validate_room_code(raw_room).map_err(RoomControlFailure::from_room_error)?;
    let validated_url = validate_loopback_control_url(control_url).map_err(|e| {
        RoomControlFailure::new(
            "500 Internal Server Error",
            "Configuration Error",
            "invalid_control_url",
            e.to_string(),
        )
    })?;
    let authority = validated_url
        .strip_prefix("http://")
        .unwrap_or(&validated_url);
    let addrs: Vec<SocketAddr> = match authority.parse::<SocketAddr>() {
        Ok(sa) if sa.ip().is_loopback() => vec![sa],
        _ => authority
            .to_socket_addrs()
            .map(|it| it.filter(|a| a.ip().is_loopback()).collect())
            .unwrap_or_default(),
    };
    let mut stream = connect_addrs(&addrs, CONTROL_CALL_TIMEOUT).map_err(|e| {
        RoomControlFailure::new(
            "502 Bad Gateway",
            "Room Server Unavailable",
            "control_unreachable",
            format!("Could not reach room manager: {e}"),
        )
    })?;
    let _ = stream.set_read_timeout(Some(CONTROL_CALL_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CONTROL_CALL_TIMEOUT));
    let method = if use_post { "POST" } else { "GET" };
    let req_bytes = format!(
        "{method} /api/rooms/{room} HTTP/1.1\r\nHost: {authority}\r\nX-Client-IP: {client_ip}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req_bytes.as_bytes()).map_err(|e| {
        RoomControlFailure::new(
            "502 Bad Gateway",
            "Room Server Unavailable",
            "control_io_error",
            format!("Room control write failed: {e}"),
        )
    })?;
    let (head_bytes, mut body) =
        read_head_within(&mut stream, CONTROL_CALL_TIMEOUT).map_err(|e| {
            RoomControlFailure::new(
                "502 Bad Gateway",
                "Room Server Unavailable",
                "control_bad_response",
                format!("Room control response failed: {e}"),
            )
        })?;
    let head_str = String::from_utf8_lossy(&head_bytes);
    let mut lines = head_str.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(502);
    let mut content_len: Option<usize> = None;
    let mut retry_after_hdr: Option<u64> = None;
    for line in lines {
        if let Some((name, val)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                content_len = val.trim().parse::<usize>().ok();
            } else if name.trim().eq_ignore_ascii_case("retry-after") {
                retry_after_hdr = val.trim().parse::<u64>().ok();
            }
        }
    }
    let target_len = content_len
        .unwrap_or(MAX_CONTROL_BODY)
        .min(MAX_CONTROL_BODY);
    if body.len() > MAX_CONTROL_BODY {
        body.truncate(MAX_CONTROL_BODY);
    }
    let mut buf = [0u8; 2048];
    while body.len() < target_len {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let take = n.min(MAX_CONTROL_BODY - body.len());
                body.extend_from_slice(&buf[..take]);
                if content_len.is_some() && body.len() >= target_len {
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    let parsed = mandrake_common::invite_url::parse_room_control_json(&body).map_err(|e| {
        RoomControlFailure::new(
            "502 Bad Gateway",
            "Room Server Unavailable",
            "control_bad_json",
            format!("Invalid room control JSON: {e}"),
        )
    })?;
    if matches!(status_code, 200 | 201) {
        let parsed_room = parsed
            .room
            .as_deref()
            .and_then(|r| validate_room_code(r).ok())
            .unwrap_or(room);
        let port = parsed.port.ok_or_else(|| {
            RoomControlFailure::new(
                "502 Bad Gateway",
                "Room Server Unavailable",
                "control_missing_port",
                "Room manager response omitted a valid port",
            )
        })?;
        let created = parsed.created.unwrap_or(status_code == 201);
        let players = parsed.players.unwrap_or(0);
        let max_players = parsed.max_players.unwrap_or(16);
        return Ok(RoomResolution {
            room: parsed_room,
            port,
            created,
            players,
            max_players,
        });
    }
    let msg = parsed
        .message
        .unwrap_or_else(|| "Room request rejected.".to_owned());
    let max_rooms = parsed.max_rooms;
    let retry = retry_after_hdr.or(parsed.retry_after_secs);
    match status_code {
        400 => Err(RoomControlFailure::new(
            "400 Bad Request",
            "Invalid Room Code",
            "invalid_room_code",
            msg,
        )),
        429 => {
            let wait = retry.unwrap_or(10).max(1);
            Err(Box::new(RoomControlFailure {
                status_line: "429 Too Many Requests",
                title: "Too Many Requests",
                code: "rate_limited",
                message: msg,
                extra_headers: format!("Retry-After: {wait}\r\n"),
                retry_after_secs: Some(wait),
                max_rooms: None,
            }))
        }
        _ => Err(Box::new(RoomControlFailure {
            status_line: "503 Service Unavailable",
            title: "Server Full",
            code: "server_full",
            message: msg,
            extra_headers: "Retry-After: 5\r\n".to_owned(),
            retry_after_secs: None,
            max_rooms,
        })),
    }
}

fn stream_room_plugin_from_control(
    control_url: &str,
    slug: &str,
    range: Option<&str>,
    head_only: bool,
    max_bytes: u64,
    out: &mut TcpStream,
) -> String {
    let Ok(validated_url) = validate_loopback_control_url(control_url) else {
        let _ = out.write_all(&plain_bytes(
            "500 Internal Server Error",
            "Cache-Control: no-store\r\n",
            "invalid control url\n",
            "text/plain",
            head_only,
        ));
        return "500".to_owned();
    };
    let authority = validated_url
        .strip_prefix("http://")
        .unwrap_or(&validated_url);
    let addrs: Vec<SocketAddr> = match authority.parse::<SocketAddr>() {
        Ok(sa) if sa.ip().is_loopback() => vec![sa],
        _ => authority
            .to_socket_addrs()
            .map(|it| it.filter(|a| a.ip().is_loopback()).collect())
            .unwrap_or_default(),
    };
    let Ok(mut ctrl) = connect_addrs(&addrs, CONTROL_CALL_TIMEOUT) else {
        let _ = out.write_all(&plain_bytes(
            "502 Bad Gateway",
            "Cache-Control: no-store\r\n",
            "",
            "text/plain",
            head_only,
        ));
        return "502".to_owned();
    };
    let _ = ctrl.set_read_timeout(Some(SITE_WRITE_TIMEOUT));
    let _ = ctrl.set_write_timeout(Some(CONTROL_CALL_TIMEOUT));
    let method = if head_only { "HEAD" } else { "GET" };
    let range_hdr = range
        .filter(|r| !r.contains(['\r', '\n']))
        .map_or_else(String::new, |r| format!("Range: {r}\r\n"));
    let req = format!(
        "{method} /internal/plugins/{slug} HTTP/1.1\r\nHost: {authority}\r\n{range_hdr}Connection: close\r\n\r\n"
    );
    if ctrl.write_all(req.as_bytes()).is_err() {
        let _ = out.write_all(&plain_bytes(
            "502 Bad Gateway",
            "Cache-Control: no-store\r\n",
            "",
            "text/plain",
            head_only,
        ));
        return "502".to_owned();
    }
    let Ok((head_bytes, early)) = read_head_within(&mut ctrl, CONTROL_CALL_TIMEOUT) else {
        let _ = out.write_all(&plain_bytes(
            "502 Bad Gateway",
            "Cache-Control: no-store\r\n",
            "",
            "text/plain",
            head_only,
        ));
        return "502".to_owned();
    };
    let head_str = String::from_utf8_lossy(&head_bytes);
    let status_line = head_str.lines().next().unwrap_or("");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("502")
        .to_owned();
    let content_len = head_str.lines().find_map(|line| {
        let (name, val) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("content-length")
            .then(|| val.trim().parse::<u64>().ok())
            .flatten()
    });
    if content_len.is_some_and(|len| len > max_bytes) {
        let _ = out.write_all(&plain_bytes(
            "404 Not Found",
            "Cache-Control: no-store\r\n",
            "",
            "text/plain",
            head_only,
        ));
        return "404".to_owned();
    }
    if out.write_all(&head_bytes).is_err() {
        return status;
    }
    if head_only {
        return status;
    }
    let allowed = content_len.unwrap_or(max_bytes).min(max_bytes);
    let early_take = (early.len() as u64).min(allowed) as usize;
    if early_take > 0 && out.write_all(&early[..early_take]).is_err() {
        return status;
    }
    let remaining = allowed.saturating_sub(early_take as u64);
    if remaining > 0 {
        let _ = io::copy(&mut ctrl.take(remaining), out);
    }
    status
}

fn public_authority_and_scheme(
    config: &ProxyConfig,
    req: &Request,
    client_is_loopback_peer: bool,
) -> (String, &'static str) {
    let authority = config
        .public_host
        .clone()
        .or_else(|| {
            if client_is_loopback_peer
                && let Some(raw) = req.header("x-forwarded-host")
                && let Ok(valid) = validate_public_authority(raw)
            {
                return Some(valid);
            }
            req.header("host")
                .and_then(|raw| validate_public_authority(raw).ok())
        })
        .unwrap_or_else(|| "127.0.0.1".to_owned());
    let scheme = if client_is_loopback_peer && let Some(proto) = req.header("x-forwarded-proto") {
        if proto.trim().eq_ignore_ascii_case("http") {
            "http"
        } else {
            "https"
        }
    } else {
        let host_only = split_authority_host(&authority);
        if host_only == "localhost" || host_only == "127.0.0.1" || host_only == "[::1]" {
            "http"
        } else {
            "https"
        }
    };
    (authority, scheme)
}

fn handle_public_room_api(
    config: &ProxyConfig,
    control_url: &str,
    req: &Request,
    raw_room: &str,
    client_ip: IpAddr,
    head_only: bool,
) -> Answer {
    let use_post = req.method == "POST";
    match resolve_room_via_control(control_url, raw_room, client_ip, use_post) {
        Ok(res) => {
            let (authority, scheme) =
                public_authority_and_scheme(config, req, client_ip.is_loopback());
            let host_only = split_authority_host(&authority);
            let ws_path = format!("{}?room={}", config.path, res.room);
            let deep_link = format!("mandrake://join/{authority}/{}", res.room);
            let invite_url = format!("{scheme}://{authority}/join/{}", res.room);
            let tcp_address = format!("{host_only}:{}", res.port);
            let body = format!(
                "{{\"room\":{},\"port\":{},\"created\":{},\"players\":{},\"max_players\":{},\"ws_path\":{},\"deep_link\":{},\"invite_url\":{},\"tcp_address\":{}}}\n",
                json_string(&res.room),
                res.port,
                res.created,
                res.players,
                res.max_players,
                json_string(&ws_path),
                json_string(&deep_link),
                json_string(&invite_url),
                json_string(&tcp_address),
            );
            let status = if res.created { "201 Created" } else { "200 OK" };
            plain(
                status,
                "Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n",
                &body,
                "application/json",
                head_only,
            )
        }
        Err(err) => plain(
            err.status_line,
            &format!(
                "{}Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n",
                err.extra_headers
            ),
            &format!("{}\n", err.to_json()),
            "application/json",
            head_only,
        ),
    }
}

fn handle_join_page(
    config: &ProxyConfig,
    control_url: &str,
    req: &Request,
    raw_room: &str,
    client_ip: IpAddr,
    head_only: bool,
) -> Answer {
    match resolve_room_via_control(control_url, raw_room, client_ip, false) {
        Ok(res) => {
            let (authority, scheme) =
                public_authority_and_scheme(config, req, client_ip.is_loopback());
            let host_only = split_authority_host(&authority);
            let invite_url = format!("{scheme}://{authority}/join/{}", res.room);
            let deep_link = format!("mandrake://join/{authority}/{}", res.room);
            let tcp_address = format!("{host_only}:{}", res.port);
            let html = site::render_join_page(
                &res.room,
                res.created,
                res.players,
                res.max_players,
                &invite_url,
                &deep_link,
                &tcp_address,
            );
            plain(
                "200 OK",
                "Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n",
                &html,
                "text/html; charset=utf-8",
                head_only,
            )
        }
        Err(err) => {
            let html = site::render_join_error_page(err.title, &err.message);
            plain(
                err.status_line,
                &format!(
                    "{}Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n",
                    err.extra_headers
                ),
                &html,
                "text/html; charset=utf-8",
                head_only,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn config(target: &str) -> ProxyConfig {
        ProxyConfig::parse(&format!(
            "listen = \"127.0.0.1:0\"\ntarget = \"{target}\"\n[targets]\nother = \"10.1.2.3:3453\"\n"
        ))
        .unwrap()
    }

    #[test]
    fn a_head_must_arrive_whole_within_the_limit() {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let a = l.local_addr().unwrap();
        let trickle = std::thread::spawn(move || {
            let mut c = TcpStream::connect(a).unwrap();
            let head = format!("GET / HTTP/1.1\r\nHost: x\r\nX-Pad: {}\r\n", "p".repeat(75));
            for b in head.as_bytes() {
                if c.write_all(&[*b]).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(40));
            }
        });
        let (mut s, _) = l.accept().unwrap();
        let t0 = Instant::now();
        let e = read_head_within(&mut s, Duration::from_millis(300)).unwrap_err();
        assert!(t0.elapsed() < Duration::from_millis(2500), "{e:#}");
        let e = format!("{e:#}");
        assert!(
            [
                "no whole head",
                "timed out",
                "temporarily unavailable",
                "period of time",
                "10060",
            ]
            .iter()
            .any(|w| e.contains(w)),
            "{e}"
        );
        drop(s);
        trickle.join().unwrap();
        let sender = std::thread::spawn(move || {
            let mut c = TcpStream::connect(a).unwrap();
            c.write_all(b"GET / HTTP/1.1\r\n\r\nrest").unwrap();
            std::thread::sleep(Duration::from_millis(100));
        });
        let (mut s, _) = l.accept().unwrap();
        let (head, rest) = read_head_within(&mut s, Duration::from_secs(5)).unwrap();
        assert_eq!(&head[..], b"GET / HTTP/1.1\r\n\r\n");
        assert!(b"rest".starts_with(&rest), "{rest:?}");
        sender.join().unwrap();
    }

    #[test]
    fn targets_come_from_the_config_only() {
        let c = config("127.0.0.1:3453");
        assert_eq!(c.route("/myth2-ws"), Some("127.0.0.1:3453"));
        assert_eq!(c.route("/"), Some("127.0.0.1:3453"));
        assert_eq!(c.route("/myth2-ws/other"), Some("10.1.2.3:3453"));
        assert_eq!(c.route("/myth2-ws?game=other"), Some("10.1.2.3:3453"));
        assert_eq!(c.route("/?game=other&x=1"), Some("10.1.2.3:3453"));
        for bad in [
            "/myth2-ws/none",
            "/myth2-ws?game=8.8.8.8:3453",
            "/myth2-ws/other/x",
            "/myth2-wsx",
            "/x",
            "/myth2-ws/",
        ] {
            assert_eq!(c.route(bad), None, "{bad}");
        }
        assert!(ProxyConfig::parse("nope = 1").is_err());
    }

    #[test]
    fn the_handshake_answers_with_the_accept_key() {
        let c = config("127.0.0.1:3453");
        let head = b"GET /myth2-ws HTTP/1.1\r\nHost: x\r\nUpgrade: WebSocket\r\nConnection: keep-alive, Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: myth2, other\r\n\r\n";
        let req = parse_request(&head[..head.len() - 4]).unwrap();
        let Answer::Upgrade {
            target,
            mode,
            response,
        } = answer(&c, &req, 0)
        else {
            panic!("no upgrade");
        };
        assert_eq!(target, "127.0.0.1:3453");
        assert_eq!(mode, RouteMode::GameGreeting);
        let r = String::from_utf8(response).unwrap();
        assert!(r.starts_with("HTTP/1.1 101 "), "{r}");
        assert!(r.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n"));
        assert!(r.contains("Sec-WebSocket-Protocol: myth2\r\n"));
        let status = |a: Answer| match a {
            Answer::Plain(r) => String::from_utf8(r[9..12].to_vec()).unwrap(),
            Answer::Upgrade { .. } => "101".into(),
            Answer::Site { reply, .. } => reply.status().to_string(),
            Answer::RoomPlugin { .. } => "room-plugin".into(),
        };
        assert_eq!(status(answer(&c, &req, 64)), "503");
        let mut no_key = req.clone();
        no_key.headers.retain(|(n, _)| n != "sec-websocket-key");
        assert_eq!(status(answer(&c, &no_key, 0)), "400");
        let mut elsewhere = req.clone();
        elsewhere.path = "/myth2-ws/8.8.8.8".into();
        assert_eq!(status(answer(&c, &elsewhere, 0)), "404");
        let plain_get = parse_request(b"GET /myth2-ws HTTP/1.1\r\nHost: x").unwrap();
        assert_eq!(status(answer(&c, &plain_get, 0)), "426");
        let health = parse_request(b"GET /healthz HTTP/1.1").unwrap();
        assert_eq!(status(answer(&c, &health, 3)), "200");
    }

    #[test]
    fn the_site_and_the_websocket_share_the_port() {
        let base = std::env::temp_dir().join(format!("m2-proxy-site-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("web")).unwrap();
        std::fs::create_dir_all(base.join("game/tags")).unwrap();
        std::fs::write(base.join("web/index.html"), "<p>myth</p>").unwrap();
        std::fs::write(base.join("game/tags/small install"), "abc").unwrap();
        let mut c = config("127.0.0.1:3453");
        c.site = ProxyConfig::parse(&format!(
            "web_root = '{0}/web'\ngame_dir = '{0}/game'\n",
            base.display()
        ))
        .unwrap()
        .site;
        let get = |path: &str, extra: &str| {
            parse_request(format!("GET {path} HTTP/1.1\r\nHost: x{extra}").as_bytes()).unwrap()
        };
        assert!(matches!(answer(&c, &get("/", ""), 0), Answer::Site { .. }));
        let up = "\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: a2V5\r\nSec-WebSocket-Version: 13";
        assert!(matches!(
            answer(&c, &get("/", up), 0),
            Answer::Upgrade { .. }
        ));
        assert!(matches!(
            answer(&c, &get("/myth2-ws", ""), 0),
            Answer::Plain(_)
        ));
        let mut head = get("/", "");
        head.method = "HEAD".into();
        assert!(matches!(
            answer(&c, &head, 0),
            Answer::Site {
                head_only: true,
                ..
            }
        ));

        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let a = l.local_addr().unwrap();
        std::thread::spawn(move || run(c, l));
        let fetch = |path: &str| {
            let mut s = TcpStream::connect(a).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        };
        let page = fetch("/");
        assert!(page.starts_with("HTTP/1.1 200 OK\r\n"), "{page}");
        assert!(page.ends_with("\r\n\r\n<p>myth</p>"), "{page}");
        let list = fetch("/game/list");
        assert!(
            list.contains("[{\"path\":\"tags/small install\",\"size\":3,"),
            "{list}"
        );
        let tags = fetch("/game/tags/small%20install");
        assert!(tags.ends_with("\r\n\r\nabc"), "{tags}");
        std::fs::remove_dir_all(base).unwrap();
    }

    fn proxy(target: SocketAddr) -> SocketAddr {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let a = l.local_addr().unwrap();
        std::thread::spawn(move || run(config(&target.to_string()), l));
        a
    }

    fn read_frame(s: &mut TcpStream, d: &mut Decoder) -> Frame {
        let mut b = [0u8; 4096];
        loop {
            if let Some(f) = d.next_frame().unwrap() {
                return f;
            }
            let n = s.read(&mut b).unwrap();
            assert!(n > 0, "EOF");
            d.push(&b[..n]);
        }
    }

    #[test]
    fn bytes_pass_unchanged_but_the_greeting_ping_close_and_the_cap() {
        let up = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let p = proxy(up.local_addr().unwrap());
        let (mut ws, early) = connect_ws(&p.to_string(), "/myth2-ws").unwrap();
        assert!(early.is_empty());
        let (mut host, _) = up.accept().unwrap();
        host.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let key = Some([0x11, 0x22, 0x33, 0x44]);
        ws.write_all(&ws::encode(ws::OP_BINARY, &[0xff], key))
            .unwrap();
        ws.write_all(&ws::encode(ws::OP_BINARY, &[0xee, 1, 2, 3], key))
            .unwrap();
        let mut got = [0u8; 5];
        host.read_exact(&mut got).unwrap();
        let port = u16::from_be_bytes([got[0], got[1]]);
        assert_ne!(port, 0xffee, "the greeting is replaced");
        assert_ne!(port, 0);
        assert_eq!(&got[2..], &[1, 2, 3]);
        assert!(UdpSocket::bind((Ipv4Addr::LOCALHOST, port)).is_err());
        host.write_all(&[0xff, 0xee, 9, 9]).unwrap();
        let mut d = Decoder::new(false);
        assert_eq!(
            read_frame(&mut ws, &mut d),
            Frame::Data(vec![0xff, 0xee, 9, 9])
        );
        ws.write_all(&ws::encode(ws::OP_PING, b"x", key)).unwrap();
        assert_eq!(read_frame(&mut ws, &mut d), Frame::Pong);
        ws.write_all(&ws::encode(ws::OP_CLOSE, &ws::close_payload(1000), key))
            .unwrap();
        assert_eq!(read_frame(&mut ws, &mut d), Frame::Close(Some(1000)));
        let mut rest = Vec::new();
        host.read_to_end(&mut rest).unwrap();
        assert!(rest.is_empty());

        let (mut ws, _) = connect_ws(&p.to_string(), "/").unwrap();
        let (host, _) = up.accept().unwrap();
        drop(host);
        let mut d = Decoder::new(false);
        assert_eq!(read_frame(&mut ws, &mut d), Frame::Close(Some(1000)));

        let (mut ws, _) = connect_ws(&p.to_string(), "/").unwrap();
        let (_host, _) = up.accept().unwrap();
        ws.write_all(&ws::encode(ws::OP_BINARY, b"ab", None))
            .unwrap();
        let mut d = Decoder::new(false);
        assert_eq!(read_frame(&mut ws, &mut d), Frame::Close(Some(1002)));

        let (ws, _) = connect_ws(&p.to_string(), "/").unwrap();
        let (mut host, _) = up.accept().unwrap();
        host.set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        host.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let chunk = vec![7u8; 65536];
        let mut sent = 0usize;
        while let Ok(n) = host.write(&chunk) {
            sent += n;
            assert!(sent < 64 << 20, "never closed");
        }
        assert!(sent > BUFFER_CAP, "{sent} bytes");
        let mut b = [0u8; 16];
        assert!(
            match host.read(&mut b) {
                Ok(0) => true,
                Err(e) => matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionReset
                        | io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::BrokenPipe
                ),
                Ok(_) => false,
            },
            "the proxy closed the host's side"
        );
        drop(ws);
    }

    #[test]
    fn the_proxy_answers_the_hosts_pings_for_the_page() {
        let up = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let p = proxy(up.local_addr().unwrap());
        let (mut ws, _) = connect_ws(&p.to_string(), "/myth2-ws").unwrap();
        let (mut host, _) = up.accept().unwrap();
        host.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let key = Some([1, 2, 3, 4]);
        let enc = |to: u8, from: u8, body: Body| Message::new(to, from, body).encode().unwrap();
        let ping = |ticks: u32| {
            enc(
                0xff,
                0,
                Body::Ping {
                    sdl_ticks: ticks,
                    latencies: vec![0; 8],
                },
            )
        };
        let pong = |ticks: u32| enc(TO_HOST, 3, Body::Pong { sdl_ticks: ticks });
        let chat = enc(TO_HOST, 3, Body::ServerCommand(7));
        let mut ws2 = ws.try_clone().unwrap();
        let mut d = Decoder::new(false);
        let mut to_page = |host: &mut TcpStream, bytes: &[u8], seen: &[u8]| {
            host.write_all(bytes).unwrap();
            let mut got = Vec::new();
            while got.len() < seen.len() {
                match read_frame(&mut ws, &mut d) {
                    Frame::Data(b) => got.extend(b),
                    f => panic!("{f:?}"),
                }
            }
            assert_eq!(got, seen);
        };
        ws2.write_all(&ws::encode(ws::OP_BINARY, &[0, 0], key))
            .unwrap();
        let mut got = [0u8; 2];
        host.read_exact(&mut got).unwrap();
        to_page(&mut host, &[0x0d, 0x7d], &[0x0d, 0x7d]);
        to_page(&mut host, &ping(100), &ping(100));
        ws2.write_all(&ws::encode(ws::OP_BINARY, &pong(100), key))
            .unwrap();
        let mut got = vec![0u8; pong(100).len()];
        host.read_exact(&mut got).unwrap();
        assert_eq!(got, pong(100));
        to_page(&mut host, &ping(200), &ping(200));
        let mut got = vec![0u8; pong(200).len()];
        host.read_exact(&mut got).unwrap();
        assert_eq!(got, pong(200));
        let mut late = pong(200);
        late.extend_from_slice(&chat[..3]);
        ws2.write_all(&ws::encode(ws::OP_BINARY, &late, key))
            .unwrap();
        ws2.write_all(&ws::encode(ws::OP_BINARY, &chat[3..], key))
            .unwrap();
        let mut got = vec![0u8; chat.len()];
        host.read_exact(&mut got).unwrap();
        assert_eq!(got, chat);
        let third = ping(300);
        host.write_all(&third[..5]).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        to_page(&mut host, &third[5..], &third);
        let mut got = vec![0u8; pong(300).len()];
        host.read_exact(&mut got).unwrap();
        assert_eq!(got, pong(300));
        ws2.write_all(&ws::encode(ws::OP_BINARY, &pong(300), key))
            .unwrap();
        ws2.write_all(&ws::encode(ws::OP_CLOSE, &ws::close_payload(1000), key))
            .unwrap();
        let mut rest = Vec::new();
        host.read_to_end(&mut rest).unwrap();
        assert!(rest.is_empty(), "{rest:?}");
    }

    #[test]
    fn root_path_routes_named_targets_and_head_omits_plain_body() {
        let c = ProxyConfig::parse(
            "path = \"/\"\ntarget = \"127.0.0.1:3453\"\n[targets]\nother = \"10.1.2.3:3453\"\n",
        )
        .unwrap();
        assert_eq!(c.route("/"), Some("127.0.0.1:3453"));
        assert_eq!(c.route("/other"), Some("10.1.2.3:3453"));
        assert_eq!(c.route("/?game=other"), Some("10.1.2.3:3453"));
        for bad in ["/none", "/other/x", "//other", "/other?game=other"] {
            assert_eq!(c.route(bad), None, "{bad}");
        }

        for path in ["/healthz", "/none", "/"] {
            let req = parse_request(format!("HEAD {path} HTTP/1.1\r\nHost: x").as_bytes()).unwrap();
            let Answer::Plain(resp) = answer(&c, &req, 0) else {
                panic!("expected Plain for HEAD {path}");
            };
            let text = String::from_utf8(resp).unwrap();
            assert!(
                text.ends_with("\r\n\r\n"),
                "HEAD {path} sent body: {text:?}"
            );
            assert!(text.contains("Content-Length: "), "{text:?}");
        }
    }

    #[test]
    fn session_cap_is_enforced_with_slot_and_released_on_close() {
        let up = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let target = up.local_addr().unwrap();
        let cfg = ProxyConfig::parse(&format!(
            "listen = \"127.0.0.1:0\"\ntarget = \"{target}\"\nmax_sessions = 1\n"
        ))
        .unwrap();
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || run(cfg, l));

        let (ws1, _) = connect_ws(&addr.to_string(), "/myth2-ws").unwrap();
        let (host1, _) = up.accept().unwrap();
        let err = connect_ws(&addr.to_string(), "/myth2-ws").unwrap_err();
        assert!(format!("{err:#}").contains("503"), "{err:#}");

        drop(ws1);
        drop(host1);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match connect_ws(&addr.to_string(), "/myth2-ws") {
                Ok((ws2, _)) => {
                    drop(ws2);
                    break;
                }
                Err(e) if Instant::now() < deadline => {
                    let _ = e;
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("slot not released after close: {e:#}"),
            }
        }
    }

    #[test]
    fn stalled_page_stops_proxy_pongs_and_resumes_when_page_pongs() {
        let up = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let p = proxy(up.local_addr().unwrap());
        let (mut ws, _) = connect_ws(&p.to_string(), "/myth2-ws").unwrap();
        let (mut host, _) = up.accept().unwrap();
        host.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let key = Some([1, 2, 3, 4]);
        let enc = |to: u8, from: u8, body: Body| Message::new(to, from, body).encode().unwrap();
        let ping = |ticks: u32| {
            enc(
                0xff,
                0,
                Body::Ping {
                    sdl_ticks: ticks,
                    latencies: vec![0; 8],
                },
            )
        };
        let pong = |ticks: u32| enc(TO_HOST, 3, Body::Pong { sdl_ticks: ticks });
        let mut ws2 = ws.try_clone().unwrap();
        let mut d = Decoder::new(false);

        ws2.write_all(&ws::encode(ws::OP_BINARY, &[0, 0], key))
            .unwrap();
        let mut got = [0u8; 2];
        host.read_exact(&mut got).unwrap();
        host.write_all(&[0x0d, 0x7d]).unwrap();
        let _ = read_frame(&mut ws, &mut d);

        let p0 = ping(1);
        host.write_all(&p0).unwrap();
        let mut seen = Vec::new();
        while seen.len() < p0.len() {
            if let Frame::Data(b) = read_frame(&mut ws, &mut d) {
                seen.extend(b);
            }
        }
        ws2.write_all(&ws::encode(ws::OP_BINARY, &pong(1), key))
            .unwrap();
        let mut buf = vec![0u8; pong(1).len()];
        host.read_exact(&mut buf).unwrap();
        assert_eq!(buf, pong(1));

        for i in 0..ANSWERED_KEPT as u32 {
            let tick = 100 + i;
            host.write_all(&ping(tick)).unwrap();
            let mut got = vec![0u8; pong(tick).len()];
            host.read_exact(&mut got).unwrap();
            assert_eq!(got, pong(tick));
        }
        let stalled_tick = 100 + ANSWERED_KEPT as u32;
        host.write_all(&ping(stalled_tick)).unwrap();
        host.set_read_timeout(Some(Duration::from_millis(150)))
            .unwrap();
        let mut extra = [0u8; 32];
        assert!(
            host.read(&mut extra).is_err(),
            "proxy should stop answering pings once ANSWERED_KEPT go unanswered by the page"
        );

        host.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        ws2.write_all(&ws::encode(ws::OP_BINARY, &pong(100), key))
            .unwrap();
        let marker = enc(TO_HOST, 3, Body::ServerCommand(9));
        ws2.write_all(&ws::encode(ws::OP_BINARY, &marker, key))
            .unwrap();
        let mut got = vec![0u8; marker.len()];
        host.read_exact(&mut got).unwrap();
        assert_eq!(got, marker);

        let resumed_tick = stalled_tick + 1;
        host.write_all(&ping(resumed_tick)).unwrap();
        let mut got = vec![0u8; pong(resumed_tick).len()];
        host.read_exact(&mut got).unwrap();
        assert_eq!(got, pong(resumed_tick));
    }

    #[test]
    fn connection_cap_rejects_excess_without_spawning_and_releases_on_close() {
        let cfg = ProxyConfig::parse(
            "listen = \"127.0.0.1:0\"\ntarget = \"127.0.0.1:3453\"\nmax_connections = 2\n",
        )
        .unwrap();
        assert_eq!(cfg.max_connections, 2);
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || run(cfg, l));

        let c1 = TcpStream::connect(addr).unwrap();
        let c2 = TcpStream::connect(addr).unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_503 = false;
        while Instant::now() < deadline {
            let mut c3 = TcpStream::connect(addr).unwrap();
            c3.set_read_timeout(Some(Duration::from_millis(500)))
                .unwrap();
            let mut resp = String::new();
            let _ = c3.read_to_string(&mut resp);
            if resp.starts_with("HTTP/1.1 503 ") {
                saw_503 = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            saw_503,
            "3rd connection must get 503 when max_connections=2"
        );

        drop(c1);
        let mut recovered = false;
        while Instant::now() < deadline {
            let mut c4 = TcpStream::connect(addr).unwrap();
            c4.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let _ = c4.write_all(b"GET /healthz HTTP/1.1\r\nHost: x\r\n\r\n");
            let mut resp = String::new();
            let _ = c4.read_to_string(&mut resp);
            if resp.starts_with("HTTP/1.1 200 ") {
                recovered = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(recovered, "slot must be released when idle peer closes");
        drop(c2);
    }

    #[test]
    fn file_transfer_cap_limits_concurrent_reply_file_and_allows_head() {
        let base = std::env::temp_dir().join(format!("m2-proxy-filecap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("game/tags")).unwrap();
        let file = std::fs::File::create(base.join("game/tags/big")).unwrap();
        file.set_len(64 * 1024 * 1024).unwrap();
        drop(file);

        let cfg = ProxyConfig::parse(&format!(
            "listen = \"127.0.0.1:0\"\ntarget = \"127.0.0.1:3453\"\ngame_dir = '{}/game'\nmax_file_transfers = 1\n",
            base.display()
        ))
        .unwrap();
        assert_eq!(cfg.max_file_transfers, 1);
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || run(cfg, l));

        let mut slow = TcpStream::connect(addr).unwrap();
        slow.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        slow.write_all(b"GET /game/tags/big HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        let mut slow_head = [0u8; 17];
        slow.read_exact(&mut slow_head).unwrap();
        assert_eq!(&slow_head, b"HTTP/1.1 200 OK\r\n");

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_503 = false;
        while Instant::now() < deadline {
            let mut s = TcpStream::connect(addr).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            s.write_all(b"GET /game/tags/big HTTP/1.1\r\nHost: x\r\n\r\n")
                .unwrap();
            let mut head = [0u8; 256];
            let n = s.read(&mut head).unwrap_or(0);
            let text = String::from_utf8_lossy(&head[..n]);
            if text.starts_with("HTTP/1.1 503 ") {
                assert!(text.contains("Retry-After: 5"), "{text}");
                saw_503 = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            saw_503,
            "concurrent Reply::File beyond max_file_transfers=1 must return 503"
        );

        let mut head_req = TcpStream::connect(addr).unwrap();
        head_req
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        head_req
            .write_all(b"HEAD /game/tags/big HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        let mut head_resp = String::new();
        head_req.read_to_string(&mut head_resp).unwrap();
        assert!(head_resp.starts_with("HTTP/1.1 200 OK\r\n"), "{head_resp}");

        drop(slow);
        let release_deadline = Instant::now() + Duration::from_secs(5);
        let mut got_200 = false;
        while Instant::now() < release_deadline {
            let mut s = TcpStream::connect(addr).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            s.write_all(b"GET /game/tags/big HTTP/1.1\r\nHost: x\r\n\r\n")
                .unwrap();
            let mut head = [0u8; 64];
            let n = s.read(&mut head).unwrap_or(0);
            if head[..n].starts_with(b"HTTP/1.1 200 OK\r\n") {
                got_200 = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(got_200, "Reply::File slot must release once transfer ends");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn user_agent_log_suffix_only_on_landing_and_beacon_paths() {
        let make_req = |method: &str, path: &str, ua: Option<&str>| Request {
            method: method.to_string(),
            path: path.to_string(),
            headers: ua
                .map(|v| vec![("user-agent".to_string(), v.to_string())])
                .unwrap_or_default(),
        };

        let sample = "Mozilla/5.0 (X11; Linux x86_64) Chrome/131.0.0.0";
        for path in [
            "/",
            "/?game=tfl",
            "/index.html",
            "/launch?preset=retro-modern&name=Alric",
            "/needs?reason=no-webgpu",
            "/launch-error?stage=start",
        ] {
            let suffix = user_agent_log_suffix(&make_req("GET", path, Some(sample)));
            assert_eq!(suffix, format!(" ua=\"{sample}\""), "path={path}");
        }

        for path in [
            "/client.js",
            "/game/tags/small%20install",
            "/favicon.ico",
            "/healthz",
        ] {
            let suffix = user_agent_log_suffix(&make_req("GET", path, Some(sample)));
            assert_eq!(suffix, "", "path={path}");
        }
    }

    #[test]
    fn user_agent_log_suffix_sanitizes_and_truncates() {
        let make_req = |ua: Option<&str>| Request {
            method: "POST".to_string(),
            path: "/launch?preset=modernretro&name=Alric".to_string(),
            headers: ua
                .map(|v| vec![("user-agent".to_string(), v.to_string())])
                .unwrap_or_default(),
        };

        assert_eq!(user_agent_log_suffix(&make_req(None)), " ua=\"-\"");
        assert_eq!(user_agent_log_suffix(&make_req(Some(""))), " ua=\"-\"");
        assert_eq!(
            user_agent_log_suffix(&make_req(Some("  \r\n\t\x1b  "))),
            " ua=\"-\""
        );

        let dirty = "Mozilla/5.0\r\nInjected\x1b[31m\x00  \"Quoted\"   Browser\u{0085}End";
        assert_eq!(
            user_agent_log_suffix(&make_req(Some(dirty))),
            " ua=\"Mozilla/5.0Injected[31m 'Quoted' BrowserEnd\""
        );

        let long_ascii = "a".repeat(250);
        assert_eq!(
            user_agent_log_suffix(&make_req(Some(&long_ascii))),
            format!(" ua=\"{}\"", "a".repeat(200))
        );

        let long_unicode = "é".repeat(205);
        assert_eq!(
            user_agent_log_suffix(&make_req(Some(&long_unicode))),
            format!(" ua=\"{}\"", "é".repeat(200))
        );
    }

    fn ws_upgrade_request(path: &str) -> Request {
        parse_request(
            format!(
                "GET {path} HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13"
            )
            .as_bytes(),
        )
        .unwrap()
    }

    fn answer_status(a: Answer) -> String {
        match a {
            Answer::Plain(r) => String::from_utf8(r[9..12].to_vec()).unwrap(),
            Answer::Upgrade { .. } => "101".into(),
            Answer::Site { reply, .. } => reply.status().to_string(),
            Answer::RoomPlugin { .. } => "room-plugin".into(),
        }
    }

    #[test]
    fn metaserver_disabled_by_default_returns_404() {
        let c = config("127.0.0.1:3453");
        assert!(c.metaserver.is_none());
        for path in [
            "/metaserver-ws",
            "/metaserver-ws/login",
            "/metaserver-ws/room/0",
            "/metaserver-ws/game/default",
            "/metaserver-ws/game?target=127.0.0.1:3453",
        ] {
            assert_eq!(c.route_with_mode(path), None, "{path}");
            assert_eq!(
                answer_status(answer(&c, &ws_upgrade_request(path), 0)),
                "404",
                "{path}"
            );
        }
    }

    #[test]
    fn metaserver_routes_enforce_allowlist_and_reject_traversal_and_malformed_queries() {
        let c = ProxyConfig::parse(
            r#"
listen = "127.0.0.1:0"
target = "127.0.0.1:3453"

[metaserver]
login = "127.0.0.1:6321"

[metaserver.rooms]
0 = "127.0.0.1:6335"
1 = "127.0.0.1:6336"

[metaserver.games]
"127.0.0.1:3453" = "127.0.0.1:3453"
ffa = "127.0.0.1:3454"
"#,
        )
        .unwrap();

        assert_eq!(
            c.route_with_mode("/myth2-ws"),
            Some(("127.0.0.1:3453", RouteMode::GameGreeting))
        );
        assert_eq!(
            c.route_with_mode("/metaserver-ws/login"),
            Some(("127.0.0.1:6321", RouteMode::RawTcp))
        );
        assert_eq!(
            c.route_with_mode("/metaserver-ws/room/0"),
            Some(("127.0.0.1:6335", RouteMode::RawTcp))
        );
        assert_eq!(
            c.route_with_mode("/metaserver-ws/room/1"),
            Some(("127.0.0.1:6336", RouteMode::RawTcp))
        );
        assert_eq!(
            c.route_with_mode("/metaserver-ws/game/ffa"),
            Some(("127.0.0.1:3454", RouteMode::GameNoGreeting))
        );
        assert_eq!(
            c.route_with_mode("/metaserver-ws/game/127.0.0.1:3453"),
            Some(("127.0.0.1:3453", RouteMode::GameNoGreeting))
        );
        assert_eq!(
            c.route_with_mode("/metaserver-ws/game/127.0.0.1%3A3453"),
            Some(("127.0.0.1:3453", RouteMode::GameNoGreeting))
        );
        assert_eq!(
            c.route_with_mode("/metaserver-ws/game?target=127.0.0.1:3453"),
            Some(("127.0.0.1:3453", RouteMode::GameNoGreeting))
        );
        assert_eq!(
            c.route_with_mode("/metaserver-ws/game?target=127.0.0.1%3A3453"),
            Some(("127.0.0.1:3453", RouteMode::GameNoGreeting))
        );
        assert_eq!(
            c.route_with_mode("/metaserver-ws/game?target=ffa"),
            Some(("127.0.0.1:3454", RouteMode::GameNoGreeting))
        );

        let Answer::Upgrade { target, mode, .. } =
            answer(&c, &ws_upgrade_request("/metaserver-ws/login"), 0)
        else {
            panic!("expected upgrade for login");
        };
        assert_eq!(target, "127.0.0.1:6321");
        assert_eq!(mode, RouteMode::RawTcp);

        let Answer::Upgrade { target, mode, .. } = answer(
            &c,
            &ws_upgrade_request("/metaserver-ws/game?target=127.0.0.1:3453"),
            0,
        ) else {
            panic!("expected upgrade for metaserver game");
        };
        assert_eq!(target, "127.0.0.1:3453");
        assert_eq!(mode, RouteMode::GameNoGreeting);

        for bad in [
            "/metaserver-ws",
            "/metaserver-ws/",
            "/metaserver-ws/login/",
            "/metaserver-ws/login/extra",
            "/metaserver-ws/login?target=127.0.0.1:6321",
            "/metaserver-ws/room",
            "/metaserver-ws/room/",
            "/metaserver-ws/room/99",
            "/metaserver-ws/room/0/extra",
            "/metaserver-ws/room/0?x=1",
            "/metaserver-ws/room/..",
            "/metaserver-ws/room/%2e%2e",
            "/metaserver-ws/room/..%2flogin",
            "/metaserver-ws/room/0/../1",
            "/metaserver-ws/game",
            "/metaserver-ws/game/",
            "/metaserver-ws/game?",
            "/metaserver-ws/game?target=",
            "/metaserver-ws/game?target",
            "/metaserver-ws/game?foo=bar",
            "/metaserver-ws/game?target=1.2.3.4:5678",
            "/metaserver-ws/game?target=127.0.0.1:3453&target=1.2.3.4:5678",
            "/metaserver-ws/game?target=127.0.0.1:3453&",
            "/metaserver-ws/game?target=127.0.0.1:3453&bare",
            "/metaserver-ws/game?target=%ZZ",
            "/metaserver-ws/game?target=%2",
            "/metaserver-ws/game?target=..",
            "/metaserver-ws/game?target=..%2Fetc",
            "/metaserver-ws/game/1.2.3.4:5678",
            "/metaserver-ws/game/..",
            "/metaserver-ws/game/%2e%2e",
            "/metaserver-ws/game/ffa/extra",
            "/metaserver-ws/game/ffa?target=127.0.0.1:3453",
            "/metaserver-ws/../myth2-ws",
            "/metaserver-ws/unknown",
        ] {
            assert_eq!(c.route_with_mode(bad), None, "{bad}");
            assert_eq!(
                answer_status(answer(&c, &ws_upgrade_request(bad), 0)),
                "404",
                "{bad}"
            );
        }

        let custom = ProxyConfig::parse(
            r#"
path = "/"
target = "127.0.0.1:3453"
[targets]
ms = "10.0.0.1:3453"
[metaserver]
path = "/ms"
[metaserver.rooms]
0 = "127.0.0.1:6335"
"#,
        )
        .unwrap();
        assert_eq!(custom.route_with_mode("/ms"), None);
        assert_eq!(custom.route_with_mode("/ms/login"), None);
        assert_eq!(
            custom.route_with_mode("/ms/room/0"),
            Some(("127.0.0.1:6335", RouteMode::RawTcp))
        );
        assert_eq!(custom.route_with_mode("/metaserver-ws/room/0"), None);
        assert_eq!(
            custom.route_with_mode("/"),
            Some(("127.0.0.1:3453", RouteMode::GameGreeting))
        );

        for invalid_toml in [
            "metaserver = 42",
            "[metaserver]\nunknown = \"x\"",
            "[metaserver]\npath = \"/\"",
            "[metaserver]\npath = \"/myth2-ws\"",
            "[metaserver]\npath = \"/healthz\"",
            "[metaserver]\npath = \"/metaserver-ws/\"",
            "[metaserver]\npath = \"/metaserver-ws/../x\"",
            "[metaserver]\nlogin = \"\"",
            "[metaserver.rooms]\n\"..\" = \"127.0.0.1:6335\"",
            "[metaserver.rooms]\n\"0/1\" = \"127.0.0.1:6335\"",
            "[metaserver.rooms]\n0 = \"\"",
            "[metaserver.games]\n\"..\" = \"127.0.0.1:3453\"",
            "[metaserver.games]\n\"a/b\" = \"127.0.0.1:3453\"",
            "[metaserver.games]\n\"a\" = \"\"",
        ] {
            assert!(
                ProxyConfig::parse(invalid_toml).is_err(),
                "should reject: {invalid_toml}"
            );
        }
    }

    #[test]
    fn raw_tcp_mode_passes_bytes_unchanged_without_greeting_rewrite() {
        let up = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let up_addr = up.local_addr().unwrap();
        let cfg = ProxyConfig::parse(&format!(
            "listen = \"127.0.0.1:0\"\ntarget = \"127.0.0.1:3453\"\n[metaserver]\nlogin = \"{up_addr}\"\n"
        ))
        .unwrap();
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let p = l.local_addr().unwrap();
        std::thread::spawn(move || run(cfg, l));

        let (mut ws, early) = connect_ws(&p.to_string(), "/metaserver-ws/login").unwrap();
        assert!(early.is_empty());
        let (mut server, _) = up.accept().unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();

        let key = Some([0x55, 0x66, 0x77, 0x88]);
        let client_payload = [0xDE, 0xAD, 0x00, 0xCB, 0x01, 0x02, 0x03, 0x04];
        ws.write_all(&ws::encode(ws::OP_BINARY, &client_payload[..1], key))
            .unwrap();
        ws.write_all(&ws::encode(ws::OP_BINARY, &client_payload[1..], key))
            .unwrap();
        let mut got = [0u8; 8];
        server.read_exact(&mut got).unwrap();
        assert_eq!(got, client_payload);

        let server_payload = [0xDE, 0xAD, 0xFF, 0xFF, 0xAA, 0xBB];
        server.write_all(&server_payload).unwrap();
        let mut d = Decoder::new(false);
        assert_eq!(
            read_frame(&mut ws, &mut d),
            Frame::Data(server_payload.to_vec())
        );

        ws.write_all(&ws::encode(ws::OP_CLOSE, &ws::close_payload(1000), key))
            .unwrap();
        assert_eq!(read_frame(&mut ws, &mut d), Frame::Close(Some(1000)));
        let mut rest = Vec::new();
        server.read_to_end(&mut rest).unwrap();
        assert!(rest.is_empty());
    }

    #[test]
    fn game_no_greeting_mode_answers_pings_without_greeting_rewrite() {
        let up = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let up_addr = up.local_addr().unwrap();
        let cfg = ProxyConfig::parse(&format!(
            "listen = \"127.0.0.1:0\"\ntarget = \"127.0.0.1:3453\"\n[metaserver.games]\n\"meta\" = \"{up_addr}\"\n"
        ))
        .unwrap();
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let p = l.local_addr().unwrap();
        std::thread::spawn(move || run(cfg, l));

        let (mut ws, _) = connect_ws(&p.to_string(), "/metaserver-ws/game?target=meta").unwrap();
        let (mut host, _) = up.accept().unwrap();
        host.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let key = Some([1, 2, 3, 4]);
        let enc = |to: u8, from: u8, body: Body| Message::new(to, from, body).encode().unwrap();
        let ping = |ticks: u32| {
            enc(
                0xff,
                0,
                Body::Ping {
                    sdl_ticks: ticks,
                    latencies: vec![0; 8],
                },
            )
        };
        let pong = |ticks: u32| enc(TO_HOST, 4, Body::Pong { sdl_ticks: ticks });
        let cmd = enc(TO_HOST, 4, Body::ServerCommand(11));
        let mut ws2 = ws.try_clone().unwrap();
        let mut d = Decoder::new(false);

        let mut to_page = |host: &mut TcpStream, bytes: &[u8]| {
            host.write_all(bytes).unwrap();
            let mut got = Vec::new();
            while got.len() < bytes.len() {
                match read_frame(&mut ws, &mut d) {
                    Frame::Data(b) => got.extend(b),
                    f => panic!("{f:?}"),
                }
            }
            assert_eq!(got, bytes);
        };

        ws2.write_all(&ws::encode(ws::OP_BINARY, &cmd, key))
            .unwrap();
        let mut first = vec![0u8; cmd.len()];
        host.read_exact(&mut first).unwrap();
        assert_eq!(first, cmd);

        to_page(&mut host, &ping(100));
        ws2.write_all(&ws::encode(ws::OP_BINARY, &pong(100), key))
            .unwrap();
        let mut got = vec![0u8; pong(100).len()];
        host.read_exact(&mut got).unwrap();
        assert_eq!(got, pong(100));

        to_page(&mut host, &ping(200));
        let mut got = vec![0u8; pong(200).len()];
        host.read_exact(&mut got).unwrap();
        assert_eq!(got, pong(200));

        let mut late = pong(200);
        late.extend_from_slice(&cmd[..3]);
        ws2.write_all(&ws::encode(ws::OP_BINARY, &late, key))
            .unwrap();
        ws2.write_all(&ws::encode(ws::OP_BINARY, &cmd[3..], key))
            .unwrap();
        let mut got = vec![0u8; cmd.len()];
        host.read_exact(&mut got).unwrap();
        assert_eq!(got, cmd);

        ws2.write_all(&ws::encode(ws::OP_CLOSE, &ws::close_payload(1000), key))
            .unwrap();
        let mut rest = Vec::new();
        host.read_to_end(&mut rest).unwrap();
        assert!(rest.is_empty(), "{rest:?}");
    }

    #[test]
    fn metaserver_sessions_share_proxy_session_cap() {
        let up = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let target = up.local_addr().unwrap();
        let cfg = ProxyConfig::parse(&format!(
            "listen = \"127.0.0.1:0\"\ntarget = \"{target}\"\nmax_sessions = 1\n[metaserver]\nlogin = \"{target}\"\n"
        ))
        .unwrap();
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || run(cfg, l));

        let (ws1, _) = connect_ws(&addr.to_string(), "/metaserver-ws/login").unwrap();
        let (host1, _) = up.accept().unwrap();

        let err_meta = connect_ws(&addr.to_string(), "/metaserver-ws/login").unwrap_err();
        assert!(format!("{err_meta:#}").contains("503"), "{err_meta:#}");
        let err_game = connect_ws(&addr.to_string(), "/myth2-ws").unwrap_err();
        assert!(format!("{err_game:#}").contains("503"), "{err_game:#}");

        drop(ws1);
        drop(host1);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match connect_ws(&addr.to_string(), "/metaserver-ws/login") {
                Ok((ws2, _)) => {
                    drop(ws2);
                    break;
                }
                Err(_) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("slot not released after metaserver close: {e:#}"),
            }
        }
    }

    #[test]
    fn parse_request_rejects_bare_cr_lf_nul_and_invalid_request_lines() {
        let bad_heads: &[&[u8]] = &[
            b"GET / HTTP/1.1\nHost: x\r\n\r\n",
            b"GET / HTTP/1.1\r\nX-Forwarded-For: 1.2.3.4\nFAKE LOG\r\n\r\n",
            b"GET / HTTP/1.1\r\nX-Forwarded-For: 1.2.3.4\rFAKE\r\n\r\n",
            b"GET / HTTP/1.1\r\nHost: a\0b\r\n\r\n",
            b"GET /a\0b HTTP/1.1\r\nHost: x\r\n\r\n",
            b"GET / HTTP/1.1 EXTRA\r\nHost: x\r\n\r\n",
            b"GET  HTTP/1.1\r\nHost: x\r\n\r\n",
            b"GET / HTTP/1.1bad\r\nHost: x\r\n\r\n",
            b"BAD METHOD / HTTP/1.1\r\nHost: x\r\n\r\n",
            b"GET / HTTP/1.1\r\nBad Header: val\r\n\r\n",
            b"GET / HTTP/1.1\r\nHost: x\r\n\r\nSmuggled: y\r\n\r\n",
        ];
        for raw in bad_heads {
            assert!(
                parse_request(raw).is_err(),
                "expected parse_request error for {:?}",
                String::from_utf8_lossy(raw)
            );
        }

        let up = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let p = proxy(up.local_addr().unwrap());
        let mut s = TcpStream::connect(p).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        s.write_all(b"GET /healthz HTTP/1.1\r\nX-Forwarded-For: 1.2.3.4\nInjected\r\n\r\n")
            .unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 400 "), "{resp:?}");
    }

    #[test]
    fn answer_rejects_head_websocket_upgrade_and_invalid_subprotocols() {
        let c = config("127.0.0.1:3453");
        let mut head_upgrade = ws_upgrade_request("/myth2-ws");
        head_upgrade.method = "HEAD".to_string();
        assert_eq!(answer_status(answer(&c, &head_upgrade, 0)), "405");

        for bad_proto in [
            "",
            "   ",
            "myth2, ",
            "myth2\r\nSet-Cookie: a=1",
            "bad proto",
            "myth2;evil=1",
            "myth2/1",
            "myth2:1",
            "caf\u{00e9}",
        ] {
            let mut req = ws_upgrade_request("/myth2-ws");
            req.headers
                .push(("sec-websocket-protocol".to_string(), bad_proto.to_string()));
            assert_eq!(
                answer_status(answer(&c, &req, 0)),
                "400",
                "bad_proto={bad_proto:?}"
            );
        }

        let mut good = ws_upgrade_request("/myth2-ws");
        good.headers.push((
            "sec-websocket-protocol".to_string(),
            "myth2-v1.0, binary_proto".to_string(),
        ));
        let Answer::Upgrade { response, .. } = answer(&c, &good, 0) else {
            panic!("expected 101 for valid RFC 7230 tchar protocol");
        };
        let text = String::from_utf8(response).unwrap();
        assert!(text.contains("Sec-WebSocket-Protocol: myth2-v1.0\r\n"));
    }

    #[test]
    fn log_sanitization_strips_control_chars_parens_and_caps_length() {
        assert_eq!(sanitize_forwarded_for(None), "-");
        assert_eq!(
            sanitize_forwarded_for(Some("203.0.113.5, 198.51.100.1")),
            "203.0.113.5, 198.51.100.1"
        );
        let spoof = "1.2.3.4): POST /launch?name=evil -> \nINFO mandrake_session::net_game: player 1 \"x\" joined";
        let cleaned = sanitize_forwarded_for(Some(spoof));
        assert!(!cleaned.contains('\n'));
        assert!(!cleaned.contains('\r'));
        assert!(!cleaned.contains(')'));
        assert!(!cleaned.contains('('));

        let dirty_path = "/launch?a=1\r\n\x1b[31m\x00\u{2028}injected";
        let cleaned_path = sanitize_log_field(dirty_path, MAX_PATH_LOG_CHARS);
        assert!(!cleaned_path.contains(['\r', '\n', '\x1b', '\0', '\u{2028}']));

        let long_path = format!("/{}", "x".repeat(400));
        assert_eq!(
            sanitize_log_field(&long_path, MAX_PATH_LOG_CHARS)
                .chars()
                .count(),
            MAX_PATH_LOG_CHARS
        );
    }

    #[test]
    fn connect_addrs_tries_subsequent_addresses_within_shared_deadline() {
        let dead = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let dead_addr = dead.local_addr().unwrap();
        drop(dead);

        let live = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let live_addr = live.local_addr().unwrap();

        let stream = connect_addrs(&[dead_addr, live_addr], Duration::from_secs(10)).unwrap();
        assert_eq!(stream.peer_addr().unwrap(), live_addr);
    }

    #[test]
    fn raw_tcp_session_sets_timeouts_and_closes_when_idle() {
        let ws_l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let tcp_l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();

        let _ws_peer = TcpStream::connect(ws_l.local_addr().unwrap()).unwrap();
        let (ws_srv, _) = ws_l.accept().unwrap();
        let _tcp_peer = TcpStream::connect(tcp_l.local_addr().unwrap()).unwrap();
        let (tcp_srv, _) = tcp_l.accept().unwrap();

        configure_session_sockets(
            &ws_srv,
            &tcp_srv,
            Some(Duration::from_millis(120)),
            SESSION_WRITE_TIMEOUT,
        );
        assert_eq!(ws_srv.write_timeout().unwrap(), Some(SESSION_WRITE_TIMEOUT));
        assert_eq!(
            tcp_srv.write_timeout().unwrap(),
            Some(SESSION_WRITE_TIMEOUT)
        );
        assert_eq!(
            ws_srv.read_timeout().unwrap(),
            Some(Duration::from_millis(120))
        );
        assert_eq!(
            tcp_srv.read_timeout().unwrap(),
            Some(Duration::from_millis(120))
        );
        ws_srv.set_read_timeout(None).unwrap();
        ws_srv.set_write_timeout(None).unwrap();
        tcp_srv.set_read_timeout(None).unwrap();
        tcp_srv.set_write_timeout(None).unwrap();

        let t0 = Instant::now();
        let stats = run_session_with_timeouts(
            ws_srv,
            tcp_srv,
            Side::Server(ServerMode::RawTcp),
            Vec::new(),
            Some(Duration::from_millis(120)),
            SESSION_WRITE_TIMEOUT,
        );
        assert!(t0.elapsed() < Duration::from_secs(3));
        let why = stats.why.lock().unwrap();
        let why = why
            .as_deref()
            .expect("idle session should record a close reason");
        assert!(
            why.contains("read:"),
            "expected idle read timeout reason, got: {why}"
        );
    }

    #[test]
    fn proxy_config_serve_m3_maps_defaults_false_and_parses_bool() {
        let def = ProxyConfig::parse("").expect("default proxy config");
        assert!(!def.site.serve_m3_maps);

        let on = ProxyConfig::parse(
            "experimental_m3_maps = true\nm3_maps_dir = \"/data/m3_maps\"\nserve_m3_maps = true\n",
        )
        .expect("opt-in proxy config");
        assert!(on.site.experimental_m3_maps);
        assert!(on.site.serve_m3_maps);
        assert_eq!(
            on.site.m3_maps_dir.as_deref(),
            Some(Path::new("/data/m3_maps"))
        );

        assert!(ProxyConfig::parse("serve_m3_maps = \"yes\"\n").is_err());
    }

    #[test]
    fn rooms_control_url_enforces_loopback_and_parses_public_host() {
        let cfg = ProxyConfig::parse(
            "rooms_control_url = \"http://127.0.0.1:3452\"\npublic_host = \"Play.Example.COM:8443\"\n",
        )
        .unwrap();
        assert_eq!(
            cfg.rooms_control_url.as_deref(),
            Some("http://127.0.0.1:3452")
        );
        assert_eq!(cfg.public_host.as_deref(), Some("play.example.com:8443"));

        for bad in [
            "https://127.0.0.1:3452",
            "http://10.0.0.5:3452",
            "http://example.com:3452",
            "http://127.0.0.1:3452/extra",
            "http://user@127.0.0.1:3452",
        ] {
            assert!(
                ProxyConfig::parse(&format!("rooms_control_url = {bad:?}\n")).is_err(),
                "{bad}"
            );
        }
    }

    struct TestEchoBackend(&'static [u8]);

    impl crate::rooms::RoomBackend for TestEchoBackend {
        fn spawn_room(
            &self,
            _room: &str,
            bind_addr: SocketAddr,
            signal: Arc<crate::game::RoomSignal>,
        ) -> anyhow::Result<std::thread::JoinHandle<()>> {
            let listener = TcpListener::bind(bind_addr)?;
            let port = listener.local_addr()?.port();
            listener.set_nonblocking(true)?;
            signal.bound_port.store(port, Ordering::Release);
            signal.max_players.store(16, Ordering::Release);
            signal.ready.store(true, Ordering::Release);
            let payload = self.0;
            Ok(std::thread::spawn(move || {
                while !signal.stop.load(Ordering::Acquire) {
                    if let Ok((mut s, _)) = listener.accept() {
                        let _ = s.write_all(payload);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                signal.exited.store(true, Ordering::Release);
            }))
        }
    }

    fn read_first_ws_payload(proxy_addr: SocketAddr, path: &str) -> Vec<u8> {
        let (mut ws, early) = connect_ws(&proxy_addr.to_string(), path).unwrap();
        let mut dec = Decoder::new(false);
        dec.push(&early);
        let mut frame_buf = [0u8; 256];
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if let Ok(Some(Frame::Data(d))) = dec.next_frame() {
                return d;
            }
            if let Ok(n) = ws.read(&mut frame_buf)
                && n > 0
            {
                dec.push(&frame_buf[..n]);
            }
        }
        panic!("timed out waiting for WebSocket payload on {path}");
    }

    #[test]
    fn room_api_join_page_and_ws_upgrade_route_strictly_to_loopback() {
        use crate::config::RoomsConfig;
        use crate::rooms::{RoomManager, run_control_server};
        use std::sync::atomic::AtomicU16;

        static BASE: AtomicU16 = AtomicU16::new(26000);
        let p0 = BASE.fetch_add(4, Ordering::Relaxed);
        let rooms_cfg = RoomsConfig {
            enabled: true,
            max_rooms: 1,
            port_start: p0,
            port_end: p0,
            bind_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            control_bind: "127.0.0.1:0".to_owned(),
            allow_non_loopback_control: false,
            idle_timeout_secs: 120,
            empty_reap_secs: 30,
            create_rate_limit_per_ip: 5,
            public_host: None,
        };
        let mgr = RoomManager::new(rooms_cfg, Arc::new(TestEchoBackend(b"ROOM_OK"))).unwrap();
        let ctrl_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let ctrl_addr = ctrl_listener.local_addr().unwrap();
        let ctrl_mgr = Arc::clone(&mgr);
        let _ctrl = std::thread::spawn(move || {
            let _ = run_control_server(ctrl_mgr, ctrl_listener);
        });

        let mut proxy_cfg = ProxyConfig::parse(&format!(
            "listen = \"127.0.0.1:0\"\nrooms_control_url = \"http://{ctrl_addr}\"\npublic_host = \"play.example.com\"\n"
        ))
        .unwrap();
        let proxy_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        let cfg_clone = proxy_cfg.clone();
        std::thread::spawn(move || {
            let _ = run(cfg_clone, proxy_listener);
        });

        // 1. Public API GET /api/rooms/Dwarves42 creates room and returns ws_path + deep_link.
        let mut api = TcpStream::connect(proxy_addr).unwrap();
        api.write_all(b"GET /api/rooms/Dwarves42 HTTP/1.1\r\nHost: play.example.com\r\n\r\n")
            .unwrap();
        let mut api_resp = String::new();
        api.read_to_string(&mut api_resp).unwrap();
        assert!(
            api_resp.starts_with("HTTP/1.1 201 Created\r\n"),
            "{api_resp}"
        );
        assert!(api_resp.contains("\"room\":\"dwarves42\""), "{api_resp}");
        assert!(
            api_resp.contains("\"ws_path\":\"/myth2-ws?room=dwarves42\""),
            "{api_resp}"
        );
        assert!(
            api_resp.contains("\"deep_link\":\"mandrake://join/play.example.com/dwarves42\""),
            "{api_resp}"
        );

        // 2. /join/dwarves42 renders landing page with browser and desktop buttons + TCP fallback.
        let mut join = TcpStream::connect(proxy_addr).unwrap();
        join.write_all(b"GET /join/dwarves42 HTTP/1.1\r\nHost: play.example.com\r\n\r\n")
            .unwrap();
        let mut join_resp = String::new();
        join.read_to_string(&mut join_resp).unwrap();
        assert!(join_resp.starts_with("HTTP/1.1 200 OK\r\n"), "{join_resp}");
        assert!(
            join_resp.contains("Play in Browser (WebGPU)"),
            "{join_resp}"
        );
        assert!(join_resp.contains("/?room=dwarves42"), "{join_resp}");
        assert!(
            join_resp.contains("mandrake://join/play.example.com/dwarves42"),
            "{join_resp}"
        );
        assert!(
            join_resp.contains(&format!("play.example.com:{p0}")),
            "{join_resp}"
        );

        // 3. Another room when full -> 503 Server Full HTML on /join/other99.
        let mut full = TcpStream::connect(proxy_addr).unwrap();
        full.write_all(b"GET /join/other99 HTTP/1.1\r\nHost: play.example.com\r\n\r\n")
            .unwrap();
        let mut full_resp = String::new();
        full.read_to_string(&mut full_resp).unwrap();
        assert!(
            full_resp.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
            "{full_resp}"
        );
        assert!(full_resp.contains("Server Full"), "{full_resp}");

        // 4. WebSocket /myth2-ws?room=dwarves42 routes strictly to 127.0.0.1:<assigned_port>.
        let req = parse_request(
            b"GET /myth2-ws?room=dwarves42 HTTP/1.1\r\nHost: play.example.com\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: a2V5\r\nSec-WebSocket-Version: 13",
        )
        .unwrap();
        match answer_with_client(&proxy_cfg, &req, 0, IpAddr::V4(Ipv4Addr::LOCALHOST)) {
            Answer::Upgrade { target, .. } => assert_eq!(target, format!("127.0.0.1:{p0}")),
            other => panic!("expected upgrade, got {other:?}"),
        }

        // Actual live WS session through proxy connects to TestEchoBackend on 127.0.0.1:p0.
        assert_eq!(
            read_first_ws_payload(proxy_addr, "/myth2-ws?room=dwarves42"),
            b"ROOM_OK"
        );

        // 5. Public listing /api/rooms is disabled (404) so active slugs are not enumerable.
        proxy_cfg.public_host = None;
        let list_req = parse_request(b"GET /api/rooms HTTP/1.1\r\nHost: x").unwrap();
        assert_eq!(answer_status(answer(&proxy_cfg, &list_req, 0)), "404");

        mgr.shutdown();
    }

    #[test]
    fn multi_room_proxy_serves_active_custom_plugins_and_refuses_unlisted_or_disabled() {
        use crate::config::RoomsConfig;
        use crate::game::{RoomPluginRef, RoomSignal};
        use crate::rooms::{RoomBackend, RoomManager, RoomPluginsConfig, run_control_server};
        use std::sync::atomic::{AtomicU16, Ordering};

        struct PluginRoomBackend {
            active_checksum: u32,
            active_name: String,
        }

        impl RoomBackend for PluginRoomBackend {
            fn spawn_room(
                &self,
                _room: &str,
                bind_addr: SocketAddr,
                signal: Arc<RoomSignal>,
            ) -> anyhow::Result<std::thread::JoinHandle<()>> {
                let listener = TcpListener::bind(bind_addr)?;
                let port = listener.local_addr()?.port();
                listener.set_nonblocking(true)?;
                signal.bound_port.store(port, Ordering::Release);
                signal.max_players.store(16, Ordering::Release);
                *signal.active_plugins.lock().unwrap() = vec![RoomPluginRef {
                    name: self.active_name.clone(),
                    checksum: self.active_checksum,
                }];
                signal.ready.store(true, Ordering::Release);
                Ok(std::thread::spawn(move || {
                    while !signal.stop.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    signal.exited.store(true, Ordering::Release);
                }))
            }
        }

        let dir = std::env::temp_dir().join(format!("m2-room-plugins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let write_plug = |name: &str, cksum: u32, body: &[u8]| {
            let mut buf = vec![0u8; 128];
            buf[0..2].copy_from_slice(&1i16.to_be_bytes());
            buf[0x68..0x6c].copy_from_slice(&cksum.to_be_bytes());
            buf[124..128].copy_from_slice(b"mth2");
            buf.extend_from_slice(body);
            std::fs::write(dir.join(name), buf).unwrap();
        };
        write_plug("Active Arena", 0xabcd_1234, b"active-plugin-bytes");
        write_plug("Unlisted Plug", 0x9876_5432, b"unlisted-bytes");
        write_plug("Patch 1.5", 0xa45c_5dba, b"stock-patch");

        static BASE: AtomicU16 = AtomicU16::new(27000);
        let p0 = BASE.fetch_add(4, Ordering::Relaxed);
        let rooms_cfg = RoomsConfig {
            enabled: true,
            max_rooms: 1,
            port_start: p0,
            port_end: p0,
            bind_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            control_bind: "127.0.0.1:0".to_owned(),
            allow_non_loopback_control: false,
            idle_timeout_secs: 120,
            empty_reap_secs: 30,
            create_rate_limit_per_ip: 5,
            public_host: None,
        };
        let plugins_cfg = RoomPluginsConfig {
            allow_downloads: true,
            max_download_bytes: 1 << 20,
            site: SiteConfig {
                downloads_dir: Some(dir.clone()),
                allow_downloads: Some(true),
                max_download_bytes: Some(1 << 20),
                ..SiteConfig::default()
            },
        };
        let mgr = RoomManager::new_with_plugins(
            rooms_cfg.clone(),
            Arc::new(PluginRoomBackend {
                active_checksum: 0xabcd_1234,
                active_name: "Active Arena".to_owned(),
            }),
            plugins_cfg,
        )
        .unwrap();
        let ctrl_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let ctrl_addr = ctrl_listener.local_addr().unwrap();
        let ctrl_mgr = Arc::clone(&mgr);
        std::thread::spawn(move || {
            let _ = run_control_server(ctrl_mgr, ctrl_listener);
        });

        let proxy_cfg = ProxyConfig::parse(&format!(
            "listen = \"127.0.0.1:0\"\nrooms_control_url = \"http://{ctrl_addr}\"\n"
        ))
        .unwrap();
        let proxy_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        let cfg_clone = proxy_cfg.clone();
        std::thread::spawn(move || {
            let _ = run(cfg_clone, proxy_listener);
        });

        let http_get = |path: &str, range: Option<&str>| -> Vec<u8> {
            let mut s = TcpStream::connect(proxy_addr).unwrap();
            let rng = range.map_or_else(String::new, |r| format!("Range: {r}\r\n"));
            s.write_all(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{rng}\r\n").as_bytes())
                .unwrap();
            let mut out = Vec::new();
            s.read_to_end(&mut out).unwrap();
            out
        };

        // Before room exists, even active plugin checksum isn't served yet.
        let before = String::from_utf8_lossy(&http_get("/api/plugins/abcd1234", None)).into_owned();
        assert!(before.starts_with("HTTP/1.1 404 "), "{before}");

        // Create room so Active Arena is active.
        let create = String::from_utf8_lossy(&http_get("/api/rooms/arena1", None)).into_owned();
        assert!(create.starts_with("HTTP/1.1 201 "), "{create}");

        // Both /plugins/<hex> and /api/plugins/<hex> serve the active custom plugin cleanly.
        let got_a = http_get("/plugins/abcd1234", None);
        let got_b = http_get("/api/plugins/abcd1234", None);
        assert!(got_a.starts_with(b"HTTP/1.1 200 OK\r\n"));
        assert!(got_b.starts_with(b"HTTP/1.1 200 OK\r\n"));
        let split_a = got_a.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        assert!(got_a[split_a..].ends_with(b"active-plugin-bytes"));

        let ranged = http_get("/api/plugins/abcd1234", Some("bytes=128-133"));
        assert!(ranged.starts_with(b"HTTP/1.1 206 Partial Content\r\n"));
        let split_r = ranged.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        assert_eq!(&ranged[split_r..], b"active");

        // Unlisted plugin and stock/patch archive are blocked (404).
        let unlisted =
            String::from_utf8_lossy(&http_get("/api/plugins/98765432", None)).into_owned();
        assert!(unlisted.starts_with("HTTP/1.1 404 "), "{unlisted}");
        let stock = String::from_utf8_lossy(&http_get("/plugins/a45c5dba", None)).into_owned();
        assert!(stock.starts_with("HTTP/1.1 404 "), "{stock}");
        let malformed =
            String::from_utf8_lossy(&http_get("/api/plugins/..%2fbad", None)).into_owned();
        assert!(malformed.starts_with("HTTP/1.1 404 "), "{malformed}");

        // Proxy [plugins] allow_downloads = false blocks serving cleanly.
        let disabled_cfg = ProxyConfig::parse(&format!(
            "listen = \"127.0.0.1:0\"\nrooms_control_url = \"http://{ctrl_addr}\"\n[plugins]\nallow_downloads = false\n"
        ))
        .unwrap();
        let req = parse_request(b"GET /api/plugins/abcd1234 HTTP/1.1\r\nHost: 127.0.0.1").unwrap();
        assert_eq!(answer_status(answer(&disabled_cfg, &req, 0)), "404");

        mgr.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bare_ws_path_routes_to_lobby_room_while_named_targets_bypass_rooms() {
        use crate::config::RoomsConfig;
        use crate::rooms::{RoomManager, run_control_server};
        use std::sync::atomic::{AtomicBool, AtomicU16};

        let dir = std::env::temp_dir().join(format!("m2-lobby-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("web")).unwrap();
        std::fs::write(dir.join("web/index.html"), "<p>home</p>").unwrap();

        static BASE: AtomicU16 = AtomicU16::new(28000);
        let p0 = BASE.fetch_add(4, Ordering::Relaxed);
        let rooms_cfg = RoomsConfig {
            enabled: true,
            max_rooms: 2,
            port_start: p0,
            port_end: p0 + 1,
            bind_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            control_bind: "127.0.0.1:0".to_owned(),
            allow_non_loopback_control: false,
            idle_timeout_secs: 120,
            empty_reap_secs: 30,
            create_rate_limit_per_ip: 5,
            public_host: None,
        };
        let mgr = RoomManager::new(rooms_cfg, Arc::new(TestEchoBackend(b"LOBBY_OK"))).unwrap();
        let ctrl_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let ctrl_addr = ctrl_listener.local_addr().unwrap();
        let ctrl_mgr = Arc::clone(&mgr);
        std::thread::spawn(move || {
            let _ = run_control_server(ctrl_mgr, ctrl_listener);
        });

        let tfl_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let tfl_addr = tfl_listener.local_addr().unwrap();
        tfl_listener.set_nonblocking(true).unwrap();
        let tfl_stop = Arc::new(AtomicBool::new(false));
        let tfl_stop_thread = Arc::clone(&tfl_stop);
        let tfl_thread = std::thread::spawn(move || {
            while !tfl_stop_thread.load(Ordering::Acquire) {
                if let Ok((mut s, _)) = tfl_listener.accept() {
                    let _ = s.write_all(b"TFL_OK");
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });

        // Point `target` at an unreachable discard port (9) to prove bare /myth2-ws does not fall through.
        let proxy_cfg = ProxyConfig::parse(&format!(
            "listen = \"127.0.0.1:0\"\ntarget = \"127.0.0.1:9\"\nrooms_control_url = \"http://{ctrl_addr}\"\nweb_root = {:?}\n[targets]\ntfl = \"{tfl_addr}\"\n",
            dir.join("web").display()
        ))
        .unwrap();
        let proxy_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        let cfg_clone = proxy_cfg.clone();
        std::thread::spawn(move || {
            let _ = run(cfg_clone, proxy_listener);
        });

        // Plain GET / serves the web page without spawning the default lobby room.
        let home_req = parse_request(b"GET / HTTP/1.1\r\nHost: play.example.com").unwrap();
        assert!(matches!(
            answer_with_client(&proxy_cfg, &home_req, 0, IpAddr::V4(Ipv4Addr::LOCALHOST)),
            Answer::Site { .. }
        ));
        // Non-upgrade GET /myth2-ws returns 426 without spawning the default lobby room.
        let plain_ws = parse_request(b"GET /myth2-ws HTTP/1.1\r\nHost: play.example.com").unwrap();
        assert_eq!(
            answer_status(answer_with_client(
                &proxy_cfg,
                &plain_ws,
                0,
                IpAddr::V4(Ipv4Addr::LOCALHOST)
            )),
            "426"
        );
        assert_eq!(mgr.list_rooms().active_rooms, 0);

        // Bare /myth2-ws WebSocket upgrade resolves/creates the "lobby" room via RoomManager.
        match answer_with_client(
            &proxy_cfg,
            &ws_upgrade_request("/myth2-ws"),
            0,
            IpAddr::V4(Ipv4Addr::LOCALHOST),
        ) {
            Answer::Upgrade { target, mode, .. } => {
                assert_eq!(target, format!("127.0.0.1:{p0}"));
                assert_eq!(mode, RouteMode::GameGreeting);
            }
            other => panic!("expected lobby upgrade, got {other:?}"),
        }
        let snap = mgr.list_rooms();
        assert_eq!(snap.active_rooms, 1);
        assert_eq!(snap.rooms[0].room, "lobby");
        assert_eq!(snap.rooms[0].port, p0);

        // Bare "/" WebSocket upgrade also resolves to the same "lobby" room.
        match answer_with_client(
            &proxy_cfg,
            &ws_upgrade_request("/"),
            0,
            IpAddr::V4(Ipv4Addr::LOCALHOST),
        ) {
            Answer::Upgrade { target, .. } => assert_eq!(target, format!("127.0.0.1:{p0}")),
            other => panic!("expected root lobby upgrade, got {other:?}"),
        }

        // Named target subpaths and ?game=tfl continue routing straight to the TFL target.
        for tfl_path in ["/myth2-ws/tfl", "/myth2-ws?game=tfl"] {
            match answer_with_client(
                &proxy_cfg,
                &ws_upgrade_request(tfl_path),
                0,
                IpAddr::V4(Ipv4Addr::LOCALHOST),
            ) {
                Answer::Upgrade { target, mode, .. } => {
                    assert_eq!(target, tfl_addr.to_string(), "{tfl_path}");
                    assert_eq!(mode, RouteMode::GameGreeting);
                }
                other => panic!("expected TFL upgrade for {tfl_path}, got {other:?}"),
            }
        }

        // Live WebSocket connections verify end-to-end routing for both /myth2-ws and /myth2-ws/tfl.
        assert_eq!(read_first_ws_payload(proxy_addr, "/myth2-ws"), b"LOBBY_OK");
        assert_eq!(
            read_first_ws_payload(proxy_addr, "/myth2-ws/tfl"),
            b"TFL_OK"
        );

        tfl_stop.store(true, Ordering::Release);
        let _ = tfl_thread.join();
        mgr.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn healthz_reports_rooms_flag_based_on_rooms_control_url() {
        let req = parse_request(b"GET /healthz HTTP/1.1\r\nHost: x").unwrap();

        let single = config("127.0.0.1:3453");
        let Answer::Plain(single_resp) = answer(&single, &req, 2) else {
            panic!("expected Plain response for /healthz");
        };
        let single_text = String::from_utf8(single_resp).unwrap();
        assert!(
            single_text.starts_with("HTTP/1.1 200 OK\r\n"),
            "{single_text}"
        );
        assert!(
            single_text.contains("\"sessions\":2,\"max_sessions\":64,\"rooms\":false"),
            "{single_text}"
        );

        let multi = ProxyConfig::parse("rooms_control_url = \"http://127.0.0.1:3452\"\n").unwrap();
        let Answer::Plain(multi_resp) = answer(&multi, &req, 3) else {
            panic!("expected Plain response for /healthz");
        };
        let multi_text = String::from_utf8(multi_resp).unwrap();
        assert!(
            multi_text.starts_with("HTTP/1.1 200 OK\r\n"),
            "{multi_text}"
        );
        assert!(
            multi_text.contains("\"sessions\":3,\"max_sessions\":64,\"rooms\":true"),
            "{multi_text}"
        );
    }
}
