use std::path::{Path, PathBuf};

pub const DESKTOP_ENTRY_FILENAME: &str = "mandrake-url-handler.desktop";
pub const MANDRAKE_URI_SCHEME: &str = "mandrake";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UriRegistrationState {
    Registered,
    NotRegistered,
    ManualSetupRequired,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UriRegistrationStatus {
    pub state: UriRegistrationState,
    pub summary: String,
    pub detail: String,
}

pub fn linux_desktop_entry_path(
    xdg_data_home: Option<&Path>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    let base = xdg_data_home
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(|| {
            home.filter(|p| !p.as_os_str().is_empty())
                .map(|h| h.join(".local/share"))
        })?;
    Some(base.join("applications").join(DESKTOP_ENTRY_FILENAME))
}

fn current_linux_desktop_entry_path() -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    linux_desktop_entry_path(xdg.as_deref(), home.as_deref())
}

pub fn escape_desktop_exec_arg(exe_path: &Path) -> Result<String, String> {
    let raw = exe_path
        .to_str()
        .ok_or_else(|| "Mandrake executable path is not valid UTF-8".to_owned())?;
    if raw.is_empty() {
        return Err("Mandrake executable path is empty".to_owned());
    }
    if raw.chars().any(char::is_control) {
        return Err("Mandrake executable path contains control characters".to_owned());
    }
    let mut escaped = String::with_capacity(raw.len() + 4);
    for ch in raw.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '$' => escaped.push_str("\\$"),
            '`' => escaped.push_str("\\`"),
            '%' => escaped.push_str("%%"),
            _ => escaped.push(ch),
        }
    }
    Ok(format!("\"{escaped}\""))
}

pub fn render_linux_desktop_entry(exe_path: &Path) -> Result<String, String> {
    let quoted_exe = escape_desktop_exec_arg(exe_path)?;
    Ok(format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Mandrake (Myth II URL Handler)\n\
         Comment=Open mandrake:// multiplayer invite links\n\
         Exec={quoted_exe} --open-url %u\n\
         Terminal=false\n\
         NoDisplay=true\n\
         StartupNotify=true\n\
         MimeType=x-scheme-handler/{MANDRAKE_URI_SCHEME};\n"
    ))
}

pub fn format_windows_open_command(exe_path: &Path) -> Result<String, String> {
    let raw = exe_path
        .to_str()
        .ok_or_else(|| "Mandrake executable path is not valid UTF-8".to_owned())?;
    if raw.is_empty() {
        return Err("Mandrake executable path is empty".to_owned());
    }
    if raw.contains('"') || raw.chars().any(char::is_control) {
        return Err("Mandrake executable path contains unsafe characters".to_owned());
    }
    Ok(format!("\"{raw}\" --open-url \"%1\""))
}

pub fn render_macos_plist_url_types() -> &'static str {
    "<key>CFBundleURLTypes</key>\n\
<array>\n\
  <dict>\n\
    <key>CFBundleURLName</key>\n\
    <string>Mandrake Invite Link</string>\n\
    <key>CFBundleURLSchemes</key>\n\
    <array>\n\
      <string>mandrake</string>\n\
    </array>\n\
  </dict>\n\
</array>"
}

pub fn register_linux_uri_scheme_at(
    exe_path: &Path,
    desktop_path: &Path,
    run_xdg_mime: bool,
) -> Result<String, String> {
    let contents = render_linux_desktop_entry(exe_path)?;
    mandrake_common::desktop::write_replacing(desktop_path, contents.as_bytes())
        .map_err(|e| format!("Failed to write {}: {e}", desktop_path.display()))?;
    if run_xdg_mime {
        let mime_type = format!("x-scheme-handler/{MANDRAKE_URI_SCHEME}");
        let status = std::process::Command::new("xdg-mime")
            .args(["default", DESKTOP_ENTRY_FILENAME, &mime_type])
            .status()
            .map_err(|e| {
                format!(
                    "Wrote {}, but failed to run xdg-mime: {e}",
                    desktop_path.display()
                )
            })?;
        if !status.success() {
            return Err(format!(
                "Wrote {}, but xdg-mime exited with status {status}",
                desktop_path.display()
            ));
        }
        if let Some(parent) = desktop_path.parent() {
            let _ = std::process::Command::new("update-desktop-database")
                .arg(parent)
                .status();
        }
    }
    Ok(format!(
        "Registered mandrake:// handler at {}",
        desktop_path.display()
    ))
}

