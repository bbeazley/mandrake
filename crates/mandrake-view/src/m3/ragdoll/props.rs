use super::*;

#[derive(Clone, Debug)]
pub struct DetachedProp {
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub rot: [f32; 4],
    pub ang_vel: [f32; 3],
    pub radius: f32,
    pub scale: f32,
    pub friction: f32,
    pub restitution: f32,
    elapsed: f32,
    active_time: f32,
    quiet_time: f32,
    sleeping: bool,
    submerged: bool,
    submerged_initialized: bool,
    touched_ground: bool,
}

impl DetachedProp {
    pub fn spawn(
        pos: [f32; 3],
        vel: [f32; 3],
        rot: [f32; 4],
        ang_vel: [f32; 3],
        radius: f32,
        scale: f32,
    ) -> Self {
        Self {
            pos,
            vel: clamp_velocity(vel),
            rot: quat_normalize(rot),
            ang_vel: clamp_ang_velocity(ang_vel),
            radius: radius.clamp(0.04, 0.35),
            scale: if scale.is_finite() && scale > 1e-4 {
                scale
            } else {
                1.0
            },
            friction: DETACHED_PROP_FRICTION,
            restitution: DETACHED_PROP_RESTITUTION,
            elapsed: 0.0,
            active_time: 0.0,
            quiet_time: 0.0,
            sleeping: false,
            submerged: false,
            submerged_initialized: false,
            touched_ground: false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_from_attachment(
        pos: [f32; 3],
        parent_vel: [f32; 3],
        rot: [f32; 4],
        scale: f32,
        object_index: u32,
        death_tick: u32,
        attachment_index: u32,
    ) -> Self {
        let angle = ragdoll_visual_unit_f32(
            u64::from(object_index),
            u64::from(death_tick),
            u64::from(attachment_index) ^ 0x1111_2222,
        ) * std::f32::consts::TAU;
        let horiz = 0.9
            + ragdoll_visual_unit_f32(
                u64::from(object_index),
                u64::from(death_tick),
                u64::from(attachment_index) ^ 0x3333_4444,
            ) * 1.1;
        let lift = 1.2
            + ragdoll_visual_unit_f32(
                u64::from(object_index),
                u64::from(death_tick),
                u64::from(attachment_index) ^ 0x5555_6666,
            ) * 1.3;
        let vel = [
            parent_vel[0] + angle.cos() * horiz,
            parent_vel[1].max(0.0) + lift,
            parent_vel[2] + angle.sin() * horiz,
        ];
        let spin =
            |salt: u32| jitter_signed(object_index, death_tick, attachment_index ^ salt) * 7.5;
        let ang_vel = [spin(0x7777_1111), spin(0x8888_2222), spin(0x9999_3333)];
        Self::spawn(pos, vel, rot, ang_vel, 0.10, scale)
    }

    pub fn is_sleeping(&self) -> bool {
        self.sleeping
    }

    pub fn elapsed(&self) -> f32 {
        self.elapsed
    }

    pub fn touched_ground(&self) -> bool {
        self.touched_ground
    }

    pub fn wake(&mut self) {
        self.sleeping = false;
        self.quiet_time = 0.0;
        self.active_time = 0.0;
    }

    pub fn apply_blast_impulse(
        &mut self,
        origin_world: [f32; 3],
        max_radius: f32,
        strength: f32,
        seed_tick: u32,
        seed_id: u32,
    ) -> bool {
        if max_radius <= 1e-4 || strength <= 0.0 || !max_radius.is_finite() || !strength.is_finite()
        {
            return false;
        }
        let delta = vec3_sub(self.pos, origin_world);
        let dist = vec3_len(delta);
        if dist >= max_radius {
            return false;
        }
        self.wake();
        let falloff = (1.0 - dist / max_radius).clamp(0.0, 1.0);
        let dir = if dist > 1e-4 {
            let raw = vec3_scale(delta, 1.0 / dist);
            vec3_normalize([raw[0], raw[1].max(0.0), raw[2]])
        } else {
            [0.0, 1.0, 0.0]
        };
        let jitter = 1.0 + jitter_signed(seed_id, seed_tick, 0x4123) * 0.12;
        let mag = strength.clamp(0.0, MAX_BODY_SPEED * 0.6) * falloff * jitter;
        self.vel = clamp_velocity([
            self.vel[0] + dir[0] * mag,
            self.vel[1] + dir[1] * mag + 0.48 * mag,
            self.vel[2] + dir[2] * mag,
        ]);
        let spin_scale = (mag * 1.4).clamp(2.0, 16.0);
        self.ang_vel = clamp_ang_velocity([
            self.ang_vel[0] + jitter_signed(seed_id, seed_tick, 0x5101) * spin_scale,
            self.ang_vel[1] + jitter_signed(seed_id, seed_tick, 0x5102) * spin_scale,
            self.ang_vel[2] + jitter_signed(seed_id, seed_tick, 0x5103) * spin_scale,
        ]);
        true
    }

    pub fn step_fixed(
        &mut self,
        terrain: &dyn RagdollTerrainQuery,
        config: &RagdollConfig,
    ) -> Option<WaterEntryEvent> {
        if self.sleeping {
            return None;
        }
        let h = RAGDOLL_FIXED_DT / (PROP_SUBSTEPS as f32);
        let air_damp = (-config.air_drag * h).exp();
        let ang_air_damp = (-0.8 * h).exp();
        let water_damp = (-config.water_drag * h).exp();
        let ang_water_damp = (-config.water_drag * 1.4 * h).exp();
        let contact_ang_damp = (-10.0 * h).exp();
        let mut splash = None;

        for _ in 0..PROP_SUBSTEPS {
            let vy_before = self.vel[1];
            self.vel[1] -= config.gravity * h;
            let sample = terrain.sample(self.pos[0], self.pos[2]);
            let is_submerged = sample
                .water_y
                .is_some_and(|water_y| water_y > sample.ground_y && self.pos[1] <= water_y);
            let init_pass = !self.submerged_initialized;
            self.submerged_initialized = true;
            if let Some(water_y) = sample.water_y
                && is_submerged
            {
                if !init_pass && !self.submerged {
                    let down_speed = (-vy_before).max(-self.vel[1]);
                    if down_speed >= WATER_SPLASH_MIN_SPEED && splash.is_none() {
                        splash = Some(WaterEntryEvent {
                            pos_world: [self.pos[0], water_y, self.pos[2]],
                            downward_speed: down_speed,
                        });
                    }
                }
                self.vel[1] += config.water_buoyancy * 0.65 * h;
                self.vel = vec3_scale(self.vel, water_damp);
                self.ang_vel = vec3_scale(self.ang_vel, ang_water_damp);
            }
            self.submerged = is_submerged;
            self.vel = clamp_velocity(vec3_scale(self.vel, air_damp));
            self.ang_vel = clamp_ang_velocity(vec3_scale(self.ang_vel, ang_air_damp));

            self.pos = vec3_add(self.pos, vec3_scale(self.vel, h));
            self.rot = integrate_quat(self.rot, self.ang_vel, h);

            let post_sample = terrain.sample(self.pos[0], self.pos[2]);
            let ground_n = sanitize_up_normal(post_sample.ground_normal);
            let n_y = ground_n[1].max(0.35);
            let pen_perp = self.radius - (self.pos[1] - post_sample.ground_y) * n_y;
            let min_floor_y = post_sample.ground_y + self.radius * 0.5;
            if pen_perp > 0.0 || self.pos[1] < min_floor_y {
                self.touched_ground = true;
                if pen_perp > 0.0 {
                    self.pos = vec3_add(self.pos, vec3_scale(ground_n, pen_perp));
                }
                if self.pos[1] < min_floor_y {
                    self.pos[1] = min_floor_y;
                }
                let v_n = vec3_dot(self.vel, ground_n);
                let v_t = vec3_sub(self.vel, vec3_scale(ground_n, v_n));
                let v_n_new = if v_n < -config.restitution_velocity_threshold {
                    -self.restitution * v_n
                } else {
                    v_n.max(0.0)
                };
                let t_speed = vec3_len(v_t);
                let dv_fric = self.friction * (-v_n).max(config.gravity * h);
                let v_t_new = if t_speed <= dv_fric {
                    [0.0; 3]
                } else {
                    vec3_scale(v_t, 1.0 - dv_fric / t_speed)
                };
                self.vel = clamp_velocity(vec3_add(vec3_scale(ground_n, v_n_new), v_t_new));
                self.ang_vel = vec3_scale(self.ang_vel, contact_ang_damp);
                if t_speed > 0.08 {
                    let roll_axis = vec3_cross(ground_n, v_t_new);
                    let roll_w = vec3_scale(roll_axis, 0.25 / self.radius.max(0.06));
                    self.ang_vel = clamp_ang_velocity(vec3_lerp(self.ang_vel, roll_w, 0.15));
                } else if vec3_len(self.ang_vel) < PROP_SLEEP_ANG_SPEED {
                    self.ang_vel = [0.0; 3];
                }
            }
            self.elapsed += h;
            self.active_time += h;
        }

        let lin_speed = vec3_len(self.vel);
        let ang_speed = vec3_len(self.ang_vel);
        if lin_speed < config.sleep_speed_threshold && ang_speed < PROP_SLEEP_ANG_SPEED {
            self.quiet_time += RAGDOLL_FIXED_DT;
        } else {
            self.quiet_time = 0.0;
        }
        if self.quiet_time + 1e-4 >= config.sleep_quiet_duration
            || self.active_time + 1e-4 >= config.sleep_hard_cap
        {
            self.sleeping = true;
            self.vel = [0.0; 3];
            self.ang_vel = [0.0; 3];
        }
        splash
    }

    pub fn world_matrix(&self) -> Mat4Cols {
        let mut m = mat4_from_unit_quat_translation(quat_normalize(self.rot), self.pos);
        for col in m.iter_mut().take(3) {
            for entry in col.iter_mut().take(3) {
                *entry *= self.scale;
            }
        }
        m
    }
}

pub struct ActiveRagdollItem<'a> {
    pub corpse_id: CorpseId,
    pub rig: &'a RagdollRig,
    pub instance: &'a mut RagdollInstance,
    pub anim_target_bones_zup: Option<&'a [Mat4Cols]>,
}

pub fn step_active_ragdolls_fixed(
    items: &mut [ActiveRagdollItem<'_>],
    terrain: &dyn RagdollTerrainQuery,
    corpse_grid: &mut SleepingCorpseGrid,
    config: &RagdollConfig,
) {
    let mut has_anim = Vec::with_capacity(items.len());
    for item in items.iter_mut() {
        let active = !item.instance.sleeping
            && item
                .instance
                .prepare_anim_targets(item.rig, item.anim_target_bones_zup, config);
        if !item.instance.sleeping {
            item.instance
                .x_frame_start
                .copy_from_slice(&item.instance.x);
            item.instance
                .q_frame_start
                .copy_from_slice(&item.instance.q);
        }
        has_anim.push(active);
    }

    let h = RAGDOLL_FIXED_DT / (SUBSTEPS as f32);
    for _ in 0..SUBSTEPS {
        for item in items.iter_mut() {
            if !item.instance.sleeping {
                item.instance.substep_integrate(terrain, h, config);
            }
        }
        separate_active_ragdoll_pelvises(items, h, config.pelvis_separation_compliance);
        for (idx, item) in items.iter_mut().enumerate() {
            if !item.instance.sleeping {
                item.instance.substep_solve_constraints(
                    item.rig,
                    terrain,
                    corpse_grid,
                    item.corpse_id,
                    has_anim[idx],
                    h,
                    config,
                );
                item.instance.substep_update_velocities(item.rig, h, config);
                item.instance.elapsed += h;
                item.instance.active_time += h;
            }
        }
    }

    for item in items.iter_mut() {
        if !item.instance.sleeping {
            item.instance
                .finish_fixed_step(item.rig, corpse_grid, item.corpse_id, config);
        }
    }
}

pub(super) fn separate_active_ragdoll_pelvises(
    items: &mut [ActiveRagdollItem<'_>],
    h: f32,
    compliance: f32,
) {
    let count = items.len();
    if count < 2 {
        return;
    }
    let aabbs: Vec<Option<Aabb2d>> = items
        .iter()
        .map(|it| {
            if it.instance.sleeping || it.instance.x.is_empty() {
                None
            } else {
                Some(it.instance.aabb_2d())
            }
        })
        .collect();
    let alpha = compliance / (h * h);

    for i in 0..count {
        let Some(aabb_a) = aabbs[i] else {
            continue;
        };
        let (left, right) = items.split_at_mut(i + 1);
        let a = &mut left[i].instance;
        for (offset, item_b) in right.iter_mut().enumerate() {
            let j = i + 1 + offset;
            let Some(aabb_b) = aabbs[j] else {
                continue;
            };
            if !aabb_a.overlaps(&aabb_b) {
                continue;
            }
            let b = &mut item_b.instance;
            let delta = vec3_sub(b.x[0], a.x[0]);
            let dist = vec3_len(delta);
            let min_d = a.radius[0] + b.radius[0];
            if dist >= min_d {
                continue;
            }
            let w_sum = a.inv_mass[0] + b.inv_mass[0];
            if w_sum <= 0.0 {
                continue;
            }
            let dir = if dist > 1e-5 {
                vec3_scale(delta, 1.0 / dist)
            } else {
                let angle =
                    ((i as f32) * 1.618 + (j as f32) * 2.399).rem_euclid(std::f32::consts::TAU);
                [angle.cos(), 0.0, angle.sin()]
            };
            let dl = (min_d - dist) / (w_sum + alpha);
            let corr = vec3_scale(dir, dl);
            a.x[0] = vec3_sub(a.x[0], vec3_scale(corr, a.inv_mass[0]));
            b.x[0] = vec3_add(b.x[0], vec3_scale(corr, b.inv_mass[0]));
        }
    }
}

pub fn build_ragdoll_bone_remap(
    primary_bone_names: &[String],
    secondary_part: &PreparedSkmdPart,
) -> Vec<Option<usize>> {
    let secondary_names = secondary_part.bone_names();
    let mut map = Vec::with_capacity(secondary_names.len());
    let mut any_match = false;
    for name in secondary_names {
        let found = primary_bone_names.iter().position(|n| n == name);
        if found.is_some() {
            any_match = true;
        }
        map.push(found);
    }
    if !any_match && secondary_names.len() == primary_bone_names.len() {
        for (i, slot) in map.iter_mut().enumerate() {
            *slot = Some(i);
        }
    }
    map
}

pub fn remap_bones_zup_into(
    primary_bones_zup: &[Mat4Cols],
    secondary_part: &PreparedSkmdPart,
    remap: &[Option<usize>],
    out_bones: &mut Vec<Mat4Cols>,
) {
    let bone_count = secondary_part.bone_names().len();
    out_bones.clear();
    out_bones.resize(bone_count, MAT4_IDENTITY);
    let parents = secondary_part.bone_parents();
    let bind_local = secondary_part.bind_local();
    let bind_world = secondary_part.bind_world();

    for i in 0..bone_count {
        if let Some(pi) = remap.get(i).copied().flatten()
            && let Some(&m) = primary_bones_zup.get(pi)
        {
            out_bones[i] = m;
        } else {
            let parent = parents[i];
            out_bones[i] = if parent >= 0 && (parent as usize) < i {
                mat4_mul(out_bones[parent as usize], bind_local[i])
            } else {
                bind_world[i]
            };
        }
    }
}

pub fn blend_bones_zup_into(
    from_bones_zup: &[Mat4Cols],
    to_bones_zup: &[Mat4Cols],
    t: f32,
    out_bones: &mut Vec<Mat4Cols>,
) {
    let count = from_bones_zup.len().min(to_bones_zup.len());
    let alpha = t.clamp(0.0, 1.0);
    out_bones.clear();
    out_bones.reserve(count);
    for i in 0..count {
        let (p0, q0) = bone_zup_decompose(from_bones_zup[i]);
        let (p1, q1) = bone_zup_decompose(to_bones_zup[i]);
        let p = vec3_lerp(p0, p1, alpha);
        let q = quat_slerp(q0, q1, alpha);
        out_bones.push(mat4_from_unit_quat_translation(q, p));
    }
}

pub fn bone_zup_to_yup(bone_zup: Mat4Cols, part_scale: f32) -> ([f32; 3], [f32; 4]) {
    let s = if part_scale.is_finite() && part_scale > 0.0 {
        part_scale
    } else {
        1.0
    };
    let pos_yup = [bone_zup[3][0] * s, bone_zup[3][2] * s, -bone_zup[3][1] * s];
    let c0 = [bone_zup[0][0], bone_zup[0][2], -bone_zup[0][1]];
    let c1 = [bone_zup[2][0], bone_zup[2][2], -bone_zup[2][1]];
    let c2 = [-bone_zup[1][0], -bone_zup[1][2], bone_zup[1][1]];
    let (u0, u1, u2) = orthonormalize_basis(c0, c1, c2);
    (pos_yup, quat_from_mat3(u0, u1, u2))
}

pub fn bone_yup_to_zup(pos_yup: [f32; 3], rot_yup: [f32; 4], part_scale: f32) -> Mat4Cols {
    let inv_s = if part_scale.is_finite() && part_scale > 1e-6 {
        1.0 / part_scale
    } else {
        1.0
    };
    let t_zup = [pos_yup[0] * inv_s, -pos_yup[2] * inv_s, pos_yup[1] * inv_s];
    let m = mat4_from_unit_quat_translation(quat_normalize(rot_yup), [0.0; 3]);
    let y0 = [m[0][0], m[0][1], m[0][2]];
    let y1 = [m[1][0], m[1][1], m[1][2]];
    let y2 = [m[2][0], m[2][1], m[2][2]];
    [
        [y0[0], -y0[2], y0[1], 0.0],
        [-y2[0], y2[2], -y2[1], 0.0],
        [y1[0], -y1[2], y1[1], 0.0],
        [t_zup[0], t_zup[1], t_zup[2], 1.0],
    ]
}

pub(super) fn bone_zup_decompose(m: Mat4Cols) -> ([f32; 3], [f32; 4]) {
    let pos = [m[3][0], m[3][1], m[3][2]];
    let (c0, c1, c2) = orthonormalize_basis(
        [m[0][0], m[0][1], m[0][2]],
        [m[1][0], m[1][1], m[1][2]],
        [m[2][0], m[2][1], m[2][2]],
    );
    (pos, quat_from_mat3(c0, c1, c2))
}

pub(super) fn compute_weighted_com(x: &[[f32; 3]], inv_mass: &[f32]) -> [f32; 3] {
    let mut sum = [0.0f32; 3];
    let mut total_m = 0.0f32;
    for (&pos, &w) in x.iter().zip(inv_mass) {
        let m = 1.0 / w.max(1e-6);
        sum[0] += pos[0] * m;
        sum[1] += pos[1] * m;
        sum[2] += pos[2] * m;
        total_m += m;
    }
    if total_m > 1e-6 {
        vec3_scale(sum, 1.0 / total_m)
    } else {
        x.first().copied().unwrap_or([0.0; 3])
    }
}

pub(super) fn apply_death_impulse(
    v: &mut [[f32; 3]],
    omega: &mut [[f32; 3]],
    x: &[[f32; 3]],
    rig: &RagdollRig,
    params: &DeathImpulseParams,
) {
    if v.is_empty() {
        return;
    }
    let dir_from_origin = params.impact_origin_world.and_then(|origin| {
        let d = vec3_sub(params.unit_pos_world, origin);
        if vec3_len_sq(d) > 1e-6 {
            Some(vec3_normalize(d))
        } else {
            None
        }
    });
    let base_dir = dir_from_origin.unwrap_or_else(|| {
        let f = vec3_normalize(params.unit_facing_dir_world);
        if vec3_len_sq(f) < 1e-6 {
            [1.0, 0.0, 0.0]
        } else if params.from_behind {
            f
        } else {
            [-f[0], -f[1], -f[2]]
        }
    });

    let speed_clamped = if params.impact_speed.is_finite() {
        params.impact_speed.clamp(0.0, MAX_IMPACT_SPEED)
    } else {
        0.0
    };
    let mag = speed_clamped * IMPACT_SPEED_TO_WORLD;

    let (min_y, max_y) = x
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(p[1]), hi.max(p[1]))
        });
    let body_h = (max_y - min_y).max(0.3);

