use std::io;
use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use mandrake_common::report::{
    ArchiveDigest, BuildInfo, EnvironmentInfo, FailureInfo, MAX_ARCHIVE_NAME_BYTES,
    MAX_BACKTRACE_BYTES, MAX_CLI_ARG_BYTES, MAX_CONFIG_TOML_BYTES, MAX_FAILURE_MESSAGE_BYTES,
    MAX_LIST_ENTRIES, MAX_LOCATION_BYTES, MAX_LOG_TAIL_BYTES, MAX_SHORT_FIELD_BYTES,
    RedactionContext, RenderFlags, ReportKind, ReportSubmission, ReportSurface, SCHEMA_VERSION,
    SessionTelemetry, compute_signature, redact_cli_args, redact_config_toml, redact_text,
};

#[cfg(not(target_arch = "wasm32"))]
use mandrake_common::report::{
    MAX_HASH_PREFIX_LEN, MAX_SCREENSHOT_BYTES, PendingCrashReport, Sha256, hex_encode,
    write_pending_report, write_session_telemetry,
};

pub const MANUAL_BUNDLE_SAVED_NOTICE: &str = "Bug bundle saved — open Mandrake Launcher to submit.";
pub const MAX_LOG_FILE_BYTES: usize = 512 * 1024;
pub const WEB_LOG_RING_BYTES: usize = 64 * 1024;
pub const MAX_PENDING_REPORTS: usize = 5;
pub const ENV_LAUNCHED_BY_LAUNCHER: &str = "MANDRAKE_LAUNCHED_BY_LAUNCHER";
pub const ENV_NO_CRASH_LAUNCHER: &str = "MANDRAKE_NO_CRASH_LAUNCHER";

const NO_TICK: u32 = u32::MAX;
const F12_MYTH_KEY: u8 = 0x0c;

static LIVE_TICK: AtomicU32 = AtomicU32::new(NO_TICK);
static HAS_CAMERA: AtomicBool = AtomicBool::new(false);
static LIVE_CAMERA: [AtomicU32; 6] = [
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
];
#[cfg(not(target_arch = "wasm32"))]
static LAST_PENDING_TS: AtomicU64 = AtomicU64::new(0);
#[cfg(not(target_arch = "wasm32"))]
static ARCHIVE_SCAN_GEN: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
struct LogRing {
    buf: Vec<u8>,
    cap: usize,
    head: usize,
    filled: bool,
}

impl LogRing {
    fn new(cap: usize) -> Self {
        Self {
            buf: Vec::new(),
            cap,
            head: 0,
            filled: false,
        }
    }

    fn push_slice(&mut self, data: &[u8]) {
        if self.cap == 0 || data.is_empty() {
            return;
        }
        if self.buf.capacity() < self.cap {
            self.buf.reserve_exact(self.cap - self.buf.len());
        }
        if data.len() >= self.cap {
            let tail = &data[data.len() - self.cap..];
            self.buf.clear();
            self.buf.extend_from_slice(tail);
            self.head = 0;
            self.filled = true;
            return;
        }
        if !self.filled {
            let avail = self.cap - self.buf.len();
            if data.len() <= avail {
                self.buf.extend_from_slice(data);
                if self.buf.len() == self.cap {
                    self.filled = true;
                    self.head = 0;
                }
            } else {
                self.buf.extend_from_slice(&data[..avail]);
                self.filled = true;
                let rem = &data[avail..];
                self.buf[..rem.len()].copy_from_slice(rem);
                self.head = rem.len();
            }
            return;
        }
        let first = (self.cap - self.head).min(data.len());
        self.buf[self.head..self.head + first].copy_from_slice(&data[..first]);
        let rest = data.len() - first;
        if rest > 0 {
            self.buf[..rest].copy_from_slice(&data[first..]);
            self.head = rest;
        } else {
            self.head = (self.head + first) % self.cap;
        }
    }

    fn snapshot_bytes(&self) -> Vec<u8> {
        if !self.filled || self.head == 0 {
            return self.buf.clone();
        }
        let mut out = Vec::with_capacity(self.buf.len());
        out.extend_from_slice(&self.buf[self.head..]);
        out.extend_from_slice(&self.buf[..self.head]);
        out
    }

    fn snapshot_utf8(&self) -> String {
        let bytes = self.snapshot_bytes();
        let text = String::from_utf8_lossy(&bytes);
        if self.filled
            && let Some(pos) = text.find('\n')
            && pos < 512
            && pos + 1 < text.len()
        {
            return text[pos + 1..].to_owned();
        }
        text.into_owned()
    }
}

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

struct RollingLogSink {
    ring: LogRing,
    #[cfg(not(target_arch = "wasm32"))]
    file: Option<RollingLogFile>,
}

impl RollingLogSink {
    fn new() -> Self {
        Self {
            ring: LogRing::new(MAX_LOG_TAIL_BYTES),
            #[cfg(not(target_arch = "wasm32"))]
            file: None,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn open_in(&mut self, logs_dir: &Path, max_bytes: usize) -> io::Result<()> {
        self.file = Some(RollingLogFile::open(logs_dir, max_bytes)?);
        Ok(())
    }

    fn push(&mut self, bytes: &[u8]) {
        self.ring.push_slice(bytes);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(file) = self.file.as_mut() {
            file.write_bytes(bytes);
        }
    }

    fn snapshot_redacted(&self, ctx: &RedactionContext) -> String {
        let raw = self.ring.snapshot_utf8();
        let redacted = redact_text(&raw, ctx);
        truncate_utf8_tail(&redacted, MAX_LOG_TAIL_BYTES)
    }
}

static LOG_SINK: OnceLock<Mutex<RollingLogSink>> = OnceLock::new();

fn log_sink() -> &'static Mutex<RollingLogSink> {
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
    ring: LogRing,
}

impl WebLogRing {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            ring: LogRing::new(cap),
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
        truncate_utf8_tail(&redacted, self.ring.cap)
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

pub fn logs_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("logs")
}

pub fn crash_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("crash")
}

pub fn last_session_path(config_dir: &Path) -> PathBuf {
    crash_dir(config_dir).join("last-session.json")
}

pub fn running_lock_path(config_dir: &Path) -> PathBuf {
    crash_dir(config_dir).join("running.lock")
}

