use crate::conf::layered::map_key;
use crate::landscape_override::{LandscapeSource, PresetOrigin};
pub(crate) use mandrake_conf::preset_sidecar::{
    PresetWaterColorMode, WaterEntry, WaterPresetLayer, WaterTablePatch,
    parse_water_table_with_origin,
};
use mandrake_tag::tfl::Game;
use mandrake_view::water::{WaterColorMode, WaterSettings};
use std::path::Path;

pub static DEFAULT_WATER_TOML: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| crate::conf::shipped_table(&["water"]));

pub(crate) fn apply_water_patch(patch: &WaterTablePatch, settings: &mut WaterSettings) {
    for &entry in &patch.entries {
        match entry {
            WaterEntry::ColorMode(v) => {
                settings.color_mode = match v {
                    PresetWaterColorMode::Map => WaterColorMode::Map,
                    PresetWaterColorMode::Color => WaterColorMode::Color,
                };
            }
            WaterEntry::LightFallback(v) => settings.light_fallback = v,
            WaterEntry::Bool(key, v) => match key {
                "wet_sand" => settings.wet_sand = v,
                "river_bed" => settings.river_bed = v,
                "infer_surface" => settings.infer_surface = v,
                "wind_ripples" => settings.wind_ripples = v,
                "gusts" => settings.gusts = v,
                "shelter" => settings.shelter = v,
                "physical" => settings.physical = v,
                "refraction" => settings.refraction = v,
                "ripples" => settings.ripples = v,
                "scatter_tint" => settings.scatter_tint = v,
                "caustics" => settings.caustics = v,
                "ssr" => settings.ssr = v,
                "foam" => settings.foam = v,
                "flow" => settings.flow = v,
                _ => unreachable!("unknown water bool key {key}"),
            },
            WaterEntry::Triple(key, v) => match key {
                "pure_absorption" => settings.pure_absorption = v,
                "dissolved_absorption" => settings.dissolved_absorption = v,
                "water_color" => settings.water_color = v,
                "absorption" => settings.absorption = v,
                "light_direction" => {
                    settings.light_direction = Some(v);
                    settings.sun_aligned_light = false;
                }
                _ => unreachable!("unknown water triple key {key}"),
            },
            WaterEntry::Float(key, v) => match key {
                "color_scale" => settings.color_scale = v,
                "color_radius" => settings.color_radius = v,
                "surface_opacity" => settings.surface_opacity = v,
                "shore_fade" => settings.shore_fade = v,
                "surface_fade" => settings.surface_fade = v,
                "shallow_tint" => settings.shallow_tint = v,
                "deep_max" => settings.deep_max = v,
                "wave_depth" => settings.wave_depth = v,
                "normal_strength" => settings.normal_strength = v,
                "swell" => settings.swell = v,
                "reflection_min" => settings.reflection_min = v,
                "fresnel_power" => settings.fresnel_power = v,
                "specular" => settings.specular = v,
                "shininess" => settings.shininess = v,
                "sheen_tint" => settings.sheen_tint = v,
                "light_fit_min_r2" => settings.light_fit_min_r2 = v,
                "meters_per_cell" => settings.meters_per_cell = v,
                "turbidity" => settings.turbidity = v,
                "turbidity_absorption" => settings.turbidity_absorption = v,
                "backscatter_ratio" => settings.backscatter_ratio = v,
                "subsurface_scattering" => settings.subsurface_scattering = v,
                "caustics_strength" => settings.caustics_strength = v,
                "refraction_strength" => settings.refraction_strength = v,
                "ripple_strength" => settings.ripple_strength = v,
                "ripple_damping" => settings.ripple_damping = v,
                "wet_height" => settings.wet_height = v,
                "ripple_wind_scale" => settings.ripple_wind_scale = v,
                "ripple_calm" => settings.ripple_calm = v,
                "ripple_min_wavelength" => settings.ripple_min_wavelength = v,
                "ripple_max_wavelength" => settings.ripple_max_wavelength = v,
                "choppiness" => settings.choppiness = v,
                "swell_height" => settings.swell_height = v,
                "swell_wavelength" => settings.swell_wavelength = v,
                "swell_steepness" => settings.swell_steepness = v,
                "shore_waves" => settings.shore_waves = v,
                "gust_scale" => settings.gust_scale = v,
                "gust_strength" => settings.gust_strength = v,
                "gust_speed" => settings.gust_speed = v,
                "glint_sparkle" => settings.glint_sparkle = v,
                "reflection_strength" => settings.reflection_strength = v,
                "reflection_distortion" => settings.reflection_distortion = v,
                "reflection_blur" => settings.reflection_blur = v,
                "ssr_strength" => settings.ssr_strength = v,
                "glint_facet" => settings.glint_facet = v,
                "glint_lifetime" => settings.glint_lifetime = v,
                "glint_size" => settings.glint_size = v,
                "bed_blur" => settings.bed_blur = v,
                "shore_swash" => settings.shore_swash = v,
                "min_depth" => settings.min_depth = v,
                "foam_strength" => settings.foam_strength = v,
                "flow_speed" => settings.flow_speed = v,
                "wet_darken" => settings.wet_darken = v,
                "wet_specular" => settings.wet_specular = v,
                "wet_distance" => settings.wet_distance = v,
                _ => unreachable!("unknown water float key {key}"),
            },
        }
    }
}