    let mut com = [0.0f32; 3];
    let mut total_m = 0.0f32;
    for (b_idx, &pos) in x.iter().enumerate() {
        let m = rig.bodies[b_idx].mass;
        com[0] += pos[0] * m;
        com[1] += pos[1] * m;
        com[2] += pos[2] * m;
        total_m += m;
    }
    if total_m > 1e-6 {
        com = vec3_scale(com, 1.0 / total_m);
    }

    let raw_horiz = [base_dir[0], 0.0, base_dir[2]];
    let horiz_base = if vec3_len_sq(raw_horiz) > 1e-5 {
        vec3_normalize(raw_horiz)
    } else {
        let f = vec3_normalize([
            params.unit_facing_dir_world[0],
            0.0,
            params.unit_facing_dir_world[2],
        ]);
        if vec3_len_sq(f) < 1e-5 {
            [1.0, 0.0, 0.0]
        } else if params.from_behind {
            f
        } else {
            [-f[0], 0.0, -f[2]]
        }
    };
    let topple_yaw = jitter_signed(params.object_index, params.death_tick, 0x517c_c1b7) * 0.30;
    let (ty_s, ty_c) = topple_yaw.sin_cos();
    let fall_dir = [
        horiz_base[0] * ty_c - horiz_base[2] * ty_s,
        0.0,
        horiz_base[0] * ty_s + horiz_base[2] * ty_c,
    ];
    let topple_axis = vec3_cross(fall_dir, [0.0, 1.0, 0.0]);
    let side_bias = jitter_signed(params.object_index, params.death_tick, 0x2c92_77b5) * 0.25;

