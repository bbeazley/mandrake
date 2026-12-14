use std::fmt;
#[cfg(not(target_arch = "wasm32"))]
use std::fs::File;
#[cfg(not(target_arch = "wasm32"))]
use std::io::{self, Read, Write};
#[cfg(not(target_arch = "wasm32"))]
use std::net::{Shutdown, SocketAddr, TcpStream};
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Mutex, RwLock};
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;

use mandrake_common::plugin_registry::{
    DEFAULT_PLUGIN_MAX_DOWNLOAD_BYTES, MAX_PEER_PLUGIN_NAME_LEN,
};
#[cfg(not(target_arch = "wasm32"))]
use mandrake_common::plugin_registry::{
    is_protected_stock_archive_name, sanitize_peer_plugin_filename,
};
#[cfg(not(target_arch = "wasm32"))]
use mandrake_common::report::{Sha256, hex_encode};

pub const M2PT_MAGIC: [u8; 4] = *b"M2PT";
pub const M2PT_VERSION: u8 = 1;
pub const M2PT_QUERY_TIMEOUT: Duration = Duration::from_secs(2);
pub const M2PT_HEADER_TIMEOUT: Duration = Duration::from_secs(5);
pub const M2PT_TRANSFER_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
pub const M2PT_PEEK_GRACE: Duration = Duration::from_millis(80);
pub const M2PT_MAX_PENDING_PEEK_CONNS: usize = 32;
pub const M2PT_MAX_QUERY_CHECKSUMS: usize = 32;
pub const M2PT_MAX_OFFER_PLUGINS: usize = 32;
pub const M2PT_MAX_ERROR_LEN: usize = 256;
pub const M2PT_DEFAULT_MAX_CONCURRENT_UPLOADS: usize = 2;
pub const M2PT_MAX_CONCURRENT_HANDLERS: usize = 8;
pub const M2PT_DEFAULT_MAX_BYTES: u64 = DEFAULT_PLUGIN_MAX_DOWNLOAD_BYTES;
pub const M2PT_DEFAULT_MAX_UPLOAD_BYTES_PER_SEC: u64 = 16 * 1024 * 1024;
#[cfg(not(target_arch = "wasm32"))]
const CHUNK_SIZE: usize = 32 * 1024;

const OP_QUERY: u8 = 1;
const OP_FETCH: u8 = 2;

const STATUS_OFFER: u8 = 0;
const STATUS_FILE_DATA: u8 = 1;
const STATUS_ERROR: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PeerTransferErrorCode {
    PeerUploadsDisabled = 1,
    Busy = 2,
    NotFound = 3,
    NotAllowedStockOrPatch = 4,
    TooLarge = 5,
    BadRequest = 6,
    UnsupportedVersion = 7,
    IoError = 8,
}

