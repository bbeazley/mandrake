use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail};
use mandrake_common::{FourCC, NativeVfs};
use mandrake_m3_in_m2::{M3MapsetCatalog, discover_m3_assets};
use mandrake_net::endpoint::{Host, HostOptions};
use mandrake_net::game_description::{GameDescription, Plugin, PluginList};
use mandrake_net::game_kind::GameKind;
use mandrake_net::player_data::{JoinRequest, PlayerData};
use mandrake_net::tfl::DataChecksums;
use mandrake_rec::writer::NewGameData;
use mandrake_sim::engine_rng::GameParameters;
use mandrake_sim::net_game::NetRole;
use mandrake_sim::{MapSource, Simulation};
use mandrake_tag::m3::M3MeshTag;
use mandrake_tag::{MeshMapActions, MeshTag, TagArchive, engine_tag_files};

use super::runner::ArenaMatchSpec;
use super::{ARENA_BOT_COLORS, ARENA_BOT_NAMES};

pub(super) struct PreloadedMap {
    pub(super) mesh_id: FourCC,
    pub(super) map_name: Vec<u8>,
    mesh_data: Vec<u8>,
    mesh: MeshTag,
    actions: Option<MeshMapActions>,
    mesh_override: bool,
    use_default_maps: bool,
    pub(super) plugins: PluginList,
}

pub(super) struct Myth2ArenaEnv {
    pub(super) foundation_checksum: u32,
    base_archives: Vec<TagArchive>,
    default_maps_archive: Option<TagArchive>,
    maps: BTreeMap<FourCC, PreloadedMap>,
}

pub(super) struct PreloadedTflMap {
    pub(super) mesh_id: FourCC,
    pub(super) map_name: Vec<u8>,
    team_count: usize,
    level_flags: u32,
    has_lmoth_flag: bool,
    has_koth_flag: bool,
}

pub(super) struct TflArenaEnv {
    pub(super) data_words: DataChecksums,
    pub(super) plugin_path: Option<PathBuf>,
    pub(super) maps: BTreeMap<FourCC, PreloadedTflMap>,
}

pub(super) struct PreloadedM3Map {
    pub(super) mesh_id: FourCC,
    pub(super) map_name: Vec<u8>,
    starting_slots: usize,
    level_flags: u32,
    actions: Option<MeshMapActions>,
    has_lmoth_flag: bool,
    has_koth_flag: bool,
}

pub(super) struct M3ArenaEnv {
    pub(super) foundation_checksum: u32,
    pub(super) archive: TagArchive,
    pub(super) plugins: PluginList,
    pub(super) maps: BTreeMap<FourCC, PreloadedM3Map>,
}

pub(super) enum ArenaBackend {
    Myth2(Myth2ArenaEnv),
    Tfl(TflArenaEnv),
    Myth3(M3ArenaEnv),
}

pub struct ArenaEnvironment {
    pub(super) game_dir: PathBuf,
    pub(super) backend: ArenaBackend,
}

impl ArenaEnvironment {
    pub fn load(
        game_dir: &Path,
        myth3_dir: Option<&Path>,
        map_ids: &[FourCC],
    ) -> anyhow::Result<Self> {
        Self::load_for_game(GameKind::Myth2, game_dir, myth3_dir, map_ids)
    }

    pub fn load_for_game(
        game: GameKind,
        game_dir: &Path,
        myth3_dir: Option<&Path>,
        map_ids: &[FourCC],
    ) -> anyhow::Result<Self> {
        Self::load_for_game_with_plugins(game, game_dir, myth3_dir, map_ids, &[])
    }

    pub fn load_for_game_with_plugins(
        game: GameKind,
        game_dir: &Path,
        myth3_dir: Option<&Path>,
        map_ids: &[FourCC],
        plugins: &[String],
    ) -> anyhow::Result<Self> {
        let backend = match game {
            GameKind::Myth2 => {
                ArenaBackend::Myth2(load_myth2_env(game_dir, myth3_dir, map_ids, plugins)?)
            }
            GameKind::Tfl => ArenaBackend::Tfl(load_tfl_env(game_dir, map_ids, plugins)?),
            GameKind::Myth3 => ArenaBackend::Myth3(load_m3_env(game_dir, map_ids, plugins)?),
        };
        Ok(Self {
            game_dir: game_dir.to_path_buf(),
            backend,
        })
    }