    if params.is_explode {
        let launch_speed = (mag * 1.15).clamp(4.0, 14.5);
        let lift = (0.46 * launch_speed).max(3.2);
        let tumble_rate = (launch_speed * 0.65).clamp(3.2, 8.5);
        let yaw_spin =
            jitter_signed(params.object_index, params.death_tick, 0x3b4d_91a5) * tumble_rate * 0.55;
        let roll_spin =
            jitter_signed(params.object_index, params.death_tick, 0x71e2_4419) * tumble_rate * 0.35;
        let base_omega = [
            topple_axis[0] * tumble_rate + fall_dir[0] * roll_spin,
            yaw_spin,
            topple_axis[2] * tumble_rate + fall_dir[2] * roll_spin,
        ];

        for b_idx in 0..x.len() {
            let pos = x[b_idx];
            let bone_idx = rig.bodies[b_idx].bone_index as u32;
            let j_mag =
                1.0 + jitter_signed(params.object_index, params.death_tick, bone_idx) * 0.08;
            let rot_vel = vec3_cross(base_omega, vec3_sub(pos, com));
            v[b_idx] = clamp_velocity([
                fall_dir[0] * launch_speed * j_mag + rot_vel[0],
                (base_dir[1].max(0.0) * launch_speed * 0.45 + lift) * j_mag + rot_vel[1],
                fall_dir[2] * launch_speed * j_mag + rot_vel[2],
            ]);
            omega[b_idx] = clamp_body_omega(vec3_scale(base_omega, j_mag));
        }
        return;
    }

