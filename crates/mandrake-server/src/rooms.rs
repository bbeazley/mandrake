use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;
use std::io::{self, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow};
use tracing::{info, warn};

use crate::config::{Config, RoomsConfig};
use crate::game::{RoomInviteInfo, RoomPluginRef, RoomSignal, Server};
use crate::proxy::{Request, parse_request, plain_bytes, read_head_within};
use crate::site::{self, Reply, SiteConfig, json_string};

pub use mandrake_common::invite_url::{MAX_ROOM_CODE_LEN, MIN_ROOM_CODE_LEN};

pub fn validate_room_code(raw: &str) -> Result<String, RoomError> {
    mandrake_common::invite_url::validate_room_code(raw)
        .map_err(|e| RoomError::InvalidCode(e.to_string()))
}
const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
const REAPER_INTERVAL: Duration = Duration::from_millis(250);
const WORKER_READY_TIMEOUT: Duration = Duration::from_secs(5);
const CONTROL_IO_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONTROL_CONNECTIONS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoomError {
    InvalidCode(String),
    RateLimited { retry_after_secs: u64 },
    Full { max_rooms: usize },
    WorkerFailed(String),
    Stopped,
}

impl RoomError {
    pub fn status_line(&self) -> &'static str {
        match self {
            Self::InvalidCode(_) => "400 Bad Request",
            Self::RateLimited { .. } => "429 Too Many Requests",
            Self::Full { .. } | Self::WorkerFailed(_) | Self::Stopped => "503 Service Unavailable",
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidCode(_) => "invalid_room_code",
            Self::RateLimited { .. } => "rate_limited",
            Self::Full { .. } => "server_full",
            Self::WorkerFailed(_) => "worker_failed",
            Self::Stopped => "shutting_down",
        }
    }

    pub fn extra_headers(&self) -> String {
        match self {
            Self::RateLimited { retry_after_secs } => {
                format!("Retry-After: {retry_after_secs}\r\n")
            }
            Self::Full { .. } => "Retry-After: 5\r\n".to_owned(),
            _ => String::new(),
        }
    }

    pub fn to_json(&self) -> String {
        match self {
            Self::RateLimited { retry_after_secs } => format!(
                "{{\"error\":{},\"retry_after_secs\":{retry_after_secs},\"message\":{}}}",
                json_string(self.code()),
                json_string(&self.to_string()),
            ),
            Self::Full { max_rooms } => format!(
                "{{\"error\":{},\"max_rooms\":{max_rooms},\"message\":{}}}",
                json_string(self.code()),
                json_string(&self.to_string()),
            ),
            _ => format!(
                "{{\"error\":{},\"message\":{}}}",
                json_string(self.code()),
                json_string(&self.to_string()),
            ),
        }
    }
}

impl fmt::Display for RoomError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCode(msg) => f.write_str(msg),
            Self::RateLimited { retry_after_secs } => write!(
                f,
                "Room creation rate limit exceeded; retry in {retry_after_secs}s."
            ),
            Self::Full { max_rooms } => write!(f, "All {max_rooms} game rooms are currently full."),
            Self::WorkerFailed(msg) => write!(f, "Failed to start room: {msg}"),
            Self::Stopped => f.write_str("Room server is shutting down."),
        }
    }
}

impl std::error::Error for RoomError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomResolution {
    pub room: String,
    pub port: u16,
    pub created: bool,
    pub players: usize,
    pub max_players: u16,
}

