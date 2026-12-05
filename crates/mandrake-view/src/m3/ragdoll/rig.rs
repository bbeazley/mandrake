use super::*;

#[derive(Clone, Debug)]
pub struct AttachmentDef {
    pub bone_index: usize,
    pub bone_name: String,
    pub parent_bone: Option<usize>,
    pub local_offset_yup: [f32; 3],
    pub local_rot_yup: [f32; 4],
    pub skmd_tag: Option<FourCC>,
    pub lpgr_tag: Option<FourCC>,
    pub loli_tag: Option<FourCC>,
    pub flags: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct RigidChildDef {
    pub bone_index: usize,
    pub parent_bone: usize,
    pub local_offset_yup: [f32; 3],
    pub local_rot_yup: [f32; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoneRole {
    Body(usize),
    RigidChild(usize),
    Attachment(usize),
}

#[derive(Clone, Debug)]
pub struct RigidBodyDef {
    pub bone_index: usize,
    pub parent_body: Option<usize>,
    pub primary_child: Option<usize>,
    pub bind_center_yup: [f32; 3],
    pub bind_rot_yup: [f32; 4],
    pub body_to_bone_pos: [f32; 3],
    pub body_to_bone_rot: [f32; 4],
    pub mass: f32,
    pub inv_mass: f32,
    pub inv_inertia_local: [f32; 3],
    pub half_length: f32,
    pub radius: f32,
}

#[derive(Clone, Copy, Debug)]
pub enum JointKind {
    Hinge {
        axis_a_local: [f32; 3],
        axis_b_local: [f32; 3],
        ref_a_local: [f32; 3],
        ref_b_local: [f32; 3],
        min_angle: f32,
        max_angle: f32,
    },
    SwingTwist {
        q_rest: [f32; 4],
        max_swing: f32,
        max_twist: f32,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct JointDef {
    pub parent: usize,
    pub child: usize,
    pub anchor_a_local: [f32; 3],
    pub anchor_b_local: [f32; 3],
    pub kind: JointKind,
    pub angular_damping: f32,
}

#[derive(Clone, Debug)]
pub struct RagdollRig {
    pub bone_count: usize,
    pub part_scale: f32,
    pub approx_height: f32,
    pub bone_names: Vec<String>,
    pub bone_roles: Vec<BoneRole>,
    pub bind_pos_yup: Vec<[f32; 3]>,
    pub bind_rot_yup: Vec<[f32; 4]>,
    pub bodies: Vec<RigidBodyDef>,
    pub joints: Vec<JointDef>,
    pub rigid_children: Vec<RigidChildDef>,
    pub attachments: Vec<AttachmentDef>,
    pub core_bodies: Vec<usize>,
}

impl RagdollRig {
    pub fn from_part(part: &SkmdPart) -> Option<Self> {
        let bone_count = part.bones.len();
        if bone_count == 0 {
            return None;
        }
        let part_scale = if part.scale.is_finite() && part.scale > 0.0 {
            part.scale
        } else {
            1.0
        };

        let mut bind_world_zup = vec![MAT4_IDENTITY; bone_count];
        for (i, bone) in part.bones.iter().enumerate() {
            let local = mat4_from_unit_quat_translation(
                quat_normalize(bone.bind_rotation),
                bone.bind_position,
            );
            bind_world_zup[i] = if bone.parent_index >= 0 && (bone.parent_index as usize) < i {
                mat4_mul(bind_world_zup[bone.parent_index as usize], local)
            } else {
                local
            };
        }

        let mut bind_pos_yup = Vec::with_capacity(bone_count);
        let mut bind_rot_yup = Vec::with_capacity(bone_count);
        let mut bone_names = Vec::with_capacity(bone_count);
        for (i, bone) in part.bones.iter().enumerate() {
            let (p, q) = bone_zup_to_yup(bind_world_zup[i], part_scale);
            bind_pos_yup.push(p);
            bind_rot_yup.push(q);
            bone_names.push(bone.name.clone());
        }

        let mut bone_child_count = vec![0usize; bone_count];
        for (i, bone) in part.bones.iter().enumerate() {
            if bone.parent_index >= 0 && (bone.parent_index as usize) < i {
                bone_child_count[bone.parent_index as usize] += 1;
            }
        }

        let mut bone_roles = Vec::with_capacity(bone_count);
        let mut sim_ancestor: Vec<Option<usize>> = vec![None; bone_count];
        let mut body_bones: Vec<(usize, Option<usize>)> = Vec::new();
        let mut rigid_children: Vec<RigidChildDef> = Vec::new();
        let mut attachments: Vec<AttachmentDef> = Vec::new();

        for (i, bone) in part.bones.iter().enumerate() {
            let parent_bone = if bone.parent_index >= 0 && (bone.parent_index as usize) < i {
                Some(bone.parent_index as usize)
            } else {
                None
            };
            let (local_offset_yup, local_rot_yup) = if let Some(pb) = parent_bone {
                let inv_p = quat_conj(bind_rot_yup[pb]);
                let offset = quat_rotate_vec3(inv_p, vec3_sub(bind_pos_yup[i], bind_pos_yup[pb]));
                let rot = quat_normalize(quat_mul(inv_p, bind_rot_yup[i]));
                (offset, rot)
            } else {
                (bind_pos_yup[i], bind_rot_yup[i])
            };

            let is_leaf = bone_child_count[i] == 0;
            let parent_is_attachment =
                parent_bone.is_some_and(|pb| matches!(bone_roles[pb], BoneRole::Attachment(_)));
            let has_attachment_payload = (bone.flags & SkmdBone::FLAG_ATTACHMENT) != 0
                || bone.skmd_tag.is_some()
                || parent_is_attachment;

            if has_attachment_payload {
                let att_idx = attachments.len();
                attachments.push(AttachmentDef {
                    bone_index: i,
                    bone_name: bone.name.clone(),
                    parent_bone,
                    local_offset_yup,
                    local_rot_yup,
                    skmd_tag: bone.skmd_tag,
                    lpgr_tag: bone.lpgr_tag,
                    loli_tag: bone.loli_tag,
                    flags: bone.flags,
                });
                // Non-leaf structural bones carrying gear (shield on forearm, quiver on spine)
                // remain rigid bodies while leaf attachment sockets stay excluded from the solver.
                if is_leaf || parent_is_attachment {
                    bone_roles.push(BoneRole::Attachment(att_idx));
                    sim_ancestor[i] = parent_bone.and_then(|pb| sim_ancestor[pb]);
                    continue;
                }
            }

            if is_leaf && i > 0 && is_origin_helper_bone(&bone.name) {
                let anchor_bone = parent_bone.unwrap_or(0);
                let inv_p = quat_conj(bind_rot_yup[anchor_bone]);
                let offset =
                    quat_rotate_vec3(inv_p, vec3_sub(bind_pos_yup[i], bind_pos_yup[anchor_bone]));
                let rot = quat_normalize(quat_mul(inv_p, bind_rot_yup[i]));
                let rc_idx = rigid_children.len();
                rigid_children.push(RigidChildDef {
                    bone_index: i,
                    parent_bone: anchor_bone,
                    local_offset_yup: offset,
                    local_rot_yup: rot,
                });
                bone_roles.push(BoneRole::RigidChild(rc_idx));
                sim_ancestor[i] = sim_ancestor[anchor_bone];
                continue;
            }

            let parent_body = parent_bone.and_then(|pb| sim_ancestor[pb]);
            if let Some(pb_idx) = parent_body
                && let Some(pb) = parent_bone
            {
                let p_bone = body_bones[pb_idx].0;
                let dist = vec3_len(vec3_sub(bind_pos_yup[i], bind_pos_yup[p_bone]));
                let is_tiny_leaf = is_leaf && dist < 0.06 && !is_head_bone_name(&bone.name);
                let is_digit = i > 0 && is_distal_digit_bone(&bone.name);
                if dist < 1e-3 || is_tiny_leaf || is_digit {
                    let rc_idx = rigid_children.len();
                    rigid_children.push(RigidChildDef {
                        bone_index: i,
                        parent_bone: pb,
                        local_offset_yup,
                        local_rot_yup,
                    });
                    bone_roles.push(BoneRole::RigidChild(rc_idx));
                    sim_ancestor[i] = Some(pb_idx);
                    continue;
                }
            }

            let b_idx = body_bones.len();
            body_bones.push((i, parent_body));
            bone_roles.push(BoneRole::Body(b_idx));
            sim_ancestor[i] = Some(b_idx);
        }

        if body_bones.is_empty() {
            return None;
        }

        let b_count = body_bones.len();
        let mut children_of: Vec<Vec<usize>> = vec![Vec::new(); b_count];
        for (b_idx, &(_, parent_body)) in body_bones.iter().enumerate() {
            if let Some(pb) = parent_body {
                children_of[pb].push(b_idx);
            }
        }

        let mut subtree_size = vec![1usize; b_count];
        for b_idx in (0..b_count).rev() {
            if let Some(pb) = body_bones[b_idx].1 {
                subtree_size[pb] += subtree_size[b_idx];
            }
        }

        let (min_y, max_y) = body_bones.iter().fold(
            (f32::INFINITY, f32::NEG_INFINITY),
            |(lo, hi), &(bone_idx, _)| {
                let y = bind_pos_yup[bone_idx][1];
                (lo.min(y), hi.max(y))
            },
        );
        let approx_height = (max_y - min_y).clamp(0.5, 4.0);

        let mut bodies: Vec<RigidBodyDef> = Vec::with_capacity(b_count);
        let mut segment_dirs: Vec<[f32; 3]> = Vec::with_capacity(b_count);

        for b_idx in 0..b_count {
            let (bone_idx, parent_body) = body_bones[b_idx];
            let children = &children_of[b_idx];
            let child_count = children.len();
            let is_root = b_idx == 0 || parent_body.is_none();
            let name = &bone_names[bone_idx];

            let primary_child = if !children.is_empty() {
                Some(
                    *children
                        .iter()
                        .max_by(|&&a, &&b| {
                            let a_trunk = is_trunk_bone_name(&bone_names[body_bones[a].0]) as usize;
                            let b_trunk = is_trunk_bone_name(&bone_names[body_bones[b].0]) as usize;
                            a_trunk
                                .cmp(&b_trunk)
                                .then_with(|| subtree_size[a].cmp(&subtree_size[b]))
                                .then_with(|| {
                                    let la = vec3_len(vec3_sub(
                                        bind_pos_yup[body_bones[a].0],
                                        bind_pos_yup[bone_idx],
                                    ));
                                    let lb = vec3_len(vec3_sub(
                                        bind_pos_yup[body_bones[b].0],
                                        bind_pos_yup[bone_idx],
                                    ));
                                    la.total_cmp(&lb)
                                })
                        })
                        .unwrap(),
                )
            } else {
                None
            };

            let p_start = bind_pos_yup[bone_idx];
            let p_end = if let Some(pc) = primary_child {
                bind_pos_yup[body_bones[pc].0]
            } else {
                let mut best_rc: Option<([f32; 3], f32)> = None;
                for rc in &rigid_children {
                    if sim_ancestor[rc.bone_index] == Some(b_idx)
                        && !is_origin_helper_bone(&bone_names[rc.bone_index])
                    {
                        let d = vec3_len(vec3_sub(bind_pos_yup[rc.bone_index], p_start));
                        if d > 0.02 && best_rc.is_none_or(|(_, bd)| d > bd) {
                            best_rc = Some((bind_pos_yup[rc.bone_index], d));
                        }
                    }
                }
                if let Some((rc_pos, rc_dist)) = best_rc {
                    let dir = vec3_scale(vec3_sub(rc_pos, p_start), 1.0 / rc_dist);
                    let clamped_len = rc_dist.clamp(0.06, 0.22);
                    vec3_add(p_start, vec3_scale(dir, clamped_len))
                } else if let Some(pb) = parent_body {
                    let p_parent = bind_pos_yup[body_bones[pb].0];
                    let incoming = vec3_sub(p_start, p_parent);
                    let in_len = vec3_len(incoming);
                    let dir = if in_len > 1e-4 {
                        vec3_scale(incoming, 1.0 / in_len)
                    } else {
                        [0.0, 1.0, 0.0]
                    };
                    let extent = if is_head_bone_name(name) {
                        (approx_height * 0.14).clamp(0.10, 0.24)
                    } else {
                        (in_len * 0.45).clamp(0.06, 0.16)
                    };
                    vec3_add(p_start, vec3_scale(dir, extent))
                } else {
                    vec3_add(p_start, [0.0, 0.15, 0.0])
                }
            };

            let seg = vec3_sub(p_end, p_start);
            let seg_len = vec3_len(seg);
            let axis_y = if seg_len > 1e-5 {
                vec3_scale(seg, 1.0 / seg_len)
            } else {
                [0.0, 1.0, 0.0]
            };
            segment_dirs.push(axis_y);

            let bind_center_yup = vec3_scale(vec3_add(p_start, p_end), 0.5);
            let half_length = (0.5 * seg_len).max(0.015);
            let bind_rot_body = build_capsule_bind_rot(axis_y, bind_rot_yup[bone_idx]);
            let inv_body_rot = quat_conj(bind_rot_body);
            let body_to_bone_pos =
                quat_rotate_vec3(inv_body_rot, vec3_sub(p_start, bind_center_yup));
            let body_to_bone_rot = quat_normalize(quat_mul(inv_body_rot, bind_rot_yup[bone_idx]));

            let mass = if is_root {
                2.5
            } else if is_secondary_appendage_name(name) {
                0.25
            } else if is_trunk_bone_name(name) || child_count >= 2 {
                if is_head_bone_name(name) {
                    0.9
                } else if is_neck_bone_name(name) {
                    1.2
                } else {
                    1.5
                }
            } else if is_clavicle_bone_name(name) || is_calf_or_forearm_name(name) {
                0.8
            } else if child_count == 1 {
                1.0
            } else if is_head_bone_name(name) {
                0.9
            } else {
                0.55
            };

            let mut radius = (0.24 * seg_len).clamp(0.045, 0.18);
            if is_root || (is_trunk_bone_name(name) && !is_head_bone_name(name)) || child_count >= 2
            {
                radius = radius.max(0.11);
            } else if is_head_bone_name(name) {
                radius = radius.max(0.09);
            }

            let inv_inertia_local = capsule_inv_inertia_local(mass, half_length, radius);

            bodies.push(RigidBodyDef {
                bone_index: bone_idx,
                parent_body,
                primary_child,
                bind_center_yup,
                bind_rot_yup: bind_rot_body,
                body_to_bone_pos,
                body_to_bone_rot,
                mass,
                inv_mass: 1.0 / mass,
                inv_inertia_local,
                half_length,
                radius,
            });
        }

        let spine_joint_count = bodies
            .iter()
            .enumerate()
            .filter(|&(b_idx, b)| {
                b.parent_body.is_some()
                    && is_spine_segment_name(&bone_names[b.bone_index])
                    && !is_head_bone_name(&bone_names[b.bone_index])
                    && (!is_neck_bone_name(&bone_names[b.bone_index])
                        || children_of[b_idx].len() >= 2)
            })
            .count();

        let has_named_hinges = bodies.iter().any(|b| {
            let n = &bone_names[b.bone_index];
            is_knee_bone_name(n) || is_elbow_bone_name(n)
        });

        let mut joints = Vec::with_capacity(b_count.saturating_sub(1));
        for b_idx in 0..b_count {
            let parent_idx = if let Some(pb) = bodies[b_idx].parent_body {
                pb
            } else if b_idx > 0 {
                0
            } else {
                continue;
            };

            let child_bone = bodies[b_idx].bone_index;
            let anchor_world = bind_pos_yup[child_bone];
            let body_a = &bodies[parent_idx];
            let body_b = &bodies[b_idx];
            let anchor_a_local = quat_rotate_vec3(
                quat_conj(body_a.bind_rot_yup),
                vec3_sub(anchor_world, body_a.bind_center_yup),
            );
            let anchor_b_local = quat_rotate_vec3(
                quat_conj(body_b.bind_rot_yup),
                vec3_sub(anchor_world, body_b.bind_center_yup),
            );

            let (kind, angular_damping) = classify_joint(
                parent_idx,
                b_idx,
                &bodies,
                &bone_names,
                &children_of,
                &segment_dirs,
                spine_joint_count,
                has_named_hinges,
            );

            joints.push(JointDef {
                parent: parent_idx,
                child: b_idx,
                anchor_a_local,
                anchor_b_local,
                kind,
                angular_damping,
            });
        }

        let mut core_candidates: Vec<(usize, u8, f32)> = (0..b_count)
            .map(|b_idx| {
                let name = &bone_names[bodies[b_idx].bone_index];
                let priority = if b_idx == 0 {
                    3
                } else if is_trunk_bone_name(name) || children_of[b_idx].len() >= 2 {
                    2
                } else {
                    1
                };
                (b_idx, priority, bodies[b_idx].mass)
            })
            .collect();
        core_candidates.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| b.2.total_cmp(&a.2))
                .then_with(|| a.0.cmp(&b.0))
        });
        let core_bodies: Vec<usize> = core_candidates
            .into_iter()
            .take(MAX_CORE_SPHERES)
            .map(|(idx, _, _)| idx)
            .collect();

        Some(Self {
            bone_count,
            part_scale,
            approx_height,
            bone_names,
            bone_roles,
            bind_pos_yup,
            bind_rot_yup,
            bodies,
            joints,
            rigid_children,
            attachments,
            core_bodies,
        })
    }
}

pub(super) fn build_capsule_bind_rot(axis_y: [f32; 3], hint_rot: [f32; 4]) -> [f32; 4] {
    let hint_x = quat_rotate_vec3(hint_rot, [1.0, 0.0, 0.0]);
    let proj_x = vec3_sub(hint_x, vec3_scale(axis_y, vec3_dot(hint_x, axis_y)));
    let axis_x = if vec3_len_sq(proj_x) > 1e-4 {
        vec3_normalize(proj_x)
    } else {
        any_orthogonal_unit(axis_y)
    };
    let axis_z = vec3_normalize(vec3_cross(axis_x, axis_y));
    let axis_x = vec3_normalize(vec3_cross(axis_y, axis_z));
    quat_from_mat3(axis_x, axis_y, axis_z)
}

pub(super) fn capsule_inv_inertia_local(mass: f32, half_length: f32, radius: f32) -> [f32; 3] {
    let l = 2.0 * half_length;
    let r = radius.max(0.02);
    let m_c = mass * (l / (l + (4.0 / 3.0) * r));
    let m_s = mass - m_c;
    let i_xz_raw =
        m_c * (l * l / 12.0 + r * r * 0.25) + m_s * (0.4 * r * r + 0.25 * l * l + 0.375 * l * r);
    let i_y_raw = 0.5 * m_c * r * r + 0.4 * m_s * r * r;
    // Floor axial and transverse inertia so narrow limbs never spin-explode under tangential contact impulses.
    let i_min = 0.015 * mass * (r * r).max(0.01);
    let i_xz = i_xz_raw.max(i_min);
    let i_y = i_y_raw.max(i_min).max(0.35 * i_xz);
    [1.0 / i_xz, 1.0 / i_y, 1.0 / i_xz]
}

#[allow(clippy::too_many_arguments)]
pub(super) fn classify_joint(
    parent_idx: usize,
    child_idx: usize,
    bodies: &[RigidBodyDef],
    bone_names: &[String],
    children_of: &[Vec<usize>],
    segment_dirs: &[[f32; 3]],
    spine_joint_count: usize,
    has_named_hinges: bool,
) -> (JointKind, f32) {
    let body_a = &bodies[parent_idx];
    let body_b = &bodies[child_idx];
    let child_name = &bone_names[body_b.bone_index];
    let parent_name = &bone_names[body_a.bone_index];

    let is_knee = is_knee_bone_name(child_name);
    let is_elbow = is_elbow_bone_name(child_name);

    let v_a = segment_dirs[parent_idx];
    let v_b = segment_dirs[child_idx];
    let cross_ab = vec3_cross(v_a, v_b);
    let sin_bend = vec3_len(cross_ab);
    let bind_angle = vec3_dot(v_a, v_b).clamp(-1.0, 1.0).acos();

    let is_unbranched_limb_mid = !has_named_hinges
        && !is_knee
        && !is_elbow
        && body_a.parent_body.is_some()
        && children_of[parent_idx].len() == 1
        && children_of[child_idx].len() <= 1
        && !is_trunk_bone_name(parent_name)
        && !is_trunk_bone_name(child_name)
        && !is_clavicle_bone_name(parent_name)
        && !is_clavicle_bone_name(child_name)
        && !is_hand_or_foot_name(child_name)
        && !is_tail_or_hair_name(child_name)
        && !is_tail_or_hair_name(parent_name)
        && sin_bend > 0.08
        && bind_angle < 135.0f32.to_radians();

    if is_knee || is_elbow || is_unbranched_limb_mid {
        let fallback_axis = if is_knee {
            let f = vec3_cross(v_a, [0.0, 0.0, -1.0]);
            if vec3_len_sq(f) > 1e-4 {
                vec3_normalize(f)
            } else {
                [1.0, 0.0, 0.0]
            }
        } else if is_elbow {
            let f = vec3_cross(v_a, [0.0, 0.0, 1.0]);
            if vec3_len_sq(f) > 1e-4 {
                vec3_normalize(f)
            } else {
                [-1.0, 0.0, 0.0]
            }
        } else {
            vec3_scale(cross_ab, 1.0 / sin_bend.max(1e-5))
        };

        let hinge_world = if sin_bend > 0.05 {
            let raw = vec3_scale(cross_ab, 1.0 / sin_bend);
            if (is_knee || is_elbow) && vec3_dot(raw, fallback_axis) <= 0.0 {
                fallback_axis
            } else {
                raw
            }
        } else {
            fallback_axis
        };

        let ref_a_w = project_perp_unit(v_a, hinge_world);
        let ref_b_w = project_perp_unit(v_b, hinge_world);
        let inv_a = quat_conj(body_a.bind_rot_yup);
        let inv_b = quat_conj(body_b.bind_rot_yup);
        let axis_a_local = vec3_normalize(quat_rotate_vec3(inv_a, hinge_world));
        let axis_b_local = vec3_normalize(quat_rotate_vec3(inv_b, hinge_world));
        let ref_a_local = vec3_normalize(quat_rotate_vec3(inv_a, ref_a_w));
        let ref_b_local = vec3_normalize(quat_rotate_vec3(inv_b, ref_b_w));

        let (min_angle, max_angle) = if is_knee {
            (-5.0f32.to_radians(), 115.0f32.to_radians())
        } else if is_elbow {
            (-5.0f32.to_radians(), 120.0f32.to_radians())
        } else {
            (-5.0f32.to_radians(), 110.0f32.to_radians())
        };

        let damping = if is_knee || is_elbow { 16.0 } else { 24.0 };
        return (
            JointKind::Hinge {
                axis_a_local,
                axis_b_local,
                ref_a_local,
                ref_b_local,
                min_angle,
                max_angle,
            },
            damping,
        );
    }

    let q_rest = quat_normalize(quat_mul(
        quat_conj(body_a.bind_rot_yup),
        body_b.bind_rot_yup,
    ));

    let (max_swing_deg, max_twist_deg, damping): (f32, f32, f32) = if is_head_bone_name(child_name)
    {
        (32.0, 28.0, 18.0)
    } else if is_neck_bone_name(child_name) {
        if children_of[child_idx].len() >= 2 {
            if spine_joint_count >= 3 {
                (14.0, 10.0, 26.0)
            } else {
                (20.0, 15.0, 26.0)
            }
        } else {
            (32.0, 28.0, 18.0)
        }
    } else if is_spine_segment_name(child_name) {
        if spine_joint_count >= 3 {
            (14.0, 10.0, 26.0)
        } else {
            (20.0, 15.0, 26.0)
        }
    } else if is_clavicle_bone_name(child_name) {
        (12.0, 10.0, 24.0)
    } else if is_hip_bone_name(child_name) {
        (55.0, 20.0, 18.0)
    } else if is_shoulder_bone_name(child_name) {
        (70.0, 30.0, 14.0)
    } else if is_hand_or_foot_name(child_name) {
        (28.0, 15.0, 20.0)
    } else if is_secondary_appendage_name(child_name) {
        (28.0, 15.0, 26.0)
    } else {
        (45.0, 22.0, 24.0)
    };

    (
        JointKind::SwingTwist {
            q_rest,
            max_swing: max_swing_deg.to_radians(),
            max_twist: max_twist_deg.to_radians(),
        },
        damping,
    )
}

pub(super) fn is_trunk_bone_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("spine")
        || lower.contains("chest")
        || lower.contains("neck")
        || lower.contains("head")
        || lower.contains("torso")
        || lower.contains("pelvis")
}

pub(super) fn is_spine_segment_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("spine")
        || lower.contains("chest")
        || lower.contains("torso")
        || lower.contains("pelvis")
        || lower.contains("waist")
}

