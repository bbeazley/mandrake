use super::config::{DEFAULT_FOG_TOML, FogConfig, FogLayer, FogSettings, load_file};
use super::*;
use crate::conf::layered::{Layered, LayeredFile};
use crate::controls::Diagnostic;
use clap::Parser;
use mandrake_common::FourCC;
use mandrake_tag::LandscapeShading;

type FogFile = LayeredFile<FogLayer>;

fn parse(text: &str, source: &str) -> (FogFile, Vec<Diagnostic>) {
    crate::conf::layered::parse(text, source)
}

const NO_FLAGS: FogLayer = FogLayer {
    opacity: None,
    falloff: None,
    base: None,
    patchiness: None,
    patch_size: None,
    speed: None,
    coverage: None,
    softness: None,
    color: None,
};

fn layered(shipped: &str, user: &str) -> FogConfig {
    let (shipped, diags) = parse(shipped, "shipped");
    assert_eq!(diags, []);
    let (user, diags) = parse(user, "user");
    assert_eq!(diags, []);
    FogConfig {
        layered: Layered { shipped, user },
        sidecars: Vec::new(),
    }
}

fn flags(extra: &[&str]) -> FogLayer {
    let mut argv = vec!["mandrake"];
    argv.extend_from_slice(extra);
    flag_layer(&Args::try_parse_from(argv).unwrap())
}

fn shipped(tag: &str) -> FogSettings {
    FogConfig::defaults().resolve(tag, &FogLayer::default())
}

fn mock_mesh(id: &[u8; 4], density: f32, color: [u16; 3]) -> MeshTag {
    MeshTag {
        mesh_id: FourCC::new(*id),
        landscape_tag: FourCC::new(*id),
        media_tag: FourCC::new(*b"test"),
        submesh_w: 1,
        submesh_h: 1,
        cell_width: 32,
        cell_height: 32,
        total_cells: 0,
        mesh_offset: 0,
        mesh_size: 0,
        cells: Vec::new(),
        palette_count: 0,
        palette_offset: 0,
        marker_count: 0,
        marker_offset: 0,
        palettes: Vec::new(),
        markers: Vec::new(),
        string_list_tag: None,
        overhead_tag: None,
        pregame_story_tag: None,
        postgame_tag: None,
        next_mesh_id: None,
        landscape_shading: LandscapeShading {
            dark_weight: 0,
            light_weight: 0,
            dark_color: [0; 3],
            light_color: [0; 3],
            transition: 0,
            fog: MeshFog {
                color,
                density_bits: density.to_bits(),
            },
        },
        reverb: None,
    }
}

#[test]
fn the_shipped_file_is_valid_and_its_default_table_is_complete() {
    let (file, diags) = parse(&DEFAULT_FOG_TOML, "<defaults>");
    assert_eq!(diags, []);
    let d = file.default;
    assert!(d.opacity.is_some() && d.falloff.is_some() && d.base.is_some());
    assert!(d.patchiness.is_some() && d.patch_size.is_some() && d.speed.is_some());
    assert_eq!(
        d.color, None,
        "a map's colour is its tag's unless overridden"
    );
}

#[test]
fn precedence_lowest_first() {
    let config = layered(
        "[default]\nopacity = 0.1\nfalloff = 0.1\nbase = 0.1\npatchiness = 0.1\n\
         patch_size = 1\nspeed = 0.1\ncoverage = 0.1\nsoftness = 0.1\n\
         [map.aaaa]\nfalloff = 0.2\nbase = 0.2\npatchiness = 0.2\npatch_size = 2\n\
         coverage = 0.2\ncolor = [0.2, 0.2, 0.2]\n",
        "[default]\nbase = 0.3\npatchiness = 0.3\npatch_size = 3\nsoftness = 0.3\n\
         [map.aaaa]\npatchiness = 0.4\npatch_size = 4\nsoftness = 0.4\n",
    );
    let flags = FogLayer {
        patch_size: Some(5.0),
        ..NO_FLAGS
    };
    assert_eq!(
        config.resolve("aaaa", &flags),
        FogSettings {
            opacity: 0.1,
            falloff: 0.2,
            base: 0.3,
            patchiness: 0.4,
            patch_size: 5.0,
            speed: 0.1,
            coverage: 0.2,
            softness: 0.4,
            color: Some([0.2, 0.2, 0.2]),
        }
    );
    assert_eq!(
        config.resolve("bbbb", &NO_FLAGS),
        FogSettings {
            opacity: 0.1,
            falloff: 0.1,
            base: 0.3,
            patchiness: 0.3,
            patch_size: 3.0,
            speed: 0.1,
            coverage: 0.1,
            softness: 0.3,
            color: None,
        }
    );
}