    pub fn game_dir(&self) -> &Path {
        &self.game_dir
    }

    pub fn game_kind(&self) -> GameKind {
        match &self.backend {
            ArenaBackend::Myth2(_) => GameKind::Myth2,
            ArenaBackend::Tfl(_) => GameKind::Tfl,
            ArenaBackend::Myth3(_) => GameKind::Myth3,
        }
    }

    pub fn map_supports_mode(&self, map_id: FourCC, game_type: i16, teams_needed: usize) -> bool {
        match &self.backend {
            ArenaBackend::Myth2(env) => env.map_supports_mode(map_id, game_type, teams_needed),
            ArenaBackend::Tfl(env) => env.map_supports_mode(map_id, game_type, teams_needed),
            ArenaBackend::Myth3(env) => env.map_supports_mode(map_id, game_type, teams_needed),
        }
    }
}

fn load_myth2_env(
    game_dir: &Path,
    myth3_dir: Option<&Path>,
    map_ids: &[FourCC],
    plugins: &[String],
) -> anyhow::Result<Myth2ArenaEnv> {
    let base_only = engine_tag_files(game_dir, &[]);
    let plugin_refs: Vec<&str> = plugins.iter().map(String::as_str).collect();
    let base_files = engine_tag_files(game_dir, &plugin_refs);
    if !base_files.missing_plugins.is_empty() {
        bail!(
            "requested Myth II plugin(s) not found in {}: {:?}",
            game_dir.display(),
            base_files.missing_plugins
        );
    }
    if base_files.paths.is_empty() {
        bail!("no Myth II tag archives found in {}", game_dir.display());
    }
    let vfs = NativeVfs::new(".");
    let mut base_archives = Vec::with_capacity(base_files.paths.len());
    for p in &base_files.paths {
        let arch = TagArchive::open(&vfs, &p.to_string_lossy())
            .map_err(|e| anyhow!("opening {}: {e}", p.display()))?;
        base_archives.push(arch);
    }

    let mut requested_plugins = Vec::new();
    for (path, arch) in base_files
        .paths
        .iter()
        .zip(&base_archives)
        .skip(base_only.paths.len())
    {
        let header = arch.header();
        let plugin_name = mandrake_tag::tag_files::plugin_name(path)
            .map(|n| mandrake_rec::mac_roman::encode(&n))
            .unwrap_or_else(|| {
                path.file_name()
                    .map(|n| mandrake_rec::mac_roman::encode(&n.to_string_lossy()))
                    .unwrap_or_default()
            });
        requested_plugins.push(Plugin {
            checksum: u32::from_be_bytes(header.checksum),
            name: plugin_name,
            url: mandrake_net::player_data::until_nul(&header.description).to_vec(),
        });
    }

    let mut default_maps_archive: Option<TagArchive> = None;
    let mut default_maps_plugin: Option<Plugin> = None;
    let dm_files = engine_tag_files(game_dir, &[mandrake_session::catalog::DEFAULT_MAPS]);
    if dm_files.missing_plugins.is_empty()
        && dm_files.paths.len() > base_only.paths.len()
        && let Some(dm_path) = dm_files.paths.last()
        && let Ok(dm_arch) = TagArchive::open(&vfs, &dm_path.to_string_lossy())
    {
        let header = dm_arch.header();
        let plugin_name = mandrake_tag::tag_files::plugin_name(dm_path)
            .map(|n| mandrake_rec::mac_roman::encode(&n))
            .unwrap_or_else(|| mandrake_session::catalog::DEFAULT_MAPS.as_bytes().to_vec());
        default_maps_plugin = Some(Plugin {
            checksum: u32::from_be_bytes(header.checksum),
            name: plugin_name,
            url: mandrake_net::player_data::until_nul(&header.description).to_vec(),
        });
        default_maps_archive = Some(dm_arch);
    }

    let m3_sources = discover_m3_assets(game_dir, myth3_dir);
    let m3_catalog = if m3_sources.has_base() || !m3_sources.plugins.is_empty() {
        M3MapsetCatalog::build(m3_sources).ok()
    } else {
        None
    };

    let foundation_checksum =
        mandrake_tag::tagset::foundation_checksum_with_metaserver(game_dir, None)
            .ok()
            .flatten()
            .unwrap_or(0);

    let gameplay = Some(mandrake_common::game_options::GAMEPLAY_1_8_5 as i16);
    let stock_plugins = PluginList::for_entry_point(gameplay, &requested_plugins);

    let mut maps = BTreeMap::new();
    for &mesh_id in map_ids {
        if maps.contains_key(&mesh_id) {
            continue;
        }
        if let Some(data) = base_archives.iter().rev().find_map(|a| {
            a.find_tag_by_id(FourCC::new(*b"mesh"), mesh_id)
                .and_then(|e| a.get_tag_data(e).ok())
        }) {
            let mesh = MeshTag::from_bytes(&data).map_err(|e| anyhow!("mesh {mesh_id}: {e}"))?;
            let actions = MeshMapActions::from_mesh_bytes(&data).ok();
            maps.insert(
                mesh_id,
                PreloadedMap {
                    mesh_id,
                    map_name: mesh_id.0.to_vec(),
                    mesh_data: data,
                    mesh,
                    actions,
                    mesh_override: false,
                    use_default_maps: false,
                    plugins: stock_plugins.clone(),
                },
            );
            continue;
        }

        if let (Some(dm_arch), Some(dm_plug)) = (&default_maps_archive, &default_maps_plugin)
            && let Some(data) = dm_arch
                .find_tag_by_id(FourCC::new(*b"mesh"), mesh_id)
                .and_then(|e| dm_arch.get_tag_data(e).ok())
        {
            let mesh = MeshTag::from_bytes(&data).map_err(|e| anyhow!("mesh {mesh_id}: {e}"))?;
            let actions = MeshMapActions::from_mesh_bytes(&data).ok();
            let mut combined = requested_plugins.clone();
            if !combined.iter().any(|p| p.checksum == dm_plug.checksum) {
                combined.push(dm_plug.clone());
            }
            let plugins = PluginList::for_entry_point(gameplay, &combined);
            maps.insert(
                mesh_id,
                PreloadedMap {
                    mesh_id,
                    map_name: mesh_id.0.to_vec(),
                    mesh_data: data,
                    mesh,
                    actions,
                    mesh_override: false,
                    use_default_maps: true,
                    plugins,
                },
            );
            continue;
        }

        if let Some(catalog) = &m3_catalog
            && let Some((mapset, map_entry)) = catalog
                .mapsets
                .iter()
                .find_map(|ms| ms.maps.iter().find(|m| m.id == mesh_id).map(|m| (ms, m)))
        {
            let base_path = base_files
                .paths
                .first()
                .ok_or_else(|| anyhow!("missing Myth II foundation archive"))?;
            let overrides: Vec<TagArchive> = base_files.paths[1..]
                .iter()
                .filter_map(|p| TagArchive::open(&vfs, &p.to_string_lossy()).ok())
                .collect();
            let m2_layered = TagArchive::open(&vfs, &base_path.to_string_lossy())
                .map_err(|e| anyhow!("opening {}: {e}", base_path.display()))?
                .with_overrides(overrides);
            let m3_map = mandrake_m3_in_m2::load_m3_in_m2_map_from_catalog(
                catalog,
                mapset,
                mesh_id,
                &m2_layered,
            )
            .map_err(|e| anyhow!("loading Myth III map {mesh_id}: {e}"))?;
            let actions = MeshMapActions::from_mesh_bytes(&m3_map.patched_m2_bytes).ok();
            let virtual_plugin = mandrake_session::m3_in_m2::virtual_plugin_for_mapset(mapset);
            let mut combined = requested_plugins.clone();
            if !combined
                .iter()
                .any(|p| p.checksum == virtual_plugin.checksum)
            {
                combined.push(virtual_plugin);
            }
            let plugins = PluginList::for_entry_point(gameplay, &combined);
            maps.insert(
                mesh_id,
                PreloadedMap {
                    mesh_id,
                    map_name: mandrake_rec::mac_roman::encode(&map_entry.name),
                    mesh_data: m3_map.patched_m2_bytes,
                    mesh: m3_map.patched_m2_mesh,
                    actions,
                    mesh_override: true,
                    use_default_maps: false,
                    plugins,
                },
            );
            continue;
        }

        bail!(
            "map {mesh_id} not found in {} (checked stock archives, Patch 1.8.5 Maps, and Myth III mapsets)",
            game_dir.display()
        );
    }

    Ok(Myth2ArenaEnv {
        foundation_checksum,
        base_archives,
        default_maps_archive,
        maps,
    })
}

