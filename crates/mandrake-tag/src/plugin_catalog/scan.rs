use std::collections::HashSet;
use std::io::SeekFrom;
use std::path::{Path, PathBuf};

use super::verify::{classify_myth2_archive, has_monolith_signature};
use super::{
    M3PluginCatalog, M3PluginCatalogEntry, Myth2PluginInfo, Myth2PluginKind, PluginSource,
    TFL_STOCK_GOR_FILES, TflEnhancementEntry, TflEnhancementSource, TflGorEntry, TflPluginCatalog,
};
use crate::archive::TagArchive;
use crate::header::{SBEntryTag, SBMonoHeader};
use crate::m3::plugins::{
    M3_BALLISTIC_PLUGIN, M3_PATCH_ARCHIVE, m3_entry_tag_display_name, resolve_local_dir,
};
use crate::mesh_links::{PLUGIN_FLAG_NAMES_REQUIRED, REQUIRED_PLUGINS};
use crate::tag_files::{
    TYPE_ADDON, TYPE_PLUGIN, collect_loose_tag_files, is_os_metadata_file, plugin_name,
};
use crate::tfl::gor::{read_gor_directory, read_gor_header};

fn entry_display_name(entry: &SBEntryTag) -> String {
    let display = m3_entry_tag_display_name(entry);
    if !display.is_empty() {
        return display;
    }
    let internal = entry.internal_name_as_str();
    if !internal.is_empty() {
        return internal.into_owned();
    }
    entry.tag_id.as_str().to_owned()
}

fn push_unique_ci(list: &mut Vec<String>, item: String) {
    if !item.is_empty()
        && !list
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&item))
    {
        list.push(item);
    }
}

fn collect_required_plugins(
    archive: &TagArchive,
    p_name: &str,
    file_name: &str,
    kind: Myth2PluginKind,
) -> Vec<String> {
    if !matches!(
        kind,
        Myth2PluginKind::MapsetOrCampaign | Myth2PluginKind::Tagset
    ) {
        return Vec::new();
    }
    let mut required = Vec::new();
    for &(plugin, dep) in &REQUIRED_PLUGINS {
        if plugin.eq_ignore_ascii_case(p_name) || plugin.eq_ignore_ascii_case(file_name) {
            push_unique_ci(&mut required, dep.to_owned());
        }
    }
    if !required.is_empty() {
        return required;
    }
    let header = archive.header();
    if header.version != u16::MAX && (header.version & PLUGIN_FLAG_NAMES_REQUIRED) != 0 {
        let raw_description = crate::parse::until_nul(&header.description);
        if !crate::parse::is_plugin_url_description(raw_description) {
            let dep = header.description_as_str().trim().to_owned();
            push_unique_ci(&mut required, dep);
        }
    }
    required
}

fn inspect_myth2_file(
    path: PathBuf,
    p_name: String,
    source: PluginSource,
    type1_only: bool,
) -> Option<Myth2PluginInfo> {
    let file_name = path.file_name()?.to_string_lossy().into_owned();
    let vfs = mandrake_common::game_vfs();
    let mut reader = vfs.open_reader(&path.to_string_lossy()).ok()?;
    let header = SBMonoHeader::read(&mut reader).ok()?;
    if !has_monolith_signature(&header) || u32::from_be_bytes(header.checksum) == u32::MAX {
        return None;
    }
    if type1_only && header.r#type != TYPE_PLUGIN {
        return None;
    }
    reader.seek(SeekFrom::Start(0)).ok()?;
    let archive = TagArchive::from_reader(reader).ok()?;
    let header = archive.header();
    let kind = classify_myth2_archive(&archive, &p_name)?;
    let entry_names: Vec<String> = archive
        .entry_tags()
        .iter()
        .map(entry_display_name)
        .collect();
    let map_count = entry_names.len();
    let required_plugins = collect_required_plugins(&archive, &p_name, &file_name, kind);

    Some(Myth2PluginInfo {
        file_name,
        plugin_name: p_name,
        path,
        source,
        kind,
        header_type: header.r#type,
        version: header.version,
        checksum: u32::from_be_bytes(header.checksum),
        file_size: archive.source_len(),
        map_count,
        entry_names,
        required_plugins,
        missing_dependencies: Vec::new(),
    })
}

pub fn scan_myth2_plugins(game_dir: &Path, downloads_dir: Option<&Path>) -> Vec<Myth2PluginInfo> {
    scan_myth2_plugins_with_enhancements(game_dir, downloads_dir, None)
}

