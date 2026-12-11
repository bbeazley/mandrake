use std::io::{self, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use mandrake_net::endpoint::Endpoint;
use mandrake_net::game_description::GameDescription;
pub use mandrake_net::is_private_or_special_ip;
use mandrake_net::metaserver::client::{
    ClientPhase, LoginConfig, MetaserverClient, MetaserverEvent,
};
use mandrake_net::metaserver::wire::{
    GameListEntry, GamePlayerTeams, GameScorePacket, HostProxyConnect, MetaserverGameBlob,
    MetaserverPlayerData, message_code, player_mode, verb,
};
use mandrake_net::player_data::until_nul;
use mandrake_net::transport::{CONNECT_TIMEOUT, Connection};
use mandrake_rec::CommandPacket;
use mandrake_rec::header::MonsterInitializer;
use mandrake_rec::writer::NewGameData;
use mandrake_session::metaserver_scoring::{
    GameScoreSnapshot, ScorePlayerSnapshot, ScoreTeamRankingSnapshot, build_game_player_teams,
    build_game_score_packet,
};
pub use mandrake_session::metaserver_scoring::{
    MetaserverRecordingStream, RECORDING_COMMAND_CHUNK_SIZE, RECORDING_HEADER_CHUNK_SIZE,
    player_records_from_new_game,
};
use mandrake_sim::Simulation;
use tracing::{debug, info, warn};

use crate::config::MetaserverHostConfig;

pub const INITIAL_RECONNECT_BACKOFF: Duration = Duration::from_secs(2);
pub const MAX_RECONNECT_BACKOFF: Duration = Duration::from_secs(60);
pub const MAX_PENDING_PROXY_DIALS: usize = 8;

const METASERVER_DIAL_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_PROXY_DIAL_ADDRS: usize = 4;
const MAX_METASERVER_READ_BYTES_PER_POLL: usize = 128 * 1024;
const RECORDING_STREAM_ROOM_MASK: u16 = 3;
const GAME_FLAG_IN_PROGRESS: u16 = 0x0001;
const GAME_FLAG_CLOSED: u16 = 0x0004;

pub fn proxy_target_allowed(ip: IpAddr, allow_private: bool) -> bool {
    allow_private || !is_private_or_special_ip(ip)
}

pub fn build_hosted_game_blob(
    description: &GameDescription,
    room_id: i16,
    locked: bool,
    in_progress: bool,
) -> MetaserverGameBlob {
    let mut blob = MetaserverGameBlob::from_game_description(description, room_id);
    if locked {
        blob.flags |= GAME_FLAG_CLOSED;
    } else {
        blob.flags &= !GAME_FLAG_CLOSED;
    }
    if in_progress {
        blob.flags |= GAME_FLAG_IN_PROGRESS;
    } else {
        blob.flags &= !GAME_FLAG_IN_PROGRESS;
    }
    blob
}

pub fn game_player_teams_from_sim(
    game_id: u32,
    sim: &Simulation,
    game: Option<&NewGameData>,
) -> GamePlayerTeams {
    let players: Vec<ScorePlayerSnapshot> = sim
        .engine
        .players
        .players
        .iter()
        .enumerate()
        .map(|(idx, pl)| {
            let team_index = if pl.field_0b >= 0 {
                i16::from(pl.field_0b)
            } else {
                i16::from(pl.team)
            };
            ScorePlayerSnapshot {
                sim_index: idx,
                net_id: pl.id,
                team_index,
                is_observer: pl.field_09 != 0,
                dropped: pl.flags & 4 != 0,
                ..ScorePlayerSnapshot::default()
            }
        })
        .collect();
    build_game_player_teams(game_id, &players, game)
}

pub fn game_score_from_sim(
    game_id: u32,
    sim: &Simulation,
    game: Option<&NewGameData>,
    host_user_id: u32,
) -> GameScorePacket {
    let mut snapshot = GameScoreSnapshot {
        game_type: sim.engine.game_type,
        game_options: sim.engine.game_options,
        elapsed_time: sim.current_tick as i32,
        has_statistics: false,
        team_rankings: Vec::new(),
        players: Vec::new(),
    };
    if let Some(view) = sim.statistics() {
        snapshot.has_statistics = true;
        snapshot.team_rankings = view
            .statistics
            .team_rankings
            .iter()
            .map(|tr| {
                let eliminated = usize::try_from(tr.team)
                    .ok()
                    .and_then(|team_idx| view.players.teams.get(team_idx))
                    .is_some_and(|t| t.flags & 1 != 0);
                ScoreTeamRankingSnapshot {
                    team: tr.team,
                    rank: tr.rank,
                    score: tr.score,
                    eliminated,
                }
            })
            .collect();
        snapshot.players = view
            .players
            .players
            .iter()
            .enumerate()
            .map(|(idx, pl)| {
                let ranking = view
                    .statistics
                    .player_rankings
                    .iter()
                    .find(|r| r.player == idx as i16)
                    .copied()
                    .unwrap_or_default();
                let team_index = if pl.field_0b >= 0 {
                    i16::from(pl.field_0b)
                } else {
                    i16::from(pl.team)
                };
                ScorePlayerSnapshot {
                    sim_index: idx,
                    net_id: pl.id,
                    team_index,
                    is_observer: pl.field_09 != 0,
                    dropped: pl.flags & 4 != 0,
                    units_killed: ranking.kills,
                    units_lost: ranking.losses,
                    damage_given: ranking.damage_dealt,
                    damage_taken: ranking.damage_taken,
                }
            })
            .collect();
    }
    build_game_score_packet(game_id, &snapshot, game, host_user_id)
}

struct ActiveDialGuard(Arc<AtomicUsize>);

impl ActiveDialGuard {
    fn try_acquire(counter: &Arc<AtomicUsize>, max: usize) -> Option<Self> {
        counter
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < max).then_some(n + 1)
            })
            .ok()
            .map(|_| Self(counter.clone()))
    }
}

impl Drop for ActiveDialGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

struct ActiveGame {
    port: u16,
    description: GameDescription,
    locked: bool,
    in_progress: bool,
    game_id: u32,
    player_metaserver_ids: Vec<u32>,
    player_teams: Option<GamePlayerTeams>,
    score_sent: bool,
}

