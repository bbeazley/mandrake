use std::collections::HashMap;
use std::f32::consts::{PI, TAU};

use mandrake_common::FourCC;
use mandrake_m3_render::{
    EnhancedFireKind, FireSparkInstance, FireVolumeInstance, GroundFireCardInstance, LpgrGroup,
    LpgrGroupState, SpriDef, VOLUME_KIND_EXPLOSION, VOLUME_KIND_FIREBALL, VOLUME_KIND_FLAME,
    VOLUME_KIND_FLAME_CROWN, VOLUME_KIND_MAGIC_BLAST, VOLUME_KIND_RIBBON, VOLUME_KIND_SMOKE,
    classify_fire_sprite,
};
use mandrake_m3_sim::M3FireCellSnapshot;

use super::skmd::m3_fixed_f32_to_world;

pub(super) struct EnhancedFireSink<'a> {
    pub(super) ground_cards: &'a mut Vec<GroundFireCardInstance>,
    pub(super) volumes: &'a mut Vec<FireVolumeInstance>,
    pub(super) sparks: &'a mut Vec<FireSparkInstance>,
    pub(super) t_sec: f32,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct AirborneFireBrand {
    pub(super) world_pos: [f32; 3],
    pub(super) world_vel: [f32; 3],
    pub(super) speed: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct FireballMotion {
    pub(super) head_pos: [f32; 3],
    pub(super) travel_dir: [f32; 3],
    pub(super) speed: f32,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum GroundFireMotionState {
    Static,
    Airborne(AirborneFireBrand),
    Landed {
        elapsed_ticks: f32,
        just_landed: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct GroundFireBirth {
    pub(super) birth_t: f32,
    pub(super) spread_from: Option<(i16, i16)>,
}

fn hash_f32(seed: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x9e37_79b9) ^ 0x85eb_ca6b;
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x & 0x00ff_ffff) as f32 / 16_777_216.0
}

#[allow(clippy::too_many_arguments)]
fn emit_rising_embers(
    origin: [f32; 3],
    radius: f32,
    height: f32,
    count: usize,
    t_sec: f32,
    seed: u32,
    fade: f32,
    sparks: &mut Vec<FireSparkInstance>,
) {
    if fade <= 1e-3 {
        return;
    }
    for i in 0..count {
        let s0 = seed.wrapping_add((i as u32).wrapping_mul(7919));
        let cycle = 1.1 + hash_f32(s0 ^ 1) * 1.1;
        let phase = (t_sec / cycle + hash_f32(s0 ^ 2)).fract();
        let angle = hash_f32(s0 ^ 3) * TAU + phase * 3.8 + (hash_f32(s0 ^ 4) - 0.5) * 2.0;
        let spread = radius * (0.25 + phase * 1.15) * (0.4 + 0.6 * hash_f32(s0 ^ 5));
        let y = origin[1] + phase * height * 1.55;
        let x = origin[0] + angle.cos() * spread;
        let z = origin[2] + angle.sin() * spread;

        let vy = height / cycle;
        let vx = -angle.sin() * spread * 1.2;
        let vz = angle.cos() * spread * 1.2;
        let alpha = (phase * 6.0).min(1.0) * (1.0 - phase).powf(1.4) * fade * 0.9;
        let temp = (1.0 - phase * 0.85).clamp(0.1, 1.0);
        sparks.push(FireSparkInstance {
            pos_size: [x, y, z, 0.020 + hash_f32(s0 ^ 6) * 0.018],
            vel_temp: [vx, vy, vz, temp],
            alpha_stretch: [alpha, 0.45, hash_f32(s0 ^ 7), 0.0],
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_explosion_sparks(
    origin: [f32; 3],
    blast_radius: f32,
    radius_scale: f32,
    age_norm: f32,
    count: usize,
    seed: u32,
    fade: f32,
    sparks: &mut Vec<FireSparkInstance>,
) {
    if fade <= 1e-3 || age_norm >= 0.98 {
        return;
    }
    let t = age_norm * 1.25;
    let eff_radius = blast_radius * radius_scale;
    // Scale gravity with radius_scale so tighter bursts keep a lively ballistic arc instead of dropping straight into the ground.
    let gravity = 5.4 * radius_scale.clamp(0.45, 1.0);
    let drag = (-t * 1.35).exp();
    for i in 0..count {
        let s0 = seed.wrapping_add((i as u32).wrapping_mul(10_472));
        let az = hash_f32(s0 ^ 1) * TAU;
        let elev = 0.12 + hash_f32(s0 ^ 2) * 1.22;
        let speed = eff_radius * (1.8 + hash_f32(s0 ^ 3) * 2.6);
        let dir = [az.cos() * elev.cos(), elev.sin(), az.sin() * elev.cos()];
        // Analytic dragged ballistic arc matching the explosion expansion window.
        let disp_t = (1.0 - drag) / 1.35;
        let x = origin[0] + dir[0] * speed * disp_t;
        let y = (origin[1] + 0.18 * radius_scale + dir[1] * speed * disp_t - 0.5 * gravity * t * t)
            .max(origin[1] - 0.08);
        let z = origin[2] + dir[2] * speed * disp_t;

        let vx = dir[0] * speed * drag;
        let vy = dir[1] * speed * drag - gravity * t;
        let vz = dir[2] * speed * drag;

        let life = (1.0 - age_norm / (0.55 + hash_f32(s0 ^ 4) * 0.55)).clamp(0.0, 1.0);
        if life <= 0.01 {
            continue;
        }
        let temp = (life * 0.9 + 0.1).clamp(0.1, 1.0);
        let alpha = life.powf(0.8) * fade * 1.15;
        sparks.push(FireSparkInstance {
            pos_size: [x, y, z, 0.028 + hash_f32(s0 ^ 5) * 0.026],
            vel_temp: [vx, vy, vz, temp],
            alpha_stretch: [alpha, 0.55, hash_f32(s0 ^ 6), 0.0],
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_warlock_fire_globs(
    origin: [f32; 3],
    blast_age: f32,
    arc_ticks: f32,
    size_scale: f32,
    is_full_warlock: bool,
    seed: u32,
    fade: f32,
    sparks: &mut Vec<FireSparkInstance>,
) {
    if fade <= 1e-3 || blast_age >= 0.98 {
        return;
    }
    let glob_count = if is_full_warlock { 20usize } else { 8usize };
    let ember_count = if is_full_warlock { 14usize } else { 6usize };
    let max_r = if is_full_warlock {
        2.55 * size_scale
    } else {
        1.20 * size_scale
    };
    let t = blast_age * (arc_ticks / 30.0);
    let drag_k = 1.15f32;
    let gravity = 7.2f32;
    let spawn_in = smoothstep_f32(0.0, 0.04, blast_age);

    let eval_arc = |dir_x: f32, dir_z: f32, h_spd: f32, v_spd: f32, t_eval: f32| {
        let drag = (-t_eval * drag_k).exp();
        let disp_t = (1.0 - drag) / drag_k;
        let x = origin[0] + dir_x * h_spd * disp_t;
        let y = (origin[1] + 0.16 + v_spd * disp_t - 0.5 * gravity * t_eval * t_eval)
            .max(origin[1] + 0.05);
        let z = origin[2] + dir_z * h_spd * disp_t;
        let vx = dir_x * h_spd * drag;
        let vy = v_spd * drag - gravity * t_eval;
        let vz = dir_z * h_spd * drag;
        ([x, y, z], [vx, vy, vz])
    };

    for i in 0..glob_count {
        let s0 = seed.wrapping_add((i as u32 + 1).wrapping_mul(11_471));
        let az = (i as f32) * (TAU / glob_count as f32)
            + (hash_f32(s0 ^ 1) - 0.5) * (TAU / glob_count as f32) * 0.75
            + hash_f32(seed ^ 0x55aa) * TAU;
        let elev = 0.24 + hash_f32(s0 ^ 2) * 0.68;
        let h_spd = (max_r / 0.48) * (0.74 + hash_f32(s0 ^ 3) * 0.48);
        let v_spd = h_spd * elev.tan().clamp(0.28, 1.18);
        let dir_x = az.cos();
        let dir_z = az.sin();

        let life = (1.0 - blast_age / (0.64 + hash_f32(s0 ^ 4) * 0.34)).clamp(0.0, 1.0);
        if life <= 0.01 {
            continue;
        }
        let (pos, vel) = eval_arc(dir_x, dir_z, h_spd, v_spd, t);
        let glob_size = (0.155 + hash_f32(s0 ^ 5) * 0.095)
            * if is_full_warlock { 1.0 } else { 0.60 }
            * (0.52 + 0.56 * life);
        let temp = (0.24 + life * 0.74).clamp(0.18, 0.98);
        let alpha = spawn_in * life.powf(0.75) * fade * 0.96;
        sparks.push(FireSparkInstance {
            pos_size: [pos[0], pos[1], pos[2], glob_size],
            vel_temp: [vel[0], vel[1], vel[2], temp],
            alpha_stretch: [alpha, 0.10, hash_f32(s0 ^ 6), 1.0],
        });

        if i < ember_count && t > 0.025 {
            let t_trail = (t - (0.045 + hash_f32(s0 ^ 7) * 0.045)).max(0.0);
            let (mut epos, evel) = eval_arc(dir_x, dir_z, h_spd * 0.94, v_spd * 0.96, t_trail);
            let jitter_r = 0.08 + blast_age * 0.16;
            epos[0] += (hash_f32(s0 ^ 8) - 0.5) * jitter_r;
            epos[1] += 0.04 + hash_f32(s0 ^ 9) * 0.10;
            epos[2] += (hash_f32(s0 ^ 10) - 0.5) * jitter_r;
            let ember_alpha = spawn_in * life.powf(0.95) * fade * 0.95;
            sparks.push(FireSparkInstance {
                pos_size: [
                    epos[0],
                    epos[1],
                    epos[2],
                    (0.028 + hash_f32(s0 ^ 11) * 0.018) * if is_full_warlock { 1.0 } else { 0.75 },
                ],
                vel_temp: [
                    evel[0] * 0.72,
                    evel[1] * 0.72 + 0.45,
                    evel[2] * 0.72,
                    (temp * 0.92).clamp(0.22, 0.96),
                ],
                alpha_stretch: [ember_alpha, 0.48, hash_f32(s0 ^ 12), 0.0],
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_warlock_magic_blast(
    group: &LpgrGroup,
    origin_world: [f32; 3],
    scale_factor: f32,
    group_age: f32,
    alpha: f32,
    seed_u32: u32,
    seed_f: f32,
    fade: f32,
    volumes: &mut Vec<FireVolumeInstance>,
    sparks: &mut Vec<FireSparkInstance>,
) {
    let is_full_warlock = group.def.scale_base >= 1000 || scale_factor >= 3.0;
    let elapsed_ticks = ((group.total_ticks as f32 - 1.0) + alpha.clamp(0.0, 1.0)).max(0.0);
    let arc_ticks = if is_full_warlock { 25.0 } else { 18.0 };
    let blast_age = (elapsed_ticks / arc_ticks)
        .max(group_age * 1.04)
        .clamp(0.0, 1.0);
    let size_scale = if is_full_warlock {
        (0.95 + (scale_factor - 3.0) * 0.03).clamp(0.95, 1.15)
    } else {
        (0.46 + scale_factor * 0.14).clamp(0.42, 0.72)
    };

    if fade > 1e-4 && blast_age < 0.98 {
        let expand = blast_age.powf(0.46);
        let core_r = (0.46 + 1.18 * expand) * size_scale;
        let hero_y = origin_world[1] + (0.14 + blast_age * 0.38) * size_scale;
        let hero_ax = 0.94 + hash_f32(seed_u32 ^ 0x1111) * 0.14;
        let hero_az = 0.94 + hash_f32(seed_u32 ^ 0x2222) * 0.14;
        let hero_ay = 0.84 + blast_age * 0.30;

        volumes.push(FireVolumeInstance {
            center_kind: [
                origin_world[0],
                hero_y,
                origin_world[2],
                VOLUME_KIND_MAGIC_BLAST,
            ],
            extents_age: [
                core_r * hero_ax,
                core_r * hero_ay,
                core_r * hero_az,
                blast_age,
            ],
            lean_seed: [0.0, 1.0, 0.0, seed_f],
            params: [1.85, 1.0, 1.08, fade],
        });

        struct MagicPlumeProfile {
            r_mult: f32,
            spread_mult: f32,
            ax: f32,
            ay: f32,
            age_mult: f32,
            elev_min: f32,
            elev_span: f32,
            rise_mult: f32,
        }
        const PLUME_PROFILES: [MagicPlumeProfile; 7] = [
            MagicPlumeProfile {
                r_mult: 0.60,
                spread_mult: 0.44,
                ax: 0.96,
                ay: 1.26,
                age_mult: 1.04,
                elev_min: 0.56,
                elev_span: 0.36,
                rise_mult: 0.92,
            },
            MagicPlumeProfile {
                r_mult: 0.50,
                spread_mult: 0.56,
                ax: 0.90,
                ay: 1.32,
                age_mult: 1.08,
                elev_min: 0.48,
                elev_span: 0.38,
                rise_mult: 1.05,
            },
            MagicPlumeProfile {
                r_mult: 0.58,
                spread_mult: 0.72,
                ax: 1.10,
                ay: 1.04,
                age_mult: 1.06,
                elev_min: 0.06,
                elev_span: 0.24,
                rise_mult: 0.46,
            },
            MagicPlumeProfile {
                r_mult: 0.54,
                spread_mult: 0.82,
                ax: 0.98,
                ay: 1.14,
                age_mult: 1.10,
                elev_min: 0.14,
                elev_span: 0.26,
                rise_mult: 0.56,
            },
            MagicPlumeProfile {
                r_mult: 0.48,
                spread_mult: 0.92,
                ax: 1.12,
                ay: 1.00,
                age_mult: 1.14,
                elev_min: 0.04,
                elev_span: 0.22,
                rise_mult: 0.42,
            },
            MagicPlumeProfile {
                r_mult: 0.44,
                spread_mult: 1.00,
                ax: 0.94,
                ay: 1.18,
                age_mult: 1.18,
                elev_min: 0.18,
                elev_span: 0.28,
                rise_mult: 0.62,
            },
            MagicPlumeProfile {
                r_mult: 0.38,
                spread_mult: 1.08,
                ax: 1.06,
                ay: 1.10,
                age_mult: 1.22,
                elev_min: 0.08,
                elev_span: 0.26,
                rise_mult: 0.50,
            },
        ];
        let spread_growth = blast_age.powf(0.50);
        for (pi, prof) in PLUME_PROFILES.iter().enumerate() {
            let s0 = seed_u32.wrapping_add((pi as u32 + 1) * 2311);
            let l_age =
                (blast_age * prof.age_mult * (1.0 + hash_f32(s0 ^ 4) * 0.06)).clamp(0.0, 1.0);
            if l_age >= 0.97 {
                continue;
            }
            let az = seed_f * TAU + (pi as f32) * (TAU / 5.0) + (hash_f32(s0 ^ 1) - 0.5) * 0.75;
            let elev = prof.elev_min + hash_f32(s0 ^ 2) * prof.elev_span;
            let lr = core_r * prof.r_mult * (0.88 + hash_f32(s0 ^ 3) * 0.26);
            let dist = (0.28 + 0.98 * spread_growth)
                * prof.spread_mult
                * size_scale
                * (0.86 + hash_f32(s0 ^ 6) * 0.28);
            let az_aspect = 0.90 + hash_f32(s0 ^ 7) * 0.22;
            let dx = az.cos() * elev.cos();
            let dy = elev.sin();
            let dz = az.sin() * elev.cos();
            volumes.push(FireVolumeInstance {
                center_kind: [
                    origin_world[0] + dx * dist,
                    hero_y + dy * dist * 0.66 + blast_age * 0.34 * prof.rise_mult * size_scale,
                    origin_world[2] + dz * dist,
                    VOLUME_KIND_MAGIC_BLAST,
                ],
                extents_age: [lr * prof.ax, lr * prof.ay, lr * az_aspect, l_age],
                lean_seed: [dx * 0.85, dy * 0.85 + 0.55, dz * 0.85, hash_f32(s0 ^ 5)],
                params: [
                    1.38 * (0.86 + prof.r_mult * 0.30),
                    0.35,
                    1.00 + prof.r_mult * 0.10,
                    fade * (0.82 + prof.r_mult * 0.26).min(0.95),
                ],
            });
        }
    }

    if is_full_warlock && fade > 1e-4 {
        let crown_age = (elapsed_ticks / 22.0).max(group_age * 1.06).clamp(0.0, 1.0);
        if crown_age < 0.99 {
            let ring_radius = 0.28 + crown_age.powf(0.82) * 1.87;
            let band_thickness = 0.28 - crown_age * 0.06;
            let crown_height = (1.06 + crown_age * 0.14) * size_scale.clamp(0.95, 1.10);
            let skirt = 0.16;
            let box_h = crown_height + skirt;
            let flare_out = 0.26;
            let box_r = ring_radius + flare_out + band_thickness * 1.50 + 0.12;
            let crown_in = smoothstep_f32(0.0, 0.08, crown_age);
            let crown_out = (1.0 - smoothstep_f32(0.28, 0.98, crown_age)).powf(1.25);
            let crown_fade = fade * crown_in * crown_out;
            if crown_fade > 1e-4 {
                volumes.push(FireVolumeInstance {
                    center_kind: [
                        origin_world[0],
                        origin_world[1] - skirt,
                        origin_world[2],
                        VOLUME_KIND_FLAME_CROWN,
                    ],
                    extents_age: [box_r, box_h, box_r, crown_age],
                    lean_seed: [ring_radius, band_thickness, skirt / box_h, seed_f],
                    params: [1.50, 0.78, flare_out, crown_fade],
                });
            }
        }
    }

    emit_warlock_fire_globs(
        origin_world,
        blast_age,
        arc_ticks,
        size_scale,
        is_full_warlock,
        seed_u32,
        fade,
        sparks,
    );
}

fn smoothstep_f32(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn keep_smoke_particle(birth_index: u32, max_puffs: usize, initial_target_count: i32) -> bool {
    let k = max_puffs.max(1) as u64;
    let n = (initial_target_count.max(1) as u64).max(k);
    let i = u64::from(birth_index);
    (i * k).div_ceil(n) != ((i + 1) * k).div_ceil(n)
}

fn effective_group_fade(group: &LpgrGroup, alpha: f32) -> f32 {
    let mut fade = group.group_fade.clamp(0.0, 1.0);
    if group.state == LpgrGroupState::FadeOut && group.fade_out_ticks > 0 {
        let denom = (group.fade_out_ticks - 1).max(1) as f32;
        let t = ((group.state_ticks as f32 - 1.0 + alpha.clamp(0.0, 1.0)).max(0.0) / denom)
            .clamp(0.0, 1.0);
        let smooth_out = (1.0 - t) * (1.0 - t);
        fade = fade.min(smooth_out);
    }
    fade
}

fn emit_airborne_fire_brand(
    brand: AirborneFireBrand,
    t_sec: f32,
    seed: u32,
    fade: f32,
    volumes: &mut Vec<FireVolumeInstance>,
    sparks: &mut Vec<FireSparkInstance>,
) {
    if fade <= 1e-3 {
        return;
    }
    let p = brand.world_pos;
    let vel = if brand.speed > 0.15 {
        brand.world_vel
    } else {
        [0.0, 2.2, 0.0]
    };
    let speed = len3(vel).max(0.15);
    let head_size = 0.052 + hash_f32(seed ^ 0x101) * 0.012;
    let head_temp = 0.94 + hash_f32(seed ^ 0x202) * 0.06;
    sparks.push(FireSparkInstance {
        pos_size: [p[0], p[1], p[2], head_size],
        vel_temp: [vel[0], vel[1], vel[2], head_temp],
        alpha_stretch: [1.35 * fade, 0.72, hash_f32(seed ^ 0x303), 0.0],
    });

    let tail_dir = normalize3(
        [-vel[0] / speed, -vel[1] / speed + 0.10, -vel[2] / speed],
        [0.0, 1.0, 0.0],
    );
    let up_ref = if tail_dir[1].abs() > 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let perp_a = normalize3(
        [
            tail_dir[1] * up_ref[2] - tail_dir[2] * up_ref[1],
            tail_dir[2] * up_ref[0] - tail_dir[0] * up_ref[2],
            tail_dir[0] * up_ref[1] - tail_dir[1] * up_ref[0],
        ],
        [1.0, 0.0, 0.0],
    );
    let perp_b = [
        tail_dir[1] * perp_a[2] - tail_dir[2] * perp_a[1],
        tail_dir[2] * perp_a[0] - tail_dir[0] * perp_a[2],
        tail_dir[0] * perp_a[1] - tail_dir[1] * perp_a[0],
    ];

    for i in 0..3u32 {
        let s0 = seed.wrapping_add((i + 1).wrapping_mul(6_151));
        let frac = (i as f32 + 1.0) / 3.0;
        let dist_back = (0.09 + frac * 0.24) * (0.85 + hash_f32(s0 ^ 1) * 0.30);
        let swirl = t_sec * 11.0 + hash_f32(s0 ^ 2) * TAU + (i as f32) * 2.1;
        let jitter_r = 0.018 + frac * 0.036;
        let fx = p[0]
            + tail_dir[0] * dist_back
            + (perp_a[0] * swirl.cos() + perp_b[0] * swirl.sin()) * jitter_r;
        let fy = p[1]
            + tail_dir[1] * dist_back
            + (perp_a[1] * swirl.cos() + perp_b[1] * swirl.sin()) * jitter_r;
        let fz = p[2]
            + tail_dir[2] * dist_back
            + (perp_a[2] * swirl.cos() + perp_b[2] * swirl.sin()) * jitter_r;
        let f_size = (0.030 - frac * 0.011).max(0.015);
        let f_temp = (0.84 - frac * 0.40).clamp(0.28, 0.92);
        let f_alpha = (1.0 - frac * 0.52) * fade * 0.95;
        sparks.push(FireSparkInstance {
            pos_size: [fx, fy, fz, f_size],
            vel_temp: [vel[0] * 0.65, vel[1] * 0.65 + 0.30, vel[2] * 0.65, f_temp],
            alpha_stretch: [f_alpha, 0.52, hash_f32(s0 ^ 3), 0.0],
        });
    }

    let tail_len = (brand.speed * 0.042).clamp(0.16, 0.34);
    let pos_a = add3(p, scale3(tail_dir, 0.02));
    let pos_b = add3(pos_a, scale3(tail_dir, tail_len));
    push_flame_ribbon_segment(
        pos_a,
        pos_b,
        0.0,
        1.0,
        0.038,
        2.25,
        1.06,
        fade * 0.92,
        volumes,
    );
}

fn emit_landing_scatter_sparks(
    origin: [f32; 3],
    landed_elapsed_ticks: f32,
    seed: u32,
    fade: f32,
    sparks: &mut Vec<FireSparkInstance>,
) {
    const LANDING_SCATTER_TICKS: f32 = 6.0;
    if fade <= 1e-3 || landed_elapsed_ticks < 0.0 || landed_elapsed_ticks >= LANDING_SCATTER_TICKS {
        return;
    }
    let age_norm = (landed_elapsed_ticks / LANDING_SCATTER_TICKS).clamp(0.0, 1.0);
    let t = (age_norm + 0.08) * 0.24;
    let gravity = 6.5;
    for i in 0..4u32 {
        let s0 = seed.wrapping_add((i + 1).wrapping_mul(8_191));
        let az = hash_f32(s0 ^ 1) * TAU + (i as f32) * (TAU / 4.0);
        let elev = 0.36 + hash_f32(s0 ^ 2) * 0.54;
        let spd = 1.6 + hash_f32(s0 ^ 3) * 1.2;
        let dx = az.cos() * elev.cos();
        let dy = elev.sin();
        let dz = az.sin() * elev.cos();
        let x = origin[0] + dx * (0.04 + spd * t);
        let y = (origin[1] + 0.05 + dy * spd * t - 0.5 * gravity * t * t).max(origin[1] + 0.02);
        let z = origin[2] + dz * (0.04 + spd * t);
        let vx = dx * spd;
        let vy = dy * spd - gravity * t;
        let vz = dz * spd;
        let temp = (0.86 - age_norm * 0.48).clamp(0.28, 0.88);
        let alpha = (1.0 - age_norm).powf(1.1) * fade * 1.20;
        let size = 0.024 + hash_f32(s0 ^ 4) * 0.010;
        sparks.push(FireSparkInstance {
            pos_size: [x, y, z, size],
            vel_temp: [vx, vy, vz, temp],
            alpha_stretch: [alpha, 0.48, hash_f32(s0 ^ 5), 0.0],
        });
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn collect_lpgr_enhanced_fire(
    sprite_tag: FourCC,
    group: &LpgrGroup,
    spri: Option<&SpriDef>,
    mesh: &mandrake_tag::mesh::MeshTag,
    alpha: f32,
    t_sec: f32,
    seed_u32: u32,
    ground_motion: GroundFireMotionState,
    fireball_motion: Option<FireballMotion>,
    ground_cards: &mut Vec<GroundFireCardInstance>,
    volumes: &mut Vec<FireVolumeInstance>,
    sparks: &mut Vec<FireSparkInstance>,
) -> bool {
    let Some(kind) = classify_fire_sprite(sprite_tag.0) else {
        return false;
    };
    if group.state == LpgrGroupState::Dead || group.extinguished || group.particles.is_empty() {
        return true;
    }

    let fade = effective_group_fade(group, alpha);
    if fade <= 1e-4 {
        return true;
    }

    let origin_world = m3_fixed_f32_to_world(
        mesh,
        group.origin_fixed[0] as f32,
        group.origin_fixed[1] as f32,
        group.origin_fixed[2] as f32,
    );
    let scale_factor = (f32::from(group.def.scale_base.max(32)) / 256.0).clamp(0.2, 8.0);
    let init_rad = group.def.initial_radius_base.max(0) as f32 / 512.0;
    let seed_f = hash_f32(seed_u32);

    let mut avg_pos = [0.0f32; 3];
    let n = group.particles.len() as f32;

    for p in &group.particles {
        let cur = p.world_fixed();
        let prev = p.prev_world_fixed;
        let ix = prev[0] as f32 + (cur[0] - prev[0]) as f32 * alpha;
        let iy = prev[1] as f32 + (cur[1] - prev[1]) as f32 * alpha;
        let iz = prev[2] as f32 + (cur[2] - prev[2]) as f32 * alpha;
        let wp = m3_fixed_f32_to_world(mesh, ix, iy, iz);
        avg_pos[0] += wp[0];
        avg_pos[1] += wp[1];
        avg_pos[2] += wp[2];
    }
    avg_pos[0] /= n;
    avg_pos[1] /= n;
    avg_pos[2] /= n;
    let group_age = group.group_life_progress(spri, alpha);

    match kind {
        EnhancedFireKind::TorchFlame => {
            let r = (0.08 + scale_factor * 0.14).clamp(0.13, 0.38);
            let h = (r * 2.86).clamp(0.40, 1.18);
            let lean_x = ((avg_pos[0] - origin_world[0]) * 1.9).clamp(-0.65, 0.65);
            let lean_z = ((avg_pos[2] - origin_world[2]) * 1.9).clamp(-0.65, 0.65);
            let base = [origin_world[0], origin_world[1] + 0.01, origin_world[2]];
            volumes.push(FireVolumeInstance {
                center_kind: [base[0], base[1], base[2], VOLUME_KIND_FLAME],
                extents_age: [r, h, r, 0.0],
                lean_seed: [lean_x, 0.0, lean_z, seed_f],
                params: [2.05, 0.22, 1.04, fade],
            });
            emit_rising_embers(base, r * 0.48, h * 0.90, 5, t_sec, seed_u32, fade, sparks);
        }
        EnhancedFireKind::CampfireFlame => {
            let r = (0.42 * scale_factor.sqrt()).clamp(0.36, 0.88);
            let h = r * 2.45;
            let base = [origin_world[0], origin_world[1] + 0.04, origin_world[2]];
            volumes.push(FireVolumeInstance {
                center_kind: [base[0], base[1], base[2], VOLUME_KIND_FLAME],
                extents_age: [r, h, r, 0.0],
                lean_seed: [0.0, 0.0, 0.0, seed_f],
                params: [2.50, 0.42, 1.08, fade],
            });
            for sub in 0..2u32 {
                let ang = seed_f * TAU + (sub as f32) * PI + 0.7;
                let off = r * 0.28;
                volumes.push(FireVolumeInstance {
                    center_kind: [
                        base[0] + ang.cos() * off,
                        base[1],
                        base[2] + ang.sin() * off,
                        VOLUME_KIND_FLAME,
                    ],
                    extents_age: [r * 0.72, h * 0.80, r * 0.72, 0.0],
                    lean_seed: [
                        ang.cos() * 0.12,
                        0.0,
                        ang.sin() * 0.12,
                        hash_f32(seed_u32 ^ (sub + 11)),
                    ],
                    params: [2.02, 0.28, 1.02, fade],
                });
            }
            emit_rising_embers(base, r * 0.65, h * 1.15, 8, t_sec, seed_u32, fade, sparks);
        }
        EnhancedFireKind::GroundFlame => {
            if let GroundFireMotionState::Airborne(brand) = ground_motion {
                emit_airborne_fire_brand(brand, t_sec, seed_u32, fade, volumes, sparks);
                return true;
            }
            let (grow_elapsed_ticks, just_landed) = match ground_motion {
                GroundFireMotionState::Static => (None, false),
                GroundFireMotionState::Landed {
                    elapsed_ticks,
                    just_landed,
                } => (Some(elapsed_ticks), just_landed),
                GroundFireMotionState::Airborne(_) => unreachable!(),
            };
            if just_landed && let Some(elapsed) = grow_elapsed_ticks {
                emit_landing_scatter_sparks(origin_world, elapsed, seed_u32, fade, sparks);
            }
            let grow_ticks = if group.def.fade_in_base > 0 {
                f32::from(group.def.fade_in_base).clamp(22.0, 28.0)
            } else {
                24.0
            };
            let (die_s, die_fade) = if group.state == LpgrGroupState::FadeOut {
                (smoothstep_f32(0.0, 1.0, fade.sqrt()), fade.powf(0.75))
            } else {
                (1.0, fade)
            };
            let sub_grow = |delay_frac: f32| -> (f32, f32) {
                let Some(elapsed) = grow_elapsed_ticks else {
                    return (1.0, 1.0);
                };
                let delay = grow_ticks * delay_frac;
                let dur = (grow_ticks * (1.0 - delay_frac)).max(12.0);
                let local_t = ((elapsed - delay) / dur).clamp(0.0, 1.0);
                let g = smoothstep_f32(0.0, 1.0, local_t);
                (g, g.powf(0.65))
            };
            if init_rad > 0.65 {
                let step = (group.particles.len() / 8).max(1);
                for (pi, p) in group.particles.iter().step_by(step).take(8).enumerate() {
                    let delay_frac = [0.0, 0.16, 0.30, 0.44][pi % 4];
                    let (grow_s, grow_fade) = sub_grow(delay_frac);
                    let life_s = grow_s * die_s;
                    let fade_eff = die_fade * grow_fade;
                    if fade_eff <= 1e-3 {
                        continue;
                    }
                    let cur = p.world_fixed();
                    let wp =
                        m3_fixed_f32_to_world(mesh, cur[0] as f32, cur[1] as f32, cur[2] as f32);
                    let p_seed = seed_u32.wrapping_add(pi as u32 * 97);
                    let w_base =
                        (0.70 * scale_factor.sqrt() * (0.85 + hash_f32(p_seed ^ 1) * 0.32))
                            .clamp(0.50, 1.35);
                    let h_base = w_base * (0.90 + hash_f32(p_seed ^ 2) * 0.36);
                    let w = w_base * (0.16 + 0.84 * life_s);
                    let h = h_base * (0.08 + 0.92 * life_s);
                    let lean_x = (hash_f32(p_seed ^ 3) - 0.5) * 0.28;
                    let lean_z = (hash_f32(p_seed ^ 4) - 0.5) * 0.28;
                    let flip = if (p_seed & 1) == 0 { 1.0 } else { -1.0 };
                    let layer_base = hash_f32(p_seed ^ 5) * 5.0;
                    let intensity = 0.68 + hash_f32(p_seed ^ 6) * 0.24;
                    ground_cards.push(GroundFireCardInstance {
                        base_width: [wp[0], wp[1] - 0.08 * life_s, wp[2], w],
                        height_lean_seed: [h, lean_x, lean_z, hash_f32(p_seed)],
                        layer_flip_int_fade: [layer_base, flip, intensity, fade_eff],
                    });
                }
            } else {
                let w_base = ((0.68 + init_rad * 0.52) * scale_factor.sqrt()).clamp(0.52, 1.38);
                let h_base = w_base * 0.98;
                let (grow0, fade0) = sub_grow(0.0);
                let life0 = grow0 * die_s;
                let fade_eff0 = die_fade * fade0;
                if fade_eff0 > 1e-3 {
                    let w0 = w_base * (0.16 + 0.84 * life0);
                    let h0 = h_base * (0.08 + 0.92 * life0);
                    let base0 = [
                        origin_world[0],
                        origin_world[1] - 0.08 * life0,
                        origin_world[2],
                    ];
                    let flip0 = if (seed_u32 & 1) == 0 { 1.0 } else { -1.0 };
                    ground_cards.push(GroundFireCardInstance {
                        base_width: [base0[0], base0[1], base0[2], w0],
                        height_lean_seed: [h0, 0.0, 0.0, seed_f],
                        layer_flip_int_fade: [hash_f32(seed_u32 ^ 7) * 5.0, flip0, 0.88, fade_eff0],
                    });
                    if life0 > 0.15 {
                        let ember_fade = smoothstep_f32(0.15, 0.75, life0) * die_fade * 0.70;
                        emit_rising_embers(
                            base0,
                            w0 * 0.44,
                            h0 * 1.15,
                            4,
                            t_sec,
                            seed_u32,
                            ember_fade,
                            sparks,
                        );
                    }
                }
                for (sub, &delay_frac) in [0.16f32, 0.30, 0.44].iter().enumerate() {
                    let (grow_s, grow_fade) = sub_grow(delay_frac);
                    let life_s = grow_s * die_s;
                    let fade_eff = die_fade * grow_fade;
                    if fade_eff <= 1e-3 {
                        continue;
                    }
                    let s0 = seed_u32.wrapping_add((sub as u32 + 1) * 313);
                    let ang = seed_f * TAU + (sub as f32) * (TAU / 3.0) + 0.45;
                    let off = w_base * (0.28 + hash_f32(s0 ^ 1) * 0.22);
                    let w_sub = w_base * (0.68 + hash_f32(s0 ^ 2) * 0.24) * (0.16 + 0.84 * life_s);
                    let h_sub = h_base * (0.66 + hash_f32(s0 ^ 3) * 0.26) * (0.08 + 0.92 * life_s);
                    let lean_x = ang.cos() * 0.16;
                    let lean_z = ang.sin() * 0.16;
                    let flip = if (s0 & 1) == 0 { 1.0 } else { -1.0 };
                    ground_cards.push(GroundFireCardInstance {
                        base_width: [
                            origin_world[0] + ang.cos() * off,
                            origin_world[1] - 0.08 * life_s,
                            origin_world[2] + ang.sin() * off,
                            w_sub,
                        ],
                        height_lean_seed: [h_sub, lean_x, lean_z, hash_f32(s0 ^ 4)],
                        layer_flip_int_fade: [
                            hash_f32(s0 ^ 5) * 5.0,
                            flip,
                            0.62 + hash_f32(s0 ^ 6) * 0.22,
                            fade_eff,
                        ],
                    });
                }
            }
        }
        EnhancedFireKind::FireballCore => {
            // Extinguish lingering flight-core blur rapidly on impact so the detonation flash snaps cleanly.
            let fade = if sprite_tag.0 == *b"waf2" && group.state == LpgrGroupState::FadeOut {
                let out_ticks = (group.state_ticks as f32 + alpha.clamp(0.0, 1.0)).max(0.0);
                let quick = (1.0 - out_ticks / 3.0).clamp(0.0, 1.0);
                fade * quick * quick
            } else {
                fade
            };
            if fade <= 1e-4 {
                return true;
            }
            let r = (0.70 * scale_factor.sqrt()).clamp(0.46, 1.02);
            let (head_pos, tail_dir, in_flight, flight_speed) = match fireball_motion {
                Some(fm) => (
                    fm.head_pos,
                    normalize3(
                        [-fm.travel_dir[0], -fm.travel_dir[1], -fm.travel_dir[2]],
                        [0.0, 1.0, 0.0],
                    ),
                    true,
                    fm.speed,
                ),
                None => (origin_world, [0.0, 1.0, 0.0], false, 0.0),
            };
            volumes.push(FireVolumeInstance {
                center_kind: [head_pos[0], head_pos[1], head_pos[2], VOLUME_KIND_FIREBALL],
                extents_age: [r, r, r, 0.0],
                lean_seed: [tail_dir[0], tail_dir[1], tail_dir[2], seed_f],
                params: [2.65, 0.0, 1.14, fade],
            });
            if in_flight {
                let wake_len =
                    (r * 1.85 + (flight_speed * 0.02).clamp(0.0, 0.25)).clamp(1.05, 1.38);
                let wake_r = (r * 0.48).clamp(0.22, 0.42);
                let wake_start = add3(head_pos, scale3(tail_dir, r * 0.22));
                let knots = [(0.0f32, 0.32f32), (0.32, 0.66), (0.66, 1.0)];
                for &(u0, u1) in &knots {
                    let pos_a = add3(wake_start, scale3(tail_dir, u0 * wake_len));
                    let pos_b = add3(wake_start, scale3(tail_dir, u1 * wake_len));
                    push_flame_ribbon_segment(
                        pos_a, pos_b, u0, u1, wake_r, 2.55, 1.12, fade, volumes,
                    );
                }
            }
            let initial_target = group
                .initial_target_count
                .max(i32::from(group.def.target_count_base));
            for p in &group.particles {
                if !keep_smoke_particle(p.birth_index, 14, initial_target) {
                    continue;
                }
                let cur = p.world_fixed();
                let prev = p.prev_world_fixed;
                let ix = prev[0] as f32 + (cur[0] - prev[0]) as f32 * alpha;
                let iy = prev[1] as f32 + (cur[1] - prev[1]) as f32 * alpha;
                let iz = prev[2] as f32 + (cur[2] - prev[2]) as f32 * alpha;
                let wp = m3_fixed_f32_to_world(mesh, ix, iy, iz);
                let ps = p.seed;
                let p_age = group.particle_life_progress(p, spri, alpha);
                let drift = p_age * r * 0.45;
                let jx = (hash_f32(ps ^ 0x1357_9bdf) - 0.5) * r * 0.55 + tail_dir[0] * drift;
                let jy = (hash_f32(ps ^ 0x2468_ace0) - 0.5) * r * 0.55 + tail_dir[1] * drift;
                let jz = (hash_f32(ps ^ 0x3579_bdf1) - 0.5) * r * 0.55 + tail_dir[2] * drift;
                let spark_size = 0.022 + hash_f32(ps ^ 0x468a_ce13) * 0.016;
                sparks.push(FireSparkInstance {
                    pos_size: [wp[0] + jx, wp[1] + jy, wp[2] + jz, spark_size],
                    vel_temp: [
                        tail_dir[0] * 2.0,
                        tail_dir[1] * 2.0 + 0.35,
                        tail_dir[2] * 2.0,
                        (1.0 - p_age * 0.65).clamp(0.20, 1.0),
                    ],
                    alpha_stretch: [
                        (1.0 - p_age).powf(1.2) * fade * 0.95,
                        0.60,
                        hash_f32(ps ^ 0x579b_df24),
                        0.0,
                    ],
                });
            }
        }
        EnhancedFireKind::ExplosionCore => {
            if sprite_tag.0 == *b"waex" {
                emit_warlock_magic_blast(
                    group,
                    origin_world,
                    scale_factor,
                    group_age,
                    alpha,
                    seed_u32,
                    seed_f,
                    fade,
                    volumes,
                    sparks,
                );
                return true;
            }
            let is_brief_flash = sprite_tag.0 == *b"exhd";
            if is_brief_flash && let Some(fm) = fireball_motion {
                let flash_tail = 1.0 - smoothstep_f32(0.25, 0.95, group_age);
                let flare_fade = fade * flash_tail * flash_tail;
                if flare_fade > 1e-4 {
                    let flare_r = (0.58 + scale_factor * 0.14).clamp(0.56, 0.88);
                    let tail_dir = normalize3(
                        [-fm.travel_dir[0], -fm.travel_dir[1], -fm.travel_dir[2]],
                        [0.0, 1.0, 0.0],
                    );
                    volumes.push(FireVolumeInstance {
                        center_kind: [
                            fm.head_pos[0],
                            fm.head_pos[1],
                            fm.head_pos[2],
                            VOLUME_KIND_MAGIC_BLAST,
                        ],
                        extents_age: [
                            flare_r,
                            flare_r,
                            flare_r,
                            (group_age * 0.65).clamp(0.0, 0.85),
                        ],
                        lean_seed: [tail_dir[0], tail_dir[1], tail_dir[2], seed_f],
                        params: [1.55, 0.90, 1.12, flare_fade * 0.85],
                    });
                }
                return true;
            }
            let blast_r = if scale_factor >= 3.0 {
                (0.92 + scale_factor * 0.08).clamp(1.15, 1.55)
            } else if is_brief_flash {
                (0.72 + scale_factor * 0.28).clamp(0.78, 1.25)
            } else {
                (0.62 + scale_factor * 0.25).clamp(0.70, 1.25)
            };
            // Brief fireball-heart sprites (exhd) stay incandescent while companion smoke groups handle soot.
            let core_age = if is_brief_flash {
                (group_age * 0.40).clamp(0.0, 0.44)
            } else {
                (group_age * 1.04).clamp(0.0, 1.0)
            };
            let core_smoke = if is_brief_flash { 0.31 } else { 0.72 };
            let core_fade = if is_brief_flash {
                let flash_tail = 1.0 - smoothstep_f32(0.42, 0.96, group_age);
                fade * flash_tail * flash_tail
            } else {
                fade
            };
            let core_intensity = if is_brief_flash { 2.25 } else { 1.95 };
            let rise = blast_r * (0.06 + core_age * 0.34);
            let hero_center = [origin_world[0], origin_world[1] + rise, origin_world[2]];
            let hero_ax = 0.94 + hash_f32(seed_u32 ^ 0x1111) * 0.14;
            let hero_az = 0.94 + hash_f32(seed_u32 ^ 0x2222) * 0.14;
            if core_fade > 1e-4 && (is_brief_flash || core_age < 0.98) {
                volumes.push(FireVolumeInstance {
                    center_kind: [
                        hero_center[0],
                        hero_center[1],
                        hero_center[2],
                        VOLUME_KIND_EXPLOSION,
                    ],
                    extents_age: [
                        blast_r * hero_ax,
                        blast_r * (0.92 + core_age * 0.28),
                        blast_r * hero_az,
                        core_age,
                    ],
                    lean_seed: [0.0, 0.0, 0.0, seed_f],
                    params: [core_intensity, core_smoke, 1.08, core_fade],
                });
                // Varied-scale asymmetric satellite billows whose age_mult >= 1.04 ensures every lobe
                // finishes fading to zero smoothly before the parent group expires.
                let lobe_profiles: [(f32, f32, f32, f32, f32); 5] = [
                    (0.64, 0.38, 1.12, 0.90, 1.04),
                    (0.54, 0.44, 0.90, 1.24, 1.08),
                    (0.42, 0.54, 1.06, 0.98, 1.14),
                    (0.36, 0.60, 0.94, 1.08, 1.20),
                    (0.27, 0.68, 1.10, 0.88, 1.28),
                ];
                let spread_growth = group_age.powf(0.48);
                for (lobe, &(r_mult, spread_mult, ax, ay, age_mult)) in
                    lobe_profiles.iter().enumerate()
                {
                    let s0 = seed_u32.wrapping_add((lobe as u32 + 1) * 1993);
                    let az = hash_f32(s0 ^ 1) * TAU + (lobe as f32) * 1.2566;
                    let elev = if lobe == 1 {
                        0.42 + hash_f32(s0 ^ 2) * 0.45
                    } else {
                        (hash_f32(s0 ^ 2) - 0.18) * 0.78
                    };
                    let lr = blast_r * r_mult * (0.88 + hash_f32(s0 ^ 3) * 0.26);
                    let dist =
                        blast_r * spread_mult * spread_growth * (0.85 + hash_f32(s0 ^ 6) * 0.30);
                    let l_age =
                        (core_age * age_mult * (1.0 + hash_f32(s0 ^ 4) * 0.08)).clamp(0.0, 1.0);
                    if !is_brief_flash && l_age >= 0.98 {
                        continue;
                    }
                    let az_aspect = 0.90 + hash_f32(s0 ^ 7) * 0.22;
                    volumes.push(FireVolumeInstance {
                        center_kind: [
                            hero_center[0] + az.cos() * elev.cos() * dist,
                            hero_center[1] + elev.sin() * dist * 0.78,
                            hero_center[2] + az.sin() * elev.cos() * dist,
                            VOLUME_KIND_EXPLOSION,
                        ],
                        extents_age: [lr * ax, lr * ay, lr * az_aspect, l_age],
                        lean_seed: [0.0, 0.0, 0.0, hash_f32(s0 ^ 5)],
                        params: [
                            core_intensity * 0.80 * (0.85 + r_mult * 0.35),
                            core_smoke * 0.92,
                            1.02,
                            core_fade * (0.78 + r_mult * 0.28).min(0.95),
                        ],
                    });
                }
            }
            let is_dwarf_blast =
                sprite_tag.0 == *b"exhd" || sprite_tag.0 == *b"spar" || sprite_tag.0 == *b"spas";
            let spark_radius_scale = if is_dwarf_blast { 0.5 } else { 1.0 };
            let spark_count = if blast_r > 1.2 { 52 } else { 32 };
            emit_explosion_sparks(
                origin_world,
                blast_r * 1.35,
                spark_radius_scale,
                group_age,
                spark_count,
                seed_u32,
                fade,
                sparks,
            );
        }
        EnhancedFireKind::ExplosionSmoke => {
            if sprite_tag.0 == *b"grfs"
                && matches!(ground_motion, GroundFireMotionState::Airborne(_))
            {
                return true;
            }
            let grow_elapsed_ticks = match ground_motion {
                GroundFireMotionState::Static => None,
                GroundFireMotionState::Landed { elapsed_ticks, .. } => Some(elapsed_ticks),
                GroundFireMotionState::Airborne(_) => None,
            };
            let is_warlock_contrail = sprite_tag.0 == *b"wacs";
            let is_ground_smoke = sprite_tag.0 == *b"grfs";
            let smoke_grow_fade = if is_ground_smoke {
                if let Some(elapsed) = grow_elapsed_ticks {
                    let grow_ticks = if group.def.fade_in_base > 0 {
                        f32::from(group.def.fade_in_base).clamp(22.0, 28.0)
                    } else {
                        24.0
                    };
                    smoothstep_f32(grow_ticks * 0.15, grow_ticks, elapsed)
                } else {
                    1.0
                }
            } else {
                1.0
            };
            let smoke_fade = fade * smoke_grow_fade;
            if smoke_fade <= 1e-4 {
                return true;
            }
            let max_puffs = if is_warlock_contrail {
                22usize
            } else if is_ground_smoke {
                4usize
            } else {
                5usize
            };
            let base_r = if is_warlock_contrail {
                (0.42 + scale_factor * 0.14).clamp(0.42, 0.72)
            } else if is_ground_smoke {
                (0.24 + scale_factor * 0.08).clamp(0.24, 0.46)
            } else {
                (0.30 + scale_factor * 0.13).clamp(0.34, 0.82)
            };
            let opacity = if is_warlock_contrail {
                0.88
            } else if is_ground_smoke {
                0.42
            } else {
                0.44
            };
            let scale_base_f = f32::from(group.def.scale_base.max(32));
            let initial_target = group
                .initial_target_count
                .max(i32::from(group.def.target_count_base));
            let shear_origin = if is_warlock_contrail {
                fireball_motion.map_or(origin_world, |fm| fm.head_pos)
            } else {
                origin_world
            };

            for p in &group.particles {
                if !keep_smoke_particle(p.birth_index, max_puffs, initial_target) {
                    continue;
                }
                let cur = p.world_fixed();
                let prev = p.prev_world_fixed;
                let ix = prev[0] as f32 + (cur[0] - prev[0]) as f32 * alpha;
                let iy = prev[1] as f32 + (cur[1] - prev[1]) as f32 * alpha;
                let iz = prev[2] as f32 + (cur[2] - prev[2]) as f32 * alpha;
                let wp = m3_fixed_f32_to_world(mesh, ix, iy, iz);
                let p_age = group.particle_life_progress(p, spri, alpha);
                if is_warlock_contrail && p_age < 0.03 {
                    continue;
                }
                if is_ground_smoke && p_age < 0.12 {
                    continue;
                }
                let contrail_in = if is_warlock_contrail {
                    smoothstep_f32(0.03, 0.12, p_age)
                } else {
                    1.0
                };

                let ps = p.seed;
                let p_scale = if p.scale_q8 > 0 {
                    (f32::from(p.scale_q8) / scale_base_f).clamp(0.60, 1.55)
                } else {
                    1.0
                };
                let u_size = hash_f32(ps ^ 0x1357_9bdf);
                let size_mult = if is_warlock_contrail {
                    (0.76 + u_size * 0.56) * p_scale
                } else if is_ground_smoke {
                    (0.68 + u_size * 0.64) * p_scale
                } else {
                    let skewed = if u_size < 0.34 {
                        0.44 + (u_size / 0.34) * 0.28
                    } else if u_size < 0.76 {
                        0.76 + ((u_size - 0.34) / 0.42) * 0.42
                    } else {
                        1.24 + ((u_size - 0.76) / 0.24) * 0.44
                    };
                    skewed * p_scale
                };
                let size_norm = ((size_mult - 0.44) / 1.24).clamp(0.0, 1.0);
                // Keep fade_rate >= 1.08 for every puff so all puffs hit zero opacity before dying.
                let fade_rate = if is_warlock_contrail {
                    1.12
                } else if is_ground_smoke {
                    1.08
                } else {
                    1.44 - size_norm * 0.34
                };
                let eff_age = (p_age * fade_rate).clamp(0.0, 1.0);
                if eff_age >= 0.98 {
                    continue;
                }

                let puff_r = if is_warlock_contrail {
                    base_r * size_mult * (0.68 + p_age * 0.88)
                } else {
                    base_r * size_mult * (0.68 + p_age * 0.56)
                };
                let aspect_y = 0.72 + hash_f32(ps ^ 0x2468_ace0) * 0.54;
                let aspect_xz = 0.82 + hash_f32(ps ^ 0x3579_bdf1) * 0.38;
                let rx = puff_r * aspect_xz;
                let rz = puff_r / aspect_xz.sqrt();
                let ry = puff_r * aspect_y;

                let dx = wp[0] - shear_origin[0];
                let dz = wp[2] - shear_origin[2];
                let horiz = (dx * dx + dz * dz).sqrt();
                let swirl_ang = hash_f32(ps ^ 0x468a_ce13) * TAU;
                let shear_mag = 0.28 + hash_f32(ps ^ 0x579b_df24) * 0.52;
                let (shear_x, shear_z) = if horiz > 0.04 {
                    (
                        (dx / horiz) * shear_mag + swirl_ang.cos() * 0.22,
                        (dz / horiz) * shear_mag + swirl_ang.sin() * 0.22,
                    )
                } else {
                    (swirl_ang.cos() * shear_mag, swirl_ang.sin() * shear_mag)
                };

                let jitter_ang = hash_f32(ps ^ 0x68ac_e035) * TAU;
                let jitter_r = base_r * 0.14 * hash_f32(ps ^ 0x79bd_f146);
                let cx = wp[0] + jitter_ang.cos() * jitter_r;
                let cy = wp[1] + ry * 0.14;
                let cz = wp[2] + jitter_ang.sin() * jitter_r;

                let puff_opacity = opacity
                    * (0.64 + size_norm * 0.50)
                    * (0.86 + hash_f32(ps ^ 0x8ace_0257) * 0.28);
                let soot_shade = if is_warlock_contrail {
                    (1.98 - size_norm * 0.34 + (hash_f32(ps ^ 0x9bdf_1368) - 0.5) * 0.28)
                        .clamp(1.52, 2.38)
                } else {
                    (1.22 - size_norm * 0.28 + (hash_f32(ps ^ 0x9bdf_1368) - 0.5) * 0.22)
                        .clamp(0.80, 1.44)
                };
                let under_heat = if is_warlock_contrail {
                    let head_ember = (1.0 - smoothstep_f32(0.04, 0.30, p_age)) * 1.15;
                    if head_ember > 1e-3 {
                        1.0 + head_ember
                    } else {
                        ((1.0 - p_age * 1.8).max(0.0) * 0.65).clamp(0.0, 1.0)
                    }
                } else {
                    ((1.0 - p_age * 1.65).max(0.0) * 0.92).clamp(0.0, 1.0)
                };

                volumes.push(FireVolumeInstance {
                    center_kind: [cx, cy, cz, VOLUME_KIND_SMOKE],
                    extents_age: [rx, ry, rz, eff_age],
                    lean_seed: [shear_x, 0.0, shear_z, hash_f32(ps ^ 0xace0_2479)],
                    params: [
                        soot_shade,
                        puff_opacity,
                        under_heat,
                        smoke_fade * contrail_in,
                    ],
                });
            }
        }
        EnhancedFireKind::FireEmbers => {
            let is_dwarf_sparks = sprite_tag.0 == *b"exsd";
            for (si, p) in group.particles.iter().enumerate() {
                let cur = p.world_fixed();
                let prev = p.prev_world_fixed;
                let ix = prev[0] as f32 + (cur[0] - prev[0]) as f32 * alpha;
                let iy = prev[1] as f32 + (cur[1] - prev[1]) as f32 * alpha;
                let iz = prev[2] as f32 + (cur[2] - prev[2]) as f32 * alpha;
                let mut wp = m3_fixed_f32_to_world(mesh, ix, iy, iz);
                let prev_w =
                    m3_fixed_f32_to_world(mesh, prev[0] as f32, prev[1] as f32, prev[2] as f32);
                let mut vx = (wp[0] - prev_w[0]) * 30.0;
                let mut vy = (wp[1] - prev_w[1]) * 30.0;
                let mut vz = (wp[2] - prev_w[2]) * 30.0;
                if is_dwarf_sparks {
                    wp[0] = origin_world[0] + (wp[0] - origin_world[0]) * 0.5;
                    wp[1] = origin_world[1] + (wp[1] - origin_world[1]) * 0.5;
                    wp[2] = origin_world[2] + (wp[2] - origin_world[2]) * 0.5;
                    vx *= 0.5;
                    vy *= 0.5;
                    vz *= 0.5;
                }
                let p_age = group.particle_life_progress(p, spri, alpha);
                // Add gentle thermal curl sway to straight-rising embers so they drift organically.
                let s0 = seed_u32.wrapping_add(si as u32 * 919);
                let swirl_ang = hash_f32(s0 ^ 1) * TAU + p_age * 4.5 + t_sec * 1.8;
                let swirl_r = (0.04 + p_age * 0.22) * (0.4 + 0.6 * hash_f32(s0 ^ 2));
                if !is_dwarf_sparks && vx * vx + vz * vz < 0.04 {
                    wp[0] += swirl_ang.cos() * swirl_r;
                    wp[2] += swirl_ang.sin() * swirl_r;
                }
                let temp = (1.0 - p_age * 0.8).clamp(0.12, 1.0);
                let a = (1.0 - p_age).powf(1.2) * fade;
                sparks.push(FireSparkInstance {
                    pos_size: [wp[0], wp[1], wp[2], 0.024 * scale_factor.clamp(0.5, 1.8)],
                    vel_temp: [vx, vy, vz, temp],
                    alpha_stretch: [a, 0.5, hash_f32(s0 ^ 3), 0.0],
                });
            }
        }
    }

    true
}

const GROUND_FIRE_SUB_DELAYS_SEC: [f32; 4] = [0.0, 0.16, 0.32, 0.48];
const GROUND_FIRE_SUB_GROW_SEC: f32 = 0.95;
const GROUND_FIRE_GROW_TOTAL_SEC: f32 = 1.43;
const GROUND_FIRE_DIE_TICKS: f32 = 24.0;
const GROUND_FIRE_SPREAD_HOP_WINDOW_SEC: f32 = 0.38;
const GROUND_FIRE_SPREAD_IGNITE_DELAY_SEC: f32 = 0.18;

fn find_burning_spread_source(
    ground_fire_birth: &HashMap<(i16, i16), GroundFireBirth>,
    cx: i16,
    cy: i16,
    t_sec: f32,
) -> Option<(i16, i16)> {
    const CARDINALS: [(i16, i16); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];
    const DIAGONALS: [(i16, i16); 4] = [(-1, -1), (1, -1), (-1, 1), (1, 1)];
    let cutoff = t_sec - 0.05;
    for neighbors in [&CARDINALS[..], &DIAGONALS[..]] {
        let mut best: Option<((i16, i16), f32)> = None;
        for &(dx, dy) in neighbors {
            let key = (cx.wrapping_add(dx), cy.wrapping_add(dy));
            if let Some(entry) = ground_fire_birth.get(&key)
                && entry.birth_t < cutoff
                && best.is_none_or(|(_, best_t)| entry.birth_t < best_t)
            {
                best = Some((key, entry.birth_t));
            }
        }
        if let Some((key, _)) = best {
            return Some(key);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn emit_hopping_spread_sparks(
    mesh: &mandrake_tag::mesh::MeshTag,
    src_cell: (i16, i16),
    dst_cell: (i16, i16),
    age_sec: f32,
    cell_seed: u32,
    die_s: f32,
    sparks: &mut Vec<FireSparkInstance>,
) {
    if die_s <= 1e-3 || age_sec < 0.0 || age_sec > GROUND_FIRE_SPREAD_HOP_WINDOW_SEC {
        return;
    }
    let half_w = f32::from(mesh.cell_width) * 0.5;
    let half_d = f32::from(mesh.cell_height) * 0.5;
    let src_col_base = f32::from(src_cell.0) + 0.5;
    let src_row_base = f32::from(src_cell.1) + 0.5;
    let dst_col_base = f32::from(dst_cell.0) + 0.5;
    let dst_row_base = f32::from(dst_cell.1) + 0.5;

    let schedules: [(f32, f32); 3] = [(0.00, 0.20), (0.06, 0.24), (0.12, 0.26)];
    for (i, &(launch_t, dur)) in schedules.iter().enumerate() {
        let u = (age_sec - launch_t) / dur;
        if !(0.0..=1.0).contains(&u) {
            continue;
        }
        let s0 = cell_seed.wrapping_add((i as u32 + 1).wrapping_mul(12_973));
        let src_col = src_col_base + (hash_f32(s0 ^ 1) - 0.5) * 0.52;
        let src_row = src_row_base + (hash_f32(s0 ^ 2) - 0.5) * 0.52;
        let dst_col = if i == 0 {
            dst_col_base + (hash_f32(cell_seed ^ 1) - 0.5) * 0.60
        } else {
            dst_col_base + (hash_f32(s0 ^ 3) - 0.5) * 0.64
        };
        let dst_row = if i == 0 {
            dst_row_base + (hash_f32(cell_seed ^ 2) - 0.5) * 0.60
        } else {
            dst_row_base + (hash_f32(s0 ^ 4) - 0.5) * 0.64
        };
        let p0 = [
            half_w - src_col,
            mesh.terrain_height_at(src_col, src_row) + 0.20 + hash_f32(s0 ^ 5) * 0.16,
            src_row - half_d,
        ];
        let p1 = [
            half_w - dst_col,
            mesh.terrain_height_at(dst_col, dst_row) + 0.03,
            dst_row - half_d,
        ];
        let peak_h = 0.36 + hash_f32(s0 ^ 6) * 0.26;
        let eval_arc = |t_u: f32| -> ([f32; 3], [f32; 3]) {
            let col = src_col + (dst_col - src_col) * t_u;
            let row = src_row + (dst_row - src_row) * t_u;
            let base_y = p0[1] + (p1[1] - p0[1]) * t_u;
            let ground_y = mesh.terrain_height_at(col, row) + 0.02;
            let y = base_y.max(ground_y) + 4.0 * peak_h * t_u * (1.0 - t_u);
            let pos = [
                p0[0] + (p1[0] - p0[0]) * t_u,
                y,
                p0[2] + (p1[2] - p0[2]) * t_u,
            ];
            let vel = [
                (p1[0] - p0[0]) / dur,
                ((p1[1] - p0[1]) + 4.0 * peak_h * (1.0 - 2.0 * t_u)) / dur,
                (p1[2] - p0[2]) / dur,
            ];
            (pos, vel)
        };
        let (pos, vel) = eval_arc(u);
        let alpha =
            smoothstep_f32(0.0, 0.08, u) * (1.0 - smoothstep_f32(0.84, 1.0, u)) * die_s * 1.15;
        if alpha <= 1e-3 {
            continue;
        }
        let temp = (0.82 - u * 0.36).clamp(0.32, 0.86);
        let size = 0.026 + hash_f32(s0 ^ 7) * 0.012;
        sparks.push(FireSparkInstance {
            pos_size: [pos[0], pos[1], pos[2], size],
            vel_temp: [vel[0], vel[1], vel[2], temp],
            alpha_stretch: [alpha, 0.48, hash_f32(s0 ^ 8), 0.0],
        });
        if i == 0 && u > 0.12 {
            let u_tail = (u - 0.11).clamp(0.0, 1.0);
            let (tail_pos, tail_vel) = eval_arc(u_tail);
            sparks.push(FireSparkInstance {
                pos_size: [tail_pos[0], tail_pos[1], tail_pos[2], size * 0.65],
                vel_temp: [
                    tail_vel[0] * 0.75,
                    tail_vel[1] * 0.75,
                    tail_vel[2] * 0.75,
                    (temp * 0.76).clamp(0.24, 0.78),
                ],
                alpha_stretch: [alpha * 0.60, 0.42, hash_f32(s0 ^ 9), 0.0],
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn collect_ground_fire_cells(
    mesh: &mandrake_tag::mesh::MeshTag,
    fire_cells: &[M3FireCellSnapshot],
    cam_target: [f32; 3],
    cull_radius_sq: f32,
    sim_tick: u32,
    t_sec: f32,
    ground_fire_birth: &mut HashMap<(i16, i16), GroundFireBirth>,
    last_ground_fire_t: &mut Option<f32>,
    ground_cards: &mut Vec<GroundFireCardInstance>,
    sparks: &mut Vec<FireSparkInstance>,
) {
    if last_ground_fire_t.is_some_and(|prev| t_sec + 1e-4 < prev) {
        ground_fire_birth.clear();
    }
    *last_ground_fire_t = Some(t_sec);
    if fire_cells.is_empty() {
        ground_fire_birth.clear();
        return;
    }
    ground_fire_birth.retain(|k, _| fire_cells.iter().any(|c| (c.cx, c.cy) == *k));

    let half_w = f32::from(mesh.cell_width) * 0.5;
    let half_d = f32::from(mesh.cell_height) * 0.5;

    for cell in fire_cells {
        let birth = if let Some(&existing) = ground_fire_birth.get(&(cell.cx, cell.cy)) {
            existing
        } else {
            let entry = if sim_tick == 0 {
                GroundFireBirth {
                    birth_t: t_sec - GROUND_FIRE_GROW_TOTAL_SEC,
                    spread_from: None,
                }
            } else {
                GroundFireBirth {
                    birth_t: t_sec,
                    spread_from: find_burning_spread_source(
                        ground_fire_birth,
                        cell.cx,
                        cell.cy,
                        t_sec,
                    ),
                }
            };
            ground_fire_birth.insert((cell.cx, cell.cy), entry);
            entry
        };
        let cell_seed =
            (cell.cx as u32).wrapping_mul(73_856_093) ^ (cell.cy as u32).wrapping_mul(19_349_663);
        let col_base = f32::from(cell.cx) + 0.5;
        let row_base = f32::from(cell.cy) + 0.5;
        let wx = half_w - col_base;
        let wz = row_base - half_d;
        let dx = wx - cam_target[0];
        let dz = wz - cam_target[2];
        if dx * dx + dz * dz > cull_radius_sq {
            continue;
        }
        let die_s = smoothstep_f32(
            0.0,
            1.0,
            (f32::from(cell.timer.max(0)) / GROUND_FIRE_DIE_TICKS).clamp(0.0, 1.0),
        );
        if die_s <= 1e-3 {
            continue;
        }
        let age_sec = (t_sec - birth.birth_t).max(0.0);
        if let Some(src_cell) = birth.spread_from {
            emit_hopping_spread_sparks(
                mesh,
                src_cell,
                (cell.cx, cell.cy),
                age_sec,
                cell_seed,
                die_s,
                sparks,
            );
        }
        let ignite_delay = if birth.spread_from.is_some() {
            GROUND_FIRE_SPREAD_IGNITE_DELAY_SEC
        } else {
            0.0
        };
        let ignite_age = (age_sec - ignite_delay).max(0.0);
        for (sub, &sub_delay) in GROUND_FIRE_SUB_DELAYS_SEC.iter().enumerate() {
            let local_t = ((ignite_age - sub_delay) / GROUND_FIRE_SUB_GROW_SEC).clamp(0.0, 1.0);
            let grow_s = smoothstep_f32(0.0, 1.0, local_t);
            let life_s = grow_s * die_s;
            let fade_eff = grow_s.powf(0.65) * die_s;
            if fade_eff <= 1e-3 {
                continue;
            }
            let s0 = cell_seed.wrapping_add((sub as u32).wrapping_mul(4099));
            let jx = (hash_f32(s0 ^ 1) - 0.5) * 0.84;
            let jz = (hash_f32(s0 ^ 2) - 0.5) * 0.84;
            let col = col_base + jx;
            let row = row_base + jz;
            let y = mesh.terrain_height_at(col, row) - 0.08 * life_s;
            let px = half_w - col;
            let pz = row - half_d;
            let w_base = 0.73 + hash_f32(s0 ^ 3) * 0.42;
            let h_base = w_base * (0.78 + hash_f32(s0 ^ 4) * 0.44);
            let w = w_base * (0.15 + 0.85 * life_s);
            let h = h_base * (0.08 + 0.92 * life_s);
            let lean_x = (hash_f32(s0 ^ 6) - 0.5) * 0.30;
            let lean_z = (hash_f32(s0 ^ 7) - 0.5) * 0.30;
            let flip = if (s0 & 1) == 0 { 1.0 } else { -1.0 };
            let layer_base = hash_f32(s0 ^ 8) * 5.0;
            let intensity = 0.68 + hash_f32(s0 ^ 9) * 0.24;
            ground_cards.push(GroundFireCardInstance {
                base_width: [px, y, pz, w],
                height_lean_seed: [h, lean_x, lean_z, hash_f32(s0 ^ 5)],
                layer_flip_int_fade: [layer_base, flip, intensity, fade_eff],
            });
            if sub == 0 && life_s > 0.15 {
                let ember_fade = smoothstep_f32(0.15, 0.75, life_s) * die_s * 0.70;
                emit_rising_embers(
                    [px, y, pz],
                    w * 0.48,
                    h * 1.25,
                    2,
                    t_sec,
                    s0,
                    ember_fade,
                    sparks,
                );
            }
        }
    }
}

pub(super) struct DocoContrailPoint {
    pub(super) world_pos: [f32; 3],
    pub(super) tick: u32,
    pub(super) age_f: f32,
    pub(super) age_norm: f32,
    pub(super) scale: f32,
    pub(super) seed: u32,
}

pub(super) struct DocoProjectileTip {
    pub(super) world_pos: [f32; 3],
    pub(super) world_vel: [f32; 3],
    pub(super) scale: f32,
    pub(super) is_arrow: bool,
    pub(super) is_shard: bool,
}

fn normalize3(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let len_sq = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    if len_sq > 1e-6 {
        let inv = len_sq.sqrt().recip();
        [v[0] * inv, v[1] * inv, v[2] * inv]
    } else {
        fallback
    }
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale3(v: [f32; 3], s: f32) -> [f32; 3] {
    [v[0] * s, v[1] * s, v[2] * s]
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn len3(v: [f32; 3]) -> f32 {
    dot3(v, v).sqrt()
}

fn doco_ribbon_pos(pt: &DocoContrailPoint) -> [f32; 3] {
    let age_sec = pt.age_f / 30.0;
    [
        pt.world_pos[0],
        pt.world_pos[1] + age_sec * 0.22,
        pt.world_pos[2],
    ]
}

#[allow(clippy::too_many_arguments)]
fn push_flame_ribbon_segment(
    pos_a: [f32; 3],
    pos_b: [f32; 3],
    age_start: f32,
    age_end: f32,
    radius_base: f32,
    intensity: f32,
    heat_scale: f32,
    fade: f32,
    volumes: &mut Vec<FireVolumeInstance>,
) {
    if fade <= 1e-4 || age_start >= 0.995 {
        return;
    }
    let seg = sub3(pos_b, pos_a);
    let seg_len = len3(seg);
    if seg_len < 1e-3 {
        return;
    }
    let seg_dir = scale3(seg, seg_len.recip());
    let center = lerp3(pos_a, pos_b, 0.5);
    let half_seg = scale3(seg, 0.5);

    let is_nose = age_start <= 0.001;
    let overlap_w = (seg_len * 0.34).min(0.085);
    let pad_along = if is_nose {
        (radius_base * 1.25).max(overlap_w)
    } else {
        overlap_w
    };
    let bound_r = radius_base * 2.75;
    let mut ext = [0.0f32; 3];
    for k in 0..3 {
        let perp_proj = (1.0 - seg_dir[k] * seg_dir[k]).max(0.0).sqrt();
        ext[k] = half_seg[k].abs() + seg_dir[k].abs() * pad_along + bound_r * perp_proj + 0.02;
    }

    volumes.push(FireVolumeInstance {
        center_kind: [center[0], center[1], center[2], VOLUME_KIND_RIBBON],
        extents_age: [ext[0], ext[1], ext[2], age_start.clamp(0.0, 1.0)],
        lean_seed: [
            half_seg[0],
            half_seg[1],
            half_seg[2],
            age_end.clamp(age_start.clamp(0.0, 1.0), 1.0),
        ],
        params: [intensity, radius_base, heat_scale, fade.clamp(0.0, 1.0)],
    });
}

#[derive(Clone, Copy)]
struct DocoRibbonStyle {
    flame_max_age: f32,
    radius_base: f32,
    intensity: f32,
    heat_scale: f32,
    min_nose_len: f32,
    smoke_start: f32,
    smoke_radius_mult: f32,
    smoke_opacity_mult: f32,
}

fn doco_style_for_tip(tip: Option<&DocoProjectileTip>, scale: f32) -> DocoRibbonStyle {
    if let Some(t) = tip {
        if t.is_arrow {
            DocoRibbonStyle {
                flame_max_age: 0.38,
                radius_base: 0.074 * scale,
                intensity: 2.15,
                heat_scale: 1.06,
                min_nose_len: 0.26 * scale,
                smoke_start: 0.16,
                smoke_radius_mult: 0.80,
                smoke_opacity_mult: 0.90,
            }
        } else if t.is_shard {
            DocoRibbonStyle {
                flame_max_age: 0.44,
                radius_base: 0.105 * scale,
                intensity: 2.15,
                heat_scale: 1.05,
                min_nose_len: 0.35 * scale,
                smoke_start: 0.18,
                smoke_radius_mult: 0.92,
                smoke_opacity_mult: 0.96,
            }
        } else {
            DocoRibbonStyle {
                flame_max_age: 0.48,
                radius_base: 0.105 * scale,
                intensity: 2.20,
                heat_scale: 1.06,
                min_nose_len: 0.38 * scale,
                smoke_start: 0.16,
                smoke_radius_mult: 1.08,
                smoke_opacity_mult: 1.35,
            }
        }
    } else {
        DocoRibbonStyle {
            flame_max_age: 0.46,
            radius_base: 0.100 * scale,
            intensity: 2.05,
            heat_scale: 1.04,
            min_nose_len: 0.28 * scale,
            smoke_start: 0.16,
            smoke_radius_mult: 1.02,
            smoke_opacity_mult: 1.22,
        }
    }
}

pub(super) fn collect_doco_contrail_enhanced(
    points: &[DocoContrailPoint],
    tips: &[DocoProjectileTip],
    volumes: &mut Vec<FireVolumeInstance>,
) {
    let n_pts = points.len();
    let mut order: Vec<usize> = (0..n_pts).collect();
    order.sort_by(|&a, &b| {
        points[b]
            .tick
            .cmp(&points[a].tick)
            .then_with(|| points[a].age_f.total_cmp(&points[b].age_f))
            .then_with(|| points[a].seed.cmp(&points[b].seed))
    });

    let mut next_older: Vec<Option<usize>> = vec![None; n_pts];
    let mut has_younger: Vec<bool> = vec![false; n_pts];
    let mut pt_tip_idx: Vec<Option<usize>> = vec![None; n_pts];
    let mut incoming_dir: Vec<Option<[f32; 3]>> = vec![None; n_pts];
    let mut tip_first_pt: Vec<Option<usize>> = vec![None; tips.len()];

    let tip_tail_dirs: Vec<([f32; 3], f32)> = tips
        .iter()
        .map(|tip| {
            let speed = len3(tip.world_vel);
            let tail_dir = if speed > 0.30 {
                let buoyancy = if tip.is_shard {
                    (0.55 / (speed + 0.4)).clamp(0.16, 0.72)
                } else {
                    0.14
                };
                normalize3(
                    [
                        -tip.world_vel[0] / speed,
                        -tip.world_vel[1] / speed + buoyancy,
                        -tip.world_vel[2] / speed,
                    ],
                    [0.0, 1.0, 0.0],
                )
            } else {
                [0.0, 1.0, 0.0]
            };
            (tail_dir, speed)
        })
        .collect();

    for (ti, tip) in tips.iter().enumerate() {
        let (tail_dir, speed) = tip_tail_dirs[ti];
        let max_d = (speed * 0.14).clamp(0.45, 1.45);
        let mut best_idx = None;
        let mut best_score = f32::MAX;
        for &pi in &order {
            if has_younger[pi] || points[pi].age_f > 3.5 {
                continue;
            }
            let d = sub3(points[pi].world_pos, tip.world_pos);
            let dist = len3(d);
            if dist > max_d {
                continue;
            }
            let mut align_pen = 0.0;
            if speed > 0.6 && dist > 0.06 {
                let align = dot3(scale3(d, dist.recip()), tail_dir);
                if align < -0.25 {
                    continue;
                }
                align_pen = (1.0 - align) * 0.42;
            }
            let score = dist + points[pi].age_f * 0.18 + align_pen;
            if score < best_score {
                best_score = score;
                best_idx = Some(pi);
            }
        }
        if let Some(pi) = best_idx {
            tip_first_pt[ti] = Some(pi);
            has_younger[pi] = true;
            pt_tip_idx[pi] = Some(ti);
            incoming_dir[pi] = Some(tail_dir);
        }
    }

    for &i in &order {
        let pt_i = &points[i];
        let in_dir = incoming_dir[i];
        let mut best_j = None;
        let mut best_score = f32::MAX;
        for &j in &order {
            if j == i || has_younger[j] {
                continue;
            }
            if points[j].tick >= pt_i.tick {
                continue;
            }
            let tick_diff = pt_i.tick - points[j].tick;
            if tick_diff > 3 {
                continue;
            }
            let d = sub3(points[j].world_pos, pt_i.world_pos);
            let dist = len3(d);
            let max_step = 0.95 * (tick_diff as f32);
            if dist > max_step {
                continue;
            }
            let mut align_pen = 0.0;
            if let Some(dir_in) = in_dir
                && dist > 0.04
            {
                let align = dot3(scale3(d, dist.recip()), dir_in);
                if align < -0.10 {
                    continue;
                }
                align_pen = (1.0 - align) * 0.48;
            }
            let score = dist + (tick_diff as f32 - 1.0) * 0.35 + align_pen;
            if score < best_score {
                best_score = score;
                best_j = Some(j);
            }
        }
        if let Some(j) = best_j {
            next_older[i] = Some(j);
            has_younger[j] = true;
            pt_tip_idx[j] = pt_tip_idx[i];
            let d = sub3(points[j].world_pos, pt_i.world_pos);
            let dist = len3(d);
            incoming_dir[j] = if dist > 0.03 {
                Some(scale3(d, dist.recip()))
            } else {
                in_dir
            };
        }
    }

    let mut emitted_chain_start: Vec<bool> = vec![false; n_pts];
    for (ti, tip) in tips.iter().enumerate() {
        let (tail_dir, _speed) = tip_tail_dirs[ti];
        let scale = tip.scale.clamp(0.55, 1.5);
        let style = doco_style_for_tip(Some(tip), scale);
        let nose_back = if tip.is_shard {
            0.0
        } else if tip.is_arrow {
            style.radius_base * 0.45
        } else {
            // Start cleanly at the bottle neck wake so the green glass bottle stays crisp in front.
            0.115 * scale
        };
        let nose_start = [
            tip.world_pos[0] + tail_dir[0] * nose_back,
            tip.world_pos[1] + tail_dir[1] * nose_back + 0.018,
            tip.world_pos[2] + tail_dir[2] * nose_back,
        ];

        let mut cur_pos = nose_start;
        let mut cur_age = 0.0f32;
        let mut cur_pt = tip_first_pt[ti];
        let mut total_emitted_len = 0.0f32;

        while let Some(pi) = cur_pt {
            emitted_chain_start[pi] = true;
            let pt = &points[pi];
            let p_pos = doco_ribbon_pos(pt);
            let p_age = pt.age_norm;

            // Skip a contrail point that lies too close to or ahead of the nose anchor.
            let step = sub3(p_pos, cur_pos);
            let step_len = len3(step);
            if cur_age <= 1e-4 && (step_len < 0.045 || dot3(step, tail_dir) < 0.02) {
                cur_pt = next_older[pi];
                continue;
            }

            if p_age >= style.flame_max_age {
                if cur_age < style.flame_max_age {
                    let frac = ((style.flame_max_age - cur_age) / (p_age - cur_age).max(1e-4))
                        .clamp(0.0, 1.0);
                    let clip_pos = lerp3(cur_pos, p_pos, frac);
                    let u0 = (cur_age / style.flame_max_age).clamp(0.0, 1.0);
                    push_flame_ribbon_segment(
                        cur_pos,
                        clip_pos,
                        u0,
                        1.0,
                        style.radius_base,
                        style.intensity,
                        style.heat_scale,
                        1.0,
                        volumes,
                    );
                    total_emitted_len += len3(sub3(clip_pos, cur_pos));
                }
                break;
            }

            if step_len >= 0.025 {
                let u0 = (cur_age / style.flame_max_age).clamp(0.0, 1.0);
                let u1 = (p_age / style.flame_max_age).clamp(u0, 1.0);
                push_flame_ribbon_segment(
                    cur_pos,
                    p_pos,
                    u0,
                    u1,
                    style.radius_base,
                    style.intensity,
                    style.heat_scale,
                    1.0,
                    volumes,
                );
                total_emitted_len += step_len;
                cur_pos = p_pos;
                cur_age = p_age;
            }
            cur_pt = next_older[pi];
        }

        // Ensure newly-thrown bottles and slow/resting burning shards always show a lively burning-rag flame.
        if total_emitted_len < style.min_nose_len && cur_age < style.flame_max_age {
            let rem = (style.min_nose_len - total_emitted_len).max(0.14 * scale);
            let end_pos = add3(cur_pos, scale3(tail_dir, rem));
            let u0 = (cur_age / style.flame_max_age).clamp(0.0, 1.0);
            push_flame_ribbon_segment(
                cur_pos,
                end_pos,
                u0,
                1.0,
                style.radius_base,
                style.intensity,
                style.heat_scale,
                1.0,
                volumes,
            );
        }
    }

    for &start_i in &order {
        if has_younger[start_i] || emitted_chain_start[start_i] {
            continue;
        }
        let scale = points[start_i].scale.clamp(0.55, 1.45);
        let style = doco_style_for_tip(None, scale);
        if points[start_i].age_norm >= style.flame_max_age {
            continue;
        }

        let mut cur_i = start_i;
        let mut emitted_any = false;
        while let Some(next_i) = next_older[cur_i] {
            let a_pt = &points[cur_i];
            let b_pt = &points[next_i];
            if a_pt.age_norm >= style.flame_max_age {
                break;
            }
            let pos_a = doco_ribbon_pos(a_pt);
            let pos_b = doco_ribbon_pos(b_pt);
            let u0 = (a_pt.age_norm / style.flame_max_age).clamp(0.0, 1.0);
            let fade = 1.0 - smoothstep_f32(0.72, 0.99, u0);
            if b_pt.age_norm >= style.flame_max_age {
                let frac = ((style.flame_max_age - a_pt.age_norm)
                    / (b_pt.age_norm - a_pt.age_norm).max(1e-4))
                .clamp(0.0, 1.0);
                let clip_b = lerp3(pos_a, pos_b, frac);
                push_flame_ribbon_segment(
                    pos_a,
                    clip_b,
                    u0.max(0.01),
                    1.0,
                    style.radius_base,
                    style.intensity,
                    style.heat_scale,
                    fade,
                    volumes,
                );
                emitted_any = true;
                break;
            }
            let u1 = (b_pt.age_norm / style.flame_max_age).clamp(u0, 1.0);
            if len3(sub3(pos_b, pos_a)) >= 0.025 {
                push_flame_ribbon_segment(
                    pos_a,
                    pos_b,
                    u0.max(0.01),
                    u1,
                    style.radius_base,
                    style.intensity,
                    style.heat_scale,
                    fade,
                    volumes,
                );
                emitted_any = true;
            }
            cur_i = next_i;
        }

        if !emitted_any {
            let pt = &points[start_i];
            let u0 = (pt.age_norm / style.flame_max_age).clamp(0.01, 1.0);
            let fade = 1.0 - smoothstep_f32(0.70, 0.99, u0);
            let pos_a = doco_ribbon_pos(pt);
            let dir = incoming_dir[start_i].unwrap_or([0.0, 1.0, 0.0]);
            let pos_b = add3(pos_a, scale3(dir, 0.18 * scale));
            push_flame_ribbon_segment(
                pos_a,
                pos_b,
                u0,
                1.0,
                style.radius_base * 0.90,
                style.intensity,
                style.heat_scale,
                fade,
                volumes,
            );
        }
    }

    for (idx, pt) in points.iter().enumerate() {
        let tip_ref = pt_tip_idx[idx].map(|ti| &tips[ti]);
        let scale = pt.scale.clamp(0.55, 1.45);
        let style = doco_style_for_tip(tip_ref, scale);
        if pt.age_norm < style.smoke_start {
            continue;
        }
        let smoke_t =
            ((pt.age_norm - style.smoke_start) / (0.95 - style.smoke_start)).clamp(0.0, 1.0);
        if smoke_t >= 0.98 {
            continue;
        }

        let best_tail = if let Some(next_i) = next_older[idx] {
            normalize3(
                sub3(points[next_i].world_pos, pt.world_pos),
                incoming_dir[idx].unwrap_or([0.0, 1.0, 0.0]),
            )
        } else {
            incoming_dir[idx].unwrap_or([0.0, 1.0, 0.0])
        };

        let ps = pt.seed;
        let age_sec = pt.age_f / 30.0;
        let drift_ang = hash_f32(ps ^ 0x1111_2222) * TAU;
        let lat_mag = (0.016 + smoke_t * 0.14) * (0.35 + 0.65 * hash_f32(ps ^ 0x2222_3333));
        let rise_y = age_sec * (0.28 + hash_f32(ps ^ 0x3333_4444) * 0.28);
        let p_world = [
            pt.world_pos[0] + drift_ang.cos() * lat_mag,
            pt.world_pos[1] + rise_y,
            pt.world_pos[2] + drift_ang.sin() * lat_mag,
        ];

        let fade_in = smoothstep_f32(0.0, 0.20, smoke_t);
        let u_sz = hash_f32(ps ^ 0x6666_7777);
        let size_var = 0.68 + u_sz * u_sz * 0.72;
        let smoke_r = (0.115 + smoke_t * 0.22) * size_var * scale * style.smoke_radius_mult;
        let aspect_y = 0.86 + hash_f32(ps ^ 0x7777_8888) * 0.42 + smoke_t * 0.22;
        let ex = smoke_r * (0.94 + 0.62 * best_tail[0].abs());
        let ey = smoke_r * (aspect_y + 0.40 * best_tail[1].abs());
        let ez = smoke_r * (0.94 + 0.62 * best_tail[2].abs());
        let shear_x = best_tail[0] * 0.42 + (hash_f32(ps ^ 0x8888_9999) - 0.5) * 0.42;
        let shear_z = best_tail[2] * 0.42 + (hash_f32(ps ^ 0x9999_aaaa) - 0.5) * 0.42;
        let soot_shade = 0.86 + hash_f32(ps ^ 0xaaaa_bbbb) * 0.36;
        let opacity =
            (0.42 + hash_f32(ps ^ 0xbbbb_cccc) * 0.18) * fade_in * style.smoke_opacity_mult;
        let under_heat = (1.0 - smoke_t * 3.4).clamp(0.0, 1.0) * 0.95;
        volumes.push(FireVolumeInstance {
            center_kind: [p_world[0], p_world[1], p_world[2], VOLUME_KIND_SMOKE],
            extents_age: [ex, ey, ez, smoke_t],
            lean_seed: [shear_x, 0.0, shear_z, hash_f32(ps ^ 0xcccc_dddd)],
            params: [soot_shade, opacity, under_heat, 1.0],
        });
    }
}

pub(super) fn sort_ground_fire_cards_back_to_front(
    cards: &mut [GroundFireCardInstance],
    camera_eye: [f32; 3],
) {
    if cards.len() <= 1 {
        return;
    }
    cards.sort_by(|a, b| {
        let da = (a.base_width[0] - camera_eye[0]).powi(2)
            + (a.base_width[1] - camera_eye[1]).powi(2)
            + (a.base_width[2] - camera_eye[2]).powi(2);
        let db = (b.base_width[0] - camera_eye[0]).powi(2)
            + (b.base_width[1] - camera_eye[1]).powi(2)
            + (b.base_width[2] - camera_eye[2]).powi(2);
        db.total_cmp(&da)
    });
}

pub(super) fn sort_fire_volumes_back_to_front(
    volumes: &mut [FireVolumeInstance],
    camera_eye: [f32; 3],
) {
    if volumes.len() <= 1 {
        return;
    }
    volumes.sort_by(|a, b| {
        let da = (a.center_kind[0] - camera_eye[0]).powi(2)
            + (a.center_kind[1] - camera_eye[1]).powi(2)
            + (a.center_kind[2] - camera_eye[2]).powi(2);
        let db = (b.center_kind[0] - camera_eye[0]).powi(2)
            + (b.center_kind[1] - camera_eye[1]).powi(2)
            + (b.center_kind[2] - camera_eye[2]).powi(2);
        db.total_cmp(&da)
    });
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use mandrake_m3_render::lpgr::{
        LPGR_FLAG_DECREMENT_TARGET_ON_DEATH, LPGR_FLAG_DIES_WHEN_EMPTY, LPGR_FLAG_FADE_IN_COUNT,
        LPGR_FLAG_FADE_OUT_COUNT, LPGR_FLAG_FADE_OUT_STOP_SPAWN, LPGR_FLAG_HAS_FADE_IN,
        LPGR_FLAG_HAS_FADE_OUT, LPGR_FLAG_HAS_LIFESPAN, LPGR_FLAG_IS_SPRITE, LPGR_FLAG_TRACKS_AGE,
        LpgrDef, SpriAnimDef, SpriLayerDef,
    };
    use mandrake_tag::Myth2Cell;

    use super::*;

    fn test_mesh() -> mandrake_tag::mesh::MeshTag {
        let cells = vec![Myth2Cell::default(); 16];
        mandrake_tag::mesh::MeshTag {
            mesh_id: FourCC(*b"test"),
            landscape_tag: FourCC([0; 4]),
            media_tag: FourCC([0; 4]),
            submesh_w: 1,
            submesh_h: 1,
            cell_width: 4,
            cell_height: 4,
            total_cells: 16,
            mesh_offset: 0,
            mesh_size: 0,
            cells,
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

    fn test_spri(durations: &[i32], flags: u32, loop_count: i32) -> SpriDef {
        let n = durations.len();
        SpriDef {
            layers: vec![SpriLayerDef {
                base_size: [1.0, 1.0],
                anchor: [0.5, 0.5],
                texture_stack: None,
                stack_index: 0,
                texture_index: 0,
            }],
            anims: vec![SpriAnimDef {
                weight: 100,
                loop_count,
                flags,
                layer_indices: vec![0; n],
                durations: durations.to_vec(),
                colors: vec![[1.0, 1.0, 1.0, 1.0]; n],
                rotations_rad: vec![0.0; n],
                scales: vec![1.0; n],
            }],
            total_weight: 100,
        }
    }

    fn smoke_shader_fade(age: f32, params_w: f32) -> f32 {
        let fade_t = 1.0 - smoothstep_f32(0.42, 0.97, age.clamp(0.0, 1.0));
        params_w * fade_t * fade_t * smoothstep_f32(0.0, 0.08, age.clamp(0.0, 1.0) + 0.04)
    }

    fn explosion_shader_fade(age: f32, params_w: f32) -> f32 {
        let life_t = 1.0 - smoothstep_f32(0.50, 0.97, age.clamp(0.0, 1.0));
        life_t * life_t * params_w
    }

    fn magic_blast_shader_fade(age: f32, params_w: f32) -> f32 {
        let life_t = 1.0 - smoothstep_f32(0.56, 0.97, age.clamp(0.0, 1.0));
        life_t * life_t * params_w
    }

    #[test]
    fn smoke_puff_selection_never_pulls_reserves_when_siblings_expire() {
        let mesh = test_mesh();
        let def = LpgrDef {
            flags: LPGR_FLAG_IS_SPRITE
                | LPGR_FLAG_DECREMENT_TARGET_ON_DEATH
                | LPGR_FLAG_HAS_LIFESPAN
                | LPGR_FLAG_TRACKS_AGE
                | LPGR_FLAG_DIES_WHEN_EMPTY,
            sprite_tag: Some(*b"exse"),
            physics_tag: None,
            scale_base: 256,
            scale_delta: 0,
            target_count_base: 14,
            target_count_delta: 0,
            initial_radius_base: 64,
            initial_radius_delta: 64,
            lifespan_base: 12,
            lifespan_delta: 16,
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
        let mut group = LpgrGroup::new(def, None, None, [1024, 1024, 256], 0, None, 42);
        assert_eq!(group.particles.len(), 14);

        let mut initial_seeds: Option<HashSet<u32>> = None;
        let mut prev_alive_count = group.particles.len();
        let mut saw_partial_death = false;

        for tick in 0..45 {
            let mut ground_cards = Vec::new();
            let mut vols = Vec::new();
            let mut sparks = Vec::new();
            collect_lpgr_enhanced_fire(
                FourCC(*b"exse"),
                &group,
                None,
                &mesh,
                0.0,
                tick as f32 / 30.0,
                99,
                GroundFireMotionState::Landed {
                    elapsed_ticks: group.total_ticks as f32,
                    just_landed: false,
                },
                None,
                &mut ground_cards,
                &mut vols,
                &mut sparks,
            );
            assert!(
                vols.len() <= 5,
                "explosion smoke must emit at most 5 puffs, got {}",
                vols.len()
            );
            let active_seeds: HashSet<u32> =
                vols.iter().map(|v| v.lean_seed[3].to_bits()).collect();
            if let Some(ref init) = initial_seeds {
                for s in &active_seeds {
                    assert!(
                        init.contains(s),
                        "tick {tick}: reserve particle popped in after siblings died"
                    );
                }
            } else {
                assert_eq!(active_seeds.len(), 5);
                initial_seeds = Some(active_seeds);
            }
            if group.particles.len() < prev_alive_count && !group.particles.is_empty() {
                saw_partial_death = true;
            }
            prev_alive_count = group.particles.len();
            group.step_tick(None, |_, _| 0);
            if group.state == LpgrGroupState::Dead {
                break;
            }
        }
        assert!(
            saw_partial_death,
            "test must exercise staggered sibling deaths"
        );
    }

    #[test]
    fn smoke_puffs_fade_monotonically_to_zero_before_death_including_spri_limit() {
        let mesh = test_mesh();
        let spri = test_spri(&[4, 4, 4, 4], 2, 1);
        let def = LpgrDef {
            flags: LPGR_FLAG_IS_SPRITE
                | LPGR_FLAG_DECREMENT_TARGET_ON_DEATH
                | LPGR_FLAG_HAS_LIFESPAN
                | LPGR_FLAG_TRACKS_AGE
                | LPGR_FLAG_DIES_WHEN_EMPTY,
            sprite_tag: Some(*b"exse"),
            physics_tag: None,
            scale_base: 384,
            scale_delta: 128,
            target_count_base: 12,
            target_count_delta: 0,
            initial_radius_base: 64,
            initial_radius_delta: 32,
            lifespan_base: 30,
            lifespan_delta: 10,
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
        let mut group = LpgrGroup::new(def, None, Some(&spri), [1024, 1024, 256], 0, None, 7);
        let mut last_fade_by_seed: HashMap<u32, f32> = HashMap::new();
        let mut max_age_seen = 0.0f32;

        for tick in 0..35 {
            let mut ground_cards = Vec::new();
            let mut vols = Vec::new();
            let mut sparks = Vec::new();
            collect_lpgr_enhanced_fire(
                FourCC(*b"exse"),
                &group,
                Some(&spri),
                &mesh,
                1.0,
                tick as f32 / 30.0,
                123,
                GroundFireMotionState::Landed {
                    elapsed_ticks: group.total_ticks as f32,
                    just_landed: false,
                },
                None,
                &mut ground_cards,
                &mut vols,
                &mut sparks,
            );
            let mut seen_this_tick = HashSet::new();
            for v in &vols {
                let key = v.lean_seed[3].to_bits();
                let age = v.extents_age[3];
                max_age_seen = max_age_seen.max(age);
                let eff_fade = smoke_shader_fade(age, v.params[3]);
                seen_this_tick.insert(key);
                if age >= 0.42
                    && let Some(&prev) = last_fade_by_seed.get(&key)
                {
                    assert!(
                        eff_fade <= prev + 1e-5,
                        "tick {tick}: smoke puff fade increased during tail ({prev} -> {eff_fade})"
                    );
                }
                last_fade_by_seed.insert(key, eff_fade);
            }
            for (&seed, &last_fade) in &last_fade_by_seed {
                if !seen_this_tick.contains(&seed) {
                    assert!(
                        last_fade < 0.02,
                        "tick {tick}: smoke puff disappeared while still opaque (last_fade={last_fade})"
                    );
                }
            }
            group.step_tick(Some(&spri), |_, _| 0);
            if group.state == LpgrGroupState::Dead {
                break;
            }
        }
        assert!(
            max_age_seen > 0.85,
            "puffs must progress into fade-out tail"
        );
        for (&_, &last_fade) in &last_fade_by_seed {
            assert!(
                last_fade < 0.02,
                "every smoke puff must hit near-zero opacity before group death (got {last_fade})"
            );
        }
    }

    #[test]
    fn explosion_core_and_lobes_advance_monotonically_and_fade_to_zero_before_death() {
        let mesh = test_mesh();
        for &(tag, durations, fade_in, life) in &[
            (*b"waex", &[6i32, 8, 6][..], 8i16, 20i32),
            (*b"exhd", &[2i32, 2, 2][..], 0i16, 12i32),
        ] {
            let spri = test_spri(durations, 2, 1);
            let flags = LPGR_FLAG_IS_SPRITE
                | LPGR_FLAG_DECREMENT_TARGET_ON_DEATH
                | LPGR_FLAG_HAS_LIFESPAN
                | LPGR_FLAG_TRACKS_AGE
                | LPGR_FLAG_DIES_WHEN_EMPTY
                | if fade_in > 0 {
                    LPGR_FLAG_HAS_FADE_IN
                        | LPGR_FLAG_FADE_IN_COUNT
                        | LPGR_FLAG_HAS_FADE_OUT
                        | LPGR_FLAG_FADE_OUT_COUNT
                        | LPGR_FLAG_FADE_OUT_STOP_SPAWN
                } else {
                    0
                };
            let def = LpgrDef {
                flags,
                sprite_tag: Some(tag),
                physics_tag: None,
                scale_base: 512,
                scale_delta: 0,
                target_count_base: 12,
                target_count_delta: 0,
                initial_radius_base: 32,
                initial_radius_delta: 32,
                lifespan_base: life,
                lifespan_delta: 0,
                z_offset: 0,
                fade_in_base: fade_in,
                fade_in_delta: 0,
                fade_out_base: 10,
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
            let mut group = LpgrGroup::new(def, None, Some(&spri), [1024, 1024, 256], 0, None, 11);
            let mut prev_hero_age = -1.0f32;
            let mut last_max_fade = 0.0f32;
            for tick in 0..60 {
                let mut ground_cards = Vec::new();
                let mut vols = Vec::new();
                let mut sparks = Vec::new();
                collect_lpgr_enhanced_fire(
                    FourCC(tag),
                    &group,
                    Some(&spri),
                    &mesh,
                    1.0,
                    tick as f32 / 30.0,
                    77,
                    GroundFireMotionState::Landed {
                        elapsed_ticks: group.total_ticks as f32,
                        just_landed: false,
                    },
                    None,
                    &mut ground_cards,
                    &mut vols,
                    &mut sparks,
                );
                if let Some(hero) = vols.first() {
                    let hero_age = hero.extents_age[3];
                    assert!(
                        hero_age + 1e-5 >= prev_hero_age,
                        "{:?} tick {tick}: hero core_age jumped backwards ({prev_hero_age} -> {hero_age})",
                        std::str::from_utf8(&tag)
                    );
                    prev_hero_age = hero_age;
                }
                last_max_fade = vols
                    .iter()
                    .map(|v| {
                        let kind = v.center_kind[3];
                        if (kind - VOLUME_KIND_MAGIC_BLAST).abs() < 0.25 {
                            magic_blast_shader_fade(v.extents_age[3], v.params[3])
                        } else if (kind - VOLUME_KIND_FLAME_CROWN).abs() < 0.25 {
                            v.params[3]
                        } else {
                            explosion_shader_fade(v.extents_age[3], v.params[3])
                        }
                    })
                    .fold(0.0f32, f32::max);
                group.step_tick(Some(&spri), |_, _| 0);
                if group.state == LpgrGroupState::Dead {
                    break;
                }
            }
            assert!(
                last_max_fade < 0.02,
                "{:?}: explosion core/lobes must dissolve to near-zero before group death (got {last_max_fade})",
                std::str::from_utf8(&tag)
            );
        }
    }

    #[test]
    fn doco_molotov_flame_ribbon_chains_continuously_from_tip_into_smoke() {
        let tip = DocoProjectileTip {
            world_pos: [4.0, 2.0, 0.0],
            world_vel: [12.0, 1.5, 0.0],
            scale: 1.0,
            is_arrow: false,
            is_shard: false,
        };
        let mut points = Vec::new();
        for age in 1..=14u32 {
            let t = age as f32;
            points.push(DocoContrailPoint {
                world_pos: [4.0 - t * 0.40, 2.0 - t * 0.05, 0.0],
                tick: 100 - age,
                age_f: t,
                age_norm: (t / 20.0).clamp(0.0, 1.0),
                scale: 1.0,
                seed: 1000 + age * 37,
            });
        }
        let mut vols = Vec::new();
        collect_doco_contrail_enhanced(&points, &[tip], &mut vols);

        let ribbons: Vec<&FireVolumeInstance> = vols
            .iter()
            .filter(|v| (v.center_kind[3] - VOLUME_KIND_RIBBON).abs() < 0.25)
            .collect();
        let smokes: Vec<&FireVolumeInstance> = vols
            .iter()
            .filter(|v| (v.center_kind[3] - VOLUME_KIND_SMOKE).abs() < 0.25)
            .collect();

        assert!(
            ribbons.len() >= 4,
            "flying bottle must emit multi-segment continuous flame ribbon (got {})",
            ribbons.len()
        );
        assert!(
            !smokes.is_empty(),
            "flying bottle must transition into trailing smoke wake"
        );
        assert!(
            ribbons[0].extents_age[3] <= 1e-4,
            "first ribbon segment must anchor at nose u=0 (got {})",
            ribbons[0].extents_age[3]
        );
        assert!(
            (ribbons.last().unwrap().lean_seed[3] - 1.0).abs() < 1e-4,
            "final clipped ribbon segment must reach u=1.0 cleanly (got {})",
            ribbons.last().unwrap().lean_seed[3]
        );
        for pair in ribbons.windows(2) {
            let end_a = add3(
                [
                    pair[0].center_kind[0],
                    pair[0].center_kind[1],
                    pair[0].center_kind[2],
                ],
                [
                    pair[0].lean_seed[0],
                    pair[0].lean_seed[1],
                    pair[0].lean_seed[2],
                ],
            );
            let start_b = sub3(
                [
                    pair[1].center_kind[0],
                    pair[1].center_kind[1],
                    pair[1].center_kind[2],
                ],
                [
                    pair[1].lean_seed[0],
                    pair[1].lean_seed[1],
                    pair[1].lean_seed[2],
                ],
            );
            assert!(
                len3(sub3(end_a, start_b)) < 1e-4,
                "consecutive ribbon segments must share exact endpoints"
            );
            assert!(
                (pair[0].lean_seed[3] - pair[1].extents_age[3]).abs() < 1e-4,
                "consecutive ribbon segments must have continuous u parameter"
            );
        }
    }

    #[test]
    fn doco_detached_ribbon_and_smoke_fade_monotonically_to_zero() {
        let mut prev_ribbon_max = f32::MAX;
        let mut prev_smoke_max = f32::MAX;
        let mut saw_ribbon = false;
        let mut saw_smoke = false;
        let mut last_ribbon_max = 0.0f32;
        let mut last_smoke_max = 0.0f32;

        for step in 1..=26u32 {
            let mut points = Vec::new();
            for offset in 0..4u32 {
                let age = (step + offset) as f32;
                let age_norm = (age / 22.0).clamp(0.0, 1.0);
                if age <= 22.0 {
                    points.push(DocoContrailPoint {
                        world_pos: [-(offset as f32) * 0.35, 1.0, 0.0],
                        tick: 200 - offset,
                        age_f: age,
                        age_norm,
                        scale: 1.0,
                        seed: 500 + offset * 17,
                    });
                }
            }
            let mut vols = Vec::new();
            collect_doco_contrail_enhanced(&points, &[], &mut vols);

            let ribbon_max = vols
                .iter()
                .filter(|v| (v.center_kind[3] - VOLUME_KIND_RIBBON).abs() < 0.25)
                .map(|v| {
                    let u = v.extents_age[3];
                    let tail_t = 1.0 - smoothstep_f32(0.46, 0.95, u);
                    tail_t * tail_t * v.params[3]
                })
                .fold(0.0f32, f32::max);
            if ribbon_max > 0.0 {
                saw_ribbon = true;
            }
            if saw_ribbon {
                assert!(
                    ribbon_max <= prev_ribbon_max + 1e-5,
                    "step {step}: detached ribbon fade jumped upward ({prev_ribbon_max} -> {ribbon_max})"
                );
                prev_ribbon_max = ribbon_max;
            }
            last_ribbon_max = ribbon_max;

            let smoke_max = vols
                .iter()
                .filter(|v| (v.center_kind[3] - VOLUME_KIND_SMOKE).abs() < 0.25)
                .map(|v| smoke_shader_fade(v.extents_age[3], v.params[3]) * v.params[1])
                .fold(0.0f32, f32::max);
            if step >= 14 && smoke_max > 0.0 {
                saw_smoke = true;
            }
            if saw_smoke {
                assert!(
                    smoke_max <= prev_smoke_max + 1e-5,
                    "step {step}: detached smoke fade jumped upward ({prev_smoke_max} -> {smoke_max})"
                );
                prev_smoke_max = smoke_max;
            }
            last_smoke_max = smoke_max;
        }
        assert!(saw_ribbon && saw_smoke);
        assert!(last_ribbon_max < 1e-4, "detached ribbon must hit zero");
        assert!(last_smoke_max < 1e-4, "detached smoke must hit zero");
    }

    #[test]
    fn dwarf_explosion_sparks_have_half_radius_of_warlock_and_unscaled_embers() {
        let mesh = test_mesh();
        let spri = test_spri(&[4, 4, 4, 4], 2, 1);
        let make_core = |tag: [u8; 4]| {
            let def = LpgrDef {
                flags: LPGR_FLAG_IS_SPRITE
                    | LPGR_FLAG_DECREMENT_TARGET_ON_DEATH
                    | LPGR_FLAG_HAS_LIFESPAN
                    | LPGR_FLAG_TRACKS_AGE
                    | LPGR_FLAG_DIES_WHEN_EMPTY,
                sprite_tag: Some(tag),
                physics_tag: None,
                scale_base: 512,
                scale_delta: 0,
                target_count_base: 8,
                target_count_delta: 0,
                initial_radius_base: 16,
                initial_radius_delta: 0,
                lifespan_base: 16,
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
            let mut g = LpgrGroup::new(def, None, Some(&spri), [1024, 1024, 256], 0, None, 21);
            for _ in 0..6 {
                g.step_tick(Some(&spri), |_, _| 0);
            }
            g
        };

        let origin = m3_fixed_f32_to_world(&mesh, 1024.0, 1024.0, 256.0);
        let max_horiz_dist = |sparks: &[FireSparkInstance]| -> f32 {
            sparks
                .iter()
                .map(|s| (s.pos_size[0] - origin[0]).hypot(s.pos_size[2] - origin[2]))
                .fold(0.0f32, f32::max)
        };

        let spar_group = make_core(*b"spar");
        let exhd_group = make_core(*b"exhd");

        let mut ground_cards = Vec::new();
        let mut spar_vols = Vec::new();
        let mut spar_sparks = Vec::new();
        collect_lpgr_enhanced_fire(
            FourCC(*b"spar"),
            &spar_group,
            Some(&spri),
            &mesh,
            0.5,
            0.2,
            55,
            GroundFireMotionState::Landed {
                elapsed_ticks: 6.5,
                just_landed: false,
            },
            None,
            &mut ground_cards,
            &mut spar_vols,
            &mut spar_sparks,
        );
        let mut exhd_vols = Vec::new();
        let mut exhd_sparks = Vec::new();
        collect_lpgr_enhanced_fire(
            FourCC(*b"exhd"),
            &exhd_group,
            Some(&spri),
            &mesh,
            0.5,
            0.2,
            55,
            GroundFireMotionState::Landed {
                elapsed_ticks: 6.5,
                just_landed: false,
            },
            None,
            &mut ground_cards,
            &mut exhd_vols,
            &mut exhd_sparks,
        );

        assert!(
            !spar_vols.is_empty()
                && spar_vols
                    .iter()
                    .all(|v| (v.center_kind[3] - VOLUME_KIND_EXPLOSION).abs() < 0.25),
            "dwarf 'spar' blast must keep VOLUME_KIND_EXPLOSION"
        );
        assert!(
            !exhd_vols.is_empty()
                && exhd_vols
                    .iter()
                    .all(|v| (v.center_kind[3] - VOLUME_KIND_EXPLOSION).abs() < 0.25),
            "dwarf 'exhd' blast must keep VOLUME_KIND_EXPLOSION"
        );
        assert!(
            spar_sparks.iter().all(|s| s.alpha_stretch[3] == 0.0)
                && exhd_sparks.iter().all(|s| s.alpha_stretch[3] == 0.0),
            "dwarf blasts must emit standard sparks (kind == 0.0)"
        );

        let mut unscaled_sparks = Vec::new();
        let spar_age = spar_group.group_life_progress(Some(&spri), 0.5);
        let spar_fade = effective_group_fade(&spar_group, 0.5);
        let scale_factor = (f32::from(spar_group.def.scale_base.max(32)) / 256.0).clamp(0.2, 8.0);
        let spar_blast_r = (0.62 + scale_factor * 0.25).clamp(0.70, 1.25);
        emit_explosion_sparks(
            origin,
            spar_blast_r * 1.35,
            1.0,
            spar_age,
            32,
            55,
            spar_fade,
            &mut unscaled_sparks,
        );

        let unscaled_r = max_horiz_dist(&unscaled_sparks);
        let spar_r = max_horiz_dist(&spar_sparks);
        let exhd_r = max_horiz_dist(&exhd_sparks);
        assert!(
            unscaled_r > 1.0,
            "unscaled spark radius should be substantial"
        );
        let spar_ratio = spar_r / unscaled_r;
        assert!(
            (spar_ratio - 0.5).abs() < 0.02,
            "dwarf ExplosionCore ('spar') spark radius must be ~50% of unscaled blast, got ratio={spar_ratio:.3} ({spar_r:.3} vs {unscaled_r:.3})"
        );
        assert!(
            exhd_r < unscaled_r * 0.62,
            "dwarf ExplosionCore ('exhd') spark radius must be reduced by ~50% ({exhd_r:.3} vs unscaled {unscaled_r:.3})"
        );

        let mut vols = Vec::new();
        let mut ember_group = make_core(*b"exsd");
        for (i, p) in ember_group.particles.iter_mut().enumerate() {
            let offset = 600 + (i as i32) * 150;
            p.offset_fixed = [offset, 200, 300];
            p.prev_world_fixed = [1024 + offset - 60, 1024 + 180, 256 + 270];
        }
        let mut exsd_sparks = Vec::new();
        collect_lpgr_enhanced_fire(
            FourCC(*b"exsd"),
            &ember_group,
            Some(&spri),
            &mesh,
            1.0,
            0.2,
            88,
            GroundFireMotionState::Landed {
                elapsed_ticks: 6.0,
                just_landed: false,
            },
            None,
            &mut ground_cards,
            &mut vols,
            &mut exsd_sparks,
        );
        let mut exsc_sparks = Vec::new();
        collect_lpgr_enhanced_fire(
            FourCC(*b"exsc"),
            &ember_group,
            Some(&spri),
            &mesh,
            1.0,
            0.2,
            88,
            GroundFireMotionState::Landed {
                elapsed_ticks: 6.0,
                just_landed: false,
            },
            None,
            &mut ground_cards,
            &mut vols,
            &mut exsc_sparks,
        );
        let exsd_r = max_horiz_dist(&exsd_sparks);
        let exsc_r = max_horiz_dist(&exsc_sparks);
        assert!(exsc_r > 1.5, "unscaled ember radius should be substantial");
        let ember_ratio = exsd_r / exsc_r;
        assert!(
            (ember_ratio - 0.5).abs() < 0.02,
            "dwarf 'exsd' sparks must be 50% of unscaled 'exsc' radius, got ratio={ember_ratio:.3} ({exsd_r:.3} vs {exsc_r:.3})"
        );
    }

    #[test]
    fn ground_fire_cells_grow_monotonically_from_zero_and_die_down_smoothly() {
        let mesh = test_mesh();
        let cell = M3FireCellSnapshot {
            cx: 2,
            cy: 2,
            timer: 120,
        };
        let mut birth: HashMap<(i16, i16), GroundFireBirth> = HashMap::new();
        let mut last_t: Option<f32> = None;

        let mut cards = Vec::new();
        let mut sparks = Vec::new();
        collect_ground_fire_cells(
            &mesh,
            &[cell],
            [0.0, 0.0, 0.0],
            100.0,
            300,
            10.0,
            &mut birth,
            &mut last_t,
            &mut cards,
            &mut sparks,
        );
        assert!(
            cards.is_empty() && sparks.is_empty(),
            "newly ignited cell at dt=0 must start at 0% scale/fade (got {} cards, {} sparks)",
            cards.len(),
            sparks.len()
        );

        let mut prev_max_h = 0.0f32;
        let mut prev_max_fade = 0.0f32;
        for &dt in &[0.05f32, 0.25, 0.55, 0.95, 1.45] {
            cards.clear();
            sparks.clear();
            collect_ground_fire_cells(
                &mesh,
                &[cell],
                [0.0, 0.0, 0.0],
                100.0,
                300 + (dt * 30.0) as u32,
                10.0 + dt,
                &mut birth,
                &mut last_t,
                &mut cards,
                &mut sparks,
            );
            let max_h = cards
                .iter()
                .map(|c| c.height_lean_seed[0])
                .fold(0.0f32, f32::max);
            let max_fade = cards
                .iter()
                .map(|c| c.layer_flip_int_fade[3])
                .fold(0.0f32, f32::max);
            assert!(
                max_h >= prev_max_h - 1e-5 && max_fade >= prev_max_fade - 1e-5,
                "dt={dt}: ground fire must grow monotonically (h {prev_max_h} -> {max_h}, fade {prev_max_fade} -> {max_fade})"
            );
            if dt <= 0.06 {
                assert!(
                    max_fade < 0.15 && sparks.is_empty(),
                    "dt={dt}: just-ignited flame must be tiny with no embers yet (fade={max_fade}, sparks={})",
                    sparks.len()
                );
            }
            prev_max_h = max_h;
            prev_max_fade = max_fade;
        }
        assert!(
            prev_max_fade >= 0.99 && cards.len() == 4 && !sparks.is_empty(),
            "at +1.45s all 4 sub-cards and embers must reach 100% (cards={}, sparks={}, fade={prev_max_fade})",
            cards.len(),
            sparks.len()
        );

        let mut dying_prev_h = prev_max_h;
        let mut dying_prev_fade = prev_max_fade;
        for &timer in &[20i16, 12, 4] {
            cards.clear();
            sparks.clear();
            collect_ground_fire_cells(
                &mesh,
                &[M3FireCellSnapshot {
                    cx: 2,
                    cy: 2,
                    timer,
                }],
                [0.0, 0.0, 0.0],
                100.0,
                400,
                13.0,
                &mut birth,
                &mut last_t,
                &mut cards,
                &mut sparks,
            );
            let max_h = cards
                .iter()
                .map(|c| c.height_lean_seed[0])
                .fold(0.0f32, f32::max);
            let max_fade = cards
                .iter()
                .map(|c| c.layer_flip_int_fade[3])
                .fold(0.0f32, f32::max);
            assert!(
                max_h < dying_prev_h && max_fade < dying_prev_fade,
                "timer={timer}: dying ground fire must shrink and fade smoothly"
            );
            dying_prev_h = max_h;
            dying_prev_fade = max_fade;
        }

        cards.clear();
        sparks.clear();
        collect_ground_fire_cells(
            &mesh,
            &[cell],
            [0.0, 0.0, 0.0],
            100.0,
            0,
            0.0,
            &mut birth,
            &mut last_t,
            &mut cards,
            &mut sparks,
        );
        assert_eq!(
            cards.len(),
            4,
            "tick-0 pre-existing fire must start fully lit"
        );
        assert!(
            cards.iter().all(|c| c.layer_flip_int_fade[3] >= 0.99),
            "tick-0 pre-existing fire must start at 100% fade"
        );
    }

    #[test]
    fn ground_flame_lpgr_grows_monotonically_for_dynamic_and_starts_full_for_static() {
        let mesh = test_mesh();
        let spri = test_spri(&[6, 6, 6, 6], 2, 0);
        let def = LpgrDef {
            flags: LPGR_FLAG_IS_SPRITE | LPGR_FLAG_HAS_FADE_IN | LPGR_FLAG_FADE_IN_COUNT,
            sprite_tag: Some(*b"grfi"),
            physics_tag: None,
            scale_base: 256,
            scale_delta: 0,
            target_count_base: 10,
            target_count_delta: 0,
            initial_radius_base: 128,
            initial_radius_delta: 0,
            lifespan_base: 0,
            lifespan_delta: 0,
            z_offset: 0,
            fade_in_base: 45,
            fade_in_delta: 0,
            fade_out_base: 30,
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
        let mut group = LpgrGroup::new(def, None, Some(&spri), [1024, 1024, 256], 0, None, 13);
        group.prewarm(Some(&spri), |_, _| 0, 10);

        let mut static_cards = Vec::new();
        let mut static_vols = Vec::new();
        let mut static_sparks = Vec::new();
        collect_lpgr_enhanced_fire(
            FourCC(*b"grfi"),
            &group,
            Some(&spri),
            &mesh,
            0.0,
            0.0,
            42,
            GroundFireMotionState::Static,
            None,
            &mut static_cards,
            &mut static_vols,
            &mut static_sparks,
        );
        assert_eq!(static_cards.len(), 4);
        assert!(
            static_vols.is_empty(),
            "GroundFlame must emit textured ground cards rather than opaque 3D raymarch boxes"
        );
        assert!(
            static_cards
                .iter()
                .all(|c| c.layer_flip_int_fade[3] >= 0.99),
            "static map GroundFlame must start fully grown"
        );
        let full_h = static_cards[0].height_lean_seed[0];

        let mut prev_h = 0.0f32;
        let mut prev_fade = 0.0f32;
        for &elapsed in &[0.0f32, 2.0, 10.0, 22.0, 35.0, 46.0] {
            let mut cards = Vec::new();
            let mut vols = Vec::new();
            let mut sparks = Vec::new();
            collect_lpgr_enhanced_fire(
                FourCC(*b"grfi"),
                &group,
                Some(&spri),
                &mesh,
                0.0,
                elapsed / 30.0,
                42,
                GroundFireMotionState::Landed {
                    elapsed_ticks: elapsed,
                    just_landed: false,
                },
                None,
                &mut cards,
                &mut vols,
                &mut sparks,
            );
            let max_h = cards
                .iter()
                .map(|c| c.height_lean_seed[0])
                .fold(0.0f32, f32::max);
            let max_fade = cards
                .iter()
                .map(|c| c.layer_flip_int_fade[3])
                .fold(0.0f32, f32::max);
            if elapsed == 0.0 {
                assert!(
                    cards.is_empty() && sparks.is_empty(),
                    "dynamic GroundFlame at elapsed=0 must start at 0%"
                );
            } else {
                assert!(
                    max_h >= prev_h - 1e-5 && max_fade >= prev_fade - 1e-5,
                    "elapsed={elapsed}: GroundFlame must grow monotonically (h {prev_h} -> {max_h}, fade {prev_fade} -> {max_fade})"
                );
            }
            prev_h = max_h;
            prev_fade = max_fade;
        }
        assert!(
            (prev_h - full_h).abs() < 1e-4 && prev_fade >= 0.99,
            "at elapsed=46 dynamic GroundFlame must reach 100% height ({prev_h} vs {full_h}) and fade ({prev_fade})"
        );
    }

    #[test]
    fn airborne_ground_flame_emits_flying_spark_brand_and_zero_ground_cards_or_smoke() {
        let mesh = test_mesh();
        let spri = test_spri(&[6, 6, 6, 6], 2, 0);
        let def = LpgrDef {
            flags: LPGR_FLAG_IS_SPRITE | LPGR_FLAG_HAS_FADE_IN | LPGR_FLAG_FADE_IN_COUNT,
            sprite_tag: Some(*b"grfi"),
            physics_tag: None,
            scale_base: 256,
            scale_delta: 0,
            target_count_base: 10,
            target_count_delta: 0,
            initial_radius_base: 128,
            initial_radius_delta: 0,
            lifespan_base: 0,
            lifespan_delta: 0,
            z_offset: 0,
            fade_in_base: 24,
            fade_in_delta: 0,
            fade_out_base: 24,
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
        let mut group = LpgrGroup::new(def, None, Some(&spri), [1024, 1024, 768], 0, None, 17);
        group.prewarm(Some(&spri), |_, _| 0, 10);

        let brand = AirborneFireBrand {
            world_pos: [0.0, 1.5, 0.0],
            world_vel: [6.0, 2.5, -4.0],
            speed: (6.0f32 * 6.0 + 2.5 * 2.5 + 4.0 * 4.0).sqrt(),
        };
        let mut cards = Vec::new();
        let mut vols = Vec::new();
        let mut sparks = Vec::new();
        collect_lpgr_enhanced_fire(
            FourCC(*b"grfi"),
            &group,
            Some(&spri),
            &mesh,
            0.5,
            1.0,
            42,
            GroundFireMotionState::Airborne(brand),
            None,
            &mut cards,
            &mut vols,
            &mut sparks,
        );
        assert!(
            cards.is_empty(),
            "airborne GroundFlame must emit 0 ground fire cards (got {})",
            cards.len()
        );
        assert!(
            sparks.len() >= 3,
            "airborne GroundFlame must emit prominent flying spark head + trailing flecks (got {})",
            sparks.len()
        );
        assert!(
            sparks[0].vel_temp[3] >= 0.92,
            "airborne flying spark head must be incandescent (got temp={})",
            sparks[0].vel_temp[3]
        );
        assert_eq!(
            vols.len(),
            1,
            "airborne GroundFlame must emit a sleek tiny ribbon tail"
        );
        assert!(
            (vols[0].center_kind[3] - VOLUME_KIND_RIBBON).abs() < 0.1 && vols[0].params[1] <= 0.05,
            "airborne tail must be a slim VOLUME_KIND_RIBBON (kind={}, radius={})",
            vols[0].center_kind[3],
            vols[0].params[1]
        );

        let mut smoke_cards = Vec::new();
        let mut smoke_vols = Vec::new();
        let mut smoke_sparks = Vec::new();
        collect_lpgr_enhanced_fire(
            FourCC(*b"grfs"),
            &group,
            Some(&spri),
            &mesh,
            0.5,
            1.0,
            42,
            GroundFireMotionState::Airborne(brand),
            None,
            &mut smoke_cards,
            &mut smoke_vols,
            &mut smoke_sparks,
        );
        assert!(
            smoke_vols.is_empty() && smoke_cards.is_empty(),
            "airborne grfs smoke must be suppressed until landing"
        );

        let mut land_cards = Vec::new();
        let mut land_vols = Vec::new();
        let mut land_sparks = Vec::new();
        collect_lpgr_enhanced_fire(
            FourCC(*b"grfi"),
            &group,
            Some(&spri),
            &mesh,
            0.0,
            1.2,
            42,
            GroundFireMotionState::Landed {
                elapsed_ticks: 2.0,
                just_landed: true,
            },
            None,
            &mut land_cards,
            &mut land_vols,
            &mut land_sparks,
        );
        assert!(
            land_sparks.len() >= 4,
            "just-landed GroundFlame must emit landing scatter pop sparks (got {})",
            land_sparks.len()
        );
        assert!(
            !land_cards.is_empty(),
            "just-landed GroundFlame must begin growing ground fire cards"
        );
    }

    #[test]
    fn ground_fire_spread_cell_emits_hopping_arc_sparks_before_target_ignition() {
        let mesh = test_mesh();
        let src_cell = M3FireCellSnapshot {
            cx: 1,
            cy: 2,
            timer: 120,
        };
        let dst_cell = M3FireCellSnapshot {
            cx: 2,
            cy: 2,
            timer: 120,
        };
        let mut birth: HashMap<(i16, i16), GroundFireBirth> = HashMap::new();
        let mut last_t: Option<f32> = None;

        let mut cards = Vec::new();
        let mut sparks = Vec::new();
        collect_ground_fire_cells(
            &mesh,
            &[src_cell],
            [0.0, 0.0, 0.0],
            100.0,
            30,
            1.0,
            &mut birth,
            &mut last_t,
            &mut cards,
            &mut sparks,
        );
        assert_eq!(birth.get(&(1, 2)).unwrap().spread_from, None);

        cards.clear();
        sparks.clear();
        collect_ground_fire_cells(
            &mesh,
            &[src_cell, dst_cell],
            [0.0, 0.0, 0.0],
            100.0,
            75,
            2.5,
            &mut birth,
            &mut last_t,
            &mut cards,
            &mut sparks,
        );
        assert_eq!(
            birth.get(&(2, 2)).unwrap().spread_from,
            Some((1, 2)),
            "new cell next to burning cell must record spread source"
        );

        let mut src_only_cards = Vec::new();
        let mut src_only_sparks = Vec::new();
        let mut birth_src = birth.clone();
        let mut last_t_src = last_t;
        collect_ground_fire_cells(
            &mesh,
            &[src_cell],
            [0.0, 0.0, 0.0],
            100.0,
            78,
            2.60,
            &mut birth_src,
            &mut last_t_src,
            &mut src_only_cards,
            &mut src_only_sparks,
        );

        cards.clear();
        sparks.clear();
        collect_ground_fire_cells(
            &mesh,
            &[src_cell, dst_cell],
            [0.0, 0.0, 0.0],
            100.0,
            78,
            2.60,
            &mut birth,
            &mut last_t,
            &mut cards,
            &mut sparks,
        );
        assert_eq!(
            cards.len(),
            src_only_cards.len(),
            "target spread cell must wait for hopping sparks to touch down (~0.18s) before growing cards"
        );
        assert!(
            sparks.len() >= src_only_sparks.len() + 2,
            "mid-hop (+0.10s) must emit hopping arc sparks from source to target (total={}, src_only={})",
            sparks.len(),
            src_only_sparks.len()
        );
        let hop_sparks = &sparks[src_only_sparks.len()..];
        assert!(
            hop_sparks
                .iter()
                .any(|s| s.pos_size[1] > 0.30 && s.vel_temp[0] < -1.0),
            "hopping sparks must arc above ground while traveling from source wx=+0.5 toward target wx=-0.5"
        );

        cards.clear();
        sparks.clear();
        collect_ground_fire_cells(
            &mesh,
            &[src_cell, dst_cell],
            [0.0, 0.0, 0.0],
            100.0,
            86,
            2.85,
            &mut birth,
            &mut last_t,
            &mut cards,
            &mut sparks,
        );
        assert!(
            cards.len() > src_only_cards.len(),
            "after hopping sparks land (+0.35s), target cell must ignite and grow ground fire cards"
        );
    }

    #[test]
    fn warlock_magic_blast_emits_magic_volumes_flame_crown_and_chunky_globs() {
        let mesh = test_mesh();
        let spri = test_spri(&[5, 15, 10, 5, 5], 2, 1);
        let make_waex = |scale_base: i16| {
            let def = LpgrDef {
                flags: LPGR_FLAG_IS_SPRITE
                    | LPGR_FLAG_DECREMENT_TARGET_ON_DEATH
                    | LPGR_FLAG_HAS_LIFESPAN
                    | LPGR_FLAG_TRACKS_AGE
                    | LPGR_FLAG_HAS_FADE_IN
                    | LPGR_FLAG_FADE_IN_COUNT
                    | LPGR_FLAG_HAS_FADE_OUT
                    | LPGR_FLAG_FADE_OUT_COUNT
                    | LPGR_FLAG_FADE_OUT_STOP_SPAWN
                    | LPGR_FLAG_DIES_WHEN_EMPTY,
                sprite_tag: Some(*b"waex"),
                physics_tag: None,
                scale_base,
                scale_delta: 0,
                target_count_base: 20,
                target_count_delta: 0,
                initial_radius_base: 0,
                initial_radius_delta: 52,
                lifespan_base: 40,
                lifespan_delta: 0,
                z_offset: 0,
                fade_in_base: 15,
                fade_in_delta: 0,
                fade_out_base: 25,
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
            LpgrGroup::new(def, None, Some(&spri), [1024, 1024, 256], 0, None, 31)
        };

        let origin = m3_fixed_f32_to_world(&mesh, 1024.0, 1024.0, 256.0);
        let mut full = make_waex(1792);
        let mut saw_crown = false;
        let mut prev_crown_r = 0.0f32;
        let mut max_glob_r = 0.0f32;
        let mut saw_globs = false;
        let mut saw_trailing_embers = false;
        let mut last_blast_fade = 1.0f32;

        for tick in 0..32 {
            full.step_tick(Some(&spri), |_, _| 0);
            let mut cards = Vec::new();
            let mut vols = Vec::new();
            let mut sparks = Vec::new();
            collect_lpgr_enhanced_fire(
                FourCC(*b"waex"),
                &full,
                Some(&spri),
                &mesh,
                1.0,
                tick as f32 / 30.0,
                77,
                GroundFireMotionState::Landed {
                    elapsed_ticks: full.total_ticks as f32,
                    just_landed: false,
                },
                None,
                &mut cards,
                &mut vols,
                &mut sparks,
            );

            assert!(
                vols.iter()
                    .all(|v| (v.center_kind[3] - VOLUME_KIND_EXPLOSION).abs() > 0.25),
                "waex must never emit muddy VOLUME_KIND_EXPLOSION"
            );

            if tick == 9 {
                let magic_count = vols
                    .iter()
                    .filter(|v| (v.center_kind[3] - VOLUME_KIND_MAGIC_BLAST).abs() < 0.25)
                    .count();
                assert!(
                    magic_count >= 7,
                    "full waie at det+9 must emit hero + rising fire plumes (got {magic_count})"
                );
            }

            if let Some(crown) = vols
                .iter()
                .find(|v| (v.center_kind[3] - VOLUME_KIND_FLAME_CROWN).abs() < 0.25)
            {
                saw_crown = true;
                let ring_r = crown.lean_seed[0];
                assert!(
                    ring_r >= prev_crown_r - 1e-4,
                    "flame crown radius must expand monotonically ({prev_crown_r} -> {ring_r})"
                );
                prev_crown_r = ring_r;
            }

            for s in &sparks {
                if s.alpha_stretch[3] > 0.5 {
                    saw_globs = true;
                    let r = (s.pos_size[0] - origin[0]).hypot(s.pos_size[2] - origin[2]);
                    max_glob_r = max_glob_r.max(r);
                } else {
                    saw_trailing_embers = true;
                }
            }

            last_blast_fade = vols
                .iter()
                .map(|v| {
                    if (v.center_kind[3] - VOLUME_KIND_MAGIC_BLAST).abs() < 0.25 {
                        magic_blast_shader_fade(v.extents_age[3], v.params[3])
                    } else {
                        v.params[3]
                    }
                })
                .fold(0.0f32, f32::max);
        }

        assert!(saw_crown, "full waie must emit VOLUME_KIND_FLAME_CROWN");
        assert!(
            prev_crown_r >= 1.9,
            "flame crown must expand out near ~2.15 WU (got {prev_crown_r:.2})"
        );
        assert!(
            saw_globs && saw_trailing_embers,
            "full waie must emit both chunky fire globs and trailing golden embers"
        );
        assert!(
            (2.0..=3.6).contains(&max_glob_r),
            "warlock fire globs must arc across 2.0..3.2 WU blast radius (got {max_glob_r:.2})"
        );
        assert!(
            last_blast_fade < 0.01,
            "full waie must burn off cleanly to zero within ~26 ticks (got {last_blast_fade})"
        );

        let mut mini = make_waex(256);
        for _ in 0..6 {
            mini.step_tick(Some(&spri), |_, _| 0);
        }
        let mut mini_cards = Vec::new();
        let mut mini_vols = Vec::new();
        let mut mini_sparks = Vec::new();
        collect_lpgr_enhanced_fire(
            FourCC(*b"waex"),
            &mini,
            Some(&spri),
            &mesh,
            1.0,
            0.2,
            77,
            GroundFireMotionState::Landed {
                elapsed_ticks: 6.0,
                just_landed: false,
            },
            None,
            &mut mini_cards,
            &mut mini_vols,
            &mut mini_sparks,
        );
        assert!(
            mini_vols
                .iter()
                .all(|v| (v.center_kind[3] - VOLUME_KIND_FLAME_CROWN).abs() > 0.25),
            "mini wain must not emit a full-size flame crown"
        );
        assert!(
            mini_vols
                .iter()
                .any(|v| (v.center_kind[3] - VOLUME_KIND_MAGIC_BLAST).abs() < 0.25),
            "mini wain must still emit VOLUME_KIND_MAGIC_BLAST"
        );
        assert!(
            mini_sparks.iter().any(|s| s.alpha_stretch[3] > 0.5),
            "mini wain must emit scaled chunky fire globs"
        );
    }

    #[test]
    fn waf2_fireball_core_extinguishes_rapidly_in_fade_out() {
        let mesh = test_mesh();
        let spri = test_spri(&[10, 15, 15, 15], 2, 1);
        let def = LpgrDef {
            flags: LPGR_FLAG_IS_SPRITE
                | LPGR_FLAG_HAS_LIFESPAN
                | LPGR_FLAG_TRACKS_AGE
                | LPGR_FLAG_HAS_FADE_OUT
                | LPGR_FLAG_FADE_OUT_STOP_SPAWN,
            sprite_tag: Some(*b"waf2"),
            physics_tag: None,
            scale_base: 256,
            scale_delta: 0,
            target_count_base: 10,
            target_count_delta: 0,
            initial_radius_base: 0,
            initial_radius_delta: 32,
            lifespan_base: 60,
            lifespan_delta: 0,
            z_offset: 0,
            fade_in_base: 0,
            fade_in_delta: 0,
            fade_out_base: 20,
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
        let mut group = LpgrGroup::new(def, None, Some(&spri), [1024, 1024, 256], 0, None, 19);
        group.step_tick(Some(&spri), |_, _| 0);

        let mut cards = Vec::new();
        let mut active_vols = Vec::new();
        let mut active_sparks = Vec::new();
        collect_lpgr_enhanced_fire(
            FourCC(*b"waf2"),
            &group,
            Some(&spri),
            &mesh,
            1.0,
            0.1,
            19,
            GroundFireMotionState::Static,
            None,
            &mut cards,
            &mut active_vols,
            &mut active_sparks,
        );
        assert!(
            !active_vols.is_empty() && active_vols[0].params[3] >= 0.95,
            "active waf2 in flight must emit full-brightness VOLUME_KIND_FIREBALL"
        );

        group.begin_fade_out();
        group.step_tick(Some(&spri), |_, _| 0);
        let mut t1_vols = Vec::new();
        let mut t1_sparks = Vec::new();
        collect_lpgr_enhanced_fire(
            FourCC(*b"waf2"),
            &group,
            Some(&spri),
            &mesh,
            1.0,
            0.13,
            19,
            GroundFireMotionState::Static,
            None,
            &mut cards,
            &mut t1_vols,
            &mut t1_sparks,
        );
        assert!(
            t1_vols.is_empty() || t1_vols[0].params[3] < 0.2,
            "waf2 at FadeOut tick 1 must already be steeply attenuated"
        );

        group.step_tick(Some(&spri), |_, _| 0);
        group.step_tick(Some(&spri), |_, _| 0);
        let mut t3_vols = Vec::new();
        let mut t3_sparks = Vec::new();
        collect_lpgr_enhanced_fire(
            FourCC(*b"waf2"),
            &group,
            Some(&spri),
            &mesh,
            1.0,
            0.20,
            19,
            GroundFireMotionState::Static,
            None,
            &mut cards,
            &mut t3_vols,
            &mut t3_sparks,
        );
        assert!(
            t3_vols.is_empty() && t3_sparks.is_empty(),
            "waf2 in FadeOut must be completely extinguished by tick 3 (got {} vols, {} sparks)",
            t3_vols.len(),
            t3_sparks.len()
        );
    }

    #[test]
    fn waf2_in_flight_locks_tail_direction_emits_ribbon_wake_and_stable_sparks() {
        let mesh = test_mesh();
        let spri = test_spri(&[8, 8, 8, 8], 2, 1);
        let def = LpgrDef {
            flags: LPGR_FLAG_IS_SPRITE | LPGR_FLAG_HAS_LIFESPAN | LPGR_FLAG_TRACKS_AGE,
            sprite_tag: Some(*b"waf2"),
            physics_tag: None,
            scale_base: 256,
            scale_delta: 0,
            target_count_base: 14,
            target_count_delta: 0,
            initial_radius_base: 0,
            initial_radius_delta: 64,
            lifespan_base: 24,
            lifespan_delta: 0,
            z_offset: 0,
            fade_in_base: 0,
            fade_in_delta: 0,
            fade_out_base: 10,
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
        let mut group = LpgrGroup::new(def, None, Some(&spri), [1024, 1024, 512], 0, None, 29);
        for _ in 0..8 {
            group.step_tick(Some(&spri), |_, _| 0);
        }

        let travel_dir = normalize3([0.8, 0.15, -0.58], [1.0, 0.0, 0.0]);
        let expected_tail = [-travel_dir[0], -travel_dir[1], -travel_dir[2]];
        let head_pos = [1.25, 1.85, -0.75];
        let fm = FireballMotion {
            head_pos,
            travel_dir,
            speed: 12.0,
        };

        let scatter_patterns: [[i32; 3]; 3] = [[420, -310, 180], [-510, 290, -240], [90, 480, 310]];
        let mut prev_tail: Option<[f32; 3]> = None;

        for (step, &bias) in scatter_patterns.iter().enumerate() {
            for (i, p) in group.particles.iter_mut().enumerate() {
                let s = ((i as i32) * 137 + (step as i32) * 311) % 256 - 128;
                p.offset_fixed = [bias[0] + s, bias[1] - s, bias[2] + (s / 2)];
                p.prev_world_fixed = p.world_fixed();
            }
            let mut cards = Vec::new();
            let mut vols = Vec::new();
            let mut sparks = Vec::new();
            collect_lpgr_enhanced_fire(
                FourCC(*b"waf2"),
                &group,
                Some(&spri),
                &mesh,
                0.5,
                step as f32 * 0.033,
                29,
                GroundFireMotionState::Static,
                Some(fm),
                &mut cards,
                &mut vols,
                &mut sparks,
            );
            let heads: Vec<_> = vols
                .iter()
                .filter(|v| (v.center_kind[3] - VOLUME_KIND_FIREBALL).abs() < 0.25)
                .collect();
            assert_eq!(
                heads.len(),
                1,
                "in-flight waf2 must emit exactly 1 fireball head and 0 teleporting wake spheres (got {})",
                heads.len()
            );
            let head = heads[0];
            for k in 0..3 {
                assert!(
                    (head.center_kind[k] - head_pos[k]).abs() < 1e-4,
                    "fireball head must anchor strictly at interpolated head_pos"
                );
            }
            let tail = [head.lean_seed[0], head.lean_seed[1], head.lean_seed[2]];
            let align = dot3(tail, expected_tail);
            assert!(
                align > 0.9995,
                "step {step}: fireball tail must lock strictly opposite travel_dir (dot={align})"
            );
            if let Some(pt) = prev_tail {
                assert!(
                    dot3(tail, pt) > 0.9999,
                    "fireball tail must not wobble across ticks"
                );
            }
            prev_tail = Some(tail);

            let ribbons: Vec<_> = vols
                .iter()
                .filter(|v| (v.center_kind[3] - VOLUME_KIND_RIBBON).abs() < 0.25)
                .collect();
            assert_eq!(
                ribbons.len(),
                3,
                "in-flight waf2 must emit 3 chained continuous VOLUME_KIND_RIBBON wake segments"
            );
            for seg in &ribbons {
                let seg_dir = normalize3(
                    [seg.lean_seed[0], seg.lean_seed[1], seg.lean_seed[2]],
                    [0.0, 1.0, 0.0],
                );
                assert!(
                    dot3(seg_dir, expected_tail) > 0.9995,
                    "ribbon wake segment must align strictly along -travel_dir"
                );
            }
        }

        let mut cards_a = Vec::new();
        let mut vols_a = Vec::new();
        let mut sparks_a = Vec::new();
        collect_lpgr_enhanced_fire(
            FourCC(*b"waf2"),
            &group,
            Some(&spri),
            &mesh,
            0.5,
            0.2,
            29,
            GroundFireMotionState::Static,
            Some(fm),
            &mut cards_a,
            &mut vols_a,
            &mut sparks_a,
        );
        assert!(sparks_a.len() >= 4, "expected trailing sparks");
        let kept_before: HashMap<u32, [f32; 3]> = sparks_a
            .iter()
            .map(|s| {
                (
                    s.alpha_stretch[2].to_bits(),
                    [s.pos_size[0], s.pos_size[1], s.pos_size[2]],
                )
            })
            .collect();
        group.particles.remove(0);
        let mut cards_b = Vec::new();
        let mut vols_b = Vec::new();
        let mut sparks_b = Vec::new();
        collect_lpgr_enhanced_fire(
            FourCC(*b"waf2"),
            &group,
            Some(&spri),
            &mesh,
            0.5,
            0.2,
            29,
            GroundFireMotionState::Static,
            Some(fm),
            &mut cards_b,
            &mut vols_b,
            &mut sparks_b,
        );
        assert!(!sparks_b.is_empty());
        for s in &sparks_b {
            let key = s.alpha_stretch[2].to_bits();
            let prev_pos = kept_before
                .get(&key)
                .expect("surviving spark must remain selected with identical seed");
            let dp = len3(sub3(
                [s.pos_size[0], s.pos_size[1], s.pos_size[2]],
                *prev_pos,
            ));
            assert!(
                dp < 1e-5,
                "surviving spark must not teleport when earlier particles expire (dp={dp})"
            );
        }
    }

    #[test]
    fn wacs_contrail_smoke_emits_dense_plume_and_fades_cleanly_to_zero() {
        let mesh = test_mesh();
        let spri = test_spri(&[6, 6, 6, 6, 6], 2, 1);
        let def = LpgrDef {
            flags: LPGR_FLAG_IS_SPRITE
                | LPGR_FLAG_HAS_LIFESPAN
                | LPGR_FLAG_TRACKS_AGE
                | LPGR_FLAG_HAS_FADE_OUT
                | LPGR_FLAG_FADE_OUT_STOP_SPAWN
                | LPGR_FLAG_DIES_WHEN_EMPTY,
            sprite_tag: Some(*b"wacs"),
            physics_tag: None,
            scale_base: 256,
            scale_delta: 32,
            target_count_base: 44,
            target_count_delta: 0,
            initial_radius_base: 16,
            initial_radius_delta: 24,
            lifespan_base: 28,
            lifespan_delta: 6,
            z_offset: 0,
            fade_in_base: 0,
            fade_in_delta: 0,
            fade_out_base: 32,
            fade_out_delta: 0,
            duration_base: 0,
            duration_delta: 0,
            z_vel: 8,
            z_accel: 0,
            delay_base: 0,
            delay_delta: 0,
            next_lpgr_tag: None,
            local_light_tag: None,
        };
        let mut group = LpgrGroup::new(def, None, Some(&spri), [1024, 1024, 512], 0, None, 61);
        let mut peak_puffs = 0usize;
        let mut saw_young_ember_glow = false;
        let mut last_fade_by_seed: HashMap<u32, f32> = HashMap::new();

        for tick in 0..70u32 {
            if tick < 22 {
                group.move_origin([1024 + (tick as i32) * 180, 1024, 512], 0);
            } else if tick == 22 {
                group.begin_fade_out();
            }
            group.step_tick(Some(&spri), |_, _| 0);

            let mut cards = Vec::new();
            let mut vols = Vec::new();
            let mut sparks = Vec::new();
            collect_lpgr_enhanced_fire(
                FourCC(*b"wacs"),
                &group,
                Some(&spri),
                &mesh,
                1.0,
                tick as f32 / 30.0,
                61,
                GroundFireMotionState::Static,
                None,
                &mut cards,
                &mut vols,
                &mut sparks,
            );
            peak_puffs = peak_puffs.max(vols.len());
            assert!(
                vols.len() <= 22,
                "wacs contrail smoke must stay within 22-puff cap (got {})",
                vols.len()
            );
            let mut seen_this_tick = HashSet::new();
            for v in &vols {
                assert!((v.center_kind[3] - VOLUME_KIND_SMOKE).abs() < 0.25);
                if v.params[2] > 1.05 {
                    saw_young_ember_glow = true;
                }
                let key = v.lean_seed[3].to_bits();
                let eff_fade = smoke_shader_fade(v.extents_age[3], v.params[3]);
                seen_this_tick.insert(key);
                last_fade_by_seed.insert(key, eff_fade);
            }
            for (&seed, &last_fade) in &last_fade_by_seed {
                if !seen_this_tick.contains(&seed) {
                    assert!(
                        last_fade < 0.02,
                        "tick {tick}: wacs smoke puff disappeared before fading out (last_fade={last_fade})"
                    );
                }
            }
            if group.state == LpgrGroupState::Dead {
                break;
            }
        }

        assert!(
            peak_puffs >= 10,
            "44-particle wacs contrail must emit a rich smoke plume (>= 10 puffs, got {peak_puffs})"
        );
        assert!(
            saw_young_ember_glow,
            "young wacs smoke near the fireball wake must carry warm ember illumination"
        );
    }
}