struct LiveState {
    build: BuildInfo,
    environment: EnvironmentInfo,
    session: SessionTelemetry,
    #[cfg(not(target_arch = "wasm32"))]
    headless: bool,
    config_file: Option<PathBuf>,
    last_recording_path: Option<PathBuf>,
    #[cfg(not(target_arch = "wasm32"))]
    session_started_at: std::time::SystemTime,
}

impl LiveState {
    fn new() -> Self {
        Self {
            build: current_build_info(),
            environment: EnvironmentInfo {
                os_version: detect_os_version(),
                ..Default::default()
            },
            session: SessionTelemetry::default(),
            #[cfg(not(target_arch = "wasm32"))]
            headless: false,
            config_file: None,
            last_recording_path: None,
            #[cfg(not(target_arch = "wasm32"))]
            session_started_at: std::time::SystemTime::now(),
        }
    }

    fn snapshot_session(&self, ctx: &RedactionContext) -> SessionTelemetry {
        let mut session = self.session.clone();
        let tick = LIVE_TICK.load(Ordering::Relaxed);
        if tick != NO_TICK {
            session.tick = Some(tick);
        }
        if HAS_CAMERA.load(Ordering::Relaxed) {
            let cam = [
                f32::from_bits(LIVE_CAMERA[0].load(Ordering::Relaxed)),
                f32::from_bits(LIVE_CAMERA[1].load(Ordering::Relaxed)),
                f32::from_bits(LIVE_CAMERA[2].load(Ordering::Relaxed)),
                f32::from_bits(LIVE_CAMERA[3].load(Ordering::Relaxed)),
                f32::from_bits(LIVE_CAMERA[4].load(Ordering::Relaxed)),
                f32::from_bits(LIVE_CAMERA[5].load(Ordering::Relaxed)),
            ];
            if cam.iter().all(|v| v.is_finite()) {
                session.camera = Some(cam);
            }
        }
        sanitize_session(&mut session, ctx);
        session
    }

    fn snapshot_environment(&self, ctx: &RedactionContext) -> EnvironmentInfo {
        let mut env = self.environment.clone();
        if let Some(v) = env.os_version.as_mut() {
            *v = truncate_utf8_head(&redact_text(v, ctx), MAX_SHORT_FIELD_BYTES);
        }
        if let Some(v) = env.gpu_name.as_mut() {
            *v = truncate_utf8_head(&redact_text(v, ctx), MAX_SHORT_FIELD_BYTES);
        }
        if let Some(v) = env.gpu_backend.as_mut() {
            *v = truncate_utf8_head(v, MAX_SHORT_FIELD_BYTES);
        }
        if let Some(v) = env.gpu_driver.as_mut() {
            *v = truncate_utf8_head(&redact_text(v, ctx), MAX_SHORT_FIELD_BYTES);
        }
        if let Some(v) = env.audio_backend.as_mut() {
            *v = truncate_utf8_head(v, MAX_SHORT_FIELD_BYTES);
        }
        if let Some(sf) = env.scale_factor
            && (!sf.is_finite() || sf <= 0.0)
        {
            env.scale_factor = None;
        }
        env
    }
}

static LIVE_STATE: OnceLock<Mutex<LiveState>> = OnceLock::new();

fn live_state() -> &'static Mutex<LiveState> {
    LIVE_STATE.get_or_init(|| Mutex::new(LiveState::new()))
}

pub fn current_build_info() -> BuildInfo {
    let surface = if cfg!(target_arch = "wasm32") {
        ReportSurface::Web
    } else if env_flag_truthy(ENV_LAUNCHED_BY_LAUNCHER) {
        ReportSurface::DesktopLauncher
    } else {
        ReportSurface::DesktopStandalone
    };
    BuildInfo {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        commit: truncate_utf8_head(crate::screenshot::COMMIT, MAX_SHORT_FIELD_BYTES),
        profile: if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
        .to_owned(),
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        surface,
    }
}

fn env_flag_truthy(name: &str) -> bool {
    if cfg!(target_arch = "wasm32") {
        return false;
    }
    std::env::var(name).is_ok_and(|v| is_truthy_env(&v))
}

fn is_truthy_env(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && !matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        )
}

pub fn should_spawn_crash_launcher(
    headless: bool,
    env_launched_by_launcher: bool,
    env_no_crash_launcher: bool,
    is_test: bool,
) -> bool {
    !headless && !env_launched_by_launcher && !env_no_crash_launcher && !is_test
}

pub(crate) fn is_bug_bundle_shortcut(
    key: crate::controls::MythKey,
    held: crate::controls::Modifiers,
) -> bool {
    key.0 == F12_MYTH_KEY && held.shift && !held.ctrl && !held.alt
}

pub fn update_tick_atomic(tick: Option<u32>) {
    LIVE_TICK.store(tick.unwrap_or(NO_TICK), Ordering::Relaxed);
}

pub fn update_camera_atomic(camera: [f32; 6]) {
    if !camera.iter().all(|v| v.is_finite()) {
        return;
    }
    for (slot, val) in LIVE_CAMERA.iter().zip(camera) {
        slot.store(val.to_bits(), Ordering::Relaxed);
    }
    HAS_CAMERA.store(true, Ordering::Relaxed);
}

pub fn clear_camera_atomic() {
    HAS_CAMERA.store(false, Ordering::Relaxed);
}

pub fn record_raw_cli_args(args: &[String]) {
    let ctx = RedactionContext::from_env();
    let redacted = sanitize_cli_args(args, &ctx);
    let mut state = live_state().lock().unwrap_or_else(|e| e.into_inner());
    state.session.cli_args = redacted;
}

