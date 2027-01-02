use std::collections::BTreeMap;

use mandrake_tag::tfl::Game;

use crate::controls::{Diagnostic, line_of};

use super::parse::{parse_checked_f32, parse_rgb_f32, table_key_line};
use super::types::{FogLayer, LayeredFile, map_key};
use super::{PresetOrigin, parse_fourcc_mac_roman};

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

pub(super) fn parse_fog_section(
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
