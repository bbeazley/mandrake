use mandrake_common::FourCC;
use mandrake_tag::m3::{SkmdBone, SkmdPart};
use mandrake_view::m3::{
    ActiveRagdollItem, BoneRole, DETACHED_PROP_FRICTION, DETACHED_PROP_RESTITUTION,
    DeathImpulseParams, DetachedProp, JointKind, RagdollConfig, RagdollInstance, RagdollRig,
    RagdollTerrainQuery, SleepingCorpseGrid, TerrainSample, blend_bones_zup_into, bone_yup_to_zup,
    bone_zup_to_yup, m3_model_matrix, m3_model_matrix_ypr, step_active_ragdolls_fixed,
};

struct FlatTerrain {
    height: f32,
    water_y: Option<f32>,
}

impl RagdollTerrainQuery for FlatTerrain {
    fn sample(&self, _x: f32, _z: f32) -> TerrainSample {
        TerrainSample {
            ground_y: self.height,
            ground_normal: [0.0, 1.0, 0.0],
            water_y: self.water_y,
        }
    }
}

struct SlopedTerrain {
    angle_rad: f32,
}

impl RagdollTerrainQuery for SlopedTerrain {
    fn sample(&self, x: f32, _z: f32) -> TerrainSample {
        let tan_a = self.angle_rad.tan();
        let (sin_a, cos_a) = self.angle_rad.sin_cos();
        TerrainSample {
            ground_y: -x * tan_a,
            ground_normal: [sin_a, cos_a, 0.0],
            water_y: None,
        }
    }
}

fn quat_conj(q: [f32; 4]) -> [f32; 4] {
    [-q[0], -q[1], -q[2], q[3]]
}

fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

fn quat_rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let qv = [q[0], q[1], q[2]];
    let cx = qv[1] * v[2] - qv[2] * v[1];
    let cy = qv[2] * v[0] - qv[0] * v[2];
    let cz = qv[0] * v[1] - qv[1] * v[0];
    let tx = 2.0 * cx;
    let ty = 2.0 * cy;
    let tz = 2.0 * cz;
    [
        v[0] + q[3] * tx + (qv[1] * tz - qv[2] * ty),
        v[1] + q[3] * ty + (qv[2] * tx - qv[0] * tz),
        v[2] + q[3] * tz + (qv[0] * ty - qv[1] * tx),
    ]
}

fn vec3_dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn vec3_cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn vec3_norm(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 1e-6 {
        [v[0] / l, v[1] / l, v[2] / l]
    } else {
        [0.0; 3]
    }
}

fn measure_hinge_angles(
    q_a: [f32; 4],
    q_b: [f32; 4],
    axis_a_local: [f32; 3],
    axis_b_local: [f32; 3],
    ref_a_local: [f32; 3],
    ref_b_local: [f32; 3],
) -> (f32, f32) {
    let a_w = vec3_norm(quat_rotate(q_a, axis_a_local));
    let b_w = vec3_norm(quat_rotate(q_b, axis_b_local));
    let axis_err = vec3_dot(a_w, b_w).clamp(-1.0, 1.0).acos();
    let shared = vec3_norm([a_w[0] + b_w[0], a_w[1] + b_w[1], a_w[2] + b_w[2]]);
    let proj = |v: [f32; 3]| {
        let d = vec3_dot(v, shared);
        vec3_norm([
            v[0] - shared[0] * d,
            v[1] - shared[1] * d,
            v[2] - shared[2] * d,
        ])
    };
    let u_a = proj(quat_rotate(q_a, ref_a_local));
    let u_b = proj(quat_rotate(q_b, ref_b_local));
    let phi = vec3_dot(vec3_cross(u_a, u_b), shared).atan2(vec3_dot(u_a, u_b));
    (axis_err, phi)
}

fn measure_swing_twist_angles(q_a: [f32; 4], q_b: [f32; 4], q_rest: [f32; 4]) -> (f32, f32) {
    let rest_axis_a = quat_rotate(q_rest, [0.0, 1.0, 0.0]);
    let a_w = vec3_norm(quat_rotate(q_a, rest_axis_a));
    let b_w = vec3_norm(quat_rotate(q_b, [0.0, 1.0, 0.0]));
    let swing = vec3_dot(a_w, b_w).clamp(-1.0, 1.0).acos();

    let mut q_delta = quat_mul(quat_conj(q_rest), quat_mul(quat_conj(q_a), q_b));
    if q_delta[3] < 0.0 {
        q_delta = [-q_delta[0], -q_delta[1], -q_delta[2], -q_delta[3]];
    }
    let twist = 2.0 * q_delta[1].atan2(q_delta[3]).abs();
    (swing, twist)
}

