use std::collections::BTreeMap;
use std::path::Path;

use mandrake_common::FourCC;
use mandrake_tag::tfl::Game;

use crate::controls::{Diagnostic, line_of};

use super::{
    ActivePlugin, LandscapeSource, MAX_PRESET_FILE_BYTES, PresetMeta, PresetOrigin, SCHEMA_VERSION,
    parse_checksum_hex, parse_fourcc_mac_roman, plugin_name_matches, validate_landscape_rel_path,
};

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

pub(crate) fn item_span_start(item: &toml_edit::Item) -> Option<usize> {
    if let Some(span) = item.span() {
        return Some(span.start);
    }
    if let Some(tbl) = item.as_table_like() {
        let mut best: Option<usize> = None;
        for (k, v) in tbl.iter() {
            let candidate = tbl
                .get_key_value(k)
                .and_then(|(key, _)| key.span())
                .map(|r| r.start)
                .or_else(|| item_span_start(v));
            if let Some(pos) = candidate {
                best = Some(best.map_or(pos, |cur| cur.min(pos)));
            }
        }
        return best;
    }
    None
}

pub(crate) fn table_key_line(
    table: &dyn toml_edit::TableLike,
    key: &str,
    text: &str,
) -> Option<usize> {
    let (k, v) = table.get_key_value(key)?;
    k.span()
        .map(|r| r.start)
        .or_else(|| item_span_start(v))
        .map(|pos| line_of(text, pos))
}

fn toml_value_f64(val: &toml_edit::Value) -> Option<f64> {
    val.as_float()
        .or_else(|| val.as_integer().map(|v| v as f64))
}

fn toml_number_f64(item: &toml_edit::Item) -> Option<f64> {
    item.as_value().and_then(toml_value_f64)
}

#[derive(Clone, Copy)]
struct TableScope<'a> {
    title: &'a str,
    is_map: bool,
    origin: PresetOrigin<'a>,
}

fn parse_checked_f32(
    item: &toml_edit::Item,
    key: &str,
    allowed: impl Fn(f64, f32) -> bool,
    range: &str,
) -> Result<f32, String> {
    match toml_number_f64(item) {
        Some(v) if v.is_finite() => {
            let f = v as f32;
            if f.is_finite() && allowed(v, f) {
                Ok(f)
            } else {
                Err(format!("`{key}` is {v}, and must be {range}"))
            }
        }
        Some(v) => Err(format!("`{key}` is {v}, and must be {range}")),
        None => Err(format!("`{key}` must be a number, {range}")),
    }
}

fn parse_rgb_f32(item: &toml_edit::Item, key: &str, example: &str) -> Result<[f32; 3], String> {
    let Some(arr) = item.as_array() else {
        return Err(format!(
            "`{key}` must be three numbers from 0 to 1, as {example}"
        ));
    };
    if arr.len() != 3 {
        return Err(format!(
            "`{key}` must be three numbers from 0 to 1, as {example}"
        ));
    }
    let mut out = [0.0f32; 3];
    for (slot, elem) in out.iter_mut().zip(arr.iter()) {
        let Some(v) = toml_value_f64(elem) else {
            return Err(format!(
                "`{key}` must be three numbers from 0 to 1, as {example}"
            ));
        };
        let f = v as f32;
        if !v.is_finite() || !f.is_finite() || !(0.0..=1.0).contains(&v) {
            return Err(format!(
                "`{key}` must be three numbers from 0 to 1, as {example}"
            ));
        }
        *slot = f;
    }
    Ok(out)
}

fn parse_finite_triple_f32(item: &toml_edit::Item) -> Option<[f32; 3]> {
    let arr = item.as_array()?;
    if arr.len() != 3 {
        return None;
    }
    let mut out = [0.0f32; 3];
    for (slot, elem) in out.iter_mut().zip(arr.iter()) {
        let v = toml_value_f64(elem)?;
        let f = v as f32;
        if !v.is_finite() || !f.is_finite() {
            return None;
        }
        *slot = f;
    }
    Some(out)
}

fn parse_landscape_field(
    key: &str,
    item: &toml_edit::Item,
    scope: TableScope<'_>,
    map_example: &str,
    slot: &mut Option<LandscapeSource>,
    at: Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) {
    let prefix = if scope.title.is_empty() {
        String::new()
    } else {
        format!("{}: ", scope.title)
    };
    if !scope.is_map {
        report(
            at,
            format!("{prefix}`{key}` is only allowed in a [{map_example}.<mesh tag>] table"),
        );
        return;
    }
    if key == "landscape_tag" {
        match item.as_str() {
            Some(s) => match parse_fourcc_mac_roman(s) {
                Ok(tag) => *slot = Some(LandscapeSource::Tag(tag)),
                Err(_) => report(
                    at,
                    format!(
                        "{prefix}`landscape_tag` must be a 4-character non-whitespace Mac Roman tag ID"
                    ),
                ),
            },
            None => report(
                at,
                format!("{prefix}`landscape_tag` must be a 4-character tag ID string"),
            ),
        }
    } else {
        match scope.origin {
            PresetOrigin::EmbeddedTag => report(
                at,
                format!(
                    "{prefix}landscape_file is not supported in embedded plugin presets; use landscape_tag instead"
                ),
            ),
            PresetOrigin::Filesystem(base_dir) => match item.as_str() {
                Some(s) => match validate_landscape_rel_path(s) {
                    Ok(()) => {
                        *slot = Some(LandscapeSource::File {
                            base_dir: base_dir.map(Path::to_path_buf),
                            rel_path: s.to_owned(),
                        });
                    }
                    Err(msg) => report(at, format!("{prefix}{msg}")),
                },
                None => report(
                    at,
                    format!("{prefix}`landscape_file` must be a relative path string"),
                ),
            },
        }
    }
}

const LIGHTING_EXPECTED_DEFAULT: &str = "darkness, ambient_color, light_intensity, sun_elevation, sun_azimuth, sun_color, sun_intensity, sun_shadow_strength, sun_softness, or neutral_landscape_shading";
const LIGHTING_EXPECTED_MAP: &str = "darkness, ambient_color, light_intensity, sun_elevation, sun_azimuth, sun_color, sun_intensity, sun_shadow_strength, sun_softness, neutral_landscape_shading, landscape_tag, or landscape_file";

