#[cfg(not(target_arch = "wasm32"))]
mod native;
mod runtime;
#[cfg(target_arch = "wasm32")]
mod wasm;

#[cfg(test)]
mod tests;

pub use runtime::{
    MAX_METASERVER_DRAIN_PASSES, MenuMetaserverRuntime, StartupFlow,
    load_shared_m2_metaserver_fallback,
};

use std::collections::BTreeMap;
use std::path::Path;

use mandrake_common::FourCC;
use mandrake_net::metaserver::client::MetaserverEvent;
use mandrake_net::metaserver::wire::{DEFAULT_LOGIN_PORT, GamePlayerTeams, GameScorePacket};
use mandrake_rec::writer::NewGameData;
use mandrake_session::metaserver::{
    DEFAULT_METASERVER_HOST, DEFAULT_METASERVER_PLUGIN, DEFAULT_SERVER_LABEL, MetaserverConfig,
    MetaserverPlugin, MetaserverRequest, MetaserverSessionEvent, MetaserverSettings,
    MetaserverStartupAction, MetaserverStartupTarget, parse_host_port,
};
pub use mandrake_session::metaserver_scoring::{
    MetaserverRecordingStream, RECORDING_HEADER_CHUNK_SIZE, player_records_from_new_game,
};
use mandrake_session::metaserver_scoring::{
    Myth2RawPlayer, Myth2RawPlayerRanking, Myth2RawTeam, Myth2RawTeamRanking, Myth2ScoreInput,
    build_myth2_game_player_teams, build_myth2_game_score_packet,
};
use mandrake_session::{MetaserverAction, Session, Text};
use mandrake_sim::Simulation;
use mandrake_tag::TagLookup;
use mandrake_tag::tag_files::{dialog_tag_files_with_metaserver, metaserver_plugins};

#[cfg(not(target_arch = "wasm32"))]
pub use native::MetaserverConnection;
#[cfg(target_arch = "wasm32")]
pub use wasm::MetaserverConnection;

pub const INMS: FourCC = FourCC(*b"inms");
pub const INMS_HOST_INDEX: usize = 11;
pub const INMS_ROOM_NAMES_BASE: usize = 39;
pub const DEFAULT_WEB_METASERVER_PATH: &str = "/metaserver-ws";
const MAX_HTTP_URL_LEN: usize = 2048;
pub(super) const MAX_METASERVER_READ_BYTES_PER_POLL: usize = 128 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebOrigin {
    pub is_https: bool,
    pub host: String,
}

impl WebOrigin {
    pub fn from_location(protocol: &str, host: &str) -> Self {
        Self {
            is_https: protocol.trim().eq_ignore_ascii_case("https:"),
            host: host.trim().to_owned(),
        }
    }

    pub fn ws_scheme(&self) -> &'static str {
        if self.is_https { "wss" } else { "ws" }
    }
}

pub fn default_metaserver_game_name(net: &mandrake_session::net::NetSettings) -> Text {
    let name = net.name_text().to_plain_utf8();
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Text::default();
    }
    let mut bytes = mandrake_common::mac_roman::encode(&format!("{trimmed}'s Game"));
    bytes.truncate(31);
    Text(bytes)
}

pub fn web_direct_server(metaserver_host: Option<&str>, site_address: &str) -> Option<Text> {
    if metaserver_host.is_some_and(|h| !h.trim().is_empty()) {
        return None;
    }
    Some(Text(site_address.as_bytes().to_vec()))
}

pub fn web_direct_server_for_room(
    metaserver_host: Option<&str>,
    site_address: &str,
    room: Option<&str>,
) -> Option<Text> {
    if let Some(room) = room.and_then(|r| mandrake_conf::validate_room_code(r.trim()).ok()) {
        return Some(Text(format!("/?room={room}").into_bytes()));
    }
    web_direct_server(metaserver_host, site_address)
}

pub fn web_bridge_spec_from_host_port(host: &str, port: u16) -> String {
    let trimmed = host.trim();
    if trimmed.is_empty()
        || trimmed.contains("://")
        || trimmed.starts_with('/')
        || trimmed.contains('/')
        || trimmed.contains(':')
        || port == 0
        || port == DEFAULT_LOGIN_PORT
    {
        return trimmed.to_owned();
    }
    format!("{trimmed}:{port}")
}

