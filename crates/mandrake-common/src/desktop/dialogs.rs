#[cfg(all(unix, not(target_os = "macos")))]
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKind {
    Warning,
    Error,
}

pub(crate) fn sanitize_dialog_text(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\0', "")
}

#[cfg(any(test, target_os = "macos"))]
pub(super) fn escape_applescript_string(text: &str) -> String {
    let clean = sanitize_dialog_text(text);
    let mut out = String::with_capacity(clean.len());
    for ch in clean.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(any(test, target_os = "macos"))]
pub(super) fn applescript_alert_script(title: &str, message: &str, kind: DialogKind) -> String {
    let t = escape_applescript_string(title);
    let m = escape_applescript_string(message);
    let severity = match kind {
        DialogKind::Warning => "warning",
        DialogKind::Error => "critical",
    };
    format!(
        "display alert \"{t}\" message \"{m}\" as {severity} buttons {{\"OK\"}} default button \"OK\""
    )
}

pub fn pick_folder(prompt: &str, start_dir: Option<&Path>) -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }

    #[cfg(target_os = "windows")]
    {
        crate::desktop_win::pick_folder(prompt, start_dir)
    }

    #[cfg(target_os = "macos")]
    {
        let _ = start_dir;
        let escaped = escape_applescript_string(prompt);
        let script = format!("POSIX path of (choose folder with prompt \"{escaped}\")");
        run_osascript_dialog(&script)
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut zenity = Command::new("zenity");
        zenity.args(["--file-selection", "--directory", "--title", prompt]);
        if let Some(dir) = start_dir.filter(|p| p.is_dir()) {
            let mut arg = dir.as_os_str().to_owned();
            arg.push("/");
            zenity.arg("--filename").arg(arg);
        }
        if let Ok(out) = zenity.output() {
            return parse_stdout_path(&out);
        }

        let start = start_dir
            .filter(|p| p.is_dir())
            .map(Path::as_os_str)
            .unwrap_or_else(|| OsStr::new("."));
        if let Ok(out) = Command::new("kdialog")
            .arg("--getexistingdirectory")
            .arg(start)
            .args(["--title", prompt])
            .output()
        {
            return parse_stdout_path(&out);
        }
        None
    }
}

pub fn pick_open_file(
    prompt: &str,
    start_dir: Option<&Path>,
    filter_name: &str,
    ext: &str,
) -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }

    #[cfg(target_os = "windows")]
    {
        crate::desktop_win::pick_open_file_multi_ext(prompt, start_dir, filter_name, &[ext])
    }

    #[cfg(target_os = "macos")]
    {
        let _ = (start_dir, filter_name, ext);
        let escaped = escape_applescript_string(prompt);
        let script = format!("POSIX path of (choose file with prompt \"{escaped}\")");
        run_osascript_dialog(&script)
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut zenity = Command::new("zenity");
        zenity.args([
            "--file-selection",
            "--title",
            prompt,
            "--file-filter",
            &format!("{filter_name} | *.{ext} *.{}", ext.to_ascii_uppercase()),
            "--file-filter",
            "All files | *",
        ]);
        if let Some(dir) = start_dir.filter(|p| p.is_dir()) {
            let mut arg = dir.as_os_str().to_owned();
            arg.push("/");
            zenity.arg("--filename").arg(arg);
        }
        if let Ok(out) = zenity.output() {
            return parse_stdout_path(&out);
        }

        let start = start_dir
            .filter(|p| p.is_dir())
            .map(Path::as_os_str)
            .unwrap_or_else(|| OsStr::new("."));
        if let Ok(out) = Command::new("kdialog")
            .arg("--getopenfilename")
            .arg(start)
            .arg(format!("*.{ext}|{filter_name}"))
            .args(["--title", prompt])
            .output()
        {
            return parse_stdout_path(&out);
        }
        None
    }
}

