use crate::lighting::projectiles::{ProjectileLightingConfig, SparkStyle};
use crate::object_sprites::{DrawnObject, ObjectKind};
use mandrake_common::FourCC;
use mandrake_render::PointLight;
use mandrake_render::fire::MAX_FIRE_EMBERS;
use mandrake_sim::explosions::Explosion;
use mandrake_sim::{CombatEvent, Simulation};
use mandrake_tag::projectile::{DAMAGE_FLAG_AREA, DAMAGE_FLAG_DELAYED_EXPLOSION};
use mandrake_tag::{DamageDefinition, LandscapeShading};
use mandrake_view::billboard::{BILLBOARD_FLAG_FIRE_CONTRAIL, BILLBOARD_FLAG_LIGHTNING_GLOW};
use std::sync::Arc;

use super::collect::{FlameCluster, MAX_FIRE_LIGHTS};
use super::embers::{ActiveProjectileTrailSource, EmberKind, MAX_ELECTRIC_SPARKS};
use super::*;

fn dummy_object(collection: FourCC, sequence: u8, scale: i32, pos: [f32; 3]) -> DrawnObject {
    DrawnObject {
        kind: ObjectKind::Dormant,
        object: 1,
        world: [0, 0, 0],
        position: pos,
        velocity: [0, 0, 0],
        facing: 0,
        collection,
        sequence,
        frame: 0,
        view: 0,
        scale,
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
    }
}

fn dummy_explosion(
    definition: FourCC,
    damage_type: i16,
    created: u32,
    slot: i16,
    point: [i32; 3],
    radius: i16,
) -> Explosion {
    Explosion {
        definition,
        damage: DamageDefinition {
            damage_type,
            flags: DAMAGE_FLAG_DELAYED_EXPLOSION,
            damage_lower_bound: 1280,
            damage_delta: 0,
            radius_lower_bound: radius,
            radius_delta: 0,
            word_0c: 195,
            word_0e: 0,
        },
        reach: 195,
        radius,
        victims: Vec::new(),
        owner: 0,
        point,
        created,
        info: None,
        slot,
        updating: false,
    }
}

#[test]
fn classifies_myth2_fire_explosion_and_smoke_tags() {
    assert_eq!(
        classify_local_surface(FourCC(*b"fire"), 0, false),
        FireKind::Flame
    );
    assert_eq!(
        classify_local_surface(FourCC(*b"fire"), 1, false),
        FireKind::None
    );
    assert_eq!(
        classify_local_surface(FourCC(*b"11cf"), 0, false),
        FireKind::Flame
    );
    assert_eq!(
        classify_local_surface(FourCC(*b"dwnt"), 24, false),
        FireKind::Explosion
    );
    assert_eq!(
        classify_local_surface(FourCC(*b"dwmo"), 23, false),
        FireKind::Explosion
    );
    assert_eq!(
        classify_local_surface(FourCC(*b"maud"), 26, false),
        FireKind::Flame
    );
    assert_eq!(
        classify_local_surface(FourCC(*b"inme"), 12, false),
        FireKind::Smoke
    );
    assert_eq!(
        classify_local_surface(FourCC(*b"dwnt"), 26, false),
        FireKind::Smoke
    );
    assert_eq!(
        classify_local_surface(FourCC(*b"wate"), 3, true),
        FireKind::Contrail
    );
    assert_eq!(
        classify_local_surface(FourCC(*b"wate"), 3, false),
        FireKind::None
    );

    assert_eq!(
        classify_drawn_object(FourCC(*b"dwm2"), 24, 256, false, true),
        FireKind::Explosion
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"dwm2"), 24, 112, false, true),
        FireKind::Contrail
    );
    assert_eq!(
        FireKind::Contrail.billboard_flag(),
        BILLBOARD_FLAG_FIRE_CONTRAIL
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"dwm2"), 27, 256, false, false),
        FireKind::None
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"dwm2"), 22, 256, false, false),
        FireKind::None
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"dwm2"), 26, 256, false, false),
        FireKind::Smoke
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"dwm2"), 0, 256, true, true),
        FireKind::None
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"ma02"), 10, 256, false, true),
        FireKind::Explosion
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"ma02"), 23, 256, false, true),
        FireKind::Flame
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"ma02"), 26, 256, false, true),
        FireKind::Flame
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"casm"), 4, 256, false, false),
        FireKind::None
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"arch"), 22, 256, false, true),
        FireKind::Contrail
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"arch"), 22, 256, false, false),
        FireKind::None
    );
    assert_eq!(
        classify_scenery(Some(FourCC(*b"tito")), false),
        FireKind::Flame
    );
    assert_eq!(classify_scenery(None, true), FireKind::Flame);
    assert_eq!(
        classify_scenery(Some(FourCC(*b"01tr")), false),
        FireKind::None
    );

    assert_eq!(
        classify_drawn_object(FourCC(*b"albo"), 2, 256, false, false),
        FireKind::MagicGlow
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"shad"), 12, 256, false, false),
        FireKind::MagicGlow
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"Shad"), 13, 256, false, false),
        FireKind::MagicGlow
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"Shad"), 8, 256, false, false),
        FireKind::None
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"sorc"), 10, 256, false, false),
        FireKind::MagicGlow
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"sorc"), 6, 256, false, false),
        FireKind::None
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"ma02"), 11, 256, false, false),
        FireKind::Explosion
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"ligh"), 3, 256, false, false),
        FireKind::LightningGlow
    );
    assert_eq!(
        classify_drawn_object(FourCC(*b"ligh"), 4, 256, false, false),
        FireKind::Smoke
    );
    assert_eq!(
        classify_local_surface(FourCC(*b"ligh"), 3, false),
        FireKind::LightningGlow
    );
    assert_eq!(
        classify_local_surface(FourCC(*b"shad"), 12, false),
        FireKind::MagicGlow
    );
    assert_eq!(
        classify_local_surface(FourCC(*b"sorc"), 10, false),
        FireKind::MagicGlow
    );
    assert_eq!(
        classify_local_surface(FourCC(*b"maud"), 10, false),
        FireKind::Explosion
    );

    let defaults = ProjectileLightingConfig::defaults();
    assert_eq!(
        classify_drawn_object_with_config(
            FourCC(*b"ma02"),
            10,
            256,
            false,
            true,
            Some(FourCC(*b"maeb")),
            &defaults,
        ),
        FireKind::Explosion
    );
    assert_eq!(
        classify_drawn_object_with_config(
            FourCC(*b"albo"),
            2,
            256,
            false,
            false,
            Some(FourCC(*b"alma")),
            &defaults,
        ),
        FireKind::MagicGlow
    );
    assert_eq!(
        classify_drawn_object_with_config(
            FourCC(*b"dwar"),
            7,
            256,
            false,
            false,
            Some(FourCC(*b"dwbl")),
            &defaults,
        ),
        FireKind::None
    );
    assert_eq!(
        classify_drawn_object_with_config(
            FourCC(*b"arch"),
            22,
            256,
            false,
            true,
            Some(FourCC(*b"araf")),
            &defaults,
        ),
        FireKind::Contrail
    );

    let (disabled_cfg, diags) = ProjectileLightingConfig::with_override(
        "[proj.alma]\nenabled = false\n[proj.plmg]\ncolor = [0.2, 0.9, 0.7]\n[ligh.feli]\nenabled = false\n",
        "override.toml",
    );
    assert!(diags.is_empty());
    assert_eq!(
        classify_drawn_object_with_config(
            FourCC(*b"albo"),
            2,
            256,
            false,
            true,
            Some(FourCC(*b"alma")),
            &disabled_cfg,
        ),
        FireKind::None
    );
    assert_eq!(
        classify_drawn_object_with_config(
            FourCC(*b"cust"),
            0,
            256,
            false,
            false,
            Some(FourCC(*b"plmg")),
            &disabled_cfg,
        ),
        FireKind::MagicGlow
    );
    assert_eq!(
        classify_drawn_object_with_config(
            FourCC(*b"cust"),
            0,
            256,
            true,
            false,
            Some(FourCC(*b"plmg")),
            &disabled_cfg,
        ),
        FireKind::None
    );
    assert_eq!(lightning_glow_flag(FourCC(*b"feli"), &disabled_cfg), 0);
    assert_eq!(
        lightning_glow_flag(FourCC(*b"fe2l"), &disabled_cfg),
        BILLBOARD_FLAG_LIGHTNING_GLOW
    );
}