fn has_control_or_whitespace(s: &str) -> bool {
    s.bytes()
        .any(|b| b < 0x20 || b == 0x7f || b.is_ascii_whitespace())
}

fn is_valid_authority(authority: &str) -> bool {
    if authority.is_empty()
        || has_control_or_whitespace(authority)
        || authority
            .bytes()
            .any(|b| matches!(b, b'/' | b'\\' | b'?' | b'#' | b'@'))
    {
        return false;
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((addr, after)) = rest.split_once(']') else {
            return false;
        };
        if addr.is_empty() {
            return false;
        }
        if after.is_empty() {
            return true;
        }
        return after
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .is_some_and(|p| p != 0);
    }
    if let Some((host, port)) = authority.split_once(':') {
        return !host.is_empty()
            && !port.contains(':')
            && port.parse::<u16>().is_ok_and(|p| p != 0);
    }
    true
}

fn normalize_bridge_path(raw_path: &str) -> Result<String, String> {
    if has_control_or_whitespace(raw_path)
        || raw_path.bytes().any(|b| matches!(b, b'?' | b'#' | b'\\'))
    {
        return Err(format!("Invalid metaserver bridge path: {raw_path}"));
    }
    let trimmed = raw_path.trim_end_matches('/');
    if trimmed.is_empty() {
        return Ok(DEFAULT_WEB_METASERVER_PATH.to_owned());
    }
    if !trimmed.starts_with('/') {
        return Err(format!("Invalid metaserver bridge path: {raw_path}"));
    }
    if trimmed.split('/').any(|seg| seg == "." || seg == "..") {
        return Err(format!("Invalid metaserver bridge path: {raw_path}"));
    }
    Ok(trimmed.to_owned())
}

pub fn normalize_web_bridge_base(spec: &str, origin: Option<&WebOrigin>) -> Result<String, String> {
    let raw = spec.trim();
    if raw.is_empty() {
        return Err("Metaserver bridge address is not configured.".to_owned());
    }
    if has_control_or_whitespace(raw) || raw.contains('?') || raw.contains('#') {
        return Err(format!("Invalid metaserver bridge address: {raw}"));
    }

    if let Some((scheme_raw, rest)) = raw.split_once("://") {
        let scheme = match scheme_raw.to_ascii_lowercase().as_str() {
            "ws" | "http" => "ws",
            "wss" | "https" => "wss",
            _ => {
                return Err(format!(
                    "Unsupported metaserver bridge scheme: {scheme_raw}"
                ));
            }
        };
        let (authority, path_raw) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, ""),
        };
        if !is_valid_authority(authority) {
            return Err(format!("Invalid metaserver bridge host: {raw}"));
        }
        let path = normalize_bridge_path(path_raw)?;
        return Ok(format!("{scheme}://{authority}{path}"));
    }

    if raw.starts_with('/') {
        if raw.starts_with("//") {
            return Err(format!("Invalid relative metaserver bridge path: {raw}"));
        }
        let origin = origin
            .filter(|o| !o.host.trim().is_empty())
            .ok_or_else(|| {
                format!("Relative metaserver bridge path requires a page origin: {raw}")
            })?;
        let host = origin.host.trim();
        if !is_valid_authority(host) {
            return Err(format!("Invalid page origin host: {host}"));
        }
        let path = normalize_bridge_path(raw)?;
        return Ok(format!("{}://{host}{path}", origin.ws_scheme()));
    }

    let (authority, path_raw) = match raw.find('/') {
        Some(idx) => (&raw[..idx], &raw[idx..]),
        None => (raw, ""),
    };
    if !is_valid_authority(authority) {
        return Err(format!("Invalid metaserver bridge host: {raw}"));
    }
    let path = normalize_bridge_path(path_raw)?;
    let scheme = origin.map_or("ws", WebOrigin::ws_scheme);
    Ok(format!("{scheme}://{authority}{path}"))
}

pub fn web_bridge_login_url(base_spec: &str, origin: Option<&WebOrigin>) -> Result<String, String> {
    let base = normalize_web_bridge_base(base_spec, origin)?;
    Ok(format!("{base}/login"))
}