pub fn inspect_linux_registration_at(
    desktop_path: &Path,
    query_xdg_mime: bool,
) -> UriRegistrationStatus {
    let has_file = desktop_path.is_file();
    let mime_default = if query_xdg_mime {
        let mime_type = format!("x-scheme-handler/{MANDRAKE_URI_SCHEME}");
        std::process::Command::new("xdg-mime")
            .args(["query", "default", &mime_type])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    } else {
        None
    };

    if has_file && (!query_xdg_mime || mime_default.as_deref() == Some(DESKTOP_ENTRY_FILENAME)) {
        return UriRegistrationStatus {
            state: UriRegistrationState::Registered,
            summary: "Registered".to_owned(),
            detail: desktop_path.display().to_string(),
        };
    }
    if has_file {
        let current = mime_default.unwrap_or_else(|| "none".to_owned());
        return UriRegistrationStatus {
            state: UriRegistrationState::NotRegistered,
            summary: format!("Desktop entry exists, default handler is {current}"),
            detail: desktop_path.display().to_string(),
        };
    }
    UriRegistrationStatus {
        state: UriRegistrationState::NotRegistered,
        summary: "Not registered".to_owned(),
        detail: desktop_path.display().to_string(),
    }
}

pub fn macos_bundle_info_plist(exe_path: &Path) -> Option<PathBuf> {
    let macos_dir = exe_path.parent()?;
    if macos_dir.file_name().and_then(|s| s.to_str()) != Some("MacOS") {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name().and_then(|s| s.to_str()) != Some("Contents") {
        return None;
    }
    let app_dir = contents_dir.parent()?;
    if app_dir
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    {
        return Some(contents_dir.join("Info.plist"));
    }
    None
}

pub fn inspect_macos_plist_text(plist_text: &str) -> bool {
    plist_text.contains("CFBundleURLTypes")
        && plist_text.contains("CFBundleURLSchemes")
        && plist_text.contains("<string>mandrake</string>")
}

pub fn inspect_mandrake_uri_scheme(mandrake_bin: &Path) -> UriRegistrationStatus {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = mandrake_bin;
        let Some(desktop_path) = current_linux_desktop_entry_path() else {
            return UriRegistrationStatus {
                state: UriRegistrationState::NotRegistered,
                summary: "Unavailable (HOME / XDG_DATA_HOME unset)".to_owned(),
                detail: String::new(),
            };
        };
        inspect_linux_registration_at(&desktop_path, true)
    }

    #[cfg(target_os = "windows")]
    {
        let _ = mandrake_bin;
        inspect_windows_registration()
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(plist) = macos_bundle_info_plist(mandrake_bin) {
            if let Ok(text) = std::fs::read_to_string(&plist)
                && inspect_macos_plist_text(&text)
            {
                return UriRegistrationStatus {
                    state: UriRegistrationState::Registered,
                    summary: "Registered in app bundle Info.plist".to_owned(),
                    detail: plist.display().to_string(),
                };
            }
            return UriRegistrationStatus {
                state: UriRegistrationState::ManualSetupRequired,
                summary: "Missing CFBundleURLTypes in bundle Info.plist".to_owned(),
                detail: plist.display().to_string(),
            };
        }
        UriRegistrationStatus {
            state: UriRegistrationState::ManualSetupRequired,
            summary: "Requires an .app bundle Info.plist with CFBundleURLTypes".to_owned(),
            detail: mandrake_bin.display().to_string(),
        }
    }
}

pub fn register_mandrake_uri_scheme(mandrake_bin: &Path) -> Result<String, String> {
    if cfg!(test) {
        return Ok("Registered mandrake:// (test mode)".to_owned());
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let desktop_path = current_linux_desktop_entry_path().ok_or_else(|| {
            "Cannot locate ~/.local/share/applications (both XDG_DATA_HOME and HOME are unset)"
                .to_owned()
        })?;
        register_linux_uri_scheme_at(mandrake_bin, &desktop_path, true)
    }

    #[cfg(target_os = "windows")]
    {
        register_windows_uri_scheme(mandrake_bin)
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(plist) = macos_bundle_info_plist(mandrake_bin)
            && let Ok(text) = std::fs::read_to_string(&plist)
            && inspect_macos_plist_text(&text)
        {
            let _ = std::process::Command::new("/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister")
                .args(["-f"])
                .arg(plist.parent().and_then(|p| p.parent()).unwrap_or(mandrake_bin))
                .status();
            return Ok(format!("Refreshed LaunchServices for {}", plist.display()));
        }
        Err(format!(
            "macOS registers URL schemes via the .app bundle's Info.plist. Add the CFBundleURLTypes entry below to Info.plist:\n{}",
            render_macos_plist_url_types()
        ))
    }
}