#[test]
fn flying_sparks_produce_zero_shockwaves_blast_lights_or_radial_bursts() {
    let mut sim = Simulation::new(0);
    sim.current_tick = 748;
    let mesh_cells = (128, 128);
    let mut state = FireFxState::default();

    let sparks = vec![
        dummy_object(FourCC(*b"dwm2"), 27, 256, [4.0, 1.0, 2.0]),
        dummy_object(FourCC(*b"dwm2"), 24, 110, [8.0, 1.5, 5.0]),
        dummy_object(FourCC(*b"dwm2"), 24, 120, [-6.0, 1.2, 3.0]),
        dummy_object(FourCC(*b"dwm2"), 24, 256, [0.5, 0.8, 0.2]),
        dummy_object(FourCC(*b"ma02"), 23, 256, [12.0, 2.0, -4.0]),
        dummy_object(FourCC(*b"ma02"), 26, 256, [14.0, 2.0, -4.0]),
        dummy_object(FourCC(*b"arch"), 22, 256, [20.0, 1.0, 0.0]),
    ];
    let fx = collect_fire_effects(
        &mut state,
        &[],
        &sparks,
        &sim,
        mesh_cells,
        &[],
        [0.0, 0.0, 0.0],
        748.0 / 30.0,
        65536,
        false,
        FireLightEnvironment::default(),
    );
    assert!(fx.distortions.is_empty());
    assert!(fx.lights.is_empty());
    assert!(fx.embers.is_empty());
}

#[test]
fn authoritative_fiery_explosion_produces_no_shockwave_and_one_decaying_blast() {
    let mut sim = Simulation::new(0);
    let mesh_cells = (128, 128);
    let mut state = FireFxState::default();

    sim.current_tick = 101;
    sim.combat.explosions.push(dummy_explosion(
        FourCC(*b"wiex"),
        0,
        100,
        0,
        [5120, 5120, 0],
        3072,
    ));
    sim.combat.explosions.push(dummy_explosion(
        FourCC(*b"fels"),
        8,
        100,
        1,
        [5120, 5120, 0],
        1024,
    ));
    let non_fire = collect_fire_effects(
        &mut state,
        &[],
        &[],
        &sim,
        mesh_cells,
        &[],
        [0.0, 0.0, 0.0],
        101.0 / 30.0,
        65536,
        false,
        FireLightEnvironment::default(),
    );
    assert!(non_fire.distortions.is_empty());
    assert!(non_fire.lights.is_empty());
    assert!(non_fire.embers.is_empty());

    sim.combat.explosions.clear();
    sim.current_tick = 738;
    let bottle_expl = dummy_explosion(FourCC(*b"dwbl"), 0, 737, 0, [5120, 5120, 0], 1152);
    sim.combat.explosions.push(bottle_expl);

    let at_detonation = collect_fire_effects(
        &mut state,
        &[],
        &[],
        &sim,
        mesh_cells,
        &[],
        [0.0, 0.0, 0.0],
        738.0 / 30.0,
        65536,
        false,
        FireLightEnvironment::default(),
    );
    assert!(at_detonation.distortions.is_empty());
    assert_eq!(at_detonation.lights.len(), 1);
    assert!(!at_detonation.embers.is_empty());
    let initial_intensity = at_detonation.lights[0].color[3];

    sim.current_tick = 742;
    let mid_blast = collect_fire_effects(
        &mut state,
        &[],
        &[],
        &sim,
        mesh_cells,
        &[],
        [0.0, 0.0, 0.0],
        742.0 / 30.0,
        65536,
        false,
        FireLightEnvironment::default(),
    );
    assert!(mid_blast.distortions.is_empty());
    assert_eq!(mid_blast.lights.len(), 1);
    assert!(mid_blast.lights[0].color[3] < initial_intensity);
    assert!(!mid_blast.embers.is_empty());

    sim.current_tick = 762;
    let expired = collect_fire_effects(
        &mut state,
        &[],
        &[],
        &sim,
        mesh_cells,
        &[],
        [0.0, 0.0, 0.0],
        762.0 / 30.0,
        65536,
        false,
        FireLightEnvironment::default(),
    );
    assert!(expired.distortions.is_empty());
    assert!(expired.lights.is_empty());
    assert!(expired.embers.is_empty());
}

#[test]
fn sparks_advance_smoothly_at_240fps_across_nudges_panning_and_blast_pruning() {
    let mut sim = Simulation::new(0);
    let mesh_cells = (128, 128);
    let mut state = FireFxState::default();

    sim.current_tick = 520;
    sim.combat.explosions.push(dummy_explosion(
        FourCC(*b"dwbl"),
        0,
        500,
        0,
        [4096, 4096, 0],
        1024,
    ));
    sim.combat.explosions.push(dummy_explosion(
        FourCC(*b"dwbl"),
        0,
        519,
        1,
        [6144, 6144, 0],
        1280,
    ));

    let torches = [PointLight {
        pos: [12.0, 1.0, 12.0, 5.5],
        color: [1.0, 0.44, 0.08, 1.3],
    }];

    let dt = 1.0f32 / 240.0;
    let max_expected_step = 0.08f32;
    let mut prev_positions: std::collections::HashMap<u64, [f32; 3]> =
        std::collections::HashMap::new();
    let mut saw_blast_prune = false;
    let mut verified_pairs = 0usize;

    for frame in 0..80 {
        let t = 10.0 + frame as f32 * dt;
        let ticks_elapsed = (frame / 8) as u32;
        sim.current_tick = 520 + ticks_elapsed;
        let frac = (frame % 8) * 8192;

        let nudge = (frame as f32 * 0.37).sin() * 0.04;
        let fire_objs = vec![
            dummy_object(FourCC(*b"fire"), 0, 256, [2.0 + nudge, 0.0, 3.0 - nudge]),
            dummy_object(FourCC(*b"fire"), 0, 256, [20.0 - nudge, 0.0, 20.0 + nudge]),
        ];
        let cam_x = if frame % 2 == 0 { 0.0 } else { 25.0 };
        let prev_blast_count = state.blasts.len();

        let fx = collect_fire_effects(
            &mut state,
            &[],
            &fire_objs,
            &sim,
            mesh_cells,
            &torches,
            [cam_x, 0.0, cam_x],
            t,
            frac,
            false,
            FireLightEnvironment::default(),
        );
        assert!(
            fx.distortions.iter().all(|d| d.params[3] == 0.0),
            "only heat-haze distortions should be emitted"
        );
        if prev_blast_count == 2 && state.blasts.len() == 1 {
            saw_blast_prune = true;
        }

        let mut next_positions = std::collections::HashMap::with_capacity(state.embers.len());
        for e in &state.embers {
            if let Some(&prev) = prev_positions.get(&e.id) {
                let dx = e.pos[0] - prev[0];
                let dy = e.pos[1] - prev[1];
                let dz = e.pos[2] - prev[2];
                let step = (dx * dx + dy * dy + dz * dz).sqrt();
                assert!(
                    step <= max_expected_step,
                    "ember {} ({:?}) jumped {step} cells in one 1/240s frame at frame {frame}",
                    e.id,
                    e.kind,
                );
                verified_pairs += 1;
            }
            next_positions.insert(e.id, e.pos);
        }
        prev_positions = next_positions;
    }

    assert!(saw_blast_prune, "older blast must have expired and pruned");
    assert!(verified_pairs > 500, "expected many continuous ember steps");
}