pub fn init_session_from_args(args: &crate::args::Args) {
    let (chosen_game, _game_dir) = crate::tfl_game::chosen_game(args);
    let game_name = match chosen_game {
        mandrake_tag::tfl::Game::Myth2 => "myth2",
        mandrake_tag::tfl::Game::Tfl => "tfl",
        mandrake_tag::tfl::Game::Myth3 => "myth3",
    };
    let mode = if args.is_headless() {
        "headless"
    } else if args.net_host.is_some() {
        "multiplayer_host"
    } else if args.net_join.is_some() {
        "multiplayer_join"
    } else if args.replay.is_some() {
        "film_replay"
    } else if crate::args::wants_menu(args) {
        "menu"
    } else {
        "solo"
    };

    let conf_path = args.conf.clone().or_else(crate::conf::in_use);
    let graphics_preset = conf_path
        .as_deref()
        .and_then(detect_graphics_preset_from_file);
    let (vsync, _) = crate::startup::vsync_wanted(args);
    let (hdr_mode, _) = crate::startup::hdr_wanted(args);
    let render_flags = RenderFlags {
        water: Some(match args.water {
            Some(crate::args::Water::Enhanced) => "enhanced".to_owned(),
            Some(crate::args::Water::Off) | None => "off".to_owned(),
        }),
        fire: Some(match args.fire.unwrap_or_default() {
            crate::args::Fire::Enhanced => "enhanced".to_owned(),
            crate::args::Fire::Off => "off".to_owned(),
        }),
        fog: Some(
            args.fog
                .map(|f| f.name().to_owned())
                .unwrap_or_else(|| "auto".to_owned()),
        ),
        resolution_scale: Some((args.resolution_scale * 100.0).round().clamp(25.0, 200.0) as u32),
        hdr: Some(match hdr_mode {
            crate::args::HdrMode::Auto => "auto".to_owned(),
            crate::args::HdrMode::On => "on".to_owned(),
            crate::args::HdrMode::Off => "off".to_owned(),
        }),
        vsync: Some(vsync),
    };

    let raw_cli: Vec<String> = if cfg!(target_arch = "wasm32") {
        Vec::new()
    } else {
        std::env::args().skip(1).collect()
    };
    let ctx = RedactionContext::from_env();
    let cli_args = sanitize_cli_args(&raw_cli, &ctx);

    {
        let mut state = live_state().lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(not(target_arch = "wasm32"))]
        {
            state.headless = args.is_headless();
        }
        state.config_file = conf_path;
        state.session.game = Some(game_name.to_owned());
        state.session.mode = Some(mode.to_owned());
        state.session.graphics_preset = graphics_preset;
        state.session.render_flags = Some(render_flags);
        if !cli_args.is_empty() {
            state.session.cli_args = cli_args;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    if !cfg!(test) {
        let tags_dir = match chosen_game {
            mandrake_tag::tfl::Game::Myth2 => args.archive.parent().map(Path::to_path_buf),
            mandrake_tag::tfl::Game::Tfl | mandrake_tag::tfl::Game::Myth3 => {
                _game_dir.as_ref().map(|d| d.join("tags"))
            }
        };
        let plugins_dir = match chosen_game {
            mandrake_tag::tfl::Game::Myth2 => args
                .archive
                .parent()
                .and_then(Path::parent)
                .map(|d| d.join("plugins")),
            mandrake_tag::tfl::Game::Tfl | mandrake_tag::tfl::Game::Myth3 => {
                _game_dir.as_ref().map(|d| d.join("plugins"))
            }
        };
        let plugin_names: Vec<String> = args
            .plugin
            .iter()
            .chain(args.enhancement_packs.iter())
            .chain(args.enhancement_pack.iter())
            .cloned()
            .collect();
        schedule_archive_digest_scan(tags_dir, plugins_dir, plugin_names);
    }

    flush_session_telemetry();
}

pub fn set_gpu_info(
    gpu_name: &str,
    gpu_backend: &str,
    driver: &str,
    driver_info: &str,
    window_size: [u32; 2],
    scale_factor: f32,
) {
    let gpu_driver = match (driver.trim(), driver_info.trim()) {
        ("", "") => None,
        (d, "") => Some(d.to_owned()),
        ("", info) => Some(info.to_owned()),
        (d, info) => Some(format!("{d} ({info})")),
    };
    {
        let mut state = live_state().lock().unwrap_or_else(|e| e.into_inner());
        state.environment.gpu_name = Some(gpu_name.to_owned());
        state.environment.gpu_backend = Some(gpu_backend.to_owned());
        state.environment.gpu_driver = gpu_driver;
        state.environment.window_size = Some(window_size);
        if scale_factor.is_finite() && scale_factor > 0.0 {
            state.environment.scale_factor = Some(scale_factor);
        }
    }
    flush_session_telemetry();
}

pub fn set_window_metrics(window_size: [u32; 2], scale_factor: Option<f32>) {
    let mut state = live_state().lock().unwrap_or_else(|e| e.into_inner());
    state.environment.window_size = Some(window_size);
    if let Some(sf) = scale_factor
        && sf.is_finite()
        && sf > 0.0
    {
        state.environment.scale_factor = Some(sf);
    }
}

pub fn set_audio_info(backend: Option<String>, sample_rate: Option<u32>) {
    let mut state = live_state().lock().unwrap_or_else(|e| e.into_inner());
    state.environment.audio_backend = backend;
    state.environment.audio_sample_rate = sample_rate;
}

pub fn enter_menu(game: &str) {
    update_tick_atomic(None);
    clear_camera_atomic();
    {
        let mut state = live_state().lock().unwrap_or_else(|e| e.into_inner());
        state.session.game = Some(game.to_owned());
        state.session.mode = Some("menu".to_owned());
        state.session.map_name = None;
        state.session.mesh_tag = None;
        state.session.difficulty = None;
        state.session.tick = None;
        state.session.is_paused = None;
        state.session.game_speed = None;
        state.session.camera = None;
    }
    flush_session_telemetry();
}

#[allow(clippy::too_many_arguments)]
pub fn enter_map(
    game: &str,
    mode: &str,
    map_name: &str,
    mesh_tag: &str,
    difficulty: Option<i16>,
    game_speed: Option<f32>,
    is_paused: bool,
    active_plugins: &[String],
) {
    update_tick_atomic(Some(0));
    {
        let mut state = live_state().lock().unwrap_or_else(|e| e.into_inner());
        state.session.game = Some(game.to_owned());
        state.session.mode = Some(mode.to_owned());
        state.session.map_name = Some(map_name.to_owned());
        state.session.mesh_tag = Some(mesh_tag.to_owned());
        state.session.difficulty = difficulty.map(|d| difficulty_label(d).to_owned());
        state.session.tick = Some(0);
        state.session.is_paused = Some(is_paused);
        state.session.game_speed = game_speed.filter(|s| s.is_finite());
        if !active_plugins.is_empty() && state.session.active_plugins.is_empty() {
            state.session.active_plugins = active_plugins
                .iter()
                .take(MAX_LIST_ENTRIES)
                .map(|name| ArchiveDigest {
                    name: truncate_utf8_head(name, MAX_ARCHIVE_NAME_BYTES),
                    size_bytes: 0,
                    sha256_prefix: String::new(),
                })
                .collect();
        }
    }
    flush_session_telemetry();
}

pub fn set_pause_and_speed(is_paused: bool, game_speed: Option<f32>) {
    let mut state = live_state().lock().unwrap_or_else(|e| e.into_inner());
    state.session.is_paused = Some(is_paused);
    if let Some(speed) = game_speed.filter(|s| s.is_finite()) {
        state.session.game_speed = Some(speed);
    }
}

pub fn set_last_recording_path(path: Option<PathBuf>) {
    let mut state = live_state().lock().unwrap_or_else(|e| e.into_inner());
    state.last_recording_path = path;
}

pub fn last_recording_path() -> Option<PathBuf> {
    live_state()
        .try_lock()
        .ok()
        .and_then(|s| s.last_recording_path.clone())
}

pub fn set_web_build_commit(commit: &str) {
    let trimmed = commit.trim();
    if trimmed.is_empty() {
        return;
    }
    if let Ok(mut state) = live_state().try_lock() {
        state.build.commit = truncate_utf8_head(trimmed, MAX_SHORT_FIELD_BYTES);
    }
}

pub fn build_web_report_submission(
    kind: ReportKind,
    failure: Option<FailureInfo>,
    log_tail_override: Option<String>,
) -> ReportSubmission {
    let ctx = RedactionContext::from_env();
    // Use try_lock so a panic while holding state locks never deadlocks the hook.
    let (mut build, environment, session, config_file) = match live_state().try_lock() {
        Ok(state) => (
            state.build.clone(),
            state.snapshot_environment(&ctx),
            state.snapshot_session(&ctx),
            state.config_file.clone(),
        ),
        Err(_) => (
            current_build_info(),
            EnvironmentInfo::default(),
            SessionTelemetry::default(),
            None,
        ),
    };
    build.surface = ReportSurface::Web;

    let failure = failure.map(|f| redact_failure_info(f, &ctx));
    let log_tail_text = match log_tail_override {
        Some(raw) => truncate_utf8_tail(&redact_text(&raw, &ctx), WEB_LOG_RING_BYTES),
        None => web_log_tail_snapshot(),
    };
    let log_tail = (!log_tail_text.is_empty()).then_some(log_tail_text);

    let config_toml = config_file
        .or_else(crate::conf::in_use)
        .as_deref()
        .and_then(|p| read_redacted_config_toml(p, &ctx));

    let signature = compute_signature(
        kind,
        session.game.as_deref(),
        failure.as_ref().and_then(|f| f.location.as_deref()),
        failure.as_ref().and_then(|f| f.message.as_deref()),
    );

    ReportSubmission {
        schema_version: SCHEMA_VERSION,
        challenge: None,
        kind,
        signature,
        build,
        environment,
        session,
        failure,
        user: None,
        log_tail,
        config_toml,
        attachments: None,
    }
}

pub fn difficulty_label(difficulty: i16) -> &'static str {
    match difficulty {
        0 => "timid",
        1 => "simple",
        2 => "normal",
        3 => "heroic",
        4 => "legendary",
        _ => "unknown",
    }
}

