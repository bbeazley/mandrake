use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use mandrake_common::FourCC;
use mandrake_common::desktop::{LaunchCommand, write_replacing};
use mandrake_render::AoQuality;
use mandrake_view::water::{WaterColorMode, WaterSettings};

pub const PRESET_SCHEMA_VERSION: i64 = 1;
pub const MAX_PRESET_FILE_BYTES: usize = 256 * 1024;

pub const NIGHT_BRIGHTNESS_MIN: i16 = -50;
pub const NIGHT_BRIGHTNESS_MAX: i16 = 100;
pub const NIGHT_BRIGHTNESS_STEP: i16 = 10;

pub const DEFAULT_SUN_ELEVATION: f32 = 25.0;
pub const DEFAULT_SUN_AZIMUTH: f32 = -134.3;
pub const DEFAULT_SUN_COLOR: [f32; 3] = [1.0, 0.85, 0.65];

pub const DEFAULT_AO_RADIUS: f32 = mandrake_render::DEFAULT_AO_RADIUS;
pub const DEFAULT_AO_STRENGTH: f32 = mandrake_render::DEFAULT_AO_STRENGTH;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum M2PresetFogMode {
    #[default]
    HeightFog,
    Engine,
    Off,
}

impl M2PresetFogMode {
    pub const ALL: [Self; 3] = [Self::HeightFog, Self::Engine, Self::Off];