#[test]
fn paused_freezes_embers_in_place() {
    let mut sim = Simulation::new(0);
    sim.current_tick = 100;
    let mesh_cells = (128, 128);
    let mut state = FireFxState::default();

    let fire_objs = vec![dummy_object(FourCC(*b"fire"), 0, 256, [5.0, 0.0, 5.0])];
    sim.combat.explosions.push(dummy_explosion(
        FourCC(*b"dwbl"),
        0,
        99,
        0,
        [5120, 5120, 0],
        1152,
    ));

    let initial = collect_fire_effects(
        &mut state,
        &[],
        &fire_objs,
        &sim,
        mesh_cells,
        &[],
        [0.0, 0.0, 0.0],
        1.0,
        65536,
        false,
        FireLightEnvironment::default(),
    );
    assert!(!initial.embers.is_empty());
    let snapshot: Vec<[f32; 4]> = initial.embers.iter().map(|e| e.pos_size).collect();

    for step in 1..=20 {
        let frozen = collect_fire_effects(
            &mut state,
            &[],
            &fire_objs,
            &sim,
            mesh_cells,
            &[],
            [0.0, 0.0, 0.0],
            1.0 + step as f32 * 0.25,
            65536,
            true,
            FireLightEnvironment::default(),
        );
        let now: Vec<[f32; 4]> = frozen.embers.iter().map(|e| e.pos_size).collect();
        assert_eq!(now, snapshot, "embers drifted while paused at step {step}");
    }

    let before_resume: Vec<(u64, [f32; 3])> = state.embers.iter().map(|e| (e.id, e.pos)).collect();
    let _ = collect_fire_effects(
        &mut state,
        &[],
        &fire_objs,
        &sim,
        mesh_cells,
        &[],
        [0.0, 0.0, 0.0],
        6.0 + 1.0 / 240.0,
        65536,
        false,
        FireLightEnvironment::default(),
    );
    for (id, prev) in before_resume {
        if let Some(after) = state.embers.iter().find(|e| e.id == id) {
            let dx = after.pos[0] - prev[0];
            let dy = after.pos[1] - prev[1];
            let dz = after.pos[2] - prev[2];
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            assert!(
                dist > 0.0 && dist <= 0.08,
                "ember {id} moved {dist} right after unpausing"
            );
        }
    }
}

#[test]
fn flame_clusters_merge_nearby_ground_fires() {
    let mut clusters = Vec::new();
    FlameCluster::add_or_push(&mut clusters, [10.0, 0.0, 10.0], 1.0, 2.6);
    FlameCluster::add_or_push(&mut clusters, [11.0, 0.0, 10.5], 0.8, 2.6);
    FlameCluster::add_or_push(&mut clusters, [25.0, 0.0, 25.0], 1.0, 2.6);
    assert_eq!(clusters.len(), 2);
    assert_eq!(clusters[0].weight, 2.0);
    assert_eq!(clusters[1].weight, 1.0);
}

#[test]
fn static_lights_distance_filtered_before_taking_sixteen() {
    let sim = Simulation::new(0);
    let mesh_cells = (128, 128);
    let camera_focus = [100.0f32, 0.0, 100.0];

    let mut torches: Vec<PointLight> = (0..20)
        .map(|i| PointLight {
            pos: [i as f32, 1.0, 0.0, 5.5],
            color: [1.0, 0.44, 0.08, 1.3],
        })
        .collect();
    let nearby_positions = [
        [102.0, 1.0, 100.0],
        [96.0, 1.0, 104.0],
        [110.0, 1.0, 95.0],
        [120.0, 1.0, 115.0],
    ];
    for pos in nearby_positions {
        torches.push(PointLight {
            pos: [pos[0], pos[1], pos[2], 5.5],
            color: [1.0, 0.44, 0.08, 1.3],
        });
    }

    let mut state = FireFxState::default();
    let fx = collect_fire_effects(
        &mut state,
        &[],
        &[],
        &sim,
        mesh_cells,
        &torches,
        camera_focus,
        1.0,
        65536,
        false,
        FireLightEnvironment::default(),
    );
    assert_eq!(fx.distortions.len(), nearby_positions.len());
    assert_eq!(state.embers.len(), nearby_positions.len() * 4);
    for d in &fx.distortions {
        let dx = d.pos_radius[0] - camera_focus[0];
        let dz = d.pos_radius[2] - camera_focus[2];
        assert!(dx * dx + dz * dz <= 45.0 * 45.0);
    }

    let dense_torches: Vec<PointLight> = (0..24)
        .rev()
        .map(|i| PointLight {
            pos: [
                camera_focus[0] + (i as f32) * 1.5,
                1.0,
                camera_focus[2],
                5.5,
            ],
            color: [1.0, 0.44, 0.08, 1.3],
        })
        .collect();
    let mut dense_state = FireFxState::default();
    let dense_fx = collect_fire_effects(
        &mut dense_state,
        &[],
        &[],
        &sim,
        mesh_cells,
        &dense_torches,
        camera_focus,
        1.0,
        65536,
        false,
        FireLightEnvironment::default(),
    );
    assert_eq!(dense_fx.distortions.len(), 16);
    for (idx, d) in dense_fx.distortions.iter().enumerate() {
        let expected_x = camera_focus[0] + (idx as f32) * 1.5;
        assert!(
            (d.pos_radius[0] - expected_x).abs() < 1e-4,
            "slot {idx}: got {}, expected {expected_x}",
            d.pos_radius[0]
        );
    }
}

fn sunlit_landscape_shading() -> LandscapeShading {
    LandscapeShading {
        dark_weight: 229,
        light_weight: 25,
        dark_color: [0, 0, 3932],
        light_color: [65535, 41287, 0],
        transition: (0.95 * 65536.0) as u32,
        fog: Default::default(),
    }
}

