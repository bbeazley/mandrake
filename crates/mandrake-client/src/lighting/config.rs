use crate::args::Lighting;
use crate::conf::layered::{Field, Layer, Layered, LayeredFile};
use crate::conf::presets::PluginPresets;
#[cfg(test)]
use crate::conf::presets::{
    discover_presets, myth2_plugins_dir, resolve_active_plugins, sidecar_config_dir,
};
use crate::controls::Diagnostic;
use crate::landscape_override::PresetOrigin;
use mandrake_conf::NIGHT_BRIGHTNESS_DEFAULT;
pub use mandrake_conf::preset_sidecar::LightingLayer;
use mandrake_tag::MeshTag;
use mandrake_tag::tfl::Game;
use std::path::{Path, PathBuf};
use tracing::info;

use super::projectiles::{DAYTIME_BOUNCE_SCALE, LightningLightSpec, ProjectileLightSpec};

pub(crate) const DAYTIME_RADIUS_SCALE: f32 = 0.60;
pub(crate) const DAYTIME_RADIUS_MIN: f32 = 3.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum LightScaleMode {
    Night(f32),
    Daytime,
    Blended { blend: f32, map_intensity: f32 },
}

impl LightScaleMode {
    pub(crate) fn projectile_intensity(self, spec: &ProjectileLightSpec) -> f32 {
        match self {
            Self::Night(map_intensity) => spec.intensity * map_intensity,
            Self::Daytime => spec.effective_daytime_intensity(),
            Self::Blended {
                blend,
                map_intensity,
            } => crate::fire_fx::lerp_f32(
                spec.effective_daytime_intensity(),
                spec.intensity * map_intensity,
                blend.clamp(0.0, 1.0),
            ),
        }
    }

    pub(crate) fn lightning_intensity(self, spec: &LightningLightSpec) -> f32 {
        match self {
            Self::Night(map_intensity) => spec.intensity * map_intensity,
            Self::Daytime => spec.effective_daytime_intensity(),
            Self::Blended {
                blend,
                map_intensity,
            } => crate::fire_fx::lerp_f32(
                spec.effective_daytime_intensity(),
                spec.intensity * map_intensity,
                blend.clamp(0.0, 1.0),
            ),
        }
    }

    pub(crate) fn heuristic_intensity(self, base: f32) -> f32 {
        match self {
            Self::Night(map_intensity) => base * map_intensity,
            Self::Daytime => base * DAYTIME_BOUNCE_SCALE,
            Self::Blended {
                blend,
                map_intensity,
            } => crate::fire_fx::lerp_f32(
                base * DAYTIME_BOUNCE_SCALE,
                base * map_intensity,
                blend.clamp(0.0, 1.0),
            ),
        }
    }

