use std::io;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::sync::{Mutex, OnceLock};

#[cfg(not(target_arch = "wasm32"))]
use mandrake_common::report::logs_dir;
use mandrake_common::report::{
    BoundedTailBuffer, MAX_LOG_TAIL_BYTES, RedactionContext, redact_text, truncate_utf8_tail,
};

#[cfg(not(target_arch = "wasm32"))]
use super::MAX_LOG_FILE_BYTES;
use super::WEB_LOG_RING_BYTES;

#[cfg(not(target_arch = "wasm32"))]
struct RollingLogFile {
    file: std::fs::File,
    written: usize,
    max_bytes: usize,
}

#[cfg(not(target_arch = "wasm32"))]
impl RollingLogFile {
    fn open(logs_dir: &Path, max_bytes: usize) -> io::Result<Self> {
        std::fs::create_dir_all(logs_dir)?;
        let latest = logs_dir.join("latest.log");
        let previous = logs_dir.join("previous.log");
        if latest.is_file() {
            let _ = std::fs::remove_file(&previous);
            let _ = std::fs::rename(&latest, &previous);
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(true)
            .open(&latest)?;
        Ok(Self {
            file,
            written: 0,
            max_bytes,
        })
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        use std::io::{Read, Seek, SeekFrom, Write};

        if self.max_bytes == 0 || bytes.is_empty() {
            return;
        }
        if self.written.saturating_add(bytes.len()) <= self.max_bytes {
            if self.file.write_all(bytes).is_ok() {
                self.written += bytes.len();
            }
            return;
        }
        if bytes.len() >= self.max_bytes {
            let tail = &bytes[bytes.len() - self.max_bytes..];
            if self.file.set_len(0).is_ok()
                && self.file.seek(SeekFrom::Start(0)).is_ok()
                && self.file.write_all(tail).is_ok()
            {
                self.written = tail.len();
            }
            return;
        }
        let keep_target = (self.max_bytes / 2).min(self.max_bytes.saturating_sub(bytes.len()));
        let keep_len = self.written.min(keep_target);
        let mut kept = Vec::new();
        if keep_len > 0 && self.file.seek(SeekFrom::End(-(keep_len as i64))).is_ok() {
            let mut buf = vec![0u8; keep_len];
            if let Ok(n) = self.file.read(&mut buf) {
                buf.truncate(n);
                let start = buf
                    .iter()
                    .take(256)
                    .position(|&b| b == b'\n')
                    .map_or(0, |p| p + 1);
                kept.extend_from_slice(&buf[start..]);
            }
        }
        if self.file.set_len(0).is_ok() && self.file.seek(SeekFrom::Start(0)).is_ok() {
            let ok1 = kept.is_empty() || self.file.write_all(&kept).is_ok();
            let ok2 = self.file.write_all(bytes).is_ok();
            if ok1 && ok2 {
                self.written = kept.len() + bytes.len();
            }
        }
    }
}

pub(super) struct RollingLogSink {
    ring: BoundedTailBuffer,
    #[cfg(not(target_arch = "wasm32"))]
    file: Option<RollingLogFile>,
}

impl RollingLogSink {
    pub(super) fn new() -> Self {
        Self {
            ring: BoundedTailBuffer::new(MAX_LOG_TAIL_BYTES),
            #[cfg(not(target_arch = "wasm32"))]
            file: None,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn open_in(&mut self, logs_dir: &Path, max_bytes: usize) -> io::Result<()> {
        self.file = Some(RollingLogFile::open(logs_dir, max_bytes)?);
        Ok(())
    }

    pub(super) fn push(&mut self, bytes: &[u8]) {
        self.ring.push_slice(bytes);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(file) = self.file.as_mut() {
            file.write_bytes(bytes);
        }
    }

    pub(super) fn snapshot_redacted(&self, ctx: &RedactionContext) -> String {
        let raw = self.ring.snapshot_utf8();
        let redacted = redact_text(&raw, ctx);
        truncate_utf8_tail(&redacted, MAX_LOG_TAIL_BYTES)
    }
}

static LOG_SINK: OnceLock<Mutex<RollingLogSink>> = OnceLock::new();

pub(super) fn log_sink() -> &'static Mutex<RollingLogSink> {
    LOG_SINK.get_or_init(|| Mutex::new(RollingLogSink::new()))
}

#[derive(Clone, Copy, Debug)]
pub struct TeeLogMakeWriter;

pub struct TeeLogWriter {
    buf: Vec<u8>,
}

impl TeeLogWriter {
    fn flush_buffer(&mut self) {
        if self.buf.is_empty() {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::io::Write;
            let _ = io::stderr().write_all(&self.buf);
        }
        let mut sink = log_sink().lock().unwrap_or_else(|e| e.into_inner());
        sink.push(&self.buf);
        self.buf.clear();
    }
}

impl io::Write for TeeLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_buffer();
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = io::Write::flush(&mut io::stderr());
        }
        Ok(())
    }
}

impl Drop for TeeLogWriter {
    fn drop(&mut self) {
        self.flush_buffer();
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for TeeLogMakeWriter {
    type Writer = TeeLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        TeeLogWriter {
            buf: Vec::with_capacity(256),
        }
    }
}

pub fn init_tee_log_writer() -> TeeLogMakeWriter {
    #[cfg(not(target_arch = "wasm32"))]
    if !cfg!(test)
        && let Some(config_dir) = crate::user_dirs::config_dir()
    {
        let mut sink = log_sink().lock().unwrap_or_else(|e| e.into_inner());
        let _ = sink.open_in(&logs_dir(&config_dir), MAX_LOG_FILE_BYTES);
    }
    TeeLogMakeWriter
}

#[derive(Clone, Debug)]
pub(crate) struct WebLogRing {
    ring: BoundedTailBuffer,
}

impl WebLogRing {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            ring: BoundedTailBuffer::new(cap),
        }
    }

    pub(crate) fn push_line(&mut self, line: &str) {
        if line.is_empty() {
            return;
        }
        self.ring.push_slice(line.as_bytes());
        if !line.ends_with('\n') {
            self.ring.push_slice(b"\n");
        }
    }

    pub(crate) fn snapshot_redacted(&self, ctx: &RedactionContext) -> String {
        let raw = self.ring.snapshot_utf8();
        let redacted = redact_text(&raw, ctx);
        truncate_utf8_tail(&redacted, self.ring.max_len())
    }
}

static WEB_LOG_RING: OnceLock<Mutex<WebLogRing>> = OnceLock::new();

fn web_log_ring() -> &'static Mutex<WebLogRing> {
    WEB_LOG_RING.get_or_init(|| Mutex::new(WebLogRing::new(WEB_LOG_RING_BYTES)))
}

pub fn push_web_log_line(line: &str) {
    if let Ok(mut ring) = web_log_ring().try_lock() {
        ring.push_line(line);
    }
}

pub fn web_log_tail_snapshot() -> String {
    let ctx = RedactionContext::from_env();
    match web_log_ring().try_lock() {
        Ok(ring) => ring.snapshot_redacted(&ctx),
        Err(_) => String::new(),
    }
}

pub fn log_tail_snapshot() -> String {
    let ctx = RedactionContext::from_env();
    let sink = log_sink().lock().unwrap_or_else(|e| e.into_inner());
    sink.snapshot_redacted(&ctx)
}