fn load_tfl_env(
    game_dir: &Path,
    map_ids: &[FourCC],
    plugins: &[String],
) -> anyhow::Result<TflArenaEnv> {
    anyhow::ensure!(
        plugins.len() <= 1,
        "TFL supports at most 1 external plugin at a time, got {}: {:?}",
        plugins.len(),
        plugins
    );
    let resolved_plugin = match plugins.first() {
        Some(spec) => {
            let found =
                mandrake_tag::tag_files::find_tfl_plugin(game_dir, spec).ok_or_else(|| {
                    anyhow!(
                        "requested TFL plugin {spec:?} not found in {}/tags/plugins",
                        game_dir.display()
                    )
                })?;
            Some(found)
        }
        None => None,
    };
    let plugin_path = resolved_plugin.as_ref().map(|p| p.path.clone());
    let plugin_checksum = resolved_plugin.as_ref().map(|p| p.checksum);
    let tags = mandrake_tag::tag_files::open_tfl_tags_with_plugin(game_dir, plugin_path.as_deref())
        .map_err(|e| anyhow!("opening TFL tags in {}: {e}", game_dir.display()))?;
    let data_words = mandrake_tag::tag_files::tfl_data_checksums(game_dir, plugin_checksum)
        .unwrap_or(mandrake_tag::tag_files::DEFAULT_TFL_DATA_WORDS);

    let mut maps = BTreeMap::new();
    for &mesh_id in map_ids {
        if maps.contains_key(&mesh_id) {
            continue;
        }
        let entry = tags
            .find_tag_by_id(FourCC::new(*b"mesh"), mesh_id)
            .ok_or_else(|| anyhow!("TFL map {mesh_id} not found in {}", game_dir.display()))?;
        let data = tags
            .get_tag_data(entry)
            .map_err(|e| anyhow!("reading TFL mesh {mesh_id}: {e}"))?;
        let mesh = mandrake_tag::tfl::TflMesh::from_bytes(&data)
            .map_err(|e| anyhow!("parsing TFL mesh {mesh_id}: {e}"))?;
        let level_header = mandrake_session::tfl::TflLevelHeader::from_mesh(&data);
        let map_name = level_header
            .as_ref()
            .map(|h| mandrake_session::tfl::level_name(&tags, mesh_id, h))
            .unwrap_or_else(|| mesh_id.0.to_vec());
        let level_flags = level_header.as_ref().map_or(0, |h| h.flags);
        let team_count = mesh
            .palettes
            .iter()
            .filter(|p| p.marker_type == 3)
            .fold(0i32, |n, p| n.max(i32::from(p.team_index()) + 1))
            .max(0) as usize;
        let has_flag = |flag_type: i16| {
            mesh.palettes
                .iter()
                .filter(|p| p.marker_type == 1)
                .any(|p| {
                    tags.find_tag_by_id(FourCC::new(*b"scen"), p.tag_id)
                        .and_then(|e| tags.get_tag_data(e).ok())
                        .is_some_and(|scen| {
                            scen.len() >= 0x12
                                && i16::from_be_bytes([scen[0x10], scen[0x11]]) == flag_type
                        })
                })
        };
        maps.insert(
            mesh_id,
            PreloadedTflMap {
                mesh_id,
                map_name,
                team_count,
                level_flags,
                has_lmoth_flag: has_flag(2),
                has_koth_flag: has_flag(9),
            },
        );
    }

    Ok(TflArenaEnv {
        data_words,
        plugin_path,
        maps,
    })
}