impl RoomResolution {
    pub fn to_json(&self) -> String {
        format!(
            "{{\"room\":{},\"port\":{},\"created\":{},\"players\":{},\"max_players\":{}}}",
            json_string(&self.room),
            self.port,
            self.created,
            self.players,
            self.max_players,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomSummary {
    pub room: String,
    pub port: u16,
    pub players: usize,
    pub max_players: u16,
    pub age_secs: u64,
    pub empty_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomListSnapshot {
    pub active_rooms: usize,
    pub max_rooms: usize,
    pub rooms: Vec<RoomSummary>,
}

impl RoomListSnapshot {
    pub fn to_json(&self) -> String {
        let items: Vec<String> = self
            .rooms
            .iter()
            .map(|r| {
                format!(
                    "{{\"room\":{},\"port\":{},\"players\":{},\"max_players\":{},\"age_secs\":{},\"empty_secs\":{}}}",
                    json_string(&r.room),
                    r.port,
                    r.players,
                    r.max_players,
                    r.age_secs,
                    r.empty_secs,
                )
            })
            .collect();
        format!(
            "{{\"enabled\":true,\"active_rooms\":{},\"max_rooms\":{},\"rooms\":[{}]}}",
            self.active_rooms,
            self.max_rooms,
            items.join(","),
        )
    }
}

pub trait RoomBackend: Send + Sync {
    fn spawn_room(
        &self,
        room: &str,
        bind_addr: SocketAddr,
        signal: Arc<RoomSignal>,
    ) -> anyhow::Result<JoinHandle<()>>;
}

pub struct ServerRoomBackend {
    base_config: Config,
    prepared_game_dir: PathBuf,
    stop_at_tick: Option<u32>,
}

impl ServerRoomBackend {
    pub fn new(config: Config, stop_at_tick: Option<u32>) -> anyhow::Result<Self> {
        let prepared_game_dir = config.game_dir()?;
        std::fs::create_dir_all(&config.films_dir)
            .with_context(|| format!("films_dir {}", config.films_dir.display()))?;
        Ok(Self {
            base_config: config,
            prepared_game_dir,
            stop_at_tick,
        })
    }

    pub fn room_invite_for(&self, room: &str) -> RoomInviteInfo {
        RoomInviteInfo {
            room: room.to_owned(),
            public_host: self.base_config.rooms.public_host.clone(),
        }
    }

    pub fn room_plugins_config(&self) -> RoomPluginsConfig {
        let downloads_dir = self
            .base_config
            .plugins_dir
            .clone()
            .unwrap_or_else(|| self.prepared_game_dir.join("plugins"));
        let max_download_bytes = self.base_config.plugins.max_download_bytes();
        RoomPluginsConfig {
            allow_downloads: self.base_config.plugins.allow_downloads,
            max_download_bytes,
            site: SiteConfig {
                downloads_dir: Some(downloads_dir),
                offered_plugins: self.base_config.plugins.offered_plugins.clone(),
                allow_downloads: Some(self.base_config.plugins.allow_downloads),
                max_download_bytes: Some(max_download_bytes),
                experimental_m3_maps: self.base_config.experimental_m3_maps,
                m3_maps_dir: Some(self.base_config.m3_maps_dir.clone()),
                m3_assets_dir: Some(self.base_config.m3_assets_dir.clone()),
                myth3_data: self.base_config.myth3_data.clone(),
                ..SiteConfig::default()
            },
        }
    }
}

impl RoomBackend for ServerRoomBackend {
    fn spawn_room(
        &self,
        room: &str,
        bind_addr: SocketAddr,
        signal: Arc<RoomSignal>,
    ) -> anyhow::Result<JoinHandle<()>> {
        let mut cfg = self.base_config.clone();
        cfg.port = bind_addr.port();
        let game_dir = self.prepared_game_dir.clone();
        let stop_at_tick = self.stop_at_tick;
        let room_code = room.to_owned();
        let room_invite = self.room_invite_for(&room_code);
        let worker_signal = Arc::clone(&signal);
        let handle = std::thread::Builder::new()
            .name(format!("room-{room_code}"))
            .spawn(move || {
                struct ExitGuard(Arc<RoomSignal>);
                impl Drop for ExitGuard {
                    fn drop(&mut self) {
                        self.0.exited.store(true, Ordering::Release);
                    }
                }
                let _guard = ExitGuard(Arc::clone(&worker_signal));
                let mut server = match Server::new_with_prepared_dir(cfg, game_dir) {
                    Ok(s) => s,
                    Err(e) => {
                        warn!(room = %room_code, error = %e, "room: failed to initialize server");
                        return;
                    }
                };
                server.film_prefix = Some(room_code.clone());
                server.stop_at_tick = stop_at_tick;
                server.room_signal = Some(Arc::clone(&worker_signal));
                server.room_invite = Some(room_invite);
                while !worker_signal.stop.load(Ordering::Acquire) {
                    match server.host_one(bind_addr, None) {
                        Ok(hosted) => {
                            worker_signal.active_players.store(0, Ordering::Release);
                            if worker_signal.stop.load(Ordering::Acquire) {
                                break;
                            }
                            if !hosted.refused.is_empty() {
                                warn!(room = %room_code, "room: start refused in lobby");
                            }
                        }
                        Err(e) => {
                            warn!(room = %room_code, error = %e, "room: host loop exited with error");
                            break;
                        }
                    }
                }
            })
            .context("spawn room worker thread")?;

        let deadline = Instant::now() + WORKER_READY_TIMEOUT;
        while !signal.ready.load(Ordering::Acquire) {
            if signal.exited.load(Ordering::Acquire) {
                let _ = handle.join();
                return Err(anyhow!("room worker exited before binding {bind_addr}"));
            }
            if Instant::now() >= deadline {
                signal.stop.store(true, Ordering::Release);
                let _ = handle.join();
                return Err(anyhow!("room worker timed out waiting to bind {bind_addr}"));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(handle)
    }
}

struct RoomSlot {
    port: u16,
    signal: Arc<RoomSignal>,
    created_at: Instant,
    last_touched: Instant,
    ever_had_players: bool,
    empty_since: Option<Instant>,
    handle: Option<JoinHandle<()>>,
}

struct RoomState {
    rooms: HashMap<String, RoomSlot>,
    creating: HashSet<String>,
    stopping: HashSet<String>,
    free_ports: BTreeSet<u16>,
    rate_limits: HashMap<IpAddr, VecDeque<Instant>>,
    shutting_down: bool,
}

#[derive(Debug, Clone)]
pub struct RoomPluginsConfig {
    pub allow_downloads: bool,
    pub max_download_bytes: u64,
    pub site: SiteConfig,
}

impl Default for RoomPluginsConfig {
    fn default() -> Self {
        Self {
            allow_downloads: false,
            max_download_bytes: mandrake_common::plugin_registry::DEFAULT_PLUGIN_MAX_DOWNLOAD_BYTES,
            site: SiteConfig::default(),
        }
    }
}

pub struct RoomManager {
    config: RoomsConfig,
    backend: Arc<dyn RoomBackend>,
    plugins: RoomPluginsConfig,
    state: Mutex<RoomState>,
    cv: Condvar,
    shutdown: AtomicBool,
    reaper: Mutex<Option<JoinHandle<()>>>,
}

impl RoomManager {
    pub fn new(config: RoomsConfig, backend: Arc<dyn RoomBackend>) -> anyhow::Result<Arc<Self>> {
        Self::new_with_plugins(config, backend, RoomPluginsConfig::default())
    }

    pub fn new_with_plugins(
        config: RoomsConfig,
        backend: Arc<dyn RoomBackend>,
        plugins: RoomPluginsConfig,
    ) -> anyhow::Result<Arc<Self>> {
        let free_ports: BTreeSet<u16> = config.pool_ports().collect();
        anyhow::ensure!(
            free_ports.len() >= config.max_rooms,
            "room port pool ({}) smaller than max_rooms ({})",
            free_ports.len(),
            config.max_rooms
        );
        let mgr = Arc::new(Self {
            config,
            backend,
            plugins,
            state: Mutex::new(RoomState {
                rooms: HashMap::new(),
                creating: HashSet::new(),
                stopping: HashSet::new(),
                free_ports,
                rate_limits: HashMap::new(),
                shutting_down: false,
            }),
            cv: Condvar::new(),
            shutdown: AtomicBool::new(false),
            reaper: Mutex::new(None),
        });
        Self::start_reaper(&mgr)?;
        Ok(mgr)
    }

    pub fn new_without_background_reaper(
        config: RoomsConfig,
        backend: Arc<dyn RoomBackend>,
    ) -> anyhow::Result<Arc<Self>> {
        Self::new_without_background_reaper_and_plugins(
            config,
            backend,
            RoomPluginsConfig::default(),
        )
    }

    pub fn new_without_background_reaper_and_plugins(
        config: RoomsConfig,
        backend: Arc<dyn RoomBackend>,
        plugins: RoomPluginsConfig,
    ) -> anyhow::Result<Arc<Self>> {
        let free_ports: BTreeSet<u16> = config.pool_ports().collect();
        anyhow::ensure!(
            free_ports.len() >= config.max_rooms,
            "room port pool ({}) smaller than max_rooms ({})",
            free_ports.len(),
            config.max_rooms
        );
        Ok(Arc::new(Self {
            config,
            backend,
            plugins,
            state: Mutex::new(RoomState {
                rooms: HashMap::new(),
                creating: HashSet::new(),
                stopping: HashSet::new(),
                free_ports,
                rate_limits: HashMap::new(),
                shutting_down: false,
            }),
            cv: Condvar::new(),
            shutdown: AtomicBool::new(false),
            reaper: Mutex::new(None),
        }))
    }

    fn start_reaper(mgr: &Arc<Self>) -> anyhow::Result<()> {
        let weak = Arc::downgrade(mgr);
        let handle = std::thread::Builder::new()
            .name("room-reaper".to_owned())
            .spawn(move || {
                loop {
                    std::thread::sleep(REAPER_INTERVAL);
                    let Some(mgr) = weak.upgrade() else {
                        break;
                    };
                    if mgr.shutdown.load(Ordering::Acquire) {
                        break;
                    }
                    mgr.reap_idle_rooms_at(Instant::now());
                }
            })
            .context("spawn room reaper")?;
        *mgr.reaper.lock().unwrap() = Some(handle);
        Ok(())
    }

    pub fn config(&self) -> &RoomsConfig {
        &self.config
    }

    pub fn active_third_party_plugin(&self, checksum: u32) -> Option<PathBuf> {
        if !self.plugins.allow_downloads || checksum == 0 || checksum == u32::MAX {
            return None;
        }
        let is_active_in_any_room = {
            let state = self.state.lock().unwrap();
            state.rooms.values().any(|slot| {
                !slot.signal.exited.load(Ordering::Acquire)
                    && slot
                        .signal
                        .active_plugins
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .iter()
                        .any(|p: &RoomPluginRef| {
                            p.checksum == checksum
                                && !mandrake_common::plugin_registry::is_protected_stock_archive_name(
                                    &p.name,
                                )
                                && mandrake_common::plugin_registry::sanitize_peer_plugin_filename(
                                    &p.name,
                                )
                                .is_ok()
                        })
            })
        };
        if !is_active_in_any_room {
            return None;
        }
        site::offered_plugin(&self.plugins.site, checksum)
    }

    pub fn get_or_create_room(
        &self,
        raw_code: &str,
        client_ip: IpAddr,
    ) -> Result<RoomResolution, RoomError> {
        self.get_or_create_room_at(raw_code, client_ip, Instant::now())
    }

    pub fn get_or_create_room_at(
        &self,
        raw_code: &str,
        client_ip: IpAddr,
        now: Instant,
    ) -> Result<RoomResolution, RoomError> {
        let room = validate_room_code(raw_code)?;
        self.reap_idle_rooms_at(now);

        let port = {
            let mut state = self.state.lock().unwrap();
            loop {
                if state.shutting_down || self.shutdown.load(Ordering::Acquire) {
                    return Err(RoomError::Stopped);
                }
                if state.stopping.contains(&room) || state.creating.contains(&room) {
                    state = self.cv.wait(state).unwrap();
                    continue;
                }
                if let Some(slot) = state.rooms.get_mut(&room)
                    && !slot.signal.exited.load(Ordering::Acquire)
                {
                    let players = refresh_slot(slot, now);
                    slot.last_touched = now;
                    return Ok(RoomResolution {
                        room,
                        port: slot.port,
                        created: false,
                        players,
                        max_players: slot.signal.max_players.load(Ordering::Acquire).max(1),
                    });
                }

                // Prune rolling 60s window before evaluating creation rate limit.
                let limit = self.config.create_rate_limit_per_ip as usize;
                let window_start = now.checked_sub(RATE_LIMIT_WINDOW);
                let history = state.rate_limits.entry(client_ip).or_default();
                while let Some(&front) = history.front() {
                    let expired = match window_start {
                        Some(cutoff) => front <= cutoff,
                        None => false,
                    };
                    if expired {
                        history.pop_front();
                    } else {
                        break;
                    }
                }
                if history.len() >= limit {
                    let oldest = *history.front().unwrap();
                    let retry_after = RATE_LIMIT_WINDOW
                        .saturating_sub(now.saturating_duration_since(oldest))
                        .as_secs()
                        .max(1);
                    return Err(RoomError::RateLimited {
                        retry_after_secs: retry_after,
                    });
                }

                if state.rooms.len() + state.creating.len() >= self.config.max_rooms {
                    return Err(RoomError::Full {
                        max_rooms: self.config.max_rooms,
                    });
                }
                let Some(port) = state.free_ports.pop_first() else {
                    return Err(RoomError::Full {
                        max_rooms: self.config.max_rooms,
                    });
                };
                state.creating.insert(room.clone());
                break port;
            }
        };

        let signal = Arc::new(RoomSignal::default());
        let bind_addr = SocketAddr::new(self.config.bind_addr, port);
        match self
            .backend
            .spawn_room(&room, bind_addr, Arc::clone(&signal))
        {
            Ok(handle) => {
                let bound_port = signal.bound_port.load(Ordering::Acquire);
                let effective_port = if bound_port != 0 { bound_port } else { port };
                let players = signal.active_players.load(Ordering::Acquire);
                let max_players = signal.max_players.load(Ordering::Acquire).max(1);
                let mut state = self.state.lock().unwrap();
                state.creating.remove(&room);
                if state.shutting_down || self.shutdown.load(Ordering::Acquire) {
                    signal.stop.store(true, Ordering::Release);
                    drop(state);
                    let _ = handle.join();
                    let mut state = self.state.lock().unwrap();
                    state.free_ports.insert(port);
                    self.cv.notify_all();
                    return Err(RoomError::Stopped);
                }
                state
                    .rate_limits
                    .entry(client_ip)
                    .or_default()
                    .push_back(now);
                state.rooms.insert(
                    room.clone(),
                    RoomSlot {
                        port: effective_port,
                        signal,
                        created_at: now,
                        last_touched: now,
                        ever_had_players: players > 0,
                        empty_since: if players == 0 { Some(now) } else { None },
                        handle: Some(handle),
                    },
                );
                self.cv.notify_all();
                info!(room = %room, port = effective_port, "rooms: created room");
                Ok(RoomResolution {
                    room,
                    port: effective_port,
                    created: true,
                    players,
                    max_players,
                })
            }
            Err(err) => {
                let mut state = self.state.lock().unwrap();
                state.creating.remove(&room);
                state.free_ports.insert(port);
                self.cv.notify_all();
                Err(RoomError::WorkerFailed(format!("{err:#}")))
            }
        }
    }

    pub fn list_rooms(&self) -> RoomListSnapshot {
        self.list_rooms_at(Instant::now())
    }

    pub fn list_rooms_at(&self, now: Instant) -> RoomListSnapshot {
        let mut state = self.state.lock().unwrap();
        let mut rooms = Vec::with_capacity(state.rooms.len());
        for (room, slot) in state.rooms.iter_mut() {
            if slot.signal.exited.load(Ordering::Acquire) {
                continue;
            }
            let players = refresh_slot(slot, now);
            let empty_secs = if players == 0 {
                slot.empty_since
                    .map_or(0, |t| now.saturating_duration_since(t).as_secs())
            } else {
                0
            };
            rooms.push(RoomSummary {
                room: room.clone(),
                port: slot.port,
                players,
                max_players: slot.signal.max_players.load(Ordering::Acquire).max(1),
                age_secs: now.saturating_duration_since(slot.created_at).as_secs(),
                empty_secs,
            });
        }
        rooms.sort_by(|a, b| a.room.cmp(&b.room));
        RoomListSnapshot {
            active_rooms: rooms.len(),
            max_rooms: self.config.max_rooms,
            rooms,
        }
    }

    pub fn reap_idle_rooms_at(&self, now: Instant) -> usize {
        let idle_timeout = Duration::from_secs(self.config.idle_timeout_secs);
        let empty_reap = Duration::from_secs(self.config.empty_reap_secs);
        let to_stop: Vec<(String, u16, Option<JoinHandle<()>>)> = {
            let mut state = self.state.lock().unwrap();
            let window_start = now.checked_sub(RATE_LIMIT_WINDOW);
            state.rate_limits.retain(|_, q| {
                if let Some(cutoff) = window_start {
                    while q.front().is_some_and(|&t| t <= cutoff) {
                        q.pop_front();
                    }
                }
                !q.is_empty()
            });

            let mut expired = Vec::new();
            for (name, slot) in state.rooms.iter_mut() {
                if slot.signal.exited.load(Ordering::Acquire) {
                    expired.push(name.clone());
                    continue;
                }
                let players = refresh_slot(slot, now);
                if players > 0 {
                    continue;
                }
                let idle_elapsed = now.saturating_duration_since(slot.last_touched);
                if !slot.ever_had_players {
                    if idle_elapsed >= idle_timeout {
                        expired.push(name.clone());
                    }
                } else if let Some(empty_since) = slot.empty_since {
                    let empty_elapsed = now.saturating_duration_since(empty_since);
                    if empty_elapsed >= empty_reap && idle_elapsed >= empty_reap {
                        expired.push(name.clone());
                    }
                }
            }
            let mut removed = Vec::with_capacity(expired.len());
            for name in expired {
                if let Some(mut slot) = state.rooms.remove(&name) {
                    slot.signal.stop.store(true, Ordering::Release);
                    state.stopping.insert(name.clone());
                    removed.push((name, slot.port, slot.handle.take()));
                }
            }
            removed
        };

        let reaped = to_stop.len();
        if reaped == 0 {
            return 0;
        }
        for (name, port, handle) in to_stop {
            if let Some(handle) = handle {
                let _ = handle.join();
            }
            let mut state = self.state.lock().unwrap();
            state.stopping.remove(&name);
            state.free_ports.insert(port);
            self.cv.notify_all();
            info!(room = %name, port, "rooms: reaped room");
        }
        reaped
    }

    pub fn shutdown(&self) {
        if self.shutdown.swap(true, Ordering::AcqRel) {
            return;
        }
        let mut to_stop = Vec::new();
        {
            let mut state = self.state.lock().unwrap();
            state.shutting_down = true;
            let drained: Vec<_> = state.rooms.drain().collect();
            for (name, mut slot) in drained {
                slot.signal.stop.store(true, Ordering::Release);
                state.stopping.insert(name.clone());
                to_stop.push((name, slot.port, slot.handle.take()));
            }
            self.cv.notify_all();
        }
        for (name, port, handle) in to_stop {
            if let Some(handle) = handle {
                let _ = handle.join();
            }
            let mut state = self.state.lock().unwrap();
            state.stopping.remove(&name);
            state.free_ports.insert(port);
            self.cv.notify_all();
        }
        if let Some(handle) = self.reaper.lock().unwrap().take() {
            let _ = handle.join();
        }
    }
}

impl Drop for RoomManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn refresh_slot(slot: &mut RoomSlot, now: Instant) -> usize {
    let players = slot.signal.active_players.load(Ordering::Acquire);
    if players > 0 {
        slot.ever_had_players = true;
        slot.empty_since = None;
        slot.last_touched = now;
    } else if slot.empty_since.is_none() {
        slot.empty_since = Some(now);
    }
    players
}

struct ControlConnGuard(Arc<AtomicUsize>);

impl ControlConnGuard {
    fn try_acquire(counter: &Arc<AtomicUsize>) -> Option<Self> {
        counter
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_CONTROL_CONNECTIONS).then_some(n + 1)
            })
            .ok()
            .map(|_| Self(Arc::clone(counter)))
    }
}

impl Drop for ControlConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

pub fn run_control_server(manager: Arc<RoomManager>, listener: TcpListener) -> anyhow::Result<()> {
    let active = Arc::new(AtomicUsize::new(0));
    listener
        .set_nonblocking(false)
        .context("control listener blocking mode")?;
    for conn in listener.incoming() {
        if manager.shutdown.load(Ordering::Acquire) {
            break;
        }
        let mut stream = match conn {
            Ok(s) => s,
            Err(e) => {
                warn!("rooms control: accept: {e}");
                continue;
            }
        };
        let Some(guard) = ControlConnGuard::try_acquire(&active) else {
            let _ = stream.write_all(&plain_bytes(
                "503 Service Unavailable",
                "Retry-After: 1\r\n",
                "{\"error\":\"busy\"}\n",
                "application/json",
                false,
            ));
            continue;
        };
        let mgr = Arc::clone(&manager);
        let _ = std::thread::Builder::new()
            .name("rooms-ctrl".to_owned())
            .spawn(move || {
                let _guard = guard;
                handle_control_connection(&mgr, &mut stream);
                let _ = stream.shutdown(Shutdown::Both);
            });
    }
    Ok(())
}

pub fn answer_control_request(manager: &RoomManager, req: &Request, peer_ip: IpAddr) -> Vec<u8> {
    let head_only = req.method == "HEAD";
    if !matches!(req.method.as_str(), "GET" | "HEAD" | "POST") {
        return plain_bytes(
            "405 Method Not Allowed",
            "Allow: GET, HEAD, POST\r\n",
            "{\"error\":\"method_not_allowed\"}\n",
            "application/json",
            head_only,
        );
    }
    let path = req.path.split('?').next().unwrap_or("");
    if path == "/healthz" {
        let snap = manager.list_rooms();
        let body = format!(
            "{{\"status\":\"ok\",\"active_rooms\":{},\"max_rooms\":{}}}\n",
            snap.active_rooms, snap.max_rooms
        );
        return plain_bytes("200 OK", "", &body, "application/json", head_only);
    }
    if path == "/api/rooms" && matches!(req.method.as_str(), "GET" | "HEAD") {
        let snap = manager.list_rooms();
        let body = format!("{}\n", snap.to_json());
        return plain_bytes("200 OK", "", &body, "application/json", head_only);
    }
    if let Some(raw_room) = path.strip_prefix("/api/rooms/") {
        if raw_room.contains('/') {
            let err =
                RoomError::InvalidCode("Room code must not contain path separators.".to_owned());
            return plain_bytes(
                err.status_line(),
                "",
                &format!("{}\n", err.to_json()),
                "application/json",
                head_only,
            );
        }
        let client_ip = resolve_control_client_ip(req, peer_ip);
        return match manager.get_or_create_room(raw_room, client_ip) {
            Ok(res) => {
                let status = if res.created { "201 Created" } else { "200 OK" };
                let body = format!("{}\n", res.to_json());
                plain_bytes(status, "", &body, "application/json", head_only)
            }
            Err(err) => {
                let extra = err.extra_headers();
                let body = format!("{}\n", err.to_json());
                plain_bytes(
                    err.status_line(),
                    &extra,
                    &body,
                    "application/json",
                    head_only,
                )
            }
        };
    }
    plain_bytes(
        "404 Not Found",
        "",
        "{\"error\":\"not_found\"}\n",
        "application/json",
        head_only,
    )
}

pub fn answer_control_plugin_reply(manager: &RoomManager, req: &Request) -> Option<(Reply, bool)> {
    let head_only = req.method == "HEAD";
    if !matches!(req.method.as_str(), "GET" | "HEAD") {
        return None;
    }
    let path = req.path.split(['?', '#']).next().unwrap_or("");
    let slug = path.strip_prefix("/internal/plugins/")?;
    if slug.is_empty() || slug.contains('/') {
        return None;
    }
    let checksum = mandrake_common::plugin_registry::parse_plugin_checksum_slug(slug)?;
    let file_path = manager.active_third_party_plugin(checksum)?;
    Some((
        site::plugin_download_reply(
            file_path,
            req.header("range"),
            manager.plugins.max_download_bytes,
        ),
        head_only,
    ))
}

fn write_control_reply(stream: &mut TcpStream, reply: Reply, head_only: bool) {
    match reply {
        Reply::Bytes { head, body } => {
            let _ = stream.write_all(&head);
            if !head_only {
                let _ = stream.write_all(&body);
            }
        }
        Reply::File { head, path } => {
            let _ = stream.write_all(&head);
            if !head_only && let Ok(mut f) = std::fs::File::open(path) {
                let _ = io::copy(&mut f, stream);
            }
        }
        Reply::Part {
            head,
            path,
            start,
            len,
        } => {
            let _ = stream.write_all(&head);
            if !head_only && let Ok(mut f) = std::fs::File::open(path) {
                use std::io::{Read, Seek};
                if f.seek(io::SeekFrom::Start(start)).is_ok() {
                    let _ = io::copy(&mut f.take(len), stream);
                }
            }
        }
    }
}

fn resolve_control_client_ip(req: &Request, peer_ip: IpAddr) -> IpAddr {
    if peer_ip.is_loopback()
        && let Some(raw) = req.header("x-client-ip")
        && let Ok(parsed) = raw.trim().parse::<IpAddr>()
    {
        return parsed;
    }
    peer_ip
}

fn handle_control_connection(manager: &RoomManager, stream: &mut TcpStream) {
    let peer_ip = stream
        .peer_addr()
        .map_or(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), |a| a.ip());
    let _ = stream.set_write_timeout(Some(CONTROL_IO_TIMEOUT));
    let (head, _) = match read_head_within(stream, CONTROL_IO_TIMEOUT) {
        Ok(h) => h,
        Err(e) => {
            if let Some(io_err) = e.downcast_ref::<io::Error>()
                && io_err.kind() == io::ErrorKind::TimedOut
            {
                let _ = stream.write_all(&plain_bytes(
                    "408 Request Timeout",
                    "",
                    "{\"error\":\"timeout\"}\n",
                    "application/json",
                    false,
                ));
            }
            return;
        }
    };
    let req = match parse_request(&head) {
        Ok(r) => r,
        Err(_) => {
            let _ = stream.write_all(&plain_bytes(
                "400 Bad Request",
                "",
                "{\"error\":\"bad_request\"}\n",
                "application/json",
                false,
            ));
            return;
        }
    };
    if let Some((reply, head_only)) = answer_control_plugin_reply(manager, &req) {
        let _ = stream.set_write_timeout(Some(Duration::from_secs(60)));
        write_control_reply(stream, reply, head_only);
        return;
    }
    let reply = answer_control_request(manager, &req, peer_ip);
    let _ = stream.write_all(&reply);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::Ipv4Addr;

    struct FakeTcpBackend {
        signals: Mutex<HashMap<String, Arc<RoomSignal>>>,
    }

    impl FakeTcpBackend {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                signals: Mutex::new(HashMap::new()),
            })
        }