pub fn scan_myth2_plugins_with_enhancements(
    game_dir: &Path,
    downloads_dir: Option<&Path>,
    enhancements_dir: Option<&Path>,
) -> Vec<Myth2PluginInfo> {
    let vfs = mandrake_common::game_vfs();
    let mut entries = Vec::new();
    let mut seen_names: HashSet<String> = HashSet::new();

    if let Some(enh_dir) = enhancements_dir {
        let mut enh_paths: Vec<PathBuf> = vfs
            .list_dir(&enh_dir.to_string_lossy())
            .into_iter()
            .filter(|p| vfs.is_file(p))
            .map(PathBuf::from)
            .filter(|p| {
                p.extension().and_then(|e| e.to_str()).is_none_or(|e| {
                    !e.eq_ignore_ascii_case("part") && !e.eq_ignore_ascii_case("etag")
                })
            })
            .collect();
        enh_paths.sort();

        for path in enh_paths {
            let Some(p_name) = plugin_name(&path) else {
                continue;
            };
            let key = p_name.to_ascii_lowercase();
            if seen_names.contains(&key) {
                continue;
            }
            if let Some(info) = inspect_myth2_file(path, p_name, PluginSource::Installed, false)
                && info.header_type == TYPE_ADDON
            {
                seen_names.insert(key);
                seen_names.insert(info.file_name.to_ascii_lowercase());
                entries.push(info);
            }
        }
    }

    let plugins_dir = mandrake_common::vfs_resolve_ci_dir_or_join(vfs, game_dir, "plugins");
    let mut installed_paths: Vec<PathBuf> = vfs
        .list_dir(&plugins_dir.to_string_lossy())
        .into_iter()
        .filter(|p| vfs.is_file(p))
        .map(PathBuf::from)
        .collect();
    installed_paths.sort();

    for path in installed_paths {
        let Some(p_name) = plugin_name(&path) else {
            continue;
        };
        let key = p_name.to_ascii_lowercase();
        let file_key = path
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase());
        if seen_names.contains(&key) || file_key.as_ref().is_some_and(|fk| seen_names.contains(fk))
        {
            continue;
        }
        if let Some(info) = inspect_myth2_file(path, p_name, PluginSource::Installed, false) {
            seen_names.insert(info.plugin_name.to_ascii_lowercase());
            seen_names.insert(info.file_name.to_ascii_lowercase());
            entries.push(info);
        }
    }

    if let Some(dl_dir) = downloads_dir {
        let mut dl_paths: Vec<PathBuf> = vfs
            .list_dir(&dl_dir.to_string_lossy())
            .into_iter()
            .filter(|p| vfs.is_file(p))
            .map(PathBuf::from)
            .filter(|p| {
                p.extension().and_then(|e| e.to_str()).is_none_or(|e| {
                    !e.eq_ignore_ascii_case("part") && !e.eq_ignore_ascii_case("etag")
                })
            })
            .collect();
        dl_paths.sort();

        for path in dl_paths {
            let Some(p_name) = plugin_name(&path) else {
                continue;
            };
            let key = p_name.to_ascii_lowercase();
            if seen_names.contains(&key) {
                continue;
            }
            if let Some(info) = inspect_myth2_file(path, p_name, PluginSource::Downloaded, true) {
                seen_names.insert(key);
                seen_names.insert(info.file_name.to_ascii_lowercase());
                entries.push(info);
            }
        }
    }

    let available: HashSet<String> = entries
        .iter()
        .flat_map(|e| {
            [
                e.plugin_name.to_ascii_lowercase(),
                e.file_name.to_ascii_lowercase(),
            ]
        })
        .collect();

    for entry in &mut entries {
        entry.missing_dependencies = entry
            .required_plugins
            .iter()
            .filter(|dep| !available.contains(&dep.to_ascii_lowercase()))
            .cloned()
            .collect();
    }

    entries.sort_by(|a, b| {
        a.plugin_name
            .to_ascii_lowercase()
            .cmp(&b.plugin_name.to_ascii_lowercase())
            .then_with(|| a.file_name.cmp(&b.file_name))
            .then_with(|| a.path.cmp(&b.path))
    });
    entries
}