    pub const fn label(self) -> &'static str {
        match self {
            Self::HeightFog => "Height Fog",
            Self::Engine => "Engine Depth Fog",
            Self::Off => "Off",
        }
    }

    pub const fn cli_arg(self) -> &'static str {
        match self {
            Self::HeightFog => "on",
            Self::Engine => "engine",
            Self::Off => "off",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct M2PresetState {
    pub author: String,
    pub notes: String,
    pub homepage: String,
    pub version: String,
    pub plugin: String,
    pub extra_plugins: Vec<String>,
    pub checksums: Vec<u32>,
    pub game: String,
    pub mesh_id: FourCC,
    pub loaded_path: Option<PathBuf>,
    pub dirty: bool,

    // Directional sun & shadows ([lighting.map.<mesh>])
    pub sun_enabled: bool,
    pub sun_elevation: f32,
    pub sun_azimuth: f32,
    pub sun_intensity: f32,
    pub sun_shadow_strength: f32,
    pub sun_color: [f32; 3],

    // Dynamic lighting & night ambience
    pub lighting_enabled: bool,
    pub dynamic_point_lights: bool,
    pub darkness: f32,
    pub ambient_color: [f32; 3],
    pub light_intensity: f32,
    pub night_brightness: i16,

    // Height fog ([fog.map.<mesh>])
    pub fog_mode: M2PresetFogMode,
    pub fog_opacity: f32,
    pub fog_falloff: f32,
    pub fog_base: f32,
    pub fog_use_custom_color: bool,
    pub fog_color: [f32; 3],
    pub fog_patchiness: f32,
    pub fog_patch_size: f32,
    pub fog_speed: f32,
    pub fog_coverage: f32,
    pub fog_softness: f32,

    // Enhanced water ([water.map.<mesh>])
    pub water_enabled: bool,
    pub water: WaterSettings,

    // GTAO (live viewport / Mandrake preview options)
    pub ao_quality: AoQuality,
    pub ao_radius: f32,
    pub ao_strength: f32,

    // Preserved untouched sections from an opened *.preset.toml sidecar
    pub preserved_base_doc: Option<String>,
}

impl Default for M2PresetState {
    fn default() -> Self {
        Self::new_for_map(FourCC(*b"00tm"), "Stock / Custom Plugin")
    }
}

impl M2PresetState {
    pub fn new_for_map(mesh_id: FourCC, default_plugin: &str) -> Self {
        let plugin = if default_plugin.trim().is_empty() {
            "Custom Plugin".to_owned()
        } else {
            default_plugin.trim().to_owned()
        };
        Self {
            author: "Mandrake Ballistic".to_owned(),
            notes: String::new(),
            homepage: String::new(),
            version: String::new(),
            plugin,
            extra_plugins: Vec::new(),
            checksums: Vec::new(),
            game: "myth2".to_owned(),
            mesh_id,
            loaded_path: None,
            dirty: false,

            sun_enabled: false,
            sun_elevation: DEFAULT_SUN_ELEVATION,
            sun_azimuth: DEFAULT_SUN_AZIMUTH,
            sun_intensity: 1.0,
            sun_shadow_strength: 0.65,
            sun_color: DEFAULT_SUN_COLOR,

            lighting_enabled: false,
            dynamic_point_lights: true,
            darkness: 0.65,
            ambient_color: [0.50, 0.58, 0.74],
            light_intensity: 0.65,
            night_brightness: 0,

            fog_mode: M2PresetFogMode::HeightFog,
            fog_opacity: 0.5,
            fog_falloff: 0.25,
            fog_base: 0.0,
            fog_use_custom_color: false,
            fog_color: [0.60, 0.65, 0.70],
            fog_patchiness: 0.7,
            fog_patch_size: 6.0,
            fog_speed: 0.35,
            fog_coverage: 0.5,
            fog_softness: 0.5,

            water_enabled: false,
            water: WaterSettings::default(),

            ao_quality: AoQuality::Low,
            ao_radius: DEFAULT_AO_RADIUS,
            ao_strength: DEFAULT_AO_STRENGTH,

            preserved_base_doc: None,
        }
    }

    pub fn night_preset(mesh_id: FourCC, plugin: &str) -> Self {
        let mut s = Self::new_for_map(mesh_id, plugin);
        s.lighting_enabled = true;
        s.dynamic_point_lights = true;
        s.darkness = 0.72;
        s.ambient_color = [0.36, 0.44, 0.62];
        s.light_intensity = 0.85;
        s.dirty = true;
        s
    }

    pub fn golden_hour_preset(mesh_id: FourCC, plugin: &str) -> Self {
        let mut s = Self::new_for_map(mesh_id, plugin);
        s.lighting_enabled = false;
        s.sun_enabled = true;
        s.sun_elevation = 16.0;
        s.sun_azimuth = -134.3;
        s.sun_intensity = 1.25;
        s.sun_shadow_strength = 0.75;
        s.sun_color = [1.0, 0.76, 0.48];
        s.dirty = true;
        s
    }

    pub fn effective_sun(&self) -> Option<(f32, f32, [f32; 3], f32, f32)> {
        if self.sun_enabled && (self.sun_intensity > 0.0 || self.sun_shadow_strength > 0.0) {
            Some((
                self.sun_elevation.clamp(3.0, 89.0),
                self.sun_azimuth.clamp(-360.0, 360.0),
                self.sun_color.map(|c| c.clamp(0.0, 1.0)),
                self.sun_intensity.clamp(0.0, 3.0),
                self.sun_shadow_strength.clamp(0.0, 1.0),
            ))
        } else {
            None
        }
    }

    pub fn apply_night_brightness_tint(&self) -> [f32; 3] {
        let base = [
            self.ambient_color[0].clamp(0.0, 1.0) * self.darkness.clamp(0.0, 1.0),
            self.ambient_color[1].clamp(0.0, 1.0) * self.darkness.clamp(0.0, 1.0),
            self.ambient_color[2].clamp(0.0, 1.0) * self.darkness.clamp(0.0, 1.0),
        ];
        apply_night_brightness(base, self.night_brightness)
    }

    pub fn normalized_mesh_key(&self) -> String {
        self.mesh_id.as_str().to_ascii_lowercase()
    }

    pub fn to_preset_toml(&self) -> String {
        if let Some(base_src) = &self.preserved_base_doc
            && let Some(patched) = self.patch_preserved_toml(base_src)
        {
            return patched;
        }
        self.serialize_canonical_toml()
    }

    pub fn serialize_canonical_toml(&self) -> String {
        let mut out = String::from(
            "# Mandrake preset sidecar (exported by Mandrake Ballistic)\n\
             # Compatible with `mandrake --check-preset --strict`\n\n",
        );
        self.write_root_and_meta(&mut out);
        self.write_map_sections(&mut out);
        out
    }

    fn write_root_and_meta(&self, out: &mut String) {
        let game = match self.game.trim().to_ascii_lowercase().as_str() {
            "tfl" => "tfl",
            _ => "myth2",
        };
        out.push_str(&format!("schema_version = {PRESET_SCHEMA_VERSION}\n"));
        out.push_str(&format!("game = \"{}\"\n", escape_toml_str(game)));

        let mut plugins_list = Vec::new();
        let mut seen = BTreeSet::new();
        if !self.plugin.trim().is_empty() && seen.insert(self.plugin.trim().to_owned()) {
            plugins_list.push(self.plugin.trim().to_owned());
        }
        for p in &self.extra_plugins {
            let trimmed = p.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
                plugins_list.push(trimmed.to_owned());
            }
        }
        if plugins_list.len() == 1 {
            out.push_str(&format!(
                "plugin = \"{}\"\n",
                escape_toml_str(&plugins_list[0])
            ));
        } else if plugins_list.len() > 1 {
            let elems: Vec<String> = plugins_list
                .iter()
                .map(|p| format!("\"{}\"", escape_toml_str(p)))
                .collect();
            out.push_str(&format!("plugins = [{}]\n", elems.join(", ")));
        }

        if !self.checksums.is_empty() {
            let elems: Vec<String> = self
                .checksums
                .iter()
                .map(|ck| format!("\"0x{ck:08x}\""))
                .collect();
            out.push_str(&format!("checksums = [{}]\n", elems.join(", ")));
        }

        out.push_str("\n[meta]\n");
        out.push_str(&format!(
            "author = \"{}\"\n",
            escape_toml_str(self.author.trim())
        ));
        if !self.version.trim().is_empty() {
            out.push_str(&format!(
                "version = \"{}\"\n",
                escape_toml_str(self.version.trim())
            ));
        }
        if !self.notes.trim().is_empty() {
            out.push_str(&format!(
                "notes = \"{}\"\n",
                escape_toml_str(self.notes.trim())
            ));
        }
        if !self.homepage.trim().is_empty() {
            out.push_str(&format!(
                "homepage = \"{}\"\n",
                escape_toml_str(self.homepage.trim())
            ));
        }
    }

    fn write_map_sections(&self, out: &mut String) {
        let map_key = self.normalized_mesh_key();

        if self.lighting_enabled || self.sun_enabled {
            out.push_str(&format!("\n[lighting.map.{map_key}]\n"));
            if self.lighting_enabled {
                out.push_str(&format!(
                    "darkness = {}\n",
                    fmt4(self.darkness.clamp(0.0, 1.0))
                ));
                out.push_str(&format!(
                    "ambient_color = {}\n",
                    fmt_rgb(self.ambient_color)
                ));
                out.push_str(&format!(
                    "light_intensity = {}\n",
                    fmt4(self.light_intensity.clamp(0.0, 20.0))
                ));
            }
            if self.sun_enabled {
                out.push_str(&format!(
                    "sun_elevation = {}\n",
                    fmt3(self.sun_elevation.clamp(3.0, 89.0))
                ));
                out.push_str(&format!(
                    "sun_azimuth = {}\n",
                    fmt3(self.sun_azimuth.clamp(-360.0, 360.0))
                ));
                out.push_str(&format!("sun_color = {}\n", fmt_rgb(self.sun_color)));
                out.push_str(&format!(
                    "sun_intensity = {}\n",
                    fmt3(self.sun_intensity.clamp(0.0, 3.0))
                ));
                out.push_str(&format!(
                    "sun_shadow_strength = {}\n",
                    fmt3(self.sun_shadow_strength.clamp(0.0, 1.0))
                ));
            }
        }

        if self.fog_mode == M2PresetFogMode::HeightFog {
            out.push_str(&format!("\n[fog.map.{map_key}]\n"));
            out.push_str(&format!(
                "opacity = {}\n",
                fmt4(self.fog_opacity.clamp(0.0, 0.999))
            ));
            out.push_str(&format!("falloff = {}\n", fmt4(self.fog_falloff.max(0.01))));
            out.push_str(&format!("base = {}\n", fmt4(self.fog_base)));
            if self.fog_use_custom_color {
                out.push_str(&format!("color = {}\n", fmt_rgb(self.fog_color)));
            }
            out.push_str(&format!(
                "patchiness = {}\n",
                fmt4(self.fog_patchiness.clamp(0.0, 1.0))
            ));
            out.push_str(&format!(
                "patch_size = {}\n",
                fmt3(self.fog_patch_size.max(0.1))
            ));
            out.push_str(&format!("speed = {}\n", fmt3(self.fog_speed)));
            out.push_str(&format!(
                "coverage = {}\n",
                fmt4(self.fog_coverage.clamp(0.0, 1.0))
            ));
            out.push_str(&format!(
                "softness = {}\n",
                fmt4(self.fog_softness.clamp(0.01, 1.0))
            ));
        }

        if self.water_enabled {
            out.push_str(&format!("\n[water.map.{map_key}]\n"));
            write_water_map_fields(out, &self.water);
        }
    }

    fn patch_preserved_toml(&self, base_src: &str) -> Option<String> {
        let doc = toml_edit::Document::parse(base_src.to_owned()).ok()?;
        let root = doc.as_table();
        let map_key = self.normalized_mesh_key();
        let mut strip_ranges: Vec<(usize, usize)> = Vec::new();

        for key in [
            "schema_version",
            "game",
            "plugin",
            "plugins",
            "checksums",
            "meta",
            "map",
            "proj",
            "ligh",
            "tfl",
        ] {
            if let Some((k, item)) = root.get_key_value(key) {
                collect_strip_span(base_src, k.span(), item, &mut strip_ranges);
            }
        }

        for section in ["lighting", "fog", "water"] {
            if let Some(sec_tbl) = root.get(section).and_then(|i| i.as_table_like())
                && let Some(maps_tbl) = sec_tbl.get("map").and_then(|i| i.as_table_like())
            {
                for (mk, mitem) in maps_tbl.iter() {
                    if mk.eq_ignore_ascii_case(&map_key) {
                        let k_span = maps_tbl.get_key_value(mk).and_then(|(k, _)| k.span());
                        collect_strip_span(base_src, k_span, mitem, &mut strip_ranges);
                    }
                }
            }
        }

        let remainder = remove_spans(base_src, strip_ranges);
        let mut out = String::new();
        self.write_root_and_meta(&mut out);
        let trimmed_rem = remainder.trim();
        if !trimmed_rem.is_empty() {
            out.push('\n');
            out.push_str(trimmed_rem);
            out.push('\n');
        }
        self.write_map_sections(&mut out);
        Some(out)
    }

    pub fn validate(&self) -> PresetValidationReport {
        let toml = self.to_preset_toml();
        validate_preset_toml_strict(&toml, "<studio-preview>")
    }

    pub fn save_to_path(&mut self, path: &Path) -> Result<PresetValidationReport> {
        let toml = self.to_preset_toml();
        let report = validate_preset_toml_strict(&toml, &path.display().to_string());
        write_replacing(path, toml.as_bytes())
            .with_context(|| format!("Failed writing preset {}", path.display()))?;
        self.loaded_path = Some(path.to_path_buf());
        self.dirty = false;
        Ok(report)
    }

    pub fn load_from_path(
        path: &Path,
        focus_mesh: Option<FourCC>,
    ) -> Result<(Self, PresetValidationReport)> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("Failed reading preset {}", path.display()))?;
        let source = path.display().to_string();
        let (mut state, report) = Self::from_preset_toml(&text, &source, focus_mesh)?;
        state.loaded_path = Some(path.to_path_buf());
        state.dirty = false;
        Ok((state, report))
    }

    pub fn from_preset_toml(
        text: &str,
        source: &str,
        focus_mesh: Option<FourCC>,
    ) -> Result<(Self, PresetValidationReport)> {
        let report = validate_preset_toml_strict(text, source);
        let doc = toml_edit::Document::parse(text.to_owned())
            .map_err(|e| anyhow::anyhow!("Preset TOML syntax error: {}", e.message()))?;
        let root = doc.as_table();

        let target_mesh =
            focus_mesh.unwrap_or_else(|| first_map_tag_in_doc(root).unwrap_or(FourCC(*b"00tm")));
        let map_key = target_mesh.as_str().to_ascii_lowercase();

        let mut state = Self::new_for_map(target_mesh, "");
        state.plugin.clear();
        if let Some(g) = root.get("game").and_then(|i| i.as_str()) {
            state.game = g.trim().to_ascii_lowercase();
        }
        if let Some(p) = root.get("plugin").and_then(|i| i.as_str()) {
            state.plugin = p.trim().to_owned();
        }
        if let Some(arr) = root.get("plugins").and_then(|i| i.as_array()) {
            let names: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_owned()))
                .filter(|s| !s.is_empty())
                .collect();
            if let Some((first, rest)) = names.split_first() {
                if state.plugin.is_empty() {
                    state.plugin = first.clone();
                    state.extra_plugins = rest.to_vec();
                } else {
                    state.extra_plugins = names;
                }
            }
        }
        if state.plugin.is_empty() {
            state.plugin = "Custom Plugin".to_owned();
        }
        if let Some(arr) = root.get("checksums").and_then(|i| i.as_array()) {
            for v in arr.iter() {
                if let Some(ck) = v.as_str().and_then(parse_hex_checksum) {
                    state.checksums.push(ck);
                }
            }
        }
        if let Some(meta) = root.get("meta").and_then(|i| i.as_table_like()) {
            if let Some(v) = meta.get("author").and_then(|i| i.as_str()) {
                state.author = v.to_owned();
            }
            if let Some(v) = meta.get("version").and_then(|i| i.as_str()) {
                state.version = v.to_owned();
            }
            if let Some(v) = meta.get("notes").and_then(|i| i.as_str()) {
                state.notes = v.to_owned();
            }
            if let Some(v) = meta.get("homepage").and_then(|i| i.as_str()) {
                state.homepage = v.to_owned();
            }
        }

        // Load lighting ([lighting.default], [lighting.map.<id>], fallback shorthand [map.<id>])
        let mut applied_lighting = false;
        let mut has_ambient = false;
        let mut apply_lighting_tbl = |tbl: &dyn toml_edit::TableLike| {
            applied_lighting = true;
            if let Some(v) = tbl.get("darkness").and_then(toml_number) {
                state.darkness = (v as f32).clamp(0.0, 1.0);
                has_ambient = true;
            }
            if let Some(c) = tbl.get("ambient_color").and_then(toml_rgb) {
                state.ambient_color = c;
                has_ambient = true;
            }
            if let Some(v) = tbl.get("light_intensity").and_then(toml_number) {
                state.light_intensity = (v as f32).clamp(0.0, 20.0);
            }
            if let Some(v) = tbl.get("sun_elevation").and_then(toml_number) {
                state.sun_elevation = (v as f32).clamp(3.0, 89.0);
            }
            if let Some(v) = tbl.get("sun_azimuth").and_then(toml_number) {
                state.sun_azimuth = (v as f32).clamp(-360.0, 360.0);
            }
            if let Some(c) = tbl.get("sun_color").and_then(toml_rgb) {
                state.sun_color = c;
            }
            if let Some(v) = tbl.get("sun_intensity").and_then(toml_number) {
                state.sun_intensity = (v as f32).clamp(0.0, 3.0);
                if state.sun_intensity > 0.0 {
                    state.sun_enabled = true;
                }
            }
            if let Some(v) = tbl.get("sun_shadow_strength").and_then(toml_number) {
                state.sun_shadow_strength = (v as f32).clamp(0.0, 1.0);
                if state.sun_shadow_strength > 0.0 {
                    state.sun_enabled = true;
                }
            }
        };
        if let Some(lighting) = root.get("lighting").and_then(|i| i.as_table_like()) {
            if let Some(def) = lighting.get("default").and_then(|i| i.as_table_like()) {
                apply_lighting_tbl(def);
            }
            if let Some(tbl) = lookup_map_case_insensitive(lighting.get("map"), &map_key) {
                apply_lighting_tbl(tbl);
            }
        }
        if let Some(tbl) = lookup_map_case_insensitive(root.get("map"), &map_key) {
            apply_lighting_tbl(tbl);
        }
        if applied_lighting && has_ambient && state.darkness > 0.0 {
            state.lighting_enabled = true;
        }

        // Load fog ([fog.default], [fog.map.<id>])
        let mut apply_fog_tbl = |tbl: &dyn toml_edit::TableLike| {
            state.fog_mode = M2PresetFogMode::HeightFog;
            if let Some(v) = tbl.get("opacity").and_then(toml_number) {
                state.fog_opacity = (v as f32).clamp(0.0, 0.999);
            }
            if let Some(v) = tbl.get("falloff").and_then(toml_number) {
                state.fog_falloff = (v as f32).max(0.01);
            }
            if let Some(v) = tbl.get("base").and_then(toml_number) {
                state.fog_base = v as f32;
            }
            if let Some(c) = tbl.get("color").and_then(toml_rgb) {
                state.fog_use_custom_color = true;
                state.fog_color = c;
            }
            if let Some(v) = tbl.get("patchiness").and_then(toml_number) {
                state.fog_patchiness = (v as f32).clamp(0.0, 1.0);
            }
            if let Some(v) = tbl.get("patch_size").and_then(toml_number) {
                state.fog_patch_size = (v as f32).max(0.1);
            }
            if let Some(v) = tbl.get("speed").and_then(toml_number) {
                state.fog_speed = v as f32;
            }
            if let Some(v) = tbl.get("coverage").and_then(toml_number) {
                state.fog_coverage = (v as f32).clamp(0.0, 1.0);
            }
            if let Some(v) = tbl.get("softness").and_then(toml_number) {
                state.fog_softness = (v as f32).clamp(0.01, 1.0);
            }
        };
        if let Some(fog) = root.get("fog").and_then(|i| i.as_table_like()) {
            if let Some(def) = fog.get("default").and_then(|i| i.as_table_like()) {
                apply_fog_tbl(def);
            }
            if let Some(tbl) = lookup_map_case_insensitive(fog.get("map"), &map_key) {
                apply_fog_tbl(tbl);
            }
        }

        // Load water ([water], [water.map.<id>])
        if let Some(water) = root.get("water").and_then(|i| i.as_table_like()) {
            let mut has_water_map = false;
            apply_water_table_into(&mut state.water, water);
            if let Some(map_tbl) = lookup_map_case_insensitive(water.get("map"), &map_key) {
                apply_water_table_into(&mut state.water, map_tbl);
                has_water_map = true;
            }
            if has_water_map {
                state.water_enabled = true;
            }
        }

        state.preserved_base_doc = Some(text.to_owned());
        Ok((state, report))
    }
}

