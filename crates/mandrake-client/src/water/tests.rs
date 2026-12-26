#[cfg(not(target_arch = "wasm32"))]
use super::bed::{Hash64, read_cache_in, write_cache_in};
use super::config::{
    DEFAULT_WATER_TOML, align_with_sun, apply_water_layer_for, load_with_presets_and_swap,
    merge_in, parse_water_table_with_origin, resolve_map_landscape_info,
};
use super::ripples_input::{RippleSources, UNIT_CHURN, UNIT_WAKE};
use crate::landscape_override::{LandscapeSource, PresetOrigin};
use crate::world_view::{ViewUnit, WorldView};
use mandrake_common::FourCC;
use mandrake_tag::tfl::Game;
use mandrake_view::water::WaterSettings;
use std::path::Path;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn cache_round_trips_and_rejects_another_key() {
    let dir = std::env::temp_dir().join(format!("m2-water-bed-{}", std::process::id()));
    let changes = vec![(3u32, 7u8), (10, 200)];
    write_cache_in(&dir, 0xabcd, &changes);
    assert_eq!(read_cache_in(&dir, 0xabcd, 11), Some(changes));
    assert_eq!(read_cache_in(&dir, 0xabce, 11), None);
    assert_eq!(
        read_cache_in(&dir, 0xabcd, 10),
        None,
        "an offset past the map"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn hash_changes_with_any_byte() {
    let mut b = vec![1u8; 77];
    let key = |b: &[u8]| {
        let mut h = Hash64::default();
        h.bytes(b);
        h.0
    };
    let a = key(&b);
    for i in [0, 8, 70, 76] {
        b[i] = 2;
        assert_ne!(a, key(&b), "{i}");
        b[i] = 1;
    }
}

fn unit(id: u32, position: [f32; 3]) -> ViewUnit {
    ViewUnit {
        id,
        archetype: FourCC::new(*b"wam1"),
        team: 0,
        selected: false,
        position,
        engine_facing: 0,
        state_slot: mandrake_tag::MonsterSequenceSlot(0),
        still: true,
        health: 1.0,
        max_health: 1.0,
        object: None,
        monster: None,
        colour_row: None,
        pick: None,
    }
}

#[test]
fn a_unit_disturbs_the_water_as_it_moves() {
    let mut sources = RippleSources::default();
    let mut world = WorldView {
        units: vec![unit(7, [1.0, 0.0, 1.0])],
        ..WorldView::default()
    };
    assert!(
        sources.gather(&world, &[]).is_empty(),
        "no last position yet"
    );
    world.units[0].position = [1.25, 0.0, 1.0];
    let d = sources.gather(&world, &[]);
    assert_eq!(d.len(), 1);
    assert!((d[0].amount - UNIT_WAKE * 0.25).abs() < 1e-6);
    assert!((d[0].velocity[0] - 0.25).abs() < 1e-6);
    assert_eq!(d[0].velocity[1], 0.0);
    assert!((d[0].churn - UNIT_CHURN * 0.25).abs() < 1e-6);
    assert!(sources.gather(&world, &[]).is_empty(), "standing still");
    world.units[0].position = [9.0, 0.0, 1.0];
    assert!(
        sources.gather(&world, &[]).is_empty(),
        "a jump is no movement"
    );
}

#[test]
fn align_with_sun_fills_default_and_respects_explicit_light_direction() {
    let sun = crate::lighting::DirectionalSun {
        elevation: 14.0,
        azimuth: -134.3,
        color: [1.0, 0.56, 0.24],
        intensity: 0.65,
        shadow_strength: 0.60,
        softness: crate::lighting::DEFAULT_SUN_SOFTNESS,
    };
    let mut s = WaterSettings::default();
    align_with_sun(&mut s, None);
    assert_eq!(s.light_direction, None);
    assert!(!s.sun_aligned_light);

    align_with_sun(&mut s, Some(sun));
    assert_eq!(s.light_direction, Some(sun.direction()));
    assert!(s.sun_aligned_light);

    align_with_sun(&mut s, None);
    assert_eq!(s.light_direction, None);
    assert!(!s.sun_aligned_light);

    let mut explicit = WaterSettings {
        light_direction: Some([0.0, 1.0, 0.0]),
        ..Default::default()
    };
    align_with_sun(&mut explicit, Some(sun));
    assert_eq!(explicit.light_direction, Some([0.0, 1.0, 0.0]));
    assert!(!explicit.sun_aligned_light);
}

#[test]
fn default_water_toml_matches_settings_defaults_and_parses_phase1_keys() {
    let (layer, diags) = parse_water_table_with_origin(
        &DEFAULT_WATER_TOML,
        "mandrake.default.toml",
        PresetOrigin::Filesystem(None),
    );
    assert!(diags.is_empty(), "{diags:?}");

    let mut from_shipped = WaterSettings::default();
    apply_water_layer_for(&layer, &mut from_shipped, Game::Myth2, Some("00tm"));
    assert_eq!(from_shipped, WaterSettings::default());

    let mut custom = WaterSettings::default();
    merge_in(
        &mut custom,
        "caustics = false\ncaustics_strength = 0.85\nsubsurface_scattering = 0.72\nssr = false\nssr_strength = 1.25\nchoppiness = 1.40\nswell_height = 0.32\nswell_wavelength = 15.5\nswell_steepness = 0.62\nshore_waves = 0.35\nfoam = false\nfoam_strength = 1.35\nflow = false\nflow_speed = 0.55\n",
        "test.toml",
        Game::Myth2,
        None,
    );
    assert!(!custom.caustics);
    assert!((custom.caustics_strength - 0.85).abs() < 1e-6);
    assert!((custom.subsurface_scattering - 0.72).abs() < 1e-6);
    assert!(!custom.ssr);
    assert!((custom.ssr_strength - 1.25).abs() < 1e-6);
    assert!((custom.choppiness - 1.40).abs() < 1e-6);
    assert!((custom.swell_height - 0.32).abs() < 1e-6);
    assert!((custom.swell_wavelength - 15.5).abs() < 1e-6);
    assert!((custom.swell_steepness - 0.62).abs() < 1e-6);
    assert!((custom.shore_waves - 0.35).abs() < 1e-6);
    assert!(!custom.foam);
    assert!((custom.foam_strength - 1.35).abs() < 1e-6);
    assert!(!custom.flow);
    assert!((custom.flow_speed - 0.55).abs() < 1e-6);

    let (bad_layer, bad_diags) = parse_water_table_with_origin(
        "swell_height = -0.1\nswell_wavelength = 1.2\nswell_steepness = 1.4\nshore_waves = -0.2\n",
        "bad.toml",
        PresetOrigin::Filesystem(None),
    );
    assert_eq!(bad_diags.len(), 4, "{bad_diags:?}");
    let mut unchanged = WaterSettings::default();
    apply_water_layer_for(&bad_layer, &mut unchanged, Game::Myth2, None);
    assert_eq!(unchanged, WaterSettings::default());
}

#[test]
fn water_landscape_keys_validate_layer_and_default_river_bed_off_when_swapped() {
    let parse_with_diags = |src: &str, origin: PresetOrigin<'_>| {
        let (layer, diags) = parse_water_table_with_origin(src, "test.toml", origin);
        let msgs: Vec<String> = diags.into_iter().map(|d| d.message).collect();
        (layer, msgs)
    };

    let (_, root_err) =
        parse_with_diags("landscape_tag = \"wt01\"\n", PresetOrigin::Filesystem(None));
    assert_eq!(root_err.len(), 1);
    assert!(root_err[0].contains("only allowed in a [water.map.<mesh tag>]"));

    let (_, both_err) = parse_with_diags(
        "[map.01tf]\nlandscape_tag = \"wt01\"\nlandscape_file = \"bed.256\"\n",
        PresetOrigin::Filesystem(None),
    );
    assert_eq!(both_err.len(), 1);
    assert!(both_err[0].contains("cannot set both"));

    let (embedded_layer, emb_diags) = parse_with_diags(
        "[map.01tf]\nlandscape_file = \"bed.256\"\nturbidity = 1.4\n",
        PresetOrigin::EmbeddedTag,
    );
    assert_eq!(emb_diags.len(), 1);
    assert!(emb_diags[0].contains("not supported in embedded plugin presets"));
    assert!(embedded_layer.maps["01tf"].landscape.is_none());
    let mut emb_settings = WaterSettings::default();
    apply_water_layer_for(
        &embedded_layer,
        &mut emb_settings,
        Game::Myth2,
        Some("01tf"),
    );
    assert!((emb_settings.turbidity - 1.4).abs() < 1e-6);

    let base_dir = Path::new("sidecars");
    let (sidecar_a, diags_a) = parse_with_diags(
        "river_bed = true\n[map.01tf]\nlandscape_tag = \"wt01\"\n[tfl.map.03di]\nlandscape_tag = \"tw03\"\nriver_bed = true\n",
        PresetOrigin::Filesystem(Some(base_dir)),
    );
    assert!(diags_a.is_empty(), "{diags_a:?}");

    let (sidecar_b, diags_b) = parse_with_diags(
        "[map.01tf]\nlandscape_file = \"beds/01tf.256\"\n",
        PresetOrigin::Filesystem(Some(base_dir)),
    );
    assert!(diags_b.is_empty(), "{diags_b:?}");

    let info_m2 = resolve_map_landscape_info(
        None,
        true,
        Game::Myth2,
        "01tf",
        &[sidecar_a.clone(), sidecar_b.clone()],
    );
    assert_eq!(
        info_m2.landscape,
        Some(LandscapeSource::File {
            base_dir: Some(base_dir.to_path_buf()),
            rel_path: "beds/01tf.256".to_owned(),
        })
    );
    assert!(!info_m2.explicit_map_river_bed);

    let swapped_settings = load_with_presets_and_swap(
        None,
        true,
        Game::Myth2,
        "01tf",
        &[sidecar_a.clone(), sidecar_b.clone()],
        true,
    );
    assert!(
        !swapped_settings.river_bed,
        "water-swapped landscape must default river_bed to false when omitted in [water.map.<mesh>]"
    );

    let lighting_only_swap_settings = load_with_presets_and_swap(
        None,
        true,
        Game::Myth2,
        "01tf",
        &[sidecar_a.clone(), sidecar_b],
        false,
    );
    assert!(
        lighting_only_swap_settings.river_bed,
        "lighting-only landscape swap keeps river_bed = true"
    );

    let explicit_river_bed_settings =
        load_with_presets_and_swap(None, true, Game::Tfl, "03di", &[sidecar_a], true);
    assert!(
        explicit_river_bed_settings.river_bed,
        "explicit river_bed = true in [water.tfl.map.<mesh>] must win even when water swapped the landscape"
    );
}
