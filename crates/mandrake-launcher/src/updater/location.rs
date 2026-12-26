use std::fs::{self, OpenOptions};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

pub(super) const STAGE_DIR_PREFIX: &str = ".mandrake-update-stage-";
pub(super) const TEMP_FILE_PREFIX: &str = ".mandrake-update-";

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub(super) fn next_temp_seq() -> u64 {
    TEMP_SEQ.fetch_add(1, AtomicOrdering::Relaxed)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallLocation {
    pub install_root: PathBuf,
    pub launcher_exe: PathBuf,
    pub is_macos_bundle: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallOutcome {
    pub launcher_exe: PathBuf,
    pub is_macos_bundle: bool,
    pub updated_files: Vec<String>,
}

pub fn looks_like_dev_build(exe_path: &Path) -> bool {
    let components: Vec<String> = exe_path
        .components()
        .filter_map(|c| match c {
            Component::Normal(os) => Some(os.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();

    for (idx, comp) in components.iter().enumerate() {
        if comp == "target" {
            let next1 = components.get(idx + 1).map(String::as_str);
            let next2 = components.get(idx + 2).map(String::as_str);
            if matches!(next1, Some("debug" | "release" | "deps"))
                || matches!(next2, Some("debug" | "release" | "deps"))
            {
                return true;
            }
        }
    }

    for ancestor in exe_path.ancestors().skip(1) {
        if ancestor.file_name().is_some_and(|n| n == "target")
            && ancestor
                .parent()
                .is_some_and(|p| p.join("Cargo.toml").is_file())
        {
            return true;
        }
    }

    false
}

pub fn detect_install_location(
    current_exe: &Path,
    target_os: &str,
) -> Result<InstallLocation, String> {
    let exe_dir = current_exe.parent().ok_or_else(|| {
        format!(
            "Cannot determine install directory for executable `{}`.",
            current_exe.display()
        )
    })?;

    if target_os == "macos" {
        let macos_dir = exe_dir.file_name().and_then(|n| n.to_str());
        let contents_dir = exe_dir
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str());
        let app_bundle = exe_dir.parent().and_then(Path::parent);
        let app_name = app_bundle
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str());
        let bundle_parent = app_bundle.and_then(Path::parent);

        if macos_dir == Some("MacOS")
            && contents_dir == Some("Contents")
            && app_name.is_some_and(|n| n.to_ascii_lowercase().ends_with(".app"))
            && let Some(install_root) = bundle_parent
        {
            let install_root = install_root.to_path_buf();
            let launcher_exe = install_root
                .join("Mandrake.app")
                .join("Contents")
                .join("MacOS")
                .join("mandrake-launcher");
            return Ok(InstallLocation {
                install_root,
                launcher_exe,
                is_macos_bundle: true,
            });
        }
    }

    let launcher_name = if target_os == "windows" {
        "mandrake-launcher.exe"
    } else {
        "mandrake-launcher"
    };
    Ok(InstallLocation {
        install_root: exe_dir.to_path_buf(),
        launcher_exe: exe_dir.join(launcher_name),
        is_macos_bundle: false,
    })
}

pub fn check_install_writable(install_root: &Path) -> Result<(), String> {
    if !install_root.is_dir() {
        return Err(format!(
            "Install folder `{}` does not exist. Download the update manually from GitHub Releases.",
            install_root.display()
        ));
    }

    let pid = std::process::id();
    let seq = next_temp_seq();
    let check_path = install_root.join(format!("{TEMP_FILE_PREFIX}write-check.{pid}.{seq}.tmp"));

    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&check_path)
    {
        Ok(file) => {
            drop(file);
            let _ = fs::remove_file(&check_path);
            Ok(())
        }
        Err(err) => Err(format!(
            "Install folder `{}` is not writable ({err}). Move Mandrake to a user-writable folder or download the update manually from GitHub Releases.",
            install_root.display()
        )),
    }
}

pub fn check_can_self_update(
    current_exe: &Path,
    target_os: &str,
) -> Result<InstallLocation, String> {
    if looks_like_dev_build(current_exe) {
        return Err(
            "Self-update is disabled for Cargo development builds under target/. Download a release manually from GitHub Releases or rebuild from source."
                .to_owned(),
        );
    }

    let loc = detect_install_location(current_exe, target_os)?;
    if target_os == "macos" && !loc.is_macos_bundle {
        return Err(
            "Automatic updates on macOS require running from Mandrake.app. Download the latest release manually from GitHub Releases."
                .to_owned(),
        );
    }
    check_install_writable(&loc.install_root)?;
    Ok(loc)
}

pub fn check_can_self_update_current() -> Result<InstallLocation, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("Cannot locate running mandrake-launcher executable: {e}"))?;
    check_can_self_update(&exe, std::env::consts::OS)
}