pub fn apply_night_brightness(base_ambient_tint: [f32; 3], pct: i16) -> [f32; 3] {
    let pct = pct.clamp(NIGHT_BRIGHTNESS_MIN, NIGHT_BRIGHTNESS_MAX);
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

pub fn build_m2_play_command(
    binary: &Path,
    myth2_dir: &Path,
    mesh_id: FourCC,
    plugins: &[String],
    preset: &M2PresetState,
) -> LaunchCommand {
    let archive = myth2_dir.join("tags").join("small install");
    let mut args = vec![
        OsString::from("--archive"),
        archive.into_os_string(),
        OsString::from("--play"),
        OsString::from(mesh_id.as_str()),
    ];
    for plugin in plugins {
        if !plugin.trim().is_empty() {
            args.push(OsString::from("--plugin"));
            args.push(OsString::from(plugin));
        }
    }
    args.push(OsString::from("--fog"));
    args.push(OsString::from(preset.fog_mode.cli_arg()));
    if preset.fog_mode == M2PresetFogMode::HeightFog {
        args.push(OsString::from("--fog-opacity"));
        args.push(OsString::from(format!(
            "{:.4}",
            preset.fog_opacity.clamp(0.0, 0.999)
        )));
        args.push(OsString::from("--fog-falloff"));
        args.push(OsString::from(format!(
            "{:.4}",
            preset.fog_falloff.max(0.01)
        )));
        args.push(OsString::from("--fog-base"));
        args.push(OsString::from(format!("{:.3}", preset.fog_base)));
        args.push(OsString::from("--fog-patchiness"));
        args.push(OsString::from(format!(
            "{:.4}",
            preset.fog_patchiness.clamp(0.0, 1.0)
        )));
        args.push(OsString::from("--fog-patch-size"));
        args.push(OsString::from(format!(
            "{:.3}",
            preset.fog_patch_size.max(0.1)
        )));
        args.push(OsString::from("--fog-speed"));
        args.push(OsString::from(format!("{:.3}", preset.fog_speed)));
        args.push(OsString::from("--fog-coverage"));
        args.push(OsString::from(format!(
            "{:.4}",
            preset.fog_coverage.clamp(0.0, 1.0)
        )));
        args.push(OsString::from("--fog-softness"));
        args.push(OsString::from(format!(
            "{:.4}",
            preset.fog_softness.clamp(0.01, 1.0)
        )));
        if preset.fog_use_custom_color {
            args.push(OsString::from("--fog-color"));
            args.push(OsString::from(format!(
                "{:.4},{:.4},{:.4}",
                preset.fog_color[0], preset.fog_color[1], preset.fog_color[2]
            )));
        }
    }
    args.push(OsString::from("--lighting"));
    args.push(OsString::from(
        if preset.lighting_enabled || preset.dynamic_point_lights {
            "on"
        } else {
            "off"
        },
    ));
    if preset.lighting_enabled {
        args.push(OsString::from("--lighting-darkness"));
        args.push(OsString::from(format!(
            "{:.4}",
            preset.darkness.clamp(0.0, 1.0)
        )));
        args.push(OsString::from("--lighting-ambient-color"));
        args.push(OsString::from(format!(
            "{:.4},{:.4},{:.4}",
            preset.ambient_color[0], preset.ambient_color[1], preset.ambient_color[2]
        )));
        args.push(OsString::from("--lighting-light-intensity"));
        args.push(OsString::from(format!(
            "{:.4}",
            preset.light_intensity.clamp(0.0, 20.0)
        )));
        args.push(OsString::from("--night-brightness"));
        args.push(OsString::from(
            preset
                .night_brightness
                .clamp(NIGHT_BRIGHTNESS_MIN, NIGHT_BRIGHTNESS_MAX)
                .to_string(),
        ));
    }
    args.push(OsString::from("--water"));
    args.push(OsString::from(if preset.water_enabled {
        "enhanced"
    } else {
        "off"
    }));
    args.push(OsString::from("--ao"));
    args.push(OsString::from(preset.ao_quality.as_str()));
    LaunchCommand {
        program: binary.to_path_buf(),
        args,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetSeverity {
    Error,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetDiagnostic {
    pub severity: PresetSeverity,
    pub line: Option<usize>,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PresetValidationReport {
    pub diagnostics: Vec<PresetDiagnostic>,
}

impl PresetValidationReport {
    pub fn error_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == PresetSeverity::Error)
            .count()
    }

    pub fn warning_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == PresetSeverity::Warning)
            .count()
    }

    pub fn is_valid_strict(&self) -> bool {
        self.error_count() == 0 && self.warning_count() == 0
    }
}

pub fn validate_preset_toml_strict(text: &str, _source: &str) -> PresetValidationReport {
    let mut diagnostics = Vec::new();
    let push_err = |out: &mut Vec<PresetDiagnostic>, line: Option<usize>, message: String| {
        out.push(PresetDiagnostic {
            severity: PresetSeverity::Error,
            line,
            message,
        });
    };
    let push_warn = |out: &mut Vec<PresetDiagnostic>, line: Option<usize>, message: String| {
        out.push(PresetDiagnostic {
            severity: PresetSeverity::Warning,
            line,
            message,
        });
    };

    if text.len() > MAX_PRESET_FILE_BYTES {
        push_err(
            &mut diagnostics,
            None,
            format!(
                "preset exceeds maximum size of {MAX_PRESET_FILE_BYTES} bytes ({} bytes)",
                text.len()
            ),
        );
        return PresetValidationReport { diagnostics };
    }

    let doc = match toml_edit::Document::parse(text.to_owned()) {
        Ok(d) => d,
        Err(e) => {
            let line = e.span().map(|r| line_of(text, r.start));
            push_err(
                &mut diagnostics,
                line,
                format!("TOML syntax error: {}", e.message().trim()),
            );
            return PresetValidationReport { diagnostics };
        }
    };

    let root = doc.as_table();
    let key_line = |tbl: &dyn toml_edit::TableLike, key: &str| {
        tbl.get_key_value(key)
            .and_then(|(k, _)| k.span())
            .map(|r| line_of(text, r.start))
    };

    match root.get("schema_version") {
        None => push_err(
            &mut diagnostics,
            None,
            format!("missing required `schema_version = {PRESET_SCHEMA_VERSION}`"),
        ),
        Some(item) => match item.as_integer() {
            Some(v) if v == PRESET_SCHEMA_VERSION => {}
            Some(other) => push_err(
                &mut diagnostics,
                key_line(root, "schema_version"),
                format!(
                    "strict mode requires `schema_version = {PRESET_SCHEMA_VERSION}` (got {other})"
                ),
            ),
            None => push_err(
                &mut diagnostics,
                key_line(root, "schema_version"),
                "`schema_version` must be a positive integer".to_owned(),
            ),
        },
    }

    if let Some(game_item) = root.get("game") {
        match game_item.as_str() {
            Some("myth2") | Some("tfl") => {}
            Some(_) => push_err(
                &mut diagnostics,
                key_line(root, "game"),
                "strict mode requires `game` to be lowercase \"myth2\" or \"tfl\"".to_owned(),
            ),
            None => push_err(
                &mut diagnostics,
                key_line(root, "game"),
                "`game` must be \"myth2\" or \"tfl\"".to_owned(),
            ),
        }
    }

    let mut has_scope_target = false;
    if let Some(item) = root.get("plugin") {
        match item.as_str().map(str::trim) {
            Some(s) if !s.is_empty() => has_scope_target = true,
            _ => push_err(
                &mut diagnostics,
                key_line(root, "plugin"),
                "`plugin` must be a non-empty string".to_owned(),
            ),
        }
    }
    if let Some(item) = root.get("plugins") {
        match item.as_array() {
            Some(arr) if arr.is_empty() => push_err(
                &mut diagnostics,
                key_line(root, "plugins"),
                "strict mode requires `plugins` to be a non-empty array when present".to_owned(),
            ),
            Some(arr) => {
                for v in arr.iter() {
                    if v.as_str().map(str::trim).is_some_and(|s| !s.is_empty()) {
                        has_scope_target = true;
                    } else {
                        push_err(
                            &mut diagnostics,
                            key_line(root, "plugins"),
                            "`plugins` entries must be non-empty strings".to_owned(),
                        );
                    }
                }
            }
            None => push_err(
                &mut diagnostics,
                key_line(root, "plugins"),
                "`plugins` must be an array of strings".to_owned(),
            ),
        }
    }
    if let Some(item) = root.get("checksums") {
        let at = key_line(root, "checksums");
        match item.as_array() {
            Some(arr) if arr.is_empty() => push_err(
                &mut diagnostics,
                at,
                "strict mode requires `checksums` to be a non-empty array when present".to_owned(),
            ),
            Some(arr) => {
                for v in arr.iter() {
                    match v.as_str() {
                        Some(s)
                            if s.strip_prefix("0x").is_some_and(|hex| {
                                hex.len() == 8 && hex.bytes().all(|b| b.is_ascii_hexdigit())
                            }) =>
                        {
                            has_scope_target = true;
                        }
                        _ => push_err(
                            &mut diagnostics,
                            at,
                            "strict mode requires `checksums` entries to be \"0x\" + 8 hex digits"
                                .to_owned(),
                        ),
                    }
                }
            }
            None => push_err(
                &mut diagnostics,
                at,
                "`checksums` must be an array of 32-bit hex strings".to_owned(),
            ),
        }
    }
    if !has_scope_target {
        push_err(
            &mut diagnostics,
            None,
            "strict mode requires at least one valid `plugin`, `plugins`, or `checksums` target"
                .to_owned(),
        );
    }

    match root.get("meta") {
        None => push_err(
            &mut diagnostics,
            None,
            "missing required `[meta]` table with non-empty `author`".to_owned(),
        ),
        Some(item) => match item.as_table_like() {
            None => push_err(
                &mut diagnostics,
                key_line(root, "meta"),
                "`meta` must be a table".to_owned(),
            ),
            Some(meta) => {
                match meta.get("author") {
                    None => push_err(
                        &mut diagnostics,
                        key_line(root, "meta"),
                        "[meta]: missing required non-empty `author`".to_owned(),
                    ),
                    Some(author_item) => match author_item.as_str() {
                        Some(s) if !s.trim().is_empty() => {}
                        _ => push_err(
                            &mut diagnostics,
                            key_line(meta, "author"),
                            "[meta]: `author` must be a non-empty string".to_owned(),
                        ),
                    },
                }
                for (k, v) in meta.iter() {
                    if !matches!(k, "author" | "notes" | "homepage" | "version") {
                        push_warn(
                            &mut diagnostics,
                            key_line(meta, k),
                            format!("[meta]: unknown key `{k}`"),
                        );
                    } else if v.as_str().is_none() {
                        push_err(
                            &mut diagnostics,
                            key_line(meta, k),
                            format!("[meta]: `{k}` must be a string"),
                        );
                    }
                }
            }
        },
    }

    for shorthand in ["map", "proj", "ligh", "tfl"] {
        if root.contains_key(shorthand) {
            push_err(
                &mut diagnostics,
                key_line(root, shorthand),
                format!(
                    "legacy shorthand table `[{shorthand}]` is not allowed in strict mode; use `[lighting.*]` or `[projectile_lighting.*]`"
                ),
            );
        }
    }

    for (key, item) in root.iter() {
        let at = key_line(root, key);
        match key {
            "schema_version" | "game" | "plugin" | "plugins" | "checksums" | "meta" | "map"
            | "proj" | "ligh" | "tfl" => {}
            "lighting" => validate_lighting_section(item, at, text, &mut diagnostics),
            "fog" => validate_fog_section(item, at, text, &mut diagnostics),
            "water" => validate_water_section(item, at, text, &mut diagnostics),
            "projectile_lighting" => {
                if item.as_table_like().is_none() {
                    push_err(
                        &mut diagnostics,
                        at,
                        "`projectile_lighting` must be a table".to_owned(),
                    );
                }
            }
            other => push_warn(&mut diagnostics, at, format!("unknown key `{other}`")),
        }
    }

    diagnostics.sort_by_key(|d| d.line.unwrap_or(0));
    PresetValidationReport { diagnostics }
}

fn validate_lighting_section(
    item: &toml_edit::Item,
    at: Option<usize>,
    text: &str,
    out: &mut Vec<PresetDiagnostic>,
) {
    let Some(tbl) = item.as_table_like() else {
        out.push(PresetDiagnostic {
            severity: PresetSeverity::Error,
            line: at,
            message: "`lighting` must be a table".to_owned(),
        });
        return;
    };
    for (k, v) in tbl.iter() {
        let kat = table_line(tbl, k, text);
        match k {
            "default" => {
                if let Some(sub) = v.as_table_like() {
                    validate_lighting_fields(sub, "[lighting.default]", text, out);
                } else {
                    out.push(PresetDiagnostic {
                        severity: PresetSeverity::Error,
                        line: kat,
                        message: "`lighting.default` must be a table".to_owned(),
                    });
                }
            }
            "map" => validate_map_collection(v, "lighting.map", text, out, |sub, title, out| {
                validate_lighting_fields(sub, title, text, out);
            }),
            "tfl" => {
                if let Some(tfl) = v.as_table_like()
                    && let Some(maps) = tfl.get("map")
                {
                    validate_map_collection(
                        maps,
                        "lighting.tfl.map",
                        text,
                        out,
                        |sub, title, out| {
                            validate_lighting_fields(sub, title, text, out);
                        },
                    );
                }
            }
            _ => validate_single_lighting_field(k, v, "[lighting]", kat, out),
        }
    }
}

fn validate_lighting_fields(
    tbl: &dyn toml_edit::TableLike,
    title: &str,
    text: &str,
    out: &mut Vec<PresetDiagnostic>,
) {
    for (k, v) in tbl.iter() {
        validate_single_lighting_field(k, v, title, table_line(tbl, k, text), out);
    }
}

fn validate_single_lighting_field(
    k: &str,
    v: &toml_edit::Item,
    title: &str,
    at: Option<usize>,
    out: &mut Vec<PresetDiagnostic>,
) {
    let err = match k {
        "darkness" => check_number_range(v, 0.0, 1.0, k, "from 0 to 1"),
        "light_intensity" => check_number_range(v, 0.0, 20.0, k, "from 0 to 20"),
        "sun_elevation" => check_number_range(v, 3.0, 89.0, k, "from 3 to 89"),
        "sun_azimuth" => check_number_range(v, -360.0, 360.0, k, "from -360 to 360"),
        "sun_intensity" => check_number_range(v, 0.0, 3.0, k, "from 0 to 3"),
        "sun_shadow_strength" => check_number_range(v, 0.0, 1.0, k, "from 0 to 1"),
        "ambient_color" | "sun_color" => {
            if toml_rgb(v).is_some() {
                None
            } else {
                Some(format!("`{k}` must be [r, g, b] in 0..=1"))
            }
        }
        other => {
            out.push(PresetDiagnostic {
                severity: PresetSeverity::Warning,
                line: at,
                message: format!("{title}: unknown key `{other}`"),
            });
            None
        }
    };
    if let Some(msg) = err {
        out.push(PresetDiagnostic {
            severity: PresetSeverity::Error,
            line: at,
            message: format!("{title}: {msg}"),
        });
    }
}

fn validate_fog_section(
    item: &toml_edit::Item,
    at: Option<usize>,
    text: &str,
    out: &mut Vec<PresetDiagnostic>,
) {
    let Some(tbl) = item.as_table_like() else {
        out.push(PresetDiagnostic {
            severity: PresetSeverity::Error,
            line: at,
            message: "`fog` must be a table".to_owned(),
        });
        return;
    };
    for (k, v) in tbl.iter() {
        let kat = table_line(tbl, k, text);
        match k {
            "default" => {
                if let Some(sub) = v.as_table_like() {
                    validate_fog_fields(sub, "[fog.default]", false, text, out);
                } else {
                    out.push(PresetDiagnostic {
                        severity: PresetSeverity::Error,
                        line: kat,
                        message: "`fog.default` must be a table".to_owned(),
                    });
                }
            }
            "map" => validate_map_collection(v, "fog.map", text, out, |sub, title, out| {
                validate_fog_fields(sub, title, true, text, out);
            }),
            "tfl" => {
                if let Some(tfl) = v.as_table_like()
                    && let Some(maps) = tfl.get("map")
                {
                    validate_map_collection(maps, "fog.tfl.map", text, out, |sub, title, out| {
                        validate_fog_fields(sub, title, true, text, out);
                    });
                }
            }
            _ => validate_single_fog_field(k, v, "[fog]", false, kat, out),
        }
    }
}

fn validate_fog_fields(
    tbl: &dyn toml_edit::TableLike,
    title: &str,
    is_map: bool,
    text: &str,
    out: &mut Vec<PresetDiagnostic>,
) {
    for (k, v) in tbl.iter() {
        validate_single_fog_field(k, v, title, is_map, table_line(tbl, k, text), out);
    }
}

fn validate_single_fog_field(
    k: &str,
    v: &toml_edit::Item,
    title: &str,
    is_map: bool,
    at: Option<usize>,
    out: &mut Vec<PresetDiagnostic>,
) {
    let err = match k {
        "opacity" => match toml_number(v) {
            Some(n) if n.is_finite() && (0.0..1.0).contains(&n) => None,
            _ => Some("`opacity` must be in 0..1 (strictly less than 1)".to_owned()),
        },
        "falloff" | "patch_size" => match toml_number(v) {
            Some(n) if n.is_finite() && n > 0.0 => None,
            _ => Some(format!("`{k}` must be > 0")),
        },
        "base" | "speed" => match toml_number(v) {
            Some(n) if n.is_finite() => None,
            _ => Some(format!("`{k}` must be a finite number")),
        },
        "patchiness" | "coverage" => check_number_range(v, 0.0, 1.0, k, "from 0 to 1"),
        "softness" => match toml_number(v) {
            Some(n) if n.is_finite() && n > 0.0 && n <= 1.0 => None,
            _ => Some("`softness` must be > 0 and <= 1".to_owned()),
        },
        "color" if !is_map => {
            Some("`color` is only allowed in a [map.<mesh tag>] table".to_owned())
        }
        "color" => {
            if toml_rgb(v).is_some() {
                None
            } else {
                Some("`color` must be [r, g, b] in 0..=1".to_owned())
            }
        }
        other => {
            out.push(PresetDiagnostic {
                severity: PresetSeverity::Warning,
                line: at,
                message: format!("{title}: unknown key `{other}`"),
            });
            None
        }
    };
    if let Some(msg) = err {
        out.push(PresetDiagnostic {
            severity: PresetSeverity::Error,
            line: at,
            message: format!("{title}: {msg}"),
        });
    }
}

fn validate_water_section(
    item: &toml_edit::Item,
    at: Option<usize>,
    text: &str,
    out: &mut Vec<PresetDiagnostic>,
) {
    let Some(tbl) = item.as_table_like() else {
        out.push(PresetDiagnostic {
            severity: PresetSeverity::Error,
            line: at,
            message: "`water` must be a table".to_owned(),
        });
        return;
    };
    for (k, v) in tbl.iter() {
        let kat = table_line(tbl, k, text);
        match k {
            "map" => validate_map_collection(v, "water.map", text, out, |sub, title, out| {
                for (fk, fv) in sub.iter() {
                    validate_water_key(fk, fv, title, table_line(sub, fk, text), out);
                }
            }),
            "tfl" => {
                if let Some(tfl) = v.as_table_like()
                    && let Some(maps) = tfl.get("map")
                {
                    validate_map_collection(maps, "water.tfl.map", text, out, |sub, title, out| {
                        for (fk, fv) in sub.iter() {
                            validate_water_key(fk, fv, title, table_line(sub, fk, text), out);
                        }
                    });
                }
            }
            _ => validate_water_key(k, v, "[water]", kat, out),
        }
    }
}

fn validate_water_key(
    k: &str,
    v: &toml_edit::Item,
    title: &str,
    at: Option<usize>,
    out: &mut Vec<PresetDiagnostic>,
) {
    let ok = match k {
        "color_mode" => matches!(v.as_str(), Some("color") | Some("map")),
        "light_fallback" => {
            v.as_str() == Some("off")
                || v.as_array().is_some_and(|a| {
                    a.len() == 2
                        && a.iter().all(|e| {
                            e.as_float()
                                .or_else(|| e.as_integer().map(|i| i as f64))
                                .is_some()
                        })
                })
        }
        "physical" | "scatter_tint" | "refraction" | "ripples" | "wet_sand" | "wind_ripples"
        | "gusts" | "shelter" | "river_bed" => v.as_bool().is_some(),
        "water_color" => toml_rgb(v).is_some(),
        "pure_absorption" | "dissolved_absorption" | "absorption" => {
            toml_triple(v).is_some_and(|arr| arr.iter().all(|c| *c >= 0.0))
        }
        "light_direction" => toml_triple(v).is_some(),
        k if is_known_water_float_key(k) => toml_number(v).is_some(),
        other => {
            out.push(PresetDiagnostic {
                severity: PresetSeverity::Warning,
                line: at,
                message: format!("{title}: unknown key `{other}`"),
            });
            return;
        }
    };
    if !ok {
        out.push(PresetDiagnostic {
            severity: PresetSeverity::Error,
            line: at,
            message: format!("{title}: bad value for `{k}`"),
        });
    }
}

fn validate_map_collection<F>(
    item: &toml_edit::Item,
    section: &str,
    text: &str,
    out: &mut Vec<PresetDiagnostic>,
    mut check: F,
) where
    F: FnMut(&dyn toml_edit::TableLike, &str, &mut Vec<PresetDiagnostic>),
{
    let Some(maps) = item.as_table_like() else {
        out.push(PresetDiagnostic {
            severity: PresetSeverity::Error,
            line: None,
            message: format!("`{section}` must be a table"),
        });
        return;
    };
    for (tag, sub_item) in maps.iter() {
        let at = table_line(maps, tag, text);
        let Some(sub) = sub_item.as_table_like() else {
            out.push(PresetDiagnostic {
                severity: PresetSeverity::Error,
                line: at,
                message: format!("`{section}.{tag}` must be a table"),
            });
            continue;
        };
        if tag.len() != 4 || !tag.is_ascii() {
            out.push(PresetDiagnostic {
                severity: PresetSeverity::Error,
                line: at,
                message: format!("[{section}.{tag}]: mesh tag must be 4 ASCII characters"),
            });
            continue;
        }
        check(sub, &format!("[{section}.{tag}]"), out);
    }
}

fn write_water_map_fields(out: &mut String, w: &WaterSettings) {
    let d = WaterSettings::default();
    out.push_str(&format!("physical = {}\n", w.physical));
    let color_mode = match w.color_mode {
        WaterColorMode::Map => "map",
        WaterColorMode::Color => "color",
    };
    out.push_str(&format!("color_mode = \"{color_mode}\"\n"));
    if w.color_mode == WaterColorMode::Color || (w.water_color != d.water_color) {
        out.push_str(&format!("water_color = {}\n", fmt_rgb(w.water_color)));
    }
    if (w.color_scale - d.color_scale).abs() > 1e-4 {
        out.push_str(&format!("color_scale = {}\n", fmt3(w.color_scale)));
    }
    if (w.color_radius - d.color_radius).abs() > 1e-4 {
        out.push_str(&format!("color_radius = {}\n", fmt3(w.color_radius)));
    }
    if w.physical {
        if w.pure_absorption != d.pure_absorption {
            out.push_str(&format!(
                "pure_absorption = {}\n",
                fmt_float3(w.pure_absorption)
            ));
        }
        if w.dissolved_absorption != d.dissolved_absorption {
            out.push_str(&format!(
                "dissolved_absorption = {}\n",
                fmt_float3(w.dissolved_absorption)
            ));
        }
        out.push_str(&format!("turbidity = {}\n", fmt3(w.turbidity.max(0.0))));
        if (w.turbidity_absorption - d.turbidity_absorption).abs() > 1e-4 {
            out.push_str(&format!(
                "turbidity_absorption = {}\n",
                fmt3(w.turbidity_absorption.max(0.0))
            ));
        }
        out.push_str(&format!(
            "backscatter_ratio = {}\n",
            fmt4(w.backscatter_ratio.clamp(0.0, 0.25))
        ));
        out.push_str(&format!("scatter_tint = {}\n", w.scatter_tint));
    } else {
        out.push_str(&format!("absorption = {}\n", fmt_float3(w.absorption)));
        out.push_str(&format!(
            "shallow_tint = {}\n",
            fmt3(w.shallow_tint.clamp(0.0, 1.0))
        ));
        out.push_str(&format!(
            "deep_max = {}\n",
            fmt3(w.deep_max.clamp(0.0, 1.0))
        ));
        out.push_str(&format!(
            "surface_opacity = {}\n",
            fmt3(w.surface_opacity.clamp(0.0, 1.0))
        ));
        out.push_str(&format!(
            "reflection_min = {}\n",
            fmt3(w.reflection_min.clamp(0.0, 1.0))
        ));
        out.push_str(&format!(
            "fresnel_power = {}\n",
            fmt3(w.fresnel_power.max(0.1))
        ));
    }
    out.push_str(&format!("refraction = {}\n", w.refraction));
    out.push_str(&format!(
        "refraction_strength = {}\n",
        fmt3(w.refraction_strength.max(0.0))
    ));
    out.push_str(&format!("ripples = {}\n", w.ripples));
    out.push_str(&format!(
        "ripple_strength = {}\n",
        fmt3(w.ripple_strength.max(0.0))
    ));
    out.push_str(&format!("wind_ripples = {}\n", w.wind_ripples));
    out.push_str(&format!("gusts = {}\n", w.gusts));
    if w.gusts {
        out.push_str(&format!(
            "gust_strength = {}\n",
            fmt3(w.gust_strength.clamp(0.0, 1.5))
        ));
    }
    out.push_str(&format!(
        "reflection_strength = {}\n",
        fmt3(w.reflection_strength.max(0.0))
    ));
    out.push_str(&format!("specular = {}\n", fmt3(w.specular.max(0.0))));
    out.push_str(&format!("shininess = {}\n", fmt3(w.shininess.max(1.0))));
    out.push_str(&format!(
        "glint_sparkle = {}\n",
        fmt3(w.glint_sparkle.max(0.0))
    ));
    out.push_str(&format!("shore_swash = {}\n", fmt3(w.shore_swash.max(0.0))));
    out.push_str(&format!("wet_sand = {}\n", w.wet_sand));
    if w.wet_sand {
        out.push_str(&format!(
            "wet_darken = {}\n",
            fmt3(w.wet_darken.clamp(0.0, 1.0))
        ));
    }
    if (w.swell - d.swell).abs() > 1e-4 {
        out.push_str(&format!("swell = {}\n", fmt3(w.swell.clamp(0.0, 2.0))));
    }
}

fn item_max_span_end(item: &toml_edit::Item) -> Option<usize> {
    let mut best = item.span().map(|s| s.end);
    match item {
        toml_edit::Item::Table(t) => {
            for (k, v) in t.iter() {
                if let Some((key, _)) = t.get_key_value(k)
                    && let Some(ks) = key.span()
                {
                    best = Some(best.map_or(ks.end, |b| b.max(ks.end)));
                }
                if let Some(ve) = item_max_span_end(v) {
                    best = Some(best.map_or(ve, |b| b.max(ve)));
                }
            }
        }
        toml_edit::Item::ArrayOfTables(aot) => {
            for t in aot.iter() {
                if let Some(ts) = t.span() {
                    best = Some(best.map_or(ts.end, |b| b.max(ts.end)));
                }
                for (_, v) in t.iter() {
                    if let Some(ve) = item_max_span_end(v) {
                        best = Some(best.map_or(ve, |b| b.max(ve)));
                    }
                }
            }
        }
        _ => {}
    }
    best
}

fn collect_strip_span(
    src: &str,
    key_span: Option<std::ops::Range<usize>>,
    item: &toml_edit::Item,
    out: &mut Vec<(usize, usize)>,
) {
    if let Some(span) = item.span() {
        let start = key_span.map_or(span.start, |ks| ks.start.min(span.start));
        let end = item_max_span_end(item).unwrap_or(span.end).max(span.end);
        out.push(expand_line_span(src, start, end));
    } else if let Some(tbl) = item.as_table_like() {
        for (k, v) in tbl.iter() {
            let k_span = tbl.get_key_value(k).and_then(|(key, _)| key.span());
            collect_strip_span(src, k_span, v, out);
        }
    }
}

fn expand_line_span(src: &str, start: usize, end: usize) -> (usize, usize) {
    let bytes = src.as_bytes();
    let mut s = start.min(bytes.len());
    while s > 0 && bytes[s - 1] != b'\n' {
        s -= 1;
    }
    let mut e = end.min(bytes.len());
    while e < bytes.len() && bytes[e] != b'\n' {
        e += 1;
    }
    if e < bytes.len() && bytes[e] == b'\n' {
        e += 1;
    }
    (s, e)
}

fn remove_spans(src: &str, mut ranges: Vec<(usize, usize)>) -> String {
    if ranges.is_empty() {
        return src.to_owned();
    }
    ranges.sort_by_key(|r| r.0);
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (s, e) in ranges {
        if let Some(last) = merged.last_mut()
            && s <= last.1
        {
            last.1 = last.1.max(e);
        } else {
            merged.push((s, e));
        }
    }
    let mut out = String::with_capacity(src.len());
    let mut pos = 0;
    for (s, e) in merged {
        if pos < s {
            out.push_str(&src[pos..s]);
        }
        pos = pos.max(e);
    }
    if pos < src.len() {
        out.push_str(&src[pos..]);
    }
    out
}

fn escape_toml_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn fmt3(v: f32) -> String {
    let r = (f64::from(v) * 1000.0).round() / 1000.0;
    format!("{r:.3}")
}

fn fmt4(v: f32) -> String {
    let r = (f64::from(v) * 10000.0).round() / 10000.0;
    format!("{r:.4}")
}

fn fmt_float3(vals: [f32; 3]) -> String {
    format!("[{}, {}, {}]", fmt4(vals[0]), fmt4(vals[1]), fmt4(vals[2]))
}

fn fmt_rgb(rgb: [f32; 3]) -> String {
    fmt_float3(rgb.map(|c| c.clamp(0.0, 1.0)))
}

fn apply_water_table_into(w: &mut WaterSettings, tbl: &dyn toml_edit::TableLike) {
    if let Some(s) = tbl.get("color_mode").and_then(|i| i.as_str()) {
        match s {
            "color" => w.color_mode = WaterColorMode::Color,
            "map" => w.color_mode = WaterColorMode::Map,
            _ => {}
        }
    }
    if let Some(b) = tbl.get("physical").and_then(|i| i.as_bool()) {
        w.physical = b;
    }
    if let Some(b) = tbl.get("scatter_tint").and_then(|i| i.as_bool()) {
        w.scatter_tint = b;
    }
    if let Some(b) = tbl.get("refraction").and_then(|i| i.as_bool()) {
        w.refraction = b;
    }
    if let Some(b) = tbl.get("ripples").and_then(|i| i.as_bool()) {
        w.ripples = b;
    }
    if let Some(b) = tbl.get("wet_sand").and_then(|i| i.as_bool()) {
        w.wet_sand = b;
    }
    if let Some(b) = tbl.get("wind_ripples").and_then(|i| i.as_bool()) {
        w.wind_ripples = b;
    }
    if let Some(b) = tbl.get("gusts").and_then(|i| i.as_bool()) {
        w.gusts = b;
    }
    if let Some(b) = tbl.get("shelter").and_then(|i| i.as_bool()) {
        w.shelter = b;
    }
    if let Some(b) = tbl.get("river_bed").and_then(|i| i.as_bool()) {
        w.river_bed = b;
    }
    if let Some(c) = tbl.get("water_color").and_then(toml_rgb) {
        w.water_color = c;
    }
    if let Some(c) = tbl.get("pure_absorption").and_then(toml_triple) {
        w.pure_absorption = c;
    }
    if let Some(c) = tbl.get("dissolved_absorption").and_then(toml_triple) {
        w.dissolved_absorption = c;
    }
    if let Some(c) = tbl.get("absorption").and_then(toml_triple) {
        w.absorption = c;
    }
    if let Some(c) = tbl.get("light_direction").and_then(toml_triple) {
        w.light_direction = Some(c);
    }
    macro_rules! f32_field {
        ($key:literal, $slot:ident) => {
            if let Some(v) = tbl.get($key).and_then(toml_number) {
                w.$slot = v as f32;
            }
        };
    }
    f32_field!("color_scale", color_scale);
    f32_field!("color_radius", color_radius);
    f32_field!("surface_opacity", surface_opacity);
    f32_field!("shore_fade", shore_fade);
    f32_field!("surface_fade", surface_fade);
    f32_field!("shallow_tint", shallow_tint);
    f32_field!("deep_max", deep_max);
    f32_field!("wave_depth", wave_depth);
    f32_field!("normal_strength", normal_strength);
    f32_field!("swell", swell);
    f32_field!("reflection_min", reflection_min);
    f32_field!("fresnel_power", fresnel_power);
    f32_field!("specular", specular);
    f32_field!("shininess", shininess);
    f32_field!("sheen_tint", sheen_tint);
    f32_field!("light_fit_min_r2", light_fit_min_r2);
    f32_field!("meters_per_cell", meters_per_cell);
    f32_field!("turbidity", turbidity);
    f32_field!("turbidity_absorption", turbidity_absorption);
    f32_field!("backscatter_ratio", backscatter_ratio);
    f32_field!("refraction_strength", refraction_strength);
    f32_field!("ripple_strength", ripple_strength);
    f32_field!("ripple_damping", ripple_damping);
    f32_field!("wet_height", wet_height);
    f32_field!("ripple_wind_scale", ripple_wind_scale);
    f32_field!("ripple_calm", ripple_calm);
    f32_field!("ripple_min_wavelength", ripple_min_wavelength);
    f32_field!("ripple_max_wavelength", ripple_max_wavelength);
    f32_field!("gust_scale", gust_scale);
    f32_field!("gust_strength", gust_strength);
    f32_field!("gust_speed", gust_speed);
    f32_field!("glint_sparkle", glint_sparkle);
    f32_field!("reflection_strength", reflection_strength);
    f32_field!("reflection_distortion", reflection_distortion);
    f32_field!("reflection_blur", reflection_blur);
    f32_field!("glint_facet", glint_facet);
    f32_field!("glint_lifetime", glint_lifetime);
    f32_field!("glint_size", glint_size);
    f32_field!("bed_blur", bed_blur);
    f32_field!("shore_swash", shore_swash);
    f32_field!("min_depth", min_depth);
    f32_field!("wet_darken", wet_darken);
    f32_field!("wet_specular", wet_specular);
    f32_field!("wet_distance", wet_distance);
}

fn is_known_water_float_key(key: &str) -> bool {
    matches!(
        key,
        "color_scale"
            | "color_radius"
            | "surface_opacity"
            | "shore_fade"
            | "surface_fade"
            | "shallow_tint"
            | "deep_max"
            | "wave_depth"
            | "normal_strength"
            | "swell"
            | "reflection_min"
            | "fresnel_power"
            | "specular"
            | "shininess"
            | "sheen_tint"
            | "light_fit_min_r2"
            | "meters_per_cell"
            | "turbidity"
            | "turbidity_absorption"
            | "backscatter_ratio"
            | "refraction_strength"
            | "ripple_strength"
            | "ripple_damping"
            | "wet_height"
            | "ripple_wind_scale"
            | "ripple_calm"
            | "ripple_min_wavelength"
            | "ripple_max_wavelength"
            | "gust_scale"
            | "gust_strength"
            | "gust_speed"
            | "glint_sparkle"
            | "reflection_strength"
            | "reflection_distortion"
            | "reflection_blur"
            | "glint_facet"
            | "glint_lifetime"
            | "glint_size"
            | "bed_blur"
            | "shore_swash"
            | "min_depth"
            | "wet_darken"
            | "wet_specular"
            | "wet_distance"
    )
}

fn check_number_range(
    v: &toml_edit::Item,
    min: f64,
    max: f64,
    key: &str,
    range_msg: &str,
) -> Option<String> {
    match toml_number(v) {
        Some(n) if n.is_finite() && (min..=max).contains(&n) => None,
        Some(n) => Some(format!("`{key}` is {n}, and must be {range_msg}")),
        None => Some(format!("`{key}` must be a number, {range_msg}")),
    }
}

fn lookup_map_case_insensitive<'a>(
    map_item: Option<&'a toml_edit::Item>,
    map_key: &str,
) -> Option<&'a dyn toml_edit::TableLike> {
    let maps = map_item?.as_table_like()?;
    maps.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(map_key))
        .and_then(|(_, v)| v.as_table_like())
}