fn load_m3_env(
    game_dir: &Path,
    map_ids: &[FourCC],
    plugins: &[String],
) -> anyhow::Result<M3ArenaEnv> {
    let plugin_refs: Vec<&str> = plugins.iter().map(String::as_str).collect();
    let m3_files = mandrake_tag::m3::m3_tag_files_with_plugins(game_dir, &plugin_refs);
    if !m3_files.missing_plugins.is_empty() {
        bail!(
            "requested Myth III plugin(s) not found in {}: {:?}",
            game_dir.display(),
            m3_files.missing_plugins
        );
    }
    let base_len = mandrake_tag::m3::m3_tag_files(game_dir).len();
    let archive = mandrake_tag::m3::open_m3_tag_files(game_dir, &m3_files, false)
        .map_err(|e| anyhow!("opening Myth III tags in {}: {e}", game_dir.display()))?;
    let vfs = NativeVfs::new(".");
    let mut active_plugins = Vec::new();
    for path in m3_files.paths.iter().skip(base_len) {
        let checksum = TagArchive::open(&vfs, &path.to_string_lossy())
            .map(|a| u32::from_be_bytes(a.header().checksum))
            .unwrap_or(0);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned().into_bytes())
            .unwrap_or_default();
        active_plugins.push(Plugin {
            checksum,
            name,
            url: Vec::new(),
        });
    }
    let foundation_checksum = mandrake_session::m3::m3_dir_foundation_checksum(game_dir);

    let mut maps = BTreeMap::new();
    for &mesh_id in map_ids {
        if maps.contains_key(&mesh_id) {
            continue;
        }
        let entry = archive
            .find_tag_by_id(FourCC::new(*b"mesh"), mesh_id)
            .ok_or_else(|| anyhow!("Myth III map {mesh_id} not found in {}", game_dir.display()))?;
        let data = archive
            .get_tag_data(entry)
            .map_err(|e| anyhow!("reading Myth III mesh {mesh_id}: {e}"))?;
        let mesh = M3MeshTag::from_bytes(&data)
            .map_err(|e| anyhow!("parsing Myth III mesh {mesh_id}: {e}"))?;
        let map_name = mandrake_session::m3::level_header(&archive, mesh_id)
            .map(|h| mandrake_session::m3::level_name(&archive, mesh_id, &h))
            .unwrap_or_else(|| mesh_id.0.to_vec());
        let palette_team_count = mesh
            .mesh
            .palettes
            .iter()
            .filter(|p| p.marker_type == 3 && (p.flags & 0x10) == 0)
            .filter_map(|p| usize::try_from(p.team_index()).ok())
            .map(|t| t + 1)
            .max()
            .unwrap_or(0)
            .min(16);
        let raw_starts = mesh.header.starting_locations.clamp(0, 16) as usize;
        let starting_slots = if raw_starts > 0 {
            raw_starts
        } else {
            palette_team_count
        };
        let actions = MeshMapActions::from_mesh_bytes(&data).ok();
        let has_flag = |flag_type: i16| {
            mesh.mesh
                .palettes
                .iter()
                .filter(|p| p.marker_type == 1)
                .any(|p| {
                    archive
                        .find_tag_by_id(FourCC::new(*b"scen"), p.tag_id)
                        .and_then(|e| archive.get_tag_data(e).ok())
                        .is_some_and(|scen| {
                            scen.len() >= 0x12
                                && i16::from_be_bytes([scen[0x10], scen[0x11]]) == flag_type
                        })
                })
        };
        maps.insert(
            mesh_id,
            PreloadedM3Map {
                mesh_id,
                map_name,
                starting_slots,
                level_flags: mesh.header.flags,
                actions,
                has_lmoth_flag: has_flag(2),
                has_koth_flag: has_flag(9),
            },
        );
    }

    Ok(M3ArenaEnv {
        foundation_checksum,
        archive,
        plugins: PluginList(active_plugins),
        maps,
    })
}

