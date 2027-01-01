use std::f32::consts::TAU;

use crate::billboard::AtlasFrame;

use super::sim::TELEPORT_THRESHOLD_FIXED;

use super::*;

fn test_spri(durs: &[i32], scales: &[f32], colors: &[[f32; 4]], anim_flags: u32) -> SpriDef {
    let n = durs.len();
    SpriDef {
        layers: vec![SpriLayerDef {
            base_size: [0.30, 0.30],
            anchor: [0.5, 0.5],
            texture_stack: None,
            stack_index: 0,
            texture_index: 0,
        }],
        anims: vec![SpriAnimDef {
            weight: 100,
            loop_count: 1,
            flags: anim_flags,
            layer_indices: vec![0; n],
            durations: durs.to_vec(),
            colors: colors.to_vec(),
            rotations_rad: vec![0.0; n],
            scales: scales.to_vec(),
        }],
        total_weight: 100,
    }
}

fn torch_lpgr_def() -> LpgrDef {
    LpgrDef {
        flags: LPGR_FLAG_IS_SPRITE
            | LPGR_FLAG_SPAWN_ONE_PER_TICK
            | LPGR_FLAG_FIXED_BIRTH_ORIGIN
            | LPGR_FLAG_DIES_WHEN_EMPTY
            | LPGR_FLAG_HAS_LIFESPAN
            | LPGR_FLAG_DIES_BELOW_SURFACE,
        sprite_tag: Some(*b"02tf"),
        physics_tag: Some(*b"02tp"),
        scale_base: 102,
        scale_delta: 53,
        target_count_base: 30,
        target_count_delta: 0,
        initial_radius_base: 0,
        initial_radius_delta: 0,
        lifespan_base: 30,
        lifespan_delta: 0,
        z_offset: -31,
        fade_in_base: 0,
        fade_in_delta: 0,
        fade_out_base: 0,
        fade_out_delta: 0,
        duration_base: 0,
        duration_delta: 0,
        z_vel: 0,
        z_accel: 0,
        delay_base: 0,
        delay_delta: 0,
        next_lpgr_tag: None,
        local_light_tag: Some(*b"02tl"),
    }
}

fn torch_phys_def() -> PhysDef {
    PhysDef::Linear {
        flags: 2,
        accel: [0, 0, 0],
        vel: [0, 0, 3 << 16],
        vel_delta: [0, 0, 2 << 16],
        accel_delta: [0, 0, 0],
    }
}

#[test]
fn torch_particles_rise_and_trail_in_world_space_when_emitter_moves() {
    let spri = test_spri(
        &[10, 10, 10],
        &[1.0, 0.7, 0.4],
        &[
            [0.7, 0.6, 0.2, 0.0],
            [0.6, 0.3, 0.0, 0.0],
            [0.25, 0.25, 0.25, 0.0],
        ],
        2,
    );
    let mut group = LpgrGroup::new(
        torch_lpgr_def(),
        Some(torch_phys_def()),
        Some(&spri),
        [10_000, 10_000, 1_000],
        0,
        None,
        42,
    );
    let dry_surface = |_, _| 0;
    for step in 1..=10 {
        group.move_origin([10_000 + step * 30, 10_000, 1_000], 0);
        group.step_tick(Some(&spri), dry_surface);
    }
    assert!(group.particles.len() >= 10);
    let xs: Vec<i32> = group.particles.iter().map(|p| p.world_fixed()[0]).collect();
    let zs: Vec<i32> = group.particles.iter().map(|p| p.world_fixed()[2]).collect();
    let min_x = *xs.iter().min().unwrap();
    let max_x = *xs.iter().max().unwrap();
    assert!(
        max_x - min_x >= 200,
        "moving torch must leave world-space trail (min_x={min_x}, max_x={max_x})"
    );
    let min_z = *zs.iter().min().unwrap();
    let max_z = *zs.iter().max().unwrap();
    assert!(
        max_z > min_z + 20,
        "older torch particles must rise above newer ones (min_z={min_z}, max_z={max_z})"
    );
}

