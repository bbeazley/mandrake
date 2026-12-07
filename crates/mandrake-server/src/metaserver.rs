use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, VecDeque};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, anyhow, bail, ensure};
use mandrake_net::metaserver::crypto::{
    AuthType, CHALLENGE_SALT_LEN, CIPHER_OVERHEAD, DhKeyPair, SESSION_KEY_LEN,
    password_challenge_response,
};
use mandrake_net::metaserver::wire::{
    BUDDY_LIST_SLOTS, BuddyEntry, ChatPacket, DEFAULT_LOGIN_PORT, FrameSplitter, GameAuxData,
    GameListEntry, GamePlayerTeamEntry, GameScorePacket, HEADER_SIZE, HostProxyConnect,
    LoginPacket, MAX_PACKET_SIZE, MetaserverGameBlob, MetaserverPacket, MetaserverPlayerData,
    OrderMember, PlayerAuxData, PlayerInfoReply, PlayerListEntry, PlayerScoreDatum,
    PlayerSearchEntry, ROOM_TOKEN_LEN, RoomInfo, encode_frame, player_mode, verb,
};
use mandrake_net::player_data::{fixed, until_nul};
use tracing::{debug, info, warn};

use crate::config::TableKeys;

pub const DEFAULT_MAX_CONNECTIONS: usize = 256;
pub const DEFAULT_MAX_SEND_QUEUE_BYTES: usize = 4 * 1024 * 1024;
pub const DEFAULT_MAX_RECORDING_BYTES: usize = 32 * 1024 * 1024;
pub const DEFAULT_KEEPALIVE_IDLE_SECS: u64 = 15;
pub const DEFAULT_KEEPALIVE_MISSED_LIMIT: u32 = 3;
pub const DEFAULT_DEAF_TIMEOUT_SECS: u64 = 420;
pub const FIRST_GUEST_USER_ID: u32 = 0x8000_0000;

const MSG_INVALID_AUTH: u32 = 3;
const MSG_INVALID_TOKEN: u32 = 6;
const MSG_ROOM_LOGIN_OK: u32 = 8;
const MSG_DUPLICATE_LOGIN: u32 = 12;
const MSG_ROOM_FULL: u32 = 13;
const MSG_GUEST_NOT_ALLOWED: u32 = 14;

const PLAYER_FLAG_GUEST: u16 = 0x0002;
const CHAT_FLAG_LOCAL_ECHO: u16 = 0x0002;
const LOGIN_IDLE_TIMEOUT_SECS: u64 = 60;
const RECORDING_STREAM_ROOM_MASK: u16 = 0x0003;
const TICKS_PER_SECOND: i32 = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomConfig {
    pub room_id: i16,
    pub port: u16,
    pub room_type: i16,
    pub flags: u16,
    pub max_players: u16,
    pub motd: String,
}

impl Default for RoomConfig {
    fn default() -> Self {
        Self {
            room_id: 0,
            port: 6335,
            room_type: 0,
            flags: 0,
            max_players: 64,
            motd: "Welcome to Mandrake Metaserver".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AccountConfig {
    pub username: String,
    pub password: String,
    pub user_id: u32,
    pub order_id: u16,
    pub order_name: String,
    pub caste: i16,
    pub flags: u16,
    pub city: String,
    pub state: String,
    pub country: String,
    pub quote: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaserverConfig {
    pub bind_addr: IpAddr,
    pub login_port: u16,
    pub advertised_host: u32,
    pub allow_guests: bool,
    pub rooms: Vec<RoomConfig>,
    pub accounts: Vec<AccountConfig>,
    pub recordings_dir: Option<PathBuf>,
    pub max_connections: usize,
    pub max_send_queue_bytes: usize,
    pub max_recording_bytes: usize,
    pub keepalive_idle_secs: u64,
    pub keepalive_missed_limit: u32,
    pub deaf_timeout_secs: u64,
    pub server_name: String,
}

impl Default for MetaserverConfig {
    fn default() -> Self {
        Self {
            bind_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            login_port: DEFAULT_LOGIN_PORT,
            advertised_host: 0,
            allow_guests: true,
            rooms: vec![
                RoomConfig {
                    room_id: 0,
                    port: 6335,
                    room_type: 0,
                    flags: 0,
                    max_players: 64,
                    motd: "Welcome to Lobby".to_string(),
                },
                RoomConfig {
                    room_id: 1,
                    port: 6336,
                    room_type: 1,
                    flags: RECORDING_STREAM_ROOM_MASK,
                    max_players: 64,
                    motd: "Welcome to Ranked Room".to_string(),
                },
            ],
            accounts: Vec::new(),
            recordings_dir: None,
            max_connections: DEFAULT_MAX_CONNECTIONS,
            max_send_queue_bytes: DEFAULT_MAX_SEND_QUEUE_BYTES,
            max_recording_bytes: DEFAULT_MAX_RECORDING_BYTES,
            keepalive_idle_secs: DEFAULT_KEEPALIVE_IDLE_SECS,
            keepalive_missed_limit: DEFAULT_KEEPALIVE_MISSED_LIMIT,
            deaf_timeout_secs: DEFAULT_DEAF_TIMEOUT_SECS,
            server_name: "Mandrake Metaserver".to_string(),
        }
    }
}

impl MetaserverConfig {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("read metaserver config {}", path.display()))?;
        let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
        Self::parse(&text, base_dir)
            .with_context(|| format!("parse metaserver config {}", path.display()))
    }

    pub fn parse(text: &str, base_dir: &Path) -> anyhow::Result<Self> {
        let doc = text
            .parse::<toml_edit::DocumentMut>()
            .context("invalid TOML")?;
        let mut cfg = Self::default();
        let mut keys = TableKeys::new(doc.as_table());

        if let Some(item) = keys.get("bind_addr") {
            let s = item
                .as_str()
                .ok_or_else(|| anyhow!("bind_addr must be a string"))?;
            cfg.bind_addr = s
                .parse()
                .with_context(|| format!("invalid bind_addr {s:?}"))?;
        }
        if let Some(item) = keys.get("login_port") {
            cfg.login_port = parse_u16(item, "login_port")?;
        }
        if let Some(item) = keys.get("advertised_host") {
            cfg.advertised_host = parse_ipv4_u32(item, "advertised_host")?;
        }
        if let Some(item) = keys.get("allow_guests") {
            cfg.allow_guests = item
                .as_bool()
                .ok_or_else(|| anyhow!("allow_guests must be a bool"))?;
        }
        if let Some(item) = keys.get("recordings_dir") {
            let s = item
                .as_str()
                .ok_or_else(|| anyhow!("recordings_dir must be a string"))?;
            if s.is_empty() {
                cfg.recordings_dir = None;
            } else {
                let p = PathBuf::from(s);
                cfg.recordings_dir = Some(if p.is_absolute() { p } else { base_dir.join(p) });
            }
        }
        if let Some(item) = keys.get("max_connections") {
            cfg.max_connections = parse_usize(item, "max_connections")?;
            ensure!(cfg.max_connections > 0, "max_connections must be > 0");
        }
        if let Some(item) = keys.get("max_send_queue_bytes") {
            cfg.max_send_queue_bytes = parse_usize(item, "max_send_queue_bytes")?;
            ensure!(
                cfg.max_send_queue_bytes >= MAX_PACKET_SIZE,
                "max_send_queue_bytes must be >= {MAX_PACKET_SIZE}"
            );
        }
        if let Some(item) = keys.get("max_recording_bytes") {
            cfg.max_recording_bytes = parse_usize(item, "max_recording_bytes")?;
            ensure!(
                cfg.max_recording_bytes > 0,
                "max_recording_bytes must be > 0"
            );
        }
        if let Some(item) = keys.get("keepalive_idle_secs") {
            cfg.keepalive_idle_secs = parse_u64(item, "keepalive_idle_secs")?;
            ensure!(
                cfg.keepalive_idle_secs > 0,
                "keepalive_idle_secs must be > 0"
            );
        }
        if let Some(item) = keys.get("keepalive_missed_limit") {
            cfg.keepalive_missed_limit = parse_u32(item, "keepalive_missed_limit")?;
            ensure!(
                cfg.keepalive_missed_limit > 0,
                "keepalive_missed_limit must be > 0"
            );
        }
        if let Some(item) = keys.get("deaf_timeout_secs") {
            cfg.deaf_timeout_secs = parse_u64(item, "deaf_timeout_secs")?;
            ensure!(cfg.deaf_timeout_secs > 0, "deaf_timeout_secs must be > 0");
        }
        if let Some(item) = keys.get("server_name") {
            cfg.server_name = item
                .as_str()
                .ok_or_else(|| anyhow!("server_name must be a string"))?
                .to_string();
        }
        if let Some(item) = keys.get("rooms") {
            let arr = item
                .as_array_of_tables()
                .ok_or_else(|| anyhow!("rooms must be an array of tables"))?;
            let mut rooms = Vec::with_capacity(arr.len());
            for (idx, tbl) in arr.iter().enumerate() {
                rooms.push(parse_room_table(tbl, idx)?);
            }
            ensure!(!rooms.is_empty(), "rooms must contain at least one room");
            cfg.rooms = rooms;
        }
        if let Some(item) = keys.get("accounts") {
            let arr = item
                .as_array_of_tables()
                .ok_or_else(|| anyhow!("accounts must be an array of tables"))?;
            let mut accounts = Vec::with_capacity(arr.len());
            for (idx, tbl) in arr.iter().enumerate() {
                accounts.push(parse_account_table(tbl, idx)?);
            }
            cfg.accounts = accounts;
        }
        keys.finish("")?;
        Ok(cfg)
    }
}

fn parse_room_table(tbl: &toml_edit::Table, idx: usize) -> anyhow::Result<RoomConfig> {
    let mut keys = TableKeys::new(tbl);
    let mut room = RoomConfig {
        room_id: idx as i16,
        port: 6335u16.saturating_add(idx as u16),
        ..RoomConfig::default()
    };
    if let Some(item) = keys.get("room_id") {
        room.room_id = parse_i16(item, "rooms.room_id")?;
    }
    if let Some(item) = keys.get("port") {
        room.port = parse_u16(item, "rooms.port")?;
    }
    if let Some(item) = keys.get("room_type") {
        room.room_type = parse_i16(item, "rooms.room_type")?;
    }
    if let Some(item) = keys.get("flags") {
        room.flags = parse_u16(item, "rooms.flags")?;
    }
    if let Some(item) = keys.get("max_players") {
        room.max_players = parse_u16(item, "rooms.max_players")?;
        ensure!(room.max_players > 0, "rooms.max_players must be > 0");
    }
    if let Some(item) = keys.get("motd") {
        room.motd = item
            .as_str()
            .ok_or_else(|| anyhow!("rooms.motd must be a string"))?
            .to_string();
    }
    keys.finish("rooms")?;
    Ok(room)
}

fn parse_account_table(tbl: &toml_edit::Table, idx: usize) -> anyhow::Result<AccountConfig> {
    let mut keys = TableKeys::new(tbl);
    let username = keys
        .get("username")
        .and_then(toml_edit::Item::as_str)
        .ok_or_else(|| anyhow!("accounts[{idx}].username is required"))?
        .to_string();
    ensure!(
        !username.is_empty(),
        "accounts[{idx}].username cannot be empty"
    );
    let password = keys
        .get("password")
        .and_then(toml_edit::Item::as_str)
        .ok_or_else(|| anyhow!("accounts[{idx}].password is required"))?
        .to_string();
    let mut acc = AccountConfig {
        username,
        password,
        ..AccountConfig::default()
    };
    if let Some(item) = keys.get("user_id") {
        acc.user_id = parse_u32(item, "accounts.user_id")?;
    }
    if let Some(item) = keys.get("order_id") {
        acc.order_id = parse_u16(item, "accounts.order_id")?;
    }
    if let Some(item) = keys.get("order_name") {
        acc.order_name = item
            .as_str()
            .ok_or_else(|| anyhow!("accounts.order_name must be a string"))?
            .to_string();
    }
    if let Some(item) = keys.get("caste") {
        acc.caste = parse_i16(item, "accounts.caste")?;
    }
    if let Some(item) = keys.get("flags") {
        acc.flags = parse_u16(item, "accounts.flags")?;
    }
    if let Some(item) = keys.get("city") {
        acc.city = item
            .as_str()
            .ok_or_else(|| anyhow!("accounts.city must be a string"))?
            .to_string();
    }
    if let Some(item) = keys.get("state") {
        acc.state = item
            .as_str()
            .ok_or_else(|| anyhow!("accounts.state must be a string"))?
            .to_string();
    }
    if let Some(item) = keys.get("country") {
        acc.country = item
            .as_str()
            .ok_or_else(|| anyhow!("accounts.country must be a string"))?
            .to_string();
    }
    if let Some(item) = keys.get("quote") {
        acc.quote = item
            .as_str()
            .ok_or_else(|| anyhow!("accounts.quote must be a string"))?
            .to_string();
    }
    keys.finish("accounts")?;
    Ok(acc)
}

fn parse_i16(item: &toml_edit::Item, name: &str) -> anyhow::Result<i16> {
    let v = item
        .as_integer()
        .ok_or_else(|| anyhow!("{name} must be an integer"))?;
    i16::try_from(v).map_err(|_| anyhow!("{name} out of i16 range: {v}"))
}

fn parse_u16(item: &toml_edit::Item, name: &str) -> anyhow::Result<u16> {
    let v = item
        .as_integer()
        .ok_or_else(|| anyhow!("{name} must be an integer"))?;
    u16::try_from(v).map_err(|_| anyhow!("{name} out of u16 range: {v}"))
}

fn parse_u32(item: &toml_edit::Item, name: &str) -> anyhow::Result<u32> {
    let v = item
        .as_integer()
        .ok_or_else(|| anyhow!("{name} must be an integer"))?;
    u32::try_from(v).map_err(|_| anyhow!("{name} out of u32 range: {v}"))
}

fn parse_u64(item: &toml_edit::Item, name: &str) -> anyhow::Result<u64> {
    let v = item
        .as_integer()
        .ok_or_else(|| anyhow!("{name} must be an integer"))?;
    u64::try_from(v).map_err(|_| anyhow!("{name} out of u64 range: {v}"))
}

fn parse_usize(item: &toml_edit::Item, name: &str) -> anyhow::Result<usize> {
    let v = item
        .as_integer()
        .ok_or_else(|| anyhow!("{name} must be an integer"))?;
    usize::try_from(v).map_err(|_| anyhow!("{name} out of usize range: {v}"))
}

fn parse_ipv4_u32(item: &toml_edit::Item, name: &str) -> anyhow::Result<u32> {
    if let Some(v) = item.as_integer() {
        return u32::try_from(v).map_err(|_| anyhow!("{name} out of u32 range: {v}"));
    }
    if let Some(s) = item.as_str() {
        if s.is_empty() || s == "0" {
            return Ok(0);
        }
        let ip: Ipv4Addr = s
            .parse()
            .with_context(|| format!("{name} must be an IPv4 address or 0, got {s:?}"))?;
        return Ok(u32::from(ip));
    }
    bail!("{name} must be an IPv4 string or u32")
}

struct OutboxInner {
    queue: VecDeque<(u16, Vec<u8>)>,
    queued_bytes: usize,
    close_after_flush: bool,
    overflowed: bool,
}

struct ClientOutbox {
    max_bytes: usize,
    inner: Mutex<OutboxInner>,
}

impl ClientOutbox {
    fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            inner: Mutex::new(OutboxInner {
                queue: VecDeque::new(),
                queued_bytes: 0,
                close_after_flush: false,
                overflowed: false,
            }),
        }
    }

