use std::collections::BTreeMap;

use mandrake_common::FourCC;
use mandrake_tag::tfl::Game;

use crate::controls::{Diagnostic, line_of};

use super::parse::{parse_checked_f32, parse_rgb_f32, table_key_line};
use super::parse_fourcc_mac_roman;
use super::types::{
    ParsedProjectileConfig, PresetGlowMode, PresetSparkStyle, ProjectileGameRules,
    ProjectileLightPatch, ProjectileRuleSet,
};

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

pub(super) fn parse_proj_tag_table(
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

pub(super) fn parse_projectile_game_rules_table(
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

pub(super) fn merge_proj_rules_with_warnings(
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