#[test]
fn daytime_fire_and_torches_are_restrained_while_night_is_full_strength() {
    let mut sim = Simulation::new(0);
    sim.current_tick = 200;
    let mesh_cells = (128, 128);
    let fire_objs = vec![dummy_object(FourCC(*b"fire"), 0, 256, [4.0, 0.0, 4.0])];
    let torches = [PointLight {
        pos: [14.0, 1.0, 4.0, 5.5],
        color: [1.0, 0.44, 0.08, 1.3],
    }];
    sim.combat.explosions.push(dummy_explosion(
        FourCC(*b"dwbl"),
        0,
        199,
        0,
        [5120, 5120, 0],
        1152,
    ));

    let day_env = FireLightEnvironment::from_scene(None, &sunlit_landscape_shading());
    let dusk_env = FireLightEnvironment::from_scene(
        Some(([0.85, 0.663, 0.527], true, 0.40)),
        &sunlit_landscape_shading(),
    );
    let night_env = FireLightEnvironment::from_scene(
        Some(([0.325, 0.377, 0.481], true, 0.65)),
        &sunlit_landscape_shading(),
    );

    assert_eq!(day_env.darkness, 0.0);
    assert!(
        (0.35..=0.55).contains(&dusk_env.darkness),
        "dusk darkness {}",
        dusk_env.darkness
    );
    assert!(
        night_env.darkness >= 0.90,
        "night darkness {}",
        night_env.darkness
    );

    let mut day_state = FireFxState::default();
    let day_fx = collect_fire_effects(
        &mut day_state,
        &[],
        &fire_objs,
        &sim,
        mesh_cells,
        &torches,
        [0.0, 0.0, 0.0],
        1.0,
        65536,
        false,
        day_env,
    );
    let mut dusk_state = FireFxState::default();
    let dusk_fx = collect_fire_effects(
        &mut dusk_state,
        &[],
        &fire_objs,
        &sim,
        mesh_cells,
        &torches,
        [0.0, 0.0, 0.0],
        1.0,
        65536,
        false,
        dusk_env,
    );
    let mut night_state = FireFxState::default();
    let night_fx = collect_fire_effects(
        &mut night_state,
        &[],
        &fire_objs,
        &sim,
        mesh_cells,
        &torches,
        [0.0, 0.0, 0.0],
        1.0,
        65536,
        false,
        night_env,
    );

    let find_near = |lights: &[PointLight], x: f32| -> PointLight {
        *lights
            .iter()
            .min_by(|a, b| {
                (a.pos[0] - x)
                    .abs()
                    .partial_cmp(&(b.pos[0] - x).abs())
                    .unwrap()
            })
            .unwrap()
    };

    let day_flame = find_near(&day_fx.lights, 4.0);
    let dusk_flame = find_near(&dusk_fx.lights, 4.0);
    let night_flame = find_near(&night_fx.lights, 4.0);

    let day_torch = find_near(&day_fx.lights, 14.0);
    let dusk_torch = find_near(&dusk_fx.lights, 14.0);
    let night_torch = find_near(&night_fx.lights, 14.0);

    let blast_x = 64.0 - (5120.0 / 512.0);
    let day_blast = find_near(&day_fx.lights, blast_x);
    let dusk_blast = find_near(&dusk_fx.lights, blast_x);
    let night_blast = find_near(&night_fx.lights, blast_x);

    assert!(day_flame.color[3] < dusk_flame.color[3]);
    assert!(dusk_flame.color[3] < night_flame.color[3]);
    assert!(day_flame.color[3] / night_flame.color[3] <= 0.35);
    assert!(day_flame.pos[3] < dusk_flame.pos[3] && dusk_flame.pos[3] < night_flame.pos[3]);

    assert!(day_torch.color[3] < dusk_torch.color[3]);
    assert!(dusk_torch.color[3] < night_torch.color[3]);
    assert!(day_torch.color[3] / night_torch.color[3] <= 0.35);
    assert!(day_torch.pos[3] < dusk_torch.pos[3] && dusk_torch.pos[3] < night_torch.pos[3]);

    assert!(day_blast.color[3] < dusk_blast.color[3]);
    assert!(dusk_blast.color[3] < night_blast.color[3]);
    assert!(day_blast.pos[3] < night_blast.pos[3]);
    assert!(
        day_blast.color[3] > day_flame.color[3] * 2.0,
        "daytime blast {} should stay visibly stronger than ground fire {}",
        day_blast.color[3],
        day_flame.color[3]
    );
}

#[test]
fn daytime_blast_intensities_are_toned_down_while_night_is_unchanged() {
    let mut sim = Simulation::new(0);
    sim.current_tick = 200;
    let mesh_cells = (128, 128);
    sim.combat.explosions.push(dummy_explosion(
        FourCC(*b"dwbl"),
        0,
        199,
        0,
        [5120, 5120, 0],
        1152,
    ));
    sim.combat.explosions.push(dummy_explosion(
        FourCC(*b"alma"),
        0,
        199,
        1,
        [15360, 5120, 0],
        1536,
    ));

    let day_env = FireLightEnvironment {
        darkness: 0.0,
        intensity_scale: 1.0,
    };
    let night_env = FireLightEnvironment {
        darkness: 1.0,
        intensity_scale: 1.0,
    };

    let mut day_state = FireFxState::default();
    let day_blasts = collect_blast_lights(
        &mut day_state,
        &sim,
        mesh_cells,
        [0.0, 0.0, 0.0],
        0.0,
        0,
        day_env,
    );
    let mut night_state = FireFxState::default();
    let night_blasts = collect_blast_lights(
        &mut night_state,
        &sim,
        mesh_cells,
        [0.0, 0.0, 0.0],
        0.0,
        0,
        night_env,
    );

    let dwbl_x = 64.0 - (5120.0 / 512.0);
    let alma_x = 64.0 - (15360.0 / 512.0);
    let near = |lights: &[PointLight], x: f32| -> PointLight {
        *lights
            .iter()
            .min_by(|a, b| {
                (a.pos[0] - x)
                    .abs()
                    .partial_cmp(&(b.pos[0] - x).abs())
                    .unwrap()
            })
            .unwrap()
    };

    let dwbl_day = near(&day_blasts, dwbl_x);
    let dwbl_night = near(&night_blasts, dwbl_x);
    assert!(
        (0.55..=0.90).contains(&dwbl_day.color[3]),
        "daytime heuristic dwbl blast intensity {}",
        dwbl_day.color[3]
    );
    assert!(
        dwbl_night.color[3] >= 4.0,
        "night heuristic dwbl blast intensity {}",
        dwbl_night.color[3]
    );

    let alma_day = near(&day_blasts, alma_x);
    let alma_night = near(&night_blasts, alma_x);
    assert!(
        (0.85..=1.20).contains(&alma_day.color[3]),
        "daytime configured alma blast intensity {}",
        alma_day.color[3]
    );
    assert!(
        alma_night.color[3] >= 4.0,
        "night configured alma blast intensity {}",
        alma_night.color[3]
    );
}

#[test]
fn baked_dark_landscape_shading_boosts_darkness_without_lighting_table() {
    let willow = LandscapeShading {
        dark_weight: 229,
        light_weight: 0,
        dark_color: [0, 0, 3932],
        light_color: [0, 0, 0],
        transition: 65536,
        fog: Default::default(),
    };
    let fen = LandscapeShading {
        dark_weight: 229,
        light_weight: 25,
        dark_color: [0, 0, 3932],
        light_color: [65535, 41287, 0],
        transition: (1.40 * 65536.0) as u32,
        fog: Default::default(),
    };
    let cavern = LandscapeShading {
        dark_weight: 240,
        light_weight: 0,
        dark_color: [0, 0, 0],
        light_color: [0, 0, 0],
        transition: (2.0 * 65536.0) as u32,
        fog: Default::default(),
    };

    assert_eq!(baked_map_darkness(&LandscapeShading::default()), 0.0);
    assert_eq!(baked_map_darkness(&sunlit_landscape_shading()), 0.0);
    assert_eq!(baked_map_darkness(&willow), 0.0);

    let fen_env = FireLightEnvironment::from_scene(None, &fen);
    let cavern_env = FireLightEnvironment::from_scene(None, &cavern);
    assert!(
        (0.30..=0.50).contains(&fen_env.darkness),
        "fen darkness {}",
        fen_env.darkness
    );
    assert!(
        cavern_env.darkness > fen_env.darkness && cavern_env.darkness >= 0.70,
        "cavern darkness {}",
        cavern_env.darkness
    );
}

