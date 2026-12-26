#[cfg(not(target_arch = "wasm32"))]
use std::io;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::Ordering;

#[cfg(not(target_arch = "wasm32"))]
use mandrake_common::report::{
    ArchiveDigest, MAX_ARCHIVE_NAME_BYTES, MAX_HASH_PREFIX_LEN, MAX_LIST_ENTRIES, Sha256,
    crash_dir, hex_encode, truncate_utf8_head,
};

#[cfg(not(target_arch = "wasm32"))]
use super::ARCHIVE_SCAN_GEN;
#[cfg(not(target_arch = "wasm32"))]
use super::telemetry::{flush_session_telemetry, live_state};

#[cfg(not(target_arch = "wasm32"))]
const ARCHIVE_DIGEST_CACHE_VERSION: u64 = 1;
#[cfg(not(target_arch = "wasm32"))]
const ARCHIVE_DIGEST_CACHE_MAX_ENTRIES: usize = 512;

#[cfg(not(target_arch = "wasm32"))]
pub fn archive_digest_cache_path(config_dir: &Path) -> PathBuf {
    crash_dir(config_dir).join("archive-digests.json")
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Default)]
pub(super) struct ArchiveDigestCache {
    pub(super) entries: std::collections::BTreeMap<(String, u64, u64), String>,
    pub(super) dirty: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl ArchiveDigestCache {
    pub(super) fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        parse_digest_cache_json(&text).unwrap_or_default()
    }

    fn get(&self, name: &str, size_bytes: u64, mtime_secs: u64) -> Option<&str> {
        self.entries
            .get(&(name.to_owned(), size_bytes, mtime_secs))
            .map(String::as_str)
    }

    fn insert(&mut self, name: String, size_bytes: u64, mtime_secs: u64, sha256_prefix: String) {
        let key = (name, size_bytes, mtime_secs);
        if self.entries.get(&key).map(String::as_str) == Some(sha256_prefix.as_str()) {
            return;
        }
        while self.entries.len() >= ARCHIVE_DIGEST_CACHE_MAX_ENTRIES {
            let Some(first_key) = self.entries.keys().next().cloned() else {
                break;
            };
            self.entries.remove(&first_key);
        }
        self.entries.insert(key, sha256_prefix);
        self.dirty = true;
    }

    pub(super) fn save_if_dirty(&mut self, path: &Path) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let payload = serialize_digest_cache_json(&self.entries);
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("archive-digests.json");
        let tmp = path.with_file_name(format!("{file_name}.tmp.{}", std::process::id()));
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(payload.as_bytes())?;
            let _ = f.sync_all();
        }
        #[cfg(windows)]
        let rename_res = std::fs::rename(&tmp, path).or_else(|err| {
            let _ = std::fs::remove_file(path);
            std::fs::rename(&tmp, path).map_err(|_| err)
        });
        #[cfg(not(windows))]
        let rename_res = std::fs::rename(&tmp, path);
        if let Err(err) = rename_res {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
        self.dirty = false;
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn write_json_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(not(target_arch = "wasm32"))]
fn serialize_digest_cache_json(
    entries: &std::collections::BTreeMap<(String, u64, u64), String>,
) -> String {
    use std::fmt::Write;

    let mut out = String::with_capacity(64 + entries.len() * 96);
    let _ = write!(
        out,
        "{{\"version\":{ARCHIVE_DIGEST_CACHE_VERSION},\"entries\":["
    );
    for (idx, ((name, size_bytes, mtime_secs), sha256_prefix)) in entries.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str("{\"name\":");
        write_json_string(&mut out, name);
        let _ = write!(
            out,
            ",\"size_bytes\":{size_bytes},\"mtime_secs\":{mtime_secs},\"sha256_prefix\":"
        );
        write_json_string(&mut out, sha256_prefix);
        out.push('}');
    }
    out.push_str("]}\n");
    out
}

#[cfg(not(target_arch = "wasm32"))]
struct JsonCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

