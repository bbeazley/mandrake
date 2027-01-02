use std::net::ToSocketAddrs;
use std::time::{Duration, Instant};

use anyhow::Context;
use mandrake_net::game_kind::GameKind;
use mandrake_net::spectator::{
    SpectatorClient, SpectatorClientError, SpectatorCommand, SpectatorMessage, SpectatorPluginRef,
    SpectatorWelcome,
};
use tracing::{info, warn};

use super::{SpectatorLobbySnapshot, SpectatorPhase, SpectatorStatus};

pub(crate) const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const PING_INTERVAL: Duration = Duration::from_secs(5);
pub(crate) const CATCHUP_THRESHOLD_TICKS: u32 = 15;
pub(crate) const CATCHUP_MAX_TICKS_PER_FRAME: u32 = 32;
const TICKS_PER_SECOND: f64 = 30.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SpectatorMatchStart {
    pub(crate) game_kind: GameKind,
    pub(crate) match_id: u32,
    pub(crate) new_game_data: Vec<u8>,
    pub(crate) vets: Vec<u8>,
    pub(crate) plugins: Vec<SpectatorPluginRef>,
    pub(crate) delay_ticks: u32,
}

pub(crate) fn ticks_to_advance_for(
    horizon_received: bool,
    current_tick: u32,
    horizon_tick: u32,
    polls: u32,
) -> u32 {
    if !horizon_received {
        return 0;
    }
    let available = horizon_tick.saturating_sub(current_tick);
    if available == 0 {
        return 0;
    }
    if available > CATCHUP_THRESHOLD_TICKS {
        available.min(CATCHUP_MAX_TICKS_PER_FRAME)
    } else {
        polls.min(available)
    }
}

pub(crate) struct SpectatorSession {
    client: SpectatorClient,
    server_name: String,
    game_kind: GameKind,
    delay_ticks: u32,
    phase: SpectatorPhase,
    horizon_tick: u32,
    forwarded_horizon: u32,
    horizon_received: bool,
    current_tick: u32,
    active_match_id: Option<u32>,
    match_started_at: Option<Instant>,
    match_ended_at: Option<u32>,
    lobby_status: Option<SpectatorLobbySnapshot>,
    pending_match_start: Option<SpectatorMatchStart>,
    pending_commands: Vec<SpectatorCommand>,
    last_ping_sent: Instant,
    next_ping_seq: u32,
}

impl SpectatorSession {
    pub(crate) fn connect(addr: &str, password: &str) -> anyhow::Result<Self> {
        Self::connect_with_timeout(addr, password, DEFAULT_CONNECT_TIMEOUT)
    }

    pub(crate) fn connect_with_timeout(
        addr: &str,
        password: &str,
        timeout: Duration,
    ) -> anyhow::Result<Self> {
        let mut resolved = addr
            .to_socket_addrs()
            .with_context(|| format!("resolving spectator address '{addr}'"))?;
        let mut last_err: Option<SpectatorClientError> = None;
        for sock_addr in &mut resolved {
            match SpectatorClient::connect(sock_addr, password, timeout) {
                Ok((client, welcome)) => {
                    info!(
                        "spectator: connected to '{}' ({sock_addr}, game {:?}, delay {}s, match_active={})",
                        welcome.server_name,
                        welcome.game_kind,
                        welcome.delay_ticks / 30,
                        welcome.match_active
                    );
                    return Ok(Self::from_connected(client, welcome));
                }
                Err(e) => {
                    if matches!(e, SpectatorClientError::Denied(_)) {
                        return Err(anyhow::anyhow!("{e}"));
                    }
                    last_err = Some(e);
                }
            }
        }
        match last_err {
            Some(e) => Err(anyhow::anyhow!(
                "connecting to spectator server '{addr}': {e}"
            )),
            None => anyhow::bail!("spectator address '{addr}' resolved to no socket addresses"),
        }
    }

    pub(crate) fn from_connected(client: SpectatorClient, welcome: SpectatorWelcome) -> Self {
        Self {
            client,
            server_name: welcome.server_name,
            game_kind: welcome.game_kind,
            delay_ticks: welcome.delay_ticks,
            phase: SpectatorPhase::WaitingForMatch,
            horizon_tick: 0,
            forwarded_horizon: 0,
            horizon_received: false,
            current_tick: 0,
            active_match_id: None,
            match_started_at: None,
            match_ended_at: None,
            lobby_status: None,
            pending_match_start: None,
            pending_commands: Vec::new(),
            last_ping_sent: Instant::now(),
            next_ping_seq: 1,
        }
    }

