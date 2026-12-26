use crate::args::Lighting;
use crate::conf::presets::{ActivePlugin, discover_presets};
#[cfg(test)]
use crate::conf::presets::{resolve_active_plugins, tfl_plugins_dir};
use mandrake_tag::MeshTag;
use mandrake_tag::tfl::Game;
use std::path::PathBuf;

use super::config::{
    LightingConfig, LightingLayer, MapLighting, flag_layer, map_table, resolve_lighting_in,
};
#[cfg(test)]
use super::projectiles::DEFAULT_PROJECTILE_LIGHTING_CONFIG;
use super::projectiles::ProjectileLightingConfig;

#[derive(Debug)]
pub(crate) struct LightingReload {
    watch: crate::config_watch::FileWatch,
    preset_watch: crate::conf::presets::PresetWatch,
    game: Game,
    mode: Lighting,
    flags: LightingLayer,
    mesh_id: String,
    mesh_name: String,
    plugins_dir: Option<PathBuf>,
    config_dir: Option<PathBuf>,
    active_plugins: Vec<ActivePlugin>,
    last_file_night_brightness: Option<i16>,
}

impl LightingReload {
    pub(crate) fn at_map_load_with_active_plugins(
        args: &crate::args::Args,
        mesh_tag: &MeshTag,
        mesh_name: &str,
        plugins_dir: Option<PathBuf>,
        active_plugins: Vec<ActivePlugin>,
    ) -> Option<Self> {
        if args.lighting.unwrap_or_default() == Lighting::Off {
            return None;
        }
        let path = args.conf.clone().or_else(crate::conf::default_path)?;
        let config_dir = path
            .parent()
            .map(std::path::Path::to_path_buf)
            .or_else(crate::user_dirs::config_dir);
        let last_file_night_brightness =
            crate::settings::load_night_brightness(&path).ok().flatten();
        let preset_watch = crate::conf::presets::PresetWatch::new(
            Game::Myth2,
            plugins_dir.as_deref(),
            config_dir.as_deref(),
        );
        Some(Self {
            watch: crate::config_watch::FileWatch::new(path)?,
            preset_watch,
            game: Game::Myth2,
            mode: args.lighting.unwrap_or_default(),
            flags: flag_layer(args),
            mesh_id: mesh_tag.mesh_id.as_str().to_owned(),
            mesh_name: mesh_name.to_owned(),
            plugins_dir,
            config_dir,
            active_plugins,
            last_file_night_brightness,
        })
    }

    #[cfg(test)]
    pub(crate) fn for_tfl(args: &crate::args::Args, mesh_id: &str) -> Option<Self> {
        let plugins_dir = tfl_plugins_dir(args);
        let active_plugins = resolve_active_plugins(&args.plugin, Some(&plugins_dir));
        Self::for_tfl_with_active_plugins(args, mesh_id, plugins_dir, active_plugins)
    }

    pub(crate) fn for_tfl_with_active_plugins(
        args: &crate::args::Args,
        mesh_id: &str,
        plugins_dir: PathBuf,
        active_plugins: Vec<ActivePlugin>,
    ) -> Option<Self> {
        let path = args.conf.clone().or_else(crate::conf::default_path)?;
        let config_dir = path
            .parent()
            .map(std::path::Path::to_path_buf)
            .or_else(crate::user_dirs::config_dir);
        let last_file_night_brightness =
            crate::settings::load_night_brightness(&path).ok().flatten();
        let preset_watch = crate::conf::presets::PresetWatch::new(
            Game::Tfl,
            Some(&plugins_dir),
            config_dir.as_deref(),
        );
        Some(Self {
            watch: crate::config_watch::FileWatch::new(path)?,
            preset_watch,
            game: Game::Tfl,
            mode: Lighting::On,
            flags: flag_layer(args),
            mesh_id: mesh_id.to_owned(),
            mesh_name: mesh_id.to_owned(),
            plugins_dir: Some(plugins_dir),
            config_dir,
            active_plugins,
            last_file_night_brightness,
        })
    }

    #[cfg(test)]
    pub(crate) fn poll(&mut self, lighting: &mut MapLighting) {
        let mut unused = std::sync::Arc::clone(&DEFAULT_PROJECTILE_LIGHTING_CONFIG);
        self.poll_with_projectiles(lighting, &mut unused);
    }