#[test]
fn night_lighting_and_fire_enhanced_do_not_double_count_torches() {
    let sim = Simulation::new(0);
    let mesh_cells = (128, 128);
    let torches = [
        PointLight {
            pos: [10.0, 1.0, 10.0, 6.0],
            color: [1.0, 0.65, 0.2, 1.2],
        },
        PointLight {
            pos: [22.0, 1.0, 10.0, 6.0],
            color: [1.0, 0.65, 0.2, 1.2],
        },
    ];
    let night_env = FireLightEnvironment::from_scene(
        Some(([0.325, 0.377, 0.481], true, 0.65)),
        &sunlit_landscape_shading(),
    );
    let mut state = FireFxState::default();
    let fx = collect_fire_effects(
        &mut state,
        &[],
        &[],
        &sim,
        mesh_cells,
        &torches,
        [15.0, 0.0, 10.0],
        1.0,
        65536,
        false,
        night_env,
    );
    assert_eq!(fx.lights.len(), torches.len());

    let uniforms = mandrake_render::SceneUniforms::default()
        .with_lighting([0.325, 0.377, 0.481], true, &[])
        .with_fire_bounce_lights(&fx.lights);
    assert_eq!(uniforms.ambient_tint[3], 1.0);
    assert_eq!(uniforms.light_params[0], torches.len() as u32);
    assert_eq!(uniforms.light_params[1], 0);

    let overlapping_blast_sprite = PointLight {
        pos: [10.8, 1.2, 10.5, 8.0],
        color: [1.0, 0.55, 0.15, 0.65],
    };
    let distant_flying_bottle = PointLight {
        pos: [40.0, 2.0, 40.0, 8.0],
        color: [1.0, 0.55, 0.15, 0.65],
    };
    let kept = deduplicate_legacy_scene_lights(
        vec![overlapping_blast_sprite, distant_flying_bottle],
        &fx.lights,
    );
    assert_eq!(kept, vec![distant_flying_bottle]);
}

#[test]
fn night_torch_radius_reaches_wider_than_daytime() {
    let sim = Simulation::new(0);
    let mesh_cells = (128, 128);
    let torches = [PointLight {
        pos: [10.0, 1.0, 10.0, 10.5],
        color: [1.0, 0.65, 0.2, 1.35],
    }];

    let mut day_state = FireFxState::default();
    let day_fx = collect_fire_effects(
        &mut day_state,
        &[],
        &[],
        &sim,
        mesh_cells,
        &torches,
        [10.0, 0.0, 10.0],
        1.0,
        65536,
        false,
        FireLightEnvironment {
            darkness: 0.0,
            intensity_scale: 1.0,
        },
    );
    let mut night_state = FireFxState::default();
    let night_fx = collect_fire_effects(
        &mut night_state,
        &[],
        &[],
        &sim,
        mesh_cells,
        &torches,
        [10.0, 0.0, 10.0],
        1.0,
        65536,
        false,
        FireLightEnvironment {
            darkness: 1.0,
            intensity_scale: 1.0,
        },
    );

    assert_eq!(day_fx.lights.len(), 1);
    assert_eq!(night_fx.lights.len(), 1);
    assert!((day_fx.lights[0].pos[3] - 3.2).abs() < 1e-5);
    assert!((night_fx.lights[0].pos[3] - 10.5).abs() < 1e-5);
    assert!(night_fx.lights[0].pos[3] > day_fx.lights[0].pos[3]);
}

#[test]
fn deduplicate_legacy_scene_lights_preserves_airborne_light_above_ground_fire() {
    let ground_fire = PointLight {
        pos: [10.0, 0.7, 10.0, 8.5],
        color: [1.0, 0.48, 0.10, 1.8],
    };
    let nearby_ground = PointLight {
        pos: [11.0, 1.0, 11.0, 12.5],
        color: [1.0, 0.55, 0.15, 0.65],
    };
    let airborne_overhead = PointLight {
        pos: [10.0, 4.8, 10.0, 12.5],
        color: [1.0, 0.55, 0.15, 1.4],
    };
    let kept =
        deduplicate_legacy_scene_lights(vec![nearby_ground, airborne_overhead], &[ground_fire]);
    assert_eq!(kept, vec![airborne_overhead]);
}

#[test]
fn dispersal_dream_emits_blue_white_blast_arcane_motes_and_shockwave() {
    let mut sim = Simulation::new(0);
    sim.current_tick = 102;
    sim.combat.explosions.push(dummy_explosion(
        FourCC(*b"alma"),
        0,
        100,
        1,
        [5120, 5120, 0],
        1152,
    ));

    let night_env = FireLightEnvironment {
        darkness: 1.0,
        intensity_scale: 1.0,
    };
    let mut state = FireFxState::default();
    let fx = collect_fire_effects(
        &mut state,
        &[],
        &[],
        &sim,
        (64, 64),
        &[],
        [0.0, 0.0, 0.0],
        1.0,
        65536,
        false,
        night_env,
    );
    assert_eq!(fx.lights.len(), 1);
    assert!(
        fx.lights[0].color[2] > fx.lights[0].color[0],
        "dispersal dream blast should be cool blue-white, got {:?}",
        fx.lights[0].color
    );
    assert!(
        !fx.embers.is_empty(),
        "dispersal dream should emit cool arcane motes"
    );
    assert!(
        state.embers.iter().all(|e| e.kind == EmberKind::ArcaneMote),
        "dispersal dream must spawn ArcaneMote particles rather than orange fire sparks"
    );
    assert!(
        fx.embers
            .iter()
            .all(|e| e.color_alpha[2] > e.color_alpha[0]),
        "dispersal dream arcane motes must stay cool blue-white"
    );
    assert_eq!(fx.distortions.len(), 1);
    assert!(
        fx.distortions[0].params[3] > 0.0 && fx.distortions[0].params[3] < 1.0,
        "dispersal dream must emit a radial shockwave distortion, got {:?}",
        fx.distortions[0].params
    );

    let mut fire_off_state = FireFxState::default();
    let blast_only = collect_blast_lights(
        &mut fire_off_state,
        &sim,
        (64, 64),
        [0.0, 0.0, 0.0],
        1.0,
        65536,
        night_env,
    );
    assert_eq!(blast_only.len(), 1);
    assert!(blast_only[0].color[2] > blast_only[0].color[0]);
    assert!((blast_only[0].pos[3] - 15.0).abs() < 1e-4);

    let (disabled_cfg, _) =
        ProjectileLightingConfig::with_override("[proj.alma]\nenabled = false\n", "t.toml");
    let mut disabled_state = FireFxState::default();
    disabled_state.set_projectile_lighting(Arc::new(disabled_cfg));
    let suppressed = collect_blast_lights(
        &mut disabled_state,
        &sim,
        (64, 64),
        [0.0, 0.0, 0.0],
        1.0,
        65536,
        night_env,
    );
    assert!(suppressed.is_empty());
}