pub fn web_bridge_room_url(
    base_spec: &str,
    origin: Option<&WebOrigin>,
    room_id: i16,
) -> Result<String, String> {
    let base = normalize_web_bridge_base(base_spec, origin)?;
    Ok(format!("{base}/room/{room_id}"))
}

fn percent_encode_query_value(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len());
    for &b in value.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push('%');
            out.push(char::from(HEX[(b >> 4) as usize]));
            out.push(char::from(HEX[(b & 0x0f) as usize]));
        }
    }
    out
}

pub fn web_bridge_game_url(
    base_spec: &str,
    origin: Option<&WebOrigin>,
    target: &str,
) -> Result<String, String> {
    let base = normalize_web_bridge_base(base_spec, origin)?;
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err("Metaserver game target is empty.".to_owned());
    }
    let encoded = percent_encode_query_value(trimmed);
    Ok(format!("{base}/game?target={encoded}"))
}

const MAX_INMS_ROOM_NAMES: usize = 128;

pub fn parse_inms_host(lines: &[Vec<u8>]) -> Option<(String, u16)> {
    let raw = lines.get(INMS_HOST_INDEX)?;
    let text = String::from_utf8_lossy(raw);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (host, port) = parse_host_port(trimmed, DEFAULT_LOGIN_PORT);
    if host.is_empty() {
        None
    } else {
        Some((host, port))
    }
}

pub fn extract_inms_room_names(lines: &[Vec<u8>]) -> BTreeMap<i16, Text> {
    let mut names = BTreeMap::new();
    let end = lines
        .len()
        .min(INMS_ROOM_NAMES_BASE.saturating_add(MAX_INMS_ROOM_NAMES));
    for (idx, line) in lines
        .iter()
        .enumerate()
        .take(end)
        .skip(INMS_ROOM_NAMES_BASE)
    {
        if !line.is_empty() {
            let room_id = (idx - INMS_ROOM_NAMES_BASE) as i16;
            names.insert(room_id, Text(line.clone()));
        }
    }
    names
}

pub fn read_inms_strings(game_dir: &Path, metaserver_plugin: Option<&str>) -> Vec<Vec<u8>> {
    let files = dialog_tag_files_with_metaserver(game_dir, None, metaserver_plugin);
    let lookup = TagLookup::open(&files);
    lookup
        .get(FourCC(*b"stli"), INMS)
        .map(|raw| crate::unit_info::string_list(&raw))
        .unwrap_or_default()
}

pub fn discover_installed_plugins(game_dir: &Path) -> Vec<MetaserverPlugin> {
    metaserver_plugins(game_dir)
        .into_iter()
        .map(|name| {
            let lines = read_inms_strings(game_dir, Some(&name));
            let (host, port) =
                parse_inms_host(&lines).unwrap_or_else(|| (String::new(), DEFAULT_LOGIN_PORT));
            MetaserverPlugin { name, host, port }
        })
        .collect()
}

pub fn resolve_startup_plugin(
    game_dir: &Path,
    cli_plugin: Option<&str>,
    saved: &MetaserverSettings,
) -> Option<String> {
    if let Some(plugin) = cli_plugin.map(str::trim).filter(|s| !s.is_empty()) {
        if plugin.eq_ignore_ascii_case(DEFAULT_SERVER_LABEL) {
            return None;
        }
        let installed = metaserver_plugins(game_dir);
        return installed
            .into_iter()
            .find(|p| p.eq_ignore_ascii_case(plugin))
            .or_else(|| Some(plugin.to_owned()));
    }
    let saved_name = saved.plugin.trim();
    if saved_name.is_empty() || saved_name.eq_ignore_ascii_case(DEFAULT_SERVER_LABEL) {
        return None;
    }
    let installed = metaserver_plugins(game_dir);
    installed
        .into_iter()
        .find(|p| p.eq_ignore_ascii_case(saved_name))
}

