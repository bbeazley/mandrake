use crate::conf::layered::{Layer, LayeredFile, parse_map_tables};
use crate::controls::{Diagnostic, line_of};
use crate::fog_config::Game;
use crate::lighting::LightingLayer;
use mandrake_common::FourCC;
use std::collections::{BTreeMap, BTreeSet};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlowMode {
    None,
    Fire,
    Magic,
    Lightning,
}

impl GlowMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "fire" => Some(Self::Fire),
            "magic" => Some(Self::Magic),
            "lightning" => Some(Self::Lightning),
            _ => None,
        }
    }
}

fn infer_projectile_glow(color: [f32; 3]) -> GlowMode {
    if color[0] > color[2] + 0.18 && color[0] >= 0.65 {
        GlowMode::Fire
    } else {
        GlowMode::Magic
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SparkStyle {
    None,
    Fire,
    Electric,
    Arcane,
}

impl SparkStyle {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "fire" => Some(Self::Fire),
            "electric" => Some(Self::Electric),
            "arcane" => Some(Self::Arcane),
            _ => None,
        }
    }

    pub fn default_color(self) -> [f32; 3] {
        match self {
            Self::None | Self::Fire => DEFAULT_BLAST_COLOR,
            Self::Electric => DEFAULT_LIGHTNING_COLOR,
            Self::Arcane => DEFAULT_ARCANE_COLOR,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ProjectileLightPatch {
    pub enabled: Option<bool>,
    pub color: Option<[f32; 3]>,
    pub radius: Option<f32>,
    pub intensity: Option<f32>,
    pub daytime_intensity: Option<f32>,
    pub flicker: Option<f32>,
    pub glow: Option<GlowMode>,
    pub spark_style: Option<SparkStyle>,
    pub blast_color: Option<[f32; 3]>,
    pub blast_radius: Option<f32>,
    pub blast_intensity: Option<f32>,
    pub blast_lifetime: Option<f32>,
    pub blast_sparks: Option<bool>,
    pub blast_spark_style: Option<SparkStyle>,
    pub blast_shockwave: Option<bool>,
    pub shockwave_radius: Option<f32>,
    pub shockwave_strength: Option<f32>,
    pub blast_ambient_darkness: Option<f32>,
    pub blast_ambient_color: Option<[f32; 3]>,
    pub blast_ambient_lifetime: Option<f32>,
}

impl ProjectileLightPatch {
    pub fn apply(&mut self, over: &Self) {
        if let Some(v) = over.enabled {
            self.enabled = Some(v);
        }
        if let Some(v) = over.color {
            self.color = Some(v);
        }
        if let Some(v) = over.radius {
            self.radius = Some(v);
        }
        if let Some(v) = over.intensity {
            self.intensity = Some(v);
        }
        if let Some(v) = over.daytime_intensity {
            self.daytime_intensity = Some(v);
        }
        if let Some(v) = over.flicker {
            self.flicker = Some(v);
        }
        if let Some(v) = over.glow {
            self.glow = Some(v);
        }
        if let Some(v) = over.spark_style {
            self.spark_style = Some(v);
        }
        if let Some(v) = over.blast_color {
            self.blast_color = Some(v);
        }
        if let Some(v) = over.blast_radius {
            self.blast_radius = Some(v);
        }
        if let Some(v) = over.blast_intensity {
            self.blast_intensity = Some(v);
        }
        if let Some(v) = over.blast_lifetime {
            self.blast_lifetime = Some(v);
        }
        if let Some(v) = over.blast_sparks {
            self.blast_sparks = Some(v);
            if !v && over.blast_spark_style.is_none() {
                self.blast_spark_style = Some(SparkStyle::None);
            }
        }
        if let Some(v) = over.blast_spark_style {
            self.blast_spark_style = Some(v);
            if v != SparkStyle::None && over.blast_sparks.is_none() {
                self.blast_sparks = Some(true);
            }
        }
        if let Some(v) = over.blast_shockwave {
            self.blast_shockwave = Some(v);
        }
        if let Some(v) = over.shockwave_radius {
            self.shockwave_radius = Some(v);
        }
        if let Some(v) = over.shockwave_strength {
            self.shockwave_strength = Some(v);
        }
        if let Some(v) = over.blast_ambient_darkness {
            self.blast_ambient_darkness = Some(v);
        }
        if let Some(v) = over.blast_ambient_color {
            self.blast_ambient_color = Some(v);
        }
        if let Some(v) = over.blast_ambient_lifetime {
            self.blast_ambient_lifetime = Some(v);
        }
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

#[derive(Clone, Debug, Default, PartialEq)]
struct RuleSet {
    proj: BTreeMap<FourCC, ProjectileLightPatch>,
    ligh: BTreeMap<FourCC, ProjectileLightPatch>,
}

impl RuleSet {
    fn apply_from(&mut self, other: &Self) {
        for (&tag, patch) in &other.proj {
            self.proj.entry(tag).or_default().apply(patch);
        }
        for (&tag, patch) in &other.ligh {
            self.ligh.entry(tag).or_default().apply(patch);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct GameRules {
    myth2: RuleSet,
    tfl: RuleSet,
}

impl GameRules {
    fn for_game(&self, game: Game) -> &RuleSet {
        match game {
            Game::Tfl => &self.tfl,
            Game::Myth2 | Game::Myth3 => &self.myth2,
        }
    }

    fn for_game_mut(&mut self, game: Game) -> &mut RuleSet {
        match game {
            Game::Tfl => &mut self.tfl,
            Game::Myth2 | Game::Myth3 => &mut self.myth2,
        }
    }

    fn apply_from(&mut self, other: &Self) {
        self.myth2.apply_from(&other.myth2);
        self.tfl.apply_from(&other.tfl);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct ParsedConfigFile {
    base: GameRules,
    plugins: BTreeMap<String, GameRules>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SidecarRules {
    plugins: Option<Vec<String>>,
    rules: GameRules,
    maps: BTreeMap<String, LightingLayer>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SidecarDiagnostics {
    pub(crate) common: Vec<Diagnostic>,
    pub(crate) map: Vec<Diagnostic>,
    pub(crate) proj: Vec<Diagnostic>,
}

impl SidecarDiagnostics {
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.common.is_empty() && self.map.is_empty() && self.proj.is_empty()
    }

    pub(crate) fn for_maps(&self) -> Vec<Diagnostic> {
        let mut out = Vec::with_capacity(self.common.len() + self.map.len());
        out.extend(self.common.iter().cloned());
        out.extend(self.map.iter().cloned());
        out
    }

    pub(crate) fn for_projectiles(&self) -> Vec<Diagnostic> {
        let mut out = Vec::with_capacity(self.common.len() + self.proj.len());
        out.extend(self.common.iter().cloned());
        out.extend(self.proj.iter().cloned());
        out
    }

    fn extend(&mut self, other: Self) {
        self.common.extend(other.common);
        self.map.extend(other.map);
        self.proj.extend(other.proj);
    }
}

pub(crate) fn merge_sidecar_maps(sidecars: &[SidecarRules]) -> LayeredFile<LightingLayer> {
    let mut merged = LayeredFile::<LightingLayer>::default();
    for sidecar in sidecars {
        for (key, layer) in &sidecar.maps {
            merged.maps.entry(key.clone()).or_default().apply(layer);
        }
    }
    merged
}

pub(crate) fn sidecar_config_dir(
    conf: Option<&Path>,
    used_path: Option<&Path>,
    headless: bool,
) -> Option<PathBuf> {
    if headless {
        conf.and_then(Path::parent).map(Path::to_path_buf)
    } else {
        used_path
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(crate::user_dirs::config_dir)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProjectileLightingConfig {
    shipped: ParsedConfigFile,
    sidecars: Vec<SidecarRules>,
    user: ParsedConfigFile,
    active_plugins: Vec<String>,
    baked: GameRules,
}

impl Default for ProjectileLightingConfig {
    fn default() -> Self {
        Self::defaults()
    }
}

impl ProjectileLightingConfig {
    pub fn defaults() -> Self {
        let (shipped, diags) = parse_config_table(&DEFAULT_PROJECTILE_LIGHTING_TOML, "<defaults>");
        debug_assert!(
            diags.is_empty(),
            "shipped projectile_lighting table is invalid: {diags:?}"
        );
        let mut cfg = Self {
            shipped,
            sidecars: Vec::new(),
            user: ParsedConfigFile::default(),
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
        let (user, diags) = parse_config_table(text, source);
        let mut cfg = Self::defaults();
        cfg.user = user;
        cfg.active_plugins = active_plugins.to_vec();
        cfg.rebake();
        (cfg, diags)
    }

    pub fn load_native(
        conf: Option<&Path>,
        headless: bool,
        plugins_dir: Option<&Path>,
        active_plugins: &[String],
    ) -> (Self, Option<PathBuf>, Vec<Diagnostic>) {
        let mut diags = Vec::new();
        let conf_path = crate::conf::to_read(conf, headless);
        let (user, used_path) = match conf_path {
            Some(path) => match crate::conf::read_table(&path, &["projectile_lighting"]) {
                Ok(text) => {
                    let (parsed, d) = parse_config_table(&text, &path.display().to_string());
                    diags.extend(d);
                    (parsed, Some(path))
                }
                Err(e) => {
                    diags.push(Diagnostic {
                        source: path.display().to_string(),
                        line: None,
                        message: format!("cannot read settings file: {e}; using the defaults"),
                    });
                    (ParsedConfigFile::default(), None)
                }
            },
            None => (ParsedConfigFile::default(), None),
        };

        let config_dir = sidecar_config_dir(conf, used_path.as_deref(), headless);
        let (sidecars, sidecar_diags) =
            discover_sidecars(plugins_dir, config_dir.as_deref(), active_plugins);
        diags.extend(sidecar_diags.for_projectiles());

        let mut cfg = Self::defaults();
        cfg.sidecars = sidecars;
        cfg.user = user;
        cfg.active_plugins = active_plugins.to_vec();
        cfg.rebake();
        (cfg, used_path, diags)
    }

    pub(crate) fn active_plugins(&self) -> &[String] {
        &self.active_plugins
    }

    pub fn reload_from_user_toml(
        &self,
        full_toml: &str,
        source: &str,
        plugins_dir: Option<&Path>,
        config_dir: Option<&Path>,
    ) -> (Self, Vec<Diagnostic>) {
        let (sidecars, sidecar_diags) =
            discover_sidecars(plugins_dir, config_dir, &self.active_plugins);
        self.reload_from_user_toml_with_sidecars(
            full_toml,
            source,
            sidecars,
            sidecar_diags.for_projectiles(),
        )
    }

    pub(crate) fn reload_from_user_toml_with_sidecars(
        &self,
        full_toml: &str,
        source: &str,
        sidecars: Vec<SidecarRules>,
        sidecar_diags: Vec<Diagnostic>,
    ) -> (Self, Vec<Diagnostic>) {
        let table_text = crate::conf::table_text(full_toml, &["projectile_lighting"]);
        let (user, mut diags) = parse_config_table(&table_text, source);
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
            baked.apply_from(&sidecar.rules);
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
            .unwrap_or_else(|| style.default_color());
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
        let color = patch.color.unwrap_or_else(|| style.default_color());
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

pub(crate) fn myth2_plugins_dir(archive: &Path) -> Option<PathBuf> {
    archive
        .parent()
        .and_then(Path::parent)
        .map(|g| g.join("plugins"))
}

pub(crate) fn tfl_plugins_dir(args: &crate::args::Args) -> PathBuf {
    args.tfl_data
        .clone()
        .unwrap_or_else(crate::tfl_map::default_tfl_dir)
        .join("plugins")
}

fn non_numeric_stem(name: &str) -> Option<&str> {
    let trimmed = name.trim();
    let (stem, ext) = trimmed.rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() {
        return None;
    }
    ext.chars().any(|c| c.is_ascii_alphabetic()).then_some(stem)
}

pub(crate) fn plugin_name_matches(rule_name: &str, active_name: &str) -> bool {
    let rule = rule_name.trim();
    let active = active_name.trim();
    if rule.is_empty() || active.is_empty() {
        return false;
    }
    if rule.eq_ignore_ascii_case(active) {
        return true;
    }
    let rule_stem = non_numeric_stem(rule);
    let active_stem = non_numeric_stem(active);
    if let Some(rs) = rule_stem
        && rs.eq_ignore_ascii_case(active)
    {
        return true;
    }
    if let Some(as_) = active_stem
        && rule.eq_ignore_ascii_case(as_)
    {
        return true;
    }
    if let (Some(rs), Some(as_)) = (rule_stem, active_stem)
        && rs.eq_ignore_ascii_case(as_)
    {
        return true;
    }
    false
}

fn sidecar_matches_active(sidecar: &SidecarRules, active_plugins: &[String]) -> bool {
    match &sidecar.plugins {
        None => true,
        Some(list) => list
            .iter()
            .any(|rule| active_plugins.iter().any(|a| plugin_name_matches(rule, a))),
    }
}

fn apply_active_plugins(
    target: &mut GameRules,
    plugins: &BTreeMap<String, GameRules>,
    active_plugins: &[String],
) {
    for active in active_plugins {
        for (rule_name, rules) in plugins {
            if plugin_name_matches(rule_name, active) {
                target.apply_from(rules);
            }
        }
    }
}

pub(crate) fn discover_sidecars(
    plugins_dir: Option<&Path>,
    config_dir: Option<&Path>,
    active_plugins: &[String],
) -> (Vec<SidecarRules>, SidecarDiagnostics) {
    let mut sidecars = Vec::new();
    let mut diags = SidecarDiagnostics::default();
    let mut loaded_paths: BTreeSet<PathBuf> = BTreeSet::new();

    if let Some(dir) = plugins_dir {
        if let Ok(entries) = std::fs::read_dir(dir) {
            let mut files: Vec<(String, PathBuf)> = entries
                .filter_map(Result::ok)
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let lower = name.to_ascii_lowercase();
                    lower
                        .ends_with(".lighting.toml")
                        .then_some((lower, e.path()))
                })
                .collect();
            files.sort_by(|a, b| a.0.cmp(&b.0));

            for active in active_plugins {
                let mut candidates = vec![format!(
                    "{}.lighting.toml",
                    active.trim().to_ascii_lowercase()
                )];
                if let Some(stem) = non_numeric_stem(active) {
                    let stem_cand = format!("{}.lighting.toml", stem.to_ascii_lowercase());
                    if !candidates.contains(&stem_cand) {
                        candidates.push(stem_cand);
                    }
                }
                for cand in candidates {
                    for (lower, path) in &files {
                        if *lower == cand && loaded_paths.insert(path.clone()) {
                            load_sidecar_path(path, active_plugins, &mut sidecars, &mut diags);
                        }
                    }
                }
            }
        }

        scan_lighting_subdir(
            &dir.join("lighting"),
            active_plugins,
            &mut loaded_paths,
            &mut sidecars,
            &mut diags,
        );
    }

    if let Some(dir) = config_dir {
        scan_lighting_subdir(
            &dir.join("lighting"),
            active_plugins,
            &mut loaded_paths,
            &mut sidecars,
            &mut diags,
        );
    }

    (sidecars, diags)
}

fn scan_lighting_subdir(
    dir: &Path,
    active_plugins: &[String],
    loaded_paths: &mut BTreeSet<PathBuf>,
    sidecars: &mut Vec<SidecarRules>,
    diags: &mut SidecarDiagnostics,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let lower = name.to_ascii_lowercase();
            lower.ends_with(".toml").then_some((lower, e.path()))
        })
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    for (_, path) in files {
        if loaded_paths.insert(path.clone()) {
            load_sidecar_path(&path, active_plugins, sidecars, diags);
        }
    }
}

fn load_sidecar_path(
    path: &Path,
    active_plugins: &[String],
    sidecars: &mut Vec<SidecarRules>,
    diags: &mut SidecarDiagnostics,
) {
    let source = path.display().to_string();
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            diags.common.push(Diagnostic {
                source,
                line: None,
                message: format!("cannot read lighting sidecar: {e}"),
            });
            return;
        }
    };
    let (sidecar, file_diags) = parse_sidecar_file(&text, &source);
    diags.extend(file_diags);
    if sidecar_matches_active(&sidecar, active_plugins) {
        sidecars.push(sidecar);
    }
}

fn parse_config_table(text: &str, source: &str) -> (ParsedConfigFile, Vec<Diagnostic>) {
    let mut diags = Vec::new();
    let mut out = ParsedConfigFile::default();
    let mut report = |line: Option<usize>, message: String| {
        diags.push(Diagnostic {
            source: source.to_owned(),
            line,
            message,
        });
    };
    let doc = match toml_edit::Document::parse(text.to_owned()) {
        Ok(doc) => doc,
        Err(e) => {
            report(
                e.span().map(|r| line_of(text, r.start)),
                format!("TOML syntax error: {}", e.message().trim()),
            );
            return (out, diags);
        }
    };
    let line = |table: &dyn toml_edit::TableLike, key: &str| {
        table
            .get_key_value(key)
            .and_then(|(k, _)| k.span())
            .map(|r| line_of(text, r.start))
    };

    let root = doc.as_table();
    for (key, item) in root.iter() {
        let at = line(root, key);
        match (key, item.as_table_like()) {
            ("proj", Some(tbl)) => {
                parse_tag_table(tbl, "[proj]", &mut out.base.myth2.proj, &line, &mut report);
            }
            ("ligh", Some(tbl)) => {
                parse_tag_table(tbl, "[ligh]", &mut out.base.myth2.ligh, &line, &mut report);
            }
            ("tfl", Some(tbl)) => {
                parse_tfl_subtable(tbl, "tfl", &mut out.base.tfl, &line, &mut report);
            }
            ("plugin", Some(plugins_tbl)) => {
                for (plugin_name, p_item) in plugins_tbl.iter() {
                    let pat = line(plugins_tbl, plugin_name);
                    let Some(ptbl) = p_item.as_table_like() else {
                        report(pat, format!("`plugin.{plugin_name}` must be a table"));
                        continue;
                    };
                    if plugin_name.trim().is_empty() {
                        report(pat, "plugin name must not be empty".to_owned());
                        continue;
                    }
                    let entry = out.plugins.entry(plugin_name.to_owned()).or_default();
                    parse_game_rules_table(
                        ptbl,
                        &format!("plugin.{plugin_name}"),
                        Game::Myth2,
                        entry,
                        &line,
                        &mut report,
                    );
                }
            }
            ("proj" | "ligh" | "tfl" | "plugin", None) => {
                report(at, format!("`{key}` must be a table"));
            }
            _ => report(
                at,
                format!(
                    "unknown key `{key}` (expected [proj.<tag>], [ligh.<tag>], [tfl.proj.<tag>], \
                     [tfl.ligh.<tag>] or [plugin.<name>])"
                ),
            ),
        }
    }
    (out, diags)
}

pub(crate) fn parse_sidecar_file(text: &str, source: &str) -> (SidecarRules, SidecarDiagnostics) {
    let mut diags = SidecarDiagnostics::default();
    let mut out = SidecarRules {
        plugins: None,
        rules: GameRules::default(),
        maps: BTreeMap::new(),
    };
    let diag = |line: Option<usize>, message: String| Diagnostic {
        source: source.to_owned(),
        line,
        message,
    };
    let doc = match toml_edit::Document::parse(text.to_owned()) {
        Ok(doc) => doc,
        Err(e) => {
            diags.common.push(diag(
                e.span().map(|r| line_of(text, r.start)),
                format!("TOML syntax error: {}", e.message().trim()),
            ));
            return (out, diags);
        }
    };
    let line = |table: &dyn toml_edit::TableLike, key: &str| {
        table
            .get_key_value(key)
            .and_then(|(k, _)| k.span())
            .map(|r| line_of(text, r.start))
    };

    let root = doc.as_table();
    let mut default_game = Game::Myth2;
    if let Some(game_item) = root.get("game") {
        let at = line(root, "game");
        match game_item.as_str().map(str::trim) {
            Some(s)
                if s.eq_ignore_ascii_case("myth2") || s.eq_ignore_ascii_case("soulblighter") =>
            {
                default_game = Game::Myth2;
            }
            Some(s) if s.eq_ignore_ascii_case("tfl") => {
                default_game = Game::Tfl;
            }
            _ => diags
                .common
                .push(diag(at, "`game` must be \"myth2\" or \"tfl\"".to_owned())),
        }
    }

    let mut plugin_list: Vec<String> = Vec::new();
    let mut has_plugin_scope = false;
    if let Some(item) = root.get("plugin") {
        let at = line(root, "plugin");
        match item.as_str().map(str::trim) {
            Some(s) if !s.is_empty() => {
                has_plugin_scope = true;
                plugin_list.push(s.to_owned());
            }
            _ => diags
                .common
                .push(diag(at, "`plugin` must be a non-empty string".to_owned())),
        }
    }
    if let Some(item) = root.get("plugins") {
        let at = line(root, "plugins");
        if let Some(arr) = item.as_array() {
            has_plugin_scope = true;
            for v in arr.iter() {
                match v.as_str().map(str::trim) {
                    Some(s) if !s.is_empty() => plugin_list.push(s.to_owned()),
                    _ => diags.common.push(diag(
                        at,
                        "`plugins` entries must be non-empty strings".to_owned(),
                    )),
                }
            }
        } else {
            diags
                .common
                .push(diag(at, "`plugins` must be an array of strings".to_owned()));
        }
    }
    if has_plugin_scope {
        out.plugins = Some(plugin_list);
    }

    let mut report_common = |at: Option<usize>, message: String| {
        diags.common.push(diag(at, message));
    };
    let mut report_map = |at: Option<usize>, message: String| {
        diags.map.push(diag(at, message));
    };
    let mut report_proj = |at: Option<usize>, message: String| {
        diags.proj.push(diag(at, message));
    };

    for (key, item) in root.iter() {
        if matches!(key, "game" | "plugin" | "plugins") {
            continue;
        }
        let at = line(root, key);
        match (key, item.as_table_like()) {
            ("map", Some(tbl)) => {
                parse_map_tables::<LightingLayer>(
                    tbl,
                    "map",
                    default_game,
                    &mut out.maps,
                    &line,
                    &mut report_map,
                );
            }
            ("proj", Some(tbl)) => {
                parse_tag_table(
                    tbl,
                    "[proj]",
                    &mut out.rules.for_game_mut(default_game).proj,
                    &line,
                    &mut report_proj,
                );
            }
            ("ligh", Some(tbl)) => {
                parse_tag_table(
                    tbl,
                    "[ligh]",
                    &mut out.rules.for_game_mut(default_game).ligh,
                    &line,
                    &mut report_proj,
                );
            }
            ("tfl", Some(tbl)) => {
                parse_sidecar_tfl_subtable(
                    tbl,
                    &mut out.rules.tfl,
                    &mut out.maps,
                    &line,
                    &mut report_common,
                    &mut report_map,
                    &mut report_proj,
                );
            }
            ("map", None) => {
                report_map(at, "`map` must be a table".to_owned());
            }
            ("proj" | "ligh", None) => {
                report_proj(at, format!("`{key}` must be a table"));
            }
            ("tfl", None) => {
                report_common(at, "`tfl` must be a table".to_owned());
            }
            _ => report_common(
                at,
                format!(
                    "unknown key `{key}` (expected plugin, plugins, game, [map.<tag>], \
                     [tfl.map.<tag>], [proj.<tag>], [ligh.<tag>], [tfl.proj.<tag>] or \
                     [tfl.ligh.<tag>])"
                ),
            ),
        }
    }
    (out, diags)
}

fn parse_sidecar_tfl_subtable(
    table: &dyn toml_edit::TableLike,
    out_rules: &mut RuleSet,
    out_maps: &mut BTreeMap<String, LightingLayer>,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report_common: &mut dyn FnMut(Option<usize>, String),
    report_map: &mut dyn FnMut(Option<usize>, String),
    report_proj: &mut dyn FnMut(Option<usize>, String),
) {
    for (key, item) in table.iter() {
        let at = line(table, key);
        match (key, item.as_table_like()) {
            ("map", Some(tbl)) => {
                parse_map_tables::<LightingLayer>(
                    tbl,
                    "tfl.map",
                    Game::Tfl,
                    out_maps,
                    line,
                    report_map,
                );
            }
            ("proj", Some(tbl)) => {
                parse_tag_table(tbl, "[tfl.proj]", &mut out_rules.proj, line, report_proj);
            }
            ("ligh", Some(tbl)) => {
                parse_tag_table(tbl, "[tfl.ligh]", &mut out_rules.ligh, line, report_proj);
            }
            ("map", None) => {
                report_map(at, "`tfl.map` must be a table".to_owned());
            }
            ("proj" | "ligh", None) => {
                report_proj(at, format!("`tfl.{key}` must be a table"));
            }
            _ => report_common(
                at,
                format!(
                    "unknown key `tfl.{key}` (expected [tfl.map.<tag>], [tfl.proj.<tag>] or \
                     [tfl.ligh.<tag>])"
                ),
            ),
        }
    }
}

fn parse_game_rules_table(
    table: &dyn toml_edit::TableLike,
    prefix: &str,
    default_game: Game,
    out: &mut GameRules,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) {
    for (key, item) in table.iter() {
        let at = line(table, key);
        match (key, item.as_table_like()) {
            ("proj", Some(tbl)) => {
                parse_tag_table(
                    tbl,
                    &format!("[{prefix}.proj]"),
                    &mut out.for_game_mut(default_game).proj,
                    line,
                    report,
                );
            }
            ("ligh", Some(tbl)) => {
                parse_tag_table(
                    tbl,
                    &format!("[{prefix}.ligh]"),
                    &mut out.for_game_mut(default_game).ligh,
                    line,
                    report,
                );
            }
            ("tfl", Some(tbl)) => {
                parse_tfl_subtable(tbl, &format!("{prefix}.tfl"), &mut out.tfl, line, report);
            }
            ("proj" | "ligh" | "tfl", None) => {
                report(at, format!("`{prefix}.{key}` must be a table"));
            }
            _ => report(
                at,
                format!("unknown key `{prefix}.{key}` (expected proj, ligh or tfl)"),
            ),
        }
    }
}

fn parse_tfl_subtable(
    table: &dyn toml_edit::TableLike,
    prefix: &str,
    out: &mut RuleSet,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) {
    for (key, item) in table.iter() {
        let at = line(table, key);
        match (key, item.as_table_like()) {
            ("proj", Some(tbl)) => {
                parse_tag_table(
                    tbl,
                    &format!("[{prefix}.proj]"),
                    &mut out.proj,
                    line,
                    report,
                );
            }
            ("ligh", Some(tbl)) => {
                parse_tag_table(
                    tbl,
                    &format!("[{prefix}.ligh]"),
                    &mut out.ligh,
                    line,
                    report,
                );
            }
            ("proj" | "ligh", None) => {
                report(at, format!("`{prefix}.{key}` must be a table"));
            }
            _ => report(
                at,
                format!(
                    "unknown key `{prefix}.{key}` (expected [{prefix}.proj.<tag>] or [{prefix}.ligh.<tag>])"
                ),
            ),
        }
    }
}

fn parse_fourcc(tag: &str) -> Option<FourCC> {
    let bytes = tag.as_bytes();
    if bytes.len() == 4 && tag.is_ascii() {
        Some(FourCC([bytes[0], bytes[1], bytes[2], bytes[3]]))
    } else {
        None
    }
}

fn parse_tag_table(
    table: &dyn toml_edit::TableLike,
    section: &str,
    out: &mut BTreeMap<FourCC, ProjectileLightPatch>,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) {
    let section_name = section.trim_matches(|c| c == '[' || c == ']');
    for (tag, item) in table.iter() {
        let at = line(table, tag);
        let Some(entry_tbl) = item.as_table_like() else {
            report(at, format!("`{section_name}.{tag}` must be a table"));
            continue;
        };
        let Some(fourcc) = parse_fourcc(tag) else {
            report(
                at,
                format!("[{section_name}.{tag}]: tag ID must be exactly four ASCII characters"),
            );
            continue;
        };
        let title = format!("[{section_name}.{tag}]");
        let patch = parse_patch(entry_tbl, &title, line, report);
        out.entry(fourcc).or_default().apply(&patch);
    }
}

fn parse_color(item: &toml_edit::Item, key: &str) -> Result<[f32; 3], String> {
    let Some(arr) = item.as_array() else {
        return Err(format!(
            "`{key}` must be three numbers from 0 to 1, as [1.0, 0.55, 0.15]"
        ));
    };
    let parts: Vec<f64> = arr
        .iter()
        .filter_map(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
        .collect();
    if arr.len() == 3
        && parts.len() == 3
        && parts
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
    {
        Ok([parts[0] as f32, parts[1] as f32, parts[2] as f32])
    } else {
        Err(format!(
            "`{key}` must be three numbers from 0 to 1, as [1.0, 0.55, 0.15]"
        ))
    }
}

fn parse_number(
    item: &toml_edit::Item,
    key: &str,
    allowed: impl Fn(f64) -> bool,
    range: &str,
) -> Result<f32, String> {
    match crate::conf::layered::number(item) {
        Some(v) if v.is_finite() && (v as f32).is_finite() && allowed(v) => Ok(v as f32),
        Some(v) => Err(format!("`{key}` is {v}, and must be {range}")),
        None => Err(format!("`{key}` must be a number, {range}")),
    }
}

fn parse_patch(
    table: &dyn toml_edit::TableLike,
    title: &str,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) -> ProjectileLightPatch {
    let mut patch = ProjectileLightPatch::default();
    for (key, item) in table.iter() {
        let at = line(table, key);
        match key {
            "enabled" => match item.as_bool() {
                Some(v) => patch.enabled = Some(v),
                None => report(at, format!("{title}: `enabled` must be a boolean")),
            },
            "color" => match parse_color(item, key) {
                Ok(c) => patch.color = Some(c),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            "radius" => match parse_number(item, key, |v| v >= 0.0, "above or equal to 0") {
                Ok(v) => patch.radius = Some(v),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            "intensity" => match parse_number(item, key, f64::is_finite, "a finite number") {
                Ok(v) => patch.intensity = Some(v),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            "daytime_intensity" => {
                match parse_number(item, key, f64::is_finite, "a finite number") {
                    Ok(v) => patch.daytime_intensity = Some(v),
                    Err(msg) => report(at, format!("{title}: {msg}")),
                }
            }
            "flicker" => match parse_number(item, key, |v| (0.0..=1.0).contains(&v), "from 0 to 1")
            {
                Ok(v) => patch.flicker = Some(v),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            "glow" => match item.as_str().and_then(GlowMode::parse) {
                Some(g) => patch.glow = Some(g),
                None => report(
                    at,
                    format!(
                        "{title}: `glow` must be \"none\", \"fire\", \"magic\", or \"lightning\""
                    ),
                ),
            },
            "spark_style" => match item.as_str().and_then(SparkStyle::parse) {
                Some(s) => patch.spark_style = Some(s),
                None => report(
                    at,
                    format!(
                        "{title}: `spark_style` must be \"none\", \"fire\", \"electric\", or \"arcane\""
                    ),
                ),
            },
            "blast_color" => match parse_color(item, key) {
                Ok(c) => patch.blast_color = Some(c),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            "blast_radius" => match parse_number(item, key, |v| v >= 0.0, "above or equal to 0") {
                Ok(v) => patch.blast_radius = Some(v),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            "blast_intensity" => match parse_number(item, key, f64::is_finite, "a finite number") {
                Ok(v) => patch.blast_intensity = Some(v),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            "blast_lifetime" => match parse_number(item, key, |v| v > 0.0, "above 0") {
                Ok(v) => patch.blast_lifetime = Some(v),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            "blast_sparks" => match item.as_bool() {
                Some(v) => patch.blast_sparks = Some(v),
                None => report(at, format!("{title}: `blast_sparks` must be a boolean")),
            },
            "blast_spark_style" => match item.as_str().and_then(SparkStyle::parse) {
                Some(s) => patch.blast_spark_style = Some(s),
                None => report(
                    at,
                    format!(
                        "{title}: `blast_spark_style` must be \"none\", \"fire\", \"electric\", or \"arcane\""
                    ),
                ),
            },
            "blast_shockwave" => match item.as_bool() {
                Some(v) => patch.blast_shockwave = Some(v),
                None => report(at, format!("{title}: `blast_shockwave` must be a boolean")),
            },
            "shockwave_radius" => {
                match parse_number(item, key, |v| v >= 0.0, "above or equal to 0") {
                    Ok(v) => patch.shockwave_radius = Some(v),
                    Err(msg) => report(at, format!("{title}: {msg}")),
                }
            }
            "shockwave_strength" => {
                match parse_number(item, key, |v| v >= 0.0, "above or equal to 0") {
                    Ok(v) => patch.shockwave_strength = Some(v),
                    Err(msg) => report(at, format!("{title}: {msg}")),
                }
            }
            "blast_ambient_darkness" => {
                match parse_number(item, key, |v| (0.0..=1.0).contains(&v), "from 0 to 1") {
                    Ok(v) => patch.blast_ambient_darkness = Some(v),
                    Err(msg) => report(at, format!("{title}: {msg}")),
                }
            }
            "blast_ambient_color" => match parse_color(item, key) {
                Ok(c) => patch.blast_ambient_color = Some(c),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            "blast_ambient_lifetime" => match parse_number(item, key, |v| v > 0.0, "above 0") {
                Ok(v) => patch.blast_ambient_lifetime = Some(v),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            _ => report(
                at,
                format!(
                    "{title}: unknown key `{key}` (expected enabled, color, radius, intensity, \
                     daytime_intensity, flicker, glow, spark_style, blast_color, blast_radius, \
                     blast_intensity, blast_lifetime, blast_sparks, blast_spark_style, \
                     blast_shockwave, shockwave_radius, shockwave_strength, \
                     blast_ambient_darkness, blast_ambient_color, or blast_ambient_lifetime)"
                ),
            ),
        }
    }
    patch
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidecar_map_parsing_validation_and_combined_zero_diagnostics() {
        let combined = r#"
plugin = "Combined Mod"

[map.MyMp]
darkness = 0.75
ambient_color = [0.40, 0.50, 0.70]
light_intensity = 0.85

[tfl.map.03DI]
darkness = 0.60
ambient_color = [0.50, 0.60, 0.80]
light_intensity = 0.90

[proj.cmpr]
color = [0.35, 0.95, 0.45]
radius = 12.0
intensity = 1.4

[ligh.cmlg]
color = [0.60, 0.45, 1.0]
radius = 13.0
intensity = 1.6

[tfl.proj.tcpr]
color = [1.0, 0.50, 0.20]
radius = 11.0
intensity = 1.3

[tfl.ligh.tclg]
color = [0.45, 0.85, 1.0]
radius = 14.0
intensity = 1.7
"#;
        let (parsed, diags) = parse_sidecar_file(combined, "combined.lighting.toml");
        assert!(diags.is_empty(), "expected zero diagnostics, got {diags:?}");
        assert_eq!(
            parsed.plugins.as_deref(),
            Some(&["Combined Mod".to_owned()][..])
        );
        assert_eq!(
            parsed.maps.get("mymp"),
            Some(&LightingLayer {
                darkness: Some(0.75),
                ambient_color: Some([0.40, 0.50, 0.70]),
                light_intensity: Some(0.85),
            })
        );
        assert_eq!(
            parsed.maps.get("tfl.03di"),
            Some(&LightingLayer {
                darkness: Some(0.60),
                ambient_color: Some([0.50, 0.60, 0.80]),
                light_intensity: Some(0.90),
            })
        );
        assert!(parsed.rules.myth2.proj.contains_key(&FourCC(*b"cmpr")));
        assert!(parsed.rules.myth2.ligh.contains_key(&FourCC(*b"cmlg")));
        assert!(parsed.rules.tfl.proj.contains_key(&FourCC(*b"tcpr")));
        assert!(parsed.rules.tfl.ligh.contains_key(&FourCC(*b"tclg")));

        let tfl_default = r#"
game = "tfl"
[map.ab12]
darkness = 0.70
ambient_color = [0.45, 0.55, 0.75]
"#;
        let (tfl_parsed, tfl_diags) = parse_sidecar_file(tfl_default, "tfl.lighting.toml");
        assert!(tfl_diags.is_empty(), "{tfl_diags:?}");
        assert!(tfl_parsed.maps.contains_key("tfl.ab12"));
        assert!(!tfl_parsed.maps.contains_key("ab12"));

        let invalid = r#"
game = "myth3"
unknown_root = 1

[map.toolong]
darkness = 0.5

[map.good]
darkness = 0.65
ambient_color = [1.5, 0.2, 0.3]
light_intensity = -1.0
bogus = true

[tfl.map.ab]
darkness = 0.5

[tfl.map.ok01]
darkness = 1.5
light_intensity = 0.8

[tfl.unknown_sub]
x = 1

[proj.badp]
radius = -2.0
"#;
        let (bad_parsed, bad_diags) = parse_sidecar_file(invalid, "bad.lighting.toml");
        assert!(
            bad_diags
                .common
                .iter()
                .any(|d| d.message.contains("`game`"))
        );
        assert!(
            bad_diags
                .common
                .iter()
                .any(|d| d.message.contains("unknown key `unknown_root`"))
        );
        assert!(
            bad_diags
                .common
                .iter()
                .any(|d| d.message.contains("unknown key `tfl.unknown_sub`"))
        );
        assert!(
            bad_diags
                .map
                .iter()
                .any(|d| d.message.contains("[map.toolong]"))
        );
        assert!(
            bad_diags
                .map
                .iter()
                .any(|d| d.message.contains("`ambient_color`"))
        );
        assert!(
            bad_diags
                .map
                .iter()
                .any(|d| d.message.contains("`light_intensity`"))
        );
        assert!(
            bad_diags
                .map
                .iter()
                .any(|d| d.message.contains("unknown key `bogus`"))
        );
        assert!(
            bad_diags
                .map
                .iter()
                .any(|d| d.message.contains("[tfl.map.ab]"))
        );
        assert!(
            bad_diags
                .map
                .iter()
                .any(|d| d.message.contains("[tfl.map.ok01]") && d.message.contains("`darkness`"))
        );
        assert!(
            bad_diags
                .proj
                .iter()
                .any(|d| d.message.contains("[proj.badp]"))
        );
        assert_eq!(
            bad_parsed.maps.get("good"),
            Some(&LightingLayer {
                darkness: Some(0.65),
                ambient_color: None,
                light_intensity: None,
            })
        );
        assert_eq!(
            bad_parsed.maps.get("tfl.ok01"),
            Some(&LightingLayer {
                darkness: None,
                ambient_color: None,
                light_intensity: Some(0.8),
            })
        );

        let non_table = "map = 42\n[tfl]\nmap = \"nope\"\n";
        let (_, nt_diags) = parse_sidecar_file(non_table, "nt.lighting.toml");
        assert!(
            nt_diags
                .map
                .iter()
                .any(|d| d.message.contains("`map` must be a table"))
        );
        assert!(
            nt_diags
                .map
                .iter()
                .any(|d| d.message.contains("`tfl.map` must be a table"))
        );

        let (_, conf_diags) = parse_config_table(
            "[map.cr01]\ndarkness = 0.5\n[tfl.map.03di]\ndarkness = 0.5\n",
            "mandrake.toml",
        );
        assert_eq!(
            conf_diags.len(),
            2,
            "expected [projectile_lighting] to still reject map tables: {conf_diags:?}"
        );
    }
}