fn synthetic_humanoid_part() -> SkmdPart {
    type BoneSpec = (&'static str, i16, [f32; 3], u32, Option<FourCC>);
    // Z-up bind positions in Myth III local space; scale = 1.0 maps (x, y, z) -> (x, z, -y).
    let bone_specs: &[BoneSpec] = &[
        ("Bip01", -1, [0.0, 0.0, 0.90], 0, None),
        ("Bip01 Pelvis", 0, [0.0, 0.0, 0.0], 0, None),
        ("Bip01 Spine", 1, [0.0, 0.0, 0.25], 0, None),
        ("Bip01 Chest", 2, [0.0, 0.0, 0.28], 0, None),
        ("Bip01 Neck", 3, [0.0, 0.0, 0.16], 0, None),
        ("Bip01 Head", 4, [0.0, 0.0, 0.18], 0, None),
        ("Bip01 L UpperArm", 3, [0.22, 0.0, -0.04], 0, None),
        ("Bip01 L Forearm", 6, [0.24, 0.06, -0.18], 0, None),
        ("Bip01 L Hand", 7, [0.18, -0.10, -0.14], 0, None),
        ("Bip01 R UpperArm", 3, [-0.22, 0.0, -0.04], 0, None),
        ("Bip01 R Forearm", 9, [-0.24, 0.06, -0.18], 0, None),
        ("Bip01 R Hand", 10, [-0.18, -0.10, -0.14], 0, None),
        (
            "Weapon_R",
            11,
            [0.05, 0.0, 0.0],
            0,
            Some(FourCC::new(*b"swrd")),
        ),
        (
            "Torch_FX",
            8,
            [0.0, 0.05, 0.0],
            SkmdBone::FLAG_ATTACHMENT,
            None,
        ),
        ("Bip01 L Thigh", 1, [0.14, 0.0, -0.12], 0, None),
        ("Bip01 L Calf", 14, [0.0, -0.05, -0.38], 0, None),
        ("Bip01 L Foot", 15, [0.0, 0.06, -0.36], 0, None),
        ("Bip01 R Thigh", 1, [-0.14, 0.0, -0.12], 0, None),
        ("Bip01 R Calf", 17, [0.0, -0.05, -0.38], 0, None),
        ("Bip01 R Foot", 18, [0.0, 0.06, -0.36], 0, None),
    ];

    let bones: Vec<SkmdBone> = bone_specs
        .iter()
        .map(
            |&(name, parent_index, bind_position, flags, skmd_tag)| SkmdBone {
                name: name.to_owned(),
                flags,
                parent_index,
                bind_rotation: [0.0, 0.0, 0.0, 1.0],
                bind_position,
                skmd_tag,
                loli_tag: None,
                lpgr_tag: None,
            },
        )
        .collect();

    SkmdPart {
        name: "humanoid".to_owned(),
        texture_stack: None,
        flags: 0,
        quad_count: 0,
        uv_count: 0,
        vertex_count: 0,
        group_count: 0,
        bone_count: bones.len() as u16,
        scale: 1.0,
        bones,
        groups: Vec::new(),
        raw_data: Vec::new(),
    }
}

fn bind_world_zup_from_part(part: &SkmdPart) -> Vec<[[f32; 4]; 4]> {
    let mut world: Vec<[[f32; 4]; 4]> = Vec::with_capacity(part.bones.len());
    for (i, b) in part.bones.iter().enumerate() {
        let m = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [
                b.bind_position[0],
                b.bind_position[1],
                b.bind_position[2],
                1.0,
            ],
        ];
        if b.parent_index >= 0 && (b.parent_index as usize) < i {
            let p = world[b.parent_index as usize];
            world.push([
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [p[3][0] + m[3][0], p[3][1] + m[3][1], p[3][2] + m[3][2], 1.0],
            ]);
        } else {
            world.push(m);
        }
    }
    world
}

fn assert_orthonormal_mat4(m: &[[f32; 4]; 4], context: &str) {
    for col in m {
        for &v in col {
            assert!(v.is_finite(), "{context}: non-finite entry {v}");
        }
    }
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let c0 = [m[0][0], m[0][1], m[0][2]];
    let c1 = [m[1][0], m[1][1], m[1][2]];
    let c2 = [m[2][0], m[2][1], m[2][2]];

    assert!(
        (dot(c0, c0) - 1.0).abs() < 1e-3,
        "{context}: |c0|^2 = {}",
        dot(c0, c0)
    );
    assert!(
        (dot(c1, c1) - 1.0).abs() < 1e-3,
        "{context}: |c1|^2 = {}",
        dot(c1, c1)
    );
    assert!(
        (dot(c2, c2) - 1.0).abs() < 1e-3,
        "{context}: |c2|^2 = {}",
        dot(c2, c2)
    );
    assert!(
        dot(c0, c1).abs() < 1e-3,
        "{context}: c0·c1 = {}",
        dot(c0, c1)
    );
    assert!(
        dot(c0, c2).abs() < 1e-3,
        "{context}: c0·c2 = {}",
        dot(c0, c2)
    );
    assert!(
        dot(c1, c2).abs() < 1e-3,
        "{context}: c1·c2 = {}",
        dot(c1, c2)
    );

    let det = c0[0] * (c1[1] * c2[2] - c1[2] * c2[1]) - c1[0] * (c0[1] * c2[2] - c0[2] * c2[1])
        + c2[0] * (c0[1] * c1[2] - c0[2] * c1[1]);
    assert!((det - 1.0).abs() < 1e-3, "{context}: det = {det}");
    assert!((m[0][3]).abs() < 1e-5 && (m[1][3]).abs() < 1e-5 && (m[2][3]).abs() < 1e-5);
    assert!((m[3][3] - 1.0).abs() < 1e-5);
}