fn first_map_tag_in_doc(root: &dyn toml_edit::TableLike) -> Option<FourCC> {
    for section in ["lighting", "fog", "water"] {
        if let Some(sec) = root.get(section).and_then(|i| i.as_table_like())
            && let Some(maps) = sec.get("map").and_then(|i| i.as_table_like())
            && let Some((tag, _)) = maps.iter().next()
            && tag.len() == 4
            && tag.is_ascii()
        {
            let mut b = [0u8; 4];
            b.copy_from_slice(tag.as_bytes());
            return Some(FourCC(b));
        }
    }
    None
}

fn parse_hex_checksum(raw: &str) -> Option<u32> {
    let s = raw.trim();
    let hex = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"))?;
    if hex.len() != 8 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

fn toml_number(item: &toml_edit::Item) -> Option<f64> {
    item.as_float()
        .or_else(|| item.as_integer().map(|v| v as f64))
}

fn toml_triple(item: &toml_edit::Item) -> Option<[f32; 3]> {
    let arr = item.as_array()?;
    if arr.len() != 3 {
        return None;
    }
    let vals: Vec<f32> = arr
        .iter()
        .filter_map(|v| {
            v.as_float()
                .map(|f| f as f32)
                .or_else(|| v.as_integer().map(|i| i as f32))
                .filter(|f| f.is_finite())
        })
        .collect();
    if vals.len() == 3 {
        Some([vals[0], vals[1], vals[2]])
    } else {
        None
    }
}

fn toml_rgb(item: &toml_edit::Item) -> Option<[f32; 3]> {
    let c = toml_triple(item)?;
    c.iter().all(|v| (0.0..=1.0).contains(v)).then_some(c)
}

fn line_of(text: &str, byte_offset: usize) -> usize {
    text.as_bytes()
        .get(..byte_offset.min(text.len()))
        .map_or(1, |slice| slice.iter().filter(|&&b| b == b'\n').count() + 1)
}

fn table_line(table: &dyn toml_edit::TableLike, key: &str, text: &str) -> Option<usize> {
    table
        .get_key_value(key)
        .and_then(|(k, _)| k.span())
        .map(|r| line_of(text, r.start))
}