#[test]
fn a_map_row_with_any_subset_of_fields_works() {
    let base = FogConfig::defaults().resolve("zzzz", &NO_FLAGS);
    for (row, want) in [
        (
            "opacity = 0.01",
            FogSettings {
                opacity: 0.01,
                ..base
            },
        ),
        (
            "falloff = 0.01",
            FogSettings {
                falloff: 0.01,
                ..base
            },
        ),
        (
            "base = -0.01",
            FogSettings {
                base: -0.01,
                ..base
            },
        ),
        (
            "patchiness = 0.01",
            FogSettings {
                patchiness: 0.01,
                ..base
            },
        ),
        (
            "patch_size = 0.01",
            FogSettings {
                patch_size: 0.01,
                ..base
            },
        ),
        (
            "speed = 0.01",
            FogSettings {
                speed: 0.01,
                ..base
            },
        ),
        (
            "color = [0.1, 0.2, 0.3]",
            FogSettings {
                color: Some([0.1, 0.2, 0.3]),
                ..base
            },
        ),
        ("", base),
    ] {
        let text = format!("[map.zzzz]\n{row}\n");
        let (config, diags) = FogConfig::with_override(&text, "fog.toml");
        assert_eq!(diags, [], "{row}");
        assert_eq!(config.resolve("zzzz", &NO_FLAGS), want, "{row}");
    }
}

#[test]
fn user_and_flag_colours_replace_the_shipped_one() {
    let config = layered(
        "[map.aaaa]\ncolor = [0.2, 0.2, 0.2]\n",
        "[map.aaaa]\ncolor = [0.3, 0.3, 0.3]\n",
    );
    assert_eq!(
        config.resolve("aaaa", &NO_FLAGS).color,
        Some([0.3, 0.3, 0.3])
    );
    let flags = FogLayer {
        color: Some([0.4, 0.4, 0.4]),
        ..NO_FLAGS
    };
    assert_eq!(config.resolve("aaaa", &flags).color, Some([0.4, 0.4, 0.4]));
}

#[test]
fn coverage_and_softness_ranges() {
    let shipped = FogConfig::defaults().resolve("zzzz", &NO_FLAGS);
    assert_eq!((shipped.coverage, shipped.softness), (0.5, 0.5));
    for (text, ok) in [
        ("coverage = 0", true),
        ("coverage = 1", true),
        ("coverage = 0.3", true),
        ("coverage = -0.1", false),
        ("coverage = 1.1", false),
        ("softness = 0", false),
        ("softness = 0.05", true),
        ("softness = 1", true),
        ("softness = 1.5", false),
    ] {
        let (config, diags) = FogConfig::with_override(&format!("[default]\n{text}\n"), "f");
        assert_eq!(diags.is_empty(), ok, "{text}: {diags:?}");
        if !ok {
            assert_eq!(config.resolve("zzzz", &NO_FLAGS), shipped, "{text}");
        }
    }
}

#[test]
fn a_bad_value_is_reported_and_changes_nothing_else() {
    let text = "[default]\nopacity = 1.5\nfalloff = 0.5\nbase = \"low\"\nsmell = 1\n\
                color = [0, 0, 0]\n\
                [map.stti]\nspeed = 2\ncolor = [1, 2, 3]\n\
                [map.toolong]\nspeed = 3\n\
                [other]\nx = 1\n";
    let (config, diags) = FogConfig::with_override(text, "fog.toml");
    let shown: Vec<String> = diags.iter().map(ToString::to_string).collect();
    for (line, part) in [
        (2, "`opacity` is 1.5, and must be from 0 to below 1"),
        (4, "`base` must be a number"),
        (5, "unknown key `smell`"),
        (6, "`color` is only allowed in a [map.<mesh tag>] table"),
        (9, "`color` must be three numbers from 0 to 1"),
        (10, "[map.toolong]: a mesh tag has four characters"),
        (12, "unknown key `other`"),
    ] {
        let start = format!("fog.toml:{line}: ");
        assert!(
            shown
                .iter()
                .any(|s| s.starts_with(&start) && s.contains(part)),
            "{start}{part} in {shown:#?}"
        );
    }
    assert_eq!(shown.len(), 7, "{shown:#?}");
    let shipped = FogConfig::defaults().resolve("stti", &NO_FLAGS);
    assert_eq!(
        config.resolve("stti", &NO_FLAGS),
        FogSettings {
            falloff: 0.5,
            speed: 2.0,
            ..shipped
        }
    );
}