#[test]
fn torch_permanently_extinguishes_below_water_surface() {
    let spri = test_spri(
        &[10, 10, 10],
        &[1.0, 0.7, 0.4],
        &[
            [0.7, 0.6, 0.2, 0.0],
            [0.6, 0.3, 0.0, 0.0],
            [0.25, 0.25, 0.25, 0.0],
        ],
        2,
    );
    let mut group = LpgrGroup::new(
        torch_lpgr_def(),
        Some(torch_phys_def()),
        Some(&spri),
        [5_000, 5_000, 1_000],
        0,
        None,
        7,
    );
    group.prewarm(Some(&spri), |_, _| 0, 15);
    assert!(!group.extinguished);
    assert!(group.particles.len() >= 15);

    group.move_origin([20_000, 20_000, 100], 0);
    group.step_tick(Some(&spri), |_, _| 500);
    assert!(group.particles.is_empty());
    assert!(group.extinguished);
    assert_eq!(group.state, LpgrGroupState::Dead);

    group.move_origin([5_000, 5_000, 1_000], 0);
    group.step_tick(Some(&spri), |_, _| 0);
    assert!(group.particles.is_empty());
    assert!(group.extinguished);
}

#[test]
fn billboard_emission_interpolates_positions_and_preserves_additive_alpha_zero() {
    let spri = test_spri(
        &[10, 10],
        &[1.0, 0.5],
        &[[0.8, 0.4, 0.2, 0.0], [0.4, 0.2, 0.0, 0.0]],
        2,
    );
    let mut group = LpgrGroup::new(
        torch_lpgr_def(),
        Some(torch_phys_def()),
        Some(&spri),
        [1_000, 1_000, 1_000],
        0,
        None,
        1,
    );
    group.step_tick(Some(&spri), |_, _| 0);
    group.step_tick(Some(&spri), |_, _| 0);

    let dummy_frame = AtlasFrame {
        index: 0,
        uv_min: [0.0, 0.0],
        uv_max: [1.0, 1.0],
        width: 32,
        height: 32,
        offset_x: 16,
        offset_y: 16,
        layer: 0,
        shard: 0,
    };
    let mut out_start = Vec::new();
    let mut out_end = Vec::new();
    let to_world = |x: f32, y: f32, z: f32| [x / 512.0, z / 512.0, y / 512.0];
    group.emit_billboards(&spri, |_| Some(&dummy_frame), to_world, 0.0, &mut out_start);
    group.emit_billboards(&spri, |_| Some(&dummy_frame), to_world, 1.0, &mut out_end);
    assert!(!out_start.is_empty());
    assert_eq!(out_start.len(), out_end.len());
    assert!(
        out_end[0].position[1] > out_start[0].position[1],
        "interpolated height must advance smoothly from alpha=0 to alpha=1"
    );
    assert_eq!(out_end[0].tint[3], 0.0, "additive fire must keep alpha=0");
    assert_eq!(
        out_end[0].flags, M3_BILLBOARD_FLAG_PREMULT_ADDITIVE,
        "spri billboard must use premultiplied/additive blend flag"
    );
}