struct PendingProxyDial {
    target: String,
    rx: mpsc::Receiver<io::Result<Connection>>,
    deadline: Instant,
}

enum ConnState {
    Idle {
        next_attempt: Instant,
        in_backoff: bool,
    },
    ConnectingLogin {
        rx: mpsc::Receiver<io::Result<TcpStream>>,
        deadline: Instant,
    },
    ConnectingRoom {
        rx: mpsc::Receiver<io::Result<TcpStream>>,
        deadline: Instant,
        client: Box<MetaserverClient>,
        room_flags: u16,
    },
    Connected {
        stream: TcpStream,
        client: Box<MetaserverClient>,
        room_flags: u16,
    },
}

pub struct DedicatedMetaserver {
    config: MetaserverHostConfig,
    server_name: String,
    epoch: Instant,
    initial_backoff: Duration,
    max_backoff: Duration,
    current_backoff: Duration,
    conn: ConnState,
    user_id: Option<u32>,
    room_flags: u16,
    active_game: Option<ActiveGame>,
    recording_stream: MetaserverRecordingStream,
    pending_proxy_dials: Vec<PendingProxyDial>,
    active_proxy_dials: Arc<AtomicUsize>,
}

impl DedicatedMetaserver {
    pub fn new(config: MetaserverHostConfig, server_name: &str) -> Self {
        let mut this = Self {
            config,
            server_name: server_name.to_owned(),
            epoch: Instant::now(),
            initial_backoff: INITIAL_RECONNECT_BACKOFF,
            max_backoff: MAX_RECONNECT_BACKOFF,
            current_backoff: INITIAL_RECONNECT_BACKOFF,
            conn: ConnState::Idle {
                next_attempt: Instant::now(),
                in_backoff: false,
            },
            user_id: None,
            room_flags: 0,
            active_game: None,
            recording_stream: MetaserverRecordingStream::new(),
            pending_proxy_dials: Vec::new(),
            active_proxy_dials: Arc::new(AtomicUsize::new(0)),
        };
        this.begin_login_connect();
        this
    }

    pub fn active_proxy_dial_count(&self) -> usize {
        self.active_proxy_dials.load(Ordering::Acquire)
    }

    pub fn set_reconnect_backoff(&mut self, initial: Duration, max: Duration) {
        self.initial_backoff = initial;
        self.max_backoff = max.max(initial);
        self.current_backoff = self.initial_backoff;
    }

    pub fn user_id(&self) -> Option<u32> {
        self.user_id
    }

    pub fn game_id(&self) -> Option<u32> {
        self.active_game
            .as_ref()
            .map(|g| g.game_id)
            .filter(|&id| id != 0)
    }

    pub fn is_in_room(&self) -> bool {
        matches!(
            &self.conn,
            ConnState::Connected { client, .. } if matches!(client.phase(), ClientPhase::InRoom { .. })
        )
    }

    pub fn in_backoff(&self) -> bool {
        matches!(
            self.conn,
            ConnState::Idle {
                in_backoff: true,
                ..
            }
        )
    }

    pub fn advertised_port(&self, bound_port: u16) -> u16 {
        self.config.advertised_port.unwrap_or(bound_port)
    }

