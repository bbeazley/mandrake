use std::collections::BTreeMap;

use mandrake_common::FourCC;
use mandrake_tag::tfl::Game;

use crate::controls::Diagnostic;

use super::{ActivePlugin, LandscapeSource, PresetMeta, plugin_name_matches};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetGlowMode {
    None,
    Fire,
    Magic,
    Lightning,
}

impl PresetGlowMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "fire" => Some(Self::Fire),
            "magic" => Some(Self::Magic),
            "lightning" => Some(Self::Lightning),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Fire => "fire",
            Self::Magic => "magic",
            Self::Lightning => "lightning",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetSparkStyle {
    None,
    Fire,
    Electric,
    Arcane,
}

impl PresetSparkStyle {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "fire" => Some(Self::Fire),
            "electric" => Some(Self::Electric),
            "arcane" => Some(Self::Arcane),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Fire => "fire",
            Self::Electric => "electric",
            Self::Arcane => "arcane",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetWaterColorMode {
    Map,
    Color,
}

impl PresetWaterColorMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "map" => Some(Self::Map),
            "color" => Some(Self::Color),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Map => "map",
            Self::Color => "color",
        }
    }
}

pub fn map_key(game: Game, mesh_tag: &str) -> String {
    match game {
        Game::Myth2 => mesh_tag.to_owned(),
        Game::Tfl => format!("tfl.{mesh_tag}"),
        Game::Myth3 => format!("myth3.{mesh_tag}"),
    }
}