fn parse_lighting_field(
    layer: &mut LightingLayer,
    key: &str,
    item: &toml_edit::Item,
    scope: TableScope<'_>,
    at: Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) {
    let res: Result<(), String> = match key {
        "darkness" => parse_checked_f32(item, key, |v, _| (0.0..=1.0).contains(&v), "from 0 to 1")
            .map(|v| layer.darkness = Some(v)),
        "light_intensity" => {
            parse_checked_f32(item, key, |v, _| (0.0..=20.0).contains(&v), "from 0 to 20")
                .map(|v| layer.light_intensity = Some(v))
        }
        "ambient_color" => {
            parse_rgb_f32(item, key, "[0.25, 0.32, 0.45]").map(|c| layer.ambient_color = Some(c))
        }
        "sun_elevation" => {
            parse_checked_f32(item, key, |v, _| (3.0..=89.0).contains(&v), "from 3 to 89")
                .map(|v| layer.sun_elevation = Some(v))
        }
        "sun_azimuth" => parse_checked_f32(
            item,
            key,
            |v, _| (-360.0..=360.0).contains(&v),
            "from -360 to 360",
        )
        .map(|v| layer.sun_azimuth = Some(v)),
        "sun_color" => {
            parse_rgb_f32(item, key, "[1.0, 0.56, 0.24]").map(|c| layer.sun_color = Some(c))
        }
        "sun_intensity" => {
            parse_checked_f32(item, key, |v, _| (0.0..=3.0).contains(&v), "from 0 to 3")
                .map(|v| layer.sun_intensity = Some(v))
        }
        "sun_shadow_strength" => {
            parse_checked_f32(item, key, |v, _| (0.0..=1.0).contains(&v), "from 0 to 1")
                .map(|v| layer.sun_shadow_strength = Some(v))
        }
        "sun_softness" => {
            parse_checked_f32(item, key, |v, _| (0.0..=3.0).contains(&v), "from 0 to 3")
                .map(|v| layer.sun_softness = Some(v))
        }
        "neutral_landscape_shading" => match item.as_bool() {
            Some(v) => {
                layer.neutral_landscape_shading = Some(v);
                Ok(())
            }
            None => Err("`neutral_landscape_shading` must be a boolean".to_owned()),
        },
        "landscape_tag" | "landscape_file" => {
            parse_landscape_field(key, item, scope, "map", &mut layer.landscape, at, report);
            return;
        }
        _ => {
            let expected = if scope.is_map {
                LIGHTING_EXPECTED_MAP
            } else {
                LIGHTING_EXPECTED_DEFAULT
            };
            report(
                at,
                format!("{}: unknown key `{key}` (expected {expected})", scope.title),
            );
            return;
        }
    };
    if let Err(msg) = res {
        report(at, format!("{}: {msg}", scope.title));
    }
}

fn parse_lighting_layer_in(
    table: &dyn toml_edit::TableLike,
    title: &str,
    is_map: bool,
    origin: PresetOrigin<'_>,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) -> LightingLayer {
    let mut layer = LightingLayer::default();
    let scope = TableScope {
        title,
        is_map,
        origin,
    };
    let both_landscape =
        is_map && table.contains_key("landscape_tag") && table.contains_key("landscape_file");
    for (key, item) in table.iter() {
        let at = line(table, key);
        parse_lighting_field(&mut layer, key, item, scope, at, report);
    }
    if both_landscape {
        let at = line(table, "landscape_file").or_else(|| line(table, "landscape_tag"));
        report(
            at,
            format!(
                "{title}: cannot set both `landscape_tag` and `landscape_file` in the same map table"
            ),
        );
        layer.landscape = None;
    }
    layer
}

fn parse_lighting_map_tables(
    maps: &dyn toml_edit::TableLike,
    section: &str,
    game: Game,
    origin: PresetOrigin<'_>,
    out: &mut BTreeMap<String, LightingLayer>,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) {
    for (tag, item) in maps.iter() {
        let at = line(maps, tag);
        let Some(table) = item.as_table_like() else {
            report(at, format!("`{section}.{tag}` must be a table"));
            continue;
        };
        if parse_fourcc_mac_roman(tag).is_err() {
            report(
                at,
                format!(
                    "[{section}.{tag}]: mesh tag must be a 4-character non-whitespace Mac Roman FourCC, as cr01"
                ),
            );
            continue;
        }
        let layer = parse_lighting_layer_in(
            table,
            &format!("[{section}.{tag}]"),
            true,
            origin,
            line,
            report,
        );
        out.entry(lighting_map_key(game, tag))
            .or_default()
            .apply(&layer);
    }
}

fn parse_lighting_section(
    table: &dyn toml_edit::TableLike,
    section: &str,
    default_game: Game,
    origin: PresetOrigin<'_>,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) -> LayeredFile<LightingLayer> {
    let mut file = LayeredFile::<LightingLayer>::default();
    let mut direct_default = LightingLayer::default();
    let mut explicit_default: Option<LightingLayer> = None;
    let section_title = if section.is_empty() {
        "[default]".to_owned()
    } else {
        format!("[{section}]")
    };
    let sub = |name: &str| {
        if section.is_empty() {
            name.to_owned()
        } else {
            format!("{section}.{name}")
        }
    };

    for (key, item) in table.iter() {
        let at = line(table, key);
        match key {
            "default" => match item.as_table_like() {
                Some(tbl) => {
                    let title = format!("[{}]", sub("default"));
                    explicit_default = Some(parse_lighting_layer_in(
                        tbl, &title, false, origin, line, report,
                    ));
                }
                None => report(at, format!("`{}` must be a table", sub("default"))),
            },
            "map" => match item.as_table_like() {
                Some(maps) => {
                    parse_lighting_map_tables(
                        maps,
                        &sub("map"),
                        default_game,
                        origin,
                        &mut file.maps,
                        line,
                        report,
                    );
                }
                None => report(at, format!("`{}` must be a table", sub("map"))),
            },
            "tfl" => match item.as_table_like() {
                Some(tfl) => {
                    let tfl_sec = sub("tfl");
                    for (tkey, titem) in tfl.iter() {
                        let tat = line(tfl, tkey);
                        match (tkey, titem.as_table_like()) {
                            ("map", Some(maps)) => {
                                parse_lighting_map_tables(
                                    maps,
                                    &format!("{tfl_sec}.map"),
                                    Game::Tfl,
                                    origin,
                                    &mut file.maps,
                                    line,
                                    report,
                                );
                            }
                            ("map", None) => {
                                report(tat, format!("`{tfl_sec}.map` must be a table"));
                            }
                            _ => report(
                                tat,
                                format!(
                                    "unknown key `{tfl_sec}.{tkey}` (expected [{tfl_sec}.map.<mesh tag>])"
                                ),
                            ),
                        }
                    }
                }
                None => report(at, format!("`{}` must be a table", sub("tfl"))),
            },
            _ => {
                let scope = TableScope {
                    title: &section_title,
                    is_map: false,
                    origin,
                };
                parse_lighting_field(&mut direct_default, key, item, scope, at, report);
            }
        }
    }

    file.default.apply(&direct_default);
    if let Some(explicit) = explicit_default {
        file.default.apply(&explicit);
    }
    file
}

