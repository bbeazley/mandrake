use std::io;
use std::time::Duration;

use mandrake_net::metaserver::client::{
    ClientPhase, LoginConfig, MetaserverClient, MetaserverEvent,
};
use mandrake_net::transport::{ByteStream, Waker};
use mandrake_session::Text;
use mandrake_session::metaserver::{MetaserverRequest, MetaserverSessionEvent};

use super::MAX_METASERVER_READ_BYTES_PER_POLL;
use crate::clock::Instant;
use crate::web::net_ws::{Socket, State as SocketState};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

enum PendingConnectKind {
    Login { url: String, config: LoginConfig },
    Room { url: String, room_id: i16 },
}

struct PendingConnect {
    socket: Socket,
    since: Instant,
    kind: PendingConnectKind,
}

pub struct MetaserverConnection {
    epoch: Instant,
    client: Option<MetaserverClient>,
    socket: Option<Socket>,
    pending_connect: Option<PendingConnect>,
    bridge_base: Option<String>,
    pending_events: Vec<MetaserverSessionEvent>,
    read_buf: Vec<u8>,
    active: bool,
}

impl Default for MetaserverConnection {
    fn default() -> Self {
        Self::new()
    }
}

impl MetaserverConnection {
    pub fn new() -> Self {
        Self {
            epoch: Instant::now(),
            client: None,
            socket: None,
            pending_connect: None,
            bridge_base: None,
            pending_events: Vec::new(),
            read_buf: Vec::new(),
            active: false,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn bridge_base(&self) -> Option<&str> {
        self.bridge_base.as_deref()
    }

    pub fn set_waker(&self, _waker: Option<Waker>) {}

    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    fn close_socket(&mut self) {
        if let Some(mut socket) = self.socket.take() {
            socket.close();
        }
        self.read_buf.clear();
    }

    fn cancel_pending_connect(&mut self) {
        if let Some(mut pending) = self.pending_connect.take() {
            pending.socket.close();
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        let (Some(client), Some(socket)) = (self.client.as_mut(), self.socket.as_mut()) else {
            return Ok(());
        };
        loop {
            let pending = client.peek_outgoing();
            if pending.is_empty() {
                return Ok(());
            }
            match socket.write(pending) {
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

    fn disconnect_inner(&mut self) {
        let now_ms = self.now_ms();
        self.cancel_pending_connect();
        if let Some(client) = self.client.as_mut() {
            client.logout(now_ms);
        }
        self.flush_best_effort();
        self.close_socket();
        self.client = None;
        self.active = false;
    }

    fn poll_pending_connect(&mut self) {
        let state = match self.pending_connect.as_ref() {
            Some(pending) => pending.socket.state(),
            None => return,
        };
        match state {
            SocketState::Connecting => {
                let timed_out = self
                    .pending_connect
                    .as_ref()
                    .is_some_and(|p| p.since.elapsed() >= CONNECT_TIMEOUT);
                if !timed_out {
                    return;
                }
                let Some(mut pending) = self.pending_connect.take() else {
                    return;
                };
                pending.socket.close();
                self.active = false;
                let url = match pending.kind {
                    PendingConnectKind::Login { url, .. } => url,
                    PendingConnectKind::Room { url, .. } => {
                        self.client = None;
                        url
                    }
                };
                self.pending_events
                    .push(MetaserverSessionEvent::TransportError {
                        message: Text(
                            format!("Timed out connecting to metaserver ({url})").into_bytes(),
                        ),
                        fatal: false,
                    });
            }
            SocketState::Closed => {
                let Some(pending) = self.pending_connect.take() else {
                    return;
                };
                let why = pending.socket.why();
                self.active = false;
                let detail = if why.is_empty() {
                    String::new()
                } else {
                    format!(": {why}")
                };
                let msg = match pending.kind {
                    PendingConnectKind::Login { url, .. } => {
                        format!("Unable to connect to {url}{detail}")
                    }
                    PendingConnectKind::Room { url, room_id } => {
                        self.client = None;
                        format!("Unable to connect to room {room_id} ({url}){detail}")
                    }
                };
                self.pending_events
                    .push(MetaserverSessionEvent::TransportError {
                        message: Text(msg.into_bytes()),
                        fatal: false,
                    });
            }
            SocketState::Open => {
                let Some(pending) = self.pending_connect.take() else {
                    return;
                };
                let now_ms = self.now_ms();
                match pending.kind {
                    PendingConnectKind::Login { url, config } => {
                        self.socket = Some(pending.socket);
                        self.client = Some(MetaserverClient::new(config, now_ms));
                        if let Err(err) = self.flush() {
                            self.close_socket();
                            self.client = None;
                            self.active = false;
                            self.pending_events
                                .push(MetaserverSessionEvent::TransportError {
                                    message: Text(
                                        format!("Metaserver send failed ({url}): {err}")
                                            .into_bytes(),
                                    ),
                                    fatal: false,
                                });
                        }
                    }
                    PendingConnectKind::Room { url, .. } => {
                        self.socket = Some(pending.socket);
                        if let Err(err) = self.flush() {
                            self.close_socket();
                            if let Some(client) = self.client.as_mut() {
                                let ev = client.connection_lost();
                                self.pending_events.push(MetaserverSessionEvent::Wire(ev));
                            }
                            self.client = None;
                            self.active = false;
                            self.pending_events
                                .push(MetaserverSessionEvent::TransportError {
                                    message: Text(
                                        format!("Room handshake failed ({url}): {err}")
                                            .into_bytes(),
                                    ),
                                    fatal: false,
                                });
                        }
                    }
                }
            }
        }
    }

    pub fn send_request(&mut self, request: MetaserverRequest) -> Option<MetaserverRequest> {
        let now_ms = self.now_ms();
        match request {
            MetaserverRequest::ConnectLogin { host, port, config } => {
                self.cancel_pending_connect();
                self.close_socket();
                self.client = None;
                let spec = super::web_bridge_spec_from_host_port(&host, port);
                let origin = crate::web::site_origin();
                let base = match super::normalize_web_bridge_base(&spec, origin.as_ref()) {
                    Ok(base) => base,
                    Err(msg) => {
                        self.bridge_base = None;
                        self.active = false;
                        self.pending_events
                            .push(MetaserverSessionEvent::TransportError {
                                message: Text(msg.into_bytes()),
                                fatal: false,
                            });
                        return None;
                    }
                };
                let url = format!("{base}/login");
                self.bridge_base = Some(base);
                match Socket::open(&url) {
                    Ok(socket) => {
                        tracing::info!("metaserver: connecting to {}", socket.url());
                        self.active = true;
                        self.pending_connect = Some(PendingConnect {
                            socket,
                            since: Instant::now(),
                            kind: PendingConnectKind::Login { url, config },
                        });
                    }
                    Err(err) => {
                        self.active = false;
                        self.pending_events
                            .push(MetaserverSessionEvent::TransportError {
                                message: Text(
                                    format!("Unable to connect to {url}: {err}").into_bytes(),
                                ),
                                fatal: false,
                            });
                    }
                }
            }
            MetaserverRequest::ConnectRoom(target) => {
                self.cancel_pending_connect();
                self.flush_best_effort();
                self.close_socket();
                let prepared = self
                    .client
                    .as_mut()
                    .and_then(|c| c.connect_room_target(target.clone(), now_ms));
                if prepared.is_none() {
                    self.client = None;
                    self.active = false;
                    self.pending_events
                        .push(MetaserverSessionEvent::TransportError {
                            message: Text(
                                b"Cannot enter room without an active login token.".to_vec(),
                            ),
                            fatal: false,
                        });
                    return None;
                }
                let origin = crate::web::site_origin();
                let fallback_spec =
                    super::web_bridge_spec_from_host_port(&target.host, target.port);
                let base_spec = self.bridge_base.as_deref().unwrap_or(&fallback_spec);
                let url =
                    match super::web_bridge_room_url(base_spec, origin.as_ref(), target.room_id) {
                        Ok(url) => url,
                        Err(msg) => {
                            self.client = None;
                            self.active = false;
                            self.pending_events
                                .push(MetaserverSessionEvent::TransportError {
                                    message: Text(msg.into_bytes()),
                                    fatal: false,
                                });
                            return None;
                        }
                    };
                match Socket::open(&url) {
                    Ok(socket) => {
                        tracing::info!("metaserver: connecting to room {}", socket.url());
                        self.active = true;
                        self.pending_connect = Some(PendingConnect {
                            socket,
                            since: Instant::now(),
                            kind: PendingConnectKind::Room {
                                url,
                                room_id: target.room_id,
                            },
                        });
                    }
                    Err(err) => {
                        self.client = None;
                        self.active = false;
                        self.pending_events
                            .push(MetaserverSessionEvent::TransportError {
                                message: Text(
                                    format!(
                                        "Unable to connect to room {} ({url}): {err}",
                                        target.room_id
                                    )
                                    .into_bytes(),
                                ),
                                fatal: false,
                            });
                    }
                }
            }
            MetaserverRequest::SendChangeRoom(room_id) => {
                if let Some(client) = self.client.as_mut() {
                    client.send_change_room(room_id, now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::Disconnect => {
                self.disconnect_inner();
            }
            MetaserverRequest::SendRoomChat(chat) => {
                if let Some(client) = self.client.as_mut() {
                    client.send_room_chat(&chat, now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::SendWhisper { target_id, chat } => {
                if let Some(client) = self.client.as_mut() {
                    client.send_whisper(target_id, &chat, now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::QueryBuddies => {
                if let Some(client) = self.client.as_mut() {
                    client.query_buddies(now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::QueryOrder => {
                if let Some(client) = self.client.as_mut() {
                    client.query_order(now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::UpdateBuddy { player_id, add } => {
                if let Some(client) = self.client.as_mut() {
                    client.update_buddy(player_id, add, now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::SearchPlayers(query) => {
                if let Some(client) = self.client.as_mut() {
                    client.search_players(&query.0, now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::QueryPlayerInfo(player_id) => {
                if let Some(client) = self.client.as_mut() {
                    client.query_player_info(player_id, now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::UpdatePlayerInfo {
                city,
                state,
                country,
                quote,
            } => {
                if let Some(client) = self.client.as_mut() {
                    client.update_player_info(&city.0, &state.0, &country.0, &quote.0, now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::SetInGame(in_game) => {
                if let Some(client) = self.client.as_mut() {
                    client.set_in_game(in_game, now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::SetPlayerMode(mode) => {
                if let Some(client) = self.client.as_mut() {
                    client.set_player_mode(mode, now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::RequestFullUpdate => {
                if let Some(client) = self.client.as_mut() {
                    client.request_full_update(now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::SyncGameAdd {
                port,
                order_index,
                blob,
            } => {
                if let Some(client) = self.client.as_mut() {
                    client.add_game(port, order_index, &blob, now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::SyncGameUpdate {
                port,
                order_index,
                blob,
            } => {
                if let Some(client) = self.client.as_mut() {
                    client.update_game(port, order_index, &blob, now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::SyncGameRemove => {
                if let Some(client) = self.client.as_mut() {
                    client.remove_game(now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::ResetScoring => {
                if let Some(client) = self.client.as_mut() {
                    client.reset_game_scoring(now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::SendGamePlayerList {
                game_id,
                player_ids,
            } => {
                if let Some(client) = self.client.as_mut() {
                    client.send_game_player_list(game_id, &player_ids, now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::SendGamePlayerTeams(teams) => {
                if let Some(client) = self.client.as_mut() {
                    client.send_game_player_teams(teams, now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::SendStartGame {
                time_limit_secs, ..
            } => {
                if let Some(client) = self.client.as_mut() {
                    client.send_start_game(time_limit_secs, now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::SendGameScore(score) => {
                if let Some(client) = self.client.as_mut() {
                    client.send_game_score(*score, now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::SetRecordingStream(enabled) => {
                if let Some(client) = self.client.as_mut() {
                    client.set_recording_stream_enabled(enabled);
                }
            }
            MetaserverRequest::SendRecordingHeader(bytes) => {
                if let Some(client) = self.client.as_mut() {
                    client.send_recording_header(&bytes, now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::SendRecordingCommand(bytes) => {
                if let Some(client) = self.client.as_mut() {
                    client.send_recording_command(&bytes, now_ms);
                    self.flush_best_effort();
                }
            }
            MetaserverRequest::SendRecordingEnd { final_tick } => {
                if let Some(client) = self.client.as_mut() {
                    client.send_recording_end(final_tick, now_ms);
                    self.flush_best_effort();
                }
            }
            other => return Some(other),
        }
        None
    }

    pub fn poll(&mut self) -> Vec<MetaserverSessionEvent> {
        self.poll_pending_connect();

        if self.socket.is_some() && self.client.is_some() {
            let mut socket_closed = false;
            let mut socket_err: Option<io::Error> = None;
            let mut protocol_disconnected = false;

            if let Err(err) = self.flush() {
                socket_err = Some(err);
            }

            if socket_err.is_none()
                && self.read_buf.len() < MAX_METASERVER_READ_BYTES_PER_POLL
                && let Some(socket) = self.socket.as_mut()
            {
                match socket.read(&mut self.read_buf) {
                    Ok(()) => {
                        if socket.state() == SocketState::Closed {
                            socket_closed = true;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                        socket_closed = true;
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    Err(e) => {
                        socket_err = Some(e);
                    }
                }
            }

            let now_ms = self.now_ms();
            if let Some(client) = self.client.as_mut() {
                let mut consumed = 0usize;
                let limit = self.read_buf.len().min(MAX_METASERVER_READ_BYTES_PER_POLL);
                while consumed < limit {
                    let end = (consumed + 4096).min(limit);
                    client.receive(&self.read_buf[consumed..end]);
                    consumed = end;
                    for ev in client.poll(now_ms) {
                        if matches!(ev, MetaserverEvent::Disconnected) {
                            self.active = false;
                        }
                        self.pending_events.push(MetaserverSessionEvent::Wire(ev));
                    }
                    if client.phase() == ClientPhase::Disconnected {
                        protocol_disconnected = true;
                        break;
                    }
                }
                if consumed > 0 {
                    self.read_buf.drain(..consumed);
                } else if !protocol_disconnected {
                    for ev in client.poll(now_ms) {
                        if matches!(ev, MetaserverEvent::Disconnected) {
                            self.active = false;
                        }
                        self.pending_events.push(MetaserverSessionEvent::Wire(ev));
                    }
                    if client.phase() == ClientPhase::Disconnected {
                        protocol_disconnected = true;
                    }
                }
            }

            if protocol_disconnected {
                self.close_socket();
                self.client = None;
                self.active = false;
            } else {
                if socket_err.is_none()
                    && !socket_closed
                    && let Err(err) = self.flush()
                {
                    socket_err = Some(err);
                }

                if let Some(err) = socket_err {
                    self.close_socket();
                    if let Some(client) = self.client.as_mut() {
                        let _ = client.connection_lost();
                    }
                    self.client = None;
                    self.active = false;
                    self.pending_events
                        .push(MetaserverSessionEvent::TransportError {
                            message: Text(
                                format!("Metaserver connection error: {err}").into_bytes(),
                            ),
                            fatal: false,
                        });
                } else if socket_closed && self.read_buf.is_empty() {
                    // Login servers close the login socket immediately after sending the room list;
                    // keep the client state alive so the upcoming ConnectRoom can use the token.
                    let waiting_for_room_connect = self.client.as_ref().is_some_and(|c| {
                        c.phase() == ClientPhase::LoginReady && c.room_token().is_some()
                    });
                    self.close_socket();
                    if !waiting_for_room_connect {
                        if let Some(client) = self.client.as_mut() {
                            let ev = client.connection_lost();
                            self.pending_events.push(MetaserverSessionEvent::Wire(ev));
                        }
                        self.client = None;
                        self.active = false;
                    }
                }
            }
        }

        std::mem::take(&mut self.pending_events)
    }
}

impl Drop for MetaserverConnection {
    fn drop(&mut self) {
        self.disconnect_inner();
    }
}