    fn send(&self, packet: &MetaserverPacket) -> bool {
        let kind = packet.kind();
        let body = packet.encode_body();
        self.send_raw(kind, body)
    }

    fn send_raw(&self, kind: u16, body: Vec<u8>) -> bool {
        let est = HEADER_SIZE + body.len() + CIPHER_OVERHEAD;
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.overflowed || inner.close_after_flush {
            return false;
        }
        if inner.queued_bytes.saturating_add(est) > self.max_bytes {
            inner.overflowed = true;
            inner.queue.clear();
            inner.queued_bytes = 0;
            return false;
        }
        inner.queued_bytes += est;
        inner.queue.push_back((kind, body));
        true
    }

    fn close_after_flush(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.close_after_flush = true;
    }

    fn drain_into(
        &self,
        write_buf: &mut Vec<u8>,
        session_key: Option<&[u8; SESSION_KEY_LEN]>,
    ) -> (bool, bool) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.overflowed {
            return (false, true);
        }
        while let Some((kind, body)) = inner.queue.pop_front() {
            let est = HEADER_SIZE + body.len() + CIPHER_OVERHEAD;
            inner.queued_bytes = inner.queued_bytes.saturating_sub(est);
            match encode_frame(kind, &body, session_key) {
                Ok(frame) => write_buf.extend_from_slice(&frame),
                Err(err) => warn!("metaserver: drop oversized outgoing packet {kind:#06x}: {err}"),
            }
        }
        (inner.close_after_flush, false)
    }
}

#[derive(Debug, Clone)]
struct AccountState {
    username: String,
    password: String,
    user_id: u32,
    order_id: u16,
    order_name: String,
    caste: i16,
    flags: u16,
    city: String,
    state: String,
    country: String,
    quote: String,
    player_data: MetaserverPlayerData,
    scores: [PlayerScoreDatum; 18],
}

#[derive(Debug, Clone)]
struct SessionRecord {
    user_id: u32,
    username: String,
    order_id: u16,
}

#[derive(Clone)]
struct RoomPlayer {
    conn_id: u64,
    user_id: u32,
    username: String,
    aux: PlayerAuxData,
    raw_data: Vec<u8>,
    deaf: bool,
    outbox: Arc<ClientOutbox>,
}

struct RoomGame {
    game_id: u32,
    host_user_id: u32,
    host_conn_id: u64,
    aux: GameAuxData,
    raw_data: Vec<u8>,
    time_limit_secs: i32,
    started_at: Option<Instant>,
    player_ids: Vec<u32>,
    player_teams: Vec<GamePlayerTeamEntry>,
}

impl RoomGame {
    fn live_aux(&self) -> GameAuxData {
        let mut aux = self.aux;
        if let Some(started) = self.started_at
            && self.time_limit_secs > 0
        {
            let elapsed = started.elapsed().as_secs() as i32;
            aux.seconds_remaining = (self.time_limit_secs - elapsed).max(0);
        }
        aux
    }
}

struct RoomState {
    config: RoomConfig,
    bound_port: u16,
    players: BTreeMap<u32, RoomPlayer>,
    games: BTreeMap<u32, RoomGame>,
}

struct MetaserverState {
    config: MetaserverConfig,
    accounts_by_id: BTreeMap<u32, AccountState>,
    accounts_by_name: BTreeMap<String, u32>,
    order_scores: BTreeMap<u16, [PlayerScoreDatum; 18]>,
    buddies: BTreeMap<u32, [BuddyEntry; BUDDY_LIST_SLOTS]>,
    sessions: BTreeMap<[u8; ROOM_TOKEN_LEN], SessionRecord>,
    pending_guest_ids: VecDeque<u32>,
    rooms: BTreeMap<i16, RoomState>,
    next_guest_id: u32,
    next_game_id: u32,
    next_conn_id: u64,
}

impl MetaserverState {
    fn new(config: MetaserverConfig, bound_rooms: &[(RoomConfig, u16)]) -> anyhow::Result<Self> {
        let mut accounts_by_id = BTreeMap::new();
        let mut accounts_by_name = BTreeMap::new();
        let mut order_scores = BTreeMap::new();
        let mut next_auto_id = 1u32;

        for acc in &config.accounts {
            if acc.user_id >= next_auto_id && acc.user_id < FIRST_GUEST_USER_ID {
                next_auto_id = acc.user_id + 1;
            }
        }

        for acc in &config.accounts {
            let key = acc.username.to_ascii_lowercase();
            ensure!(
                !accounts_by_name.contains_key(&key),
                "duplicate metaserver account username {:?}",
                acc.username
            );
            let user_id = if acc.user_id == 0 {
                let id = next_auto_id;
                next_auto_id += 1;
                id
            } else {
                acc.user_id
            };
            ensure!(
                !accounts_by_id.contains_key(&user_id),
                "duplicate metaserver account user_id {user_id}"
            );
            let mut pd = MetaserverPlayerData {
                caste_index: acc.caste as u8,
                name: acc.username.as_bytes().to_vec(),
                team_name: acc.order_name.as_bytes().to_vec(),
                ..MetaserverPlayerData::default()
            };
            if pd.name.len() > 31 {
                pd.name.truncate(31);
            }
            if pd.team_name.len() > 31 {
                pd.team_name.truncate(31);
            }
            if acc.order_id != 0 {
                order_scores
                    .entry(acc.order_id)
                    .or_insert([PlayerScoreDatum::default(); 18]);
            }
            accounts_by_name.insert(key, user_id);
            accounts_by_id.insert(
                user_id,
                AccountState {
                    username: acc.username.clone(),
                    password: acc.password.clone(),
                    user_id,
                    order_id: acc.order_id,
                    order_name: acc.order_name.clone(),
                    caste: acc.caste,
                    flags: acc.flags,
                    city: acc.city.clone(),
                    state: acc.state.clone(),
                    country: acc.country.clone(),
                    quote: acc.quote.clone(),
                    player_data: pd,
                    scores: [PlayerScoreDatum::default(); 18],
                },
            );
        }

        let mut rooms = BTreeMap::new();
        for (room_cfg, bound_port) in bound_rooms {
            ensure!(
                !rooms.contains_key(&room_cfg.room_id),
                "duplicate room_id {}",
                room_cfg.room_id
            );
            rooms.insert(
                room_cfg.room_id,
                RoomState {
                    config: room_cfg.clone(),
                    bound_port: *bound_port,
                    players: BTreeMap::new(),
                    games: BTreeMap::new(),
                },
            );
        }

        Ok(Self {
            config,
            accounts_by_id,
            accounts_by_name,
            order_scores,
            buddies: BTreeMap::new(),
            sessions: BTreeMap::new(),
            pending_guest_ids: VecDeque::new(),
            rooms,
            next_guest_id: FIRST_GUEST_USER_ID + 1,
            next_game_id: 1,
            next_conn_id: 1,
        })
    }

    fn alloc_guest_id(&mut self) -> u32 {
        let id = self.next_guest_id;
        self.next_guest_id = self
            .next_guest_id
            .wrapping_add(1)
            .max(FIRST_GUEST_USER_ID + 1);
        id
    }

    fn alloc_conn_id(&mut self) -> u64 {
        let id = self.next_conn_id;
        self.next_conn_id = self.next_conn_id.wrapping_add(1).max(1);
        id
    }

    fn alloc_game_id(&mut self) -> u32 {
        let id = self.next_game_id;
        self.next_game_id = self.next_game_id.wrapping_add(1).max(1);
        id
    }

    fn room_list(&self) -> Vec<RoomInfo> {
        self.rooms
            .values()
            .map(|r| RoomInfo {
                room_id: r.config.room_id,
                player_count: r.players.len().min(i16::MAX as usize) as i16,
                host_ip: self.config.advertised_host,
                port: r.bound_port,
                game_count: r.games.len().min(i16::MAX as usize) as i16,
                room_type: r.config.room_type,
                room_flags: r.config.flags,
                unused: [0; 4],
            })
            .collect()
    }

    fn is_user_in_any_room(&self, user_id: u32) -> bool {
        self.rooms
            .values()
            .any(|r| r.players.contains_key(&user_id))
    }

    fn find_online_player(&self, user_id: u32) -> Option<(i16, &RoomPlayer)> {
        for (&room_id, room) in &self.rooms {
            if let Some(p) = room.players.get(&user_id) {
                return Some((room_id, p));
            }
        }
        None
    }