        fn signal_for(&self, room: &str) -> Option<Arc<RoomSignal>> {
            self.signals.lock().unwrap().get(room).cloned()
        }
    }

    impl RoomBackend for FakeTcpBackend {
        fn spawn_room(
            &self,
            room: &str,
            bind_addr: SocketAddr,
            signal: Arc<RoomSignal>,
        ) -> anyhow::Result<JoinHandle<()>> {
            let listener = TcpListener::bind(bind_addr)?;
            listener.set_nonblocking(true)?;
            let bound = listener.local_addr()?.port();
            signal.bound_port.store(bound, Ordering::Release);
            signal.max_players.store(16, Ordering::Release);
            signal.ready.store(true, Ordering::Release);
            self.signals
                .lock()
                .unwrap()
                .insert(room.to_owned(), Arc::clone(&signal));
            let room_name = room.to_owned();
            let handle = std::thread::Builder::new()
                .name(format!("fake-room-{room_name}"))
                .spawn(move || {
                    let mut conns = Vec::new();
                    while !signal.stop.load(Ordering::Acquire) {
                        if let Ok((s, _)) = listener.accept() {
                            conns.push(s);
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    drop(conns);
                    drop(listener);
                    signal.exited.store(true, Ordering::Release);
                })?;
            Ok(handle)
        }
    }

    fn free_port_pair() -> (u16, u16) {
        static NEXT_PORT_BASE: AtomicU16 = AtomicU16::new(22000);
        use std::sync::atomic::AtomicU16;
        loop {
            let base = NEXT_PORT_BASE.fetch_add(8, Ordering::Relaxed);
            if let (Ok(a), Ok(b)) = (
                TcpListener::bind((Ipv4Addr::LOCALHOST, base)),
                TcpListener::bind((Ipv4Addr::LOCALHOST, base + 1)),
            ) {
                let p0 = a.local_addr().unwrap().port();
                let p1 = b.local_addr().unwrap().port();
                if p1 == p0 + 1 {
                    return (p0, p1);
                }
            }
        }
    }

    fn test_config(max_rooms: usize, port_start: u16, port_end: u16) -> RoomsConfig {
        RoomsConfig {
            enabled: true,
            max_rooms,
            port_start,
            port_end,
            bind_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            control_bind: "127.0.0.1:0".to_owned(),
            allow_non_loopback_control: false,
            idle_timeout_secs: 120,
            empty_reap_secs: 30,
            create_rate_limit_per_ip: 2,
            public_host: None,
        }
    }

    #[test]
    fn validate_room_code_enforces_rules_and_lowercases() {
        assert_eq!(validate_room_code("Dwarves_42").unwrap(), "dwarves_42");
        assert_eq!(validate_room_code("a-1").unwrap(), "a-1");
        assert_eq!(validate_room_code(&"X".repeat(24)).unwrap(), "x".repeat(24));
        for bad in [
            "",
            "ab",
            &"a".repeat(25),
            "../a",
            "a/b",
            "a.b",
            "a%20b",
            "a b",
        ] {
            assert!(matches!(
                validate_room_code(bad),
                Err(RoomError::InvalidCode(_))
            ));
        }
    }

    #[test]
    fn get_or_create_reuses_ports_enforces_full_and_reaps_idle() {
        let (p0, p1) = free_port_pair();
        let backend = FakeTcpBackend::new();
        let mgr =
            RoomManager::new_without_background_reaper(test_config(2, p0, p1), backend.clone())
                .unwrap();
        let ip1 = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 1));
        let ip2 = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 2));
        let t0 = Instant::now();

        let r1 = mgr.get_or_create_room_at("Alpha_Room", ip1, t0).unwrap();
        assert!(r1.created);
        assert_eq!(r1.room, "alpha_room");
        assert_eq!(r1.port, p0);

        let r1_again = mgr.get_or_create_room_at("alpha_room", ip1, t0).unwrap();
        assert!(!r1_again.created);
        assert_eq!(r1_again.port, p0);

        let r2 = mgr.get_or_create_room_at("bravo", ip1, t0).unwrap();
        assert!(r2.created);
        assert_eq!(r2.port, p1);

        // Pool full -> 503
        assert!(matches!(
            mgr.get_or_create_room_at("charlie", ip2, t0),
            Err(RoomError::Full { max_rooms: 2 })
        ));

        // After 120s with 0 players, rooms are reaped and ports return cleanly.
        let t_idle = t0 + Duration::from_secs(121);
        assert_eq!(mgr.reap_idle_rooms_at(t_idle), 2);
        assert_eq!(mgr.list_rooms().active_rooms, 0);

        // Recreating after reap binds cleanly on the recycled port without EADDRINUSE.
        let r3 = mgr.get_or_create_room_at("charlie", ip2, t_idle).unwrap();
        assert!(r3.created);
        assert_eq!(r3.port, p0);
    }

    #[test]
    fn empty_room_after_players_leave_reaps_at_empty_timeout() {
        let (p0, p1) = free_port_pair();
        let backend = FakeTcpBackend::new();
        let mgr =
            RoomManager::new_without_background_reaper(test_config(2, p0, p1), backend.clone())
                .unwrap();
        let ip = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 10));
        let t0 = Instant::now();
        let created = mgr.get_or_create_room_at("match1", ip, t0).unwrap();
        let sig = backend.signal_for("match1").unwrap();
        sig.active_players.store(2, Ordering::Release);

        let t1 = t0 + Duration::from_secs(200);
        // Background reaper or touch observes active players while occupied.
        assert_eq!(
            mgr.reap_idle_rooms_at(t1),
            0,
            "occupied room must stay alive"
        );

        // All players leave at t1; reap check observes empty_since at t1, keeps until 30s pass.
        sig.active_players.store(0, Ordering::Release);
        assert_eq!(mgr.reap_idle_rooms_at(t1), 0);
        assert_eq!(mgr.reap_idle_rooms_at(t1 + Duration::from_secs(10)), 0);
        // After empty_reap_secs (30s) it reaps cleanly.
        assert_eq!(mgr.reap_idle_rooms_at(t1 + Duration::from_secs(31)), 1);
        let reused = mgr
            .get_or_create_room_at("match2", ip, t1 + Duration::from_secs(31))
            .unwrap();
        assert_eq!(reused.port, created.port);
    }

    #[test]
    fn rate_limits_room_creation_per_ip_only_and_clears_after_window() {
        let (p0, p1) = free_port_pair();
        let mut cfg = test_config(2, p0, p1);
        cfg.create_rate_limit_per_ip = 1;
        let mgr = RoomManager::new_without_background_reaper(cfg, FakeTcpBackend::new()).unwrap();
        let ip1 = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10));
        let ip2 = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 11));
        let t0 = Instant::now();

        let _ = mgr.get_or_create_room_at("one", ip1, t0).unwrap();
        // Joining active room succeeds without consuming quota.
        assert!(!mgr.get_or_create_room_at("one", ip1, t0).unwrap().created);
        // Second creation from ip1 within 60s fails with 429.
        assert!(matches!(
            mgr.get_or_create_room_at("two", ip1, t0 + Duration::from_secs(10)),
            Err(RoomError::RateLimited {
                retry_after_secs: 50
            })
        ));
        // Another IP can still create the second slot.
        assert!(
            mgr.get_or_create_room_at("two", ip2, t0 + Duration::from_secs(10))
                .is_ok()
        );

        // Wait 121s after the second room's creation -> both rooms reap and quota resets.
        let t_later = t0 + Duration::from_secs(131);
        assert_eq!(mgr.reap_idle_rooms_at(t_later), 2);
        assert!(mgr.get_or_create_room_at("three", ip1, t_later).is_ok());
    }

    #[test]
    fn control_http_server_routes_create_list_healthz_and_errors() {
        let (p0, p1) = free_port_pair();
        let mut cfg = test_config(2, p0, p1);
        cfg.create_rate_limit_per_ip = 2;
        let mgr = RoomManager::new(cfg, FakeTcpBackend::new()).unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let srv_mgr = Arc::clone(&mgr);
        let server_thread = std::thread::spawn(move || {
            let _ = run_control_server(srv_mgr, listener);
        });

        let send = |raw_req: &str| -> String {
            let mut s = TcpStream::connect(addr).unwrap();
            s.write_all(raw_req.as_bytes()).unwrap();
            let mut buf = String::new();
            s.read_to_string(&mut buf).unwrap();
            buf
        };

        let r1 = send(
            "POST /api/rooms/Dwarves42 HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Client-IP: 203.0.113.5\r\n\r\n",
        );
        assert!(r1.starts_with("HTTP/1.1 201 Created\r\n"), "{r1}");
        assert!(r1.contains("\"room\":\"dwarves42\""), "{r1}");
        assert!(r1.contains(&format!("\"port\":{p0}")), "{r1}");
        assert!(r1.contains("\"created\":true"), "{r1}");

        let r1_join = send("GET /api/rooms/dwarves42 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(r1_join.starts_with("HTTP/1.1 200 OK\r\n"), "{r1_join}");
        assert!(r1_join.contains("\"created\":false"), "{r1_join}");

        let bad = send("GET /api/rooms/.. HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(bad.starts_with("HTTP/1.1 400 Bad Request\r\n"), "{bad}");

        let list = send("GET /api/rooms HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(list.starts_with("HTTP/1.1 200 OK\r\n"), "{list}");
        assert!(list.contains("\"active_rooms\":1"), "{list}");

        let health = send("GET /healthz HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(health.starts_with("HTTP/1.1 200 OK\r\n"), "{health}");

        mgr.shutdown();
        let _ = TcpStream::connect(addr);
        let _ = server_thread.join();
    }

    #[test]
    fn server_room_backend_propagates_room_code_and_public_host_to_invite_info() {
        let base = std::env::temp_dir().join(format!("m2-rooms-invite-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let films = base.join("films");

        let with_host = Config::parse(
            &format!(
                "data_dir = \"{}\"\nfilms_dir = \"{}\"\n[game]\nmap = \"85gi\"\n[rooms]\nenabled = true\npublic_host = \"play.example.com\"\n",
                base.display(),
                films.display(),
            ),
            std::path::Path::new("/"),
        )
        .unwrap();
        let backend_with_host = ServerRoomBackend::new(with_host, None).unwrap();
        assert_eq!(
            backend_with_host.room_invite_for("dwarves42"),
            RoomInviteInfo {
                room: "dwarves42".to_owned(),
                public_host: Some("play.example.com".to_owned()),
            }
        );

        let without_host = Config::parse(
            &format!(
                "data_dir = \"{}\"\nfilms_dir = \"{}\"\n[game]\nmap = \"85gi\"\n[rooms]\nenabled = true\n",
                base.display(),
                films.display(),
            ),
            std::path::Path::new("/"),
        )
        .unwrap();
        let backend_without_host = ServerRoomBackend::new(without_host, None).unwrap();
        assert_eq!(
            backend_without_host.room_invite_for("dwarves42"),
            RoomInviteInfo {
                room: "dwarves42".to_owned(),
                public_host: None,
            }
        );

        let _ = std::fs::remove_dir_all(&base);
    }
}
