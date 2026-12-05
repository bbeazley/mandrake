use super::*;

#[derive(Clone, Copy, Debug)]
pub(super) struct ModelTransform {
    pub(super) translation: [f32; 3],
    pub(super) rotation: [f32; 4],
    pub(super) scale: f32,
}

impl ModelTransform {
    pub(super) fn from_matrix(m: Mat4Cols) -> Self {
        let translation = [m[3][0], m[3][1], m[3][2]];
        let raw_c0 = [m[0][0], m[0][1], m[0][2]];
        let raw_c1 = [m[1][0], m[1][1], m[1][2]];
        let raw_c2 = [m[2][0], m[2][1], m[2][2]];
        let scale_raw = vec3_len(raw_c0);
        let scale = if scale_raw.is_finite() && scale_raw > 1e-6 {
            scale_raw
        } else {
            1.0
        };
        let (c0, c1, c2) = orthonormalize_basis(raw_c0, raw_c1, raw_c2);
        let rotation = quat_from_mat3(c0, c1, c2);
        Self {
            translation,
            rotation,
            scale,
        }
    }

    pub(super) fn local_to_world_pos(&self, p: [f32; 3]) -> [f32; 3] {
        vec3_add(
            self.translation,
            vec3_scale(quat_rotate_vec3(self.rotation, p), self.scale),
        )
    }

    pub(super) fn world_to_local_pos(&self, p: [f32; 3]) -> [f32; 3] {
        vec3_scale(
            quat_rotate_vec3(quat_conj(self.rotation), vec3_sub(p, self.translation)),
            1.0 / self.scale,
        )
    }

    pub(super) fn local_to_world_rot(&self, q: [f32; 4]) -> [f32; 4] {
        quat_normalize(quat_mul(self.rotation, q))
    }

