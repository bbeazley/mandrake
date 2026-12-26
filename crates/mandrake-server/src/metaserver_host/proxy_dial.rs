use std::io;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use mandrake_net::endpoint::Endpoint;
use mandrake_net::metaserver::wire::HostProxyConnect;
use mandrake_net::player_data::until_nul;
use mandrake_net::transport::CONNECT_TIMEOUT;
use tracing::{debug, info, warn};

use super::connection::DedicatedMetaserver;
use super::{MAX_PENDING_PROXY_DIALS, MAX_PROXY_DIAL_ADDRS, proxy_target_allowed};

pub(super) struct ActiveDialGuard(Arc<AtomicUsize>);

impl ActiveDialGuard {
    pub(super) fn try_acquire(counter: &Arc<AtomicUsize>, max: usize) -> Option<Self> {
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

pub(super) struct PendingProxyDial {
    target: String,
    rx: mpsc::Receiver<io::Result<TcpStream>>,
    deadline: Instant,
}

impl DedicatedMetaserver {
    pub(super) fn handle_proxy_connect(&mut self, proxy: HostProxyConnect, can_accept_proxy: bool) {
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

    pub(super) fn poll_proxy_dials(
        &mut self,
        endpoint: Option<&mut Endpoint>,
        lobby_accepting: bool,
    ) {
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
                Ok(Ok(stream)) => ready.push((dial.target, stream)),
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
            for (target, stream) in ready {
                if ep.accept_outbound_stream(stream) {
                    info!("metaserver: accepted reverse-connect peer {target}");
                } else {
                    warn!("metaserver: host rejected reverse-connect peer {target}");
                }
            }
        }
    }
}

pub(super) fn spawn_tcp_dial(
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

pub(super) fn connect_tcp_addrs(addrs: &[SocketAddr], timeout: Duration) -> io::Result<TcpStream> {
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

pub(super) fn connect_tcp(host: &str, port: u16, timeout: Duration) -> io::Result<TcpStream> {
    let addrs: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
    if addrs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            format!("no addresses resolved for {host}:{port}"),
        ));
    }
    connect_tcp_addrs(&addrs, timeout)
}

pub(super) fn dial_proxy_peer(host: &str, port: u16, allow_private: bool) -> io::Result<TcpStream> {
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
        match TcpStream::connect_timeout(&addr, remaining) {
            Ok(stream) => return Ok(stream),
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
