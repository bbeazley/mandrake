use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use super::files::{
    file, game_list, head, head_with, is_served_m3_map_file, is_valid_tfl_plugin, not_found,
    offered_plugin, segment, tfl_list, version,
};
use super::{Reply, SiteConfig, TFL_PRIVATE_GROUPS};

fn byte_range(range: Option<&str>, size: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(spec) = range.and_then(|r| r.trim().strip_prefix("bytes=")) else {
        return Ok(None);
    };
    let Some((from, to)) = spec.split_once('-') else {
        return Ok(None);
    };
    if spec.contains(',') || from.trim().is_empty() {
        return Ok(None);
    }
    let Ok(start) = from.trim().parse::<u64>() else {
        return Ok(None);
    };
    let end = match to.trim() {
        "" => size,
        t => match t.parse::<u64>() {
            Ok(e) => e.saturating_add(1).min(size),
            Err(_) => return Ok(None),
        },
    };
    if start >= size || end <= start {
        return Err(());
    }
    Ok(Some((start, end - start)))
}

type Sha256CacheEntry = (Option<SystemTime>, String);
type Sha256CacheMap = HashMap<(PathBuf, u64), Sha256CacheEntry>;

fn sha256_cache() -> &'static Mutex<Sha256CacheMap> {
    static CACHE: OnceLock<Mutex<Sha256CacheMap>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached_plugin_sha256(path: &Path, modified: Option<SystemTime>, size: u64) -> Option<String> {
    let key = (path.to_path_buf(), size);
    if let Some((cached_mod, digest)) = sha256_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()
        && cached_mod == modified
    {
        return Some(digest);
    }
    use std::io::Read;
    let mut f = fs::File::open(path).ok()?;
    let mut hasher = mandrake_common::report::Sha256::new();
    let mut buf = [0u8; 32 * 1024];
    let mut read_total = 0u64;
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        read_total = read_total.saturating_add(n as u64);
        if read_total > size {
            return None;
        }
        hasher.update(&buf[..n]);
    }
    if read_total != size {
        return None;
    }
    let hex = mandrake_common::report::hex_encode(&hasher.finalize());
    let mut guard = sha256_cache().lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() > 512 {
        guard.clear();
    }
    guard.insert(key, (modified, hex.clone()));
    Some(hex)
}

pub fn plugin_download_reply(path: PathBuf, range: Option<&str>, max_bytes: u64) -> Reply {
    let Ok(meta) = fs::metadata(&path) else {
        return not_found();
    };
    if !meta.is_file() {
        return not_found();
    }
    let size = meta.len();
    if size == 0 || size > max_bytes {
        return not_found();
    }
    let kind = "application/octet-stream";
    let modified = meta.modified().ok();
    let v = version(&meta);
    let sha_header = cached_plugin_sha256(&path, modified, size)
        .map(|sha| format!("X-Plugin-Sha256: {sha}\r\n"))
        .unwrap_or_default();
    let name_header = path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|raw| !raw.bytes().any(|b| b < 0x20 || b == 0x7f))
        .and_then(|s| mandrake_common::plugin_registry::sanitize_peer_plugin_filename(s).ok())
        .filter(|clean| clean.is_ascii() && !clean.bytes().any(|b| b < 0x20 || b == 0x7f))
        .map(|clean| format!("X-Plugin-Name: {clean}\r\n"))
        .unwrap_or_default();
    match byte_range(range, size) {
        Ok(None) => Reply::Part {
            head: head_with(
                "200 OK",
                kind,
                size,
                "no-store",
                Some(&v),
                &format!("Accept-Ranges: bytes\r\n{sha_header}{name_header}"),
            ),
            path,
            start: 0,
            len: size,
        },
        Ok(Some((start, len))) => Reply::Part {
            head: head_with(
                "206 Partial Content",
                kind,
                len,
                "no-store",
                Some(&v),
                &format!(
                    "Accept-Ranges: bytes\r\n{sha_header}{name_header}Content-Range: bytes {start}-{}/{size}\r\n",
                    start + len - 1
                ),
            ),
            path,
            start,
            len,
        },
        Err(()) => Reply::Bytes {
            head: head_with(
                "416 Range Not Satisfiable",
                "text/plain",
                0,
                "no-store",
                None,
                &format!("Content-Range: bytes */{size}\r\n"),
            ),
            body: Vec::new(),
        },
    }
}

