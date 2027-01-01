use std::path::{Path, PathBuf};

use mandrake_common::{M2Error, VirtualFileSystem, vfs_find_ci_child_dir, vfs_find_ci_child_file};

use crate::TagArchive;
use crate::tag_files::is_os_metadata_file;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TflExternalPlugin {
    pub path: PathBuf,
    pub name: String,
    pub checksum: u32,
    pub tag_count: usize,
}

fn tfl_plugin_fallback_name(path: &Path) -> String {
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gor"))
        && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        && !stem.is_empty()
    {
        return stem.to_owned();
    }
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn read_tfl_external_plugin_in_vfs(
    vfs: &dyn VirtualFileSystem,
    path: &Path,
) -> Option<TflExternalPlugin> {
    let entry = path.to_string_lossy();
    if !vfs.is_file(&entry) || is_os_metadata_file(&entry) {
        return None;
    }
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("part"))
    {
        return None;
    }
    let mut reader = vfs.open_reader(&entry).ok()?;
    let (header, file_len) = crate::tfl::gor::read_gor_header(&mut reader).ok()??;
    if !header.is_valid_external_plugin(file_len) {
        return None;
    }
    let (header, tags) = crate::tfl::gor::read_gor_directory(&mut reader).ok()??;
    if !header.holds_its_data(&tags) {
        return None;
    }
    let header_name = header.name.trim();
    let name = if !header_name.is_empty() {
        header_name.to_owned()
    } else {
        tfl_plugin_fallback_name(path)
    };
    Some(TflExternalPlugin {
        path: path.to_path_buf(),
        name,
        checksum: header.checksum,
        tag_count: tags.len(),
    })
}

pub fn tfl_external_plugins(game_dir: &Path) -> Vec<TflExternalPlugin> {
    tfl_external_plugins_in_vfs(mandrake_common::game_vfs(), game_dir)
}

pub fn tfl_external_plugins_in_vfs(
    vfs: &dyn VirtualFileSystem,
    game_dir: &Path,
) -> Vec<TflExternalPlugin> {
    let Some(tags_dir) = vfs_find_ci_child_dir(vfs, game_dir, "tags") else {
        return Vec::new();
    };
    let Some(plugins_dir) = vfs_find_ci_child_dir(vfs, &tags_dir, "plugins") else {
        return Vec::new();
    };
    let mut plugins = Vec::new();
    for entry in vfs.list_dir(&plugins_dir.to_string_lossy()) {
        let path = PathBuf::from(&entry);
        if let Some(plugin) = read_tfl_external_plugin_in_vfs(vfs, &path) {
            plugins.push(plugin);
        }
    }
    plugins.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.path.cmp(&b.path))
    });
    plugins
}

pub fn find_tfl_external_plugin_by_checksum(
    game_dir: &Path,
    checksum: u32,
) -> Option<TflExternalPlugin> {
    find_tfl_external_plugin_by_checksum_in_vfs(mandrake_common::game_vfs(), game_dir, checksum)
}

pub fn find_tfl_external_plugin_by_checksum_in_vfs(
    vfs: &dyn VirtualFileSystem,
    game_dir: &Path,
    checksum: u32,
) -> Option<TflExternalPlugin> {
    tfl_external_plugins_in_vfs(vfs, game_dir)
        .into_iter()
        .find(|plugin| plugin.checksum == checksum)
}

pub fn find_tfl_external_plugin_by_name(game_dir: &Path, name: &str) -> Option<TflExternalPlugin> {
    find_tfl_external_plugin_by_name_in_vfs(mandrake_common::game_vfs(), game_dir, name)
}