#[test]
fn rig_from_part_classifies_bodies_hinges_swing_twist_and_attachments() {
    let part = synthetic_humanoid_part();
    let rig = RagdollRig::from_part(&part).expect("rig");

    assert_eq!(rig.attachments.len(), 2, "expected Weapon_R and Torch_FX");
    assert_eq!(
        rig.rigid_children.len(),
        1,
        "expected zero-length Pelvis helper"
    );
    assert_eq!(rig.bodies.len(), part.bones.len() - 3);
    assert_eq!(rig.joints.len(), rig.bodies.len() - 1);
    assert!(matches!(rig.bone_roles[0], BoneRole::Body(0)));
    assert!(matches!(rig.bone_roles[1], BoneRole::RigidChild(0)));
    assert!(matches!(rig.bone_roles[12], BoneRole::Attachment(_)));
    assert!(matches!(rig.bone_roles[13], BoneRole::Attachment(_)));
    assert!((1..=8).contains(&rig.core_bodies.len()));
    assert!((rig.bodies[0].mass - 2.5).abs() < 1e-5);

    let hinge_names: Vec<&str> = rig
        .joints
        .iter()
        .filter(|j| matches!(j.kind, JointKind::Hinge { .. }))
        .map(|j| rig.bone_names[rig.bodies[j.child].bone_index].as_str())
        .collect();
    assert!(
        hinge_names.contains(&"Bip01 L Calf")
            && hinge_names.contains(&"Bip01 R Calf")
            && hinge_names.contains(&"Bip01 L Forearm")
            && hinge_names.contains(&"Bip01 R Forearm"),
        "expected 1-DOF hinges on both knees and elbows, got {hinge_names:?}"
    );
}

#[test]
fn knee_and_elbow_hinges_block_sideways_and_backward_hyperextension() {
    let part = synthetic_humanoid_part();
    let rig = RagdollRig::from_part(&part).expect("rig");
    let bind_bones = bind_world_zup_from_part(&part);
    let model = m3_model_matrix([0.0, 3.0, 0.0], 0, 1.0);
    let zero_impulse = DeathImpulseParams {
        unit_pos_world: [0.0, 3.9, 0.0],
        unit_facing_dir_world: [-1.0, 0.0, 0.0],
        impact_origin_world: None,
        impact_speed: 0.0,
        from_behind: false,
        is_explode: false,
        object_index: 1,
        death_tick: 1,
    };
    let terrain = FlatTerrain {
        height: -10.0,
        water_y: None,
    };
    let config = RagdollConfig {
        gravity: 0.0,
        ..RagdollConfig::default()
    };

    let hinge_joints: Vec<_> = rig
        .joints
        .iter()
        .filter(|j| matches!(j.kind, JointKind::Hinge { .. }))
        .copied()
        .collect();
    assert_eq!(hinge_joints.len(), 4);

    for (test_case, impulse_mode) in [(0, "sideways"), (1, "hyperextend"), (2, "overflex")] {
        let mut ragdoll = RagdollInstance::spawn(&rig, &bind_bones, model, &zero_impulse);
        let mut grid = SleepingCorpseGrid::default();

        for &joint in &hinge_joints {
            let JointKind::Hinge {
                axis_b_local,
                ref_b_local,
                ..
            } = joint.kind
            else {
                continue;
            };
            let q_b = ragdoll.body_orientations()[joint.child];
            let axis_w = vec3_norm(quat_rotate(q_b, axis_b_local));
            let ref_w = vec3_norm(quat_rotate(q_b, ref_b_local));
            let side_w = vec3_norm(vec3_cross(axis_w, ref_w));

            let omega = match test_case {
                0 => [side_w[0] * 18.0, side_w[1] * 18.0, side_w[2] * 18.0],
                1 => [-axis_w[0] * 18.0, -axis_w[1] * 18.0, -axis_w[2] * 18.0],
                _ => [axis_w[0] * 18.0, axis_w[1] * 18.0, axis_w[2] * 18.0],
            };
            ragdoll.add_body_velocity(joint.child, [0.0; 3], omega);
        }

        for step in 0..20 {
            ragdoll.step_fixed(&rig, &terrain, &mut grid, 1, None, &config);
            for &joint in &hinge_joints {
                let JointKind::Hinge {
                    axis_a_local,
                    axis_b_local,
                    ref_a_local,
                    ref_b_local,
                    min_angle,
                    max_angle,
                } = joint.kind
                else {
                    continue;
                };
                let (axis_err, phi) = measure_hinge_angles(
                    ragdoll.body_orientations()[joint.parent],
                    ragdoll.body_orientations()[joint.child],
                    axis_a_local,
                    axis_b_local,
                    ref_a_local,
                    ref_b_local,
                );
                let name = &rig.bone_names[rig.bodies[joint.child].bone_index];
                assert!(
                    axis_err.to_degrees() < 3.0,
                    "{impulse_mode} step {step} {name}: sideways hinge axis drift {:.2}°",
                    axis_err.to_degrees()
                );
                assert!(
                    phi >= min_angle - 3.0f32.to_radians()
                        && phi <= max_angle + 3.0f32.to_radians(),
                    "{impulse_mode} step {step} {name}: flexion {:.1}° outside [{:.1}°, {:.1}°]",
                    phi.to_degrees(),
                    min_angle.to_degrees(),
                    max_angle.to_degrees()
                );
            }
        }
    }
}

