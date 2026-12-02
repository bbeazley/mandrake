use std::path::{Path, PathBuf};
use std::process::Command;

pub fn pick_folder(prompt: &str, start_dir: Option<&Path>) -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }

    #[cfg(target_os = "windows")]
    {
        let escaped = prompt.replace('\'', "''");
        let init_dir = start_dir
            .filter(|p| p.is_dir())
            .map(|p| {
                let s = p.to_string_lossy().replace('\'', "''");
                format!("$d.SelectedPath = '{s}'; ")
            })
            .unwrap_or_default();
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
             $d.Description = '{escaped}'; \
             $d.UseDescriptionForTitle = $true; \
             {init_dir}\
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
        let _ = start_dir;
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
        let mut zenity = Command::new("zenity");
        zenity.args(["--file-selection", "--directory", "--title", prompt]);
        if let Some(dir) = start_dir.filter(|p| p.is_dir()) {
            let mut arg = dir.as_os_str().to_owned();
            arg.push("/");
            zenity.arg("--filename").arg(arg);
        }
        if let Ok(out) = zenity.output() {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return Some(PathBuf::from(s));
                }
            }
            return None;
        }
        let start = start_dir
            .filter(|p| p.is_dir())
            .map(Path::as_os_str)
            .unwrap_or_else(|| std::ffi::OsStr::new("."));
        if let Ok(out) = Command::new("kdialog")
            .arg("--getexistingdirectory")
            .arg(start)
            .args(["--title", prompt])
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
        None
    }
}

pub fn open_in_os(path: &Path) -> Result<(), String> {
    if cfg!(test) {
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .args(["/C", "start", ""])
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Cannot open {}: {e}", path.display()))
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Cannot open {}: {e}", path.display()))
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Cannot open {}: {e}", path.display()))
    }
}