pub fn flush_session_telemetry() {
    #[cfg(not(target_arch = "wasm32"))]
    if !cfg!(test)
        && let Some(config_dir) = crate::user_dirs::config_dir()
    {
        let _ = flush_session_telemetry_in(&config_dir);
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn flush_session_telemetry_in(config_dir: &Path) -> io::Result<PathBuf> {
    let ctx = RedactionContext::from_env();
    let session = {
        let state = live_state().lock().unwrap_or_else(|e| e.into_inner());
        state.snapshot_session(&ctx)
    };
    let path = last_session_path(config_dir);
    write_session_telemetry(&path, &session).map_err(io::Error::other)?;
    Ok(path)
}

#[cfg(not(target_arch = "wasm32"))]
pub struct RunningSentinel {
    path: Option<PathBuf>,
}

#[cfg(target_arch = "wasm32")]
pub struct RunningSentinel;

impl RunningSentinel {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn acquire() -> Option<Self> {
        if cfg!(test) {
            return None;
        }
        let config_dir = crate::user_dirs::config_dir()?;
        Self::acquire_in(&config_dir).ok()
    }

    #[cfg(target_arch = "wasm32")]
    pub fn acquire() -> Option<Self> {
        None
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn acquire_in(config_dir: &Path) -> io::Result<Self> {
        let path = running_lock_path(config_dir);
        let payload = format!(
            "pid={}\nstarted_at={}\n",
            std::process::id(),
            unix_timestamp_secs()
        );
        mandrake_common::desktop::write_replacing(&path, payload)?;
        Ok(Self { path: Some(path) })
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for RunningSentinel {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn has_stale_running_sentinel(config_dir: &Path) -> bool {
    running_lock_path(config_dir).is_file()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn clear_running_sentinel(config_dir: &Path) {
    let _ = std::fs::remove_file(running_lock_path(config_dir));
}

#[cfg(not(target_arch = "wasm32"))]
pub fn install_panic_hook() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            thread_local! {
                static IN_HOOK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
            }
            let reentered = IN_HOOK.with(|flag| flag.replace(true));
            if reentered {
                prev(info);
                return;
            }
            let message = panic_payload_message(info);
            let location = info
                .location()
                .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()));
            let backtrace = std::backtrace::Backtrace::force_capture().to_string();

            let pending_path = if !cfg!(test) {
                crate::user_dirs::config_dir().and_then(|dir| {
                    write_failure_report_in(
                        &dir,
                        ReportKind::Panic,
                        FailureInfo {
                            message: Some(message),
                            location,
                            exit_code: Some(101),
                            signal: None,
                            backtrace: Some(backtrace),
                        },
                        None,
                        None,
                    )
                    .ok()
                })
            } else {
                None
            };

            prev(info);

            if let Some(path) = pending_path {
                handoff_to_launcher_or_fallback(&path, ReportKind::Panic);
            }
            IN_HOOK.with(|flag| flag.set(false));
        }));
    });
}

#[cfg(target_arch = "wasm32")]
pub fn install_panic_hook() {}

