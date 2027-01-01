use crate::lighting::projectiles::SparkStyle;
use mandrake_render::fire::MAX_FIRE_EMBERS;

use super::FireFxState;
use super::classify::rand_unit;

const BLAST_SPARK_LIFETIME_MIN: f32 = 0.55;
const BLAST_SPARK_LIFETIME_MAX: f32 = 0.75;
const BLAST_SPARK_DRAG: f32 = 1.1;
pub(super) const BLAST_MAX_LIFETIME: f32 = 0.76;
const ELECTRIC_SPARK_LIFETIME_MIN: f32 = 0.12;
pub(super) const ELECTRIC_SPARK_LIFETIME_MAX: f32 = 0.28;
const ELECTRIC_SPARK_DRAG: f32 = 2.2;
const ELECTRIC_SPARK_GRAVITY: f32 = 3.8;
const ARCANE_MOTE_LIFETIME_MIN: f32 = 0.45;
pub(super) const ARCANE_MOTE_LIFETIME_MAX: f32 = 0.90;
const ARCANE_MOTE_DRAG: f32 = 2.5;
const ARCANE_MOTE_BUOYANCY: f32 = 0.55;
pub(super) const MAX_ELECTRIC_SPARKS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EmberKind {
    GroundFlame,
    Torch,
    BlastSpark,
    ElectricSpark,
    ArcaneMote,
}

#[derive(Clone, Debug)]
pub(super) struct ActiveEmber {
    #[cfg(test)]
    pub(super) id: u64,
    pub(super) pos: [f32; 3],
    pub(super) vel: [f32; 3],
    pub(super) color: [f32; 3],
    pub(super) age: f32,
    pub(super) lifetime: f32,
    pub(super) base_radius: f32,
    pub(super) streak_scale: f32,
    pub(super) seed: f32,
    pub(super) kind: EmberKind,
    pub(super) gravity: f32,
    pub(super) swirl_amp: f32,
    pub(super) swirl_freq: f32,
    pub(super) ground_y: f32,
    pub(super) opacity_scale: f32,
}

#[derive(Clone, Debug)]
pub(super) struct ActiveLightningSource {
    pub(super) index: i16,
    pub(super) identifier: i16,
    pub(super) tip: [f32; 3],
    pub(super) mid: [f32; 3],
    pub(super) impact_just_arrived: bool,
    pub(super) style: SparkStyle,
    pub(super) color: [f32; 3],
}

#[derive(Clone, Debug)]
pub(super) struct ActiveProjectileTrailSource {
    pub(super) id: u32,
    pub(super) pos: [f32; 3],
    pub(super) vel: [f32; 3],
    pub(super) style: SparkStyle,
    pub(super) color: [f32; 3],
}

