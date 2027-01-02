mod fog;
mod lighting;
pub mod parse;
pub mod patch;
mod projectile;
mod types;
pub mod validate;
mod water;

#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use mandrake_common::FourCC;

pub use parse::{
    ALL_WATER_KEYS, FogLayer, LayeredFile, LightingLayer, ParsedPresetFile, ParsedProjectileConfig,
    PresetGlowMode, PresetSectionDiagnostics, PresetSparkStyle, PresetWaterColorMode,
    ProjectileGameRules, ProjectileLightPatch, ProjectileRuleSet, WaterEntry, WaterPresetLayer,
    WaterTablePatch, is_known_water_bool_key, is_known_water_float_key, is_known_water_triple_key,
    lighting_map_key, map_key, parse_fog_table, parse_fog_table_with_origin, parse_lighting_table,
    parse_lighting_table_with_origin, parse_preset_file, parse_preset_file_with_origin,
    parse_projectile_lighting_table, parse_water_table, parse_water_table_with_origin,
};
pub use patch::{
    has_preset_table, parse_preset_doc, patch_preset_table, patch_preset_table_values,
    preset_table_keys, remove_preset_table, rename_preset_header_ci,
};
pub use validate::{
    PresetCheckReport, PresetCheckResult, PresetDiagnostic, PresetSeverity, PresetValidationMode,
    validate_preset_text, validate_preset_toml_strict,
};
#[cfg(not(target_arch = "wasm32"))]
pub use validate::{check_preset_paths, validate_preset_file};

pub const SCHEMA_VERSION: i64 = 1;
pub const MAX_PRESET_FILE_BYTES: usize = 256 * 1024;
pub const MAX_LANDSCAPE_SIDECAR_BYTES: u64 = 32 * 1024 * 1024;
pub const EMBEDDED_PRESET_TAG_NAME: &str = "mandrake.preset.toml";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivePlugin {
    pub name: String,
    pub checksum: Option<u32>,
}

impl ActivePlugin {
    pub fn new(name: impl Into<String>, checksum: Option<u32>) -> Self {
        Self {
            name: name.into(),
            checksum,
        }
    }

    pub fn from_name(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            checksum: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PresetMeta {
    pub author: Option<String>,
    pub notes: Option<String>,
    pub homepage: Option<String>,
    pub version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LandscapeSource {
    Tag(FourCC),
    File {
        base_dir: Option<PathBuf>,
        rel_path: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetOrigin<'a> {
    Filesystem(Option<&'a Path>),
    EmbeddedTag,
}

pub fn non_numeric_stem(name: &str) -> Option<&str> {
    let trimmed = name.trim();
    let (stem, ext) = trimmed.rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() {
        return None;
    }
    ext.chars().any(|c| c.is_ascii_alphabetic()).then_some(stem)
}

pub fn plugin_name_matches(rule_name: &str, active_name: &str) -> bool {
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

pub fn parse_checksum_hex(s: &str) -> Option<u32> {
    let trimmed = s.trim();
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        if hex.is_empty() || hex.len() > 8 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(hex, 16).ok()
    } else if trimmed.len() == 8 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        u32::from_str_radix(trimmed, 16).ok()
    } else {
        None
    }
}

pub fn is_strict_checksum_hex(s: &str) -> bool {
    s.strip_prefix("0x")
        .is_some_and(|hex| hex.len() == 8 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn normalize_preset_line_endings(text: &str) -> Cow<'_, str> {
    if !text.contains('\r') {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                let _ = chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

pub fn parse_fourcc_mac_roman(s: &str) -> Result<FourCC, String> {
    let enc = mandrake_common::mac_roman::encode(s);
    if s.chars().count() == 4
        && enc.len() == 4
        && mandrake_common::mac_roman::decode(&enc) == s
        && !s.trim().is_empty()
        && !mandrake_common::mac_roman::trim(&enc).is_empty()
        && !enc.iter().any(|&b| b <= 0x1f || b == 0x7f)
    {
        Ok(FourCC([enc[0], enc[1], enc[2], enc[3]]))
    } else {
        Err("tag ID must be a 4-character non-whitespace Mac Roman FourCC".to_owned())
    }
}

pub fn validate_landscape_rel_path(s: &str) -> Result<(), String> {
    if s.is_empty() {
        return Err("`landscape_file` must be a non-empty relative path".to_owned());
    }
    if s.trim() != s || s.starts_with(char::is_whitespace) || s.ends_with(char::is_whitespace) {
        return Err("`landscape_file` must not have leading or trailing whitespace".to_owned());
    }
    if s.bytes().any(|b| b <= 0x1f || b == 0x7f) {
        return Err("`landscape_file` must not contain control characters".to_owned());
    }
    if s.contains('\\') || s.contains(':') || s.starts_with('/') {
        return Err(
            "`landscape_file` must be a relative `/` path without `\\`, `:`, or leading `/`"
                .to_owned(),
        );
    }
    for seg in s.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(
                "`landscape_file` must not contain empty, `.`, or `..` path segments".to_owned(),
            );
        }
        if seg.ends_with(' ') || seg.ends_with('.') {
            return Err(format!(
                "`landscape_file` segment `{seg}` must not end with a space or dot"
            ));
        }
        if mandrake_common::zip::is_windows_reserved_name(seg) {
            return Err(format!(
                "`landscape_file` segment `{seg}` uses a reserved Windows device name"
            ));
        }
    }
    let file_name = s.rsplit('/').next().unwrap_or(s);
    let has_dot256_ext =
        file_name.len() > 4 && file_name[file_name.len() - 4..].eq_ignore_ascii_case(".256");
    if !has_dot256_ext {
        return Err("`landscape_file` must end with a `.256` file extension".to_owned());
    }
    Ok(())
}
