use super::*;

impl RagdollInstance {
    #[allow(clippy::too_many_arguments)]
    pub fn advance(
        &mut self,
        rig: &RagdollRig,
        terrain: &dyn RagdollTerrainQuery,
        corpse_grid: &mut SleepingCorpseGrid,
        corpse_id: CorpseId,
        anim_target_bones_zup: Option<&[Mat4Cols]>,
        frame_dt: f32,
        config: &RagdollConfig,
    ) -> bool {
        if self.sleeping {
            return false;
        }
        let clamped_dt = if frame_dt.is_finite() {
            frame_dt.clamp(0.0, RAGDOLL_MAX_FRAME_DT)
        } else {
            0.0
        };
        self.accumulator += clamped_dt;
        while self.accumulator >= RAGDOLL_FIXED_DT && !self.sleeping {
            self.accumulator -= RAGDOLL_FIXED_DT;
            self.step_fixed(
                rig,
                terrain,
                corpse_grid,
                corpse_id,
                anim_target_bones_zup,
                config,
            );
        }
        !self.sleeping
    }

    pub fn step_fixed(
        &mut self,
        rig: &RagdollRig,
        terrain: &dyn RagdollTerrainQuery,
        corpse_grid: &mut SleepingCorpseGrid,
        corpse_id: CorpseId,
        anim_target_bones_zup: Option<&[Mat4Cols]>,
        config: &RagdollConfig,
    ) -> bool {
        if self.sleeping {
            return false;
        }
        let has_anim = self.prepare_anim_targets(rig, anim_target_bones_zup, config);
        self.x_frame_start.copy_from_slice(&self.x);
        self.q_frame_start.copy_from_slice(&self.q);
        let h = RAGDOLL_FIXED_DT / (SUBSTEPS as f32);
        for _ in 0..SUBSTEPS {
            self.substep_integrate(terrain, h, config);
            self.substep_solve_constraints(
                rig,
                terrain,
                corpse_grid,
                corpse_id,
                has_anim,
                h,
                config,
            );
            self.substep_update_velocities(rig, h, config);
            self.elapsed += h;
            self.active_time += h;
        }
        self.finish_fixed_step(rig, corpse_grid, corpse_id, config)
    }

    pub(super) fn prepare_anim_targets(
        &mut self,
        rig: &RagdollRig,
        anim_target_bones_zup: Option<&[Mat4Cols]>,
        config: &RagdollConfig,
    ) -> bool {
        let Some(target_bones) = anim_target_bones_zup else {
            return false;
        };
        if self.elapsed >= config.active_blend_duration {
            return false;
        }
        let scale = self.model_transform.scale;
        self.anim_pos_scratch.resize(rig.bodies.len(), [0.0; 3]);
        self.anim_rot_scratch
            .resize(rig.bodies.len(), QUAT_IDENTITY);
        for (b_idx, b_def) in rig.bodies.iter().enumerate() {
            let (local_pos, local_rot) = if let Some(&m) = target_bones.get(b_def.bone_index) {
                bone_zup_to_yup(m, rig.part_scale)
            } else {
                (
                    rig.bind_pos_yup[b_def.bone_index],
                    rig.bind_rot_yup[b_def.bone_index],
                )
            };
            let bone_pos_w = self.model_transform.local_to_world_pos(local_pos);
            let bone_rot_w = self.model_transform.local_to_world_rot(local_rot);
            let q_body = quat_normalize(quat_mul(bone_rot_w, quat_conj(b_def.body_to_bone_rot)));
            let x_body = vec3_sub(
                bone_pos_w,
                quat_rotate_vec3(q_body, vec3_scale(b_def.body_to_bone_pos, scale)),
            );
            self.anim_pos_scratch[b_idx] = x_body;
            self.anim_rot_scratch[b_idx] = q_body;
        }
        true
    }

