use std::path::{Path, PathBuf};

pub fn pick_folder(prompt: &str, start_dir: Option<&Path>) -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    mandrake_common::desktop::pick_folder(prompt, start_dir)
}

pub fn open_in_os(path: &Path) -> Result<(), String> {
    if cfg!(test) {
        return Ok(());
    }
    mandrake_common::desktop::open_in_os(path)
}
