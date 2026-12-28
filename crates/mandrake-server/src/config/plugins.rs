use std::path::Path;

use mandrake_net::game_description::PluginList;

pub(crate) use mandrake_host::plugins::find_tfl_plugin;

pub fn resolve_myth2_plugin_list(
    plugins_dir: &Path,
    names: &[String],
) -> anyhow::Result<PluginList> {
    mandrake_host::resolve_myth2_plugin_list(plugins_dir, names).map_err(anyhow::Error::new)
}

pub fn resolve_m3_plugin_list(plugins_dir: &Path, names: &[String]) -> anyhow::Result<PluginList> {
    mandrake_host::resolve_m3_plugin_list(plugins_dir, names).map_err(anyhow::Error::new)
}
