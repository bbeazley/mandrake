use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use mandrake_common::FourCC;
pub use mandrake_common::desktop::{
    LaunchCommand, LaunchOutcome, quote_arg, resolve_mandrake_binary, resolve_mandrake_binary_from,
    run_mandrake_blocking, truncate_stderr_tail,
};

use crate::project::PluginProject;

pub const PREVIEW_PLUGIN_FILENAME: &str = "_ballistic_preview.tag";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestLaunchSpec {
    pub binary: PathBuf,
    pub game_dir: PathBuf,
    pub plugin_name: Option<String>,
    pub mesh_id: Option<FourCC>,
    pub include_local: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedPlugin {
    pub plugin_name: Option<String>,
    pub temp_file: Option<PathBuf>,
}

pub fn build_test_command(spec: &TestLaunchSpec) -> LaunchCommand {
    let mut args = Vec::with_capacity(8);
    args.push(OsString::from("--game"));
    args.push(OsString::from("myth3"));
    args.push(OsString::from("--m3-data"));
    args.push(spec.game_dir.as_os_str().to_owned());
    if let Some(plugin) = spec.plugin_name.as_deref().filter(|s| !s.is_empty()) {
        args.push(OsString::from("--plugin"));
        args.push(OsString::from(plugin));
    }
    if spec.include_local {
        args.push(OsString::from("--m3-local"));
    }
    if let Some(mesh_id) = spec.mesh_id {
        args.push(OsString::from("--mesh"));
        args.push(OsString::from(mesh_id.as_str()));
    }
    LaunchCommand {
        program: spec.binary.clone(),
        args,
    }
}

fn is_inside_plugins_dir(path: &Path, plugins_dir: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    if parent == plugins_dir {
        return true;
    }
    match (parent.canonicalize(), plugins_dir.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

pub fn prepare_plugin_for_launch(
    project: &mut PluginProject,
    game_dir: &Path,
) -> Result<StagedPlugin> {
    if project.tags.is_empty() {
        return Ok(StagedPlugin {
            plugin_name: None,
            temp_file: None,
        });
    }

    let plugins_dir = game_dir.join("plugins");
    if let Some(saved_path) = project.path.clone()
        && is_inside_plugins_dir(&saved_path, &plugins_dir)
        && saved_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("tag"))
    {
        if project.dirty {
            project.save()?;
        }
        let file_name = saved_path
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToOwned::to_owned);
        return Ok(StagedPlugin {
            plugin_name: file_name,
            temp_file: None,
        });
    }

    std::fs::create_dir_all(&plugins_dir)
        .with_context(|| format!("Failed to create {}", plugins_dir.display()))?;
    let temp_path = plugins_dir.join(PREVIEW_PLUGIN_FILENAME);
    let bytes = project.serialize_bytes()?;
    mandrake_common::desktop::write_replacing(&temp_path, &bytes)
        .with_context(|| format!("Failed to stage preview plugin at {}", temp_path.display()))?;

    Ok(StagedPlugin {
        plugin_name: Some(PREVIEW_PLUGIN_FILENAME.to_owned()),
        temp_file: Some(temp_path),
    })
}