#[cfg(not(target_arch = "wasm32"))]
pub fn record_fatal_error(err: &anyhow::Error) {
    if cfg!(test) {
        return;
    }
    let message = format!("{err:#}");
    let backtrace = match err.backtrace().status() {
        std::backtrace::BacktraceStatus::Captured => Some(err.backtrace().to_string()),
        _ => None,
    };
    let Some(config_dir) = crate::user_dirs::config_dir() else {
        return;
    };
    if let Ok(path) = write_failure_report_in(
        &config_dir,
        ReportKind::FatalError,
        FailureInfo {
            message: Some(message),
            location: None,
            exit_code: Some(1),
            signal: None,
            backtrace,
        },
        None,
        None,
    ) {
        handoff_to_launcher_or_fallback(&path, ReportKind::FatalError);
    }
}

#[cfg(target_arch = "wasm32")]
pub fn record_fatal_error(_err: &anyhow::Error) {}

pub fn record_hang(tick: Option<u32>, silent_ms: u64) {
    if let Some(t) = tick {
        update_tick_atomic(Some(t));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if !cfg!(test)
        && let Some(config_dir) = crate::user_dirs::config_dir()
    {
        let _ = record_hang_in(&config_dir, tick, silent_ms);
    }
    #[cfg(target_arch = "wasm32")]
    let _ = silent_ms;
}

#[cfg(not(target_arch = "wasm32"))]
pub fn record_hang_in(config_dir: &Path, tick: Option<u32>, silent_ms: u64) -> io::Result<PathBuf> {
    if let Some(t) = tick {
        update_tick_atomic(Some(t));
    }
    let detail = match tick {
        Some(t) => format!(
            "Window unresponsive for {} s at game tick {t}",
            silent_ms / 1000
        ),
        None => format!(
            "Window unresponsive for {} s with no active map",
            silent_ms / 1000
        ),
    };
    write_failure_report_in(
        config_dir,
        ReportKind::Hang,
        FailureInfo {
            message: Some(detail),
            location: None,
            exit_code: None,
            signal: None,
            backtrace: None,
        },
        None,
        None,
    )
}

pub fn record_sim_stop(reason: &str, detail: &str, film_path: Option<&Path>) -> Option<PathBuf> {
    #[cfg(not(target_arch = "wasm32"))]
    if !cfg!(test)
        && let Some(config_dir) = crate::user_dirs::config_dir()
    {
        return record_sim_stop_in(&config_dir, reason, detail, film_path).ok();
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = film_path;
        crate::web::notify_sim_stop(reason, detail);
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (reason, detail, film_path);
    None
}

#[cfg(not(target_arch = "wasm32"))]
pub fn record_sim_stop_in(
    config_dir: &Path,
    reason: &str,
    detail: &str,
    film_path: Option<&Path>,
) -> io::Result<PathBuf> {
    write_failure_report_in(
        config_dir,
        ReportKind::SimStop,
        FailureInfo {
            message: Some(format!("{reason}: {detail}")),
            location: None,
            exit_code: None,
            signal: None,
            backtrace: None,
        },
        film_path.map(Path::to_path_buf),
        None,
    )
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn record_manual_bundle(
    size: (u32, u32),
    pixels: &crate::screenshot::Pixels,
    film_path: Option<&Path>,
) -> io::Result<PathBuf> {
    let config_dir = crate::user_dirs::config_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "config directory unavailable"))?;
    record_manual_bundle_in(&config_dir, size, pixels, film_path)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn record_manual_bundle_in(
    config_dir: &Path,
    size: (u32, u32),
    pixels: &crate::screenshot::Pixels,
    film_path: Option<&Path>,
) -> io::Result<PathBuf> {
    let dir = crash_dir(config_dir);
    std::fs::create_dir_all(&dir)?;
    let ts = next_pending_timestamp_ms();
    let shot_path = dir.join(format!("shot-{ts}.png"));
    let written_shot = match write_bounded_png(&shot_path, size, pixels) {
        Ok(()) => Some(shot_path),
        Err(e) => {
            tracing::warn!("bug bundle screenshot write failed: {e}");
            None
        }
    };
    let pending = write_failure_report_in(
        config_dir,
        ReportKind::Manual,
        FailureInfo {
            message: Some("User-triggered in-game bug report".to_owned()),
            location: None,
            exit_code: None,
            signal: None,
            backtrace: None,
        },
        film_path.map(Path::to_path_buf),
        written_shot,
    )?;
    prune_old_crash_files(&dir, "shot-", ".png", MAX_PENDING_REPORTS);
    Ok(pending)
}

#[cfg(not(target_arch = "wasm32"))]
fn write_bounded_png(
    path: &Path,
    (width, height): (u32, u32),
    pixels: &crate::screenshot::Pixels,
) -> io::Result<()> {
    if width == 0 || height == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "empty screenshot dimensions",
        ));
    }
    let rgba = pixels.to_rgba8();
    let base = image::RgbaImage::from_raw(width, height, rgba.into_owned())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "pixel buffer mismatch"))?;

    let caps = [(1920u32, 1080u32), (1280, 720), (960, 540), (640, 360)];
    let mut last_bytes = Vec::new();
    for (max_w, max_h) in caps {
        let img = fit_within(&base, max_w, max_h);
        let mut encoded = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new_with_quality(
            &mut encoded,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::Adaptive,
        );
        image::ImageEncoder::write_image(
            encoder,
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(io::Error::other)?;
        if encoded.len() <= MAX_SCREENSHOT_BYTES {
            mandrake_common::desktop::write_replacing(path, encoded)?;
            return Ok(());
        }
        last_bytes = encoded;
    }
    Err(io::Error::other(format!(
        "encoded screenshot ({} bytes) exceeds {} byte budget",
        last_bytes.len(),
        MAX_SCREENSHOT_BYTES
    )))
}

