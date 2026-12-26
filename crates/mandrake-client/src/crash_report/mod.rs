mod bundle;
mod digest_cache;
mod frame_time;
mod log_sink;
mod sentinel;
mod telemetry;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, AtomicU32};

pub use mandrake_common::report::{crash_dir, last_session_path, logs_dir, running_lock_path};

#[cfg(target_arch = "wasm32")]
pub(crate) use bundle::panic_payload_message;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use bundle::record_manual_bundle;
pub use bundle::{
    install_panic_hook, is_user_setup_error, record_fatal_error, record_hang, record_sim_stop,
    should_record_fatal_error,
};
#[cfg(not(target_arch = "wasm32"))]
pub use bundle::{record_hang_in, record_sim_stop_in, write_failure_report_in};
#[cfg(not(target_arch = "wasm32"))]
pub use digest_cache::{archive_digest_cache_path, digest_archive_file};
pub use frame_time::{
    frame_time_summary, record_frame_interval_ms, record_frame_present, reset_frame_timings,
};
pub use log_sink::{
    TeeLogMakeWriter, TeeLogWriter, init_tee_log_writer, log_tail_snapshot, push_web_log_line,
    web_log_tail_snapshot,
};
pub use sentinel::RunningSentinel;
#[cfg(not(target_arch = "wasm32"))]
pub use sentinel::{clear_running_sentinel, has_stale_running_sentinel};
#[cfg(not(target_arch = "wasm32"))]
pub use telemetry::flush_session_telemetry_in;
pub(crate) use telemetry::is_bug_bundle_shortcut;
pub use telemetry::{
    build_web_report_submission, clear_camera_atomic, current_build_info, difficulty_label,
    enter_map, enter_menu, flush_session_telemetry, init_session_from_args, last_recording_path,
    record_raw_cli_args, set_audio_info, set_gpu_info, set_last_recording_path,
    set_pause_and_speed, set_web_build_commit, set_window_metrics, should_spawn_crash_launcher,
    update_camera_atomic, update_tick_atomic,
};
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use telemetry::{
    clear_web_live_recording, finish_web_live_recording, init_web_live_recording,
    snapshot_web_live_recording_bytes, sync_web_live_recording,
};

pub const MANUAL_BUNDLE_SAVED_NOTICE: &str = "Bug bundle saved — open Mandrake Launcher to submit.";
pub const MAX_LOG_FILE_BYTES: usize = 512 * 1024;
pub const WEB_LOG_RING_BYTES: usize = 64 * 1024;
pub const MAX_PENDING_REPORTS: usize = 5;
pub const ENV_LAUNCHED_BY_LAUNCHER: &str = "MANDRAKE_LAUNCHED_BY_LAUNCHER";
pub const ENV_NO_CRASH_LAUNCHER: &str = "MANDRAKE_NO_CRASH_LAUNCHER";

pub(super) const NO_TICK: u32 = u32::MAX;
pub(super) const F12_MYTH_KEY: u8 = 0x0c;

pub(super) static LIVE_TICK: AtomicU32 = AtomicU32::new(NO_TICK);
pub(super) static HAS_CAMERA: AtomicBool = AtomicBool::new(false);
pub(super) static LIVE_CAMERA: [AtomicU32; 6] = [
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
];
#[cfg(not(target_arch = "wasm32"))]
pub(super) static IS_HEADLESS: AtomicBool = AtomicBool::new(false);
#[cfg(not(target_arch = "wasm32"))]
pub(super) static LAST_PENDING_TS: AtomicU64 = AtomicU64::new(0);
#[cfg(not(target_arch = "wasm32"))]
pub(super) static ARCHIVE_SCAN_GEN: AtomicU64 = AtomicU64::new(0);