fn m3_reserved_teams_mask(actions: &MeshMapActions, game_type: i16) -> u32 {
    let mut mask = 0u32;
    let prta = u32::from_be_bytes(*b"prta");
    for a in actions
        .actions
        .iter()
        .filter(|a| a.identifier != 0 && a.tag == prta)
    {
        for p in &a.parameters {
            if p.kind != 5
                || p.count <= 1
                || p.values.first().copied() != Some(i32::from(game_type))
            {
                continue;
            }
            for &t in p.values.iter().take(p.count as usize).skip(1) {
                if (0..16).contains(&t) {
                    mask |= 1u32 << (t as u32);
                }
            }
        }
    }
    mask
}

impl TflArenaEnv {
    fn map_supports_mode(&self, map_id: FourCC, game_type: i16, teams_needed: usize) -> bool {
        let Some(pre) = self.maps.get(&map_id) else {
            return false;
        };
        if pre.team_count < teams_needed {
            return false;
        }
        match game_type {
            2 => pre.has_lmoth_flag || (pre.level_flags & (1u32 << 2)) != 0,
            9 => pre.has_koth_flag || (pre.level_flags & (1u32 << 9)) != 0,
            _ => true,
        }
    }
}

impl M3ArenaEnv {
    fn map_supports_mode(&self, map_id: FourCC, game_type: i16, teams_needed: usize) -> bool {
        let Some(pre) = self.maps.get(&map_id) else {
            return false;
        };
        let reserved_mask = pre
            .actions
            .as_ref()
            .map_or(0, |a| m3_reserved_teams_mask(a, game_type));
        let open = (0..pre.starting_slots)
            .filter(|&t| (reserved_mask & (1u32 << (t as u32))) == 0)
            .count();
        if open < teams_needed {
            return false;
        }
        match game_type {
            2 => pre.has_lmoth_flag || (pre.level_flags & (1u32 << 2)) != 0,
            9 => pre.has_koth_flag || (pre.level_flags & (1u32 << 9)) != 0,
            _ => true,
        }
    }
}