#[cfg(not(target_arch = "wasm32"))]
fn fit_within(
    img: &image::RgbaImage,
    max_w: u32,
    max_h: u32,
) -> std::borrow::Cow<'_, image::RgbaImage> {
    let (w, h) = (img.width(), img.height());
    if w <= max_w && h <= max_h {
        return std::borrow::Cow::Borrowed(img);
    }
    let scale = (f64::from(max_w) / f64::from(w)).min(f64::from(max_h) / f64::from(h));
    let nw = ((f64::from(w) * scale).round() as u32).max(1);
    let nh = ((f64::from(h) * scale).round() as u32).max(1);
    std::borrow::Cow::Owned(image::imageops::resize(
        img,
        nw,
        nh,
        image::imageops::FilterType::Triangle,
    ))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn write_failure_report_in(
    config_dir: &Path,
    kind: ReportKind,
    failure: FailureInfo,
    explicit_film_path: Option<PathBuf>,
    screenshot_path: Option<PathBuf>,
) -> io::Result<PathBuf> {
    let ctx = RedactionContext::from_env();
    let (build, environment, session, config_file, candidate_film, started_at) = {
        let state = live_state().lock().unwrap_or_else(|e| e.into_inner());
        (
            state.build.clone(),
            state.snapshot_environment(&ctx),
            state.snapshot_session(&ctx),
            state.config_file.clone(),
            state.last_recording_path.clone(),
            state.session_started_at,
        )
    };

    let _ = write_session_telemetry(&last_session_path(config_dir), &session);

    let failure = redact_failure_info(failure, &ctx);
    let log_tail = {
        let sink = log_sink().lock().unwrap_or_else(|e| e.into_inner());
        let text = sink.snapshot_redacted(&ctx);
        (!text.is_empty()).then_some(text)
    };
    let config_toml = config_file
        .as_deref()
        .and_then(|p| read_redacted_config_toml(p, &ctx));
    let film_path = explicit_film_path
        .or_else(|| resolve_recent_film(candidate_film.as_deref(), started_at))
        .filter(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned());
    let screenshot_path = screenshot_path
        .filter(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned());

    let signature = compute_signature(
        kind,
        session.game.as_deref(),
        failure.location.as_deref(),
        failure.message.as_deref(),
    );
    let report = PendingCrashReport {
        schema_version: SCHEMA_VERSION,
        created_at: unix_timestamp_secs(),
        kind,
        build,
        environment,
        session,
        failure: Some(failure),
        log_tail,
        config_toml,
        film_path,
        screenshot_path,
    };

    let dir = crash_dir(config_dir);
    let ts = next_pending_timestamp_ms();
    let pending_path = dir.join(format!("pending-{ts}.json"));
    write_pending_report(&pending_path, &report).map_err(io::Error::other)?;
    prune_old_crash_files(&dir, "pending-", ".json", MAX_PENDING_REPORTS);

    tracing::debug!(
        "crash_report: wrote {} (kind={}, sig={})",
        pending_path.display(),
        kind,
        signature
    );
    Ok(pending_path)
}