const FOG_EXPECTED_DEFAULT: &str =
    "opacity, falloff, base, patchiness, patch_size, speed, coverage, softness";
const FOG_EXPECTED_MAP: &str =
    "opacity, falloff, base, patchiness, patch_size, speed, coverage, softness or color";

fn parse_fog_field(
    layer: &mut FogLayer,
    key: &str,
    item: &toml_edit::Item,
    title: &str,
    is_map: bool,
    at: Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) {
    let res: Result<(), String> = match key {
        "opacity" => parse_checked_f32(
            item,
            key,
            |v, f| (0.0..1.0).contains(&v) && f < 1.0,
            "from 0 to below 1",
        )
        .map(|v| layer.opacity = Some(v)),
        "falloff" => parse_checked_f32(item, key, |v, f| v > 0.0 && f > 0.0, "above 0")
            .map(|v| layer.falloff = Some(v)),
        "base" => parse_checked_f32(item, key, |_, _| true, "a finite 32-bit float")
            .map(|v| layer.base = Some(v)),
        "patchiness" => {
            parse_checked_f32(item, key, |v, _| (0.0..=1.0).contains(&v), "from 0 to 1")
                .map(|v| layer.patchiness = Some(v))
        }
        "patch_size" => parse_checked_f32(item, key, |v, f| v > 0.0 && f > 0.0, "above 0")
            .map(|v| layer.patch_size = Some(v)),
        "speed" => parse_checked_f32(item, key, |_, _| true, "a finite 32-bit float")
            .map(|v| layer.speed = Some(v)),
        "coverage" => parse_checked_f32(item, key, |v, _| (0.0..=1.0).contains(&v), "from 0 to 1")
            .map(|v| layer.coverage = Some(v)),
        "softness" => parse_checked_f32(
            item,
            key,
            |v, f| v > 0.0 && v <= 1.0 && f > 0.0,
            "above 0, up to 1",
        )
        .map(|v| layer.softness = Some(v)),
        "color" if !is_map => {
            report(
                at,
                format!("{title}: `color` is only allowed in a [map.<mesh tag>] table"),
            );
            return;
        }
        "color" => parse_rgb_f32(item, key, "[0.28, 0.38, 0.32]").map(|c| layer.color = Some(c)),
        _ => {
            let expected = if is_map {
                FOG_EXPECTED_MAP
            } else {
                FOG_EXPECTED_DEFAULT
            };
            report(
                at,
                format!("{title}: unknown key `{key}` (expected {expected})"),
            );
            return;
        }
    };
    if let Err(msg) = res {
        report(at, format!("{title}: {msg}"));
    }
}

fn parse_fog_layer_in(
    table: &dyn toml_edit::TableLike,
    title: &str,
    is_map: bool,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) -> FogLayer {
    let mut layer = FogLayer::default();
    for (key, item) in table.iter() {
        let at = line(table, key);
        parse_fog_field(&mut layer, key, item, title, is_map, at, report);
    }
    layer
}

fn parse_fog_map_tables(
    maps: &dyn toml_edit::TableLike,
    section: &str,
    game: Game,
    out: &mut BTreeMap<String, FogLayer>,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) {
    for (tag, item) in maps.iter() {
        let at = line(maps, tag);
        let Some(table) = item.as_table_like() else {
            report(at, format!("`{section}.{tag}` must be a table"));
            continue;
        };
        if parse_fourcc_mac_roman(tag).is_err() {
            report(
                at,
                format!(
                    "[{section}.{tag}]: mesh tag must be a 4-character non-whitespace Mac Roman FourCC, as cr01"
                ),
            );
            continue;
        }
        let layer = parse_fog_layer_in(table, &format!("[{section}.{tag}]"), true, line, report);
        out.entry(map_key(game, tag)).or_default().apply(&layer);
    }
}

fn parse_fog_section(
    table: &dyn toml_edit::TableLike,
    section: &str,
    default_game: Game,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) -> LayeredFile<FogLayer> {
    let mut file = LayeredFile::<FogLayer>::default();
    let mut direct_default = FogLayer::default();
    let mut explicit_default: Option<FogLayer> = None;
    let section_title = if section.is_empty() {
        "[default]".to_owned()
    } else {
        format!("[{section}]")
    };
    let sub = |name: &str| {
        if section.is_empty() {
            name.to_owned()
        } else {
            format!("{section}.{name}")
        }
    };

    for (key, item) in table.iter() {
        let at = line(table, key);
        match key {
            "default" => match item.as_table_like() {
                Some(tbl) => {
                    let title = format!("[{}]", sub("default"));
                    explicit_default = Some(parse_fog_layer_in(tbl, &title, false, line, report));
                }
                None => report(at, format!("`{}` must be a table", sub("default"))),
            },
            "map" => match item.as_table_like() {
                Some(maps) => {
                    parse_fog_map_tables(
                        maps,
                        &sub("map"),
                        default_game,
                        &mut file.maps,
                        line,
                        report,
                    );
                }
                None => report(at, format!("`{}` must be a table", sub("map"))),
            },
            "tfl" => match item.as_table_like() {
                Some(tfl) => {
                    let tfl_sec = sub("tfl");
                    for (tkey, titem) in tfl.iter() {
                        let tat = line(tfl, tkey);
                        match (tkey, titem.as_table_like()) {
                            ("map", Some(maps)) => {
                                parse_fog_map_tables(
                                    maps,
                                    &format!("{tfl_sec}.map"),
                                    Game::Tfl,
                                    &mut file.maps,
                                    line,
                                    report,
                                );
                            }
                            ("map", None) => {
                                report(tat, format!("`{tfl_sec}.map` must be a table"));
                            }
                            _ => report(
                                tat,
                                format!(
                                    "unknown key `{tfl_sec}.{tkey}` (expected [{tfl_sec}.map.<mesh tag>])"
                                ),
                            ),
                        }
                    }
                }
                None => report(at, format!("`{}` must be a table", sub("tfl"))),
            },
            _ => {
                parse_fog_field(
                    &mut direct_default,
                    key,
                    item,
                    &section_title,
                    false,
                    at,
                    report,
                );
            }
        }
    }

    file.default.apply(&direct_default);
    if let Some(explicit) = explicit_default {
        file.default.apply(&explicit);
    }
    file
}