pub fn pick_open_image_file(prompt: &str, start_dir: Option<&Path>) -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }

    #[cfg(target_os = "windows")]
    {
        crate::desktop_win::pick_open_file_multi_ext(
            prompt,
            start_dir,
            "Images",
            &["png", "jpg", "jpeg"],
        )
    }

    #[cfg(target_os = "macos")]
    {
        let _ = start_dir;
        let escaped = escape_applescript_string(prompt);
        let script = format!("POSIX path of (choose file with prompt \"{escaped}\")");
        run_osascript_dialog(&script)
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut zenity = Command::new("zenity");
        zenity.args([
            "--file-selection",
            "--title",
            prompt,
            "--file-filter",
            "Images | *.png *.PNG *.jpg *.JPG *.jpeg *.JPEG",
            "--file-filter",
            "All files | *",
        ]);
        if let Some(dir) = start_dir.filter(|p| p.is_dir()) {
            let mut arg = dir.as_os_str().to_owned();
            arg.push("/");
            zenity.arg("--filename").arg(arg);
        }
        if let Ok(out) = zenity.output() {
            return parse_stdout_path(&out);
        }

        let start = start_dir
            .filter(|p| p.is_dir())
            .map(Path::as_os_str)
            .unwrap_or_else(|| OsStr::new("."));
        if let Ok(out) = Command::new("kdialog")
            .arg("--getopenfilename")
            .arg(start)
            .arg("*.png *.jpg *.jpeg|Images")
            .args(["--title", prompt])
            .output()
        {
            return parse_stdout_path(&out);
        }
        None
    }
}

#[cfg(any(test, not(target_os = "macos")))]
pub(crate) fn clean_extensions(exts: &[&str]) -> Vec<String> {
    let mut cleaned = Vec::new();
    for ext in exts {
        let trimmed = ext.trim().trim_start_matches('.').to_ascii_lowercase();
        if !trimmed.is_empty() && !cleaned.contains(&trimmed) {
            cleaned.push(trimmed);
        }
    }
    cleaned
}

#[cfg(any(test, all(unix, not(target_os = "macos"))))]
pub(super) fn zenity_file_filters(filter_name: &str, exts: &[&str]) -> Vec<String> {
    let cleaned = clean_extensions(exts);
    let mut filters = Vec::new();
    if !cleaned.is_empty() {
        let mut patterns = Vec::with_capacity(cleaned.len() * 2);
        for ext in &cleaned {
            patterns.push(format!("*.{ext}"));
            let upper = ext.to_ascii_uppercase();
            if upper != *ext {
                patterns.push(format!("*.{upper}"));
            }
        }
        filters.push(format!("{filter_name} | {}", patterns.join(" ")));
    }
    filters.push("All files | *".to_owned());
    filters
}

#[cfg(any(test, all(unix, not(target_os = "macos"))))]
pub(super) fn kdialog_file_filter(filter_name: &str, exts: &[&str]) -> String {
    let cleaned = clean_extensions(exts);
    if cleaned.is_empty() {
        "All Files (*)".to_owned()
    } else {
        let patterns: Vec<String> = cleaned.iter().map(|ext| format!("*.{ext}")).collect();
        format!("{}|{filter_name}\n*|All Files", patterns.join(" "))
    }
}

#[cfg(any(test, target_os = "macos"))]
pub(super) fn applescript_open_files_script(prompt: &str, multiple: bool) -> String {
    let escaped = escape_applescript_string(prompt);
    if multiple {
        format!(
            "set chosenFiles to choose file with prompt \"{escaped}\" with multiple selections allowed\n\
             set outText to \"\"\n\
             repeat with f in chosenFiles\n\
                 set outText to outText & POSIX path of f & linefeed\n\
             end repeat\n\
             return outText"
        )
    } else {
        format!("POSIX path of (choose file with prompt \"{escaped}\")")
    }
}

