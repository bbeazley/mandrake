use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::{
    MAX_M3_BALANCE_BYTES, PLUGIN_MISS_RESCAN, Reply, SiteConfig, TFL_PRIVATE_GROUPS, content_type,
};
use crate::http::percent_decode;

pub(super) fn segment(s: &str) -> Option<String> {
    let s = percent_decode(s)?;
    let ok = !s.is_empty()
        && !s.starts_with('.')
        && !s.contains(['/', '\\', '\0'])
        && !s.chars().any(char::is_control);
    ok.then_some(s)
}

pub(super) fn version(meta: &fs::Metadata) -> String {
    let t = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    format!("{t}-{}", meta.len())
}

pub(super) fn head(status: &str, kind: &str, len: u64, cache: &str, etag: Option<&str>) -> Vec<u8> {
    head_with(status, kind, len, cache, etag, "")
}

pub(super) fn head_with(
    status: &str,
    kind: &str,
    len: u64,
    cache: &str,
    etag: Option<&str>,
    extra: &str,
) -> Vec<u8> {
    let etag = etag
        .map(|e| format!("ETag: \"{e}\"\r\n"))
        .unwrap_or_default();
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {len}\r\nCache-Control: {cache}\r\n{etag}{extra}X-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n"
    )
    .into_bytes()
}

const CODINGS: [(&str, &str); 2] = [("br", "br"), ("gz", "gzip")];

fn accepts(accept_encoding: &str, coding: &str) -> bool {
    let mut named = None;
    let mut star = None;
    for item in accept_encoding.split(',') {
        let mut params = item.split(';');
        let name = params.next().unwrap_or("").trim();
        let q = params
            .filter_map(|p| p.trim().strip_prefix("q=").or(p.trim().strip_prefix("Q=")))
            .find_map(|q| q.trim().parse::<f32>().ok())
            .unwrap_or(1.0);
        if name.eq_ignore_ascii_case(coding) {
            named = Some(q > 0.0);
        } else if name == "*" {
            star = Some(q > 0.0);
        }
    }
    named.or(star).unwrap_or(false)
}

