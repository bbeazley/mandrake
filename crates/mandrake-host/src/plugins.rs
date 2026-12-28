use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};

use mandrake_common::FourCC;
use mandrake_common::game_options::GAMEPLAY_1_8_5;
use mandrake_net::endpoint::Endpoint;
use mandrake_net::game_description::{GameDescription, MAX_PLUGINS, Plugin, PluginList};
use mandrake_net::game_kind::GameKind;
use mandrake_net::player_data::until_nul;
use mandrake_tag::mesh_links::{CampaignTags, MESH_HEADER_SIZE, MeshLinks, REQUIRED_PLUGINS};
use mandrake_tag::{SBMonoHeader, TagArchive, engine_tag_files};

use crate::capacity::{Policy, PolicyKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomPluginRef {
    pub name: String,
    pub checksum: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapSummary {
    pub mesh: FourCC,
    pub name: String,
    pub mapset: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginListError(pub String);

impl fmt::Display for PluginListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PluginListError {}

#[derive(Debug, Clone)]
pub enum PluginResolutionMode<'a> {
    Configured {
        plugins_dir: &'a Path,
        configured_plugins: &'a [String],
        explicit_plugins: Option<&'a [String]>,
    },
    PreserveActive {
        plugins_dir: &'a Path,
    },
}

pub fn find_tfl_plugin(
    data_dir: &Path,
    spec: &str,
) -> Option<mandrake_tag::tag_files::TflExternalPlugin> {
    mandrake_tag::tag_files::find_tfl_plugin(data_dir, spec)
}

pub(crate) fn strip_myth2_font_codes(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let a = bytes[i];
        let b = bytes.get(i + 1).copied().unwrap_or(0);
        if a == b'|' && b != 0 && b != b'\r' {
            i += 2;
            if b == b'|' {
                out.push(b'|');
            }
            continue;
        }
        out.push(a);
        i += 1;
    }
    out
}

pub fn decode_display_text(raw: &[u8]) -> String {
    let trimmed = until_nul(raw);
    let cleaned = strip_myth2_font_codes(trimmed);
    mandrake_rec::mac_roman::decode(&cleaned).trim().to_owned()
}

struct InstalledMyth2Plugin {
    path: PathBuf,
    plugin_name: String,
    file_name: String,
    file_stem: String,
    header_name: String,
    checksum: u32,
    url: Vec<u8>,
}

fn collect_myth2_plugin_paths(plugins_dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(plugins_dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    paths.sort();
    for dl in mandrake_tag::tag_files::downloaded_plugins() {
        if dl.is_file()
            && !paths
                .iter()
                .any(|p| p == &dl || (p.file_name().is_some() && p.file_name() == dl.file_name()))
        {
            paths.push(dl);
        }
    }
    paths
}

fn scan_installed_myth2_plugins(
    plugins_dir: &Path,
    require_dir: bool,
) -> Result<Vec<InstalledMyth2Plugin>, PluginListError> {
    if require_dir && !plugins_dir.is_dir() {
        return Err(PluginListError(format!(
            "plugins directory {}: not found",
            plugins_dir.display()
        )));
    }
    let paths = collect_myth2_plugin_paths(plugins_dir);
    let mut out = Vec::new();
    for path in paths {
        let Some(plugin_name) = mandrake_tag::tag_files::plugin_name(&path) else {
            continue;
        };
        let Ok(file) = std::fs::File::open(&path) else {
            continue;
        };
        let Ok(archive) = TagArchive::from_reader(Box::new(file)) else {
            continue;
        };
        let header = archive.header();
        if header.r#type != mandrake_tag::tag_files::TYPE_PLUGIN {
            continue;
        }
        if header.signature != SBMonoHeader::SIG_DNG2 && header.signature != SBMonoHeader::SIG_MTH2
        {
            continue;
        }
        let checksum = u32::from_be_bytes(header.checksum);
        if checksum == u32::MAX {
            continue;
        }
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_owned();
        let file_stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_owned();
        let header_name = header.name_as_str().trim().to_owned();
        let url = until_nul(&header.description).to_vec();
        out.push(InstalledMyth2Plugin {
            path,
            plugin_name,
            file_name,
            file_stem,
            header_name,
            checksum,
            url,
        });
    }
    Ok(out)
}

fn find_myth2_plugin_by_spec<'a>(
    installed: &'a [InstalledMyth2Plugin],
    spec: &str,
) -> Option<&'a InstalledMyth2Plugin> {
    installed
        .iter()
        .find(|p| {
            p.plugin_name.eq_ignore_ascii_case(spec) || p.file_name.eq_ignore_ascii_case(spec)
        })
        .or_else(|| {
            installed
                .iter()
                .find(|p| !p.header_name.is_empty() && p.header_name.eq_ignore_ascii_case(spec))
        })
        .or_else(|| {
            installed
                .iter()
                .find(|p| !p.file_stem.is_empty() && p.file_stem.eq_ignore_ascii_case(spec))
        })
}

