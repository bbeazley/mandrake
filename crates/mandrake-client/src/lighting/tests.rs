use super::collect::{
    AIRBORNE_FIRE_INTENSITY_MULT, FIRE_LIGHT_RADIUS, configured_projectile_lights_from,
    extract_torch_lights_with, fire_light, flaming_projectile_lights_from, lightning_lights_from,
    tfl_lightning_lights_from,
};
use super::config::{
    DAYTIME_RADIUS_MIN, DAYTIME_RADIUS_SCALE, DEFAULT_LIGHT_INTENSITY, DEFAULT_SUN_AZIMUTH,
    DEFAULT_SUN_COLOR, DEFAULT_SUN_SOFTNESS, LightScaleMode, LightingConfig, LightingLayer,
    MAX_ACTIVE_LIGHTS, MapLighting, ResolvedSceneAmbient, apply_ambient_pulse,
    apply_night_brightness, night_brightness_hud_message, resolve_ambient,
    resolve_ambient_with_config, resolve_lighting, resolve_lighting_in,
};
use super::projectiles::{
    self, DAYTIME_BOUNCE_SCALE, ProjectileLightSpec, ProjectileLightingConfig,
    parse_projectile_lighting_table,
};
use super::reload::LightingReload;
use super::{NIGHT_BRIGHTNESS_MAX, NIGHT_BRIGHTNESS_MIN, NIGHT_BRIGHTNESS_STEP};
use crate::args::Lighting;
use crate::conf::presets::parse_preset_file;
use crate::scenery_billboards::ObjectShadow;
use mandrake_common::FourCC;
use mandrake_render::PointLight;
use mandrake_tag::MeshTag;
use mandrake_tag::tfl::Game;
use mandrake_view::model_surfaces::WorldFrame;