fn parse_water_entry(
    key: &str,
    item: &toml_edit::Item,
    scope: TableScope<'_>,
    at: Option<usize>,
    patch: &mut WaterTablePatch,
    report: &mut dyn FnMut(Option<usize>, String),
) {
    let prefix = if scope.title.is_empty() {
        String::new()
    } else {
        format!("{}: ", scope.title)
    };
    if matches!(key, "landscape_tag" | "landscape_file") {
        parse_landscape_field(
            key,
            item,
            scope,
            "water.map",
            &mut patch.landscape,
            at,
            report,
        );
        return;
    }
    let ok = match key {
        "color_mode" => match item.as_str().and_then(PresetWaterColorMode::parse) {
            Some(mode) => {
                patch.entries.push(WaterEntry::ColorMode(mode));
                true
            }
            None => false,
        },
        "light_fallback" => match (item.as_str(), item.as_array()) {
            (Some("off"), _) => {
                patch.entries.push(WaterEntry::LightFallback(None));
                true
            }
            (_, Some(arr)) if arr.len() == 2 => {
                let mut pair = [0.0f32; 2];
                let mut valid = true;
                for (slot, elem) in pair.iter_mut().zip(arr.iter()) {
                    if let Some(v) = toml_value_f64(elem)
                        && v.is_finite()
                        && (v as f32).is_finite()
                    {
                        *slot = v as f32;
                    } else {
                        valid = false;
                        break;
                    }
                }
                if valid {
                    patch
                        .entries
                        .push(WaterEntry::LightFallback(Some((pair[0], pair[1]))));
                }
                valid
            }
            _ => false,
        },
        _ => {
            if let Some(k) = is_known_water_bool_key(key) {
                match item.as_bool() {
                    Some(v) => {
                        patch.entries.push(WaterEntry::Bool(k, v));
                        true
                    }
                    None => false,
                }
            } else if let Some(k) = is_known_water_triple_key(key) {
                match parse_finite_triple_f32(item) {
                    Some(v) => {
                        let valid = match k {
                            "water_color" => v.iter().all(|c| (0.0..=1.0).contains(c)),
                            "pure_absorption" | "dissolved_absorption" | "absorption" => {
                                v.iter().all(|c| *c >= 0.0)
                            }
                            _ => true,
                        };
                        if valid {
                            patch.entries.push(WaterEntry::Triple(k, v));
                        }
                        valid
                    }
                    None => false,
                }
            } else if let Some(k) = is_known_water_float_key(key) {
                match toml_number_f64(item) {
                    Some(v) if v.is_finite() && (v as f32).is_finite() => {
                        let f = v as f32;
                        let valid = match k {
                            "swell_height" => v >= 0.0,
                            "swell_wavelength" => v >= 2.0,
                            "swell_steepness" | "shore_waves" => (0.0..=1.0).contains(&v),
                            _ => true,
                        };
                        if valid {
                            patch.entries.push(WaterEntry::Float(k, f));
                        }
                        valid
                    }
                    _ => false,
                }
            } else {
                report(at, format!("{prefix}unknown key `{key}`, ignored"));
                return;
            }
        }
    };
    if !ok {
        report(at, format!("{prefix}bad value for `{key}`, ignored"));
    }
}

fn parse_water_table_patch(
    table: &dyn toml_edit::TableLike,
    title: &str,
    origin: PresetOrigin<'_>,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) -> WaterTablePatch {
    let mut patch = WaterTablePatch::default();
    let scope = TableScope {
        title,
        is_map: true,
        origin,
    };
    let both_landscape =
        table.contains_key("landscape_tag") && table.contains_key("landscape_file");
    for (key, item) in table.iter() {
        let at = line(table, key);
        parse_water_entry(key, item, scope, at, &mut patch, report);
    }
    if both_landscape {
        let at = line(table, "landscape_file").or_else(|| line(table, "landscape_tag"));
        report(
            at,
            format!(
                "{title}: cannot set both `landscape_tag` and `landscape_file` in the same map table"
            ),
        );
        patch.landscape = None;
    }
    patch
}

fn parse_water_maps(
    maps: &dyn toml_edit::TableLike,
    section: &str,
    game: Game,
    origin: PresetOrigin<'_>,
    out: &mut BTreeMap<String, WaterTablePatch>,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) {
    for (tag, item) in maps.iter() {
        let at = line(maps, tag);
        let title = format!("[{section}.{tag}]");
        let Some(table) = item.as_table_like() else {
            report(at, format!("{title}: not a table, ignored"));
            continue;
        };
        if parse_fourcc_mac_roman(tag).is_err() {
            report(
                at,
                format!(
                    "{title}: mesh tag must be a 4-character non-whitespace Mac Roman FourCC, ignored"
                ),
            );
            continue;
        }
        let patch = parse_water_table_patch(table, &title, origin, line, report);
        out.entry(map_key(game, tag)).or_default().extend(&patch);
    }
}

