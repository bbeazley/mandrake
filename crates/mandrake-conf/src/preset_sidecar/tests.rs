use std::path::Path;

use mandrake_common::FourCC;
use mandrake_tag::tfl::Game;

use crate::toml_patch::{Value, shipped_table, toml_string};

use super::*;

#[test]
fn plugin_name_matching_stems_and_checksum_helpers() {
    assert_eq!(non_numeric_stem("FallenLevels.gor"), Some("FallenLevels"));
    assert_eq!(non_numeric_stem("Campaign.tag"), Some("Campaign"));
    assert_eq!(non_numeric_stem("TSG v1.4"), None);
    assert_eq!(non_numeric_stem("Patch 1.8.5"), None);
    assert_eq!(non_numeric_stem(""), None);

    assert!(plugin_name_matches("FallenLevels", "FallenLevels.gor"));
    assert!(plugin_name_matches("fallenlevels.gor", "FALLENLEVELS"));
    assert!(plugin_name_matches("TSG v1.4", "tsg v1.4"));
    assert!(!plugin_name_matches("TSG v1", "TSG v1.4"));
    assert!(!plugin_name_matches("", "Plugin"));

    assert_eq!(parse_checksum_hex("0x1a2b3c4d"), Some(0x1a2b_3c4d));
    assert_eq!(parse_checksum_hex("0X1A2B"), Some(0x0000_1a2b));
    assert_eq!(parse_checksum_hex("1a2b3c4d"), Some(0x1a2b_3c4d));
    assert_eq!(parse_checksum_hex("0x"), None);
    assert_eq!(parse_checksum_hex("1a2b"), None);
    assert_eq!(parse_checksum_hex("0xzzzzzzzz"), None);

    assert!(is_strict_checksum_hex("0x1a2b3c4d"));
    assert!(!is_strict_checksum_hex("0X1a2b3c4d"));
    assert!(!is_strict_checksum_hex("1a2b3c4d"));
    assert!(!is_strict_checksum_hex("0x1a2b"));

    assert_eq!(
        normalize_preset_line_endings("a = 1\r\nb = 2\rc = 3\n"),
        "a = 1\nb = 2\nc = 3\n"
    );
}

#[test]
fn fourcc_mac_roman_accepts_non_ascii_mac_roman_and_rejects_invalid() {
    assert_eq!(parse_fourcc_mac_roman("cr01"), Ok(FourCC(*b"cr01")));
    let ghol = FourCC([b'g', b'h', 0xbf, b'l']);
    let ghol_str = mandrake_common::mac_roman::decode(&ghol.0);
    assert_eq!(ghol_str, "ghøl");
    assert_eq!(parse_fourcc_mac_roman(&ghol_str), Ok(ghol));

    let tm = FourCC([b'N', b'A', b'Z', 0xaa]);
    let tm_str = mandrake_common::mac_roman::decode(&tm.0);
    assert_eq!(parse_fourcc_mac_roman(&tm_str), Ok(tm));

    for bad in [
        "", "abc", "abcde", "    ", "\t   ", "ab\x07c", "ab\x7fc", "a🦀bc", "a日bc",
    ] {
        assert!(
            parse_fourcc_mac_roman(bad).is_err(),
            "expected `{bad:?}` to fail Mac Roman FourCC check"
        );
    }
}

#[test]
fn mac_roman_fourcc_table_keys_pass_normal_and_strict_across_all_sections() {
    let ghol = FourCC([b'g', b'h', 0xbf, b'l']);
    let tm = FourCC([b'n', b'a', b'z', 0xaa]);
    let toml = r#"
schema_version = 1
plugin = "Mac Roman Mod"
checksums = ["0x1a2b3c4d"]
game = "myth2"

[meta]
author = "Cartographer"

[lighting.map."GHøL"]
darkness = 0.78
landscape_tag = "naz™"

[fog.map."ghøl"]
opacity = 0.42
falloff = 0.25

[water.map."ghøl"]
turbidity = 1.4
landscape_tag = "ghøl"

[projectile_lighting.proj."ghøl"]
color = [1.0, 0.5, 0.2]
radius = 11.0
intensity = 1.5

[projectile_lighting.ligh."naz™"]
intensity = 2.0
"#;

    for mode in [PresetValidationMode::Normal, PresetValidationMode::Strict] {
        let res = validate_preset_text(toml, "mac-roman.preset.toml", mode);
        assert!(res.is_ok(mode), "mode={mode:?}: {:?}", res.diagnostics);
    }

    let (parsed, diags) = parse_preset_file(toml, "mac-roman.preset.toml");
    assert!(diags.is_empty(), "{diags:?}");
    let lit = parsed
        .lighting
        .maps
        .get("ghøl")
        .expect("lowercased ASCII + ø preserved");
    assert_eq!(lit.darkness, Some(0.78));
    assert_eq!(lit.landscape, Some(LandscapeSource::Tag(tm)));
    assert_eq!(
        parsed.fog.maps.get("ghøl").and_then(|f| f.opacity),
        Some(0.42)
    );
    assert!(parsed.water.has_map(Game::Myth2, "ghøl"));
    assert_eq!(
        parsed
            .projectile_lighting
            .myth2
            .proj
            .get(&ghol)
            .and_then(|p| p.radius),
        Some(11.0)
    );
    assert_eq!(
        parsed
            .projectile_lighting
            .myth2
            .ligh
            .get(&tm)
            .and_then(|p| p.intensity),
        Some(2.0)
    );
}