    fn buddies_for(&self, user_id: u32) -> [BuddyEntry; BUDDY_LIST_SLOTS] {
        self.buddies
            .get(&user_id)
            .copied()
            .unwrap_or([BuddyEntry::default(); BUDDY_LIST_SLOTS])
    }

    fn order_members_for(&self, order_id: u16) -> Vec<OrderMember> {
        if order_id == 0 {
            return Vec::new();
        }
        self.accounts_by_id
            .values()
            .filter(|a| a.order_id == order_id)
            .map(|a| OrderMember {
                player_id: a.user_id,
                flags: u32::from(a.flags),
            })
            .collect()
    }

    fn canonical_aux_for_account(
        &self,
        acc: &AccountState,
        room_id: i32,
        raw_len: usize,
    ) -> PlayerAuxData {
        PlayerAuxData {
            verb: verb::ADD,
            flags: acc.flags,
            ranking: i32::from(acc.scores[0].points),
            player_id: acc.user_id,
            room_id,
            caste_icon: acc.caste as u16,
            player_data_length: raw_len as u16,
            order_id: acc.order_id,
            unused: 0,
        }
    }

    fn build_player_info_reply(&self, target_id: u32) -> PlayerInfoReply {
        let mut reply = PlayerInfoReply {
            user_id: target_id,
            totals: [
                self.accounts_by_id.len() as u32,
                self.order_scores.len() as u32,
            ],
            ..PlayerInfoReply::default()
        };

        let online = self.find_online_player(target_id);
        let online_pd = online.and_then(|(_, p)| MetaserverPlayerData::read(&p.raw_data).ok());

        if let Some(acc) = self.accounts_by_id.get(&target_id) {
            let pd = online_pd.as_ref().unwrap_or(&acc.player_data);
            reply.order_id = u32::from(acc.order_id);
            reply.icon_index = u16::from(pd.icon_index);
            reply.caste_icon = acc.caste as u16;
            reply.colors = pd.colors;
            for i in 0..18 {
                reply.scores[i] = acc.scores[i];
            }
            if acc.order_id != 0
                && let Some(os) = self.order_scores.get(&acc.order_id)
            {
                for i in 0..18 {
                    reply.scores[18 + i] = os[i];
                }
            }
            let display_name = if pd.name.is_empty() {
                acc.username.as_bytes().to_vec()
            } else {
                pd.name.clone()
            };
            reply.strings = [
                display_name,
                pd.team_name.clone(),
                acc.order_name.as_bytes().to_vec(),
                acc.city.as_bytes().to_vec(),
                acc.state.as_bytes().to_vec(),
                acc.country.as_bytes().to_vec(),
                acc.quote.as_bytes().to_vec(),
            ];
        } else if let Some((_, p)) = online {
            reply.order_id = u32::from(p.aux.order_id);
            reply.caste_icon = p.aux.caste_icon;
            if let Some(pd) = online_pd {
                reply.icon_index = u16::from(pd.icon_index);
                reply.colors = pd.colors;
                let name = if pd.name.is_empty() {
                    p.username.as_bytes().to_vec()
                } else {
                    pd.name
                };
                reply.strings[0] = name;
                reply.strings[1] = pd.team_name;
            } else {
                reply.strings[0] = p.username.as_bytes().to_vec();
            }
        }

        reply.ranks[0].name = fixed(b"Overall");
        reply.ranks[0].values[0] = i32::from(reply.scores[0].points);
        reply.ranks[1].name = fixed(b"Ranked");
        reply.ranks[1].values[0] = i32::from(reply.scores[1].points);

        reply
    }

    fn apply_game_score(&mut self, room_type: i16, score: &GameScorePacket) {
        let count = usize::from(score.player_count).min(score.players.len());
        let is_ranked = room_type != 0;
        let type_slot = 2 + usize::from(score.game_type).min(15);

        struct OrderTeamAggregate {
            damage_given: i32,
            damage_taken: i32,
            dropped: u16,
            place: i16,
            place_tie: i16,
        }
        let mut order_team_agg: BTreeMap<(u16, i16), OrderTeamAggregate> = BTreeMap::new();

        for p in &score.players[..count] {
            let uid = if p.metaserver_id > 0 {
                p.metaserver_id as u32
            } else if p.player_id > 0 {
                p.player_id
            } else {
                continue;
            };
            let (place, place_tie) = if p.team_index >= 0 {
                score
                    .teams
                    .get(p.team_index as usize)
                    .map_or((1, 0), |t| (t.place, t.place_tie))
            } else {
                (1, 0)
            };
            let Some(acc) = self.accounts_by_id.get_mut(&uid) else {
                continue;
            };
            record_score_datum(
                &mut acc.scores[0],
                place,
                place_tie,
                p.damage_given,
                p.damage_taken,
                p.dropped != 0,
            );
            if is_ranked {
                record_score_datum(
                    &mut acc.scores[1],
                    place,
                    place_tie,
                    p.damage_given,
                    p.damage_taken,
                    p.dropped != 0,
                );
            }
            record_score_datum(
                &mut acc.scores[type_slot],
                place,
                place_tie,
                p.damage_given,
                p.damage_taken,
                p.dropped != 0,
            );

            if acc.order_id != 0 {
                let entry = order_team_agg
                    .entry((acc.order_id, p.team_index))
                    .or_insert(OrderTeamAggregate {
                        damage_given: 0,
                        damage_taken: 0,
                        dropped: 0,
                        place,
                        place_tie,
                    });
                entry.damage_given = entry.damage_given.saturating_add(p.damage_given);
                entry.damage_taken = entry.damage_taken.saturating_add(p.damage_taken);
                entry.dropped = entry.dropped.saturating_add(u16::from(p.dropped != 0));
            }
        }

        for ((order_id, _), agg) in order_team_agg {
            let scores = self
                .order_scores
                .entry(order_id)
                .or_insert([PlayerScoreDatum::default(); 18]);
            record_score_datum(
                &mut scores[0],
                agg.place,
                agg.place_tie,
                agg.damage_given,
                agg.damage_taken,
                agg.dropped > 0,
            );
            if is_ranked {
                record_score_datum(
                    &mut scores[1],
                    agg.place,
                    agg.place_tie,
                    agg.damage_given,
                    agg.damage_taken,
                    agg.dropped > 0,
                );
            }
            record_score_datum(
                &mut scores[type_slot],
                agg.place,
                agg.place_tie,
                agg.damage_given,
                agg.damage_taken,
                agg.dropped > 0,
            );
        }

        self.recompute_ranks();
    }

    fn recompute_ranks(&mut self) {
        for slot in 0..2 {
            let mut ranked: Vec<(u32, i16)> = self
                .accounts_by_id
                .values()
                .filter(|a| a.scores[slot].games_played > 0)
                .map(|a| (a.user_id, a.scores[slot].points))
                .collect();
            ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            for (idx, (uid, _)) in ranked.into_iter().enumerate() {
                if let Some(acc) = self.accounts_by_id.get_mut(&uid) {
                    let rank = (idx + 1).min(u16::MAX as usize) as u16;
                    acc.scores[slot].numerical_rank = rank;
                    acc.scores[slot].rank = rank.min(i16::MAX as u16) as i16;
                    if acc.scores[slot].highest_rank == 0
                        || acc.scores[slot].rank < acc.scores[slot].highest_rank
                    {
                        acc.scores[slot].highest_rank = acc.scores[slot].rank;
                    }
                }
            }
        }
    }

    fn remove_player_from_room(&mut self, room_id: i16, user_id: u32, conn_id: u64) {
        let Some(room) = self.rooms.get_mut(&room_id) else {
            return;
        };
        let Some(existing) = room.players.get(&user_id) else {
            return;
        };
        if existing.conn_id != conn_id {
            return;
        }
        let removed_player = room.players.remove(&user_id);

        let removed_game_ids: Vec<u32> = room
            .games
            .iter()
            .filter(|(_, g)| g.host_user_id == user_id && g.host_conn_id == conn_id)
            .map(|(&gid, _)| gid)
            .collect();
        let mut game_deletes = Vec::new();
        for gid in removed_game_ids {
            if let Some(mut g) = room.games.remove(&gid) {
                g.aux.verb = verb::DELETE as u8;
                g.aux.game_data_length = 0;
                game_deletes.push(GameListEntry {
                    aux: g.aux,
                    raw_data: Vec::new(),
                });
            }
        }

        let recipients: Vec<Arc<ClientOutbox>> = room
            .players
            .values()
            .filter(|p| !p.deaf)
            .map(|p| p.outbox.clone())
            .collect();

        if !game_deletes.is_empty() {
            let pkt = MetaserverPacket::GameList(game_deletes);
            for outbox in &recipients {
                outbox.send(&pkt);
            }
        }

        if let Some(mut p) = removed_player {
            p.aux.verb = verb::DELETE;
            p.aux.player_data_length = 0;
            let pkt = MetaserverPacket::PlayerList(vec![PlayerListEntry {
                aux: p.aux,
                raw_data: Vec::new(),
            }]);
            for outbox in &recipients {
                outbox.send(&pkt);
            }
        }
    }
}

fn record_score_datum(
    datum: &mut PlayerScoreDatum,
    place: i16,
    place_tie: i16,
    damage_given: i32,
    damage_taken: i32,
    dropped: bool,
) {
    datum.games_played = datum.games_played.saturating_add(1);
    if place == 0 && place_tie == 0 {
        datum.wins = datum.wins.saturating_add(1);
        datum.points = datum.points.saturating_add(10);
    } else if place == 0 {
        datum.ties = datum.ties.saturating_add(1);
        datum.points = datum.points.saturating_add(2);
    } else {
        datum.losses = datum.losses.saturating_add(1);
        datum.points = datum.points.saturating_sub(5);
    }
    datum.damage_inflicted = datum.damage_inflicted.saturating_add(damage_given);
    datum.damage_received = datum.damage_received.saturating_add(damage_taken);
    if dropped {
        datum.disconnects = datum.disconnects.saturating_add(1);
    }
    if datum.points > datum.highest_points {
        datum.highest_points = datum.points;
    }
}

struct ConnectionGuard {
    counter: Arc<AtomicUsize>,
}

impl ConnectionGuard {
    fn try_acquire(counter: &Arc<AtomicUsize>, max: usize) -> Option<Self> {
        let mut cur = counter.load(Ordering::Relaxed);
        loop {
            if cur >= max {
                return None;
            }
            match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => {
                    return Some(Self {
                        counter: counter.clone(),
                    });
                }
                Err(actual) => cur = actual,
            }
        }
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

struct RecordingAssembler {
    game_id: u32,
    header_bytes: Vec<u8>,
    command_bytes: Vec<u8>,
    max_bytes: usize,
    overflowed: bool,
}

impl RecordingAssembler {
    fn new(game_id: u32, max_bytes: usize) -> Self {
        Self {
            game_id,
            header_bytes: Vec::new(),
            command_bytes: Vec::new(),
            max_bytes,
            overflowed: false,
        }
    }

    fn total_len(&self) -> usize {
        self.header_bytes.len() + self.command_bytes.len()
    }

    fn push_header(&mut self, chunk: &[u8]) {
        if self.overflowed {
            return;
        }
        if self.total_len().saturating_add(chunk.len()) > self.max_bytes {
            self.overflowed = true;
            self.header_bytes.clear();
            self.command_bytes.clear();
            return;
        }
        self.header_bytes.extend_from_slice(chunk);
    }

    fn push_command(&mut self, chunk: &[u8]) {
        if self.overflowed {
            return;
        }
        if self.total_len().saturating_add(chunk.len()) > self.max_bytes {
            self.overflowed = true;
            self.header_bytes.clear();
            self.command_bytes.clear();
            return;
        }
        self.command_bytes.extend_from_slice(chunk);
    }

