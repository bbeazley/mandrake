use std::fmt;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use super::wire::{
    FRAME_HEADER_BYTES, SPECTATOR_PROTOCOL_VERSION, SpectatorFrameSplitter, SpectatorMessage,
    SpectatorWelcome, SpectatorWireError, decode_payload, encode_frame, parse_frame_header,
};

const READ_CHUNK_BYTES: usize = 16 * 1024;
const MAX_POLL_READ_BYTES: usize = 512 * 1024;

#[derive(Debug)]
pub enum SpectatorClientError {
    Io(io::Error),
    Wire(SpectatorWireError),
    Denied(String),
    UnexpectedMessage(&'static str),
    Disconnected,
    Timeout,
}

impl fmt::Display for SpectatorClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "spectator I/O error: {e}"),
            Self::Wire(e) => write!(f, "spectator protocol error: {e}"),
            Self::Denied(reason) => write!(f, "spectator connection denied: {reason}"),
            Self::UnexpectedMessage(kind) => {
                write!(f, "unexpected spectator handshake message: {kind}")
            }
            Self::Disconnected => f.write_str("spectator connection closed"),
            Self::Timeout => f.write_str("spectator connection timed out"),
        }
    }
}

impl std::error::Error for SpectatorClientError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Wire(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for SpectatorClientError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<SpectatorWireError> for SpectatorClientError {
    fn from(e: SpectatorWireError) -> Self {
        Self::Wire(e)
    }
}

pub fn write_frame<W: Write>(
    writer: &mut W,
    msg: &SpectatorMessage,
) -> Result<(), SpectatorClientError> {
    let encoded = encode_frame(msg)?;
    writer.write_all(&encoded)?;
    writer.flush()?;
    Ok(())
}

fn read_exact_before_deadline(
    stream: &mut TcpStream,
    buf: &mut [u8],
    deadline: Instant,
) -> Result<(), SpectatorClientError> {
    let mut filled = 0;
    while filled < buf.len() {
        let now = Instant::now();
        if now >= deadline {
            return Err(SpectatorClientError::Timeout);
        }
        let remaining = deadline
            .saturating_duration_since(now)
            .max(Duration::from_millis(1));
        let _ = stream.set_read_timeout(Some(remaining));
        match stream.read(&mut buf[filled..]) {
            Ok(0) => return Err(SpectatorClientError::Disconnected),
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                if Instant::now() >= deadline {
                    return Err(SpectatorClientError::Timeout);
                }
            }
            Err(e) => return Err(SpectatorClientError::Io(e)),
        }
    }
    Ok(())
}

pub fn read_frame_blocking(
    stream: &mut TcpStream,
    timeout: Duration,
) -> Result<SpectatorMessage, SpectatorClientError> {
    let deadline = Instant::now() + timeout;
    let mut header = [0u8; FRAME_HEADER_BYTES];
    read_exact_before_deadline(stream, &mut header, deadline)?;
    let payload_len = parse_frame_header(&header)?;
    let mut payload = vec![0u8; payload_len];
    read_exact_before_deadline(stream, &mut payload, deadline)?;
    Ok(decode_payload(&payload)?)
}

pub fn read_client_hello(
    stream: &mut TcpStream,
    timeout: Duration,
) -> Result<(u16, String), SpectatorClientError> {
    match read_frame_blocking(stream, timeout)? {
        SpectatorMessage::Hello { version, password } => Ok((version, password)),
        other => Err(SpectatorClientError::UnexpectedMessage(other.kind_name())),
    }
}

pub struct SpectatorClient {
    stream: TcpStream,
    splitter: SpectatorFrameSplitter,
    read_buf: Vec<u8>,
    disconnected: bool,
}

impl SpectatorClient {
    pub fn connect(
        addr: SocketAddr,
        password: &str,
        timeout: Duration,
    ) -> Result<(Self, SpectatorWelcome), SpectatorClientError> {
        let deadline = Instant::now() + timeout;
        let mut stream = TcpStream::connect_timeout(&addr, timeout).map_err(|e| {
            if e.kind() == io::ErrorKind::TimedOut {
                SpectatorClientError::Timeout
            } else {
                SpectatorClientError::Io(e)
            }
        })?;
        let _ = stream.set_nodelay(true);

        let write_remaining = deadline.saturating_duration_since(Instant::now());
        if write_remaining.is_zero() {
            return Err(SpectatorClientError::Timeout);
        }
        let _ = stream.set_write_timeout(Some(write_remaining));
        write_frame(
            &mut stream,
            &SpectatorMessage::Hello {
                version: SPECTATOR_PROTOCOL_VERSION,
                password: password.to_owned(),
            },
        )
        .map_err(|e| match e {
            SpectatorClientError::Io(io_err)
                if matches!(
                    io_err.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                SpectatorClientError::Timeout
            }
            other => other,
        })?;

        let read_remaining = deadline.saturating_duration_since(Instant::now());
        if read_remaining.is_zero() {
            return Err(SpectatorClientError::Timeout);
        }
        let welcome = match read_frame_blocking(&mut stream, read_remaining)? {
            SpectatorMessage::Welcome {
                game_kind,
                delay_ticks,
                server_name,
                match_active,
            } => SpectatorWelcome {
                game_kind,
                delay_ticks,
                server_name,
                match_active,
            },
            SpectatorMessage::Denied { reason } => {
                return Err(SpectatorClientError::Denied(reason));
            }
            other => {
                return Err(SpectatorClientError::UnexpectedMessage(other.kind_name()));
            }
        };

        let _ = stream.set_read_timeout(None);
        let _ = stream.set_write_timeout(None);
        stream.set_nonblocking(true)?;
        Ok((
            Self {
                stream,
                splitter: SpectatorFrameSplitter::new(),
                read_buf: vec![0u8; READ_CHUNK_BYTES],
                disconnected: false,
            },
            welcome,
        ))
    }

    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.stream.peer_addr()
    }

    pub fn poll(&mut self) -> Result<Vec<SpectatorMessage>, SpectatorClientError> {
        let mut messages = Vec::new();
        while let Some(msg) = self.splitter.next_message()? {
            messages.push(msg);
        }

        if !self.disconnected {
            let mut bytes_read = 0usize;
            while bytes_read < MAX_POLL_READ_BYTES {
                let max_read = (MAX_POLL_READ_BYTES - bytes_read).min(self.read_buf.len());
                match self.stream.read(&mut self.read_buf[..max_read]) {
                    Ok(0) => {
                        self.disconnected = true;
                        break;
                    }
                    Ok(n) => {
                        bytes_read += n;
                        self.splitter.push(&self.read_buf[..n])?;
                        while let Some(msg) = self.splitter.next_message()? {
                            messages.push(msg);
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => return Err(SpectatorClientError::Io(e)),
                }
            }
        }

        if messages.is_empty() && self.disconnected {
            return Err(SpectatorClientError::Disconnected);
        }
        Ok(messages)
    }

    pub fn send_ping(&mut self, seq: u32) -> Result<(), SpectatorClientError> {
        if self.disconnected {
            return Err(SpectatorClientError::Disconnected);
        }
        let encoded = encode_frame(&SpectatorMessage::Ping { seq })?;
        let mut written = 0;
        while written < encoded.len() {
            match self.stream.write(&encoded[written..]) {
                Ok(0) => {
                    self.disconnected = true;
                    return Err(SpectatorClientError::Disconnected);
                }
                Ok(n) => written += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(SpectatorClientError::Io(e)),
            }
        }
        Ok(())
    }

    pub fn shutdown(&mut self) {
        self.disconnected = true;
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}
