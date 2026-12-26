use crate::conf::presets::{ActivePlugin, PluginPresets, plugin_name_matches};
use crate::controls::Diagnostic;
use mandrake_common::FourCC;
pub(crate) use mandrake_conf::preset_sidecar::{
    ParsedProjectileConfig, ProjectileGameRules as GameRules, parse_projectile_lighting_table,
};
pub use mandrake_conf::preset_sidecar::{
    PresetGlowMode as GlowMode, PresetSparkStyle as SparkStyle,
};
use mandrake_tag::tfl::Game;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

pub const DEFAULT_LIGHTNING_COLOR: [f32; 3] = [0.52, 0.82, 1.0];
pub const DEFAULT_LIGHTNING_RADIUS: f32 = 13.5;
pub const DEFAULT_LIGHTNING_INTENSITY: f32 = 1.70;
pub const DEFAULT_LIGHTNING_FLICKER: f32 = 0.35;
pub const DAYTIME_BOUNCE_SCALE: f32 = 0.25;
pub const DEFAULT_BLAST_COLOR: [f32; 3] = [1.0, 0.56, 0.16];
pub const DEFAULT_BLAST_LIFETIME: f32 = 0.58;
pub const DEFAULT_BLAST_AMBIENT_COLOR: [f32; 3] = [0.42, 0.50, 0.78];
pub const DEFAULT_BLAST_AMBIENT_LIFETIME: f32 = 1.6;
pub const DEFAULT_SHOCKWAVE_STRENGTH: f32 = 3.5;
pub const DEFAULT_SHOCKWAVE_RADIUS_SCALE: f32 = 0.75;
const DEFAULT_FLIGHT_COLOR: [f32; 3] = [1.0, 0.55, 0.15];
const DEFAULT_ARCANE_COLOR: [f32; 3] = [0.48, 0.82, 1.0];

pub static DEFAULT_PROJECTILE_LIGHTING_TOML: LazyLock<String> =
    LazyLock::new(|| crate::conf::shipped_table(&["projectile_lighting"]));

pub static DEFAULT_PROJECTILE_LIGHTING_CONFIG: LazyLock<Arc<ProjectileLightingConfig>> =
    LazyLock::new(|| Arc::new(ProjectileLightingConfig::defaults()));

fn infer_projectile_glow(color: [f32; 3]) -> GlowMode {
    if color[0] > color[2] + 0.18 && color[0] >= 0.65 {
        GlowMode::Fire
    } else {
        GlowMode::Magic
    }
}