pub(super) fn is_allowed_mandrake_tool_stem(stem: &str) -> bool {
    let Some(first) = stem.bytes().next() else {
        return false;
    };
    (first.is_ascii_lowercase() || first.is_ascii_digit())
        && stem
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

fn is_safe_template_stem(stem: &str) -> bool {
    !stem.is_empty()
        && !stem.starts_with('.')
        && !stem.contains("..")
        && stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

pub fn is_allowed_release_file(rel_name: &str) -> bool {
    if rel_name.is_empty()
        || rel_name.starts_with('.')
        || rel_name.contains('/')
        || rel_name.contains('\\')
    {
        return false;
    }
    if matches!(
        rel_name,
        "mandrake" | "mandrake.exe" | "mandrake.sh" | "README.txt" | "THIRD_PARTY_NOTICES.md"
    ) {
        return true;
    }
    if let Some(rest) = rel_name.strip_prefix("mandrake-") {
        let stem = rest.strip_suffix(".exe").unwrap_or(rest);
        if is_allowed_mandrake_tool_stem(stem) {
            return true;
        }
    }
    if let Some(stem) = rel_name
        .strip_suffix(".example.toml")
        .or_else(|| rel_name.strip_suffix(".original.toml"))
    {
        return is_safe_template_stem(stem);
    }
    if let Some(suffix) = rel_name.strip_prefix("LICENSE-") {
        return !suffix.is_empty()
            && !suffix.contains("..")
            && suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    }
    false
}

pub fn is_allowed_macos_bundle(name: &str) -> bool {
    if name == "Mandrake.app" {
        return true;
    }
    let Some(rest) = name.strip_prefix("Mandrake ") else {
        return false;
    };
    let Some(inner) = rest.strip_suffix(".app") else {
        return false;
    };
    !inner.is_empty()
        && !inner.starts_with(' ')
        && !inner.ends_with(' ')
        && !inner.contains("..")
        && inner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'-' | b'_'))
}

#[cfg(unix)]
pub(super) fn is_executable_release_file(name: &str) -> bool {
    if matches!(name, "mandrake" | "mandrake.sh") {
        return true;
    }
    name.strip_prefix("mandrake-")
        .is_some_and(is_allowed_mandrake_tool_stem)
}

pub fn cleanup_stale_backups_in(install_root: &Path) -> usize {
    let Ok(entries) = fs::read_dir(install_root) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };

        if let Some(base) = name.strip_suffix(".old") {
            if is_allowed_macos_bundle(base) && path.is_dir() {
                if fs::remove_dir_all(&path).is_ok() {
                    removed += 1;
                }
                continue;
            }
            if is_allowed_release_file(base) && path.is_file() {
                if fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
                continue;
            }
        }

        if name.starts_with(STAGE_DIR_PREFIX) && path.is_dir() {
            if fs::remove_dir_all(&path).is_ok() {
                removed += 1;
            }
        } else if name.starts_with(TEMP_FILE_PREFIX)
            && name.ends_with(".tmp")
            && path.is_file()
            && fs::remove_file(&path).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

pub fn cleanup_stale_backups_for_current_exe() {
    if cfg!(test) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if looks_like_dev_build(&exe) {
        return;
    }
    if let Ok(loc) = detect_install_location(&exe, std::env::consts::OS) {
        let _ = cleanup_stale_backups_in(&loc.install_root);
    }
}

pub fn forwarded_relaunch_args(raw_args: impl IntoIterator<Item = String>) -> Vec<String> {
    forwarded_relaunch_args_with_overrides(raw_args, true, true)
}

pub fn forwarded_relaunch_args_with_overrides(
    raw_args: impl IntoIterator<Item = String>,
    keep_theme: bool,
    keep_scale: bool,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut iter = raw_args.into_iter().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--config-dir" => {
                if let Some(val) = iter.next() {
                    out.push(arg);
                    out.push(val);
                }
            }
            "--theme" => {
                if let Some(val) = iter.next()
                    && keep_theme
                {
                    out.push(arg);
                    out.push(val);
                }
            }
            "--scale" => {
                if let Some(val) = iter.next()
                    && keep_scale
                {
                    out.push(arg);
                    out.push(val);
                }
            }
            "--capture-tabs" | "--report-crash" => {
                let _ = iter.next();
            }
            _ if arg.starts_with("--config-dir=") => {
                out.push(arg);
            }
            _ if arg.starts_with("--theme=") && keep_theme => {
                out.push(arg);
            }
            _ if arg.starts_with("--scale=") && keep_scale => {
                out.push(arg);
            }
            _ => {}
        }
    }
    out
}

pub fn relaunch_launcher(launcher_exe: &Path, is_macos_bundle: bool) -> Result<(), String> {
    relaunch_launcher_with_overrides(launcher_exe, is_macos_bundle, true, true)
}

pub fn relaunch_launcher_with_overrides(
    launcher_exe: &Path,
    is_macos_bundle: bool,
    keep_theme: bool,
    keep_scale: bool,
) -> Result<(), String> {
    if cfg!(test) {
        return Ok(());
    }
    let forwarded =
        forwarded_relaunch_args_with_overrides(std::env::args(), keep_theme, keep_scale);

    #[cfg(target_os = "macos")]
    if is_macos_bundle
        && forwarded.is_empty()
        && let Some(app_bundle) = launcher_exe
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
        && Command::new("open")
            .arg("-n")
            .arg(app_bundle)
            .spawn()
            .is_ok()
    {
        return Ok(());
    }
    #[cfg(not(target_os = "macos"))]
    let _ = is_macos_bundle;

    Command::new(launcher_exe)
        .args(&forwarded)
        .spawn()
        .map(|_| ())
        .map_err(|e| {
            format!(
                "Failed to restart launcher `{}`: {e}. Please launch Mandrake manually.",
                launcher_exe.display()
            )
        })
}
