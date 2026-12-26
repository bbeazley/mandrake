use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::MAX_METASERVER_READ_BYTES_PER_POLL;

use mandrake_net::metaserver::client::{
    ClientPhase, LoginConfig, MetaserverClient, MetaserverEvent, RoomTarget,
};
use mandrake_net::metaserver::wire::{
    ChatPacket, GamePlayerTeams, GameScorePacket, MetaserverGameBlob,
};
use mandrake_net::transport::Waker;
use mandrake_session::Text;
use mandrake_session::metaserver::{MetaserverRequest, MetaserverSessionEvent};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const POLL_SLEEP: Duration = Duration::from_millis(10);

type DialFn = Arc<dyn Fn(&str, u16, &AtomicBool) -> io::Result<TcpStream> + Send + Sync>;

enum WorkerCommand {
    ConnectLogin {
        host: String,
        port: u16,
        config: LoginConfig,
    },
    ConnectRoom(RoomTarget),
    SendChangeRoom(i16),
    Disconnect,
    SendRoomChat(ChatPacket),
    SendWhisper {
        target_id: u32,
        chat: ChatPacket,
    },
    QueryBuddies,
    QueryOrder,
    UpdateBuddy {
        player_id: u32,
        add: bool,
    },
    SearchPlayers(Vec<u8>),
    QueryPlayerInfo(u32),
    UpdatePlayerInfo {
        city: Vec<u8>,
        state: Vec<u8>,
        country: Vec<u8>,
        quote: Vec<u8>,
    },
    SetInGame(bool),
    SetPlayerMode(u16),
    RequestFullUpdate,
    SyncGameAdd {
        port: u16,
        order_index: u16,
        blob: Box<MetaserverGameBlob>,
    },
    SyncGameUpdate {
        port: u16,
        order_index: u16,
        blob: Box<MetaserverGameBlob>,
    },
    SyncGameRemove,
    ResetScoring,
    SendGamePlayerList {
        game_id: u32,
        player_ids: Vec<u32>,
    },
    SendGamePlayerTeams(GamePlayerTeams),
    SendStartGame {
        time_limit_secs: i32,
    },
    SendGameScore(Box<GameScorePacket>),
    SetRecordingStream(bool),
    SendRecordingHeader(Vec<u8>),
    SendRecordingCommand(Vec<u8>),
    SendRecordingEnd {
        final_tick: u32,
    },
    Shutdown,
}

pub struct MetaserverConnection {
    cmd_tx: mpsc::Sender<WorkerCommand>,
    evt_rx: mpsc::Receiver<MetaserverSessionEvent>,
    waker: Arc<Mutex<Option<Waker>>>,
    shutdown: Arc<AtomicBool>,
    peer_is_private: Arc<AtomicBool>,
    active_proxy_dials: Arc<AtomicUsize>,
    handle: Option<JoinHandle<()>>,
    active: bool,
}

impl Default for MetaserverConnection {
    fn default() -> Self {
        Self::new()
    }
}

impl MetaserverConnection {
    pub fn new() -> Self {
        Self::with_dialer(Arc::new(connect_tcp))
    }