    pub(crate) fn radius(self, night_radius: f32) -> f32 {
        let day_radius = (night_radius * DAYTIME_RADIUS_SCALE)
            .max(DAYTIME_RADIUS_MIN)
            .min(night_radius);
        match self {
            Self::Night(_) => night_radius,
            Self::Daytime => day_radius,
            Self::Blended { blend, .. } => {
                crate::fire_fx::lerp_f32(day_radius, night_radius, blend.clamp(0.0, 1.0))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ResolvedSceneAmbient {
    pub(crate) ambient_tint: [f32; 3],
    pub(crate) ambient_blend: f32,
}

pub(crate) fn apply_ambient_pulse(
    base_ambient_tint: [f32; 3],
    base_enabled: bool,
    pulse: Option<crate::fire_fx::AmbientPulse>,
) -> ResolvedSceneAmbient {
    let Some(pulse) = pulse else {
        return ResolvedSceneAmbient {
            ambient_tint: base_ambient_tint,
            ambient_blend: if base_enabled { 1.0 } else { 0.0 },
        };
    };
    let d = pulse.darkness.clamp(0.0, 1.0);
    if d <= 0.0 {
        return ResolvedSceneAmbient {
            ambient_tint: base_ambient_tint,
            ambient_blend: if base_enabled { 1.0 } else { 0.0 },
        };
    }
    let blend = (d * (2.0 - d)).clamp(0.0, 1.0);
    let night_scale = 1.0 - 0.75 * d;
    let pulse_night_tint = [
        (pulse.color[0] * night_scale).clamp(0.0, 1.0),
        (pulse.color[1] * night_scale).clamp(0.0, 1.0),
        (pulse.color[2] * night_scale).clamp(0.0, 1.0),
    ];
    if !base_enabled {
        return ResolvedSceneAmbient {
            ambient_tint: pulse_night_tint,
            ambient_blend: blend,
        };
    }
    let pulse_unlit = [
        1.0 + (pulse_night_tint[0] - 1.0) * blend,
        1.0 + (pulse_night_tint[1] - 1.0) * blend,
        1.0 + (pulse_night_tint[2] - 1.0) * blend,
    ];
    let peak = pulse.color[0].max(pulse.color[1]).max(pulse.color[2]);
    let tint_norm = if peak > 1.0e-4 {
        [
            pulse.color[0] / peak,
            pulse.color[1] / peak,
            pulse.color[2] / peak,
        ]
    } else {
        [0.0, 0.0, 0.0]
    };
    let deepen_scale = 1.0 - 0.35 * d;
    let factor_mix = d * 0.65;
    let mut out = [0.0f32; 3];
    for c in 0..3 {
        let factor = 1.0 + (tint_norm[c] * deepen_scale - 1.0) * factor_mix;
        out[c] = (base_ambient_tint[c] * factor)
            .min(pulse_unlit[c])
            .min(base_ambient_tint[c])
            .clamp(0.0, 1.0);
    }
    ResolvedSceneAmbient {
        ambient_tint: out,
        ambient_blend: 1.0,
    }
}

pub(crate) const NIGHT_BRIGHTNESS_HUD_PREFIX: &[u8] = b"Night Brightness: ";

pub fn apply_night_brightness(base_ambient_tint: [f32; 3], pct: i16) -> [f32; 3] {
    let pct = mandrake_conf::clamp_night_brightness(pct);
    if pct == 0 {
        return base_ambient_tint;
    }
    if pct > 0 {
        let s = (f32::from(pct) / 100.0) * 0.75;
        base_ambient_tint.map(|c| (c + (1.0 - c) * s).clamp(0.0, 1.0))
    } else {
        let s = (f32::from(-pct) / 100.0) * 0.8;
        base_ambient_tint.map(|c| (c * (1.0 - s)).clamp(0.0, 1.0))
    }
}

pub fn night_brightness_hud_message(pct: i16, map_lit: bool) -> String {
    let pct = mandrake_conf::clamp_night_brightness(pct);
    match (pct, map_lit) {
        (0, true) => "Night Brightness: 0% (Default)".to_owned(),
        (0, false) => "Night Brightness: 0% (Default, night maps)".to_owned(),
        (v, true) if v > 0 => format!("Night Brightness: +{v}%"),
        (v, false) if v > 0 => format!("Night Brightness: +{v}% (night maps)"),
        (v, true) => format!("Night Brightness: {v}%"),
        (v, false) => format!("Night Brightness: {v}% (night maps)"),
    }
}

pub(crate) fn initial_night_brightness(args: &crate::args::Args, headless: bool) -> i16 {
    if let Some(pct) = args.night_brightness {
        return mandrake_conf::clamp_night_brightness(pct);
    }
    crate::conf::to_read(args.conf.as_deref(), headless)
        .and_then(|path| crate::settings::load_night_brightness(&path).ok().flatten())
        .map_or(
            NIGHT_BRIGHTNESS_DEFAULT,
            mandrake_conf::clamp_night_brightness,
        )
}

pub static DEFAULT_LIGHTING_TOML: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| crate::conf::shipped_table(&["lighting"]));

pub const DEFAULT_LIGHT_INTENSITY: f32 = 1.125;
pub const DEFAULT_SUN_ELEVATION: f32 = 25.0;
pub const DEFAULT_SUN_AZIMUTH: f32 = -134.3;
pub const DEFAULT_SUN_COLOR: [f32; 3] = [1.0, 0.85, 0.65];
pub const DEFAULT_SUN_SOFTNESS: f32 = mandrake_render::DEFAULT_SUN_SOFTNESS;
pub const MAX_ACTIVE_LIGHTS: usize = mandrake_render::MAX_LIGHTS;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectionalSun {
    pub elevation: f32,
    pub azimuth: f32,
    pub color: [f32; 3],
    pub intensity: f32,
    pub shadow_strength: f32,
    pub softness: f32,
}

impl DirectionalSun {
    pub fn direction(self) -> [f32; 3] {
        mandrake_view::water::light_from_angles(self.elevation, self.azimuth)
    }

    pub fn to_sun_shadow_config_from_bounds(
        self,
        bounds: mandrake_render::SunShadowBounds,
    ) -> mandrake_render::SunShadowConfig {
        mandrake_render::SunShadowConfig {
            sun_dir: self.direction(),
            sun_color: self.color,
            sun_intensity: self.intensity,
            sun_shadow_strength: self.shadow_strength,
            sun_softness: self.softness,
            focus: bounds.focus,
            half_x: bounds.half_x,
            half_y: bounds.half_y,
            cam_right_xz: bounds.cam_right_xz,
        }
    }
}

impl Layer for LightingLayer {
    const FIELDS: &'static [Field<Self>] = &[
        Field::Number {
            key: "darkness",
            slot: |l| &mut l.darkness,
            allowed: |v| (0.0..=1.0).contains(&v),
            range: "from 0 to 1",
        },
        Field::Number {
            key: "light_intensity",
            slot: |l| &mut l.light_intensity,
            allowed: |v| (0.0..=20.0).contains(&v),
            range: "from 0 to 20",
        },
        Field::Color {
            key: "ambient_color",
            slot: |l| &mut l.ambient_color,
            example: "[0.25, 0.32, 0.45]",
            maps_only: false,
        },
        Field::Number {
            key: "sun_elevation",
            slot: |l| &mut l.sun_elevation,
            allowed: |v| (3.0..=89.0).contains(&v),
            range: "from 3 to 89",
        },
        Field::Number {
            key: "sun_azimuth",
            slot: |l| &mut l.sun_azimuth,
            allowed: |v| (-360.0..=360.0).contains(&v),
            range: "from -360 to 360",
        },
        Field::Color {
            key: "sun_color",
            slot: |l| &mut l.sun_color,
            example: "[1.0, 0.56, 0.24]",
            maps_only: false,
        },
        Field::Number {
            key: "sun_intensity",
            slot: |l| &mut l.sun_intensity,
            allowed: |v| (0.0..=3.0).contains(&v),
            range: "from 0 to 3",
        },
        Field::Number {
            key: "sun_shadow_strength",
            slot: |l| &mut l.sun_shadow_strength,
            allowed: |v| (0.0..=1.0).contains(&v),
            range: "from 0 to 1",
        },
        Field::Number {
            key: "sun_softness",
            slot: |l| &mut l.sun_softness,
            allowed: |v| (0.0..=3.0).contains(&v),
            range: "from 0 to 3",
        },
        Field::Bool {
            key: "neutral_landscape_shading",
            slot: |l| &mut l.neutral_landscape_shading,
            maps_only: false,
        },
        Field::LandscapeTag {
            key: "landscape_tag",
            slot: |l| &mut l.landscape,
        },
        Field::LandscapeFile {
            key: "landscape_file",
            slot: |l| &mut l.landscape,
        },
    ];
    const EXPECTED: [&'static str; 2] = [
        "darkness, ambient_color, light_intensity, sun_elevation, sun_azimuth, sun_color, sun_intensity, sun_shadow_strength, sun_softness, or neutral_landscape_shading",
        "darkness, ambient_color, light_intensity, sun_elevation, sun_azimuth, sun_color, sun_intensity, sun_shadow_strength, sun_softness, neutral_landscape_shading, landscape_tag, or landscape_file",
    ];
    const LOWERCASE_TAGS: bool = true;
}

#[derive(Clone, Debug, PartialEq)]
pub struct LightingConfig {
    layered: Layered<LightingLayer>,
    sidecars: Vec<LayeredFile<LightingLayer>>,
}

impl Default for LightingConfig {
    fn default() -> Self {
        Self::defaults()
    }
}

impl LightingConfig {
    pub fn defaults() -> Self {
        Self {
            layered: Layered::of_shipped(&DEFAULT_LIGHTING_TOML, "lighting"),
            sidecars: Vec::new(),
        }
    }

    #[cfg(test)]
    pub fn with_override(text: &str, source: &str) -> (Self, Vec<Diagnostic>) {
        Self::with_override_from_dir(text, source, None)
    }

    pub(crate) fn with_override_from_dir(
        text: &str,
        source: &str,
        base_dir: Option<&Path>,
    ) -> (Self, Vec<Diagnostic>) {
        let (layered, diags) = Layered::of_shipped(&DEFAULT_LIGHTING_TOML, "lighting")
            .with_user_origin(text, source, PresetOrigin::Filesystem(base_dir));
        (
            Self {
                layered,
                sidecars: Vec::new(),
            },
            diags,
        )
    }

    pub(crate) fn with_sidecars(self, sidecars: Vec<LayeredFile<LightingLayer>>) -> Self {
        Self { sidecars, ..self }
    }

    pub fn has_map(&self, mesh_tag: &str) -> bool {
        self.has_map_in(Game::Myth2, mesh_tag)
    }

    pub fn has_map_in(&self, game: Game, mesh_tag: &str) -> bool {
        let key = Layered::<LightingLayer>::key(game, mesh_tag);
        self.layered.has_map_in(game, mesh_tag)
            || self.sidecars.iter().any(|s| s.maps.contains_key(&key))
    }

    fn map_only_has_landscape_fields_in(&self, game: Game, mesh_tag: &str) -> bool {
        let key = Layered::<LightingLayer>::key(game, mesh_tag);
        let mut found = false;
        for file in std::iter::once(&self.layered.shipped)
            .chain(self.sidecars.iter())
            .chain(std::iter::once(&self.layered.user))
        {
            if let Some(m) = file.maps.get(&key) {
                found = true;
                if !m.only_has_landscape_fields() {
                    return false;
                }
            }
        }
        found
    }

    pub(crate) fn resolve_layer_in(
        &self,
        game: Game,
        mesh_tag: &str,
        flags: &LightingLayer,
    ) -> LightingLayer {
        self.layered
            .resolve_layer_with_sidecars(&self.sidecars, game, mesh_tag, flags)
    }

    pub(crate) fn resolved_map_layer_in(
        &self,
        game: Game,
        mesh_id: &str,
        mesh_name: &str,
        flags: &LightingLayer,
    ) -> LightingLayer {
        let table = match game {
            Game::Myth2 => map_table(self, mesh_id, mesh_name),
            Game::Tfl | Game::Myth3 => mesh_id,
        };
        self.resolve_layer_in(game, table, flags)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapLighting {
    pub enabled: bool,
    pub ambient_tint: [f32; 3],
    pub base_ambient_tint: [f32; 3],
    pub night_brightness: i16,
    pub light_intensity: f32,
    pub point_shadows: bool,
    pub sun: Option<DirectionalSun>,
}

impl Default for MapLighting {
    fn default() -> Self {
        Self {
            enabled: false,
            ambient_tint: [1.0, 1.0, 1.0],
            base_ambient_tint: [1.0, 1.0, 1.0],
            night_brightness: NIGHT_BRIGHTNESS_DEFAULT,
            light_intensity: DEFAULT_LIGHT_INTENSITY,
            point_shadows: false,
            sun: None,
        }
    }
}

impl MapLighting {
    pub(crate) fn tracks_blast_pulses(&self) -> bool {
        self.enabled || self.point_shadows
    }

    pub fn set_night_brightness(&mut self, pct: i16) {
        let clamped = mandrake_conf::clamp_night_brightness(pct);
        self.night_brightness = clamped;
        self.ambient_tint = if self.enabled {
            apply_night_brightness(self.base_ambient_tint, clamped)
        } else {
            self.base_ambient_tint
        };
    }

    pub fn step_night_brightness(&mut self, delta: i16) -> i16 {
        let next = mandrake_conf::step_night_brightness(self.night_brightness, delta);
        self.set_night_brightness(next);
        next
    }

    #[cfg(test)]
    pub(crate) fn at_map_load(
        args: &crate::args::Args,
        mesh_tag: &MeshTag,
        mesh_name: &str,
    ) -> Self {
        let plugins_dir = myth2_plugins_dir(&args.archive);
        let active = resolve_active_plugins(&args.plugin, plugins_dir.as_deref());
        let conf_path = crate::conf::to_read(args.conf.as_deref(), false);
        let config_dir = sidecar_config_dir(args.conf.as_deref(), conf_path.as_deref(), false);
        let presets = discover_presets(
            Game::Myth2,
            plugins_dir.as_deref(),
            config_dir.as_deref(),
            &active,
        );
        Self::at_map_load_with_presets(args, mesh_tag, mesh_name, &presets)
    }

    pub(crate) fn at_map_load_with_presets(
        args: &crate::args::Args,
        mesh_tag: &MeshTag,
        mesh_name: &str,
        presets: &PluginPresets,
    ) -> Self {
        let (config, path, diagnostics) =
            load_native_with_presets(args.conf.as_deref(), false, presets);
        for d in &diagnostics {
            eprintln!("lighting: {d}");
        }
        if let Some(path) = &path {
            info!(
                "Lighting: {} merged over the shipped settings",
                path.display()
            );
        }
        let tag = map_table(&config, mesh_tag.mesh_id.as_str(), mesh_name);
        let mut resolved = resolve_lighting(
            args.lighting.unwrap_or_default(),
            &config,
            &flag_layer(args),
            tag,
        );
        resolved.point_shadows = args.lighting != Some(Lighting::Off);
        resolved.set_night_brightness(initial_night_brightness(args, false));
        resolved
    }

    #[cfg(test)]
    pub(crate) fn at_map_load_headless(
        args: &crate::args::Args,
        mesh_tag: &MeshTag,
        mesh_name: &str,
    ) -> Self {
        let plugins_dir = myth2_plugins_dir(&args.archive);
        let active = resolve_active_plugins(&args.plugin, plugins_dir.as_deref());
        let conf_path = crate::conf::to_read(args.conf.as_deref(), true);
        let config_dir = sidecar_config_dir(args.conf.as_deref(), conf_path.as_deref(), true);
        let presets = discover_presets(
            Game::Myth2,
            plugins_dir.as_deref(),
            config_dir.as_deref(),
            &active,
        );
        Self::at_map_load_headless_with_presets(args, mesh_tag, mesh_name, &presets)
    }

    pub(crate) fn at_map_load_headless_with_presets(
        args: &crate::args::Args,
        mesh_tag: &MeshTag,
        mesh_name: &str,
        presets: &PluginPresets,
    ) -> Self {
        let (config, _, diagnostics) =
            load_native_with_presets(args.conf.as_deref(), true, presets);
        for d in &diagnostics {
            eprintln!("lighting: {d}");
        }
        let tag = map_table(&config, mesh_tag.mesh_id.as_str(), mesh_name);
        let mut resolved = resolve_lighting(
            args.lighting.unwrap_or_default(),
            &config,
            &flag_layer(args),
            tag,
        );
        resolved.point_shadows = args.lighting == Some(Lighting::On);
        resolved.set_night_brightness(initial_night_brightness(args, true));
        resolved
    }
}

pub(crate) fn flag_layer(args: &crate::args::Args) -> LightingLayer {
    LightingLayer {
        darkness: args.lighting_darkness,
        ambient_color: args.lighting_ambient_color,
        light_intensity: args.lighting_light_intensity,
        sun_softness: args.lighting_sun_softness,
        ..Default::default()
    }
}

pub(super) fn map_table<'a>(
    config: &LightingConfig,
    mesh_id: &'a str,
    mesh_name: &'a str,
) -> &'a str {
    if config.has_map(mesh_id) {
        mesh_id
    } else {
        mesh_name
    }
}

pub(crate) fn resolve_lighting(
    lighting: Lighting,
    config: &LightingConfig,
    flags: &LightingLayer,
    mesh_name: &str,
) -> MapLighting {
    resolve_lighting_in(Game::Myth2, lighting, config, flags, mesh_name)
}

pub(crate) fn resolve_lighting_in(
    game: Game,
    lighting: Lighting,
    config: &LightingConfig,
    flags: &LightingLayer,
    mesh_name: &str,
) -> MapLighting {
    if lighting == Lighting::Off {
        return MapLighting::default();
    }

    let has_config = config.has_map_in(game, mesh_name);
    let has_cli_override = flags.darkness.is_some() || flags.ambient_color.is_some();
    let layer = config.resolve_layer_in(game, mesh_name, flags);
    let sun_intensity = layer.sun_intensity.unwrap_or(0.0);
    let sun_shadow_strength = layer.sun_shadow_strength.unwrap_or(0.0);
    let sun_softness = layer
        .sun_softness
        .unwrap_or(DEFAULT_SUN_SOFTNESS)
        .clamp(0.0, 3.0);
    let sun = (sun_intensity > 0.0 || sun_shadow_strength > 0.0).then(|| DirectionalSun {
        elevation: layer.sun_elevation.unwrap_or(DEFAULT_SUN_ELEVATION),
        azimuth: layer.sun_azimuth.unwrap_or(DEFAULT_SUN_AZIMUTH),
        color: layer.sun_color.unwrap_or(DEFAULT_SUN_COLOR),
        intensity: sun_intensity,
        shadow_strength: sun_shadow_strength,
        softness: sun_softness,
    });

    if !has_config && !has_cli_override {
        return MapLighting {
            sun,
            ..MapLighting::default()
        };
    }

    if !has_cli_override
        && flags.light_intensity.is_none()
        && sun.is_none()
        && layer.darkness.is_none()
        && layer.ambient_color.is_none()
        && config.map_only_has_landscape_fields_in(game, mesh_name)
    {
        return MapLighting {
            light_intensity: layer.light_intensity.unwrap_or(DEFAULT_LIGHT_INTENSITY),
            sun,
            ..MapLighting::default()
        };
    }

    let daytime_sun_only = sun.is_some()
        && (layer.darkness == Some(0.0)
            || (layer.darkness.is_none() && layer.ambient_color.is_none()));
    if daytime_sun_only {
        return MapLighting {
            light_intensity: layer.light_intensity.unwrap_or(DEFAULT_LIGHT_INTENSITY),
            sun,
            ..MapLighting::default()
        };
    }

    let darkness = layer.darkness.unwrap_or(0.4);
    let ambient_color = layer.ambient_color.unwrap_or([1.0, 1.0, 1.0]);
    let light_intensity = layer.light_intensity.unwrap_or(DEFAULT_LIGHT_INTENSITY);

    let ambient_tint = [
        ambient_color[0] * darkness,
        ambient_color[1] * darkness,
        ambient_color[2] * darkness,
    ];

    MapLighting {
        enabled: true,
        ambient_tint,
        base_ambient_tint: ambient_tint,
        night_brightness: NIGHT_BRIGHTNESS_DEFAULT,
        light_intensity,
        point_shadows: false,
        sun,
    }
}

#[cfg(test)]
pub(crate) fn resolve_ambient(
    lighting: Lighting,
    darkness: Option<f32>,
    ambient_color: Option<[f32; 3]>,
    mesh_name: &str,
) -> ([f32; 3], bool) {
    let config = LightingConfig::defaults();
    let flags = LightingLayer {
        darkness,
        ambient_color,
        ..Default::default()
    };
    let resolved = resolve_lighting(lighting, &config, &flags, mesh_name);
    (resolved.ambient_tint, resolved.enabled)
}

#[cfg(test)]
pub(crate) fn resolve_ambient_with_config(
    lighting: Lighting,
    config: &LightingConfig,
    darkness: Option<f32>,
    ambient_color: Option<[f32; 3]>,
    mesh_name: &str,
) -> ([f32; 3], bool) {
    let flags = LightingLayer {
        darkness,
        ambient_color,
        ..Default::default()
    };
    let resolved = resolve_lighting(lighting, config, &flags, mesh_name);
    (resolved.ambient_tint, resolved.enabled)
}

pub(crate) fn load_native_with_presets(
    conf: Option<&Path>,
    headless: bool,
    presets: &PluginPresets,
) -> (LightingConfig, Option<PathBuf>, Vec<Diagnostic>) {
    let conf_path = crate::conf::to_read(conf, headless);
    let base_dir = conf_path
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf);
    let (config, used_path, diags) = crate::conf::load_table(
        conf_path,
        &["lighting"],
        LightingConfig::defaults,
        |text, source| LightingConfig::with_override_from_dir(text, source, base_dir.as_deref()),
    );
    (
        config.with_sidecars(presets.lighting.clone()),
        used_path,
        diags,
    )
}
