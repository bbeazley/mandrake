use std::net::{SocketAddr, ToSocketAddrs};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

use crate::args::Args;
#[cfg(not(target_arch = "wasm32"))]
use mandrake_net::endpoint::Endpoint;
use mandrake_net::game_kind::GameKind;
use mandrake_net::player_data::JoinRequest;
#[cfg(not(target_arch = "wasm32"))]
use tracing::info;
use tracing::warn;

#[cfg(not(target_arch = "wasm32"))]
use super::download;

pub(crate) fn join_request_for(args: &Args, kind: GameKind) -> JoinRequest {
    let game_dir = (kind == GameKind::Myth2)
        .then(|| args.archive.parent().and_then(std::path::Path::parent))
        .flatten();
    let persist = crate::conf::persist_imported_profile(args.conf.as_deref(), args.is_headless());
    let loaded = match kind {
        GameKind::Myth2 => crate::settings::load_user_net_settings_with_persist(game_dir, persist),
        GameKind::Tfl => crate::settings::load_user_tfl_net_settings(),
        GameKind::Myth3 => crate::settings::load_user_m3_net_settings(),
    };
    let mut settings = match loaded {
        Ok(s) => s,
        Err(e) => {
            warn!("settings: {e}; the net table is ignored");
            crate::settings::net_defaults()
        }
    };
    if let Some(name) = &args.net_name {
        settings.set_name(&mandrake_session::Text(name.as_bytes().to_vec()));
    }
    JoinRequest {
        name: settings.name_text().0,
        password: args
            .net_password
            .as_ref()
            .map(|p| p.as_bytes().to_vec())
            .unwrap_or_default(),
        player: settings.player_data(),
    }
}

pub(crate) fn resolve(address: &str) -> anyhow::Result<SocketAddr> {
    address
        .to_socket_addrs()
        .map_err(|e| anyhow::anyhow!("{address}: {e}"))?
        .next()
        .ok_or_else(|| anyhow::anyhow!("{address}: no address"))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Connecting {
    result: mpsc::Receiver<std::io::Result<Endpoint>>,
    pub(crate) host_name: String,
}

#[cfg(not(target_arch = "wasm32"))]
impl Connecting {
    pub(crate) fn resolve_and_start(address: String, request: JoinRequest, now_ms: u64) -> Self {
        let (send, result) = mpsc::channel();
        let host_name = download::host_of(&address).to_string();
        std::thread::spawn(move || {
            let joined = resolve(&address)
                .map_err(std::io::Error::other)
                .and_then(|host| {
                    info!("net: connecting to {host}");
                    Endpoint::join(host, request, now_ms)
                });
            let _ = send.send(joined);
        });
        Self { result, host_name }
    }

    pub(crate) fn resolve_and_start_metaserver(
        address: String,
        request: JoinRequest,
        expected_foundation_checksum: Option<u32>,
        now_ms: u64,
    ) -> Self {
        let (send, result) = mpsc::channel();
        let host_name = download::host_of(&address).to_string();
        std::thread::spawn(move || {
            let joined = resolve(&address)
                .map_err(std::io::Error::other)
                .and_then(|host| {
                    info!("net: connecting (metaserver) to {host}");
                    Endpoint::join_metaserver(host, request, expected_foundation_checksum, now_ms)
                });
            let _ = send.send(joined);
        });
        Self { result, host_name }
    }

    pub(crate) fn poll(&self) -> Option<std::io::Result<Endpoint>> {
        match self.result.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(std::io::Error::other(
                "the connect's thread ended with no answer",
            ))),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) const MAX_PENDING_PROXY_PEERS: usize = 8;

#[cfg(not(target_arch = "wasm32"))]
const MAX_PROXY_DIAL_ADDRS: usize = 4;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn proxy_target_allowed(ip: std::net::IpAddr, allow_private: bool) -> bool {
    allow_private || !mandrake_net::is_private_or_special_ip(ip)
}

#[cfg(not(target_arch = "wasm32"))]
fn normalize_proxy_host(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed)
}