fn parse_water_section_with_origin(
    table: &dyn toml_edit::TableLike,
    prefix: &str,
    default_game: Game,
    origin: PresetOrigin<'_>,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) -> WaterPresetLayer {
    let mut layer = WaterPresetLayer::default();
    let title = if prefix.is_empty() {
        String::new()
    } else {
        format!("[{prefix}]")
    };
    let sub = |name: &str| {
        if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}.{name}")
        }
    };
    for (key, item) in table.iter() {
        let at = line(table, key);
        match key {
            "map" => {
                let sec = sub("map");
                match item.as_table_like() {
                    Some(maps) => {
                        parse_water_maps(
                            maps,
                            &sec,
                            default_game,
                            origin,
                            &mut layer.maps,
                            line,
                            report,
                        );
                    }
                    None => report(
                        at,
                        format!("`{sec}` must be a table of [{sec}.<mesh tag>] tables, ignored"),
                    ),
                }
            }
            "tfl" => {
                let tfl_sec = sub("tfl");
                match item.as_table_like() {
                    Some(tfl) => {
                        for (tkey, titem) in tfl.iter() {
                            let tat = line(tfl, tkey);
                            match (tkey, titem.as_table_like()) {
                                ("map", Some(maps)) => {
                                    let sec = format!("{tfl_sec}.map");
                                    parse_water_maps(
                                        maps,
                                        &sec,
                                        Game::Tfl,
                                        origin,
                                        &mut layer.maps,
                                        line,
                                        report,
                                    );
                                }
                                ("map", None) => report(
                                    tat,
                                    format!(
                                        "`{tfl_sec}.map` must be a table of [{tfl_sec}.map.<mesh tag>] tables, ignored"
                                    ),
                                ),
                                _ => report(
                                    tat,
                                    format!(
                                        "unknown key `{tfl_sec}.{tkey}` (expected [{tfl_sec}.map.<mesh tag>]), ignored"
                                    ),
                                ),
                            }
                        }
                    }
                    None => report(
                        at,
                        format!(
                            "`{tfl_sec}` must be a table of [{tfl_sec}.map.<mesh tag>] tables, ignored"
                        ),
                    ),
                }
            }
            _ => {
                let scope = TableScope {
                    title: &title,
                    is_map: false,
                    origin,
                };
                parse_water_entry(key, item, scope, at, &mut layer.default, report);
            }
        }
    }
    layer
}

