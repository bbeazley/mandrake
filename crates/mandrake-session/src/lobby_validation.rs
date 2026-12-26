use std::path::{Path, PathBuf};

use mandrake_common::FourCC;
use mandrake_common::game_options::COOPERATIVE;
use mandrake_m3_in_m2::M3MapsetCatalog;
use mandrake_net::game_description::{GameDescription, Plugin};
use mandrake_net::game_kind::{GameKind, TFL_GAMEPLAY_VERSION};
use mandrake_net::lobby::InvalidGame;
use mandrake_net::player_data::until_nul;
use mandrake_net::tfl::{DataChecksums, DataMismatch as TflDataMismatch};
use mandrake_tag::m3::M3PluginInfo;
use mandrake_tag::{SBEntryTag, TagArchive, engine_tag_files};

pub fn bots_supported_for_kind(kind: GameKind) -> bool {
    matches!(kind, GameKind::Myth2 | GameKind::Tfl | GameKind::Myth3)
}

pub fn bots_mode_supported(d: &GameDescription) -> bool {
    d.parameters.options & COOPERATIVE == 0 && (0..=12).contains(&d.parameters.game_type)
}

pub fn check_description_with_name(
    game_dir: &Path,
    d: &GameDescription,
) -> Result<Vec<u8>, String> {
    check_description_with_name_and_m3(game_dir, d, None)
}

pub fn check_description_with_name_and_m3(
    game_dir: &Path,
    d: &GameDescription,
    m3_catalog: Option<&M3MapsetCatalog>,
) -> Result<Vec<u8>, String> {
    mandrake_net::lobby::check(d).map_err(|e| format!("{e:?}"))?;
    let m3_match =
        crate::m3_in_m2::check_m3_net_plugins(&d.plugins.0, m3_catalog.is_some(), m3_catalog)
            .map_err(|refusal| refusal.join_notice_str())?;
    let mut plugins = d.plugins.clone();
    plugins.remove_gameplay_versions();
    plugins
        .0
        .retain(|p| !crate::m3_in_m2::is_m3_virtual_net_plugin(p));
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
    let archives: Vec<Option<TagArchive>> = files
        .paths
        .iter()
        .map(|p| {
            std::fs::File::open(p)
                .ok()
                .and_then(|f| TagArchive::from_reader(Box::new(f)).ok())
        })
        .collect();
    let plugin_archives = &archives[archives.len() - plugins.0.len()..];
    let other: Vec<String> = plugins
        .0
        .iter()
        .zip(&names)
        .zip(plugin_archives)
        .filter(|((p, _), arch)| {
            arch.as_ref()
                .map(|a| u32::from_be_bytes(a.header().checksum))
                != Some(p.checksum)
        })
        .map(|((p, name), _)| format!("{name} ({:#010x})", p.checksum))
        .collect();
    if !other.is_empty() {
        return Err(format!(
            "the server's plugins {other:?} have other checksums"
        ));
    }
    let mesh = FourCC::new(d.parameters.mesh);
    if let crate::m3_in_m2::M3PluginMatch::Matched(mapset) = m3_match {
        let map_entry =
            mapset.maps.iter().find(|m| m.id == mesh).ok_or_else(|| {
                format!("the Myth III map {mesh} isn't in {}", mapset.display_name)
            })?;
        let encoded = mandrake_rec::mac_roman::encode(&map_entry.name);
        return Ok(until_nul_capped(&encoded, 63));
    }
    let mut found_entry_name: Option<Vec<u8>> = None;
    let mut found_tag_name: Option<Vec<u8>> = None;
    for archive in archives.iter().rev().flatten() {
        if found_entry_name.is_none()
            && let Some(entry) = archive.entry_tags().iter().find(|e| e.tag_id == mesh)
        {
            let name = entry_display_name(entry);
            if !name.is_empty() {
                found_entry_name = Some(name);
            }
        }
        if found_tag_name.is_none()
            && let Some(tag) = archive.find_tag_by_id(FourCC::new(*b"mesh"), mesh)
        {
            found_tag_name = Some(until_nul_capped(tag.name.as_bytes(), 63));
        }
    }
    if found_tag_name.is_some() {
        Ok(found_entry_name.or(found_tag_name).unwrap_or_default())
    } else {
        Err(format!("the map {mesh} isn't on the server"))
    }
}

pub fn check_description(game_dir: &Path, d: &GameDescription) -> Result<(), String> {
    check_description_with_name(game_dir, d).map(|_| ())
}

pub fn check_description_with_m3(
    game_dir: &Path,
    d: &GameDescription,
    m3_catalog: Option<&M3MapsetCatalog>,
) -> Result<(), String> {
    check_description_with_name_and_m3(game_dir, d, m3_catalog).map(|_| ())
}

pub fn resolve_tfl_plugin_for_checksum(
    game_dir: &Path,
    default_plugin_checksum: u32,
    requested_checksum: u32,
) -> Result<Option<PathBuf>, String> {
    mandrake_tag::tag_files::resolve_plugin_for_checksum(
        game_dir,
        default_plugin_checksum,
        requested_checksum,
    )
    .ok_or_else(|| {
        String::from_utf8_lossy(
            &crate::net::tfl_data_text(TflDataMismatch::Plugin {
                host: requested_checksum,
                ours: default_plugin_checksum,
            })
            .0,
        )
        .into_owned()
    })
}