pub fn resolve_myth2_plugin_list(
    plugins_dir: &Path,
    names: &[String],
) -> Result<PluginList, PluginListError> {
    if names.is_empty() {
        return Ok(mandrake_session::net::plugins_for_map(&[]));
    }
    if names.len() >= MAX_PLUGINS {
        return Err(PluginListError(format!(
            "[game] plugins: at most {} plugins",
            MAX_PLUGINS - 1
        )));
    }
    let installed = scan_installed_myth2_plugins(plugins_dir, true)?;
    let mut resolved = Vec::with_capacity(names.len());
    for spec in names {
        let found = find_myth2_plugin_by_spec(&installed, spec).ok_or_else(|| {
            PluginListError(format!(
                "plugin {spec:?}: not found in {}",
                plugins_dir.display()
            ))
        })?;
        resolved.push(Plugin {
            checksum: found.checksum,
            name: mandrake_rec::mac_roman::encode(&found.plugin_name),
            url: found.url.clone(),
        });
    }
    let list = mandrake_session::net::plugins_for_map(&resolved);
    if PluginList::read(&list.to_bytes()).ok().as_ref() != Some(&list) {
        return Err(PluginListError(
            "[game] plugins: plugin list does not fit in a game description".to_owned(),
        ));
    }
    Ok(list)
}

