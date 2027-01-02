use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::Context;
use mandrake_net::game_kind::GameKind;
use mandrake_net::spectator::{
    MAX_FRAME_BYTES, MAX_LOBBY_PLAYERS, MAX_MAP_NAME_LEN, MAX_PLAYER_NAME_LEN, MAX_PLUGIN_NAME_LEN,
    MAX_PLUGIN_URL_LEN, MAX_PLUGINS, MAX_REASON_LEN, MAX_SERVER_NAME_LEN, MAX_TEAM_NAME_LEN,
    SPECTATOR_PROTOCOL_VERSION, SpectatorCommand, SpectatorFrameSplitter, SpectatorLobbyPlayer,
    SpectatorMessage, SpectatorPluginRef, encode_frame,
};
use tracing::{debug, info, warn};

use crate::config::SpectatorConfig;

const HUB_POLL_INTERVAL: Duration = Duration::from_millis(10);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PENDING_CLIENTS: usize = 64;
const MAX_CLIENT_QUEUE_BYTES: usize = 4 * 1024 * 1024;
const CATCHUP_QUEUE_HIGH_WATER: usize = MAX_CLIENT_QUEUE_BYTES / 2;
const SERVER_INBOUND_BUFFER_BYTES: usize = 4 * 1024;
const SERVER_MAX_CLIENT_FRAME_BYTES: usize = 512;
const MAX_INBOUND_BYTES_PER_POLL: usize = 4 * 1024;
const MAX_INBOUND_FRAMES_PER_POLL: usize = 16;
const READ_CHUNK_BYTES: usize = 4096;
const CATCHUP_BATCH_SIZE: usize = 256;
const COMMAND_BATCH_HEADER_BYTES: usize = 11;
const COMMAND_WIRE_OVERHEAD_BYTES: usize = 10;
const MAX_COMMAND_BATCH_PAYLOAD_BYTES: usize = MAX_FRAME_BYTES - 1024;
const TICKS_PER_SECOND: f64 = 30.0;

#[derive(Debug, Clone, PartialEq, Eq)]
struct LobbySnapshot {
    map_name: String,
    game_type: i16,
    players: Vec<SpectatorLobbyPlayer>,
    waiting_reason: String,
}

impl Default for LobbySnapshot {
    fn default() -> Self {
        Self {
            map_name: String::new(),
            game_type: 0,
            players: Vec::new(),
            waiting_reason: "Waiting for players...".to_owned(),
        }
    }
}

impl LobbySnapshot {
    fn to_message(&self) -> SpectatorMessage {
        SpectatorMessage::LobbyStatus {
            map_name: self.map_name.clone(),
            game_type: self.game_type,
            players: self.players.clone(),
            waiting_reason: self.waiting_reason.clone(),
        }
    }
}

enum HubEvent {
    UpdateLobby(LobbySnapshot),
    BeginMatch {
        match_id: u32,
        game_kind: GameKind,
        new_game_data: Vec<u8>,
        vets: Vec<u8>,
        plugins: Vec<SpectatorPluginRef>,
    },
    PushCommand(SpectatorCommand),
    AdvanceTick(u32),
    EndMatch(u32),
}

#[derive(Clone)]
pub struct SpectatorFeed {
    tx: Sender<HubEvent>,
}

impl SpectatorFeed {
    pub fn push_command(&self, cmd: SpectatorCommand) {
        let _ = self.tx.send(HubEvent::PushCommand(cmd));
    }

    pub fn advance_tick(&self, server_tick: u32) {
        let _ = self.tx.send(HubEvent::AdvanceTick(server_tick));
    }
}

pub struct SpectatorHub {
    bound_addr: SocketAddr,
    tx: Sender<HubEvent>,
    stop: Arc<AtomicBool>,
    spectator_count: Arc<AtomicUsize>,
    next_match_id: AtomicU32,
    thread: Option<JoinHandle<()>>,
}