#[cfg(target_os = "windows")]
fn register_windows_uri_scheme(exe_path: &Path) -> Result<String, String> {
    let command = format_windows_open_command(exe_path)?;
    let root_key = format!("HKCU\\Software\\Classes\\{MANDRAKE_URI_SCHEME}");
    let cmd_key = format!("{root_key}\\shell\\open\\command");
    let run_reg = |args: &[&str]| -> Result<(), String> {
        let out = std::process::Command::new("reg.exe")
            .args(args)
            .output()
            .map_err(|e| format!("Failed to launch reg.exe: {e}"))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err(format!(
                "reg.exe failed ({}): {}",
                out.status,
                stderr.trim()
            ));
        }
        Ok(())
    };
    run_reg(&[
        "add",
        &root_key,
        "/ve",
        "/t",
        "REG_SZ",
        "/d",
        "URL:Mandrake Protocol",
        "/f",
    ])?;
    run_reg(&[
        "add",
        &root_key,
        "/v",
        "URL Protocol",
        "/t",
        "REG_SZ",
        "/d",
        "",
        "/f",
    ])?;
    run_reg(&["add", &cmd_key, "/ve", "/t", "REG_SZ", "/d", &command, "/f"])?;
    Ok(format!(
        "Registered {root_key} for per-user mandrake:// links"
    ))
}

#[cfg(target_os = "windows")]
fn inspect_windows_registration() -> UriRegistrationStatus {
    let cmd_key = format!("HKCU\\Software\\Classes\\{MANDRAKE_URI_SCHEME}\\shell\\open\\command");
    let out = std::process::Command::new("reg.exe")
        .args(["query", &cmd_key, "/ve"])
        .output();
    match out {
        Ok(o) if o.status.success() => {
            let stdout = String::from_utf8_lossy(&o.stdout);
            let registered = stdout.contains("--open-url");
            UriRegistrationStatus {
                state: if registered {
                    UriRegistrationState::Registered
                } else {
                    UriRegistrationState::NotRegistered
                },
                summary: if registered {
                    "Registered in HKCU\\Software\\Classes\\mandrake".to_owned()
                } else {
                    "Registry key present without --open-url".to_owned()
                },
                detail: cmd_key,
            }
        }
        _ => UriRegistrationStatus {
            state: UriRegistrationState::NotRegistered,
            summary: "Not registered".to_owned(),
            detail: cmd_key,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_entry_formatting_and_escaping_handles_spaces_quotes_and_special_chars() {
        let path = Path::new("/opt/Mandrake \"Beta\"/$HOME/mandrake%20bin");
        let entry = render_linux_desktop_entry(path).unwrap();
        assert!(entry.contains("[Desktop Entry]\n"));
        assert!(entry.contains("MimeType=x-scheme-handler/mandrake;\n"));
        assert!(entry.contains(
            "Exec=\"/opt/Mandrake \\\"Beta\\\"/\\$HOME/mandrake%%20bin\" --open-url %u\n"
        ));

        assert!(render_linux_desktop_entry(Path::new("/bad\npath/mandrake")).is_err());
        assert!(render_linux_desktop_entry(Path::new("")).is_err());
    }

    #[test]
    fn linux_registration_writes_desktop_file_atomically_and_inspects_status() {
        let dir = std::env::temp_dir().join(format!("mandrake-uri-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let desktop = linux_desktop_entry_path(Some(&dir), None).unwrap();
        assert_eq!(
            desktop,
            dir.join("applications").join(DESKTOP_ENTRY_FILENAME)
        );
        assert_eq!(
            inspect_linux_registration_at(&desktop, false).state,
            UriRegistrationState::NotRegistered
        );

        let exe = Path::new("/usr/local/bin/mandrake");
        register_linux_uri_scheme_at(exe, &desktop, false).unwrap();
        let written = std::fs::read_to_string(&desktop).unwrap();
        assert!(written.contains("Exec=\"/usr/local/bin/mandrake\" --open-url %u"));
        assert_eq!(
            inspect_linux_registration_at(&desktop, false).state,
            UriRegistrationState::Registered
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn windows_command_quoting_and_macos_plist_helpers_work() {
        let cmd = format_windows_open_command(Path::new(r"C:\Program Files\Mandrake\mandrake.exe"))
            .unwrap();
        assert_eq!(
            cmd,
            r#""C:\Program Files\Mandrake\mandrake.exe" --open-url "%1""#
        );
        assert!(format_windows_open_command(Path::new("C:\\bad\"path\\m.exe")).is_err());
        assert!(format_windows_open_command(Path::new("C:\\bad\npath\\m.exe")).is_err());

        let plist = Path::new("/Applications/Mandrake.app/Contents/MacOS/mandrake");
        assert_eq!(
            macos_bundle_info_plist(plist),
            Some(PathBuf::from(
                "/Applications/Mandrake.app/Contents/Info.plist"
            ))
        );
        assert_eq!(
            macos_bundle_info_plist(Path::new("/usr/local/bin/mandrake")),
            None
        );

        let snippet = render_macos_plist_url_types();
        assert!(inspect_macos_plist_text(snippet));
        assert!(!inspect_macos_plist_text("<key>CFBundleName</key>"));
    }
}