impl Myth2ArenaEnv {
    fn map_supports_mode(&self, map_id: FourCC, game_type: i16, teams_needed: usize) -> bool {
        let Some(pre) = self.maps.get(&map_id) else {
            return false;
        };
        let team_count = pre
            .mesh
            .palettes
            .iter()
            .filter(|p| p.marker_type == 3)
            .fold(0i32, |n, p| n.max(i32::from(p.team_index()) + 1));
        let (_, reserved) = mandrake_sim::players::reserved_teams(pre.actions.as_ref(), game_type);
        let playable_slots = (team_count - reserved).max(0) as usize;
        if playable_slots < teams_needed {
            return false;
        }
        match game_type {
            2 | 9 => {
                let mut refs: Vec<&TagArchive> = self.base_archives.iter().collect();
                if pre.use_default_maps
                    && let Some(dm) = &self.default_maps_archive
                {
                    refs.push(dm);
                }
                pre.mesh
                    .palettes
                    .iter()
                    .filter(|p| p.marker_type == 1)
                    .any(|p| {
                        refs.iter()
                            .rev()
                            .find_map(|a| {
                                a.find_tag_by_id(FourCC::new(*b"scen"), p.tag_id)
                                    .and_then(|e| a.get_tag_data(e).ok())
                            })
                            .is_some_and(|scen| {
                                scen.len() >= 0x12
                                    && i16::from_be_bytes([scen[0x10], scen[0x11]]) == game_type
                            })
                    })
            }
            _ => true,
        }
    }