#[test]
fn spine_hip_and_shoulder_twist_stays_within_hard_limits() {
    let part = synthetic_humanoid_part();
    let rig = RagdollRig::from_part(&part).expect("rig");
    let bind_bones = bind_world_zup_from_part(&part);
    let model = m3_model_matrix([0.0, 3.0, 0.0], 0, 1.0);
    let zero_impulse = DeathImpulseParams {
        unit_pos_world: [0.0, 3.9, 0.0],
        unit_facing_dir_world: [-1.0, 0.0, 0.0],
        impact_origin_world: None,
        impact_speed: 0.0,
        from_behind: false,
        is_explode: false,
        object_index: 2,
        death_tick: 1,
    };
    let terrain = FlatTerrain {
        height: -10.0,
        water_y: None,
    };
    let config = RagdollConfig {
        gravity: 0.0,
        ..RagdollConfig::default()
    };

    let mut ragdoll = RagdollInstance::spawn(&rig, &bind_bones, model, &zero_impulse);
    let mut grid = SleepingCorpseGrid::default();

    let mut checked_spine = false;
    let mut checked_hip = false;
    let mut checked_shoulder = false;

    for &joint in &rig.joints {
        if let JointKind::SwingTwist { .. } = joint.kind {
            let q_b = ragdoll.body_orientations()[joint.child];
            let axis_b = vec3_norm(quat_rotate(q_b, [0.0, 1.0, 0.0]));
            let perp_b = vec3_norm(quat_rotate(q_b, [1.0, 0.0, 0.0]));
            ragdoll.add_body_velocity(
                joint.child,
                [0.0; 3],
                [
                    axis_b[0] * 20.0 + perp_b[0] * 12.0,
                    axis_b[1] * 20.0 + perp_b[1] * 12.0,
                    axis_b[2] * 20.0 + perp_b[2] * 12.0,
                ],
            );
        }
    }

    for step in 0..25 {
        ragdoll.step_fixed(&rig, &terrain, &mut grid, 1, None, &config);
        for &joint in &rig.joints {
            let JointKind::SwingTwist {
                q_rest,
                max_swing,
                max_twist,
            } = joint.kind
            else {
                continue;
            };
            let name = &rig.bone_names[rig.bodies[joint.child].bone_index];
            let (swing, twist) = measure_swing_twist_angles(
                ragdoll.body_orientations()[joint.parent],
                ragdoll.body_orientations()[joint.child],
                q_rest,
            );
            let tol = 3.5f32.to_radians();
            if name.contains("Spine") || name.contains("Chest") {
                checked_spine = true;
                assert!(
                    max_twist <= 15.1f32.to_radians() && max_swing <= 20.1f32.to_radians(),
                    "{name}: expected spine limits <= 15° twist / 20° swing"
                );
            } else if name.contains("Thigh") {
                checked_hip = true;
                assert!(
                    max_twist <= 20.1f32.to_radians() && max_swing <= 55.1f32.to_radians(),
                    "{name}: expected hip limits <= 20° twist / 55° swing"
                );
            } else if name.contains("UpperArm") {
                checked_shoulder = true;
                assert!(
                    max_twist <= 30.1f32.to_radians() && max_swing <= 70.1f32.to_radians(),
                    "{name}: expected shoulder limits <= 30° twist / 70° swing"
                );
            }
            assert!(
                twist <= max_twist + tol,
                "step {step} {name}: twist {:.1}° exceeded limit {:.1}°",
                twist.to_degrees(),
                max_twist.to_degrees()
            );
            assert!(
                swing <= max_swing + tol,
                "step {step} {name}: swing {:.1}° exceeded limit {:.1}°",
                swing.to_degrees(),
                max_swing.to_degrees()
            );
        }
    }
    assert!(checked_spine && checked_hip && checked_shoulder);
}

