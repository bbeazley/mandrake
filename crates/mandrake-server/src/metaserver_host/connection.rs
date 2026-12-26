use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use mandrake_m3_sim::M3Sim;
use mandrake_net::endpoint::Endpoint;
use mandrake_net::game_description::GameDescription;
use mandrake_net::game_kind::GameKind;
use mandrake_net::metaserver::client::{
    ClientPhase, LoginConfig, MetaserverClient, MetaserverEvent,
};
use mandrake_net::metaserver::declaration::{ClientDeclaration, ClientKind, FEATURE_ROOM_MOVE};
use mandrake_net::metaserver::wire::{
    GameListEntry, GamePlayerTeams, GameScorePacket, MetaserverPlayerData, message_code,
    player_mode, verb,
};
use mandrake_net::player_data::{APPEARANCE_SIZE, Appearance, PlayerData, until_nul};
use mandrake_rec::CommandPacket;
use mandrake_rec::header::MonsterInitializer;
use mandrake_rec::m3::M3RecordingHeader;
use mandrake_rec::tfl::TflNewGame;
use mandrake_rec::writer::NewGameData;
use mandrake_session::metaserver::normalized_wire_game_name;
use mandrake_session::metaserver_scoring::MetaserverRecordingStream;
use mandrake_sim::Simulation;
use mandrake_tfl_sim::TflSim;
use tracing::{debug, info, warn};

use super::proxy_dial::{PendingProxyDial, spawn_tcp_dial};
use super::scoring::{
    build_hosted_game_blob_for_kind, game_player_teams_from_m3_sim, game_player_teams_from_sim,
    game_player_teams_from_tfl_sim, game_score_from_m3_sim_with_dropped, game_score_from_sim,
    game_score_from_tfl_sim,
};
use super::{
    INITIAL_RECONNECT_BACKOFF, MAX_METASERVER_READ_BYTES_PER_POLL, MAX_RECONNECT_BACKOFF,
    METASERVER_DIAL_TIMEOUT, RECORDING_STREAM_ROOM_MASK,
};
use crate::config::MetaserverHostConfig;

pub(super) struct PendingCompletedGame {
    port: u16,
    description: GameDescription,
    locked: bool,
    player_metaserver_ids: Vec<u32>,
    player_teams: Option<GamePlayerTeams>,
    score: GameScorePacket,
    recording_header: Vec<Vec<u8>>,
    recording_commands: Vec<Vec<u8>>,
    recording_end_tick: Option<u32>,
}

pub(super) struct ActiveGame {
    pub(super) port: u16,
    pub(super) description: GameDescription,
    pub(super) locked: bool,
    pub(super) in_progress: bool,
    pub(super) game_id: u32,
    pub(super) player_metaserver_ids: Vec<u32>,
    pub(super) player_teams: Option<GamePlayerTeams>,
    pub(super) score_sent: bool,
    /// The film header sent for the game under way, kept to send again on a new connection (a room move or
    /// a reconnect) along with every command so far, so the room still saves the whole film.
    pub(super) recording_header: Vec<Vec<u8>>,
}

pub(super) enum ConnState {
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
    pub(super) config: MetaserverHostConfig,
    pub(super) game_kind: GameKind,
    pub(super) server_name: String,
    pub(super) epoch: Instant,
    pub(super) initial_backoff: Duration,
    pub(super) max_backoff: Duration,
    pub(super) current_backoff: Duration,
    pub(super) conn: ConnState,
    pub(super) user_id: Option<u32>,
    pub(super) active_room_id: i16,
    pub(super) room_flags: u16,
    pub(super) active_game: Option<ActiveGame>,
    pub(super) pending_end: Option<PendingCompletedGame>,
    pub(super) recording_stream: MetaserverRecordingStream,
    pub(super) pending_proxy_dials: Vec<PendingProxyDial>,
    pub(super) active_proxy_dials: Arc<AtomicUsize>,
}

impl DedicatedMetaserver {
    pub fn new(config: MetaserverHostConfig, server_name: &str, game_kind: GameKind) -> Self {
        let initial_room_id = config.room_id;
        let mut this = Self {
            config,
            game_kind,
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
            active_room_id: initial_room_id,
            room_flags: 0,
            active_game: None,
            pending_end: None,
            recording_stream: MetaserverRecordingStream::new(),
            pending_proxy_dials: Vec::new(),
            active_proxy_dials: Arc::new(AtomicUsize::new(0)),
        };
        this.begin_login_connect();
        this
    }

    pub fn game_kind(&self) -> GameKind {
        self.game_kind
    }

