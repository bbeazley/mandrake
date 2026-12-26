use super::*;

use mandrake_common::FourCC;
use mandrake_tag::TagArchive;
use std::collections::BTreeMap;

fn unique_tmp(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "m2-presets-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn mode(strict: bool) -> PresetValidationMode {
    PresetValidationMode::from_strict(strict)
}

#[test]
fn schema_version_future_and_unknown_keys_warn_gracefully_without_rejecting() {
    let toml = r#"
schema_version = 99
future_flag = true

[meta]
author = "Future Author"
future_meta_key = "ignored"

[lighting.map.ab12]
darkness = 0.72
"#;
    let (parsed, diags) = parse_preset_file(toml, "future.preset.toml");
    assert_eq!(parsed.schema_version, Some(99));
    assert_eq!(parsed.meta.author.as_deref(), Some("Future Author"));
    assert_eq!(
        parsed.lighting.maps.get("ab12").and_then(|l| l.darkness),
        Some(0.72)
    );
    assert!(
        diags
            .common
            .iter()
            .any(|d| d.message.contains("schema_version") && d.message.contains("99")),
        "{diags:?}"
    );
    assert!(
        diags
            .common
            .iter()
            .any(|d| d.message.contains("future_flag")),
        "{diags:?}"
    );
    assert!(
        diags
            .common
            .iter()
            .any(|d| d.message.contains("future_meta_key")),
        "{diags:?}"
    );
    assert!(diags.lighting.is_empty());
}

#[test]
fn shorthand_and_full_path_overlap_warns_and_full_path_wins_deterministically() {
    let toml = r#"
[map.sg10]
darkness = 0.50
ambient_color = [0.20, 0.30, 0.40]

[lighting.map.sg10]
darkness = 0.85

[tfl.map.03di]
darkness = 0.40

[lighting.tfl.map.03di]
darkness = 0.75

[proj.sgfb]
color = [1.0, 0.2, 0.1]
radius = 9.0
intensity = 1.2

[projectile_lighting.proj.sgfb]
radius = 14.0

[tfl.ligh.weba]
intensity = 1.1

[projectile_lighting.tfl.ligh.weba]
intensity = 2.2
"#;
    let (parsed, diags) = parse_preset_file(toml, "overlap.preset.toml");
    assert_eq!(diags.lighting.len(), 2, "{:?}", diags.lighting);
    assert_eq!(
        diags.projectile_lighting.len(),
        2,
        "{:?}",
        diags.projectile_lighting
    );

    let sg10 = parsed.lighting.maps.get("sg10").unwrap();
    assert_eq!(sg10.darkness, Some(0.85));
    assert_eq!(sg10.ambient_color, Some([0.20, 0.30, 0.40]));
    assert_eq!(
        parsed
            .lighting
            .maps
            .get("tfl.03di")
            .and_then(|l| l.darkness),
        Some(0.75)
    );

    let sgfb = parsed
        .projectile_lighting
        .myth2
        .proj
        .get(&FourCC(*b"sgfb"))
        .unwrap();
    assert_eq!(sgfb.radius, Some(14.0));
    assert_eq!(sgfb.color, Some([1.0, 0.2, 0.1]));
    assert_eq!(
        parsed
            .projectile_lighting
            .tfl
            .ligh
            .get(&FourCC(*b"weba"))
            .and_then(|p| p.intensity),
        Some(2.2)
    );
}

#[test]
fn validate_unified_preset_passes_normal_and_strict() {
    let toml = r#"
schema_version = 1
plugin = "Night Campaign"
checksums = ["0x1a2b3c4d"]
game = "myth2"

[meta]
author = "Mapmaker"
notes = "All four visual sections"

[lighting.map.ex01]
darkness = 0.85
ambient_color = [0.3, 0.4, 0.5]
light_intensity = 1.0

[fog.map.ex01]
opacity = 0.4
falloff = 0.3
color = [0.2, 0.3, 0.4]

[water.map.ex01]
color_mode = "color"
water_color = [0.1, 0.2, 0.3]
turbidity = 1.1

[projectile_lighting.proj.exfb]
color = [1.0, 0.5, 0.2]
radius = 12.0
intensity = 1.5
glow = "fire"
spark_style = "fire"
"#;
    let normal = validate_preset_text(toml, "ok.toml", false);
    assert!(normal.is_ok(mode(false)), "{normal:?}");
    assert!(normal.diagnostics.is_empty());

    let strict = validate_preset_text(toml, "ok.toml", true);
    assert!(strict.is_ok(mode(true)), "{strict:?}");
    assert!(strict.diagnostics.is_empty());
}