fn compressed(
    path: &Path,
    meta: &fs::Metadata,
    accept_encoding: Option<&str>,
) -> (Option<(PathBuf, &'static str, fs::Metadata)>, bool) {
    let mut any = false;
    for (suffix, coding) in CODINGS {
        let mut name = path.as_os_str().to_owned();
        name.push(".");
        name.push(suffix);
        let copy = PathBuf::from(name);
        let Ok(m) = fs::metadata(&copy) else {
            continue;
        };
        if !m.is_file() || m.modified().ok() < meta.modified().ok() {
            continue;
        }
        any = true;
        if accept_encoding.is_some_and(|a| accepts(a, coding)) {
            return (Some((copy, coding, m)), true);
        }
    }
    (None, any)
}

pub(super) fn not_found() -> Reply {
    Reply::Bytes {
        head: head("404 Not Found", "text/plain", 10, "no-store", None),
        body: b"not found\n".to_vec(),
    }
}

pub(super) fn file(
    dir: &Path,
    name: &str,
    cache: &str,
    if_none_match: Option<&str>,
    accept_encoding: Option<&str>,
    allow_compressed: bool,
) -> Reply {
    let path = dir.join(name);
    let Ok(meta) = fs::metadata(&path) else {
        return not_found();
    };
    if !meta.is_file() {
        return not_found();
    }
    let kind = content_type(&path);
    let (copy, varies) = if allow_compressed {
        compressed(&path, &meta, accept_encoding)
    } else {
        (None, false)
    };
    let vary = if varies {
        "Vary: Accept-Encoding\r\n"
    } else {
        ""
    };
    let (send, v, extra) = match copy {
        Some((copy, coding, m)) => (
            copy,
            format!("{}-{coding}", version(&m)),
            format!("Content-Encoding: {coding}\r\n{vary}"),
        ),
        None => (path, version(&meta), vary.to_string()),
    };
    if if_none_match.is_some_and(|m| m.split(',').any(|t| t.trim().trim_matches('"') == v)) {
        return Reply::Bytes {
            head: format!(
                "HTTP/1.1 304 Not Modified\r\nCache-Control: {cache}\r\nETag: \"{v}\"\r\n{vary}Connection: close\r\n\r\n"
            )
            .into_bytes(),
            body: Vec::new(),
        };
    }
    let len = fs::metadata(&send).map_or(0, |m| m.len());
    Reply::File {
        head: head_with("200 OK", kind, len, cache, Some(&v), &extra),
        path: send,
    }
}

fn files_of(dir: &Path) -> io::Result<Vec<(String, fs::Metadata)>> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir)? {
        let Ok(e) = e else {
            continue;
        };
        let Ok(name) = e.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let Ok(meta) = fs::metadata(e.path()) else {
            continue;
        };
        if meta.is_file() {
            out.push((name, meta));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

pub(crate) fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn push_list_rows(rows: &mut Vec<String>, prefix: &str, dir: &Path) {
    for (name, meta) in files_of(dir).unwrap_or_default() {
        rows.push(format!(
            "{{\"path\":{},\"size\":{},\"version\":{}}}",
            json_string(&format!("{prefix}/{name}")),
            meta.len(),
            json_string(&version(&meta))
        ));
    }
}

pub(super) fn is_served_m3_map_file(name: &str) -> bool {
    mandrake_m3_in_m2::is_balance_overlay_filename(name)
        || Path::new(name)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("tag"))
}

pub fn game_list(config: &SiteConfig) -> String {
    let mut rows = Vec::new();
    if let Some(g) = &config.game_dir {
        push_list_rows(&mut rows, "tags", &g.join("tags"));
    }
    if let Some(p) = &config.plugins_dir {
        push_list_rows(&mut rows, "plugins", p);
    }
    if config.experimental_m3_maps
        && config.serve_m3_maps
        && let Some(dir) = &config.m3_maps_dir
    {
        for (name, meta) in files_of(dir).unwrap_or_default() {
            if is_served_m3_map_file(&name) {
                rows.push(format!(
                    "{{\"path\":{},\"size\":{},\"version\":{}}}",
                    json_string(&format!("m3_maps/{name}")),
                    meta.len(),
                    json_string(&version(&meta))
                ));
            }
        }
    }
    format!("[{}]\n", rows.join(","))
}

pub(super) fn is_valid_tfl_plugin(path: &Path) -> bool {
    let has_gor_ext = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gor"));
    if !has_gor_ext {
        return false;
    }
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let Ok(Some((header, file_len))) = mandrake_tag::tfl::gor::read_gor_header(&mut f) else {
        return false;
    };
    if !header.is_valid_external_plugin(file_len) {
        return false;
    }
    let Ok(Some((header, tags))) = mandrake_tag::tfl::gor::read_gor_directory(&mut f) else {
        return false;
    };
    header.holds_its_data(&tags)
}

pub fn tfl_list(config: &SiteConfig) -> String {
    let mut rows = Vec::new();
    if let Some(t) = &config.tfl_dir {
        let tags = t.join("tags");
        push_list_rows(&mut rows, "tags", &tags);
        let plugins_dir = tags.join("plugins");
        for (name, meta) in files_of(&plugins_dir).unwrap_or_default() {
            if is_valid_tfl_plugin(&plugins_dir.join(&name)) {
                rows.push(format!(
                    "{{\"path\":{},\"size\":{},\"version\":{}}}",
                    json_string(&format!("tags/plugins/{name}")),
                    meta.len(),
                    json_string(&version(&meta))
                ));
            }
        }
        let mut groups: Vec<String> = fs::read_dir(tags.join("Local"))
            .map(|d| {
                d.filter_map(|e| e.ok())
                    .filter(|e| e.path().is_dir())
                    .filter_map(|e| e.file_name().into_string().ok())
                    .filter(|g| !g.starts_with('.') && !TFL_PRIVATE_GROUPS.contains(&g.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        groups.sort();
        for g in groups {
            push_list_rows(
                &mut rows,
                &format!("tags/Local/{g}"),
                &tags.join("Local").join(&g),
            );
        }
    }
    format!("[{}]\n", rows.join(","))
}

pub fn plugin_checksum(path: &Path) -> Option<u32> {
    use mandrake_common::plugin_registry::{
        is_protected_stock_archive_name, is_safe_plugin_filename,
    };
    use std::io::Read;
    if mandrake_m3_in_m2::is_non_redistributable_m3_archive(path) {
        return None;
    }
    let file_name = path.file_name().and_then(|s| s.to_str())?;
    if !is_safe_plugin_filename(file_name) || is_protected_stock_archive_name(file_name) {
        return None;
    }
    let mut b = [0u8; mandrake_tag::header::SBMonoHeader::SIZE];
    fs::File::open(path).ok()?.read_exact(&mut b).ok()?;
    let h = mandrake_tag::header::SBMonoHeader::read(&mut &b[..]).ok()?;
    if is_protected_stock_archive_name(&h.name_as_str()) {
        return None;
    }
    let signed = h.signature == mandrake_tag::header::SBMonoHeader::SIG_DNG2
        || h.signature == mandrake_tag::header::SBMonoHeader::SIG_MTH2;
    let checksum = u32::from_be_bytes(h.checksum);
    (signed
        && h.r#type == mandrake_tag::tag_files::TYPE_PLUGIN
        && checksum != 0
        && checksum != u32::MAX)
        .then_some(checksum)
}

#[derive(Clone)]
struct CachedFile {
    modified: Option<SystemTime>,
    size: u64,
    checksum: Option<u32>,
}

struct DirCache {
    dir_modified: Option<SystemTime>,
    last_scan: Instant,
    files: BTreeMap<String, CachedFile>,
    by_checksum: HashMap<u32, Vec<String>>,
}

impl DirCache {
    fn find(&self, offered: Option<&[String]>, checksum: u32) -> Option<(&str, &CachedFile)> {
        let names = self.by_checksum.get(&checksum)?;
        let name = names
            .iter()
            .find(|n| offered.is_none_or(|o| o.iter().any(|x| x == *n)))?;
        self.files.get(name).map(|f| (name.as_str(), f))
    }

    fn scan(dir: &Path, prev: Option<&DirCache>) -> Option<DirCache> {
        let dir_modified = fs::metadata(dir).ok().and_then(|m| m.modified().ok());
        let listed = files_of(dir).ok()?;
        let mut files = BTreeMap::new();
        let mut by_checksum: HashMap<u32, Vec<String>> = HashMap::new();
        for (name, meta) in listed {
            let modified = meta.modified().ok();
            let size = meta.len();
            let checksum = prev
                .and_then(|p| p.files.get(&name))
                .filter(|c| c.modified == modified && c.size == size)
                .map_or_else(|| plugin_checksum(&dir.join(&name)), |c| c.checksum);
            if let Some(c) = checksum {
                by_checksum.entry(c).or_default().push(name.clone());
            }
            files.insert(
                name,
                CachedFile {
                    modified,
                    size,
                    checksum,
                },
            );
        }
        Some(DirCache {
            dir_modified,
            last_scan: Instant::now(),
            files,
            by_checksum,
        })
    }
}

fn plugin_cache() -> &'static Mutex<HashMap<PathBuf, DirCache>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, DirCache>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn offered_plugin(config: &SiteConfig, checksum: u32) -> Option<PathBuf> {
    if !config.allows_plugin_downloads() || checksum == 0 || checksum == u32::MAX {
        return None;
    }
    let max_bytes = config.effective_max_download_bytes();
    if let Some(path) = offered_standard_plugin(config, checksum)
        && fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= max_bytes)
    {
        return Some(path);
    }
    if config.experimental_m3_maps
        && let Some(path) = offered_m3_plugin(config, checksum)
        && fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= max_bytes)
    {
        return Some(path);
    }
    None
}

fn offered_standard_plugin(config: &SiteConfig, checksum: u32) -> Option<PathBuf> {
    let dir = config.downloads_dir.as_ref()?;
    let offered = config.offered_plugins.as_deref();
    let hit = {
        let cache = plugin_cache().lock().unwrap_or_else(|e| e.into_inner());
        cache.get(dir).map(|entry| {
            let found = entry
                .find(offered, checksum)
                .map(|(name, file)| (dir.join(name), file.modified, file.size));
            (found, entry.dir_modified, entry.last_scan)
        })
    };
    if let Some((Some((path, modified, size)), _, _)) = &hit
        && let Ok(meta) = fs::metadata(path)
        && meta.is_file()
        && meta.modified().ok() == *modified
        && meta.len() == *size
    {
        return Some(path.clone());
    }
    if let Some((None, cached_mtime, last_scan)) = hit {
        let now_mtime = fs::metadata(dir).ok().and_then(|m| m.modified().ok());
        if now_mtime == cached_mtime && last_scan.elapsed() < PLUGIN_MISS_RESCAN {
            return None;
        }
    }
    let mut cache = plugin_cache().lock().unwrap_or_else(|e| e.into_inner());
    let scanned = DirCache::scan(dir, cache.get(dir));
    match scanned {
        Some(entry) => {
            let found = entry
                .find(offered, checksum)
                .map(|(name, _)| dir.join(name));
            cache.insert(dir.clone(), entry);
            found
        }
        None => {
            cache.remove(dir);
            None
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct M3CacheKey {
    m3_assets_dir: Option<PathBuf>,
    m3_maps_dir: Option<PathBuf>,
    myth3_data: Option<PathBuf>,
    downloads_dir: Option<PathBuf>,
}

impl M3CacheKey {
    pub(super) fn from_config(config: &SiteConfig) -> Self {
        Self {
            m3_assets_dir: config.m3_assets_dir.clone(),
            m3_maps_dir: config.m3_maps_dir.clone(),
            myth3_data: config.myth3_data.clone(),
            downloads_dir: config.downloads_dir.clone(),
        }
    }

    fn is_empty(&self) -> bool {
        self.m3_assets_dir.is_none()
            && self.m3_maps_dir.is_none()
            && self.myth3_data.is_none()
            && self.downloads_dir.is_none()
    }
}

#[derive(Clone)]
struct CachedM3Plugin {
    path: PathBuf,
    file_name: String,
    modified: Option<SystemTime>,
    size: u64,
}

pub(super) struct M3DirCache {
    dir_mtimes: Vec<Option<SystemTime>>,
    pub(super) last_scan: Instant,
    pub(super) scan_gen: u64,
    by_checksum: HashMap<u32, Vec<CachedM3Plugin>>,
}

fn dir_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

fn same_dir(a: Option<&Path>, b: &Path) -> bool {
    let Some(a) = a else {
        return false;
    };
    if a == b {
        return true;
    }
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(ca), Ok(cb)) if ca == cb)
}

fn m3_dir_mtimes(key: &M3CacheKey) -> Vec<Option<SystemTime>> {
    let mut out = Vec::new();
    if let Some(dir) = &key.m3_maps_dir {
        out.push(dir_mtime(dir));
    }
    if let Some(dir) = &key.downloads_dir
        && !same_dir(key.m3_maps_dir.as_deref(), dir)
    {
        out.push(dir_mtime(dir));
    }
    if let Some(dir) = &key.m3_assets_dir {
        out.push(dir_mtime(dir));
        out.push(dir_mtime(&dir.join("tags")));
        out.push(dir_mtime(&dir.join("plugins")));
    }
    if let Some(dir) = &key.myth3_data {
        out.push(dir_mtime(dir));
        out.push(dir_mtime(&dir.join("tags")));
        out.push(dir_mtime(&dir.join("plugins")));
    }
    out
}

fn is_excluded_m3_plugin_filename(name: &str) -> bool {
    name.eq_ignore_ascii_case(mandrake_tag::m3::M3_PATCH_ARCHIVE)
        || name.eq_ignore_ascii_case(mandrake_tag::m3::M3_BALLISTIC_PLUGIN)
        || name.eq_ignore_ascii_case(mandrake_m3_in_m2::COMPACT_BASE_ARCHIVE_NAME)
}

fn read_m3_monolith_header(path: &Path) -> Option<mandrake_tag::SBMonoHeader> {
    let mut file = fs::File::open(path).ok()?;
    let header = mandrake_tag::SBMonoHeader::read(&mut file).ok()?;
    (header.signature == mandrake_tag::SBMonoHeader::SIG_DNG2
        || header.signature == mandrake_tag::SBMonoHeader::SIG_MTH2)
        .then_some(header)
}

pub(super) fn read_bounded_balance_overlay(
    path: &Path,
) -> Option<mandrake_m3_in_m2::M3BalanceOverlay> {
    use std::io::Read;
    let file = fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_M3_BALANCE_BYTES {
        return None;
    }
    let mut buf = Vec::new();
    file.take(MAX_M3_BALANCE_BYTES + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > MAX_M3_BALANCE_BYTES {
        return None;
    }
    let text = String::from_utf8(buf).ok()?;
    mandrake_m3_in_m2::M3BalanceOverlay::from_toml(&text).ok()
}

fn scan_m3_plugin_file(
    path: &Path,
    file_name: &str,
    expected_len: Option<u64>,
) -> Option<mandrake_m3_in_m2::M3PluginFile> {
    if is_excluded_m3_plugin_filename(file_name) {
        return None;
    }
    let header = read_m3_monolith_header(path)?;
    if header.r#type != mandrake_tag::tag_files::TYPE_PLUGIN {
        return None;
    }
    if let Some(len) = expected_len
        && u64::from(header.size) != len
    {
        return None;
    }
    let vfs = mandrake_common::game_vfs();
    let archive = mandrake_tag::TagArchive::open_lazy(vfs, &path.to_string_lossy()).ok()?;
    let (manifest, manifest_valid) = match mandrake_m3_in_m2::M3M2Manifest::from_archive(&archive) {
        Ok(m) => (m, true),
        Err(_) => (None, false),
    };
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(file_name)
        .to_owned();
    let display_name = manifest
        .as_ref()
        .and_then(|m| m.name.clone())
        .unwrap_or_else(|| {
            let hdr_name = header.name_as_str();
            if hdr_name.trim().is_empty() {
                stem.clone()
            } else {
                hdr_name.trim().to_owned()
            }
        });
    let requires_m3_base = manifest.as_ref().is_none_or(|m| m.requires_m3_base);
    let redistributable = manifest_valid && manifest.as_ref().is_none_or(|m| m.redistributable);
    Some(mandrake_m3_in_m2::M3PluginFile {
        path: path.to_path_buf(),
        file_name: file_name.to_owned(),
        stem,
        display_name,
        header_checksum: u32::from_be_bytes(header.checksum),
        manifest,
        requires_m3_base,
        redistributable,
    })
}

fn record_cached_m3_entry(
    by_checksum: &mut HashMap<u32, Vec<CachedM3Plugin>>,
    checksum: u32,
    path: &Path,
) {
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    if !meta.is_file() {
        return;
    }
    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    record_cached_m3_entry_with_meta(
        by_checksum,
        checksum,
        path.to_path_buf(),
        file_name.to_owned(),
        &meta,
    );
}

fn record_cached_m3_entry_with_meta(
    by_checksum: &mut HashMap<u32, Vec<CachedM3Plugin>>,
    checksum: u32,
    path: PathBuf,
    file_name: String,
    meta: &fs::Metadata,
) {
    let entries = by_checksum.entry(checksum).or_default();
    if entries.iter().any(|e| e.path == path) {
        return;
    }
    entries.push(CachedM3Plugin {
        path,
        file_name,
        modified: meta.modified().ok(),
        size: meta.len(),
    });
}

fn is_valid_cached_m3_hit(cached: &CachedM3Plugin) -> bool {
    let Ok(meta) = fs::metadata(&cached.path) else {
        return false;
    };
    meta.is_file()
        && meta.modified().ok() == cached.modified
        && meta.len() == cached.size
        && (!mandrake_m3_in_m2::is_balance_overlay_filename(&cached.file_name)
            || meta.len() <= MAX_M3_BALANCE_BYTES)
}

impl M3DirCache {
    fn find(&self, offered: Option<&[String]>, checksum: u32) -> Option<&CachedM3Plugin> {
        let entries = self.by_checksum.get(&checksum)?;
        entries
            .iter()
            .find(|entry| offered.is_none_or(|list| list.iter().any(|x| x == &entry.file_name)))
    }

    fn scan(key: &M3CacheKey, scan_gen: u64) -> Self {
        let dir_mtimes = m3_dir_mtimes(key);
        let mut sources = mandrake_m3_in_m2::discover_m3_assets_with_dirs(
            key.m3_assets_dir.as_deref(),
            None,
            key.myth3_data.as_deref(),
        );

        if let Some(maps_dir) = &key.m3_maps_dir {
            if sources.base.is_none() {
                let compact = maps_dir.join(mandrake_m3_in_m2::COMPACT_BASE_ARCHIVE_NAME);
                if read_m3_monolith_header(&compact).is_some() {
                    sources.base =
                        Some(mandrake_m3_in_m2::M3BaseSource::CompactImport { path: compact });
                }
            }
            let mut maps_plugins = Vec::new();
            let mut seen_names = HashSet::new();
            for (name, _) in files_of(maps_dir).unwrap_or_default() {
                let path = maps_dir.join(&name);
                if mandrake_m3_in_m2::is_balance_overlay_filename(&name) {
                    if let Some(overlay) = read_bounded_balance_overlay(&path) {
                        let stem_len = name
                            .len()
                            .saturating_sub(mandrake_m3_in_m2::M3_BALANCE_EXT.len());
                        let stem = name[..stem_len].to_owned();
                        sources.balances.push(mandrake_m3_in_m2::M3BalanceFile {
                            path,
                            file_name: name,
                            stem,
                            overlay,
                        });
                    }
                    continue;
                }
                if !Path::new(&name)
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("tag"))
                {
                    continue;
                }
                if let Some(plugin) = scan_m3_plugin_file(&path, &name, None)
                    && seen_names.insert(plugin.file_name.to_ascii_lowercase())
                {
                    maps_plugins.push(plugin);
                }
            }
            for plugin in sources.plugins.drain(..) {
                if seen_names.insert(plugin.file_name.to_ascii_lowercase()) {
                    maps_plugins.push(plugin);
                }
            }
            maps_plugins.sort_by(|a, b| {
                a.file_name
                    .to_ascii_lowercase()
                    .cmp(&b.file_name.to_ascii_lowercase())
                    .then_with(|| a.file_name.cmp(&b.file_name))
                    .then_with(|| a.path.cmp(&b.path))
            });
            sources.plugins = maps_plugins;
            sources.balances.sort_by(|a, b| {
                a.file_name
                    .to_ascii_lowercase()
                    .cmp(&b.file_name.to_ascii_lowercase())
                    .then_with(|| a.file_name.cmp(&b.file_name))
                    .then_with(|| a.path.cmp(&b.path))
            });
        }

        let catalog = mandrake_m3_in_m2::M3MapsetCatalog::build(sources).ok();
        let mut by_checksum: HashMap<u32, Vec<CachedM3Plugin>> = HashMap::new();

        if let Some(cat) = &catalog {
            let non_redist_paths: HashSet<&Path> = cat
                .sources
                .plugins
                .iter()
                .filter(|p| !p.redistributable)
                .map(|p| p.path.as_path())
                .collect();
            for entry in &cat.mapsets {
                let path = match entry.plugin.kind {
                    mandrake_m3_in_m2::VirtualPluginKind::Balance => entry.balance_path.as_deref(),
                    mandrake_m3_in_m2::VirtualPluginKind::Plugin
                    | mandrake_m3_in_m2::VirtualPluginKind::Pack => {
                        if entry.manifest.as_ref().is_some_and(|m| !m.redistributable) {
                            None
                        } else {
                            entry
                                .plugin_path
                                .as_deref()
                                .filter(|p| !non_redist_paths.contains(*p))
                                .filter(|p| {
                                    !mandrake_m3_in_m2::is_non_redistributable_m3_archive(p)
                                })
                        }
                    }
                    mandrake_m3_in_m2::VirtualPluginKind::Base => None,
                };
                if let Some(path) = path {
                    record_cached_m3_entry(&mut by_checksum, entry.plugin.checksum, path);
                }
            }
        }

        if let Some(dl_dir) = &key.downloads_dir
            && !same_dir(key.m3_maps_dir.as_deref(), dl_dir)
            && let Ok(listed) = files_of(dl_dir)
        {
            let base_source = catalog.as_ref().and_then(|c| c.sources.base.as_ref());
            let stock_crc = catalog.as_ref().and_then(|c| c.stock_mp_content_crc);
            for (name, meta) in listed {
                let path = dl_dir.join(&name);
                if mandrake_m3_in_m2::is_balance_overlay_filename(&name) {
                    let Some(overlay) = read_bounded_balance_overlay(&path) else {
                        continue;
                    };
                    let target_crc = if let Some(cat) = &catalog {
                        cat.resolve_balance_target(&overlay.target)
                            .map(|m| m.plugin.content_crc)
                    } else if overlay.targets_base() {
                        stock_crc
                    } else {
                        None
                    };
                    if let Some(target_crc) = target_crc {
                        let checksum = mandrake_m3_in_m2::derive_virtual_checksum(
                            mandrake_m3_in_m2::PATCH_SCHEMA_V,
                            target_crc ^ overlay.canonical_crc32(),
                        );
                        record_cached_m3_entry_with_meta(
                            &mut by_checksum,
                            checksum,
                            path,
                            name,
                            &meta,
                        );
                    }
                    continue;
                }
                if !Path::new(&name)
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("tag"))
                {
                    continue;
                }
                if mandrake_m3_in_m2::is_non_redistributable_m3_archive(&path) {
                    continue;
                }
                let Some(plugin_file) = scan_m3_plugin_file(&path, &name, Some(meta.len())) else {
                    continue;
                };
                if !plugin_file.redistributable {
                    continue;
                }
                let Ok(standalone) = plugin_file.open_standalone() else {
                    continue;
                };
                let own_maps = mandrake_m3_in_m2::enumerate_mp_maps(&standalone);
                if own_maps.is_empty() {
                    continue;
                }
                let mesh_ids: Vec<_> = own_maps.iter().map(|m| m.id).collect();
                let content_crc = if !plugin_file.requires_m3_base {
                    Some(mandrake_m3_in_m2::compute_mp_content_crc(
                        &standalone,
                        &mesh_ids,
                    ))
                } else if let (Some(base), Some(stock_crc)) = (base_source, stock_crc) {
                    plugin_file.open_with_base(Some(base)).ok().map(|merged| {
                        mandrake_m3_in_m2::compute_mp_content_crc(&merged, &mesh_ids) ^ stock_crc
                    })
                } else {
                    None
                };
                if let Some(content_crc) = content_crc {
                    let checksum = mandrake_m3_in_m2::derive_virtual_checksum(
                        mandrake_m3_in_m2::PATCH_SCHEMA_V,
                        content_crc,
                    );
                    record_cached_m3_entry_with_meta(&mut by_checksum, checksum, path, name, &meta);
                }
            }
        }

        Self {
            dir_mtimes,
            last_scan: Instant::now(),
            scan_gen,
            by_checksum,
        }
    }
}

pub(super) fn m3_plugin_cache() -> &'static Mutex<HashMap<M3CacheKey, M3DirCache>> {
    static CACHE: OnceLock<Mutex<HashMap<M3CacheKey, M3DirCache>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn offered_m3_plugin(config: &SiteConfig, checksum: u32) -> Option<PathBuf> {
    let key = M3CacheKey::from_config(config);
    if key.is_empty() {
        return None;
    }
    let offered = config.offered_plugins.as_deref();
    let snapshot = {
        let cache = m3_plugin_cache().lock().unwrap_or_else(|e| e.into_inner());
        cache.get(&key).map(|entry| {
            let found = entry.find(offered, checksum).cloned();
            (
                found,
                entry.dir_mtimes.clone(),
                entry.last_scan,
                entry.scan_gen,
            )
        })
    };
    if let Some((Some(cached), _, _, _)) = &snapshot
        && is_valid_cached_m3_hit(cached)
    {
        return Some(cached.path.clone());
    }
    if let Some((None, cached_mtimes, last_scan, _)) = &snapshot
        && m3_dir_mtimes(&key) == *cached_mtimes
        && last_scan.elapsed() < PLUGIN_MISS_RESCAN
    {
        return None;
    }
    let prev_scan_gen = snapshot.as_ref().map(|(_, _, _, scan_gen)| *scan_gen);
    let mut cache = m3_plugin_cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = cache.get(&key)
        && Some(entry.scan_gen) != prev_scan_gen
    {
        if let Some(found) = entry.find(offered, checksum)
            && is_valid_cached_m3_hit(found)
        {
            return Some(found.path.clone());
        }
        if m3_dir_mtimes(&key) == entry.dir_mtimes && entry.last_scan.elapsed() < PLUGIN_MISS_RESCAN
        {
            return None;
        }
    }
    let next_gen = cache.get(&key).map_or(1, |e| e.scan_gen + 1);
    let entry = M3DirCache::scan(&key, next_gen);
    let found = entry.find(offered, checksum).map(|c| c.path.clone());
    cache.insert(key, entry);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_caches_recover_from_poisoned_mutex() {
        let base =
            std::env::temp_dir().join(format!("m2-site-poison-recover-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let _ = std::thread::spawn(|| {
            let _guard = plugin_cache().lock().unwrap();
            panic!("poison standard plugin cache");
        })
        .join();
        let _ = std::thread::spawn(|| {
            let _guard = m3_plugin_cache().lock().unwrap();
            panic!("poison m3 plugin cache");
        })
        .join();

        let cfg = SiteConfig {
            downloads_dir: Some(base.clone()),
            allow_downloads: Some(true),
            experimental_m3_maps: true,
            m3_maps_dir: Some(base.clone()),
            ..SiteConfig::default()
        };
        assert_eq!(offered_plugin(&cfg, 0x1234_5678), None);

        plugin_cache().clear_poison();
        m3_plugin_cache().clear_poison();
        let _ = fs::remove_dir_all(&base);
    }
}