pub fn discover_metaserver_config(
    game_dir: &Path,
    mut settings: MetaserverSettings,
    active_plugin: Option<String>,
    cli_host_override: Option<&str>,
) -> MetaserverConfig {
    if let Some(cli_host) = cli_host_override.map(str::trim).filter(|s| !s.is_empty()) {
        settings.host_override = Some(cli_host.to_owned());
    }
    let installed_plugins = discover_installed_plugins(game_dir);
    let lines = read_inms_strings(game_dir, active_plugin.as_deref());
    let (default_host, default_port) = if active_plugin.is_some() {
        parse_inms_host(&lines)
            .unwrap_or_else(|| (DEFAULT_METASERVER_HOST.to_owned(), DEFAULT_LOGIN_PORT))
    } else {
        (DEFAULT_METASERVER_HOST.to_owned(), DEFAULT_LOGIN_PORT)
    };
    let room_names = extract_inms_room_names(&lines);
    MetaserverConfig {
        settings,
        installed_plugins,
        active_plugin,
        default_host,
        default_port,
        room_names,
    }
}

pub fn compute_foundation_checksum(game_dir: &Path, metaserver_plugin: Option<&str>) -> u32 {
    mandrake_tag::tagset::foundation_checksum_with_metaserver(game_dir, metaserver_plugin)
        .ok()
        .flatten()
        .unwrap_or(0)
}

pub fn validate_http_url(raw: &Text) -> Result<String, String> {
    if raw.0.iter().any(|&b| b < 0x20 || b == 0x7f) {
        return Err("refusing to open URL containing control characters".to_owned());
    }
    let text = String::from_utf8_lossy(&raw.0);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("refusing to open empty URL".to_owned());
    }
    if trimmed.len() > MAX_HTTP_URL_LEN {
        return Err(format!(
            "refusing to open URL exceeding {MAX_HTTP_URL_LEN} bytes"
        ));
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(format!(
            "refusing to open URL containing whitespace or control characters: {trimmed}"
        ));
    }
    let (scheme, rest) = if let Some(prefix) = trimmed.get(..8)
        && prefix.eq_ignore_ascii_case("https://")
    {
        ("https", &trimmed[8..])
    } else if let Some(prefix) = trimmed.get(..7)
        && prefix.eq_ignore_ascii_case("http://")
    {
        ("http", &trimmed[7..])
    } else {
        return Err(format!("refusing to open non-HTTP URL: {trimmed}"));
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    let host = if let Some(after_open) = host_port.strip_prefix('[') {
        let Some((addr, after_close)) = after_open.split_once(']') else {
            return Err(format!("refusing to open URL with invalid host: {trimmed}"));
        };
        if !after_close.is_empty() && !after_close.starts_with(':') {
            return Err(format!("refusing to open URL with invalid host: {trimmed}"));
        }
        addr
    } else {
        host_port.split_once(':').map_or(host_port, |(h, _)| h)
    };
    if host.is_empty() {
        return Err(format!("refusing to open URL with empty host: {trimmed}"));
    }
    Ok(format!("{scheme}://{rest}"))
}

pub fn open_url(raw: &Text) -> Result<(), String> {
    let url = validate_http_url(raw)?;
    #[cfg(not(target_arch = "wasm32"))]
    {
        mandrake_common::desktop::open_in_os(Path::new(&url))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let window = web_sys::window().ok_or_else(|| "browser window is unavailable".to_owned())?;
        window
            .open_with_url_and_target_and_features(&url, "_blank", "noopener,noreferrer")
            .map(|_| ())
            .map_err(|e| format!("failed to open URL: {e:?}"))
    }
}

fn myth2_raw_players_from_sim(sim: &Simulation) -> Vec<Myth2RawPlayer> {
    sim.engine
        .players
        .players
        .iter()
        .map(|pl| Myth2RawPlayer {
            id: pl.id,
            team: pl.team,
            active_team: pl.field_0b,
            observer_flag: pl.field_09,
            flags: pl.flags,
        })
        .collect()
}

pub fn metaserver_game_player_teams_from_sim(
    game_id: u32,
    sim: &Simulation,
    game: Option<&NewGameData>,
) -> GamePlayerTeams {
    let players = myth2_raw_players_from_sim(sim);
    build_myth2_game_player_teams(game_id, &players, game)
}