#[test]
fn lightning_electric_sparks_cap_under_heavy_volleys_and_respect_pause_and_rewind() {
    let mut sim = Simulation::new(0);
    sim.current_tick = 400;
    for i in 0..24i16 {
        sim.engine
            .lightning
            .records
            .push(mandrake_sim::lightning::LightningRecord {
                index: i,
                identifier: 100 + i,
                system: FourCC(*b"feli"),
                source: (0, 0),
                target: (1, 1),
                origin: [2048 + i32::from(i) * 256, 2048, 512],
                end: [8192 + i32::from(i) * 256, 4096, 512],
                mid1: [4096 + i32::from(i) * 256, 2800, 900],
                mid2: [6144 + i32::from(i) * 256, 3500, 900],
                last: [7168 + i32::from(i) * 256, 3800, 640],
                ticks: 4,
                state_ticks: 1,
                travel_ticks: 5,
                segments: 8,
                state: 1,
                head: [8192 + i32::from(i) * 256, 4096, 512],
            });
    }

    let mut state = FireFxState::default();
    let first = collect_fire_effects(
        &mut state,
        &[],
        &[],
        &sim,
        (64, 64),
        &[],
        [0.0, 0.0, 0.0],
        10.0,
        65536,
        false,
        FireLightEnvironment::default(),
    );
    assert!(
        !first.embers.is_empty(),
        "headless first-frame pre-warm must emit lightning electric sparks"
    );
    assert!(
        first
            .embers
            .iter()
            .all(|e| e.color_alpha[2] > e.color_alpha[0]),
        "Fetch lightning sparks must stay electric blue-white"
    );
    assert!(
        state.electric_spark_count() <= MAX_ELECTRIC_SPARKS,
        "electric sparks exceeded cap: {}",
        state.electric_spark_count()
    );
    assert!(state.embers.len() <= MAX_FIRE_EMBERS);

    for step in 1..=30 {
        sim.current_tick = 400 + step;
        let fx = collect_fire_effects(
            &mut state,
            &[],
            &[],
            &sim,
            (64, 64),
            &[],
            [0.0, 0.0, 0.0],
            10.0 + step as f32 / 30.0,
            65536,
            false,
            FireLightEnvironment::default(),
        );
        assert!(
            state.electric_spark_count() <= MAX_ELECTRIC_SPARKS,
            "electric sparks exceeded cap at step {step}: {}",
            state.electric_spark_count()
        );
        assert!(state.embers.len() <= MAX_FIRE_EMBERS);
        assert!(!fx.embers.is_empty());
    }

    let before_pause: Vec<[f32; 4]> = collect_fire_effects(
        &mut state,
        &[],
        &[],
        &sim,
        (64, 64),
        &[],
        [0.0, 0.0, 0.0],
        11.5,
        65536,
        true,
        FireLightEnvironment::default(),
    )
    .embers
    .iter()
    .map(|e| e.pos_size)
    .collect();
    let still_paused: Vec<[f32; 4]> = collect_fire_effects(
        &mut state,
        &[],
        &[],
        &sim,
        (64, 64),
        &[],
        [0.0, 0.0, 0.0],
        12.25,
        65536,
        true,
        FireLightEnvironment::default(),
    )
    .embers
    .iter()
    .map(|e| e.pos_size)
    .collect();
    assert_eq!(before_pause, still_paused);

    sim.engine.lightning.records.clear();
    sim.current_tick = 10;
    let rewound = collect_fire_effects(
        &mut state,
        &[],
        &[],
        &sim,
        (64, 64),
        &[],
        [0.0, 0.0, 0.0],
        0.5,
        65536,
        false,
        FireLightEnvironment::default(),
    );
    assert!(rewound.embers.is_empty());
    assert!(state.seen_lightning_impacts.is_empty());
}

#[test]
fn shockwave_distortion_expands_and_expires_for_configured_blasts() {
    let mut sim = Simulation::new(0);
    sim.current_tick = 202;
    sim.combat.explosions.push(dummy_explosion(
        FourCC(*b"maeb"),
        0,
        200,
        0,
        [5120, 5120, 0],
        1536,
    ));

    let mut state = FireFxState::default();
    let early = collect_fire_effects(
        &mut state,
        &[],
        &[],
        &sim,
        (64, 64),
        &[],
        [0.0, 0.0, 0.0],
        202.0 / 30.0,
        65536,
        false,
        FireLightEnvironment::default(),
    );
    assert_eq!(early.distortions.len(), 1);
    let p_early = early.distortions[0].params[3];
    assert!(p_early > 0.0 && p_early < 0.5, "got p_early={p_early}");
    assert!(
        state.embers.iter().any(|e| e.kind == EmberKind::BlastSpark),
        "Warlock fireball blast must emit fiery BlastSpark particles"
    );

    sim.current_tick = 208;
    let mid = collect_fire_effects(
        &mut state,
        &[],
        &[],
        &sim,
        (64, 64),
        &[],
        [0.0, 0.0, 0.0],
        208.0 / 30.0,
        65536,
        false,
        FireLightEnvironment::default(),
    );
    assert_eq!(mid.distortions.len(), 1);
    let p_mid = mid.distortions[0].params[3];
    assert!(
        p_mid > p_early && p_mid < 1.0,
        "shockwave progress must expand ({p_early} -> {p_mid})"
    );

    sim.current_tick = 220;
    let late = collect_fire_effects(
        &mut state,
        &[],
        &[],
        &sim,
        (64, 64),
        &[],
        [0.0, 0.0, 0.0],
        220.0 / 30.0,
        65536,
        false,
        FireLightEnvironment::default(),
    );
    assert!(
        late.distortions.is_empty(),
        "shockwave must expire after SHOCKWAVE_LIFETIME"
    );
}

#[test]
fn projectile_trail_sparks_match_configured_fire_and_arcane_styles() {
    let mut state = FireFxState::default();
    let mut rng = 0x1234_5678_9ABC_DEF0u64;
    let fire_src = ActiveProjectileTrailSource {
        id: 1,
        pos: [5.0, 2.0, 5.0],
        vel: [10.0, 0.0, 0.0],
        style: SparkStyle::Fire,
        color: [1.0, 0.48, 0.12],
    };
    state.spawn_projectile_trail_ember(&mut rng, &fire_src, [0.1, 0.0], Some(0.3));
    assert_eq!(state.embers.len(), 1);
    assert_eq!(state.embers[0].kind, EmberKind::GroundFlame);
    assert!(state.embers[0].color[0] > state.embers[0].color[2]);

    let arcane_src = ActiveProjectileTrailSource {
        id: 2,
        pos: [8.0, 2.5, 5.0],
        vel: [8.0, 0.0, 0.0],
        style: SparkStyle::Arcane,
        color: [0.45, 0.78, 1.0],
    };
    state.spawn_projectile_trail_ember(&mut rng, &arcane_src, [0.1, 0.0], Some(0.3));
    assert_eq!(state.embers.len(), 2);
    assert_eq!(state.embers[1].kind, EmberKind::ArcaneMote);
    assert!(state.embers[1].color[2] > state.embers[1].color[0]);
}

