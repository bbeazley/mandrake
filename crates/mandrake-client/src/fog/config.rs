use crate::conf::layered::{Field, Layer, Layered, LayeredFile};
use crate::conf::presets::{ActivePlugin, PluginPresets, discover_presets, sidecar_config_dir};
use crate::controls::Diagnostic;
pub use mandrake_conf::preset_sidecar::FogLayer;
pub use mandrake_tag::tfl::Game;
use std::path::{Path, PathBuf};

pub static DEFAULT_FOG_TOML: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| crate::conf::shipped_table(&["fog"]));

macro_rules! number {
    ($key:ident, $allowed:expr, $range:literal) => {
        Field::Number {
            key: stringify!($key),
            slot: |l: &mut FogLayer| &mut l.$key,
            allowed: $allowed,
            range: $range,
        }
    };
}

impl Layer for FogLayer {
    const FIELDS: &'static [Field<Self>] = &[
        number!(opacity, |v| (0.0..1.0).contains(&v), "from 0 to below 1"),
        number!(falloff, |v| v > 0.0, "above 0"),
        number!(base, |_| true, "any number"),
        number!(patchiness, |v| (0.0..=1.0).contains(&v), "from 0 to 1"),
        number!(patch_size, |v| v > 0.0, "above 0"),
        number!(speed, |_| true, "any number"),
        number!(coverage, |v| (0.0..=1.0).contains(&v), "from 0 to 1"),
        number!(softness, |v| v > 0.0 && v <= 1.0, "above 0, up to 1"),
        Field::Color {
            key: "color",
            slot: |l| &mut l.color,
            example: "[0.28, 0.38, 0.32]",
            maps_only: true,
        },
    ];
    const EXPECTED: [&'static str; 2] = [
        "opacity, falloff, base, patchiness, patch_size, speed, coverage, softness",
        "opacity, falloff, base, patchiness, patch_size, speed, coverage, softness or color",
    ];
    const LOWERCASE_TAGS: bool = false;
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FogSettings {
    pub opacity: f32,
    pub falloff: f32,
    pub base: f32,
    pub patchiness: f32,
    pub patch_size: f32,
    pub speed: f32,
    pub coverage: f32,
    pub softness: f32,
    pub color: Option<[f32; 3]>,
}

impl From<FogLayer> for FogSettings {
    fn from(layer: FogLayer) -> Self {
        Self {
            opacity: layer.opacity.unwrap_or_default(),
            falloff: layer.falloff.unwrap_or_default(),
            base: layer.base.unwrap_or_default(),
            patchiness: layer.patchiness.unwrap_or_default(),
            patch_size: layer.patch_size.unwrap_or_default(),
            speed: layer.speed.unwrap_or_default(),
            coverage: layer.coverage.unwrap_or_default(),
            softness: layer.softness.unwrap_or_default(),
            color: layer.color,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FogConfig {
    pub(super) layered: Layered<FogLayer>,
    pub(super) sidecars: Vec<LayeredFile<FogLayer>>,
}

impl Default for FogConfig {
    fn default() -> Self {
        Self::defaults()
    }
}

impl FogConfig {
    pub fn defaults() -> Self {
        Self {
            layered: Layered::of_shipped(&DEFAULT_FOG_TOML, "fog"),
            sidecars: Vec::new(),
        }
    }

    pub fn with_override(text: &str, source: &str) -> (Self, Vec<Diagnostic>) {
        let (layered, diags) =
            Layered::of_shipped(&DEFAULT_FOG_TOML, "fog").with_user(text, source);
        (
            Self {
                layered,
                sidecars: Vec::new(),
            },
            diags,
        )
    }

    pub(crate) fn with_sidecars(self, sidecars: Vec<LayeredFile<FogLayer>>) -> Self {
        Self { sidecars, ..self }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn resolve(&self, mesh_tag: &str, flags: &FogLayer) -> FogSettings {
        self.resolve_in(Game::Myth2, mesh_tag, flags)
    }

    pub fn resolve_in(&self, game: Game, mesh_tag: &str, flags: &FogLayer) -> FogSettings {
        self.layered
            .resolve_layer_with_sidecars(&self.sidecars, game, mesh_tag, flags)
            .into()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn has_map(&self, mesh_tag: &str) -> bool {
        self.has_map_in(Game::Myth2, mesh_tag)
    }

    pub fn has_map_in(&self, game: Game, mesh_tag: &str) -> bool {
        let key = Layered::<FogLayer>::key(game, mesh_tag);
        self.layered.has_map_in(game, mesh_tag)
            || self.sidecars.iter().any(|s| s.maps.contains_key(&key))
    }

    #[cfg(test)]
    pub fn has_shipped_map(&self, mesh_tag: &str) -> bool {
        self.layered.shipped.maps.contains_key(mesh_tag)
    }

    #[cfg(test)]
    pub fn has_user_map(&self, mesh_tag: &str) -> bool {
        self.layered.user.maps.contains_key(mesh_tag)
    }
}

pub(crate) fn load_native_with_active_plugins(
    game: Game,
    conf: Option<&Path>,
    headless: bool,
    plugins_dir: Option<&Path>,
    active_plugins: &[ActivePlugin],
) -> (FogConfig, Option<PathBuf>, Vec<Diagnostic>) {
    let conf_path = crate::conf::to_read(conf, headless);
    let config_dir = sidecar_config_dir(conf, conf_path.as_deref(), headless);
    let presets = discover_presets(game, plugins_dir, config_dir.as_deref(), active_plugins);
    let (config, used_path, mut diags) = load_native_with_presets(conf, headless, &presets);
    diags.extend(presets.diagnostics.for_fog());
    (config, used_path, diags)
}

pub(crate) fn load_native_with_presets(
    conf: Option<&Path>,
    headless: bool,
    presets: &PluginPresets,
) -> (FogConfig, Option<PathBuf>, Vec<Diagnostic>) {
    let (config, used_path, diags) = load_file(crate::conf::to_read(conf, headless));
    (config.with_sidecars(presets.fog.clone()), used_path, diags)
}

pub(super) fn load_file(path: Option<PathBuf>) -> (FogConfig, Option<PathBuf>, Vec<Diagnostic>) {
    crate::conf::load_table(
        path,
        &["fog"],
        FogConfig::defaults,
        FogConfig::with_override,
    )
}