    pub(crate) fn game_kind(&self) -> GameKind {
        self.game_kind
    }

    pub(crate) fn status(&self) -> SpectatorStatus {
        SpectatorStatus {
            server_name: self.server_name.clone(),
            game_kind: self.game_kind,
            phase: self.phase.clone(),
            delay_ticks: self.delay_ticks,
            horizon_tick: self.horizon_tick,
            current_tick: self.current_tick,
            lobby_status: self.lobby_status.clone(),
            match_id: self.active_match_id,
        }
    }

    pub(crate) fn is_disconnected(&self) -> bool {
        matches!(self.phase, SpectatorPhase::Disconnected(_))
    }

    pub(crate) fn has_pending_match_start(&self) -> bool {
        self.pending_match_start.is_some()
    }

    pub(crate) fn take_match_start(&mut self) -> Option<SpectatorMatchStart> {
        self.pending_match_start.take()
    }

    #[cfg(test)]
    pub(crate) fn drain_commands(&mut self) -> Vec<SpectatorCommand> {
        std::mem::take(&mut self.pending_commands)
    }

    pub(crate) fn drain_sim_packets(&mut self) -> Vec<mandrake_rec::CommandPacket> {
        let mut packets: Vec<mandrake_rec::CommandPacket> =
            std::mem::take(&mut self.pending_commands)
                .into_iter()
                .map(|cmd| {
                    self.forwarded_horizon = self.forwarded_horizon.max(cmd.tick);
                    mandrake_rec::CommandPacket::parse(cmd.tick, cmd.player, cmd.kind, &cmd.payload)
                })
                .collect();
        if self.horizon_received && self.horizon_tick > self.forwarded_horizon {
            packets.push(mandrake_rec::CommandPacket::parse(
                self.horizon_tick,
                0xff,
                0,
                &[],
            ));
            self.forwarded_horizon = self.horizon_tick;
        }
        packets
    }

    pub(crate) fn note_sim_tick(&mut self, tick: u32) {
        self.current_tick = tick;
        self.recompute_phase(Instant::now());
    }

    pub(crate) fn ticks_to_advance(&self, polls: u32) -> u32 {
        if self.active_match_id.is_none() {
            return 0;
        }
        ticks_to_advance_for(
            self.horizon_received,
            self.current_tick,
            self.horizon_tick,
            polls,
        )
    }

    pub(crate) fn poll(&mut self) {
        if self.is_disconnected() {
            return;
        }
        let now = Instant::now();
        if now.saturating_duration_since(self.last_ping_sent) >= PING_INTERVAL {
            let seq = self.next_ping_seq;
            self.next_ping_seq = self.next_ping_seq.wrapping_add(1);
            self.last_ping_sent = now;
            if let Err(e) = self.client.send_ping(seq) {
                warn!("spectator: keepalive ping failed: {e}");
                self.phase = SpectatorPhase::Disconnected(e.to_string());
                return;
            }
        }

        match self.client.poll() {
            Ok(messages) => {
                for msg in messages {
                    self.handle_message(msg, now);
                }
                self.recompute_phase(now);
            }
            Err(e) => {
                warn!("spectator: disconnected: {e}");
                self.phase = SpectatorPhase::Disconnected(e.to_string());
            }
        }
    }

