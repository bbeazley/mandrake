use std::fmt;

use crate::game_kind::GameKind;

pub const SPECTATOR_MAGIC: [u8; 4] = *b"M2SP";
pub const SPECTATOR_PROTOCOL_VERSION: u16 = 1;
pub const FRAME_HEADER_BYTES: usize = 10;
pub const MAX_FRAME_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_BUFFER_BYTES: usize = 4 * 1024 * 1024;

pub const MAX_PASSWORD_LEN: usize = 64;
pub const MAX_SERVER_NAME_LEN: usize = 128;
pub const MAX_REASON_LEN: usize = 256;
pub const MAX_MAP_NAME_LEN: usize = 128;
pub const MAX_PLAYER_NAME_LEN: usize = 64;
pub const MAX_TEAM_NAME_LEN: usize = 64;
pub const MAX_LOBBY_PLAYERS: usize = 64;
pub const MAX_PLUGINS: usize = 64;
pub const MAX_PLUGIN_NAME_LEN: usize = 256;
pub const MAX_PLUGIN_URL_LEN: usize = 512;
pub const MAX_NEW_GAME_DATA_BYTES: usize = 512 * 1024;
pub const MAX_VETS_BYTES: usize = 1024 * 1024;
pub const MAX_COMMANDS_PER_BATCH: usize = 4096;
pub const MAX_COMMAND_PAYLOAD_BYTES: usize = 64 * 1024;