pub fn find_tfl_external_plugin_by_name_in_vfs(
    vfs: &dyn VirtualFileSystem,
    game_dir: &Path,
    name: &str,
) -> Option<TflExternalPlugin> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let plugins = tfl_external_plugins_in_vfs(vfs, game_dir);
    if let Some(found) = plugins.iter().find(|p| {
        p.path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case(trimmed))
    }) {
        return Some(found.clone());
    }
    if let Some(found) = plugins.iter().find(|p| {
        p.path
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case(trimmed))
    }) {
        return Some(found.clone());
    }
    if let Some(found) = plugins
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(trimmed))
    {
        return Some(found.clone());
    }
    let candidate = Path::new(trimmed);
    if let Some(found) = plugins.iter().find(|p| p.path == candidate) {
        return Some(found.clone());
    }
    read_tfl_external_plugin_in_vfs(vfs, candidate)
}

fn read_tfl_gor_checksum(
    vfs: &dyn VirtualFileSystem,
    tags_dir: &Path,
    filename: &str,
) -> Result<u32, M2Error> {
    let path = vfs_find_ci_child_file(vfs, tags_dir, filename).ok_or_else(|| {
        M2Error::TagParse(format!("missing {} in {}", filename, tags_dir.display()))
    })?;
    let mut reader = vfs.open_reader(&path.to_string_lossy())?;
    let (header, _) = crate::tfl::gor::read_gor_header(&mut reader)?
        .ok_or_else(|| M2Error::TagParse(format!("invalid .gor header in {}", path.display())))?;
    Ok(header.checksum)
}

pub fn tfl_private_checksum(game_dir: &Path) -> Result<u32, M2Error> {
    tfl_private_checksum_in_vfs(mandrake_common::game_vfs(), game_dir)
}

pub fn tfl_private_checksum_in_vfs(
    vfs: &dyn VirtualFileSystem,
    game_dir: &Path,
) -> Result<u32, M2Error> {
    let tags_dir = vfs_find_ci_child_dir(vfs, game_dir, "tags").ok_or_else(|| {
        M2Error::TagParse(format!("missing tags directory in {}", game_dir.display()))
    })?;
    read_tfl_gor_checksum(vfs, &tags_dir, "PRIVATE.GOR")
}

pub fn tfl_data_checksums(
    game_dir: &Path,
    active_plugin_checksum: Option<u32>,
) -> Result<[u32; 2], M2Error> {
    tfl_data_checksums_in_vfs(
        mandrake_common::game_vfs(),
        game_dir,
        active_plugin_checksum,
    )
}

pub fn tfl_data_checksums_in_vfs(
    vfs: &dyn VirtualFileSystem,
    game_dir: &Path,
    active_plugin_checksum: Option<u32>,
) -> Result<[u32; 2], M2Error> {
    let tags_dir = vfs_find_ci_child_dir(vfs, game_dir, "tags").ok_or_else(|| {
        M2Error::TagParse(format!("missing tags directory in {}", game_dir.display()))
    })?;
    let artsound = read_tfl_gor_checksum(vfs, &tags_dir, "ARTSOUND.GOR")?;
    let tags = read_tfl_gor_checksum(vfs, &tags_dir, "TAGS.GOR")?;
    let plugin = match active_plugin_checksum {
        Some(checksum) => checksum,
        None => read_tfl_gor_checksum(vfs, &tags_dir, "PRIVATE.GOR")?,
    };
    Ok([artsound ^ tags, plugin])
}

pub fn tfl_tag_files(game_dir: &Path) -> Vec<PathBuf> {
    tfl_tag_files_with_plugin(game_dir, None)
}

pub fn tfl_tag_files_with_plugin(game_dir: &Path, plugin_path: Option<&Path>) -> Vec<PathBuf> {
    tfl_tag_files_with_plugin_in_vfs(mandrake_common::game_vfs(), game_dir, plugin_path)
}