    fn finish_and_write(self, dir: &Path, final_tick: u32) -> io::Result<Option<PathBuf>> {
        if self.overflowed || (self.header_bytes.is_empty() && self.command_bytes.is_empty()) {
            return Ok(None);
        }
        std::fs::create_dir_all(dir)?;
        let mut assembled = Vec::with_capacity(self.header_bytes.len() + self.command_bytes.len());
        assembled.extend_from_slice(&self.header_bytes);
        assembled.extend_from_slice(&self.command_bytes);

        let data_offset = mandrake_rec::header::data_offset(&assembled);
        if final_tick > 0
            && assembled.len() >= data_offset + mandrake_rec::writer::HEADER_SIZE
            && assembled.get(36..40) == Some(b"reco")
            && assembled[data_offset + 8..data_offset + 12] == [0, 0, 0, 0]
        {
            assembled[data_offset + 8..data_offset + 12].copy_from_slice(&final_tick.to_be_bytes());
        }

        let filename = sanitize_recording_filename(self.game_id, final_tick);
        let path = dir.join(filename);
        std::fs::write(&path, &assembled)?;
        Ok(Some(path))
    }
}

pub fn sanitize_recording_filename(game_id: u32, final_tick: u32) -> String {
    format!("game_{game_id}_{final_tick}.m2rec")
}

pub struct MetaserverHandle {
    login_addr: SocketAddr,
    room_addrs: BTreeMap<i16, SocketAddr>,
    state: Arc<Mutex<MetaserverState>>,
    shutdown: Arc<AtomicBool>,
    active_connections: Arc<AtomicUsize>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl MetaserverHandle {
    pub fn start(config: MetaserverConfig) -> anyhow::Result<Self> {
        ensure!(
            !config.rooms.is_empty(),
            "metaserver config must define at least one room"
        );
        ensure!(
            config.max_connections > 0,
            "metaserver max_connections must be > 0"
        );

        let login_bind = SocketAddr::new(config.bind_addr, config.login_port);
        let login_listener = TcpListener::bind(login_bind)
            .with_context(|| format!("bind metaserver login listener on {login_bind}"))?;
        login_listener
            .set_nonblocking(true)
            .context("set login listener nonblocking")?;
        let login_addr = login_listener
            .local_addr()
            .context("read login listener local_addr")?;

        let mut room_listeners = Vec::with_capacity(config.rooms.len());
        let mut bound_rooms = Vec::with_capacity(config.rooms.len());
        let mut room_addrs = BTreeMap::new();

        for room_cfg in &config.rooms {
            let bind = SocketAddr::new(config.bind_addr, room_cfg.port);
            let listener = TcpListener::bind(bind).with_context(|| {
                format!(
                    "bind metaserver room {} listener on {bind}",
                    room_cfg.room_id
                )
            })?;
            listener
                .set_nonblocking(true)
                .context("set room listener nonblocking")?;
            let addr = listener
                .local_addr()
                .context("read room listener local_addr")?;
            room_addrs.insert(room_cfg.room_id, addr);
            bound_rooms.push((room_cfg.clone(), addr.port()));
            room_listeners.push((room_cfg.room_id, listener));
        }

        let state = Arc::new(Mutex::new(MetaserverState::new(config, &bound_rooms)?));
        let shutdown = Arc::new(AtomicBool::new(false));
        let active_connections = Arc::new(AtomicUsize::new(0));
        let mut threads = Vec::with_capacity(1 + room_listeners.len());

        {
            let state = state.clone();
            let shutdown = shutdown.clone();
            let active = active_connections.clone();
            let handle = thread::Builder::new()
                .name("metaserver-login".to_string())
                .spawn(move || accept_loop_login(login_listener, state, shutdown, active))
                .context("spawn metaserver login listener thread")?;
            threads.push(handle);
        }

        for (room_id, listener) in room_listeners {
            let state = state.clone();
            let shutdown = shutdown.clone();
            let active = active_connections.clone();
            let handle = thread::Builder::new()
                .name(format!("metaserver-room-{room_id}"))
                .spawn(move || accept_loop_room(room_id, listener, state, shutdown, active))
                .with_context(|| format!("spawn metaserver room {room_id} listener thread"))?;
            threads.push(handle);
        }

        info!(
            "mandrake-metaserver: login on {login_addr}, {} room(s) bound",
            room_addrs.len()
        );

        Ok(Self {
            login_addr,
            room_addrs,
            state,
            shutdown,
            active_connections,
            threads: Mutex::new(threads),
        })
    }

    pub fn login_addr(&self) -> SocketAddr {
        self.login_addr
    }

    pub fn room_addrs(&self) -> BTreeMap<i16, SocketAddr> {
        self.room_addrs.clone()
    }

    pub fn room_addr(&self, room_id: i16) -> Option<SocketAddr> {
        self.room_addrs.get(&room_id).copied()
    }

    pub fn active_connections(&self) -> usize {
        self.active_connections.load(Ordering::Acquire)
    }

    pub fn trigger_proxy_connect(&self, game_id: u32, host_ip_str: &str, port: u16) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for room in state.rooms.values() {
            if let Some(game) = room.games.get(&game_id)
                && let Some(host_player) = room.players.get(&game.host_user_id)
            {
                let pkt = MetaserverPacket::HostProxyConnect(HostProxyConnect {
                    port,
                    host: host_ip_str.as_bytes().to_vec(),
                });
                return host_player.outbox.send(&pkt);
            }
        }
        false
    }

    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
        let handles = {
            let mut guard = self.threads.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *guard)
        };
        for handle in handles {
            let _ = handle.join();
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.active_connections.load(Ordering::Acquire) > 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for MetaserverHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn accept_loop_login(
    listener: TcpListener,
    state: Arc<Mutex<MetaserverState>>,
    shutdown: Arc<AtomicBool>,
    active_connections: Arc<AtomicUsize>,
) {
    let max_connections = state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .config
        .max_connections;
    while !shutdown.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, peer_addr)) => {
                let Some(guard) =
                    ConnectionGuard::try_acquire(&active_connections, max_connections)
                else {
                    warn!("metaserver: rejecting login connection from {peer_addr} (at capacity)");
                    drop(stream);
                    continue;
                };
                let state = state.clone();
                let shutdown = shutdown.clone();
                if let Err(err) = thread::Builder::new()
                    .name("meta-login-conn".to_string())
                    .spawn(move || {
                        let _guard = guard;
                        handle_login_connection(stream, peer_addr, state, shutdown);
                    })
                {
                    warn!("metaserver: failed to spawn login worker thread: {err}");
                }
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(err) => {
                if !shutdown.load(Ordering::Acquire) {
                    warn!("metaserver: login accept error: {err}");
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }
}

fn accept_loop_room(
    room_id: i16,
    listener: TcpListener,
    state: Arc<Mutex<MetaserverState>>,
    shutdown: Arc<AtomicBool>,
    active_connections: Arc<AtomicUsize>,
) {
    let max_connections = state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .config
        .max_connections;
    while !shutdown.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, peer_addr)) => {
                let Some(guard) =
                    ConnectionGuard::try_acquire(&active_connections, max_connections)
                else {
                    warn!(
                        "metaserver: rejecting room {room_id} connection from {peer_addr} (at capacity)"
                    );
                    drop(stream);
                    continue;
                };
                let state = state.clone();
                let shutdown = shutdown.clone();
                if let Err(err) = thread::Builder::new()
                    .name(format!("meta-room-{room_id}-conn"))
                    .spawn(move || {
                        let _guard = guard;
                        handle_room_connection(room_id, stream, peer_addr, state, shutdown);
                    })
                {
                    warn!("metaserver: failed to spawn room worker thread: {err}");
                }
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(err) => {
                if !shutdown.load(Ordering::Acquire) {
                    warn!("metaserver: room {room_id} accept error: {err}");
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }
}

enum LoginStage {
    AwaitFirst,
    AwaitLogin,
    AwaitPassword {
        username: String,
        auth_type: AuthType,
        salt: [u8; CHALLENGE_SALT_LEN],
        update_appearance: bool,
        login_player_data: Vec<u8>,
    },
    AwaitVersion {
        user_id: u32,
        username: String,
        order_id: u16,
        is_guest: bool,
    },
    Done,
}

fn handle_login_connection(
    mut stream: TcpStream,
    peer_addr: SocketAddr,
    state: Arc<Mutex<MetaserverState>>,
    shutdown: Arc<AtomicBool>,
) {
    let _ = stream.set_nodelay(true);
    if stream.set_nonblocking(true).is_err() {
        return;
    }
    let max_queue = state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .config
        .max_send_queue_bytes;
    let outbox = ClientOutbox::new(max_queue);
    let mut splitter = FrameSplitter::new();
    let mut session_key: Option<[u8; SESSION_KEY_LEN]> = None;
    let mut write_buf: Vec<u8> = Vec::new();
    let mut write_pos: usize = 0;
    let mut read_buf = [0u8; 8192];
    let mut stage = LoginStage::AwaitFirst;
    let mut last_activity = Instant::now();
    let mut close_after_flush = false;

    while !shutdown.load(Ordering::Acquire) {
        let mut did_work = false;
        let mut peer_closed = false;

        if !close_after_flush {
            loop {
                if splitter.pending() > MAX_PACKET_SIZE * 2 {
                    return;
                }
                match stream.read(&mut read_buf) {
                    Ok(0) => {
                        peer_closed = true;
                        break;
                    }
                    Ok(n) => {
                        did_work = true;
                        last_activity = Instant::now();
                        splitter.push(&read_buf[..n]);
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => return,
                }
            }

            loop {
                let raw = match splitter.next_frame() {
                    Ok(Some(raw)) => raw,
                    Ok(None) => break,
                    Err(err) => {
                        debug!("metaserver: login frame error from {peer_addr}: {err}");
                        return;
                    }
                };
                did_work = true;
                let packet = match MetaserverPacket::decode_raw(&raw) {
                    Ok(pkt) => pkt,
                    Err(err) => {
                        debug!("metaserver: login decode error from {peer_addr}: {err}");
                        return;
                    }
                };
                if !process_login_packet(
                    packet,
                    &mut stage,
                    &mut splitter,
                    &mut session_key,
                    &outbox,
                    &state,
                ) {
                    close_after_flush = true;
                    break;
                }
            }
        }

        let (outbox_closing, overflowed) = outbox.drain_into(&mut write_buf, session_key.as_ref());
        if overflowed {
            return;
        }
        if outbox_closing {
            close_after_flush = true;
        }

        match flush_write_buf(&mut stream, &mut write_buf, &mut write_pos) {
            FlushResult::Wrote => did_work = true,
            FlushResult::WouldBlock | FlushResult::Empty => {}
            FlushResult::Closed => return,
        }

        if (close_after_flush || peer_closed) && write_buf.is_empty() {
            let _ = stream.shutdown(std::net::Shutdown::Write);
            return;
        }
        if last_activity.elapsed() >= Duration::from_secs(LOGIN_IDLE_TIMEOUT_SECS) {
            return;
        }
        if !did_work {
            thread::sleep(Duration::from_millis(2));
        }
    }
}

fn process_login_packet(
    packet: MetaserverPacket,
    stage: &mut LoginStage,
    splitter: &mut FrameSplitter,
    session_key: &mut Option<[u8; SESSION_KEY_LEN]>,
    outbox: &ClientOutbox,
    state: &Arc<Mutex<MetaserverState>>,
) -> bool {
    match packet {
        MetaserverPacket::Keepalive => true,
        MetaserverPacket::Logout => false,
        MetaserverPacket::SessionKey(client_pub) => {
            if !matches!(stage, LoginStage::AwaitFirst) {
                return false;
            }
            let server_dh = DhKeyPair::generate();
            outbox.send(&MetaserverPacket::SessionKey(server_dh.public_key));
            let key = server_dh.derive_session_key(&client_pub);
            *session_key = Some(key);
            splitter.set_session_key(Some(key));
            *stage = LoginStage::AwaitLogin;
            true
        }
        MetaserverPacket::Login(login_pkt) => {
            if !matches!(stage, LoginStage::AwaitFirst | LoginStage::AwaitLogin) {
                return false;
            }
            handle_login_request(*login_pkt, stage, outbox, state)
        }
        MetaserverPacket::PasswordResponse(response) => {
            let LoginStage::AwaitPassword {
                username,
                auth_type,
                salt,
                update_appearance,
                login_player_data,
            } = std::mem::replace(stage, LoginStage::Done)
            else {
                return false;
            };
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            let key = username.to_ascii_lowercase();
            let valid_account = st.accounts_by_name.get(&key).copied().and_then(|uid| {
                let acc = st.accounts_by_id.get(&uid)?;
                let expected =
                    password_challenge_response(acc.password.as_bytes(), &salt, auth_type);
                let ok = match auth_type {
                    AuthType::Legacy => response.as_slice() == expected.as_slice(),
                    AuthType::Plaintext => until_nul(&response) == until_nul(&expected),
                    AuthType::Md5 => {
                        until_nul(&response).eq_ignore_ascii_case(until_nul(&expected))
                    }
                };
                if ok {
                    Some((uid, acc.order_id, acc.username.clone()))
                } else {
                    None
                }
            });

            let Some((user_id, order_id, canonical_name)) = valid_account else {
                outbox.send(&MetaserverPacket::Message {
                    code: MSG_INVALID_AUTH,
                    text: b"Invalid username or password.".to_vec(),
                });
                outbox.close_after_flush();
                return false;
            };

            if update_appearance
                && let Ok(mut parsed) = MetaserverPlayerData::read(&login_player_data)
                && let Some(acc) = st.accounts_by_id.get_mut(&user_id)
            {
                parsed.caste_index = acc.caste as u8;
                acc.player_data = parsed;
            }

            outbox.send(&MetaserverPacket::VersionCheckRequest);
            *stage = LoginStage::AwaitVersion {
                user_id,
                username: canonical_name,
                order_id,
                is_guest: false,
            };
            true
        }
        MetaserverPacket::VersionControl { .. } => {
            let LoginStage::AwaitVersion {
                user_id,
                username,
                order_id,
                is_guest,
            } = std::mem::replace(stage, LoginStage::Done)
            else {
                return false;
            };

            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            let token = if is_guest {
                st.pending_guest_ids.push_back(user_id);
                [0u8; ROOM_TOKEN_LEN]
            } else {
                let tok = generate_session_token();
                st.sessions.insert(
                    tok,
                    SessionRecord {
                        user_id,
                        username,
                        order_id,
                    },
                );
                tok
            };

            outbox.send(&MetaserverPacket::LoginSuccessful {
                user_id,
                order_id,
                unused: 0,
                token,
            });

            if !is_guest && let Some(acc) = st.accounts_by_id.get(&user_id) {
                let raw = acc.player_data.to_bytes();
                let aux = st.canonical_aux_for_account(acc, -1, raw.len());
                outbox.send(&MetaserverPacket::SetPlayerDataFromServer { aux, data: raw });
            }

            let rooms = st.room_list();
            outbox.send(&MetaserverPacket::RoomList(rooms));
            *stage = LoginStage::Done;
            true
        }
        _ => false,
    }
}

fn handle_login_request(
    login_pkt: LoginPacket,
    stage: &mut LoginStage,
    outbox: &ClientOutbox,
    state: &Arc<Mutex<MetaserverState>>,
) -> bool {
    let login_bytes = until_nul(&login_pkt.login_name);
    let username = String::from_utf8_lossy(login_bytes).into_owned();
    let is_guest = login_pkt.user_id < 0 || username.eq_ignore_ascii_case("guest");
    let raw_len = usize::from(login_pkt.player_data_length).min(login_pkt.player_data.len());
    let login_player_data = login_pkt.player_data[..raw_len].to_vec();

    if is_guest {
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.config.allow_guests {
            outbox.send(&MetaserverPacket::Message {
                code: MSG_GUEST_NOT_ALLOWED,
                text: b"Guest login is not allowed.".to_vec(),
            });
            outbox.close_after_flush();
            return false;
        }
        let user_id = st.alloc_guest_id();
        outbox.send(&MetaserverPacket::VersionCheckRequest);
        *stage = LoginStage::AwaitVersion {
            user_id,
            username: if username.is_empty() {
                "Guest".to_string()
            } else {
                username
            },
            order_id: 0,
            is_guest: true,
        };
        return true;
    }

    let auth_type = if login_pkt.max_authentication_type >= 2 {
        AuthType::Md5
    } else {
        AuthType::Plaintext
    };
    // High-bit-set salt bytes guarantee XOR with ASCII password bytes never introduces an early NUL.
    let mut salt = random_bytes::<CHALLENGE_SALT_LEN>();
    for b in &mut salt {
        *b |= 0x80;
    }
    outbox.send(&MetaserverPacket::PasswordChallenge {
        auth_type: auth_type as u16,
        salt,
    });
    *stage = LoginStage::AwaitPassword {
        username,
        auth_type,
        salt,
        update_appearance: (login_pkt.flags & 1) != 0,
        login_player_data,
    };
    true
}

struct RoomConnState {
    room_id: i16,
    conn_id: u64,
    peer_ip: u32,
    user_id: u32,
    username: String,
    order_id: u16,
    is_guest: bool,
    dh_done: bool,
    logged_in: bool,
    joined_roster: bool,
    deaf: bool,
    recording: Option<RecordingAssembler>,
    last_rx: Instant,
    last_ping_sent: Instant,
    pending_pings: u32,
}

fn handle_room_connection(
    room_id: i16,
    mut stream: TcpStream,
    peer_addr: SocketAddr,
    state: Arc<Mutex<MetaserverState>>,
    shutdown: Arc<AtomicBool>,
) {
    let _ = stream.set_nodelay(true);
    if stream.set_nonblocking(true).is_err() {
        return;
    }

    let (conn_id, max_queue, keepalive_idle, keepalive_limit, deaf_timeout) = {
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        (
            st.alloc_conn_id(),
            st.config.max_send_queue_bytes,
            Duration::from_secs(st.config.keepalive_idle_secs),
            st.config.keepalive_missed_limit,
            Duration::from_secs(st.config.deaf_timeout_secs),
        )
    };

    let peer_ip = match peer_addr.ip() {
        IpAddr::V4(v4) => u32::from(v4),
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map(u32::from)
            .unwrap_or_else(|| u32::from(Ipv4Addr::LOCALHOST)),
    };

    let outbox = Arc::new(ClientOutbox::new(max_queue));
    let mut splitter = FrameSplitter::new();
    let mut session_key: Option<[u8; SESSION_KEY_LEN]> = None;
    let mut write_buf: Vec<u8> = Vec::new();
    let mut write_pos: usize = 0;
    let mut read_buf = [0u8; 8192];
    let mut close_after_flush = false;

    let now = Instant::now();
    let mut conn = RoomConnState {
        room_id,
        conn_id,
        peer_ip,
        user_id: 0,
        username: String::new(),
        order_id: 0,
        is_guest: false,
        dh_done: false,
        logged_in: false,
        joined_roster: false,
        deaf: false,
        recording: None,
        last_rx: now,
        last_ping_sent: now,
        pending_pings: 0,
    };

    while !shutdown.load(Ordering::Acquire) {
        let mut did_work = false;
        let mut peer_closed = false;

        if !close_after_flush {
            loop {
                if splitter.pending() > MAX_PACKET_SIZE * 2 {
                    break;
                }
                match stream.read(&mut read_buf) {
                    Ok(0) => {
                        peer_closed = true;
                        break;
                    }
                    Ok(n) => {
                        did_work = true;
                        conn.last_rx = Instant::now();
                        conn.pending_pings = 0;
                        splitter.push(&read_buf[..n]);
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        peer_closed = true;
                        break;
                    }
                }
            }

            if splitter.pending() > MAX_PACKET_SIZE * 2 {
                break;
            }

            loop {
                let raw = match splitter.next_frame() {
                    Ok(Some(raw)) => raw,
                    Ok(None) => break,
                    Err(err) => {
                        debug!("metaserver: room {room_id} frame error from {peer_addr}: {err}");
                        close_after_flush = true;
                        break;
                    }
                };
                did_work = true;
                let packet = match MetaserverPacket::decode_raw(&raw) {
                    Ok(pkt) => pkt,
                    Err(err) => {
                        debug!("metaserver: room {room_id} decode error from {peer_addr}: {err}");
                        close_after_flush = true;
                        break;
                    }
                };
                if !process_room_packet(
                    packet,
                    &mut conn,
                    &mut splitter,
                    &mut session_key,
                    &outbox,
                    &state,
                ) {
                    close_after_flush = true;
                    break;
                }
            }

            if conn.logged_in && !close_after_flush {
                let now = Instant::now();
                if conn.deaf {
                    if now.duration_since(conn.last_rx) >= deaf_timeout {
                        debug!(
                            "metaserver: deaf player {} timed out in room {room_id}",
                            conn.user_id
                        );
                        break;
                    }
                } else if now.duration_since(conn.last_rx) >= keepalive_idle
                    && now.duration_since(conn.last_ping_sent) >= keepalive_idle
                {
                    if conn.pending_pings >= keepalive_limit {
                        debug!(
                            "metaserver: player {} missed {} keepalives in room {room_id}",
                            conn.user_id, conn.pending_pings
                        );
                        break;
                    }
                    conn.pending_pings += 1;
                    conn.last_ping_sent = now;
                    outbox.send(&MetaserverPacket::Keepalive);
                }
            }
        }

        let (outbox_closing, overflowed) = outbox.drain_into(&mut write_buf, session_key.as_ref());
        if overflowed {
            warn!(
                "metaserver: player {} send queue overflowed in room {room_id}",
                conn.user_id
            );
            break;
        }
        if outbox_closing {
            close_after_flush = true;
        }

        match flush_write_buf(&mut stream, &mut write_buf, &mut write_pos) {
            FlushResult::Wrote => did_work = true,
            FlushResult::WouldBlock | FlushResult::Empty => {}
            FlushResult::Closed => break,
        }

        if (close_after_flush || peer_closed) && write_buf.is_empty() {
            let _ = stream.shutdown(std::net::Shutdown::Write);
            break;
        }
        if !did_work {
            thread::sleep(Duration::from_millis(2));
        }
    }

    if conn.joined_roster {
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        st.remove_player_from_room(conn.room_id, conn.user_id, conn.conn_id);
    }
}

fn process_room_packet(
    packet: MetaserverPacket,
    conn: &mut RoomConnState,
    splitter: &mut FrameSplitter,
    session_key: &mut Option<[u8; SESSION_KEY_LEN]>,
    outbox: &Arc<ClientOutbox>,
    state: &Arc<Mutex<MetaserverState>>,
) -> bool {
    match packet {
        MetaserverPacket::SessionKey(client_pub) => {
            if conn.dh_done || conn.logged_in {
                return false;
            }
            let server_dh = DhKeyPair::generate();
            outbox.send(&MetaserverPacket::SessionKey(server_dh.public_key));
            let key = server_dh.derive_session_key(&client_pub);
            *session_key = Some(key);
            splitter.set_session_key(Some(key));
            conn.dh_done = true;
            true
        }
        MetaserverPacket::RoomLogin { token, login } => {
            if conn.logged_in {
                return false;
            }
            handle_room_login(token, &login, conn, outbox, state)
        }
        MetaserverPacket::Keepalive => {
            // Only echo unsolicited client keepalives to prevent infinite ping-pong with clients
            // that immediately echo server keepalives.
            if conn.pending_pings == 0 {
                conn.pending_pings = 1;
                conn.last_ping_sent = Instant::now();
                outbox.send(&MetaserverPacket::Keepalive);
            } else {
                conn.pending_pings = 0;
            }
            true
        }
        MetaserverPacket::Logout => false,
        other => {
            if !conn.logged_in {
                return false;
            }
            handle_room_authenticated_packet(other, conn, outbox, state)
        }
    }
}

fn handle_room_login(
    token: [u8; ROOM_TOKEN_LEN],
    login: &[u8],
    conn: &mut RoomConnState,
    outbox: &Arc<ClientOutbox>,
    state: &Arc<Mutex<MetaserverState>>,
) -> bool {
    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    let login_str = String::from_utf8_lossy(until_nul(login)).into_owned();

    let (user_id, username, order_id, is_guest) = if token == [0u8; ROOM_TOKEN_LEN] {
        if !st.config.allow_guests {
            outbox.send(&MetaserverPacket::Message {
                code: MSG_GUEST_NOT_ALLOWED,
                text: b"Guest login is not allowed.".to_vec(),
            });
            outbox.close_after_flush();
            return false;
        }
        let guest_id = loop {
            match st.pending_guest_ids.pop_front() {
                Some(id) if !st.is_user_in_any_room(id) => break id,
                Some(_) => continue,
                None => break st.alloc_guest_id(),
            }
        };
        let name = if login_str.is_empty() {
            "Guest".to_string()
        } else {
            login_str
        };
        (guest_id, name, 0, true)
    } else {
        let Some(session) = st.sessions.get(&token).cloned() else {
            outbox.send(&MetaserverPacket::Message {
                code: MSG_INVALID_TOKEN,
                text: b"Invalid session token.".to_vec(),
            });
            outbox.close_after_flush();
            return false;
        };
        if st.is_user_in_any_room(session.user_id) {
            outbox.send(&MetaserverPacket::Message {
                code: MSG_DUPLICATE_LOGIN,
                text: b"User is already logged in.".to_vec(),
            });
            outbox.close_after_flush();
            return false;
        }
        (session.user_id, session.username, session.order_id, false)
    };

    let Some(room) = st.rooms.get(&conn.room_id) else {
        return false;
    };
    if room.players.len() >= usize::from(room.config.max_players) {
        outbox.send(&MetaserverPacket::Message {
            code: MSG_ROOM_FULL,
            text: b"Room is full.".to_vec(),
        });
        outbox.close_after_flush();
        return false;
    }

    let max_players = room.config.max_players;
    let motd = room.config.motd.as_bytes().to_vec();

    conn.user_id = user_id;
    conn.username = username;
    conn.order_id = order_id;
    conn.is_guest = is_guest;
    conn.logged_in = true;

    outbox.send(&MetaserverPacket::RoomLoginSuccessful {
        user_id,
        unused: 0,
        max_players_per_room: max_players,
        extra: Vec::new(),
    });
    outbox.send(&MetaserverPacket::Message {
        code: MSG_ROOM_LOGIN_OK,
        text: Vec::new(),
    });
    outbox.send(&MetaserverPacket::MessageOfTheDay(motd));
    true
}

fn handle_room_authenticated_packet(
    packet: MetaserverPacket,
    conn: &mut RoomConnState,
    outbox: &Arc<ClientOutbox>,
    state: &Arc<Mutex<MetaserverState>>,
) -> bool {
    match packet {
        MetaserverPacket::SetPlayerData(raw) => {
            handle_set_player_data(raw, conn, outbox, state);
            true
        }
        MetaserverPacket::RequestFullUpdate => {
            send_full_room_update(conn, outbox, state);
            true
        }
        MetaserverPacket::SetPlayerMode { mode } => {
            let deaf = mode == player_mode::DEAF;
            conn.deaf = deaf;
            conn.last_rx = Instant::now();
            conn.pending_pings = 0;
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(room) = st.rooms.get_mut(&conn.room_id)
                && let Some(p) = room.players.get_mut(&conn.user_id)
                && p.conn_id == conn.conn_id
            {
                p.deaf = deaf;
            }
            true
        }
        MetaserverPacket::ChangeRoom { .. } => {
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            if conn.joined_roster {
                st.remove_player_from_room(conn.room_id, conn.user_id, conn.conn_id);
                conn.joined_roster = false;
            }
            let rooms = st.room_list();
            outbox.send(&MetaserverPacket::RoomList(rooms));
            outbox.close_after_flush();
            false
        }
        MetaserverPacket::RoomBroadcast(raw) => {
            handle_room_broadcast(raw, conn, outbox, state);
            true
        }
        MetaserverPacket::DirectedData {
            target_id,
            sender_id: _,
            payload,
        } => {
            handle_directed_data(target_id, payload, conn, outbox, state);
            true
        }
        MetaserverPacket::GameData {
            port,
            order_index: _,
            game_data,
        } => {
            handle_game_data(port, game_data, conn, state);
            true
        }
        MetaserverPacket::RemoveGame => {
            handle_remove_game(conn, state);
            true
        }
        MetaserverPacket::PlayerSearchQuery { query } => {
            handle_player_search(&query, outbox, state);
            true
        }
        MetaserverPacket::BuddyQuery => {
            handle_buddy_query(conn, outbox, state);
            true
        }
        MetaserverPacket::OrderQuery => {
            handle_order_query(conn, outbox, state);
            true
        }
        MetaserverPacket::UpdateBuddy { player_id, action } => {
            handle_update_buddy(conn, player_id, action != 0, outbox, state);
            true
        }
        MetaserverPacket::PlayerInfoQuery { player_id } => {
            let reply = {
                let st = state.lock().unwrap_or_else(|e| e.into_inner());
                st.build_player_info_reply(player_id)
            };
            outbox.send(&MetaserverPacket::PlayerInfoReply(Box::new(reply)));
            true
        }
        MetaserverPacket::UpdatePlayerInfo {
            city,
            state: region,
            country,
            quote,
        } => {
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(acc) = st.accounts_by_id.get_mut(&conn.user_id) {
                acc.city = String::from_utf8_lossy(until_nul(&city)).into_owned();
                acc.state = String::from_utf8_lossy(until_nul(&region)).into_owned();
                acc.country = String::from_utf8_lossy(until_nul(&country)).into_owned();
                acc.quote = String::from_utf8_lossy(until_nul(&quote)).into_owned();
            }
            true
        }
        MetaserverPacket::ResetGame => {
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(room) = st.rooms.get_mut(&conn.room_id)
                && let Some(game) = room
                    .games
                    .values_mut()
                    .find(|g| g.host_user_id == conn.user_id && g.host_conn_id == conn.conn_id)
            {
                game.started_at = None;
                game.player_ids.clear();
                game.player_teams.clear();
                game.aux.seconds_remaining = 0;
            }
            conn.recording = None;
            true
        }
        MetaserverPacket::GamePlayerList {
            game_id,
            player_ids,
        } => {
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(room) = st.rooms.get_mut(&conn.room_id)
                && let Some(game) = find_host_game_mut(room, game_id, conn.user_id, conn.conn_id)
            {
                game.player_ids = player_ids;
            }
            true
        }
        MetaserverPacket::GamePlayerTeams(teams) => {
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(room) = st.rooms.get_mut(&conn.room_id)
                && let Some(game) =
                    find_host_game_mut(room, teams.game_id, conn.user_id, conn.conn_id)
            {
                game.player_teams = teams.teams;
            }
            true
        }
        MetaserverPacket::StartGame { game_id, .. } => {
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(room) = st.rooms.get_mut(&conn.room_id) {
                let updated = if let Some(game) =
                    find_host_game_mut(room, game_id, conn.user_id, conn.conn_id)
                {
                    game.started_at = Some(Instant::now());
                    let mut aux = game.live_aux();
                    aux.verb = verb::CHANGE as u8;
                    Some(GameListEntry {
                        aux,
                        raw_data: game.raw_data.clone(),
                    })
                } else {
                    None
                };
                if let Some(entry) = updated {
                    let pkt = MetaserverPacket::GameList(vec![entry]);
                    for p in room.players.values().filter(|p| !p.deaf) {
                        p.outbox.send(&pkt);
                    }
                }
            }
            true
        }
        MetaserverPacket::GameScore(score) => {
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            let room_type = st
                .rooms
                .get(&conn.room_id)
                .map_or(0, |r| r.config.room_type);
            st.apply_game_score(room_type, &score);
            true
        }
        MetaserverPacket::RecordingStreamHeader(chunk) => {
            handle_recording_header(chunk, conn, state);
            true
        }
        MetaserverPacket::RecordingStreamCommand(chunk) => {
            if let Some(rec) = conn.recording.as_mut() {
                rec.push_command(&chunk);
            }
            true
        }
        MetaserverPacket::RecordingStreamEnd { final_tick } => {
            handle_recording_end(final_tick, conn, state);
            true
        }
        MetaserverPacket::DataChunkReply(_) => true,
        _ => true,
    }
}

fn handle_set_player_data(
    raw: Vec<u8>,
    conn: &mut RoomConnState,
    outbox: &Arc<ClientOutbox>,
    state: &Arc<Mutex<MetaserverState>>,
) {
    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    let first_join = !conn.joined_roster;

    let (canonical_raw, aux) = if conn.is_guest {
        let mut pd = MetaserverPlayerData::read(&raw).unwrap_or_default();
        pd.caste_index = 0xff;
        if pd.name.is_empty() {
            pd.name = conn.username.as_bytes().to_vec();
        }
        let encoded = pd.to_bytes();
        let aux = PlayerAuxData {
            verb: if first_join { verb::ADD } else { verb::CHANGE },
            flags: PLAYER_FLAG_GUEST,
            ranking: 0,
            player_id: conn.user_id,
            room_id: i32::from(conn.room_id),
            caste_icon: 0xffff,
            player_data_length: encoded.len() as u16,
            order_id: 0,
            unused: 0,
        };
        (encoded, aux)
    } else if let Some(acc) = st.accounts_by_id.get_mut(&conn.user_id) {
        let mut pd = MetaserverPlayerData::read(&raw).unwrap_or_else(|_| acc.player_data.clone());
        pd.caste_index = acc.caste as u8;
        if pd.name.is_empty() {
            pd.name = acc.username.as_bytes().to_vec();
        }
        let encoded = pd.to_bytes();
        acc.player_data = pd;
        let mut aux = PlayerAuxData {
            verb: if first_join { verb::ADD } else { verb::CHANGE },
            flags: acc.flags,
            ranking: i32::from(acc.scores[0].points),
            player_id: acc.user_id,
            room_id: i32::from(conn.room_id),
            caste_icon: acc.caste as u16,
            player_data_length: encoded.len() as u16,
            order_id: acc.order_id,
            unused: 0,
        };
        aux.player_data_length = encoded.len() as u16;
        (encoded, aux)
    } else {
        let aux = PlayerAuxData {
            verb: if first_join { verb::ADD } else { verb::CHANGE },
            flags: 0,
            ranking: 0,
            player_id: conn.user_id,
            room_id: i32::from(conn.room_id),
            caste_icon: 0,
            player_data_length: raw.len() as u16,
            order_id: conn.order_id,
            unused: 0,
        };
        (raw, aux)
    };

    let buddies = st.buddies_for(conn.user_id);
    let order_members = st.order_members_for(conn.order_id);

    let Some(room) = st.rooms.get_mut(&conn.room_id) else {
        return;
    };

    let entry = RoomPlayer {
        conn_id: conn.conn_id,
        user_id: conn.user_id,
        username: conn.username.clone(),
        aux,
        raw_data: canonical_raw.clone(),
        deaf: conn.deaf,
        outbox: outbox.clone(),
    };

    if first_join {
        let delta_pkt = MetaserverPacket::PlayerList(vec![PlayerListEntry {
            aux,
            raw_data: canonical_raw.clone(),
        }]);
        for other in room.players.values().filter(|p| !p.deaf) {
            other.outbox.send(&delta_pkt);
        }

        room.players.insert(conn.user_id, entry);
        conn.joined_roster = true;

        let all_players: Vec<PlayerListEntry> = room
            .players
            .values()
            .map(|p| {
                let mut a = p.aux;
                a.verb = verb::ADD;
                PlayerListEntry {
                    aux: a,
                    raw_data: p.raw_data.clone(),
                }
            })
            .collect();
        let all_games: Vec<GameListEntry> = room
            .games
            .values()
            .map(|g| {
                let mut a = g.live_aux();
                a.verb = verb::ADD as u8;
                GameListEntry {
                    aux: a,
                    raw_data: g.raw_data.clone(),
                }
            })
            .collect();

        outbox.send(&MetaserverPacket::PlayerList(all_players));
        outbox.send(&MetaserverPacket::GameList(all_games));
        outbox.send(&MetaserverPacket::SetPlayerDataFromServer {
            aux,
            data: canonical_raw,
        });
        outbox.send(&MetaserverPacket::BuddyList(buddies));
        outbox.send(&MetaserverPacket::OrderMemberList(order_members));
    } else {
        room.players.insert(conn.user_id, entry);
        let delta_pkt = MetaserverPacket::PlayerList(vec![PlayerListEntry {
            aux,
            raw_data: canonical_raw,
        }]);
        for p in room.players.values().filter(|p| !p.deaf) {
            p.outbox.send(&delta_pkt);
        }
    }
}

fn send_full_room_update(
    conn: &RoomConnState,
    outbox: &Arc<ClientOutbox>,
    state: &Arc<Mutex<MetaserverState>>,
) {
    let st = state.lock().unwrap_or_else(|e| e.into_inner());
    let Some(room) = st.rooms.get(&conn.room_id) else {
        return;
    };
    let all_players: Vec<PlayerListEntry> = room
        .players
        .values()
        .map(|p| {
            let mut a = p.aux;
            a.verb = verb::ADD;
            PlayerListEntry {
                aux: a,
                raw_data: p.raw_data.clone(),
            }
        })
        .collect();
    let all_games: Vec<GameListEntry> = room
        .games
        .values()
        .map(|g| {
            let mut a = g.live_aux();
            a.verb = verb::ADD as u8;
            GameListEntry {
                aux: a,
                raw_data: g.raw_data.clone(),
            }
        })
        .collect();
    let buddies = st.buddies_for(conn.user_id);
    let order_members = st.order_members_for(conn.order_id);
    let rooms = st.room_list();

    outbox.send(&MetaserverPacket::PlayerList(all_players));
    outbox.send(&MetaserverPacket::GameList(all_games));
    outbox.send(&MetaserverPacket::BuddyList(buddies));
    outbox.send(&MetaserverPacket::OrderMemberList(order_members));
    outbox.send(&MetaserverPacket::RoomList(rooms));
}

fn handle_room_broadcast(
    raw: Vec<u8>,
    conn: &RoomConnState,
    outbox: &Arc<ClientOutbox>,
    state: &Arc<Mutex<MetaserverState>>,
) {
    if let Ok(mut chat) = ChatPacket::read(&raw) {
        chat.sender_id = conn.user_id;
        let msg_text = String::from_utf8_lossy(until_nul(&chat.message)).into_owned();
        if let Some(cmd_line) = msg_text.trim().strip_prefix('.') {
            let reply = execute_dot_command(cmd_line, conn, state);
            outbox.send(&MetaserverPacket::MessageOfTheDay(reply.into_bytes()));
            return;
        }
        let st = state.lock().unwrap_or_else(|e| e.into_inner());
        if chat.sender_name.is_empty()
            && let Some(room) = st.rooms.get(&conn.room_id)
            && let Some(p) = room.players.get(&conn.user_id)
        {
            chat.sender_name = player_display_name(p).into_bytes();
        }
        let sanitized = chat.to_bytes();
        let pkt = MetaserverPacket::RoomBroadcast(sanitized);
        if let Some(room) = st.rooms.get(&conn.room_id) {
            for p in room.players.values().filter(|p| !p.deaf) {
                p.outbox.send(&pkt);
            }
        }
        return;
    }

    let st = state.lock().unwrap_or_else(|e| e.into_inner());
    let pkt = MetaserverPacket::RoomBroadcast(raw);
    if let Some(room) = st.rooms.get(&conn.room_id) {
        for p in room.players.values().filter(|p| !p.deaf) {
            p.outbox.send(&pkt);
        }
    }
}

fn handle_directed_data(
    target_id: u32,
    payload: Vec<u8>,
    conn: &RoomConnState,
    outbox: &Arc<ClientOutbox>,
    state: &Arc<Mutex<MetaserverState>>,
) {
    let real_sender = conn.user_id;
    let st = state.lock().unwrap_or_else(|e| e.into_inner());
    let target_outbox = st
        .rooms
        .get(&conn.room_id)
        .and_then(|r| r.players.get(&target_id))
        .or_else(|| st.find_online_player(target_id).map(|(_, p)| p))
        .map(|p| p.outbox.clone());

    let Some(target_outbox) = target_outbox else {
        outbox.send(&MetaserverPacket::MessageOfTheDay(
            b"Player not found.".to_vec(),
        ));
        return;
    };

    if let Ok(mut chat) = ChatPacket::read(&payload) {
        let orig_flags = chat.flags;
        chat.sender_id = real_sender;
        chat.target_id = target_id;
        if chat.sender_name.is_empty()
            && let Some(room) = st.rooms.get(&conn.room_id)
            && let Some(p) = room.players.get(&real_sender)
        {
            chat.sender_name = player_display_name(p).into_bytes();
        }

        let mut for_target = chat.clone();
        for_target.flags = orig_flags & !CHAT_FLAG_LOCAL_ECHO;
        target_outbox.send(&MetaserverPacket::DirectedData {
            target_id,
            sender_id: real_sender,
            payload: for_target.to_bytes(),
        });

        if target_id != real_sender {
            let mut for_sender = chat;
            for_sender.flags = orig_flags | CHAT_FLAG_LOCAL_ECHO;
            outbox.send(&MetaserverPacket::DirectedData {
                target_id,
                sender_id: real_sender,
                payload: for_sender.to_bytes(),
            });
        }
    } else {
        target_outbox.send(&MetaserverPacket::DirectedData {
            target_id,
            sender_id: real_sender,
            payload,
        });
    }
}

fn execute_dot_command(
    cmd_line: &str,
    conn: &RoomConnState,
    state: &Arc<Mutex<MetaserverState>>,
) -> String {
    let mut parts = cmd_line.splitn(2, char::is_whitespace);
    let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
    let arg = parts.next().unwrap_or("").trim();

    match cmd.as_str() {
        "help" => "Commands: .help .time .userid [name] .caste [name] .whereami .gameinfo .who"
            .to_string(),
        "time" => format_utc_now(),
        "userid" => {
            let st = state.lock().unwrap_or_else(|e| e.into_inner());
            if arg.is_empty() {
                let name = st
                    .rooms
                    .get(&conn.room_id)
                    .and_then(|r| r.players.get(&conn.user_id))
                    .map(player_display_name)
                    .unwrap_or_else(|| conn.username.clone());
                format!("User ID for {name}: {}", conn.user_id)
            } else {
                let needle = arg.to_ascii_lowercase();
                let mut matches = Vec::new();
                for (&rid, room) in &st.rooms {
                    for p in room.players.values() {
                        let name = player_display_name(p);
                        if name.to_ascii_lowercase().contains(&needle)
                            || p.username.to_ascii_lowercase().contains(&needle)
                        {
                            matches.push(format!("{name}: {} (room {rid})", p.user_id));
                        }
                    }
                }
                if matches.is_empty() {
                    format!("No online player matching {arg:?}.")
                } else {
                    matches.join(", ")
                }
            }
        }
        "caste" => {
            let st = state.lock().unwrap_or_else(|e| e.into_inner());
            if arg.is_empty() {
                let (name, caste) = st
                    .rooms
                    .get(&conn.room_id)
                    .and_then(|r| r.players.get(&conn.user_id))
                    .map(|p| (player_display_name(p), p.aux.caste_icon as i16))
                    .unwrap_or_else(|| (conn.username.clone(), -1));
                format!("Caste for {name}: {caste}")
            } else {
                let needle = arg.to_ascii_lowercase();
                for room in st.rooms.values() {
                    for p in room.players.values() {
                        let name = player_display_name(p);
                        if name.to_ascii_lowercase().contains(&needle)
                            || p.username.to_ascii_lowercase().contains(&needle)
                        {
                            return format!("Caste for {name}: {}", p.aux.caste_icon as i16);
                        }
                    }
                }
                format!("No online player matching {arg:?}.")
            }
        }
        "whereami" => {
            let st = state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(room) = st.rooms.get(&conn.room_id) {
                format!(
                    "Room {} (type {}, flags {}): {}/{} players, {} games",
                    room.config.room_id,
                    room.config.room_type,
                    room.config.flags,
                    room.players.len(),
                    room.config.max_players,
                    room.games.len()
                )
            } else {
                format!("Room {}", conn.room_id)
            }
        }
        "gameinfo" => {
            let st = state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(room) = st.rooms.get(&conn.room_id) else {
                return "No active games in this room.".to_string();
            };
            if room.games.is_empty() {
                return "No active games in this room.".to_string();
            }
            let lines: Vec<String> = room
                .games
                .values()
                .map(|g| {
                    if let Ok(blob) = MetaserverGameBlob::read(&g.raw_data) {
                        let gname = String::from_utf8_lossy(&blob.game_name);
                        let mname = String::from_utf8_lossy(&blob.map_name);
                        format!(
                            "Game #{}: {} on {} ({} players, port {})",
                            g.game_id, gname, mname, blob.player_count, g.aux.port
                        )
                    } else {
                        format!("Game #{} (port {})", g.game_id, g.aux.port)
                    }
                })
                .collect();
            lines.join(" | ")
        }
        "who" => {
            let st = state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(room) = st.rooms.get(&conn.room_id) else {
                return "0 players in room.".to_string();
            };
            let names: Vec<String> = room
                .players
                .values()
                .map(|p| format!("{} ({})", player_display_name(p), p.user_id))
                .collect();
            format!(
                "{} player(s) in room {}: {}",
                names.len(),
                conn.room_id,
                names.join(", ")
            )
        }
        _ => format!("Unknown command .{cmd}. Try .help."),
    }
}

fn handle_game_data(
    port: u16,
    game_data: Vec<u8>,
    conn: &RoomConnState,
    state: &Arc<Mutex<MetaserverState>>,
) {
    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    let existing_id = st.rooms.get(&conn.room_id).and_then(|r| {
        r.games
            .values()
            .find(|g| g.host_user_id == conn.user_id && g.host_conn_id == conn.conn_id)
            .map(|g| g.game_id)
    });

    let (game_id, is_new) = match existing_id {
        Some(id) => (id, false),
        None => (st.alloc_game_id(), true),
    };

    let time_limit_secs = MetaserverGameBlob::read(&game_data)
        .ok()
        .map_or(0, |b| b.parameters.time_limit / TICKS_PER_SECOND);

    let Some(room) = st.rooms.get_mut(&conn.room_id) else {
        return;
    };
    let scoring = match room.config.room_type {
        1 => 1,
        2 => 2,
        _ => 0,
    };

    let prev = room.games.get(&game_id);
    let started_at = prev.and_then(|g| g.started_at);
    let player_ids = prev.map(|g| g.player_ids.clone()).unwrap_or_default();
    let player_teams = prev.map(|g| g.player_teams.clone()).unwrap_or_default();

    let aux = GameAuxData {
        game_id,
        host_ip: conn.peer_ip,
        port,
        verb: if is_new {
            verb::ADD as u8
        } else {
            verb::CHANGE as u8
        },
        scoring,
        unused_0c: 0,
        seconds_remaining: 0,
        game_data_length: game_data.len() as u16,
        unused_16: [0; 2],
        unused_18: [0; 8],
    };

    let game = RoomGame {
        game_id,
        host_user_id: conn.user_id,
        host_conn_id: conn.conn_id,
        aux,
        raw_data: game_data.clone(),
        time_limit_secs,
        started_at,
        player_ids,
        player_teams,
    };
    let live_aux = game.live_aux();
    room.games.insert(game_id, game);

    let pkt = MetaserverPacket::GameList(vec![GameListEntry {
        aux: live_aux,
        raw_data: game_data,
    }]);
    for p in room.players.values().filter(|p| !p.deaf) {
        p.outbox.send(&pkt);
    }
}

fn handle_remove_game(conn: &mut RoomConnState, state: &Arc<Mutex<MetaserverState>>) {
    conn.recording = None;
    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    let Some(room) = st.rooms.get_mut(&conn.room_id) else {
        return;
    };
    let game_id = room
        .games
        .values()
        .find(|g| g.host_user_id == conn.user_id && g.host_conn_id == conn.conn_id)
        .map(|g| g.game_id);
    if let Some(gid) = game_id
        && let Some(mut game) = room.games.remove(&gid)
    {
        game.aux.verb = verb::DELETE as u8;
        game.aux.game_data_length = 0;
        let pkt = MetaserverPacket::GameList(vec![GameListEntry {
            aux: game.aux,
            raw_data: Vec::new(),
        }]);
        for p in room.players.values().filter(|p| !p.deaf) {
            p.outbox.send(&pkt);
        }
    }
}

fn handle_player_search(
    query: &[u8],
    outbox: &Arc<ClientOutbox>,
    state: &Arc<Mutex<MetaserverState>>,
) {
    let needle = String::from_utf8_lossy(until_nul(query)).to_ascii_lowercase();
    let st = state.lock().unwrap_or_else(|e| e.into_inner());
    let mut results = Vec::new();
    for (&room_id, room) in &st.rooms {
        for p in room.players.values() {
            let display = player_display_name(p).to_ascii_lowercase();
            let team = MetaserverPlayerData::read(&p.raw_data)
                .ok()
                .map(|pd| String::from_utf8_lossy(&pd.team_name).to_ascii_lowercase())
                .unwrap_or_default();
            if needle.is_empty()
                || display.contains(&needle)
                || team.contains(&needle)
                || p.username.to_ascii_lowercase().contains(&needle)
            {
                let mut aux = p.aux;
                aux.verb = verb::ADD;
                results.push(PlayerSearchEntry {
                    room_id: room_id as u32,
                    aux,
                    raw_data: p.raw_data.clone(),
                });
            }
        }
    }
    outbox.send(&MetaserverPacket::PlayerSearchReply(results));
}

fn handle_buddy_query(
    conn: &RoomConnState,
    outbox: &Arc<ClientOutbox>,
    state: &Arc<Mutex<MetaserverState>>,
) {
    let st = state.lock().unwrap_or_else(|e| e.into_inner());
    let buddies = st.buddies_for(conn.user_id);
    let mut results = Vec::new();
    for slot in buddies {
        if slot.player_id == 0 {
            continue;
        }
        if let Some((room_id, p)) = st.find_online_player(slot.player_id) {
            let mut aux = p.aux;
            aux.verb = verb::ADD;
            results.push(PlayerSearchEntry {
                room_id: room_id as u32,
                aux,
                raw_data: p.raw_data.clone(),
            });
        }
    }
    outbox.send(&MetaserverPacket::BuddyQueryReply(results));
}

fn handle_order_query(
    conn: &RoomConnState,
    outbox: &Arc<ClientOutbox>,
    state: &Arc<Mutex<MetaserverState>>,
) {
    let st = state.lock().unwrap_or_else(|e| e.into_inner());
    let mut results = Vec::new();
    if conn.order_id != 0 {
        for (&room_id, room) in &st.rooms {
            for p in room.players.values() {
                if p.aux.order_id == conn.order_id {
                    let mut aux = p.aux;
                    aux.verb = verb::ADD;
                    results.push(PlayerSearchEntry {
                        room_id: room_id as u32,
                        aux,
                        raw_data: p.raw_data.clone(),
                    });
                }
            }
        }
    }
    outbox.send(&MetaserverPacket::OrderQueryReply(results));
}

fn handle_update_buddy(
    conn: &RoomConnState,
    target_id: u32,
    add: bool,
    outbox: &Arc<ClientOutbox>,
    state: &Arc<Mutex<MetaserverState>>,
) {
    if target_id == 0 || target_id == conn.user_id {
        return;
    }
    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    let my_id = conn.user_id;

    let my_list = {
        let list = st
            .buddies
            .entry(my_id)
            .or_insert([BuddyEntry::default(); BUDDY_LIST_SLOTS]);
        if add {
            insert_buddy_slot(list, target_id, 1);
        } else {
            remove_buddy_slot(list, target_id);
        }
        *list
    };

    let target_list = {
        let list = st
            .buddies
            .entry(target_id)
            .or_insert([BuddyEntry::default(); BUDDY_LIST_SLOTS]);
        if add {
            insert_buddy_slot(list, my_id, 1);
        } else {
            remove_buddy_slot(list, my_id);
        }
        *list
    };

    let target_outbox = st
        .find_online_player(target_id)
        .map(|(_, p)| p.outbox.clone());

    outbox.send(&MetaserverPacket::BuddyList(my_list));
    if let Some(other) = target_outbox {
        other.send(&MetaserverPacket::BuddyList(target_list));
    }
}

fn insert_buddy_slot(list: &mut [BuddyEntry; BUDDY_LIST_SLOTS], player_id: u32, buddy_type: u8) {
    if let Some(existing) = list.iter_mut().find(|e| e.player_id == player_id) {
        existing.buddy_type = buddy_type;
        return;
    }
    if let Some(empty) = list.iter_mut().find(|e| e.player_id == 0) {
        *empty = BuddyEntry {
            player_id,
            buddy_type,
            padding: [0; 3],
        };
    }
}

fn remove_buddy_slot(list: &mut [BuddyEntry; BUDDY_LIST_SLOTS], player_id: u32) {
    for entry in list.iter_mut() {
        if entry.player_id == player_id {
            *entry = BuddyEntry::default();
        }
    }
}

fn handle_recording_header(
    chunk: Vec<u8>,
    conn: &mut RoomConnState,
    state: &Arc<Mutex<MetaserverState>>,
) {
    let (enabled, max_bytes, game_id) = {
        let st = state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(room) = st.rooms.get(&conn.room_id) else {
            return;
        };
        let enabled = st.config.recordings_dir.is_some()
            && (room.config.flags & RECORDING_STREAM_ROOM_MASK) == RECORDING_STREAM_ROOM_MASK;
        let game_id = room
            .games
            .values()
            .find(|g| g.host_user_id == conn.user_id && g.host_conn_id == conn.conn_id)
            .map_or(0, |g| g.game_id);
        (enabled, st.config.max_recording_bytes, game_id)
    };
    if !enabled {
        return;
    }
    let rec = conn
        .recording
        .get_or_insert_with(|| RecordingAssembler::new(game_id, max_bytes));
    if rec.game_id == 0 && game_id != 0 {
        rec.game_id = game_id;
    }
    rec.push_header(&chunk);
}

fn handle_recording_end(
    final_tick: u32,
    conn: &mut RoomConnState,
    state: &Arc<Mutex<MetaserverState>>,
) {
    let Some(rec) = conn.recording.take() else {
        return;
    };
    let dir = {
        let st = state.lock().unwrap_or_else(|e| e.into_inner());
        st.config.recordings_dir.clone()
    };
    let Some(dir) = dir else {
        return;
    };
    match rec.finish_and_write(&dir, final_tick) {
        Ok(Some(path)) => info!("metaserver: saved streamed recording {}", path.display()),
        Ok(None) => warn!("metaserver: discarded empty or oversized recording stream"),
        Err(err) => warn!("metaserver: failed to write streamed recording: {err}"),
    }
}

fn find_host_game_mut(
    room: &mut RoomState,
    game_id: u32,
    host_user_id: u32,
    host_conn_id: u64,
) -> Option<&mut RoomGame> {
    if game_id != 0
        && room
            .games
            .get(&game_id)
            .is_some_and(|g| g.host_user_id == host_user_id && g.host_conn_id == host_conn_id)
    {
        return room.games.get_mut(&game_id);
    }
    room.games
        .values_mut()
        .find(|g| g.host_user_id == host_user_id && g.host_conn_id == host_conn_id)
}

fn player_display_name(player: &RoomPlayer) -> String {
    if let Ok(pd) = MetaserverPlayerData::read(&player.raw_data)
        && !pd.name.is_empty()
    {
        return String::from_utf8_lossy(&pd.name).into_owned();
    }
    player.username.clone()
}

enum FlushResult {
    Empty,
    Wrote,
    WouldBlock,
    Closed,
}

fn flush_write_buf(stream: &mut TcpStream, buf: &mut Vec<u8>, pos: &mut usize) -> FlushResult {
    let mut wrote_any = false;
    while *pos < buf.len() {
        match stream.write(&buf[*pos..]) {
            Ok(0) => return FlushResult::Closed,
            Ok(n) => {
                *pos += n;
                wrote_any = true;
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                return if wrote_any {
                    FlushResult::Wrote
                } else {
                    FlushResult::WouldBlock
                };
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return FlushResult::Closed,
        }
    }
    if *pos > 0 {
        buf.clear();
        *pos = 0;
    }
    if wrote_any {
        FlushResult::Wrote
    } else {
        FlushResult::Empty
    }
}

fn generate_session_token() -> [u8; ROOM_TOKEN_LEN] {
    loop {
        let tok = random_bytes::<ROOM_TOKEN_LEN>();
        if tok.iter().any(|&b| b != 0) {
            return tok;
        }
    }
}

fn random_bytes<const N: usize>() -> [u8; N] {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let mut out = [0u8; N];
    let mut at = 0;
    while at < N {
        let mut hasher = RandomState::new().build_hasher();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        hasher.write_u64(nanos);
        hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
        let word = hasher.finish().to_le_bytes();
        let take = (N - at).min(8);
        out[at..at + take].copy_from_slice(&word[..take]);
        at += take;
    }
    out
}

fn format_utc_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    let (year, month, day) = civil_from_days(days);
    format!("Server time: {year:04}-{month:02}-{day:02} {hour:02}:{min:02}:{sec:02} UTC")
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_toml_config_roundtrip() {
        let toml = r#"
bind_addr = "127.0.0.1"
login_port = 0
advertised_host = "127.0.0.1"
allow_guests = false
recordings_dir = "recs"
max_connections = 64
max_send_queue_bytes = 262144
keepalive_idle_secs = 5
deaf_timeout_secs = 120
server_name = "Local Meta"

[[rooms]]
room_id = 0
port = 0
room_type = 0
flags = 0
max_players = 32
motd = "Lobby"

[[rooms]]
room_id = 1
port = 0
room_type = 1
flags = 3
max_players = 16
motd = "Ranked"

[[accounts]]
username = "alric"
password = "secret"
user_id = 101
order_id = 7
order_name = "The Nine"
caste = 12
flags = 1
city = "Madrigal"
state = "West"
country = "Province"
quote = "Hold the line."
"#;
        let cfg = MetaserverConfig::parse(toml, Path::new("/tmp/meta")).unwrap();
        assert_eq!(cfg.bind_addr, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(cfg.login_port, 0);
        assert_eq!(cfg.advertised_host, u32::from(Ipv4Addr::LOCALHOST));
        assert!(!cfg.allow_guests);
        assert_eq!(cfg.recordings_dir, Some(PathBuf::from("/tmp/meta/recs")));
        assert_eq!(cfg.max_connections, 64);
        assert_eq!(cfg.rooms.len(), 2);
        assert_eq!(cfg.rooms[1].flags, 3);
        assert_eq!(cfg.accounts.len(), 1);
        assert_eq!(cfg.accounts[0].user_id, 101);
        assert_eq!(cfg.accounts[0].order_name, "The Nine");
    }

    #[test]
    fn sanitize_filename_has_no_path_separators() {
        let name = sanitize_recording_filename(42, 1800);
        assert_eq!(name, "game_42_1800.m2rec");
        assert!(!name.contains('/'));
        assert!(!name.contains('\\'));
        assert!(!name.contains(".."));
    }

    #[test]
    fn civil_date_matches_epoch() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_000), (2024, 10, 4));
    }
}
