use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use mandrake_tag::tfl::Game;

use crate::folders::game_cli_name;

const MAX_STDERR_TAIL_LINES: usize = 30;
const MAX_STDERR_TAIL_BYTES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchSpec<'a> {
    pub binary: &'a Path,
    pub game: Game,
    pub game_dir: &'a Path,
    pub conf_path: &'a Path,
    pub extra_args: &'a str,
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
    pub stderr_tail: String,
    pub spawn_error: Option<String>,
}

fn binary_name() -> &'static str {
    if cfg!(windows) {
        "mandrake.exe"
    } else {
        "mandrake"
    }
}

pub fn resolve_mandrake_binary_from(
    env_override: Option<&OsStr>,
    launcher_exe: Option<&Path>,
    path_env: Option<&OsStr>,
) -> PathBuf {
    if let Some(custom) = env_override.filter(|v| !v.is_empty()) {
        return PathBuf::from(custom);
    }
    let name = binary_name();
    if let Some(exe) = launcher_exe
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(name);
        if sibling.is_file() {
            return sibling;
        }
    }
    if let Some(paths) = path_env {
        for dir in std::env::split_paths(paths) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from(name)
}

pub fn resolve_mandrake_binary() -> PathBuf {
    let env_override = std::env::var_os("MANDRAKE_BIN");
    let exe = std::env::current_exe().ok();
    let path_env = std::env::var_os("PATH");
    resolve_mandrake_binary_from(env_override.as_deref(), exe.as_deref(), path_env.as_deref())
}

pub fn split_extra_args(raw: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = raw.chars().peekable();

    while let Some(c) = chars.next() {
        match quote {
            Some('\'') => {
                if c == '\'' {
                    quote = None;
                } else {
                    current.push(c);
                }
            }
            Some('"') => {
                if c == '"' {
                    quote = None;
                } else if c == '\\' {
                    if let Some(&next) = chars.peek()
                        && matches!(next, '"' | '\\' | '$' | '`')
                    {
                        current.push(chars.next().unwrap_or(c));
                    } else {
                        current.push(c);
                    }
                } else {
                    current.push(c);
                }
            }
            Some(_) => {}
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    in_token = true;
                }
                '\\' if !cfg!(windows) => {
                    in_token = true;
                    if let Some(escaped) = chars.next() {
                        current.push(escaped);
                    } else {
                        return Err("Trailing backslash in extra CLI arguments".to_owned());
                    }
                }
                c if c.is_whitespace() => {
                    if in_token {
                        args.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                other => {
                    in_token = true;
                    current.push(other);
                }
            },
        }
    }

    if let Some(q) = quote {
        return Err(format!("Unclosed {q} quote in extra CLI arguments"));
    }
    if in_token {
        args.push(current);
    }
    Ok(args)
}

pub fn build_launch_command(spec: &LaunchSpec<'_>) -> Result<LaunchCommand, String> {
    let extra = split_extra_args(spec.extra_args)?;
    let mut args: Vec<OsString> = Vec::with_capacity(6 + extra.len());
    args.push(OsString::from("--game"));
    args.push(OsString::from(game_cli_name(spec.game)));
    match spec.game {
        Game::Myth2 => {
            args.push(OsString::from("--archive"));
            args.push(
                spec.game_dir
                    .join("tags")
                    .join("small install")
                    .into_os_string(),
            );
        }
        Game::Tfl => {
            args.push(OsString::from("--tfl-data"));
            args.push(spec.game_dir.as_os_str().to_owned());
        }
        Game::Myth3 => {
            args.push(OsString::from("--m3-data"));
            args.push(spec.game_dir.as_os_str().to_owned());
        }
    }
    args.push(OsString::from("--conf"));
    args.push(spec.conf_path.as_os_str().to_owned());
    for item in extra {
        args.push(OsString::from(item));
    }
    Ok(LaunchCommand {
        program: spec.binary.to_path_buf(),
        args,
    })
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
    let mut child = match Command::new(&cmd.program)
        .args(&cmd.args)
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(e) => {
            return LaunchOutcome {
                success: false,
                exit_code: None,
                stderr_tail: String::new(),
                spawn_error: Some(format!("Failed to launch {}: {e}", cmd.program.display())),
            };
        }
    };

    let mut stderr_buf = Vec::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_end(&mut stderr_buf);
    }

    match child.wait() {
        Ok(status) => {
            let stderr_text = String::from_utf8_lossy(&stderr_buf);
            LaunchOutcome {
                success: status.success(),
                exit_code: status.code(),
                stderr_tail: truncate_stderr_tail(stderr_text.trim()),
                spawn_error: None,
            }
        }
        Err(e) => LaunchOutcome {
            success: false,
            exit_code: None,
            stderr_tail: String::new(),
            spawn_error: Some(format!("Failed while waiting for mandrake: {e}")),
        },
    }
}
