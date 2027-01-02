use std::collections::BTreeMap;
use std::path::Path;

use mandrake_tag::tfl::Game;

use crate::controls::{Diagnostic, line_of};

use super::fog::parse_fog_section;
use super::lighting::{parse_lighting_map_tables, parse_lighting_section};
use super::projectile::{
    merge_proj_rules_with_warnings, parse_proj_tag_table, parse_projectile_game_rules_table,
};
use super::water::parse_water_section_with_origin;
use super::{
    LandscapeSource, MAX_PRESET_FILE_BYTES, PresetMeta, PresetOrigin, SCHEMA_VERSION,
    parse_checksum_hex, parse_fourcc_mac_roman, validate_landscape_rel_path,
};

pub use super::fog::{parse_fog_table, parse_fog_table_with_origin};
pub use super::lighting::{parse_lighting_table, parse_lighting_table_with_origin};
pub use super::projectile::parse_projectile_lighting_table;
pub use super::types::{
    ALL_WATER_KEYS, FogLayer, LayeredFile, LightingLayer, ParsedPresetFile, ParsedProjectileConfig,
    PresetGlowMode, PresetSectionDiagnostics, PresetSparkStyle, PresetWaterColorMode,
    ProjectileGameRules, ProjectileLightPatch, ProjectileRuleSet, WaterEntry, WaterPresetLayer,
    WaterTablePatch, is_known_water_bool_key, is_known_water_float_key, is_known_water_triple_key,
    lighting_map_key, map_key,
};
pub use super::water::{parse_water_table, parse_water_table_with_origin};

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

pub(super) fn toml_value_f64(val: &toml_edit::Value) -> Option<f64> {
    val.as_float()
        .or_else(|| val.as_integer().map(|v| v as f64))
}

pub(super) fn toml_number_f64(item: &toml_edit::Item) -> Option<f64> {
    item.as_value().and_then(toml_value_f64)
}

#[derive(Clone, Copy)]
pub(super) struct TableScope<'a> {
    pub title: &'a str,
    pub is_map: bool,
    pub origin: PresetOrigin<'a>,
}

pub(super) fn parse_checked_f32(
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

pub(super) fn parse_rgb_f32(
    item: &toml_edit::Item,
    key: &str,
    example: &str,
) -> Result<[f32; 3], String> {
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

pub(super) fn parse_finite_triple_f32(item: &toml_edit::Item) -> Option<[f32; 3]> {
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

pub(super) fn parse_landscape_field(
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

pub fn parse_preset_file(text: &str, source: &str) -> (ParsedPresetFile, PresetSectionDiagnostics) {
    parse_preset_file_with_origin(text, source, PresetOrigin::Filesystem(None))
}

fn parse_preset_header(
    root: &toml_edit::Table,
    out: &mut ParsedPresetFile,
    line: &dyn Fn(&dyn toml_edit::TableLike, &str) -> Option<usize>,
    report_common: &mut dyn FnMut(Option<usize>, String),
) -> Game {
    if let Some(sv_item) = root.get("schema_version") {
        let at = line(root, "schema_version");
        match sv_item.as_integer() {
            Some(v) if v >= 1 => {
                out.schema_version = Some(v);
                if v > SCHEMA_VERSION {
                    report_common(
                        at,
                        format!(
                            "preset `schema_version` {v} is newer than supported version {SCHEMA_VERSION}; unknown fields will be skipped"
                        ),
                    );
                }
            }
            _ => report_common(at, "`schema_version` must be a positive integer".to_owned()),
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
            _ => report_common(at, "`game` must be \"myth2\" or \"tfl\"".to_owned()),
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
            _ => report_common(at, "`plugin` must be a non-empty string".to_owned()),
        }
    }
    if let Some(item) = root.get("plugins") {
        let at = line(root, "plugins");
        if let Some(arr) = item.as_array() {
            out.has_scope = true;
            for v in arr.iter() {
                match v.as_str().map(str::trim) {
                    Some(s) if !s.is_empty() => out.plugin_names.push(s.to_owned()),
                    _ => {
                        report_common(at, "`plugins` entries must be non-empty strings".to_owned())
                    }
                }
            }
        } else {
            report_common(at, "`plugins` must be an array of strings".to_owned());
        }
    }
    if let Some(item) = root.get("checksums") {
        let at = line(root, "checksums");
        if let Some(arr) = item.as_array() {
            out.has_scope = true;
            for v in arr.iter() {
                match v.as_str().and_then(parse_checksum_hex) {
                    Some(ck) => out.checksums.push(ck),
                    None => report_common(
                        at,
                        "`checksums` entries must be 32-bit hex strings (as \"0x1a2b3c4d\")"
                            .to_owned(),
                    ),
                }
            }
        } else {
            report_common(
                at,
                "`checksums` must be an array of 32-bit hex strings (as \"0x1a2b3c4d\")".to_owned(),
            );
        }
    }

    default_game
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

    let mut report_common = |at: Option<usize>, message: String| {
        diags.common.push(diag(at, message));
    };
    let default_game = parse_preset_header(root, &mut out, &line, &mut report_common);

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