    fn with_dialer(dial: DialFn) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (evt_tx, evt_rx) = mpsc::channel();
        let waker: Arc<Mutex<Option<Waker>>> = Arc::new(Mutex::new(None));
        let worker_waker = waker.clone();
        let shutdown = Arc::new(AtomicBool::new(false));
        let worker_shutdown = shutdown.clone();
        let peer_is_private = Arc::new(AtomicBool::new(false));
        let worker_peer_is_private = peer_is_private.clone();
        let handle = thread::Builder::new()
            .name("m2-metaserver".to_owned())
            .spawn(move || {
                worker_loop(
                    cmd_rx,
                    evt_tx,
                    worker_waker,
                    worker_shutdown,
                    worker_peer_is_private,
                    dial,
                )
            })
            .ok();
        Self {
            cmd_tx,
            evt_rx,
            waker,
            shutdown,
            peer_is_private,
            active_proxy_dials: Arc::new(AtomicUsize::new(0)),
            handle,
            active: false,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub(crate) fn allows_private_proxy_connect(&self) -> bool {
        self.peer_is_private.load(Ordering::Acquire)
    }

    pub(crate) fn proxy_dial_counter(&self) -> &Arc<AtomicUsize> {
        &self.active_proxy_dials
    }

    pub fn set_waker(&self, waker: Option<Waker>) {
        let mut slot = self.waker.lock().unwrap_or_else(|e| e.into_inner());
        *slot = waker;
    }

    pub fn send_request(&mut self, request: MetaserverRequest) -> Option<MetaserverRequest> {
        let cmd = match request {
            MetaserverRequest::ConnectLogin { host, port, config } => {
                self.active = true;
                WorkerCommand::ConnectLogin { host, port, config }
            }
            MetaserverRequest::ConnectRoom(target) => {
                self.active = true;
                WorkerCommand::ConnectRoom(target)
            }
            MetaserverRequest::SendChangeRoom(room_id) => WorkerCommand::SendChangeRoom(room_id),
            MetaserverRequest::Disconnect => {
                self.active = false;
                WorkerCommand::Disconnect
            }
            MetaserverRequest::SendRoomChat(chat) => WorkerCommand::SendRoomChat(chat),
            MetaserverRequest::SendWhisper { target_id, chat } => {
                WorkerCommand::SendWhisper { target_id, chat }
            }
            MetaserverRequest::QueryBuddies => WorkerCommand::QueryBuddies,
            MetaserverRequest::QueryOrder => WorkerCommand::QueryOrder,
            MetaserverRequest::UpdateBuddy { player_id, add } => {
                WorkerCommand::UpdateBuddy { player_id, add }
            }
            MetaserverRequest::SearchPlayers(query) => WorkerCommand::SearchPlayers(query.0),
            MetaserverRequest::QueryPlayerInfo(id) => WorkerCommand::QueryPlayerInfo(id),
            MetaserverRequest::UpdatePlayerInfo {
                city,
                state,
                country,
                quote,
            } => WorkerCommand::UpdatePlayerInfo {
                city: city.0,
                state: state.0,
                country: country.0,
                quote: quote.0,
            },
            MetaserverRequest::SetInGame(in_game) => WorkerCommand::SetInGame(in_game),
            MetaserverRequest::SetPlayerMode(mode) => WorkerCommand::SetPlayerMode(mode),
            MetaserverRequest::RequestFullUpdate => WorkerCommand::RequestFullUpdate,
            MetaserverRequest::SyncGameAdd {
                port,
                order_index,
                blob,
            } => WorkerCommand::SyncGameAdd {
                port,
                order_index,
                blob,
            },
            MetaserverRequest::SyncGameUpdate {
                port,
                order_index,
                blob,
            } => WorkerCommand::SyncGameUpdate {
                port,
                order_index,
                blob,
            },
            MetaserverRequest::SyncGameRemove => WorkerCommand::SyncGameRemove,
            MetaserverRequest::ResetScoring => WorkerCommand::ResetScoring,
            MetaserverRequest::SendGamePlayerList {
                game_id,
                player_ids,
            } => WorkerCommand::SendGamePlayerList {
                game_id,
                player_ids,
            },
            MetaserverRequest::SendGamePlayerTeams(teams) => {
                WorkerCommand::SendGamePlayerTeams(teams)
            }
            MetaserverRequest::SendStartGame {
                time_limit_secs, ..
            } => WorkerCommand::SendStartGame { time_limit_secs },
            MetaserverRequest::SendGameScore(score) => WorkerCommand::SendGameScore(score),
            MetaserverRequest::SetRecordingStream(enabled) => {
                WorkerCommand::SetRecordingStream(enabled)
            }
            MetaserverRequest::SendRecordingHeader(bytes) => {
                WorkerCommand::SendRecordingHeader(bytes)
            }
            MetaserverRequest::SendRecordingCommand(bytes) => {
                WorkerCommand::SendRecordingCommand(bytes)
            }
            MetaserverRequest::SendRecordingEnd { final_tick } => {
                WorkerCommand::SendRecordingEnd { final_tick }
            }
            other => return Some(other),
        };
        let _ = self.cmd_tx.send(cmd);
        None
    }

    pub fn poll(&mut self) -> Vec<MetaserverSessionEvent> {
        let mut events = Vec::new();
        while let Ok(ev) = self.evt_rx.try_recv() {
            if matches!(
                ev,
                MetaserverSessionEvent::Wire(MetaserverEvent::Disconnected)
                    | MetaserverSessionEvent::TransportError { .. }
            ) {
                self.active = false;
            }
            events.push(ev);
        }
        events
    }
}

impl Drop for MetaserverConnection {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        let _ = self.cmd_tx.send(WorkerCommand::Shutdown);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

enum PendingConnectKind {
    Login {
        host: String,
        port: u16,
        config: LoginConfig,
    },
    Room {
        host: String,
        port: u16,
    },
}

struct PendingConnect {
    rx: mpsc::Receiver<io::Result<TcpStream>>,
    cancel: Arc<AtomicBool>,
    deadline: Instant,
    kind: PendingConnectKind,
}

struct WorkerState {
    epoch: Instant,
    client: Option<MetaserverClient>,
    stream: Option<TcpStream>,
    pending_connect: Option<PendingConnect>,
    login_host: String,
    peer_is_private: Arc<AtomicBool>,
    dial: DialFn,
}

impl WorkerState {
    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    fn flush(&mut self) -> io::Result<()> {
        let (Some(client), Some(stream)) = (self.client.as_mut(), self.stream.as_mut()) else {
            return Ok(());
        };
        loop {
            let pending = client.peek_outgoing();
            if pending.is_empty() {
                return Ok(());
            }
            match stream.write(pending) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "metaserver socket closed on write",
                    ));
                }
                Ok(n) => client.consume_outgoing(n),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }

    fn flush_best_effort(&mut self) {
        let _ = self.flush();
    }

    fn close_stream(&mut self) {
        if let Some(stream) = self.stream.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    fn flush_and_close_gracefully(&mut self) {
        let Some(mut stream) = self.stream.take() else {
            return;
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
        if let Some(client) = self.client.as_mut() {
            loop {
                let pending = client.peek_outgoing();
                if pending.is_empty() {
                    break;
                }
                match stream.write(pending) {
                    Ok(0) => break,
                    Ok(n) => client.consume_outgoing(n),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        }
        let _ = stream.flush();
        let _ = stream.shutdown(Shutdown::Write);
        // Drain buffered unread server bytes briefly before closing so Windows
        // Winsock does not emit a TCP RST that discards preceding final frames.
        let _ = stream.set_read_timeout(Some(Duration::from_millis(50)));
        let mut scratch = [0u8; 1024];
        let mut drained = 0usize;
        while drained < 16 * 1024 {
            match stream.read(&mut scratch) {
                Ok(0) => break,
                Ok(n) => drained += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    }

    fn cancel_pending_connect(&mut self) {
        if let Some(pending) = self.pending_connect.take() {
            pending.cancel.store(true, Ordering::Release);
        }
    }

    fn start_connect(&mut self, host: String, port: u16, kind: PendingConnectKind) {
        self.cancel_pending_connect();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let dial_cancel = cancel.clone();
        let dial = self.dial.clone();
        let dial_host = host;
        let dial_tx = tx.clone();
        let spawned = thread::Builder::new()
            .name("m2-meta-dial".to_owned())
            .spawn(move || {
                let result = (dial)(&dial_host, port, &dial_cancel);
                if dial_cancel.load(Ordering::Acquire) {
                    if let Ok(stream) = result {
                        let _ = stream.shutdown(Shutdown::Both);
                    }
                    return;
                }
                let _ = dial_tx.send(result);
            });
        if let Err(err) = spawned {
            let _ = tx.send(Err(err));
        }
        self.pending_connect = Some(PendingConnect {
            rx,
            cancel,
            deadline: Instant::now() + CONNECT_TIMEOUT,
            kind,
        });
    }

    fn poll_pending_connect(
        &mut self,
        evt_tx: &mpsc::Sender<MetaserverSessionEvent>,
        waker: &Arc<Mutex<Option<Waker>>>,
    ) {
        let Some(pending) = self.pending_connect.as_ref() else {
            return;
        };
        let result = match pending.rx.try_recv() {
            Ok(res) => res,
            Err(mpsc::TryRecvError::Disconnected) => Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "metaserver connect aborted",
            )),
            Err(mpsc::TryRecvError::Empty) => {
                if Instant::now() >= pending.deadline {
                    pending.cancel.store(true, Ordering::Release);
                    Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "timed out connecting to metaserver",
                    ))
                } else {
                    return;
                }
            }
        };
        let Some(pending) = self.pending_connect.take() else {
            return;
        };
        let now_ms = self.now_ms();
        match pending.kind {
            PendingConnectKind::Login { host, port, config } => match result {
                Ok(stream) => {
                    let is_private = stream
                        .peer_addr()
                        .is_ok_and(|addr| mandrake_net::is_private_or_special_ip(addr.ip()));
                    self.peer_is_private.store(is_private, Ordering::Release);
                    let client = MetaserverClient::new(config, now_ms);
                    self.stream = Some(stream);
                    self.client = Some(client);
                    if let Err(err) = self.flush() {
                        self.close_stream();
                        self.client = None;
                        emit(
                            evt_tx,
                            waker,
                            MetaserverSessionEvent::TransportError {
                                message: Text(
                                    format!("Metaserver send failed: {err}").into_bytes(),
                                ),
                                fatal: false,
                            },
                        );
                    }
                }
                Err(err) => {
                    self.peer_is_private.store(false, Ordering::Release);
                    emit(
                        evt_tx,
                        waker,
                        MetaserverSessionEvent::TransportError {
                            message: Text(
                                format!("Unable to connect to {host}:{port}: {err}").into_bytes(),
                            ),
                            fatal: false,
                        },
                    );
                }
            },
            PendingConnectKind::Room { host, port } => match result {
                Ok(stream) => {
                    let is_private = stream
                        .peer_addr()
                        .is_ok_and(|addr| mandrake_net::is_private_or_special_ip(addr.ip()));
                    self.peer_is_private.store(is_private, Ordering::Release);
                    self.stream = Some(stream);
                    if let Err(err) = self.flush() {
                        self.close_stream();
                        if let Some(client) = self.client.as_mut() {
                            let ev = client.connection_lost();
                            emit(evt_tx, waker, MetaserverSessionEvent::Wire(ev));
                        }
                        self.client = None;
                        emit(
                            evt_tx,
                            waker,
                            MetaserverSessionEvent::TransportError {
                                message: Text(format!("Room handshake failed: {err}").into_bytes()),
                                fatal: false,
                            },
                        );
                    }
                }
                Err(err) => {
                    self.peer_is_private.store(false, Ordering::Release);
                    self.client = None;
                    emit(
                        evt_tx,
                        waker,
                        MetaserverSessionEvent::TransportError {
                            message: Text(
                                format!("Unable to connect to room {host}:{port}: {err}")
                                    .into_bytes(),
                            ),
                            fatal: false,
                        },
                    );
                }
            },
        }
    }
}

fn connect_tcp(host: &str, port: u16, cancel: &AtomicBool) -> io::Result<TcpStream> {
    let trimmed = host.trim();
    if trimmed.is_empty() || port == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Metaserver address is not configured.",
        ));
    }
    if cancel.load(Ordering::Acquire) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "metaserver connect cancelled",
        ));
    }
    let addrs: Vec<_> = (trimmed, port).to_socket_addrs()?.collect();
    if addrs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            format!("Could not resolve metaserver host {trimmed}:{port}"),
        ));
    }
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    let mut last_err = None;
    for addr in addrs {
        if cancel.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "metaserver connect cancelled",
            ));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            last_err = Some(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("Timed out connecting to {trimmed}:{port}"),
            ));
            break;
        }
        match TcpStream::connect_timeout(&addr, remaining) {
            Ok(stream) => {
                if cancel.load(Ordering::Acquire) {
                    let _ = stream.shutdown(Shutdown::Both);
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "metaserver connect cancelled",
                    ));
                }
                let _ = stream.set_nodelay(true);
                stream.set_nonblocking(true)?;
                return Ok(stream);
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotConnected,
            format!("Could not connect to {trimmed}:{port}"),
        )
    }))
}