#[cfg(not(target_arch = "wasm32"))]
impl<'a> JsonCursor<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            bytes: text.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\n' | b'\r' | b'\t') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn eat(&mut self, expected: u8) -> Option<()> {
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&expected) {
            self.pos += 1;
            Some(())
        } else {
            None
        }
    }

    fn parse_u64(&mut self) -> Option<u64> {
        self.skip_ws();
        let start = self.pos;
        while let Some(&b) = self.bytes.get(self.pos) {
            if b.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return None;
        }
        std::str::from_utf8(&self.bytes[start..self.pos])
            .ok()?
            .parse::<u64>()
            .ok()
    }

    fn parse_string(&mut self) -> Option<String> {
        self.eat(b'"')?;
        let mut out = String::new();
        while let Some(&b) = self.bytes.get(self.pos) {
            if b == b'"' {
                self.pos += 1;
                return Some(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self.bytes.get(self.pos)?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000c}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let hex =
                            std::str::from_utf8(self.bytes.get(self.pos..self.pos + 4)?).ok()?;
                        self.pos += 4;
                        let code = u32::from_str_radix(hex, 16).ok()?;
                        out.push(char::from_u32(code)?);
                    }
                    _ => return None,
                }
            } else {
                let rest = std::str::from_utf8(&self.bytes[self.pos..]).ok()?;
                let ch = rest.chars().next()?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        None
    }

    fn skip_value(&mut self) -> Option<()> {
        match self.peek()? {
            b'"' => {
                self.parse_string()?;
                Some(())
            }
            b'{' => {
                self.eat(b'{')?;
                if self.peek() == Some(b'}') {
                    self.eat(b'}')?;
                    return Some(());
                }
                loop {
                    self.parse_string()?;
                    self.eat(b':')?;
                    self.skip_value()?;
                    if self.peek() == Some(b',') {
                        self.eat(b',')?;
                    } else {
                        break;
                    }
                }
                self.eat(b'}')
            }
            b'[' => {
                self.eat(b'[')?;
                if self.peek() == Some(b']') {
                    self.eat(b']')?;
                    return Some(());
                }
                loop {
                    self.skip_value()?;
                    if self.peek() == Some(b',') {
                        self.eat(b',')?;
                    } else {
                        break;
                    }
                }
                self.eat(b']')
            }
            _ => {
                while let Some(&b) = self.bytes.get(self.pos) {
                    if matches!(b, b',' | b'}' | b']' | b' ' | b'\n' | b'\r' | b'\t') {
                        break;
                    }
                    self.pos += 1;
                }
                Some(())
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_digest_cache_json(text: &str) -> Option<ArchiveDigestCache> {
    let mut cur = JsonCursor::new(text);
    cur.eat(b'{')?;
    let mut version = None;
    let mut entries = std::collections::BTreeMap::new();
    if cur.peek() != Some(b'}') {
        loop {
            let key = cur.parse_string()?;
            cur.eat(b':')?;
            match key.as_str() {
                "version" => version = Some(cur.parse_u64()?),
                "entries" => {
                    cur.eat(b'[')?;
                    if cur.peek() != Some(b']') {
                        loop {
                            cur.eat(b'{')?;
                            let mut name = None;
                            let mut size_bytes = None;
                            let mut mtime_secs = None;
                            let mut sha256_prefix = None;
                            if cur.peek() != Some(b'}') {
                                loop {
                                    let field = cur.parse_string()?;
                                    cur.eat(b':')?;
                                    match field.as_str() {
                                        "name" => name = Some(cur.parse_string()?),
                                        "size_bytes" => size_bytes = Some(cur.parse_u64()?),
                                        "mtime_secs" => mtime_secs = Some(cur.parse_u64()?),
                                        "sha256_prefix" => {
                                            sha256_prefix = Some(cur.parse_string()?)
                                        }
                                        _ => cur.skip_value()?,
                                    }
                                    if cur.peek() == Some(b',') {
                                        cur.eat(b',')?;
                                    } else {
                                        break;
                                    }
                                }
                            }
                            cur.eat(b'}')?;
                            if let (Some(n), Some(sz), Some(mt), Some(h)) =
                                (name, size_bytes, mtime_secs, sha256_prefix)
                                && entries.len() < ARCHIVE_DIGEST_CACHE_MAX_ENTRIES
                            {
                                entries.insert((n, sz, mt), h);
                            }
                            if cur.peek() == Some(b',') {
                                cur.eat(b',')?;
                            } else {
                                break;
                            }
                        }
                    }
                    cur.eat(b']')?;
                }
                _ => cur.skip_value()?,
            }
            if cur.peek() == Some(b',') {
                cur.eat(b',')?;
            } else {
                break;
            }
        }
    }
    cur.eat(b'}')?;
    if version != Some(ARCHIVE_DIGEST_CACHE_VERSION) {
        return None;
    }
    Some(ArchiveDigestCache {
        entries,
        dirty: false,
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn schedule_archive_digest_scan(
    tags_dir: Option<PathBuf>,
    plugin_dirs: Vec<PathBuf>,
    plugin_names: Vec<String>,
) {
    let scan_gen = ARCHIVE_SCAN_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let cache_path = crate::user_dirs::config_dir().map(|d| archive_digest_cache_path(&d));
    let _ = std::thread::Builder::new()
        .name("m2-archive-digest".to_owned())
        .spawn(move || {
            let mut cache = cache_path
                .as_deref()
                .map(ArchiveDigestCache::load)
                .unwrap_or_default();
            let archives = tags_dir
                .as_deref()
                .map(|dir| scan_archive_dir(dir, &mut cache))
                .unwrap_or_default();
            let plugins = if plugin_dirs.is_empty() {
                Vec::new()
            } else {
                scan_plugin_names(&plugin_dirs, &plugin_names, &mut cache)
            };
            if let Some(path) = cache_path.as_deref() {
                let _ = cache.save_if_dirty(path);
            }
            if ARCHIVE_SCAN_GEN.load(Ordering::SeqCst) != scan_gen {
                return;
            }
            {
                let mut state = live_state().lock().unwrap_or_else(|e| e.into_inner());
                state.session.tag_archives = archives;
                if !plugins.is_empty() {
                    state.session.active_plugins = plugins;
                }
            }
            flush_session_telemetry();
        });
}

#[cfg(not(target_arch = "wasm32"))]
fn scan_archive_dir(dir: &Path, cache: &mut ArchiveDigestCache) -> Vec<ArchiveDigest> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = read
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    files
        .into_iter()
        .take(MAX_LIST_ENTRIES)
        .filter_map(|p| digest_archive_file_with_cache(&p, cache, hash_archive_file_prefix))
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
fn scan_plugin_names(
    plugin_dirs: &[PathBuf],
    names: &[String],
    cache: &mut ArchiveDigestCache,
) -> Vec<ArchiveDigest> {
    let mut out = Vec::new();
    for name in names.iter().take(MAX_LIST_ENTRIES) {
        let with_tag_name = format!("{name}.tag");
        let found = plugin_dirs.iter().find_map(|dir| {
            let candidate = mandrake_common::fs_ci::find_ci_child_file(dir, name)
                .or_else(|| mandrake_common::fs_ci::find_ci_child_file(dir, &with_tag_name));
            candidate
                .and_then(|p| digest_archive_file_with_cache(&p, cache, hash_archive_file_prefix))
        });
        if let Some(d) = found {
            out.push(d);
        } else {
            out.push(ArchiveDigest {
                name: truncate_utf8_head(name, MAX_ARCHIVE_NAME_BYTES),
                size_bytes: 0,
                sha256_prefix: String::new(),
            });
        }
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn hash_archive_file_prefix(path: &Path) -> Option<String> {
    use std::io::Read;

    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    let digest = hasher.finalize();
    let hex = hex_encode(&digest);
    Some(hex[..MAX_HASH_PREFIX_LEN.min(hex.len())].to_owned())
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn digest_archive_file_with_cache<F>(
    path: &Path,
    cache: &mut ArchiveDigestCache,
    hash_fn: F,
) -> Option<ArchiveDigest>
where
    F: FnOnce(&Path) -> Option<String>,
{
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let name = path.file_name()?.to_string_lossy().into_owned();
    let size_bytes = meta.len();
    let mtime_secs = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    let sha256_prefix = if let Some(mtime) = mtime_secs
        && let Some(cached) = cache.get(&name, size_bytes, mtime)
    {
        cached.to_owned()
    } else {
        let computed = hash_fn(path)?;
        if let Some(mtime) = mtime_secs {
            cache.insert(name.clone(), size_bytes, mtime, computed.clone());
        }
        computed
    };
    Some(ArchiveDigest {
        name: truncate_utf8_head(&name, MAX_ARCHIVE_NAME_BYTES),
        size_bytes,
        sha256_prefix,
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub fn digest_archive_file(path: &Path) -> Option<ArchiveDigest> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let name = path.file_name()?.to_string_lossy().into_owned();
    let sha256_prefix = hash_archive_file_prefix(path)?;
    Some(ArchiveDigest {
        name: truncate_utf8_head(&name, MAX_ARCHIVE_NAME_BYTES),
        size_bytes: meta.len(),
        sha256_prefix,
    })
}