#[test]
fn flat_terrain_settle_and_sleep_under_two_seconds() {
    let part = synthetic_humanoid_part();
    let rig = RagdollRig::from_part(&part).expect("rig");
    let bind_bones = bind_world_zup_from_part(&part);
    let model = m3_model_matrix([4.0, 0.0, -3.0], 0, 1.0);
    let impulse = DeathImpulseParams {
        unit_pos_world: [4.0, 0.9, -3.0],
        unit_facing_dir_world: [1.0, 0.0, 0.0],
        impact_origin_world: Some([3.0, 1.0, -3.0]),
        impact_speed: 48.0,
        from_behind: false,
        is_explode: false,
        object_index: 7,
        death_tick: 120,
    };

    let mut ragdoll = RagdollInstance::spawn(&rig, &bind_bones, model, &impulse);
    let terrain = FlatTerrain {
        height: 0.0,
        water_y: None,
    };
    let mut grid = SleepingCorpseGrid::default();
    let config = RagdollConfig::default();

    for _ in 0..240 {
        if !ragdoll.step_fixed(&rig, &terrain, &mut grid, 1, None, &config) {
            break;
        }
    }

    assert!(ragdoll.is_sleeping(), "ragdoll must settle and sleep");
    assert!(
        ragdoll.elapsed() < 2.0,
        "sleep convergence took {:.2}s, expected < 2.0s",
        ragdoll.elapsed()
    );
    assert!(
        grid.contains(1),
        "sleeping corpse must be inserted into spatial grid"
    );

    let positions = ragdoll.body_positions();
    let orientations = ragdoll.body_orientations();
    for joint in &rig.joints {
        let p_a = {
            let r = quat_rotate(orientations[joint.parent], joint.anchor_a_local);
            let x = positions[joint.parent];
            [x[0] + r[0], x[1] + r[1], x[2] + r[2]]
        };
        let p_b = {
            let r = quat_rotate(orientations[joint.child], joint.anchor_b_local);
            let x = positions[joint.child];
            [x[0] + r[0], x[1] + r[1], x[2] + r[2]]
        };
        let gap =
            ((p_a[0] - p_b[0]).powi(2) + (p_a[1] - p_b[1]).powi(2) + (p_a[2] - p_b[2]).powi(2))
                .sqrt();
        assert!(
            gap < 0.02,
            "joint ({}, {}) anchor gap drifted: {gap:.4}",
            joint.parent,
            joint.child
        );
    }

    for (i, &p) in positions.iter().enumerate() {
        assert!(p[0].is_finite() && p[1].is_finite() && p[2].is_finite());
        assert!(p[1] >= 0.0, "body {i} sank underground: y={}", p[1]);
        assert!(
            p[1] < 0.85,
            "body {i} should have fallen close to flat ground, got y={}",
            p[1]
        );
    }

    for (b, m) in ragdoll.cached_bones_zup().iter().enumerate() {
        assert_orthonormal_mat4(m, &format!("flat_settle bone {b}"));
    }
}

#[test]
fn slope_35_deg_draping_without_creeping_past_tether() {
    let part = synthetic_humanoid_part();
    let rig = RagdollRig::from_part(&part).expect("rig");
    let bind_bones = bind_world_zup_from_part(&part);
    let slope = SlopedTerrain {
        angle_rad: 35.0f32.to_radians(),
    };
    let spawn_x = 0.0f32;
    let spawn_y = slope.sample(spawn_x, 0.0).ground_y;
    let model = m3_model_matrix([spawn_x, spawn_y, 0.0], 0x2000, 1.0);
    let impulse = DeathImpulseParams {
        unit_pos_world: [spawn_x, spawn_y + 0.9, 0.0],
        unit_facing_dir_world: [1.0, 0.0, 0.0],
        impact_origin_world: Some([-1.0, spawn_y + 1.1, 0.0]),
        impact_speed: 80.0,
        from_behind: false,
        is_explode: false,
        object_index: 19,
        death_tick: 45,
    };

    let mut ragdoll = RagdollInstance::spawn(&rig, &bind_bones, model, &impulse);
    let mut grid = SleepingCorpseGrid::default();
    let config = RagdollConfig::default();

    for _ in 0..300 {
        if !ragdoll.step_fixed(&rig, &slope, &mut grid, 10, None, &config) {
            break;
        }
    }

    assert!(
        ragdoll.is_sleeping(),
        "sloped ragdoll must settle and sleep"
    );
    assert!(
        ragdoll.elapsed() < 2.5,
        "sloped ragdoll took too long to sleep: {:.2}s",
        ragdoll.elapsed()
    );

    let root = ragdoll.root_pos_world();
    let anchor = ragdoll.anchor_xz();
    let drift_xz = ((root[0] - anchor[0]).powi(2) + (root[2] - anchor[1]).powi(2)).sqrt();
    assert!(
        drift_xz <= config.tether_max_radius + 1e-3,
        "ragdoll drifted past tether max radius: {drift_xz:.3} > {}",
        config.tether_max_radius
    );

    let mut max_clearance = 0.0f32;
    for (i, &p) in ragdoll.body_positions().iter().enumerate() {
        let ground_y = slope.sample(p[0], p[2]).ground_y;
        assert!(
            p[1] >= ground_y - 1e-3,
            "body {i} clipped below 35° slope: y={} < ground_y={ground_y}",
            p[1]
        );
        max_clearance = max_clearance.max(p[1] - ground_y);
    }
    assert!(
        max_clearance < 0.75,
        "corpse should drape tightly along 35° slope, got max clearance {max_clearance:.3}"
    );
}

