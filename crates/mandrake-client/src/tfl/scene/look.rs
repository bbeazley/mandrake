use clap::Parser;
use tracing::info;

use crate::app::view_settings::ViewSettings;
use crate::args::Args;
use crate::render_passes::{SceneLighting, WorldFiltering, WorldLook};
use crate::tfl_map::TflMap;

pub(super) fn resolve_tfl_enhancement_packs(
    tfl_dir: &std::path::Path,
    myth2_archive: &std::path::Path,
    plugin_args: &[String],
    selection: &crate::args::EnhancementPackSelection,
) -> Vec<(String, std::path::PathBuf)> {
    if matches!(selection, crate::args::EnhancementPackSelection::None) {
        return Vec::new();
    }
    let mut plugin_dirs = vec![tfl_dir.join("plugins")];
    if let Some(myth2_plugins) = myth2_archive
        .parent()
        .and_then(std::path::Path::parent)
        .map(|g| g.join("plugins"))
        && myth2_plugins != plugin_dirs[0]
    {
        plugin_dirs.push(myth2_plugins);
    }

    match selection {
        crate::args::EnhancementPackSelection::None => Vec::new(),
        crate::args::EnhancementPackSelection::Explicit(enhancement_pack_args) => {
            let mut explicit_names = enhancement_pack_args.clone();
            for plugin in plugin_args {
                let trimmed = plugin.trim();
                if !explicit_names
                    .iter()
                    .any(|existing| existing.trim().eq_ignore_ascii_case(trimmed))
                {
                    explicit_names.push(plugin.clone());
                }
            }
            let explicit_packs = crate::map_load::enhancement_packs_in_dirs(
                &plugin_dirs,
                &explicit_names,
                &[],
                false,
            );
            for wanted in enhancement_pack_args {
                let trimmed = wanted.trim();
                if !explicit_packs
                    .iter()
                    .any(|(found, _)| found.trim().eq_ignore_ascii_case(trimmed))
                {
                    tracing::warn!("Enhancement pack {wanted:?} was not found in plugins/");
                }
            }
            explicit_packs
        }
        crate::args::EnhancementPackSelection::Auto => {
            let from_plugins =
                crate::map_load::enhancement_packs_in_dirs(&plugin_dirs, plugin_args, &[], false);
            if !from_plugins.is_empty() {
                from_plugins
            } else {
                crate::map_load::enhancement_packs_in_dirs(&plugin_dirs, &[], &[], true)
            }
        }
    }
}

pub(super) fn tfl_landscape_detail(
    args: &Args,
    map: &TflMap,
) -> Option<std::sync::Arc<mandrake_render::detail::LandscapeDetail>> {
    let vfs = mandrake_common::game_vfs();
    let tfl_dir = args
        .tfl_data
        .clone()
        .unwrap_or_else(crate::tfl_map::default_tfl_dir);
    let selection = args.enhancement_pack_selection();
    let packs: Vec<mandrake_tag::TagArchive> =
        resolve_tfl_enhancement_packs(&tfl_dir, &args.archive, &args.plugin, &selection)
            .iter()
            .filter_map(|(_, p)| mandrake_tag::TagArchive::open(vfs, &p.to_string_lossy()).ok())
            .collect();
    let search: Vec<&mandrake_tag::TagArchive> =
        packs.iter().chain(std::iter::once(&map.archive)).collect();
    crate::map_load::load_landscape_detail(&search, &map.mesh)
}

pub(crate) struct TflLook {
    pub(super) view: ViewSettings,
    pub(super) fog: Option<crate::fog::MapFog>,
    pub(super) lighting: Option<crate::lighting::MapLighting>,
    pub(super) projectile_lighting: std::sync::Arc<crate::lighting::ProjectileLightingConfig>,
    pub(super) projectile_lighting_gen: u64,
    pub(super) fog_reload: Option<crate::fog::FogReload>,
    pub(super) lighting_reload: Option<crate::lighting::LightingReload>,
    pub(super) detail: Option<std::sync::Arc<mandrake_render::detail::LandscapeDetail>>,
    pub(super) water: Option<mandrake_view::water::WaterSettings>,
    pub(super) fog_seconds_override: Option<f32>,
    pub(super) point_shadows: bool,
}

pub(super) fn tfl_fire_enhanced_warning(fire: crate::args::Fire) -> Option<&'static str> {
    (fire == crate::args::Fire::Enhanced)
        .then_some("--fire enhanced is not supported in TFL and is ignored")
}

pub(super) fn tfl_point_shadows_enabled(
    args: &Args,
    extras: crate::args::TflExtras,
    headless: bool,
) -> bool {
    if headless {
        extras.lighting && args.lighting == Some(crate::args::Lighting::On)
    } else {
        extras.lighting
    }
}

