use std::ffi::{OsStr, OsString};
use std::fs;
#[cfg(unix)]
use std::fs::OpenOptions;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use super::atomic_write::{make_temp_file_name, next_temp_nonce, replace_file};
#[cfg(unix)]
use super::dialogs::spawn_and_reap;
use super::dialogs::{
    applescript_alert_script, applescript_open_files_script, clean_extensions,
    escape_applescript_string, kdialog_file_filter, parse_stdout_paths_str, zenity_file_filters,
};
#[cfg(unix)]
use super::launch::MAX_STDERR_TAIL_BYTES;
use super::launch::{ballistic_binary_name, binary_name, launcher_binary_name, server_binary_name};
use super::*;

fn unique_temp_dir(label: &str) -> PathBuf {
    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);
    let n = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "mandrake-common-desktop-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn write_replacing_creates_replaces_and_leaves_no_temp_files() {
    let dir = unique_temp_dir("write-replacing");
    let target = dir.join("nested").join("plugin.tag");

    write_replacing(&target, b"first version").unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"first version");

    write_replacing(&target, b"second version!").unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"second version!");

    let entries: Vec<_> = fs::read_dir(target.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(entries, vec![OsString::from("plugin.tag")]);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn write_replacing_private_sets_0600_on_unix_and_replaces_atomically() {
    let dir = unique_temp_dir("write-replacing-private");
    let target = dir.join("nested").join("net_profile.toml");

    write_replacing_private(&target, b"secret = 1\n").unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"secret = 1\n");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o644
        );
    }

    write_replacing_private(&target, b"secret = 2\n").unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"secret = 2\n");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let entries: Vec<_> = fs::read_dir(target.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(entries, vec![OsString::from("net_profile.toml")]);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn write_replacing_cleans_up_temp_on_rename_error() {
    let dir = unique_temp_dir("write-err");
    let target_is_dir = dir.join("existing_dir");
    fs::create_dir_all(&target_is_dir).unwrap();
    let sentinel = target_is_dir.join("keep.txt");
    fs::write(&sentinel, b"must survive").unwrap();

    let err = write_replacing(&target_is_dir, b"payload");
    assert!(err.is_err());
    assert_eq!(fs::read(&sentinel).unwrap(), b"must survive");

    let entries: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(entries, vec![OsString::from("existing_dir")]);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn write_replacing_preserves_existing_file_on_failure_and_validates_target() {
    let dir = unique_temp_dir("write-preserve");
    let target = dir.join("config.toml");
    write_replacing(&target, b"original-contents").unwrap();

    assert_eq!(
        write_replacing(Path::new(""), b"x").unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    assert!(replace_file(&dir.join("nonexistent.tmp"), &target).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"original-contents");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let readonly_dir = dir.join("readonly");
        fs::create_dir_all(&readonly_dir).unwrap();
        let protected = readonly_dir.join("existing.toml");
        write_replacing(&protected, b"untouched").unwrap();
        fs::set_permissions(&readonly_dir, fs::Permissions::from_mode(0o555)).unwrap();

        let test_create = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(readonly_dir.join(".perm_check"));
        if test_create.is_err() {
            assert!(write_replacing(&protected, b"replacement").is_err());
            assert_eq!(fs::read(&protected).unwrap(), b"untouched");
            let entries: Vec<_> = fs::read_dir(&readonly_dir)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            assert_eq!(entries, vec![OsString::from("existing.toml")]);
        }

        fs::set_permissions(&readonly_dir, fs::Permissions::from_mode(0o755)).unwrap();
    }

    write_replacing(&target, b"").unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn write_replacing_temp_names_include_randomized_nonces() {
    let pid = std::process::id();
    let n1 = next_temp_nonce(pid, 1);
    let n2 = next_temp_nonce(pid, 1);
    let n3 = next_temp_nonce(pid, 2);
    assert!(
        n1 != n2 || n2 != n3,
        "randomized nonces should vary across calls"
    );
    let name = make_temp_file_name(OsStr::new("manifest.json"), pid, 7, 0x0123_4567_89ab_cdef);
    assert_eq!(
        name,
        OsString::from(format!(".manifest.json.{pid}.7.0123456789abcdef.tmp"))
    );
}

#[test]
fn write_replacing_handles_concurrent_writers_without_temp_leaks() {
    let dir = unique_temp_dir("write-concurrent");
    let target = dir.join("shared.toml");
    let handles: Vec<_> = (0..6)
        .map(|tid| {
            let target = target.clone();
            std::thread::spawn(move || {
                let payload = format!("writer={tid}\n").repeat(256);
                for _ in 0..8 {
                    write_replacing(&target, &payload).unwrap();
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }

    let final_content = fs::read_to_string(&target).unwrap();
    let valid_payloads: Vec<String> = (0..6)
        .map(|tid| format!("writer={tid}\n").repeat(256))
        .collect();
    assert!(
        valid_payloads.contains(&final_content),
        "target must equal one complete write"
    );

    let entries: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(entries, vec![OsString::from("shared.toml")]);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn bounded_tail_buffer_tracks_exact_tail_and_caps_allocation() {
    let mut zero = BoundedTailBuffer::new(0);
    zero.push_slice(b"ignored");
    assert!(zero.is_empty());
    assert_eq!(zero.into_bytes(), b"");

    let mut small = BoundedTailBuffer::new(5);
    assert_eq!(small.capacity(), 0);
    small.push_slice(b"ab");
    small.push_slice(b"cde");
    assert_eq!(small.len(), 5);
    small.push_slice(b"fg");
    small.push_slice(b"hi");
    small.push_slice(b"jk");
    assert!(small.capacity() <= 5);
    assert_eq!(small.into_bytes(), b"ghijk");

    let mut partial_wrap = BoundedTailBuffer::new(5);
    partial_wrap.push_slice(b"abc");
    partial_wrap.push_slice(b"defg");
    assert_eq!(partial_wrap.into_bytes(), b"cdefg");

    let mut oversized = BoundedTailBuffer::new(5);
    oversized.push_slice(b"0123456789");
    assert_eq!(oversized.into_bytes(), b"56789");

    let mut stream = Vec::with_capacity(256 * 1024);
    for i in 0u32..32_768 {
        stream.extend_from_slice(format!("{i:07}\n").as_bytes());
    }
    let expected_tail = &stream[stream.len() - STDERR_RING_CAPACITY..];
    let captured = read_bounded_tail(Cursor::new(&stream), STDERR_RING_CAPACITY).unwrap();
    assert_eq!(captured.len(), STDERR_RING_CAPACITY);
    assert!(captured.capacity() <= STDERR_RING_CAPACITY);
    assert_eq!(captured.as_slice(), expected_tail);
}

#[test]
fn run_mandrake_blocking_keeps_tail_of_large_stderr_output() {
    #[cfg(unix)]
    {
        let cmd = LaunchCommand {
            program: PathBuf::from("sh"),
            args: vec![
                OsString::from("-c"),
                OsString::from(
                    "i=0; while [ $i -lt 1200 ]; do echo \"noise line $i padding padding padding padding\" >&2; i=$((i+1)); done; echo 'FINAL_MARKER_LINE' >&2; exit 7",
                ),
            ],
        };
        let outcome = run_mandrake_blocking(&cmd);
        assert!(!outcome.success);
        assert_eq!(outcome.exit_code, Some(7));
        assert!(outcome.spawn_error.is_none());
        assert!(outcome.stderr_tail.contains("FINAL_MARKER_LINE"));
        assert!(!outcome.stderr_tail.contains("noise line 0 "));
        assert!(outcome.stderr_tail.len() <= MAX_STDERR_TAIL_BYTES);
    }

    let missing = LaunchCommand {
        program: PathBuf::from("/nonexistent-mandrake-binary-99999"),
        args: Vec::new(),
    };
    let outcome = run_mandrake_blocking(&missing);
    assert!(!outcome.success);
    assert!(outcome.spawn_error.is_some());
}

#[test]
fn run_mandrake_blocking_with_env_sets_environment_variables() {
    #[cfg(unix)]
    {
        let cmd = LaunchCommand {
            program: PathBuf::from("sh"),
            args: vec![
                OsString::from("-c"),
                OsString::from("echo \"FLAG=$MANDRAKE_LAUNCHED_BY_LAUNCHER\" >&2; exit 0"),
            ],
        };
        let outcome = run_mandrake_blocking_with_env(&cmd, &[(ENV_LAUNCHED_BY_LAUNCHER, "1")]);
        assert!(outcome.success);
        assert_eq!(outcome.exit_code, Some(0));
        assert_eq!(outcome.signal, None);
        assert_eq!(outcome.stderr_tail, "FLAG=1");
    }
}

#[test]
fn applescript_escapes_quotes_backslashes_and_newlines() {
    let escaped = escape_applescript_string("path \"C:\\Users\\a\"\r\nline\t2\0");
    assert_eq!(escaped, "path \\\"C:\\\\Users\\\\a\\\"\\nline\\t2");

    let script = applescript_alert_script(
        "Failed to load level",
        "missing \"01 willow\"\npath: C:\\tags\\small",
        DialogKind::Error,
    );
    assert_eq!(
        script,
        "display alert \"Failed to load level\" message \"missing \\\"01 willow\\\"\\npath: C:\\\\tags\\\\small\" as critical buttons {\"OK\"} default button \"OK\""
    );
}

#[test]
fn resolve_mandrake_binary_finds_sibling_app_bundle_and_portable_fallback() {
    let root = unique_temp_dir("resolve-bundle");
    let name = binary_name();
    let ballistic_exe = root
        .join("Mandrake Ballistic.app")
        .join("Contents")
        .join("MacOS")
        .join("mandrake-ballistic");
    fs::create_dir_all(ballistic_exe.parent().unwrap()).unwrap();
    fs::write(&ballistic_exe, b"").unwrap();

    let bare_mandrake = root.join(name);
    fs::write(&bare_mandrake, b"").unwrap();
    assert_eq!(
        resolve_mandrake_binary_from(None, Some(&ballistic_exe), None),
        bare_mandrake
    );

    let bundled_mandrake = root
        .join("Mandrake.app")
        .join("Contents")
        .join("MacOS")
        .join(name);
    fs::create_dir_all(bundled_mandrake.parent().unwrap()).unwrap();
    fs::write(&bundled_mandrake, b"").unwrap();
    assert_eq!(
        resolve_mandrake_binary_from(None, Some(&ballistic_exe), None),
        bundled_mandrake
    );

    let direct_sibling = ballistic_exe.parent().unwrap().join(name);
    fs::write(&direct_sibling, b"").unwrap();
    assert_eq!(
        resolve_mandrake_binary_from(None, Some(&ballistic_exe), None),
        direct_sibling
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn resolve_mandrake_launcher_binary_finds_sibling_and_returns_none_when_missing() {
    let root = unique_temp_dir("resolve-launcher");
    let name = launcher_binary_name();
    let mandrake_exe = root
        .join("Mandrake.app")
        .join("Contents")
        .join("MacOS")
        .join(binary_name());
    fs::create_dir_all(mandrake_exe.parent().unwrap()).unwrap();
    fs::write(&mandrake_exe, b"").unwrap();

    assert_eq!(resolve_mandrake_launcher_binary_from(None), None);
    assert_eq!(
        resolve_mandrake_launcher_binary_from(Some(&mandrake_exe)),
        None
    );

    let beside_bundle = root.join(name);
    fs::write(&beside_bundle, b"").unwrap();
    assert_eq!(
        resolve_mandrake_launcher_binary_from(Some(&mandrake_exe)),
        Some(beside_bundle)
    );

    let bundled_launcher = root
        .join("Mandrake Launcher.app")
        .join("Contents")
        .join("MacOS")
        .join(name);
    fs::create_dir_all(bundled_launcher.parent().unwrap()).unwrap();
    fs::write(&bundled_launcher, b"").unwrap();
    assert_eq!(
        resolve_mandrake_launcher_binary_from(Some(&mandrake_exe)),
        Some(bundled_launcher)
    );

    let direct_sibling = mandrake_exe.parent().unwrap().join(name);
    fs::write(&direct_sibling, b"").unwrap();
    assert_eq!(
        resolve_mandrake_launcher_binary_from(Some(&mandrake_exe)),
        Some(direct_sibling)
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn resolve_ballistic_binary_checks_env_sibling_macos_bundles_path_and_none() {
    let root = unique_temp_dir("resolve-ballistic");
    let name = ballistic_binary_name();
    let launcher_exe = root
        .join("Mandrake.app")
        .join("Contents")
        .join("MacOS")
        .join(launcher_binary_name());
    fs::create_dir_all(launcher_exe.parent().unwrap()).unwrap();
    fs::write(&launcher_exe, b"").unwrap();

    let path_dir = root.join("path-bin");
    fs::create_dir_all(&path_dir).unwrap();
    let path_env = std::env::join_paths([&path_dir]).unwrap();

    assert_eq!(resolve_ballistic_binary_from(None, None, None), None);
    assert_eq!(
        resolve_ballistic_binary_from(None, Some(&launcher_exe), Some(&path_env)),
        None
    );

    let missing_override = root.join("missing-ballistic");
    assert_eq!(
        resolve_ballistic_binary_from(
            Some(missing_override.as_os_str()),
            Some(&launcher_exe),
            Some(&path_env),
        ),
        None
    );

    let path_ballistic = path_dir.join(name);
    fs::write(&path_ballistic, b"").unwrap();
    assert_eq!(
        resolve_ballistic_binary_from(None, Some(&launcher_exe), Some(&path_env)),
        Some(path_ballistic)
    );

    let beside_bundle = root.join(name);
    fs::write(&beside_bundle, b"").unwrap();
    assert_eq!(
        resolve_ballistic_binary_from(None, Some(&launcher_exe), Some(&path_env)),
        Some(beside_bundle)
    );

    let bundled_ballistic = root
        .join("Mandrake Ballistic.app")
        .join("Contents")
        .join("MacOS")
        .join(name);
    fs::create_dir_all(bundled_ballistic.parent().unwrap()).unwrap();
    fs::write(&bundled_ballistic, b"").unwrap();
    assert_eq!(
        resolve_ballistic_binary_from(None, Some(&launcher_exe), Some(&path_env)),
        Some(bundled_ballistic)
    );

    let direct_sibling = launcher_exe.parent().unwrap().join(name);
    fs::write(&direct_sibling, b"").unwrap();
    assert_eq!(
        resolve_ballistic_binary_from(None, Some(&launcher_exe), Some(&path_env)),
        Some(direct_sibling)
    );

    let custom_override = root.join("custom-ballistic");
    fs::write(&custom_override, b"").unwrap();
    assert_eq!(
        resolve_ballistic_binary_from(
            Some(custom_override.as_os_str()),
            Some(&launcher_exe),
            Some(&path_env),
        ),
        Some(custom_override)
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn resolve_server_binary_checks_env_sibling_macos_bundles_path_and_none() {
    let root = unique_temp_dir("resolve-server");
    let name = server_binary_name();
    let launcher_exe = root
        .join("Mandrake.app")
        .join("Contents")
        .join("MacOS")
        .join(launcher_binary_name());
    fs::create_dir_all(launcher_exe.parent().unwrap()).unwrap();
    fs::write(&launcher_exe, b"").unwrap();

    let path_dir = root.join("path-bin");
    fs::create_dir_all(&path_dir).unwrap();
    let path_env = std::env::join_paths([&path_dir]).unwrap();

    assert_eq!(resolve_server_binary_from(None, None, None), None);
    assert_eq!(
        resolve_server_binary_from(None, Some(&launcher_exe), Some(&path_env)),
        None
    );

    let missing_override = root.join("missing-server");
    assert_eq!(
        resolve_server_binary_from(
            Some(missing_override.as_os_str()),
            Some(&launcher_exe),
            Some(&path_env),
        ),
        None
    );

    let path_server = path_dir.join(name);
    fs::write(&path_server, b"").unwrap();
    assert_eq!(
        resolve_server_binary_from(None, Some(&launcher_exe), Some(&path_env)),
        Some(path_server)
    );

    let beside_bundle = root.join(name);
    fs::write(&beside_bundle, b"").unwrap();
    assert_eq!(
        resolve_server_binary_from(None, Some(&launcher_exe), Some(&path_env)),
        Some(beside_bundle)
    );

    let bundled_server = root
        .join("Mandrake Server.app")
        .join("Contents")
        .join("MacOS")
        .join(name);
    fs::create_dir_all(bundled_server.parent().unwrap()).unwrap();
    fs::write(&bundled_server, b"").unwrap();
    assert_eq!(
        resolve_server_binary_from(None, Some(&launcher_exe), Some(&path_env)),
        Some(bundled_server)
    );

    let direct_sibling = launcher_exe.parent().unwrap().join(name);
    fs::write(&direct_sibling, b"").unwrap();
    assert_eq!(
        resolve_server_binary_from(None, Some(&launcher_exe), Some(&path_env)),
        Some(direct_sibling)
    );

    let custom_override = root.join("custom-server");
    fs::write(&custom_override, b"").unwrap();
    assert_eq!(
        resolve_server_binary_from(
            Some(custom_override.as_os_str()),
            Some(&launcher_exe),
            Some(&path_env),
        ),
        Some(custom_override)
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn spawn_detached_command_returns_immediately_and_reports_missing_binary() {
    let missing = LaunchCommand {
        program: PathBuf::from("/nonexistent-ballistic-binary-99999"),
        args: Vec::new(),
    };
    assert!(spawn_detached_command(&missing).is_err());

    #[cfg(unix)]
    {
        let dir = unique_temp_dir("spawn-detached");
        let marker = dir.join("spawned.txt");
        let cmd = LaunchCommand {
            program: PathBuf::from("sh"),
            args: vec![
                OsString::from("-c"),
                OsString::from("printf ok > \"$1.tmp\" && mv \"$1.tmp\" \"$1\""),
                OsString::from("sh"),
                marker.clone().into_os_string(),
            ],
        };
        spawn_detached_command(&cmd).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while fs::read_to_string(&marker).ok().as_deref() != Some("ok")
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(fs::read_to_string(&marker).unwrap(), "ok");
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn multi_ext_picker_formats_filters_and_scripts_for_all_platforms() {
    assert_eq!(
        clean_extensions(&[".ZIP", " tag ", "", ".gor", "zip"]),
        vec!["zip", "tag", "gor"]
    );

    assert_eq!(
        zenity_file_filters("Mod Archives", &["zip", "tag", "gor"]),
        vec![
            "Mod Archives | *.zip *.ZIP *.tag *.TAG *.gor *.GOR",
            "All files | *",
        ]
    );
    assert_eq!(
        zenity_file_filters("Mod Archives", &[]),
        vec!["All files | *"]
    );

    assert_eq!(
        kdialog_file_filter("Mod Archives", &["zip", "tag", "gor"]),
        "*.zip *.tag *.gor|Mod Archives\n*|All Files"
    );
    assert_eq!(kdialog_file_filter("Mod Archives", &[]), "All Files (*)");

    let as_single = applescript_open_files_script("Choose \"Mod\"", false);
    assert_eq!(
        as_single,
        "POSIX path of (choose file with prompt \"Choose \\\"Mod\\\"\")"
    );
    let as_multi = applescript_open_files_script("Choose Mods", true);
    assert!(as_multi.contains("with multiple selections allowed"));
    assert!(as_multi.contains("POSIX path of f"));

    assert_eq!(
        parse_stdout_paths_str("/a/one.zip\r\n/b/two tag\n\n"),
        vec![PathBuf::from("/a/one.zip"), PathBuf::from("/b/two tag")]
    );
    assert!(parse_stdout_paths_str("\n\r\n").is_empty());

    assert_eq!(
        pick_open_file_multi_ext("test", None, "Mods", &["zip"]),
        None
    );
    assert!(pick_open_files("test", None, "Mods", &["zip"]).is_empty());
}

#[test]
fn open_url_validates_http_urls_and_rejects_invalid_or_unsafe_inputs() {
    assert!(open_url("https://tain.totalcodex.net/items/show/1").is_ok());
    assert!(open_url("http://127.0.0.1:8080/verify?code=ABCD").is_ok());

    for bad in [
        "",
        "--version",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "mandrake://join/ABCD",
        "https://example.com/with space",
        "https://example.com/with\nnewline",
        "https://example.com/with\x7fctrl",
        "https://user@localhost/path",
        "https://",
    ] {
        assert!(open_url(bad).is_err(), "expected `{bad:?}` to be rejected");
    }
}

#[cfg(unix)]
#[test]
fn spawn_and_reap_reaps_short_lived_child_and_reports_spawn_failure() {
    let dir = unique_temp_dir("spawn-and-reap");
    let marker = dir.join("reaped.txt");
    let mut cmd = Command::new("sh");
    cmd.arg("-c")
        .arg("printf done > \"$1.tmp\" && mv \"$1.tmp\" \"$1\"")
        .arg("sh")
        .arg(&marker);
    spawn_and_reap(cmd, "test-sh").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while fs::read_to_string(&marker).ok().as_deref() != Some("done")
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(fs::read_to_string(&marker).unwrap(), "done");

    let bad_cmd = Command::new(dir.join("nonexistent-open-helper"));
    assert!(spawn_and_reap(bad_cmd, "missing-helper").is_err());

    let _ = fs::remove_dir_all(&dir);
}