pub fn lighting_map_key(game: Game, mesh_tag: &str) -> String {
    map_key(game, &mesh_tag.to_ascii_lowercase())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayeredFile<L> {
    pub default: L,
    pub maps: BTreeMap<String, L>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LightingLayer {
    pub darkness: Option<f32>,
    pub ambient_color: Option<[f32; 3]>,
    pub light_intensity: Option<f32>,
    pub sun_elevation: Option<f32>,
    pub sun_azimuth: Option<f32>,
    pub sun_color: Option<[f32; 3]>,
    pub sun_intensity: Option<f32>,
    pub sun_shadow_strength: Option<f32>,
    pub sun_softness: Option<f32>,
    pub neutral_landscape_shading: Option<bool>,
    pub landscape: Option<LandscapeSource>,
}

impl LightingLayer {
    pub fn apply(&mut self, over: &Self) {
        if let Some(v) = over.darkness {
            self.darkness = Some(v);
        }
        if let Some(v) = over.ambient_color {
            self.ambient_color = Some(v);
        }
        if let Some(v) = over.light_intensity {
            self.light_intensity = Some(v);
        }
        if let Some(v) = over.sun_elevation {
            self.sun_elevation = Some(v);
        }
        if let Some(v) = over.sun_azimuth {
            self.sun_azimuth = Some(v);
        }
        if let Some(v) = over.sun_color {
            self.sun_color = Some(v);
        }
        if let Some(v) = over.sun_intensity {
            self.sun_intensity = Some(v);
        }
        if let Some(v) = over.sun_shadow_strength {
            self.sun_shadow_strength = Some(v);
        }
        if let Some(v) = over.sun_softness {
            self.sun_softness = Some(v);
        }
        if let Some(v) = over.neutral_landscape_shading {
            self.neutral_landscape_shading = Some(v);
        }
        if let Some(v) = &over.landscape {
            self.landscape = Some(v.clone());
        }
    }

    pub fn is_set(&self) -> bool {
        self.darkness.is_some()
            || self.ambient_color.is_some()
            || self.light_intensity.is_some()
            || self.sun_elevation.is_some()
            || self.sun_azimuth.is_some()
            || self.sun_color.is_some()
            || self.sun_intensity.is_some()
            || self.sun_shadow_strength.is_some()
            || self.sun_softness.is_some()
            || self.neutral_landscape_shading.is_some()
            || self.landscape.is_some()
    }

    pub fn has_illumination_fields(&self) -> bool {
        self.darkness.is_some()
            || self.ambient_color.is_some()
            || self.light_intensity.is_some()
            || self.sun_intensity.is_some()
            || self.sun_shadow_strength.is_some()
    }

    pub fn only_has_landscape_fields(&self) -> bool {
        !self.has_illumination_fields()
            && (self.landscape.is_some() || self.neutral_landscape_shading.is_some())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FogLayer {
    pub opacity: Option<f32>,
    pub falloff: Option<f32>,
    pub base: Option<f32>,
    pub patchiness: Option<f32>,
    pub patch_size: Option<f32>,
    pub speed: Option<f32>,
    pub coverage: Option<f32>,
    pub softness: Option<f32>,
    pub color: Option<[f32; 3]>,
}

impl FogLayer {
    pub fn apply(&mut self, over: &Self) {
        if let Some(v) = over.opacity {
            self.opacity = Some(v);
        }
        if let Some(v) = over.falloff {
            self.falloff = Some(v);
        }
        if let Some(v) = over.base {
            self.base = Some(v);
        }
        if let Some(v) = over.patchiness {
            self.patchiness = Some(v);
        }
        if let Some(v) = over.patch_size {
            self.patch_size = Some(v);
        }
        if let Some(v) = over.speed {
            self.speed = Some(v);
        }
        if let Some(v) = over.coverage {
            self.coverage = Some(v);
        }
        if let Some(v) = over.softness {
            self.softness = Some(v);
        }
        if let Some(v) = over.color {
            self.color = Some(v);
        }
    }

    pub fn is_set(&self) -> bool {
        self.opacity.is_some()
            || self.falloff.is_some()
            || self.base.is_some()
            || self.patchiness.is_some()
            || self.patch_size.is_some()
            || self.speed.is_some()
            || self.coverage.is_some()
            || self.softness.is_some()
            || self.color.is_some()
    }

    pub fn has_overrides(&self) -> bool {
        self.is_set()
    }
}

pub const ALL_WATER_KEYS: &[&str] = &[
    "physical",
    "color_mode",
    "water_color",
    "color_scale",
    "color_radius",
    "pure_absorption",
    "dissolved_absorption",
    "turbidity",
    "turbidity_absorption",
    "backscatter_ratio",
    "scatter_tint",
    "subsurface_scattering",
    "caustics",
    "caustics_strength",
    "absorption",
    "shallow_tint",
    "deep_max",
    "surface_opacity",
    "shore_fade",
    "surface_fade",
    "reflection_min",
    "fresnel_power",
    "wave_depth",
    "normal_strength",
    "swell",
    "specular",
    "shininess",
    "sheen_tint",
    "light_direction",
    "light_fallback",
    "light_fit_min_r2",
    "meters_per_cell",
    "refraction",
    "refraction_strength",
    "ripples",
    "ripple_strength",
    "ripple_damping",
    "wind_ripples",
    "ripple_wind_scale",
    "ripple_calm",
    "ripple_min_wavelength",
    "ripple_max_wavelength",
    "choppiness",
    "swell_height",
    "swell_wavelength",
    "swell_steepness",
    "shore_waves",
    "gusts",
    "gust_scale",
    "gust_strength",
    "gust_speed",
    "shelter",
    "flow",
    "flow_speed",
    "river_bed",
    "infer_surface",
    "bed_blur",
    "reflection_strength",
    "reflection_distortion",
    "reflection_blur",
    "ssr",
    "ssr_strength",
    "glint_sparkle",
    "glint_facet",
    "glint_lifetime",
    "glint_size",
    "shore_swash",
    "min_depth",
    "foam",
    "foam_strength",
    "wet_sand",
    "wet_height",
    "wet_darken",
    "wet_specular",
    "wet_distance",
];

pub fn is_known_water_bool_key(key: &str) -> Option<&'static str> {
    match key {
        "physical" => Some("physical"),
        "scatter_tint" => Some("scatter_tint"),
        "refraction" => Some("refraction"),
        "ripples" => Some("ripples"),
        "wet_sand" => Some("wet_sand"),
        "wind_ripples" => Some("wind_ripples"),
        "gusts" => Some("gusts"),
        "shelter" => Some("shelter"),
        "river_bed" => Some("river_bed"),
        "infer_surface" => Some("infer_surface"),
        "caustics" => Some("caustics"),
        "ssr" => Some("ssr"),
        "foam" => Some("foam"),
        "flow" => Some("flow"),
        _ => None,
    }
}

pub fn is_known_water_triple_key(key: &str) -> Option<&'static str> {
    match key {
        "pure_absorption" => Some("pure_absorption"),
        "dissolved_absorption" => Some("dissolved_absorption"),
        "water_color" => Some("water_color"),
        "absorption" => Some("absorption"),
        "light_direction" => Some("light_direction"),
        _ => None,
    }
}

pub fn is_known_water_float_key(key: &str) -> Option<&'static str> {
    match key {
        "color_scale" => Some("color_scale"),
        "color_radius" => Some("color_radius"),
        "surface_opacity" => Some("surface_opacity"),
        "shore_fade" => Some("shore_fade"),
        "surface_fade" => Some("surface_fade"),
        "shallow_tint" => Some("shallow_tint"),
        "deep_max" => Some("deep_max"),
        "wave_depth" => Some("wave_depth"),
        "normal_strength" => Some("normal_strength"),
        "swell" => Some("swell"),
        "reflection_min" => Some("reflection_min"),
        "fresnel_power" => Some("fresnel_power"),
        "specular" => Some("specular"),
        "shininess" => Some("shininess"),
        "sheen_tint" => Some("sheen_tint"),
        "light_fit_min_r2" => Some("light_fit_min_r2"),
        "meters_per_cell" => Some("meters_per_cell"),
        "turbidity" => Some("turbidity"),
        "turbidity_absorption" => Some("turbidity_absorption"),
        "backscatter_ratio" => Some("backscatter_ratio"),
        "subsurface_scattering" => Some("subsurface_scattering"),
        "caustics_strength" => Some("caustics_strength"),
        "refraction_strength" => Some("refraction_strength"),
        "ripple_strength" => Some("ripple_strength"),
        "ripple_damping" => Some("ripple_damping"),
        "wet_height" => Some("wet_height"),
        "ripple_wind_scale" => Some("ripple_wind_scale"),
        "ripple_calm" => Some("ripple_calm"),
        "ripple_min_wavelength" => Some("ripple_min_wavelength"),
        "ripple_max_wavelength" => Some("ripple_max_wavelength"),
        "choppiness" => Some("choppiness"),
        "swell_height" => Some("swell_height"),
        "swell_wavelength" => Some("swell_wavelength"),
        "swell_steepness" => Some("swell_steepness"),
        "shore_waves" => Some("shore_waves"),
        "gust_scale" => Some("gust_scale"),
        "gust_strength" => Some("gust_strength"),
        "gust_speed" => Some("gust_speed"),
        "glint_sparkle" => Some("glint_sparkle"),
        "reflection_strength" => Some("reflection_strength"),
        "reflection_distortion" => Some("reflection_distortion"),
        "reflection_blur" => Some("reflection_blur"),
        "ssr_strength" => Some("ssr_strength"),
        "glint_facet" => Some("glint_facet"),
        "glint_lifetime" => Some("glint_lifetime"),
        "glint_size" => Some("glint_size"),
        "bed_blur" => Some("bed_blur"),
        "shore_swash" => Some("shore_swash"),
        "min_depth" => Some("min_depth"),
        "foam_strength" => Some("foam_strength"),
        "flow_speed" => Some("flow_speed"),
        "wet_darken" => Some("wet_darken"),
        "wet_specular" => Some("wet_specular"),
        "wet_distance" => Some("wet_distance"),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WaterEntry {
    ColorMode(PresetWaterColorMode),
    LightFallback(Option<(f32, f32)>),
    Bool(&'static str, bool),
    Triple(&'static str, [f32; 3]),
    Float(&'static str, f32),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WaterTablePatch {
    pub entries: Vec<WaterEntry>,
    pub landscape: Option<LandscapeSource>,
}

impl WaterTablePatch {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.landscape.is_none()
    }

    pub fn has_explicit_river_bed(&self) -> bool {
        self.entries
            .iter()
            .any(|e| matches!(e, WaterEntry::Bool("river_bed", _)))
    }

    pub fn extend(&mut self, other: &Self) {
        self.entries.extend_from_slice(&other.entries);
        if other.landscape.is_some() {
            self.landscape = other.landscape.clone();
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WaterPresetLayer {
    pub default: WaterTablePatch,
    pub maps: BTreeMap<String, WaterTablePatch>,
}

impl WaterPresetLayer {
    pub fn is_empty(&self) -> bool {
        self.default.is_empty() && self.maps.is_empty()
    }

    pub fn has_map(&self, game: Game, mesh: &str) -> bool {
        self.maps.contains_key(&map_key(game, mesh))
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
    pub glow: Option<PresetGlowMode>,
    pub spark_style: Option<PresetSparkStyle>,
    pub blast_color: Option<[f32; 3]>,
    pub blast_radius: Option<f32>,
    pub blast_intensity: Option<f32>,
    pub blast_lifetime: Option<f32>,
    pub blast_sparks: Option<bool>,
    pub blast_spark_style: Option<PresetSparkStyle>,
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
                self.blast_spark_style = Some(PresetSparkStyle::None);
            }
        }
        if let Some(v) = over.blast_spark_style {
            self.blast_spark_style = Some(v);
            if v != PresetSparkStyle::None && over.blast_sparks.is_none() {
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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectileRuleSet {
    pub proj: BTreeMap<FourCC, ProjectileLightPatch>,
    pub ligh: BTreeMap<FourCC, ProjectileLightPatch>,
}

impl ProjectileRuleSet {
    pub fn is_empty(&self) -> bool {
        self.proj.is_empty() && self.ligh.is_empty()
    }

    pub fn apply_from(&mut self, other: &Self) {
        for (&tag, patch) in &other.proj {
            self.proj.entry(tag).or_default().apply(patch);
        }
        for (&tag, patch) in &other.ligh {
            self.ligh.entry(tag).or_default().apply(patch);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectileGameRules {
    pub myth2: ProjectileRuleSet,
    pub tfl: ProjectileRuleSet,
}

impl ProjectileGameRules {
    pub fn is_empty(&self) -> bool {
        self.myth2.is_empty() && self.tfl.is_empty()
    }

    pub fn for_game(&self, game: Game) -> &ProjectileRuleSet {
        match game {
            Game::Tfl => &self.tfl,
            Game::Myth2 | Game::Myth3 => &self.myth2,
        }
    }

    pub fn for_game_mut(&mut self, game: Game) -> &mut ProjectileRuleSet {
        match game {
            Game::Tfl => &mut self.tfl,
            Game::Myth2 | Game::Myth3 => &mut self.myth2,
        }
    }

    pub fn apply_from(&mut self, other: &Self) {
        self.myth2.apply_from(&other.myth2);
        self.tfl.apply_from(&other.tfl);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedProjectileConfig {
    pub base: ProjectileGameRules,
    pub plugins: BTreeMap<String, ProjectileGameRules>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PresetSectionDiagnostics {
    pub common: Vec<Diagnostic>,
    pub lighting: Vec<Diagnostic>,
    pub fog: Vec<Diagnostic>,
    pub water: Vec<Diagnostic>,
    pub projectile_lighting: Vec<Diagnostic>,
}

impl PresetSectionDiagnostics {
    pub fn is_empty(&self) -> bool {
        self.common.is_empty()
            && self.lighting.is_empty()
            && self.fog.is_empty()
            && self.water.is_empty()
            && self.projectile_lighting.is_empty()
    }

    pub fn for_lighting(&self) -> Vec<Diagnostic> {
        let mut out = Vec::with_capacity(self.common.len() + self.lighting.len());
        out.extend(self.common.iter().cloned());
        out.extend(self.lighting.iter().cloned());
        out
    }

    pub fn for_fog(&self) -> Vec<Diagnostic> {
        let mut out = Vec::with_capacity(self.common.len() + self.fog.len());
        out.extend(self.common.iter().cloned());
        out.extend(self.fog.iter().cloned());
        out
    }

    pub fn for_water(&self) -> Vec<Diagnostic> {
        let mut out = Vec::with_capacity(self.common.len() + self.water.len());
        out.extend(self.common.iter().cloned());
        out.extend(self.water.iter().cloned());
        out
    }

    pub fn for_projectiles(&self) -> Vec<Diagnostic> {
        let mut out = Vec::with_capacity(self.common.len() + self.projectile_lighting.len());
        out.extend(self.common.iter().cloned());
        out.extend(self.projectile_lighting.iter().cloned());
        out
    }

    pub fn extend(&mut self, other: Self) {
        self.common.extend(other.common);
        self.lighting.extend(other.lighting);
        self.fog.extend(other.fog);
        self.water.extend(other.water);
        self.projectile_lighting.extend(other.projectile_lighting);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParsedPresetFile {
    pub schema_version: Option<i64>,
    pub has_scope: bool,
    pub plugin_names: Vec<String>,
    pub checksums: Vec<u32>,
    pub explicit_game: Option<Game>,
    pub default_game: Game,
    pub meta: PresetMeta,
    pub lighting: LayeredFile<LightingLayer>,
    pub fog: LayeredFile<FogLayer>,
    pub water: WaterPresetLayer,
    pub projectile_lighting: ProjectileGameRules,
}

impl Default for ParsedPresetFile {
    fn default() -> Self {
        Self {
            schema_version: None,
            has_scope: false,
            plugin_names: Vec::new(),
            checksums: Vec::new(),
            explicit_game: None,
            default_game: Game::Myth2,
            meta: PresetMeta::default(),
            lighting: LayeredFile::default(),
            fog: LayeredFile::default(),
            water: WaterPresetLayer::default(),
            projectile_lighting: ProjectileGameRules::default(),
        }
    }
}

impl ParsedPresetFile {
    pub fn has_any_scope_entry(&self) -> bool {
        !self.plugin_names.is_empty() || !self.checksums.is_empty()
    }

    pub fn matches_game(&self, active_game: Game) -> bool {
        self.explicit_game.is_none_or(|g| g == active_game)
    }

    pub fn matches_active(&self, active_plugins: &[ActivePlugin]) -> bool {
        if !self.has_scope {
            return true;
        }
        let checksum_match = self.checksums.iter().any(|&c| {
            active_plugins
                .iter()
                .any(|active| active.checksum == Some(c))
        });
        if checksum_match {
            return true;
        }
        self.plugin_names.iter().any(|rule| {
            active_plugins
                .iter()
                .any(|active| plugin_name_matches(rule, &active.name))
        })
    }
}
