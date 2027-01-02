use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub use crate::report::BoundedTailBuffer;

pub const STDERR_RING_CAPACITY: usize = 16 * 1024;
pub const ENV_LAUNCHED_BY_LAUNCHER: &str = "MANDRAKE_LAUNCHED_BY_LAUNCHER";
const MAX_STDERR_TAIL_LINES: usize = 30;
pub(super) const MAX_STDERR_TAIL_BYTES: usize = 4096;

pub fn read_bounded_tail(mut reader: impl Read, capacity: usize) -> io::Result<Vec<u8>> {
    let mut ring = BoundedTailBuffer::new(capacity);
    let mut chunk = [0u8; 4096];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => ring.push_slice(&chunk[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(ring.into_bytes())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

impl LaunchCommand {
    pub fn display_command(&self) -> String {
        let mut parts = Vec::with_capacity(self.args.len() + 1);
        parts.push(quote_arg(&self.program.to_string_lossy()));
        for arg in &self.args {
            parts.push(quote_arg(&arg.to_string_lossy()));
        }
        parts.join(" ")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchOutcome {
    pub success: bool,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub stderr_tail: String,
    pub spawn_error: Option<String>,
}

pub(super) fn binary_name() -> &'static str {
    if cfg!(windows) {
        "mandrake.exe"
    } else {
        "mandrake"
    }
}

pub(super) fn launcher_binary_name() -> &'static str {
    if cfg!(windows) {
        "mandrake-launcher.exe"
    } else {
        "mandrake-launcher"
    }
}

pub(super) fn ballistic_binary_name() -> &'static str {
    if cfg!(windows) {
        "mandrake-ballistic.exe"
    } else {
        "mandrake-ballistic"
    }
}

pub(super) fn server_binary_name() -> &'static str {
    if cfg!(windows) {
        "mandrake-server.exe"
    } else {
        "mandrake-server"
    }
}

fn resolve_binary_from(
    name: &str,
    bundle_names: &[&str],
    env_override: Option<&OsStr>,
    sibling_exe: Option<&Path>,
    path_env: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(custom) = env_override.filter(|v| !v.is_empty()) {
        let candidate = PathBuf::from(custom);
        return candidate.is_file().then_some(candidate);
    }
    if let Some(exe) = sibling_exe
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(name);
        if sibling.is_file() {
            return Some(sibling);
        }
        if let Some(portable_dir) = crate::data_dirs::portable_dir_from_exe(exe) {
            for app_name in bundle_names {
                let bundled = portable_dir
                    .join(app_name)
                    .join("Contents")
                    .join("MacOS")
                    .join(name);
                if bundled.is_file() {
                    return Some(bundled);
                }
            }
            if portable_dir != dir {
                let beside_bundle = portable_dir.join(name);
                if beside_bundle.is_file() {
                    return Some(beside_bundle);
                }
            }
        }
    }
    if let Some(paths) = path_env {
        for dir in std::env::split_paths(paths) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

pub fn resolve_server_binary_from(
    env_override: Option<&OsStr>,
    sibling_exe: Option<&Path>,
    path_env: Option<&OsStr>,
) -> Option<PathBuf> {
    resolve_binary_from(
        server_binary_name(),
        &["Mandrake Server.app", "Mandrake.app"],
        env_override,
        sibling_exe,
        path_env,
    )
}

pub fn resolve_server_binary() -> Option<PathBuf> {
    let env_override = std::env::var_os("MANDRAKE_SERVER_BIN");
    let exe = std::env::current_exe().ok();
    let path_env = std::env::var_os("PATH");
    resolve_server_binary_from(env_override.as_deref(), exe.as_deref(), path_env.as_deref())
}

pub fn resolve_ballistic_binary_from(
    env_override: Option<&OsStr>,
    sibling_exe: Option<&Path>,
    path_env: Option<&OsStr>,
) -> Option<PathBuf> {
    resolve_binary_from(
        ballistic_binary_name(),
        &["Mandrake Ballistic.app", "Mandrake.app"],
        env_override,
        sibling_exe,
        path_env,
    )
}

pub fn resolve_ballistic_binary() -> Option<PathBuf> {
    let env_override = std::env::var_os("MANDRAKE_BALLISTIC_BIN");
    let exe = std::env::current_exe().ok();
    let path_env = std::env::var_os("PATH");
    resolve_ballistic_binary_from(env_override.as_deref(), exe.as_deref(), path_env.as_deref())
}

pub fn resolve_mandrake_launcher_binary_from(sibling_exe: Option<&Path>) -> Option<PathBuf> {
    resolve_binary_from(
        launcher_binary_name(),
        &["Mandrake Launcher.app", "Mandrake.app"],
        None,
        sibling_exe,
        None,
    )
}

pub fn resolve_mandrake_launcher_binary() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    resolve_mandrake_launcher_binary_from(exe.as_deref())
}

pub fn resolve_mandrake_binary_from(
    env_override: Option<&OsStr>,
    sibling_exe: Option<&Path>,
    path_env: Option<&OsStr>,
) -> PathBuf {
    if let Some(custom) = env_override.filter(|v| !v.is_empty()) {
        return PathBuf::from(custom);
    }
    let name = binary_name();
    resolve_binary_from(name, &["Mandrake.app"], None, sibling_exe, path_env)
        .unwrap_or_else(|| PathBuf::from(name))
}

pub fn resolve_mandrake_binary() -> PathBuf {
    let env_override = std::env::var_os("MANDRAKE_BIN");
    let exe = std::env::current_exe().ok();
    let path_env = std::env::var_os("PATH");
    resolve_mandrake_binary_from(env_override.as_deref(), exe.as_deref(), path_env.as_deref())
}

pub fn quote_arg(arg: &str) -> String {
    if !arg.is_empty()
        && arg.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '/' | '\\' | '.' | '_' | '-' | ':' | '=' | '~')
        })
    {
        return arg.to_owned();
    }
    let escaped = arg.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