    pub(super) fn substep_integrate(
        &mut self,
        terrain: &dyn RagdollTerrainQuery,
        h: f32,
        config: &RagdollConfig,
    ) {
        let air_damp = (-config.air_drag * h).exp();
        let ang_air_damp = (-config.angular_air_drag * h).exp();
        let water_damp = (-config.water_drag * h).exp();
        let ang_water_damp = (-config.water_drag * 1.4 * h).exp();
        self.splash_cooldown = (self.splash_cooldown - h).max(0.0);
        let init_pass = !self.submerged_initialized;
        self.submerged_initialized = true;
        let mut best_splash: Option<WaterEntryEvent> = None;

        self.active_contacts.clear();
        self.body_had_contact.fill(false);

        for i in 0..self.x.len() {
            self.x_prev[i] = self.x[i];
            self.q_prev[i] = self.q[i];
            let vy_before = self.v[i][1];
            self.v[i][1] -= config.gravity * h;
            let sample = terrain.sample(self.x[i][0], self.x[i][2]);
            let is_submerged = sample
                .water_y
                .is_some_and(|water_y| water_y > sample.ground_y && self.x[i][1] <= water_y);
            if let Some(water_y) = sample.water_y
                && is_submerged
            {
                if !init_pass && !self.body_submerged[i] && self.splash_cooldown <= 0.0 {
                    let down_speed = (-vy_before).max(-self.v[i][1]);
                    if down_speed >= WATER_SPLASH_MIN_SPEED
                        && best_splash.is_none_or(|b| down_speed > b.downward_speed)
                    {
                        best_splash = Some(WaterEntryEvent {
                            pos_world: [self.x[i][0], water_y, self.x[i][2]],
                            downward_speed: down_speed,
                        });
                    }
                }
                self.v[i][1] += config.water_buoyancy * h;
                self.v[i] = vec3_scale(self.v[i], water_damp);
                self.omega[i] = vec3_scale(self.omega[i], ang_water_damp);
            }
            self.body_submerged[i] = is_submerged;
            self.v[i] = clamp_velocity(vec3_scale(self.v[i], air_damp));
            self.omega[i] = clamp_body_omega(vec3_scale(self.omega[i], ang_air_damp));
            self.v_pre[i] = self.v[i];
            self.omega_pre[i] = self.omega[i];
            self.x[i] = vec3_add(self.x[i], vec3_scale(self.v[i], h));
            self.q[i] = integrate_quat(self.q[i], self.omega[i], h);
        }

        if let Some(ev) = best_splash {
            self.pending_water_entries.push(ev);
            self.splash_cooldown = RAGDOLL_SPLASH_COOLDOWN;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn substep_solve_constraints(
        &mut self,
        rig: &RagdollRig,
        terrain: &dyn RagdollTerrainQuery,
        corpse_grid: &SleepingCorpseGrid,
        corpse_id: CorpseId,
        has_anim: bool,
        h: f32,
        config: &RagdollConfig,
    ) {
        let inv_h2 = 1.0 / (h * h);
        let scale = self.model_transform.scale;
        let max_pile_height =
            (rig.approx_height * scale * config.max_pile_height_factor).clamp(2.0, 6.0);

        if has_anim && self.elapsed < config.active_blend_duration {
            let t = (1.0 - self.elapsed / config.active_blend_duration).clamp(0.0, 1.0);
            let s = t * t * self.active_scale;
            if s >= 1e-3 && config.active_blend_stiffness > 0.0 {
                let alpha_pos = (1.0 / (config.active_blend_stiffness * s)) * inv_h2;
                let alpha_rot = (1.0 / (config.active_blend_stiffness * 0.45 * s)) * inv_h2;
                for i in 0..self.x.len() {
                    let delta = vec3_sub(self.anim_pos_scratch[i], self.x[i]);
                    let d = vec3_len(delta);
                    if d > 1e-6 {
                        let dl = d / (self.inv_mass[i] + alpha_pos);
                        self.x[i] =
                            vec3_add(self.x[i], vec3_scale(delta, self.inv_mass[i] * dl / d));
                    }
                    let q_err = quat_mul(self.anim_rot_scratch[i], quat_conj(self.q[i]));
                    let (axis, angle) = quat_to_axis_angle(q_err);
                    if angle > 1e-5 {
                        let w_rot =
                            world_inv_inertia_quad(self.q[i], self.inv_inertia_local[i], axis);
                        if w_rot > 1e-8 {
                            let dl = angle / (w_rot + alpha_rot);
                            let dtheta = apply_world_inv_inertia(
                                self.q[i],
                                self.inv_inertia_local[i],
                                vec3_scale(axis, dl),
                            );
                            self.q[i] = apply_angular_delta(self.q[i], dtheta);
                        }
                    }
                }
            }
        }

        for joint in &rig.joints {
            self.solve_joint_positional(joint, scale);
            self.solve_joint_angular(joint);
            self.solve_joint_positional(joint, scale);
        }

        if !self.x.is_empty() {
            let dx = self.x[0][0] - self.anchor_xz[0];
            let dz = self.x[0][2] - self.anchor_xz[1];
            let d_xz = (dx * dx + dz * dz).sqrt();
            if d_xz > config.tether_free_radius {
                let err = d_xz - config.tether_free_radius;
                let alpha = config.tether_compliance * inv_h2;
                let dl = err / (self.inv_mass[0] + alpha);
                let corr = self.inv_mass[0] * dl / d_xz;
                self.x[0][0] -= corr * dx;
                self.x[0][2] -= corr * dz;

                let dx2 = self.x[0][0] - self.anchor_xz[0];
                let dz2 = self.x[0][2] - self.anchor_xz[1];
                let d2 = (dx2 * dx2 + dz2 * dz2).sqrt();
                if d2 > config.tether_max_radius {
                    let s = config.tether_max_radius / d2;
                    self.x[0][0] = self.anchor_xz[0] + dx2 * s;
                    self.x[0][2] = self.anchor_xz[1] + dz2 * s;
                }
            }
        }

        for i in 0..self.x.len() {
            let hl = self.half_length[i];
            let r_i = self.radius[i];
            let mut local_ys = [0.0f32; 3];
            let sample_count = if hl < 0.02 {
                local_ys[0] = 0.0;
                1
            } else if hl > 0.14 {
                local_ys[0] = -hl;
                local_ys[1] = hl;
                local_ys[2] = 0.0;
                3
            } else {
                local_ys[0] = -hl;
                local_ys[1] = hl;
                2
            };

            // Two mini-passes over capsule sample points prevent endpoint seesaw on flat surfaces.
            let mut corpse_lambda_acc = [0.0f32; 3];
            let mut terrain_lambda_acc = [0.0f32; 3];
            for pass in 0..2 {
                let relax = if pass == 0 && sample_count > 1 {
                    0.5
                } else {
                    1.0
                };
                for (si, &ly) in local_ys[..sample_count].iter().enumerate() {
                    let p_local = [0.0, ly, 0.0];
                    let mut p_world = vec3_add(self.x[i], quat_rotate_vec3(self.q[i], p_local));
                    let mut cached_sample = None;

                    // Resolve sleeping-corpse contacts before terrain so corpses cannot push bodies underground.
                    if !corpse_grid.is_empty() {
                        let sample = terrain.sample(p_world[0], p_world[2]);
                        let max_sphere_y = sample.ground_y + max_pile_height;
                        cached_sample = Some(sample);

                        let mut best_corpse: Option<([f32; 3], f32)> = None;
                        corpse_grid.query_spheres(
                            p_world[0],
                            p_world[2],
                            r_i,
                            Some(corpse_id),
                            |sphere| {
                                if sphere.center[1] > max_sphere_y {
                                    return;
                                }
                                let delta = vec3_sub(p_world, sphere.center);
                                let dist = vec3_len(delta);
                                let min_d = r_i + sphere.radius;
                                let pen = min_d - dist;
                                if pen > 0.0 && best_corpse.is_none_or(|(_, bp)| pen > bp) {
                                    let raw_n = if dist > 1e-5 {
                                        vec3_scale(delta, 1.0 / dist)
                                    } else {
                                        [0.0, 1.0, 0.0]
                                    };
                                    let n =
                                        vec3_normalize([raw_n[0], raw_n[1].max(0.25), raw_n[2]]);
                                    best_corpse = Some((n, pen));
                                }
                            },
                        );

                        if let Some((n, pen)) = best_corpse {
                            let p_contact = vec3_sub(p_world, vec3_scale(n, r_i));
                            let r_c = vec3_sub(p_contact, self.x[i]);
                            let lambda_n =
                                self.apply_single_body_positional(i, r_c, n, pen * relax);
                            corpse_lambda_acc[si] += lambda_n;
                            self.body_had_contact[i] = true;
                            self.body_contact_n[i] = n;
                            self.body_contact_mu[i] = config.corpse_friction;
                            if pass == 1 || sample_count == 1 {
                                self.active_contacts.push(BodyContact {
                                    body_idx: i,
                                    r_c,
                                    normal: n,
                                    lambda_n: corpse_lambda_acc[si],
                                    mu: config.corpse_friction,
                                    restitution: config.corpse_restitution,
                                });
                            }
                            p_world = vec3_add(self.x[i], quat_rotate_vec3(self.q[i], p_local));
                            cached_sample = None;
                        }
                    }

                    let t_sample =
                        cached_sample.unwrap_or_else(|| terrain.sample(p_world[0], p_world[2]));
                    let t_ground_y = t_sample.ground_y;
                    let ground_n = sanitize_up_normal(t_sample.ground_normal);
                    let n_y = ground_n[1].max(0.35);
                    let pen_perp = r_i - (p_world[1] - t_ground_y) * n_y;
                    if pen_perp > 0.0 {
                        let p_contact = vec3_sub(p_world, vec3_scale(ground_n, r_i));
                        let r_c = vec3_sub(p_contact, self.x[i]);
                        let lambda_n =
                            self.apply_single_body_positional(i, r_c, ground_n, pen_perp * relax);
                        terrain_lambda_acc[si] += lambda_n;
                        self.body_had_contact[i] = true;
                        self.body_contact_n[i] = ground_n;
                        self.body_contact_mu[i] = config.terrain_friction;
                        if pass == 1 || sample_count == 1 {
                            self.active_contacts.push(BodyContact {
                                body_idx: i,
                                r_c,
                                normal: ground_n,
                                lambda_n: terrain_lambda_acc[si],
                                mu: config.terrain_friction,
                                restitution: config.terrain_restitution,
                            });
                        }
                        p_world = vec3_add(self.x[i], quat_rotate_vec3(self.q[i], p_local));
                    }

                    if pass == 1 || sample_count == 1 {
                        let min_floor_y = t_ground_y + r_i * 0.5;
                        if p_world[1] < min_floor_y {
                            let lift = min_floor_y - p_world[1];
                            self.x[i][1] += lift;
                            self.body_had_contact[i] = true;
                            self.body_contact_n[i] = ground_n;
                            self.body_contact_mu[i] = config.terrain_friction;
                        }
                    }
                }
                if sample_count == 1 {
                    break;
                }
            }
        }
    }

    pub(super) fn apply_single_body_positional(
        &mut self,
        body_idx: usize,
        r_c: [f32; 3],
        normal: [f32; 3],
        penetration: f32,
    ) -> f32 {
        let r_cross_n = vec3_cross(r_c, normal);
        let w = self.inv_mass[body_idx]
            + world_inv_inertia_quad(
                self.q[body_idx],
                self.inv_inertia_local[body_idx],
                r_cross_n,
            );
        if w <= 1e-8 {
            return 0.0;
        }
        let lambda_n = penetration / w;
        let imp = vec3_scale(normal, lambda_n);
        self.x[body_idx] = vec3_add(self.x[body_idx], vec3_scale(imp, self.inv_mass[body_idx]));
        let dtheta = apply_world_inv_inertia(
            self.q[body_idx],
            self.inv_inertia_local[body_idx],
            vec3_cross(r_c, imp),
        );
        self.q[body_idx] = apply_angular_delta(self.q[body_idx], dtheta);
        lambda_n
    }

    pub(super) fn solve_joint_positional(&mut self, joint: &JointDef, scale: f32) {
        let a = joint.parent;
        let b = joint.child;
        let r_a = quat_rotate_vec3(self.q[a], vec3_scale(joint.anchor_a_local, scale));
        let r_b = quat_rotate_vec3(self.q[b], vec3_scale(joint.anchor_b_local, scale));
        let p_a = vec3_add(self.x[a], r_a);
        let p_b = vec3_add(self.x[b], r_b);
        let delta = vec3_sub(p_b, p_a);
        let dist = vec3_len(delta);
        if dist < 1e-6 {
            return;
        }
        let n = vec3_scale(delta, 1.0 / dist);
        let ra_x_n = vec3_cross(r_a, n);
        let rb_x_n = vec3_cross(r_b, n);
        let w_a =
            self.inv_mass[a] + world_inv_inertia_quad(self.q[a], self.inv_inertia_local[a], ra_x_n);
        let w_b =
            self.inv_mass[b] + world_inv_inertia_quad(self.q[b], self.inv_inertia_local[b], rb_x_n);
        let w_sum = w_a + w_b;
        if w_sum <= 1e-8 {
            return;
        }
        let dl = dist / w_sum;
        let imp = vec3_scale(n, dl);

        self.x[a] = vec3_add(self.x[a], vec3_scale(imp, self.inv_mass[a]));
        let dtheta_a =
            apply_world_inv_inertia(self.q[a], self.inv_inertia_local[a], vec3_cross(r_a, imp));
        self.q[a] = apply_angular_delta(self.q[a], dtheta_a);

        self.x[b] = vec3_sub(self.x[b], vec3_scale(imp, self.inv_mass[b]));
        let dtheta_b =
            apply_world_inv_inertia(self.q[b], self.inv_inertia_local[b], vec3_cross(r_b, imp));
        self.q[b] = apply_angular_delta(self.q[b], vec3_scale(dtheta_b, -1.0));
    }

    pub(super) fn apply_angular_correction(
        &mut self,
        a: usize,
        b: usize,
        axis_n: [f32; 3],
        angle: f32,
    ) {
        if angle <= 1e-6 {
            return;
        }
        let w_a = world_inv_inertia_quad(self.q[a], self.inv_inertia_local[a], axis_n);
        let w_b = world_inv_inertia_quad(self.q[b], self.inv_inertia_local[b], axis_n);
        let w_sum = w_a + w_b;
        if w_sum <= 1e-8 {
            return;
        }
        let dl = angle / w_sum;
        let imp = vec3_scale(axis_n, dl);
        let dtheta_a = apply_world_inv_inertia(self.q[a], self.inv_inertia_local[a], imp);
        let dtheta_b = apply_world_inv_inertia(self.q[b], self.inv_inertia_local[b], imp);
        self.q[a] = apply_angular_delta(self.q[a], dtheta_a);
        self.q[b] = apply_angular_delta(self.q[b], vec3_scale(dtheta_b, -1.0));
    }

    pub(super) fn solve_joint_angular(&mut self, joint: &JointDef) {
        let a = joint.parent;
        let b = joint.child;
        match joint.kind {
            JointKind::Hinge {
                axis_a_local,
                axis_b_local,
                ref_a_local,
                ref_b_local,
                min_angle,
                max_angle,
            } => {
                let a_w = vec3_normalize(quat_rotate_vec3(self.q[a], axis_a_local));
                let b_w = vec3_normalize(quat_rotate_vec3(self.q[b], axis_b_local));
                let dot_ab = vec3_dot(a_w, b_w).clamp(-1.0, 1.0);
                let align_angle = dot_ab.acos();
                if align_angle > 1e-5 {
                    let cross = vec3_cross(a_w, b_w);
                    let n = if vec3_len_sq(cross) > 1e-8 {
                        vec3_normalize(cross)
                    } else {
                        any_orthogonal_unit(a_w)
                    };
                    self.apply_angular_correction(a, b, n, align_angle);
                }

                let a_w = vec3_normalize(quat_rotate_vec3(self.q[a], axis_a_local));
                let b_w = vec3_normalize(quat_rotate_vec3(self.q[b], axis_b_local));
                let shared_axis = {
                    let s = vec3_add(a_w, b_w);
                    if vec3_len_sq(s) > 1e-6 {
                        vec3_normalize(s)
                    } else {
                        a_w
                    }
                };
                let u_a = project_perp_unit(quat_rotate_vec3(self.q[a], ref_a_local), shared_axis);
                let u_b = project_perp_unit(quat_rotate_vec3(self.q[b], ref_b_local), shared_axis);
                let sin_phi = vec3_dot(vec3_cross(u_a, u_b), shared_axis);
                let cos_phi = vec3_dot(u_a, u_b);
                let phi = sin_phi.atan2(cos_phi);

                if phi < min_angle {
                    self.apply_angular_correction(
                        a,
                        b,
                        vec3_scale(shared_axis, -1.0),
                        min_angle - phi,
                    );
                } else if phi > max_angle {
                    self.apply_angular_correction(a, b, shared_axis, phi - max_angle);
                }
            }
            JointKind::SwingTwist {
                q_rest,
                max_swing,
                max_twist,
            } => {
                let rest_axis_in_a = quat_rotate_vec3(q_rest, [0.0, 1.0, 0.0]);
                let a_world = vec3_normalize(quat_rotate_vec3(self.q[a], rest_axis_in_a));
                let b_world = vec3_normalize(quat_rotate_vec3(self.q[b], [0.0, 1.0, 0.0]));
                let swing_angle = vec3_dot(a_world, b_world).clamp(-1.0, 1.0).acos();
                if swing_angle > max_swing {
                    let cross = vec3_cross(a_world, b_world);
                    let n = if vec3_len_sq(cross) > 1e-8 {
                        vec3_normalize(cross)
                    } else {
                        any_orthogonal_unit(a_world)
                    };
                    self.apply_angular_correction(a, b, n, swing_angle - max_swing);
                }

                let mut q_delta = quat_normalize(quat_mul(
                    quat_conj(q_rest),
                    quat_mul(quat_conj(self.q[a]), self.q[b]),
                ));
                if q_delta[3] < 0.0 {
                    q_delta = [-q_delta[0], -q_delta[1], -q_delta[2], -q_delta[3]];
                }
                let twist_norm_sq = q_delta[1] * q_delta[1] + q_delta[3] * q_delta[3];
                if twist_norm_sq > 1e-8 {
                    let inv_tn = 1.0 / twist_norm_sq.sqrt();
                    let ty = q_delta[1] * inv_tn;
                    let tw = q_delta[3] * inv_tn;
                    let twist_angle = 2.0 * ty.atan2(tw);
                    if twist_angle.abs() > max_twist {
                        let t_world = vec3_normalize(quat_rotate_vec3(self.q[b], [0.0, 1.0, 0.0]));
                        if twist_angle > max_twist {
                            self.apply_angular_correction(a, b, t_world, twist_angle - max_twist);
                        } else {
                            self.apply_angular_correction(
                                a,
                                b,
                                vec3_scale(t_world, -1.0),
                                -max_twist - twist_angle,
                            );
                        }
                    }
                }
            }
        }
    }

    pub(super) fn substep_update_velocities(
        &mut self,
        rig: &RagdollRig,
        h: f32,
        config: &RagdollConfig,
    ) {
        let inv_h = 1.0 / h;
        for i in 0..self.x.len() {
            let v_raw = vec3_scale(vec3_sub(self.x[i], self.x_prev[i]), inv_h);
            let dq = quat_mul(self.q[i], quat_conj(self.q_prev[i]));
            let sign = if dq[3] < 0.0 {
                -2.0 * inv_h
            } else {
                2.0 * inv_h
            };
            let omega_raw = [dq[0] * sign, dq[1] * sign, dq[2] * sign];
            self.v[i] = clamp_velocity(v_raw);
            self.omega[i] = clamp_body_omega(omega_raw);
        }

        let lin_damp_frac = 1.0 - (-JOINT_LINEAR_DAMPING * h).exp();
        for joint in &rig.joints {
            let a = joint.parent;
            let b = joint.child;

            let omega_rel = vec3_sub(self.omega[b], self.omega[a]);
            let rel_speed = vec3_len(omega_rel);
            if rel_speed > 1e-6 {
                let u = vec3_scale(omega_rel, 1.0 / rel_speed);
                let w_a = world_inv_inertia_quad(self.q[a], self.inv_inertia_local[a], u);
                let w_b = world_inv_inertia_quad(self.q[b], self.inv_inertia_local[b], u);
                let w_sum = w_a + w_b;
                if w_sum > 1e-8 {
                    let ang_damp_frac = 1.0 - (-joint.angular_damping * h).exp();
                    let j_ang = (ang_damp_frac * rel_speed) / w_sum;
                    let imp = vec3_scale(u, j_ang);
                    self.omega[a] = vec3_add(
                        self.omega[a],
                        apply_world_inv_inertia(self.q[a], self.inv_inertia_local[a], imp),
                    );
                    self.omega[b] = vec3_sub(
                        self.omega[b],
                        apply_world_inv_inertia(self.q[b], self.inv_inertia_local[b], imp),
                    );
                }
            }

            let w_lin = self.inv_mass[a] + self.inv_mass[b];
            if w_lin > 1e-8 {
                let dv = vec3_scale(vec3_sub(self.v[b], self.v[a]), lin_damp_frac / w_lin);
                self.v[a] = vec3_add(self.v[a], vec3_scale(dv, self.inv_mass[a]));
                self.v[b] = vec3_sub(self.v[b], vec3_scale(dv, self.inv_mass[b]));
            }
        }

        let contacts_len = self.active_contacts.len();
        for ci in 0..contacts_len {
            let c = self.active_contacts[ci];
            let i = c.body_idx;
            let n = c.normal;
            let r_c = c.r_c;

            let v_c_pre = vec3_add(self.v_pre[i], vec3_cross(self.omega_pre[i], r_c));
            let v_n_pre = vec3_dot(v_c_pre, n);

            let v_c = vec3_add(self.v[i], vec3_cross(self.omega[i], r_c));
            let v_n = vec3_dot(v_c, n);
            // Use v_n_pre rather than post-projection v_n so depenetration never launches bodies upward,
            // and never inject upward impulse when the contact point was already separating (v_n_pre > 0).
            let dv_n = if v_n_pre < -config.restitution_velocity_threshold {
                (-c.restitution * v_n_pre) - v_n
            } else if v_n_pre <= 0.0 {
                -v_n
            } else {
                0.0
            };
            if dv_n.abs() > 1e-6 {
                let r_x_n = vec3_cross(r_c, n);
                let w_n = self.inv_mass[i]
                    + world_inv_inertia_quad(self.q[i], self.inv_inertia_local[i], r_x_n);
                if w_n > 1e-8 {
                    let j_n = dv_n / w_n;
                    let p_n = vec3_scale(n, j_n);
                    self.v[i] = vec3_add(self.v[i], vec3_scale(p_n, self.inv_mass[i]));
                    self.omega[i] = vec3_add(
                        self.omega[i],
                        apply_world_inv_inertia(
                            self.q[i],
                            self.inv_inertia_local[i],
                            vec3_cross(r_c, p_n),
                        ),
                    );
                }
            }

            let v_c = vec3_add(self.v[i], vec3_cross(self.omega[i], r_c));
            let v_t = vec3_sub(v_c, vec3_scale(n, vec3_dot(v_c, n)));
            let t_speed = vec3_len(v_t);
            if t_speed > 1e-6 {
                let t_dir = vec3_scale(v_t, 1.0 / t_speed);
                let r_x_t = vec3_cross(r_c, t_dir);
                let w_t = self.inv_mass[i]
                    + world_inv_inertia_quad(self.q[i], self.inv_inertia_local[i], r_x_t);
                if w_t > 1e-8 {
                    let mass_i = 1.0 / self.inv_mass[i].max(1e-6);
                    let f_n = (c.lambda_n * inv_h).max(mass_i * config.gravity * h);
                    let j_f_max = c.mu * f_n;
                    let j_stop = t_speed / w_t;
                    let j_f = j_stop.min(j_f_max);
                    let p_f = vec3_scale(t_dir, -j_f);
                    self.v[i] = vec3_add(self.v[i], vec3_scale(p_f, self.inv_mass[i]));
                    self.omega[i] = vec3_add(
                        self.omega[i],
                        apply_world_inv_inertia(
                            self.q[i],
                            self.inv_inertia_local[i],
                            vec3_cross(r_c, p_f),
                        ),
                    );
                }
            }
        }

        let spin_damp = (-CONTACT_SPIN_DAMPING * h).exp();
        let roll_lock = CONTACT_ROLL_FRICTION * config.gravity * h;
        for i in 0..self.x.len() {
            if self.body_had_contact[i] {
                let n = self.body_contact_n[i];
                let v_t = vec3_sub(self.v[i], vec3_scale(n, vec3_dot(self.v[i], n)));
                let t_speed = vec3_len(v_t);
                if t_speed > 1e-6 {
                    let dv_static = self.body_contact_mu[i] * config.gravity * h;
                    if t_speed <= dv_static {
                        self.v[i] = vec3_sub(self.v[i], v_t);
                    } else {
                        self.v[i] = vec3_sub(self.v[i], vec3_scale(v_t, dv_static / t_speed));
                    }
                }
                let w = vec3_scale(self.omega[i], spin_damp);
                let w_len = vec3_len(w);
                self.omega[i] = if w_len <= roll_lock {
                    [0.0; 3]
                } else {
                    vec3_scale(w, 1.0 - roll_lock / w_len)
                };
            }
        }

        let any_contact = self.body_had_contact.iter().any(|&c| c);
        if any_contact {
            let low_lin_damp = (-10.0 * h).exp();
            let low_lin_lock = 2.5 * h;
            let low_ang_damp = (-26.0 * h).exp();
            let low_ang_lock = 70.0 * h;
            for i in 0..self.x.len() {
                let lin_sq = vec3_len_sq(self.v[i]);
                let ang_sq = vec3_len_sq(self.omega[i]);
                if lin_sq < 0.16 * 0.16 && ang_sq < 2.4 * 2.4 {
                    let v = vec3_scale(self.v[i], low_lin_damp);
                    let v_len = vec3_len(v);
                    self.v[i] = if v_len <= low_lin_lock {
                        [0.0; 3]
                    } else {
                        vec3_scale(v, 1.0 - low_lin_lock / v_len)
                    };
                    let w = vec3_scale(self.omega[i], low_ang_damp);
                    let w_len = vec3_len(w);
                    self.omega[i] = if w_len <= low_ang_lock {
                        [0.0; 3]
                    } else {
                        vec3_scale(w, 1.0 - low_ang_lock / w_len)
                    };
                }
            }
        }

        for i in 0..self.x.len() {
            self.v[i] = clamp_velocity(self.v[i]);
            self.omega[i] = clamp_body_omega(self.omega[i]);
            if !self.q[i].iter().all(|c| c.is_finite()) {
                self.q[i] = QUAT_IDENTITY;
            }
        }
    }

    pub(super) fn finish_fixed_step(
        &mut self,
        rig: &RagdollRig,
        corpse_grid: &mut SleepingCorpseGrid,
        corpse_id: CorpseId,
        config: &RagdollConfig,
    ) -> bool {
        let inv_dt = 1.0 / RAGDOLL_FIXED_DT;
        let mut max_lin = 0.0f32;
        let mut max_ang = 0.0f32;
        for i in 0..self.x.len() {
            let lin = vec3_len(vec3_sub(self.x[i], self.x_frame_start[i])) * inv_dt;
            let dq = quat_mul(self.q[i], quat_conj(self.q_frame_start[i]));
            let (_, ang_delta) = quat_to_axis_angle(dq);
            let ang = ang_delta * inv_dt;
            max_lin = max_lin.max(lin);
            max_ang = max_ang.max(ang);
        }
        if max_lin < config.sleep_speed_threshold && max_ang < config.sleep_ang_speed_threshold {
            self.quiet_time += RAGDOLL_FIXED_DT;
        } else {
            self.quiet_time = 0.0;
        }
        if self.quiet_time + 1e-4 >= config.sleep_quiet_duration
            || self.active_time + 1e-4 >= config.sleep_hard_cap
        {
            self.sleeping = true;
            self.v.fill([0.0; 3]);
            self.omega.fill([0.0; 3]);
            self.bake_bones_zup(rig);
            let aabb = self.aabb_2d();
            let spheres = self.core_spheres(rig);
            corpse_grid.insert(corpse_id, aabb, spheres);
            return false;
        }
        self.bake_bones_zup(rig);
        true
    }
}