#[cfg(not(target_arch = "wasm32"))]
fn handoff_to_launcher_or_fallback(pending_path: &Path, kind: ReportKind) {
    let headless = live_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .headless;
    let launched_by_launcher = env_flag_truthy(ENV_LAUNCHED_BY_LAUNCHER);
    let no_crash_launcher = env_flag_truthy(ENV_NO_CRASH_LAUNCHER);

    eprintln!("mandrake: crash report saved to {}", pending_path.display());

    if should_spawn_crash_launcher(
        headless,
        launched_by_launcher,
        no_crash_launcher,
        cfg!(test),
    ) && let Some(launcher) = mandrake_common::desktop::resolve_mandrake_launcher_binary()
        && spawn_crash_launcher(&launcher, pending_path).is_ok()
    {
        return;
    }

    if !headless && !launched_by_launcher && !cfg!(test) {
        let title = match kind {
            ReportKind::Panic => "Mandrake Crashed",
            _ => "Mandrake Encountered a Fatal Error",
        };
        let body = format!(
            "A redacted crash report was saved to:\n{}\n\nOpen Mandrake Launcher to review and submit it.",
            pending_path.display()
        );
        mandrake_common::desktop::show_message_dialog(
            title,
            &body,
            mandrake_common::desktop::DialogKind::Error,
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_crash_launcher(launcher: &Path, pending_path: &Path) -> io::Result<()> {
    use std::process::{Command, Stdio};

    Command::new(launcher)
        .arg("--report-crash")
        .arg(pending_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

#[cfg(not(target_arch = "wasm32"))]
fn prune_old_crash_files(dir: &Path, prefix: &str, suffix: &str, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut matching: Vec<(String, PathBuf)> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_owned();
            (name.starts_with(prefix) && name.ends_with(suffix)).then(|| (name, e.path()))
        })
        .collect();
    if matching.len() <= keep {
        return;
    }
    matching.sort_by(|a, b| a.0.cmp(&b.0));
    let remove_count = matching.len() - keep;
    for (_, path) in matching.into_iter().take(remove_count) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_recent_film(
    candidate: Option<&Path>,
    session_started_at: std::time::SystemTime,
) -> Option<PathBuf> {
    let path = candidate?;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let modified = meta.modified().ok()?;
    let slack = session_started_at
        .checked_sub(std::time::Duration::from_secs(2))
        .unwrap_or(session_started_at);
    (modified >= slack).then(|| path.to_path_buf())
}

fn read_redacted_config_toml(path: &Path, ctx: &RedactionContext) -> Option<String> {
    let text = crate::config_store::read_to_string(path).ok()?;
    let redacted = redact_config_toml(&text, ctx);
    Some(truncate_utf8_head(&redacted, MAX_CONFIG_TOML_BYTES))
}

#[cfg(not(target_arch = "wasm32"))]
fn schedule_archive_digest_scan(
    tags_dir: Option<PathBuf>,
    plugins_dir: Option<PathBuf>,
    plugin_names: Vec<String>,
) {
    let scan_gen = ARCHIVE_SCAN_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = std::thread::Builder::new()
        .name("m2-archive-digest".to_owned())
        .spawn(move || {
            let archives = tags_dir
                .as_deref()
                .map(scan_archive_dir)
                .unwrap_or_default();
            let plugins = plugins_dir
                .as_deref()
                .map(|dir| scan_plugin_names(dir, &plugin_names))
                .unwrap_or_default();
            if ARCHIVE_SCAN_GEN.load(Ordering::SeqCst) != scan_gen {
                return;
            }
            {
                let mut state = live_state().lock().unwrap_or_else(|e| e.into_inner());
                state.session.tag_archives = archives;
                if !plugins.is_empty() {
                    state.session.active_plugins = plugins;
                }
            }
            flush_session_telemetry();
        });
}

#[cfg(not(target_arch = "wasm32"))]
fn scan_archive_dir(dir: &Path) -> Vec<ArchiveDigest> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = read
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    files
        .into_iter()
        .take(MAX_LIST_ENTRIES)
        .filter_map(|p| digest_archive_file(&p))
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
fn scan_plugin_names(plugins_dir: &Path, names: &[String]) -> Vec<ArchiveDigest> {
    let mut out = Vec::new();
    for name in names.iter().take(MAX_LIST_ENTRIES) {
        let direct = plugins_dir.join(name);
        let with_tag = plugins_dir.join(format!("{name}.tag"));
        if let Some(d) = digest_archive_file(&direct).or_else(|| digest_archive_file(&with_tag)) {
            out.push(d);
        } else {
            out.push(ArchiveDigest {
                name: truncate_utf8_head(name, MAX_ARCHIVE_NAME_BYTES),
                size_bytes: 0,
                sha256_prefix: String::new(),
            });
        }
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
pub fn digest_archive_file(path: &Path) -> Option<ArchiveDigest> {
    use std::io::Read;

    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let name = path.file_name()?.to_string_lossy().into_owned();
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    let digest = hasher.finalize();
    let hex = hex_encode(&digest);
    Some(ArchiveDigest {
        name: truncate_utf8_head(&name, MAX_ARCHIVE_NAME_BYTES),
        size_bytes: meta.len(),
        sha256_prefix: hex[..MAX_HASH_PREFIX_LEN.min(hex.len())].to_owned(),
    })
}

fn detect_graphics_preset_from_file(path: &Path) -> Option<String> {
    let text = crate::config_store::read_to_string(path).ok()?;
    let state = mandrake_conf::read_preferences(&text).ok()?;
    let label = match state.preset() {
        mandrake_conf::PreferencesPreset::ModernRetro => "modern_retro",
        mandrake_conf::PreferencesPreset::TwiceBornHd => "twice_born_hd",
        mandrake_conf::PreferencesPreset::Original => "original",
        mandrake_conf::PreferencesPreset::Custom => "custom",
    };
    Some(label.to_owned())
}

fn detect_os_version() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(text) = std::fs::read_to_string("/etc/os-release") {
            for line in text.lines() {
                if let Some(val) = line.strip_prefix("PRETTY_NAME=") {
                    let clean = val.trim().trim_matches('"').trim();
                    if !clean.is_empty() {
                        return Some(truncate_utf8_head(clean, MAX_SHORT_FIELD_BYTES));
                    }
                }
            }
        }
        if let Ok(rel) = std::fs::read_to_string("/proc/sys/kernel/osrelease") {
            let trimmed = rel.trim();
            if !trimmed.is_empty() {
                return Some(truncate_utf8_head(
                    &format!("Linux {trimmed}"),
                    MAX_SHORT_FIELD_BYTES,
                ));
            }
        }
        None
    }
    #[cfg(target_os = "macos")]
    {
        let text =
            std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist").ok()?;
        let key = "<key>ProductVersion</key>";
        let after = text.split_once(key)?.1;
        let start = after.find("<string>")? + "<string>".len();
        let end = after[start..].find("</string>")?;
        let ver = after[start..start + end].trim();
        (!ver.is_empty())
            .then(|| truncate_utf8_head(&format!("macOS {ver}"), MAX_SHORT_FIELD_BYTES))
    }
    #[cfg(target_os = "windows")]
    {
        Some("Windows".to_owned())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

pub(crate) fn panic_payload_message(info: &std::panic::PanicHookInfo<'_>) -> String {
    if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "panic occurred".to_owned()
    }
}

fn redact_failure_info(mut failure: FailureInfo, ctx: &RedactionContext) -> FailureInfo {
    if let Some(msg) = failure.message.as_mut() {
        *msg = truncate_utf8_head(&redact_text(msg, ctx), MAX_FAILURE_MESSAGE_BYTES);
    }
    if let Some(loc) = failure.location.as_mut() {
        *loc = truncate_utf8_head(&redact_text(loc, ctx), MAX_LOCATION_BYTES);
    }
    if let Some(bt) = failure.backtrace.as_mut() {
        *bt = truncate_utf8_head(&redact_text(bt, ctx), MAX_BACKTRACE_BYTES);
    }
    failure
}

fn sanitize_cli_args(args: &[String], ctx: &RedactionContext) -> Vec<String> {
    redact_cli_args(args, ctx)
        .into_iter()
        .take(MAX_LIST_ENTRIES)
        .map(|arg| truncate_utf8_head(&arg, MAX_CLI_ARG_BYTES))
        .collect()
}

fn sanitize_session(session: &mut SessionTelemetry, ctx: &RedactionContext) {
    for opt in [
        &mut session.game,
        &mut session.mode,
        &mut session.map_name,
        &mut session.mesh_tag,
        &mut session.difficulty,
        &mut session.graphics_preset,
    ] {
        if let Some(v) = opt.as_mut() {
            *v = truncate_utf8_head(&redact_text(v, ctx), MAX_SHORT_FIELD_BYTES);
        }
    }
    if let Some(speed) = session.game_speed
        && !speed.is_finite()
    {
        session.game_speed = None;
    }
    if let Some(cam) = session.camera
        && !cam.iter().all(|v| v.is_finite())
    {
        session.camera = None;
    }
    session.cli_args = sanitize_cli_args(&session.cli_args, ctx);
    session.tag_archives.truncate(MAX_LIST_ENTRIES);
    session.active_plugins.truncate(MAX_LIST_ENTRIES);
}

fn truncate_utf8_head(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

fn truncate_utf8_tail(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut start = text.len() - max_bytes;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_owned()
}

#[cfg(not(target_arch = "wasm32"))]
fn unix_timestamp_secs() -> u64 {
    crate::clock::SystemTime::now()
        .duration_since(crate::clock::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(not(target_arch = "wasm32"))]
fn next_pending_timestamp_ms() -> u64 {
    let now_ms = crate::clock::SystemTime::now()
        .duration_since(crate::clock::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let mut prev = LAST_PENDING_TS.load(Ordering::Relaxed);
    loop {
        let next = now_ms.max(prev.saturating_add(1));
        match LAST_PENDING_TS.compare_exchange_weak(prev, next, Ordering::SeqCst, Ordering::Relaxed)
        {
            Ok(_) => return next,
            Err(actual) => prev = actual,
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use mandrake_common::report::{
        read_pending_report, read_session_telemetry, validate_submission,
    };

    static TEST_STATE_LOCK: Mutex<()> = Mutex::new(());

    fn unique_temp_dir(label: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mandrake-crash-report-{label}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn running_sentinel_created_on_acquire_and_removed_on_clean_drop() {
        let dir = unique_temp_dir("sentinel");
        assert!(!has_stale_running_sentinel(&dir));

        {
            let _guard = RunningSentinel::acquire_in(&dir).unwrap();
            assert!(has_stale_running_sentinel(&dir));
            let content = std::fs::read_to_string(running_lock_path(&dir)).unwrap();
            assert!(content.contains(&format!("pid={}", std::process::id())));
        }

        assert!(!has_stale_running_sentinel(&dir));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hang_sim_stop_and_manual_bundle_write_valid_pending_reports() {
        let _guard = TEST_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = unique_temp_dir("hang-manual");
        let hang_path = record_hang_in(&dir, Some(900), 21_000).unwrap();
        let hang = read_pending_report(&hang_path).unwrap();
        assert_eq!(hang.kind, ReportKind::Hang);
        assert_eq!(hang.session.tick, Some(900));
        assert!(
            hang.failure
                .as_ref()
                .and_then(|f| f.message.as_deref())
                .is_some_and(|m| m.contains("21 s") && m.contains("900"))
        );
        assert!(validate_submission(&hang.into_submission(None, None, None)).is_ok());

        let stop_path =
            record_sim_stop_in(&dir, "out_of_sync", "tick 1024 mismatch", None).unwrap();
        let stop = read_pending_report(&stop_path).unwrap();
        assert_eq!(stop.kind, ReportKind::SimStop);
        assert!(
            stop.failure
                .as_ref()
                .and_then(|f| f.message.as_deref())
                .is_some_and(|m| m.contains("out_of_sync"))
        );
        assert!(validate_submission(&stop.into_submission(None, None, None)).is_ok());

        let film_file = dir.join("LAST RECORDING");
        std::fs::write(&film_file, b"synthetic-film-bytes").unwrap();
        let pixels = crate::screenshot::Pixels::Rgba8(vec![128u8; 32 * 24 * 4]);
        let manual_path =
            record_manual_bundle_in(&dir, (32, 24), &pixels, Some(&film_file)).unwrap();
        let manual = read_pending_report(&manual_path).unwrap();
        assert_eq!(manual.kind, ReportKind::Manual);
        assert_eq!(
            manual.film_path.as_deref(),
            Some(film_file.to_string_lossy().as_ref())
        );
        let shot = PathBuf::from(manual.screenshot_path.as_deref().unwrap());
        assert!(shot.is_file());
        let shot_bytes = std::fs::read(&shot).unwrap();
        assert!(shot_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn launcher_handoff_gating_respects_headless_and_env_flags() {
        assert!(should_spawn_crash_launcher(false, false, false, false));
        assert!(!should_spawn_crash_launcher(true, false, false, false));
        assert!(!should_spawn_crash_launcher(false, true, false, false));
        assert!(!should_spawn_crash_launcher(false, false, true, false));
        assert!(!should_spawn_crash_launcher(false, false, false, true));
    }

    #[test]
    fn shift_f12_shortcut_is_disjoint_from_f12_alt_f12_and_f13() {
        let f12 = crate::app::input::myth_key(winit::keyboard::KeyCode::F12).unwrap();
        let f13 = crate::app::input::myth_key(winit::keyboard::KeyCode::F13).unwrap();
        let shift = crate::controls::Modifiers {
            ctrl: false,
            shift: true,
            alt: false,
        };
        let plain = crate::controls::Modifiers {
            ctrl: false,
            shift: false,
            alt: false,
        };
        let alt = crate::controls::Modifiers {
            ctrl: false,
            shift: false,
            alt: true,
        };
        let ctrl_shift = crate::controls::Modifiers {
            ctrl: true,
            shift: true,
            alt: false,
        };

        assert!(is_bug_bundle_shortcut(f12, shift));
        assert!(!is_bug_bundle_shortcut(f12, plain));
        assert!(!is_bug_bundle_shortcut(f12, alt));
        assert!(!is_bug_bundle_shortcut(f12, ctrl_shift));
        assert!(!is_bug_bundle_shortcut(f13, shift));
        assert!(!is_bug_bundle_shortcut(f13, plain));
    }

    #[test]
    fn digest_archive_file_computes_name_size_and_sha256_prefix() {
        let dir = unique_temp_dir("digest");
        let file = dir.join("small install");
        std::fs::write(&file, b"abc").unwrap();

        let digest = digest_archive_file(&file).unwrap();
        assert_eq!(digest.name, "small install");
        assert_eq!(digest.size_bytes, 3);
        assert_eq!(digest.sha256_prefix, "ba7816bf8f01cfea");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tee_log_writer_feeds_redacted_ring_snapshot() {
        use std::io::Write;
        use tracing_subscriber::fmt::MakeWriter;

        let marker = format!("tee-marker-{}-203.0.113.77", std::process::id());
        {
            let mut w = TeeLogMakeWriter.make_writer();
            writeln!(w, "{marker}").unwrap();
        }
        let snap = log_tail_snapshot();
        assert!(snap.contains(&format!("tee-marker-{}-<IP>", std::process::id())));
        assert!(!snap.contains("203.0.113.77"));
    }

    #[test]
    fn enter_menu_clears_map_telemetry_fields() {
        let _guard = TEST_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = unique_temp_dir("menu-clear");
        enter_map(
            "tfl",
            "solo",
            "Crow's Bridge",
            "01cb",
            Some(3),
            Some(2.0),
            true,
            &[],
        );
        set_pause_and_speed(false, Some(0.5));
        let in_map = read_session_telemetry(&flush_session_telemetry_in(&dir).unwrap()).unwrap();
        assert_eq!(in_map.game.as_deref(), Some("tfl"));
        assert_eq!(in_map.is_paused, Some(false));
        assert_eq!(in_map.game_speed, Some(0.5));

        enter_menu("tfl");
        let in_menu = read_session_telemetry(&flush_session_telemetry_in(&dir).unwrap()).unwrap();
        assert_eq!(in_menu.mode.as_deref(), Some("menu"));
        assert_eq!(in_menu.map_name, None);
        assert_eq!(in_menu.mesh_tag, None);
        assert_eq!(in_menu.tick, None);
        assert_eq!(in_menu.camera, None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