    pub(crate) fn wait_for_match_start(
        &mut self,
        timeout: Option<Duration>,
    ) -> anyhow::Result<Option<SpectatorMatchStart>> {
        let started = Instant::now();
        let mut last_logged_lobby: Option<SpectatorLobbySnapshot> = None;
        loop {
            self.poll();
            if let Some(start) = self.take_match_start() {
                return Ok(Some(start));
            }
            if let SpectatorPhase::Disconnected(reason) = &self.phase {
                anyhow::bail!("spectator disconnected while waiting for match: {reason}");
            }
            if self.lobby_status != last_logged_lobby {
                if let Some(lobby) = &self.lobby_status {
                    info!(
                        "spectator: waiting on '{}' (map '{}', {} player(s)): {}",
                        self.server_name,
                        lobby.map_name,
                        lobby.players.len(),
                        lobby.waiting_reason
                    );
                }
                last_logged_lobby = self.lobby_status.clone();
            }
            if let Some(limit) = timeout
                && started.elapsed() >= limit
            {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub(crate) fn shutdown(&mut self) {
        self.client.shutdown();
    }

    pub(crate) fn fail_transition(&mut self, reason: String) {
        self.pending_match_start = None;
        self.pending_commands.clear();
        self.active_match_id = None;
        self.horizon_received = false;
        self.horizon_tick = 0;
        self.forwarded_horizon = 0;
        self.match_ended_at = None;
        self.phase = SpectatorPhase::Disconnected(reason);
        self.client.shutdown();
    }

    fn handle_message(&mut self, msg: SpectatorMessage, now: Instant) {
        match msg {
            SpectatorMessage::LobbyStatus {
                map_name,
                game_type,
                players,
                waiting_reason,
            } => {
                self.lobby_status = Some(SpectatorLobbySnapshot {
                    map_name,
                    game_type,
                    players,
                    waiting_reason,
                });
            }
            SpectatorMessage::MatchStart {
                game_kind,
                match_id,
                new_game_data,
                vets,
                plugins,
                delay_ticks,
            } => {
                info!(
                    "spectator: match {match_id} starting ({game_kind:?}, {} bytes header, {} bytes vets, delay {}s)",
                    new_game_data.len(),
                    vets.len(),
                    delay_ticks / 30
                );
                self.game_kind = game_kind;
                self.delay_ticks = delay_ticks;
                self.active_match_id = Some(match_id);
                self.horizon_tick = 0;
                self.forwarded_horizon = 0;
                self.horizon_received = false;
                self.current_tick = 0;
                self.match_started_at = Some(now);
                self.match_ended_at = None;
                self.pending_commands.clear();
                self.pending_match_start = Some(SpectatorMatchStart {
                    game_kind,
                    match_id,
                    new_game_data,
                    vets,
                    plugins,
                    delay_ticks,
                });
            }
            SpectatorMessage::CommandBatch {
                match_id,
                commands,
                horizon_tick,
            } => {
                if Some(match_id) != self.active_match_id {
                    return;
                }
                self.horizon_received = true;
                self.horizon_tick = self.horizon_tick.max(horizon_tick);
                self.pending_commands.extend(commands);
            }
            SpectatorMessage::Heartbeat {
                match_id,
                horizon_tick,
            } => {
                if Some(match_id) != self.active_match_id {
                    return;
                }
                self.horizon_received = true;
                self.horizon_tick = self.horizon_tick.max(horizon_tick);
            }
            SpectatorMessage::MatchEnd { match_id, end_tick } => {
                if Some(match_id) != self.active_match_id {
                    return;
                }
                info!("spectator: match {match_id} ended at tick {end_tick}");
                self.horizon_received = true;
                self.horizon_tick = self.horizon_tick.max(end_tick);
                self.match_ended_at = Some(end_tick);
            }
            SpectatorMessage::Denied { reason } => {
                self.phase = SpectatorPhase::Disconnected(reason);
            }
            SpectatorMessage::Hello { .. }
            | SpectatorMessage::Welcome { .. }
            | SpectatorMessage::Ping { .. }
            | SpectatorMessage::Pong { .. } => {}
        }
    }

    fn recompute_phase(&mut self, now: Instant) {
        if self.is_disconnected() {
            return;
        }
        if self.active_match_id.is_none() {
            self.phase = SpectatorPhase::WaitingForMatch;
            return;
        }
        if self
            .match_ended_at
            .is_some_and(|end| self.current_tick >= end)
        {
            self.phase = SpectatorPhase::MatchEnded;
            return;
        }
        if !self.horizon_received && self.delay_ticks > 0 {
            let elapsed_ticks = self.match_started_at.map_or(0, |started| {
                (now.saturating_duration_since(started).as_secs_f64() * TICKS_PER_SECOND) as u32
            });
            let remaining_ticks = self.delay_ticks.saturating_sub(elapsed_ticks);
            self.phase = SpectatorPhase::BufferingDelay { remaining_ticks };
            return;
        }
        let behind = self.horizon_tick.saturating_sub(self.current_tick);
        if behind > CATCHUP_THRESHOLD_TICKS {
            self.phase = SpectatorPhase::CatchingUp {
                current_tick: self.current_tick,
                target_tick: self.horizon_tick,
            };
        } else {
            self.phase = SpectatorPhase::Live;
        }
    }
}