#[test]
fn validate_legacy_shorthand_passes_normal_and_fails_strict_with_line_numbers() {
    let toml = r#"
[map.sg10]
darkness = 0.80

[proj.sgfb]
color = [1.0, 0.5, 0.2]
radius = 12.0
intensity = 1.4

[ligh.sgli]
intensity = 1.6

[tfl.map.03di]
darkness = 0.70
"#;
    let normal = validate_preset_text(toml, "legacy.lighting.toml", false);
    assert!(normal.is_ok(mode(false)), "{normal:?}");
    assert!(normal.diagnostics.is_empty());

    let strict = validate_preset_text(toml, "legacy.lighting.toml", true);
    assert!(!strict.is_ok(mode(true)));
    let rendered: Vec<String> = strict.diagnostics.iter().map(ToString::to_string).collect();
    for shorthand in ["[map]", "[proj]", "[ligh]", "[tfl]"] {
        assert!(
            rendered
                .iter()
                .any(|line| line.contains("legacy shorthand table") && line.contains(shorthand)),
            "missing strict error for {shorthand}: {rendered:?}"
        );
    }
    assert!(
        strict
            .diagnostics
            .iter()
            .filter(|d| d.message.contains("legacy shorthand table"))
            .all(|d| d.line.is_some()),
        "{:?}",
        strict.diagnostics
    );
}

#[test]
fn validate_forward_compat_warnings_pass_normal_and_fail_strict() {
    let toml = r#"
schema_version = 2
plugin = "Future Mod"
future_top_key = true

[meta]
author = "Future Author"
future_meta = "x"

[lighting.map.ex01]
darkness = 0.75
future_light = 1.0

[fog.map.ex01]
opacity = 0.4
future_fog = 2.0

[water.map.ex01]
turbidity = 1.0
future_water = 3.0

[projectile_lighting.proj.exfb]
radius = 10.0
future_proj = true
"#;
    let normal = validate_preset_text(toml, "future.toml", false);
    assert!(normal.is_ok(mode(false)), "{normal:?}");
    assert_eq!(normal.error_count(), 0);
    assert!(normal.warning_count() >= 6, "{normal:?}");

    let strict = validate_preset_text(toml, "future.toml", true);
    assert!(!strict.is_ok(mode(true)));
    assert!(
        strict.diagnostics.iter().any(
            |d| d.severity == PresetSeverity::Error && d.message.contains("schema_version = 1")
        ),
        "{strict:?}"
    );
    assert!(strict.warning_count() >= 5, "{strict:?}");
}

#[test]
fn validate_errors_fail_both_modes_with_path_and_line() {
    let bad_toml = "[lighting.map.ex01\ndarkness = 0.5\n";
    for strict in [false, true] {
        let res = validate_preset_text(bad_toml, "bad.toml", strict);
        assert!(!res.is_ok(mode(strict)));
        assert_eq!(res.error_count(), 1);
        let formatted = res.diagnostics[0].to_string();
        assert!(
            formatted.starts_with("bad.toml:1: error: TOML syntax error:"),
            "{formatted}"
        );
    }

    let out_of_range = r#"
schema_version = 1
plugin = "Bad Values"
checksums = ["not-a-checksum"]

[meta]
author = "Tester"

[lighting.map.ex01]
darkness = 1.5

[fog.default]
opacity = 1.0
color = [0.2, 0.3, 0.4]

[water.map.ex01]
color_mode = "neon"

[projectile_lighting.proj.exfb]
radius = -2.0
glow = "plasma"
"#;
    for strict in [false, true] {
        let res = validate_preset_text(out_of_range, "range.toml", strict);
        assert!(!res.is_ok(mode(strict)));
        assert!(res.error_count() >= 6, "{res:?}");
        for d in &res.diagnostics {
            let s = d.to_string();
            assert!(
                s.starts_with("range.toml:") && d.line.is_some(),
                "expected path:line formatting, got {s}"
            );
        }
    }
}

#[test]
fn validate_strict_registry_requirements() {
    let missing_all = "[lighting.map.ex01]\ndarkness = 0.7\n";
    let res = validate_preset_text(missing_all, "bare.toml", true);
    assert!(!res.is_ok(mode(true)));
    let msgs: Vec<&str> = res.diagnostics.iter().map(|d| d.message.as_str()).collect();
    assert!(
        msgs.iter().any(|m| m.contains("schema_version = 1")),
        "{msgs:?}"
    );
    assert!(msgs.iter().any(|m| m.contains("[meta]")), "{msgs:?}");
    assert!(
        msgs.iter()
            .any(|m| m.contains("plugin") && m.contains("checksums")),
        "{msgs:?}"
    );

    let empty_author_and_targets = r#"
schema_version = 1
plugins = []
checksums = []

[meta]
author = "   "

[lighting.map.ex01]
darkness = 0.7
"#;
    let res2 = validate_preset_text(empty_author_and_targets, "empty.toml", true);
    assert!(!res2.is_ok(mode(true)));
    assert!(
        res2.diagnostics
            .iter()
            .any(|d| d.message.contains("`author` must be a non-empty")),
        "{res2:?}"
    );
    assert!(
        res2.diagnostics
            .iter()
            .any(|d| d.message.contains("at least one valid")),
        "{res2:?}"
    );
}