#[test]
fn negative_blast_lights_rank_by_abs_magnitude_and_preserve_polarity_on_dedup() {
    let toml = r#"
[proj.void]
color = [1.0, 1.0, 1.0]
blast_color = [1.0, 1.0, 0.25]
blast_radius = 15.0
blast_intensity = -6.0
blast_lifetime = 0.60
"#;
    let (cfg, diags) = ProjectileLightingConfig::with_override(toml, "void_blast.toml");
    assert_eq!(diags, []);

    let mut sim = Simulation::new(0);
    sim.current_tick = 102;
    sim.combat.explosions.push(dummy_explosion(
        FourCC(*b"void"),
        0,
        100,
        0,
        [5120, 5120, 0],
        1536,
    ));

    let mut state = FireFxState::default();
    state.set_projectile_lighting(Arc::new(cfg));

    let dim_torches: Vec<PointLight> = (0..20)
        .map(|i| PointLight {
            pos: [i as f32 * 3.0, 1.0, 0.0, 8.0],
            color: [1.0, 0.54, 0.14, 0.35],
        })
        .collect();

    let day_fx = collect_fire_effects(
        &mut state,
        &[],
        &[],
        &sim,
        (64, 64),
        &dim_torches,
        [0.0, 0.0, 0.0],
        102.0 / 30.0,
        65536,
        false,
        FireLightEnvironment {
            darkness: 0.0,
            intensity_scale: 1.0,
        },
    );
    assert_eq!(day_fx.lights.len(), MAX_FIRE_LIGHTS);
    assert!(
        day_fx.lights[0].color[3] < -0.5,
        "strong negative blast must outrank dim torches and keep slot 0: {:?}",
        day_fx.lights[0]
    );
    assert_eq!(day_fx.blast_lights.len(), 1);
    assert!(day_fx.blast_lights[0].color[3] < -0.5);

    let night_blasts = collect_blast_lights(
        &mut state,
        &sim,
        (64, 64),
        [0.0, 0.0, 0.0],
        102.0 / 30.0,
        65536,
        FireLightEnvironment {
            darkness: 1.0,
            intensity_scale: 1.0,
        },
    );
    assert_eq!(night_blasts.len(), 1);
    assert!(
        night_blasts[0].color[3] < -4.0,
        "night void blast intensity should scale cleanly: {:?}",
        night_blasts[0]
    );

    let neg_blast = PointLight {
        pos: [10.0, 1.0, 10.0, 14.0],
        color: [1.0, 1.0, 1.0, -5.0],
    };
    let pos_overlap = PointLight {
        pos: [10.5, 1.0, 10.2, 10.0],
        color: [1.0, 0.55, 0.15, 1.2],
    };
    let neg_overlap = PointLight {
        pos: [10.5, 1.0, 10.2, 10.0],
        color: [1.0, 1.0, 1.0, -1.2],
    };
    let kept = deduplicate_legacy_scene_lights(vec![pos_overlap, neg_overlap], &[neg_blast]);
    assert_eq!(
        kept,
        vec![pos_overlap],
        "opposite-polarity legacy light must not be deduplicated into negative blast"
    );
}

#[test]
fn blast_ambient_pulse_envelope_overlap_retention_pause_and_rewind() {
    assert_eq!(blast_ambient_envelope(0.0, 1.6), 0.0);
    assert_eq!(blast_ambient_envelope(-0.1, 1.6), 0.0);
    assert_eq!(blast_ambient_envelope(1.6, 1.6), 0.0);
    assert_eq!(blast_ambient_envelope(2.0, 1.6), 0.0);

    let ramp_mid = blast_ambient_envelope(0.06, 1.6);
    let peak = blast_ambient_envelope(BLAST_AMBIENT_ATTACK_SECONDS, 1.6);
    let decay_mid = blast_ambient_envelope(0.86, 1.6);
    let decay_late = blast_ambient_envelope(1.40, 1.6);
    assert!(ramp_mid > 0.3 && ramp_mid < 0.7, "ramp_mid={ramp_mid}");
    assert!((peak - 1.0).abs() < 1e-5, "peak={peak}");
    assert!(decay_mid > decay_late && decay_late > 0.0);

    let toml = r#"
[proj.amb1]
blast_radius = 15.0
blast_intensity = 4.6
blast_lifetime = 0.40
blast_sparks = false
blast_ambient_darkness = 0.60
blast_ambient_color = [0.40, 0.48, 0.78]
blast_ambient_lifetime = 1.60

[proj.amb2]
blast_radius = 0.0
blast_ambient_darkness = 0.50
blast_ambient_color = [0.75, 0.25, 0.30]
blast_ambient_lifetime = 1.20
"#;
    let (cfg, diags) = ProjectileLightingConfig::with_override(toml, "pulse.toml");
    assert_eq!(diags, []);

    let mut sim = mandrake_sim::Simulation::new(0);
    sim.current_tick = 100;
    sim.combat.explosions.push(dummy_explosion(
        FourCC(*b"amb1"),
        0,
        100,
        0,
        [5120, 5120, 0],
        1536,
    ));
    let mut state = FireFxState::default();
    state.set_projectile_lighting(Arc::new(cfg));

    let p0 = state.sync_and_sample_ambient_pulse(&sim, (64, 64), 65536);
    assert!(p0.is_none(), "at age 0 pulse starts cleanly at 0");

    sim.current_tick = 104;
    sim.combat.explosions.clear();
    let p_peak = state
        .sync_and_sample_ambient_pulse(&sim, (64, 64), 65536)
        .expect("peak pulse at 0.133s");
    assert!(p_peak.darkness > 0.55 && p_peak.darkness <= 0.60);
    assert!((p_peak.color[2] - 0.78).abs() < 1e-4);

    let paused_again = state
        .sync_and_sample_ambient_pulse(&sim, (64, 64), 65536)
        .expect("paused pulse stays frozen");
    assert_eq!(p_peak, paused_again);

    sim.current_tick = 118;
    let p_mid = state
        .sync_and_sample_ambient_pulse(&sim, (64, 64), 65536)
        .expect("blast stays alive past blast_lifetime=0.40s for ambient_lifetime=1.60s");
    assert!(p_mid.darkness > 0.35);
    let mid_lights = collect_blast_lights(
        &mut state,
        &sim,
        (64, 64),
        [0.0, 0.0, 0.0],
        118.0 / 30.0,
        65536,
        FireLightEnvironment {
            darkness: 0.8,
            intensity_scale: 1.0,
        },
    );
    assert!(
        mid_lights.is_empty(),
        "point flash must expire after blast_lifetime while ambient pulse continues"
    );

    sim.combat.explosions.push(dummy_explosion(
        FourCC(*b"amb1"),
        0,
        118,
        1,
        [5600, 5120, 0],
        1536,
    ));
    sim.current_tick = 122;
    let p_chain = state
        .sync_and_sample_ambient_pulse(&sim, (64, 64), 65536)
        .expect("chain detonation sustains twilight");
    sim.combat.explosions.clear();
    assert!(
        p_chain.darkness > p_mid.darkness && p_chain.darkness <= 0.60,
        "overlapping chain blast must sustain without exceeding max darkness: {p_chain:?}"
    );

    sim.combat.explosions.push(dummy_explosion(
        FourCC(*b"amb2"),
        0,
        122,
        2,
        [6000, 5120, 0],
        1536,
    ));
    sim.current_tick = 126;
    let p_blend = state
        .sync_and_sample_ambient_pulse(&sim, (64, 64), 65536)
        .expect("mixed-color overlap blends smoothly");
    sim.combat.explosions.clear();
    assert!(
        p_blend.color[0] > 0.40 && p_blend.color[2] < 0.78,
        "overlapping pulse colors should blend smoothly: {p_blend:?}"
    );
    let amb2_only_lights = collect_blast_lights(
        &mut state,
        &sim,
        (64, 64),
        [0.0, 0.0, 0.0],
        126.0 / 30.0,
        65536,
        FireLightEnvironment {
            darkness: 0.8,
            intensity_scale: 1.0,
        },
    );
    assert!(
        amb2_only_lights.len() == 1,
        "amb2 with blast_radius=0 must not emit a point light (only amb1 at tick 118 does)"
    );

    sim.current_tick = 180;
    assert!(
        state
            .sync_and_sample_ambient_pulse(&sim, (64, 64), 65536)
            .is_none(),
        "pulse must expire cleanly past ambient_lifetime"
    );

    sim.current_tick = 122;
    assert!(
        state
            .sync_and_sample_ambient_pulse(&sim, (64, 64), 65536)
            .is_none(),
        "rewind must clear tracked blasts and reset pulse"
    );
}

