//! Native OS folder picker for first-run game data setup (zero extra crate dependencies).
//!
//! When an interactive run starts and the expected game data folder cannot be found, prompts the
//! user to locate their Myth II (or TFL) folder, validates it, saves it into `mandrake.toml`, and
//! updates `args` so the launch continues seamlessly.

use crate::args::Args;
use mandrake_tag::tfl::Game;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(crate) fn allows_native_dialogs(args: &Args) -> bool {
    !cfg!(test) && allows_native_dialogs_for_args(args)
}

fn allows_native_dialogs_for_args(args: &Args) -> bool {
    !args.headless
        && args.screenshot.is_none()
        && args.session_script.is_empty()
        && args.rebuild_first.is_empty()
}

/// Ensures game data exists for an interactive run. Returns `Ok(true)` to continue launching, or
/// `Ok(false)` if the user cancelled the folder picker.
pub(crate) fn ensure_game_data(args: &mut Args) -> anyhow::Result<bool> {
    if !allows_native_dialogs(args) {
        return Ok(true);
    }

    let (game, tfl_dir) = crate::tfl_game::chosen_game(args);
    match game {
        Game::Myth2 => {
            if args.archive.is_file() {
                return Ok(true);
            }
            let prompt = "Myth II game data not found. Select your Myth II folder (the folder containing tags/):";
            loop {
                let Some(picked) = pick_folder(prompt) else {
                    return Ok(false);
                };
                let dir = normalize_myth2_dir(&picked);
                let archive = dir.join("tags").join("small install");
                if archive.is_file() {
                    save_game_dir("myth2_data", &dir);
                    mandrake_common::data_dirs::set_from_settings(Some(dir), None);
                    args.archive = archive;
                    return Ok(true);
                }
                show_notice(
                    "Mandrake — Game Data Not Found",
                    "That folder does not contain tags/small install.\nPlease select your Myth II: Soulblighter folder.",
                );
            }
        }
        Game::Tfl => {
            let dir = tfl_dir.unwrap_or_else(mandrake_common::data_dirs::tfl_dir);
            if Game::detect(&dir) == Some(Game::Tfl) {
                return Ok(true);
            }
            let prompt = "Myth: The Fallen Lords game data not found. Select your Myth_TFL folder (containing tags/):";
            loop {
                let Some(picked) = pick_folder(prompt) else {
                    return Ok(false);
                };
                let dir = normalize_tfl_dir(&picked);
                if Game::detect(&dir) == Some(Game::Tfl) {
                    save_game_dir("tfl_data", &dir);
                    mandrake_common::data_dirs::set_from_settings(None, Some(dir.clone()));
                    args.tfl_data = Some(dir);
                    return Ok(true);
                }
                show_notice(
                    "Mandrake — TFL Data Not Found",
                    "That folder does not contain Myth: The Fallen Lords tag archives (tags/*.gor).\nPlease select your Myth_TFL folder.",
                );
            }
        }
        Game::Myth3 => {
            let dir = tfl_dir.unwrap_or_else(mandrake_common::data_dirs::myth3_dir);
            if Game::detect(&dir) == Some(Game::Myth3) {
                return Ok(true);
            }
            let prompt = "Myth III game data not found. Select your Myth III folder (containing tags/small.tag):";
            loop {
                let Some(picked) = pick_folder(prompt) else {
                    return Ok(false);
                };
                let dir = if Game::detect(&picked) == Some(Game::Myth3) {
                    picked
                } else if let Some(parent) = picked.parent()
                    && Game::detect(parent) == Some(Game::Myth3)
                {
                    parent.to_path_buf()
                } else {
                    picked
                };
                if Game::detect(&dir) == Some(Game::Myth3) {
                    save_game_dir("myth3_data", &dir);
                    mandrake_common::data_dirs::set_myth3_from_settings(Some(dir.clone()));
                    args.m3_data = Some(dir);
                    return Ok(true);
                }
                show_notice(
                    "Mandrake — Myth III Data Not Found",
                    "That folder does not contain Myth III tag archives (tags/small.tag).\nPlease select your Myth III - The Wolf Age folder.",
                );
            }
        }
    }
}

/// If the user selected `Myth II/tags` directly instead of `Myth II`, walk up one level.
fn normalize_myth2_dir(picked: &Path) -> PathBuf {
    if picked.join("tags").join("small install").is_file() {
        return picked.to_path_buf();
    }
    if picked.join("small install").is_file()
        && let Some(parent) = picked.parent()
    {
        return parent.to_path_buf();
    }
    picked.to_path_buf()
}

/// If the user selected `Myth_TFL/tags` directly instead of `Myth_TFL`, walk up one level.
fn normalize_tfl_dir(picked: &Path) -> PathBuf {
    if Game::detect(picked) == Some(Game::Tfl) {
        return picked.to_path_buf();
    }
    if let Some(parent) = picked.parent()
        && Game::detect(parent) == Some(Game::Tfl)
    {
        return parent.to_path_buf();
    }
    picked.to_path_buf()
}

/// Persists `key = "<dir>"` into the active `mandrake.toml` under `[game]`.
fn save_game_dir(key: &str, dir: &Path) {
    let Some(conf_path) = crate::conf::in_use() else {
        return;
    };
    let value = crate::conf::Value::Str(dir.to_string_lossy().into_owned());
    if let Err(e) = crate::conf::set_values(&conf_path, &["game"], &[(key, value)]) {
        eprintln!(
            "settings: cannot save [game] {key} to {}: {e}",
            conf_path.display()
        );
    }
}