pub fn metaserver_game_score_from_sim(
    game_id: u32,
    sim: &Simulation,
    game: Option<&NewGameData>,
    host_user_id: u32,
) -> GameScorePacket {
    let players = myth2_raw_players_from_sim(sim);
    let view = sim.statistics();
    let (rebuilds, teams, team_rankings, player_rankings) = match view.as_ref() {
        Some(v) => (
            v.statistics.rebuilds,
            v.players
                .teams
                .iter()
                .map(|t| Myth2RawTeam {
                    flags: t.flags,
                    players: t.players,
                    captain_player: t.player,
                })
                .collect::<Vec<_>>(),
            v.statistics
                .team_rankings
                .iter()
                .map(|tr| Myth2RawTeamRanking {
                    team: tr.team,
                    rank: tr.rank,
                })
                .collect::<Vec<_>>(),
            v.statistics
                .player_rankings
                .iter()
                .map(|pr| Myth2RawPlayerRanking {
                    player: pr.player,
                    kills: pr.kills,
                    losses: pr.losses,
                    // The statistics keep damage in 1/256 trade points; the original game reports whole ones.
                    damage_dealt: mandrake_sim::statistics::format_damage(pr.damage_dealt),
                    damage_taken: mandrake_sim::statistics::format_damage(pr.damage_taken),
                })
                .collect::<Vec<_>>(),
        ),
        None => (0, Vec::new(), Vec::new(), Vec::new()),
    };
    let input = Myth2ScoreInput {
        game_type: sim.engine.game_type,
        game_options: sim.engine.game_options,
        end_code: sim.engine.game.end_code,
        current_tick: sim.current_tick,
        has_statistics: view.is_some(),
        statistics_rebuilds: rebuilds,
        players: &players,
        teams: &teams,
        team_rankings: &team_rankings,
        player_rankings: &player_rankings,
    };
    build_myth2_game_score_packet(game_id, &input, game, host_user_id)
}

pub fn normalize_cli_host_override(cli_host: Option<&str>) -> Option<String> {
    cli_host
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub fn build_metaserver_startup_target(
    args: &crate::args::Args,
    default_game_name: Text,
    default_port: u16,
) -> Option<MetaserverStartupTarget> {
    if !args.metaserver_startup_requested() {
        return None;
    }
    let action = if args.metaserver_host_game {
        let name = if default_game_name.0.is_empty() {
            Text(b"Metaserver Game".to_vec())
        } else {
            default_game_name
        };
        let password = args
            .net_password
            .as_deref()
            .filter(|s| !s.is_empty())
            .map_or_else(Text::default, |s| {
                Text(mandrake_common::mac_roman::encode(s))
            });
        let port = if default_port == 0 {
            mandrake_session::net::DEFAULT_PORT
        } else {
            default_port
        };
        MetaserverStartupAction::HostGame {
            name,
            password,
            port,
            autohost: false,
        }
    } else if args.metaserver_join_host.is_some() || args.metaserver_join_game.is_some() {
        let game_name = args
            .metaserver_join_game
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| Text(mandrake_common::mac_roman::encode(s)));
        MetaserverStartupAction::JoinGame {
            host_user_id: args.metaserver_join_host,
            game_name,
        }
    } else {
        MetaserverStartupAction::EnterRoomOnly
    };
    Some(MetaserverStartupTarget {
        room_id: args.metaserver_room,
        action,
    })
}

pub fn resolve_shared_m2_metaserver_host(
    m2_ms: &MetaserverSettings,
    m2_game_dir: Option<&Path>,
) -> String {
    if let Some(ref spec) = m2_ms.host_override {
        let trimmed = spec.trim();
        if !trimmed.is_empty() {
            return parse_host_port(trimmed, DEFAULT_LOGIN_PORT).0;
        }
    }
    let plugin = m2_ms.plugin.trim();
    if plugin.is_empty() || plugin.eq_ignore_ascii_case(DEFAULT_SERVER_LABEL) {
        return DEFAULT_METASERVER_HOST.to_owned();
    }
    if let Some(dir) = m2_game_dir
        && let Some((host, _)) = parse_inms_host(&read_inms_strings(dir, Some(plugin)))
    {
        return host;
    }
    if plugin.eq_ignore_ascii_case(DEFAULT_METASERVER_PLUGIN) {
        return DEFAULT_METASERVER_HOST.to_owned();
    }
    String::new()
}