fn scan_tfl_enhancements_in_dir(
    plugins_dir: &Path,
    source: TflEnhancementSource,
    seen: &mut HashSet<String>,
    out: &mut Vec<TflEnhancementEntry>,
) {
    let vfs = mandrake_common::game_vfs();
    let mut paths: Vec<PathBuf> = vfs
        .list_dir(&plugins_dir.to_string_lossy())
        .into_iter()
        .filter(|p| vfs.is_file(p))
        .map(PathBuf::from)
        .collect();
    paths.sort();

    for path in paths {
        let Some(file_name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        let Some(p_name) = plugin_name(&path) else {
            continue;
        };
        let key = p_name.to_ascii_lowercase();
        if seen.contains(&key) {
            continue;
        }
        let Ok(mut reader) = vfs.open_reader(&path.to_string_lossy()) else {
            continue;
        };
        let Ok(header) = SBMonoHeader::read(&mut reader) else {
            continue;
        };
        if !has_monolith_signature(&header)
            || header.r#type != TYPE_ADDON
            || u32::from_be_bytes(header.checksum) == u32::MAX
        {
            continue;
        }
        if reader.seek(SeekFrom::Start(0)).is_err() {
            continue;
        }
        let Ok(archive) = TagArchive::from_reader(reader) else {
            continue;
        };
        let Some(kind) = classify_myth2_archive(&archive, &p_name) else {
            continue;
        };
        if !kind.is_enhancement() {
            continue;
        }
        let header = archive.header();
        seen.insert(key);
        out.push(TflEnhancementEntry {
            file_name,
            plugin_name: p_name,
            path,
            source,
            kind,
            version: header.version,
            checksum: u32::from_be_bytes(header.checksum),
            file_size: archive.source_len(),
        });
    }
}

pub(super) fn resolve_ci_dir(
    vfs: &dyn mandrake_common::VirtualFileSystem,
    parent: &Path,
    name: &str,
) -> Option<PathBuf> {
    mandrake_common::vfs_find_ci_child_dir(vfs, parent, name)
}

pub fn scan_tfl_plugins(tfl_dir: &Path, myth2_dir: Option<&Path>) -> TflPluginCatalog {
    scan_tfl_plugins_with_enhancements(tfl_dir, myth2_dir, None)
}

pub fn scan_tfl_plugins_with_enhancements(
    tfl_dir: &Path,
    myth2_dir: Option<&Path>,
    enhancements_dir: Option<&Path>,
) -> TflPluginCatalog {
    let vfs = mandrake_common::game_vfs();
    let tags_dir = resolve_ci_dir(vfs, tfl_dir, "tags").unwrap_or_else(|| tfl_dir.join("tags"));
    let mut gor_files = Vec::new();
    let mut seen_paths = HashSet::new();

    for entry in vfs.list_dir(&tags_dir.to_string_lossy()) {
        if !vfs.is_file(&entry) {
            continue;
        }
        let path = PathBuf::from(&entry);
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("gor"))
        {
            continue;
        }
        let Some(file_name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        let Ok(mut reader) = vfs.open_reader(&entry) else {
            continue;
        };
        let file_size = reader.seek(SeekFrom::End(0)).unwrap_or(0);
        let Ok(Some((header, tags))) = read_gor_directory(&mut reader) else {
            continue;
        };
        if !header.holds_its_data(&tags) {
            continue;
        }
        if !seen_paths.insert(path.clone()) {
            continue;
        }
        let is_stock = TFL_STOCK_GOR_FILES
            .iter()
            .any(|stock| file_name.eq_ignore_ascii_case(stock));
        gor_files.push(TflGorEntry {
            file_name,
            path,
            archive_name: header.name,
            tag_count: tags.len(),
            file_size,
            is_stock,
        });
    }

    if let Some(plugins_dir) = resolve_ci_dir(vfs, &tags_dir, "plugins") {
        for entry in vfs.list_dir(&plugins_dir.to_string_lossy()) {
            if !vfs.is_file(&entry) || is_os_metadata_file(&entry) {
                continue;
            }
            let path = PathBuf::from(&entry);
            if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("part"))
            {
                continue;
            }
            let Some(file_name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            let Ok(mut reader) = vfs.open_reader(&entry) else {
                continue;
            };
            let Ok(Some((header, file_size))) = read_gor_header(&mut reader) else {
                continue;
            };
            if !header.is_valid_external_plugin(file_size) {
                continue;
            }
            let Ok(Some((header, tags))) = read_gor_directory(&mut reader) else {
                continue;
            };
            if !header.holds_its_data(&tags) {
                continue;
            }
            if !seen_paths.insert(path.clone()) {
                continue;
            }
            gor_files.push(TflGorEntry {
                file_name,
                path,
                archive_name: header.name,
                tag_count: tags.len(),
                file_size,
                is_stock: false,
            });
        }
    }

    gor_files.sort_by(|a, b| {
        a.file_name
            .to_ascii_lowercase()
            .cmp(&b.file_name.to_ascii_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });

    let local_dir =
        resolve_ci_dir(vfs, &tags_dir, "Local").unwrap_or_else(|| tags_dir.join("Local"));
    let local_loose_file_count = collect_loose_tag_files(&local_dir).len();

    let mut enhancement_packs = Vec::new();
    let mut seen = HashSet::new();
    if let Some(enh_dir) = enhancements_dir {
        scan_tfl_enhancements_in_dir(
            enh_dir,
            TflEnhancementSource::TflDir,
            &mut seen,
            &mut enhancement_packs,
        );
    }
    let tfl_plugins_dir = mandrake_common::vfs_resolve_ci_dir_or_join(vfs, tfl_dir, "plugins");
    scan_tfl_enhancements_in_dir(
        &tfl_plugins_dir,
        TflEnhancementSource::TflDir,
        &mut seen,
        &mut enhancement_packs,
    );
    if let Some(m2_dir) = myth2_dir
        && m2_dir != tfl_dir
    {
        let m2_plugins_dir = mandrake_common::vfs_resolve_ci_dir_or_join(vfs, m2_dir, "plugins");
        scan_tfl_enhancements_in_dir(
            &m2_plugins_dir,
            TflEnhancementSource::Myth2Fallback,
            &mut seen,
            &mut enhancement_packs,
        );
    }
    enhancement_packs.sort_by(|a, b| {
        a.plugin_name
            .to_ascii_lowercase()
            .cmp(&b.plugin_name.to_ascii_lowercase())
            .then_with(|| a.file_name.cmp(&b.file_name))
            .then_with(|| a.path.cmp(&b.path))
    });

    TflPluginCatalog {
        gor_files,
        local_loose_file_count,
        enhancement_packs,
    }
}

pub fn scan_m3_plugins(m3_dir: &Path) -> M3PluginCatalog {
    let vfs = mandrake_common::game_vfs();
    let plugins_dir = mandrake_common::vfs_resolve_ci_dir_or_join(vfs, m3_dir, "plugins");
    let mut paths: Vec<PathBuf> = vfs
        .list_dir(&plugins_dir.to_string_lossy())
        .into_iter()
        .filter(|p| vfs.is_file(p))
        .map(PathBuf::from)
        .collect();
    paths.sort();

    let mut ff_patch_path: Option<PathBuf> = None;
    let mut ballistic_plugin: Option<M3PluginCatalogEntry> = None;
    let mut plugins = Vec::new();

    for path in paths {
        if !path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("tag"))
        {
            continue;
        }
        let Some(file_name) = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToOwned::to_owned)
        else {
            continue;
        };

        let Ok(mut reader) = vfs.open_reader(&path.to_string_lossy()) else {
            continue;
        };
        let file_size = reader.seek(SeekFrom::End(0)).unwrap_or(0);
        if reader.seek(SeekFrom::Start(0)).is_err() {
            continue;
        }
        let Ok(header) = SBMonoHeader::read(&mut reader) else {
            continue;
        };
        if !has_monolith_signature(&header) {
            continue;
        }

        if file_name.eq_ignore_ascii_case(M3_PATCH_ARCHIVE) {
            if file_name == M3_PATCH_ARCHIVE || ff_patch_path.is_none() {
                ff_patch_path = Some(path);
            }
            continue;
        }
        if header.r#type != TYPE_PLUGIN {
            continue;
        }

        let mut map_names = Vec::with_capacity(header.entry_tag_count as usize);
        let mut entries_ok = true;
        for _ in 0..header.entry_tag_count {
            match SBEntryTag::read(&mut reader) {
                Ok(entry) => map_names.push(entry_display_name(&entry)),
                Err(_) => {
                    entries_ok = false;
                    break;
                }
            }
        }
        if !entries_ok {
            continue;
        }

        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&file_name)
            .to_owned();
        let map_count = map_names.len();
        let entry = M3PluginCatalogEntry {
            file_name,
            stem,
            path,
            header_name: header.name_as_str().into_owned(),
            version: header.version,
            checksum: u32::from_be_bytes(header.checksum),
            file_size,
            map_count,
            map_names,
        };

        if entry.file_name.eq_ignore_ascii_case(M3_BALLISTIC_PLUGIN) {
            if ballistic_plugin.is_none() {
                ballistic_plugin = Some(entry);
            }
        } else {
            plugins.push(entry);
        }
    }

    plugins.sort_by(|a, b| {
        a.file_name
            .to_ascii_lowercase()
            .cmp(&b.file_name.to_ascii_lowercase())
            .then_with(|| a.file_name.cmp(&b.file_name))
            .then_with(|| a.path.cmp(&b.path))
    });

    let has_ff_patch = ff_patch_path.is_some();
    let has_ballistic_plugin = ballistic_plugin.is_some();
    let local_loose_tag_count = resolve_local_dir(m3_dir)
        .map(|dir| collect_loose_tag_files(&dir).len())
        .unwrap_or(0);

    M3PluginCatalog {
        has_ff_patch,
        ff_patch_path,
        has_ballistic_plugin,
        ballistic_plugin,
        plugins,
        local_loose_tag_count,
    }
}