    pub(super) fn build_match_sim(
        &self,
        spec: &ArenaMatchSpec,
    ) -> anyhow::Result<(NewGameData, Vec<u8>, Simulation)> {
        let pre = self
            .maps
            .get(&spec.map)
            .ok_or_else(|| anyhow!("map {} was not preloaded", spec.map))?;
        anyhow::ensure!(
            spec.sides.len() >= 2 && spec.sides.len() <= ARENA_BOT_NAMES.len(),
            "arena match requires 2..=4 bot sides, got {}",
            spec.sides.len()
        );

        let mut desc = mandrake_session::net::host_description(
            &mandrake_session::Text(b"Bot Arena".to_vec()),
            &mandrake_session::Text::default(),
            self.foundation_checksum,
        );
        desc.parameters.mesh = pre.mesh_id.0;
        desc.parameters.game_type = spec.game_type;
        desc.parameters.time_limit = spec.max_ticks.clamp(120, 108_000) as i32;
        desc.parameters.max_players = 16;
        desc.parameters.options |= mandrake_common::game_options::HOST_OBSERVER;
        desc.parameters.planning_time = 0;
        desc.plugins = pre.plugins.clone();
        desc.parameters.plugin_count = desc.plugins.0.len() as u16;
        desc.map_name = pre.map_name.clone();

        let game = build_headless_new_game_data(&desc, spec.sides.len(), spec.seed)?;
        let film_header = mandrake_net::client::film(game.clone(), &[], 0, b"Bot Arena");

        let mut refs: Vec<&TagArchive> = self.base_archives.iter().collect();
        if pre.use_default_maps
            && let Some(dm) = &self.default_maps_archive
        {
            refs.push(dm);
        }
        let mesh_id = pre.mesh_id;
        let mesh_override = pre.mesh_override;
        let mesh_bytes_ref = &pre.mesh_data;
        let tags = |g: [u8; 4], id: FourCC| {
            if mesh_override && g == *b"mesh" && id == mesh_id {
                return Some(mesh_bytes_ref.clone());
            }
            refs.iter().rev().find_map(|a| {
                a.find_tag_by_id(FourCC::new(g), id)
                    .and_then(|e| a.get_tag_data(e).ok())
            })
        };
        let params =
            GameParameters::from_film(&film_header).unwrap_or(GameParameters::COMMAND_LINE);
        let map_source = MapSource {
            mesh_data: &pre.mesh_data,
            mesh: &pre.mesh,
            tags: &tags,
            params,
        };
        let (sim, _) =
            Simulation::start_network_game(&film_header, NetRole::Host, &[], &map_source, &refs)
                .map_err(|e| anyhow!("starting sim on {}: {e}", spec.map))?;
        Ok((game, film_header, sim))
    }
}

fn build_headless_new_game_data(
    description: &GameDescription,
    bot_count: usize,
    seed: u32,
) -> anyhow::Result<NewGameData> {
    let mut server_player = PlayerData::new(b"Bot Arena", b"Bot Arena", [0; 8]);
    server_player.field_22 = mandrake_net::ours::SERVER_MARK;
    let mut host = Host::new(
        HostOptions {
            player: JoinRequest {
                name: b"Bot Arena".to_vec(),
                password: Vec::new(),
                player: server_player,
            },
            password: Vec::new(),
            description: description.clone(),
        },
        0xa635,
        0,
    );
    let _ = host.poll(0);
    host.set_bot_evict_cap(Some(1 + bot_count));
    for idx in 0..bot_count {
        host.add_bot(
            ARENA_BOT_NAMES[idx],
            ARENA_BOT_COLORS[idx],
            (idx as u64 + 1) * 10,
        )
        .ok_or_else(|| anyhow!("failed adding virtual bot seat {idx}"))?;
    }
    let _ = host.poll(50);
    host.start_preview(seed)
        .ok_or_else(|| anyhow!("Host::start_preview returned None"))?
        .map_err(|e| anyhow!("Host::start_preview failed: {e:?}"))
}
