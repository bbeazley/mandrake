use std::path::{Path, PathBuf};
use std::time::Duration;

mod files;
mod routes;
#[cfg(test)]
mod tests;

pub(crate) use files::json_string;
pub use files::{game_list, offered_plugin, plugin_checksum, tfl_list};
pub use routes::{
    answer_range, parse_plugin_route, plugin_download_reply, render_join_error_page,
    render_join_page,
};

pub(super) const PLUGIN_MISS_RESCAN: Duration = Duration::from_secs(2);
pub(super) const MAX_M3_BALANCE_BYTES: u64 = 1 << 20;
pub(super) const TFL_PRIVATE_GROUPS: [&str; 1] = ["RECO"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SiteConfig {
    pub web_root: Option<PathBuf>,
    pub game_dir: Option<PathBuf>,
    pub plugins_dir: Option<PathBuf>,
    pub downloads_dir: Option<PathBuf>,
    pub offered_plugins: Option<Vec<String>>,
    pub allow_downloads: Option<bool>,
    pub max_download_bytes: Option<u64>,
    pub tfl_dir: Option<PathBuf>,
    pub experimental_m3_maps: bool,
    pub serve_m3_maps: bool,
    pub m3_maps_dir: Option<PathBuf>,
    pub m3_assets_dir: Option<PathBuf>,
    pub myth3_data: Option<PathBuf>,
}

impl SiteConfig {
    pub fn allows_plugin_downloads(&self) -> bool {
        self.allow_downloads == Some(true)
            && (self.downloads_dir.is_some()
                || (self.experimental_m3_maps && self.m3_maps_dir.is_some()))
    }

    pub fn effective_max_download_bytes(&self) -> u64 {
        self.max_download_bytes
            .unwrap_or(mandrake_common::plugin_registry::DEFAULT_PLUGIN_MAX_DOWNLOAD_BYTES)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    File {
        head: Vec<u8>,
        path: PathBuf,
    },
    Bytes {
        head: Vec<u8>,
        body: Vec<u8>,
    },
    Part {
        head: Vec<u8>,
        path: PathBuf,
        start: u64,
        len: u64,
    },
}

impl Reply {
    pub fn status(&self) -> &str {
        let head = match self {
            Reply::File { head, .. } | Reply::Bytes { head, .. } | Reply::Part { head, .. } => head,
        };
        std::str::from_utf8(&head[9..12.min(head.len())]).unwrap_or("?")
    }
}

pub fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("json") => "application/json",
        Some("css") => "text/css; charset=utf-8",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("txt" | "md" | "toml") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