#[test]
fn decrement_target_on_death_completes_one_shot_explosion_cleanly() {
    let spri = test_spri(
        &[5, 10, 5],
        &[0.5, 1.5, 2.0],
        &[
            [0.5, 0.5, 0.4, 0.0],
            [0.25, 0.15, 0.05, 0.0],
            [0.0, 0.0, 0.0, 0.0],
        ],
        2,
    );
    let def = LpgrDef {
        flags: LPGR_FLAG_IS_SPRITE
            | LPGR_FLAG_DECREMENT_TARGET_ON_DEATH
            | LPGR_FLAG_HAS_LIFESPAN
            | LPGR_FLAG_TRACKS_AGE
            | LPGR_FLAG_HAS_FADE_IN
            | LPGR_FLAG_HAS_FADE_OUT
            | LPGR_FLAG_FADE_IN_COUNT
            | LPGR_FLAG_FADE_OUT_COUNT
            | LPGR_FLAG_FADE_OUT_STOP_SPAWN
            | LPGR_FLAG_DIES_WHEN_EMPTY,
        sprite_tag: Some(*b"waex"),
        physics_tag: None,
        scale_base: 512,
        scale_delta: 0,
        target_count_base: 12,
        target_count_delta: 0,
        initial_radius_base: 0,
        initial_radius_delta: 32,
        lifespan_base: 20,
        lifespan_delta: 0,
        z_offset: 0,
        fade_in_base: 10,
        fade_in_delta: 0,
        fade_out_base: 15,
        fade_out_delta: 0,
        duration_base: 0,
        duration_delta: 0,
        z_vel: 0,
        z_accel: 0,
        delay_base: 0,
        delay_delta: 0,
        next_lpgr_tag: None,
        local_light_tag: None,
    };
    let mut group = LpgrGroup::new(def, None, Some(&spri), [5_000, 5_000, 1_000], 0, None, 9);
    let mut peak = 0usize;
    for _ in 0..80 {
        group.step_tick(Some(&spri), |_, _| 0);
        peak = peak.max(group.particles.len());
    }
    assert!(
        peak >= 10,
        "one-shot explosion must emit its burst (peak={peak})"
    );
    assert_eq!(
        group.state,
        LpgrGroupState::Dead,
        "one-shot explosion with DECREMENT_TARGET_ON_DEATH must finish cleanly"
    );
    assert!(group.particles.is_empty());
    assert_eq!(group.target_count, 0);
}

#[test]
fn point_attractor_negative_and_min_max_vel_does_not_panic() {
    let def = LpgrDef {
        flags: LPGR_FLAG_HAS_LIFESPAN,
        sprite_tag: None,
        physics_tag: None,
        scale_base: 256,
        scale_delta: 0,
        target_count_base: 2,
        target_count_delta: 0,
        initial_radius_base: 100,
        initial_radius_delta: 0,
        lifespan_base: 10,
        lifespan_delta: 0,
        z_offset: 0,
        fade_in_base: 0,
        fade_in_delta: 0,
        fade_out_base: 0,
        fade_out_delta: 0,
        duration_base: 0,
        duration_delta: 0,
        z_vel: 0,
        z_accel: 0,
        delay_base: 0,
        delay_delta: 0,
        next_lpgr_tag: None,
        local_light_tag: None,
    };
    for max_vel in [-100, i32::MIN] {
        let phys = PhysDef::PointAttractor {
            flags: 1,
            max_vel,
            accel: i32::MIN,
            z_off: 10,
        };
        let mut group = LpgrGroup::new(def, Some(phys), None, [0, 0, 0], 0, None, 1);
        group.step_tick(None, |_, _| 0);
        group.step_tick(None, |_, _| 0);
    }
}