fn emit(
    evt_tx: &mpsc::Sender<MetaserverSessionEvent>,
    waker: &Arc<Mutex<Option<Waker>>>,
    event: MetaserverSessionEvent,
) {
    if evt_tx.send(event).is_ok() {
        let wake = waker.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(wake) = wake {
            wake();
        }
    }
}

fn handle_command(
    cmd: WorkerCommand,
    st: &mut WorkerState,
    evt_tx: &mpsc::Sender<MetaserverSessionEvent>,
    waker: &Arc<Mutex<Option<Waker>>>,
) -> bool {
    let now_ms = st.now_ms();
    match cmd {
        WorkerCommand::Shutdown => {
            st.cancel_pending_connect();
            st.peer_is_private.store(false, Ordering::Release);
            if let Some(client) = st.client.as_mut() {
                client.logout(now_ms);
            }
            st.flush_and_close_gracefully();
            st.client = None;
            return false;
        }
        WorkerCommand::Disconnect => {
            st.cancel_pending_connect();
            st.peer_is_private.store(false, Ordering::Release);
            if let Some(client) = st.client.as_mut() {
                client.logout(now_ms);
            }
            st.flush_and_close_gracefully();
            st.client = None;
        }
        WorkerCommand::ConnectLogin { host, port, config } => {
            st.cancel_pending_connect();
            st.peer_is_private.store(false, Ordering::Release);
            st.close_stream();
            st.client = None;
            st.login_host = host.clone();
            st.start_connect(
                host.clone(),
                port,
                PendingConnectKind::Login { host, port, config },
            );
        }
        WorkerCommand::ConnectRoom(target) => {
            st.cancel_pending_connect();
            st.peer_is_private.store(false, Ordering::Release);
            st.flush_best_effort();
            st.close_stream();
            let host = if target.host.trim().is_empty() {
                st.login_host.clone()
            } else {
                target.host.clone()
            };
            let prepared = st
                .client
                .as_mut()
                .and_then(|c| c.connect_room_target(target.clone(), now_ms));
            if prepared.is_none() {
                st.client = None;
                emit(
                    evt_tx,
                    waker,
                    MetaserverSessionEvent::TransportError {
                        message: Text(b"Cannot enter room without an active login token.".to_vec()),
                        fatal: false,
                    },
                );
                return true;
            }
            st.start_connect(
                host.clone(),
                target.port,
                PendingConnectKind::Room {
                    host,
                    port: target.port,
                },
            );
        }
        WorkerCommand::SendChangeRoom(room_id) => {
            if let Some(client) = st.client.as_mut() {
                client.send_change_room(room_id, now_ms);
                st.flush_best_effort();
            }
        }
        WorkerCommand::SendRoomChat(chat) => {
            if let Some(client) = st.client.as_mut() {
                client.send_room_chat(&chat, now_ms);
            }
        }
        WorkerCommand::SendWhisper { target_id, chat } => {
            if let Some(client) = st.client.as_mut() {
                client.send_whisper(target_id, &chat, now_ms);
            }
        }
        WorkerCommand::QueryBuddies => {
            if let Some(client) = st.client.as_mut() {
                client.query_buddies(now_ms);
            }
        }
        WorkerCommand::QueryOrder => {
            if let Some(client) = st.client.as_mut() {
                client.query_order(now_ms);
            }
        }
        WorkerCommand::UpdateBuddy { player_id, add } => {
            if let Some(client) = st.client.as_mut() {
                client.update_buddy(player_id, add, now_ms);
            }
        }
        WorkerCommand::SearchPlayers(query) => {
            if let Some(client) = st.client.as_mut() {
                client.search_players(&query, now_ms);
            }
        }
        WorkerCommand::QueryPlayerInfo(player_id) => {
            if let Some(client) = st.client.as_mut() {
                client.query_player_info(player_id, now_ms);
            }
        }
        WorkerCommand::UpdatePlayerInfo {
            city,
            state,
            country,
            quote,
        } => {
            if let Some(client) = st.client.as_mut() {
                client.update_player_info(&city, &state, &country, &quote, now_ms);
            }
        }
        WorkerCommand::SetInGame(in_game) => {
            if let Some(client) = st.client.as_mut() {
                client.set_in_game(in_game, now_ms);
            }
        }
        WorkerCommand::SetPlayerMode(mode) => {
            if let Some(client) = st.client.as_mut() {
                client.set_player_mode(mode, now_ms);
            }
        }
        WorkerCommand::RequestFullUpdate => {
            if let Some(client) = st.client.as_mut() {
                client.request_full_update(now_ms);
            }
        }
        WorkerCommand::SyncGameAdd {
            port,
            order_index,
            blob,
        } => {
            if let Some(client) = st.client.as_mut() {
                client.add_game(port, order_index, &blob, now_ms);
            }
        }
        WorkerCommand::SyncGameUpdate {
            port,
            order_index,
            blob,
        } => {
            if let Some(client) = st.client.as_mut() {
                client.update_game(port, order_index, &blob, now_ms);
            }
        }
        WorkerCommand::SyncGameRemove => {
            if let Some(client) = st.client.as_mut() {
                client.remove_game(now_ms);
            }
        }
        WorkerCommand::ResetScoring => {
            if let Some(client) = st.client.as_mut() {
                client.reset_game_scoring(now_ms);
            }
        }
        WorkerCommand::SendGamePlayerList {
            game_id,
            player_ids,
        } => {
            if let Some(client) = st.client.as_mut() {
                client.send_game_player_list(game_id, &player_ids, now_ms);
            }
        }
        WorkerCommand::SendGamePlayerTeams(teams) => {
            if let Some(client) = st.client.as_mut() {
                client.send_game_player_teams(teams, now_ms);
            }
        }
        WorkerCommand::SendStartGame { time_limit_secs } => {
            if let Some(client) = st.client.as_mut() {
                client.send_start_game(time_limit_secs, now_ms);
            }
        }
        WorkerCommand::SendGameScore(score) => {
            if let Some(client) = st.client.as_mut() {
                client.send_game_score(*score, now_ms);
            }
        }
        WorkerCommand::SetRecordingStream(enabled) => {
            if let Some(client) = st.client.as_mut() {
                client.set_recording_stream_enabled(enabled);
            }
        }
        WorkerCommand::SendRecordingHeader(bytes) => {
            if let Some(client) = st.client.as_mut() {
                client.send_recording_header(&bytes, now_ms);
            }
        }
        WorkerCommand::SendRecordingCommand(bytes) => {
            if let Some(client) = st.client.as_mut() {
                client.send_recording_command(&bytes, now_ms);
            }
        }
        WorkerCommand::SendRecordingEnd { final_tick } => {
            if let Some(client) = st.client.as_mut() {
                client.send_recording_end(final_tick, now_ms);
            }
        }
    }
    true
}

