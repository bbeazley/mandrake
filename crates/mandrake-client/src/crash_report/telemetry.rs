#[cfg(not(target_arch = "wasm32"))]
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};

use mandrake_common::report::{
    ArchiveDigest, BuildInfo, EnvironmentInfo, FailureInfo, MAX_ARCHIVE_NAME_BYTES,
    MAX_BACKTRACE_BYTES, MAX_CONFIG_TOML_BYTES, MAX_FAILURE_MESSAGE_BYTES, MAX_LIST_ENTRIES,
    MAX_LOCATION_BYTES, MAX_LOG_TAIL_BYTES, MAX_SHORT_FIELD_BYTES, RedactionContext, RenderFlags,
    ReportKind, ReportSubmission, ReportSurface, SCHEMA_VERSION, SessionTelemetry,
    compute_signature, detect_os_version, redact_config_toml, redact_text, sanitize_cli_args,
    truncate_utf8_head, truncate_utf8_tail,
};
#[cfg(not(target_arch = "wasm32"))]
use mandrake_common::report::{last_session_path, write_session_telemetry};

#[cfg(not(target_arch = "wasm32"))]
use super::IS_HEADLESS;
#[cfg(not(target_arch = "wasm32"))]
use super::digest_cache::schedule_archive_digest_scan;
use super::frame_time::{append_perf_line, frame_time_summary, reset_frame_timings};
use super::log_sink::web_log_tail_snapshot;
use super::{
    ENV_LAUNCHED_BY_LAUNCHER, F12_MYTH_KEY, HAS_CAMERA, LIVE_CAMERA, LIVE_TICK, NO_TICK,
    WEB_LOG_RING_BYTES,
};

#[cfg(any(target_arch = "wasm32", test))]
struct LiveWebRecording {
    recorder: mandrake_rec::writer::Recorder,
    synced_commands: usize,
    tick: u32,
}

#[cfg(any(target_arch = "wasm32", test))]
static WEB_LIVE_RECORDING: OnceLock<Mutex<Option<LiveWebRecording>>> = OnceLock::new();