    pub(crate) fn poll_with_projectiles(
        &mut self,
        lighting: &mut MapLighting,
        projectile_lighting: &mut std::sync::Arc<ProjectileLightingConfig>,
    ) -> bool {
        let conf_read = self.watch.poll();
        let preset_changed = self.preset_watch.poll();
        if conf_read.is_none() && preset_changed.is_none() {
            return false;
        }
        let conf_source = self.watch.path().display().to_string();
        let (source, text) = match (conf_read, preset_changed) {
            (Some(Ok(text)), _) => (conf_source, text),
            (Some(Err(e)), None) => {
                eprintln!("lighting: {conf_source}: {e}; keeping the last values");
                return false;
            }
            (Some(Err(_)), Some(sidecar)) => (sidecar.display().to_string(), String::new()),
            (None, Some(sidecar)) => (
                sidecar.display().to_string(),
                std::fs::read_to_string(self.watch.path()).unwrap_or_default(),
            ),
            (None, None) => return false,
        };
        let file_night_brightness = crate::settings::parse_night_brightness(&text)
            .ok()
            .flatten();
        let night_brightness = if file_night_brightness != self.last_file_night_brightness {
            self.last_file_night_brightness = file_night_brightness;
            file_night_brightness.unwrap_or(lighting.night_brightness)
        } else {
            lighting.night_brightness
        };
        let presets = discover_presets(
            self.game,
            self.plugins_dir.as_deref(),
            self.config_dir.as_deref(),
            &self.active_plugins,
        );
        for d in presets.diagnostics.for_lighting() {
            eprintln!("lighting: {d}");
        }
        let lighting_text = crate::conf::table_text(&text, &["lighting"]);
        let (config, diagnostics) = LightingConfig::with_override_from_dir(
            &lighting_text,
            &source,
            self.watch.path().parent(),
        );
        if !diagnostics.is_empty() {
            for d in &diagnostics {
                eprintln!("lighting: {d}");
            }
            eprintln!("lighting: {source} not applied; keeping the last good values");
        } else {
            let config = config.with_sidecars(presets.lighting);
            let table = match self.game {
                Game::Myth2 => map_table(&config, &self.mesh_id, &self.mesh_name),
                Game::Tfl | Game::Myth3 => self.mesh_id.as_str(),
            };
            let mut new = resolve_lighting_in(self.game, self.mode, &config, &self.flags, table);
            new.point_shadows = lighting.point_shadows;
            new.set_night_brightness(night_brightness);
            let describe = |l: &MapLighting| match (l.enabled, l.sun) {
                (true, Some(s)) => format!(
                    "ambient {:?}, light intensity {}, sun elev {:.1} az {:.1} int {:.2} shadow {:.2} soft {:.2}",
                    l.ambient_tint,
                    l.light_intensity,
                    s.elevation,
                    s.azimuth,
                    s.intensity,
                    s.shadow_strength,
                    s.softness
                ),
                (true, None) => format!(
                    "ambient {:?}, light intensity {}",
                    l.ambient_tint, l.light_intensity
                ),
                (false, Some(s)) => format!(
                    "daytime sun elev {:.1} az {:.1} int {:.2} shadow {:.2} soft {:.2}",
                    s.elevation, s.azimuth, s.intensity, s.shadow_strength, s.softness
                ),
                (false, None) => "unlit".to_owned(),
            };
            if new == *lighting {
                eprintln!(
                    "lighting: {source} reloaded for {}: no change",
                    self.mesh_id
                );
            } else {
                eprintln!(
                    "lighting: {source} reloaded for {}: {} -> {}",
                    self.mesh_id,
                    describe(lighting),
                    describe(&new)
                );
            }
            *lighting = new;
        }

        let (new_proj, proj_diags) = if self.active_plugins == projectile_lighting.active_plugins()
        {
            for d in presets.diagnostics.for_projectiles() {
                eprintln!("projectile_lighting: {d}");
            }
            projectile_lighting.reload_from_user_toml_with_sidecars(
                &text,
                &source,
                presets.projectile_lighting,
                Vec::new(),
            )
        } else {
            let proj_presets = discover_presets(
                self.game,
                self.plugins_dir.as_deref(),
                self.config_dir.as_deref(),
                projectile_lighting.active_plugins(),
            );
            for d in proj_presets.diagnostics.for_projectiles() {
                eprintln!("projectile_lighting: {d}");
            }
            projectile_lighting.reload_from_user_toml_with_sidecars(
                &text,
                &source,
                proj_presets.projectile_lighting,
                Vec::new(),
            )
        };
        if !proj_diags.is_empty() {
            for d in &proj_diags {
                eprintln!("projectile_lighting: {d}");
            }
            eprintln!("projectile_lighting: {source} not applied; keeping the last good values");
            return false;
        }
        if new_proj != **projectile_lighting {
            eprintln!("projectile_lighting: {source} reloaded");
            *projectile_lighting = std::sync::Arc::new(new_proj);
            return true;
        }
        false
    }
}
