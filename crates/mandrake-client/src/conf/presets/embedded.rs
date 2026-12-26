use crate::controls::Diagnostic;
use crate::fog::config::FogLayer;
use crate::landscape_override::{EMBEDDED_PRESET_TAG_NAME, PresetOrigin};
use crate::lighting::LightingLayer;
use crate::water::config::WaterTablePatch;
use mandrake_tag::TagArchive;
use mandrake_tag::header::SBMonoHeader;
use mandrake_tag::tfl::Game;
use mandrake_tag::tfl::gor::GorHeader;
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use super::{
    ActivePlugin, MAX_PRESET_FILE_BYTES, PluginPresets, normalize_preset_line_endings,
    parse_preset_file_with_origin, resolve_ci_subdir,
};

fn read_plugin_header_bytes(buf: &[u8], file_len: u64) -> Option<(String, Option<u32>)> {
    if buf.len() >= SBMonoHeader::SIZE {
        let mut cursor = Cursor::new(&buf[..SBMonoHeader::SIZE]);
        if let Ok(header) = SBMonoHeader::read(&mut cursor)
            && (header.signature == SBMonoHeader::SIG_DNG2
                || header.signature == SBMonoHeader::SIG_MTH2)
        {
            let checksum = u32::from_be_bytes(header.checksum);
            return Some((
                header.name_as_str().into_owned(),
                (checksum != u32::MAX).then_some(checksum),
            ));
        }
    }

    if buf.len() >= GorHeader::SIZE
        && let Ok(header) = GorHeader::parse(&buf[..GorHeader::SIZE])
        && header.matches_length(file_len)
    {
        return Some((header.name, Some(header.checksum)));
    }

    None
}

pub(crate) fn read_plugin_header_info(path: &Path) -> Option<(String, Option<u32>)> {
    if let Ok(meta) = std::fs::metadata(path)
        && meta.is_file()
    {
        let file_len = meta.len();
        if file_len < GorHeader::SIZE as u64 {
            return None;
        }
        let mut file = std::fs::File::open(path).ok()?;
        let to_read = (file_len as usize).min(SBMonoHeader::SIZE);
        let mut buf = vec![0u8; to_read];
        file.read_exact(&mut buf).ok()?;
        return read_plugin_header_bytes(&buf, file_len);
    }

    let path_str = path.to_string_lossy();
    let vfs = mandrake_common::game_vfs();
    if !vfs.is_file(&path_str) {
        return None;
    }
    let mut reader = vfs.open_reader(&path_str).ok()?;
    let file_len = reader.seek(SeekFrom::End(0)).ok()?;
    if file_len < GorHeader::SIZE as u64 {
        return None;
    }
    reader.seek(SeekFrom::Start(0)).ok()?;
    let to_read = (file_len as usize).min(SBMonoHeader::SIZE);
    let mut buf = vec![0u8; to_read];
    reader.read_exact(&mut buf).ok()?;
    read_plugin_header_bytes(&buf, file_len)
}

#[derive(Clone, Debug)]
pub(super) struct ScannedPluginArchive {
    pub(super) file_name: String,
    pub(super) header_name: String,
    pub(super) checksum: Option<u32>,
    pub(super) path: PathBuf,
}

fn is_non_archive_sidecar_ext(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".toml")
        || lower.ends_with(".txt")
        || lower.ends_with(".json")
        || lower.ends_with(".md")
        || lower.ends_with(".part")
        || lower.ends_with(".etag")
}

pub(super) fn scan_plugin_archives_in_dir(dir: &Path, out: &mut Vec<ScannedPluginArchive>) {
    let mut candidates: Vec<(String, PathBuf)> = Vec::new();
    let mut seen_paths: BTreeSet<PathBuf> = BTreeSet::new();

    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.filter_map(Result::ok) {
            let p = e.path();
            if !p.is_file() {
                continue;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if !is_non_archive_sidecar_ext(&name) && seen_paths.insert(p.clone()) {
                candidates.push((name, p));
            }
        }
    }

    let vfs = mandrake_common::game_vfs();
    for entry_str in vfs.list_dir(&dir.to_string_lossy()) {
        if !vfs.is_file(&entry_str) {
            continue;
        }
        let p = PathBuf::from(&entry_str);
        let Some(name_os) = p.file_name() else {
            continue;
        };
        let name = name_os.to_string_lossy().into_owned();
        if !is_non_archive_sidecar_ext(&name) && seen_paths.insert(p.clone()) {
            candidates.push((name, p));
        }
    }

    candidates.sort_by_key(|a| a.0.to_ascii_lowercase());
    for (file_name, path) in candidates {
        if let Some((header_name, checksum)) = read_plugin_header_info(&path) {
            out.push(ScannedPluginArchive {
                file_name,
                header_name,
                checksum,
                path,
            });
        }
    }
}