fn parse_projectile_patch(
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
            "color" => match parse_rgb_f32(item, key, "[1.0, 0.55, 0.15]") {
                Ok(c) => patch.color = Some(c),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            "radius" => match parse_checked_f32(
                item,
                key,
                |v, _| (0.0..=256.0).contains(&v),
                "from 0 to 256",
            ) {
                Ok(v) => patch.radius = Some(v),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            "intensity" => match parse_checked_f32(
                item,
                key,
                |v, _| (-50.0..=50.0).contains(&v),
                "from -50 to 50",
            ) {
                Ok(v) => patch.intensity = Some(v),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            "daytime_intensity" => match parse_checked_f32(
                item,
                key,
                |v, _| (-50.0..=50.0).contains(&v),
                "from -50 to 50",
            ) {
                Ok(v) => patch.daytime_intensity = Some(v),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            "flicker" => {
                match parse_checked_f32(item, key, |v, _| (0.0..=1.0).contains(&v), "from 0 to 1") {
                    Ok(v) => patch.flicker = Some(v),
                    Err(msg) => report(at, format!("{title}: {msg}")),
                }
            }
            "glow" => match item.as_str().and_then(PresetGlowMode::parse) {
                Some(g) => patch.glow = Some(g),
                None => report(
                    at,
                    format!(
                        "{title}: `glow` must be \"none\", \"fire\", \"magic\", or \"lightning\""
                    ),
                ),
            },
            "spark_style" => match item.as_str().and_then(PresetSparkStyle::parse) {
                Some(s) => patch.spark_style = Some(s),
                None => report(
                    at,
                    format!(
                        "{title}: `spark_style` must be \"none\", \"fire\", \"electric\", or \"arcane\""
                    ),
                ),
            },
            "blast_color" => match parse_rgb_f32(item, key, "[1.0, 0.55, 0.15]") {
                Ok(c) => patch.blast_color = Some(c),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            "blast_radius" => match parse_checked_f32(
                item,
                key,
                |v, _| (0.0..=256.0).contains(&v),
                "from 0 to 256",
            ) {
                Ok(v) => patch.blast_radius = Some(v),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            "blast_intensity" => match parse_checked_f32(
                item,
                key,
                |v, _| (-50.0..=50.0).contains(&v),
                "from -50 to 50",
            ) {
                Ok(v) => patch.blast_intensity = Some(v),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            "blast_lifetime" => {
                match parse_checked_f32(item, key, |v, f| v > 0.0 && f > 0.0, "above 0") {
                    Ok(v) => patch.blast_lifetime = Some(v),
                    Err(msg) => report(at, format!("{title}: {msg}")),
                }
            }
            "blast_sparks" => match item.as_bool() {
                Some(v) => patch.blast_sparks = Some(v),
                None => report(at, format!("{title}: `blast_sparks` must be a boolean")),
            },
            "blast_spark_style" => match item.as_str().and_then(PresetSparkStyle::parse) {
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
            "shockwave_radius" => match parse_checked_f32(
                item,
                key,
                |v, _| (0.0..=256.0).contains(&v),
                "from 0 to 256",
            ) {
                Ok(v) => patch.shockwave_radius = Some(v),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            "shockwave_strength" => {
                match parse_checked_f32(item, key, |v, _| v >= 0.0, "above or equal to 0") {
                    Ok(v) => patch.shockwave_strength = Some(v),
                    Err(msg) => report(at, format!("{title}: {msg}")),
                }
            }
            "blast_ambient_darkness" => {
                match parse_checked_f32(item, key, |v, _| (0.0..=1.0).contains(&v), "from 0 to 1") {
                    Ok(v) => patch.blast_ambient_darkness = Some(v),
                    Err(msg) => report(at, format!("{title}: {msg}")),
                }
            }
            "blast_ambient_color" => match parse_rgb_f32(item, key, "[1.0, 0.55, 0.15]") {
                Ok(c) => patch.blast_ambient_color = Some(c),
                Err(msg) => report(at, format!("{title}: {msg}")),
            },
            "blast_ambient_lifetime" => {
                match parse_checked_f32(item, key, |v, f| v > 0.0 && f > 0.0, "above 0") {
                    Ok(v) => patch.blast_ambient_lifetime = Some(v),
                    Err(msg) => report(at, format!("{title}: {msg}")),
                }
            }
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

fn parse_proj_tag_table(
    table: &dyn toml_edit::TableLike,
    section: &str,
    out: &mut BTreeMap<FourCC, ProjectileLightPatch>,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) {
    let section_name = section.trim_matches(['[', ']']);
    for (tag, item) in table.iter() {
        let at = line(table, tag);
        let Some(entry_tbl) = item.as_table_like() else {
            report(at, format!("`{section_name}.{tag}` must be a table"));
            continue;
        };
        let Ok(fourcc) = parse_fourcc_mac_roman(tag) else {
            report(
                at,
                format!(
                    "[{section_name}.{tag}]: tag ID must be a 4-character non-whitespace Mac Roman FourCC"
                ),
            );
            continue;
        };
        let title = format!("[{section_name}.{tag}]");
        let patch = parse_projectile_patch(entry_tbl, &title, line, report);
        out.entry(fourcc).or_default().apply(&patch);
    }
}

fn parse_proj_tfl_subtable(
    table: &dyn toml_edit::TableLike,
    prefix: &str,
    out: &mut ProjectileRuleSet,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) {
    for (key, item) in table.iter() {
        let at = line(table, key);
        match (key, item.as_table_like()) {
            ("proj", Some(tbl)) => {
                parse_proj_tag_table(
                    tbl,
                    &format!("[{prefix}.proj]"),
                    &mut out.proj,
                    line,
                    report,
                );
            }
            ("ligh", Some(tbl)) => {
                parse_proj_tag_table(
                    tbl,
                    &format!("[{prefix}.ligh]"),
                    &mut out.ligh,
                    line,
                    report,
                );
            }
            ("proj" | "ligh", None) => report(at, format!("`{prefix}.{key}` must be a table")),
            _ => report(
                at,
                format!(
                    "unknown key `{prefix}.{key}` (expected [{prefix}.proj.<tag>] or [{prefix}.ligh.<tag>])"
                ),
            ),
        }
    }
}

fn parse_projectile_game_rules_table(
    table: &dyn toml_edit::TableLike,
    prefix: &str,
    default_game: Game,
    out: &mut ProjectileGameRules,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) {
    for (key, item) in table.iter() {
        let at = line(table, key);
        match (key, item.as_table_like()) {
            ("proj", Some(tbl)) => {
                parse_proj_tag_table(
                    tbl,
                    &format!("[{prefix}.proj]"),
                    &mut out.for_game_mut(default_game).proj,
                    line,
                    report,
                );
            }
            ("ligh", Some(tbl)) => {
                parse_proj_tag_table(
                    tbl,
                    &format!("[{prefix}.ligh]"),
                    &mut out.for_game_mut(default_game).ligh,
                    line,
                    report,
                );
            }
            ("tfl", Some(tbl)) => {
                parse_proj_tfl_subtable(tbl, &format!("{prefix}.tfl"), &mut out.tfl, line, report);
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

pub fn parse_lighting_table(
    text: &str,
    source: &str,
) -> (LayeredFile<LightingLayer>, Vec<Diagnostic>) {
    parse_lighting_table_with_origin(text, source, PresetOrigin::Filesystem(None))
}

pub fn parse_lighting_table_with_origin(
    text: &str,
    source: &str,
    origin: PresetOrigin<'_>,
) -> (LayeredFile<LightingLayer>, Vec<Diagnostic>) {
    let mut diags = Vec::new();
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
            return (LayeredFile::default(), diags);
        }
    };
    let line = |table: &dyn toml_edit::TableLike, key: &str| table_key_line(table, key, text);
    let parsed =
        parse_lighting_section(doc.as_table(), "", Game::Myth2, origin, &line, &mut report);
    (parsed, diags)
}

pub fn parse_fog_table(text: &str, source: &str) -> (LayeredFile<FogLayer>, Vec<Diagnostic>) {
    parse_fog_table_with_origin(text, source, PresetOrigin::Filesystem(None))
}

pub fn parse_fog_table_with_origin(
    text: &str,
    source: &str,
    _origin: PresetOrigin<'_>,
) -> (LayeredFile<FogLayer>, Vec<Diagnostic>) {
    let mut diags = Vec::new();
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
            return (LayeredFile::default(), diags);
        }
    };
    let line = |table: &dyn toml_edit::TableLike, key: &str| table_key_line(table, key, text);
    let parsed = parse_fog_section(doc.as_table(), "", Game::Myth2, &line, &mut report);
    (parsed, diags)
}

pub fn parse_water_table(text: &str, source: &str) -> (WaterPresetLayer, Vec<Diagnostic>) {
    parse_water_table_with_origin(text, source, PresetOrigin::Filesystem(None))
}

pub fn parse_water_table_with_origin(
    text: &str,
    source: &str,
    origin: PresetOrigin<'_>,
) -> (WaterPresetLayer, Vec<Diagnostic>) {
    let mut diags = Vec::new();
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
            return (WaterPresetLayer::default(), diags);
        }
    };
    let line = |table: &dyn toml_edit::TableLike, key: &str| table_key_line(table, key, text);
    let parsed = parse_water_section_with_origin(
        doc.as_table(),
        "",
        Game::Myth2,
        origin,
        &line,
        &mut report,
    );
    (parsed, diags)
}

pub fn parse_projectile_lighting_table(
    text: &str,
    source: &str,
) -> (ParsedProjectileConfig, Vec<Diagnostic>) {
    let mut diags = Vec::new();
    let mut out = ParsedProjectileConfig::default();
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
    let line = |table: &dyn toml_edit::TableLike, key: &str| table_key_line(table, key, text);
    let root = doc.as_table();
    for (key, item) in root.iter() {
        let at = line(root, key);
        match (key, item.as_table_like()) {
            ("proj", Some(tbl)) => {
                parse_proj_tag_table(tbl, "[proj]", &mut out.base.myth2.proj, &line, &mut report);
            }
            ("ligh", Some(tbl)) => {
                parse_proj_tag_table(tbl, "[ligh]", &mut out.base.myth2.ligh, &line, &mut report);
            }
            ("tfl", Some(tbl)) => {
                parse_proj_tfl_subtable(tbl, "tfl", &mut out.base.tfl, &line, &mut report);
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
                    parse_projectile_game_rules_table(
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

pub fn parse_preset_file(text: &str, source: &str) -> (ParsedPresetFile, PresetSectionDiagnostics) {
    parse_preset_file_with_origin(text, source, PresetOrigin::Filesystem(None))
}

pub fn parse_preset_file_with_origin(
    text: &str,
    source: &str,
    origin: PresetOrigin<'_>,
) -> (ParsedPresetFile, PresetSectionDiagnostics) {
    let mut diags = PresetSectionDiagnostics::default();
    let mut out = ParsedPresetFile::default();
    let diag = |line: Option<usize>, message: String| Diagnostic {
        source: source.to_owned(),
        line,
        message,
    };

    if text.len() > MAX_PRESET_FILE_BYTES {
        diags.common.push(diag(
            None,
            format!(
                "preset file exceeds maximum size of {MAX_PRESET_FILE_BYTES} bytes ({} bytes); ignored",
                text.len()
            ),
        ));
        return (out, diags);
    }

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
    let line = |table: &dyn toml_edit::TableLike, key: &str| table_key_line(table, key, text);
    let root = doc.as_table();

    if let Some(sv_item) = root.get("schema_version") {
        let at = line(root, "schema_version");
        match sv_item.as_integer() {
            Some(v) if v >= 1 => {
                out.schema_version = Some(v);
                if v > SCHEMA_VERSION {
                    diags.common.push(diag(
                        at,
                        format!(
                            "preset `schema_version` {v} is newer than supported version {SCHEMA_VERSION}; unknown fields will be skipped"
                        ),
                    ));
                }
            }
            _ => diags.common.push(diag(
                at,
                "`schema_version` must be a positive integer".to_owned(),
            )),
        }
    }

    let mut default_game = Game::Myth2;
    let mut explicit_game = None;
    if let Some(game_item) = root.get("game") {
        let at = line(root, "game");
        match game_item.as_str().map(str::trim) {
            Some(s)
                if s.eq_ignore_ascii_case("myth2") || s.eq_ignore_ascii_case("soulblighter") =>
            {
                default_game = Game::Myth2;
                explicit_game = Some(Game::Myth2);
            }
            Some(s) if s.eq_ignore_ascii_case("tfl") => {
                default_game = Game::Tfl;
                explicit_game = Some(Game::Tfl);
            }
            _ => diags
                .common
                .push(diag(at, "`game` must be \"myth2\" or \"tfl\"".to_owned())),
        }
    }
    out.explicit_game = explicit_game;
    out.default_game = default_game;

    if let Some(item) = root.get("plugin") {
        let at = line(root, "plugin");
        match item.as_str().map(str::trim) {
            Some(s) if !s.is_empty() => {
                out.has_scope = true;
                out.plugin_names.push(s.to_owned());
            }
            _ => diags
                .common
                .push(diag(at, "`plugin` must be a non-empty string".to_owned())),
        }
    }
    if let Some(item) = root.get("plugins") {
        let at = line(root, "plugins");
        if let Some(arr) = item.as_array() {
            out.has_scope = true;
            for v in arr.iter() {
                match v.as_str().map(str::trim) {
                    Some(s) if !s.is_empty() => out.plugin_names.push(s.to_owned()),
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
    if let Some(item) = root.get("checksums") {
        let at = line(root, "checksums");
        if let Some(arr) = item.as_array() {
            out.has_scope = true;
            for v in arr.iter() {
                match v.as_str().and_then(parse_checksum_hex) {
                    Some(ck) => out.checksums.push(ck),
                    None => diags.common.push(diag(
                        at,
                        "`checksums` entries must be 32-bit hex strings (as \"0x1a2b3c4d\")"
                            .to_owned(),
                    )),
                }
            }
        } else {
            diags.common.push(diag(
                at,
                "`checksums` must be an array of 32-bit hex strings (as \"0x1a2b3c4d\")".to_owned(),
            ));
        }
    }

    let mut report_common = |at: Option<usize>, message: String| {
        diags.common.push(diag(at, message));
    };
    let mut report_lighting = |at: Option<usize>, message: String| {
        diags.lighting.push(diag(at, message));
    };
    let mut report_fog = |at: Option<usize>, message: String| {
        diags.fog.push(diag(at, message));
    };
    let mut report_water = |at: Option<usize>, message: String| {
        diags.water.push(diag(at, message));
    };
    let mut report_proj = |at: Option<usize>, message: String| {
        diags.projectile_lighting.push(diag(at, message));
    };

    let mut shorthand_lighting_maps: BTreeMap<String, LightingLayer> = BTreeMap::new();
    let mut full_lighting = LayeredFile::<LightingLayer>::default();
    let mut shorthand_proj = ProjectileGameRules::default();
    let mut full_proj = ProjectileGameRules::default();

    for (key, item) in root.iter() {
        if matches!(
            key,
            "schema_version" | "game" | "plugin" | "plugins" | "checksums"
        ) {
            continue;
        }
        let at = line(root, key);
        match (key, item.as_table_like()) {
            ("meta", Some(tbl)) => {
                parse_meta_table(tbl, &mut out.meta, &line, &mut report_common);
            }
            ("meta", None) => report_common(at, "`meta` must be a table".to_owned()),
            ("lighting", Some(tbl)) => {
                let parsed = parse_lighting_section(
                    tbl,
                    "lighting",
                    default_game,
                    origin,
                    &line,
                    &mut report_lighting,
                );
                full_lighting.default.apply(&parsed.default);
                for (k, v) in parsed.maps {
                    full_lighting.maps.entry(k).or_default().apply(&v);
                }
            }
            ("lighting", None) => report_lighting(at, "`lighting` must be a table".to_owned()),
            ("fog", Some(tbl)) => {
                let parsed = parse_fog_section(tbl, "fog", default_game, &line, &mut report_fog);
                out.fog.default.apply(&parsed.default);
                for (k, v) in parsed.maps {
                    out.fog.maps.entry(k).or_default().apply(&v);
                }
            }
            ("fog", None) => report_fog(at, "`fog` must be a table".to_owned()),
            ("water", Some(tbl)) => {
                let parsed = parse_water_section_with_origin(
                    tbl,
                    "water",
                    default_game,
                    origin,
                    &line,
                    &mut report_water,
                );
                out.water.default.extend(&parsed.default);
                for (k, v) in parsed.maps {
                    out.water.maps.entry(k).or_default().extend(&v);
                }
            }
            ("water", None) => report_water(at, "`water` must be a table".to_owned()),
            ("projectile_lighting", Some(tbl)) => {
                parse_projectile_game_rules_table(
                    tbl,
                    "projectile_lighting",
                    default_game,
                    &mut full_proj,
                    &line,
                    &mut report_proj,
                );
            }
            ("projectile_lighting", None) => {
                report_proj(at, "`projectile_lighting` must be a table".to_owned());
            }
            ("map", Some(tbl)) => {
                parse_lighting_map_tables(
                    tbl,
                    "map",
                    default_game,
                    origin,
                    &mut shorthand_lighting_maps,
                    &line,
                    &mut report_lighting,
                );
            }
            ("proj", Some(tbl)) => {
                parse_proj_tag_table(
                    tbl,
                    "[proj]",
                    &mut shorthand_proj.for_game_mut(default_game).proj,
                    &line,
                    &mut report_proj,
                );
            }
            ("ligh", Some(tbl)) => {
                parse_proj_tag_table(
                    tbl,
                    "[ligh]",
                    &mut shorthand_proj.for_game_mut(default_game).ligh,
                    &line,
                    &mut report_proj,
                );
            }
            ("tfl", Some(tbl)) => {
                let mut sinks = ShorthandTflSinks {
                    common: &mut report_common,
                    lighting: &mut report_lighting,
                    proj: &mut report_proj,
                };
                parse_shorthand_tfl_subtable(
                    tbl,
                    origin,
                    &mut shorthand_proj.tfl,
                    &mut shorthand_lighting_maps,
                    &line,
                    &mut sinks,
                );
            }
            ("map", None) => report_lighting(at, "`map` must be a table".to_owned()),
            ("proj" | "ligh", None) => report_proj(at, format!("`{key}` must be a table")),
            ("tfl", None) => report_common(at, "`tfl` must be a table".to_owned()),
            _ => report_common(
                at,
                format!(
                    "unknown key `{key}` (expected schema_version, plugin, plugins, checksums, \
                     game, [meta], [lighting], [fog], [water], [projectile_lighting], \
                     [map.<tag>], [tfl.map.<tag>], [proj.<tag>], [ligh.<tag>], \
                     [tfl.proj.<tag>] or [tfl.ligh.<tag>])"
                ),
            ),
        }
    }

    out.lighting.default = full_lighting.default;
    out.lighting.maps = shorthand_lighting_maps;
    for (key, layer) in full_lighting.maps {
        if out.lighting.maps.contains_key(&key) {
            diags.lighting.push(diag(
                None,
                format!(
                    "duplicate lighting map table `{key}` defined in both shorthand and [lighting.*]; applying [lighting.*] over shorthand"
                ),
            ));
        }
        out.lighting.maps.entry(key).or_default().apply(&layer);
    }

    out.projectile_lighting = shorthand_proj;
    merge_proj_rules_with_warnings(
        &mut out.projectile_lighting.myth2,
        &full_proj.myth2,
        "",
        &mut |msg| diags.projectile_lighting.push(diag(None, msg)),
    );
    merge_proj_rules_with_warnings(
        &mut out.projectile_lighting.tfl,
        &full_proj.tfl,
        "tfl.",
        &mut |msg| diags.projectile_lighting.push(diag(None, msg)),
    );

    (out, diags)
}

fn merge_proj_rules_with_warnings(
    target: &mut ProjectileRuleSet,
    full: &ProjectileRuleSet,
    game_prefix: &str,
    report: &mut dyn FnMut(String),
) {
    for (&tag, patch) in &full.proj {
        if target.proj.contains_key(&tag) {
            let tag_str = mandrake_common::mac_roman::decode(&tag.0);
            report(format!(
                "duplicate projectile lighting table `{game_prefix}proj.{tag_str}` defined in both shorthand and [projectile_lighting.*]; applying [projectile_lighting.*] over shorthand"
            ));
        }
        target.proj.entry(tag).or_default().apply(patch);
    }
    for (&tag, patch) in &full.ligh {
        if target.ligh.contains_key(&tag) {
            let tag_str = mandrake_common::mac_roman::decode(&tag.0);
            report(format!(
                "duplicate projectile lighting table `{game_prefix}ligh.{tag_str}` defined in both shorthand and [projectile_lighting.*]; applying [projectile_lighting.*] over shorthand"
            ));
        }
        target.ligh.entry(tag).or_default().apply(patch);
    }
}

fn parse_meta_table(
    table: &dyn toml_edit::TableLike,
    meta: &mut PresetMeta,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report: &mut dyn FnMut(Option<usize>, String),
) {
    for (key, item) in table.iter() {
        let at = line(table, key);
        match key {
            "author" | "notes" | "homepage" | "version" => match item.as_str() {
                Some(s) => {
                    let slot = match key {
                        "author" => &mut meta.author,
                        "notes" => &mut meta.notes,
                        "homepage" => &mut meta.homepage,
                        _ => &mut meta.version,
                    };
                    *slot = Some(s.to_owned());
                }
                None => report(at, format!("[meta]: `{key}` must be a string")),
            },
            _ => report(
                at,
                format!(
                    "[meta]: unknown key `{key}` (expected author, notes, homepage, or version)"
                ),
            ),
        }
    }
}

struct ShorthandTflSinks<'a> {
    common: &'a mut dyn FnMut(Option<usize>, String),
    lighting: &'a mut dyn FnMut(Option<usize>, String),
    proj: &'a mut dyn FnMut(Option<usize>, String),
}

fn parse_shorthand_tfl_subtable(
    table: &dyn toml_edit::TableLike,
    origin: PresetOrigin<'_>,
    out_rules: &mut ProjectileRuleSet,
    out_maps: &mut BTreeMap<String, LightingLayer>,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    sinks: &mut ShorthandTflSinks<'_>,
) {
    for (key, item) in table.iter() {
        let at = line(table, key);
        match (key, item.as_table_like()) {
            ("map", Some(tbl)) => {
                parse_lighting_map_tables(
                    tbl,
                    "tfl.map",
                    Game::Tfl,
                    origin,
                    out_maps,
                    line,
                    sinks.lighting,
                );
            }
            ("proj", Some(tbl)) => {
                parse_proj_tag_table(tbl, "[tfl.proj]", &mut out_rules.proj, line, sinks.proj);
            }
            ("ligh", Some(tbl)) => {
                parse_proj_tag_table(tbl, "[tfl.ligh]", &mut out_rules.ligh, line, sinks.proj);
            }
            ("map", None) => (sinks.lighting)(at, "`tfl.map` must be a table".to_owned()),
            ("proj" | "ligh", None) => (sinks.proj)(at, format!("`tfl.{key}` must be a table")),
            _ => (sinks.common)(
                at,
                format!(
                    "unknown key `tfl.{key}` (expected [tfl.map.<tag>], [tfl.proj.<tag>] or \
                     [tfl.ligh.<tag>])"
                ),
            ),
        }
    }
}
