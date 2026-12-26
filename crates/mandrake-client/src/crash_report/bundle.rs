#[cfg(not(target_arch = "wasm32"))]
use std::io;
use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::Ordering;

#[cfg(not(target_arch = "wasm32"))]
use mandrake_common::report::{
    EnvironmentInfo, FailureInfo, MAX_SCREENSHOT_BYTES, PendingCrashReport, RedactionContext,
    ReportKind, SCHEMA_VERSION, crash_dir, last_session_path, unix_timestamp_secs,
    write_pending_report, write_session_telemetry,
};

#[cfg(not(target_arch = "wasm32"))]
use super::log_sink::log_sink;
use super::telemetry::update_tick_atomic;
#[cfg(not(target_arch = "wasm32"))]
use super::telemetry::{
    current_build_info, env_flag_truthy, fallback_atomic_session, live_state,
    read_redacted_config_toml, redact_failure_info, should_spawn_crash_launcher,
};
#[cfg(not(target_arch = "wasm32"))]
use super::{
    ENV_LAUNCHED_BY_LAUNCHER, ENV_NO_CRASH_LAUNCHER, IS_HEADLESS, LAST_PENDING_TS,
    MAX_PENDING_REPORTS,
};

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

pub fn is_user_setup_error(err: &anyhow::Error) -> bool {
    err.chain()
        .any(|cause| cause.is::<crate::IncompleteGameDataError>())
}

pub fn should_record_fatal_error(err: &anyhow::Error) -> bool {
    !is_user_setup_error(err)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn record_fatal_error(err: &anyhow::Error) {
    if cfg!(test) {
        return;
    }
    if !should_record_fatal_error(err) {
        let headless = IS_HEADLESS.load(Ordering::Relaxed);
        let launched_by_launcher = env_flag_truthy(ENV_LAUNCHED_BY_LAUNCHER);
        if !headless && !launched_by_launcher {
            mandrake_common::desktop::show_message_dialog(
                "Mandrake — Incomplete Game Data",
                &format!("{err:#}"),
                mandrake_common::desktop::DialogKind::Error,
            );
        }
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

pub fn record_hang(tick: Option<u32>, silent_ms: u64, phase: Option<&str>) {
    if let Some(t) = tick {
        update_tick_atomic(Some(t));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if !cfg!(test)
        && let Some(config_dir) = crate::user_dirs::config_dir()
    {
        let _ = record_hang_in(&config_dir, tick, silent_ms, phase);
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (silent_ms, phase);
}

#[cfg(not(target_arch = "wasm32"))]
pub fn record_hang_in(
    config_dir: &Path,
    tick: Option<u32>,
    silent_ms: u64,
    phase: Option<&str>,
) -> io::Result<PathBuf> {
    if let Some(t) = tick {
        update_tick_atomic(Some(t));
    }
    let phase_suffix = phase
        .filter(|p| !p.is_empty())
        .map(|p| format!(" (phase: {p})"))
        .unwrap_or_default();
    let detail = match tick {
        Some(t) => format!(
            "Window unresponsive for {} s at game tick {t}{phase_suffix}",
            silent_ms / 1000
        ),
        None => format!(
            "Window unresponsive for {} s with no active map{phase_suffix}",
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
    // Use try_lock so a panic or hang while holding LIVE_STATE or LOG_SINK never deadlocks.
    let (build, environment, session, config_file, candidate_film, started_at) =
        match live_state().try_lock() {
            Ok(state) => (
                state.build.clone(),
                state.snapshot_environment(&ctx),
                state.snapshot_session(&ctx),
                state.config_file.clone(),
                state.last_recording_path.clone(),
                state.session_started_at,
            ),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                let state = poisoned.into_inner();
                (
                    state.build.clone(),
                    state.snapshot_environment(&ctx),
                    state.snapshot_session(&ctx),
                    state.config_file.clone(),
                    state.last_recording_path.clone(),
                    state.session_started_at,
                )
            }
            Err(std::sync::TryLockError::WouldBlock) => (
                current_build_info(),
                EnvironmentInfo::default(),
                fallback_atomic_session(),
                None,
                None,
                std::time::SystemTime::now(),
            ),
        };

    let _ = write_session_telemetry(&last_session_path(config_dir), &session);

    let failure = redact_failure_info(failure, &ctx);
    let log_tail = match log_sink().try_lock() {
        Ok(sink) => {
            let text = sink.snapshot_redacted(&ctx);
            (!text.is_empty()).then_some(text)
        }
        Err(std::sync::TryLockError::Poisoned(poisoned)) => {
            let text = poisoned.into_inner().snapshot_redacted(&ctx);
            (!text.is_empty()).then_some(text)
        }
        Err(std::sync::TryLockError::WouldBlock) => None,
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

    Ok(pending_path)
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn handoff_to_launcher_or_fallback(pending_path: &Path, kind: ReportKind) {
    let headless = IS_HEADLESS.load(Ordering::Relaxed);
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

pub(crate) fn panic_payload_message(info: &std::panic::PanicHookInfo<'_>) -> String {
    if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "panic occurred".to_owned()
    }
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