#[test]
fn second_ragdoll_drapes_over_sleeping_corpse_and_drops_on_remove() {
    let part = synthetic_humanoid_part();
    let rig = RagdollRig::from_part(&part).expect("rig");
    let bind_bones = bind_world_zup_from_part(&part);
    let terrain = FlatTerrain {
        height: 0.0,
        water_y: None,
    };
    let mut grid = SleepingCorpseGrid::default();
    let config = RagdollConfig::default();

    let model1 = m3_model_matrix([0.0, 0.0, 0.0], 0, 1.0);
    let impulse1 = DeathImpulseParams {
        unit_pos_world: [0.0, 0.9, 0.0],
        unit_facing_dir_world: [1.0, 0.0, 0.0],
        impact_origin_world: None,
        impact_speed: 10.0,
        from_behind: false,
        is_explode: false,
        object_index: 1,
        death_tick: 10,
    };
    let mut corpse1 = RagdollInstance::spawn(&rig, &bind_bones, model1, &impulse1);
    for _ in 0..240 {
        if !corpse1.step_fixed(&rig, &terrain, &mut grid, 1, None, &config) {
            break;
        }
    }
    assert!(corpse1.is_sleeping());
    assert!(grid.contains(1));

    let c1_root = corpse1.root_pos_world();
    let model2 = m3_model_matrix([c1_root[0], 0.35, c1_root[2]], 0x2000, 1.0);
    let impulse2 = DeathImpulseParams {
        unit_pos_world: [c1_root[0], 1.25, c1_root[2]],
        unit_facing_dir_world: [0.0, 0.0, 1.0],
        impact_origin_world: None,
        impact_speed: 6.0,
        from_behind: false,
        is_explode: false,
        object_index: 2,
        death_tick: 60,
    };
    let mut corpse2 = RagdollInstance::spawn(&rig, &bind_bones, model2, &impulse2);
    for _ in 0..240 {
        if !corpse2.step_fixed(&rig, &terrain, &mut grid, 2, None, &config) {
            break;
        }
    }
    assert!(corpse2.is_sleeping(), "second ragdoll must settle on top");
    assert!(grid.contains(2));

    let avg_y_on_pile: f32 = corpse2.body_positions().iter().map(|p| p[1]).sum::<f32>()
        / corpse2.body_positions().len() as f32;
    let max_y_on_pile = corpse2
        .body_positions()
        .iter()
        .map(|p| p[1])
        .fold(0.0f32, f32::max);
    assert!(
        max_y_on_pile > c1_root[1] + 0.12,
        "corpse2 should drape above corpse1 (max_y_on_pile={max_y_on_pile:.3}, c1_root_y={:.3})",
        c1_root[1]
    );

    let to_wake = grid.remove(1);
    assert!(
        to_wake.contains(&2),
        "removing bottom corpse 1 must wake overlapping corpse 2, got {to_wake:?}"
    );
    corpse2.wake(&mut grid, 2);
    assert!(!corpse2.is_sleeping());

    for _ in 0..240 {
        if !corpse2.step_fixed(&rig, &terrain, &mut grid, 2, None, &config) {
            break;
        }
    }
    assert!(corpse2.is_sleeping(), "corpse 2 must re-settle after drop");

    let avg_y_after_drop: f32 = corpse2.body_positions().iter().map(|p| p[1]).sum::<f32>()
        / corpse2.body_positions().len() as f32;
    assert!(
        avg_y_after_drop < avg_y_on_pile - 0.03,
        "corpse 2 must drop after bottom corpse removed (before={avg_y_on_pile:.3}, after={avg_y_after_drop:.3})"
    );
}

#[test]
fn blast_stability_max_impact_speed_no_nans_and_blast_waking() {
    let part = synthetic_humanoid_part();
    let rig = RagdollRig::from_part(&part).expect("rig");
    let bind_bones = bind_world_zup_from_part(&part);
    let terrain = FlatTerrain {
        height: 0.0,
        water_y: None,
    };
    let mut grid = SleepingCorpseGrid::default();
    let config = RagdollConfig::default();

    let model = m3_model_matrix([2.0, 0.0, 2.0], 0x4000, 1.0);
    let impulse = DeathImpulseParams {
        unit_pos_world: [2.0, 0.9, 2.0],
        unit_facing_dir_world: [0.0, 0.0, 1.0],
        impact_origin_world: Some([1.7, 0.4, 1.8]),
        impact_speed: 256.0,
        from_behind: true,
        is_explode: true,
        object_index: 42,
        death_tick: 999,
    };

    let mut ragdoll = RagdollInstance::spawn(&rig, &bind_bones, model, &impulse);
    for step in 0..300 {
        let active = ragdoll.step_fixed(&rig, &terrain, &mut grid, 42, None, &config);
        for (i, &p) in ragdoll.body_positions().iter().enumerate() {
            assert!(
                p[0].is_finite() && p[1].is_finite() && p[2].is_finite(),
                "step {step} body {i} non-finite: {p:?}"
            );
        }
        if !active {
            break;
        }
    }
    assert!(
        ragdoll.is_sleeping(),
        "blasted ragdoll must eventually sleep"
    );
    let root = ragdoll.root_pos_world();
    let anchor = ragdoll.anchor_xz();
    let drift = ((root[0] - anchor[0]).powi(2) + (root[2] - anchor[1]).powi(2)).sqrt();
    assert!(
        drift <= config.tether_max_radius + 1e-3,
        "blasted ragdoll escaped tether: {drift:.3}"
    );
    for (b, m) in ragdoll.cached_bones_zup().iter().enumerate() {
        assert_orthonormal_mat4(m, &format!("blast bone {b}"));
    }

    let woken = ragdoll.apply_blast_impulse(
        [root[0] - 0.5, 0.2, root[2]],
        5.0,
        12.0,
        1500,
        42,
        &mut grid,
        42,
    );
    assert!(
        woken.is_some(),
        "close explosion must wake sleeping ragdoll"
    );
    assert!(!ragdoll.is_sleeping());
    assert!(!grid.contains(42));

    let peak_y = (0..240).fold(0.0f32, |hi, _| {
        ragdoll.step_fixed(&rig, &terrain, &mut grid, 42, None, &config);
        hi.max(ragdoll.root_pos_world()[1])
    });
    assert!(
        peak_y > 0.4,
        "blast impulse should lift corpse off ground, peak_y={peak_y:.3}"
    );
    assert!(ragdoll.is_sleeping(), "re-blasted corpse should re-settle");
}