/// Opens the OS native folder selection dialog and returns the selected directory, or `None` if
/// cancelled or unavailable.
fn pick_folder(prompt: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let escaped = prompt.replace('\'', "''");
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
             $d.Description = '{escaped}'; \
             $d.UseDescriptionForTitle = $true; \
             if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ \
                 [Console]::Out.Write($d.SelectedPath) \
             }}"
        );
        let out = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-STA",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &script,
            ])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }

    #[cfg(target_os = "macos")]
    {
        let escaped = prompt.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("POSIX path of (choose folder with prompt \"{escaped}\")");
        let out = Command::new("osascript")
            .args(["-e", &script])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(out) = Command::new("zenity")
            .args(["--file-selection", "--directory", "--title", prompt])
            .output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return Some(PathBuf::from(s));
                }
            }
            return None;
        }
        if let Ok(out) = Command::new("kdialog")
            .args(["--getexistingdirectory", ".", "--title", prompt])
            .output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return Some(PathBuf::from(s));
                }
            }
            return None;
        }
        eprintln!("{prompt}");
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DialogKind {
    Warning,
    Error,
}

fn sanitize_dialog_text(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\0', "")
}

#[cfg(any(test, target_os = "windows"))]
fn powershell_string_expr(text: &str) -> String {
    let clean =
        sanitize_dialog_text(text).replace(['\u{2018}', '\u{2019}', '\u{201A}', '\u{201B}'], "'");
    let parts: Vec<String> = clean
        .split('\n')
        .map(|line| format!("'{}'", line.replace('\'', "''")))
        .collect();
    if parts.len() == 1 {
        parts.into_iter().next().unwrap_or_else(|| "''".to_owned())
    } else {
        format!("({})", parts.join(" + [char]10 + "))
    }
}

#[cfg(any(test, target_os = "windows"))]
fn powershell_message_box_script(title: &str, message: &str, kind: DialogKind) -> String {
    let t = powershell_string_expr(title);
    let m = powershell_string_expr(message);
    let icon = match kind {
        DialogKind::Warning => "Warning",
        DialogKind::Error => "Error",
    };
    format!(
        "Add-Type -AssemblyName System.Windows.Forms; \
         [System.Windows.Forms.MessageBox]::Show({m}, {t}, \
         [System.Windows.Forms.MessageBoxButtons]::OK, \
         [System.Windows.Forms.MessageBoxIcon]::{icon}) | Out-Null"
    )
}

#[cfg(any(test, target_os = "macos"))]
fn escape_applescript_string(text: &str) -> String {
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
fn applescript_alert_script(title: &str, message: &str, kind: DialogKind) -> String {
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

pub(crate) fn show_error_dialog(title: &str, message: &str) {
    if cfg!(test) {
        return;
    }
    show_dialog(title, message, DialogKind::Error);
}

fn show_notice(title: &str, message: &str) {
    if !cfg!(test) {
        show_dialog(title, message, DialogKind::Warning);
    }
    eprintln!("{title}: {message}");
}

fn show_dialog(title: &str, message: &str, kind: DialogKind) {
    #[cfg(target_os = "windows")]
    {
        let script = powershell_message_box_script(title, message, kind);
        let _ = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-STA",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &script,
            ])
            .status();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::ScriptStep;
    use clap::Parser;

    #[test]
    fn normalize_myth2_dir_accepts_parent_or_tags_subfolder() {
        let base = std::env::temp_dir().join(format!("mandrake-picker-{}", std::process::id()));
        let tags = base.join("tags");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&tags).unwrap();
        std::fs::write(tags.join("small install"), b"").unwrap();

        assert_eq!(normalize_myth2_dir(&base), base);
        assert_eq!(normalize_myth2_dir(&tags), base);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn native_dialogs_suppressed_in_tests_and_non_interactive_modes() {
        let interactive = Args::parse_from(["mandrake"]);
        assert!(!allows_native_dialogs(&interactive));
        assert!(allows_native_dialogs_for_args(&interactive));

        let mut headless = interactive.clone();
        headless.headless = true;
        assert!(!allows_native_dialogs_for_args(&headless));

        let mut screenshot = interactive.clone();
        screenshot.screenshot = Some(PathBuf::from("out.png"));
        assert!(!allows_native_dialogs_for_args(&screenshot));

        let mut scripted = interactive.clone();
        scripted.session_script = vec![ScriptStep::FailNextLoad];
        assert!(!allows_native_dialogs_for_args(&scripted));

        let mut rebuild = interactive;
        rebuild.rebuild_first = vec!["01 willow creek".to_owned()];
        assert!(!allows_native_dialogs_for_args(&rebuild));

        show_error_dialog("Failed to load level", "test error");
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
    fn powershell_escapes_quotes_newlines_and_special_chars() {
        assert_eq!(
            powershell_string_expr("it's $(not-eval) \\path"),
            "'it''s $(not-eval) \\path'"
        );
        assert_eq!(
            powershell_string_expr("line 1\r\nline '2'\0"),
            "('line 1' + [char]10 + 'line ''2''')"
        );

        let script = powershell_message_box_script(
            "Failed to load level",
            "can't open tag\nC:\\Myth II\\tags",
            DialogKind::Error,
        );
        assert!(script.contains("('can''t open tag' + [char]10 + 'C:\\Myth II\\tags')"));
        assert!(script.contains("'Failed to load level'"));
        assert!(script.contains("[System.Windows.Forms.MessageBoxIcon]::Error"));
    }
}