    pub fn active_room_id(&self) -> i16 {
        self.active_room_id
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
            recording_header: Vec::new(),
        });
        let now_ms = self.now_ms();
        let room_id = self.active_room_id;
        let game_kind = self.game_kind;
        let failed = match (&mut self.conn, &self.active_game) {
            (ConnState::Connected { stream, client, .. }, Some(active))
                if matches!(client.phase(), ClientPhase::InRoom { .. }) =>
            {
                let blob = build_hosted_game_blob_for_kind(
                    &active.description,
                    room_id,
                    active.locked,
                    false,
                    game_kind,
                );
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
        let room_id = self.active_room_id;
        let game_kind = self.game_kind;
        let failed = match (&mut self.conn, &self.active_game) {
            (ConnState::Connected { stream, client, .. }, Some(active))
                if matches!(client.phase(), ClientPhase::InRoom { .. }) =>
            {
                let blob = build_hosted_game_blob_for_kind(
                    &active.description,
                    room_id,
                    active.locked,
                    active.in_progress,
                    game_kind,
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
        active.recording_header.clear();

        let now_ms = self.now_ms();
        let room_id = self.active_room_id;
        let game_kind = self.game_kind;
        let stream_allowed = self.game_kind == GameKind::Myth2
            && (self.room_flags & RECORDING_STREAM_ROOM_MASK) == RECORDING_STREAM_ROOM_MASK;
        self.recording_stream
            .set_active(stream_allowed && self.is_in_room());

        let failed = match (&mut self.conn, &self.active_game) {
            (ConnState::Connected { stream, client, .. }, Some(active))
                if matches!(client.phase(), ClientPhase::InRoom { .. }) =>
            {
                let blob = build_hosted_game_blob_for_kind(
                    &active.description,
                    room_id,
                    active.locked,
                    true,
                    game_kind,
                );
                if client.is_hosting_game() {
                    client.update_game(active.port, 0, &blob, now_ms);
                } else {
                    client.add_game(active.port, 0, &blob, now_ms);
                }
                client.set_player_mode(player_mode::DEAF, now_ms);
                client.reset_game_scoring(now_ms);
                client.send_game_player_list(active.game_id, &active.player_metaserver_ids, now_ms);
                client.send_start_game(active.description.time_limit_secs(), now_ms);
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
    ) {
        let Some(active) = self.active_game.as_mut() else {
            return;
        };
        let teams = game_player_teams_from_sim(active.game_id, sim, Some(game));
        active.player_teams = Some(teams.clone());
        let header_chunks = if self.game_kind == GameKind::Myth2 {
            if self.recording_stream.is_active() {
                self.recording_stream
                    .build_header_chunks(game, initializers)
            } else {
                let mut builder = MetaserverRecordingStream::new();
                builder.set_active(true);
                builder.build_header_chunks(game, initializers)
            }
        } else {
            Vec::new()
        };
        active.recording_header = header_chunks.clone();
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
        let all_cmds = sim.recorded_commands.as_deref().unwrap_or_default();
        let (final_chunks, ended_tick) = if self.recording_stream.is_active() {
            self.recording_stream.finish(all_cmds, final_tick)
        } else {
            (Vec::new(), None)
        };
        let build_full_replay = |hdr: &[Vec<u8>]| -> (Vec<Vec<u8>>, Option<u32>) {
            if hdr.is_empty() {
                return (Vec::new(), None);
            }
            let mut full = MetaserverRecordingStream::new();
            full.set_active(true);
            full.restart_after_header();
            full.finish(all_cmds, final_tick)
        };
        let pending_snapshot = PendingCompletedGame {
            port: active.port,
            description: active.description.clone(),
            locked: active.locked,
            player_metaserver_ids: active.player_metaserver_ids.clone(),
            player_teams: active.player_teams.clone(),
            score: score.clone(),
            recording_header: active.recording_header.clone(),
            recording_commands: Vec::new(),
            recording_end_tick: None,
        };
        let now_ms = self.now_ms();
        enum EndDelivery {
            Sent,
            NotInRoom,
            Failed(io::Error),
        }
        let delivery = match &mut self.conn {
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
                match flush_stream(stream, client) {
                    Ok(()) => EndDelivery::Sent,
                    Err(e) => EndDelivery::Failed(e),
                }
            }
            _ => EndDelivery::NotInRoom,
        };
        match delivery {
            EndDelivery::Sent => {}
            EndDelivery::NotInRoom => {
                let (full_cmds, end_tick) = build_full_replay(&pending_snapshot.recording_header);
                self.pending_end = Some(PendingCompletedGame {
                    recording_commands: full_cmds,
                    recording_end_tick: end_tick,
                    ..pending_snapshot
                });
            }
            EndDelivery::Failed(err) => {
                let (full_cmds, end_tick) = build_full_replay(&pending_snapshot.recording_header);
                self.pending_end = Some(PendingCompletedGame {
                    recording_commands: full_cmds,
                    recording_end_tick: end_tick,
                    ..pending_snapshot
                });
                self.schedule_reconnect(&format!("write error sending game score: {err}"));
            }
        }
    }

    pub fn on_m3_sim_loaded(
        &mut self,
        sim: &M3Sim,
        game: &M3RecordingHeader,
        lobby_players: &[PlayerData],
    ) {
        let Some(active) = self.active_game.as_mut() else {
            return;
        };
        let teams = game_player_teams_from_m3_sim(active.game_id, sim, game, lobby_players);
        active.player_teams = Some(teams.clone());
        let now_ms = self.now_ms();
        let failed = match &mut self.conn {
            ConnState::Connected { stream, client, .. }
                if matches!(client.phase(), ClientPhase::InRoom { .. }) =>
            {
                client.send_game_player_teams(teams, now_ms);
                flush_stream(stream, client).err()
            }
            _ => None,
        };
        if let Some(err) = failed {
            self.schedule_reconnect(&format!("write error sending Myth III teams: {err}"));
        }
    }

    pub fn on_m3_game_end(
        &mut self,
        sim: &M3Sim,
        game: &M3RecordingHeader,
        lobby_players: &[PlayerData],
    ) {
        self.on_m3_game_end_with_dropped(sim, game, lobby_players, &[]);
    }

    pub fn on_m3_game_end_with_dropped(
        &mut self,
        sim: &M3Sim,
        game: &M3RecordingHeader,
        lobby_players: &[PlayerData],
        dropped_players: &[usize],
    ) {
        let Some(active) = self.active_game.as_mut() else {
            return;
        };
        if active.score_sent {
            return;
        }
        active.score_sent = true;
        let score = game_score_from_m3_sim_with_dropped(
            active.game_id,
            sim,
            game,
            lobby_players,
            self.user_id.unwrap_or(0),
            dropped_players,
        );
        let pending_snapshot = PendingCompletedGame {
            port: active.port,
            description: active.description.clone(),
            locked: active.locked,
            player_metaserver_ids: active.player_metaserver_ids.clone(),
            player_teams: active.player_teams.clone(),
            score: score.clone(),
            recording_header: Vec::new(),
            recording_commands: Vec::new(),
            recording_end_tick: None,
        };
        let now_ms = self.now_ms();
        let (in_room, failed) = match &mut self.conn {
            ConnState::Connected { stream, client, .. }
                if matches!(client.phase(), ClientPhase::InRoom { .. }) =>
            {
                client.send_game_score(score, now_ms);
                (true, flush_stream(stream, client).err())
            }
            _ => (false, None),
        };
        if !in_room {
            self.pending_end = Some(pending_snapshot);
        } else if let Some(err) = failed {
            self.pending_end = Some(pending_snapshot);
            self.schedule_reconnect(&format!("write error sending Myth III game score: {err}"));
        }
    }

    pub fn on_tfl_sim_loaded(
        &mut self,
        sim: &TflSim,
        game: &TflNewGame,
        lobby_players: &[PlayerData],
    ) {
        let Some(active) = self.active_game.as_mut() else {
            return;
        };
        let teams = game_player_teams_from_tfl_sim(active.game_id, sim, game, lobby_players);
        active.player_teams = Some(teams.clone());
        let now_ms = self.now_ms();
        let failed = match &mut self.conn {
            ConnState::Connected { stream, client, .. }
                if matches!(client.phase(), ClientPhase::InRoom { .. }) =>
            {
                client.send_game_player_teams(teams, now_ms);
                flush_stream(stream, client).err()
            }
            _ => None,
        };
        if let Some(err) = failed {
            self.schedule_reconnect(&format!("write error sending TFL teams: {err}"));
        }
    }

    pub fn on_tfl_game_end(
        &mut self,
        sim: &TflSim,
        game: &TflNewGame,
        lobby_players: &[PlayerData],
        dropped_players: &[usize],
    ) {
        let Some(active) = self.active_game.as_mut() else {
            return;
        };
        if active.score_sent {
            return;
        }
        active.score_sent = true;
        let score = game_score_from_tfl_sim(
            active.game_id,
            sim,
            game,
            lobby_players,
            dropped_players,
            self.user_id.unwrap_or(0),
        );
        let pending_snapshot = PendingCompletedGame {
            port: active.port,
            description: active.description.clone(),
            locked: active.locked,
            player_metaserver_ids: active.player_metaserver_ids.clone(),
            player_teams: active.player_teams.clone(),
            score: score.clone(),
            recording_header: Vec::new(),
            recording_commands: Vec::new(),
            recording_end_tick: None,
        };
        let now_ms = self.now_ms();
        let (in_room, failed) = match &mut self.conn {
            ConnState::Connected { stream, client, .. }
                if matches!(client.phase(), ClientPhase::InRoom { .. }) =>
            {
                client.send_game_score(score, now_ms);
                (true, flush_stream(stream, client).err())
            }
            _ => (false, None),
        };
        if !in_room {
            self.pending_end = Some(pending_snapshot);
        } else if let Some(err) = failed {
            self.pending_end = Some(pending_snapshot);
            self.schedule_reconnect(&format!("write error sending TFL game score: {err}"));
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
        active.recording_header.clear();

        let now_ms = self.now_ms();
        let room_id = self.active_room_id;
        let game_kind = self.game_kind;
        let failed = match (&mut self.conn, &self.active_game) {
            (ConnState::Connected { stream, client, .. }, Some(active))
                if matches!(client.phase(), ClientPhase::InRoom { .. }) =>
            {
                client.set_recording_stream_enabled(false);
                client.set_player_mode(player_mode::NORMAL, now_ms);
                let blob = build_hosted_game_blob_for_kind(
                    &active.description,
                    room_id,
                    active.locked,
                    false,
                    game_kind,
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

    pub(super) fn poll_connected(&mut self, can_accept_proxy: bool) {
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
                        let desired_room = self.active_room_id;
                        if let Some(target) = client.connect_room(desired_room, now_ms) {
                            transition_to_room =
                                Some((target.host, target.port, target.room_flags));
                        } else if desired_room != self.config.room_id
                            && let Some(target) = client.connect_room(self.config.room_id, now_ms)
                        {
                            self.active_room_id = self.config.room_id;
                            transition_to_room =
                                Some((target.host, target.port, target.room_flags));
                        } else {
                            disconnect_reason = Some(format!(
                                "room {} not found in metaserver room list",
                                desired_room
                            ));
                        }
                        break;
                    }
                }
                MetaserverEvent::RoomEntered {
                    room_id, user_id, ..
                } => {
                    self.user_id = Some(user_id);
                    self.active_room_id = room_id;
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
                MetaserverEvent::MoveRoom(request) => {
                    // The room is about to restart: go to the room named, with the game (lobby or under
                    // way), which RoomEntered lists again there.
                    let ConnState::Connected { client, .. } = &mut self.conn else {
                        break;
                    };
                    let reason = String::from_utf8_lossy(until_nul(&request.reason)).into_owned();
                    info!(
                        "metaserver: moving to room {} at {}:{} ({}), the game going along",
                        request.target.room_id,
                        request.target.host,
                        request.target.port,
                        if reason.is_empty() {
                            "room restart"
                        } else {
                            &reason
                        }
                    );
                    let next_room_id = request.target.room_id;
                    if let Some(target) = client.connect_room_target(request.target, now_ms) {
                        self.active_room_id = next_room_id;
                        self.recording_stream.set_active(false);
                        transition_to_room = Some((target.host, target.port, target.room_flags));
                    }
                    break;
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

    pub(super) fn restore_active_game_in_room(&mut self, room_id: i16, now_ms: u64) {
        let ConnState::Connected { client, .. } = &mut self.conn else {
            return;
        };
        let stream_allowed = self.game_kind == GameKind::Myth2
            && (self.room_flags & RECORDING_STREAM_ROOM_MASK) == RECORDING_STREAM_ROOM_MASK;

        if let Some(mut pending) = self.pending_end.take() {
            let blob = build_hosted_game_blob_for_kind(
                &pending.description,
                room_id,
                pending.locked,
                true,
                self.game_kind,
            );
            client.set_in_game(true, now_ms);
            client.add_game(pending.port, 0, &blob, now_ms);
            client.set_player_mode(player_mode::DEAF, now_ms);
            client.reset_game_scoring(now_ms);
            client.send_game_player_list(0, &pending.player_metaserver_ids, now_ms);
            if let Some(mut teams) = pending.player_teams.take() {
                teams.game_id = 0;
                client.send_game_player_teams(teams, now_ms);
            }
            client.send_start_game(pending.description.time_limit_secs(), now_ms);
            if stream_allowed && !pending.recording_header.is_empty() {
                client.set_recording_stream_enabled(true);
                for chunk in &pending.recording_header {
                    client.send_recording_header(chunk, now_ms);
                }
                for chunk in &pending.recording_commands {
                    client.send_recording_command(chunk, now_ms);
                }
                if let Some(tick) = pending.recording_end_tick {
                    client.send_recording_end(tick, now_ms);
                }
                client.set_recording_stream_enabled(false);
            }
            pending.score.game_id = 0;
            client.send_game_score(pending.score, now_ms);

            let Some(active) = self.active_game.as_mut() else {
                client.remove_game(now_ms);
                client.set_player_mode(player_mode::NORMAL, now_ms);
                client.set_in_game(false, now_ms);
                return;
            };
            active.game_id = 0;
            if active.in_progress && active.score_sent {
                return;
            }
            if !active.in_progress {
                client.set_player_mode(player_mode::NORMAL, now_ms);
                let lobby_blob = build_hosted_game_blob_for_kind(
                    &active.description,
                    room_id,
                    active.locked,
                    false,
                    self.game_kind,
                );
                client.update_game(active.port, 0, &lobby_blob, now_ms);
                return;
            }
        }

        let Some(active) = self.active_game.as_mut() else {
            return;
        };
        active.game_id = 0;
        let blob = build_hosted_game_blob_for_kind(
            &active.description,
            room_id,
            active.locked,
            active.in_progress,
            self.game_kind,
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
            client.send_start_game(active.description.time_limit_secs(), now_ms);
            self.recording_stream.set_active(stream_allowed);
            if stream_allowed && !active.recording_header.is_empty() {
                client.set_recording_stream_enabled(true);
                for chunk in &active.recording_header {
                    client.send_recording_header(chunk, now_ms);
                }
                self.recording_stream.restart_after_header();
            }
        }
    }

    pub(super) fn update_game_id_from_list(&mut self, entries: &[GameListEntry]) {
        let Some(active) = self.active_game.as_mut() else {
            return;
        };
        let host_user_id = self.user_id.filter(|&id| id != 0);
        let expected_name = normalized_wire_game_name(&active.description.game_name);
        let mut fallback_id = None;
        for entry in entries {
            match u16::from(entry.aux.verb) {
                verb::ADD | verb::CHANGE => {
                    if active.game_id != 0 || entry.aux.port != active.port {
                        continue;
                    }
                    if let Some(uid) = host_user_id
                        && entry.aux.creating_player_id != 0
                        && entry.aux.creating_player_id != uid
                    {
                        continue;
                    }
                    let Ok(blob) = entry.game_blob() else {
                        continue;
                    };
                    if blob.game_kind() == self.game_kind
                        && normalized_wire_game_name(&blob.game_name) == expected_name
                    {
                        if host_user_id.is_none_or(|uid| entry.aux.creating_player_id == uid) {
                            active.game_id = entry.aux.game_id;
                            fallback_id = None;
                            debug!(
                                "metaserver: learned own game_id {} for \"{}\"",
                                active.game_id,
                                String::from_utf8_lossy(&active.description.game_name)
                            );
                        } else if fallback_id.is_none() {
                            fallback_id = Some(entry.aux.game_id);
                        }
                    }
                }
                verb::DELETE => {
                    if active.game_id != 0 && active.game_id == entry.aux.game_id {
                        active.game_id = 0;
                    }
                    if fallback_id == Some(entry.aux.game_id) {
                        fallback_id = None;
                    }
                }
                _ => {}
            }
        }
        if active.game_id == 0
            && let Some(id) = fallback_id
        {
            active.game_id = id;
            debug!(
                "metaserver: learned own game_id {} for \"{}\"",
                active.game_id,
                String::from_utf8_lossy(&active.description.game_name)
            );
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

    pub(super) fn login_config(&self) -> LoginConfig {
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
        let mut appearance = Appearance::read(&[0u8; APPEARANCE_SIZE]);
        let name_len = display_name.len().min(appearance.name.len() - 1);
        appearance.name[..name_len].copy_from_slice(&display_name[..name_len]);
        let team_len = display_name.len().min(appearance.team_name.len() - 1);
        appearance.team_name[..team_len].copy_from_slice(&display_name[..team_len]);
        let mut player_data = MetaserverPlayerData::from_appearance_for_kind(
            &appearance,
            self.active_game.is_some(),
            self.game_kind,
        );
        player_data.name = display_name.clone();
        player_data.team_name = display_name;
        LoginConfig {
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
            ..LoginConfig::default()
        }
        .with_game_kind(self.game_kind)
        .with_declaration(ClientDeclaration::new(ClientKind::Host, FEATURE_ROOM_MOVE))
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

pub(super) fn configure_stream(stream: &TcpStream) -> io::Result<()> {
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
