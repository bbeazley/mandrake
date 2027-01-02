use std::collections::BTreeMap;

use mandrake_tag::tfl::Game;

use crate::controls::{Diagnostic, line_of};

use super::parse::{
    TableScope, parse_finite_triple_f32, parse_landscape_field, table_key_line, toml_number_f64,
    toml_value_f64,
};
use super::types::{
    PresetWaterColorMode, WaterEntry, WaterPresetLayer, WaterTablePatch, is_known_water_bool_key,
    is_known_water_float_key, is_known_water_triple_key, map_key,
};
use super::{PresetOrigin, parse_fourcc_mac_roman};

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

pub(super) fn parse_water_section_with_origin(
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