    pub fn wait_initial_login(&mut self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while !self.is_in_room() && !self.in_backoff() && Instant::now() < deadline {
            self.poll(None, false);
            if self.is_in_room() || self.in_backoff() {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn on_lobby_open(&mut self, port: u16, description: GameDescription, locked: bool) {
        self.pending_proxy_dials.clear();
        self.recording_stream.set_active(false);
        self.active_game = Some(ActiveGame {
            port,
            description,
            locked,
            in_progress: false,
            game_id: 0,
            player_metaserver_ids: Vec::new(),
            player_teams: None,
            score_sent: false,
        });
        let now_ms = self.now_ms();
        let room_id = self.config.room_id;
        let failed = match (&mut self.conn, &self.active_game) {
            (ConnState::Connected { stream, client, .. }, Some(active))
                if matches!(client.phase(), ClientPhase::InRoom { .. }) =>
            {
                let blob =
                    build_hosted_game_blob(&active.description, room_id, active.locked, false);
                client.set_in_game(true, now_ms);
                client.add_game(active.port, 0, &blob, now_ms);
                flush_stream(stream, client).err()
            }
            _ => None,
        };
        if let Some(err) = failed {
            self.schedule_reconnect(&format!("write error advertising lobby: {err}"));
        }
    }

    pub fn update_game(&mut self, description: GameDescription, locked: bool) {
        let Some(active) = self.active_game.as_mut() else {
            return;
        };
        active.description = description;
        active.locked = locked;
        if locked {
            self.pending_proxy_dials.clear();
        }
        let now_ms = self.now_ms();
        let room_id = self.config.room_id;
        let failed = match (&mut self.conn, &self.active_game) {
            (ConnState::Connected { stream, client, .. }, Some(active))
                if matches!(client.phase(), ClientPhase::InRoom { .. }) =>
            {
                let blob = build_hosted_game_blob(
                    &active.description,
                    room_id,
                    active.locked,
                    active.in_progress,
                );
                if client.is_hosting_game() {
                    client.update_game(active.port, 0, &blob, now_ms);
                } else {
                    client.add_game(active.port, 0, &blob, now_ms);
                }
                flush_stream(stream, client).err()
            }
            _ => None,
        };
        if let Some(err) = failed {
            self.schedule_reconnect(&format!("write error updating game: {err}"));
        }
    }

    pub fn on_game_start(
        &mut self,
        description: GameDescription,
        locked: bool,
        player_metaserver_ids: Vec<u32>,
    ) {
        self.pending_proxy_dials.clear();
        let Some(active) = self.active_game.as_mut() else {
            return;
        };
        active.description = description;
        active.locked = locked;
        active.in_progress = true;
        active.player_metaserver_ids = player_metaserver_ids;
        active.player_teams = None;
        active.score_sent = false;

        let now_ms = self.now_ms();
        let room_id = self.config.room_id;
        let stream_allowed =
            (self.room_flags & RECORDING_STREAM_ROOM_MASK) == RECORDING_STREAM_ROOM_MASK;
        self.recording_stream
            .set_active(stream_allowed && self.is_in_room());

        let failed = match (&mut self.conn, &self.active_game) {
            (ConnState::Connected { stream, client, .. }, Some(active))
                if matches!(client.phase(), ClientPhase::InRoom { .. }) =>
            {
                let blob =
                    build_hosted_game_blob(&active.description, room_id, active.locked, true);
                if client.is_hosting_game() {
                    client.update_game(active.port, 0, &blob, now_ms);
                } else {
                    client.add_game(active.port, 0, &blob, now_ms);
                }
                client.set_player_mode(player_mode::DEAF, now_ms);
                client.reset_game_scoring(now_ms);
                client.send_game_player_list(active.game_id, &active.player_metaserver_ids, now_ms);
                client.send_start_game(active.game_id, now_ms);
                client.set_recording_stream_enabled(stream_allowed);
                flush_stream(stream, client).err()
            }
            _ => None,
        };
        if let Some(err) = failed {
            self.schedule_reconnect(&format!("write error starting game: {err}"));
        }
    }

    pub fn on_sim_loaded(
        &mut self,
        sim: &Simulation,
        game: &NewGameData,
        initializers: &[MonsterInitializer],
        recording_name: &[u8],
    ) {
        let Some(active) = self.active_game.as_mut() else {
            return;
        };
        let teams = game_player_teams_from_sim(active.game_id, sim, Some(game));
        active.player_teams = Some(teams.clone());
        let header_chunks = if self.recording_stream.is_active() {
            self.recording_stream
                .build_header_chunks(game, initializers, recording_name)
        } else {
            Vec::new()
        };
        let now_ms = self.now_ms();
        let failed = match &mut self.conn {
            ConnState::Connected { stream, client, .. }
                if matches!(client.phase(), ClientPhase::InRoom { .. }) =>
            {
                client.send_game_player_teams(teams, now_ms);
                for chunk in &header_chunks {
                    client.send_recording_header(chunk, now_ms);
                }
                flush_stream(stream, client).err()
            }
            _ => None,
        };
        if let Some(err) = failed {
            self.schedule_reconnect(&format!(
                "write error sending teams/recording header: {err}"
            ));
        }
    }

    pub fn on_sim_commands(&mut self, commands: &[CommandPacket]) {
        if !self.recording_stream.is_active() {
            return;
        }
        let chunks = self.recording_stream.drain_command_chunks(commands);
        if chunks.is_empty() {
            return;
        }
        let now_ms = self.now_ms();
        let failed = match &mut self.conn {
            ConnState::Connected { stream, client, .. }
                if matches!(client.phase(), ClientPhase::InRoom { .. }) =>
            {
                for chunk in &chunks {
                    client.send_recording_command(chunk, now_ms);
                }
                flush_stream(stream, client).err()
            }
            _ => None,
        };
        if let Some(err) = failed {
            self.schedule_reconnect(&format!("write error streaming recording commands: {err}"));
        }
    }

    pub fn on_game_end(&mut self, sim: &Simulation, game: &NewGameData, final_tick: u32) {
        let Some(active) = self.active_game.as_mut() else {
            return;
        };
        if active.score_sent {
            return;
        }
        active.score_sent = true;
        let score = game_score_from_sim(active.game_id, sim, Some(game), self.user_id.unwrap_or(0));
        let (final_chunks, ended_tick) = if self.recording_stream.is_active() {
            let cmds = sim.recorded_commands.as_deref().unwrap_or_default();
            self.recording_stream.finish(cmds, final_tick)
        } else {
            (Vec::new(), None)
        };
        let now_ms = self.now_ms();
        let failed = match &mut self.conn {
            ConnState::Connected { stream, client, .. }
                if matches!(client.phase(), ClientPhase::InRoom { .. }) =>
            {
                client.send_game_score(score, now_ms);
                for chunk in &final_chunks {
                    client.send_recording_command(chunk, now_ms);
                }
                if let Some(tick) = ended_tick {
                    client.send_recording_end(tick, now_ms);
                    client.set_recording_stream_enabled(false);
                }
                flush_stream(stream, client).err()
            }
            _ => None,
        };
        if let Some(err) = failed {
            self.schedule_reconnect(&format!("write error sending game score: {err}"));
        }
    }

    pub fn on_return_to_lobby(&mut self, description: GameDescription, locked: bool) {
        self.recording_stream.set_active(false);
        let Some(active) = self.active_game.as_mut() else {
            return;
        };
        active.description = description;
        active.locked = locked;
        active.in_progress = false;
        active.player_metaserver_ids.clear();
        active.player_teams = None;
        active.score_sent = false;

        let now_ms = self.now_ms();
        let room_id = self.config.room_id;
        let failed = match (&mut self.conn, &self.active_game) {
            (ConnState::Connected { stream, client, .. }, Some(active))
                if matches!(client.phase(), ClientPhase::InRoom { .. }) =>
            {
                client.set_recording_stream_enabled(false);
                client.set_player_mode(player_mode::NORMAL, now_ms);
                let blob =
                    build_hosted_game_blob(&active.description, room_id, active.locked, false);
                if client.is_hosting_game() {
                    client.update_game(active.port, 0, &blob, now_ms);
                } else {
                    client.add_game(active.port, 0, &blob, now_ms);
                }
                flush_stream(stream, client).err()
            }
            _ => None,
        };
        if let Some(err) = failed {
            self.schedule_reconnect(&format!("write error returning to lobby: {err}"));
        }
    }

    pub fn on_lobby_close(&mut self) {
        self.active_game = None;
        self.pending_proxy_dials.clear();
        self.recording_stream.set_active(false);
        let now_ms = self.now_ms();
        let failed = match &mut self.conn {
            ConnState::Connected { stream, client, .. }
                if matches!(client.phase(), ClientPhase::InRoom { .. }) =>
            {
                client.set_recording_stream_enabled(false);
                client.remove_game(now_ms);
                client.set_player_mode(player_mode::NORMAL, now_ms);
                client.set_in_game(false, now_ms);
                flush_stream(stream, client).err()
            }
            _ => None,
        };
        if let Some(err) = failed {
            self.schedule_reconnect(&format!("write error closing lobby: {err}"));
        }
    }

    pub fn poll(&mut self, mut endpoint: Option<&mut Endpoint>, lobby_accepting: bool) {
        self.poll_proxy_dials(endpoint.as_deref_mut(), lobby_accepting);
        let can_accept_proxy = lobby_accepting && endpoint.is_some();

        let now = Instant::now();
        match &mut self.conn {
            ConnState::Idle { next_attempt, .. } => {
                if now >= *next_attempt {
                    self.begin_login_connect();
                }
            }
            ConnState::ConnectingLogin { rx, deadline } => match rx.try_recv() {
                Ok(Ok(stream)) => {
                    if let Err(err) = configure_stream(&stream) {
                        self.schedule_reconnect(&format!("configure login socket failed: {err}"));
                        return;
                    }
                    let cfg = self.login_config();
                    let now_ms = self.now_ms();
                    let mut client = Box::new(MetaserverClient::new(cfg, now_ms));
                    let mut stream = stream;
                    if let Err(err) = flush_stream(&mut stream, &mut client) {
                        self.schedule_reconnect(&format!("initial login write failed: {err}"));
                        return;
                    }
                    self.conn = ConnState::Connected {
                        stream,
                        client,
                        room_flags: 0,
                    };
                }
                Ok(Err(err)) => {
                    self.schedule_reconnect(&format!("login connect failed: {err}"));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.schedule_reconnect("login dial worker aborted");
                }
                Err(mpsc::TryRecvError::Empty) if now >= *deadline => {
                    self.schedule_reconnect("login connect timed out");
                }
                Err(mpsc::TryRecvError::Empty) => {}
            },
            ConnState::ConnectingRoom { rx, deadline, .. } => match rx.try_recv() {
                Ok(Ok(stream)) => {
                    if let Err(err) = configure_stream(&stream) {
                        self.schedule_reconnect(&format!("configure room socket failed: {err}"));
                        return;
                    }
                    let ConnState::ConnectingRoom {
                        mut client,
                        room_flags,
                        ..
                    } = std::mem::replace(
                        &mut self.conn,
                        ConnState::Idle {
                            next_attempt: Instant::now(),
                            in_backoff: false,
                        },
                    )
                    else {
                        return;
                    };
                    let mut stream = stream;
                    if let Err(err) = flush_stream(&mut stream, &mut client) {
                        self.schedule_reconnect(&format!("initial room write failed: {err}"));
                        return;
                    }
                    self.conn = ConnState::Connected {
                        stream,
                        client,
                        room_flags,
                    };
                }
                Ok(Err(err)) => {
                    self.schedule_reconnect(&format!("room connect failed: {err}"));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.schedule_reconnect("room dial worker aborted");
                }
                Err(mpsc::TryRecvError::Empty) if now >= *deadline => {
                    self.schedule_reconnect("room connect timed out");
                }
                Err(mpsc::TryRecvError::Empty) => {}
            },
            ConnState::Connected { .. } => {
                self.poll_connected(can_accept_proxy);
            }
        }
    }

    fn poll_connected(&mut self, can_accept_proxy: bool) {
        let now_ms = self.now_ms();
        let (events, read_err, eof, phase_after, room_flags) = {
            let ConnState::Connected {
                stream,
                client,
                room_flags,
            } = &mut self.conn
            else {
                return;
            };
            let mut buf = [0u8; 8192];
            let mut total_read = 0usize;
            let mut eof = false;
            let mut read_err = None;
            while total_read < MAX_METASERVER_READ_BYTES_PER_POLL {
                let cap = (MAX_METASERVER_READ_BYTES_PER_POLL - total_read).min(buf.len());
                match stream.read(&mut buf[..cap]) {
                    Ok(0) => {
                        eof = true;
                        break;
                    }
                    Ok(n) => {
                        total_read += n;
                        client.receive(&buf[..n]);
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        read_err = Some(e);
                        break;
                    }
                }
            }
            let events = client.poll(now_ms);
            (events, read_err, eof, client.phase(), *room_flags)
        };

        let mut transition_to_room: Option<(String, u16, u16)> = None;
        let mut disconnect_reason: Option<String> = None;

        for event in events {
            match event {
                MetaserverEvent::LoggedIn { user_id, .. } => {
                    self.user_id = Some(user_id);
                    info!("metaserver: logged in as user {user_id}");
                }
                MetaserverEvent::RoomList(_) => {
                    if phase_after == ClientPhase::LoginReady {
                        let ConnState::Connected { client, .. } = &mut self.conn else {
                            break;
                        };
                        if let Some(target) = client.connect_room(self.config.room_id, now_ms) {
                            transition_to_room =
                                Some((target.host, target.port, target.room_flags));
                        } else {
                            disconnect_reason = Some(format!(
                                "room {} not found in metaserver room list",
                                self.config.room_id
                            ));
                        }
                        break;
                    }
                }
                MetaserverEvent::RoomEntered {
                    room_id, user_id, ..
                } => {
                    self.user_id = Some(user_id);
                    self.room_flags = room_flags;
                    self.current_backoff = self.initial_backoff;
                    info!("metaserver: entered room {room_id} as user {user_id}");
                    self.restore_active_game_in_room(room_id, now_ms);
                }
                MetaserverEvent::GameList(entries) => {
                    self.update_game_id_from_list(&entries);
                }
                MetaserverEvent::HostProxyConnect(proxy) => {
                    self.handle_proxy_connect(proxy, can_accept_proxy);
                }
                MetaserverEvent::ServerMessage { code, text } => {
                    let msg = String::from_utf8_lossy(until_nul(&text));
                    if code != message_code::ROOM_LOGIN_OK
                        && matches!(
                            phase_after,
                            ClientPhase::LoginAuthWait | ClientPhase::RoomLoginWait { .. }
                        )
                    {
                        disconnect_reason =
                            Some(format!("metaserver rejected login (code {code}): {msg}"));
                        break;
                    }
                    debug!("metaserver: server message {code}: {msg}");
                }
                MetaserverEvent::ProtocolError(err) => {
                    warn!("metaserver: protocol error: {err}");
                }
                MetaserverEvent::Disconnected => {
                    disconnect_reason = Some("metaserver client disconnected".to_owned());
                    break;
                }
                _ => {}
            }
        }

        if let Some((host, port, next_room_flags)) = transition_to_room {
            let ConnState::Connected { stream, client, .. } = std::mem::replace(
                &mut self.conn,
                ConnState::Idle {
                    next_attempt: Instant::now(),
                    in_backoff: false,
                },
            ) else {
                return;
            };
            let _ = stream.shutdown(Shutdown::Both);
            let rx = spawn_tcp_dial(host, port, METASERVER_DIAL_TIMEOUT);
            self.conn = ConnState::ConnectingRoom {
                rx,
                deadline: Instant::now() + METASERVER_DIAL_TIMEOUT + Duration::from_secs(1),
                client,
                room_flags: next_room_flags,
            };
            return;
        }

        if let Some(reason) = disconnect_reason {
            self.schedule_reconnect(&reason);
            return;
        }

        if let ConnState::Connected { stream, client, .. } = &mut self.conn
            && let Err(err) = flush_stream(stream, client)
        {
            self.schedule_reconnect(&format!("metaserver write error: {err}"));
            return;
        }

        if let Some(err) = read_err {
            self.schedule_reconnect(&format!("metaserver read error: {err}"));
        } else if eof {
            if let ConnState::Connected { client, .. } = &mut self.conn {
                let _ = client.connection_lost();
            }
            self.schedule_reconnect("metaserver connection closed");
        }
    }

    fn restore_active_game_in_room(&mut self, room_id: i16, now_ms: u64) {
        let ConnState::Connected { client, .. } = &mut self.conn else {
            return;
        };
        let Some(active) = self.active_game.as_mut() else {
            return;
        };
        active.game_id = 0;
        let blob = build_hosted_game_blob(
            &active.description,
            room_id,
            active.locked,
            active.in_progress,
        );
        client.set_in_game(true, now_ms);
        client.add_game(active.port, 0, &blob, now_ms);
        if active.in_progress {
            client.set_player_mode(player_mode::DEAF, now_ms);
            client.reset_game_scoring(now_ms);
            client.send_game_player_list(0, &active.player_metaserver_ids, now_ms);
            if let Some(mut teams) = active.player_teams.clone() {
                teams.game_id = 0;
                client.send_game_player_teams(teams, now_ms);
            }
            client.send_start_game(0, now_ms);
        }
    }

    fn update_game_id_from_list(&mut self, entries: &[GameListEntry]) {
        let Some(active) = self.active_game.as_mut() else {
            return;
        };
        for entry in entries {
            match u16::from(entry.aux.verb) {
                verb::ADD | verb::CHANGE => {
                    if active.game_id != 0 || entry.aux.port != active.port {
                        continue;
                    }
                    let Ok(blob) = entry.game_blob() else {
                        continue;
                    };
                    if blob.game_name == active.description.game_name {
                        active.game_id = entry.aux.game_id;
                        debug!(
                            "metaserver: learned own game_id {} for \"{}\"",
                            active.game_id,
                            String::from_utf8_lossy(&active.description.game_name)
                        );
                    }
                }
                verb::DELETE if active.game_id == entry.aux.game_id => {
                    active.game_id = 0;
                }
                _ => {}
            }
        }
    }

    fn handle_proxy_connect(&mut self, proxy: HostProxyConnect, can_accept_proxy: bool) {
        let raw_host = String::from_utf8_lossy(until_nul(&proxy.host))
            .trim()
            .to_owned();
        let host = raw_host
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(&raw_host)
            .to_owned();
        if !can_accept_proxy {
            debug!(
                "metaserver: ignoring 0x0016 reverse-connect to {}:{} (lobby not accepting)",
                host, proxy.port
            );
            return;
        }
        if host.is_empty() || proxy.port == 0 {
            warn!(
                "metaserver: ignoring malformed 0x0016 reverse-connect ({host:?}:{})",
                proxy.port
            );
            return;
        }
        if let Ok(ip) = host.parse::<IpAddr>()
            && !proxy_target_allowed(ip, self.config.allow_private_proxy_connect)
        {
            warn!(
                "metaserver: blocked 0x0016 reverse-connect to private/special address {ip}:{}",
                proxy.port
            );
            return;
        }
        let Some(dial_guard) =
            ActiveDialGuard::try_acquire(&self.active_proxy_dials, MAX_PENDING_PROXY_DIALS)
        else {
            warn!(
                "metaserver: ignoring 0x0016 reverse-connect to {}:{}: max {} live dials reached",
                host, proxy.port, MAX_PENDING_PROXY_DIALS
            );
            return;
        };
        let target = format!("{host}:{}", proxy.port);
        let allow_private = self.config.allow_private_proxy_connect;
        let port = proxy.port;
        let (tx, rx) = mpsc::channel();
        let dial_host = host;
        if let Err(err) = thread::Builder::new()
            .name("m2-srv-proxy-dial".to_owned())
            .spawn(move || {
                let _guard = dial_guard;
                let res = dial_proxy_peer(&dial_host, port, allow_private);
                let _ = tx.send(res);
            })
        {
            warn!("metaserver: failed to spawn reverse-connect dial thread for {target}: {err}");
            return;
        }
        self.pending_proxy_dials.push(PendingProxyDial {
            target,
            rx,
            deadline: Instant::now() + CONNECT_TIMEOUT + Duration::from_secs(1),
        });
    }

    fn poll_proxy_dials(&mut self, endpoint: Option<&mut Endpoint>, lobby_accepting: bool) {
        if !lobby_accepting || endpoint.is_none() {
            self.pending_proxy_dials.clear();
            return;
        }
        if self.pending_proxy_dials.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut still_pending = Vec::new();
        let mut ready = Vec::new();
        for dial in self.pending_proxy_dials.drain(..) {
            match dial.rx.try_recv() {
                Ok(Ok(conn)) => ready.push((dial.target, conn)),
                Ok(Err(err)) => {
                    warn!(
                        "metaserver: reverse-connect to {} failed: {err}",
                        dial.target
                    );
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    warn!(
                        "metaserver: reverse-connect dial worker for {} exited early",
                        dial.target
                    );
                }
                Err(mpsc::TryRecvError::Empty) if now >= dial.deadline => {
                    warn!("metaserver: reverse-connect to {} timed out", dial.target);
                }
                Err(mpsc::TryRecvError::Empty) => still_pending.push(dial),
            }
        }
        self.pending_proxy_dials = still_pending;
        if let Some(ep) = endpoint {
            for (target, conn) in ready {
                if let Some(id) = ep.accept_outbound_peer(conn) {
                    info!("metaserver: accepted reverse-connect peer {target} as id {id}");
                } else {
                    warn!("metaserver: host rejected reverse-connect peer {target}");
                }
            }
        }
    }

    fn begin_login_connect(&mut self) {
        let host = self.config.host.clone();
        let port = self.config.port;
        let rx = spawn_tcp_dial(host, port, METASERVER_DIAL_TIMEOUT);
        self.conn = ConnState::ConnectingLogin {
            rx,
            deadline: Instant::now() + METASERVER_DIAL_TIMEOUT + Duration::from_secs(1),
        };
    }

    fn schedule_reconnect(&mut self, reason: &str) {
        let prev = std::mem::replace(
            &mut self.conn,
            ConnState::Idle {
                next_attempt: Instant::now() + self.current_backoff,
                in_backoff: true,
            },
        );
        if let ConnState::Connected { stream, .. } = prev {
            let _ = stream.shutdown(Shutdown::Both);
        }
        if let Some(active) = self.active_game.as_mut() {
            active.game_id = 0;
        }
        self.recording_stream.set_active(false);
        let delay = self.current_backoff;
        self.current_backoff = next_backoff(self.current_backoff, self.max_backoff);
        warn!(
            "metaserver: {reason}; reconnecting in {} ms",
            delay.as_millis()
        );
    }

    fn login_config(&self) -> LoginConfig {
        let guest = self.config.login.trim().is_empty();
        let login_bytes = if guest {
            if self.server_name.is_empty() {
                b"Guest".to_vec()
            } else {
                self.server_name.as_bytes().to_vec()
            }
        } else {
            self.config.login.as_bytes().to_vec()
        };
        let display_name = if self.server_name.is_empty() {
            login_bytes.clone()
        } else {
            self.server_name.as_bytes().to_vec()
        };
        let player_data = MetaserverPlayerData {
            in_game: u16::from(self.active_game.is_some()),
            name: display_name.clone(),
            team_name: display_name,
            ..MetaserverPlayerData::default()
        };
        LoginConfig {
            game_kind: mandrake_net::game_kind::GameKind::Myth2,
            login_host: self.config.host.clone(),
            login_port: self.config.port,
            login: login_bytes,
            password: if guest {
                Vec::new()
            } else {
                self.config.password.as_bytes().to_vec()
            },
            guest,
            update_appearance: false,
            player_data,
            language: 0,
        }
    }

    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }
}

impl Drop for DedicatedMetaserver {
    fn drop(&mut self) {
        if self.active_game.is_some() {
            self.on_lobby_close();
        }
        let now_ms = self.now_ms();
        if let ConnState::Connected { stream, client, .. } = &mut self.conn {
            client.logout(now_ms);
            let _ = flush_stream(stream, client);
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

pub fn next_backoff(current: Duration, max: Duration) -> Duration {
    current.saturating_mul(2).min(max)
}

fn configure_stream(stream: &TcpStream) -> io::Result<()> {
    stream.set_nodelay(true)?;
    stream.set_nonblocking(true)?;
    Ok(())
}

fn flush_stream(stream: &mut TcpStream, client: &mut MetaserverClient) -> io::Result<()> {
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

fn spawn_tcp_dial(
    host: String,
    port: u16,
    timeout: Duration,
) -> mpsc::Receiver<io::Result<TcpStream>> {
    let (tx, rx) = mpsc::channel();
    let _ = thread::Builder::new()
        .name("m2-srv-meta-dial".to_owned())
        .spawn(move || {
            let res = connect_tcp(&host, port, timeout);
            let _ = tx.send(res);
        });
    rx
}

fn connect_tcp_addrs(addrs: &[SocketAddr], timeout: Duration) -> io::Result<TcpStream> {
    if addrs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            "no addresses resolved",
        ));
    }
    let deadline = Instant::now() + timeout;
    let mut last_err = None;
    for addr in addrs {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(last_err.unwrap_or_else(|| {
                io::Error::new(io::ErrorKind::TimedOut, "connection timed out")
            }));
        }
        match TcpStream::connect_timeout(addr, remaining) {
            Ok(stream) => return Ok(stream),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::other("connection failed")))
}

fn connect_tcp(host: &str, port: u16, timeout: Duration) -> io::Result<TcpStream> {
    let addrs: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
    if addrs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            format!("no addresses resolved for {host}:{port}"),
        ));
    }
    connect_tcp_addrs(&addrs, timeout)
}