pub(crate) fn apply_water_layer_for(
    layer: &WaterPresetLayer,
    settings: &mut WaterSettings,
    game: Game,
    mesh: Option<&str>,
) {
    apply_water_patch(&layer.default, settings);
    if let Some(mesh) = mesh {
        let key = map_key(game, mesh);
        if let Some(patch) = layer.maps.get(&key) {
            apply_water_patch(patch, settings);
        }
    }
}

fn parse_water_text(
    text: &str,
    source: &str,
    origin: PresetOrigin<'_>,
) -> Option<WaterPresetLayer> {
    let (layer, diags) = parse_water_table_with_origin(text, source, origin);
    for d in &diags {
        tracing::warn!("{d}");
    }
    if diags
        .iter()
        .any(|d| d.message.starts_with("TOML syntax error"))
    {
        None
    } else {
        Some(layer)
    }
}

#[cfg(test)]
pub(crate) fn merge_in(
    settings: &mut WaterSettings,
    text: &str,
    source: &str,
    game: Game,
    mesh: Option<&str>,
) {
    if let Some(layer) = parse_water_text(text, source, PresetOrigin::Filesystem(None)) {
        apply_water_layer_for(&layer, settings, game, mesh);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WaterMapLandscapeInfo {
    pub(crate) landscape: Option<LandscapeSource>,
    pub(crate) explicit_map_river_bed: bool,
}

pub(crate) fn resolve_map_landscape_info(
    conf: Option<&Path>,
    headless: bool,
    game: Game,
    mesh: &str,
    sidecars: &[WaterPresetLayer],
) -> WaterMapLandscapeInfo {
    let key = map_key(game, mesh);
    let mut out = WaterMapLandscapeInfo::default();
    let mut observe_layer = |layer: &WaterPresetLayer| {
        if let Some(patch) = layer.maps.get(&key) {
            if patch.landscape.is_some() {
                out.landscape = patch.landscape.clone();
            }
            if patch.has_explicit_river_bed() {
                out.explicit_map_river_bed = true;
            }
        }
    };
    if let Some(shipped) = parse_water_text(
        &DEFAULT_WATER_TOML,
        "mandrake.default.toml",
        PresetOrigin::Filesystem(None),
    ) {
        observe_layer(&shipped);
    }
    for sidecar in sidecars {
        observe_layer(sidecar);
    }
    if let Some(conf_path) = crate::conf::to_read(conf, headless)
        && let Ok(text) = crate::conf::read_table(&conf_path, &["water"])
        && let Some(user_layer) = parse_water_text(
            &text,
            &conf_path.display().to_string(),
            PresetOrigin::Filesystem(conf_path.parent()),
        )
    {
        observe_layer(&user_layer);
    }
    out
}

pub(crate) fn load_with_presets_and_swap(
    conf: Option<&Path>,
    headless: bool,
    game: Game,
    mesh: &str,
    sidecars: &[WaterPresetLayer],
    water_swapped_landscape: bool,
) -> WaterSettings {
    let mut base = WaterSettings::default();
    let key = map_key(game, mesh);
    let mut explicit_map_river_bed = false;
    if let Some(shipped) = parse_water_text(
        &DEFAULT_WATER_TOML,
        "mandrake.default.toml",
        PresetOrigin::Filesystem(None),
    ) {
        apply_water_layer_for(&shipped, &mut base, game, Some(mesh));
        if shipped
            .maps
            .get(&key)
            .is_some_and(WaterTablePatch::has_explicit_river_bed)
        {
            explicit_map_river_bed = true;
        }
    }
    for sidecar in sidecars {
        apply_water_layer_for(sidecar, &mut base, game, Some(mesh));
        if sidecar
            .maps
            .get(&key)
            .is_some_and(WaterTablePatch::has_explicit_river_bed)
        {
            explicit_map_river_bed = true;
        }
    }
    let conf_path = crate::conf::to_read(conf, headless);
    let base_dir = conf_path
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf);
    let (mut settings, _, diagnostics) = crate::conf::load_table(
        conf_path,
        &["water"],
        || base,
        |text, source| {
            let mut settings = base;
            if let Some(user_layer) =
                parse_water_text(text, source, PresetOrigin::Filesystem(base_dir.as_deref()))
            {
                if user_layer
                    .maps
                    .get(&key)
                    .is_some_and(WaterTablePatch::has_explicit_river_bed)
                {
                    explicit_map_river_bed = true;
                }
                apply_water_layer_for(&user_layer, &mut settings, game, Some(mesh));
            }
            (settings, Vec::new())
        },
    );
    for d in &diagnostics {
        tracing::warn!("{d}");
    }
    if water_swapped_landscape && !explicit_map_river_bed {
        settings.river_bed = false;
    }
    settings
}

pub(crate) fn align_with_sun(
    settings: &mut WaterSettings,
    sun: Option<crate::lighting::DirectionalSun>,
) {
    if settings.light_direction.is_none() || settings.sun_aligned_light {
        match sun {
            Some(sun) => {
                settings.light_direction = Some(sun.direction());
                settings.sun_aligned_light = true;
            }
            None => {
                settings.light_direction = None;
                settings.sun_aligned_light = false;
            }
        }
    }
}