fn spark_style_default_color(style: SparkStyle) -> [f32; 3] {
    match style {
        SparkStyle::None | SparkStyle::Fire => DEFAULT_BLAST_COLOR,
        SparkStyle::Electric => DEFAULT_LIGHTNING_COLOR,
        SparkStyle::Arcane => DEFAULT_ARCANE_COLOR,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProjectileLightSpec {
    pub color: [f32; 3],
    pub radius: f32,
    pub intensity: f32,
    pub daytime_intensity: Option<f32>,
    pub flicker: f32,
    pub glow: Option<GlowMode>,
    pub spark_style: SparkStyle,
}

impl ProjectileLightSpec {
    pub fn effective_daytime_intensity(&self) -> f32 {
        self.daytime_intensity
            .unwrap_or(self.intensity * DAYTIME_BOUNCE_SCALE)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightningLightSpec {
    pub color: [f32; 3],
    pub radius: f32,
    pub intensity: f32,
    pub daytime_intensity: Option<f32>,
    pub flicker: f32,
    pub glow: Option<GlowMode>,
    pub spark_style: SparkStyle,
}

impl LightningLightSpec {
    pub fn effective_daytime_intensity(&self) -> f32 {
        self.daytime_intensity
            .unwrap_or(self.intensity * DAYTIME_BOUNCE_SCALE)
    }
}

impl Default for LightningLightSpec {
    fn default() -> Self {
        Self {
            color: DEFAULT_LIGHTNING_COLOR,
            radius: DEFAULT_LIGHTNING_RADIUS,
            intensity: DEFAULT_LIGHTNING_INTENSITY,
            daytime_intensity: None,
            flicker: DEFAULT_LIGHTNING_FLICKER,
            glow: None,
            spark_style: SparkStyle::Electric,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedBlastLight {
    pub color: [f32; 3],
    pub radius: Option<f32>,
    pub intensity: Option<f32>,
    pub lifetime: f32,
    pub sparks: Option<bool>,
    pub spark_style: Option<SparkStyle>,
    pub shockwave: bool,
    pub shockwave_radius: Option<f32>,
    pub shockwave_strength: f32,
    pub ambient_darkness: f32,
    pub ambient_color: [f32; 3],
    pub ambient_lifetime: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ProjectileLightResolution {
    Heuristic,
    Disabled,
    Configured(Option<ProjectileLightSpec>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BlastLightResolution {
    Heuristic,
    Disabled,
    Configured(ResolvedBlastLight),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProjectileLightingConfig {
    shipped: ParsedProjectileConfig,
    sidecars: Vec<GameRules>,
    user: ParsedProjectileConfig,
    active_plugins: Vec<ActivePlugin>,
    baked: GameRules,
}

impl Default for ProjectileLightingConfig {
    fn default() -> Self {
        Self::defaults()
    }
}

impl ProjectileLightingConfig {
    pub fn defaults() -> Self {
        let (shipped, diags) =
            parse_projectile_lighting_table(&DEFAULT_PROJECTILE_LIGHTING_TOML, "<defaults>");
        debug_assert!(
            diags.is_empty(),
            "shipped projectile_lighting table is invalid: {diags:?}"
        );
        let mut cfg = Self {
            shipped,
            sidecars: Vec::new(),
            user: ParsedProjectileConfig::default(),
            active_plugins: Vec::new(),
            baked: GameRules::default(),
        };
        cfg.rebake();
        cfg
    }

    #[cfg(test)]
    pub fn with_override(text: &str, source: &str) -> (Self, Vec<Diagnostic>) {
        Self::with_override_and_plugins(text, source, &[])
    }

    #[cfg(test)]
    pub fn with_override_and_plugins(
        text: &str,
        source: &str,
        active_plugins: &[String],
    ) -> (Self, Vec<Diagnostic>) {
        let (user, diags) = parse_projectile_lighting_table(text, source);
        let mut cfg = Self::defaults();
        cfg.user = user;
        cfg.active_plugins = active_plugins
            .iter()
            .map(|n| ActivePlugin::from_name(n.clone()))
            .collect();
        cfg.rebake();
        (cfg, diags)
    }

    pub(crate) fn load_native_with_presets(
        conf: Option<&Path>,
        headless: bool,
        presets: &PluginPresets,
        active_plugins: &[ActivePlugin],
    ) -> (Self, Option<PathBuf>, Vec<Diagnostic>) {
        let mut diags = Vec::new();
        let conf_path = crate::conf::to_read(conf, headless);
        let (user, used_path) = match conf_path {
            Some(path) => match crate::conf::read_table(&path, &["projectile_lighting"]) {
                Ok(text) => {
                    let (parsed, d) =
                        parse_projectile_lighting_table(&text, &path.display().to_string());
                    diags.extend(d);
                    (parsed, Some(path))
                }
                Err(e) => {
                    diags.push(Diagnostic {
                        source: path.display().to_string(),
                        line: None,
                        message: format!("cannot read settings file: {e}; using the defaults"),
                    });
                    (ParsedProjectileConfig::default(), None)
                }
            },
            None => (ParsedProjectileConfig::default(), None),
        };

        let mut cfg = Self::defaults();
        cfg.sidecars = presets.projectile_lighting.clone();
        cfg.user = user;
        cfg.active_plugins = active_plugins.to_vec();
        cfg.rebake();
        (cfg, used_path, diags)
    }

    pub(crate) fn active_plugins(&self) -> &[ActivePlugin] {
        &self.active_plugins
    }

    pub(crate) fn reload_from_user_toml_with_sidecars(
        &self,
        full_toml: &str,
        source: &str,
        sidecars: Vec<GameRules>,
        sidecar_diags: Vec<Diagnostic>,
    ) -> (Self, Vec<Diagnostic>) {
        let table_text = crate::conf::table_text(full_toml, &["projectile_lighting"]);
        let (user, mut diags) = parse_projectile_lighting_table(&table_text, source);
        diags.extend(sidecar_diags);
        let mut next = Self {
            shipped: self.shipped.clone(),
            sidecars,
            user,
            active_plugins: self.active_plugins.clone(),
            baked: GameRules::default(),
        };
        next.rebake();
        (next, diags)
    }

    fn rebake(&mut self) {
        let mut baked = GameRules::default();
        baked.apply_from(&self.shipped.base);
        for sidecar in &self.sidecars {
            baked.apply_from(sidecar);
        }
        apply_active_plugins(&mut baked, &self.shipped.plugins, &self.active_plugins);
        baked.apply_from(&self.user.base);
        apply_active_plugins(&mut baked, &self.user.plugins, &self.active_plugins);
        self.baked = baked;
    }

    pub fn is_projectile_disabled(&self, game: Game, tag: FourCC) -> bool {
        self.baked
            .for_game(game)
            .proj
            .get(&tag)
            .is_some_and(|p| p.enabled == Some(false))
    }

    pub fn resolve_projectile(&self, game: Game, tag: FourCC) -> ProjectileLightResolution {
        let Some(patch) = self.baked.for_game(game).proj.get(&tag) else {
            return ProjectileLightResolution::Heuristic;
        };
        if patch.enabled == Some(false) {
            return ProjectileLightResolution::Disabled;
        }
        if patch.radius == Some(0.0)
            || (patch.intensity == Some(0.0) && patch.daytime_intensity.is_none_or(|d| d == 0.0))
        {
            return ProjectileLightResolution::Configured(None);
        }
        if patch.radius.is_none()
            && patch.intensity.is_none()
            && patch.daytime_intensity.is_none()
            && patch.color.is_none()
        {
            return ProjectileLightResolution::Heuristic;
        }
        let radius = patch.radius.unwrap_or(crate::lighting::FIRE_LIGHT_RADIUS);
        let intensity = patch.intensity.unwrap_or(1.0);
        if radius <= 0.0 || (intensity == 0.0 && patch.daytime_intensity.is_none_or(|d| d == 0.0)) {
            return ProjectileLightResolution::Configured(None);
        }
        ProjectileLightResolution::Configured(Some(ProjectileLightSpec {
            color: patch.color.unwrap_or(DEFAULT_FLIGHT_COLOR),
            radius,
            intensity,
            daytime_intensity: patch.daytime_intensity,
            flicker: patch.flicker.unwrap_or(0.0),
            glow: patch.glow,
            spark_style: patch.spark_style.unwrap_or(SparkStyle::None),
        }))
    }

    pub fn resolve_blast(&self, game: Game, tag: FourCC) -> BlastLightResolution {
        let Some(patch) = self.baked.for_game(game).proj.get(&tag) else {
            return BlastLightResolution::Heuristic;
        };
        if patch.enabled == Some(false) {
            return BlastLightResolution::Disabled;
        }
        let ambient_darkness = patch.blast_ambient_darkness.unwrap_or(0.0);
        let has_ambient_pulse = ambient_darkness > 0.0;
        if (patch.blast_radius == Some(0.0) || patch.blast_intensity == Some(0.0))
            && !has_ambient_pulse
        {
            return BlastLightResolution::Disabled;
        }
        let has_blast = patch.blast_radius.is_some()
            || patch.blast_intensity.is_some()
            || patch.blast_color.is_some()
            || patch.blast_lifetime.is_some()
            || patch.blast_sparks.is_some()
            || patch.blast_spark_style.is_some()
            || patch.blast_shockwave.is_some()
            || patch.shockwave_radius.is_some()
            || patch.shockwave_strength.is_some()
            || has_ambient_pulse;
        if !has_blast {
            return BlastLightResolution::Heuristic;
        }
        let spark_style = match (patch.blast_sparks, patch.blast_spark_style) {
            (Some(false), _) => Some(SparkStyle::None),
            (_, Some(style)) => Some(style),
            (Some(true), None) => Some(match patch.spark_style {
                Some(s) if s != SparkStyle::None => s,
                _ => SparkStyle::Fire,
            }),
            (None, None) => None,
        };
        BlastLightResolution::Configured(ResolvedBlastLight {
            color: patch
                .blast_color
                .or(patch.color)
                .unwrap_or(DEFAULT_BLAST_COLOR),
            radius: patch.blast_radius,
            intensity: patch.blast_intensity,
            lifetime: patch.blast_lifetime.unwrap_or(DEFAULT_BLAST_LIFETIME),
            sparks: patch.blast_sparks,
            spark_style,
            shockwave: patch.blast_shockwave.unwrap_or(false),
            shockwave_radius: patch.shockwave_radius,
            shockwave_strength: patch
                .shockwave_strength
                .unwrap_or(DEFAULT_SHOCKWAVE_STRENGTH),
            ambient_darkness,
            ambient_color: patch
                .blast_ambient_color
                .unwrap_or(DEFAULT_BLAST_AMBIENT_COLOR),
            ambient_lifetime: patch
                .blast_ambient_lifetime
                .unwrap_or(DEFAULT_BLAST_AMBIENT_LIFETIME),
        })
    }

    pub fn resolve_lightning(&self, game: Game, tag: FourCC) -> Option<LightningLightSpec> {
        let default = LightningLightSpec::default();
        let Some(patch) = self.baked.for_game(game).ligh.get(&tag) else {
            return Some(default);
        };
        if patch.enabled == Some(false) {
            return None;
        }
        let radius = patch.radius.unwrap_or(default.radius);
        let intensity = patch.intensity.unwrap_or(default.intensity);
        if radius <= 0.0 || (intensity == 0.0 && patch.daytime_intensity.is_none_or(|d| d == 0.0)) {
            return None;
        }
        Some(LightningLightSpec {
            color: patch.color.unwrap_or(default.color),
            radius,
            intensity,
            daytime_intensity: patch.daytime_intensity,
            flicker: patch.flicker.unwrap_or(default.flicker),
            glow: patch.glow,
            spark_style: patch.spark_style.unwrap_or(default.spark_style),
        })
    }

    pub fn resolve_projectile_spark(
        &self,
        game: Game,
        tag: FourCC,
    ) -> Option<(SparkStyle, [f32; 3])> {
        let patch = self.baked.for_game(game).proj.get(&tag)?;
        if patch.enabled == Some(false) {
            return None;
        }
        let style = patch.spark_style.unwrap_or(SparkStyle::None);
        if style == SparkStyle::None {
            return None;
        }
        let color = patch
            .color
            .or(patch.blast_color)
            .unwrap_or_else(|| spark_style_default_color(style));
        Some((style, color))
    }

    pub fn resolve_lightning_spark(
        &self,
        game: Game,
        tag: FourCC,
    ) -> Option<(SparkStyle, [f32; 3])> {
        let Some(patch) = self.baked.for_game(game).ligh.get(&tag) else {
            return Some((SparkStyle::Electric, DEFAULT_LIGHTNING_COLOR));
        };
        if patch.enabled == Some(false) {
            return None;
        }
        let style = patch.spark_style.unwrap_or(SparkStyle::Electric);
        if style == SparkStyle::None {
            return None;
        }
        let color = patch
            .color
            .unwrap_or_else(|| spark_style_default_color(style));
        Some((style, color))
    }

    pub fn resolve_lightning_glow(&self, game: Game, tag: FourCC) -> GlowMode {
        let Some(patch) = self.baked.for_game(game).ligh.get(&tag) else {
            return GlowMode::Lightning;
        };
        if patch.enabled == Some(false) {
            return GlowMode::None;
        }
        patch.glow.unwrap_or(GlowMode::Lightning)
    }

    pub fn resolve_projectile_glow(&self, game: Game, tag: FourCC) -> Option<GlowMode> {
        let patch = self.baked.for_game(game).proj.get(&tag)?;
        if patch.enabled == Some(false) {
            return Some(GlowMode::None);
        }
        if let Some(glow) = patch.glow {
            return Some(glow);
        }
        let color = patch.color.or(patch.blast_color)?;
        Some(infer_projectile_glow(color))
    }
}

fn apply_active_plugins(
    target: &mut GameRules,
    plugins: &BTreeMap<String, GameRules>,
    active_plugins: &[ActivePlugin],
) {
    for active in active_plugins {
        for (rule_name, rules) in plugins {
            if plugin_name_matches(rule_name, &active.name) {
                target.apply_from(rules);
            }
        }
    }
}