#[test]
fn non_fiery_area_tags_excluded_from_fiery_explosion_heuristic_and_sparks() {
    let excluded = [
        b"25st", b"23st", b"shrv", b"shdu", b"shdr", b"mylf", b"mysv", b"wiex", b"wipp", b"deex",
        b"10dd", b"10wd", b"10ww",
    ];
    for tag in excluded {
        assert!(
            !is_fiery_explosion(FourCC(*tag), 0),
            "non-fiery tag {} must be excluded from is_fiery_explosion",
            FourCC(*tag)
        );
    }

    let fiery = [
        b"dwbl", b"dw02", b"dwsc", b"dwmr", b"maeb", b"wafn", b"24sd", b"25sf", b"25sg", b"25be",
        b"25aa", b"21he", b"21sp", b"myls", b"myss",
    ];
    for tag in fiery {
        assert!(
            is_fiery_explosion(FourCC(*tag), 0),
            "fiery tag {} must match is_fiery_explosion",
            FourCC(*tag)
        );
    }
    assert!(is_fiery_explosion(FourCC(*b"waro"), 9));

    let mut sim = Simulation::new(0);
    sim.current_tick = 150;
    let mut events = Vec::new();
    for (i, tag) in [
        b"25st", b"23st", b"shrv", b"shdu", b"shdr", b"mylf", b"mysv",
    ]
    .into_iter()
    .enumerate()
    {
        let fourcc = FourCC(*tag);
        sim.combat.explosions.push(dummy_explosion(
            fourcc,
            0,
            149,
            i as i16,
            [5120 + i as i32 * 512, 5120, 0],
            2560,
        ));
        sim.combat.definitions.projectiles.insert(
            fourcc,
            mandrake_tag::projectile::ProjectileDefinition {
                tag_id: fourcc,
                flags: 0,
                collection: None,
                sequences: [-1; 3],
                detonation_group: None,
                projectile_14: None,
                object: None,
                impact_frequency: 0,
                flight_sound: None,
                rebound_sound: None,
                projectile_5c: None,
                groups: [None; 3],
                damage: mandrake_tag::projectile::DamageDefinition {
                    damage_type: 0,
                    flags: DAMAGE_FLAG_AREA | DAMAGE_FLAG_DELAYED_EXPLOSION,
                    damage_lower_bound: 102,
                    damage_delta: 0,
                    radius_lower_bound: 2560,
                    radius_delta: 0,
                    word_0c: 0,
                    word_0e: 0,
                },
                speed: 0,
                speed_delta: 0,
                velocity_error: 0,
                collision_chance: 0,
                lifetime: 0,
                lifetime_delta: 0,
                countdown: 0,
                countdown_delta: 0,
                byte_df: 0,
                raw: Vec::new(),
            },
        );
        events.push(CombatEvent::ProjectileDetonated {
            tick: 150,
            projectile_id: 100 + i as u32,
            definition: fourcc,
            owner: 0,
            hit_unit: None,
            position: mandrake_math::Vec3Fixed::new(
                mandrake_math::Fixed16::from_i32(10 + i as i32),
                mandrake_math::Fixed16::from_i32(10),
                mandrake_math::Fixed16::from_i32(0),
            ),
            group: None,
        });
    }

    let mut state = FireFxState::default();
    state.observe_tick(&sim, &events, (128, 128));
    let fx = collect_fire_effects(
        &mut state,
        &[],
        &[],
        &sim,
        (128, 128),
        &[],
        [10.0, 0.0, 10.0],
        150.0 / 30.0,
        65536,
        false,
        FireLightEnvironment::default(),
    );
    assert!(
        fx.lights.is_empty(),
        "non-fiery area tags must not emit blast lights: {:?}",
        fx.lights
    );
    assert!(
        fx.blast_lights.is_empty(),
        "non-fiery area tags must not emit blast flash lights: {:?}",
        fx.blast_lights
    );
    assert!(
        fx.embers.is_empty(),
        "non-fiery area tags must not emit blast sparks: {:?}",
        fx.embers
    );
    assert!(
        !state.embers.iter().any(|e| e.kind == EmberKind::BlastSpark),
        "non-fiery area tags must not spawn BlastSpark particles"
    );

    sim.combat.explosions.clear();
    sim.current_tick = 152;
    sim.combat.explosions.push(dummy_explosion(
        FourCC(*b"25sf"),
        0,
        151,
        0,
        [5120, 5120, 0],
        3584,
    ));
    let fiery_fx = collect_fire_effects(
        &mut state,
        &[],
        &[],
        &sim,
        (128, 128),
        &[],
        [10.0, 0.0, 10.0],
        152.0 / 30.0,
        65536,
        false,
        FireLightEnvironment::default(),
    );
    assert_eq!(fiery_fx.lights.len(), 1);
    assert!(
        state.embers.iter().any(|e| e.kind == EmberKind::BlastSpark),
        "genuine fiery explosion 25sf must still spawn BlastSpark particles"
    );
}

#[test]
fn collect_fire_effects_into_reuses_output_buffers_across_frames() {
    let mut sim = Simulation::new(0);
    sim.current_tick = 10;
    let torch = PointLight {
        pos: [12.0, 1.0, 12.0, 8.0],
        color: [1.0, 0.5, 0.1, 1.0],
    };
    let mut state = FireFxState::default();
    let mut out = FireFrameEffects::default();

    collect_fire_effects_into(
        &mut state,
        &[],
        &[],
        &sim,
        &[],
        (128, 128),
        &[torch],
        [10.0, 0.0, 10.0],
        1.0,
        0,
        false,
        FireLightEnvironment::default(),
        &mut out,
    );
    assert!(!out.ambient_lights.is_empty());
    assert!(!out.embers.is_empty());
    assert!(!out.distortions.is_empty());

    let ambient_ptr = out.ambient_lights.as_ptr();
    let ambient_cap = out.ambient_lights.capacity();
    let distortions_ptr = out.distortions.as_ptr();
    let distortions_cap = out.distortions.capacity();

    collect_fire_effects_into(
        &mut state,
        &[],
        &[],
        &sim,
        &[],
        (128, 128),
        &[torch],
        [10.0, 0.0, 10.0],
        1.0 + 1.0 / 60.0,
        0,
        false,
        FireLightEnvironment::default(),
        &mut out,
    );
    assert_eq!(out.ambient_lights.as_ptr(), ambient_ptr);
    assert_eq!(out.ambient_lights.capacity(), ambient_cap);
    assert_eq!(out.distortions.as_ptr(), distortions_ptr);
    assert_eq!(out.distortions.capacity(), distortions_cap);
}