pub fn pick_open_file_multi_ext(
    prompt: &str,
    start_dir: Option<&Path>,
    filter_name: &str,
    exts: &[&str],
) -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }

    #[cfg(target_os = "windows")]
    {
        crate::desktop_win::pick_open_file_multi_ext(prompt, start_dir, filter_name, exts)
    }

    #[cfg(target_os = "macos")]
    {
        let _ = (start_dir, filter_name, exts);
        let script = applescript_open_files_script(prompt, false);
        run_osascript_dialog(&script)
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut zenity = Command::new("zenity");
        zenity.args(["--file-selection", "--title", prompt]);
        for filter in zenity_file_filters(filter_name, exts) {
            zenity.args(["--file-filter", &filter]);
        }
        if let Some(dir) = start_dir.filter(|p| p.is_dir()) {
            let mut arg = dir.as_os_str().to_owned();
            arg.push("/");
            zenity.arg("--filename").arg(arg);
        }
        if let Ok(out) = zenity.output() {
            return parse_stdout_path(&out);
        }

        let start = start_dir
            .filter(|p| p.is_dir())
            .map(Path::as_os_str)
            .unwrap_or_else(|| OsStr::new("."));
        if let Ok(out) = Command::new("kdialog")
            .arg("--getopenfilename")
            .arg(start)
            .arg(kdialog_file_filter(filter_name, exts))
            .args(["--title", prompt])
            .output()
        {
            return parse_stdout_path(&out);
        }
        None
    }
}

pub fn pick_open_files(
    prompt: &str,
    start_dir: Option<&Path>,
    filter_name: &str,
    exts: &[&str],
) -> Vec<PathBuf> {
    if cfg!(test) {
        return Vec::new();
    }

    #[cfg(target_os = "windows")]
    {
        crate::desktop_win::pick_open_files(prompt, start_dir, filter_name, exts)
    }

    #[cfg(target_os = "macos")]
    {
        let _ = (start_dir, filter_name, exts);
        let script = applescript_open_files_script(prompt, true);
        run_osascript_dialog_multi(&script)
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut zenity = Command::new("zenity");
        zenity.args([
            "--file-selection",
            "--multiple",
            "--separator",
            "\n",
            "--title",
            prompt,
        ]);
        for filter in zenity_file_filters(filter_name, exts) {
            zenity.args(["--file-filter", &filter]);
        }
        if let Some(dir) = start_dir.filter(|p| p.is_dir()) {
            let mut arg = dir.as_os_str().to_owned();
            arg.push("/");
            zenity.arg("--filename").arg(arg);
        }
        if let Ok(out) = zenity.output() {
            return parse_stdout_paths(&out);
        }

        let start = start_dir
            .filter(|p| p.is_dir())
            .map(Path::as_os_str)
            .unwrap_or_else(|| OsStr::new("."));
        if let Ok(out) = Command::new("kdialog")
            .args(["--getopenfilename", "--multiple", "--separate-output"])
            .arg(start)
            .arg(kdialog_file_filter(filter_name, exts))
            .args(["--title", prompt])
            .output()
        {
            return parse_stdout_paths(&out);
        }
        Vec::new()
    }
}

pub fn pick_save_file(
    prompt: &str,
    start_dir: Option<&Path>,
    default_name: &str,
    filter_name: &str,
    ext: &str,
) -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }

    #[cfg(target_os = "windows")]
    {
        crate::desktop_win::pick_save_file(prompt, start_dir, default_name, filter_name, ext)
    }

    #[cfg(target_os = "macos")]
    {
        let _ = (start_dir, filter_name, ext);
        let escaped_prompt = escape_applescript_string(prompt);
        let escaped_name = escape_applescript_string(default_name);
        let script = format!(
            "POSIX path of (choose file name with prompt \"{escaped_prompt}\" default name \"{escaped_name}\")"
        );
        run_osascript_dialog(&script)
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut zenity = Command::new("zenity");
        zenity.args([
            "--file-selection",
            "--save",
            "--confirm-overwrite",
            "--title",
            prompt,
            "--file-filter",
            &format!("{filter_name} | *.{ext} *.{}", ext.to_ascii_uppercase()),
            "--file-filter",
            "All files | *",
        ]);
        let suggested = match start_dir.filter(|p| p.is_dir()) {
            Some(dir) => dir.join(default_name),
            None => PathBuf::from(default_name),
        };
        zenity.arg("--filename").arg(&suggested);
        if let Ok(out) = zenity.output() {
            return parse_stdout_path(&out).map(|p| ensure_extension(p, ext));
        }

        if let Ok(out) = Command::new("kdialog")
            .arg("--getsavefilename")
            .arg(&suggested)
            .arg(format!("*.{ext}|{filter_name}"))
            .args(["--title", prompt])
            .output()
        {
            return parse_stdout_path(&out).map(|p| ensure_extension(p, ext));
        }
        None
    }
}