impl SpectatorHub {
    pub fn start(
        config: SpectatorConfig,
        game_kind: GameKind,
        server_name: String,
    ) -> anyhow::Result<Self> {
        let listener = TcpListener::bind(config.bind)
            .with_context(|| format!("binding spectator relay on {}", config.bind))?;
        let bound_addr = listener
            .local_addr()
            .context("reading spectator relay local address")?;
        listener
            .set_nonblocking(true)
            .context("setting spectator relay listener non-blocking")?;

        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let spectator_count = Arc::new(AtomicUsize::new(0));
        let server_name = truncate_utf8(&server_name, MAX_SERVER_NAME_LEN);

        info!(
            "spectator: listening on {bound_addr} (max {}, delay {}s, password {})",
            config.max_spectators,
            config.delay_seconds,
            if config.password.is_empty() {
                "none"
            } else {
                "required"
            }
        );

        let worker_stop = Arc::clone(&stop);
        let worker_count = Arc::clone(&spectator_count);
        let thread = thread::Builder::new()
            .name("spectator-hub".to_owned())
            .spawn(move || {
                let mut state = HubState::new(
                    listener,
                    rx,
                    config,
                    game_kind,
                    server_name,
                    worker_stop,
                    worker_count,
                );
                state.run();
            })
            .context("spawning spectator relay thread")?;

        Ok(Self {
            bound_addr,
            tx,
            stop,
            spectator_count,
            next_match_id: AtomicU32::new(1),
            thread: Some(thread),
        })
    }

    pub fn bound_addr(&self) -> SocketAddr {
        self.bound_addr
    }

    pub fn spectator_count(&self) -> usize {
        self.spectator_count.load(Ordering::Acquire)
    }

    pub fn feed(&self) -> SpectatorFeed {
        SpectatorFeed {
            tx: self.tx.clone(),
        }
    }

    pub fn update_lobby(
        &self,
        map_name: String,
        game_type: i16,
        mut players: Vec<SpectatorLobbyPlayer>,
        waiting_reason: String,
    ) {
        players.truncate(MAX_LOBBY_PLAYERS);
        for player in &mut players {
            player.name = truncate_utf8(&player.name, MAX_PLAYER_NAME_LEN);
            player.team_name = truncate_utf8(&player.team_name, MAX_TEAM_NAME_LEN);
        }
        let _ = self.tx.send(HubEvent::UpdateLobby(LobbySnapshot {
            map_name: truncate_utf8(&map_name, MAX_MAP_NAME_LEN),
            game_type,
            players,
            waiting_reason: truncate_utf8(&waiting_reason, MAX_REASON_LEN),
        }));
    }

    pub fn begin_match(
        &self,
        game_kind: GameKind,
        new_game_data: Vec<u8>,
        vets: Vec<u8>,
        mut plugins: Vec<SpectatorPluginRef>,
    ) -> u32 {
        plugins.truncate(MAX_PLUGINS);
        for plugin in &mut plugins {
            plugin.name = truncate_utf8(&plugin.name, MAX_PLUGIN_NAME_LEN);
            plugin.url = truncate_utf8(&plugin.url, MAX_PLUGIN_URL_LEN);
        }
        let match_id = self.next_match_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.tx.send(HubEvent::BeginMatch {
            match_id,
            game_kind,
            new_game_data,
            vets,
            plugins,
        });
        match_id
    }

    pub fn push_command(&self, cmd: SpectatorCommand) {
        let _ = self.tx.send(HubEvent::PushCommand(cmd));
    }

    pub fn advance_tick(&self, server_tick: u32) {
        let _ = self.tx.send(HubEvent::AdvanceTick(server_tick));
    }

    pub fn end_match(&self, end_tick: u32) {
        let _ = self.tx.send(HubEvent::EndMatch(end_tick));
    }
}

impl Drop for SpectatorHub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

struct PendingClient {
    stream: TcpStream,
    peer: Option<SocketAddr>,
    connected_at: Instant,
    splitter: SpectatorFrameSplitter,
}