impl TflLook {
    pub(crate) fn new(args: &Args, map: &TflMap, view: &ViewSettings, headless: bool) -> Self {
        if let Some(warning) = tfl_fire_enhanced_warning(view.fire) {
            tracing::warn!("{warning}");
            eprintln!("tfl: {warning}");
        }
        let extras = view.extras;
        let fog = extras
            .fog
            .then(|| {
                if headless {
                    crate::fog::MapFog::at_map_load_headless(args, &map.mesh)
                } else {
                    crate::fog::MapFog::at_map_load(args, &map.mesh)
                }
            })
            .filter(crate::fog::MapFog::has_height_fog);
        let lighting = extras.lighting.then(|| {
            let config = if headless && args.conf.is_none() {
                crate::lighting::LightingConfig::defaults()
            } else {
                let (config, _, diagnostics) = crate::lighting::load_native(args.conf.as_deref());
                for d in &diagnostics {
                    eprintln!("lighting: {d}");
                }
                config
            };
            let mut resolved = crate::lighting::resolve_lighting_in(
                mandrake_tag::tfl::Game::Tfl,
                crate::args::Lighting::On,
                &config,
                &crate::lighting::flag_layer(args),
                map.mesh.mesh_id.as_str(),
            );
            resolved
                .set_night_brightness(crate::lighting::initial_night_brightness(args, headless));
            resolved
        });
        info!(
            "TFL look: detail shadows {}, fog {}, lighting {:?}, reflections' soft edge {}",
            extras.detail_shadows,
            fog.is_some(),
            lighting.filter(|l| l.enabled),
            view.reflection_soft_edge,
        );
        let lighting_reload = lighting.filter(|_| !headless).and_then(|_| {
            crate::lighting::LightingReload::for_tfl(args, map.mesh.mesh_id.as_str())
        });
        let fog_reload = fog
            .as_ref()
            .filter(|_| !headless)
            .and_then(|f| crate::fog::FogReload::at_map_load(args, &map.mesh, f));
        let detail = view
            .detail_textures
            .then(|| tfl_landscape_detail(args, map))
            .flatten();
        let mesh_id = map.mesh.mesh_id.as_str();
        let water = view
            .water_on(mesh_id)
            .then(|| crate::water_config::load(args.conf.as_deref(), headless, mesh_id));
        let projectile_lighting = if extras.lighting
            || view.fire == crate::args::Fire::Enhanced
            || args.conf.is_some()
        {
            let plugins_dir = crate::lighting::projectiles::tfl_plugins_dir(args);
            let (cfg, _, diags) = crate::lighting::ProjectileLightingConfig::load_native(
                args.conf.as_deref(),
                headless,
                Some(&plugins_dir),
                &args.plugin,
            );
            for d in &diags {
                eprintln!("projectile_lighting: {d}");
            }
            std::sync::Arc::new(cfg)
        } else {
            std::sync::Arc::clone(&crate::lighting::projectiles::DEFAULT_PROJECTILE_LIGHTING_CONFIG)
        };
        let point_shadows = tfl_point_shadows_enabled(args, extras, headless);
        Self {
            view: view.clone(),
            fog,
            lighting,
            projectile_lighting,
            projectile_lighting_gen: 0,
            fog_reload,
            lighting_reload,
            detail,
            water,
            fog_seconds_override: None,
            point_shadows,
        }
    }

    pub(super) fn poll_reloads(&mut self) {
        if let (Some(reload), Some(fog)) = (self.fog_reload.as_mut(), self.fog.as_mut()) {
            reload.poll(fog);
        }
        if let (Some(reload), Some(lighting)) =
            (self.lighting_reload.as_mut(), self.lighting.as_mut())
            && reload.poll_with_projectiles(lighting, &mut self.projectile_lighting)
        {
            self.projectile_lighting_gen = self.projectile_lighting_gen.wrapping_add(1);
        }
    }

    pub(super) fn lit(&self) -> Option<&crate::lighting::MapLighting> {
        self.lighting.as_ref().filter(|l| l.enabled)
    }

    pub(super) fn daytime_bounce_enabled(&self) -> bool {
        self.lit().is_none()
            && (self.view.extras.lighting || self.view.fire == crate::args::Fire::Enhanced)
    }

    pub(crate) fn night_brightness(&self) -> Option<i16> {
        self.lighting.as_ref().map(|l| l.night_brightness)
    }

    pub(crate) fn set_night_brightness(&mut self, pct: i16) -> bool {
        if let Some(lighting) = self.lighting.as_mut() {
            lighting.set_night_brightness(pct);
            lighting.enabled
        } else {
            false
        }
    }

    pub(crate) fn tfl_1_5() -> Self {
        let mut view = ViewSettings::of(&Args::parse_from(["mandrake"]));
        view.reflection_soft_edge = false;
        view.extras = crate::args::TflExtras {
            detail_shadows: false,
            fog: false,
            lighting: false,
        };
        Self {
            view,
            fog: None,
            lighting: None,
            projectile_lighting: std::sync::Arc::clone(
                &crate::lighting::projectiles::DEFAULT_PROJECTILE_LIGHTING_CONFIG,
            ),
            projectile_lighting_gen: 0,
            fog_reload: None,
            lighting_reload: None,
            detail: None,
            water: None,
            fog_seconds_override: None,
            point_shadows: false,
        }
    }

    #[cfg(all(test, feature = "slow-tests"))]
    pub(crate) fn view(&self) -> &ViewSettings {
        &self.view
    }

    pub(crate) fn detail_shadows(&self) -> bool {
        self.view.extras.detail_shadows
    }

    pub(in crate::tfl) fn world_look<'a>(
        &'a self,
        lights: &'a [mandrake_render::PointLight],
    ) -> WorldLook<'a> {
        let (lighting, fire_lights) = match self.lit() {
            Some(l) => (
                Some(SceneLighting {
                    ambient_tint: l.ambient_tint,
                    enabled: true,
                    lights,
                }),
                &[][..],
            ),
            None if self.daytime_bounce_enabled() => (None, lights),
            None => (None, &[][..]),
        };
        WorldLook {
            filtering: WorldFiltering::tfl(self.view.sampling, self.view.sprite_filter),
            fog: self.fog.as_ref().map(|f| {
                (
                    f,
                    self.fog_seconds_override.unwrap_or_else(|| f.seconds_now()),
                )
            }),
            lighting,
            fire_lights,
            point_shadows_enabled: self.point_shadows,
        }
    }
}