fn worker_loop(
    cmd_rx: mpsc::Receiver<WorkerCommand>,
    evt_tx: mpsc::Sender<MetaserverSessionEvent>,
    waker: Arc<Mutex<Option<Waker>>>,
    shutdown: Arc<AtomicBool>,
    peer_is_private: Arc<AtomicBool>,
    dial: DialFn,
) {
    let mut st = WorkerState {
        epoch: Instant::now(),
        client: None,
        stream: None,
        pending_connect: None,
        login_host: String::new(),
        peer_is_private,
        dial,
    };
    let mut read_buf = [0u8; 4096];

    loop {
        if shutdown.load(Ordering::Acquire) {
            st.cancel_pending_connect();
            st.close_stream();
            break;
        }
        if st.stream.is_none() && st.pending_connect.is_none() {
            let Ok(cmd) = cmd_rx.recv() else {
                break;
            };
            if !handle_command(cmd, &mut st, &evt_tx, &waker) {
                break;
            }
        } else {
            match cmd_rx.recv_timeout(POLL_SLEEP) {
                Ok(cmd) => {
                    if !handle_command(cmd, &mut st, &evt_tx, &waker) {
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }

        loop {
            match cmd_rx.try_recv() {
                Ok(cmd) => {
                    if !handle_command(cmd, &mut st, &evt_tx, &waker) {
                        return;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        }

        if shutdown.load(Ordering::Acquire) {
            st.cancel_pending_connect();
            st.close_stream();
            break;
        }

        st.poll_pending_connect(&evt_tx, &waker);

        if st.stream.is_none() || st.client.is_none() {
            continue;
        }

        let mut socket_closed = false;
        let mut socket_err: Option<io::Error> = None;
        let mut protocol_disconnected = false;
        let mut events = Vec::new();
        let now_ms = st.now_ms();

        if let Err(err) = st.flush() {
            socket_err = Some(err);
        }

        let mut total_read = 0usize;
        if socket_err.is_none()
            && let (Some(stream), Some(client)) = (st.stream.as_mut(), st.client.as_mut())
        {
            while total_read < MAX_METASERVER_READ_BYTES_PER_POLL {
                let cap = (MAX_METASERVER_READ_BYTES_PER_POLL - total_read).min(read_buf.len());
                match stream.read(&mut read_buf[..cap]) {
                    Ok(0) => {
                        socket_closed = true;
                        break;
                    }
                    Ok(n) => {
                        total_read += n;
                        client.receive(&read_buf[..n]);
                        events.extend(client.poll(now_ms));
                        if client.phase() == ClientPhase::Disconnected {
                            protocol_disconnected = true;
                            break;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        socket_err = Some(e);
                        break;
                    }
                }
            }
        }

        if total_read == 0
            && !protocol_disconnected
            && let Some(client) = st.client.as_mut()
        {
            events.extend(client.poll(now_ms));
            if client.phase() == ClientPhase::Disconnected {
                protocol_disconnected = true;
            }
        }

        for ev in events {
            emit(&evt_tx, &waker, MetaserverSessionEvent::Wire(ev));
        }

        if protocol_disconnected {
            st.close_stream();
            st.client = None;
            continue;
        }

        if socket_err.is_none()
            && !socket_closed
            && let Err(err) = st.flush()
        {
            socket_err = Some(err);
        }

        if let Some(err) = socket_err {
            st.close_stream();
            if let Some(client) = st.client.as_mut() {
                let _ = client.connection_lost();
            }
            st.client = None;
            emit(
                &evt_tx,
                &waker,
                MetaserverSessionEvent::TransportError {
                    message: Text(format!("Metaserver connection error: {err}").into_bytes()),
                    fatal: false,
                },
            );
        } else if socket_closed {
            // Login servers close the login socket immediately after sending the room list;
            // keep the client state alive so the upcoming ConnectRoom can use the token.
            let waiting_for_room_connect = st
                .client
                .as_ref()
                .is_some_and(|c| c.phase() == ClientPhase::LoginReady && c.room_token().is_some());
            st.close_stream();
            if !waiting_for_room_connect {
                if let Some(client) = st.client.as_mut() {
                    let ev = client.connection_lost();
                    emit(&evt_tx, &waker, MetaserverSessionEvent::Wire(ev));
                }
                st.client = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_login_config() -> LoginConfig {
        LoginConfig {
            declaration: None,
            login_host: "192.0.2.1".to_owned(),
            login_port: 6321,
            login: b"player".to_vec(),
            password: b"secret".to_vec(),
            guest: false,
            update_appearance: false,
            player_data: mandrake_net::metaserver::wire::MetaserverPlayerData {
                icon_index: 0,
                caste_index: 0,
                in_game: 0,
                colors: [0; 8],
                unused_14: 0,
                version: 0,
                build: 471,
                unused_1a: [0; 6],
                name: b"player".to_vec(),
                team_name: Vec::new(),
            },
            language: 0,
            game_kind: mandrake_net::game_kind::GameKind::Myth2,
        }
    }

    #[test]
    fn drop_aborts_stalled_connect_promptly() {
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let saw_cancel = Arc::new(AtomicBool::new(false));
        let saw_cancel_d = saw_cancel.clone();

        let mut conn = MetaserverConnection::with_dialer(Arc::new(move |_, _, cancel| {
            let _ = started_tx.send(());
            let rx = release_rx.lock().unwrap();
            let _ = rx.recv_timeout(Duration::from_secs(30));
            saw_cancel_d.store(cancel.load(Ordering::Acquire), Ordering::Release);
            Err(io::Error::new(io::ErrorKind::TimedOut, "stalled"))
        }));

        conn.send_request(MetaserverRequest::ConnectLogin {
            host: "192.0.2.1".to_owned(),
            port: 6321,
            config: sample_login_config(),
        });
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("dialer should start");

        let drop_started = Instant::now();
        drop(conn);
        let elapsed = drop_started.elapsed();
        let _ = release_tx.send(());

        assert!(
            elapsed < Duration::from_millis(500),
            "MetaserverConnection::drop blocked for {elapsed:?}"
        );
        let deadline = Instant::now() + Duration::from_secs(1);
        while !saw_cancel.load(Ordering::Acquire) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(saw_cancel.load(Ordering::Acquire));
    }

    #[test]
    fn disconnect_cancels_in_flight_connect_without_stale_error() {
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let saw_cancel = Arc::new(AtomicBool::new(false));
        let saw_cancel_d = saw_cancel.clone();

        let mut conn = MetaserverConnection::with_dialer(Arc::new(move |_, _, cancel| {
            let _ = started_tx.send(());
            let rx = release_rx.lock().unwrap();
            let _ = rx.recv_timeout(Duration::from_secs(5));
            saw_cancel_d.store(cancel.load(Ordering::Acquire), Ordering::Release);
            Err(io::Error::new(io::ErrorKind::ConnectionRefused, "refused"))
        }));

        conn.send_request(MetaserverRequest::ConnectLogin {
            host: "192.0.2.1".to_owned(),
            port: 6321,
            config: sample_login_config(),
        });
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("dialer should start");

        conn.send_request(MetaserverRequest::Disconnect);
        thread::sleep(Duration::from_millis(40));
        let _ = release_tx.send(());
        thread::sleep(Duration::from_millis(40));

        assert!(saw_cancel.load(Ordering::Acquire));
        assert!(
            conn.poll().is_empty(),
            "cancelled connect must not emit stale TransportError"
        );
    }

    #[test]
    fn protocol_error_disconnects_and_tracks_private_peer_flag() {
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut discard = [0u8; 256];
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
            let _ = stream.read(&mut discard);
            let _ = stream.write_all(&[0xde, 0xad, 0x00, 0x10, 0, 0, 0, 0]);
            thread::sleep(Duration::from_millis(200));
        });

        let mut conn = MetaserverConnection::new();
        assert!(!conn.allows_private_proxy_connect());
        conn.send_request(MetaserverRequest::ConnectLogin {
            host: addr.ip().to_string(),
            port: addr.port(),
            config: sample_login_config(),
        });

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_protocol_err = false;
        let mut saw_disconnected = false;
        let mut saw_private = false;
        while Instant::now() < deadline && !(saw_protocol_err && saw_disconnected) {
            if conn.allows_private_proxy_connect() {
                saw_private = true;
            }
            for ev in conn.poll() {
                match ev {
                    MetaserverSessionEvent::Wire(MetaserverEvent::ProtocolError(_)) => {
                        saw_protocol_err = true;
                    }
                    MetaserverSessionEvent::Wire(MetaserverEvent::Disconnected) => {
                        saw_disconnected = true;
                    }
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(saw_private, "loopback peer should set private flag");
        assert!(saw_protocol_err, "bad magic should emit ProtocolError");
        assert!(saw_disconnected, "bad magic should emit Disconnected");
        assert!(!conn.is_active());

        conn.send_request(MetaserverRequest::Disconnect);
        let reset_deadline = Instant::now() + Duration::from_secs(1);
        while conn.allows_private_proxy_connect() && Instant::now() < reset_deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!conn.allows_private_proxy_connect());
        let _ = server.join();
    }
}
