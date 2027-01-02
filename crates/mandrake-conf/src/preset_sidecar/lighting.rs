use std::collections::BTreeMap;

use mandrake_tag::tfl::Game;

use crate::controls::{Diagnostic, line_of};

use super::parse::{
    TableScope, parse_checked_f32, parse_landscape_field, parse_rgb_f32, table_key_line,
};
use super::types::{LayeredFile, LightingLayer, lighting_map_key};
use super::{PresetOrigin, parse_fourcc_mac_roman};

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

pub(super) fn parse_lighting_map_tables(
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

pub(super) fn parse_lighting_section(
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