#[test]
fn f32_overflow_1e100_is_rejected_across_all_float_and_array_fields() {
    let cases = [
        (
            "fog_base_overflow",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[fog.map.cr01]\nbase = 1e100\n",
        ),
        (
            "fog_speed_neg_overflow",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[fog.map.cr01]\nspeed = -1e100\n",
        ),
        (
            "fog_falloff_overflow",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[fog.map.cr01]\nfalloff = 1e100\n",
        ),
        (
            "fog_patch_size_overflow",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[fog.map.cr01]\npatch_size = 1e100\n",
        ),
        (
            "fog_opacity_rounds_to_one",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[fog.map.cr01]\nopacity = 0.999999999\n",
        ),
        (
            "water_turbidity_overflow",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[water.map.cr01]\nturbidity = 1e100\n",
        ),
        (
            "water_swell_wavelength_overflow",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[water.map.cr01]\nswell_wavelength = 1e100\n",
        ),
        (
            "water_triple_overflow",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[water.map.cr01]\npure_absorption = [0.4, 1e100, 0.02]\n",
        ),
        (
            "water_light_fallback_overflow",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[water.map.cr01]\nlight_fallback = [25.0, 1e100]\n",
        ),
        (
            "proj_blast_lifetime_overflow",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[projectile_lighting.proj.dwco]\nblast_lifetime = 1e100\n",
        ),
        (
            "proj_blast_ambient_lifetime_overflow",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[projectile_lighting.proj.dwco]\nblast_ambient_lifetime = 1e100\n",
        ),
        (
            "proj_shockwave_strength_overflow",
            "schema_version = 1\nplugin = \"P\"\n[meta]\nauthor = \"A\"\n[projectile_lighting.proj.dwco]\nshockwave_strength = 1e100\n",
        ),
    ];

    for (label, toml) in cases {
        for mode in [PresetValidationMode::Normal, PresetValidationMode::Strict] {
            let res = validate_preset_text(toml, label, mode);
            assert!(
                !res.is_ok(mode) && res.error_count() >= 1,
                "case `{label}` mode={mode:?} must reject f32 overflow: {:?}",
                res.diagnostics
            );
        }
    }
}

#[test]
fn landscape_rel_path_validates_dot256_extension_traversal_and_windows_devices() {
    for good in [
        "riverbed.256",
        "RIVERBED.256",
        "colormaps/01tf_unpainted.256",
        "a/b/c/land.raw.256",
        "cone.256",
        "com10.256",
    ] {
        assert_eq!(validate_landscape_rel_path(good), Ok(()), "{good}");
    }

    for bad in [
        "",
        ".256",
        "sub/.256",
        "riverbed.png",
        "colormaps/01tf_unpainted.raw",
        "colormaps",
        " riverbed.256",
        "riverbed.256 ",
        "/abs/riverbed.256",
        "sub\\riverbed.256",
        "C:/riverbed.256",
        "sub:stream.256",
        "../escape.256",
        "sub/../escape.256",
        "./here.256",
        "sub/./here.256",
        "sub//empty.256",
        "sub/\x00bad.256",
        "sub/\x7fbad.256",
        "CON",
        "con.256",
        "sub/PRN.256",
        "aux.256",
        "NUL.256",
        "sub/com1.256",
        "sub/LPT9.256",
    ] {
        assert!(
            validate_landscape_rel_path(bad).is_err(),
            "expected `{bad:?}` to be rejected"
        );
    }
}