pub fn show_message_dialog(title: &str, message: &str, kind: DialogKind) {
    if cfg!(test) {
        return;
    }

    #[cfg(target_os = "windows")]
    {
        crate::desktop_win::show_message_dialog(title, message, kind);
    }

    #[cfg(target_os = "macos")]
    {
        let script = applescript_alert_script(title, message, kind);
        let _ = Command::new("osascript").args(["-e", &script]).status();
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return;
        }
        let title = sanitize_dialog_text(title);
        let message = sanitize_dialog_text(message);
        let (zenity_flag, kdialog_flag) = match kind {
            DialogKind::Warning => ("--warning", "--sorry"),
            DialogKind::Error => ("--error", "--error"),
        };
        if Command::new("zenity")
            .args([
                zenity_flag,
                "--no-markup",
                "--title",
                &title,
                "--text",
                &message,
            ])
            .status()
            .is_err()
        {
            let _ = Command::new("kdialog")
                .args([kdialog_flag, &message, "--title", &title])
                .status();
        }
    }
}

#[cfg(unix)]
pub(super) fn spawn_and_reap(mut cmd: Command, label: &str) -> Result<(), String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Cannot open {label}: {e}"))?;
    let _ = std::thread::Builder::new()
        .name("mandrake-open-wait".to_owned())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}

pub fn open_in_os(path: &Path) -> Result<(), String> {
    if cfg!(test) {
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    {
        crate::desktop_win::open_in_os(path)
    }

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("open");
        cmd.arg(path);
        spawn_and_reap(cmd, &path.display().to_string())
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut cmd = Command::new("xdg-open");
        cmd.arg(path);
        spawn_and_reap(cmd, &path.display().to_string())
    }
}

pub fn open_url(url: &str) -> Result<(), String> {
    crate::plugin_registry::parse_http_url(url)
        .map_err(|e| format!("Refusing to open invalid URL: {e}"))?;
    if cfg!(test) {
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    {
        crate::desktop_win::open_in_os(Path::new(url))
    }

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("open");
        cmd.arg(url);
        spawn_and_reap(cmd, url)
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut cmd = Command::new("xdg-open");
        cmd.arg(url);
        spawn_and_reap(cmd, url)
    }
}

#[cfg(any(test, unix))]
pub(super) fn parse_stdout_paths_str(stdout: &str) -> Vec<PathBuf> {
    stdout
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .collect()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn parse_stdout_path(out: &std::process::Output) -> Option<PathBuf> {
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!s.is_empty()).then(|| PathBuf::from(s))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn parse_stdout_paths(out: &std::process::Output) -> Vec<PathBuf> {
    if !out.status.success() {
        return Vec::new();
    }
    parse_stdout_paths_str(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn ensure_extension(path: PathBuf, ext: &str) -> PathBuf {
    if path.extension().is_none() && !ext.is_empty() {
        path.with_extension(ext)
    } else {
        path
    }
}

#[cfg(target_os = "macos")]
fn run_osascript_dialog(script: &str) -> Option<PathBuf> {
    let out = Command::new("osascript")
        .args(["-e", script])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!s.is_empty()).then(|| PathBuf::from(s))
}

#[cfg(target_os = "macos")]
fn run_osascript_dialog_multi(script: &str) -> Vec<PathBuf> {
    let Ok(out) = Command::new("osascript").args(["-e", script]).output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    parse_stdout_paths_str(&String::from_utf8_lossy(&out.stdout))
}