struct ConnectedClient {
    stream: TcpStream,
    peer: Option<SocketAddr>,
    splitter: SpectatorFrameSplitter,
    outbound: VecDeque<Vec<u8>>,
    write_offset: usize,
    queued_bytes: usize,
    catchup_cursor: Option<usize>,
    dead: bool,
}

impl ConnectedClient {
    fn new(stream: TcpStream, peer: Option<SocketAddr>, splitter: SpectatorFrameSplitter) -> Self {
        Self {
            stream,
            peer,
            splitter,
            outbound: VecDeque::new(),
            write_offset: 0,
            queued_bytes: 0,
            catchup_cursor: None,
            dead: false,
        }
    }

    fn enqueue_bytes(&mut self, bytes: Vec<u8>) {
        if self.dead {
            return;
        }
        if self.queued_bytes.saturating_add(bytes.len()) > MAX_CLIENT_QUEUE_BYTES {
            warn!(
                "spectator: dropping slow client {:?} (outbound queue exceeded {} bytes)",
                self.peer, MAX_CLIENT_QUEUE_BYTES
            );
            self.dead = true;
            return;
        }
        self.queued_bytes += bytes.len();
        self.outbound.push_back(bytes);
    }

    fn enqueue_msg(&mut self, msg: &SpectatorMessage) {
        match encode_frame(msg) {
            Ok(bytes) => self.enqueue_bytes(bytes),
            Err(e) => {
                warn!("spectator: failed to encode {}: {e}", msg.kind_name());
            }
        }
    }