    // Apply a coherent COM-relative toppling velocity field so standing bodies fall stiffly without joint snapping.
    let trans_speed = (mag * 0.65).min(7.5);
    let topple_rate = (2.15 + (mag * 0.60).min(3.5)) / body_h.clamp(0.7, 1.8);
    let yaw_spin = side_bias * 1.8;
    let base_omega = [
        topple_axis[0] * topple_rate + fall_dir[0] * side_bias * 1.2,
        yaw_spin,
        topple_axis[2] * topple_rate + fall_dir[2] * side_bias * 1.2,
    ];
    let base_v = vec3_scale(fall_dir, trans_speed);

    for b_idx in 0..x.len() {
        let pos = x[b_idx];
        let bone_idx = rig.bodies[b_idx].bone_index as u32;
        let j_mag = 1.0 + jitter_signed(params.object_index, params.death_tick, bone_idx) * 0.06;
        let rot_vel = vec3_cross(base_omega, vec3_sub(pos, com));
        v[b_idx] = clamp_velocity(vec3_scale(vec3_add(base_v, rot_vel), j_mag));
        omega[b_idx] = clamp_body_omega(vec3_scale(base_omega, j_mag));
    }
}

pub fn ragdoll_visual_hash(a: u64, b: u64, c: u64) -> u64 {
    let mixed = splitmix64(a.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ b);
    splitmix64(mixed ^ c.wrapping_mul(0xbf58_476d_1ce4_e5b9))
}

pub fn ragdoll_visual_unit_f32(a: u64, b: u64, c: u64) -> f32 {
    let h = ragdoll_visual_hash(a, b, c);
    ((h >> 40) as f32) / ((1u32 << 24) as f32)
}

pub(super) fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

pub(super) fn jitter_signed(object_index: u32, tick: u32, salt: u32) -> f32 {
    let seed = (u64::from(object_index) << 32) ^ u64::from(tick) ^ (u64::from(salt) << 16);
    let h = splitmix64(seed);
    let unit = ((h >> 40) as f32) / ((1u32 << 24) as f32);
    unit * 2.0 - 1.0
}