#[test]
fn a_tfl_reload_reads_tfls_tables() {
    let dir = std::env::temp_dir().join(format!("m2-lighting-tfl-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("mandrake.toml");
    std::fs::write(&path, "[lighting.map.00tm]\ndarkness = 0.5\n").unwrap();
    let args = <crate::args::Args as clap::Parser>::parse_from([
        "mandrake",
        "--conf",
        path.to_str().unwrap(),
    ]);
    let mut reload = LightingReload::for_tfl(&args, "00tm").unwrap();
    let mut lighting = MapLighting::default();
    let settle = |reload: &mut LightingReload, lighting: &mut MapLighting| {
        for _ in 0..3 {
            std::thread::sleep(crate::config_watch::INTERVAL);
            reload.poll(lighting);
        }
    };
    std::fs::write(&path, "[lighting.map.00tm]\ndarkness = 0.6\n").unwrap();
    settle(&mut reload, &mut lighting);
    assert!(!lighting.enabled, "Myth II's 00tm lit TFL's");
    std::fs::write(
        &path,
        "[lighting.map.00tm]\ndarkness = 0.6\n[lighting.tfl.map.00tm]\ndarkness = 0.5\nambient_color = [1, 0.5, 0.25]\n",
    )
    .unwrap();
    settle(&mut reload, &mut lighting);
    assert!(lighting.enabled);
    assert_eq!(lighting.ambient_tint, [0.5, 0.25, 0.125]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn resolve_ambient_respects_lighting_mode() {
    let (amb, enabled) = resolve_ambient(Lighting::Off, Some(0.4), None, "cr01");
    assert!(!enabled);
    assert_eq!(amb, [1.0, 1.0, 1.0]);

    let (amb, enabled) = resolve_ambient(Lighting::On, None, None, "cr01");
    assert!(enabled);
    assert_eq!(amb, [0.50 * 0.65, 0.58 * 0.65, 0.74 * 0.65]);

    let (amb, enabled) = resolve_ambient(Lighting::On, Some(0.4), None, "cr01");
    assert!(enabled);
    assert_eq!(amb, [0.50 * 0.4, 0.58 * 0.4, 0.74 * 0.4]);

    let (amb, enabled) = resolve_ambient(Lighting::On, None, None, "00tm");
    assert!(!enabled);
    assert_eq!(amb, [1.0, 1.0, 1.0]);

    let (amb, enabled) = resolve_ambient(Lighting::On, Some(0.3), None, "00tm");
    assert!(enabled);
    assert_eq!(amb, [0.3, 0.3, 0.3]);

    let (amb, enabled) = resolve_ambient(Lighting::On, Some(0.5), Some([0.2, 0.4, 0.6]), "other");
    assert!(enabled);
    assert_eq!(amb, [0.1, 0.2, 0.3]);
}

#[test]
fn user_config_override_enables_new_map() {
    let user_toml = r#"
[map.00tm]
darkness = 0.5
ambient_color = [0.1, 0.2, 0.3]
light_intensity = 2.0
"#;
    let (config, diags) = LightingConfig::with_override(user_toml, "test.toml");
    assert_eq!(diags, []);
    assert!(config.has_map("00tm"));

    let (amb, enabled) = resolve_ambient_with_config(Lighting::On, &config, None, None, "00tm");
    assert!(enabled);
    assert_eq!(amb, [0.05, 0.1, 0.15]);

    let resolved = resolve_lighting(Lighting::On, &config, &LightingLayer::default(), "00tm");
    assert_eq!(resolved.light_intensity, 2.0);
}

#[test]
fn default_light_intensity_value() {
    assert_eq!(DEFAULT_LIGHT_INTENSITY, 1.125);
}

#[test]
fn max_active_lights_cap() {
    assert_eq!(MAX_ACTIVE_LIGHTS, mandrake_render::MAX_LIGHTS);
    assert_eq!(MAX_ACTIVE_LIGHTS, 16);
}

#[test]
fn extract_torch_lights_uses_origin_and_filters_lighten() {
    use crate::unit_anim::ShadowSprite;
    use std::sync::Arc;

    let frame = WorldFrame::new(64, 64);
    let lighten_sprite = ShadowSprite {
        flags: 1,
        offset_x: 40 << 16,
        offset_y: 28 << 16,
        width: 80,
        height: 56,
        pixels: Arc::from([255u8; 4]),
    };
    let darken_sprite = ShadowSprite {
        flags: 0,
        offset_x: 16 << 16,
        offset_y: 16 << 16,
        width: 32,
        height: 32,
        pixels: Arc::from([255u8; 4]),
    };
    let shadows = vec![
        ObjectShadow::at((10_240, 15_360), 0x8000, &lighten_sprite),
        ObjectShadow::at((20_480, 25_600), 0x8000, &darken_sprite),
    ];

    let mut lights: Vec<PointLight> = Vec::new();
    extract_torch_lights_with(
        &shadows,
        frame,
        |x, y| {
            assert_eq!((x, y), (10_240, 15_360));
            1024
        },
        &mut lights,
    );

    assert_eq!(lights.len(), 1);
    let expected = frame.from_engine([10_240.0, 15_360.0, 1536.0]);
    assert_eq!(
        [lights[0].pos[0], lights[0].pos[1], lights[0].pos[2]],
        expected
    );
    assert_eq!(lights[0].pos[3], 10.5);
    assert_eq!(lights[0].color[3], 1.35);
}

#[test]
fn toml_syntax_error_reported() {
    let (config, diags) = LightingConfig::with_override("[map\n", "test.toml");
    assert_eq!(diags.len(), 1);
    assert!(diags[0].message.contains("TOML syntax error"), "{diags:?}");
    assert_eq!(config, LightingConfig::defaults());
}

fn test_mesh(tag: &[u8; 4]) -> MeshTag {
    let id = FourCC::new(*tag);
    MeshTag {
        mesh_id: id,
        landscape_tag: id,
        media_tag: FourCC::new(*b"    "),
        submesh_w: 1,
        submesh_h: 1,
        cell_width: 8,
        cell_height: 8,
        total_cells: 64,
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
        landscape_shading: Default::default(),
        reverb: None,
    }
}

#[test]
fn point_shadows_toggle_policy_windowed_vs_headless() {
    use clap::Parser;

    let cr01 = test_mesh(b"cr01");
    let day = test_mesh(b"00tm");

    let default_args = crate::args::Args::parse_from(["mandrake"]);
    let on_args = crate::args::Args::parse_from(["mandrake", "--lighting", "on"]);
    let off_args = crate::args::Args::parse_from(["mandrake", "--lighting", "off"]);

    let win_default_night = MapLighting::at_map_load(&default_args, &cr01, "Salvation");
    assert!(win_default_night.enabled);
    assert!(win_default_night.point_shadows);

    let win_default_day = MapLighting::at_map_load(&default_args, &day, "Down a Broken Path");
    assert!(!win_default_day.enabled);
    assert!(win_default_day.point_shadows);

    let win_off_night = MapLighting::at_map_load(&off_args, &cr01, "Salvation");
    assert!(!win_off_night.enabled);
    assert!(!win_off_night.point_shadows);

    let win_off_day = MapLighting::at_map_load(&off_args, &day, "Down a Broken Path");
    assert!(!win_off_day.enabled);
    assert!(!win_off_day.point_shadows);

    let hl_default_night = MapLighting::at_map_load_headless(&default_args, &cr01, "Salvation");
    assert!(hl_default_night.enabled);
    assert!(!hl_default_night.point_shadows);

    let hl_on_night = MapLighting::at_map_load_headless(&on_args, &cr01, "Salvation");
    assert!(hl_on_night.enabled);
    assert!(hl_on_night.point_shadows);

    let hl_on_day = MapLighting::at_map_load_headless(&on_args, &day, "Down a Broken Path");
    assert!(!hl_on_day.enabled);
    assert!(hl_on_day.point_shadows);

    let hl_off_night = MapLighting::at_map_load_headless(&off_args, &cr01, "Salvation");
    assert!(!hl_off_night.enabled);
    assert!(!hl_off_night.point_shadows);
}

#[test]
fn fire_light_uses_expanded_arc_radius() {
    let frame = WorldFrame::new(64, 64);
    let light = fire_light(frame, [5120, 5120, 2048], 0.8);
    assert_eq!(light.pos[3], 12.5);
    assert_eq!(light.color, [1.0, 0.55, 0.15, 0.8]);
}

#[test]
fn flaming_projectile_lights_from_filters_hidden_and_unlit_and_uses_interpolated_pos() {
    let dwbl = FourCC(*b"dwbl");
    let dwbu = FourCC(*b"dwbu");
    let make_view = |def: FourCC, object: i32, hidden: bool| mandrake_sim::ProjectileView {
        kind: crate::object_sprites::ObjectKind::Projectile,
        id: object as u32,
        record: object,
        object,
        definition: def,
        owner: 0,
        target: None,
        world: [5120, 5120, 2560],
        position: mandrake_math::Vec3Fixed::ZERO,
        velocity: [10, 0, 5],
        facing: 0,
        elevation: 0,
        heading: 0,
        pitch: 0,
        launched_tick: 0,
        collection: FourCC(*b"dwm2"),
        sequence: 22,
        frame: 0,
        view: 0,
        scale: 256,
        flags: 0,
        hidden,
        mirror_x: false,
        mirror_y: false,
        permutation: 0,
        shading_slot: 0,
        core: None,
        colour_row: None,
        transfer: (0, 0, 0),
    };

    let views = [
        make_view(dwbl, 10, false),
        make_view(dwbl, 11, true),
        make_view(dwbu, 12, false),
    ];
    let interp_pos = [12.25, 5.5, 13.75];
    let objects = [crate::object_sprites::DrawnObject {
        kind: crate::object_sprites::ObjectKind::Projectile,
        object: 10,
        world: [5120, 5120, 2560],
        position: interp_pos,
        velocity: [10, 0, 5],
        facing: 0,
        collection: FourCC(*b"dwm2"),
        sequence: 22,
        frame: 0,
        view: 0,
        scale: 256,
        flags: 0,
        hidden: false,
        mirror_x: false,
        mirror_y: false,
        permutation: 0,
        player: -1,
        shading_slot: 0,
        core: None,
        colour_row: None,
        transfer: (0, 0, 0),
        monster: None,
    }];

    let frame = WorldFrame::new(64, 64);
    let lights = flaming_projectile_lights_from(&views, |d| d == dwbl, &objects, frame, 0.65);
    assert_eq!(lights.len(), 1);
    assert_eq!(lights[0].pos, [12.25, 5.5, 13.75, FIRE_LIGHT_RADIUS]);
    assert!(lights[0].color[3] > 0.65);
}

#[test]
fn configured_projectile_lights_fireball_and_disabled_suppression() {
    let make_view = |def: FourCC, object: i32| mandrake_sim::ProjectileView {
        kind: crate::object_sprites::ObjectKind::Projectile,
        id: object as u32,
        record: object,
        object,
        definition: def,
        owner: 0,
        target: None,
        world: [5120, 5120, 2560],
        position: mandrake_math::Vec3Fixed::ZERO,
        velocity: [10, 0, 5],
        facing: 0,
        elevation: 0,
        heading: 0,
        pitch: 0,
        launched_tick: 0,
        collection: FourCC(*b"ma02"),
        sequence: 10,
        frame: 0,
        view: 0,
        scale: 256,
        flags: 0,
        hidden: false,
        mirror_x: false,
        mirror_y: false,
        permutation: 0,
        shading_slot: 0,
        core: None,
        colour_row: None,
        transfer: (0, 0, 0),
    };

    let frame = WorldFrame::new(64, 64);
    let default_cfg = ProjectileLightingConfig::defaults();
    let views = [make_view(FourCC(*b"maeb"), 1)];
    let lights = configured_projectile_lights_from(
        &views,
        |_| false,
        &[],
        frame,
        LightScaleMode::Night(0.8),
        0.0,
        &default_cfg,
    );
    assert_eq!(lights.len(), 1);
    assert_eq!(lights[0].pos[3], 14.0);
    assert!(lights[0].color[0] > lights[0].color[2]);

    let (disabled_cfg, diags) =
        ProjectileLightingConfig::with_override("[proj.dwbl]\nenabled = false\n", "test.toml");
    assert_eq!(diags, []);
    let views = [make_view(FourCC(*b"dwbl"), 2)];
    let suppressed = configured_projectile_lights_from(
        &views,
        |_| true,
        &[],
        frame,
        LightScaleMode::Night(0.8),
        0.0,
        &disabled_cfg,
    );
    assert!(suppressed.is_empty());
}

#[test]
fn fetch_lightning_sparks_emit_subtle_electric_light_not_fire_floodlight() {
    let view = mandrake_sim::ProjectileView {
        kind: crate::object_sprites::ObjectKind::Projectile,
        id: 977,
        record: 977,
        object: 977,
        definition: FourCC(*b"feep"),
        owner: 0,
        target: None,
        world: [34000, 42000, -2200],
        position: mandrake_math::Vec3Fixed::ZERO,
        velocity: [10, 0, 5],
        facing: 0,
        elevation: 0,
        heading: 0,
        pitch: 0,
        launched_tick: 0,
        collection: FourCC(*b"ligh"),
        sequence: 3,
        frame: 0,
        view: 0,
        scale: 256,
        flags: 0,
        hidden: false,
        mirror_x: false,
        mirror_y: false,
        permutation: 0,
        shading_slot: 0,
        core: None,
        colour_row: None,
        transfer: (0, 0, 0),
    };
    let frame = WorldFrame::new(128, 128);
    let cfg = ProjectileLightingConfig::defaults();
    let lights = configured_projectile_lights_from(
        &[view],
        |d| d == FourCC(*b"feep"),
        &[],
        frame,
        LightScaleMode::Night(0.90),
        0.0,
        &cfg,
    );
    assert_eq!(lights.len(), 1);
    assert!(lights[0].pos[3] <= 4.0, "radius was {}", lights[0].pos[3]);
    assert!(lights[0].pos[3] < FIRE_LIGHT_RADIUS * 0.5);
    assert!(
        lights[0].color[2] > lights[0].color[0],
        "expected electric blue-white color, got {:?}",
        lights[0].color
    );
    assert!(
        lights[0].color[3] < 0.5,
        "expected subtle intensity, got {}",
        lights[0].color[3]
    );
}

#[test]
fn myth2_and_tfl_lightning_emit_blue_white_tip_and_mid_lights_and_fade() {
    let frame = WorldFrame::new(64, 64);
    let cfg = ProjectileLightingConfig::defaults();

    let make_m2 =
        |state: i16, state_ticks: i32, segments: i16| mandrake_sim::lightning::LightningRecord {
            index: 1,
            identifier: 0x1001,
            system: FourCC(*b"feli"),
            source: (0, 0),
            target: (1, 1),
            origin: [2048, 2048, 512],
            end: [10240, 2048, 512],
            mid1: [4608, 2560, 1024],
            mid2: [7680, 1536, 1024],
            last: [6144, 2048, 768],
            ticks: 3,
            state_ticks,
            travel_ticks: 6,
            segments,
            state,
            head: [6144, 2048, 768],
        };

    let traveling = lightning_lights_from(
        &[make_m2(0, 1, 8)],
        |_| 8,
        frame,
        LightScaleMode::Night(1.0),
        0.0,
        &cfg,
    );
    assert_eq!(traveling.len(), 2);
    assert!(traveling[0].color[2] > traveling[0].color[0]);
    let expected_head = frame.from_engine([6144.0, 2048.0, 768.0]);
    assert_eq!(
        [
            traveling[0].pos[0],
            traveling[0].pos[1],
            traveling[0].pos[2]
        ],
        expected_head
    );

    let arrived = lightning_lights_from(
        &[make_m2(1, 0, 8)],
        |_| 8,
        frame,
        LightScaleMode::Night(1.0),
        0.0,
        &cfg,
    );
    let expected_end = frame.from_engine([10240.0, 2048.0, 512.0]);
    assert_eq!(
        [arrived[0].pos[0], arrived[0].pos[1], arrived[0].pos[2]],
        expected_end
    );

    let fading = lightning_lights_from(
        &[make_m2(2, 6, 8)],
        |_| 8,
        frame,
        LightScaleMode::Night(1.0),
        0.0,
        &cfg,
    );
    assert!(fading[0].color[3] < arrived[0].color[3]);

    let inactive = lightning_lights_from(
        &[make_m2(0, 0, 0)],
        |_| 8,
        frame,
        LightScaleMode::Night(1.0),
        0.0,
        &cfg,
    );
    assert!(inactive.is_empty());

    let (off_cfg, _) =
        ProjectileLightingConfig::with_override("[ligh.feli]\nenabled = false\n", "t.toml");
    assert!(
        lightning_lights_from(
            &[make_m2(1, 0, 8)],
            |_| 8,
            frame,
            LightScaleMode::Night(1.0),
            0.0,
            &off_cfg,
        )
        .is_empty()
    );

    let make_tfl =
        |def: &[u8; 4], state: i16, state_ticks: i32| mandrake_tfl_sim::lightning::TflLightning {
            identifier: 7,
            definition: FourCC(*def),
            source: 0,
            source_id: 1,
            target: 2,
            target_id: 3,
            start: [2048, 2048, 512],
            end: [10240, 2048, 512],
            control: [[4608, 2560, 1024], [7680, 1536, 1024]],
            last: [6144, 2048, 768],
            age: 4,
            state_ticks,
            duration: 6,
            length: 16,
            state,
            tip: [6144, 2048, 768],
        };

    let tfl_bolt = make_tfl(b"weba", 1, 0);
    let tfl_lights = tfl_lightning_lights_from(
        [&tfl_bolt],
        |_| 8,
        frame,
        LightScaleMode::Night(1.0),
        0.0,
        &cfg,
    );
    assert_eq!(tfl_lights.len(), 2);
    assert!(tfl_lights[0].color[2] > tfl_lights[0].color[0]);

    let tfl_fade = make_tfl(b"weba", 2, 6);
    let tfl_fading = tfl_lightning_lights_from(
        [&tfl_fade],
        |_| 8,
        frame,
        LightScaleMode::Night(1.0),
        0.0,
        &cfg,
    );
    assert!(tfl_fading[0].color[3] < tfl_lights[0].color[3]);
}

#[test]
fn night_brightness_math_clamping_zero_drift_and_unlit_maps() {
    let cr01 = resolve_lighting(
        Lighting::On,
        &LightingConfig::defaults(),
        &LightingLayer::default(),
        "cr01",
    );
    assert!(cr01.enabled);
    let base = cr01.base_ambient_tint;
    assert_eq!(cr01.ambient_tint, base);
    assert_eq!(apply_night_brightness(base, 0), base);

    let lift50 = apply_night_brightness(base, 50);
    for c in 0..3 {
        let expected = base[c] + (1.0 - base[c]) * (0.5 * 0.75);
        assert!((lift50[c] - expected).abs() < 1e-6);
    }
    assert!(lift50[2] > lift50[1] && lift50[1] > lift50[0]);

    let lift100 = apply_night_brightness(base, 100);
    for c in 0..3 {
        let expected = base[c] + (1.0 - base[c]) * 0.75;
        assert!((lift100[c] - expected).abs() < 1e-6);
    }

    let dark50 = apply_night_brightness(base, -50);
    for c in 0..3 {
        let expected = base[c] * (1.0 - 0.5 * 0.8);
        assert!((dark50[c] - expected).abs() < 1e-6);
    }

    let mut ml = cr01;
    for _ in 0..20 {
        ml.step_night_brightness(NIGHT_BRIGHTNESS_STEP);
    }
    assert_eq!(ml.night_brightness, NIGHT_BRIGHTNESS_MAX);
    assert_eq!(ml.ambient_tint, lift100);
    for _ in 0..30 {
        ml.step_night_brightness(-NIGHT_BRIGHTNESS_STEP);
    }
    assert_eq!(ml.night_brightness, NIGHT_BRIGHTNESS_MIN);
    assert_eq!(ml.ambient_tint, dark50);
    for _ in 0..5 {
        ml.step_night_brightness(NIGHT_BRIGHTNESS_STEP);
    }
    assert_eq!(ml.night_brightness, 0);
    assert_eq!(ml.ambient_tint, base);

    let mut day = resolve_lighting(
        Lighting::On,
        &LightingConfig::defaults(),
        &LightingLayer::default(),
        "00tm",
    );
    assert!(!day.enabled);
    assert_eq!(day.step_night_brightness(20), 20);
    assert_eq!(day.ambient_tint, [1.0, 1.0, 1.0]);
    assert_eq!(
        night_brightness_hud_message(20, true),
        "Night Brightness: +20%"
    );
    assert_eq!(
        night_brightness_hud_message(0, true),
        "Night Brightness: 0% (Default)"
    );
    assert_eq!(
        night_brightness_hud_message(-10, true),
        "Night Brightness: -10%"
    );
    assert_eq!(
        night_brightness_hud_message(20, false),
        "Night Brightness: +20% (night maps)"
    );
}

#[test]
fn daytime_scale_mode_applies_bounce_scale_and_daytime_intensity_override() {
    let frame = WorldFrame::new(64, 64);
    let toml = r#"
[proj.maeb]
flicker = 0.0

[proj.cust]
color = [0.3, 0.7, 1.0]
radius = 12.0
intensity = 2.0
daytime_intensity = 1.6
flicker = 0.0

[proj.nody]
color = [1.0, 0.5, 0.1]
radius = 12.0
intensity = 2.0
daytime_intensity = 0.0
flicker = 0.0

[ligh.feli]
flicker = 0.0

[ligh.fe2l]
daytime_intensity = 1.4
flicker = 0.0

[tfl.ligh.weba]
flicker = 0.0

[tfl.ligh.wewb]
daytime_intensity = 0.0
flicker = 0.0
"#;
    let (cfg, diags) = ProjectileLightingConfig::with_override(toml, "day.toml");
    assert_eq!(diags, []);

    let make_view = |def: FourCC, id: u32| mandrake_sim::ProjectileView {
        kind: crate::object_sprites::ObjectKind::Projectile,
        id,
        record: id as i32,
        object: id as i32,
        definition: def,
        owner: 0,
        target: None,
        world: [4096, 4096, 512],
        position: mandrake_math::Vec3Fixed::ZERO,
        velocity: [128, 0, 0],
        facing: 0,
        elevation: 0,
        heading: 0,
        pitch: 0,
        launched_tick: 0,
        collection: FourCC(*b"ma02"),
        sequence: 10,
        frame: 0,
        view: 0,
        scale: 256,
        flags: 0,
        hidden: false,
        mirror_x: false,
        mirror_y: false,
        permutation: 0,
        shading_slot: 0,
        core: None,
        colour_row: None,
        transfer: (0, 0, 0),
    };

    let maeb_day = configured_projectile_lights_from(
        &[make_view(FourCC(*b"maeb"), 1)],
        |_| false,
        &[],
        frame,
        LightScaleMode::Daytime,
        0.0,
        &cfg,
    );
    assert_eq!(maeb_day.len(), 1);
    assert!((maeb_day[0].color[3] - 2.5 * DAYTIME_BOUNCE_SCALE).abs() < 1e-5);

    let cust_day = configured_projectile_lights_from(
        &[make_view(FourCC(*b"cust"), 2)],
        |_| false,
        &[],
        frame,
        LightScaleMode::Daytime,
        0.0,
        &cfg,
    );
    assert_eq!(cust_day.len(), 1);
    assert!((cust_day[0].color[3] - 1.6).abs() < 1e-5);

    let nody_day = configured_projectile_lights_from(
        &[make_view(FourCC(*b"nody"), 3)],
        |_| false,
        &[],
        frame,
        LightScaleMode::Daytime,
        0.0,
        &cfg,
    );
    assert!(nody_day.is_empty());
    let nody_night = configured_projectile_lights_from(
        &[make_view(FourCC(*b"nody"), 3)],
        |_| false,
        &[],
        frame,
        LightScaleMode::Night(1.0),
        0.0,
        &cfg,
    );
    assert_eq!(nody_night.len(), 1);
    assert!((nody_night[0].color[3] - 2.0).abs() < 1e-5);

    let make_m2_bolt = |system: FourCC| mandrake_sim::lightning::LightningRecord {
        index: 1,
        identifier: 0x1001,
        system,
        source: (0, 0),
        target: (1, 1),
        origin: [2048, 2048, 512],
        end: [10240, 2048, 512],
        mid1: [4608, 2560, 1024],
        mid2: [7680, 1536, 1024],
        last: [6144, 2048, 768],
        ticks: 3,
        state_ticks: 0,
        travel_ticks: 6,
        segments: 8,
        state: 1,
        head: [6144, 2048, 768],
    };

    let feli_day = lightning_lights_from(
        &[make_m2_bolt(FourCC(*b"feli"))],
        |_| 8,
        frame,
        LightScaleMode::Daytime,
        0.0,
        &cfg,
    );
    assert_eq!(feli_day.len(), 2);
    assert!((feli_day[0].color[3] - 2.0 * DAYTIME_BOUNCE_SCALE).abs() < 1e-5);

    let fe2l_day = lightning_lights_from(
        &[make_m2_bolt(FourCC(*b"fe2l"))],
        |_| 8,
        frame,
        LightScaleMode::Daytime,
        0.0,
        &cfg,
    );
    assert_eq!(fe2l_day.len(), 2);
    assert!((fe2l_day[0].color[3] - 1.4).abs() < 1e-5);

    let make_tfl_bolt = |def: &[u8; 4]| mandrake_tfl_sim::lightning::TflLightning {
        identifier: 7,
        definition: FourCC(*def),
        source: 0,
        source_id: 1,
        target: 2,
        target_id: 3,
        start: [2048, 2048, 512],
        end: [10240, 2048, 512],
        control: [[4608, 2560, 1024], [7680, 1536, 1024]],
        last: [6144, 2048, 768],
        age: 4,
        state_ticks: 0,
        duration: 6,
        length: 16,
        state: 1,
        tip: [6144, 2048, 768],
    };

    let weba = make_tfl_bolt(b"weba");
    let weba_day =
        tfl_lightning_lights_from([&weba], |_| 8, frame, LightScaleMode::Daytime, 0.0, &cfg);
    assert_eq!(weba_day.len(), 2);
    assert!((weba_day[0].color[3] - 2.0 * DAYTIME_BOUNCE_SCALE).abs() < 1e-5);

    let wewb = make_tfl_bolt(b"wewb");
    let wewb_day =
        tfl_lightning_lights_from([&wewb], |_| 8, frame, LightScaleMode::Daytime, 0.0, &cfg);
    assert!(wewb_day.is_empty());

    assert!((maeb_day[0].pos[3] - 14.0 * DAYTIME_RADIUS_SCALE).abs() < 1e-5);
    assert!((feli_day[0].pos[3] - 14.0 * DAYTIME_RADIUS_SCALE).abs() < 1e-5);
    assert!((feli_day[1].pos[3] - 14.0 * 0.90 * DAYTIME_RADIUS_SCALE).abs() < 1e-5);
    assert!((weba_day[0].pos[3] - 14.0 * DAYTIME_RADIUS_SCALE).abs() < 1e-5);
    assert!((nody_night[0].pos[3] - 12.0).abs() < 1e-5);
}

#[test]
fn daytime_skips_heuristic_flaming_debris_and_clamps_tightened_radii() {
    let frame = WorldFrame::new(64, 64);
    let cfg = ProjectileLightingConfig::defaults();

    let debris = mandrake_sim::ProjectileView {
        kind: crate::object_sprites::ObjectKind::Projectile,
        id: 42,
        record: 42,
        object: 42,
        definition: FourCC(*b"shrp"),
        owner: 0,
        target: None,
        world: [4096, 4096, 512],
        position: mandrake_math::Vec3Fixed::ZERO,
        velocity: [128, 0, 0],
        facing: 0,
        elevation: 0,
        heading: 0,
        pitch: 0,
        launched_tick: 0,
        collection: FourCC(*b"dwm2"),
        sequence: 24,
        frame: 0,
        view: 0,
        scale: 256,
        flags: 0,
        hidden: false,
        mirror_x: false,
        mirror_y: false,
        permutation: 0,
        shading_slot: 0,
        core: None,
        colour_row: None,
        transfer: (0, 0, 0),
    };

    let day_debris = configured_projectile_lights_from(
        std::slice::from_ref(&debris),
        |_| true,
        &[],
        frame,
        LightScaleMode::Daytime,
        0.0,
        &cfg,
    );
    assert!(day_debris.is_empty());

    let night_debris = configured_projectile_lights_from(
        std::slice::from_ref(&debris),
        |_| true,
        &[],
        frame,
        LightScaleMode::Night(1.0),
        0.0,
        &cfg,
    );
    assert_eq!(night_debris.len(), 1);
    assert!((night_debris[0].pos[3] - FIRE_LIGHT_RADIUS).abs() < 1e-5);
    assert!((night_debris[0].color[3] - AIRBORNE_FIRE_INTENSITY_MULT).abs() < 1e-5);

    assert!((LightScaleMode::Daytime.radius(12.5) - 7.5).abs() < 1e-5);
    assert!((LightScaleMode::Daytime.radius(3.5) - DAYTIME_RADIUS_MIN).abs() < 1e-5);
    assert!((LightScaleMode::Daytime.radius(2.0) - 2.0).abs() < 1e-5);
    assert!((LightScaleMode::Night(1.0).radius(12.5) - 12.5).abs() < 1e-5);
}

#[test]
fn negative_projectile_and_lightning_lights_emit_and_preserve_polarity() {
    let toml = r#"
[proj.void]
color = [1.0, 1.0, 1.0]
radius = 12.0
intensity = -2.0

[proj.vbig]
color = [1.0, 1.0, 0.2]
radius = 14.0
intensity = -4.5

[proj.fire]
color = [1.0, 0.55, 0.15]
radius = 12.0
intensity = 2.5

[ligh.dlgh]
color = [1.0, 1.0, 1.0]
radius = 13.0
intensity = -3.0

[tfl.ligh.tdlg]
color = [1.0, 1.0, 0.4]
radius = 11.0
intensity = -2.4
"#;
    let (cfg, diags) = ProjectileLightingConfig::with_override(toml, "neg.toml");
    assert_eq!(diags, []);

    let frame = WorldFrame::new(64, 64);
    let mk_proj = |id: u32, tag: &[u8; 4], world: [i32; 3]| mandrake_sim::ProjectileView {
        kind: crate::object_sprites::ObjectKind::Projectile,
        id,
        record: id as i32,
        object: id as i32,
        definition: FourCC(*tag),
        owner: 0,
        target: None,
        world,
        position: mandrake_math::Vec3Fixed::ZERO,
        velocity: [0, 0, 0],
        facing: 0,
        elevation: 0,
        heading: 0,
        pitch: 0,
        launched_tick: 0,
        collection: FourCC(*b"dwm2"),
        sequence: 22,
        frame: 0,
        view: 0,
        scale: 256,
        flags: 0,
        hidden: false,
        mirror_x: false,
        mirror_y: false,
        permutation: 0,
        shading_slot: 0,
        core: None,
        colour_row: None,
        transfer: (0, 0, 0),
    };
    let projs = [
        mk_proj(1, b"void", [5120, 5120, 1024]),
        mk_proj(2, b"vbig", [5300, 5120, 1024]),
        mk_proj(3, b"fire", [5200, 5120, 1024]),
    ];

    let night = configured_projectile_lights_from(
        &projs,
        |_| false,
        &[],
        frame,
        LightScaleMode::Night(1.0),
        0.0,
        &cfg,
    );
    assert_eq!(
        night.len(),
        2,
        "same-polarity negative lights dedup while opposite polarity stays separate: {night:?}"
    );
    let neg = night
        .iter()
        .find(|l| l.color[3] < 0.0)
        .expect("negative light");
    let pos = night
        .iter()
        .find(|l| l.color[3] > 0.0)
        .expect("positive light");
    assert!((neg.color[3] - (-4.5)).abs() < 1e-5, "got {}", neg.color[3]);
    assert!((pos.color[3] - 2.5).abs() < 1e-5, "got {}", pos.color[3]);

    let day = configured_projectile_lights_from(
        &projs,
        |_| false,
        &[],
        frame,
        LightScaleMode::Daytime,
        0.0,
        &cfg,
    );
    assert_eq!(day.len(), 2);
    let day_neg = day.iter().find(|l| l.color[3] < 0.0).expect("day negative");
    assert!((day_neg.color[3] - (-4.5 * DAYTIME_BOUNCE_SCALE)).abs() < 1e-5);

    let record = mandrake_sim::lightning::LightningRecord {
        index: 1,
        identifier: 7,
        system: FourCC(*b"dlgh"),
        source: (0, 0),
        target: (1, 1),
        origin: [4096, 4096, 1024],
        mid1: [4608, 4608, 1280],
        mid2: [5632, 5632, 1280],
        end: [6144, 6144, 1024],
        head: [6144, 6144, 1024],
        last: [6144, 6144, 1024],
        segments: 8,
        state: 1,
        state_ticks: 0,
        travel_ticks: 6,
        ticks: 4,
    };
    let night_bolt = lightning_lights_from(
        &[record],
        |_| 8,
        frame,
        LightScaleMode::Night(1.0),
        0.0,
        &cfg,
    );
    assert_eq!(night_bolt.len(), 2);
    assert!(night_bolt.iter().all(|l| l.color[3] < 0.0));

    let day_bolt =
        lightning_lights_from(&[record], |_| 8, frame, LightScaleMode::Daytime, 0.0, &cfg);
    assert_eq!(day_bolt.len(), 2);
    assert!(day_bolt.iter().all(|l| l.color[3] < 0.0));

    let tfl_bolt = mandrake_tfl_sim::lightning::TflLightning {
        identifier: 3,
        definition: FourCC(*b"tdlg"),
        source: 0,
        source_id: 1,
        target: 2,
        target_id: 3,
        start: [4096, 4096, 1024],
        control: [[4608, 4608, 1280], [5632, 5632, 1280]],
        end: [6144, 6144, 1024],
        last: [6144, 6144, 1024],
        tip: [6144, 6144, 1024],
        age: 4,
        duration: 6,
        length: 4,
        state: 1,
        state_ticks: 0,
    };
    let tfl_day = tfl_lightning_lights_from(
        [&tfl_bolt],
        |_| 8,
        frame,
        LightScaleMode::Daytime,
        0.0,
        &cfg,
    );
    assert_eq!(tfl_day.len(), 2);
    assert!(tfl_day.iter().all(|l| l.color[3] < 0.0));
}

#[test]
fn apply_ambient_pulse_daytime_and_night_never_brightens() {
    let pulse_color = [0.40, 0.48, 0.78];

    let day_none = apply_ambient_pulse([1.0, 1.0, 1.0], false, None);
    assert_eq!(day_none.ambient_blend, 0.0);
    assert_eq!(day_none.ambient_tint, [1.0, 1.0, 1.0]);

    let day_low = apply_ambient_pulse(
        [1.0, 1.0, 1.0],
        false,
        Some(crate::fire_fx::AmbientPulse {
            darkness: 0.25,
            color: pulse_color,
        }),
    );
    let day_mid = apply_ambient_pulse(
        [1.0, 1.0, 1.0],
        false,
        Some(crate::fire_fx::AmbientPulse {
            darkness: 0.60,
            color: pulse_color,
        }),
    );
    let day_max = apply_ambient_pulse(
        [1.0, 1.0, 1.0],
        false,
        Some(crate::fire_fx::AmbientPulse {
            darkness: 1.0,
            color: pulse_color,
        }),
    );
    assert!(day_low.ambient_blend > 0.0 && day_low.ambient_blend < day_mid.ambient_blend);
    assert!(day_mid.ambient_blend < day_max.ambient_blend && day_max.ambient_blend == 1.0);
    let eff_unlit = |r: ResolvedSceneAmbient| {
        [
            1.0 + (r.ambient_tint[0] - 1.0) * r.ambient_blend,
            1.0 + (r.ambient_tint[1] - 1.0) * r.ambient_blend,
            1.0 + (r.ambient_tint[2] - 1.0) * r.ambient_blend,
        ]
    };
    let u_low = eff_unlit(day_low);
    let u_mid = eff_unlit(day_mid);
    let u_max = eff_unlit(day_max);
    for c in 0..3 {
        assert!(1.0 > u_low[c] && u_low[c] > u_mid[c] && u_mid[c] > u_max[c]);
    }
    assert!(u_mid[2] > u_mid[0] && u_mid[2] > u_mid[1]);

    for base in [
        [0.325, 0.377, 0.481],
        [0.12, 0.14, 0.18],
        [0.85, 0.663, 0.527],
    ] {
        let night_pulsed = apply_ambient_pulse(
            base,
            true,
            Some(crate::fire_fx::AmbientPulse {
                darkness: 0.60,
                color: pulse_color,
            }),
        );
        assert_eq!(night_pulsed.ambient_blend, 1.0);
        for c in 0..3 {
            assert!(
                night_pulsed.ambient_tint[c] <= base[c] + 1e-6,
                "night map must never brighten on channel {c}: base={base:?} pulsed={:?}",
                night_pulsed.ambient_tint
            );
        }
    }

    let spec = ProjectileLightSpec {
        color: [0.45, 0.78, 1.0],
        radius: 12.0,
        intensity: 2.0,
        daytime_intensity: None,
        flicker: 0.0,
        glow: None,
        spark_style: projectiles::SparkStyle::None,
    };
    let b0 = LightScaleMode::Blended {
        blend: 0.0,
        map_intensity: 1.0,
    };
    let b5 = LightScaleMode::Blended {
        blend: 0.5,
        map_intensity: 1.0,
    };
    let b1 = LightScaleMode::Blended {
        blend: 1.0,
        map_intensity: 1.0,
    };
    assert_eq!(
        b0.projectile_intensity(&spec),
        LightScaleMode::Daytime.projectile_intensity(&spec)
    );
    assert_eq!(
        b1.projectile_intensity(&spec),
        LightScaleMode::Night(1.0).projectile_intensity(&spec)
    );
    assert!(
        b5.projectile_intensity(&spec) > b0.projectile_intensity(&spec)
            && b5.projectile_intensity(&spec) < b1.projectile_intensity(&spec)
    );
    assert!(b5.radius(12.0) > b0.radius(12.0) && b5.radius(12.0) < b1.radius(12.0));
}

#[test]
fn directional_sun_keys_parse_validate_and_resolve() {
    let toml = r#"
[map.lots]
darkness = 0.58
ambient_color = [0.72, 0.46, 0.42]
light_intensity = 0.85
sun_elevation = 14.0
sun_azimuth = -134.3
sun_color = [1.0, 0.56, 0.24]
sun_intensity = 0.65
sun_shadow_strength = 0.60
sun_softness = 1.75

[map.days]
darkness = 0.0
sun_elevation = 45.0
sun_shadow_strength = 0.50

[map.idle]
darkness = 0.65
sun_elevation = 14.0
sun_intensity = 0.0
sun_shadow_strength = 0.0
"#;
    let (cfg, diags) = LightingConfig::with_override(toml, "sun.toml");
    assert_eq!(diags, []);

    let lots = resolve_lighting(Lighting::On, &cfg, &LightingLayer::default(), "lots");
    assert!(lots.enabled);
    let sun = lots.sun.expect("lots must activate directional sun");
    assert_eq!(sun.elevation, 14.0);
    assert_eq!(sun.azimuth, -134.3);
    assert_eq!(sun.color, [1.0, 0.56, 0.24]);
    assert_eq!(sun.intensity, 0.65);
    assert_eq!(sun.shadow_strength, 0.60);
    assert_eq!(sun.softness, 1.75);
    assert_eq!(
        sun.direction(),
        mandrake_view::water::light_from_angles(14.0, -134.3)
    );
    let cli_override = LightingLayer {
        sun_softness: Some(0.0),
        ..Default::default()
    };
    let lots_sharp = resolve_lighting(Lighting::On, &cfg, &cli_override, "lots");
    assert_eq!(lots_sharp.sun.expect("sun").softness, 0.0);

    let lots_off = resolve_lighting(Lighting::Off, &cfg, &LightingLayer::default(), "lots");
    assert!(!lots_off.enabled);
    assert!(lots_off.sun.is_none());

    let days = resolve_lighting(Lighting::On, &cfg, &LightingLayer::default(), "days");
    assert!(
        !days.enabled,
        "darkness = 0.0 with sun stays on daytime path"
    );
    assert_eq!(days.ambient_tint, [1.0, 1.0, 1.0]);
    let day_sun = days.sun.expect("days must activate directional sun");
    assert_eq!(day_sun.elevation, 45.0);
    assert_eq!(day_sun.azimuth, DEFAULT_SUN_AZIMUTH);
    assert_eq!(day_sun.color, DEFAULT_SUN_COLOR);
    assert_eq!(day_sun.intensity, 0.0);
    assert_eq!(day_sun.shadow_strength, 0.50);
    assert_eq!(day_sun.softness, DEFAULT_SUN_SOFTNESS);

    let idle = resolve_lighting(Lighting::On, &cfg, &LightingLayer::default(), "idle");
    assert!(idle.enabled);
    assert!(idle.sun.is_none());

    let bad_toml = r#"
[map.bad1]
sun_elevation = 1.0
sun_azimuth = 400.0
sun_color = [1.5, 0.0, 0.0]
sun_intensity = 4.0
sun_shadow_strength = 1.2
sun_softness = 3.5
"#;
    let (_, bad_diags) = LightingConfig::with_override(bad_toml, "bad_sun.toml");
    assert_eq!(bad_diags.len(), 6, "got {bad_diags:?}");
}

#[test]
fn light_intensity_upper_bound_mac_roman_accepted_and_invalid_map_tag_rejected() {
    let ok = "[map.ok01]\nlight_intensity = 20.0\n[map.\"éabc\"]\ndarkness = 0.5\n";
    let (ok_cfg, ok_diags) = LightingConfig::with_override(ok, "ok.toml");
    assert!(ok_diags.is_empty(), "{ok_diags:?}");
    assert!(ok_cfg.has_map("éabc"));

    let bad = "[map.bad1]\nlight_intensity = 20.1\n[map.\"éab\"]\ndarkness = 0.5\n[map.\"🦀abc\"]\ndarkness = 0.5\n";
    let (_, bad_diags) = LightingConfig::with_override(bad, "bad.toml");
    assert_eq!(bad_diags.len(), 3, "{bad_diags:?}");
    assert!(bad_diags.iter().any(|d| d.message.contains("from 0 to 20")));
    assert_eq!(
        bad_diags
            .iter()
            .filter(|d| d.message.contains("Mac Roman FourCC"))
            .count(),
        2
    );
}

#[test]
fn lighting_landscape_keys_enforce_map_scope_mutual_exclusion_layering_and_daytime_guard() {
    let dir = std::path::Path::new("presets_dir");
    let valid = r#"
neutral_landscape_shading = false

[default]
neutral_landscape_shading = false

[map.unlt]
landscape_tag = "ul01"
neutral_landscape_shading = true

[map.file]
landscape_file = "unlit/01tf.256"

[map.nit1]
landscape_tag = "nt01"
neutral_landscape_shading = true
darkness = 0.55
ambient_color = [0.45, 0.55, 0.72]

[tfl.map.03di]
landscape_tag = "td03"
neutral_landscape_shading = true
"#;
    let (base_cfg, diags) = LightingConfig::with_override_from_dir(valid, "preset.toml", Some(dir));
    assert!(diags.is_empty(), "{diags:?}");

    let unlt_resolved =
        resolve_lighting(Lighting::On, &base_cfg, &LightingLayer::default(), "unlt");
    assert!(
        !unlt_resolved.enabled,
        "map table with only landscape_tag + neutral_landscape_shading must NOT trigger 0.4 fallback night darkness"
    );
    assert_eq!(unlt_resolved.ambient_tint, [1.0, 1.0, 1.0]);

    let unlt_layer =
        base_cfg.resolved_map_layer_in(Game::Myth2, "unlt", "Unlit Map", &LightingLayer::default());
    assert_eq!(
        unlt_layer.landscape,
        Some(crate::landscape_override::LandscapeSource::Tag(FourCC(
            *b"ul01"
        )))
    );
    assert_eq!(unlt_layer.neutral_landscape_shading, Some(true));

    let file_resolved =
        resolve_lighting(Lighting::On, &base_cfg, &LightingLayer::default(), "file");
    assert!(!file_resolved.enabled);
    let file_layer =
        base_cfg.resolved_map_layer_in(Game::Myth2, "file", "File Map", &LightingLayer::default());
    assert_eq!(
        file_layer.landscape,
        Some(crate::landscape_override::LandscapeSource::File {
            base_dir: Some(dir.to_path_buf()),
            rel_path: "unlit/01tf.256".to_owned(),
        })
    );

    let nit1_resolved =
        resolve_lighting(Lighting::On, &base_cfg, &LightingLayer::default(), "nit1");
    assert!(nit1_resolved.enabled);

    let tfl_resolved = resolve_lighting_in(
        Game::Tfl,
        Lighting::On,
        &base_cfg,
        &LightingLayer::default(),
        "03di",
    );
    assert!(
        tfl_resolved.enabled,
        "shipped TFL 03di darkness remains active when sidecar adds landscape_tag"
    );

    let (parsed_sidecar, s_diags) = parse_preset_file(
        "[lighting.map.unlt]\nlandscape_tag = \"ul01\"\n",
        "sidecar.toml",
    );
    assert!(s_diags.is_empty(), "{s_diags:?}");
    let sidecar_layer = parsed_sidecar.lighting;
    let (user_cfg, u_diags) = LightingConfig::with_override_from_dir(
        "[map.unlt]\nlandscape_file = \"override.256\"\n",
        "mandrake.toml",
        Some(dir),
    );
    assert!(u_diags.is_empty(), "{u_diags:?}");
    let merged = user_cfg.with_sidecars(vec![sidecar_layer]);
    let merged_layer =
        merged.resolved_map_layer_in(Game::Myth2, "unlt", "Unlit", &LightingLayer::default());
    assert_eq!(
        merged_layer.landscape,
        Some(crate::landscape_override::LandscapeSource::File {
            base_dir: Some(dir.to_path_buf()),
            rel_path: "override.256".to_owned(),
        }),
        "user mandrake.toml landscape_file must replace sidecar landscape_tag"
    );

    for (label, bad) in [
        ("root_tag", "landscape_tag = \"ul01\"\n"),
        ("default_file", "[default]\nlandscape_file = \"a.256\"\n"),
        (
            "both_same_table",
            "[map.unlt]\nlandscape_tag = \"ul01\"\nlandscape_file = \"a.256\"\n",
        ),
        ("bad_neutral", "[map.unlt]\nneutral_landscape_shading = 1\n"),
    ] {
        let (_, bad_diags) = LightingConfig::with_override(bad, label);
        assert!(
            !bad_diags.is_empty(),
            "expected `{label}` to produce a diagnostic"
        );
    }
}

#[test]
fn sidecar_map_parsing_validation_and_combined_zero_diagnostics() {
    let combined = r#"
plugin = "Combined Mod"

[map.MyMp]
darkness = 0.75
ambient_color = [0.40, 0.50, 0.70]
light_intensity = 0.85

[tfl.map.03DI]
darkness = 0.60
ambient_color = [0.50, 0.60, 0.80]
light_intensity = 0.90

[proj.cmpr]
color = [0.35, 0.95, 0.45]
radius = 12.0
intensity = 1.4

[ligh.cmlg]
color = [0.60, 0.45, 1.0]
radius = 13.0
intensity = 1.6

[tfl.proj.tcpr]
color = [1.0, 0.50, 0.20]
radius = 11.0
intensity = 1.3

[tfl.ligh.tclg]
color = [0.45, 0.85, 1.0]
radius = 14.0
intensity = 1.7
"#;
    let (parsed, diags) = parse_preset_file(combined, "combined.lighting.toml");
    assert!(diags.is_empty(), "expected zero diagnostics, got {diags:?}");
    assert_eq!(parsed.plugin_names, vec!["Combined Mod".to_owned()]);
    assert_eq!(
        parsed.lighting.maps.get("mymp"),
        Some(&LightingLayer {
            darkness: Some(0.75),
            ambient_color: Some([0.40, 0.50, 0.70]),
            light_intensity: Some(0.85),
            ..Default::default()
        })
    );
    assert_eq!(
        parsed.lighting.maps.get("tfl.03di"),
        Some(&LightingLayer {
            darkness: Some(0.60),
            ambient_color: Some([0.50, 0.60, 0.80]),
            light_intensity: Some(0.90),
            ..Default::default()
        })
    );
    assert!(
        parsed
            .projectile_lighting
            .myth2
            .proj
            .contains_key(&FourCC(*b"cmpr"))
    );
    assert!(
        parsed
            .projectile_lighting
            .myth2
            .ligh
            .contains_key(&FourCC(*b"cmlg"))
    );
    assert!(
        parsed
            .projectile_lighting
            .tfl
            .proj
            .contains_key(&FourCC(*b"tcpr"))
    );
    assert!(
        parsed
            .projectile_lighting
            .tfl
            .ligh
            .contains_key(&FourCC(*b"tclg"))
    );

    let tfl_default = r#"
game = "tfl"
[map.ab12]
darkness = 0.70
ambient_color = [0.45, 0.55, 0.75]
"#;
    let (tfl_parsed, tfl_diags) = parse_preset_file(tfl_default, "tfl.lighting.toml");
    assert!(tfl_diags.is_empty(), "{tfl_diags:?}");
    assert!(tfl_parsed.lighting.maps.contains_key("tfl.ab12"));
    assert!(!tfl_parsed.lighting.maps.contains_key("ab12"));

    let invalid = r#"
game = "myth3"
unknown_root = 1

[map.toolong]
darkness = 0.5

[map.good]
darkness = 0.65
ambient_color = [1.5, 0.2, 0.3]
light_intensity = -1.0
bogus = true

[tfl.map.ab]
darkness = 0.5

[tfl.map.ok01]
darkness = 1.5
light_intensity = 0.8

[tfl.unknown_sub]
x = 1

[proj.badp]
radius = -2.0
"#;
    let (bad_parsed, bad_diags) = parse_preset_file(invalid, "bad.lighting.toml");
    assert!(
        bad_diags
            .common
            .iter()
            .any(|d| d.message.contains("`game`"))
    );
    assert!(
        bad_diags
            .common
            .iter()
            .any(|d| d.message.contains("unknown key `unknown_root`"))
    );
    assert!(
        bad_diags
            .common
            .iter()
            .any(|d| d.message.contains("unknown key `tfl.unknown_sub`"))
    );
    assert!(
        bad_diags
            .lighting
            .iter()
            .any(|d| d.message.contains("[map.toolong]"))
    );
    assert!(
        bad_diags
            .lighting
            .iter()
            .any(|d| d.message.contains("`ambient_color`"))
    );
    assert!(
        bad_diags
            .lighting
            .iter()
            .any(|d| d.message.contains("`light_intensity`"))
    );
    assert!(
        bad_diags
            .lighting
            .iter()
            .any(|d| d.message.contains("unknown key `bogus`"))
    );
    assert!(
        bad_diags
            .lighting
            .iter()
            .any(|d| d.message.contains("[tfl.map.ab]"))
    );
    assert!(
        bad_diags
            .lighting
            .iter()
            .any(|d| d.message.contains("[tfl.map.ok01]") && d.message.contains("`darkness`"))
    );
    assert!(
        bad_diags
            .projectile_lighting
            .iter()
            .any(|d| d.message.contains("[proj.badp]"))
    );
    assert_eq!(
        bad_parsed.lighting.maps.get("good"),
        Some(&LightingLayer {
            darkness: Some(0.65),
            ambient_color: None,
            light_intensity: None,
            ..Default::default()
        })
    );
    assert_eq!(
        bad_parsed.lighting.maps.get("tfl.ok01"),
        Some(&LightingLayer {
            darkness: None,
            ambient_color: None,
            light_intensity: Some(0.8),
            ..Default::default()
        })
    );

    let non_table = "map = 42\n[tfl]\nmap = \"nope\"\n";
    let (_, nt_diags) = parse_preset_file(non_table, "nt.lighting.toml");
    assert!(
        nt_diags
            .lighting
            .iter()
            .any(|d| d.message.contains("`map` must be a table"))
    );
    assert!(
        nt_diags
            .lighting
            .iter()
            .any(|d| d.message.contains("`tfl.map` must be a table"))
    );

    let (_, conf_diags) = parse_projectile_lighting_table(
        "[map.cr01]\ndarkness = 0.5\n[tfl.map.03di]\ndarkness = 0.5\n",
        "mandrake.toml",
    );
    assert_eq!(
        conf_diags.len(),
        2,
        "expected [projectile_lighting] to still reject map tables: {conf_diags:?}"
    );
}

#[test]
fn projectile_bounds_reject_out_of_range_and_accept_boundaries() {
    let valid = r#"
[proj.ok01]
radius = 256.0
intensity = 50.0
daytime_intensity = -50.0
blast_radius = 256.0
blast_intensity = -50.0
shockwave_radius = 256.0
"#;
    let (_, ok_diags) = parse_projectile_lighting_table(valid, "ok.toml");
    assert!(ok_diags.is_empty(), "{ok_diags:?}");

    let invalid = r#"
[proj.bad1]
radius = 256.1
intensity = 50.1
daytime_intensity = -50.1
blast_radius = 300.0
blast_intensity = 55.0
shockwave_radius = 257.0
"#;
    let (_, bad_diags) = parse_projectile_lighting_table(invalid, "bad.toml");
    assert_eq!(bad_diags.len(), 6, "{bad_diags:?}");
}