#[cfg(not(target_arch = "wasm32"))]
struct ActiveProxyDialGuard(std::sync::Arc<std::sync::atomic::AtomicUsize>);

#[cfg(not(target_arch = "wasm32"))]
impl ActiveProxyDialGuard {
    fn try_acquire(
        counter: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
        max: usize,
    ) -> Option<Self> {
        use std::sync::atomic::Ordering;
        counter
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < max).then_some(n + 1)
            })
            .ok()
            .map(|_| Self(std::sync::Arc::clone(counter)))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for ActiveProxyDialGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn dial_proxy_peer(
    host: &str,
    port: u16,
    allow_private: bool,
    timeout: Duration,
) -> std::io::Result<std::net::TcpStream> {
    let deadline = std::time::Instant::now() + timeout;
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()?
        .take(MAX_PROXY_DIAL_ADDRS)
        .collect();
    if addrs.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AddrNotAvailable,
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
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            last_err = Some(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("reverse-connect to {host}:{port} timed out"),
            ));
            break;
        }
        info!("net: opening reverse-connect peer to {addr}");
        match std::net::TcpStream::connect_timeout(&addr, remaining) {
            Ok(stream) => return Ok(stream),
            Err(err) => last_err = Some(err),
        }
    }
    if blocked_any && last_err.is_none() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("blocked reverse-connect to private/special address {host}:{port}"),
        ));
    }
    Err(last_err.unwrap_or_else(|| {
        std::io::Error::other(format!("reverse-connect to {host}:{port} failed"))
    }))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct PendingProxyPeer {
    result: mpsc::Receiver<std::io::Result<std::net::TcpStream>>,
    pub(crate) target: String,
}

#[cfg(not(target_arch = "wasm32"))]
impl PendingProxyPeer {
    pub(crate) fn start(
        host: String,
        port: u16,
        allow_private: bool,
        active_dials: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
        max_dials: usize,
        waker: Option<mandrake_net::transport::Waker>,
    ) -> std::io::Result<Self> {
        Self::start_with_timeout(
            host,
            port,
            allow_private,
            active_dials,
            max_dials,
            mandrake_net::transport::CONNECT_TIMEOUT,
            waker,
        )
    }

    pub(crate) fn start_with_timeout(
        host: String,
        port: u16,
        allow_private: bool,
        active_dials: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
        max_dials: usize,
        timeout: Duration,
        waker: Option<mandrake_net::transport::Waker>,
    ) -> std::io::Result<Self> {
        let normalized = normalize_proxy_host(&host).to_owned();
        if normalized.is_empty() || port == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("malformed reverse-connect target ({host:?}:{port})"),
            ));
        }
        let target = if normalized.contains(':') {
            format!("[{normalized}]:{port}")
        } else {
            format!("{normalized}:{port}")
        };
        if let Ok(ip) = normalized.parse::<std::net::IpAddr>()
            && !proxy_target_allowed(ip, allow_private)
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("blocked reverse-connect to private/special address {target}"),
            ));
        }
        let Some(guard) = ActiveProxyDialGuard::try_acquire(active_dials, max_dials) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                format!("reverse-connect limit ({max_dials}) reached for {target}"),
            ));
        };
        let (send, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("m2-proxy-dial".to_owned())
            .spawn(move || {
                let _guard = guard;
                let connected = dial_proxy_peer(&normalized, port, allow_private, timeout);
                let _ = send.send(connected);
                if let Some(wake) = waker {
                    wake();
                }
            })?;
        Ok(Self { result, target })
    }

    pub(crate) fn poll(&self) -> Option<std::io::Result<std::net::TcpStream>> {
        match self.result.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(std::io::Error::other(
                "reverse-connect thread ended with no answer",
            ))),
        }
    }
}