pub fn resolve_startup_connect_action(
    args: &crate::args::Args,
    active_ms: &MetaserverSettings,
    active_host: &str,
    shared_m2_ms: Option<(&MetaserverSettings, &str)>,
) -> Option<MetaserverAction> {
    if !args.metaserver_startup_requested() {
        return None;
    }
    if args.metaserver_guest {
        return Some(MetaserverAction::ConnectTransient {
            login: Text::default(),
            password: Text::default(),
            guest: true,
            update_appearance: false,
        });
    }
    if !active_ms.login.0.is_empty()
        && active_ms.save_password
        && !active_ms.encoded_password.is_empty()
    {
        let pw = active_ms.password_plaintext();
        if !pw.is_empty() {
            return Some(MetaserverAction::ConnectTransient {
                login: active_ms.login.clone(),
                password: Text(pw),
                guest: false,
                update_appearance: active_ms.update_appearance,
            });
        }
    }
    if active_ms.login.0.is_empty()
        && let Some((m2_ms, m2_host)) = shared_m2_ms
        && !m2_ms.login.0.is_empty()
        && m2_ms.save_password
        && !m2_ms.encoded_password.is_empty()
        && !active_host.trim().is_empty()
        && active_host.trim().eq_ignore_ascii_case(m2_host.trim())
    {
        let pw = m2_ms.password_plaintext();
        if !pw.is_empty() {
            return Some(MetaserverAction::ConnectTransient {
                login: m2_ms.login.clone(),
                password: Text(pw),
                guest: false,
                update_appearance: active_ms.update_appearance,
            });
        }
    }
    None
}

pub fn note_metaserver_action_for_cli_override(
    action: &MetaserverAction,
    cli_host_override: &mut Option<String>,
) {
    if matches!(action, MetaserverAction::SetHostOverride(_)) {
        *cli_host_override = None;
    }
}

pub fn resolve_metaserver_settings_for_disk_save(
    mut ms: MetaserverSettings,
    disk_host_override: &mut Option<String>,
    cli_host_override: &mut Option<String>,
) -> MetaserverSettings {
    if cli_host_override.is_some() && ms.host_override == *cli_host_override {
        ms.host_override = disk_host_override.clone();
    } else {
        *disk_host_override = ms.host_override.clone();
        *cli_host_override = None;
    }
    ms
}

pub fn update_metaserver_user_id(user_id_slot: &mut u32, event: &MetaserverSessionEvent) {
    if let MetaserverSessionEvent::Wire(
        MetaserverEvent::LoggedIn { user_id, .. } | MetaserverEvent::RoomEntered { user_id, .. },
    ) = event
        && *user_id != 0
    {
        *user_id_slot = *user_id;
    }
}

pub fn report_metaserver_score_once(
    session: &mut Session,
    score_reported_for_match: &mut bool,
    is_host: bool,
    build_score: impl FnOnce() -> GameScorePacket,
) -> bool {
    if *score_reported_for_match || !is_host || !session.active_game_is_metaserver() {
        return false;
    }
    *score_reported_for_match = true;
    session.metaserver_event(MetaserverSessionEvent::GameScoringReport(Box::new(
        build_score(),
    )));
    true
}

#[allow(clippy::too_many_arguments)]
pub fn report_myth2_metaserver_map_over(
    session: &mut Session,
    score_reported_for_match: &mut bool,
    recording_stream: &mut MetaserverRecordingStream,
    is_host: bool,
    game_id: u32,
    user_id: u32,
    sim: &Simulation,
    game: Option<&NewGameData>,
) -> bool {
    if !report_metaserver_score_once(session, score_reported_for_match, is_host, || {
        metaserver_game_score_from_sim(game_id, sim, game, user_id)
    }) {
        return false;
    }
    if recording_stream.is_active() {
        let cmds = sim.recorded_commands.as_deref().unwrap_or_default();
        let (final_chunks, ended_tick) = recording_stream.finish(cmds, sim.current_tick);
        for chunk in final_chunks {
            session.metaserver_event(MetaserverSessionEvent::RecordingCommandChunk(chunk));
        }
        if let Some(final_tick) = ended_tick {
            session.metaserver_event(MetaserverSessionEvent::RecordingEnded { final_tick });
        }
    }
    true
}

pub enum ShellMetaserverRequest {
    SwitchPlugin(Option<String>),
    SaveSettings(MetaserverSettings),
    #[cfg(not(target_arch = "wasm32"))]
    ProxyConnect {
        host: String,
        port: u16,
        allow_private: bool,
    },
}