#[cfg(any(target_arch = "wasm32", test))]
fn web_live_recording() -> &'static Mutex<Option<LiveWebRecording>> {
    WEB_LIVE_RECORDING.get_or_init(|| Mutex::new(None))
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn init_web_live_recording(recorder: mandrake_rec::writer::Recorder, tick: u32) {
    if let Ok(mut slot) = web_live_recording().try_lock() {
        *slot = Some(LiveWebRecording {
            recorder,
            synced_commands: 0,
            tick,
        });
    }
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn sync_web_live_recording(commands: &[mandrake_rec::CommandPacket], tick: u32) {
    if let Ok(mut slot) = web_live_recording().try_lock()
        && let Some(live) = slot.as_mut()
    {
        if let Some(new_commands) = commands.get(live.synced_commands..) {
            for cmd in new_commands {
                live.recorder.record_packet(cmd);
            }
            live.synced_commands = commands.len();
        }
        live.tick = tick;
    }
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn finish_web_live_recording(commands: &[mandrake_rec::CommandPacket], tick: u32) {
    sync_web_live_recording(commands, tick);
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn clear_web_live_recording() {
    if let Ok(mut slot) = web_live_recording().try_lock() {
        *slot = None;
    }
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn snapshot_web_live_recording_bytes() -> Option<Vec<u8>> {
    let cloned = match web_live_recording().try_lock() {
        Ok(slot) => slot.as_ref().map(|live| (live.recorder.clone(), live.tick)),
        Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned
            .into_inner()
            .as_ref()
            .map(|live| (live.recorder.clone(), live.tick)),
        Err(std::sync::TryLockError::WouldBlock) => None,
    };
    cloned.map(|(recorder, tick)| recorder.finish(tick))
}

pub(super) struct LiveState {
    pub(super) build: BuildInfo,
    pub(super) environment: EnvironmentInfo,
    pub(super) session: SessionTelemetry,
    pub(super) config_file: Option<PathBuf>,
    pub(super) last_recording_path: Option<PathBuf>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) session_started_at: std::time::SystemTime,
}

fn apply_atomic_telemetry(session: &mut SessionTelemetry) {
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
}

pub(super) fn fallback_atomic_session() -> SessionTelemetry {
    let mut session = SessionTelemetry::default();
    apply_atomic_telemetry(&mut session);
    session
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
            config_file: None,
            last_recording_path: None,
            #[cfg(not(target_arch = "wasm32"))]
            session_started_at: std::time::SystemTime::now(),
        }
    }

    pub(super) fn snapshot_session(&self, ctx: &RedactionContext) -> SessionTelemetry {
        let mut session = self.session.clone();
        apply_atomic_telemetry(&mut session);
        sanitize_session(&mut session, ctx);
        session
    }

    pub(super) fn snapshot_environment(&self, ctx: &RedactionContext) -> EnvironmentInfo {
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

pub(super) fn live_state() -> &'static Mutex<LiveState> {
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

pub(super) fn env_flag_truthy(name: &str) -> bool {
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
            Some(crate::args::Water::Low) => "low".to_owned(),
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

    #[cfg(not(target_arch = "wasm32"))]
    IS_HEADLESS.store(args.is_headless(), Ordering::Relaxed);

    {
        let mut state = live_state().lock().unwrap_or_else(|e| e.into_inner());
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
            mandrake_tag::tfl::Game::Tfl | mandrake_tag::tfl::Game::Myth3 => _game_dir
                .as_ref()
                .map(|d| mandrake_common::fs_ci::resolve_ci_dir_or_join(d, "tags")),
        };
        let mut plugin_dirs = Vec::new();
        if let Some(cfg) = crate::user_dirs::config_dir() {
            plugin_dirs.push(mandrake_common::fs_ci::resolve_ci_dir_or_join(
                &cfg,
                "enhancements",
            ));
        }
        let game_plugins_dir = match chosen_game {
            mandrake_tag::tfl::Game::Myth2 => args
                .archive
                .parent()
                .and_then(Path::parent)
                .map(|d| mandrake_common::fs_ci::resolve_ci_dir_or_join(d, "plugins")),
            mandrake_tag::tfl::Game::Tfl | mandrake_tag::tfl::Game::Myth3 => _game_dir
                .as_ref()
                .map(|d| mandrake_common::fs_ci::resolve_ci_dir_or_join(d, "plugins")),
        };
        if let Some(dir) = game_plugins_dir {
            plugin_dirs.push(dir);
        }
        let plugin_names: Vec<String> = args
            .plugin
            .iter()
            .chain(args.enhancement_packs.iter())
            .chain(args.enhancement_pack.iter())
            .cloned()
            .collect();
        schedule_archive_digest_scan(tags_dir, plugin_dirs, plugin_names);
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
    reset_frame_timings();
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
    reset_frame_timings();
    #[cfg(any(target_arch = "wasm32", test))]
    if game != "myth2" {
        clear_web_live_recording();
    }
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
        Err(std::sync::TryLockError::Poisoned(poisoned)) => {
            let state = poisoned.into_inner();
            (
                state.build.clone(),
                state.snapshot_environment(&ctx),
                state.snapshot_session(&ctx),
                state.config_file.clone(),
            )
        }
        Err(std::sync::TryLockError::WouldBlock) => (
            current_build_info(),
            EnvironmentInfo::default(),
            fallback_atomic_session(),
            None,
        ),
    };
    build.surface = ReportSurface::Web;

    let failure = failure.map(|f| redact_failure_info(f, &ctx));
    let max_log_bytes = WEB_LOG_RING_BYTES.min(MAX_LOG_TAIL_BYTES);
    let base_log = match log_tail_override {
        Some(raw) => truncate_utf8_tail(&redact_text(&raw, &ctx), max_log_bytes),
        None => web_log_tail_snapshot(),
    };
    let log_tail_text = append_perf_line(base_log, frame_time_summary(), max_log_bytes);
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

pub(super) fn read_redacted_config_toml(path: &Path, ctx: &RedactionContext) -> Option<String> {
    let text = crate::config_store::read_to_string(path).ok()?;
    let redacted = redact_config_toml(&text, ctx);
    Some(truncate_utf8_head(&redacted, MAX_CONFIG_TOML_BYTES))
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

pub(super) fn redact_failure_info(mut failure: FailureInfo, ctx: &RedactionContext) -> FailureInfo {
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