#[test]
fn a_syntax_error_leaves_the_shipped_settings() {
    let (config, diags) = FogConfig::with_override("[default\n", "fog.toml");
    assert_eq!(diags.len(), 1);
    assert!(diags[0].message.contains("TOML syntax error"), "{diags:?}");
    assert_eq!(config, FogConfig::defaults());
}

#[test]
fn the_settings_files_fog_table_is_read() {
    let dir = std::env::temp_dir().join(format!("m2-fog-conf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("mandrake.toml");
    std::fs::write(
        &path,
        "[lighting.map.cr01]\ndarkness = 0.5\n\n[fog.map.stti]\nfalloff = 0.5\nopacity = \"x\"\n",
    )
    .unwrap();
    let (config, used, diags) = load_file(Some(path.clone()));
    assert_eq!(used.as_deref(), Some(path.as_path()));
    assert_eq!(diags.len(), 1, "{diags:?}");
    assert_eq!(diags[0].line, Some(6), "{diags:?}");
    assert_eq!(config.resolve("stti", &NO_FLAGS).falloff, 0.5);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn layer_has_overrides() {
    assert!(!NO_FLAGS.has_overrides());
    assert!(
        FogLayer {
            opacity: Some(0.5),
            ..NO_FLAGS
        }
        .has_overrides()
    );
    assert!(
        FogLayer {
            falloff: Some(0.5),
            ..NO_FLAGS
        }
        .has_overrides()
    );
    assert!(
        FogLayer {
            base: Some(1.0),
            ..NO_FLAGS
        }
        .has_overrides()
    );
    assert!(
        FogLayer {
            patchiness: Some(0.5),
            ..NO_FLAGS
        }
        .has_overrides()
    );
    assert!(
        FogLayer {
            patch_size: Some(10.0),
            ..NO_FLAGS
        }
        .has_overrides()
    );
    assert!(
        FogLayer {
            speed: Some(1.0),
            ..NO_FLAGS
        }
        .has_overrides()
    );
    assert!(
        FogLayer {
            color: Some([0.1, 0.2, 0.3]),
            ..NO_FLAGS
        }
        .has_overrides()
    );
}

#[test]
fn level_13_ships_the_stair_of_griefs_values() {
    let defaults = FogConfig::defaults();
    assert!(defaults.has_shipped_map("13td"));
    let r = defaults.resolve("13td", &NO_FLAGS);
    assert_eq!(r, defaults.resolve("12mp", &NO_FLAGS));
    assert_eq!(r.opacity, 0.5);
    assert_eq!(r.falloff, 0.5);
    assert_eq!(r.base, 0.0);
    assert_eq!(r.color, Some([0.84, 0.88, 0.94]));
    assert_eq!(r.patchiness, 0.5);
    assert_eq!(r.patch_size, 12.0);
    assert_eq!(r.speed, 1.0);
}

#[test]
fn explicit_map_detection() {
    let defaults = FogConfig::defaults();
    assert!(defaults.has_map("cr01"));
    assert!(defaults.has_shipped_map("cr01"));
    assert!(!defaults.has_user_map("cr01"));
    assert!(!defaults.has_map("zz00"));
    assert!(!defaults.has_shipped_map("zz00"));
    assert!(!defaults.has_user_map("zz00"));
    assert!(defaults.has_map("12mp"));
    assert!(defaults.has_shipped_map("12mp"));
    assert!(!defaults.has_user_map("12mp"));

    let (user_cfg, diags) = FogConfig::with_override("[map.zz00]\nopacity = 0.4\n", "test");
    assert_eq!(diags, []);
    assert!(user_cfg.has_map("cr01"));
    assert!(user_cfg.has_shipped_map("cr01"));
    assert!(!user_cfg.has_user_map("cr01"));
    assert!(user_cfg.has_map("zz00"));
    assert!(!user_cfg.has_shipped_map("zz00"));
    assert!(user_cfg.has_user_map("zz00"));
    assert!(!user_cfg.has_map("zzzz"));
}

#[test]
fn fog_off_is_the_mesh_without_fog() {
    let cr01 = MeshFog {
        color: [52428; 3],
        density_bits: 3e-5_f32.to_bits(),
    };
    assert_eq!(drawn_mesh_fog(Fog::On, cr01), cr01);
    assert_eq!(drawn_mesh_fog(Fog::Engine, cr01), cr01);
    assert_eq!(drawn_mesh_fog(Fog::Off, cr01), MeshFog::default());
}

#[test]
fn a_tags_colour_is_used_unless_a_table_sets_one() {
    let fog = MeshFog {
        color: [65535, 0, 32768],
        density_bits: 1f32.to_bits(),
    };
    assert_eq!(tag_color(&fog), [1.0, 0.0, 32768.0 / 65535.0]);
    assert!(shipped("cr01").color.is_some(), "{}", *DEFAULT_FOG_TOML);
    assert_eq!(shipped("zzzz").color, None, "{}", *DEFAULT_FOG_TOML);
}

#[test]
fn the_shape_from_the_ground_and_the_settings() {
    let settings = shipped("zzzz");
    let ([density, base, inverse], falloff) = fog_shape(&settings, 2.0, 12.0);
    let height = 10.0 * settings.falloff;
    assert!((falloff - height).abs() < 1e-5);
    assert!((density - (1.0 - settings.opacity).ln().abs() / height).abs() < 1e-5);
    assert_eq!(base, 2.0 + settings.base);
    assert!((inverse - 1.0 / height).abs() < 1e-5);
    let moved = FogSettings {
        base: -1.5,
        ..settings
    };
    assert_eq!(fog_shape(&moved, 2.0, 12.0).0[1], 0.5);
    assert_eq!(fog_shape(&settings, 3.0, 3.0).1, 0.01);
}

#[test]
fn patch_edges_at_the_defaults_are_the_old_ones() {
    let settings = shipped("zzzz");
    assert_eq!(
        patch_edges(settings.coverage, settings.softness),
        [0.25, 2.0, 0.0, 0.0]
    );
    for tag in ["cr01", "84fd", "12mp", "13td", "89sn"] {
        let s = shipped(tag);
        assert_eq!((s.coverage, s.softness), (0.5, 0.5), "{tag}");
    }
    for softness in [0.01, 0.5, 1.0] {
        assert!(patch_edges(0.0, softness)[0] >= 1.0);
        let [start, inverse, _, _] = patch_edges(1.0, softness);
        assert!(start + 1.0 / inverse <= 0.0);
    }
    let [a, inverse, _, _] = patch_edges(0.3, 0.2);
    let b = a + 1.0 / inverse;
    assert!((b - a - 0.2).abs() < 1e-6);
    assert!(((a + b) / 2.0 - 0.59).abs() < 0.01, "{a} {b}");
    let mut last = f32::NEG_INFINITY;
    for i in (0..=100).rev() {
        let [lo, _, _, _] = patch_edges(i as f32 / 100.0, 0.5);
        assert!(lo >= last, "{i}");
        last = lo;
    }
}

#[test]
fn a_reload_keeps_the_last_good_values() {
    let dir = std::env::temp_dir().join(format!("m2-fog-reload-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("mandrake.toml");
    std::fs::write(&path, "[lighting]\nx = 1\n[fog.map.aaaa]\ncoverage = 0.3\n").unwrap();
    let path_arg = path.display().to_string();
    let args = Args::try_parse_from(["mandrake", "--fog", "on", "--conf", &path_arg]).unwrap();
    let mesh = mock_mesh(b"aaaa", 0.0, [0; 3]);
    let mut fog = MapFog::at_map_load(&args, &mesh);
    let first = fog.height.unwrap().edges;
    assert_eq!(first, patch_edges(0.3, 0.5));
    let mut reload = FogReload::at_map_load(&args, &mesh, &fog).unwrap();
    assert_eq!(reload.settings.unwrap().coverage, 0.3);

    let settle = |reload: &mut FogReload, fog: &mut MapFog| {
        for _ in 0..3 {
            std::thread::sleep(crate::config_watch::INTERVAL);
            reload.poll(fog);
        }
    };
    std::fs::write(&path, "[lighting]\nx = 1\n[fog.map.aaaa]\ncoverage = 0.").unwrap();
    settle(&mut reload, &mut fog);
    assert_eq!(fog.height.unwrap().edges, first);
    std::fs::write(
        &path,
        "[lighting]\nx = 1\n[fog.map.aaaa]\ncoverage = 0.2\nsoftness = 7\n",
    )
    .unwrap();
    settle(&mut reload, &mut fog);
    assert_eq!(fog.height.unwrap().edges, first);
    let clock = fog.height.unwrap().clock;
    std::fs::write(
        &path,
        "[lighting]\nx = 1\n[fog.map.aaaa]\ncoverage = 0.2\nsoftness = 0.1\n",
    )
    .unwrap();
    settle(&mut reload, &mut fog);
    assert_eq!(fog.height.unwrap().edges, patch_edges(0.2, 0.1));
    assert_eq!(fog.height.unwrap().clock, clock);
    assert_eq!(
        describe_change(Some(&shipped("aaaa")), reload.settings.as_ref()),
        "coverage 0.5 -> 0.2, softness 0.5 -> 0.1"
    );
    std::fs::write(&path, "[fog.default]\nopacity = 0.2\n").unwrap();
    settle(&mut reload, &mut fog);
    assert!(fog.height.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_flags_beat_the_files() {
    let layer = flags(&[
        "--fog-opacity",
        "0.11",
        "--fog-falloff",
        "0.12",
        "--fog-base",
        "-0.13",
        "--fog-patchiness",
        "0.14",
        "--fog-patch-size",
        "15",
        "--fog-speed",
        "0.16",
        "--fog-coverage",
        "0.17",
        "--fog-softness",
        "0.18",
        "--fog-color",
        "0.1,0.2,0.3",
    ]);
    assert_eq!(
        FogConfig::defaults().resolve("cr01", &layer),
        FogSettings {
            opacity: 0.11,
            falloff: 0.12,
            base: -0.13,
            patchiness: 0.14,
            patch_size: 15.0,
            speed: 0.16,
            coverage: 0.17,
            softness: 0.18,
            color: Some([0.1, 0.2, 0.3]),
        }
    );
    assert_eq!(flags(&[]), FogLayer::default());
}

#[test]
fn with_no_height_fog_the_shaders_get_what_main_gave_them() {
    let u = MapFog::default().apply(SceneUniforms::default(), 5.0);
    assert_eq!(u.fog, [0.0; 4]);
    assert_eq!(u.fog_height, [0.0; 4]);
    assert_eq!(u.fog_motion, [0.0; 4]);
    let cr01 = MeshFog {
        color: [52428; 3],
        density_bits: 3e-5f32.to_bits(),
    };
    let engine = MapFog {
        mode: Fog::Engine,
        mesh_fog: cr01,
        height: None,
        ..MapFog::default()
    };
    let u = engine.apply(SceneUniforms::default(), 5.0);
    assert_eq!(u.fog, SceneUniforms::default().with_fog(&cr01).fog);
    assert_eq!(u.fog_height, [0.0; 4]);
}

#[test]
fn a_stopped_clock_is_the_frame_and_a_running_one_starts_at_its_reading() {
    let fog = |clock| MapFog {
        mode: Fog::On,
        mesh_fog: MeshFog::default(),
        height: Some(HeightFog {
            color: [0.0; 3],
            shape: [1.0, 2.0, 3.0],
            motion: [6.0, 0.7, 0.1, 0.2],
            edges: [0.25, 0.75, 0.0, 0.0],
            clock,
        }),
        ..MapFog::default()
    };
    let stopped = fog(Clock::Stopped(7.5));
    assert_eq!(stopped.seconds_now(), 7.5);
    let u = stopped.apply(SceneUniforms::default(), stopped.seconds_now());
    assert_eq!(u.fog_height, [1.0, 2.0, 3.0, 7.5]);
    let running = fog(Clock::Running {
        at: 100.0,
        since: Instant::now(),
    });
    assert!(running.seconds_now() >= 100.0);
    assert_eq!(MapFog::default().seconds_now(), 0.0);
}

#[test]
fn density_zero_without_config_or_flags_has_no_height_fog() {
    let mesh = mock_mesh(b"zz00", 0.0, [0, 0, 0]);
    let args = Args::try_parse_from(["mandrake"]).unwrap();
    let config = FogConfig::defaults();
    let map_fog = MapFog::with_config(&args, &mesh, Clock::Stopped(0.0), &config);
    assert!(!map_fog.has_height_fog());
}

#[test]
fn density_zero_with_explicit_map_entry_enables_height_fog_and_falls_back_to_mist_color() {
    let mesh = mock_mesh(b"zz00", 0.0, [0, 0, 0]);
    let args = Args::try_parse_from(["mandrake"]).unwrap();
    let (config, diags) = FogConfig::with_override("[map.zz00]\nopacity = 0.4\n", "test");
    assert_eq!(diags, []);
    let map_fog = MapFog::with_config(&args, &mesh, Clock::Stopped(0.0), &config);
    assert!(map_fog.has_height_fog());
    assert_eq!(map_fog.height_color(), Some(FALLBACK_FOG_COLOR));
}

#[test]
fn density_zero_with_explicit_color_in_config_uses_specified_color() {
    let mesh = mock_mesh(b"zz00", 0.0, [0, 0, 0]);
    let args = Args::try_parse_from(["mandrake"]).unwrap();
    let (config, diags) = FogConfig::with_override(
        "[map.zz00]\nopacity = 0.4\ncolor = [0.1, 0.2, 0.3]\n",
        "test",
    );
    assert_eq!(diags, []);
    let map_fog = MapFog::with_config(&args, &mesh, Clock::Stopped(0.0), &config);
    assert!(map_fog.has_height_fog());
    assert_eq!(map_fog.height_color(), Some([0.1, 0.2, 0.3]));
}

#[test]
fn stair_of_grief_shipped_entry_enables_height_fog_with_its_color() {
    let mesh = mock_mesh(b"12mp", 0.0, [0, 0, 0]);
    let args = Args::try_parse_from(["mandrake"]).unwrap();
    let config = FogConfig::defaults();
    let map_fog = MapFog::with_config(&args, &mesh, Clock::Stopped(0.0), &config);
    assert!(map_fog.has_height_fog());
    assert_eq!(map_fog.height_color(), Some([0.84, 0.88, 0.94]));
}

#[test]
fn density_zero_with_cli_override_enables_height_fog() {
    let mesh = mock_mesh(b"zz00", 0.0, [0, 0, 0]);
    let args = Args::try_parse_from(["mandrake", "--fog-opacity", "0.35"]).unwrap();
    let config = FogConfig::defaults();
    let map_fog = MapFog::with_config(&args, &mesh, Clock::Stopped(0.0), &config);
    assert!(map_fog.has_height_fog());
    assert_eq!(map_fog.height_color(), Some(FALLBACK_FOG_COLOR));
}

#[test]
fn stock_map_with_density_enables_height_fog_without_explicit_entry() {
    let mesh = mock_mesh(b"xxxx", 3e-5, [52428; 3]);
    let args = Args::try_parse_from(["mandrake"]).unwrap();
    let config = FogConfig::defaults();
    let map_fog = MapFog::with_config(&args, &mesh, Clock::Stopped(0.0), &config);
    assert!(map_fog.has_height_fog());
    assert_eq!(map_fog.height_color(), Some([52428.0 / 65535.0; 3]));
}

#[test]
fn fog_off_or_engine_disables_height_fog_even_with_explicit_entry() {
    let mesh = mock_mesh(b"zz00", 0.0, [0, 0, 0]);
    let (config, _) = FogConfig::with_override("[map.zz00]\nopacity = 0.4\n", "test");
    let off_args = Args::try_parse_from(["mandrake", "--fog", "off"]).unwrap();
    assert!(!MapFog::with_config(&off_args, &mesh, Clock::Stopped(0.0), &config).has_height_fog());
    let engine_args = Args::try_parse_from(["mandrake", "--fog", "engine"]).unwrap();
    assert!(
        !MapFog::with_config(&engine_args, &mesh, Clock::Stopped(0.0), &config).has_height_fog()
    );
}