fn dial_proxy_peer(host: &str, port: u16, allow_private: bool) -> io::Result<Connection> {
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()?
        .take(MAX_PROXY_DIAL_ADDRS)
        .collect();
    if addrs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            format!("no addresses resolved for {host}:{port}"),
        ));
    }
    let mut last_err = None;
    let mut blocked_any = false;
    for addr in addrs {
        if !proxy_target_allowed(addr.ip(), allow_private) {
            blocked_any = true;
            continue;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            last_err = Some(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("reverse-connect to {host}:{port} timed out"),
            ));
            break;
        }
        match Connection::connect_outbound_host_peer(addr, remaining) {
            Ok(conn) => return Ok(conn),
            Err(err) => last_err = Some(err),
        }
    }
    if let Some(err) = last_err {
        Err(err)
    } else if blocked_any {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("blocked reverse-connect to private/special address for {host}:{port}"),
        ))
    } else {
        Err(io::Error::other("reverse-connect failed"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn ssrf_guard_blocks_private_loopback_link_local_and_mapped_v6() {
        let blocked = [
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(172, 16, 5, 4)),
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)),
            IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
            IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(224, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::BROADCAST),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            IpAddr::V6("fe80::1".parse().unwrap()),
            IpAddr::V6("fc00::1".parse().unwrap()),
            IpAddr::V6("fec0::1".parse().unwrap()),
            IpAddr::V6("2001:db8::1".parse().unwrap()),
            IpAddr::V6("2001::1".parse().unwrap()),
            IpAddr::V6("::ffff:127.0.0.1".parse().unwrap()),
            IpAddr::V6("::ffff:10.0.0.1".parse().unwrap()),
            IpAddr::V6("::ffff:93.184.216.34".parse().unwrap()),
            IpAddr::V6("::ffff:0:10.0.0.1".parse().unwrap()),
            IpAddr::V6("::127.0.0.1".parse().unwrap()),
            IpAddr::V6("64:ff9b::127.0.0.1".parse().unwrap()),
            IpAddr::V6("64:ff9b:1::10.0.0.1".parse().unwrap()),
            IpAddr::V6("2002:7f00:0001::1".parse().unwrap()),
        ];
        for ip in blocked {
            assert!(
                !proxy_target_allowed(ip, false),
                "expected {ip} to be blocked when allow_private=false"
            );
            assert!(
                proxy_target_allowed(ip, true),
                "expected {ip} to be allowed when allow_private=true"
            );
        }

        let public = [
            IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
            IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
            IpAddr::V6("2606:2800:220:1:248:1893:25c8:1946".parse().unwrap()),
        ];
        for ip in public {
            assert!(
                proxy_target_allowed(ip, false),
                "expected public {ip} to be allowed"
            );
        }
    }

    #[test]
    fn active_dial_guard_tracks_live_threads_across_cap_and_drop() {
        let counter = Arc::new(AtomicUsize::new(0));
        let mut guards = Vec::new();
        for i in 0..MAX_PENDING_PROXY_DIALS {
            let g = ActiveDialGuard::try_acquire(&counter, MAX_PENDING_PROXY_DIALS)
                .unwrap_or_else(|| panic!("expected slot {i}"));
            guards.push(g);
        }
        assert_eq!(counter.load(Ordering::Acquire), MAX_PENDING_PROXY_DIALS);
        assert!(ActiveDialGuard::try_acquire(&counter, MAX_PENDING_PROXY_DIALS).is_none());

        drop(guards.pop());
        assert_eq!(counter.load(Ordering::Acquire), MAX_PENDING_PROXY_DIALS - 1);
        let replacement = ActiveDialGuard::try_acquire(&counter, MAX_PENDING_PROXY_DIALS);
        assert!(replacement.is_some());
        drop(replacement);
        drop(guards);
        assert_eq!(counter.load(Ordering::Acquire), 0);

        let mut host = DedicatedMetaserver {
            config: MetaserverHostConfig {
                host: "127.0.0.1".to_owned(),
                port: 6321,
                login: String::new(),
                password: String::new(),
                room_id: 0,
                advertised_port: None,
                allow_private_proxy_connect: true,
            },
            server_name: "GuardTest".to_owned(),
            epoch: Instant::now(),
            initial_backoff: INITIAL_RECONNECT_BACKOFF,
            max_backoff: MAX_RECONNECT_BACKOFF,
            current_backoff: INITIAL_RECONNECT_BACKOFF,
            conn: ConnState::Idle {
                next_attempt: Instant::now() + Duration::from_secs(60),
                in_backoff: false,
            },
            user_id: None,
            room_flags: 0,
            active_game: None,
            recording_stream: MetaserverRecordingStream::new(),
            pending_proxy_dials: Vec::new(),
            active_proxy_dials: Arc::new(AtomicUsize::new(0)),
        };
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(std::sync::Mutex::new(release_rx));
        let mut handles = Vec::new();
        for _ in 0..MAX_PENDING_PROXY_DIALS {
            let guard =
                ActiveDialGuard::try_acquire(&host.active_proxy_dials, MAX_PENDING_PROXY_DIALS)
                    .unwrap();
            let rx = release_rx.clone();
            handles.push(thread::spawn(move || {
                let _guard = guard;
                let _ = rx.lock().unwrap().recv();
            }));
        }
        assert!(host.pending_proxy_dials.is_empty());
        assert_eq!(host.active_proxy_dial_count(), MAX_PENDING_PROXY_DIALS);
        host.handle_proxy_connect(
            HostProxyConnect {
                port: 3453,
                host: b"127.0.0.1".to_vec(),
            },
            true,
        );
        assert!(
            host.pending_proxy_dials.is_empty(),
            "cap must still block spawns while live dial threads hold RAII guards"
        );
        drop(release_tx);
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(host.active_proxy_dial_count(), 0);
    }

    #[test]
    fn update_game_id_from_list_does_not_overwrite_already_bound_id() {
        use mandrake_net::game_description::{GameParameters, PARAMETERS_SIZE, PluginList};
        use mandrake_net::metaserver::wire::GameAuxData;

        let mut params = GameParameters::read(&[0; PARAMETERS_SIZE]);
        params.max_players = 4;
        let desc = GameDescription {
            parameters: params,
            plugins: PluginList::default(),
            foundation_checksum: 0,
            field_230: 0,
            flags: 0,
            player_count: 1,
            game_name: b"Shared Name".to_vec(),
            map_name: b"Map".to_vec(),
        };
        let blob = build_hosted_game_blob(&desc, 0, false, false);
        let raw_data = blob.to_bytes();

        let make_entry = |game_id: u32, verb_code: u16| GameListEntry {
            aux: GameAuxData {
                game_id,
                host_ip: u32::from(Ipv4Addr::LOCALHOST),
                port: 3453,
                verb: verb_code as u8,
                scoring: 0,
                unused_0c: 0,
                seconds_remaining: 0,
                game_data_length: raw_data.len() as u16,
                unused_16: [0; 2],
                unused_18: [0; 8],
            },
            raw_data: raw_data.clone(),
        };

        let mut host = DedicatedMetaserver {
            config: MetaserverHostConfig {
                host: "127.0.0.1".to_owned(),
                port: 6321,
                login: String::new(),
                password: String::new(),
                room_id: 0,
                advertised_port: None,
                allow_private_proxy_connect: false,
            },
            server_name: "Test".to_owned(),
            epoch: Instant::now(),
            initial_backoff: INITIAL_RECONNECT_BACKOFF,
            max_backoff: MAX_RECONNECT_BACKOFF,
            current_backoff: INITIAL_RECONNECT_BACKOFF,
            conn: ConnState::Idle {
                next_attempt: Instant::now() + Duration::from_secs(60),
                in_backoff: false,
            },
            user_id: None,
            room_flags: 0,
            active_game: Some(ActiveGame {
                port: 3453,
                description: desc,
                locked: false,
                in_progress: false,
                game_id: 0,
                player_metaserver_ids: Vec::new(),
                player_teams: None,
                score_sent: false,
            }),
            recording_stream: MetaserverRecordingStream::new(),
            pending_proxy_dials: Vec::new(),
            active_proxy_dials: Arc::new(AtomicUsize::new(0)),
        };

        host.update_game_id_from_list(&[make_entry(101, verb::ADD)]);
        assert_eq!(host.game_id(), Some(101));

        host.update_game_id_from_list(&[make_entry(202, verb::ADD)]);
        assert_eq!(
            host.game_id(),
            Some(101),
            "another host with same port and name must not hijack bound game_id"
        );

        host.update_game_id_from_list(&[make_entry(202, verb::DELETE)]);
        assert_eq!(host.game_id(), Some(101));

        host.update_game_id_from_list(&[make_entry(101, verb::DELETE)]);
        assert_eq!(host.game_id(), None);

        host.update_game_id_from_list(&[make_entry(303, verb::ADD)]);
        assert_eq!(host.game_id(), Some(303));
    }

    #[test]
    fn connect_tcp_addrs_falls_through_dead_addr_and_connects_to_live() {
        use std::net::TcpListener;

        let dead = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let dead_addr = dead.local_addr().unwrap();
        drop(dead);

        let live = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let live_addr = live.local_addr().unwrap();

        // Windows Winsock retries SYN to a closed loopback port for ~2-2.5 s before returning WSAECONNREFUSED.
        let stream = connect_tcp_addrs(&[dead_addr, live_addr], Duration::from_secs(10)).unwrap();
        assert_eq!(stream.peer_addr().unwrap(), live_addr);
    }

    #[test]
    fn poll_connected_caps_bytes_read_per_poll_to_128_kib() {
        use mandrake_net::metaserver::client::LoginConfig;
        use std::net::TcpListener;

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let client_stream = TcpStream::connect(addr).unwrap();
        let (mut server_stream, _) = listener.accept().unwrap();
        configure_stream(&client_stream).unwrap();

        let keepalive = mandrake_net::metaserver::wire::encode_frame(
            mandrake_net::metaserver::wire::kind::KEEPALIVE,
            &[],
            None,
        )
        .unwrap();
        let mut flood = Vec::with_capacity(MAX_METASERVER_READ_BYTES_PER_POLL + 32 * 1024);
        while flood.len() < MAX_METASERVER_READ_BYTES_PER_POLL + 32 * 1024 {
            flood.extend_from_slice(&keepalive);
        }
        let writer = thread::spawn(move || {
            let _ = server_stream.write_all(&flood);
            server_stream
        });

        let mut host = DedicatedMetaserver {
            config: MetaserverHostConfig {
                host: "127.0.0.1".to_owned(),
                port: 6321,
                login: String::new(),
                password: String::new(),
                room_id: 0,
                advertised_port: None,
                allow_private_proxy_connect: false,
            },
            server_name: "FloodTest".to_owned(),
            epoch: Instant::now(),
            initial_backoff: INITIAL_RECONNECT_BACKOFF,
            max_backoff: MAX_RECONNECT_BACKOFF,
            current_backoff: INITIAL_RECONNECT_BACKOFF,
            conn: ConnState::Connected {
                stream: client_stream,
                client: Box::new(MetaserverClient::new(
                    LoginConfig {
                        game_kind: mandrake_net::game_kind::GameKind::Myth2,
                        login_host: "127.0.0.1".to_owned(),
                        login_port: 6321,
                        login: b"FloodTest".to_vec(),
                        password: Vec::new(),
                        guest: true,
                        update_appearance: false,
                        player_data: MetaserverPlayerData::default(),
                        language: 0,
                    },
                    0,
                )),
                room_flags: 0,
            },
            user_id: None,
            room_flags: 0,
            active_game: None,
            recording_stream: MetaserverRecordingStream::new(),
            pending_proxy_dials: Vec::new(),
            active_proxy_dials: Arc::new(AtomicUsize::new(0)),
        };

        let _server = writer.join().unwrap();
        host.poll_connected(false);
        assert!(matches!(host.conn, ConnState::Connected { .. }));

        let ConnState::Connected { stream, .. } = &mut host.conn else {
            panic!("expected still connected");
        };
        let mut leftover = [0u8; 4096];
        let n = stream
            .read(&mut leftover)
            .expect("expected leftover bytes after 128 KiB cap");
        assert!(n > 0);
    }

    #[test]
    fn backoff_doubles_and_caps_at_max() {
        let mut d = INITIAL_RECONNECT_BACKOFF;
        assert_eq!(d, Duration::from_secs(2));
        d = next_backoff(d, MAX_RECONNECT_BACKOFF);
        assert_eq!(d, Duration::from_secs(4));
        d = next_backoff(d, MAX_RECONNECT_BACKOFF);
        assert_eq!(d, Duration::from_secs(8));
        d = next_backoff(d, MAX_RECONNECT_BACKOFF);
        assert_eq!(d, Duration::from_secs(16));
        d = next_backoff(d, MAX_RECONNECT_BACKOFF);
        assert_eq!(d, Duration::from_secs(32));
        d = next_backoff(d, MAX_RECONNECT_BACKOFF);
        assert_eq!(d, Duration::from_secs(60));
        d = next_backoff(d, MAX_RECONNECT_BACKOFF);
        assert_eq!(d, Duration::from_secs(60));
    }

    #[test]
    fn recording_stream_chunks_header_commands_and_end() {
        let game = NewGameData::solo(&mandrake_rec::writer::SoloNewGame {
            mesh: mandrake_common::FourCC(*b"02wi"),
            difficulty: 2,
            seed: 0x1234_5678,
            options: 0,
            plugins: Vec::new(),
        });
        let mut stream = MetaserverRecordingStream::new();
        assert!(stream.build_header_chunks(&game, &[], b"Test").is_empty());

        stream.set_active(true);
        let hdr = stream.build_header_chunks(&game, &[], b"Server Game 1");
        assert!(!hdr.is_empty());
        assert!(stream.header_sent());
        assert!(hdr.iter().all(|c| c.len() <= RECORDING_HEADER_CHUNK_SIZE));

        let cmd = CommandPacket::parse(1, 0, 1, &[1, 2, 3, 4]);
        let _mid = stream.drain_command_chunks(std::slice::from_ref(&cmd));
        let (final_chunks, final_tick) = stream.finish(&[cmd], 123);
        assert!(!final_chunks.is_empty());
        assert_eq!(final_tick, Some(123));
        assert!(!stream.is_active());
    }
}