#[test]
fn normal_vs_strict_validation_and_embedded_origin_rules() {
    let valid_all_water = r#"
schema_version = 1
plugins = ["Tarn Mod"]
checksums = ["0x1a2b3c4d"]
game = "tfl"

[meta]
author = "Water Author"
version = "1.0"
notes = "Covers water, lighting, fog, projectiles"
homepage = "https://tain.totalcodex.net"

[lighting]
neutral_landscape_shading = true

[lighting.default]
sun_softness = 1.25

[lighting.tfl.map.03di]
darkness = 0.72
ambient_color = [0.4, 0.5, 0.65]
light_intensity = 0.9
sun_elevation = 24.0
sun_azimuth = -130.0
sun_color = [1.0, 0.85, 0.65]
sun_intensity = 0.8
sun_shadow_strength = 0.55
sun_softness = 1.1
landscape_file = "tfl/03di_unlit.256"

[fog.tfl.map.03di]
opacity = 0.45
falloff = 0.25
base = -0.5
color = [0.3, 0.35, 0.4]
patchiness = 0.65
patch_size = 5.5
speed = 0.3
coverage = 0.5
softness = 0.45

[water.tfl.map.03di]
physical = true
color_mode = "color"
water_color = [0.08, 0.14, 0.16]
color_scale = 1.0
color_radius = 4.0
pure_absorption = [0.45, 0.07, 0.02]
dissolved_absorption = [0.05, 0.02, 0.01]
turbidity = 1.2
turbidity_absorption = 0.05
backscatter_ratio = 0.019
scatter_tint = true
subsurface_scattering = 0.45
caustics = true
caustics_strength = 0.5
refraction = true
refraction_strength = 1.0
ripples = true
ripple_strength = 1.0
ripple_damping = 0.8
wind_ripples = true
ripple_wind_scale = 1.5
ripple_calm = 2.8
ripple_min_wavelength = 0.03
ripple_max_wavelength = 16.0
choppiness = 1.15
swell_height = 0.18
swell_wavelength = 12.0
swell_steepness = 0.45
shore_waves = 1.0
gusts = true
gust_scale = 12.0
gust_strength = 0.7
gust_speed = 0.5
shelter = true
flow = true
flow_speed = 0.35
river_bed = false
bed_blur = 0.25
reflection_strength = 1.0
reflection_distortion = 1.0
reflection_blur = 0.05
ssr = true
ssr_strength = 1.0
specular = 0.25
shininess = 64.0
sheen_tint = 0.0
glint_sparkle = 0.25
glint_facet = 0.03
glint_lifetime = 1.2
glint_size = 1.5
light_fit_min_r2 = 0.5
light_fallback = "off"
light_direction = [0.3, 0.8, -0.5]
shore_swash = 1.0
min_depth = 0.03
foam = true
foam_strength = 1.0
wet_sand = true
wet_height = 0.1
wet_darken = 0.35
wet_specular = 0.5
wet_distance = 1.5
landscape_tag = "tw03"

[projectile_lighting.tfl.proj.03fb]
enabled = true
color = [1.0, 0.55, 0.2]
radius = 12.0
intensity = -1.5
daytime_intensity = -0.4
flicker = 0.2
glow = "magic"
spark_style = "arcane"
blast_color = [0.4, 0.6, 1.0]
blast_radius = 16.0
blast_intensity = 2.0
blast_lifetime = 0.6
blast_sparks = true
blast_spark_style = "electric"
blast_shockwave = true
shockwave_radius = 10.0
shockwave_strength = 3.0
blast_ambient_darkness = 0.4
blast_ambient_color = [0.4, 0.5, 0.8]
blast_ambient_lifetime = 1.5
"#;

    let strict_ok = validate_preset_toml_strict(valid_all_water, "tfl-full.preset.toml");
    assert!(strict_ok.is_valid_strict(), "{:?}", strict_ok.diagnostics);

    let legacy_shorthand = r#"
schema_version = 2
game = "Soulblighter"
checksums = ["1a2b3c4d"]
future_key = 42

[map.cr01]
darkness = 0.65
"#;
    let normal_res = validate_preset_text(
        legacy_shorthand,
        "legacy.toml",
        PresetValidationMode::Normal,
    );
    assert!(normal_res.is_valid_normal(), "{:?}", normal_res.diagnostics);
    assert!(normal_res.warning_count() >= 2);

    let strict_res = validate_preset_text(
        legacy_shorthand,
        "legacy.toml",
        PresetValidationMode::Strict,
    );
    assert!(!strict_res.is_valid_strict());
    assert!(
        strict_res.error_count() >= 4,
        "{:?}",
        strict_res.diagnostics
    );

    let embedded_toml = r#"
schema_version = 1
plugin = "Embedded Mod"

[meta]
author = "Builder"

[lighting.map.em01]
darkness = 0.5
landscape_file = "ignored.256"
"#;
    let (parsed_emb, emb_diags) = parse_preset_file_with_origin(
        embedded_toml,
        "plugin:text:mandrake.preset.toml",
        PresetOrigin::EmbeddedTag,
    );
    assert_eq!(
        parsed_emb
            .lighting
            .maps
            .get("em01")
            .and_then(|l| l.darkness),
        Some(0.5)
    );
    assert_eq!(
        parsed_emb
            .lighting
            .maps
            .get("em01")
            .and_then(|l| l.landscape.clone()),
        None
    );
    assert!(
        emb_diags.lighting.iter().any(|d| d
            .message
            .contains("not supported in embedded plugin presets")),
        "{emb_diags:?}"
    );
}

