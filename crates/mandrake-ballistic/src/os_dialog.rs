use std::path::{Path, PathBuf};

pub fn pick_folder(prompt: &str, start_dir: Option<&Path>) -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    mandrake_common::desktop::pick_folder(prompt, start_dir)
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
    mandrake_common::desktop::pick_open_file(prompt, start_dir, filter_name, ext)
}

pub fn pick_open_image_file(prompt: &str, start_dir: Option<&Path>) -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    mandrake_common::desktop::pick_open_image_file(prompt, start_dir)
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
    mandrake_common::desktop::pick_save_file(prompt, start_dir, default_name, filter_name, ext)
}