pub fn resolve_m3_plugin_list(
    plugins_dir: &Path,
    names: &[String],
) -> Result<PluginList, PluginListError> {
    if names.is_empty() {
        return Ok(PluginList::default());
    }
    if names.len() >= MAX_PLUGINS {
        return Err(PluginListError(format!(
            "[game] plugins: at most {} plugins",
            MAX_PLUGINS - 1
        )));
    }
    let mut paths: Vec<PathBuf> = std::fs::read_dir(plugins_dir)
        .map_err(|e| {
            PluginListError(format!(
                "Myth III plugins directory {}: {e}",
                plugins_dir.display()
            ))
        })?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    paths.sort();

    struct InstalledM3 {
        file_name: String,
        stem: String,
        header_name: String,
        checksum: u32,
    }
    let mut installed = Vec::new();
    for path in paths {
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
            continue;
        };
        if file_name.starts_with('.') {
            continue;
        }
        let Ok(mut file) = std::fs::File::open(&path) else {
            continue;
        };
        let Ok(header) = SBMonoHeader::read(&mut file) else {
            continue;
        };
        if header.signature != SBMonoHeader::SIG_DNG2
            || header.r#type != mandrake_tag::tag_files::TYPE_PLUGIN
        {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&file_name)
            .to_owned();
        let header_name = header.name_as_str().trim().to_owned();
        let checksum = u32::from_be_bytes(header.checksum);
        installed.push(InstalledM3 {
            file_name,
            stem,
            header_name,
            checksum,
        });
    }

    let mut resolved = Vec::with_capacity(names.len());
    for spec in names {
        let found = installed
            .iter()
            .find(|p| p.file_name.eq_ignore_ascii_case(spec))
            .or_else(|| installed.iter().find(|p| p.stem.eq_ignore_ascii_case(spec)))
            .or_else(|| {
                installed
                    .iter()
                    .find(|p| !p.header_name.is_empty() && p.header_name.eq_ignore_ascii_case(spec))
            })
            .ok_or_else(|| {
                PluginListError(format!(
                    "Myth III plugin {spec:?}: not found in {}",
                    plugins_dir.display()
                ))
            })?;
        resolved.push(Plugin {
            checksum: found.checksum,
            name: found.file_name.as_bytes().to_vec(),
            url: Vec::new(),
        });
    }
    let list = PluginList(resolved);
    if PluginList::read(&list.to_bytes()).ok().as_ref() != Some(&list) {
        return Err(PluginListError(
            "[game] plugins: plugin list does not fit in a game description".to_owned(),
        ));
    }
    Ok(list)
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
pub fn sync_host_peer_plugins(
    game_dir: &Path,
    kind: GameKind,
    allow_peer_uploads: bool,
    max_plugin_bytes: u64,
    offered_plugins: Option<&[String]>,
    cache: &mandrake_net::plugin_transfer::HostPluginHashCache,
    endpoint: &Endpoint,
    description: &GameDescription,
) -> Vec<RoomPluginRef> {
    endpoint.set_peer_plugin_config(mandrake_net::plugin_transfer::PeerPluginServerConfig {
        allow_peer_uploads,
        max_plugin_bytes,
        ..mandrake_net::plugin_transfer::PeerPluginServerConfig::default()
    });
    let mut room_refs = Vec::new();
    let mut peer_shared = Vec::new();
    let mut active_list = description.plugins.clone();
    active_list.remove_gameplay_versions();
    for p in &active_list.0 {
        if p.checksum == 0
            || p.checksum == u32::MAX
            || mandrake_session::net::is_built_in_plugin_name(p.checksum, &p.name)
        {
            continue;
        }
        let raw_name = mandrake_rec::mac_roman::decode(until_nul(&p.name));
        let Ok(clean_name) =
            mandrake_common::plugin_registry::sanitize_peer_plugin_filename(&raw_name)
        else {
            continue;
        };
        if let Some(allow) = offered_plugins
            && !allow.iter().any(|a| a.eq_ignore_ascii_case(&clean_name))
        {
            continue;
        }
        room_refs.push(RoomPluginRef {
            name: clean_name.clone(),
            checksum: p.checksum,
        });
        if allow_peer_uploads
            && kind == GameKind::Myth2
            && !mandrake_session::m3_in_m2::is_m3_virtual_net_plugin(p)
        {
            let files = engine_tag_files(game_dir, &[clean_name.as_str()]);
            if files.missing_plugins.is_empty()
                && let Some(path) = files.paths.last()
                && let Ok(file) = std::fs::File::open(path)
                && mandrake_tag::plugin_catalog::verify_myth2_plugin_reader(
                    Box::new(file),
                    &clean_name,
                    Some(p.checksum),
                    max_plugin_bytes,
                )
                .is_ok_and(|v| v.header_type == mandrake_tag::tag_files::TYPE_PLUGIN)
                && let Ok(shared) =
                    cache.load_shared_plugin(clean_name, p.checksum, path.clone(), max_plugin_bytes)
            {
                peer_shared.push(shared);
            }
        }
    }
    endpoint.set_peer_shared_plugins(peer_shared);
    room_refs
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
pub fn sync_host_endpoint_peer_plugins(
    game_dir: &Path,
    kind: GameKind,
    allow_peer_uploads: bool,
    max_plugin_bytes: u64,
    offered_plugins: Option<&[String]>,
    cache: &mandrake_net::plugin_transfer::HostPluginHashCache,
    endpoint: &Endpoint,
    description: Option<&GameDescription>,
) -> Vec<RoomPluginRef> {
    let owned_desc;
    let desc = match description {
        Some(d) => d,
        None => match endpoint.as_host() {
            Some(host) => {
                owned_desc = host.lobby().description().clone();
                &owned_desc
            }
            None => {
                endpoint.set_peer_plugin_config(
                    mandrake_net::plugin_transfer::PeerPluginServerConfig {
                        allow_peer_uploads,
                        max_plugin_bytes,
                        ..mandrake_net::plugin_transfer::PeerPluginServerConfig::default()
                    },
                );
                endpoint.set_peer_shared_plugins(Vec::new());
                return Vec::new();
            }
        },
    };
    sync_host_peer_plugins(
        game_dir,
        kind,
        allow_peer_uploads,
        max_plugin_bytes,
        offered_plugins,
        cache,
        endpoint,
        desc,
    )
}

pub fn validate_lobby_description(
    game_dir: &Path,
    policy: &Policy,
    description: &GameDescription,
) -> Result<Vec<u8>, String> {
    match policy.kind {
        PolicyKind::Myth2 => {
            mandrake_session::lobby_validation::check_description_with_name_and_m3(
                game_dir,
                description,
                policy.m3_in_m2_catalog.as_deref(),
            )
        }
        PolicyKind::Tfl(words) => {
            mandrake_session::lobby_validation::check_tfl_description_with_name(
                game_dir,
                words,
                description,
            )
        }
        PolicyKind::Myth3(checksum) => {
            mandrake_session::lobby_validation::check_m3_description_with_name(
                game_dir,
                checksum,
                description,
            )
        }
    }
}

fn find_default_maps_plugin(game_dir: &Path, target_mesh: FourCC) -> Option<Plugin> {
    let files = engine_tag_files(game_dir, &[mandrake_session::catalog::DEFAULT_MAPS]);
    if !files.missing_plugins.is_empty() {
        return None;
    }
    let path = files.paths.last()?;
    let file = std::fs::File::open(path).ok()?;
    let archive = TagArchive::from_reader(Box::new(file)).ok()?;
    archive.find_tag_by_id(FourCC::new(*b"mesh"), target_mesh)?;
    let header = archive.header();
    let plugin_name = mandrake_tag::tag_files::plugin_name(path)
        .map(|n| mandrake_rec::mac_roman::encode(&n))
        .unwrap_or_else(|| mandrake_session::catalog::DEFAULT_MAPS.as_bytes().to_vec());
    Some(Plugin {
        checksum: u32::from_be_bytes(header.checksum),
        name: plugin_name,
        url: until_nul(&header.description).to_vec(),
    })
}

fn set_myth2_plugins(d: &mut GameDescription, plugins: &[Plugin]) -> bool {
    let list = PluginList::for_entry_point(Some(GAMEPLAY_1_8_5 as i16), plugins);
    if PluginList::read(&list.to_bytes()).ok().as_ref() != Some(&list) {
        return false;
    }
    d.plugins = list;
    d.parameters.plugin_count = d.plugins.0.len() as u16;
    true
}

fn classify_active_myth2_plugins(
    game_dir: &Path,
    policy: &Policy,
    d: &GameDescription,
    target_mesh: FourCC,
) -> (Vec<Plugin>, bool, bool) {
    let mut active = d.plugins.clone();
    active.remove_gameplay_versions();
    let mut non_map = Vec::new();
    let mut has_map_plugin = false;
    let mut active_provides_target = false;
    for p in active.0 {
        if p.name.is_empty() || p.checksum == u32::MAX {
            continue;
        }
        if mandrake_session::m3_in_m2::is_m3_virtual_net_plugin(&p) {
            has_map_plugin = true;
            if let Some(cat) = policy.m3_in_m2_catalog.as_deref()
                && cat.mapsets.iter().any(|ms| {
                    ms.plugin.checksum == p.checksum && ms.maps.iter().any(|m| m.id == target_mesh)
                })
            {
                active_provides_target = true;
            }
            continue;
        }
        let decoded = mandrake_rec::mac_roman::decode(until_nul(&p.name));
        if decoded.eq_ignore_ascii_case(mandrake_session::catalog::DEFAULT_MAPS) {
            has_map_plugin = true;
            if find_default_maps_plugin(game_dir, target_mesh).is_some() {
                active_provides_target = true;
            }
            continue;
        }
        let files = engine_tag_files(game_dir, &[decoded.as_str()]);
        let archive = if files.missing_plugins.is_empty() {
            files.paths.last().and_then(|path| {
                std::fs::File::open(path)
                    .ok()
                    .and_then(|f| TagArchive::from_reader(Box::new(f)).ok())
            })
        } else {
            None
        };
        match archive {
            Some(arch) => {
                let has_any_mesh = arch
                    .list_tags()
                    .iter()
                    .any(|e| e.tag_type == FourCC::new(*b"mesh"));
                if !has_any_mesh {
                    non_map.push(p);
                } else {
                    has_map_plugin = true;
                    if arch
                        .find_tag_by_id(FourCC::new(*b"mesh"), target_mesh)
                        .is_some()
                    {
                        active_provides_target = true;
                    }
                }
            }
            None => {
                has_map_plugin = true;
            }
        }
    }
    (non_map, has_map_plugin, active_provides_target)
}

fn find_installed_myth2_map_plugins(
    plugins_dir: &Path,
    target_mesh: FourCC,
) -> Result<Vec<(String, Vec<Plugin>)>, String> {
    let installed = scan_installed_myth2_plugins(plugins_dir, false).map_err(|e| e.to_string())?;
    let mut matches: Vec<(String, Vec<Plugin>)> = Vec::new();
    let mut seen = BTreeSet::new();
    for cand in &installed {
        if cand
            .plugin_name
            .eq_ignore_ascii_case(mandrake_session::catalog::DEFAULT_MAPS)
            || mandrake_common::plugin_registry::is_protected_stock_archive_name(&cand.plugin_name)
        {
            continue;
        }
        let key = (cand.plugin_name.to_ascii_lowercase(), cand.checksum);
        if !seen.insert(key) {
            continue;
        }
        let Ok(file) = std::fs::File::open(&cand.path) else {
            continue;
        };
        let Ok(archive) = TagArchive::from_reader(Box::new(file)) else {
            continue;
        };
        if archive
            .find_tag_by_id(FourCC::new(*b"mesh"), target_mesh)
            .is_none()
        {
            continue;
        }
        let mut chain = Vec::new();
        for &(mappack, tagset) in &REQUIRED_PLUGINS {
            if cand.plugin_name.eq_ignore_ascii_case(mappack)
                && let Some(req) = find_myth2_plugin_by_spec(&installed, tagset)
            {
                chain.push(Plugin {
                    checksum: req.checksum,
                    name: mandrake_rec::mac_roman::encode(&req.plugin_name),
                    url: req.url.clone(),
                });
            }
        }
        chain.push(Plugin {
            checksum: cand.checksum,
            name: mandrake_rec::mac_roman::encode(&cand.plugin_name),
            url: cand.url.clone(),
        });
        matches.push((cand.plugin_name.clone(), chain));
    }
    Ok(matches)
}

fn tfl_plugin_mesh_info(path: &Path, target_mesh: FourCC) -> (bool, bool) {
    let Ok(mut reader) = mandrake_common::game_vfs().open_reader(&path.to_string_lossy()) else {
        return (false, false);
    };
    let Ok(Some((_, tags))) = mandrake_tag::tfl::gor::read_gor_directory(&mut reader) else {
        return (false, false);
    };
    let mesh_group = FourCC::new(*b"mesh");
    let mut has_any = false;
    let mut has_target = false;
    for t in tags {
        if t.group == mesh_group {
            has_any = true;
            if t.id == target_mesh {
                has_target = true;
            }
        }
    }
    (has_any, has_target)
}

pub fn resolve_plugins_for_target_map(
    game_dir: &Path,
    policy: &Policy,
    mode: PluginResolutionMode<'_>,
    d: &mut GameDescription,
) -> Result<(), String> {
    let target_mesh = FourCC::new(d.parameters.mesh);
    match policy.kind {
        PolicyKind::Myth2 => match mode {
            PluginResolutionMode::Configured {
                plugins_dir,
                configured_plugins,
                explicit_plugins,
            } => {
                if let Some(names) = explicit_plugins {
                    let list =
                        resolve_myth2_plugin_list(plugins_dir, names).map_err(|e| e.to_string())?;
                    d.plugins = list;
                    d.parameters.plugin_count = d.plugins.0.len() as u16;
                    return Ok(());
                }
                let base_list = if configured_plugins.is_empty() {
                    mandrake_session::net::plugins_for_map(&[])
                } else {
                    resolve_myth2_plugin_list(plugins_dir, configured_plugins)
                        .map_err(|e| e.to_string())?
                };
                d.plugins = base_list;
                d.parameters.plugin_count = d.plugins.0.len() as u16;
                if mandrake_session::lobby_validation::check_description_with_name(game_dir, d)
                    .is_ok()
                {
                    return Ok(());
                }
                let base_extra: Vec<Plugin> = d
                    .plugins
                    .0
                    .iter()
                    .filter(|p| !p.name.is_empty() && p.checksum != u32::MAX)
                    .cloned()
                    .collect();
                if let Some(default_maps_plugin) = find_default_maps_plugin(game_dir, target_mesh) {
                    let mut extra = base_extra.clone();
                    extra.push(default_maps_plugin);
                    if set_myth2_plugins(d, &extra)
                        && mandrake_session::lobby_validation::check_description_with_name(
                            game_dir, d,
                        )
                        .is_ok()
                    {
                        return Ok(());
                    }
                }
                if let Some(catalog) = policy.m3_in_m2_catalog.as_deref()
                    && let Some(mapset) = catalog
                        .mapsets
                        .iter()
                        .find(|ms| ms.maps.iter().any(|m| m.id == target_mesh))
                {
                    let virtual_plugin =
                        mandrake_session::m3_in_m2::virtual_plugin_for_mapset(mapset);
                    let mut extra = base_extra;
                    extra.push(virtual_plugin);
                    let _ = set_myth2_plugins(d, &extra);
                }
                Ok(())
            }
            PluginResolutionMode::PreserveActive { plugins_dir } => {
                let (non_map_plugins, has_map_plugin, active_provides_target) =
                    classify_active_myth2_plugins(game_dir, policy, d, target_mesh);
                if (active_provides_target || !has_map_plugin)
                    && validate_lobby_description(game_dir, policy, d).is_ok()
                {
                    return Ok(());
                }

                let saved = d.plugins.clone();
                if set_myth2_plugins(d, &non_map_plugins)
                    && validate_lobby_description(game_dir, policy, d).is_ok()
                {
                    return Ok(());
                }
                if !non_map_plugins.is_empty()
                    && set_myth2_plugins(d, &[])
                    && validate_lobby_description(game_dir, policy, d).is_ok()
                {
                    return Ok(());
                }

                if let Some(default_maps_plugin) = find_default_maps_plugin(game_dir, target_mesh) {
                    let mut extra = non_map_plugins.clone();
                    extra.push(default_maps_plugin.clone());
                    if set_myth2_plugins(d, &extra)
                        && validate_lobby_description(game_dir, policy, d).is_ok()
                    {
                        return Ok(());
                    }
                    if set_myth2_plugins(d, &[default_maps_plugin])
                        && validate_lobby_description(game_dir, policy, d).is_ok()
                    {
                        return Ok(());
                    }
                }

                if let Some(catalog) = policy.m3_in_m2_catalog.as_deref()
                    && let Some(mapset) = catalog
                        .mapsets
                        .iter()
                        .find(|ms| ms.maps.iter().any(|m| m.id == target_mesh))
                {
                    let virtual_plugin =
                        mandrake_session::m3_in_m2::virtual_plugin_for_mapset(mapset);
                    let mut extra = non_map_plugins.clone();
                    extra.push(virtual_plugin.clone());
                    if set_myth2_plugins(d, &extra)
                        && validate_lobby_description(game_dir, policy, d).is_ok()
                    {
                        return Ok(());
                    }
                    if set_myth2_plugins(d, &[virtual_plugin])
                        && validate_lobby_description(game_dir, policy, d).is_ok()
                    {
                        return Ok(());
                    }
                }

                let matches = find_installed_myth2_map_plugins(plugins_dir, target_mesh)?;
                if matches.len() > 1 {
                    d.plugins = saved;
                    d.parameters.plugin_count = d.plugins.0.len() as u16;
                    let names: Vec<&str> = matches.iter().map(|(n, _)| n.as_str()).collect();
                    return Err(format!(
                        "the map {target_mesh} is in multiple installed plugins ({})",
                        names.join(", ")
                    ));
                }
                if let Some((_, chain)) = matches.into_iter().next() {
                    let mut combined = non_map_plugins.clone();
                    for p in &chain {
                        if !combined.iter().any(|existing| {
                            existing.checksum == p.checksum && existing.name == p.name
                        }) {
                            combined.push(p.clone());
                        }
                    }
                    if set_myth2_plugins(d, &combined)
                        && validate_lobby_description(game_dir, policy, d).is_ok()
                    {
                        return Ok(());
                    }
                    if set_myth2_plugins(d, &chain) {
                        return Ok(());
                    }
                }

                let _ = set_myth2_plugins(d, &non_map_plugins);
                Ok(())
            }
        },
        PolicyKind::Tfl(words) => match mode {
            PluginResolutionMode::Configured {
                explicit_plugins, ..
            } => {
                if let Some(names) = explicit_plugins {
                    if names.len() > 1 {
                        return Err(
                            "TFL supports at most 1 external plugin per map rotation entry"
                                .to_owned(),
                        );
                    }
                    let plugin = match names.first() {
                        Some(spec) => Some(find_tfl_plugin(game_dir, spec).ok_or_else(|| {
                            format!("the TFL plugin {spec:?} isn't on the server")
                        })?),
                        None => None,
                    };
                    let next_words = mandrake_tag::tag_files::tfl_data_checksums(
                        game_dir,
                        plugin.as_ref().map(|p| p.checksum),
                    )
                    .unwrap_or_else(|_| {
                        [
                            words[0],
                            plugin.map_or(mandrake_tag::tag_files::TFL_NO_PLUGIN_CHECKSUM, |p| {
                                p.checksum
                            }),
                        ]
                    });
                    d.foundation_checksum = !next_words[0];
                    d.field_230 = next_words[1];
                    return Ok(());
                }
                d.foundation_checksum = !words[0];
                d.field_230 = words[1];
                if validate_lobby_description(game_dir, policy, d).is_ok() {
                    return Ok(());
                }
                for cand in mandrake_tag::tag_files::tfl_external_plugins(game_dir) {
                    if mandrake_session::lobby_validation::tfl_mesh_name_with_plugin(
                        game_dir,
                        Some(&cand.path),
                        target_mesh,
                    )
                    .is_some()
                    {
                        d.field_230 = cand.checksum;
                        break;
                    }
                }
                Ok(())
            }
            PluginResolutionMode::PreserveActive { .. } => {
                d.foundation_checksum = !words[0];
                let prev_plugin = d.field_230;
                if prev_plugin != words[1]
                    && let Ok(Some(active_path)) =
                        mandrake_session::lobby_validation::resolve_tfl_plugin_for_checksum(
                            game_dir,
                            words[1],
                            prev_plugin,
                        )
                {
                    let (has_any_mesh, has_target) =
                        tfl_plugin_mesh_info(&active_path, target_mesh);
                    if (has_target || !has_any_mesh)
                        && validate_lobby_description(game_dir, policy, d).is_ok()
                    {
                        return Ok(());
                    }
                }
                d.field_230 = words[1];
                if validate_lobby_description(game_dir, policy, d).is_ok() {
                    return Ok(());
                }
                let mut matches = Vec::new();
                for cand in mandrake_tag::tag_files::tfl_external_plugins(game_dir) {
                    let (_, has_target) = tfl_plugin_mesh_info(&cand.path, target_mesh);
                    if has_target
                        || mandrake_session::lobby_validation::tfl_mesh_name_with_plugin(
                            game_dir,
                            Some(&cand.path),
                            target_mesh,
                        )
                        .is_some()
                    {
                        matches.push(cand);
                    }
                }
                if matches.len() > 1 {
                    d.field_230 = prev_plugin;
                    return Err(format!(
                        "the map {target_mesh} is in multiple installed TFL plugins"
                    ));
                }
                if let Some(cand) = matches.into_iter().next() {
                    d.field_230 = cand.checksum;
                }
                Ok(())
            }
        },
        PolicyKind::Myth3(_) => match mode {
            PluginResolutionMode::Configured {
                plugins_dir,
                configured_plugins,
                explicit_plugins,
            } => {
                if let Some(names) = explicit_plugins {
                    let list =
                        resolve_m3_plugin_list(plugins_dir, names).map_err(|e| e.to_string())?;
                    d.plugins = list;
                    d.parameters.plugin_count = d.plugins.0.len() as u16;
                    return Ok(());
                }
                if !configured_plugins.is_empty() {
                    let list = resolve_m3_plugin_list(plugins_dir, configured_plugins)
                        .map_err(|e| e.to_string())?;
                    d.plugins = list;
                    d.parameters.plugin_count = d.plugins.0.len() as u16;
                }
                if validate_lobby_description(game_dir, policy, d).is_ok() {
                    return Ok(());
                }
                d.plugins = PluginList::default();
                d.parameters.plugin_count = 0;
                if validate_lobby_description(game_dir, policy, d).is_ok() {
                    return Ok(());
                }
                let vfs = mandrake_common::game_vfs();
                for plugin in mandrake_tag::m3::m3_installed_plugins(game_dir) {
                    let has_mesh = plugin.entry_tags.iter().any(|e| e.tag_id == target_mesh)
                        || TagArchive::open(vfs, &plugin.path.to_string_lossy())
                            .ok()
                            .is_some_and(|a| {
                                a.find_tag_by_id(FourCC::new(*b"mesh"), target_mesh)
                                    .is_some()
                            });
                    if has_mesh {
                        d.plugins = PluginList(vec![Plugin {
                            checksum: u32::from_be_bytes(plugin.header.checksum),
                            name: plugin.file_name.into_bytes(),
                            url: Vec::new(),
                        }]);
                        d.parameters.plugin_count = 1;
                        break;
                    }
                }
                Ok(())
            }
            PluginResolutionMode::PreserveActive { .. } => {
                let vfs = mandrake_common::game_vfs();
                let installed = mandrake_tag::m3::m3_installed_plugins(game_dir);
                let mut active = d.plugins.clone();
                active.remove_gameplay_versions();
                let mut non_map = Vec::new();
                let mut has_map_plugin = false;
                let mut active_provides_target = false;
                for p in active.0 {
                    let name = String::from_utf8_lossy(until_nul(&p.name)).into_owned();
                    let found = installed.iter().find(|info| info.matches_name(&name));
                    let archive = found
                        .and_then(|info| TagArchive::open(vfs, &info.path.to_string_lossy()).ok());
                    match archive {
                        Some(arch) => {
                            let has_any_mesh = arch
                                .list_tags()
                                .iter()
                                .any(|e| e.tag_type == FourCC::new(*b"mesh"));
                            if !has_any_mesh {
                                non_map.push(p);
                            } else {
                                has_map_plugin = true;
                                if arch
                                    .find_tag_by_id(FourCC::new(*b"mesh"), target_mesh)
                                    .is_some()
                                {
                                    active_provides_target = true;
                                }
                            }
                        }
                        None => {
                            has_map_plugin = true;
                        }
                    }
                }
                if (active_provides_target || !has_map_plugin)
                    && validate_lobby_description(game_dir, policy, d).is_ok()
                {
                    return Ok(());
                }

                let saved = d.plugins.clone();
                d.plugins = PluginList(non_map.clone());
                d.parameters.plugin_count = d.plugins.0.len() as u16;
                if validate_lobby_description(game_dir, policy, d).is_ok() {
                    return Ok(());
                }
                if !non_map.is_empty() {
                    d.plugins = PluginList::default();
                    d.parameters.plugin_count = 0;
                    if validate_lobby_description(game_dir, policy, d).is_ok() {
                        return Ok(());
                    }
                }

                let mut matches = Vec::new();
                for plugin in installed {
                    let has_mesh = plugin.entry_tags.iter().any(|e| e.tag_id == target_mesh)
                        || TagArchive::open(vfs, &plugin.path.to_string_lossy())
                            .ok()
                            .is_some_and(|a| {
                                a.find_tag_by_id(FourCC::new(*b"mesh"), target_mesh)
                                    .is_some()
                            });
                    if has_mesh {
                        matches.push(Plugin {
                            checksum: u32::from_be_bytes(plugin.header.checksum),
                            name: plugin.file_name.into_bytes(),
                            url: Vec::new(),
                        });
                    }
                }
                if matches.len() > 1 {
                    d.plugins = saved;
                    d.parameters.plugin_count = d.plugins.0.len() as u16;
                    return Err(format!(
                        "the map {target_mesh} is in multiple installed Myth III plugins"
                    ));
                }
                if let Some(map_plugin) = matches.into_iter().next() {
                    let mut combined = non_map.clone();
                    combined.push(map_plugin.clone());
                    let list = PluginList(combined);
                    if PluginList::read(&list.to_bytes()).ok().as_ref() == Some(&list) {
                        d.plugins = list;
                        d.parameters.plugin_count = d.plugins.0.len() as u16;
                        if validate_lobby_description(game_dir, policy, d).is_ok() {
                            return Ok(());
                        }
                    }
                    d.plugins = PluginList(vec![map_plugin]);
                    d.parameters.plugin_count = 1;
                    return Ok(());
                }

                d.plugins = PluginList(non_map);
                d.parameters.plugin_count = d.plugins.0.len() as u16;
                Ok(())
            }
        },
    }
}

fn sanitize_map_label(raw: &[u8]) -> String {
    let decoded = decode_display_text(raw);
    decoded
        .chars()
        .map(|c| match c {
            '[' => '(',
            ']' => ')',
            '|' => '/',
            other => other,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

fn push_unique_map(
    all: &mut Vec<MapSummary>,
    seen_meshes: &mut BTreeSet<[u8; 4]>,
    mesh: FourCC,
    name_bytes: &[u8],
    mapset_bytes: &[u8],
) {
    if !seen_meshes.insert(mesh.0) {
        return;
    }
    let name = sanitize_map_label(name_bytes);
    let mapset = sanitize_map_label(mapset_bytes);
    all.push(MapSummary { mesh, name, mapset });
}

pub fn list_installed_multiplayer_maps(
    game_dir: &Path,
    policy: &Policy,
    active_description: Option<&GameDescription>,
    filter: Option<&str>,
) -> Vec<MapSummary> {
    let mut all = Vec::new();
    let mut seen_meshes = BTreeSet::new();

    match policy.kind {
        PolicyKind::Myth2 => {
            let tags = CampaignTags::open(game_dir);
            let mut catalog = mandrake_session::catalog::Catalog::from_tags(&tags);
            catalog.replace_m3_mapsets(policy.m3_in_m2_catalog.as_deref());
            let mut installed: Vec<Plugin> = tags
                .plugins
                .iter()
                .map(|p| Plugin {
                    checksum: p.checksum as u32,
                    name: mandrake_rec::mac_roman::encode(&p.name),
                    url: Vec::new(),
                })
                .collect();
            installed.extend(catalog.m3_virtual_plugins.iter().cloned());
            let sets = mandrake_session::net::net_mapsets(
                &catalog.net_mapsets,
                &installed,
                mandrake_session::catalog::ENTRY_NET_MASK,
                &catalog.net_max_teams,
            );
            for set in &sets {
                for map in &set.maps {
                    push_unique_map(
                        &mut all,
                        &mut seen_meshes,
                        map.mesh,
                        &map.name.0,
                        &set.name.0,
                    );
                }
            }
            for dl in mandrake_tag::tag_files::downloaded_plugins() {
                if !dl.is_file() {
                    continue;
                }
                let Some(plugin_name) = mandrake_tag::tag_files::plugin_name(&dl) else {
                    continue;
                };
                let Ok(file) = std::fs::File::open(&dl) else {
                    continue;
                };
                let Ok(archive) = TagArchive::from_reader(Box::new(file)) else {
                    continue;
                };
                if archive.header().r#type != mandrake_tag::tag_files::TYPE_PLUGIN {
                    continue;
                }
                for entry in archive.entry_tags() {
                    let Some(tag) = archive.find_tag_by_id(FourCC::new(*b"mesh"), entry.tag_id)
                    else {
                        continue;
                    };
                    let Ok(hdr) = archive.read_tag_prefix(tag, MESH_HEADER_SIZE) else {
                        continue;
                    };
                    let Some(links) = MeshLinks::from_header(&hdr) else {
                        continue;
                    };
                    if links.flags & mandrake_session::catalog::ENTRY_NET_MASK == 0 {
                        continue;
                    }
                    let mut raw_name = entry.display_name.to_vec();
                    raw_name.extend_from_slice(&entry.description);
                    push_unique_map(
                        &mut all,
                        &mut seen_meshes,
                        entry.tag_id,
                        &raw_name,
                        plugin_name.as_bytes(),
                    );
                }
            }
        }
        PolicyKind::Tfl(words) => {
            if let Ok(archive) = mandrake_tag::tag_files::open_tfl_tags(game_dir) {
                let base_set =
                    mandrake_session::tfl::net_mapset(&archive, b"Myth: The Fallen Lords");
                for entry in &base_set.entries {
                    push_unique_map(
                        &mut all,
                        &mut seen_meshes,
                        entry.mesh,
                        &entry.name.0,
                        &base_set.name.0,
                    );
                }
            }
            let mut ext_plugins = mandrake_tag::tag_files::tfl_external_plugins(game_dir);
            if let Some(d) = active_description
                && d.field_230 != words[1]
            {
                ext_plugins.sort_by_key(|p| u8::from(p.checksum != d.field_230));
            }
            for plugin in ext_plugins {
                let (_, _) = tfl_plugin_mesh_info(&plugin.path, FourCC([0; 4]));
                let Ok(mut reader) =
                    mandrake_common::game_vfs().open_reader(&plugin.path.to_string_lossy())
                else {
                    continue;
                };
                let Ok(Some((_, dir_tags))) =
                    mandrake_tag::tfl::gor::read_gor_directory(&mut reader)
                else {
                    continue;
                };
                let plugin_meshes: BTreeSet<FourCC> = dir_tags
                    .into_iter()
                    .filter(|t| t.group == FourCC::new(*b"mesh"))
                    .map(|t| t.id)
                    .collect();
                if plugin_meshes.is_empty() {
                    continue;
                }
                let Ok(archive) = mandrake_tag::tag_files::open_tfl_tags_with_plugin(
                    game_dir,
                    Some(&plugin.path),
                ) else {
                    continue;
                };
                let set = mandrake_session::tfl::net_mapset(&archive, plugin.name.as_bytes());
                for entry in &set.entries {
                    if plugin_meshes.contains(&entry.mesh) {
                        push_unique_map(
                            &mut all,
                            &mut seen_meshes,
                            entry.mesh,
                            &entry.name.0,
                            &set.name.0,
                        );
                    }
                }
            }
        }
        PolicyKind::Myth3(_) => {
            if let Ok(archive) = mandrake_tag::m3::open_m3_tags(game_dir) {
                let base_set = mandrake_session::m3::m3_net_mapset(
                    &archive,
                    mandrake_session::m3::M3_BASE_MAPSET_NAME,
                );
                for entry in &base_set.entries {
                    push_unique_map(
                        &mut all,
                        &mut seen_meshes,
                        entry.mesh,
                        &entry.name.0,
                        &base_set.name.0,
                    );
                }
            }
            let (plugin_sets, _) = mandrake_session::m3::m3_plugin_net_mapsets(game_dir);
            for set in &plugin_sets {
                for entry in &set.entries {
                    push_unique_map(
                        &mut all,
                        &mut seen_meshes,
                        entry.mesh,
                        &entry.name.0,
                        &set.name.0,
                    );
                }
            }
        }
    }

    if let Some(d) = active_description {
        let active_mesh = FourCC::new(d.parameters.mesh);
        if !seen_meshes.contains(&active_mesh.0)
            && validate_lobby_description(game_dir, policy, d).is_ok()
        {
            push_unique_map(
                &mut all,
                &mut seen_meshes,
                active_mesh,
                &d.map_name,
                b"Active",
            );
        }
    }

    let Some(q) = filter.map(str::trim).filter(|q| !q.is_empty()) else {
        return all;
    };
    let needle = q.to_ascii_lowercase();
    all.into_iter()
        .filter(|m| {
            let tag = String::from_utf8_lossy(&m.mesh.0).to_ascii_lowercase();
            tag.contains(&needle)
                || m.name.to_ascii_lowercase().contains(&needle)
                || m.mapset.to_ascii_lowercase().contains(&needle)
        })
        .collect()
}