    pub(super) fn world_to_local_rot(&self, q: [f32; 4]) -> [f32; 4] {
        quat_normalize(quat_mul(quat_conj(self.rotation), q))
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct BodyContact {
    pub(super) body_idx: usize,
    pub(super) r_c: [f32; 3],
    pub(super) normal: [f32; 3],
    pub(super) lambda_n: f32,
    pub(super) mu: f32,
    pub(super) restitution: f32,
}

#[derive(Clone, Debug)]
pub struct RagdollInstance {
    pub(super) model_transform: ModelTransform,
    pub(super) anchor_xz: [f32; 2],
    pub(super) x: Vec<[f32; 3]>,
    pub(super) x_prev: Vec<[f32; 3]>,
    pub(super) x_frame_start: Vec<[f32; 3]>,
    pub(super) q: Vec<[f32; 4]>,
    pub(super) q_prev: Vec<[f32; 4]>,
    pub(super) q_frame_start: Vec<[f32; 4]>,
    pub(super) v: Vec<[f32; 3]>,
    pub(super) v_pre: Vec<[f32; 3]>,
    pub(super) omega: Vec<[f32; 3]>,
    pub(super) omega_pre: Vec<[f32; 3]>,
    pub(super) inv_mass: Vec<f32>,
    pub(super) inv_inertia_local: Vec<[f32; 3]>,
    pub(super) half_length: Vec<f32>,
    pub(super) radius: Vec<f32>,
    pub(super) body_had_contact: Vec<bool>,
    pub(super) body_contact_n: Vec<[f32; 3]>,
    pub(super) body_contact_mu: Vec<f32>,
    pub(super) active_contacts: Vec<BodyContact>,
    pub(super) anim_pos_scratch: Vec<[f32; 3]>,
    pub(super) anim_rot_scratch: Vec<[f32; 4]>,
    pub(super) world_bone_pos_scratch: Vec<[f32; 3]>,
    pub(super) world_bone_rot_scratch: Vec<[f32; 4]>,
    pub(super) cached_bones_zup: Vec<Mat4Cols>,
    pub(super) active_scale: f32,
    pub(super) elapsed: f32,
    pub(super) active_time: f32,
    pub(super) quiet_time: f32,
    pub(super) accumulator: f32,
    pub(super) sleeping: bool,
    pub(super) body_submerged: Vec<bool>,
    pub(super) submerged_initialized: bool,
    pub(super) splash_cooldown: f32,
    pub(super) pending_water_entries: Vec<WaterEntryEvent>,
}

impl RagdollInstance {
    pub fn spawn(
        rig: &RagdollRig,
        bones_zup: &[Mat4Cols],
        model_matrix: Mat4Cols,
        impulse: &DeathImpulseParams,
    ) -> Self {
        let model_transform = ModelTransform::from_matrix(model_matrix);
        let scale = model_transform.scale;
        let inv_scale_sq = 1.0 / (scale * scale).max(1e-4);
        let b_count = rig.bodies.len();

        let mut x = Vec::with_capacity(b_count);
        let mut q = Vec::with_capacity(b_count);
        let mut inv_mass = Vec::with_capacity(b_count);
        let mut inv_inertia_local = Vec::with_capacity(b_count);
        let mut half_length = Vec::with_capacity(b_count);
        let mut radius = Vec::with_capacity(b_count);

        for b_def in &rig.bodies {
            let (local_bone_pos, local_bone_rot) =
                if let Some(&bone_m) = bones_zup.get(b_def.bone_index) {
                    bone_zup_to_yup(bone_m, rig.part_scale)
                } else {
                    (
                        rig.bind_pos_yup[b_def.bone_index],
                        rig.bind_rot_yup[b_def.bone_index],
                    )
                };
            let bone_pos_w = model_transform.local_to_world_pos(local_bone_pos);
            let bone_rot_w = model_transform.local_to_world_rot(local_bone_rot);
            let q_body = quat_normalize(quat_mul(bone_rot_w, quat_conj(b_def.body_to_bone_rot)));
            let x_body = vec3_sub(
                bone_pos_w,
                quat_rotate_vec3(q_body, vec3_scale(b_def.body_to_bone_pos, scale)),
            );

            x.push(x_body);
            q.push(q_body);
            inv_mass.push(b_def.inv_mass);
            inv_inertia_local.push([
                b_def.inv_inertia_local[0] * inv_scale_sq,
                b_def.inv_inertia_local[1] * inv_scale_sq,
                b_def.inv_inertia_local[2] * inv_scale_sq,
            ]);
            half_length.push(b_def.half_length * scale);
            radius.push(b_def.radius * scale);
        }

        let mut v = vec![[0.0f32; 3]; b_count];
        let mut omega = vec![[0.0f32; 3]; b_count];
        apply_death_impulse(&mut v, &mut omega, &x, rig, impulse);

        let anchor_xz = [
            model_transform.translation[0],
            model_transform.translation[2],
        ];
        let mut world_bone_pos_scratch = vec![[0.0f32; 3]; rig.bone_count];
        let mut world_bone_rot_scratch = vec![QUAT_IDENTITY; rig.bone_count];
        for b in 0..rig.bone_count {
            let (lp, lr) = if let Some(&bone_m) = bones_zup.get(b) {
                bone_zup_to_yup(bone_m, rig.part_scale)
            } else {
                (rig.bind_pos_yup[b], rig.bind_rot_yup[b])
            };
            world_bone_pos_scratch[b] = model_transform.local_to_world_pos(lp);
            world_bone_rot_scratch[b] = model_transform.local_to_world_rot(lr);
        }

        let mut inst = Self {
            model_transform,
            anchor_xz,
            x_prev: x.clone(),
            x_frame_start: x.clone(),
            x,
            q_prev: q.clone(),
            q_frame_start: q.clone(),
            q,
            v_pre: v.clone(),
            v,
            omega_pre: omega.clone(),
            omega,
            inv_mass,
            inv_inertia_local,
            half_length,
            radius,
            body_had_contact: vec![false; b_count],
            body_contact_n: vec![[0.0, 1.0, 0.0]; b_count],
            body_contact_mu: vec![0.85; b_count],
            active_contacts: Vec::with_capacity(b_count * 3),
            anim_pos_scratch: vec![[0.0; 3]; b_count],
            anim_rot_scratch: vec![QUAT_IDENTITY; b_count],
            world_bone_pos_scratch,
            world_bone_rot_scratch,
            cached_bones_zup: vec![MAT4_IDENTITY; rig.bone_count],
            active_scale: if impulse.is_explode { 0.20 } else { 1.0 },
            elapsed: 0.0,
            active_time: 0.0,
            quiet_time: 0.0,
            accumulator: 0.0,
            sleeping: false,
            body_submerged: vec![false; b_count],
            submerged_initialized: false,
            splash_cooldown: 0.0,
            pending_water_entries: Vec::new(),
        };
        inst.bake_bones_zup(rig);
        inst
    }

    pub fn is_sleeping(&self) -> bool {
        self.sleeping
    }

    pub fn elapsed(&self) -> f32 {
        self.elapsed
    }

    pub fn cached_bones_zup(&self) -> &[Mat4Cols] {
        &self.cached_bones_zup
    }

    pub fn body_positions(&self) -> &[[f32; 3]] {
        &self.x
    }

    pub fn body_orientations(&self) -> &[[f32; 4]] {
        &self.q
    }

    pub fn body_velocities(&self) -> &[[f32; 3]] {
        &self.v
    }

    pub fn body_angular_velocities(&self) -> &[[f32; 3]] {
        &self.omega
    }

    pub fn add_body_velocity(&mut self, body_idx: usize, dv: [f32; 3], domega: [f32; 3]) {
        if let (Some(v), Some(w)) = (self.v.get_mut(body_idx), self.omega.get_mut(body_idx)) {
            *v = clamp_velocity(vec3_add(*v, dv));
            *w = clamp_body_omega(vec3_add(*w, domega));
        }
    }

    pub fn root_pos_world(&self) -> [f32; 3] {
        self.x
            .first()
            .copied()
            .unwrap_or(self.model_transform.translation)
    }

    pub fn anchor_xz(&self) -> [f32; 2] {
        self.anchor_xz
    }

    pub fn drain_water_entries(&mut self) -> Vec<WaterEntryEvent> {
        std::mem::take(&mut self.pending_water_entries)
    }

    pub fn aabb_2d(&self) -> Aabb2d {
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_z = f32::INFINITY;
        let mut max_z = f32::NEG_INFINITY;
        for i in 0..self.x.len() {
            let p = self.x[i];
            let r = self.radius[i];
            let hl = self.half_length[i];
            let axis = quat_rotate_vec3(self.q[i], [0.0, hl, 0.0]);
            let ex = axis[0].abs() + r;
            let ez = axis[2].abs() + r;
            min_x = min_x.min(p[0] - ex);
            max_x = max_x.max(p[0] + ex);
            min_z = min_z.min(p[2] - ez);
            max_z = max_z.max(p[2] + ez);
        }
        if !min_x.is_finite() {
            return Aabb2d {
                min_x: self.anchor_xz[0],
                max_x: self.anchor_xz[0],
                min_z: self.anchor_xz[1],
                max_z: self.anchor_xz[1],
            };
        }
        Aabb2d {
            min_x,
            max_x,
            min_z,
            max_z,
        }
    }

    pub fn core_spheres(&self, rig: &RagdollRig) -> Vec<CorpseSphere> {
        let scale = self.model_transform.scale;
        rig.core_bodies
            .iter()
            .filter_map(|&b_idx| {
                let center = *self.x.get(b_idx)?;
                let base_r = *self.radius.get(b_idx)?;
                let radius = (base_r * 1.45).max(0.18 * scale).min(0.26 * scale);
                Some(CorpseSphere { center, radius })
            })
            .collect()
    }

    pub fn bone_world_transform(
        &self,
        rig: &RagdollRig,
        bone_index: usize,
    ) -> Option<([f32; 3], [f32; 4])> {
        if bone_index >= rig.bone_count {
            return None;
        }
        Some((
            self.world_bone_pos_scratch[bone_index],
            self.world_bone_rot_scratch[bone_index],
        ))
    }

    pub fn bone_velocity_world(&self, rig: &RagdollRig, bone_index: usize) -> [f32; 3] {
        let Some(&role) = rig.bone_roles.get(bone_index) else {
            return [0.0; 3];
        };
        let point = self
            .world_bone_pos_scratch
            .get(bone_index)
            .copied()
            .unwrap_or([0.0; 3]);
        match role {
            BoneRole::Body(b_idx) => self.point_velocity_world(b_idx, point),
            BoneRole::RigidChild(rc_idx) => self
                .owning_body_index(rig, rig.rigid_children[rc_idx].parent_bone)
                .map_or([0.0; 3], |b_idx| self.point_velocity_world(b_idx, point)),
            BoneRole::Attachment(att_idx) => rig.attachments[att_idx]
                .parent_bone
                .and_then(|pb| self.owning_body_index(rig, pb))
                .map_or([0.0; 3], |b_idx| self.point_velocity_world(b_idx, point)),
        }
    }

    pub(super) fn owning_body_index(
        &self,
        rig: &RagdollRig,
        mut bone_index: usize,
    ) -> Option<usize> {
        for _ in 0..rig.bone_count {
            match *rig.bone_roles.get(bone_index)? {
                BoneRole::Body(b_idx) => return Some(b_idx),
                BoneRole::RigidChild(rc_idx) => bone_index = rig.rigid_children[rc_idx].parent_bone,
                BoneRole::Attachment(att_idx) => {
                    bone_index = rig.attachments[att_idx].parent_bone?
                }
            }
        }
        None
    }

    pub(super) fn point_velocity_world(&self, body_idx: usize, point_world: [f32; 3]) -> [f32; 3] {
        let Some(&v) = self.v.get(body_idx) else {
            return [0.0; 3];
        };
        let omega = self.omega[body_idx];
        let r = vec3_sub(point_world, self.x[body_idx]);
        vec3_add(v, vec3_cross(omega, r))
    }

    pub fn wake(
        &mut self,
        corpse_grid: &mut SleepingCorpseGrid,
        corpse_id: CorpseId,
    ) -> Vec<CorpseId> {
        self.sleeping = false;
        self.quiet_time = 0.0;
        self.active_time = 0.0;
        self.accumulator = 0.0;
        corpse_grid.remove(corpse_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_blast_impulse(
        &mut self,
        origin_world: [f32; 3],
        max_radius: f32,
        strength: f32,
        seed_tick: u32,
        object_index: u32,
        corpse_grid: &mut SleepingCorpseGrid,
        corpse_id: CorpseId,
    ) -> Option<Vec<CorpseId>> {
        if max_radius <= 1e-4 || strength <= 0.0 || !max_radius.is_finite() || !strength.is_finite()
        {
            return None;
        }
        let root = self.root_pos_world();
        let root_dist = vec3_len(vec3_sub(root, origin_world));
        if root_dist >= max_radius {
            return None;
        }
        let woken_neighbors = self.wake(corpse_grid, corpse_id);
        let base_mag = strength.clamp(0.0, MAX_BODY_SPEED * 0.5);
        let com = compute_weighted_com(&self.x, &self.inv_mass);
        let radial_com = vec3_sub(com, origin_world);
        let horiz = vec3_normalize([radial_com[0], 0.0, radial_com[2]]);
        let horiz_dir = if vec3_len_sq(horiz) > 1e-5 {
            horiz
        } else {
            [1.0, 0.0, 0.0]
        };
        let com_falloff = (1.0 - root_dist / max_radius).clamp(0.0, 1.0);
        let tumble_axis = vec3_cross(horiz_dir, [0.0, 1.0, 0.0]);
        let tumble_speed = (base_mag * com_falloff * 0.65).clamp(1.5, 9.0);
        let yaw_spin = jitter_signed(object_index, seed_tick, 0x62a1) * tumble_speed * 0.55;
        let roll_spin = jitter_signed(object_index, seed_tick, 0x73b2) * tumble_speed * 0.35;
        let blast_omega = [
            tumble_axis[0] * tumble_speed + horiz_dir[0] * roll_spin,
            yaw_spin,
            tumble_axis[2] * tumble_speed + horiz_dir[2] * roll_spin,
        ];

        for i in 0..self.x.len() {
            let pos = self.x[i];
            let delta = vec3_sub(pos, origin_world);
            let dist = vec3_len(delta);
            let falloff = (1.0 - dist / max_radius).clamp(0.0, 1.0);
            if falloff <= 0.0 {
                continue;
            }
            let dir = if dist > 1e-4 {
                let raw = vec3_scale(delta, 1.0 / dist);
                vec3_normalize([raw[0], raw[1].max(0.0), raw[2]])
            } else {
                [0.0, 1.0, 0.0]
            };
            let jitter = 1.0 + jitter_signed(object_index, seed_tick, i as u32) * 0.08;
            let mag = base_mag * falloff * jitter;
            let lift = 0.48 * mag;
            let rot_vel = vec3_cross(blast_omega, vec3_sub(pos, com));
            self.v[i] = clamp_velocity([
                self.v[i][0] + dir[0] * mag + rot_vel[0] * 0.5,
                self.v[i][1] + dir[1] * mag + lift + rot_vel[1] * 0.5,
                self.v[i][2] + dir[2] * mag + rot_vel[2] * 0.5,
            ]);
            self.omega[i] = clamp_body_omega(vec3_add(self.omega[i], blast_omega));
        }
        Some(woken_neighbors)
    }

    pub fn bake_bones_zup(&mut self, rig: &RagdollRig) {
        let scale = self.model_transform.scale;
        self.world_bone_pos_scratch.resize(rig.bone_count, [0.0; 3]);
        self.world_bone_rot_scratch
            .resize(rig.bone_count, QUAT_IDENTITY);
        self.cached_bones_zup.resize(rig.bone_count, MAT4_IDENTITY);

        for (b, &role) in rig.bone_roles.iter().enumerate() {
            match role {
                BoneRole::Body(b_idx) => {
                    let b_def = &rig.bodies[b_idx];
                    let q_body = self.q[b_idx];
                    self.world_bone_pos_scratch[b] = vec3_add(
                        self.x[b_idx],
                        quat_rotate_vec3(q_body, vec3_scale(b_def.body_to_bone_pos, scale)),
                    );
                    self.world_bone_rot_scratch[b] =
                        quat_normalize(quat_mul(q_body, b_def.body_to_bone_rot));
                }
                BoneRole::RigidChild(rc_idx) => {
                    let rc = rig.rigid_children[rc_idx];
                    let p_pos = self.world_bone_pos_scratch[rc.parent_bone];
                    let p_rot = self.world_bone_rot_scratch[rc.parent_bone];
                    self.world_bone_pos_scratch[b] = vec3_add(
                        p_pos,
                        quat_rotate_vec3(p_rot, vec3_scale(rc.local_offset_yup, scale)),
                    );
                    self.world_bone_rot_scratch[b] =
                        quat_normalize(quat_mul(p_rot, rc.local_rot_yup));
                }
                BoneRole::Attachment(att_idx) => {
                    let att = &rig.attachments[att_idx];
                    if let Some(pb) = att.parent_bone {
                        let p_pos = self.world_bone_pos_scratch[pb];
                        let p_rot = self.world_bone_rot_scratch[pb];
                        self.world_bone_pos_scratch[b] = vec3_add(
                            p_pos,
                            quat_rotate_vec3(p_rot, vec3_scale(att.local_offset_yup, scale)),
                        );
                        self.world_bone_rot_scratch[b] =
                            quat_normalize(quat_mul(p_rot, att.local_rot_yup));
                    }
                }
            }
            let local_pos = self
                .model_transform
                .world_to_local_pos(self.world_bone_pos_scratch[b]);
            let local_rot = self
                .model_transform
                .world_to_local_rot(self.world_bone_rot_scratch[b]);
            self.cached_bones_zup[b] = bone_yup_to_zup(local_pos, local_rot, rig.part_scale);
        }
    }
}
