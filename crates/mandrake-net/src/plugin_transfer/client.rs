use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use mandrake_common::report::{Sha256, hex_encode};

use super::wire::{
    CHUNK_SIZE, DeadlineTcpReader, FetchSummary, M2PT_BODY_POLL_TIMEOUT, M2PT_MAX_QUERY_CHECKSUMS,
    M2PT_MIN_TRANSFER_BYTES_PER_SEC, M2PT_TRANSFER_IDLE_TIMEOUT, M2PT_TRANSFER_RATE_WINDOW,
    OfferedPlugin, PeerRequest, PeerResponse, PeerTransferError, TransferRateGuard, encode_request,
    read_response_header_with_deadline,
};

pub fn query_peer_plugins(
    host: SocketAddr,
    checksums: &[u32],
    timeout: Duration,
) -> Result<Vec<OfferedPlugin>, PeerTransferError> {
    query_peer_plugins_inner(host, checksums, timeout, None)
}

pub fn query_peer_plugins_cancellable(
    host: SocketAddr,
    checksums: &[u32],
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Vec<OfferedPlugin>, PeerTransferError> {
    query_peer_plugins_inner(host, checksums, timeout, Some(cancel))
}

fn query_peer_plugins_inner(
    host: SocketAddr,
    checksums: &[u32],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<OfferedPlugin>, PeerTransferError> {
    if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
        return Err(PeerTransferError::Cancelled);
    }
    let filtered: Vec<u32> = checksums
        .iter()
        .copied()
        .filter(|&c| c != 0 && c != u32::MAX)
        .take(M2PT_MAX_QUERY_CHECKSUMS)
        .collect();
    if filtered.is_empty() {
        return Ok(Vec::new());
    }
    let deadline = Instant::now() + timeout;
    let mut stream = TcpStream::connect_timeout(&host, timeout.max(Duration::from_millis(1)))
        .map_err(|_| PeerTransferError::UnsupportedHost)?;
    if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
        return Err(PeerTransferError::Cancelled);
    }
    let now = Instant::now();
    if now >= deadline {
        return Err(PeerTransferError::UnsupportedHost);
    }
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let write_rem = deadline
        .saturating_duration_since(now)
        .max(Duration::from_millis(1));
    let _ = stream.set_write_timeout(Some(write_rem));

    let req = encode_request(&PeerRequest::Query {
        checksums: filtered,
    })?;
    stream
        .write_all(&req)
        .and_then(|()| stream.flush())
        .map_err(|_| PeerTransferError::UnsupportedHost)?;

    let mut reader = DeadlineTcpReader::new(&mut stream, deadline, cancel);
    let resp = read_response_header_with_deadline(&mut reader, deadline);
    if reader.was_cancelled() || cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
        return Err(PeerTransferError::Cancelled);
    }
    match resp? {
        PeerResponse::Offer { plugins } => Ok(plugins),
        PeerResponse::Error { code, message } => Err(PeerTransferError::Remote { code, message }),
        PeerResponse::FileData { .. } => Err(PeerTransferError::Protocol(
            "unexpected FileData response to Query".to_owned(),
        )),
    }
}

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
    fetch_peer_plugin_with_limits(
        host,
        checksum,
        expected_sha256,
        expected_size_bytes,
        max_bytes,
        timeout,
        M2PT_TRANSFER_IDLE_TIMEOUT,
        M2PT_TRANSFER_RATE_WINDOW,
        M2PT_MIN_TRANSFER_BYTES_PER_SEC,
        cancel,
        out,
        on_progress,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn fetch_peer_plugin_with_limits<W: Write>(
    host: SocketAddr,
    checksum: u32,
    expected_sha256: &[u8; 32],
    expected_size_bytes: u64,
    max_bytes: u64,
    timeout: Duration,
    idle_timeout: Duration,
    rate_window: Duration,
    min_bytes_per_sec: u64,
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

    let header_deadline = Instant::now() + timeout;
    let mut stream = TcpStream::connect_timeout(&host, timeout.max(Duration::from_millis(1)))
        .map_err(|e| PeerTransferError::Io(format!("peer connect failed: {e}")))?;
    if cancel.load(Ordering::SeqCst) {
        return Err(PeerTransferError::Cancelled);
    }
    let now = Instant::now();
    if now >= header_deadline {
        return Err(PeerTransferError::UnsupportedHost);
    }
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let write_rem = header_deadline
        .saturating_duration_since(now)
        .max(Duration::from_millis(1));
    let _ = stream.set_write_timeout(Some(write_rem));

    let req = encode_request(&PeerRequest::Fetch { checksum })?;
    stream
        .write_all(&req)
        .and_then(|()| stream.flush())
        .map_err(|e| PeerTransferError::Io(format!("peer request write failed: {e}")))?;

    let mut reader = DeadlineTcpReader::new(&mut stream, header_deadline, Some(cancel));
    let resp = read_response_header_with_deadline(&mut reader, header_deadline);
    if reader.was_cancelled() || cancel.load(Ordering::SeqCst) {
        return Err(PeerTransferError::Cancelled);
    }
    let (resp_checksum, size_bytes, resp_sha256) = match resp? {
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

    let poll_timeout = M2PT_BODY_POLL_TIMEOUT
        .min(idle_timeout)
        .max(Duration::from_millis(1));
    let _ = stream.set_read_timeout(Some(poll_timeout));

    on_progress(0, size_bytes);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; CHUNK_SIZE];
    let mut received = 0u64;
    let mut rate_guard =
        TransferRateGuard::new(Instant::now(), idle_timeout, rate_window, min_bytes_per_sec);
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
            Ok(n) => {
                rate_guard.on_bytes(n, Instant::now()).map_err(|reason| {
                    PeerTransferError::Io(format!(
                        "peer transfer stalled after {}: {reason}",
                        received.saturating_add(n as u64)
                    ))
                })?;
                n
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                if cancel.load(Ordering::SeqCst) {
                    return Err(PeerTransferError::Cancelled);
                }
                rate_guard.check(Instant::now()).map_err(|reason| {
                    PeerTransferError::Io(format!(
                        "peer transfer stalled after {received} of {size_bytes} bytes ({reason}): {e}"
                    ))
                })?;
                continue;
            }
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

pub fn format_m2pt_source_url(addr: SocketAddr, checksum: u32) -> String {
    format!("m2pt://{addr}/{checksum:08x}")
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, TcpListener};

    use super::*;
    use crate::plugin_transfer::{encode_response, read_request};

    #[test]
    fn slow_drip_fetch_aborts_on_minimum_throughput_window() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let payload = vec![0x42u8; 4096];
        let payload_len = payload.len() as u64;
        let mut hasher = Sha256::new();
        hasher.update(&payload);
        let sha = hasher.finalize();

        let srv = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let _ = read_request(&mut s).unwrap();
            let hdr = encode_response(&PeerResponse::FileData {
                checksum: 0x1111_2222,
                size_bytes: payload_len,
                sha256: sha,
            })
            .unwrap();
            s.write_all(&hdr).unwrap();
            s.flush().unwrap();
            for &b in &payload[..20] {
                if s.write_all(&[b]).is_err() {
                    break;
                }
                let _ = s.flush();
                std::thread::sleep(Duration::from_millis(25));
            }
        });

        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let err = fetch_peer_plugin_with_limits(
            addr,
            0x1111_2222,
            &sha,
            payload_len,
            65536,
            Duration::from_secs(2),
            Duration::from_secs(5),
            Duration::from_millis(120),
            4096,
            &cancel,
            &mut Vec::new(),
            &mut |_, _| {},
        )
        .unwrap_err();
        let elapsed = started.elapsed();
        assert!(
            matches!(err, PeerTransferError::Io(ref msg) if msg.contains("below minimum")),
            "expected minimum throughput abort, got {err:?}"
        );
        assert!(
            elapsed < Duration::from_millis(800),
            "slow-drip transfer must abort after rate window, took {elapsed:?}"
        );
        let _ = srv.join();
    }
}