#[test]
fn linear_phys_flag_1_spawns_on_target_object_cylinder_instead_of_initial_radius() {
    let def = LpgrDef {
        flags: LPGR_FLAG_IS_SPRITE | LPGR_FLAG_HAS_LIFESPAN,
        sprite_tag: Some(*b"exhd"),
        physics_tag: Some(*b"exhd"),
        scale_base: 256,
        scale_delta: 0,
        target_count_base: 12,
        target_count_delta: 0,
        initial_radius_base: 1024,
        initial_radius_delta: 512,
        lifespan_base: 10,
        lifespan_delta: 0,
        z_offset: 0,
        fade_in_base: 0,
        fade_in_delta: 0,
        fade_out_base: 0,
        fade_out_delta: 0,
        duration_base: 0,
        duration_delta: 0,
        z_vel: 0,
        z_accel: 0,
        delay_base: 0,
        delay_delta: 0,
        next_lpgr_tag: None,
        local_light_tag: None,
    };
    let phys = PhysDef::Linear {
        flags: 3,
        accel: [0, 0, 0],
        vel: [0, 0, 0],
        vel_delta: [0, 0, 0],
        accel_delta: [0, 0, 0],
    };
    let origin = [10_000, 10_000, 1_000];
    let bounds = LpgrTargetBounds {
        origin_fixed: origin,
        radius: 51,
        min_z: 10,
        max_z: 90,
    };
    let group = LpgrGroup::new_with_target_bounds(
        def,
        Some(phys),
        None,
        origin,
        0x2000,
        None,
        77,
        Some(bounds),
    );
    assert_eq!(group.particles.len(), 12);
    for p in &group.particles {
        let r = ((p.offset_fixed[0] as f64).hypot(p.offset_fixed[1] as f64)) as i32;
        assert!(
            r <= 56,
            "expected particle inside target cylinder radius ~51, got r={r}"
        );
        assert!(
            (10..=90).contains(&p.offset_fixed[2]),
            "expected particle z within [10, 90], got {}",
            p.offset_fixed[2]
        );
    }
}

#[test]
fn radial_rotation_flag_orients_billboards_outward_and_preserves_short_kf0() {
    let spri = test_spri(
        &[2, 2, 1],
        &[1.5, 2.0, 2.5],
        &[
            [1.0, 1.0, 1.0, 0.0],
            [1.0, 0.8, 0.2, 0.0],
            [0.3, 0.1, 0.01, 0.0],
        ],
        2,
    );
    let def = LpgrDef {
        flags: LPGR_FLAG_IS_SPRITE | LPGR_FLAG_RADIAL_ROTATION | LPGR_FLAG_HAS_LIFESPAN,
        sprite_tag: Some(*b"exhd"),
        physics_tag: None,
        scale_base: 256,
        scale_delta: 0,
        target_count_base: 1,
        target_count_delta: 0,
        initial_radius_base: 0,
        initial_radius_delta: 0,
        lifespan_base: 7,
        lifespan_delta: 0,
        z_offset: 0,
        fade_in_base: 0,
        fade_in_delta: 0,
        fade_out_base: 0,
        fade_out_delta: 0,
        duration_base: 0,
        duration_delta: 0,
        z_vel: 0,
        z_accel: 0,
        delay_base: 0,
        delay_delta: 0,
        next_lpgr_tag: None,
        local_light_tag: None,
    };
    let mut group = LpgrGroup::new(def, None, Some(&spri), [10_000, 10_000, 1_000], 0, None, 3);
    group.step_tick(Some(&spri), |_, _| 0);
    group.particles[0].offset_fixed = [-512, 0, 0];

    let dummy_frame = AtlasFrame {
        index: 0,
        uv_min: [0.0, 0.0],
        uv_max: [1.0, 1.0],
        width: 32,
        height: 32,
        offset_x: 16,
        offset_y: 16,
        layer: 0,
        shard: 0,
    };
    let mut out = Vec::new();
    let to_world = |x: f32, y: f32, z: f32| [-x / 512.0, z / 512.0, y / 512.0];
    let cam_basis = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    group.emit_billboards_oriented(
        &spri,
        |_| Some(&dummy_frame),
        to_world,
        Some(cam_basis),
        1.0,
        &mut out,
    );
    assert_eq!(out.len(), 1);
    assert!(
        (out[0].tint[2] - 0.6).abs() < 1e-3,
        "short kf[0] white core must not be skipped at render_alpha=1.0, got tint={:?}",
        out[0].tint
    );
    let expected_rot = (-1.0f32).atan2(0.0).rem_euclid(TAU);
    assert!(
        (out[0].media[0] - expected_rot).abs() < 1e-3,
        "expected radial rotation {expected_rot}, got {}",
        out[0].media[0]
    );
}