pub(super) fn is_neck_bone_name(name: &str) -> bool {
    name.to_ascii_lowercase().contains("neck")
}

pub(super) fn is_head_bone_name(name: &str) -> bool {
    name.to_ascii_lowercase().contains("head")
}

pub(super) fn is_clavicle_bone_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("clavicle") || lower.contains("collar")
}

pub(super) fn is_hip_bone_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("thigh") || lower.contains("hip")
}

pub(super) fn is_shoulder_bone_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (lower.contains("upperarm") || lower.contains("shoulder") || lower.contains("arm"))
        && !lower.contains("forearm")
}

pub(super) fn is_knee_bone_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("calf") || lower.contains("knee") || lower.contains("shin")
}

pub(super) fn is_elbow_bone_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("forearm") || lower.contains("elbow")
}

pub(super) fn is_calf_or_forearm_name(name: &str) -> bool {
    is_knee_bone_name(name) || is_elbow_bone_name(name)
}

pub(super) fn is_hand_or_foot_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("hand")
        || lower.contains("wrist")
        || lower.contains("foot")
        || lower.contains("ankle")
}

pub(super) fn is_tail_or_hair_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("tail") || lower.contains("ponytail") || lower.contains("hair")
}

pub(super) fn is_secondary_appendage_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    is_tail_or_hair_name(&lower)
        || lower.starts_with("bone")
        || lower.contains("cloak")
        || lower.contains("cape")
        || lower.contains("cloth")
        || lower.contains("tummy")
}

pub(super) fn is_distal_digit_bone(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("finger")
        || lower.contains("thumb")
        || lower.contains("toe")
        || lower.contains("nub")
}

pub(super) fn is_origin_helper_bone(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("tag_origin")
}
