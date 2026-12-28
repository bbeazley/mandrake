use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use mandrake_common::FourCC;
use mandrake_common::game_options::{HOST_OBSERVER, TEAMS};
use mandrake_m3_in_m2::M3MapsetCatalog;
use mandrake_net::endpoint::Host;
use mandrake_net::game_description::{GameDescription, MAX_PLAYERS};
use mandrake_net::game_kind::GameKind;
use mandrake_net::m3::M3_HOST_OBSERVER;
use mandrake_net::ours::is_bot_record;
use mandrake_net::player_data::until_nul;
use mandrake_tag::m3::M3MeshTag;
use mandrake_tag::{MeshMapActions, MeshTag, TagArchive, engine_tag_files};

pub use mandrake_session::lobby_validation::{bots_mode_supported, bots_supported_for_kind};

use crate::commands::{BOTS_REMOVED_MODE_LINE, SERVER_NAME, next_bot_appearance};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PolicyKind {
    #[default]
    Myth2,
    Tfl(mandrake_net::tfl::DataChecksums),
    Myth3(u32),
}

impl PolicyKind {
    pub fn game_kind(self) -> GameKind {
        match self {
            Self::Myth2 => GameKind::Myth2,
            Self::Tfl(_) => GameKind::Tfl,
            Self::Myth3(_) => GameKind::Myth3,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Policy {
    pub password: Vec<u8>,
    pub max_players: i16,
    pub kind: PolicyKind,
    pub m3_in_m2_catalog: Option<Arc<M3MapsetCatalog>>,
}

pub fn host_seat_is_observer(host: &Host, d: &GameDescription) -> bool {
    host.is_dedicated()
        || (host.kind() == GameKind::Myth2 && d.parameters.options & HOST_OBSERVER != 0)
        || (host.kind() == GameKind::Myth3 && d.parameters.options & M3_HOST_OBSERVER != 0)
}

pub fn playable_seat_cap(host: &Host, d: &GameDescription) -> usize {
    let max = (d.parameters.max_players.max(1) as usize).min(MAX_PLAYERS);
    if host_seat_is_observer(host, d) {
        max.saturating_sub(1)
    } else {
        max
    }
}

pub fn guest_human_count(host: &Host) -> usize {
    host.topology()
        .joined()
        .filter(|p| p.id != 0 && !is_bot_record(&p.data))
        .count()
}

pub fn active_human_count(host: &Host, d: &GameDescription) -> usize {
    guest_human_count(host) + usize::from(!host_seat_is_observer(host, d))
}

pub fn active_human_team_count(host: &Host, d: &GameDescription) -> usize {
    let include_host = !host_seat_is_observer(host, d);
    let mut solo = 0usize;
    let mut teams = BTreeSet::new();
    let mut saw_host = false;
    for p in host.topology().joined() {
        if is_bot_record(&p.data) {
            continue;
        }
        if p.id == 0 {
            saw_host = true;
            if !include_host {
                continue;
            }
        }
        if p.data.team < 0 {
            solo += 1;
        } else {
            teams.insert(p.data.team);
        }
    }
    if include_host && !saw_host {
        solo += 1;
    }
    solo + teams.len()
}

pub fn non_bot_joined_count(host: &Host) -> usize {
    host.topology()
        .joined()
        .filter(|p| !is_bot_record(&p.data))
        .count()
}

pub fn map_army_slots(
    game_dir: &Path,
    d: &GameDescription,
    m3_catalog: Option<&M3MapsetCatalog>,
) -> Result<usize, String> {
    let m3_match = mandrake_session::m3_in_m2::check_m3_net_plugins(
        &d.plugins.0,
        m3_catalog.is_some(),
        m3_catalog,
    )
    .map_err(|refusal| refusal.join_notice_str())?;
    let mut plugins = d.plugins.clone();
    plugins.remove_gameplay_versions();
    plugins
        .0
        .retain(|p| !mandrake_session::m3_in_m2::is_m3_virtual_net_plugin(p));
    let names: Vec<String> = plugins
        .0
        .iter()
        .map(|p| mandrake_rec::mac_roman::decode(until_nul(&p.name)))
        .collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let files = engine_tag_files(game_dir, &refs);
    if !files.missing_plugins.is_empty() {
        return Err(format!(
            "the plugins {:?} aren't on the server",
            files.missing_plugins
        ));
    }
    let mesh_id = FourCC::new(d.parameters.mesh);
    let (mesh_bytes, mesh) = match m3_match {
        mandrake_session::m3_in_m2::M3PluginMatch::Matched(mapset) => {
            let catalog = m3_catalog.ok_or_else(|| "Myth III catalog unavailable".to_owned())?;
            let vfs = mandrake_common::NativeVfs::new(".");
            let base_path = files
                .paths
                .first()
                .ok_or_else(|| format!("no Myth II base archive in {}", game_dir.display()))?;
            let overrides: Vec<TagArchive> = files.paths[1..]
                .iter()
                .filter_map(|p| TagArchive::open(&vfs, &p.to_string_lossy()).ok())
                .collect();
            let m2_layered = TagArchive::open(&vfs, &base_path.to_string_lossy())
                .map_err(|e| format!("Myth II archive {}: {e}", base_path.display()))?
                .with_overrides(overrides);
            let m3_map = mandrake_m3_in_m2::load_m3_in_m2_map_from_catalog(
                catalog,
                mapset,
                mesh_id,
                &m2_layered,
            )
            .map_err(|e| format!("Myth III map {mesh_id}: {e}"))?;
            (m3_map.patched_m2_bytes, m3_map.patched_m2_mesh)
        }
        mandrake_session::m3_in_m2::M3PluginMatch::NotM3 => {
            let archives: Vec<TagArchive> = files
                .paths
                .iter()
                .filter_map(|p| {
                    std::fs::File::open(p)
                        .ok()
                        .and_then(|f| TagArchive::from_reader(Box::new(f)).ok())
                })
                .collect();
            let data = archives
                .iter()
                .rev()
                .find_map(|a| {
                    a.find_tag_by_id(FourCC::new(*b"mesh"), mesh_id)
                        .and_then(|e| a.get_tag_data(e).ok())
                })
                .ok_or_else(|| format!("the map {mesh_id} isn't on the server"))?;
            let mesh = MeshTag::from_bytes(&data).map_err(|e| format!("mesh {mesh_id}: {e}"))?;
            (data, mesh)
        }
    };
    let actions = MeshMapActions::from_mesh_bytes(&mesh_bytes).ok();
    let team_count = mesh
        .palettes
        .iter()
        .filter(|p| p.marker_type == 3)
        .fold(0i32, |n, p| n.max(i32::from(p.team_index()) + 1));
    let (_, reserved) =
        mandrake_sim::players::reserved_teams(actions.as_ref(), d.parameters.game_type);
    Ok((team_count - reserved).max(0) as usize)
}

pub fn tfl_map_army_slots(
    game_dir: &Path,
    default_plugin_checksum: u32,
    d: &GameDescription,
) -> Result<usize, String> {
    let plugin_path = mandrake_session::lobby_validation::resolve_tfl_plugin_for_checksum(
        game_dir,
        default_plugin_checksum,
        d.field_230,
    )?;
    let tags = mandrake_tag::tag_files::open_tfl_tags_with_plugin(game_dir, plugin_path.as_deref())
        .map_err(|e| format!("TFL tags in {}: {e}", game_dir.display()))?;
    let mesh_id = FourCC::new(d.parameters.mesh);
    let entry = tags
        .find_tag_by_id(FourCC::new(*b"mesh"), mesh_id)
        .ok_or_else(|| format!("the map {mesh_id} isn't on the server"))?;
    let data = tags
        .get_tag_data(entry)
        .map_err(|e| format!("mesh {mesh_id}: {e}"))?;
    let mesh = mandrake_tag::tfl::TflMesh::from_bytes(&data)
        .map_err(|e| format!("mesh {mesh_id}: {e}"))?;
    let team_count = mesh
        .palettes
        .iter()
        .filter(|p| p.marker_type == 3)
        .fold(0i32, |n, p| n.max(i32::from(p.team_index()) + 1));
    Ok(team_count.max(0) as usize)
}

fn m3_reserved_teams(actions: &MeshMapActions, game_type: i16) -> u32 {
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

pub fn m3_map_army_slots(game_dir: &Path, d: &GameDescription) -> Result<usize, String> {
    let mut plugins = d.plugins.clone();
    plugins.remove_gameplay_versions();
    let names: Vec<String> = plugins
        .0
        .iter()
        .map(|p| String::from_utf8_lossy(until_nul(&p.name)).into_owned())
        .collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let files = mandrake_tag::m3::m3_tag_files_with_plugins(game_dir, &refs);
    if !files.missing_plugins.is_empty() {
        return Err(format!(
            "the plugins {:?} aren't on the server",
            files.missing_plugins
        ));
    }
    let archive = mandrake_tag::m3::open_m3_tag_files(game_dir, &files, false)
        .map_err(|e| format!("cannot open Myth III tags: {e}"))?;
    let mesh_id = FourCC::new(d.parameters.mesh);
    let entry = archive
        .find_tag_by_id(FourCC::new(*b"mesh"), mesh_id)
        .ok_or_else(|| format!("the map {mesh_id} isn't on the server"))?;
    let data = archive
        .get_tag_data(entry)
        .map_err(|e| format!("mesh {mesh_id}: {e}"))?;
    let mesh = M3MeshTag::from_bytes(&data).map_err(|e| format!("mesh {mesh_id}: {e}"))?;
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
    let reserved_mask = MeshMapActions::from_mesh_bytes(&data)
        .ok()
        .map_or(0, |actions| {
            m3_reserved_teams(&actions, d.parameters.game_type)
        });
    let open = (0..starting_slots)
        .filter(|&t| (reserved_mask & (1u32 << (t as u32))) == 0)
        .count();
    Ok(open)
}

pub fn map_army_slots_for_policy(game_dir: &Path, d: &GameDescription, policy: &Policy) -> usize {
    match policy.kind {
        PolicyKind::Myth2 => {
            map_army_slots(game_dir, d, policy.m3_in_m2_catalog.as_deref()).unwrap_or(0)
        }
        PolicyKind::Tfl(words) => tfl_map_army_slots(game_dir, words[1], d).unwrap_or(0),
        PolicyKind::Myth3(_) => m3_map_army_slots(game_dir, d).unwrap_or(0),
    }
}

pub fn effective_playable_cap(
    host: &Host,
    game_dir: &Path,
    d: &GameDescription,
    m3_catalog: Option<&M3MapsetCatalog>,
) -> usize {
    let army_slots = map_army_slots(game_dir, d, m3_catalog).unwrap_or(0);
    army_slots.min(playable_seat_cap(host, d))
}

pub fn effective_playable_cap_for_policy(
    host: &Host,
    game_dir: &Path,
    d: &GameDescription,
    policy: &Policy,
) -> usize {
    let army_slots = map_army_slots_for_policy(game_dir, d, policy);
    army_slots.min(playable_seat_cap(host, d))
}

pub fn max_bots_for_lobby(
    host: &Host,
    game_dir: &Path,
    d: &GameDescription,
    policy: &Policy,
    bot_team_mode: bool,
) -> usize {
    if !bots_supported_for_kind(host.kind()) || !bots_mode_supported(d) {
        return 0;
    }
    let playable_cap = playable_seat_cap(host, d);
    let army_slots = map_army_slots_for_policy(game_dir, d, policy);
    let active_humans = active_human_count(host, d);
    let open_seats = playable_cap.saturating_sub(active_humans);
    let teams_enabled = d.parameters.options & TEAMS != 0;
    let human_teams = if teams_enabled {
        active_human_team_count(host, d)
    } else {
        active_humans
    };
    let open_army_slots = army_slots.saturating_sub(human_teams);
    if bot_team_mode && teams_enabled {
        if open_army_slots == 0 { 0 } else { open_seats }
    } else {
        open_army_slots.min(open_seats)
    }
}

#[allow(clippy::too_many_arguments)]
pub fn reconcile_bots_for_description(
    host: &mut Host,
    game_dir: &Path,
    d: &GameDescription,
    policy: &Policy,
    bot_fill_max: &mut bool,
    now_ms: u64,
    announce: bool,
    clear_when_no_guests: bool,
) -> bool {
    if !bots_supported_for_kind(host.kind()) || !bots_mode_supported(d) {
        *bot_fill_max = false;
        let ids = host.bot_ids();
        host.set_bot_evict_cap(None);
        host.set_bot_team_mode(false);
        if ids.is_empty() {
            return false;
        }
        for id in ids {
            host.remove_bot(id);
        }
        if announce {
            host.chat_as(SERVER_NAME, BOTS_REMOVED_MODE_LINE);
        }
        return true;
    }
    if d.parameters.options & TEAMS == 0 && host.bot_team_mode() {
        host.set_bot_team_mode(false);
    }
    let guests = guest_human_count(host);
    if clear_when_no_guests && guests == 0 {
        *bot_fill_max = false;
        let ids = host.bot_ids();
        host.set_bot_evict_cap(None);
        host.set_bot_team_mode(false);
        if ids.is_empty() {
            return false;
        }
        for id in ids {
            host.remove_bot(id);
        }
        return true;
    }
    let can_fill = *bot_fill_max
        && (active_human_count(host, d) > 0
            || (!clear_when_no_guests && host_seat_is_observer(host, d)));
    if host.bot_ids().is_empty() && !can_fill {
        host.set_bot_evict_cap(None);
        return false;
    }
    let max_bots = max_bots_for_lobby(host, game_dir, d, policy, host.bot_team_mode());
    let max_total = (d.parameters.max_players.max(1) as usize).min(MAX_PLAYERS);
    let evict_cap = (non_bot_joined_count(host).max(1) + max_bots).min(max_total);
    let before = host.bot_ids().len();
    if before > max_bots {
        while host.bot_ids().len() > max_bots {
            let Some(&id) = host.bot_ids().last() else {
                break;
            };
            host.remove_bot(id);
        }
    } else if can_fill && before < max_bots {
        host.set_bot_evict_cap(Some(evict_cap));
        while host.bot_ids().len() < max_bots {
            let (name, colors) = next_bot_appearance(host);
            if host.add_bot(name, colors, now_ms).is_none() {
                break;
            }
        }
    }
    let after = host.bot_ids().len();
    if after == 0 {
        host.set_bot_evict_cap(None);
    } else {
        let evict_cap = (non_bot_joined_count(host).max(1) + max_bots).min(max_total);
        host.set_bot_evict_cap(Some(evict_cap));
    }
    if announce {
        if after < before {
            let line = format!("Bots reduced to {after} (max {max_bots}).");
            host.chat_as(SERVER_NAME, line.as_bytes());
        } else if after > before {
            let line = format!("Bots filled to {after} (max {max_bots}).");
            host.chat_as(SERVER_NAME, line.as_bytes());
        }
    }
    after != before
}