pub fn parse_plugin_route(path: &str) -> Option<&str> {
    let path = path.split(['?', '#']).next().unwrap_or("");
    let rest = path.strip_prefix('/')?;
    if let Some(slug) = rest.strip_prefix("plugins/") {
        return (!slug.is_empty() && !slug.contains('/')).then_some(slug);
    }
    if let Some(slug) = rest.strip_prefix("api/plugins/") {
        return (!slug.is_empty() && !slug.contains('/')).then_some(slug);
    }
    None
}

fn plugin_download(config: &SiteConfig, name: &str, range: Option<&str>) -> Reply {
    let Some(checksum) = mandrake_common::plugin_registry::parse_plugin_checksum_slug(name) else {
        return not_found();
    };
    let Some(path) = offered_plugin(config, checksum) else {
        return not_found();
    };
    plugin_download_reply(path, range, config.effective_max_download_bytes())
}

pub fn answer_range(
    config: &SiteConfig,
    path: &str,
    if_none_match: Option<&str>,
    accept_encoding: Option<&str>,
    range: Option<&str>,
) -> Option<Reply> {
    let page_file =
        |dir: &Path, name: &str| file(dir, name, "no-cache", if_none_match, accept_encoding, true);
    let game_file =
        |dir: &Path, name: &str| file(dir, name, "no-store", if_none_match, accept_encoding, false);
    let path = path.split(['?', '#']).next().unwrap_or("");
    let parts: Vec<&str> = path.strip_prefix('/')?.split('/').collect();
    const GAME: &str = "no-store";
    match parts.as_slice() {
        ["plugins", name] | ["api", "plugins", name] if config.allows_plugin_downloads() => {
            Some(plugin_download(config, name, range))
        }
        ["game", "list"]
            if config.game_dir.is_some()
                || config.plugins_dir.is_some()
                || (config.experimental_m3_maps
                    && config.serve_m3_maps
                    && config.m3_maps_dir.is_some()) =>
        {
            let body = game_list(config).into_bytes();
            Some(Reply::Bytes {
                head: head("200 OK", "application/json", body.len() as u64, GAME, None),
                body,
            })
        }
        ["game", "tfl", "list"] if config.tfl_dir.is_some() => {
            let body = tfl_list(config).into_bytes();
            Some(Reply::Bytes {
                head: head("200 OK", "application/json", body.len() as u64, GAME, None),
                body,
            })
        }
        ["game", "tfl", "tags", name] if config.tfl_dir.is_some() => {
            let dir = config.tfl_dir.as_ref()?.join("tags");
            Some(segment(name).map_or_else(not_found, |n| game_file(&dir, &n)))
        }
        ["game", "tfl", "tags", "plugins", name] if config.tfl_dir.is_some() => {
            let dir = config.tfl_dir.as_ref()?.join("tags").join("plugins");
            Some(segment(name).map_or_else(not_found, |n| {
                if is_valid_tfl_plugin(&dir.join(&n)) {
                    game_file(&dir, &n)
                } else {
                    not_found()
                }
            }))
        }
        ["game", "tfl", "tags", "Local", group, name] if config.tfl_dir.is_some() => {
            let dir = config.tfl_dir.as_ref()?.join("tags").join("Local");
            let file_of = |g: String, n: String| {
                if TFL_PRIVATE_GROUPS.contains(&g.as_str()) {
                    not_found()
                } else {
                    game_file(&dir.join(g), &n)
                }
            };
            Some(match (segment(group), segment(name)) {
                (Some(g), Some(n)) => file_of(g, n),
                _ => not_found(),
            })
        }
        ["game", "tfl", ..] if config.tfl_dir.is_some() => Some(not_found()),
        ["game", "tags", name] => {
            let dir = config.game_dir.as_ref()?.join("tags");
            Some(segment(name).map_or_else(not_found, |n| game_file(&dir, &n)))
        }
        ["game", "plugins", name] => {
            let dir = config.plugins_dir.as_ref()?;
            Some(segment(name).map_or_else(not_found, |n| game_file(dir, &n)))
        }
        ["game", "m3_maps", name]
            if config.experimental_m3_maps
                && config.serve_m3_maps
                && config.m3_maps_dir.is_some() =>
        {
            let dir = config.m3_maps_dir.as_ref()?;
            Some(segment(name).map_or_else(not_found, |n| {
                if is_served_m3_map_file(&n) {
                    game_file(dir, &n)
                } else {
                    not_found()
                }
            }))
        }
        ["game", ..] if config.game_dir.is_some() || config.plugins_dir.is_some() => {
            Some(not_found())
        }
        [""] | ["index.html"] => Some(page_file(config.web_root.as_ref()?, "index.html")),
        [sub @ ("pkg" | "js"), name] => {
            let dir = config.web_root.as_ref()?.join(sub);
            Some(segment(name).map_or_else(not_found, |n| page_file(&dir, &n)))
        }
        [name] => {
            let root = config.web_root.as_ref()?;
            let n = segment(name)?;
            if root.join(&n).is_file() {
                Some(page_file(root, &n))
            } else if !n.contains('.') && root.join(format!("{n}.html")).is_file() {
                Some(page_file(root, &format!("{n}.html")))
            } else {
                None
            }
        }
        _ => None,
    }
}

