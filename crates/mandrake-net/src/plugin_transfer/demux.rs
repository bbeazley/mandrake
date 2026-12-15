use std::fmt;
use std::io;
use std::net::TcpStream;
use std::time::{Duration, Instant};

use super::wire::{M2PT_MAGIC, M2PT_MAX_PENDING_PEEK_CONNS};

pub struct PendingAccept {
    pub stream: TcpStream,
    pub accepted_at: Instant,
}

impl fmt::Debug for PendingAccept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingAccept")
            .field("peer", &self.stream.peer_addr().ok())
            .finish()
    }
}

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