pub(super) fn scan_plugin_headers(dir: &Path, out: &mut Vec<(String, String, Option<u32>)>) {
    let mut archives = Vec::new();
    scan_plugin_archives_in_dir(dir, &mut archives);
    for a in archives {
        out.push((a.file_name, a.header_name, a.checksum));
    }
}

pub(super) fn plugin_archive_search_dirs(
    active_game: Game,
    sidecar_dirs: &[PathBuf],
    config_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut dirs = sidecar_dirs.to_vec();
    if active_game == Game::Myth2 {
        let mut push_unique = |dir: PathBuf| {
            let key = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
            if !dirs.iter().any(|existing| {
                std::fs::canonicalize(existing).unwrap_or_else(|_| existing.clone()) == key
            }) {
                dirs.push(dir);
            }
        };
        if let Some(dl) = mandrake_tag::tag_files::downloads_dir() {
            push_unique(dl);
        }
        if let Some(cfg) = config_dir {
            push_unique(resolve_ci_subdir(cfg, "downloads"));
        }
    }
    dirs
}

pub(super) fn open_archive_for_embedded_preset(path: &Path) -> Option<TagArchive> {
    if path.is_file()
        && let Ok(file) = std::fs::File::open(path)
        && let Ok(archive) = TagArchive::from_reader(Box::new(file))
    {
        return Some(archive);
    }
    TagArchive::open(mandrake_common::game_vfs(), &path.to_string_lossy()).ok()
}

pub(crate) fn load_embedded_presets_from_archive(
    active_game: Game,
    archive: &TagArchive,
    archive_label: &str,
    effective_active: &[ActivePlugin],
    presets: &mut PluginPresets,
) {
    let text_group = mandrake_common::FourCC(*b"text");
    for entry in archive.list_tags() {
        if entry.tag_type != text_group
            || !entry
                .name
                .trim()
                .eq_ignore_ascii_case(EMBEDDED_PRESET_TAG_NAME)
        {
            continue;
        }
        let source = format!("{archive_label}:text:{}", entry.tag_id);
        if entry.header.tag_data_size < 0 || (entry.size as usize) > MAX_PRESET_FILE_BYTES {
            presets.diagnostics.common.push(Diagnostic {
                source,
                line: None,
                message: format!(
                    "embedded preset text tag exceeds maximum size of {MAX_PRESET_FILE_BYTES} bytes ({} bytes); ignored",
                    entry.size
                ),
            });
            continue;
        }
        let raw = match archive.get_tag_data(entry) {
            Ok(bytes) => bytes,
            Err(e) => {
                presets.diagnostics.common.push(Diagnostic {
                    source,
                    line: None,
                    message: format!("cannot read embedded preset text tag: {e}"),
                });
                continue;
            }
        };
        if raw.len() > MAX_PRESET_FILE_BYTES {
            presets.diagnostics.common.push(Diagnostic {
                source,
                line: None,
                message: format!(
                    "embedded preset text tag exceeds maximum size of {MAX_PRESET_FILE_BYTES} bytes ({} bytes); ignored",
                    raw.len()
                ),
            });
            continue;
        }
        let sliced = mandrake_tag::mesh_links::text_bytes(&raw);
        let decoded = match std::str::from_utf8(&sliced) {
            Ok(utf8) => Cow::Borrowed(utf8),
            Err(_) => Cow::Owned(mandrake_common::mac_roman::decode(&sliced)),
        };
        let normalized = normalize_preset_line_endings(&decoded);
        let (mut parsed, file_diags) =
            parse_preset_file_with_origin(&normalized, &source, PresetOrigin::EmbeddedTag);
        if !parsed.matches_game(active_game) || !parsed.matches_active(effective_active) {
            continue;
        }
        presets.diagnostics.extend(file_diags);
        if parsed.default_game != active_game {
            parsed.lighting.default = LightingLayer::default();
            parsed.fog.default = FogLayer::default();
            parsed.water.default = WaterTablePatch::default();
        }
        presets.push_file(parsed);
    }
}