#[test]
fn active_blend_water_drag_pelvis_separation_and_reanimation_blend() {
    let part = synthetic_humanoid_part();
    let rig = RagdollRig::from_part(&part).expect("rig");
    let bind_bones = bind_world_zup_from_part(&part);
    let config = RagdollConfig::default();

    let water_terrain = FlatTerrain {
        height: 0.0,
        water_y: Some(2.5),
    };
    let dry_terrain = FlatTerrain {
        height: 0.0,
        water_y: None,
    };
    let model = m3_model_matrix([0.0, 1.5, 0.0], 0, 1.0);
    let impulse = DeathImpulseParams {
        unit_pos_world: [0.0, 2.4, 0.0],
        unit_facing_dir_world: [1.0, 0.0, 0.0],
        impact_origin_world: None,
        impact_speed: 0.0,
        from_behind: false,
        is_explode: false,
        object_index: 5,
        death_tick: 1,
    };
    let mut wet = RagdollInstance::spawn(&rig, &bind_bones, model, &impulse);
    let mut dry = RagdollInstance::spawn(&rig, &bind_bones, model, &impulse);
    let mut g1 = SleepingCorpseGrid::default();
    let mut g2 = SleepingCorpseGrid::default();
    for _ in 0..18 {
        wet.step_fixed(&rig, &water_terrain, &mut g1, 1, None, &config);
        dry.step_fixed(&rig, &dry_terrain, &mut g2, 2, None, &config);
    }
    assert!(
        wet.root_pos_world()[1] > dry.root_pos_world()[1] + 0.15,
        "water buoyancy and drag must slow descent (wet={}, dry={})",
        wet.root_pos_world()[1],
        dry.root_pos_world()[1]
    );

    let mut a = RagdollInstance::spawn(
        &rig,
        &bind_bones,
        m3_model_matrix([0.0, 0.0, 0.0], 0, 1.0),
        &impulse,
    );
    let mut b = RagdollInstance::spawn(
        &rig,
        &bind_bones,
        m3_model_matrix([0.02, 0.0, 0.0], 0, 1.0),
        &impulse,
    );
    let mut grid = SleepingCorpseGrid::default();
    for _ in 0..30 {
        let mut items = [
            ActiveRagdollItem {
                corpse_id: 1,
                rig: &rig,
                instance: &mut a,
                anim_target_bones_zup: Some(&bind_bones),
            },
            ActiveRagdollItem {
                corpse_id: 2,
                rig: &rig,
                instance: &mut b,
                anim_target_bones_zup: None,
            },
        ];
        step_active_ragdolls_fixed(&mut items, &dry_terrain, &mut grid, &config);
    }
    let sep = ((a.root_pos_world()[0] - b.root_pos_world()[0]).powi(2)
        + (a.root_pos_world()[2] - b.root_pos_world()[2]).powi(2))
    .sqrt();
    assert!(
        sep > 0.15,
        "simultaneous overlapping ragdolls should separate: sep={sep:.3}"
    );

    let mut blended = Vec::new();
    blend_bones_zup_into(a.cached_bones_zup(), &bind_bones, 0.5, &mut blended);
    assert_eq!(blended.len(), bind_bones.len());
    for (i, m) in blended.iter().enumerate() {
        assert_orthonormal_mat4(m, &format!("reanimation blend bone {i}"));
    }
}

#[test]
fn coordinate_conversion_round_trips_orthonormal_matrices() {
    let m = m3_model_matrix_ypr([1.5, 2.25, -3.75], 0.7, -0.3, 0.4, 1.0);
    let (p, q) = bone_zup_to_yup(m, 0.0045);
    let back = bone_yup_to_zup(p, q, 0.0045);
    assert_orthonormal_mat4(&back, "round_trip");
    for c in 0..4 {
        for r in 0..4 {
            assert!(
                (m[c][r] - back[c][r]).abs() < 1e-4,
                "mismatch at [{c}][{r}]: {} vs {}",
                m[c][r],
                back[c][r]
            );
        }
    }
}