#[test]
fn shipped_default_conf_sections_parse_with_zero_diagnostics() {
    let (_, light_diags) =
        parse_lighting_table(&shipped_table(&["lighting"]), "mandrake.default.toml");
    assert!(light_diags.is_empty(), "{light_diags:?}");

    let (_, fog_diags) = parse_fog_table(&shipped_table(&["fog"]), "mandrake.default.toml");
    assert!(fog_diags.is_empty(), "{fog_diags:?}");

    let (_, water_diags) = parse_water_table(&shipped_table(&["water"]), "mandrake.default.toml");
    assert!(water_diags.is_empty(), "{water_diags:?}");

    let (_, proj_diags) = parse_projectile_lighting_table(
        &shipped_table(&["projectile_lighting"]),
        "mandrake.default.toml",
    );
    assert!(proj_diags.is_empty(), "{proj_diags:?}");

    let base_dir = Path::new("/presets");
    let (lit_file, d2) = parse_lighting_table_with_origin(
        "[map.01tf]\nlandscape_file = \"sub/unlit.256\"\n",
        "local.toml",
        PresetOrigin::Filesystem(Some(base_dir)),
    );
    assert!(d2.is_empty(), "{d2:?}");
    assert_eq!(
        lit_file.maps.get("01tf").and_then(|l| l.landscape.clone()),
        Some(LandscapeSource::File {
            base_dir: Some(base_dir.to_path_buf()),
            rel_path: "sub/unlit.256".to_owned(),
        })
    );
}

#[test]
fn format_preserving_preset_patch_preserves_comments_and_multi_map_tables() {
    let original = "\
# Hand-authored multi-map preset
schema_version = 1
plugin = \"Two Maps\"

[meta]
author = \"Author One\"
notes = \"Keep me\"

# Map 1 comment
[lighting.map.CR01]
darkness = 0.8000 # inline comment
ambient_color = [0.3000, 0.4000, 0.5500]
sun_softness = 1.200

# Map 2 comment (untouched)
[lighting.map.19it]
darkness = 0.6200
light_intensity = 1.1500

[projectile_lighting.proj.dwco]
intensity = 1.4
";

    let renamed = rename_preset_header_ci(original, &["lighting", "map"], "cr01").unwrap();
    assert!(renamed.contains("[lighting.map.cr01]"));
    assert!(!renamed.contains("[lighting.map.CR01]"));

    let patched_root =
        patch_preset_table_values(&renamed, &[], &[("game", Value::from("myth2"))], &[]).unwrap();
    let patched_meta = patch_preset_table(
        &patched_root,
        &["meta"],
        &[
            ("author", toml_string("Author Two")),
            ("version", toml_string("2.0")),
        ],
        &["notes"],
    )
    .unwrap();
    let patched_cr01 = patch_preset_table(
        &patched_meta,
        &["lighting", "map", "cr01"],
        &[
            ("darkness", "0.7200".to_owned()),
            ("landscape_tag", toml_string("ul01")),
        ],
        &["sun_softness"],
    )
    .unwrap();
    let with_fog = patch_preset_table(
        &patched_cr01,
        &["fog", "map", "cr01"],
        &[
            ("opacity", "0.4500".to_owned()),
            ("falloff", "0.2500".to_owned()),
        ],
        &[],
    )
    .unwrap();

    assert!(with_fog.contains("# Hand-authored multi-map preset"));
    assert!(with_fog.contains("# Map 1 comment"));
    assert!(with_fog.contains("darkness = 0.7200 # inline comment"));
    assert!(with_fog.contains("# Map 2 comment (untouched)"));
    assert!(with_fog.contains("[lighting.map.19it]\ndarkness = 0.6200\nlight_intensity = 1.1500"));
    assert!(with_fog.contains("[projectile_lighting.proj.dwco]\nintensity = 1.4"));
    assert!(!with_fog.contains("sun_softness"));
    assert!(!with_fog.contains("notes ="));
    assert!(has_preset_table(&with_fog, &["fog", "map", "cr01"], false));

    let strict = validate_preset_toml_strict(&with_fog, "patched.preset.toml");
    assert!(strict.is_valid_strict(), "{:?}", strict.diagnostics);

    let removed_fog = remove_preset_table(&with_fog, &["fog", "map", "cr01"], false).unwrap();
    assert!(!has_preset_table(
        &removed_fog,
        &["fog", "map", "cr01"],
        false
    ));
    assert!(has_preset_table(
        &removed_fog,
        &["lighting", "map", "19it"],
        false
    ));
}
