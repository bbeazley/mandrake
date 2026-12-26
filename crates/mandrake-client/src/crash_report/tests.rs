use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use mandrake_common::report::{
    BoundedTailBuffer, FailureInfo, MAX_LOG_TAIL_BYTES, RedactionContext, ReportKind,
    ReportSurface, SCHEMA_VERSION,
};

use super::bundle::{handoff_to_launcher_or_fallback, record_manual_bundle_in};
use super::digest_cache::{
    ArchiveDigestCache, digest_archive_file_with_cache, hash_archive_file_prefix,
};
use super::frame_time::{FRAME_TIME_RING_CAP, FrameTimeTracker};
use super::log_sink::{RollingLogSink, WebLogRing, log_sink};
use super::telemetry::live_state;
use super::*;
use mandrake_common::report::{read_pending_report, read_session_telemetry, validate_submission};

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
fn rolling_log_rotates_and_enforces_disk_and_ring_caps() {
    let dir = unique_temp_dir("rolling-log");
    let logs = logs_dir(&dir);

    let mut sink1 = RollingLogSink::new();
    sink1.open_in(&logs, 1024).unwrap();
    sink1.push(b"session-1 line A\n");
    drop(sink1);

    assert_eq!(
        std::fs::read_to_string(logs.join("latest.log")).unwrap(),
        "session-1 line A\n"
    );
    assert!(!logs.join("previous.log").exists());

    let mut sink2 = RollingLogSink::new();
    sink2.open_in(&logs, 1024).unwrap();
    assert_eq!(
        std::fs::read_to_string(logs.join("previous.log")).unwrap(),
        "session-1 line A\n"
    );

    let player_home = concat!("/", "home", "/player");
    for i in 0..120 {
        let line = format!("session-2 log entry {i:04} from {player_home}/secret\n");
        sink2.push(line.as_bytes());
    }

    let on_disk = std::fs::read(logs.join("latest.log")).unwrap();
    assert!(on_disk.len() <= 1024, "disk log grew to {}", on_disk.len());
    let disk_text = String::from_utf8_lossy(&on_disk);
    assert!(disk_text.contains("session-2 log entry 0119"));

    let ctx = RedactionContext::default()
        .with_home_dir(player_home)
        .with_username("player");
    let tail = sink2.snapshot_redacted(&ctx);
    assert!(tail.len() <= MAX_LOG_TAIL_BYTES);
    assert!(tail.contains("session-2 log entry 0119"));
    assert!(!tail.contains("player"));

    let mut huge_ring = BoundedTailBuffer::new(64);
    for i in 0..20 {
        huge_ring.push_slice(format!("line-{i:02}\n").as_bytes());
    }
    let ring_text = huge_ring.snapshot_utf8();
    assert!(ring_text.len() <= 64);
    assert!(ring_text.contains("line-19"));
    assert!(!ring_text.contains("line-00"));

    let _ = std::fs::remove_dir_all(&dir);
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
fn session_telemetry_atomic_round_trip_and_redaction() {
    let _guard = TEST_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = unique_temp_dir("telemetry");
    record_raw_cli_args(&[
        "--game".to_owned(),
        "myth2".to_owned(),
        "--net-join".to_owned(),
        "203.0.113.42:3453".to_owned(),
        "--net-password".to_owned(),
        "LobbyPass99".to_owned(),
        "--net-name".to_owned(),
        "HiddenAlias".to_owned(),
        "--conf".to_owned(),
        concat!("/", "home", "/player/.config/mandrake/mandrake.toml").to_owned(),
    ]);
    enter_map(
        "myth2",
        "solo",
        "Willow Creek",
        "02wi",
        Some(2),
        Some(1.0),
        false,
        &[],
    );
    update_tick_atomic(Some(4321));
    update_camera_atomic([10.0, 20.0, 3.0, 15.0, 0.5, 0.4]);

    let written = flush_session_telemetry_in(&dir).unwrap();
    let loaded = read_session_telemetry(&written).unwrap();
    assert_eq!(loaded.game.as_deref(), Some("myth2"));
    assert_eq!(loaded.mode.as_deref(), Some("solo"));
    assert_eq!(loaded.map_name.as_deref(), Some("Willow Creek"));
    assert_eq!(loaded.mesh_tag.as_deref(), Some("02wi"));
    assert_eq!(loaded.difficulty.as_deref(), Some("normal"));
    assert_eq!(loaded.tick, Some(4321));
    assert_eq!(loaded.camera, Some([10.0, 20.0, 3.0, 15.0, 0.5, 0.4]));
    assert!(loaded.cli_args.iter().any(|a| a == "<IP>"));
    assert!(loaded.cli_args.iter().any(|a| a == "<REDACTED>"));
    assert!(loaded.cli_args.iter().any(|a| a == "<PLAYER>"));
    assert!(!loaded.cli_args.iter().any(|a| a.contains("203.0.113.42")));
    assert!(!loaded.cli_args.iter().any(|a| a.contains("LobbyPass99")));
    assert!(!loaded.cli_args.iter().any(|a| a.contains("HiddenAlias")));
    assert!(!loaded.cli_args.iter().any(|a| a.contains("player")));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pending_reports_redact_validate_and_prune_to_five() {
    let _guard = TEST_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = unique_temp_dir("pending-prune");
    let fake_conf = dir.join("mandrake.toml");
    let player_home = concat!("/", "home", "/player");
    std::fs::write(
            &fake_conf,
            format!(
                "[net]\nname = \"SecretPlayer\"\nteam = \"SecretTeam\"\naddress = \"198.51.100.7:3453\"\n\
                 [net.metaserver]\nlogin = \"meta_account\"\npassword = \"deadbeef0123\"\nhost_override = \"meta.private.example:6321\"\n\
                 [game]\nmyth2_data = \"{player_home}/Myth2\"\n"
            ),
        )
        .unwrap();
    let prev_conf = {
        let mut state = live_state().lock().unwrap_or_else(|e| e.into_inner());
        state.config_file.replace(fake_conf)
    };

    let mut written_paths = Vec::new();
    for i in 0..7 {
        let p = write_failure_report_in(
            &dir,
            if i % 2 == 0 {
                ReportKind::Panic
            } else {
                ReportKind::FatalError
            },
            FailureInfo {
                message: Some(format!(
                    "boom #{i} at {player_home}/path connecting 198.51.100.9"
                )),
                location: Some(format!("{player_home}/src/main.rs:42:7")),
                exit_code: Some(101),
                signal: None,
                backtrace: Some(format!("0: {player_home}/bin/mandrake")),
            },
            None,
            None,
        )
        .unwrap();
        written_paths.push(p);
    }

    let remaining: Vec<PathBuf> = std::fs::read_dir(crash_dir(&dir))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("pending-") && n.ends_with(".json"))
        })
        .collect();
    assert_eq!(remaining.len(), MAX_PENDING_REPORTS);
    assert!(!written_paths[0].exists());
    assert!(!written_paths[1].exists());
    assert!(written_paths[6].exists());

    let latest = read_pending_report(&written_paths[6]).unwrap();
    assert_eq!(latest.schema_version, SCHEMA_VERSION);
    let failure = latest.failure.as_ref().unwrap();
    let msg = failure.message.as_deref().unwrap();
    assert!(!msg.contains("player"));
    assert!(!msg.contains("198.51.100.9"));
    assert!(msg.contains("<IP>"));
    let conf_text = latest.config_toml.as_deref().unwrap();
    for leaked in [
        "SecretPlayer",
        "SecretTeam",
        "198.51.100.7",
        "meta_account",
        "deadbeef0123",
        "meta.private.example",
        "player",
    ] {
        assert!(!conf_text.contains(leaked), "leaked {leaked}");
    }
    assert!(conf_text.contains("<PLAYER>"));
    assert!(conf_text.contains("<TEAM>"));
    assert!(conf_text.contains("<LOGIN>"));
    assert!(conf_text.contains("<REDACTED>"));

    let sub = latest.into_submission(None, None, None);
    assert!(validate_submission(&sub).is_ok());

    {
        let mut state = live_state().lock().unwrap_or_else(|e| e.into_inner());
        state.config_file = prev_conf;
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hang_sim_stop_and_manual_bundle_write_valid_pending_reports() {
    let _guard = TEST_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = unique_temp_dir("hang-manual");
    let hang_path = record_hang_in(&dir, Some(900), 21_000, Some("queue_present")).unwrap();
    let hang = read_pending_report(&hang_path).unwrap();
    assert_eq!(hang.kind, ReportKind::Hang);
    assert_eq!(hang.session.tick, Some(900));
    assert_eq!(
        hang.failure.as_ref().and_then(|f| f.message.as_deref()),
        Some("Window unresponsive for 21 s at game tick 900 (phase: queue_present)")
    );
    assert!(validate_submission(&hang.into_submission(None, None, None)).is_ok());

    let idle_hang_path = record_hang_in(&dir, None, 20_000, None).unwrap();
    let idle_hang = read_pending_report(&idle_hang_path).unwrap();
    assert_eq!(
        idle_hang
            .failure
            .as_ref()
            .and_then(|f| f.message.as_deref()),
        Some("Window unresponsive for 20 s with no active map")
    );
    assert!(validate_submission(&idle_hang.into_submission(None, None, None)).is_ok());

    let stop_path = record_sim_stop_in(&dir, "out_of_sync", "tick 1024 mismatch", None).unwrap();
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
    let manual_path = record_manual_bundle_in(&dir, (32, 24), &pixels, Some(&film_file)).unwrap();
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

#[test]
fn web_log_ring_bounds_at_64k_and_redacts_pii() {
    let player_home = concat!("/", "home", "/player");
    let mut ring = WebLogRing::new(WEB_LOG_RING_BYTES);
    for i in 0..1600 {
        ring.push_line(&format!(
            "INFO tick={i:04} user={player_home}/myth2 peer=198.51.100.42 local=127.0.0.1"
        ));
    }

    let ctx = RedactionContext::default()
        .with_home_dir(player_home)
        .with_username("player");
    let snap = ring.snapshot_redacted(&ctx);
    assert!(snap.len() <= WEB_LOG_RING_BYTES);
    assert!(snap.contains("tick=1599"));
    assert!(!snap.contains("tick=0000"));
    assert!(!snap.contains("player"));
    assert!(!snap.contains("198.51.100.42"));
    assert!(snap.contains("<IP>"));
    assert!(snap.contains("127.0.0.1"));
}

#[test]
fn web_report_submission_redacts_and_passes_validation() {
    let _guard = TEST_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = unique_temp_dir("web-payload");
    let conf_path = dir.join("mandrake.toml");
    std::fs::write(
        &conf_path,
        "[net]\nname = \"SecretPlayer\"\nteam = \"SecretSquad\"\n\
             [net.metaserver]\nlogin = \"meta_user\"\npassword = \"cafebabe1234\"\n\
             [graphics]\nwater = \"enhanced\"\n",
    )
    .unwrap();
    {
        let mut state = live_state().lock().unwrap_or_else(|e| e.into_inner());
        state.config_file = Some(conf_path);
    }

    set_web_build_commit("abcdef123");
    set_gpu_info(
        "WebGPU Adapter",
        "BrowserWebGpu",
        "dawn",
        "",
        [1280, 720],
        2.0,
    );
    set_audio_info(Some("webaudio".to_owned()), Some(48_000));
    enter_map(
        "myth2",
        "solo",
        "Willow Creek",
        "02wi",
        Some(2),
        Some(1.0),
        false,
        &[],
    );
    update_tick_atomic(Some(4242));
    record_raw_cli_args(&[
        "--archive".to_owned(),
        "/game/tags/small install".to_owned(),
        "--net-join".to_owned(),
        "203.0.113.99:3453".to_owned(),
    ]);

    let carol_home = concat!("/", "home", "/carol");
    let sub = build_web_report_submission(
        ReportKind::Panic,
        Some(FailureInfo {
            message: Some(format!("boom from {carol_home}/data at 203.0.113.5")),
            location: Some(format!(
                "{carol_home}/repo/crates/mandrake-sim/src/lib.rs:99:1"
            )),
            exit_code: Some(101),
            signal: None,
            backtrace: None,
        }),
        Some("INFO connected 198.51.100.7\nWARN /Users/carol/tmp".to_owned()),
    );

    assert_eq!(sub.schema_version, SCHEMA_VERSION);
    assert_eq!(sub.build.surface, ReportSurface::Web);
    assert_eq!(sub.build.commit, "abcdef123");
    assert_eq!(sub.kind, ReportKind::Panic);
    assert_eq!(sub.session.game.as_deref(), Some("myth2"));
    assert_eq!(sub.session.map_name.as_deref(), Some("Willow Creek"));
    assert_eq!(sub.session.tick, Some(4242));
    assert_eq!(sub.session.cli_args[3], "<IP>");

    let failure = sub.failure.as_ref().unwrap();
    assert!(!failure.message.as_deref().unwrap().contains("203.0.113.5"));
    assert!(!failure.message.as_deref().unwrap().contains(carol_home));
    assert!(!failure.location.as_deref().unwrap().contains(carol_home));

    let log_tail = sub.log_tail.as_deref().unwrap();
    assert!(!log_tail.contains("198.51.100.7"));
    assert!(!log_tail.contains("carol"));

    let config = sub.config_toml.as_deref().unwrap();
    assert!(config.contains("<PLAYER>"));
    assert!(config.contains("<TEAM>"));
    assert!(config.contains("<LOGIN>"));
    assert!(config.contains("<REDACTED>"));
    assert!(!config.contains("SecretPlayer"));
    assert!(!config.contains("SecretSquad"));
    assert!(!config.contains("meta_user"));
    assert!(!config.contains("cafebabe1234"));

    validate_submission(&sub).unwrap();

    let bundle = mandrake_common::report::LocalReportBundle {
        created_at: 1,
        report: sub.clone(),
    };
    let json = bundle.to_json_pretty().unwrap();
    let parsed = mandrake_common::report::LocalReportBundle::from_json_str(&json).unwrap();
    assert_eq!(parsed.report, sub);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn write_failure_report_does_not_deadlock_when_state_or_log_sink_is_locked() {
    let _guard = TEST_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = unique_temp_dir("no-deadlock");
    update_tick_atomic(Some(777));

    let state_lock = live_state().lock().unwrap_or_else(|e| e.into_inner());
    let log_lock = log_sink().lock().unwrap_or_else(|e| e.into_inner());

    let path = write_failure_report_in(
        &dir,
        ReportKind::Panic,
        FailureInfo {
            message: Some("panic while holding locks 203.0.113.10".to_owned()),
            location: Some("crates/mandrake-client/src/crash_report.rs:1:1".to_owned()),
            exit_code: Some(101),
            signal: None,
            backtrace: None,
        },
        None,
        None,
    )
    .expect("write_failure_report_in must not deadlock when locks are held");
    handoff_to_launcher_or_fallback(&path, ReportKind::Panic);

    drop(log_lock);
    drop(state_lock);

    let pending = read_pending_report(&path).unwrap();
    assert_eq!(pending.kind, ReportKind::Panic);
    assert_eq!(pending.session.tick, Some(777));
    assert!(pending.log_tail.is_none());
    let msg = pending
        .failure
        .as_ref()
        .and_then(|f| f.message.as_deref())
        .unwrap();
    assert!(msg.contains("<IP>"));
    assert!(!msg.contains("203.0.113.10"));
    assert!(validate_submission(&pending.into_submission(None, None, None)).is_ok());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn archive_digest_cache_avoids_rehashing_and_invalidates_on_size_or_mtime_change() {
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, UNIX_EPOCH};

    let dir = unique_temp_dir("digest-cache");
    let cache_path = archive_digest_cache_path(&dir);
    let tags_dir = dir.join("tags");
    std::fs::create_dir_all(&tags_dir).unwrap();
    let archive = tags_dir.join("small install");
    std::fs::write(&archive, b"original-archive-bytes").unwrap();
    let t1 = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&archive)
        .unwrap()
        .set_modified(t1)
        .unwrap();

    let hash_calls = AtomicUsize::new(0);
    let counting_hash = |p: &Path| {
        hash_calls.fetch_add(1, Ordering::SeqCst);
        hash_archive_file_prefix(p)
    };

    let mut cache = ArchiveDigestCache::load(&cache_path);
    let d1 = digest_archive_file_with_cache(&archive, &mut cache, counting_hash).unwrap();
    assert_eq!(hash_calls.load(Ordering::SeqCst), 1);
    assert!(cache.dirty);
    cache.save_if_dirty(&cache_path).unwrap();
    assert!(!cache.dirty);
    assert!(cache_path.is_file());

    let mut reloaded = ArchiveDigestCache::load(&cache_path);
    let d2 = digest_archive_file_with_cache(&archive, &mut reloaded, counting_hash).unwrap();
    assert_eq!(d2, d1);
    assert_eq!(
        hash_calls.load(Ordering::SeqCst),
        1,
        "unchanged archive must hit cache without re-hashing"
    );
    assert!(!reloaded.dirty);

    std::fs::write(&archive, b"different-content-same").unwrap();
    let t2 = UNIX_EPOCH + Duration::from_secs(1_700_000_123);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&archive)
        .unwrap()
        .set_modified(t2)
        .unwrap();
    let d3 = digest_archive_file_with_cache(&archive, &mut reloaded, counting_hash).unwrap();
    assert_eq!(
        hash_calls.load(Ordering::SeqCst),
        2,
        "mtime change must invalidate cache entry"
    );
    assert_ne!(d3.sha256_prefix, d1.sha256_prefix);
    assert_eq!(d3.size_bytes, d1.size_bytes);

    std::fs::write(&archive, b"resized-archive-bytes-123456").unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&archive)
        .unwrap()
        .set_modified(t2)
        .unwrap();
    let d4 = digest_archive_file_with_cache(&archive, &mut reloaded, counting_hash).unwrap();
    assert_eq!(
        hash_calls.load(Ordering::SeqCst),
        3,
        "size change must invalidate cache entry"
    );
    assert_ne!(d4.sha256_prefix, d3.sha256_prefix);
    assert_ne!(d4.size_bytes, d3.size_bytes);
    reloaded.entries.insert(
        ("small \"install\" \\path".to_owned(), 42, 123),
        "deadbeef".to_owned(),
    );
    reloaded.dirty = true;
    reloaded.save_if_dirty(&cache_path).unwrap();
    let escaped = ArchiveDigestCache::load(&cache_path);
    assert_eq!(
        escaped
            .entries
            .get(&("small \"install\" \\path".to_owned(), 42, 123))
            .map(String::as_str),
        Some("deadbeef")
    );

    std::fs::write(&cache_path, "{corrupt json").unwrap();
    let corrupt = ArchiveDigestCache::load(&cache_path);
    assert!(corrupt.entries.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn frame_time_tracker_percentiles_wraparound_spikes_and_pauses() {
    let mut tracker = FrameTimeTracker::new();
    assert!(tracker.format_summary().is_none());

    let t0 = crate::clock::Instant::now();
    tracker.record_present(t0);
    assert!(tracker.format_summary().is_none());
    tracker.record_present(t0 + std::time::Duration::from_millis(20));
    assert!(tracker.format_summary().is_some());

    tracker.reset();
    assert!(tracker.format_summary().is_none());

    for i in 1..=100 {
        tracker.record_interval_ms(i as f32);
    }
    tracker.record_interval_ms(f32::NAN);
    tracker.record_interval_ms(-5.0);
    tracker.record_interval_ms(2500.0);

    let line = tracker.format_summary().unwrap();
    assert!(line.contains("frames=100 "), "{line}");
    assert!(line.contains("recent(n=100): "), "{line}");
    assert!(
        line.contains("p50=50.0ms p95=95.0ms p99=99.0ms max=100.0ms session_max=100.0ms"),
        "{line}"
    );
    assert!(
        line.contains(">33ms=67/67 >50ms=50/50 >100ms=0/0 >250ms=0/0 pauses(>2s)=1"),
        "{line}"
    );

    for _ in 0..FRAME_TIME_RING_CAP {
        tracker.record_interval_ms(16.0);
    }
    let wrapped = tracker.format_summary().unwrap();
    assert!(wrapped.contains("frames=700 "), "{wrapped}");
    assert!(wrapped.contains("recent(n=600): "), "{wrapped}");
    assert!(
        wrapped.contains("p50=16.0ms p95=16.0ms p99=16.0ms max=16.0ms session_max=100.0ms"),
        "{wrapped}"
    );
    assert!(
        wrapped.contains(">33ms=0/67 >50ms=0/50 >100ms=0/0 >250ms=0/0 pauses(>2s)=1"),
        "{wrapped}"
    );

    tracker.record_interval_ms(300.0);
    let spiked = tracker.format_summary().unwrap();
    assert!(spiked.contains("frames=701 "), "{spiked}");
    assert!(
        spiked.contains("max=300.0ms session_max=300.0ms"),
        "{spiked}"
    );
    assert!(
        spiked.contains(">33ms=1/68 >50ms=1/51 >100ms=1/1 >250ms=1/1 pauses(>2s)=1"),
        "{spiked}"
    );

    tracker.reset();
    assert!(tracker.format_summary().is_none());
}

#[test]
fn web_report_submission_preserves_perf_line_at_tail() {
    let _guard = TEST_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    enter_map(
        "myth2",
        "solo",
        "Willow Creek",
        "02wi",
        Some(2),
        Some(1.0),
        false,
        &[],
    );
    for _ in 0..20 {
        record_frame_interval_ms(16.5);
    }
    record_frame_interval_ms(60.0);

    let huge_log = "x".repeat(WEB_LOG_RING_BYTES + 4096);
    let sub = build_web_report_submission(ReportKind::Manual, None, Some(huge_log));
    let log_tail = sub.log_tail.as_deref().unwrap();
    assert!(log_tail.len() <= MAX_LOG_TAIL_BYTES);
    let last_line = log_tail.lines().last().unwrap();
    assert!(last_line.starts_with("[perf] frames=21 "), "{last_line}");
    assert!(last_line.contains(">50ms=1/1"), "{last_line}");
    validate_submission(&sub).unwrap();

    enter_menu("myth2");
    assert!(frame_time_summary().is_none());
}

#[test]
fn web_live_recording_syncs_incrementally_and_snapshots_valid_myth2_film() {
    use mandrake_common::FourCC;
    use mandrake_common::report::validate_film_bytes;
    use mandrake_rec::command::{CommandPacket, CommandPayload, CommandType, GeneralCommand};
    use mandrake_rec::writer::{NewGameData, Recorder, SoloNewGame};

    let _guard = TEST_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    clear_web_live_recording();
    assert!(snapshot_web_live_recording_bytes().is_none());

    let game = NewGameData::solo(&SoloNewGame {
        mesh: FourCC(*b"02wi"),
        difficulty: 2,
        seed: 0x1234_5678,
        options: 0,
        plugins: Vec::new(),
    });
    init_web_live_recording(Recorder::new(game, &[]), 0);

    let commands = vec![
        CommandPacket {
            tick: 10,
            player_index: 0,
            command_type: CommandType::General,
            payload: CommandPayload::General(GeneralCommand {
                action: 1,
                unit_ids: vec![1, 2],
            }),
            raw_payload: Vec::new(),
        },
        CommandPacket {
            tick: 30,
            player_index: 0,
            command_type: CommandType::General,
            payload: CommandPayload::General(GeneralCommand {
                action: 2,
                unit_ids: vec![3],
            }),
            raw_payload: Vec::new(),
        },
    ];

    sync_web_live_recording(&commands[..1], 15);
    sync_web_live_recording(&commands, 40);
    sync_web_live_recording(&commands, 40);
    finish_web_live_recording(&commands, 60);

    let bytes = snapshot_web_live_recording_bytes().expect("live recording bytes");
    validate_film_bytes("myth2", &bytes).unwrap();
    let parsed = mandrake_rec::Recording::from_bytes(&bytes).unwrap();
    assert_eq!(parsed.iter_commands().count(), 2);

    enter_menu("myth2");
    assert!(
        snapshot_web_live_recording_bytes().is_some(),
        "finished recording must remain available from postgame/menu"
    );

    enter_map(
        "tfl",
        "solo",
        "Crow's Bridge",
        "01cb",
        Some(2),
        Some(1.0),
        false,
        &[],
    );
    assert!(snapshot_web_live_recording_bytes().is_none());
}

#[test]
fn incomplete_game_data_error_formats_cleanly_and_suppresses_crash_report() {
    let files = mandrake_tag::EngineTagFiles {
        paths: vec![PathBuf::from("/game/tags/small install")],
        missing_patches: vec![
            "Patch 1.4".to_owned(),
            "Patch 1.5".to_owned(),
            "Patch 1.8 Interface".to_owned(),
        ],
        missing_plugins: Vec::new(),
    };
    let err = crate::IncompleteGameDataError::from_tag_files(Path::new("/game/Myth II"), &files);
    let msg = err.to_string();
    assert!(msg.contains("Myth II 1.8.5"), "{msg}");
    assert!(msg.contains("Project Magma"), "{msg}");
    assert!(
        msg.contains("Patch 1.4, Patch 1.5, Patch 1.8 Interface"),
        "{msg}"
    );
    assert!(!msg.contains("EngineTagFiles"), "{msg}");
    assert!(!msg.contains("missing_patches"), "{msg}");

    let direct: anyhow::Error = err.clone().into();
    assert!(is_user_setup_error(&direct));
    assert!(!should_record_fatal_error(&direct));

    let wrapped = anyhow::Error::from(err).context("failed to open menu");
    assert!(is_user_setup_error(&wrapped));
    assert!(!should_record_fatal_error(&wrapped));

    let normal = anyhow::anyhow!("unexpected GPU device loss");
    assert!(!is_user_setup_error(&normal));
    assert!(should_record_fatal_error(&normal));
}