#[test]
fn detached_prop_tumbles_bounces_settles_wakes_and_splashes_in_water() {
    let flat = FlatTerrain {
        height: 0.0,
        water_y: None,
    };
    let config = RagdollConfig::default();

    let mut prop = DetachedProp::spawn_from_attachment(
        [1.0, 1.1, -0.5],
        [1.5, 0.2, -0.4],
        [0.0, 0.0, 0.0, 1.0],
        1.0,
        12,
        345,
        0,
    );
    assert!((prop.friction - DETACHED_PROP_FRICTION).abs() < 1e-6);
    assert!((prop.restitution - DETACHED_PROP_RESTITUTION).abs() < 1e-6);

    let mut saw_bounce = false;
    let mut prev_vy = prop.vel[1];
    for _ in 0..300 {
        let splash = prop.step_fixed(&flat, &config);
        assert!(splash.is_none(), "dry terrain must not emit water splashes");
        if prev_vy < -0.5 && prop.vel[1] > 0.1 {
            saw_bounce = true;
        }
        prev_vy = prop.vel[1];
        if prop.is_sleeping() {
            break;
        }
    }
    assert!(saw_bounce, "detached weapon must bounce at least once");
    assert!(prop.is_sleeping(), "detached weapon must settle and sleep");
    assert!(prop.pos[1] >= 0.0 && prop.pos[1] < 0.35);
    assert_orthonormal_mat4(&prop.world_matrix(), "settled detached prop");

    let mut prop_b = DetachedProp::spawn_from_attachment(
        [1.0, 1.1, -0.5],
        [1.5, 0.2, -0.4],
        [0.0, 0.0, 0.0, 1.0],
        1.0,
        12,
        345,
        0,
    );
    for _ in 0..300 {
        prop_b.step_fixed(&flat, &config);
        if prop_b.is_sleeping() {
            break;
        }
    }
    assert_eq!(
        prop.pos, prop_b.pos,
        "detached prop RNG must be deterministic"
    );

    assert!(
        !prop.apply_blast_impulse([10.0, 0.0, 10.0], 2.0, 10.0, 400, 12),
        "out-of-range blast must not wake sleeping prop"
    );
    assert!(prop.is_sleeping());

    assert!(
        prop.apply_blast_impulse([prop.pos[0] - 0.5, 0.0, prop.pos[2]], 4.0, 10.0, 401, 12),
        "in-range blast must wake and launch sleeping prop"
    );
    assert!(!prop.is_sleeping());
    let peak_y = (0..240).fold(0.0f32, |hi, _| {
        prop.step_fixed(&flat, &config);
        hi.max(prop.pos[1])
    });
    assert!(peak_y > 0.5, "blast should launch prop, peak_y={peak_y:.3}");
    assert!(prop.is_sleeping(), "re-blasted prop must re-settle");

    let water = FlatTerrain {
        height: 0.0,
        water_y: Some(1.2),
    };
    let mut wet = DetachedProp::spawn(
        [0.0, 2.5, 0.0],
        [0.0, -3.5, 0.0],
        [0.0, 0.0, 0.0, 1.0],
        [4.0, 2.0, -3.0],
        0.10,
        1.0,
    );
    let mut dry = wet.clone();
    let mut splashes = Vec::new();
    let mut wet_mid_y = 0.0f32;
    let mut dry_mid_y = 0.0f32;
    for step in 0..40 {
        if let Some(ev) = wet.step_fixed(&water, &config) {
            splashes.push(ev);
        }
        dry.step_fixed(&flat, &config);
        if step == 24 {
            wet_mid_y = wet.pos[1];
            dry_mid_y = dry.pos[1];
        }
    }
    assert_eq!(
        splashes.len(),
        1,
        "crossing water surface from above must emit exactly one splash event"
    );
    assert!((splashes[0].pos_world[1] - 1.2).abs() < 1e-4);
    assert!(splashes[0].downward_speed > 2.0);
    assert!(
        wet_mid_y > dry_mid_y + 0.15,
        "water drag and buoyancy must slow sinking prop (wet={wet_mid_y}, dry={dry_mid_y})"
    );
}

#[test]
fn ragdoll_water_entry_emits_splash_only_on_surface_crossing() {
    let part = synthetic_humanoid_part();
    let rig = RagdollRig::from_part(&part).expect("rig");
    let bind_bones = bind_world_zup_from_part(&part);
    let config = RagdollConfig::default();
    let water = FlatTerrain {
        height: 0.0,
        water_y: Some(1.5),
    };
    let impulse = DeathImpulseParams {
        unit_pos_world: [0.0, 3.0, 0.0],
        unit_facing_dir_world: [1.0, 0.0, 0.0],
        impact_origin_world: None,
        impact_speed: 10.0,
        from_behind: false,
        is_explode: false,
        object_index: 9,
        death_tick: 55,
    };

    let mut falling = RagdollInstance::spawn(
        &rig,
        &bind_bones,
        m3_model_matrix([0.0, 2.2, 0.0], 0, 1.0),
        &impulse,
    );
    let mut grid = SleepingCorpseGrid::default();
    let mut entries = Vec::new();
    for _ in 0..90 {
        falling.step_fixed(&rig, &water, &mut grid, 1, None, &config);
        entries.extend(falling.drain_water_entries());
    }
    assert!(
        !entries.is_empty(),
        "ragdoll falling into water must emit water-entry splash event(s)"
    );
    assert!(entries.iter().all(|e| (e.pos_world[1] - 1.5).abs() < 1e-4));

    let deep_water = FlatTerrain {
        height: 0.0,
        water_y: Some(2.5),
    };
    let mut already_submerged = RagdollInstance::spawn(
        &rig,
        &bind_bones,
        m3_model_matrix([0.0, 0.0, 0.0], 0, 1.0),
        &impulse,
    );
    let mut submerged_entries = Vec::new();
    for _ in 0..30 {
        already_submerged.step_fixed(&rig, &deep_water, &mut grid, 2, None, &config);
        submerged_entries.extend(already_submerged.drain_water_entries());
    }
    assert!(
        submerged_entries.is_empty(),
        "unit spawned completely underwater must not false-trigger a water-entry splash"
    );
}