#[test]
fn moving_owner_lpgr_interpolates_smoothly_across_tick_advance_and_spawn() {
    let spri = test_spri(&[10], &[1.0], &[[1.0, 0.5, 0.1, 0.0]], 0);
    let def = LpgrDef {
        flags: LPGR_FLAG_IS_SPRITE | LPGR_FLAG_MOVES_WITH_OWNER,
        sprite_tag: Some(*b"waf2"),
        physics_tag: None,
        scale_base: 256,
        scale_delta: 0,
        target_count_base: 1,
        target_count_delta: 0,
        initial_radius_base: 0,
        initial_radius_delta: 0,
        lifespan_base: 0,
        lifespan_delta: 0,
        z_offset: 0,
        fade_in_base: 0,
        fade_in_delta: 0,
        fade_out_base: 0,
        fade_out_delta: 0,
        duration_base: 0,
        duration_delta: 0,
        z_vel: 0,
        z_accel: 0,
        delay_base: 0,
        delay_delta: 0,
        next_lpgr_tag: None,
        local_light_tag: None,
    };
    let mut group = LpgrGroup::new(def, None, Some(&spri), [10_000, 5_000, 1_000], 0, None, 9);
    group.backproject_initial_prev_origin([9_744, 5_000, 1_000]);

    let dummy_frame = AtlasFrame {
        index: 0,
        uv_min: [0.0, 0.0],
        uv_max: [1.0, 1.0],
        width: 32,
        height: 32,
        offset_x: 16,
        offset_y: 16,
        layer: 0,
        shard: 0,
    };
    let to_world = |x: f32, y: f32, z: f32| [x / 512.0, z / 512.0, y / 512.0];
    let emit_x = |g: &LpgrGroup, alpha: f32| {
        let mut out = Vec::new();
        g.emit_billboards(&spri, |_| Some(&dummy_frame), to_world, alpha, &mut out);
        assert_eq!(out.len(), 1);
        out[0].position[0]
    };

    let spawn_x0 = emit_x(&group, 0.0);
    let spawn_xm = emit_x(&group, 0.5);
    let spawn_x1 = emit_x(&group, 1.0);
    assert!((spawn_x0 - 9_744.0 / 512.0).abs() < 1e-4);
    assert!((spawn_xm - 9_872.0 / 512.0).abs() < 1e-4);
    assert!((spawn_x1 - 10_000.0 / 512.0).abs() < 1e-4);

    group.advance_tick_with_origin([10_256, 5_000, 1_000], 0, Some(&spri), |_, _| 0);
    let tick1_x0 = emit_x(&group, 0.0);
    let tick1_xm = emit_x(&group, 0.5);
    let tick1_x1 = emit_x(&group, 1.0);
    assert!(
        (tick1_x0 - 10_000.0 / 512.0).abs() < 1e-4,
        "alpha=0.0 must start at previous tick origin, got {tick1_x0}"
    );
    assert!(
        (tick1_xm - 10_128.0 / 512.0).abs() < 1e-4,
        "alpha=0.5 must interpolate halfway across moving owner tick, got {tick1_xm}"
    );
    assert!(
        (tick1_x1 - 10_256.0 / 512.0).abs() < 1e-4,
        "alpha=1.0 must reach new tick origin, got {tick1_x1}"
    );

    group.advance_tick_with_origin(
        [10_256 + TELEPORT_THRESHOLD_FIXED + 512, 5_000, 1_000],
        0,
        Some(&spri),
        |_, _| 0,
    );
    let tele_x0 = emit_x(&group, 0.0);
    let tele_x1 = emit_x(&group, 1.0);
    assert!(
        (tele_x0 - tele_x1).abs() < 1e-4,
        "teleport must suppress sub-frame interpolation across jump"
    );
}

#[test]
fn local_rng_matches_common_local_random() {
    let mut rng = LocalRng::new(0x1234_5678);
    let mut common = mandrake_common::world::LocalRandom::new(0x1234_5678);
    for _ in 0..32 {
        assert_eq!(rng.next_u16(), common.next_u16());
    }
}