pub fn tfl_tag_files_with_plugin_in_vfs(
    vfs: &dyn VirtualFileSystem,
    game_dir: &Path,
    plugin_path: Option<&Path>,
) -> Vec<PathBuf> {
    let dir = vfs_find_ci_child_dir(vfs, game_dir, "tags").unwrap_or_else(|| game_dir.join("tags"));
    let mut gors: Vec<PathBuf> = vfs
        .list_dir(&dir.to_string_lossy())
        .into_iter()
        .map(PathBuf::from)
        .filter(|p| {
            let s = p.to_string_lossy();
            vfs.is_file(&s)
                && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("gor"))
                && vfs
                    .open_reader(&s)
                    .ok()
                    .and_then(|mut f| crate::tfl::gor::read_gor_directory(&mut f).ok().flatten())
                    .is_some_and(|(h, tags)| h.holds_its_data(&tags))
        })
        .collect();
    gors.sort_by_key(|p| p.file_name().map(|n| n.to_ascii_lowercase()));
    if !gors.is_empty()
        && let Some(plugin) = plugin_path
    {
        gors.push(plugin.to_path_buf());
    }
    gors
}

pub fn open_tfl_tags(game_dir: &Path) -> Result<TagArchive, M2Error> {
    open_tfl_tags_with_plugin(game_dir, None)
}

pub fn open_tfl_tags_with_plugin(
    game_dir: &Path,
    plugin_path: Option<&Path>,
) -> Result<TagArchive, M2Error> {
    open_tfl_tags_with_plugin_in_vfs(mandrake_common::game_vfs(), game_dir, plugin_path)
}

pub fn open_tfl_tags_with_plugin_in_vfs(
    vfs: &dyn VirtualFileSystem,
    game_dir: &Path,
    plugin_path: Option<&Path>,
) -> Result<TagArchive, M2Error> {
    let mut files = tfl_tag_files_with_plugin_in_vfs(vfs, game_dir, plugin_path).into_iter();
    let first = files
        .next()
        .ok_or_else(|| M2Error::TagParse(format!("no .gor in {}", game_dir.display())))?;
    let open = |p: &Path| TagArchive::open(vfs, &p.to_string_lossy());
    let mut over = files.map(|p| open(&p)).collect::<Result<Vec<_>, _>>()?;
    let tags_dir =
        vfs_find_ci_child_dir(vfs, game_dir, "tags").unwrap_or_else(|| game_dir.join("tags"));
    let local_dir =
        vfs_find_ci_child_dir(vfs, &tags_dir, "Local").unwrap_or_else(|| tags_dir.join("Local"));
    over.push(crate::tfl::loose::loose_archive_in_vfs(vfs, &local_dir)?);
    Ok(open(&first)?.with_overrides(over))
}

pub const DEFAULT_TFL_DATA_WORDS: [u32; 2] = [0x1841_8fcf, 0x22cb_50e1];
pub const TFL_NO_PLUGIN_CHECKSUM: u32 = u32::MAX;

pub fn find_tfl_plugin(data_dir: &Path, spec: &str) -> Option<TflExternalPlugin> {
    let plugins = tfl_external_plugins(data_dir);
    if let Some(found) = plugins.iter().find(|p| p.name.eq_ignore_ascii_case(spec)) {
        return Some(found.clone());
    }
    if let Some(found) = plugins.iter().find(|p| {
        p.path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case(spec))
            || p.path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case(spec))
    }) {
        return Some(found.clone());
    }
    let hex = spec
        .strip_prefix("0x")
        .or_else(|| spec.strip_prefix("0X"))
        .unwrap_or(spec);
    if let Ok(checksum) = u32::from_str_radix(hex, 16) {
        return plugins.into_iter().find(|p| p.checksum == checksum);
    }
    None
}

pub fn resolve_plugin_for_checksum(
    game_dir: &Path,
    default_plugin_checksum: u32,
    requested_checksum: u32,
) -> Option<Option<PathBuf>> {
    if requested_checksum == TFL_NO_PLUGIN_CHECKSUM {
        return Some(None);
    }
    if let Ok(private) = tfl_private_checksum(game_dir)
        && requested_checksum == private
    {
        return Some(None);
    }
    if let Some(plugin) = find_tfl_external_plugin_by_checksum(game_dir, requested_checksum) {
        return Some(Some(plugin.path));
    }
    if requested_checksum == default_plugin_checksum {
        return Some(None);
    }
    None
}