const TAG_HELLO: u8 = 1;
const TAG_WELCOME: u8 = 2;
const TAG_DENIED: u8 = 3;
const TAG_LOBBY_STATUS: u8 = 4;
const TAG_MATCH_START: u8 = 5;
const TAG_COMMAND_BATCH: u8 = 6;
const TAG_HEARTBEAT: u8 = 7;
const TAG_MATCH_END: u8 = 8;
const TAG_PING: u8 = 9;
const TAG_PONG: u8 = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpectatorWelcome {
    pub game_kind: GameKind,
    pub delay_ticks: u32,
    pub server_name: String,
    pub match_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpectatorLobbyPlayer {
    pub name: String,
    pub team_name: String,
    pub primary_color: [u16; 3],
    pub secondary_color: [u16; 3],
    pub is_bot: bool,
    pub ready: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpectatorPluginRef {
    pub checksum: u32,
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpectatorCommand {
    pub kind: u8,
    pub player: u8,
    pub tick: u32,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpectatorMessage {
    Hello {
        version: u16,
        password: String,
    },
    Welcome {
        game_kind: GameKind,
        delay_ticks: u32,
        server_name: String,
        match_active: bool,
    },
    Denied {
        reason: String,
    },
    LobbyStatus {
        map_name: String,
        game_type: i16,
        players: Vec<SpectatorLobbyPlayer>,
        waiting_reason: String,
    },
    MatchStart {
        game_kind: GameKind,
        match_id: u32,
        new_game_data: Vec<u8>,
        vets: Vec<u8>,
        plugins: Vec<SpectatorPluginRef>,
        delay_ticks: u32,
    },
    CommandBatch {
        match_id: u32,
        commands: Vec<SpectatorCommand>,
        horizon_tick: u32,
    },
    Heartbeat {
        match_id: u32,
        horizon_tick: u32,
    },
    MatchEnd {
        match_id: u32,
        end_tick: u32,
    },
    Ping {
        seq: u32,
    },
    Pong {
        seq: u32,
    },
}

impl SpectatorMessage {
    pub const fn kind_name(&self) -> &'static str {
        match self {
            Self::Hello { .. } => "Hello",
            Self::Welcome { .. } => "Welcome",
            Self::Denied { .. } => "Denied",
            Self::LobbyStatus { .. } => "LobbyStatus",
            Self::MatchStart { .. } => "MatchStart",
            Self::CommandBatch { .. } => "CommandBatch",
            Self::Heartbeat { .. } => "Heartbeat",
            Self::MatchEnd { .. } => "MatchEnd",
            Self::Ping { .. } => "Ping",
            Self::Pong { .. } => "Pong",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpectatorWireError {
    InvalidMagic,
    UnsupportedVersion(u16),
    EmptyFrame,
    FrameTooLarge {
        size: usize,
        max: usize,
    },
    BufferOverflow {
        size: usize,
        max: usize,
    },
    Truncated,
    TrailingBytes(usize),
    UnknownTag(u8),
    InvalidGameKind(u8),
    InvalidBool(u8),
    InvalidUtf8,
    LimitExceeded {
        field: &'static str,
        len: usize,
        max: usize,
    },
}

impl fmt::Display for SpectatorWireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMagic => f.write_str("invalid spectator protocol magic"),
            Self::UnsupportedVersion(v) => {
                write!(f, "unsupported spectator protocol version {v}")
            }
            Self::EmptyFrame => f.write_str("spectator frame has zero length"),
            Self::FrameTooLarge { size, max } => {
                write!(f, "spectator frame size {size} exceeds limit {max}")
            }
            Self::BufferOverflow { size, max } => {
                write!(f, "spectator buffer size {size} exceeds limit {max}")
            }
            Self::Truncated => f.write_str("truncated spectator frame"),
            Self::TrailingBytes(n) => {
                write!(f, "spectator frame has {n} unexpected trailing bytes")
            }
            Self::UnknownTag(tag) => write!(f, "unknown spectator message tag {tag}"),
            Self::InvalidGameKind(b) => write!(f, "invalid spectator game kind {b}"),
            Self::InvalidBool(b) => write!(f, "invalid spectator boolean byte {b}"),
            Self::InvalidUtf8 => f.write_str("invalid UTF-8 in spectator string"),
            Self::LimitExceeded { field, len, max } => {
                write!(
                    f,
                    "spectator field '{field}' length {len} exceeds limit {max}"
                )
            }
        }
    }
}

impl std::error::Error for SpectatorWireError {}

fn encode_game_kind(kind: GameKind) -> u8 {
    match kind {
        GameKind::Myth2 => 0,
        GameKind::Tfl => 1,
        GameKind::Myth3 => 2,
    }
}

fn decode_game_kind(byte: u8) -> Result<GameKind, SpectatorWireError> {
    match byte {
        0 => Ok(GameKind::Myth2),
        1 => Ok(GameKind::Tfl),
        2 => Ok(GameKind::Myth3),
        other => Err(SpectatorWireError::InvalidGameKind(other)),
    }
}

fn write_str(
    out: &mut Vec<u8>,
    s: &str,
    field: &'static str,
    max: usize,
) -> Result<(), SpectatorWireError> {
    let bytes = s.as_bytes();
    if bytes.len() > max || bytes.len() > usize::from(u16::MAX) {
        return Err(SpectatorWireError::LimitExceeded {
            field,
            len: bytes.len(),
            max: max.min(usize::from(u16::MAX)),
        });
    }
    out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

fn write_bytes_u32(
    out: &mut Vec<u8>,
    bytes: &[u8],
    field: &'static str,
    max: usize,
) -> Result<(), SpectatorWireError> {
    if bytes.len() > max || bytes.len() > u32::MAX as usize {
        return Err(SpectatorWireError::LimitExceeded {
            field,
            len: bytes.len(),
            max,
        });
    }
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

pub fn encode_frame(msg: &SpectatorMessage) -> Result<Vec<u8>, SpectatorWireError> {
    let mut out = Vec::with_capacity(FRAME_HEADER_BYTES + 64);
    out.extend_from_slice(&SPECTATOR_MAGIC);
    out.extend_from_slice(&SPECTATOR_PROTOCOL_VERSION.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());

    match msg {
        SpectatorMessage::Hello { version, password } => {
            out.push(TAG_HELLO);
            out.extend_from_slice(&version.to_be_bytes());
            write_str(&mut out, password, "password", MAX_PASSWORD_LEN)?;
        }
        SpectatorMessage::Welcome {
            game_kind,
            delay_ticks,
            server_name,
            match_active,
        } => {
            out.push(TAG_WELCOME);
            out.push(encode_game_kind(*game_kind));
            out.extend_from_slice(&delay_ticks.to_be_bytes());
            write_str(&mut out, server_name, "server_name", MAX_SERVER_NAME_LEN)?;
            out.push(u8::from(*match_active));
        }
        SpectatorMessage::Denied { reason } => {
            out.push(TAG_DENIED);
            write_str(&mut out, reason, "reason", MAX_REASON_LEN)?;
        }
        SpectatorMessage::LobbyStatus {
            map_name,
            game_type,
            players,
            waiting_reason,
        } => {
            out.push(TAG_LOBBY_STATUS);
            write_str(&mut out, map_name, "map_name", MAX_MAP_NAME_LEN)?;
            out.extend_from_slice(&game_type.to_be_bytes());
            if players.len() > MAX_LOBBY_PLAYERS {
                return Err(SpectatorWireError::LimitExceeded {
                    field: "players",
                    len: players.len(),
                    max: MAX_LOBBY_PLAYERS,
                });
            }
            out.extend_from_slice(&(players.len() as u16).to_be_bytes());
            for p in players {
                write_str(&mut out, &p.name, "player.name", MAX_PLAYER_NAME_LEN)?;
                write_str(
                    &mut out,
                    &p.team_name,
                    "player.team_name",
                    MAX_TEAM_NAME_LEN,
                )?;
                for c in p.primary_color {
                    out.extend_from_slice(&c.to_be_bytes());
                }
                for c in p.secondary_color {
                    out.extend_from_slice(&c.to_be_bytes());
                }
                out.push(u8::from(p.is_bot));
                out.push(u8::from(p.ready));
            }
            write_str(&mut out, waiting_reason, "waiting_reason", MAX_REASON_LEN)?;
        }
        SpectatorMessage::MatchStart {
            game_kind,
            match_id,
            new_game_data,
            vets,
            plugins,
            delay_ticks,
        } => {
            out.push(TAG_MATCH_START);
            out.push(encode_game_kind(*game_kind));
            out.extend_from_slice(&match_id.to_be_bytes());
            write_bytes_u32(
                &mut out,
                new_game_data,
                "new_game_data",
                MAX_NEW_GAME_DATA_BYTES,
            )?;
            write_bytes_u32(&mut out, vets, "vets", MAX_VETS_BYTES)?;
            if plugins.len() > MAX_PLUGINS {
                return Err(SpectatorWireError::LimitExceeded {
                    field: "plugins",
                    len: plugins.len(),
                    max: MAX_PLUGINS,
                });
            }
            out.extend_from_slice(&(plugins.len() as u16).to_be_bytes());
            for plugin in plugins {
                out.extend_from_slice(&plugin.checksum.to_be_bytes());
                write_str(&mut out, &plugin.name, "plugin.name", MAX_PLUGIN_NAME_LEN)?;
                write_str(&mut out, &plugin.url, "plugin.url", MAX_PLUGIN_URL_LEN)?;
            }
            out.extend_from_slice(&delay_ticks.to_be_bytes());
        }
        SpectatorMessage::CommandBatch {
            match_id,
            commands,
            horizon_tick,
        } => {
            out.push(TAG_COMMAND_BATCH);
            out.extend_from_slice(&match_id.to_be_bytes());
            out.extend_from_slice(&horizon_tick.to_be_bytes());
            if commands.len() > MAX_COMMANDS_PER_BATCH {
                return Err(SpectatorWireError::LimitExceeded {
                    field: "commands",
                    len: commands.len(),
                    max: MAX_COMMANDS_PER_BATCH,
                });
            }
            out.extend_from_slice(&(commands.len() as u16).to_be_bytes());
            for cmd in commands {
                out.push(cmd.kind);
                out.push(cmd.player);
                out.extend_from_slice(&cmd.tick.to_be_bytes());
                write_bytes_u32(
                    &mut out,
                    &cmd.payload,
                    "command.payload",
                    MAX_COMMAND_PAYLOAD_BYTES,
                )?;
            }
        }
        SpectatorMessage::Heartbeat {
            match_id,
            horizon_tick,
        } => {
            out.push(TAG_HEARTBEAT);
            out.extend_from_slice(&match_id.to_be_bytes());
            out.extend_from_slice(&horizon_tick.to_be_bytes());
        }
        SpectatorMessage::MatchEnd { match_id, end_tick } => {
            out.push(TAG_MATCH_END);
            out.extend_from_slice(&match_id.to_be_bytes());
            out.extend_from_slice(&end_tick.to_be_bytes());
        }
        SpectatorMessage::Ping { seq } => {
            out.push(TAG_PING);
            out.extend_from_slice(&seq.to_be_bytes());
        }
        SpectatorMessage::Pong { seq } => {
            out.push(TAG_PONG);
            out.extend_from_slice(&seq.to_be_bytes());
        }
    }

    let payload_len = out.len() - FRAME_HEADER_BYTES;
    if payload_len > MAX_FRAME_BYTES {
        return Err(SpectatorWireError::FrameTooLarge {
            size: payload_len,
            max: MAX_FRAME_BYTES,
        });
    }
    out[6..10].copy_from_slice(&(payload_len as u32).to_be_bytes());
    Ok(out)
}

pub(crate) fn parse_frame_header_with_limit(
    header: &[u8; FRAME_HEADER_BYTES],
    max_frame_bytes: usize,
) -> Result<usize, SpectatorWireError> {
    if header[..4] != SPECTATOR_MAGIC {
        return Err(SpectatorWireError::InvalidMagic);
    }
    let version = u16::from_be_bytes([header[4], header[5]]);
    if version != SPECTATOR_PROTOCOL_VERSION {
        return Err(SpectatorWireError::UnsupportedVersion(version));
    }
    let payload_len = u32::from_be_bytes([header[6], header[7], header[8], header[9]]) as usize;
    if payload_len == 0 {
        return Err(SpectatorWireError::EmptyFrame);
    }
    if payload_len > max_frame_bytes {
        return Err(SpectatorWireError::FrameTooLarge {
            size: payload_len,
            max: max_frame_bytes,
        });
    }
    Ok(payload_len)
}

pub(crate) fn parse_frame_header(
    header: &[u8; FRAME_HEADER_BYTES],
) -> Result<usize, SpectatorWireError> {
    parse_frame_header_with_limit(header, MAX_FRAME_BYTES)
}

pub fn decode_frame(frame: &[u8]) -> Result<SpectatorMessage, SpectatorWireError> {
    if frame.len() < FRAME_HEADER_BYTES {
        return Err(SpectatorWireError::Truncated);
    }
    let header: [u8; FRAME_HEADER_BYTES] = frame[..FRAME_HEADER_BYTES]
        .try_into()
        .map_err(|_| SpectatorWireError::Truncated)?;
    let payload_len = parse_frame_header(&header)?;
    let expected =
        FRAME_HEADER_BYTES
            .checked_add(payload_len)
            .ok_or(SpectatorWireError::FrameTooLarge {
                size: payload_len,
                max: MAX_FRAME_BYTES,
            })?;
    if frame.len() < expected {
        return Err(SpectatorWireError::Truncated);
    }
    if frame.len() > expected {
        return Err(SpectatorWireError::TrailingBytes(frame.len() - expected));
    }
    decode_payload(&frame[FRAME_HEADER_BYTES..expected])
}

pub(crate) fn decode_payload(payload: &[u8]) -> Result<SpectatorMessage, SpectatorWireError> {
    let mut cur = Cursor::new(payload);
    let tag = cur.read_u8()?;
    let msg = match tag {
        TAG_HELLO => {
            let version = cur.read_u16()?;
            let password = cur.read_str("password", MAX_PASSWORD_LEN)?;
            SpectatorMessage::Hello { version, password }
        }
        TAG_WELCOME => {
            let game_kind = decode_game_kind(cur.read_u8()?)?;
            let delay_ticks = cur.read_u32()?;
            let server_name = cur.read_str("server_name", MAX_SERVER_NAME_LEN)?;
            let match_active = cur.read_bool()?;
            SpectatorMessage::Welcome {
                game_kind,
                delay_ticks,
                server_name,
                match_active,
            }
        }
        TAG_DENIED => {
            let reason = cur.read_str("reason", MAX_REASON_LEN)?;
            SpectatorMessage::Denied { reason }
        }
        TAG_LOBBY_STATUS => {
            let map_name = cur.read_str("map_name", MAX_MAP_NAME_LEN)?;
            let game_type = cur.read_i16()?;
            let count = usize::from(cur.read_u16()?);
            if count > MAX_LOBBY_PLAYERS {
                return Err(SpectatorWireError::LimitExceeded {
                    field: "players",
                    len: count,
                    max: MAX_LOBBY_PLAYERS,
                });
            }
            let mut players = Vec::with_capacity(count.min(cur.remaining() / 18));
            for _ in 0..count {
                let name = cur.read_str("player.name", MAX_PLAYER_NAME_LEN)?;
                let team_name = cur.read_str("player.team_name", MAX_TEAM_NAME_LEN)?;
                let primary_color = [cur.read_u16()?, cur.read_u16()?, cur.read_u16()?];
                let secondary_color = [cur.read_u16()?, cur.read_u16()?, cur.read_u16()?];
                let is_bot = cur.read_bool()?;
                let ready = cur.read_bool()?;
                players.push(SpectatorLobbyPlayer {
                    name,
                    team_name,
                    primary_color,
                    secondary_color,
                    is_bot,
                    ready,
                });
            }
            let waiting_reason = cur.read_str("waiting_reason", MAX_REASON_LEN)?;
            SpectatorMessage::LobbyStatus {
                map_name,
                game_type,
                players,
                waiting_reason,
            }
        }
        TAG_MATCH_START => {
            let game_kind = decode_game_kind(cur.read_u8()?)?;
            let match_id = cur.read_u32()?;
            let new_game_data = cur.read_bytes_u32("new_game_data", MAX_NEW_GAME_DATA_BYTES)?;
            let vets = cur.read_bytes_u32("vets", MAX_VETS_BYTES)?;
            let count = usize::from(cur.read_u16()?);
            if count > MAX_PLUGINS {
                return Err(SpectatorWireError::LimitExceeded {
                    field: "plugins",
                    len: count,
                    max: MAX_PLUGINS,
                });
            }
            let mut plugins = Vec::with_capacity(count.min(cur.remaining() / 8));
            for _ in 0..count {
                let checksum = cur.read_u32()?;
                let name = cur.read_str("plugin.name", MAX_PLUGIN_NAME_LEN)?;
                let url = cur.read_str("plugin.url", MAX_PLUGIN_URL_LEN)?;
                plugins.push(SpectatorPluginRef {
                    checksum,
                    name,
                    url,
                });
            }
            let delay_ticks = cur.read_u32()?;
            SpectatorMessage::MatchStart {
                game_kind,
                match_id,
                new_game_data,
                vets,
                plugins,
                delay_ticks,
            }
        }
        TAG_COMMAND_BATCH => {
            let match_id = cur.read_u32()?;
            let horizon_tick = cur.read_u32()?;
            let count = usize::from(cur.read_u16()?);
            if count > MAX_COMMANDS_PER_BATCH {
                return Err(SpectatorWireError::LimitExceeded {
                    field: "commands",
                    len: count,
                    max: MAX_COMMANDS_PER_BATCH,
                });
            }
            let mut commands = Vec::with_capacity(count.min(cur.remaining() / 10));
            for _ in 0..count {
                let kind = cur.read_u8()?;
                let player = cur.read_u8()?;
                let tick = cur.read_u32()?;
                let payload = cur.read_bytes_u32("command.payload", MAX_COMMAND_PAYLOAD_BYTES)?;
                commands.push(SpectatorCommand {
                    kind,
                    player,
                    tick,
                    payload,
                });
            }
            SpectatorMessage::CommandBatch {
                match_id,
                commands,
                horizon_tick,
            }
        }
        TAG_HEARTBEAT => {
            let match_id = cur.read_u32()?;
            let horizon_tick = cur.read_u32()?;
            SpectatorMessage::Heartbeat {
                match_id,
                horizon_tick,
            }
        }
        TAG_MATCH_END => {
            let match_id = cur.read_u32()?;
            let end_tick = cur.read_u32()?;
            SpectatorMessage::MatchEnd { match_id, end_tick }
        }
        TAG_PING => {
            let seq = cur.read_u32()?;
            SpectatorMessage::Ping { seq }
        }
        TAG_PONG => {
            let seq = cur.read_u32()?;
            SpectatorMessage::Pong { seq }
        }
        other => return Err(SpectatorWireError::UnknownTag(other)),
    };
    if cur.remaining() != 0 {
        return Err(SpectatorWireError::TrailingBytes(cur.remaining()));
    }
    Ok(msg)
}

#[derive(Debug)]
pub struct SpectatorFrameSplitter {
    buf: Vec<u8>,
    read_pos: usize,
    max_buffer_bytes: usize,
    max_frame_bytes: usize,
}

impl Default for SpectatorFrameSplitter {
    fn default() -> Self {
        Self::new()
    }
}

impl SpectatorFrameSplitter {
    pub fn new() -> Self {
        Self::with_limits(MAX_BUFFER_BYTES, MAX_FRAME_BYTES)
    }

    pub fn with_limits(max_buffer_bytes: usize, max_frame_bytes: usize) -> Self {
        Self {
            buf: Vec::new(),
            read_pos: 0,
            max_buffer_bytes,
            max_frame_bytes: max_frame_bytes.min(MAX_FRAME_BYTES),
        }
    }

    pub fn buffered_len(&self) -> usize {
        self.buf.len().saturating_sub(self.read_pos)
    }

    pub fn is_empty(&self) -> bool {
        self.read_pos >= self.buf.len()
    }

    pub fn clear(&mut self) {
        self.buf.clear();
        self.read_pos = 0;
    }

    fn compact(&mut self) {
        if self.read_pos == 0 {
            return;
        }
        if self.read_pos >= self.buf.len() {
            self.buf.clear();
        } else {
            self.buf.copy_within(self.read_pos.., 0);
            self.buf.truncate(self.buf.len() - self.read_pos);
        }
        self.read_pos = 0;
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<(), SpectatorWireError> {
        let new_len = self.buffered_len().saturating_add(bytes.len());
        if new_len > self.max_buffer_bytes {
            return Err(SpectatorWireError::BufferOverflow {
                size: new_len,
                max: self.max_buffer_bytes,
            });
        }
        if self.read_pos > 0
            && (self.read_pos >= self.buf.len()
                || self.buf.len().saturating_add(bytes.len()) > self.max_buffer_bytes)
        {
            self.compact();
        }
        self.buf.extend_from_slice(bytes);
        Ok(())
    }

    pub fn next_message(&mut self) -> Result<Option<SpectatorMessage>, SpectatorWireError> {
        let unread = &self.buf[self.read_pos..];
        if unread.len() < FRAME_HEADER_BYTES {
            let magic_check = unread.len().min(SPECTATOR_MAGIC.len());
            if unread[..magic_check] != SPECTATOR_MAGIC[..magic_check] {
                return Err(SpectatorWireError::InvalidMagic);
            }
            return Ok(None);
        }
        let header: [u8; FRAME_HEADER_BYTES] = unread[..FRAME_HEADER_BYTES]
            .try_into()
            .map_err(|_| SpectatorWireError::Truncated)?;
        let payload_len = parse_frame_header_with_limit(&header, self.max_frame_bytes)?;
        let total = FRAME_HEADER_BYTES + payload_len;
        if unread.len() < total {
            return Ok(None);
        }
        let payload_start = self.read_pos + FRAME_HEADER_BYTES;
        let payload_end = self.read_pos + total;
        let res = decode_payload(&self.buf[payload_start..payload_end]);
        self.read_pos = payload_end;
        if self.read_pos >= self.buf.len() {
            self.buf.clear();
            self.read_pos = 0;
        } else if self.read_pos >= 4096 && self.read_pos * 2 >= self.buf.len() {
            self.compact();
        }
        res.map(Some)
    }
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn read_slice(&mut self, len: usize) -> Result<&'a [u8], SpectatorWireError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or(SpectatorWireError::Truncated)?;
        if end > self.data.len() {
            return Err(SpectatorWireError::Truncated);
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, SpectatorWireError> {
        Ok(self.read_slice(1)?[0])
    }

    fn read_bool(&mut self) -> Result<bool, SpectatorWireError> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(SpectatorWireError::InvalidBool(other)),
        }
    }

    fn read_u16(&mut self) -> Result<u16, SpectatorWireError> {
        let s = self.read_slice(2)?;
        Ok(u16::from_be_bytes([s[0], s[1]]))
    }

    fn read_i16(&mut self) -> Result<i16, SpectatorWireError> {
        let s = self.read_slice(2)?;
        Ok(i16::from_be_bytes([s[0], s[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, SpectatorWireError> {
        let s = self.read_slice(4)?;
        Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn read_str(&mut self, field: &'static str, max: usize) -> Result<String, SpectatorWireError> {
        let len = usize::from(self.read_u16()?);
        if len > max {
            return Err(SpectatorWireError::LimitExceeded { field, len, max });
        }
        let bytes = self.read_slice(len)?;
        let s = std::str::from_utf8(bytes).map_err(|_| SpectatorWireError::InvalidUtf8)?;
        Ok(s.to_owned())
    }

    fn read_bytes_u32(
        &mut self,
        field: &'static str,
        max: usize,
    ) -> Result<Vec<u8>, SpectatorWireError> {
        let len = self.read_u32()? as usize;
        if len > max {
            return Err(SpectatorWireError::LimitExceeded { field, len, max });
        }
        Ok(self.read_slice(len)?.to_vec())
    }
}