pub fn tfl_mesh_name_with_plugin(
    game_dir: &Path,
    plugin_path: Option<&Path>,
    mesh: FourCC,
) -> Option<Vec<u8>> {
    let tags = mandrake_tag::tag_files::open_tfl_tags_with_plugin(game_dir, plugin_path).ok()?;
    let entry = tags.find_tag_by_id(FourCC::new(*b"mesh"), mesh)?;
    let data = tags.get_tag_data(entry).ok()?;
    let header = crate::tfl::TflLevelHeader::from_mesh(&data)?;
    Some(crate::tfl::level_name(&tags, mesh, &header))
}

pub fn check_tfl_description_with_name(
    game_dir: &Path,
    words: DataChecksums,
    d: &GameDescription,
) -> Result<Vec<u8>, String> {
    if d.parameters.version != TFL_GAMEPLAY_VERSION && d.parameters.version != 0 {
        return Err(format!("{:?}", InvalidGame::OtherGame(GameKind::of(d))));
    }
    let host_archive = mandrake_net::tfl::archive_checksum(d);
    if host_archive != words[0] {
        return Err(String::from_utf8_lossy(
            &crate::net::tfl_data_text(TflDataMismatch::Archive {
                host: host_archive,
                ours: words[0],
            })
            .0,
        )
        .into_owned());
    }
    let plugin_path = resolve_tfl_plugin_for_checksum(game_dir, words[1], d.field_230)?;
    let mesh = FourCC::new(d.parameters.mesh);
    tfl_mesh_name_with_plugin(game_dir, plugin_path.as_deref(), mesh)
        .ok_or_else(|| format!("the map {mesh} isn't on the server"))
}

pub fn check_tfl_description(
    game_dir: &Path,
    words: DataChecksums,
    d: &GameDescription,
) -> Result<(), String> {
    check_tfl_description_with_name(game_dir, words, d).map(|_| ())
}

pub fn validate_m3_plugin_checksums(
    requested: &[Plugin],
    names: &[String],
    installed: &[M3PluginInfo],
) -> Result<(), String> {
    let mut missing = Vec::new();
    let mut mismatched = Vec::new();
    for (req, name) in requested.iter().zip(names) {
        let Some(found) = installed.iter().find(|p| p.matches_name(name)) else {
            missing.push(name.clone());
            continue;
        };
        let actual = u32::from_be_bytes(found.header.checksum);
        if req.checksum != 0 && actual != req.checksum {
            mismatched.push(format!("{name} ({:#010x})", req.checksum));
        }
    }
    if !missing.is_empty() {
        return Err(format!("the plugins {missing:?} aren't on the server"));
    }
    if !mismatched.is_empty() {
        return Err(format!(
            "the server's plugins {mismatched:?} have other checksums"
        ));
    }
    Ok(())
}

pub fn check_m3_description_with_name(
    game_dir: &Path,
    foundation_checksum: u32,
    d: &GameDescription,
) -> Result<Vec<u8>, String> {
    mandrake_net::lobby::check_as(GameKind::Myth3, d).map_err(|e| format!("{e:?}"))?;
    mandrake_net::m3::check_data(d, foundation_checksum)
        .map_err(|m| String::from_utf8_lossy(&crate::net::m3_data_text(m).0).into_owned())?;
    if !(0..crate::m3::M3_GAME_TYPE_COUNT as i16).contains(&d.parameters.game_type) {
        return Err(format!(
            "invalid Myth III game type {}",
            d.parameters.game_type
        ));
    }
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
    if !plugins.0.is_empty() {
        let installed = mandrake_tag::m3::m3_installed_plugins(game_dir);
        validate_m3_plugin_checksums(&plugins.0, &names, &installed)?;
    }
    let archive = mandrake_tag::m3::open_m3_tag_files(game_dir, &files, false)
        .map_err(|e| format!("cannot open Myth III tags: {e}"))?;
    let mesh = FourCC::new(d.parameters.mesh);
    let header = crate::m3::level_header(&archive, mesh)
        .ok_or_else(|| format!("the map {mesh} isn't on the server"))?;
    Ok(crate::m3::level_name(&archive, mesh, &header))
}

pub fn check_m3_description(
    game_dir: &Path,
    foundation_checksum: u32,
    d: &GameDescription,
) -> Result<(), String> {
    check_m3_description_with_name(game_dir, foundation_checksum, d).map(|_| ())
}

fn entry_display_name(entry: &SBEntryTag) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64);
    buf.extend_from_slice(&entry.display_name);
    buf.extend_from_slice(&entry.description);
    until_nul_capped(&buf, 63)
}

fn until_nul_capped(bytes: &[u8], max_len: usize) -> Vec<u8> {
    let end = bytes
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(bytes.len())
        .min(max_len);
    bytes[..end].to_vec()
}