impl PeerTransferErrorCode {
    #[cfg(not(target_arch = "wasm32"))]
    fn from_byte(b: u8) -> Option<Self> {
        match b {
            1 => Some(Self::PeerUploadsDisabled),
            2 => Some(Self::Busy),
            3 => Some(Self::NotFound),
            4 => Some(Self::NotAllowedStockOrPatch),
            5 => Some(Self::TooLarge),
            6 => Some(Self::BadRequest),
            7 => Some(Self::UnsupportedVersion),
            8 => Some(Self::IoError),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferedPlugin {
    pub name: String,
    pub checksum: u32,
    pub size_bytes: u64,
    pub sha256: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerRequest {
    Query { checksums: Vec<u32> },
    Fetch { checksum: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerResponse {
    Offer {
        plugins: Vec<OfferedPlugin>,
    },
    FileData {
        checksum: u32,
        size_bytes: u64,
        sha256: [u8; 32],
    },
    Error {
        code: PeerTransferErrorCode,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerTransferError {
    UnsupportedHost,
    Remote {
        code: PeerTransferErrorCode,
        message: String,
    },
    Protocol(String),
    UnsafeFilename(String),
    ProtectedArchive(String),
    TooLarge {
        size_bytes: u64,
        max_bytes: u64,
    },
    Sha256Mismatch {
        expected: String,
        actual: String,
    },
    Cancelled,
    Io(String),
}

impl fmt::Display for PeerTransferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedHost => write!(f, "host does not support direct peer plugin transfer"),
            Self::Remote { code, message } => {
                if message.is_empty() {
                    write!(f, "host refused plugin transfer ({code:?})")
                } else {
                    write!(f, "{message}")
                }
            }
            Self::Protocol(msg) => write!(f, "peer transfer protocol error: {msg}"),
            Self::UnsafeFilename(name) => write!(f, "refused unsafe plugin filename `{name}`"),
            Self::ProtectedArchive(name) => {
                write!(f, "refused protected stock or patch archive `{name}`")
            }
            Self::TooLarge {
                size_bytes,
                max_bytes,
            } => write!(
                f,
                "plugin size {size_bytes} bytes exceeds cap of {max_bytes} bytes"
            ),
            Self::Sha256Mismatch { expected, actual } => {
                write!(f, "SHA-256 mismatch: got {actual}, expected {expected}")
            }
            Self::Cancelled => write!(f, "cancelled"),
            Self::Io(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for PeerTransferError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerPluginServerConfig {
    pub allow_peer_uploads: bool,
    pub max_plugin_bytes: u64,
    pub max_concurrent_uploads: usize,
    pub max_upload_bytes_per_sec: u64,
}

impl Default for PeerPluginServerConfig {
    fn default() -> Self {
        Self {
            allow_peer_uploads: false,
            max_plugin_bytes: M2PT_DEFAULT_MAX_BYTES,
            max_concurrent_uploads: M2PT_DEFAULT_MAX_CONCURRENT_UPLOADS,
            max_upload_bytes_per_sec: M2PT_DEFAULT_MAX_UPLOAD_BYTES_PER_SEC,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchSummary {
    pub bytes_written: u64,
    pub sha256: [u8; 32],
}

pub fn encode_request(req: &PeerRequest) -> Result<Vec<u8>, PeerTransferError> {
    let mut out = Vec::with_capacity(6 + 1 + M2PT_MAX_QUERY_CHECKSUMS * 4);
    out.extend_from_slice(&M2PT_MAGIC);
    out.push(M2PT_VERSION);
    match req {
        PeerRequest::Query { checksums } => {
            if checksums.len() > M2PT_MAX_QUERY_CHECKSUMS {
                return Err(PeerTransferError::Protocol(format!(
                    "query count {} exceeds limit {}",
                    checksums.len(),
                    M2PT_MAX_QUERY_CHECKSUMS
                )));
            }
            out.push(OP_QUERY);
            out.push(checksums.len() as u8);
            for &c in checksums {
                out.extend_from_slice(&c.to_be_bytes());
            }
        }
        PeerRequest::Fetch { checksum } => {
            out.push(OP_FETCH);
            out.extend_from_slice(&checksum.to_be_bytes());
        }
    }
    Ok(out)
}

pub fn encode_response(resp: &PeerResponse) -> Result<Vec<u8>, PeerTransferError> {
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(&M2PT_MAGIC);
    out.push(M2PT_VERSION);
    match resp {
        PeerResponse::Offer { plugins } => {
            if plugins.len() > M2PT_MAX_OFFER_PLUGINS {
                return Err(PeerTransferError::Protocol(format!(
                    "offer count {} exceeds limit {}",
                    plugins.len(),
                    M2PT_MAX_OFFER_PLUGINS
                )));
            }
            out.push(STATUS_OFFER);
            out.push(plugins.len() as u8);
            for p in plugins {
                let name_bytes = p.name.as_bytes();
                if name_bytes.is_empty() || name_bytes.len() > MAX_PEER_PLUGIN_NAME_LEN {
                    return Err(PeerTransferError::UnsafeFilename(p.name.clone()));
                }
                out.push(name_bytes.len() as u8);
                out.extend_from_slice(name_bytes);
                out.extend_from_slice(&p.checksum.to_be_bytes());
                out.extend_from_slice(&p.size_bytes.to_be_bytes());
                out.extend_from_slice(&p.sha256);
            }
        }
        PeerResponse::FileData {
            checksum,
            size_bytes,
            sha256,
        } => {
            out.push(STATUS_FILE_DATA);
            out.extend_from_slice(&checksum.to_be_bytes());
            out.extend_from_slice(&size_bytes.to_be_bytes());
            out.extend_from_slice(sha256);
        }
        PeerResponse::Error { code, message } => {
            out.push(STATUS_ERROR);
            out.push(*code as u8);
            let mut truncated = message.as_str();
            while truncated.len() > M2PT_MAX_ERROR_LEN {
                let last = truncated
                    .char_indices()
                    .next_back()
                    .map_or(0, |(idx, _)| idx);
                truncated = &truncated[..last];
            }
            out.extend_from_slice(&(truncated.len() as u16).to_be_bytes());
            out.extend_from_slice(truncated.as_bytes());
        }
    }
    Ok(out)
}

#[cfg(not(target_arch = "wasm32"))]
fn read_response_head_or_unsupported<R: Read>(
    r: &mut R,
    head: &mut [u8; 6],
) -> Result<(), PeerTransferError> {
    let mut filled = 0;
    while filled < head.len() {
        match r.read(&mut head[filled..]) {
            Ok(0) => return Err(PeerTransferError::UnsupportedHost),
            Ok(n) => {
                filled += n;
                let magic_len = filled.min(M2PT_MAGIC.len());
                if head[..magic_len] != M2PT_MAGIC[..magic_len] {
                    return Err(PeerTransferError::UnsupportedHost);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::BrokenPipe
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                ) =>
            {
                return Err(PeerTransferError::UnsupportedHost);
            }
            Err(e) => return Err(PeerTransferError::Io(e.to_string())),
        }
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn read_request<R: Read>(r: &mut R) -> Result<PeerRequest, (PeerTransferErrorCode, String)> {
    let mut head = [0u8; 6];
    r.read_exact(&mut head).map_err(|e| {
        (
            PeerTransferErrorCode::BadRequest,
            format!("short header: {e}"),
        )
    })?;
    if head[..4] != M2PT_MAGIC {
        return Err((
            PeerTransferErrorCode::BadRequest,
            "invalid magic".to_owned(),
        ));
    }
    if head[4] != M2PT_VERSION {
        return Err((
            PeerTransferErrorCode::UnsupportedVersion,
            format!("unsupported M2PT version {}", head[4]),
        ));
    }
    match head[5] {
        OP_QUERY => {
            let mut count_buf = [0u8; 1];
            r.read_exact(&mut count_buf).map_err(|e| {
                (
                    PeerTransferErrorCode::BadRequest,
                    format!("short query: {e}"),
                )
            })?;
            let count = usize::from(count_buf[0]);
            if count == 0 || count > M2PT_MAX_QUERY_CHECKSUMS {
                return Err((
                    PeerTransferErrorCode::BadRequest,
                    format!("invalid query count {count}"),
                ));
            }
            let mut raw = vec![0u8; count * 4];
            r.read_exact(&mut raw).map_err(|e| {
                (
                    PeerTransferErrorCode::BadRequest,
                    format!("short checksums: {e}"),
                )
            })?;
            let (chunks, _) = raw.as_chunks::<4>();
            let checksums = chunks.iter().copied().map(u32::from_be_bytes).collect();
            Ok(PeerRequest::Query { checksums })
        }
        OP_FETCH => {
            let mut raw = [0u8; 4];
            r.read_exact(&mut raw).map_err(|e| {
                (
                    PeerTransferErrorCode::BadRequest,
                    format!("short fetch: {e}"),
                )
            })?;
            Ok(PeerRequest::Fetch {
                checksum: u32::from_be_bytes(raw),
            })
        }
        other => Err((
            PeerTransferErrorCode::BadRequest,
            format!("unknown opcode {other}"),
        )),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn read_response_header<R: Read>(r: &mut R) -> Result<PeerResponse, PeerTransferError> {
    let mut head = [0u8; 6];
    read_response_head_or_unsupported(r, &mut head)?;
    if head[..4] != M2PT_MAGIC {
        return Err(PeerTransferError::UnsupportedHost);
    }
    if head[4] != M2PT_VERSION {
        return Err(PeerTransferError::Protocol(format!(
            "unsupported M2PT version {}",
            head[4]
        )));
    }
    match head[5] {
        STATUS_OFFER => {
            let mut count_buf = [0u8; 1];
            r.read_exact(&mut count_buf)
                .map_err(|e| PeerTransferError::Protocol(format!("short offer count: {e}")))?;
            let count = usize::from(count_buf[0]);
            if count > M2PT_MAX_OFFER_PLUGINS {
                return Err(PeerTransferError::Protocol(format!(
                    "offer count {count} exceeds limit {M2PT_MAX_OFFER_PLUGINS}"
                )));
            }
            let mut plugins = Vec::with_capacity(count);
            for _ in 0..count {
                let mut len_buf = [0u8; 1];
                r.read_exact(&mut len_buf)
                    .map_err(|e| PeerTransferError::Protocol(format!("short name len: {e}")))?;
                let name_len = usize::from(len_buf[0]);
                if name_len == 0 || name_len > MAX_PEER_PLUGIN_NAME_LEN {
                    return Err(PeerTransferError::Protocol(format!(
                        "invalid plugin name length {name_len}"
                    )));
                }
                let mut name_bytes = vec![0u8; name_len];
                r.read_exact(&mut name_bytes)
                    .map_err(|e| PeerTransferError::Protocol(format!("short name: {e}")))?;
                let name = String::from_utf8(name_bytes)
                    .map_err(|_| PeerTransferError::Protocol("non-UTF8 plugin name".to_owned()))?;
                if is_protected_stock_archive_name(&name) {
                    return Err(PeerTransferError::ProtectedArchive(name));
                }
                let clean_name = sanitize_peer_plugin_filename(&name)
                    .map_err(|_| PeerTransferError::UnsafeFilename(name.clone()))?;
                let mut meta = [0u8; 4 + 8 + 32];
                r.read_exact(&mut meta)
                    .map_err(|e| PeerTransferError::Protocol(format!("short offer meta: {e}")))?;
                let checksum = u32::from_be_bytes([meta[0], meta[1], meta[2], meta[3]]);
                let size_bytes = u64::from_be_bytes([
                    meta[4], meta[5], meta[6], meta[7], meta[8], meta[9], meta[10], meta[11],
                ]);
                let mut sha256 = [0u8; 32];
                sha256.copy_from_slice(&meta[12..44]);
                plugins.push(OfferedPlugin {
                    name: clean_name,
                    checksum,
                    size_bytes,
                    sha256,
                });
            }
            Ok(PeerResponse::Offer { plugins })
        }
        STATUS_FILE_DATA => {
            let mut meta = [0u8; 4 + 8 + 32];
            r.read_exact(&mut meta)
                .map_err(|e| PeerTransferError::Protocol(format!("short file header: {e}")))?;
            let checksum = u32::from_be_bytes([meta[0], meta[1], meta[2], meta[3]]);
            let size_bytes = u64::from_be_bytes([
                meta[4], meta[5], meta[6], meta[7], meta[8], meta[9], meta[10], meta[11],
            ]);
            let mut sha256 = [0u8; 32];
            sha256.copy_from_slice(&meta[12..44]);
            Ok(PeerResponse::FileData {
                checksum,
                size_bytes,
                sha256,
            })
        }
        STATUS_ERROR => {
            let mut err_head = [0u8; 3];
            r.read_exact(&mut err_head)
                .map_err(|e| PeerTransferError::Protocol(format!("short error header: {e}")))?;
            let code = PeerTransferErrorCode::from_byte(err_head[0]).ok_or_else(|| {
                PeerTransferError::Protocol(format!("unknown error code {}", err_head[0]))
            })?;
            let msg_len = usize::from(u16::from_be_bytes([err_head[1], err_head[2]]));
            if msg_len > M2PT_MAX_ERROR_LEN {
                return Err(PeerTransferError::Protocol(format!(
                    "error message length {msg_len} exceeds limit {M2PT_MAX_ERROR_LEN}"
                )));
            }
            let mut msg_bytes = vec![0u8; msg_len];
            r.read_exact(&mut msg_bytes)
                .map_err(|e| PeerTransferError::Protocol(format!("short error body: {e}")))?;
            let message = String::from_utf8_lossy(&msg_bytes).into_owned();
            Ok(PeerResponse::Error { code, message })
        }
        other => Err(PeerTransferError::Protocol(format!(
            "unknown response status {other}"
        ))),
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSharedPlugin {
    pub name: String,
    pub checksum: u32,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub sha256: [u8; 32],
}

#[cfg(not(target_arch = "wasm32"))]
impl HostSharedPlugin {
    pub fn from_path(
        name: String,
        checksum: u32,
        path: PathBuf,
        max_bytes: u64,
    ) -> Result<Self, PeerTransferError> {
        if checksum == 0 || checksum == u32::MAX {
            return Err(PeerTransferError::Protocol(format!(
                "invalid plugin checksum 0x{checksum:08x}"
            )));
        }
        if is_protected_stock_archive_name(&name) {
            return Err(PeerTransferError::ProtectedArchive(name));
        }
        let clean_name = sanitize_peer_plugin_filename(&name)
            .map_err(|_| PeerTransferError::UnsafeFilename(name))?;
        let file = File::open(&path).map_err(|e| PeerTransferError::Io(e.to_string()))?;
        let meta = file
            .metadata()
            .map_err(|e| PeerTransferError::Io(e.to_string()))?;
        if !meta.is_file() {
            return Err(PeerTransferError::Io(format!(
                "{} is not a regular file",
                path.display()
            )));
        }
        let size_bytes = meta.len();
        if size_bytes == 0 || size_bytes > max_bytes {
            return Err(PeerTransferError::TooLarge {
                size_bytes,
                max_bytes,
            });
        }
        let mut hasher = Sha256::new();
        let mut reader = io::BufReader::new(file);
        let mut buf = [0u8; CHUNK_SIZE];
        let mut total = 0u64;
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| PeerTransferError::Io(e.to_string()))?;
            if n == 0 {
                break;
            }
            total = total.saturating_add(n as u64);
            if total > max_bytes {
                return Err(PeerTransferError::TooLarge {
                    size_bytes: total,
                    max_bytes,
                });
            }
            hasher.update(&buf[..n]);
        }
        Ok(Self {
            name: clean_name,
            checksum,
            path,
            size_bytes: total,
            sha256: hasher.finalize(),
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub struct PeerPluginHostState {
    config: RwLock<PeerPluginServerConfig>,
    active_plugins: RwLock<Vec<HostSharedPlugin>>,
    active_handlers: AtomicUsize,
    active_transfers: AtomicUsize,
    shutdown: AtomicBool,
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for PeerPluginHostState {
    fn default() -> Self {
        Self::new(PeerPluginServerConfig::default())
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl PeerPluginHostState {
    pub fn new(config: PeerPluginServerConfig) -> Self {
        Self {
            config: RwLock::new(config),
            active_plugins: RwLock::new(Vec::new()),
            active_handlers: AtomicUsize::new(0),
            active_transfers: AtomicUsize::new(0),
            shutdown: AtomicBool::new(false),
        }
    }

    pub fn set_config(&self, config: PeerPluginServerConfig) {
        *self.config.write().unwrap_or_else(|e| e.into_inner()) = config;
    }

    pub fn config(&self) -> PeerPluginServerConfig {
        self.config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_active_plugins(&self, plugins: Vec<HostSharedPlugin>) {
        let filtered = plugins
            .into_iter()
            .filter(|p| {
                p.checksum != 0
                    && p.checksum != u32::MAX
                    && !is_protected_stock_archive_name(&p.name)
                    && sanitize_peer_plugin_filename(&p.name).is_ok()
                    && p.size_bytes > 0
            })
            .collect();
        *self
            .active_plugins
            .write()
            .unwrap_or_else(|e| e.into_inner()) = filtered;
    }

    pub fn signal_shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct SlotGuard<'a>(&'a AtomicUsize);

#[cfg(not(target_arch = "wasm32"))]
impl<'a> SlotGuard<'a> {
    fn try_acquire(counter: &'a AtomicUsize, limit: usize) -> Option<Self> {
        counter
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < limit).then_some(n + 1)
            })
            .ok()
            .map(|_| Self(counter))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for SlotGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn write_error(stream: &mut TcpStream, code: PeerTransferErrorCode, message: impl Into<String>) {
    if let Ok(bytes) = encode_response(&PeerResponse::Error {
        code,
        message: message.into(),
    }) {
        let _ = stream.write_all(&bytes);
        let _ = stream.flush();
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn handle_incoming_m2pt(mut stream: TcpStream, state: &Arc<PeerPluginHostState>) {
    if state.shutdown.load(Ordering::Acquire) {
        let _ = stream.shutdown(Shutdown::Both);
        return;
    }
    let _handler_guard =
        match SlotGuard::try_acquire(&state.active_handlers, M2PT_MAX_CONCURRENT_HANDLERS) {
            Some(g) => g,
            None => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_write_timeout(Some(M2PT_QUERY_TIMEOUT));
                write_error(
                    &mut stream,
                    PeerTransferErrorCode::Busy,
                    "peer plugin server is busy",
                );
                let _ = stream.shutdown(Shutdown::Both);
                return;
            }
        };
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(M2PT_HEADER_TIMEOUT));
    let _ = stream.set_write_timeout(Some(M2PT_TRANSFER_IDLE_TIMEOUT));

    let req = match read_request(&mut stream) {
        Ok(req) => req,
        Err((code, msg)) => {
            write_error(&mut stream, code, msg);
            let _ = stream.shutdown(Shutdown::Both);
            return;
        }
    };

    let cfg = state.config();
    if !cfg.allow_peer_uploads {
        write_error(
            &mut stream,
            PeerTransferErrorCode::PeerUploadsDisabled,
            "host has disabled peer plugin uploads",
        );
        let _ = stream.shutdown(Shutdown::Both);
        return;
    }

    match req {
        PeerRequest::Query { checksums } => {
            let active = state
                .active_plugins
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let mut offered = Vec::new();
            for cksum in checksums {
                if cksum == 0 || cksum == u32::MAX {
                    continue;
                }
                if let Some(entry) = active.iter().find(|p| p.checksum == cksum) {
                    if is_protected_stock_archive_name(&entry.name)
                        || sanitize_peer_plugin_filename(&entry.name).is_err()
                    {
                        continue;
                    }
                    if entry.size_bytes == 0 || entry.size_bytes > cfg.max_plugin_bytes {
                        continue;
                    }
                    if let Ok(meta) = std::fs::metadata(&entry.path)
                        && meta.is_file()
                        && meta.len() == entry.size_bytes
                        && !offered
                            .iter()
                            .any(|o: &OfferedPlugin| o.checksum == entry.checksum)
                    {
                        offered.push(OfferedPlugin {
                            name: entry.name.clone(),
                            checksum: entry.checksum,
                            size_bytes: entry.size_bytes,
                            sha256: entry.sha256,
                        });
                        if offered.len() >= M2PT_MAX_OFFER_PLUGINS {
                            break;
                        }
                    }
                }
            }
            if let Ok(bytes) = encode_response(&PeerResponse::Offer { plugins: offered }) {
                let _ = stream.write_all(&bytes);
                let _ = stream.flush();
            }
        }
        PeerRequest::Fetch { checksum } => {
            if checksum == 0 || checksum == u32::MAX {
                write_error(
                    &mut stream,
                    PeerTransferErrorCode::NotFound,
                    "invalid plugin checksum",
                );
                let _ = stream.shutdown(Shutdown::Both);
                return;
            }
            let entry = state
                .active_plugins
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .find(|p| p.checksum == checksum)
                .cloned();
            let Some(entry) = entry else {
                write_error(
                    &mut stream,
                    PeerTransferErrorCode::NotFound,
                    "requested plugin is not active in this lobby",
                );
                let _ = stream.shutdown(Shutdown::Both);
                return;
            };
            if is_protected_stock_archive_name(&entry.name)
                || sanitize_peer_plugin_filename(&entry.name).is_err()
            {
                write_error(
                    &mut stream,
                    PeerTransferErrorCode::NotAllowedStockOrPatch,
                    "protected archive cannot be transferred",
                );
                let _ = stream.shutdown(Shutdown::Both);
                return;
            }
            if entry.size_bytes == 0 || entry.size_bytes > cfg.max_plugin_bytes {
                write_error(
                    &mut stream,
                    PeerTransferErrorCode::TooLarge,
                    format!(
                        "plugin size {} exceeds server limit {}",
                        entry.size_bytes, cfg.max_plugin_bytes
                    ),
                );
                let _ = stream.shutdown(Shutdown::Both);
                return;
            }
            let _transfer_guard =
                match SlotGuard::try_acquire(&state.active_transfers, cfg.max_concurrent_uploads) {
                    Some(g) => g,
                    None => {
                        write_error(
                            &mut stream,
                            PeerTransferErrorCode::Busy,
                            "host peer upload concurrency limit reached",
                        );
                        let _ = stream.shutdown(Shutdown::Both);
                        return;
                    }
                };
            let mut file = match File::open(&entry.path) {
                Ok(f) => f,
                Err(e) => {
                    write_error(
                        &mut stream,
                        PeerTransferErrorCode::IoError,
                        format!("failed to open plugin: {e}"),
                    );
                    let _ = stream.shutdown(Shutdown::Both);
                    return;
                }
            };
            let meta_ok = file
                .metadata()
                .ok()
                .is_some_and(|m| m.is_file() && m.len() == entry.size_bytes);
            if !meta_ok {
                write_error(
                    &mut stream,
                    PeerTransferErrorCode::IoError,
                    "plugin file changed on disk",
                );
                let _ = stream.shutdown(Shutdown::Both);
                return;
            }
            let header = match encode_response(&PeerResponse::FileData {
                checksum: entry.checksum,
                size_bytes: entry.size_bytes,
                sha256: entry.sha256,
            }) {
                Ok(h) => h,
                Err(_) => {
                    let _ = stream.shutdown(Shutdown::Both);
                    return;
                }
            };
            if stream.write_all(&header).is_err() {
                let _ = stream.shutdown(Shutdown::Both);
                return;
            }
            let start = Instant::now();
            let mut sent_bytes = 0u64;
            let mut buf = [0u8; CHUNK_SIZE];
            while sent_bytes < entry.size_bytes {
                if state.shutdown.load(Ordering::Acquire) {
                    break;
                }
                let want = usize::try_from(entry.size_bytes - sent_bytes)
                    .unwrap_or(CHUNK_SIZE)
                    .min(CHUNK_SIZE);
                let n = match file.read(&mut buf[..want]) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                if stream.write_all(&buf[..n]).is_err() {
                    break;
                }
                sent_bytes = sent_bytes.saturating_add(n as u64);
                if cfg.max_upload_bytes_per_sec > 0 {
                    let expected_secs = sent_bytes as f64 / cfg.max_upload_bytes_per_sec as f64;
                    let expected = Duration::from_secs_f64(expected_secs);
                    let elapsed = start.elapsed();
                    if expected > elapsed {
                        std::thread::sleep((expected - elapsed).min(Duration::from_millis(50)));
                    }
                }
            }
            let _ = stream.flush();
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
}

#[cfg(not(target_arch = "wasm32"))]
pub fn spawn_m2pt_worker(stream: TcpStream, state: Arc<PeerPluginHostState>) {
    if state.shutdown.load(Ordering::Acquire) {
        let _ = stream.shutdown(Shutdown::Both);
        return;
    }
    if state.active_handlers.load(Ordering::Acquire) >= M2PT_MAX_CONCURRENT_HANDLERS {
        let mut s = stream;
        let _ = s.set_nonblocking(false);
        let _ = s.set_write_timeout(Some(M2PT_QUERY_TIMEOUT));
        write_error(
            &mut s,
            PeerTransferErrorCode::Busy,
            "peer plugin server is busy",
        );
        let _ = s.shutdown(Shutdown::Both);
        return;
    }
    if std::thread::Builder::new()
        .name("m2pt-worker".to_owned())
        .spawn(move || handle_incoming_m2pt(stream, &state))
        .is_err()
    {
        // Thread spawn failure drops the stream via move closure error or explicit shutdown isn't needed.
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub struct PendingAccept {
    pub stream: TcpStream,
    pub accepted_at: Instant,
}

#[cfg(not(target_arch = "wasm32"))]
impl fmt::Debug for PendingAccept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingAccept")
            .field("peer", &self.stream.peer_addr().ok())
            .finish()
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn partition_accepted_streams(
    incoming: Vec<TcpStream>,
    pending: &mut Vec<PendingAccept>,
    now: Instant,
    grace: Duration,
) -> (Vec<TcpStream>, Vec<TcpStream>) {
    let mut m2pt = Vec::new();
    let mut myth = Vec::new();

    for stream in incoming {
        let _ = stream.set_nonblocking(true);
        if pending.len() >= M2PT_MAX_PENDING_PEEK_CONNS {
            let oldest = pending.remove(0);
            myth.push(oldest.stream);
        }
        pending.push(PendingAccept {
            stream,
            accepted_at: now,
        });
    }

    let prev = std::mem::take(pending);
    for entry in prev {
        let mut buf = [0u8; 4];
        match entry.stream.peek(&mut buf) {
            Ok(0) => {}
            Ok(n) => {
                if buf[..n] != M2PT_MAGIC[..n] {
                    myth.push(entry.stream);
                } else if n == M2PT_MAGIC.len() {
                    m2pt.push(entry.stream);
                } else if now.saturating_duration_since(entry.accepted_at) >= grace {
                    myth.push(entry.stream);
                } else {
                    pending.push(entry);
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                if now.saturating_duration_since(entry.accepted_at) >= grace {
                    myth.push(entry.stream);
                } else {
                    pending.push(entry);
                }
            }
            Err(_) => {}
        }
    }

    (m2pt, myth)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn query_peer_plugins(
    host: SocketAddr,
    checksums: &[u32],
    timeout: Duration,
) -> Result<Vec<OfferedPlugin>, PeerTransferError> {
    let filtered: Vec<u32> = checksums
        .iter()
        .copied()
        .filter(|&c| c != 0 && c != u32::MAX)
        .take(M2PT_MAX_QUERY_CHECKSUMS)
        .collect();
    if filtered.is_empty() {
        return Ok(Vec::new());
    }
    let mut stream = TcpStream::connect_timeout(&host, timeout)
        .map_err(|_| PeerTransferError::UnsupportedHost)?;
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let req = encode_request(&PeerRequest::Query {
        checksums: filtered,
    })?;
    stream
        .write_all(&req)
        .and_then(|()| stream.flush())
        .map_err(|_| PeerTransferError::UnsupportedHost)?;

    match read_response_header(&mut stream)? {
        PeerResponse::Offer { plugins } => Ok(plugins),
        PeerResponse::Error { code, message } => Err(PeerTransferError::Remote { code, message }),
        PeerResponse::FileData { .. } => Err(PeerTransferError::Protocol(
            "unexpected FileData response to Query".to_owned(),
        )),
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
pub fn fetch_peer_plugin_to_writer<W: Write>(
    host: SocketAddr,
    checksum: u32,
    expected_sha256: &[u8; 32],
    expected_size_bytes: u64,
    max_bytes: u64,
    timeout: Duration,
    cancel: &AtomicBool,
    out: &mut W,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<FetchSummary, PeerTransferError> {
    if cancel.load(Ordering::SeqCst) {
        return Err(PeerTransferError::Cancelled);
    }
    if expected_size_bytes > max_bytes {
        return Err(PeerTransferError::TooLarge {
            size_bytes: expected_size_bytes,
            max_bytes,
        });
    }
    if expected_size_bytes == 0 {
        return Err(PeerTransferError::Protocol(
            "offered plugin size must be greater than 0".to_owned(),
        ));
    }

    let mut stream = TcpStream::connect_timeout(&host, timeout)
        .map_err(|e| PeerTransferError::Io(format!("peer connect failed: {e}")))?;
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(M2PT_TRANSFER_IDLE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(timeout));

    let req = encode_request(&PeerRequest::Fetch { checksum })?;
    stream
        .write_all(&req)
        .and_then(|()| stream.flush())
        .map_err(|e| PeerTransferError::Io(format!("peer request write failed: {e}")))?;

    let (resp_checksum, size_bytes, resp_sha256) = match read_response_header(&mut stream)? {
        PeerResponse::FileData {
            checksum,
            size_bytes,
            sha256,
        } => (checksum, size_bytes, sha256),
        PeerResponse::Error { code, message } => {
            return Err(PeerTransferError::Remote { code, message });
        }
        PeerResponse::Offer { .. } => {
            return Err(PeerTransferError::Protocol(
                "unexpected Offer response to Fetch".to_owned(),
            ));
        }
    };

    if resp_checksum != checksum {
        return Err(PeerTransferError::Protocol(format!(
            "response checksum 0x{resp_checksum:08x} does not match requested 0x{checksum:08x}"
        )));
    }
    if size_bytes > max_bytes {
        return Err(PeerTransferError::TooLarge {
            size_bytes,
            max_bytes,
        });
    }
    if size_bytes == 0 || size_bytes != expected_size_bytes {
        return Err(PeerTransferError::Protocol(format!(
            "host sent size {size_bytes} bytes, expected {expected_size_bytes} bytes"
        )));
    }
    if &resp_sha256 != expected_sha256 {
        return Err(PeerTransferError::Sha256Mismatch {
            expected: hex_encode(expected_sha256),
            actual: hex_encode(&resp_sha256),
        });
    }

    on_progress(0, size_bytes);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; CHUNK_SIZE];
    let mut received = 0u64;
    while received < size_bytes {
        if cancel.load(Ordering::SeqCst) {
            return Err(PeerTransferError::Cancelled);
        }
        let want = usize::try_from(size_bytes - received)
            .unwrap_or(CHUNK_SIZE)
            .min(CHUNK_SIZE);
        let n = match stream.read(&mut buf[..want]) {
            Ok(0) => {
                return Err(PeerTransferError::Io(format!(
                    "peer closed after {received} of {size_bytes} bytes"
                )));
            }
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(PeerTransferError::Io(format!(
                    "peer read error after {received} bytes: {e}"
                )));
            }
        };
        received = received.saturating_add(n as u64);
        if received > max_bytes || received > size_bytes {
            return Err(PeerTransferError::TooLarge {
                size_bytes: received,
                max_bytes,
            });
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])
            .map_err(|e| PeerTransferError::Io(format!("staging write error: {e}")))?;
        on_progress(received, size_bytes);
    }

    let actual_sha256 = hasher.finalize();
    if &actual_sha256 != expected_sha256 {
        return Err(PeerTransferError::Sha256Mismatch {
            expected: hex_encode(expected_sha256),
            actual: hex_encode(&actual_sha256),
        });
    }

    Ok(FetchSummary {
        bytes_written: received,
        sha256: actual_sha256,
    })
}

pub fn parse_sha256_hex_bytes(hex: &str) -> Result<[u8; 32], String> {
    let trimmed = hex.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid SHA-256 hex digest".to_owned());
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        let pair = &trimmed[i * 2..i * 2 + 2];
        *slot = u8::from_str_radix(pair, 16).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

pub fn parse_m2pt_source_url(url: &str) -> Option<(String, u32)> {
    let rest = url.strip_prefix("m2pt://")?;
    let (authority, slug) = rest.rsplit_once('/')?;
    if authority.is_empty() {
        return None;
    }
    let checksum = mandrake_common::plugin_registry::parse_plugin_checksum_slug(slug)?;
    Some((authority.to_owned(), checksum))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn format_m2pt_source_url(addr: SocketAddr, checksum: u32) -> String {
    format!("m2pt://{addr}/{checksum:08x}")
}

#[cfg(not(target_arch = "wasm32"))]
type CachedHashEntry = (Option<std::time::SystemTime>, [u8; 32]);

#[cfg(not(target_arch = "wasm32"))]
type PluginHashMap = std::collections::HashMap<(PathBuf, u64), CachedHashEntry>;

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub struct HostPluginHashCache {
    entries: Mutex<PluginHashMap>,
}

#[cfg(not(target_arch = "wasm32"))]
impl HostPluginHashCache {
    pub fn load_shared_plugin(
        &self,
        name: String,
        checksum: u32,
        path: PathBuf,
        max_bytes: u64,
    ) -> Result<HostSharedPlugin, PeerTransferError> {
        if checksum == 0 || checksum == u32::MAX {
            return Err(PeerTransferError::Protocol(format!(
                "invalid plugin checksum 0x{checksum:08x}"
            )));
        }
        if is_protected_stock_archive_name(&name) {
            return Err(PeerTransferError::ProtectedArchive(name));
        }
        let clean_name = sanitize_peer_plugin_filename(&name)
            .map_err(|_| PeerTransferError::UnsafeFilename(name))?;
        let meta = std::fs::metadata(&path).map_err(|e| PeerTransferError::Io(e.to_string()))?;
        if !meta.is_file() {
            return Err(PeerTransferError::Io(format!(
                "{} is not a regular file",
                path.display()
            )));
        }
        let size_bytes = meta.len();
        if size_bytes == 0 || size_bytes > max_bytes {
            return Err(PeerTransferError::TooLarge {
                size_bytes,
                max_bytes,
            });
        }
        let modified = meta.modified().ok();
        let cache_key = (path.clone(), size_bytes);
        if let Some((cached_mod, sha256)) = self
            .entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&cache_key)
            .cloned()
            && cached_mod == modified
        {
            return Ok(HostSharedPlugin {
                name: clean_name,
                checksum,
                path,
                size_bytes,
                sha256,
            });
        }
        let built = HostSharedPlugin::from_path(clean_name, checksum, path, max_bytes)?;
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(cache_key, (modified, built.sha256));
        Ok(built)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::endpoint::{Endpoint, Event, HostOptions};
    use crate::game_description::{GameDescription, GameParameters, PARAMETERS_SIZE, PluginList};
    use crate::player_data::{JoinRequest, PlayerData};
    use std::net::{Ipv4Addr, TcpListener};

    fn test_temp_dir(label: &str) -> PathBuf {
        use std::sync::atomic::AtomicU64;
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "m2-m2pt-{label}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn host_with_opts(allow_peer_uploads: bool) -> Endpoint {
        let mut parameters = GameParameters::read(&[0; PARAMETERS_SIZE]);
        parameters.max_players = 4;
        parameters.mesh = *b"wabe";
        let desc = GameDescription {
            parameters,
            plugins: PluginList::default(),
            foundation_checksum: 0,
            field_230: 0,
            flags: 0,
            player_count: 0,
            game_name: b"M2PT Host".to_vec(),
            map_name: Vec::new(),
        };
        let ep = Endpoint::host_at(
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            HostOptions {
                player: JoinRequest {
                    name: b"Host".to_vec(),
                    password: Vec::new(),
                    player: PlayerData::new(b"Host", b"Team", [0; 8]),
                },
                password: Vec::new(),
                description: desc,
            },
            0,
        )
        .unwrap();
        ep.set_peer_plugin_config(PeerPluginServerConfig {
            allow_peer_uploads,
            max_upload_bytes_per_sec: 0,
            ..PeerPluginServerConfig::default()
        });
        ep
    }

    #[test]
    fn wire_request_and_response_round_trip() {
        let req = PeerRequest::Query {
            checksums: vec![0x1122_3344, 0xdead_beef],
        };
        let bytes = encode_request(&req).unwrap();
        let decoded = read_request(&mut &bytes[..]).unwrap();
        assert_eq!(decoded, req);

        let fetch = PeerRequest::Fetch {
            checksum: 0x5566_7788,
        };
        let f_bytes = encode_request(&fetch).unwrap();
        assert_eq!(read_request(&mut &f_bytes[..]).unwrap(), fetch);

        let offer = PeerResponse::Offer {
            plugins: vec![OfferedPlugin {
                name: "Desert Mod".to_owned(),
                checksum: 0x1122_3344,
                size_bytes: 4096,
                sha256: [0xab; 32],
            }],
        };
        let o_bytes = encode_response(&offer).unwrap();
        assert_eq!(read_response_header(&mut &o_bytes[..]).unwrap(), offer);
    }

    #[test]
    fn unsafe_names_and_stock_archives_refused_in_offer_decode() {
        for bad_name in ["../../evil", "Patch 1.5", "small install", "CON", ".hidden"] {
            let encoded = encode_response(&PeerResponse::Offer {
                plugins: vec![OfferedPlugin {
                    name: bad_name.to_owned(),
                    checksum: 0x1234_5678,
                    size_bytes: 1024,
                    sha256: [1; 32],
                }],
            })
            .unwrap();
            let err = read_response_header(&mut &encoded[..]).unwrap_err();
            assert!(
                matches!(
                    err,
                    PeerTransferError::UnsafeFilename(_) | PeerTransferError::ProtectedArchive(_)
                ),
                "expected refusal for {bad_name}, got {err:?}"
            );
        }
    }

    #[test]
    fn endpoint_shares_m2pt_and_normal_myth2_joins_on_same_port() {
        let dir = test_temp_dir("same-port");
        let plugin_path = dir.join("Oasis Pack");
        let payload = vec![0x5a; 96 * 1024];
        std::fs::write(&plugin_path, &payload).unwrap();

        let shared =
            HostSharedPlugin::from_path("Oasis Pack".to_owned(), 0x2233_4455, plugin_path, 1 << 20)
                .unwrap();

        let mut host = host_with_opts(true);
        host.set_peer_shared_plugins(vec![shared.clone()]);
        let addr = host.listen_addr().unwrap();

        // Spawn a background loop driving host.poll() cleanly during simultaneous Myth II + M2PT traffic.
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let host_thread = std::thread::spawn(move || {
            let start = Instant::now();
            let mut joined_ok = false;
            while !stop_srv.load(Ordering::Acquire) {
                let now = start.elapsed().as_millis() as u64;
                host.poll(now);
                if host
                    .as_host()
                    .is_some_and(|h| h.topology().joined().count() >= 2)
                {
                    joined_ok = true;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            (host, joined_ok)
        });

        // 1. M2PT query & full streamed fetch on host's game port.
        let offers = query_peer_plugins(addr, &[0x2233_4455, 0x9999_9999], M2PT_QUERY_TIMEOUT)
            .expect("query succeeds");
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].name, "Oasis Pack");
        assert_eq!(offers[0].checksum, 0x2233_4455);
        assert_eq!(offers[0].size_bytes, payload.len() as u64);
        assert_eq!(offers[0].sha256, shared.sha256);

        let cancel = AtomicBool::new(false);
        let mut out = Vec::new();
        let mut last_progress = 0u64;
        let summary = fetch_peer_plugin_to_writer(
            addr,
            offers[0].checksum,
            &offers[0].sha256,
            offers[0].size_bytes,
            1 << 20,
            M2PT_QUERY_TIMEOUT,
            &cancel,
            &mut out,
            &mut |done, _| last_progress = done,
        )
        .expect("fetch succeeds");
        assert_eq!(summary.bytes_written, payload.len() as u64);
        assert_eq!(last_progress, payload.len() as u64);
        assert_eq!(out, payload);

        // 2. Simultaneous stock Myth II TCP join on the exact same port still succeeds untouched.
        let mut joiner = Endpoint::join(
            addr,
            JoinRequest {
                name: b"Classic185".to_vec(),
                password: Vec::new(),
                player: PlayerData::new(b"Classic185", b"Team", [0; 8]),
            },
            0,
        )
        .unwrap();
        let start = Instant::now();
        let mut got_desc = false;
        while start.elapsed() < Duration::from_secs(3) {
            for ev in joiner.poll(start.elapsed().as_millis() as u64) {
                if matches!(ev, Event::Description(_)) {
                    got_desc = true;
                }
            }
            if got_desc {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(got_desc, "normal Myth II handshake must pass untouched");

        stop.store(true, Ordering::Release);
        let (host, joined_ok) = host_thread.join().unwrap();
        assert!(joined_ok);
        host.leave();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn simulated_original_185_host_rejects_m2pt_without_hanging() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                // Original 1.8.5 sends its 2-byte UDP greeting, rejects non-Myth data, and closes cleanly.
                let _ = s.write_all(&0xa635u16.to_be_bytes());
                let mut peek_req = [0u8; 4];
                let _ = s.read(&mut peek_req);
                let _ = s.shutdown(Shutdown::Both);
            }
        });
        let started = Instant::now();
        let err = query_peer_plugins(addr, &[0x1234_5678], Duration::from_secs(2)).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(err, PeerTransferError::UnsupportedHost);
        server.join().unwrap();
    }

    #[test]
    fn peer_uploads_disabled_and_unlisted_and_oversized_and_corrupted_are_rejected() {
        let dir = test_temp_dir("rejections");
        let plugin_path = dir.join("Custom Arena");
        let bytes = vec![0x33; 4096];
        std::fs::write(&plugin_path, &bytes).unwrap();
        let shared =
            HostSharedPlugin::from_path("Custom Arena".to_owned(), 0xaaaa_bbbb, plugin_path, 65536)
                .unwrap();

        let mut host = host_with_opts(false);
        host.set_peer_shared_plugins(vec![shared.clone()]);
        let addr = host.listen_addr().unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let state = host.peer_plugins_state().unwrap();
        let host_thread = std::thread::spawn(move || {
            let mut t = 0u64;
            while !stop_srv.load(Ordering::Acquire) {
                host.poll(t);
                t += 2;
                std::thread::sleep(Duration::from_millis(2));
            }
            host
        });

        // 1. Default allow_peer_uploads = false refuses Query & Fetch cleanly.
        let err = query_peer_plugins(addr, &[0xaaaa_bbbb], M2PT_QUERY_TIMEOUT).unwrap_err();
        assert!(matches!(
            err,
            PeerTransferError::Remote {
                code: PeerTransferErrorCode::PeerUploadsDisabled,
                ..
            }
        ));
        let cancel = AtomicBool::new(false);
        let err = fetch_peer_plugin_to_writer(
            addr,
            0xaaaa_bbbb,
            &shared.sha256,
            shared.size_bytes,
            65536,
            M2PT_QUERY_TIMEOUT,
            &cancel,
            &mut Vec::new(),
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(matches!(
            err,
            PeerTransferError::Remote {
                code: PeerTransferErrorCode::PeerUploadsDisabled,
                ..
            }
        ));

        // 2. Enable uploads: stock/patch or non-lobby plugin checksums still refused.
        state.set_config(PeerPluginServerConfig {
            allow_peer_uploads: true,
            max_plugin_bytes: 65536,
            max_concurrent_uploads: 2,
            max_upload_bytes_per_sec: 0,
        });
        assert!(
            query_peer_plugins(addr, &[0xdead_0001], M2PT_QUERY_TIMEOUT)
                .unwrap()
                .is_empty()
        );
        let unlisted = fetch_peer_plugin_to_writer(
            addr,
            0xdead_0001,
            &shared.sha256,
            shared.size_bytes,
            65536,
            M2PT_QUERY_TIMEOUT,
            &cancel,
            &mut Vec::new(),
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(matches!(
            unlisted,
            PeerTransferError::Remote {
                code: PeerTransferErrorCode::NotFound,
                ..
            }
        ));

        // 3. Size cap exceeded on client is aborted cleanly before downloading.
        let too_big = fetch_peer_plugin_to_writer(
            addr,
            0xaaaa_bbbb,
            &shared.sha256,
            shared.size_bytes,
            1024,
            M2PT_QUERY_TIMEOUT,
            &cancel,
            &mut Vec::new(),
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(matches!(too_big, PeerTransferError::TooLarge { .. }));

        // 4. Corrupted SHA-256 expectation is rejected.
        let mut wrong_sha = shared.sha256;
        wrong_sha[0] ^= 0xff;
        let bad_sha = fetch_peer_plugin_to_writer(
            addr,
            0xaaaa_bbbb,
            &wrong_sha,
            shared.size_bytes,
            65536,
            M2PT_QUERY_TIMEOUT,
            &cancel,
            &mut Vec::new(),
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(matches!(bad_sha, PeerTransferError::Sha256Mismatch { .. }));

        // 5. Stock archive name is refused at HostSharedPlugin & PeerPluginHostState even if crafted.
        assert!(matches!(
            HostSharedPlugin::from_path(
                "Patch 1.5".to_owned(),
                0xa45c_5dba,
                dir.join("Custom Arena"),
                65536,
            ),
            Err(PeerTransferError::ProtectedArchive(_))
        ));

        stop.store(true, Ordering::Release);
        let _ = host_thread.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