#[test]
fn validate_files_handles_missing_oversized_and_multi_file_reporting() {
    let root = unique_tmp("check-preset");
    let missing = root.join("does-not-exist.toml");
    let oversized = root.join("huge.toml");
    let bad_a = root.join("bad_a.toml");
    let bad_b = root.join("bad_b.toml");
    let good = root.join("good.toml");

    let mut big = String::from("schema_version = 1\nplugin = \"Big\"\n# ");
    big.push_str(&"x".repeat(MAX_PRESET_FILE_BYTES + 1));
    std::fs::write(&oversized, big).unwrap();

    std::fs::write(&bad_a, "[lighting.map.aa01]\ndarkness = 2.0\n").unwrap();
    std::fs::write(&bad_b, "[fog.map.bb01]\nfalloff = -1.0\n").unwrap();
    std::fs::write(
        &good,
        "schema_version = 1\nplugin = \"Good\"\n[meta]\nauthor = \"Dev\"\n[lighting.map.gg01]\ndarkness = 0.6\n",
    )
    .unwrap();

    let report = check_preset_paths(
        &[
            missing.clone(),
            oversized.clone(),
            bad_a.clone(),
            bad_b.clone(),
            good.clone(),
        ],
        false,
    );
    assert_eq!(report.files_checked, 5);
    assert!(!report.is_ok(mode(false)));

    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = write_check_preset_report(&report, false, &mut out, &mut err);
    assert_eq!(code, 1);
    assert!(out.is_empty());
    let stderr_text = String::from_utf8(err).unwrap();
    assert!(
        stderr_text.contains("does-not-exist.toml: error:"),
        "{stderr_text}"
    );
    assert!(
        stderr_text.contains("huge.toml: error:") && stderr_text.contains("exceeds maximum size"),
        "{stderr_text}"
    );
    assert!(
        stderr_text.contains("bad_a.toml:2: error:"),
        "{stderr_text}"
    );
    assert!(
        stderr_text.contains("bad_b.toml:2: error:"),
        "{stderr_text}"
    );
    assert!(
        stderr_text.contains("FAILED: checked 5 preset file(s):"),
        "{stderr_text}"
    );

    let ok_report = check_preset_paths(&[good], true);
    let mut ok_out = Vec::new();
    let mut ok_err = Vec::new();
    let ok_code = write_check_preset_report(&ok_report, true, &mut ok_out, &mut ok_err);
    assert_eq!(ok_code, 0);
    assert!(ok_err.is_empty());
    assert_eq!(
        String::from_utf8(ok_out).unwrap().trim(),
        "OK: checked 1 preset file(s)"
    );

    let mut exact_limit =
        String::from("schema_version = 1\nplugin = \"Exact\"\n[meta]\nauthor = \"Dev\"\n# ");
    exact_limit.push_str(&"x".repeat(MAX_PRESET_FILE_BYTES - exact_limit.len()));
    assert_eq!(exact_limit.len(), MAX_PRESET_FILE_BYTES);
    let exact_file = root.join("exact_256k.toml");
    std::fs::write(&exact_file, &exact_limit).unwrap();
    let exact_res = validate_preset_file(&exact_file, true);
    assert!(
        exact_res.is_ok(mode(true)) && exact_res.diagnostics.is_empty(),
        "{exact_res:?}"
    );

    let overlap = "[map.sg10]\ndarkness = 0.5\n[lighting.map.sg10]\ndarkness = 0.8\n";
    let overlap_normal = validate_preset_text(overlap, "overlap.toml", false);
    assert!(overlap_normal.is_ok(mode(false)));
    assert_eq!(overlap_normal.warning_count(), 1);
    let overlap_strict = validate_preset_text(overlap, "overlap.toml", true);
    assert!(!overlap_strict.is_ok(mode(true)));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn check_preset_strict_accepts_directional_sun_keys_and_rejects_bad_ranges() {
    let valid = r#"
schema_version = 1
plugin = "Morte Della Luna 1.0"

[meta]
author = "Dev"

[lighting.map.lots]
darkness = 0.58
ambient_color = [0.72, 0.46, 0.42]
light_intensity = 0.85
sun_elevation = 14.0
sun_azimuth = -134.3
sun_color = [1.0, 0.56, 0.24]
sun_intensity = 0.65
sun_shadow_strength = 0.60
sun_softness = 1.40
"#;
    let res = validate_preset_text(valid, "mdl-sunset.toml", true);
    assert!(
        res.is_ok(mode(true)) && res.diagnostics.is_empty(),
        "expected clean strict validation, got {:?}",
        res.diagnostics
    );

    let (parsed, diags) = parse_preset_file(valid, "mdl-sunset.toml");
    assert!(diags.is_empty(), "got {diags:?}");
    let layer = parsed.lighting.maps.get("lots").expect("lots map table");
    assert_eq!(layer.sun_elevation, Some(14.0));
    assert_eq!(layer.sun_azimuth, Some(-134.3));
    assert_eq!(layer.sun_color, Some([1.0, 0.56, 0.24]));
    assert_eq!(layer.sun_intensity, Some(0.65));
    assert_eq!(layer.sun_shadow_strength, Some(0.60));
    assert_eq!(layer.sun_softness, Some(1.40));

    let invalid = r#"
schema_version = 1
plugin = "Bad Sun"

[meta]
author = "Dev"

[lighting.map.lots]
sun_elevation = 0.5
sun_azimuth = -400.0
sun_color = [1.0, 2.0, 0.0]
sun_intensity = -0.1
sun_shadow_strength = 1.5
sun_softness = -0.25
"#;
    let bad = validate_preset_text(invalid, "bad-sun.toml", true);
    assert!(!bad.is_ok(mode(true)));
    assert_eq!(bad.error_count(), 6, "got {:?}", bad.diagnostics);
}

#[test]
fn check_preset_strict_enforces_checksum_hex_lowercase_game_and_non_empty_arrays() {
    let bad = r#"
schema_version = 1
plugin = "Test Mod"
plugins = []
checksums = ["0x123", "1a2b3c4d", "0X1a2b3c4d"]
game = "MYTH2"

[meta]
author = "Dev"

[lighting.map.ok01]
darkness = 0.7
"#;
    let res = validate_preset_text(bad, "strict-bad.toml", true);
    assert!(!res.is_ok(mode(true)));
    let msgs: Vec<&str> = res.diagnostics.iter().map(|d| d.message.as_str()).collect();
    assert!(msgs.iter().any(|m| m.contains("lowercase")), "{msgs:?}");
    assert!(
        msgs.iter()
            .any(|m| m.contains("`plugins` to be a non-empty")),
        "{msgs:?}"
    );
    assert_eq!(
        msgs.iter()
            .filter(|m| m.contains("\"0x\" + 8 hex digits"))
            .count(),
        3,
        "{msgs:?}"
    );

    let empty_ck = r#"
schema_version = 1
plugin = "Test Mod"
checksums = []
game = "soulblighter"

[meta]
author = "Dev"

[lighting.map.ok01]
darkness = 0.7
"#;
    let res2 = validate_preset_text(empty_ck, "empty-ck.toml", true);
    assert!(!res2.is_ok(mode(true)));
    assert!(
        res2.diagnostics
            .iter()
            .any(|d| d.message.contains("`checksums` to be a non-empty")),
        "{:?}",
        res2.diagnostics
    );
    assert!(
        res2.diagnostics
            .iter()
            .any(|d| d.message.contains("lowercase")),
        "{:?}",
        res2.diagnostics
    );
}

#[test]
fn tfl_tags_plugins_sidecars_discover_all_locations_and_match_gor_headers() {
    let root = unique_tmp("tfl-tags-plugins");
    let plugins_dir = root.join("plugins");
    let tags_plugins = root.join("tags").join("plugins");
    let tp_presets = tags_plugins.join("presets");
    let tp_lighting = tags_plugins.join("lighting");
    std::fs::create_dir_all(&plugins_dir).unwrap();
    std::fs::create_dir_all(&tp_presets).unwrap();
    std::fs::create_dir_all(&tp_lighting).unwrap();

    let gor_bytes = mandrake_tag::tfl::gor::write_gor(
        "Northern Valley 1.1",
        0,
        Some(0x1357_2468),
        &[mandrake_tag::tfl::gor::GorTagEntry::new(
            "intro",
            FourCC(*b"text"),
            FourCC(*b"nv01"),
            1,
            b"Hello\r".to_vec(),
        )],
    )
    .unwrap();
    let gor_path = tags_plugins.join("north_valley.gor");
    std::fs::write(&gor_path, &gor_bytes).unwrap();

    std::fs::write(
        tags_plugins.join("north_valley.preset.toml"),
        r#"
schema_version = 1
plugin = "north_valley"
game = "tfl"

[meta]
author = "Tester"

[lighting.tfl.map.nv01]
darkness = 0.72
light_intensity = 1.25

[water.tfl.map.nv01]
color_mode = "color"
water_color = [0.12, 0.28, 0.34]
"#,
    )
    .unwrap();

    std::fs::write(
        tags_plugins.join("Northern Valley 1.1.lighting.toml"),
        r#"
[tfl.map.nv02]
darkness = 0.64
"#,
    )
    .unwrap();

    std::fs::write(
        tp_presets.join("scoped_by_checksum.toml"),
        r#"
schema_version = 1
checksums = ["0x13572468"]
game = "tfl"

[meta]
author = "Tester"

[fog.tfl.map.nv01]
opacity = 0.45
color = [0.3, 0.4, 0.5]
"#,
    )
    .unwrap();

    std::fs::write(
        tp_lighting.join("shared_tfl.toml"),
        r#"
[lighting.tfl.map.nv03]
darkness = 0.55
"#,
    )
    .unwrap();

    std::fs::write(
        tags_plugins.join("other_campaign.preset.toml"),
        r#"
[lighting.tfl.map.nv99]
darkness = 0.90
"#,
    )
    .unwrap();

    let active_from_gor = vec![active_plugin_from_path(&gor_path).unwrap()];
    assert_eq!(active_from_gor[0].name, "Northern Valley 1.1");
    assert_eq!(active_from_gor[0].checksum, Some(0x1357_2468));

    let discovered = discover_presets(Game::Tfl, Some(&plugins_dir), None, &active_from_gor);
    assert!(
        discovered.diagnostics.is_empty(),
        "{:?}",
        discovered.diagnostics
    );

    let lighting_maps: BTreeMap<String, f32> = discovered
        .lighting
        .iter()
        .flat_map(|f| f.maps.iter())
        .filter_map(|(k, v)| v.darkness.map(|d| (k.clone(), d)))
        .collect();
    assert_eq!(lighting_maps.get("tfl.nv01"), Some(&0.72));
    assert_eq!(lighting_maps.get("tfl.nv02"), Some(&0.64));
    assert_eq!(lighting_maps.get("tfl.nv03"), Some(&0.55));
    assert!(!lighting_maps.contains_key("tfl.nv99"));

    let fog_opacity = discovered
        .fog
        .iter()
        .find_map(|f| f.maps.get("tfl.nv01").and_then(|l| l.opacity));
    assert_eq!(fog_opacity, Some(0.45));
    assert_eq!(discovered.water.len(), 1);

    let resolved_by_stem = resolve_active_plugins(&["north_valley".to_owned()], Some(&plugins_dir));
    assert_eq!(resolved_by_stem[0].checksum, Some(0x1357_2468));
    let discovered_by_stem =
        discover_presets(Game::Tfl, Some(&plugins_dir), None, &resolved_by_stem);
    assert_eq!(discovered_by_stem.lighting.len(), discovered.lighting.len());
    assert_eq!(discovered_by_stem.fog.len(), discovered.fog.len());

    let same_dir_discovered =
        discover_presets(Game::Tfl, Some(&tags_plugins), None, &active_from_gor);
    assert_eq!(
        same_dir_discovered.lighting.len(),
        discovered.lighting.len()
    );

    std::fs::write(
        plugins_dir.join("north_valley.preset.toml"),
        r#"
[lighting.tfl.map.nv01]
darkness = 0.81
"#,
    )
    .unwrap();
    let layered = discover_presets(Game::Tfl, Some(&plugins_dir), None, &active_from_gor);
    assert_eq!(
        layered
            .lighting
            .last()
            .and_then(|f| f.maps.get("tfl.nv01"))
            .and_then(|l| l.darkness),
        Some(0.81)
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn preset_watch_detects_settled_edits_in_tfl_tags_plugins_and_ignores_gor_binaries() {
    let root = unique_tmp("tfl-preset-watch");
    let plugins_dir = root.join("plugins");
    let tags_plugins = root.join("tags").join("plugins");
    let tp_presets = tags_plugins.join("presets");
    std::fs::create_dir_all(&plugins_dir).unwrap();
    std::fs::create_dir_all(&tp_presets).unwrap();

    let sidecar = tags_plugins.join("valley.preset.toml");
    std::fs::write(&sidecar, "[lighting.tfl.map.nv01]\ndarkness = 0.60\n").unwrap();

    let mut watch = PresetWatch::new(Game::Tfl, Some(&plugins_dir), None);
    let t = std::cell::Cell::new(std::time::Instant::now());
    let step = |watch: &mut PresetWatch| {
        t.set(t.get() + crate::config_watch::INTERVAL);
        watch.poll_at(t.get())
    };

    assert_eq!(step(&mut watch), None);

    std::fs::write(tags_plugins.join("valley.gor"), b"not-a-toml-sidecar").unwrap();
    assert_eq!(step(&mut watch), None);
    assert_eq!(step(&mut watch), None);

    std::fs::write(
        &sidecar,
        "[lighting.tfl.map.nv01]\ndarkness = 0.78\nlight_intensity = 1.4\n",
    )
    .unwrap();
    let f = std::fs::File::options()
        .append(true)
        .open(&sidecar)
        .unwrap();
    f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
        .unwrap();
    assert_eq!(step(&mut watch), None);
    let changed = step(&mut watch).expect("settled sidecar change");
    assert_eq!(
        changed.file_name().and_then(|s| s.to_str()),
        Some("valley.preset.toml")
    );
    assert_eq!(step(&mut watch), None);

    let extra = tp_presets.join("tune.toml");
    std::fs::write(&extra, "[fog.tfl.map.nv01]\nopacity = 0.35\n").unwrap();
    assert_eq!(step(&mut watch), None);
    let added = step(&mut watch).expect("new preset in tags/plugins/presets");
    assert_eq!(
        added.file_name().and_then(|s| s.to_str()),
        Some("tune.toml")
    );

    let conf_path = root.join("mandrake.toml");
    std::fs::write(&conf_path, "[lighting]\n").unwrap();
    let conf_str = conf_path.display().to_string();
    let tfl_str = root.display().to_string();
    let args = <crate::args::Args as clap::Parser>::try_parse_from([
        "mandrake",
        "--tfl-data",
        &tfl_str,
        "--conf",
        &conf_str,
    ])
    .unwrap();
    let active = vec![ActivePlugin::from_name("valley")];
    let initial_presets = discover_presets(Game::Tfl, Some(&plugins_dir), None, &active);
    let initial_cfg =
        crate::lighting::LightingConfig::defaults().with_sidecars(initial_presets.lighting.clone());
    let mut lighting = crate::lighting::resolve_lighting_in(
        Game::Tfl,
        crate::args::Lighting::On,
        &initial_cfg,
        &LightingLayer::default(),
        "nv01",
    );
    assert!(lighting.enabled);
    let initial_tint = lighting.ambient_tint;

    let mut reload = crate::lighting::LightingReload::for_tfl_with_active_plugins(
        &args,
        "nv01",
        plugins_dir.clone(),
        active,
    )
    .unwrap();
    std::fs::write(
        &sidecar,
        "[lighting.tfl.map.nv01]\ndarkness = 0.30\nambient_color = [0.9, 0.8, 0.7]\n",
    )
    .unwrap();
    let f2 = std::fs::File::options()
        .append(true)
        .open(&sidecar)
        .unwrap();
    f2.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(10))
        .unwrap();
    for _ in 0..3 {
        std::thread::sleep(crate::config_watch::INTERVAL);
        reload.poll(&mut lighting);
    }
    assert_ne!(lighting.ambient_tint, initial_tint);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn check_preset_validates_landscape_overrides_and_neutral_landscape_shading() {
    let valid = r#"
schema_version = 1
plugin = "Riverbed & Unlit Pack"

[meta]
author = "Cartographer"

[lighting]
neutral_landscape_shading = false

[lighting.default]
neutral_landscape_shading = false

[lighting.map.01tf]
landscape_tag = "ul01"
neutral_landscape_shading = true

[water.map.01tf]
landscape_file = "colormaps/01tf_bed.256"

[lighting.tfl.map.03di]
landscape_file = "tfl/03di_unlit.256"
neutral_landscape_shading = true

[water.tfl.map.03di]
landscape_tag = "tw03"
"#;
    for strict in [false, true] {
        let res = validate_preset_text(valid, "landscape-ok.preset.toml", strict);
        assert!(
            res.is_ok(mode(strict)) && res.diagnostics.is_empty(),
            "strict={strict}: {:?}",
            res.diagnostics
        );
    }

    for (label, bad_toml) in [
        (
            "lighting_root_tag",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[lighting]\nlandscape_tag = \"ul01\"\n",
        ),
        (
            "lighting_default_file",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[lighting.default]\nlandscape_file = \"a.256\"\n",
        ),
        (
            "water_root_file",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[water]\nlandscape_file = \"a.256\"\n",
        ),
        (
            "lighting_both_keys",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[lighting.map.01tf]\nlandscape_tag = \"ul01\"\nlandscape_file = \"a.256\"\n",
        ),
        (
            "water_both_keys",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[water.map.01tf]\nlandscape_tag = \"ul01\"\nlandscape_file = \"a.256\"\n",
        ),
        (
            "bad_fourcc_spaces",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[lighting.map.01tf]\nlandscape_tag = \"    \"\n",
        ),
        (
            "bad_path_traversal",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[water.map.01tf]\nlandscape_file = \"../escape.256\"\n",
        ),
        (
            "bad_path_windows_dev",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[water.map.01tf]\nlandscape_file = \"sub/COM1.256\"\n",
        ),
        (
            "bad_neutral_type",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[lighting.map.01tf]\nneutral_landscape_shading = \"yes\"\n",
        ),
    ] {
        for strict in [false, true] {
            let res = validate_preset_text(bad_toml, label, strict);
            assert!(
                !res.is_ok(mode(strict)) && res.error_count() >= 1,
                "case `{label}` strict={strict} should fail: {:?}",
                res.diagnostics
            );
        }
    }
}

#[test]
fn embedded_text_tag_presets_handle_nul_cr_mac_roman_size_guard_and_layering() {
    use mandrake_tag::archive_writer::{MonolithTag, write_monolith};
    use mandrake_tag::header::{SBMonoHeader, SBTagHeader, encode_c_string};

    let root = unique_tmp("embedded-preset-tag");
    let plugins_dir = root.join("plugins");
    let config_dir = root.join("config");
    let synced_dir = config_dir.join("presets").join("synced");
    let local_presets_dir = config_dir.join("presets");
    std::fs::create_dir_all(&plugins_dir).unwrap();
    std::fs::create_dir_all(&synced_dir).unwrap();
    std::fs::create_dir_all(&local_presets_dir).unwrap();

    let mut embedded_payload = Vec::new();
    embedded_payload.extend_from_slice(b"schema_version = 1\r[meta]\rauthor = \"Ren");
    embedded_payload.push(0x8e);
    embedded_payload.extend_from_slice(
        b"\"\r[lighting.map.em01]\rdarkness = 0.45\rlandscape_tag = \"em25\"\r[lighting.map.em02]\rlandscape_file = \"ignored.256\"\r[water.map.em01]\rturbidity = 1.6\r",
    );
    embedded_payload.push(0);
    embedded_payload.extend_from_slice(b"TRAILING GARBAGE THAT MUST NOT PARSE");

    let mono_hdr = SBMonoHeader {
        r#type: 1,
        version: 1,
        name: encode_c_string("Embedded Map Pack"),
        description: [0; 64],
        entry_tag_count: 0,
        tag_list_count: 0,
        checksum: [0xde, 0xad, 0xbe, 0xef],
        flags: 0,
        size: 0,
        header_checksum: [0; 4],
        padding: [0; 4],
        signature: SBMonoHeader::SIG_MTH2,
    };
    let text_tag = MonolithTag {
        header: SBTagHeader {
            identifier: 0,
            flags: 0,
            tag_type_idx: 0,
            name: encode_c_string("mandrake.preset.toml"),
            tag_type: FourCC(*b"text"),
            tag_id: FourCC(*b"mpre"),
            tag_data_offset: 0,
            tag_data_size: embedded_payload.len() as i32,
            user_data: 0,
            version: 1,
            destination: 0,
            owner_index: 0,
            signature: SBTagHeader::SIGNATURE,
        },
        data: embedded_payload,
    };
    let plugin_bytes = write_monolith(&mono_hdr, &[], &[text_tag]).unwrap();
    std::fs::write(plugins_dir.join("EmbeddedMod"), &plugin_bytes).unwrap();

    std::fs::write(
        synced_dir.join("synced.preset.toml"),
        "plugin = \"EmbeddedMod\"\n[lighting.map.em01]\ndarkness = 0.30\nlight_intensity = 0.70\n",
    )
    .unwrap();

    let active = resolve_active_plugins(&["EmbeddedMod".to_owned()], Some(&plugins_dir));
    assert_eq!(active[0].checksum, Some(0xdead_beef));

    let step1 = discover_presets(Game::Myth2, Some(&plugins_dir), Some(&config_dir), &active);
    assert!(
        step1.diagnostics.for_lighting().iter().any(|d| d
            .message
            .contains("not supported in embedded plugin presets")),
        "embedded landscape_file must emit warning diagnostic: {:?}",
        step1.diagnostics
    );
    let cfg1 = crate::lighting::LightingConfig::defaults().with_sidecars(step1.lighting);
    let layer1 = cfg1.resolved_map_layer_in(
        Game::Myth2,
        "em01",
        "em01",
        &crate::lighting::LightingLayer::default(),
    );
    assert_eq!(
        layer1.darkness,
        Some(0.45),
        "embedded preset overrides synced"
    );
    assert_eq!(
        layer1.light_intensity,
        Some(0.70),
        "synced key not in embedded survives"
    );
    assert_eq!(
        layer1.landscape,
        Some(crate::landscape_override::LandscapeSource::Tag(FourCC(
            *b"em25"
        )))
    );

    std::fs::write(
        plugins_dir.join("EmbeddedMod.preset.toml"),
        "[lighting.map.em01]\ndarkness = 0.60\n",
    )
    .unwrap();
    let step2 = discover_presets(Game::Myth2, Some(&plugins_dir), Some(&config_dir), &active);
    let cfg2 = crate::lighting::LightingConfig::defaults().with_sidecars(step2.lighting);
    assert_eq!(
        cfg2.resolved_map_layer_in(
            Game::Myth2,
            "em01",
            "em01",
            &crate::lighting::LightingLayer::default(),
        )
        .darkness,
        Some(0.60),
        "filesystem plugin-bundled sidecar overrides embedded preset"
    );

    std::fs::write(
        local_presets_dir.join("user_override.preset.toml"),
        "plugin = \"EmbeddedMod\"\n[lighting.map.em01]\ndarkness = 0.75\n",
    )
    .unwrap();
    let step3 = discover_presets(Game::Myth2, Some(&plugins_dir), Some(&config_dir), &active);
    let cfg3 = crate::lighting::LightingConfig::defaults().with_sidecars(step3.lighting);
    assert_eq!(
        cfg3.resolved_map_layer_in(
            Game::Myth2,
            "em01",
            "em01",
            &crate::lighting::LightingLayer::default(),
        )
        .darkness,
        Some(0.75),
        "user <config_dir>/presets sidecar overrides filesystem plugin sidecar and embedded preset"
    );

    let mut lied_bytes = write_monolith(
        &mono_hdr,
        &[],
        &[MonolithTag {
            header: SBTagHeader {
                identifier: 0,
                flags: 0,
                tag_type_idx: 0,
                name: encode_c_string("mandrake.preset.toml"),
                tag_type: FourCC(*b"text"),
                tag_id: FourCC(*b"huge"),
                tag_data_offset: 0,
                tag_data_size: 4,
                user_data: 0,
                version: 1,
                destination: 0,
                owner_index: 0,
                signature: SBTagHeader::SIGNATURE,
            },
            data: b"test".to_vec(),
        }],
    )
    .unwrap();
    let lied_size = (MAX_PRESET_FILE_BYTES as i32) + 16;
    let tag_size_off = SBMonoHeader::SIZE + 0x30;
    lied_bytes[tag_size_off..tag_size_off + 4].copy_from_slice(&lied_size.to_be_bytes());
    let lied_archive = TagArchive::from_bytes(lied_bytes).unwrap();
    let mut oversized_presets = PluginPresets::default();
    load_embedded_presets_from_archive(
        Game::Myth2,
        &lied_archive,
        "OversizedMod",
        &active,
        &mut oversized_presets,
    );
    assert!(oversized_presets.lighting.is_empty());
    assert!(
        oversized_presets
            .diagnostics
            .common
            .iter()
            .any(|d| d.message.contains("exceeds maximum size")),
        "{:?}",
        oversized_presets.diagnostics.common
    );

    let tfl_tags_plugins = root.join("tags").join("plugins");
    std::fs::create_dir_all(&tfl_tags_plugins).unwrap();
    let gor_bytes = mandrake_tag::tfl::gor::write_gor(
        "TFL Embedded Campaign",
        0,
        Some(0x2468_ace0),
        &[mandrake_tag::tfl::gor::GorTagEntry::new(
            "mandrake.preset.toml",
            FourCC(*b"text"),
            FourCC(*b"tpre"),
            1,
            b"game = \"tfl\"\r\n[lighting.tfl.map.tf01]\r\ndarkness = 0.52\r\n\0".to_vec(),
        )],
    )
    .unwrap();
    let gor_path = tfl_tags_plugins.join("tfl_embedded.gor");
    std::fs::write(&gor_path, &gor_bytes).unwrap();
    let tfl_active = vec![active_plugin_from_path(&gor_path).unwrap()];
    let tfl_discovered = discover_presets(Game::Tfl, Some(&plugins_dir), None, &tfl_active);
    assert!(
        tfl_discovered.diagnostics.is_empty(),
        "{:?}",
        tfl_discovered.diagnostics
    );
    assert_eq!(
        tfl_discovered
            .lighting
            .first()
            .and_then(|f| f.maps.get("tfl.tf01"))
            .and_then(|l| l.darkness),
        Some(0.52)
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn resolve_ci_subdir_preserves_on_disk_casing_prefers_exact_and_falls_back() {
    let root = unique_tmp("resolve-ci-subdir");
    std::fs::create_dir_all(&root).unwrap();

    assert_eq!(
        resolve_ci_subdir(&root, "enhancements"),
        root.join("enhancements")
    );

    let mixed = root.join("Enhancements");
    std::fs::create_dir(&mixed).unwrap();
    assert_eq!(resolve_ci_subdir(&root, "enhancements"), mixed);

    let exact = root.join("enhancements");
    if std::fs::create_dir(&exact).is_ok() {
        assert_eq!(resolve_ci_subdir(&root, "enhancements"), exact);
    }

    let _ = std::fs::remove_dir_all(&root);
}