pub struct MetaserverDrainState<'a> {
    pub conn: &'a mut MetaserverConnection,
    pub active_game_id: &'a mut u32,
    pub user_id: &'a mut u32,
    pub score_reported_for_match: &'a mut bool,
    pub recording_stream: Option<&'a mut MetaserverRecordingStream>,
    pub log_prefix: &'static str,
}

pub fn dispatch_common_metaserver_request(
    state: MetaserverDrainState<'_>,
    req: MetaserverRequest,
) -> Option<ShellMetaserverRequest> {
    match req {
        MetaserverRequest::SwitchPlugin(chosen) => {
            Some(ShellMetaserverRequest::SwitchPlugin(chosen))
        }
        MetaserverRequest::SaveSettings(ms) => Some(ShellMetaserverRequest::SaveSettings(ms)),
        MetaserverRequest::OpenUrl(url) => {
            if let Err(err) = open_url(&url) {
                tracing::warn!("{}: {err}", state.log_prefix);
            }
            None
        }
        MetaserverRequest::HostProxyConnect(proxy) => {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let host =
                    String::from_utf8_lossy(mandrake_net::player_data::until_nul(&proxy.host))
                        .trim()
                        .to_owned();
                Some(ShellMetaserverRequest::ProxyConnect {
                    host,
                    port: proxy.port,
                    allow_private: state.conn.allows_private_proxy_connect(),
                })
            }
            #[cfg(target_arch = "wasm32")]
            {
                let _ = proxy;
                None
            }
        }
        MetaserverRequest::ConfigureGameTransport { .. } => None,
        MetaserverRequest::SetRecordingStream(enabled) => {
            if let Some(stream) = state.recording_stream {
                stream.set_active(enabled);
                let _ = state
                    .conn
                    .send_request(MetaserverRequest::SetRecordingStream(enabled));
            }
            None
        }
        req @ (MetaserverRequest::SendRecordingHeader(_)
        | MetaserverRequest::SendRecordingCommand(_)
        | MetaserverRequest::SendRecordingEnd { .. }) => {
            if state.recording_stream.is_some() {
                let _ = state.conn.send_request(req);
            }
            None
        }
        MetaserverRequest::SendStartGame {
            game_id,
            time_limit_secs,
        } => {
            if game_id != 0 {
                *state.active_game_id = game_id;
            }
            let _ = state.conn.send_request(MetaserverRequest::SendStartGame {
                game_id,
                time_limit_secs,
            });
            None
        }
        MetaserverRequest::SendGamePlayerList {
            game_id,
            player_ids,
        } => {
            if game_id != 0 {
                *state.active_game_id = game_id;
            }
            let _ = state
                .conn
                .send_request(MetaserverRequest::SendGamePlayerList {
                    game_id,
                    player_ids,
                });
            None
        }
        MetaserverRequest::SyncGameRemove => {
            *state.active_game_id = 0;
            *state.score_reported_for_match = false;
            if let Some(stream) = state.recording_stream {
                stream.set_active(false);
            }
            let _ = state.conn.send_request(MetaserverRequest::SyncGameRemove);
            None
        }
        MetaserverRequest::Disconnect => {
            *state.active_game_id = 0;
            *state.user_id = 0;
            *state.score_reported_for_match = false;
            if let Some(stream) = state.recording_stream {
                stream.set_active(false);
            }
            let _ = state.conn.send_request(MetaserverRequest::Disconnect);
            None
        }
        other => {
            let _ = state.conn.send_request(other);
            None
        }
    }
}

#[cfg(test)]
mod url_tests {
    use super::validate_http_url;
    use mandrake_session::text::Text;

    #[test]
    fn validate_http_url_accepts_and_lowercases_uppercase_schemes() {
        assert_eq!(
            validate_http_url(&Text(b"HTTP://example.org/mod".to_vec())).unwrap(),
            "http://example.org/mod"
        );
        assert_eq!(
            validate_http_url(&Text(
                b"HTTPS://tain.totalcodex.net/items/show/mazz".to_vec()
            ))
            .unwrap(),
            "https://tain.totalcodex.net/items/show/mazz"
        );
        assert!(validate_http_url(&Text(b"FTP://example.org/mod".to_vec())).is_err());
    }
}