pub fn truncate_stderr_tail(stderr: &str) -> String {
    let lines: Vec<&str> = stderr.lines().collect();
    let start = lines.len().saturating_sub(MAX_STDERR_TAIL_LINES);
    let joined = lines[start..].join("\n");
    if joined.len() <= MAX_STDERR_TAIL_BYTES {
        joined
    } else {
        let mut idx = joined.len() - MAX_STDERR_TAIL_BYTES;
        while !joined.is_char_boundary(idx) && idx < joined.len() {
            idx += 1;
        }
        joined[idx..].to_owned()
    }
}

pub fn run_mandrake_blocking(cmd: &LaunchCommand) -> LaunchOutcome {
    run_mandrake_blocking_with_env(cmd, &[])
}

pub fn spawn_detached_command(cmd: &LaunchCommand) -> Result<(), String> {
    let mut child = Command::new(&cmd.program)
        .args(&cmd.args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to launch {}: {e}", cmd.program.display()))?;
    let _ = std::thread::Builder::new()
        .name("mandrake-detached-wait".to_owned())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}

pub fn run_mandrake_blocking_with_env(
    cmd: &LaunchCommand,
    extra_env: &[(&str, &str)],
) -> LaunchOutcome {
    let mut command = Command::new(&cmd.program);
    command.args(&cmd.args).stderr(Stdio::piped());
    for (key, val) in extra_env {
        command.env(key, val);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            return LaunchOutcome {
                success: false,
                exit_code: None,
                signal: None,
                stderr_tail: String::new(),
                spawn_error: Some(format!("Failed to launch {}: {e}", cmd.program.display())),
            };
        }
    };

    let stderr_buf = child
        .stderr
        .take()
        .and_then(|stderr| read_bounded_tail(stderr, STDERR_RING_CAPACITY).ok())
        .unwrap_or_default();

    match child.wait() {
        Ok(status) => {
            let stderr_text = String::from_utf8_lossy(&stderr_buf);
            #[cfg(unix)]
            let signal = {
                use std::os::unix::process::ExitStatusExt;
                status.signal()
            };
            #[cfg(not(unix))]
            let signal = None;
            LaunchOutcome {
                success: status.success(),
                exit_code: status.code(),
                signal,
                stderr_tail: truncate_stderr_tail(stderr_text.trim()),
                spawn_error: None,
            }
        }
        Err(e) => LaunchOutcome {
            success: false,
            exit_code: None,
            signal: None,
            stderr_tail: String::new(),
            spawn_error: Some(format!("Failed while waiting for mandrake: {e}")),
        },
    }
}