pub(crate) fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn render_join_page(
    room: &str,
    created: bool,
    players: usize,
    max_players: u16,
    invite_url: &str,
    deep_link: &str,
    tcp_address: &str,
) -> String {
    let room_esc = escape_html(room);
    let invite_esc = escape_html(invite_url);
    let deep_esc = escape_html(deep_link);
    let tcp_esc = escape_html(tcp_address);
    let browser_href = format!("/?room={room_esc}");
    let status_note = if created {
        "Fresh lobby created and ready for players."
    } else {
        "Lobby is active and accepting players."
    };
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex, nofollow">
<title>Myth II — Room {room_esc}</title>
<style>
  :root {{
    color-scheme: dark;
    --bg: #07080a;
    --panel: rgba(16, 15, 13, 0.96);
    --line: #6b5531;
    --line-soft: #3a3226;
    --accent: #c9a25a;
    --accent-hi: #e8c47c;
    --text: #e6dfd2;
    --muted: #a39a8a;
    --field: #0d0c0b;
  }}
  * {{ box-sizing: border-box; }}
  html, body {{ margin: 0; min-height: 100%; }}
  body {{
    background: radial-gradient(ellipse at 50% 30%, #1a1712 0%, var(--bg) 70%);
    color: var(--text);
    font: 15px/1.5 system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px 16px;
  }}
  .panel {{
    width: 100%;
    max-width: 520px;
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 28px 28px 24px;
    box-shadow: 0 0 40px rgba(201, 162, 90, 0.18), inset 0 0 0 1px rgba(0, 0, 0, 0.6);
  }}
  h1 {{
    margin: 0;
    font: 600 28px/1.15 Georgia, "Times New Roman", serif;
    letter-spacing: 0.04em;
    color: var(--accent-hi);
    text-align: center;
  }}
  .sub {{
    margin: 6px 0 20px;
    text-align: center;
    color: var(--muted);
    font-size: 13px;
    letter-spacing: 0.12em;
    text-transform: uppercase;
  }}
  .meta {{
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    margin: 0 0 18px;
    padding: 12px 14px;
    background: rgba(201, 162, 90, 0.08);
    border: 1px solid var(--line);
    border-radius: 4px;
    font-size: 13.5px;
  }}
  .meta b {{ color: var(--accent-hi); }}
  .note {{ color: var(--muted); font-size: 13px; margin: 0 0 18px; text-align: center; }}
  .btn {{
    display: block;
    width: 100%;
    text-align: center;
    text-decoration: none;
    padding: 13px 16px;
    border-radius: 4px;
    font-weight: 600;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    margin-bottom: 10px;
  }}
  .btn-primary {{
    background: #8a6a32;
    color: #fff8ea;
    border: 1px solid var(--accent);
  }}
  .btn-primary:hover {{ background: #a07c3c; }}
  .btn-secondary {{
    background: var(--field);
    color: var(--accent-hi);
    border: 1px solid var(--line);
  }}
  .btn-secondary:hover {{ border-color: var(--accent-hi); }}
  .box {{
    margin-top: 14px;
    padding: 12px 14px;
    background: var(--field);
    border: 1px solid var(--line-soft);
    border-radius: 4px;
    font-size: 13px;
  }}
  .box-label {{
    color: var(--muted);
    font-size: 11.5px;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    margin-bottom: 4px;
  }}
  code {{
    display: block;
    font: 13px ui-monospace, monospace;
    color: var(--accent-hi);
    user-select: all;
    overflow-wrap: anywhere;
  }}
  code.inline {{
    display: inline;
    user-select: text;
  }}
</style>
</head>
<body>
<main class="panel">
  <h1>Room {room_esc}</h1>
  <div class="sub">Myth II Multiplayer Invite</div>
  <div class="meta">
    <span>Room: <b>{room_esc}</b></span>
    <span>Players: <b>{players} / {max_players}</b></span>
  </div>
  <p class="note">{status_note}</p>
  <a class="btn btn-primary" href="{browser_href}">Play in Browser (WebGPU)</a>
  <a class="btn btn-secondary" href="{deep_esc}">Open in Mandrake Desktop</a>
  <div class="box">
    <div class="box-label">Multiplayer AI Bots</div>
    Tip: type <code class="inline">.bot &lt;num&gt; (easy/normal/hard)</code> in lobby chat to add AI bots (<code class="inline">.bot 0</code> to clear).
  </div>
  <div class="box">
    <div class="box-label">Direct TCP/IP (Desktop or Original 1.8.5)</div>
    <code>{tcp_esc}</code>
  </div>
  <div class="box">
    <div class="box-label">Share Invite Link</div>
    <code>{invite_esc}</code>
  </div>
</main>
</body>
</html>
"#
    )
}

pub fn render_join_error_page(title: &str, message: &str) -> String {
    let title_esc = escape_html(title);
    let msg_esc = escape_html(message);
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex, nofollow">
<title>{title_esc}</title>
<style>
  :root {{
    color-scheme: dark;
    --bg: #07080a;
    --panel: rgba(16, 15, 13, 0.96);
    --line: #6b5531;
    --accent: #c9a25a;
    --accent-hi: #e8c47c;
    --text: #e6dfd2;
    --muted: #a39a8a;
    --error: #e06a5a;
  }}
  * {{ box-sizing: border-box; }}
  html, body {{ margin: 0; min-height: 100%; }}
  body {{
    background: radial-gradient(ellipse at 50% 30%, #1a1712 0%, var(--bg) 70%);
    color: var(--text);
    font: 15px/1.5 system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px 16px;
  }}
  .panel {{
    width: 100%;
    max-width: 480px;
    background: var(--panel);
    border: 1px solid var(--error);
    border-radius: 6px;
    padding: 28px;
    text-align: center;
  }}
  h1 {{ margin: 0 0 10px; font: 600 24px/1.2 Georgia, serif; color: var(--error); }}
  p {{ margin: 0 0 20px; color: var(--muted); }}
  a {{
    display: inline-block;
    padding: 10px 18px;
    border-radius: 4px;
    border: 1px solid var(--accent);
    color: var(--accent-hi);
    text-decoration: none;
    font-weight: 600;
  }}
</style>
</head>
<body>
<main class="panel">
  <h1>{title_esc}</h1>
  <p>{msg_esc}</p>
  <a href="/">Back to Home</a>
</main>
</body>
</html>
"#
    )
}
