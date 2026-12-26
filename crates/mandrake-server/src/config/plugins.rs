use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow, ensure};
use mandrake_net::game_description::{MAX_PLUGINS, Plugin, PluginList};

pub(crate) fn find_tfl_plugin(
    data_dir: &Path,
    spec: &str,
) -> Option<mandrake_tag::tag_files::TflExternalPlugin> {
    mandrake_tag::tag_files::find_tfl_plugin(data_dir, spec)
}

struct InstalledMyth2Plugin {
    plugin_name: String,
    file_name: String,
    file_stem: String,
    header_name: String,
    checksum: u32,
    url: Vec<u8>,
}

fn scan_installed_myth2_plugins(plugins_dir: &Path) -> anyhow::Result<Vec<InstalledMyth2Plugin>> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(plugins_dir)
        .with_context(|| format!("plugins directory {}", plugins_dir.display()))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    paths.sort();

    let mut out = Vec::new();
    for path in paths {
        let Some(plugin_name) = mandrake_tag::tag_files::plugin_name(&path) else {
            continue;
        };
        let Ok(file) = std::fs::File::open(&path) else {
            continue;
        };
        let Ok(archive) = mandrake_tag::TagArchive::from_reader(Box::new(file)) else {
            continue;
        };
        let header = archive.header();
        if header.r#type != mandrake_tag::tag_files::TYPE_PLUGIN {
            continue;
        }
        if header.signature != mandrake_tag::SBMonoHeader::SIG_DNG2
            && header.signature != mandrake_tag::SBMonoHeader::SIG_MTH2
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
        let url = mandrake_net::player_data::until_nul(&header.description).to_vec();
        out.push(InstalledMyth2Plugin {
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

pub fn resolve_myth2_plugin_list(
    plugins_dir: &Path,
    names: &[String],
) -> anyhow::Result<PluginList> {
    if names.is_empty() {
        return Ok(mandrake_session::net::plugins_for_map(&[]));
    }
    ensure!(
        names.len() < MAX_PLUGINS,
        "[game] plugins: at most {} plugins",
        MAX_PLUGINS - 1
    );
    let installed = scan_installed_myth2_plugins(plugins_dir)?;
    let mut resolved = Vec::with_capacity(names.len());
    for spec in names {
        let found = installed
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
            .ok_or_else(|| anyhow!("plugin {spec:?}: not found in {}", plugins_dir.display()))?;
        resolved.push(Plugin {
            checksum: found.checksum,
            name: mandrake_rec::mac_roman::encode(&found.plugin_name),
            url: found.url.clone(),
        });
    }
    let list = mandrake_session::net::plugins_for_map(&resolved);
    ensure!(
        PluginList::read(&list.to_bytes()).ok().as_ref() == Some(&list),
        "[game] plugins: plugin list does not fit in a game description"
    );
    Ok(list)
}

pub fn resolve_m3_plugin_list(plugins_dir: &Path, names: &[String]) -> anyhow::Result<PluginList> {
    if names.is_empty() {
        return Ok(PluginList::default());
    }
    ensure!(
        names.len() < MAX_PLUGINS,
        "[game] plugins: at most {} plugins",
        MAX_PLUGINS - 1
    );
    let mut paths: Vec<PathBuf> = std::fs::read_dir(plugins_dir)
        .with_context(|| format!("Myth III plugins directory {}", plugins_dir.display()))?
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
        let Ok(header) = mandrake_tag::SBMonoHeader::read(&mut file) else {
            continue;
        };
        if header.signature != mandrake_tag::SBMonoHeader::SIG_DNG2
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
                anyhow!(
                    "Myth III plugin {spec:?}: not found in {}",
                    plugins_dir.display()
                )
            })?;
        resolved.push(Plugin {
            checksum: found.checksum,
            name: found.file_name.as_bytes().to_vec(),
            url: Vec::new(),
        });
    }
    let list = PluginList(resolved);
    ensure!(
        PluginList::read(&list.to_bytes()).ok().as_ref() == Some(&list),
        "[game] plugins: plugin list does not fit in a game description"
    );
    Ok(list)
}