    fn flush(&mut self) {
        while !self.dead {
            let Some(front) = self.outbound.front() else {
                break;
            };
            match self.stream.write(&front[self.write_offset..]) {
                Ok(0) => {
                    self.dead = true;
                    break;
                }
                Ok(n) => {
                    self.write_offset += n;
                    self.queued_bytes = self.queued_bytes.saturating_sub(n);
                    if self.write_offset >= front.len() {
                        self.outbound.pop_front();
                        self.write_offset = 0;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => {
                    self.dead = true;
                    break;
                }
            }
        }
    }
}

struct EndState {
    end_tick: u32,
    ended_at: Instant,
    server_tick_at_end: u32,
}

struct ActiveMatch {
    match_id: u32,
    game_kind: GameKind,
    new_game_data: Vec<u8>,
    vets: Vec<u8>,
    plugins: Vec<SpectatorPluginRef>,
    delay_ticks: u32,
    latest_server_tick: u32,
    released_started: bool,
    released_horizon: u32,
    last_broadcast_horizon: u32,
    released: Vec<SpectatorCommand>,
    pending: Vec<SpectatorCommand>,
    end_state: Option<EndState>,
}

impl ActiveMatch {
    fn match_start_message(&self) -> SpectatorMessage {
        SpectatorMessage::MatchStart {
            game_kind: self.game_kind,
            match_id: self.match_id,
            new_game_data: self.new_game_data.clone(),
            vets: self.vets.clone(),
            plugins: self.plugins.clone(),
            delay_ticks: self.delay_ticks,
        }
    }

    fn effective_server_tick(&self) -> u32 {
        match &self.end_state {
            Some(end) => {
                let elapsed_ticks =
                    (end.ended_at.elapsed().as_secs_f64() * TICKS_PER_SECOND) as u32;
                end.server_tick_at_end.saturating_add(elapsed_ticks)
            }
            None => self.latest_server_tick,
        }
    }
}

struct HubState {
    listener: TcpListener,
    rx: Receiver<HubEvent>,
    config: SpectatorConfig,
    game_kind: GameKind,
    server_name: String,
    stop: Arc<AtomicBool>,
    spectator_count: Arc<AtomicUsize>,
    lobby: LobbySnapshot,
    active_match: Option<ActiveMatch>,
    pending: Vec<PendingClient>,
    clients: Vec<ConnectedClient>,
    read_buf: Vec<u8>,
}

impl HubState {
    fn new(
        listener: TcpListener,
        rx: Receiver<HubEvent>,
        config: SpectatorConfig,
        game_kind: GameKind,
        server_name: String,
        stop: Arc<AtomicBool>,
        spectator_count: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            listener,
            rx,
            config,
            game_kind,
            server_name,
            stop,
            spectator_count,
            lobby: LobbySnapshot::default(),
            active_match: None,
            pending: Vec::new(),
            clients: Vec::new(),
            read_buf: vec![0u8; READ_CHUNK_BYTES],
        }
    }

    fn run(&mut self) {
        while !self.stop.load(Ordering::Acquire) {
            if !self.drain_events() {
                break;
            }
            self.accept_incoming();
            self.poll_pending();
            self.advance_match_release();
            self.poll_clients();
            thread::sleep(HUB_POLL_INTERVAL);
        }
        for client in &mut self.clients {
            let _ = client.stream.shutdown(Shutdown::Both);
        }
        for pending in &mut self.pending {
            let _ = pending.stream.shutdown(Shutdown::Both);
        }
        self.clients.clear();
        self.pending.clear();
        self.spectator_count.store(0, Ordering::Release);
    }

    fn drain_events(&mut self) -> bool {
        loop {
            match self.rx.try_recv() {
                Ok(event) => self.handle_event(event),
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => return false,
            }
        }
    }

    fn handle_event(&mut self, event: HubEvent) {
        match event {
            HubEvent::UpdateLobby(snapshot) => {
                if self.lobby != snapshot {
                    self.lobby = snapshot;
                    if self.active_match.is_none() {
                        let msg = self.lobby.to_message();
                        self.broadcast_all(&msg);
                    }
                }
            }
            HubEvent::BeginMatch {
                match_id,
                game_kind,
                new_game_data,
                vets,
                plugins,
            } => {
                self.clear_catchup_cursors();
                if let Some(prev) = self.active_match.take() {
                    let end_msg = SpectatorMessage::MatchEnd {
                        match_id: prev.match_id,
                        end_tick: prev.released_horizon,
                    };
                    self.broadcast_all(&end_msg);
                }
                self.game_kind = game_kind;
                let active = ActiveMatch {
                    match_id,
                    game_kind,
                    new_game_data,
                    vets,
                    plugins,
                    delay_ticks: self.config.delay_ticks(),
                    latest_server_tick: 0,
                    released_started: false,
                    released_horizon: 0,
                    last_broadcast_horizon: 0,
                    released: Vec::new(),
                    pending: Vec::new(),
                    end_state: None,
                };
                let start_msg = active.match_start_message();
                self.active_match = Some(active);
                self.broadcast_all(&start_msg);
            }
            HubEvent::PushCommand(cmd) => {
                if let Some(active) = &mut self.active_match {
                    active.latest_server_tick = active.latest_server_tick.max(cmd.tick);
                    active.pending.push(cmd);
                }
            }
            HubEvent::AdvanceTick(server_tick) => {
                if let Some(active) = &mut self.active_match {
                    active.latest_server_tick = active.latest_server_tick.max(server_tick);
                }
            }
            HubEvent::EndMatch(end_tick) => {
                if let Some(active) = &mut self.active_match {
                    active.latest_server_tick = active.latest_server_tick.max(end_tick);
                    if active.end_state.is_none() {
                        active.end_state = Some(EndState {
                            end_tick,
                            ended_at: Instant::now(),
                            server_tick_at_end: active.latest_server_tick,
                        });
                    }
                }
            }
        }
    }

    fn accept_incoming(&mut self) {
        loop {
            match self.listener.accept() {
                Ok((stream, peer)) => {
                    let _ = stream.set_nodelay(true);
                    if stream.set_nonblocking(true).is_err() {
                        continue;
                    }
                    if self.pending.len() >= MAX_PENDING_CLIENTS {
                        send_denied_and_close(stream, "server busy");
                        continue;
                    }
                    self.pending.push(PendingClient {
                        stream,
                        peer: Some(peer),
                        connected_at: Instant::now(),
                        splitter: SpectatorFrameSplitter::with_limits(
                            SERVER_INBOUND_BUFFER_BYTES,
                            SERVER_MAX_CLIENT_FRAME_BYTES,
                        ),
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    warn!("spectator: accept error: {e}");
                    break;
                }
            }
        }
    }

    fn poll_pending(&mut self) {
        let mut idx = 0;
        while idx < self.pending.len() {
            let timed_out = self.pending[idx].connected_at.elapsed() >= HANDSHAKE_TIMEOUT;
            if timed_out {
                let client = self.pending.swap_remove(idx);
                debug!("spectator: handshake timed out for {:?}", client.peer);
                let _ = client.stream.shutdown(Shutdown::Both);
                continue;
            }

            let mut bytes_read = 0usize;
            let mut disconnected = false;
            while bytes_read < MAX_INBOUND_BYTES_PER_POLL {
                let max_read = (MAX_INBOUND_BYTES_PER_POLL - bytes_read).min(self.read_buf.len());
                match self.pending[idx]
                    .stream
                    .read(&mut self.read_buf[..max_read])
                {
                    Ok(0) => {
                        disconnected = true;
                        break;
                    }
                    Ok(n) => {
                        bytes_read += n;
                        if self.pending[idx]
                            .splitter
                            .push(&self.read_buf[..n])
                            .is_err()
                        {
                            disconnected = true;
                            break;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(_) => {
                        disconnected = true;
                        break;
                    }
                }
            }

            if disconnected {
                let client = self.pending.swap_remove(idx);
                let _ = client.stream.shutdown(Shutdown::Both);
                continue;
            }

            match self.pending[idx].splitter.next_message() {
                Ok(Some(msg)) => {
                    let pending = self.pending.swap_remove(idx);
                    self.complete_handshake(pending, msg);
                }
                Ok(None) => {
                    idx += 1;
                }
                Err(e) => {
                    let client = self.pending.swap_remove(idx);
                    debug!("spectator: invalid handshake from {:?}: {e}", client.peer);
                    send_denied_and_close(client.stream, &e.to_string());
                }
            }
        }
    }

    fn complete_handshake(&mut self, pending: PendingClient, msg: SpectatorMessage) {
        let (version, password) = match msg {
            SpectatorMessage::Hello { version, password } => (version, password),
            other => {
                send_denied_and_close(
                    pending.stream,
                    &format!("expected Hello, got {}", other.kind_name()),
                );
                return;
            }
        };

        if version != SPECTATOR_PROTOCOL_VERSION {
            send_denied_and_close(
                pending.stream,
                &format!("unsupported protocol version {version}"),
            );
            return;
        }

        if !password_matches(&self.config.password, &password) {
            send_denied_and_close(pending.stream, "invalid spectator password");
            return;
        }

        if self.clients.len() >= self.config.max_spectators {
            send_denied_and_close(pending.stream, "spectator limit reached");
            return;
        }

        let mut client = ConnectedClient::new(pending.stream, pending.peer, pending.splitter);
        let welcome = SpectatorMessage::Welcome {
            game_kind: self.game_kind,
            delay_ticks: self.config.delay_ticks(),
            server_name: self.server_name.clone(),
            match_active: self.active_match.is_some(),
        };
        client.enqueue_msg(&welcome);

        if let Some(active) = &self.active_match {
            client.enqueue_msg(&active.match_start_message());
            client.flush();
            if active.released_started {
                if active.released.is_empty() {
                    if active.released_horizon > 0 {
                        client.enqueue_msg(&SpectatorMessage::Heartbeat {
                            match_id: active.match_id,
                            horizon_tick: active.released_horizon,
                        });
                    }
                } else {
                    client.catchup_cursor = Some(0);
                    pump_client_catchup(&mut client, active);
                }
            }
        } else {
            client.enqueue_msg(&self.lobby.to_message());
        }

        client.flush();
        if !client.dead {
            debug!("spectator: client {:?} connected", client.peer);
            self.clients.push(client);
            self.spectator_count
                .store(self.clients.len(), Ordering::Release);
        }
    }

    fn advance_match_release(&mut self) {
        let mut live_broadcast: Vec<SpectatorMessage> = Vec::new();
        let mut end_broadcast: Vec<SpectatorMessage> = Vec::new();
        let mut finished = false;

        if let Some(active) = &mut self.active_match {
            let effective_tick = active.effective_server_tick();
            if effective_tick >= active.delay_ticks {
                active.released_started = true;
                let mut target_horizon = effective_tick.saturating_sub(active.delay_ticks);
                if let Some(end) = &active.end_state {
                    target_horizon = target_horizon.min(end.end_tick);
                }
                active.released_horizon = active.released_horizon.max(target_horizon);

                let horizon = active.released_horizon;
                let mut newly_released = Vec::new();
                let mut remaining = Vec::new();
                for cmd in active.pending.drain(..) {
                    if cmd.tick <= horizon {
                        newly_released.push(cmd);
                    } else {
                        remaining.push(cmd);
                    }
                }
                active.pending = remaining;

                if !newly_released.is_empty() {
                    let mut pos = 0;
                    while pos < newly_released.len() {
                        let end = next_command_batch_end(&newly_released, pos);
                        live_broadcast.push(SpectatorMessage::CommandBatch {
                            match_id: active.match_id,
                            commands: newly_released[pos..end].to_vec(),
                            horizon_tick: horizon,
                        });
                        pos = end;
                    }
                    active.released.extend(newly_released);
                    active.last_broadcast_horizon = horizon;
                } else if horizon > active.last_broadcast_horizon {
                    live_broadcast.push(SpectatorMessage::Heartbeat {
                        match_id: active.match_id,
                        horizon_tick: horizon,
                    });
                    active.last_broadcast_horizon = horizon;
                }

                if let Some(end) = &active.end_state
                    && active.released_horizon >= end.end_tick
                {
                    end_broadcast.push(SpectatorMessage::MatchEnd {
                        match_id: active.match_id,
                        end_tick: end.end_tick,
                    });
                    finished = true;
                }
            }
        }

        for msg in &live_broadcast {
            self.broadcast_live(msg);
        }

        if finished {
            self.clear_catchup_cursors();
            self.active_match = None;
            end_broadcast.push(self.lobby.to_message());
            for msg in &end_broadcast {
                self.broadcast_all(msg);
            }
        }
    }

    fn poll_clients(&mut self) {
        let active_match = self.active_match.as_ref();
        for client in &mut self.clients {
            if client.dead {
                continue;
            }
            client.flush();
            if let Some(active) = active_match
                && client.catchup_cursor.is_some()
            {
                pump_client_catchup(client, active);
            }
            let mut bytes_read = 0usize;
            while !client.dead && bytes_read < MAX_INBOUND_BYTES_PER_POLL {
                let max_read = (MAX_INBOUND_BYTES_PER_POLL - bytes_read).min(self.read_buf.len());
                match client.stream.read(&mut self.read_buf[..max_read]) {
                    Ok(0) => {
                        client.dead = true;
                        break;
                    }
                    Ok(n) => {
                        bytes_read += n;
                        if client.splitter.push(&self.read_buf[..n]).is_err() {
                            client.dead = true;
                            break;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(_) => {
                        client.dead = true;
                        break;
                    }
                }
            }
            let mut frames = 0usize;
            while !client.dead && frames < MAX_INBOUND_FRAMES_PER_POLL {
                match client.splitter.next_message() {
                    Ok(Some(SpectatorMessage::Ping { seq })) => {
                        frames += 1;
                        client.enqueue_msg(&SpectatorMessage::Pong { seq });
                    }
                    Ok(Some(other)) => {
                        debug!(
                            "spectator: disconnecting {:?} after unexpected {} frame",
                            client.peer,
                            other.kind_name()
                        );
                        client.dead = true;
                        break;
                    }
                    Ok(None) => break,
                    Err(_) => {
                        client.dead = true;
                        break;
                    }
                }
            }
            client.flush();
        }

        let before = self.clients.len();
        self.clients.retain(|c| !c.dead);
        if self.clients.len() != before {
            self.spectator_count
                .store(self.clients.len(), Ordering::Release);
        }
    }

    fn clear_catchup_cursors(&mut self) {
        for client in &mut self.clients {
            client.catchup_cursor = None;
        }
    }

    fn broadcast_all(&mut self, msg: &SpectatorMessage) {
        self.broadcast_filtered(msg, false);
    }

    fn broadcast_live(&mut self, msg: &SpectatorMessage) {
        self.broadcast_filtered(msg, true);
    }

    fn broadcast_filtered(&mut self, msg: &SpectatorMessage, skip_catching_up: bool) {
        if self.clients.is_empty() {
            return;
        }
        let Ok(encoded) = encode_frame(msg) else {
            warn!("spectator: failed to encode broadcast {}", msg.kind_name());
            return;
        };
        for client in &mut self.clients {
            if skip_catching_up && client.catchup_cursor.is_some() {
                continue;
            }
            client.enqueue_bytes(encoded.clone());
            client.flush();
        }
    }
}

fn next_command_batch_end(commands: &[SpectatorCommand], start: usize) -> usize {
    let max_end = (start + CATCHUP_BATCH_SIZE).min(commands.len());
    let mut payload_bytes = COMMAND_BATCH_HEADER_BYTES;
    let mut end = start;
    while end < max_end {
        let cmd_bytes = COMMAND_WIRE_OVERHEAD_BYTES + commands[end].payload.len();
        if end > start && payload_bytes + cmd_bytes > MAX_COMMAND_BATCH_PAYLOAD_BYTES {
            break;
        }
        payload_bytes += cmd_bytes;
        end += 1;
    }
    end
}

fn pump_client_catchup(client: &mut ConnectedClient, active: &ActiveMatch) {
    while !client.dead {
        let Some(cursor) = client.catchup_cursor else {
            break;
        };
        if cursor >= active.released.len() {
            client.catchup_cursor = None;
            break;
        }
        if client.queued_bytes >= CATCHUP_QUEUE_HIGH_WATER {
            break;
        }
        let end = next_command_batch_end(&active.released, cursor);
        let msg = SpectatorMessage::CommandBatch {
            match_id: active.match_id,
            commands: active.released[cursor..end].to_vec(),
            horizon_tick: active.released_horizon,
        };
        let Ok(encoded) = encode_frame(&msg) else {
            warn!("spectator: failed to encode catchup CommandBatch");
            client.catchup_cursor = None;
            break;
        };
        if client.queued_bytes > 0
            && client.queued_bytes.saturating_add(encoded.len()) > MAX_CLIENT_QUEUE_BYTES
        {
            break;
        }
        client.enqueue_bytes(encoded);
        client.flush();
        if end >= active.released.len() {
            client.catchup_cursor = None;
        } else {
            client.catchup_cursor = Some(end);
        }
    }
}

fn send_denied_and_close(mut stream: TcpStream, reason: &str) {
    if let Ok(encoded) = encode_frame(&SpectatorMessage::Denied {
        reason: truncate_utf8(reason, MAX_REASON_LEN),
    }) {
        let _ = stream.write(&encoded);
    }
    let _ = stream.shutdown(Shutdown::Both);
}

fn password_matches(expected: &str, provided: &str) -> bool {
    if expected.is_empty() {
        return true;
    }
    let a = expected.as_bytes();
    let b = provided.as_bytes();
    let max_len = a.len().max(b.len());
    let mut diff = (a.len() ^ b.len()) as u64;
    for i in 0..max_len {
        let ba = a.get(i).copied().unwrap_or(0);
        let bb = b.get(i).copied().unwrap_or(0);
        diff |= u64::from(ba ^ bb);
    }
    diff == 0
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}