impl FireFxState {
    fn evict_for_event_spark(&mut self) {
        if self.embers.len() < MAX_FIRE_EMBERS {
            return;
        }
        let victim = self
            .embers
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e.kind, EmberKind::GroundFlame | EmberKind::Torch))
            .max_by(|(_, a), (_, b)| {
                let pa = a.age / a.lifetime.max(1.0e-4);
                let pb = b.age / b.lifetime.max(1.0e-4);
                pa.partial_cmp(&pb).unwrap_or(std::cmp::Ordering::Equal)
            })
            .or_else(|| {
                self.embers.iter().enumerate().max_by(|(_, a), (_, b)| {
                    let pa = a.age / a.lifetime.max(1.0e-4);
                    let pb = b.age / b.lifetime.max(1.0e-4);
                    pa.partial_cmp(&pb).unwrap_or(std::cmp::Ordering::Equal)
                })
            })
            .map(|(idx, _)| idx);
        if let Some(idx) = victim {
            self.embers.swap_remove(idx);
        }
    }

    pub(super) fn electric_spark_count(&self) -> usize {
        self.embers
            .iter()
            .filter(|e| e.kind == EmberKind::ElectricSpark)
            .count()
    }

    pub(super) fn integrate_embers(&mut self, dt: f32, wind: [f32; 2]) {
        let drag = (-BLAST_SPARK_DRAG * dt).exp();
        let elec_drag = (-ELECTRIC_SPARK_DRAG * dt).exp();
        let arcane_drag = (-ARCANE_MOTE_DRAG * dt).exp();
        self.embers.retain_mut(|e| {
            e.age += dt;
            if e.age >= e.lifetime {
                return false;
            }
            match e.kind {
                EmberKind::BlastSpark => {
                    e.vel[0] *= drag;
                    e.vel[2] *= drag;
                    e.vel[1] = (e.vel[1] - e.gravity * dt) * drag;
                    e.pos[0] += e.vel[0] * dt;
                    e.pos[1] += e.vel[1] * dt;
                    e.pos[2] += e.vel[2] * dt;
                    if e.pos[1] < e.ground_y {
                        e.pos[1] = e.ground_y;
                        if e.vel[1] < 0.0 {
                            e.vel[1] = -e.vel[1] * 0.32;
                            e.vel[0] *= 0.65;
                            e.vel[2] *= 0.65;
                        }
                    }
                }
                EmberKind::ElectricSpark => {
                    e.vel[0] *= elec_drag;
                    e.vel[2] *= elec_drag;
                    e.vel[1] = (e.vel[1] - e.gravity * dt) * elec_drag;
                    e.pos[0] += e.vel[0] * dt;
                    e.pos[1] += e.vel[1] * dt;
                    e.pos[2] += e.vel[2] * dt;
                    if e.pos[1] < e.ground_y {
                        e.pos[1] = e.ground_y;
                        if e.vel[1] < 0.0 {
                            e.vel[1] = -e.vel[1] * 0.42;
                            e.vel[0] *= 0.72;
                            e.vel[2] *= 0.72;
                        }
                    }
                }
                EmberKind::ArcaneMote => {
                    e.vel[0] *= arcane_drag;
                    e.vel[2] *= arcane_drag;
                    e.vel[1] =
                        ARCANE_MOTE_BUOYANCY + (e.vel[1] - ARCANE_MOTE_BUOYANCY) * arcane_drag;
                    let curl_x = (e.age * e.swirl_freq + e.seed).cos() * e.swirl_amp;
                    let curl_z =
                        (e.age * e.swirl_freq * 0.87 + e.seed + 1.57).sin() * e.swirl_amp * 0.78;
                    e.pos[0] += (e.vel[0] + wind[0] * 0.35 + curl_x) * dt;
                    e.pos[1] += e.vel[1] * dt;
                    e.pos[2] += (e.vel[2] + wind[1] * 0.35 + curl_z) * dt;
                    if e.pos[1] < e.ground_y {
                        e.pos[1] = e.ground_y;
                    }
                }
                EmberKind::GroundFlame | EmberKind::Torch => {
                    let wind_scale = if e.kind == EmberKind::GroundFlame {
                        0.85
                    } else {
                        0.70
                    };
                    let curl_x = (e.age * e.swirl_freq + e.seed).cos() * e.swirl_amp;
                    let curl_z =
                        (e.age * e.swirl_freq * 0.87 + e.seed + 1.57).sin() * e.swirl_amp * 0.78;
                    e.vel[0] = wind[0] * wind_scale + curl_x;
                    e.vel[2] = wind[1] * wind_scale + curl_z;
                    e.pos[0] += e.vel[0] * dt;
                    e.pos[1] += e.vel[1] * dt;
                    e.pos[2] += e.vel[2] * dt;
                }
            }
            true
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_electric_spark_with_rng(
        &mut self,
        rng: &mut u64,
        origin: [f32; 3],
        color: [f32; 3],
        ground_y: f32,
        speed_range: (f32, f32),
        initial_age_opt: Option<f32>,
    ) {
        if self.electric_spark_count() >= MAX_ELECTRIC_SPARKS {
            return;
        }
        let r_spd = rand_unit(rng);
        let r_life = rand_unit(rng);
        let r_az = rand_unit(rng);
        let r_el = rand_unit(rng);
        let r_off = rand_unit(rng);

        let lifetime = ELECTRIC_SPARK_LIFETIME_MIN
            + r_life * (ELECTRIC_SPARK_LIFETIME_MAX - ELECTRIC_SPARK_LIFETIME_MIN);
        let age = match initial_age_opt {
            Some(a) => {
                if a >= lifetime {
                    return;
                }
                a
            }
            None => 0.0,
        };

        let az = r_az * core::f32::consts::TAU;
        let speed = speed_range.0 + r_spd * (speed_range.1 - speed_range.0);
        let elev = -0.25 + r_el * 1.15;
        let horiz = speed * elev.cos();
        let vx0 = az.cos() * horiz;
        let vz0 = az.sin() * horiz;
        let vy0 = speed * elev.sin() + 1.2;

        let r0 = 0.05 + r_off * 0.14;
        let start_x = origin[0] + az.cos() * r0;
        let start_y = origin[1] + 0.08 + r_off * 0.12;
        let start_z = origin[2] + az.sin() * r0;

        let term = ELECTRIC_SPARK_GRAVITY / ELECTRIC_SPARK_DRAG;
        let drag = (-ELECTRIC_SPARK_DRAG * age).exp();
        let decay_int = (1.0 - drag) / ELECTRIC_SPARK_DRAG;
        let px = start_x + vx0 * decay_int;
        let mut py = start_y + (vy0 + term) * decay_int - term * age;
        let pz = start_z + vz0 * decay_int;
        let mut vx = vx0 * drag;
        let mut vy = (vy0 + term) * drag - term;
        let mut vz = vz0 * drag;

        if py < ground_y {
            py = ground_y;
            if vy < 0.0 {
                vy = -vy * 0.42;
                vx *= 0.72;
                vz *= 0.72;
            }
        }

        self.evict_for_event_spark();
        #[cfg(test)]
        let ember_id = self.alloc_ember_id();
        self.embers.push(ActiveEmber {
            #[cfg(test)]
            id: ember_id,
            pos: [px, py, pz],
            vel: [vx, vy, vz],
            color,
            age,
            lifetime,
            base_radius: 0.013 + r_el * 0.009,
            streak_scale: 1.15,
            seed: r_az * core::f32::consts::TAU,
            kind: EmberKind::ElectricSpark,
            gravity: ELECTRIC_SPARK_GRAVITY,
            swirl_amp: 0.0,
            swirl_freq: 0.0,
            ground_y,
            opacity_scale: 1.0,
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_arcane_mote_with_rng(
        &mut self,
        rng: &mut u64,
        origin: [f32; 3],
        color: [f32; 3],
        wind: [f32; 2],
        ground_y: f32,
        horiz_speed_range: (f32, f32),
        vert_speed_range: (f32, f32),
        initial_age_opt: Option<f32>,
    ) {
        let r_spd = rand_unit(rng);
        let r_life = rand_unit(rng);
        let r_az = rand_unit(rng);
        let r_vy = rand_unit(rng);
        let r_sw = rand_unit(rng);
        let r_fr = rand_unit(rng);
        let r_off = rand_unit(rng);

        let lifetime = ARCANE_MOTE_LIFETIME_MIN
            + r_life * (ARCANE_MOTE_LIFETIME_MAX - ARCANE_MOTE_LIFETIME_MIN);
        let age = match initial_age_opt {
            Some(a) => {
                if a >= lifetime {
                    return;
                }
                a
            }
            None => 0.0,
        };

        let az = r_az * core::f32::consts::TAU;
        let seed = r_off * core::f32::consts::TAU;
        let horiz_speed = horiz_speed_range.0 + r_spd * (horiz_speed_range.1 - horiz_speed_range.0);
        let vx0 = az.cos() * horiz_speed;
        let vz0 = az.sin() * horiz_speed;
        let vy0 = vert_speed_range.0 + r_vy * (vert_speed_range.1 - vert_speed_range.0);
        let swirl_amp = 0.35 + r_sw * 0.40;
        let swirl_freq = 3.0 + r_fr * 2.2;

        let r0 = 0.08 + r_off * 0.22;
        let start_x = origin[0] + az.cos() * r0;
        let start_y = origin[1] + 0.22 + r_off * 0.16;
        let start_z = origin[2] + az.sin() * r0;

        let drag = (-ARCANE_MOTE_DRAG * age).exp();
        let decay_int = (1.0 - drag) / ARCANE_MOTE_DRAG;
        let freq_z = swirl_freq * 0.87;
        let swirl_dx = if age > 0.0 {
            ((age * swirl_freq + seed).sin() - seed.sin()) * (swirl_amp / swirl_freq)
        } else {
            0.0
        };
        let swirl_dz = if age > 0.0 {
            (-(age * freq_z + seed + 1.57).cos() + (seed + 1.57).cos())
                * (swirl_amp * 0.78 / freq_z)
        } else {
            0.0
        };
        let px = start_x + vx0 * decay_int + wind[0] * 0.35 * age + swirl_dx;
        let py = (start_y + (vy0 - ARCANE_MOTE_BUOYANCY) * decay_int + ARCANE_MOTE_BUOYANCY * age)
            .max(ground_y);
        let pz = start_z + vz0 * decay_int + wind[1] * 0.35 * age + swirl_dz;
        let vx = vx0 * drag;
        let vy = ARCANE_MOTE_BUOYANCY + (vy0 - ARCANE_MOTE_BUOYANCY) * drag;
        let vz = vz0 * drag;

        self.evict_for_event_spark();
        #[cfg(test)]
        let ember_id = self.alloc_ember_id();
        self.embers.push(ActiveEmber {
            #[cfg(test)]
            id: ember_id,
            pos: [px, py, pz],
            vel: [vx, vy, vz],
            color,
            age,
            lifetime,
            base_radius: 0.018 + r_vy * 0.012,
            streak_scale: 0.34,
            seed,
            kind: EmberKind::ArcaneMote,
            gravity: 0.0,
            swirl_amp,
            swirl_freq,
            ground_y,
            opacity_scale: 1.0,
        });
    }

    pub(super) fn spawn_blast_sparks(&mut self, sim_tick_f: f32, wind: [f32; 2]) {
        struct PendingBlastSparks {
            id: u64,
            pos: [f32; 3],
            birth_tick: f32,
            radius_cells: f32,
            color: [f32; 3],
            style: SparkStyle,
        }

        let pending: Vec<PendingBlastSparks> = self
            .blasts
            .iter_mut()
            .filter(|b| !b.sparks_spawned && b.spark_style != SparkStyle::None)
            .map(|b| {
                b.sparks_spawned = true;
                PendingBlastSparks {
                    id: b.id,
                    pos: b.pos,
                    birth_tick: b.birth_tick,
                    radius_cells: b.radius_cells,
                    color: b.color,
                    style: b.spark_style,
                }
            })
            .collect();

        for PendingBlastSparks {
            id: blast_id,
            pos,
            birth_tick,
            radius_cells,
            color,
            style,
        } in pending
        {
            let initial_age = ((sim_tick_f - birth_tick) / 30.0).max(0.0);
            let burst_count = (18 + (radius_cells * 4.5) as usize).clamp(18, 32);
            let mut rng =
                blast_id.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ u64::from(birth_tick.to_bits());
            let ground_y = pos[1] + 0.06;

            match style {
                SparkStyle::None => {}
                SparkStyle::Fire => {
                    if initial_age >= BLAST_SPARK_LIFETIME_MAX {
                        continue;
                    }
                    let gravity = 9.8f32;
                    let term = gravity / BLAST_SPARK_DRAG;

                    for _ in 0..burst_count {
                        let r_spd = rand_unit(&mut rng);
                        let r_life = rand_unit(&mut rng);
                        let r_az = rand_unit(&mut rng);
                        let r_vy = rand_unit(&mut rng);
                        let r_off = rand_unit(&mut rng);

                        let lifetime = BLAST_SPARK_LIFETIME_MIN
                            + r_life * (BLAST_SPARK_LIFETIME_MAX - BLAST_SPARK_LIFETIME_MIN);
                        if initial_age >= lifetime {
                            continue;
                        }

                        let az = r_az * core::f32::consts::TAU;
                        let horiz_speed = 2.6 + r_spd * 4.4;
                        let vx0 = az.cos() * horiz_speed + wind[0] * 0.5;
                        let vz0 = az.sin() * horiz_speed + wind[1] * 0.5;
                        let vy0 = 2.3 + r_vy * 3.5;

                        let r0 = 0.10 + r_off * 0.18;
                        let start_x = pos[0] + az.cos() * r0;
                        let start_y = pos[1] + 0.28 + r_off * 0.12;
                        let start_z = pos[2] + az.sin() * r0;

                        let drag = (-BLAST_SPARK_DRAG * initial_age).exp();
                        let decay_int = (1.0 - drag) / BLAST_SPARK_DRAG;
                        let px = start_x + vx0 * decay_int;
                        let mut py = start_y + (vy0 + term) * decay_int - term * initial_age;
                        let pz = start_z + vz0 * decay_int;
                        let mut vx = vx0 * drag;
                        let mut vy = (vy0 + term) * drag - term;
                        let mut vz = vz0 * drag;

                        if py < ground_y {
                            py = ground_y;
                            if vy < 0.0 {
                                vy = -vy * 0.32;
                                vx *= 0.65;
                                vz *= 0.65;
                            }
                        }

                        self.evict_for_event_spark();
                        #[cfg(test)]
                        let ember_id = self.alloc_ember_id();
                        self.embers.push(ActiveEmber {
                            #[cfg(test)]
                            id: ember_id,
                            pos: [px, py, pz],
                            vel: [vx, vy, vz],
                            color,
                            age: initial_age,
                            lifetime,
                            base_radius: 0.015 + r_vy * 0.011,
                            streak_scale: 0.62,
                            seed: r_az * core::f32::consts::TAU,
                            kind: EmberKind::BlastSpark,
                            gravity,
                            swirl_amp: 0.0,
                            swirl_freq: 0.0,
                            ground_y,
                            opacity_scale: 1.0,
                        });
                    }
                }
                SparkStyle::Electric => {
                    if initial_age >= ELECTRIC_SPARK_LIFETIME_MAX {
                        continue;
                    }
                    for _ in 0..burst_count {
                        self.spawn_electric_spark_with_rng(
                            &mut rng,
                            pos,
                            color,
                            ground_y,
                            (4.5, 9.5),
                            Some(initial_age),
                        );
                    }
                }
                SparkStyle::Arcane => {
                    if initial_age >= ARCANE_MOTE_LIFETIME_MAX {
                        continue;
                    }
                    for _ in 0..burst_count {
                        self.spawn_arcane_mote_with_rng(
                            &mut rng,
                            pos,
                            color,
                            wind,
                            ground_y,
                            (2.2, 5.2),
                            (0.9, 2.8),
                            Some(initial_age),
                        );
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_rising_ember(
        &mut self,
        kind: EmberKind,
        origin: [f32; 3],
        color: [f32; 3],
        spread_radius: f32,
        wind: [f32; 2],
        opacity_scale: f32,
        lifetime_scale: f32,
        initial_phase_01: Option<f32>,
    ) {
        if self.embers.len() >= MAX_FIRE_EMBERS {
            return;
        }
        let r0 = rand_unit(&mut self.rng_state);
        let r1 = rand_unit(&mut self.rng_state);
        let r2 = rand_unit(&mut self.rng_state);
        let r3 = rand_unit(&mut self.rng_state);
        let r4 = rand_unit(&mut self.rng_state);
        let r5 = rand_unit(&mut self.rng_state);
        let r6 = rand_unit(&mut self.rng_state);

        let (
            lifetime,
            rise_speed,
            base_radius,
            streak_scale,
            swirl_amp,
            swirl_freq,
            wind_scale,
            y_off,
        ) = match kind {
            EmberKind::GroundFlame => (
                (1.45 + r0 * 1.25) * lifetime_scale,
                1.05 + r1 * 0.95,
                0.019 + r2 * 0.012,
                0.38,
                0.26 + r3 * 0.30,
                2.6 + r4 * 2.0,
                0.85,
                0.14,
            ),
            EmberKind::Torch => (
                (1.35 + r0 * 1.05) * lifetime_scale,
                0.80 + r1 * 0.65,
                0.024 + r2 * 0.015,
                0.42,
                0.18 + r3 * 0.20,
                2.4 + r4 * 1.8,
                0.70,
                0.10,
            ),
            EmberKind::BlastSpark | EmberKind::ElectricSpark | EmberKind::ArcaneMote => return,
        };

        let angle = r5 * core::f32::consts::TAU;
        let seed = r6 * core::f32::consts::TAU;
        let age = initial_phase_01.map_or(0.0, |p| p * lifetime);

        let start_x = origin[0] + angle.cos() * spread_radius;
        let start_y = origin[1] + y_off;
        let start_z = origin[2] + angle.sin() * spread_radius;

        let freq_z = swirl_freq * 0.87;
        let dx = if age > 0.0 {
            wind[0] * wind_scale * age
                + ((age * swirl_freq + seed).sin() - seed.sin()) * (swirl_amp / swirl_freq)
        } else {
            0.0
        };
        let dz = if age > 0.0 {
            wind[1] * wind_scale * age
                + (-(age * freq_z + seed + 1.57).cos() + (seed + 1.57).cos())
                    * (swirl_amp * 0.78 / freq_z)
        } else {
            0.0
        };
        let vx = wind[0] * wind_scale + (age * swirl_freq + seed).cos() * swirl_amp;
        let vz = wind[1] * wind_scale + (age * freq_z + seed + 1.57).sin() * swirl_amp * 0.78;

        #[cfg(test)]
        let ember_id = self.alloc_ember_id();
        self.embers.push(ActiveEmber {
            #[cfg(test)]
            id: ember_id,
            pos: [start_x + dx, start_y + rise_speed * age, start_z + dz],
            vel: [vx, rise_speed, vz],
            color,
            age,
            lifetime,
            base_radius,
            streak_scale,
            seed,
            kind,
            gravity: 0.0,
            swirl_amp,
            swirl_freq,
            ground_y: origin[1],
            opacity_scale,
        });
    }

    pub(super) fn spawn_projectile_trail_ember(
        &mut self,
        rng: &mut u64,
        src: &ActiveProjectileTrailSource,
        wind: [f32; 2],
        prewarm_phase_01: Option<f32>,
    ) {
        let phase = prewarm_phase_01.unwrap_or(0.0);
        match src.style {
            SparkStyle::None => {}
            SparkStyle::Fire => {
                if self.embers.len() >= MAX_FIRE_EMBERS {
                    return;
                }
                let lifetime = 0.34 + rand_unit(rng) * 0.30;
                let age = phase * lifetime;
                let backtrack = age.min(0.28);
                let origin = [
                    src.pos[0] - src.vel[0] * backtrack,
                    src.pos[1] - src.vel[1] * backtrack,
                    src.pos[2] - src.vel[2] * backtrack,
                ];
                let angle = rand_unit(rng) * core::f32::consts::TAU;
                let seed = rand_unit(rng) * core::f32::consts::TAU;
                let spread = 0.06 + rand_unit(rng) * 0.16;
                let rise_speed = 0.55 + rand_unit(rng) * 0.65;
                let swirl_amp = 0.22 + rand_unit(rng) * 0.24;
                let swirl_freq = 3.0 + rand_unit(rng) * 2.0;
                let freq_z = swirl_freq * 0.87;
                let dx = if age > 0.0 {
                    wind[0] * 0.85 * age
                        + ((age * swirl_freq + seed).sin() - seed.sin()) * (swirl_amp / swirl_freq)
                } else {
                    0.0
                };
                let dz = if age > 0.0 {
                    wind[1] * 0.85 * age
                        + (-(age * freq_z + seed + 1.57).cos() + (seed + 1.57).cos())
                            * (swirl_amp * 0.78 / freq_z)
                } else {
                    0.0
                };
                let vx = wind[0] * 0.85 + (age * swirl_freq + seed).cos() * swirl_amp;
                let vz = wind[1] * 0.85 + (age * freq_z + seed + 1.57).sin() * swirl_amp * 0.78;
                #[cfg(test)]
                let ember_id = self.alloc_ember_id();
                self.embers.push(ActiveEmber {
                    #[cfg(test)]
                    id: ember_id,
                    pos: [
                        origin[0] + angle.cos() * spread + dx,
                        origin[1] + rise_speed * age,
                        origin[2] + angle.sin() * spread + dz,
                    ],
                    vel: [vx, rise_speed, vz],
                    color: src.color,
                    age,
                    lifetime,
                    base_radius: 0.017 + rand_unit(rng) * 0.010,
                    streak_scale: 0.46,
                    seed,
                    kind: EmberKind::GroundFlame,
                    gravity: 0.0,
                    swirl_amp,
                    swirl_freq,
                    ground_y: origin[1] - 0.5,
                    opacity_scale: 0.92,
                });
            }
            SparkStyle::Arcane => {
                let initial_age = prewarm_phase_01.map(|p| p * 0.65);
                let backtrack = initial_age.unwrap_or(0.0).min(0.28);
                let origin = [
                    src.pos[0] - src.vel[0] * backtrack,
                    src.pos[1] - src.vel[1] * backtrack,
                    src.pos[2] - src.vel[2] * backtrack,
                ];
                self.spawn_arcane_mote_with_rng(
                    rng,
                    origin,
                    src.color,
                    wind,
                    origin[1] - 0.6,
                    (0.5, 1.6),
                    (0.2, 0.9),
                    initial_age,
                );
            }
            SparkStyle::Electric => {
                let initial_age = prewarm_phase_01.map(|p| p * ELECTRIC_SPARK_LIFETIME_MAX);
                let backtrack = initial_age.unwrap_or(0.0).min(0.18);
                let origin = [
                    src.pos[0] - src.vel[0] * backtrack,
                    src.pos[1] - src.vel[1] * backtrack,
                    src.pos[2] - src.vel[2] * backtrack,
                ];
                self.spawn_electric_spark_with_rng(
                    rng,
                    origin,
                    src.color,
                    origin[1] - 0.6,
                    (2.8, 5.8),
                    initial_age,
                );
            }
        }
    }
}
